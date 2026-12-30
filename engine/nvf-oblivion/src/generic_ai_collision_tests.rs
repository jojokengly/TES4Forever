use super::*;
use crate::test_fixtures::{base, placed};
pub(crate) fn fixture(run: impl FnOnce(&mut fnv_game::Game<'_>)) {
    let lo = fnv_esm::LoadOrder::new(&[]).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = fnv_esm::schema::Schema::load_dir(root.join("oblivion")).unwrap();
    let functions = root.join("script/functions.json");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();

    let mut forms = fnv_sim::FormStore::default();
    let mut refs = fnv_sim::RefTable::default();
    for (id, sig) in [
        (50, *b"ACTI"),
        (51, *b"DOOR"),
        (52, *b"NPC_"),
        (53, *b"NPC_"),
        (54, *b"NPC_"),
    ] {
        let mut b = base(id, Some("Iris"), fnv_sim::forms::BaseData::Activator);
        b.sig = sig;
        if id == 51 {
            b.data = fnv_sim::forms::BaseData::Door(fnv_sim::forms::Door {
                automatic: false,
                minimal_use: false,
            });
        } else if id >= 52 {
            b.data = fnv_sim::forms::BaseData::Actor(fnv_sim::forms::ActorBase {
                entries: vec![],
                attributes: None,
            });
        }
        forms.sigs.insert(b.id, b.sig);
        forms.bases.insert(b.id, b);
        let mut p = placed(id + 100, id, 77);
        if id >= 52 {
            p.sig = *b"ACHR";
        }
        p.pos = [0., 20., 0.];
        refs.by_cell.entry(FormId(77)).or_default().push(p.id);
        refs.refs.insert(p.id, p);
    }
    let mut weapon = base(
        58,
        Some("Edge"),
        crate::test_fixtures::item(fnv_sim::forms::ItemKind::Weapon),
    );
    weapon.sig = *b"WEAP";
    if let fnv_sim::forms::BaseData::Item(item) = &mut weapon.data {
        item.drawable = true;
        item.health = Some(100);
    }
    forms.sigs.insert(weapon.id, weapon.sig);
    forms.bases.insert(weapon.id, weapon);
    let mut data = fnv_game::data::GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::load(&functions).unwrap(),
        &json,
        &refs,
    );
    data.header_format = fnv_esm::raw::HeaderFormat::Tes4;
    let world = fnv_sim::World::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    run(&mut game);
}
#[test]
fn destroyed_without_animation() {
    fixture(|g| {
        g.extra.entry(FormId(150)).or_default().destroyed = true;
        assert!(collapsed(g, FormId(150), None));
    });
}
#[test]
fn neutral_passage() {
    fixture(|g| {
        assert!(crate::pilot::animated_object(g, FormId(150)));
        assert_eq!(crate::pilot::passage_open("Forward"), Some(true));
        assert_eq!(crate::pilot::passage_open("Backward"), Some(false));
    });
}
#[test]
fn escort_door() {
    fixture(|g| {
        let mut s = OblivionAiSystemState::default();
        let id = FormId(152);
        let door = FormId(151);
        let cell_id = 77u32;
        let mut phys = nvf_play::phys::PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
        assert!(phys.world.add_static_box(1, [0., 0., -8.], [240., 240., 8.]));
        assert!(phys.world.add_static_box(door.0, [0., 50., 64.], [80., 8., 64.]));
        phys.world.update_queries();
        phys.ref_cell.insert(door.0, nvf_play::phys::cells::PhysCell::Interior(cell_id));
        s.npcs.insert(
            id,
            OblivionNpcAiState {
                form_id: id,
                cell_id,
                pos: [0., 0., 0.],
                current_package: Some(OblivionPackageType::Escort),
                authoritative_package_id: Some(FormId(99)),
                package_target_cell: Some(cell_id),
                package_target_pos: Some([0., 100., 0.]),
                ..Default::default()
            },
        );
        let doors = collect_actor_closed_accessible_local_doors(g, id, [door.0]);
        assert_eq!(doors, vec![door.0]);
        step_scripted_ai_with_nav_and_doors(
            &mut s,
            0.25,
            |_| (false, false),
            crate::nav::OblivionNavMode::ClassicPgrd,
            fnv_nav::Space::Interior(cell_id),
            Some(&mut phys),
            None,
            |_| &doors,
        );
        let out = consume_pending_ai_outputs(&mut s);
        assert_eq!(dispatch_local_doors(g, out.door_activations), 1);
        assert!(g.world.peek(door).is_some_and(|r| r.open));
    });
}
#[test]
fn spacing() {
    let mut s = OblivionAiSystemState::default();
    for id in [FormId(71), FormId(72)] {
        s.npcs.insert(
            id,
            OblivionNpcAiState {
                form_id: id,
                authoritative_package_id: Some(FormId(73)),
                ..Default::default()
            },
        );
    }
    separate_overlapping_npcs(&mut s, 0.1, |_| false);
    assert!((s.npcs[&FormId(72)].pos[0] - 14.).abs() < 0.01);
    for _ in 0..4 {
        separate_overlapping_npcs(&mut s, 0.1, |_| false);
    }
    let a = s.npcs[&FormId(71)].pos;
    let b = s.npcs[&FormId(72)].pos;
    assert!((a[0] - b[0]).hypot(a[1] - b[1]) >= 40.);
}

