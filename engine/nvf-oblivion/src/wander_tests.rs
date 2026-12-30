use super::*;

fn walker() -> (OblivionAiSystemState, FormId) {
    let id = FormId(777);
    let mut state = OblivionAiSystemState::default();
    state.clock.hour = 12.;
    state
        .pathgrids
        .insert(123, make_grid(123, &[[0.; 3], [300., 0., 0.]], &[(0, 1)]));
    state.npcs.insert(
        id,
        OblivionNpcAiState {
            form_id: id,
            cell_id: 123,
            space: Some(fnv_nav::Space::Interior(123)),
            current_package: Some(OblivionPackageType::Wander),
            authoritative_package_id: Some(FormId(888)),
            path_waypoints: vec![[10., 0., 0.]],
            move_speed: 120.,
            ..Default::default()
        },
    );
    (state, id)
}
#[test]
fn t89_wander_lingers_then_resumes() {
    let (mut state, id) = walker();
    step_oblivion_ai_state(&mut state, 0.1);
    let rest = state.npcs[&id].pos;
    for _ in 0..25 {
        step_oblivion_ai_state(&mut state, 0.1);
        assert_eq!(state.npcs[&id].pos, rest);
    }
    assert!((0..100).any(|_| {
        step_oblivion_ai_state(&mut state, 0.1);
        state.npcs[&id].pos != rest
    }));
}
#[test]
fn t89_installed_wander_chair() {
    use fnv_actor::furniture as furn;
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let plugins = [fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let schema = fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap();
    let data =
        nvf_assets::data::GameData::open_for_plugins(&dir, &["Oblivion.esm"], &schemas.join("nif"))
            .unwrap();
    let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    // Compare the indexed remote search inputs with the prior cell
    // traversal for all loaded worldspaces, including persistent doors.
    let refs = g.world.placed;
    for (world, grid) in &refs.world_grid {
        let expected: Vec<_> = refs
            .world_persistent
            .get(world)
            .into_iter()
            .chain(grid.values())
            .flat_map(|cell| refs.by_cell.get(cell).into_iter().flatten())
            .copied()
            .filter(|&r| refs.get(r).is_some_and(|p| p.teleport.is_some()))
            .collect();
        assert_eq!(
            refs.teleport_refs.get(world).map_or(&[][..], Vec::as_slice),
            expected
        );
    }
    let id = FormId(0x31002);
    let seat = FormId(0x6ff98);
    let package = FormId(0x3453f);
    let cell = g.cell_of(id).unwrap();
    let p = g.world.placed.get(seat).unwrap();
    let base = p.base;
    let pos = p.pos;
    assert_eq!(g.cell_of(seat), Some(cell));
    assert_eq!(
        g.package_def(&package).unwrap().ty,
        fnv_game::package::PackageType::Wander
    );
    let record = furn::furniture(&lo, &schema, &mut Default::default())
        .into_iter()
        .find(|f| f.id == base)
        .unwrap();
    assert!(record.sit());
    let bytes = data.read(record.model.as_deref().unwrap()).unwrap();
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&data.schema)).unwrap();
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &data.schema);
    let markers = furn::markers(&file, &dec);
    let points = furn::entry_points(&markers, pos, p.rot[2], 1.);
    let entry = furn::nearest_entry(&points, pos, |m| record.marker_enabled(m.index)).unwrap();
    let tree = furn::UseIdles::build(&fnv_actor::idle::Idles::build(&lo, &schema), &lo);
    let who = furn::User {
        state: furn::state::GETTING_ON,
        marker_id: entry.marker_id,
        furniture_ref: seat,
        furniture_base: base,
        actor_base: g.world.placed.get(id).unwrap().base,
        first_person: false,
        female: true,
        child: false,
        alerted: false,
        attacked: false,
        random_percent: 50,
    };

    assert!(tree.pick(&who).is_some());
    assert!(tree
        .pick(&furn::User {
            state: furn::state::LOOP,
            ..who
        })
        .is_some());
    let mut state = OblivionAiSystemState::default();
    let mut phys = make_phys();
    let mut npc = OblivionNpcAiState {
        form_id: id,
        cell_id: cell.0,
        pos,
        space: Some(fnv_nav::Space::Interior(cell.0)),
        ..Default::default()
    };
    npc.pos[0] += 50.;
    apply_authoritative_game_sync(
        &mut npc,
        Some(package),
        Some(OblivionPackageType::Wander),
        None,
        Some(cell.0),
        None,
        None,
    );
    npc.path_waypoints = vec![npc.pos];
    state.npcs.insert(id, npc);
    step_oblivion_ai_state(&mut state, 0.1);
    update_wander_seats(g, &mut state, &mut phys);
    assert_eq!(state.npcs[&id].wander.seat(), Some(seat));
    let mut usage = furn::Use::begin(seat, base, entry, 1.);
    assert_eq!(usage.advance(1.), Some(furn::UseEvent::GotOn));
    assert_eq!(usage.state(), furn::state::ON);
    g.dialogue = Some(fnv_game::dialogue::Conversation {
        actor: id,
        through: None,
        line: None,
        choices: vec![],
        topic_list: true,
        lines: 1,
        then: None,
        ending: false,
    });
    let npc = state.npcs.get_mut(&id).unwrap();
    wander::sync(g, npc);
    assert!(npc.wander.seat().is_none());
    g.dialogue = None;
    wander::sync(g, npc);
    npc.wander.arrive(id);
    update_wander_seats(g, &mut state, &mut phys);
    assert_eq!(state.npcs[&id].wander.seat(), Some(seat));
    g.set_furniture_use(
        FormId::PLAYER_REF,
        Some(fnv_game::game::FurnitureUse {
            reference: seat,
            marker_id: entry.marker_id,
            state: usage.state(),
        }),
    );
    update_wander_seats(g, &mut state, &mut phys);
    assert!(state.npcs[&id].wander.seat().is_none());
    assert!(usage.leave());
    g.set_furniture_use(FormId::PLAYER_REF, None);
    g.world.set_enabled(seat, false).unwrap();
    state.npcs.get_mut(&id).unwrap().wander.arrive(id);
    update_wander_seats(g, &mut state, &mut phys);
    assert_ne!(state.npcs[&id].wander.seat(), Some(seat));
}
#[test]
fn t89_urgent_orders_interrupt_wander() {
    for interrupt in 0..3 {
        let (mut state, id) = walker();
        step_oblivion_ai_state(&mut state, 0.1);
        let npc = state.npcs.get_mut(&id).unwrap();
        assert!(npc.wander.waiting(0.));
        match interrupt {
            0 => {
                npc.provoked = true;
                npc.confidence = 100;
            }
            1 => {
                npc.walk_up_greet_active = true;
                state.player_cell_id = npc.cell_id;
                state.player_space = npc.space;
            }
            _ => apply_authoritative_game_sync(
                npc,
                Some(FormId(111)),
                Some(OblivionPackageType::Travel),
                None,
                Some(123),
                Some([300., 0., 0.]),
                None,
            ),
        }
        step_oblivion_ai_state(&mut state, 0.1);
        assert!(!state.npcs.get_mut(&id).unwrap().wander.waiting(0.));
        if interrupt == 1 {
            assert_eq!(state.pending_walk_up_arrivals, vec![id]);
        }
    }
}

