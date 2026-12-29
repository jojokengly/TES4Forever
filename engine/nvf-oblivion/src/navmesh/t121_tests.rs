use super::*;
use nvf_play::phys::PhysState;
#[test]
fn t121_installed() {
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
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    use crate::ai::*;
    use crate::nav::OblivionNavMode::Hybrid;

    use fnv_sim::FormId;
    use nvf_play::phys::cells::PhysCell;

    for (cell, world, pos, refid) in [
        (822451, 0, [536., 38., -95.], 0xc8cf6),
        (822451, 0, [539., 39., -95.], 0xc8cf6),
        (0, 180487, [36362., 49887., 3173.], 0x8b70),
        (0, 60, [101913., -22667., 398.], 0x1feda),
        (160498, 0, [-1099., -247., 6593.], 0x4bed7),
        (91716, 0, [-3180.7, -27.5, -454.5], 0x8440b),
        (119647, 0, [67., 327.2, 79.6], 0x1d41c),
        (459987, 0, [6630., 3146., 15113.], 0x7078d),
        (460008, 459981, [871.15875, 223.73653, 2428.154], 0x71daa),
    ] {
        let id = FormId(refid);
        let to = sim.refs.get(id).unwrap().pos;
        let space = if world == 0 {
            Space::Interior(cell)
        } else {
            Space::World(world)
        };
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
        let mut cache = OblivionRuntimeNavCache::default();
        let start = Place { space, pos };
        let goal = Place { space, pos: to };
        let params = PathParams {
            max_expanded: 5000,
            ..default()
        };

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

        if cell == 0 || cell == 822451 || cell == 160498 {
            let target = match cell {
                822451 => [-176., 12., -96.],
                160498 => [-985., -206., 6542.],
                _ if world == 60 => [101291., -21532., 511.],
                _ => [37222.6, 48589., 3216.7],
            };
            let dir = (Vec3::from(target) - Vec3::from(pos))
                .truncate()
                .normalize_or_zero();
            for jump in [false, true] {
                phys.world
                    .place_character(phys.player.as_mut().unwrap(), pos);
                let mut avoid = crate::steering::AvoidState::default();
                let mut high = pos[2];
                for i in 0..73 {
                    let feet = phys.player.as_ref().unwrap().feet;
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
                            walk: 77.,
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
                    high = high.max(feet[2]);
                }
                let final_pos = phys.player.as_ref().unwrap().feet;

                if jump && cell == 822451 {
                    assert!(high > pos[2] + 30.);
                }
                assert!(
                    (Vec3::from(final_pos) - Vec3::from(pos))
                        .truncate()
                        .length()
                        > 22.,
                    "no progress at {pos:?} jump={jump}"
                );
            }
            phys.world
                .place_character(phys.player.as_mut().unwrap(), pos);
            if cell == 0 {
                continue;
            }
        }
        if cell == 119647 {
            // Live Gamebryo BBX, with both a compact animation bound and
            // standing height. A later drop must not veto walking this tread.
            let sk =
                nvf_assets::actor::probe_skeleton(&assets, r"meshes\creatures\ghost\skeleton.nif")
                    .unwrap();
            let radius = sk.bbx_half_width.unwrap();
            phys.actor_block_radii.insert(id.0, radius);
            for wp in [[-10., 370., 41.], [204., 332., 144.]] {
                for h in [68., 89., 128.] {
                    phys.actor_heights.insert(id.0, h);
                    let drop = (to, [to[0], to[1] + 42., to[2] - 62.]);
                    let mut npc = OblivionNpcAiState {
                        form_id: id,
                        cell_id: cell,
                        space: Some(space),
                        is_creature: true,
                        pos,
                        path_waypoints: vec![pos, wp, to, drop.1],
                        waypoint_idx: 1,
                        planned_drops: vec![drop],
                        ..default()
                    };
                    // Propose a deflection into the staircase rather than
                    // testing the already clear straight line to the waypoint.
                    let angle = if h == 68. {
                        0.
                    } else {
                        17. * std::f32::consts::TAU / 36.
                    };
                    npc.pos = [
                        pos[0] + angle.sin() * 8.44,
                        pos[1] + angle.cos() * 8.44,
                        pos[2],
                    ];
                    apply_npc_live_steering(Hybrid, &mut npc, pos, &mut phys, &[]);
                    assert_ne!(npc.pos, pos, "{wp:?} {h}");
                    assert_eq!(npc.planned_drops, vec![drop]);
                    assert!(npc.active_drop.is_none());
                    for _ in 0..60 {
                        let prev = npc.pos;
                        if Vec3::from(prev).distance(wp.into()) < 36. {
                            break;
                        }
                        npc.pos = (Vec3::from(prev)
                            + (Vec3::from(wp) - Vec3::from(prev))
                                .truncate()
                                .normalize_or_zero()
                                .extend(0.)
                                * 8.44)
                            .into();
                        apply_npc_live_steering(Hybrid, &mut npc, prev, &mut phys, &[]);
                    }
                    assert!(
                        Vec3::from(npc.pos).distance(wp.into()) < 36.,
                        "{wp:?} {h} {:?}",
                        npc.pos
                    );
                }
            }
            continue;
        }
        let pc = phys.player.as_mut().unwrap();
        pc.free_when_pinned = true;
        pc.passes_characters = true;
        pc.hold_when_stuck_same_input = true;
        if cell == 91716 {
            // An authored connection is not permission to cross the shut gate.
            let gate = FormId(0x4ea19);
            let plate = FormId(0x660f2);
            assert!(grid.route(start, goal, &params, &nav).is_ok());
            let pp = PathParams {
                refused_doors: vec![gate.0],
                ..params.clone()
            };
            assert!(crate::pilot::route_for_mode(
                Hybrid,
                &grid,
                start,
                goal,
                &pp,
                &nav,
                &mut phys,
                Some(&mut cache),
                &[]
            )
            .is_err());
            let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
            let g = &mut sc.rt.as_mut().unwrap().game;
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell));
            g.world.get(FormId::PLAYER_REF).unwrap().pos = pos;
            g.set_loaded([FormId(cell)].into_iter().collect());
            g.cfg.answer_ok_boxes = true;
            g.frames(4);
            g.activate(FormId::PLAYER_REF, gate, fnv_game::game::ActMode::Hand)
                .unwrap();
            g.frames(3);
            let opened = |g: &fnv_game::Game<'_>| {
                g.anims
                    .asked(gate)
                    .is_some_and(|(_, n)| n.eq_ignore_ascii_case("Forward"))
            };
            assert!(!opened(g));
            // Independent position input on the far-side plate. No bypass
            // route to that location is assumed.
            g.world.get(FormId::PLAYER_REF).unwrap().pos = sim.refs.get(plate).unwrap().pos;
            g.frames(6);
            assert!(opened(g));
            phys.pose_scripted_groups(None, Some(g));
            phys.world.update_queries();
            assert!(crate::pilot::route_for_mode(
                Hybrid,
                &grid,
                start,
                goal,
                &params,
                &nav,
                &mut phys,
                Some(&mut cache),
                &[]
            )
            .is_ok());
            continue;
        }
        if world != 0 {
            let goal = interaction_approach(&mut phys, &grid, start, goal, id, 100.).unwrap();
            let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
            let g = &mut sc.rt.as_mut().unwrap().game;
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell));
            g.set_loaded([FormId(cell), FormId(460004)].into_iter().collect());
            g.cfg.answer_ok_boxes = true;
            g.start_quest(FormId(0x2ca50));
            g.frames(3);
            let arena = Place {
                space,
                pos: [870., 1880., 2960.],
            };
            let stairs = FormId(0x70965);
            assert!(matches!(
                grid.route(start, goal, &params, &nav),
                Err(PathError::NoTriangle { which: "start", .. })
            ));
            for zone in [0xcd32f, 0xcd32e] {
                g.ref_event(
                    FormId(zone),
                    fnv_game::game::event::ON_TRIGGER,
                    Some(fnv_script::vm::Value::Ref(FormId::PLAYER_REF.0)),
                    Some(FormId::PLAYER_REF),
                );
                g.frames(5);
                phys.pose_scripted_groups(None, Some(g));
                phys.world.update_queries();
                let mut mesh = OblivionRuntimeNavCache::default();
                if zone == 0xcd32f {
                    assert!(crate::pilot::route_for_mode(
                        Hybrid,
                        &grid,
                        start,
                        arena,
                        &params,
                        &nav,
                        &mut phys,
                        Some(&mut mesh),
                        &[]
                    )
                    .is_ok());
                    assert!(crate::pilot::route_for_mode(
                        Hybrid,
                        &grid,
                        start,
                        goal,
                        &params,
                        &nav,
                        &mut phys,
                        Some(&mut mesh),
                        &[]
                    )
                    .is_err());
                }
            }
            for actor in [0x8c81a, 0x8c81b] {
                let r = FormId(actor);
                assert!(g.present(r));
                assert!(g.kill(r, Some(FormId::PLAYER_REF)));
                g.cfg.frame_seconds = 0.25;
                g.frames(15);
                assert_eq!(g.anims.asked(stairs).is_some(), actor == 0x8c81b);
            }
            phys.pose_scripted_groups(None, Some(g));
            phys.world.update_queries();
            assert!(crate::pilot::route_for_mode(
                Hybrid,
                &grid,
                arena,
                goal,
                &params,
                &nav,
                &mut phys,
                Some(&mut cache),
                &[]
            )
            .is_ok());
            continue;
        }
        let goal = if cell == 459987 {
            interaction_approach(&mut phys, &grid, start, goal, id, 100.).unwrap()
        } else {
            goal
        };
        let (mut path, _) = crate::pilot::route_for_mode(
            Hybrid,
            &grid,
            start,
            goal,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        )
        .unwrap();
        if cell == 822451 {
            // Approach the last authored tread rather than the elevated load pivot.
            path.legs[0].points.pop();
            super::island_tests::follow_to(&mut phys, path, 45.);
            let at = Vec3::from(phys.player.as_ref().unwrap().feet);
            assert!((at - Vec3::from(to)).truncate().length() <= 128.);
        } else if cell == 160498 {
            // Departure off the container, followed by the first turn outside the alcove.
            path.legs[0].points.truncate(3);
            super::island_tests::follow(&mut phys, path);
            assert!(Vec3::from(phys.player.as_ref().unwrap().feet).distance(pos.into()) > 450.);
        } else {
            super::island_tests::follow_to(&mut phys, path, 45.);
        }
    }
}