#[test]
fn remapped_switch() {
    let mut s = OblivionAiSystemState {
        player_cell_id: 77,
        ..Default::default()
    };
    let id = FormId(101);
    let mut n = OblivionNpcAiState {
        form_id: id,
        cell_id: 77,
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut n,
        Some(FormId(202)),
        Some(OblivionPackageType::UseItemAt),
        Some(FormId(303)),
        Some(77),
        Some([20., 0., 0.]),
        None,
    );
    s.npcs.insert(id, n);
    step_oblivion_ai_state(&mut s, 0.5);
    let out = consume_pending_ai_outputs(&mut s);
    assert_eq!(out.package_activations, [(id, FormId(303), FormId(202))]);
    assert_eq!(out.completed_packages, [(id, FormId(202))]);
}

#[test]
fn assist() {
    fixture(|g| {
        let mut s = OblivionAiSystemState::default();
        for i in 152..155 {
            let id = FormId(i);
            s.npcs.insert(
                id,
                OblivionNpcAiState {
                    form_id: id,
                    cell_id: 77,
                    factions: vec![(FormId(if i == 154 { 2 } else { 1 }), 0)],
                    ..Default::default()
                },
            );
        }
        assert!(g.start_combat(FormId(154), FormId(153)));
        sync_actor_packages(g, &mut s);
        assert_eq!(g.combat_target_of(FormId(152)), Some(FormId(154)));
    });
}
#[test]
fn reload_collision_state() {
    fixture(|g| {
        let id = FormId(150);
        g.anims.show_asked(id, 1, "Forward".into());
        let restore = |g: &fnv_game::Game<'_>| {
            let world = fnv_sim::World::new(g.world.forms, g.world.placed, Default::default());
            let loaded =
                fnv_game::Game::restore(g.data, world, Default::default(), &g.snapshot()).unwrap();
            (
                loaded
                    .anims
                    .asked(id)
                    .and_then(|(_, name)| crate::pilot::passage_open(name)),
                collapsed(&loaded, id, None),
            )
        };
        assert_eq!(restore(g), (Some(true), false));
        g.anims.show_asked(id, 2, "Backward".into());
        assert_eq!(restore(g), (Some(false), false));
        g.extra.entry(id).or_default().destroyed = true;
        assert_eq!(restore(g), (Some(false), true));
    });
}
#[test]
fn interrupted_escort() {
    fixture(|g| {
        let id = FormId(152);
        let mut state = OblivionAiSystemState::default();
        let mut npc = OblivionNpcAiState {
            form_id: id,
            cell_id: 77,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(99)),
            Some(OblivionPackageType::Escort),
            None,
            Some(77),
            Some([0., 100., 0.]),
            None,
        );
        state.npcs.insert(id, npc);
        g.extra.entry(id).or_default().current_package = Some(FormId(100));
        sync_actor_packages(g, &mut state);
        assert!(!g.world.peek(FormId(151)).is_some_and(|r| r.open));
        apply_authoritative_game_sync(
            state.npcs.get_mut(&id).unwrap(),
            None,
            None,
            None,
            None,
            None,
            None,
        );
        sync_actor_packages(g, &mut state);
        assert!(!g.world.peek(FormId(151)).is_some_and(|r| r.open));
    });
}