#[test]
fn t89_wander_uses_only_nearby_permitted_seats() {
    check_seats(false, false);
}

#[test]
fn t101_travel_admits_only_the_authored_usable_seat() {
    check_seats(true, false);
}

#[test]
fn t117_sleep_permissions_and_missing_target() {
    check_seats(true, true);
    check_seats(false, true);
}

fn check_seats(travel: bool, sleep: bool) {
    for (base, title, shift) in [(6100u32, "Seat", false), (9100, "Silla", true)] {
        for (radius, enabled, owned, expected) in [
            (150, true, false, true),
            (15, true, false, false),
            (150, false, false, false),
            (150, true, true, false),
        ] {
            let form = |n: u32| FormId((u32::from(shift) << 24) | (base + n));
            let raw = |n: u32| (base + n).to_le_bytes();
            let mut pos = sub(b"NAME", &raw(2));
            if owned {
                pos.extend(sub(b"XOWN", &raw(7)));
            }
            pos.extend(sub(
                b"DATA",
                &[60f32, 0., 0., 0., 0., 0.]
                    .into_iter()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>(),
            ));
            let markers = if sleep {
                0x8000_0000u32 | u32::from(enabled)
            } else if enabled {
                0x4000_0001u32
            } else {
                0x4000_0000u32
            };
            let furn = tes4_rec(
                b"FURN",
                base + 2,
                &[
                    sub(b"FULL", &cstr(title)),
                    sub(b"MNAM", &markers.to_le_bytes()),
                ]
                .concat(),
            );
            let actor = refr_rec(b"ACHR", base + 4, "Worker", base + 1, [0.; 3]);
            let seat = tes4_rec(b"REFR", base + 3, &pos);
            let cell = [
                tes4_rec(b"CELL", base, &sub(b"DATA", &[1])),
                tes4_grup(raw(0), 6, &tes4_grup(raw(0), 8, &[actor, seat].concat())),
            ]
            .concat();
            let where_to = if sleep && !travel {
                [
                    5u32.to_le_bytes(),
                    (if radius == 15 { 0u32 } else { 11u32 }).to_le_bytes(),
                    [0; 4],
                ]
                .concat()
            } else if travel {
                [
                    0u32.to_le_bytes(),
                    raw(if sleep && radius == 15 { 9 } else { 3 }),
                    [0; 4],
                ]
                .concat()
            } else {
                [2u32.to_le_bytes(), [0; 4], (radius as u32).to_le_bytes()].concat()
            };
            let pkg = tes4_rec(
                b"PACK",
                base + 5,
                &[
                    sub(
                        b"PKDT",
                        &[
                            0,
                            0,
                            0,
                            0,
                            if sleep {
                                4
                            } else if travel {
                                6
                            } else {
                                5
                            },
                            0,
                            0,
                            0,
                        ],
                    ),
                    sub(b"PLDT", &where_to),
                ]
                .concat(),
            );
            let mut plugins = vec![];
            if shift {
                plugins.push(tes4_plugin("Other.esm", &[]));
            }
            plugins.push(tes4_plugin(
                "Workshop.esm",
                &[
                    (b"CELL", cell),
                    (
                        b"NPC_",
                        [
                            tes4_rec(b"NPC_", base + 1, &sub(b"FULL", &cstr(title))),
                            tes4_rec(b"NPC_", base + 7, &sub(b"FULL", &cstr("Owner"))),
                        ]
                        .concat(),
                    ),
                    (b"FURN", furn),
                    (b"PACK", pkg),
                ],
            ));
            let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
            let g = &mut sc.rt.as_mut().unwrap().game;
            let mut npc = OblivionNpcAiState {
                form_id: form(4),
                cell_id: form(0).0,
                current_package: Some(if sleep {
                    OblivionPackageType::Sleep
                } else if travel {
                    OblivionPackageType::Travel
                } else {
                    OblivionPackageType::Wander
                }),
                package_target_ref: travel.then(|| form(if radius == 15 { 9 } else { 3 })),
                authoritative_package_id: Some(form(5)),
                ..Default::default()
            };
            wander::sync(g, &mut npc);
            npc.wander.arrive(form(4));
            let mut state = OblivionAiSystemState::default();
            state.npcs.insert(form(4), npc);
            update_wander_seats(g, &mut state, &mut make_phys());
            assert_eq!(
                state.npcs[&form(4)].wander.seat(),
                expected.then(|| form(3)),
                "radius={radius} enabled={enabled} owned={owned}"
            );
        }
    }
}