#[test]
fn t121_stride_uses_support_and_respects_blockers() {
    for base in [330u32, 0x0300_0310] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.reset(nvf_play::phys::cells::Space::Interior(base));
        let pos = [0., 0., 0.7];
        let mut ch = phys.world.add_character(0, default(), pos);
        ch.grounded = true;
        phys.player = Some(ch);
        let stride = |p: &mut PhysState| super::tread_stride(p, pos, 0., [0., 128., -8.], &[]);
        phys.world
            .add_static_box(base + 1, [0., -96., -4.], [120., 100., 4.]);
        phys.world.update_queries();
        assert!(!stride(&mut phys));
        assert!(!super::supported_arc(
            &mut phys,
            pos,
            0.,
            (1., 0.),
            true,
            &[]
        ));
        assert!(!super::supported_lip(&mut phys, pos, 0., &[]));
        phys.world
            .add_static_box(base + 2, [0., 120., -12.], [120., 100., 4.]);
        phys.world.update_queries();
        assert!(stride(&mut phys));
        assert_eq!(phys.player.as_ref().unwrap().feet, pos);
        phys.world
            .add_static_box(base + 3, [0., 26., 100.], [120., 3., 120.]);
        phys.world.update_queries();
        assert!(!stride(&mut phys));
        assert!(!bridge::climb_clear(&mut phys, pos, [0., 80., 46.], &[]));
        let step = crate::locomotion::step_npc_swept(
            &mut phys,
            pos,
            [0., 8., 0.7],
            22.,
            128.,
            &[],
            &[base + 3],
        );
        assert!(step.blocked);
        assert_eq!(step.hit_authorized_door, Some(base + 3));
        phys.world.remove_ref(base + 3);
        phys.world.update_queries();
        phys.space = nvf_play::phys::cells::Space::Exterior;
        assert!(!stride(&mut phys));
    }
}