#[test]
fn hostile_faction_equips_owned_weapon() {
    fixture(|g| {
        let mut state = OblivionAiSystemState::default();
        for i in 152..=154 {
            let id = FormId(i);
            state.npcs.insert(
                id,
                OblivionNpcAiState {
                    form_id: id,
                    cell_id: 77,
                    factions: vec![(FormId(if i == 153 { 2 } else { 1 }), 0)],
                    unconscious_timer: if i == 154 { 2. } else { 0. },
                    ..Default::default()
                },
            );
        }
        state.faction_reactions.insert((FormId(1), FormId(2)), -80);
        let actor = FormId(152);
        state.npcs.get_mut(&actor).unwrap().aggression = 0;
        sync_actor_packages(g, &mut state);
        assert_eq!(g.combat_target_of(actor), None);
        state.npcs.get_mut(&actor).unwrap().aggression = 60;
        g.world.add_item(actor, FormId(58), 1).unwrap();
        sync_actor_packages(g, &mut state);
        assert_eq!(g.combat_target_of(actor), Some(FormId(153)));
        assert_eq!(g.combat_target_of(FormId(154)), None);
        assert!(g
            .world
            .equipment(actor)
            .unwrap_or_default()
            .contains(&FormId(58)));
    });
}

fn box_fixture(id: FormId) -> (fnv_phys::RefPose, fnv_collide::CollisionObject) {
    let pose = fnv_phys::RefPose {
        form_id: id.0,
        position: [0.; 3],
        rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.,
    };
    let wall_obj = fnv_collide::CollisionObject {
        node: None,
        node_block: 0,
        node_transform: fnv_collide::Iso::IDENTITY,
        body_transform: fnv_collide::Iso::IDENTITY,
        motion: fnv_collide::Motion::Static,
        layer: fnv_phys::layers::STATIC,
        mass: 0.0,
        friction: 0.5,
        restitution: 0.0,
        shape: std::sync::Arc::new(fnv_collide::Shape::Box {
            half_extents: [32.0, 16.0, 64.0],
        }),
        shell: 0.0,
        material: None,
        wind: false,
    };
    (pose, wall_obj)
}
fn blocked(world: &mut fnv_phys::PhysWorld) -> bool {
    world
        .queries()
        .ray([0., -100., 0.], [0., 1., 0.], 200., &Default::default())
        .is_some()
}
#[test]
fn ordinary_activator_and_door_stay_solid_on_forward() {
    fixture(|g| {
        for id in [FormId(150), FormId(151)] {
            let mut world = fnv_phys::PhysWorld::new(Default::default());
            let (pose, obj) = box_fixture(id);
            world.add_ref(&pose, std::slice::from_ref(&obj));
            assert!(blocked(&mut world));
            g.anims.show_asked(id, 1, "Forward".into());
            assert!(!release_destroyed(g, &mut world, id));
            assert!(blocked(&mut world));
            g.extra.entry(id).or_default().destroyed = true;
            let destroyed = release_destroyed(g, &mut world, id);
            assert_eq!(destroyed, id == FormId(150));
            assert_eq!(blocked(&mut world), !destroyed);
        }
    });
}
#[test]
fn passage_moves_with_its_keyframed_body() {
    let mut world = fnv_phys::PhysWorld::new(Default::default());
    let (pose, mut obj) = box_fixture(FormId(150));
    obj.motion = fnv_collide::Motion::Keyframed;
    world.add_ref(&pose, std::slice::from_ref(&obj));
    assert!(blocked(&mut world));
    let mut node = fnv_collide::Iso::IDENTITY;
    node.translation[0] = 160.;
    assert!(world.pose_ref_object(&pose, 0, &node, &obj.body_transform));
    assert!(!blocked(&mut world));
    assert!(world.pose_ref_object(&pose, 0, &fnv_collide::Iso::IDENTITY, &obj.body_transform));
    assert!(blocked(&mut world));
}
#[test]
fn animation_groups_resolve_before_physics() {
    fixture(|g| {
        for (code, name) in [(17, "Equip"), (18, "Unequip")] {
            assert_eq!(g.anim_group_name(code).as_deref(), Some(name));
            assert_eq!(g.anim_group_code(name), Some(code));
        }
    });
}
#[test]
fn separation_uses_live_bounds_and_respects_other_spaces() {
    let mut state = OblivionAiSystemState::default();
    let mut phys = nvf_play::phys::PhysState::default();
    for (id, x, z, cell, radius) in [
        (1, 0., 0., 7, 10.),
        (2, 5., 0., 7, 32.),
        (3, 5., 0., 8, 16.),
        (4, 5., 140., 7, 16.),
        (5, 5., 0., 7, 14.),
    ] {
        phys.actor_block_radii.insert(id, radius);
        phys.actor_heights.insert(id, 90.);
        state.npcs.insert(
            FormId(id),
            OblivionNpcAiState {
                form_id: FormId(id),
                pos: [x, 0., z],
                cell_id: cell,
                ..Default::default()
            },
        );
    }
    separate_with_physics(&mut state, 1., |id| id == FormId(5), Some(&mut phys));
    assert_eq!(state.npcs[&FormId(2)].pos, [51., 0., 0.]); // fixed center + both radii
    for id in 3..=5 {
        assert_eq!(state.npcs[&FormId(id)].pos[0], 5.);
    }
}
#[test]
fn separation_cannot_push_actor_through_static_geometry() {
    let mut state = OblivionAiSystemState::default();
    let mut phys = nvf_play::phys::PhysState::default();
    let (mut pose, obj) = box_fixture(FormId(150));
    pose.position = [65., 0., 60.];
    phys.world.add_ref(&pose, std::slice::from_ref(&obj));
    for id in 1..=2 {
        state.npcs.insert(
            FormId(id),
            OblivionNpcAiState {
                form_id: FormId(id),
                pos: [id as f32, 0., 0.],
                ..Default::default()
            },
        );
    }
    separate_with_physics(&mut state, 1., |_| false, Some(&mut phys));
    assert!(state.npcs[&FormId(2)].pos[0] < 33.);
}
#[test]
fn t151a_keyed_passage_preserves_source_and_excludes_the_next_actor() {
    fixture(|g| {
        let (actor, other, door, key) = (FormId(152), FormId(153), FormId(151), FormId(58));
        g.world.lock(door, Some(50)).unwrap();
        g.world.set_open_key(door, key).unwrap();
        g.world.add_item(actor, key, 1).unwrap();
        let state = |g: &fnv_game::Game<'_>| {
            let l = g.world.lock_of(door).unwrap();
            (g.world.lock_source(door), l.locked, l.level, l.key, g.world.lock_serial())
        };
        let before = state(g);
        assert!(!g.world.get(door).unwrap().open);
        g.activate(actor, door, fnv_game::game::ActMode::Hand).unwrap();
        assert!(g.world.peek(door).unwrap().open);
        let after = state(g);
        g.world.get(door).unwrap().open = false;
        let refused = g.activate(other, door, fnv_game::game::ActMode::Hand).unwrap();
        eprintln!("lock {before:?} -> {after:?}, next actor {refused:?}");
        assert_eq!(after, before);
        assert_eq!(refused["result"], "locked");
        assert!(!g.world.peek(door).unwrap().open);
        assert_eq!(state(g), before);
    });
}