#[test]
fn t89_long_unlocked_entrance_still_beats_near_locked_exit() {
    use fnv_nav::{
        graph::{DoorEdge, DoorLock},
        pathgrid::PathGrids,
        NavGraph, PathParams, Place, Space,
    };
    let mut grid = PathGrids::default();
    let mut nav = NavGraph::default();
    let point = |id, x| Place {
        space: Space::Interior(id),
        pos: [x, 0., 0.],
    };
    let origin = point(601, 0.);
    let goal = point(607, 0.);
    let mut link = |from: Place, to: Place, id| {
        grid.connect(
            from,
            to,
            DoorEdge {
                door: id,
                to_door: id + 100,
                arrival: to.pos,
                door_at: Some(from.pos),
                arrival_heading: 0.,
                to: 0,
            },
        )
    };
    link(point(601, 20.), goal, 81);
    link(point(601, 200.), point(603, 0.), 82);
    link(point(603, 60.), goal, 83);
    nav.set_door_lock(
        81,
        Some(DoorLock {
            level: 80,
            key: None,
        }),
    );
    let params = PathParams {
        open_locked: true,
        ..Default::default()
    };
    let route = |n: &NavGraph, p: &PathParams| {
        crate::navmesh::find_portal_chain(&grid, n, origin, goal, p).unwrap()[0]
            .1
            .door
    };
    assert_eq!(route(&nav, &params), 82);
    nav.set_door_lock(
        83,
        Some(DoorLock {
            level: 50,
            key: Some(555),
        }),
    );
    assert_eq!(route(&nav, &params), 81);
    let keys = PathParams {
        keys: vec![555],
        ..params
    };
    assert_eq!(route(&nav, &keys), 82);
}
#[test]
fn t89_remote_trips() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let plugins = [fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let schema = fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let mut nav = fnv_nav::NavGraph::default();
    let grid = fnv_nav::pathgrid::PathGrids::load(&lo, &schema, &index, &mut nav);
    let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    crate::resident_schedule::sync_portal_locks(g, &grid, &mut nav, 0, &mut None);
    for (id, goal) in [(0x1fc5f, 228621), (0x15300, 592577), (0x7b2d, 176541)] {
        let r = g.world.placed.get(FormId(id)).unwrap();
        let at = fnv_nav::Place {
            space: fnv_nav::Space::Interior(r.cell.unwrap().0),
            pos: r.pos,
        };
        let target = fnv_nav::Place {
            space: fnv_nav::Space::Interior(goal),
            pos: r.pos,
        };
        let mut params = fnv_nav::PathParams {
            open_locked: true,
            ..Default::default()
        };
        // Refusing each available first door eventually disconnects
        // the destination. No full-world traversal is necessary to prove it.
        let mut exhausted = false;
        for attempt in 0..3 {
            let (out, n) =
                crate::navmesh::find_portal_chain_with_stats(&grid, &nav, at, target, &params);
            let Some(path) = out else {
                assert!(attempt > 0 && n <= 64);
                exhausted = true;
                break;
            };
            assert!(!params.refused_doors.contains(&path[0].1.door));
            assert_eq!(path.last().unwrap().0, target.space);
            params.refused_doors.push(path[0].1.door);
        }
        assert!(exhausted);
    }
}

#[test]
fn t101_installed_travel_chair() {
    use fnv_actor::furniture as furn;
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let plugins = [fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let schema = fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap();
    let data =
        nvf_assets::data::GameData::open_for_plugins(&dir, &["Oblivion.esm"], &schemas.join("nif"))
            .unwrap();
    let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    let id = FormId(0x36276);
    let seat = FormId(0x3dc6f);
    let package = FormId(0x36369);
    let cell = g.cell_of(seat).unwrap();
    let p = g.world.placed.get(seat).unwrap();
    let base = p.base;
    let pos = p.pos;
    assert_eq!(g.cell_of(seat), Some(cell));
    assert_eq!(
        g.package_def(&package).unwrap().ty,
        fnv_game::package::PackageType::Travel
    );
    let record = furn::furniture(&lo, &schema, &mut Default::default())
        .into_iter()
        .find(|f| f.id == base)
        .unwrap();
    assert!(record.sit());
    let bytes = data.read(record.model.as_deref().unwrap()).unwrap();
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&data.schema)).unwrap();
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &data.schema);
    let markers = furn::markers(&file, &dec);
    let points = furn::entry_points(&markers, pos, p.rot[2], 1.);
    let entry = furn::nearest_entry(&points, pos, |m| record.marker_enabled(m.index)).unwrap();
    let tree = furn::UseIdles::build(&fnv_actor::idle::Idles::build(&lo, &schema), &lo);
    let who = furn::User {
        state: furn::state::GETTING_ON,
        marker_id: entry.marker_id,
        furniture_ref: seat,
        furniture_base: base,
        actor_base: g.world.placed.get(id).unwrap().base,
        first_person: false,
        female: true,
        child: false,
        alerted: false,
        attacked: false,
        random_percent: 50,
    };

    assert!(tree.pick(&who).is_some());
    assert!(tree
        .pick(&furn::User {
            state: furn::state::LOOP,
            ..who
        })
        .is_some());
    let mut state = OblivionAiSystemState::default();
    let mut phys = make_phys();
    let mut npc = OblivionNpcAiState {
        form_id: id,
        cell_id: cell.0,
        pos,
        space: Some(fnv_nav::Space::Interior(cell.0)),
        ..Default::default()
    };
    npc.pos[0] += 50.;
    apply_authoritative_game_sync(
        &mut npc,
        Some(package),
        Some(OblivionPackageType::Travel),
        Some(seat),
        Some(cell.0),
        Some(pos),
        None,
    );
    npc.path_waypoints = vec![npc.pos];
    state.npcs.insert(id, npc);
    step_oblivion_ai_state(&mut state, 0.1);
    update_wander_seats(g, &mut state, &mut phys);
    assert_eq!(state.npcs[&id].wander.seat(), Some(seat));
    let mut usage = furn::Use::begin(seat, base, entry, 1.);
    assert_eq!(usage.advance(1.), Some(furn::UseEvent::GotOn));
    assert_eq!(usage.state(), furn::state::ON);
}