#[test]
fn locked_door_requires_key_and_route() {
    fixture(|g| {
        let id = FormId(152);
        let door = FormId(151);
        let key = FormId(58);
        let cell_id = 77u32;
        g.world.lock(door, Some(50)).unwrap();
        g.world.get(door).unwrap().lock.as_mut().unwrap().key = Some(key);

        let mut phys = nvf_play::phys::PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
        assert!(phys.world.add_static_box(1, [0., 0., -8.], [240., 240., 8.]));
        assert!(phys.world.add_static_box(door.0, [0., 50., 64.], [80., 8., 64.]));
        phys.world.update_queries();
        phys.ref_cell.insert(door.0, nvf_play::phys::cells::PhysCell::Interior(cell_id));

        let mut state = OblivionAiSystemState::default();
        state.npcs.insert(
            id,
            OblivionNpcAiState {
                form_id: id,
                cell_id,
                pos: [0., 0., 0.],
                current_package: Some(OblivionPackageType::Travel),
                authoritative_package_id: Some(FormId(99)),
                package_target_cell: Some(cell_id),
                package_target_pos: Some([0., 100., 0.]),
                ..Default::default()
            },
        );
        // Without the key: unified DoorWait authorization rejects the locked door.
        let doors_no_key = collect_actor_closed_accessible_local_doors(g, id, [door.0]);
        assert!(doors_no_key.is_empty());
        step_scripted_ai_with_nav_and_doors(
            &mut state,
            0.25,
            |_| (false, false),
            crate::nav::OblivionNavMode::ClassicPgrd,
            fnv_nav::Space::Interior(cell_id),
            Some(&mut phys),
            None,
            |_| &doors_no_key,
        );
        let out0 = consume_pending_ai_outputs(&mut state);
        assert_eq!(dispatch_local_doors(g, out0.door_activations), 0);
        assert!(!g.world.peek(door).unwrap().open);

        // With the key, walking AWAY from the door: must not open it.
        g.world.add_item(id, key, 1).unwrap();
        let doors_with_key = collect_actor_closed_accessible_local_doors(g, id, [door.0]);
        assert_eq!(doors_with_key, vec![door.0]);
        let npc = state.npcs.get_mut(&id).unwrap();
        npc.pos = [0., 0., 0.];
        npc.path_waypoints.clear();
        npc.blocked_edges.clear();
        npc.package_target_pos = Some([0., -100., 0.]);
        step_scripted_ai_with_nav_and_doors(
            &mut state,
            0.25,
            |_| (false, false),
            crate::nav::OblivionNavMode::ClassicPgrd,
            fnv_nav::Space::Interior(cell_id),
            Some(&mut phys),
            None,
            |_| &doors_with_key,
        );
        let out1 = consume_pending_ai_outputs(&mut state);
        assert_eq!(dispatch_local_doors(g, out1.door_activations), 0);
        assert!(!g.world.peek(door).unwrap().open);

        // With the key, walking TOWARD the door: activates once via `ActMode::Hand`
        // (`dispatch_local_doors`), opens the door, and preserves persistent `lock.locked`.
        let npc = state.npcs.get_mut(&id).unwrap();
        npc.pos = [0., 0., 0.];
        npc.path_waypoints.clear();
        npc.blocked_edges.clear();
        npc.package_target_pos = Some([0., 100., 0.]);
        step_scripted_ai_with_nav_and_doors(
            &mut state,
            0.25,
            |_| (false, false),
            crate::nav::OblivionNavMode::ClassicPgrd,
            fnv_nav::Space::Interior(cell_id),
            Some(&mut phys),
            None,
            |_| &doors_with_key,
        );
        let out2 = consume_pending_ai_outputs(&mut state);
        assert_eq!(dispatch_local_doors(g, out2.door_activations), 1);
        assert!(g.world.peek(door).unwrap().open);
        assert!(g.world.lock_of(door).unwrap().locked);
    });
}