#[test]
fn t101_overridden_idle_tree() {
    for (id, label) in [(3200u32, "Relever"), (7900, "Lever")] {
        let node = |id: u32, parent: u32, section: u8| {
            tes4_rec(
                b"IDLE",
                id,
                &[
                    sub(b"MODL", &cstr(&format!("Creatures\\{label}\\motion.kf"))),
                    sub(b"ANAM", &[section]),
                    sub(b"DATA", &[parent.to_le_bytes(), [0; 4]].concat()),
                ]
                .concat(),
            )
        };
        let base = tes4_plugin(
            "Posture.esm",
            &[(b"IDLE", [node(id, 0, 4), node(id + 1, id, 4)].concat())],
        );
        let mut patch = tes4_rec(
            b"TES4",
            0,
            &[
                sub(b"HEDR", &[1f32.to_le_bytes().as_slice(), &[0; 8]].concat()),
                sub(b"MAST", &cstr("Posture.esm")),
                sub(b"DATA", &[0; 8]),
            ]
            .concat(),
        );
        patch.extend(tes4_grup(*b"IDLE", 0, &node(id + 1, 0, 0)));
        let patch = fnv_esm::Plugin::parse(&patch, "Correction.esp".into()).unwrap();
        let plugins = [base, patch];
        for count in [1, 2] {
            let mut sc = nvf_play::script::ScriptState::over_plugins(&plugins[..count]);
            let g = &mut sc.rt.as_mut().unwrap().game;
            let leaf = g.idle_def(FormId(id + 1)).unwrap();
            assert_eq!(leaf.parent, (count == 1).then_some(FormId(id)));
            assert_eq!(leaf.section, if count == 1 { 4 } else { 0 });
            assert!(g.idle_def(FormId(id + 2)).is_none());
        }
    }
}

#[test]
fn t117_installed_sleep() {
    use fnv_actor::furniture as furn;
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let plugins = Box::leak(Box::new([
        fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let data =
        nvf_assets::data::GameData::open_for_plugins(&dir, &["Oblivion.esm"], &schemas.join("nif"))
            .unwrap();
    let mut sc = nvf_play::script::ScriptState::over_plugins(plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    let id = FormId(0x2c0c7);
    let seat = FormId(0x4f61b);
    let package = FormId(0x4f621);
    let cell = g.cell_of(seat).unwrap();
    let p = g.world.placed.get(seat).unwrap();
    let base = p.base;
    let pos = p.pos;
    assert_eq!(g.cell_of(seat), Some(cell));
    assert_eq!(
        g.package_def(&package).unwrap().ty,
        fnv_game::package::PackageType::Sleep
    );
    let record = furn::furniture(lo, schema, &mut Default::default())
        .into_iter()
        .find(|f| f.id == base)
        .unwrap();
    assert!(record.sleep());
    let bytes = data.read(record.model.as_deref().unwrap()).unwrap();
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&data.schema)).unwrap();
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &data.schema);
    let markers = furn::markers(&file, &dec);
    let points = furn::entry_points(&markers, pos, p.rot[2], 1.);
    let entry = furn::nearest_entry(&points, pos, |m| record.marker_enabled(m.index)).unwrap();
    let tree = furn::UseIdles::build(&fnv_actor::idle::Idles::build(lo, schema), lo);
    let who = furn::User {
        state: furn::state::GETTING_ON,
        marker_id: entry.marker_id,
        furniture_ref: seat,
        furniture_base: base,
        actor_base: g.world.placed.get(id).unwrap().base,
        first_person: false,
        female: false,
        child: false,
        alerted: false,
        attacked: false,
        random_percent: 50,
    };

    assert!(tree.pick(&who).is_some());
    assert!(tree
        .pick(&furn::User {
            state: furn::state::LOOP,
            ..who
        })
        .is_some());
    let mut state = OblivionAiSystemState::default();
    let mut phys = make_phys();
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let play = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 60,
        interior: Some(cell.0),
        eye: pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    phys.reset(nvf_play::phys::cells::Space::Interior(cell.0));
    phys.load(
        &nvf_play::phys::LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&data),
        },
        nvf_play::phys::cells::PhysCell::Interior(cell.0),
    );
    phys.world.update_queries();
    let mut npc = OblivionNpcAiState {
        form_id: id,
        cell_id: cell.0,
        pos,
        space: Some(fnv_nav::Space::Interior(cell.0)),
        ..Default::default()
    };
    g.world.set_enabled(id, true).unwrap();
    apply_authoritative_game_sync(
        &mut npc,
        Some(package),
        Some(OblivionPackageType::Sleep),
        Some(seat),
        Some(cell.0),
        Some(pos),
        None,
    );
    npc.path_waypoints = vec![npc.pos];
    state.npcs.insert(id, npc);
    step_oblivion_ai_state(&mut state, 0.1);
    update_wander_seats(g, &mut state, &mut phys);
    assert_eq!(state.npcs[&id].wander.seat(), Some(seat));
    let mut usage = furn::Use::begin(seat, base, entry, 1.);
    assert_eq!(usage.advance(1.), Some(furn::UseEvent::GotOn));
    assert_eq!(usage.state(), furn::state::ON);
    assert!(usage.is_bed());
    nvf_play::furniture::set_use(
        &mut sc,
        id.0,
        Some((seat.0, entry.marker_id, usage.state())),
    );
    let sleeping = |sc: &mut nvf_play::script::ScriptState| {
        use fnv_game::cond::{Cmp, Condition, Operand, RunOn};
        let check = Condition {
            cmp: Cmp::Eq,
            or: false,
            run_on: RunOn::Subject,
            function: furn::func::GET_SLEEPING,
            params: vec![],
            rhs: Operand::Value(3.),
        };
        sc.rt
            .as_mut()
            .unwrap()
            .game
            .eval_conditions(&[check], Some(id), None, "bed use")[0]
            .value
    };
    assert_eq!(sleeping(&mut sc), 3.);
    let g = &sc.rt.as_ref().unwrap().game;
    state.npcs.get_mut(&id).unwrap().current_package = None;
    update_wander_seats(g, &mut state, &mut phys);
    assert_eq!(state.npcs[&id].wander.seat(), None);
    nvf_play::furniture::set_use(&mut sc, id.0, None);
    assert_eq!(sleeping(&mut sc), 0.);
}
