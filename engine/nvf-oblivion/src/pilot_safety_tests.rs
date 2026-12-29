use super::*;
use nvf_play::phys::PhysState;
#[test]
fn combat_input_hierarchy_is_unambiguous() {
    use bevy::ecs::schedule::{LogLevel, ScheduleBuildSettings};
    let mut app = App::new();
    app.add_plugins((
        nvf_play::player::PlayerPlugin,
        crate::oblivion_combat::OblivionCombatPlugin,
    ));
    app.world_mut().schedule_scope(Update, |world, schedule| {
        schedule.set_build_settings(ScheduleBuildSettings {
            hierarchy_detection: LogLevel::Error,
            ..schedule.get_build_settings()
        });
        if let Err(e) = schedule.initialize(world) {
            panic!("{}", e.to_string(schedule.graph(), world));
        }
    });
}
fn scene() -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.player = Some(phys.world.add_character(0, Default::default(), [0., 0., 3.]));
    phys
}
#[test]
fn short_chord_cannot_cross_a_wall() {
    let mut phys = scene();
    assert!(phys.world.add_static_box(1, [0., 0., -5.], [150., 150., 5.]));
    assert!(phys.world.add_static_box(2, [3., 0., 60.], [0.5, 50., 60.]));
    phys.world.update_queries();
    assert!(!safe_walk(&mut phys, [0., 0., 3.], [6., 0., 3.]));
}
#[test]
fn checked_recovery_retains_cursor_and_rechecks_geometry() {
    let mut phys = scene();
    let feet = [0., 0., 3.];
    let end = [160., 0., 3.];
    let follower = fnv_nav::Follower::new(straight(feet, end));
    let cursor = follower.next;
    assert!(!safe_walk(&mut phys, feet, end));
    assert!(phys.world.add_static_box(1, [80., 0., -8.], [160., 80., 8.]));
    phys.world.update_queries();
    assert!(safe_walk(&mut phys, feet, end));
    assert!(recovery_goal(&mut phys, &follower, feet, 200.).is_some());
    for (at, half) in [
        ([40., 0., 60.], [1., 100., 60.]),
        ([40., 19., 50.], [0.5, 0.5, 50.]),
        ([40., 0., 74.], [10., 50., 4.]),
    ] {
        assert!(phys.world.add_static_box(2, at, half));
        phys.world.update_queries();
        assert!(!safe_walk(&mut phys, feet, end));
        assert!(recovery_goal(&mut phys, &follower, feet, 200.).is_none());
        assert_eq!(cursor, follower.next);
        assert!(phys.world.remove_ref(2));
        phys.world.update_queries();
        assert!(safe_walk(&mut phys, feet, end));
    }
    assert!(phys.world.remove_ref(1));
    for (id, x, z) in [(3, 0., -8.), (4, 160., -8.), (5, 80., -108.)] {
        assert!(phys.world.add_static_box(id, [x, 0., z], [48., 80., 8.]));
    }
    phys.world.update_queries();
    assert!(!safe_walk(&mut phys, feet, end));
    assert!(!safe_walk(&mut phys, feet, [80., 0., -97.]));
}

#[test]
fn trigger_uses_supported_overlap_and_latches_only_its_player() {
    use nvf_play::script_events::{Capsule, TriggerKind, TriggerShape};
    let mut phys = scene();
    let feet = [0., 0., 3.];
    assert!(phys.world.add_static_box(1, [80., 0., -8.], [160., 130., 8.]));
    assert!(phys.world.add_static_box(2, [152., 0., 50.], [22., 25., 50.]));
    phys.world.update_queries();
    let shape = TriggerShape {
        pos: [150., 0., 40.],
        rot: [0., -1., 0., 1., 0., 0., 0., 0., 1.],
        scale: 1.2,
        kind: TriggerKind::Box {
            half_extents: [80., 2., 12.],
        },
    };
    let at = trigger_goal(&mut phys, Space::Interior(42), feet, &[shape]).unwrap();
    assert!(shape.touches(&Capsule {
        feet: at,
        radius: 22.,
        height: 100.
    }));
    assert!(at[1].abs() > 25.);
    let id = FormId(41);
    let mut latch = TriggerContact {
        target: Some(id),
        entered: false,
    };
    latch.observe(&[(FormId(44), FormId::PLAYER_REF), (id, FormId(42))].into());
    assert!(!latch.entered);
    assert_eq!(latch.goal_radius(2., false), 2.);
    assert_eq!(TriggerContact::default().goal_radius(2., false), 24.);
    latch.observe(&[(id, FormId::PLAYER_REF)].into());
    latch.observe(&Default::default());
    assert!(latch.entered);
    assert!(!TriggerContact::default().entered);
}

#[test]
fn switch_pose_requires_a_supported_connection() {
    let mut phys = scene();
    assert!(phys.world.add_static_box(1, [160., 0., -6.], [230., 140., 6.]));
    assert!(phys.world.add_static_box(2, [70., 0., 80.], [1., 200., 80.]));
    phys.world.update_queries();
    let find = |p: &mut PhysState| {
        switch_pose(p, Space::Interior(72), [0., 0., 3.], [300., 0., 55.], |_, at| {
            at[0] > 150.
        })
    };
    assert_eq!(find(&mut phys), None);
    assert!(phys.world.remove_ref(2));
    phys.world.update_queries();
    assert!(find(&mut phys).is_some());
}

use nvf_play::script::ScriptState;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec(sig: &[u8; 4], id: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_top(label: &[u8; 4], body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr_len = if tes4 { 20 } else { 24 };
    let mut out = Vec::new();
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    body.extend_from_slice(&sub(b"HEDR", &hedr));
    for m in masters {
        let mut s = m.as_bytes().to_vec();
        s.push(0);
        body.extend_from_slice(&sub(b"MAST", &s));
        body.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
    }
    let flags = u32::from(masters.is_empty());
    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&body);
    out
}

fn group(id: u32, kind: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let mut bytes = grup_top(&id.to_le_bytes(), body, tes4);
    bytes[12..16].copy_from_slice(&kind.to_le_bytes());
    bytes
}
fn fixture(tes4: bool, offset: u32, label: &str, patch: bool) -> ScriptState {
    fixture_in_order(tes4, offset, label, patch, false)
}

fn fixture_in_order(tes4: bool, offset: u32, label: &str, patch: bool, prefix: bool) -> ScriptState {
    let plugin = |override_lock: bool| {
        let mut bytes = if override_lock {
            header(tes4, &["Studio.esm"])
        } else {
            header(tes4, &[])
        };
        let mut placed = Vec::new();
        if !override_lock {
            for (sig, id) in [(b"DOOR", 1), (b"KEYM", 2), (b"NPC_", 3)] {
                let mut body = sub(b"EDID", format!("{label}{id}\0").as_bytes());
                if id == 3 && tes4 {
                    body.extend(sub(b"AIDT", &[0, 60, 50, 30, 0, 0, 0, 0, 0, 0, 0, 0]));
                }
                bytes.extend(grup_top(sig, &rec(sig, offset + id, &body, tes4), tes4));
            }
            bytes.extend(grup_top(
                b"NPC_",
                &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Walker\0"), tes4),
                tes4,
            ));
            for id in [5, 6] {
                placed.extend(rec(
                    b"ACHR",
                    offset + id,
                    &[sub(b"NAME", &(offset + 3).to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
                    tes4,
                ));
            }
        }
        let mut body = sub(b"NAME", &(offset + 1).to_le_bytes());
        if tes4 && !override_lock {
            let mut lock = [0; 12];
            lock[0] = 100;
            lock[4..8].copy_from_slice(&(offset + 2).to_le_bytes());
            body.extend(sub(b"XLOC", &lock));
        }
        body.extend(sub(b"DATA", &[0; 24]));
        placed.extend(rec(b"REFR", offset + 4, &body, tes4));
        if !override_lock {
            let mut side = sub(b"NAME", &(offset + 1).to_le_bytes());
            side.extend(sub(b"DATA", &[0; 24]));
            placed.extend(rec(b"REFR", offset + 8, &side, tes4));
        }
        let cell = offset + 7;
        let mut content = rec(b"CELL", cell, &sub(b"EDID", b"Interior\0"), tes4);
        content.extend(group(cell, 6, &group(cell, 8, &placed, tes4), tes4));
        bytes.extend(grup_top(b"CELL", &content, tes4));
        fnv_esm::Plugin::parse(&bytes, if override_lock { "Patch.esp" } else { "Studio.esm" }.into()).unwrap()
    };
    let mut list = Vec::new();
    if prefix {
        list.push(fnv_esm::Plugin::parse(&header(tes4, &[]), "Earlier.esm".into()).unwrap());
    }
    list.push(plugin(false));
    if patch {
        list.push(plugin(true));
    }
    ScriptState::over_plugins(&list)
}

#[test]
fn key_override_remap_missing_and_cold_restore() {
    for (base, label) in [(3000, "Foyer"), (7500, "Puerta")] {
        let mut state = fixture(true, base, label, false);
        let game = &mut state.rt.as_mut().unwrap().game;
        let door = base + 4;
        let openable = |g: &Game<'_>| collect_openable_doors_from_refs(g, [door, base + 99]);
        assert!(script_locked_without_key(game, door));
        assert!(openable(game).is_empty());
        game.world.add_item(FormId::PLAYER_REF, FormId(base + 2), 1).unwrap();
        assert_eq!(openable(game), [door]);
        assert!(!script_locked_without_key(game, door));
        let snap = game.snapshot();
        let restored = Game::restore(
            game.data,
            fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap(),
            Default::default(),
            &snap,
        )
        .unwrap();
        assert_eq!(openable(&restored), [door]);
        game.world.set_player_ignores_keys(true);
        assert!(openable(game).is_empty());
        let mut patched = fixture(true, base, label, true);
        let g = &mut patched.rt.as_mut().unwrap().game;
        assert_eq!(openable(g), [door]);
        g.world.set_enabled(FormId(door), false).unwrap();
        assert!(openable(g).is_empty());
    }
}

#[test]
fn meter_filters_before_max_and_preserves_fallout_sight() {
    let mut state = fixture(true, 4500, "Observer", false);
    let g = &mut state.rt.as_mut().unwrap().game;
    let (friend, foe) = (FormId(4505), FormId(4506));
    assert!(!threat_eligible(g, friend));
    let combat = |target| fnv_game::awareness::Awareness {
        state: fnv_game::awareness::State::Combat,
        fighting: Some(target),
        ..Default::default()
    };
    g.awareness.actors.insert(friend, combat(foe));
    g.awareness.actors.insert(foe, combat(FormId::PLAYER_REF));
    let top = [(friend, 95), (foe, 12)]
        .into_iter()
        .filter(|(id, _)| threat_eligible(g, *id))
        .max_by_key(|(_, score)| *score);
    assert_eq!(top, Some((foe, 12)));
    g.awareness.actors.get_mut(&foe).unwrap().state = fnv_game::awareness::State::Lost;
    assert!(!threat_eligible(g, foe));
    g.awareness.actors.insert(foe, combat(FormId::PLAYER_REF));
    g.extra.entry(foe).or_default().ghost = true;
    assert!(!threat_eligible(g, foe));
    g.extra.entry(foe).or_default().ghost = false;
    g.world.set_enabled(foe, false).unwrap();
    assert!(!threat_eligible(g, foe));
    let mut fallout = fixture(false, 4500, "Observer", false);
    let f = &mut fallout.rt.as_mut().unwrap().game;
    assert!(!f.is_oblivion());
    assert!(threat_eligible(f, friend));
    assert!(collect_openable_doors_from_refs(f, [4504]).is_empty());
}

fn straight(feet: [f32; 3], end: [f32; 3]) -> fnv_nav::Path {
    fnv_nav::Path {
        legs: vec![fnv_nav::Leg {
            space: Space::Interior(10),
            points: vec![feet, end],
            door: None,
            door_stops: vec![],
            hops: vec![],
            corridor: vec![],
        }],
        length: 160.,
        expanded: 0,
        start_snap: 0.,
        goal_snap: 0.,
    }
}

#[test]
fn approaching_a_hinge_stops_before_its_solid_surface() {
    let state = fixture(true, 5100, "Arco", false);
    let g = &state.rt.as_ref().unwrap().game;
    let mut phys = scene();
    assert!(phys.world.add_static_box(1, [80., 0., -8.], [160., 80., 8.]));
    assert!(phys.world.add_static_box(5104, [90., 0., 60.], [2., 80., 60.]));
    phys.world.update_queries();
    let feet = [0., 0., 3.];
    let mut path = straight(feet, [160., 0., 3.]);
    assert!(add_hinge_stop(&mut path, &g.world, &mut phys, &[]));
    let leg = &path.legs[0];
    assert_eq!(leg.door_stops.len(), 1);
    let stop = leg.door_stops[0];
    assert_eq!(stop.door, 5104);
    let at = leg.points[stop.point];
    assert!(at[0] > 0. && at[0] < 88.);
    let mut f = fnv_nav::Follower::new(path);
    assert!(matches!(f.steer(at), fnv_nav::Steer::OpenDoor { door: 5104, .. }));
    assert!(recovery_goal(&mut phys, &f, at, 200.).is_none());
}

#[test]
fn falling_does_not_advance_a_walk() {
    let mut phys = scene();
    phys.player.as_mut().unwrap().set_velocity([0., 0., -40.]);
    let mut intent = nvf_play::player::MoveIntent {
        forward: 1.,
        right: 1.,
        ..default()
    };
    constrain_intent(&mut phys, [0., 0., 30.], 0., &mut intent);
    assert_eq!((intent.forward, intent.right), (0., 0.));
}

#[test]
fn forced_search_cannot_clear_a_portal_denial() {
    let mut state = fixture(true, 6300, "Arc", false);
    let g = &mut state.rt.as_mut().unwrap().game;
    let door = 6304;
    let nav = fnv_nav::NavGraph::default();
    let mut grid = fnv_nav::pathgrid::PathGrids::default();
    let from = Place {
        space: Space::Interior(40),
        pos: [0.; 3],
    };
    let goal = Place {
        space: Space::Interior(41),
        pos: [60., 0., 0.],
    };
    grid.connect(
        from,
        goal,
        fnv_nav::graph::DoorEdge {
            door,
            to_door: 6309,
            arrival: goal.pos,
            arrival_heading: 0.,
            to: 0,
            door_at: Some(from.pos),
        },
    );
    for destination in [from, goal] {
        let mut params = fnv_nav::PathParams::default();
        exclude_unusable_oblivion_doors(&grid, &nav, g, from, destination, &[(6301, door)], &mut params);
        params.open_locked = true;
        assert_eq!(grid.portals(&params, &nav).count(), 0);
    }
    g.world.add_item(FormId::PLAYER_REF, FormId(6302), 1).unwrap();
    let mut params = fnv_nav::PathParams::default();
    exclude_unusable_oblivion_doors(&grid, &nav, g, from, goal, &[], &mut params);
    assert_eq!(grid.portals(&params, &nav).count(), 1);
}

#[test]
fn load_order_shift_preserves_door_key_and_override_relationships() {
    for patch in [false, true] {
        let state = fixture_in_order(true, 8200, "Abertura", patch, true);
        let game = &state.rt.as_ref().unwrap().game;
        let door = FormId((1 << 24) + 8204);
        assert!(game.world.placed.get(FormId(8204)).is_none());
        assert_eq!(requires_missing_key(game, door.0), !patch);
        if !patch {
            assert_eq!(game.world.lock_of(door).unwrap().key, Some(FormId((1 << 24) + 8202)));
        }
        assert_eq!(
            collect_openable_doors_from_refs(game, [door.0]).len(),
            usize::from(patch)
        );
    }
}

#[test]
fn ramp_and_staircase_ascend_and_descend_pass_safe_walk_and_constrain_intent() {
    // 1. Legal 30-degree ramp (slope cos = 0.866 >= cos(45 deg) = 0.707).
    let mut ramp_phys = scene();
    let slope = 30.0_f32.to_radians();
    let len = 200.0_f32;
    let z_top = len * slope.tan();
    let verts = [
        [-40.0, -80.0, 0.0],
        [0.0, -80.0, 0.0],
        [len, -80.0, z_top],
        [len + 40.0, -80.0, z_top],
        [len + 40.0, 80.0, z_top],
        [len, 80.0, z_top],
        [0.0, 80.0, 0.0],
        [-40.0, 80.0, 0.0],
    ];
    let tris = [
        [0, 1, 6], [0, 6, 7],
        [1, 2, 5], [1, 5, 6],
        [2, 3, 4], [2, 4, 5],
    ];
    assert!(ramp_phys.world.add_static_trimesh(10, &verts, &tris));
    ramp_phys.world.update_queries();
    let lo = supported(&mut ramp_phys, [20.0, 0.0, 20.0], 24.0, 40.0).expect("ramp low support");
    let hi = supported(&mut ramp_phys, [180.0, 0.0, z_top], 24.0, 40.0).expect("ramp high support");
    assert!(safe_walk(&mut ramp_phys, lo, hi), "ascending 30-deg ramp must pass safe_walk");
    assert!(safe_walk(&mut ramp_phys, hi, lo), "descending 30-deg ramp must pass safe_walk");
    let mut up_intent = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut ramp_phys, lo, std::f32::consts::FRAC_PI_2, &mut up_intent);
    assert_eq!(up_intent.forward, 1.0, "ascending 30-deg ramp must keep forward intent");
    let mut down_intent = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut ramp_phys, hi, -std::f32::consts::FRAC_PI_2, &mut down_intent);
    assert_eq!(down_intent.forward, 1.0, "descending 30-deg ramp must keep forward intent");

    // 2. Legal staircase (20u rise <= 34u stair_step_height, 40u tread depth).
    let mut stair_phys = scene();
    for i in 0..5u32 {
        let top_z = (i as f32) * 20.0;
        let x0 = (i as f32) * 40.0;
        assert!(stair_phys.world.add_static_box(20 + i, [x0 + 20.0, 0.0, top_z - 10.0], [20.0, 80.0, 10.0]));
    }
    stair_phys.world.update_queries();
    let s_lo = supported(&mut stair_phys, [20.0, 0.0, 1.0], 24.0, 24.0).expect("stair bottom");
    let s_hi = supported(&mut stair_phys, [180.0, 0.0, 81.0], 24.0, 24.0).expect("stair top");
    assert!(safe_walk(&mut stair_phys, s_lo, s_hi), "ascending staircase must pass safe_walk");
    assert!(safe_walk(&mut stair_phys, s_hi, s_lo), "descending staircase must pass safe_walk");
    let mut stair_up = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut stair_phys, [30.0, 0.0, s_lo[2]], std::f32::consts::FRAC_PI_2, &mut stair_up);
    assert_eq!(stair_up.forward, 1.0, "ascending staircase must keep forward intent");
    let mut stair_down = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut stair_phys, [170.0, 0.0, s_hi[2]], -std::f32::consts::FRAC_PI_2, &mut stair_down);
    assert_eq!(stair_down.forward, 1.0, "descending staircase must keep forward intent");
}

#[test]
fn constrain_intent_preserves_wall_slide_door_approach_and_unstick_jump() {
    let mut phys = scene();
    assert!(phys.world.add_static_box(1, [0.0, 0.0, -5.0], [200.0, 200.0, 5.0]));
    // Solid wall / closed door 28u ahead along +X (radius=22 -> only 6u clearance).
    assert!(phys.world.add_static_box(2, [30.0, 0.0, 60.0], [2.0, 120.0, 60.0]));
    phys.world.update_queries();
    // Approaching door / wall squarely + unstick jump.
    let mut door_intent = nvf_play::player::MoveIntent {
        forward: 1.0,
        right: 0.0,
        jump: true,
        ..default()
    };
    constrain_intent(&mut phys, [0.0, 0.0, 0.5], std::f32::consts::FRAC_PI_2, &mut door_intent);
    assert_eq!(door_intent.forward, 1.0, "door approach on supported ground must not freeze");
    assert!(door_intent.jump, "unstick jump on grounded wall approach must not be cleared");
    // Angled corridor wall-slide (+X and +Y).
    let mut slide_intent = nvf_play::player::MoveIntent {
        forward: 1.0,
        right: 0.6,
        jump: false,
        ..default()
    };
    constrain_intent(&mut phys, [0.0, 0.0, 0.5], std::f32::consts::FRAC_PI_4, &mut slide_intent);
    assert_eq!((slide_intent.forward, slide_intent.right), (1.0, 0.6), "angled wall-slide must keep intent");
}

#[test]
fn constrain_intent_stops_at_cliff_edge() {
    let mut phys = scene();
    // Floor ends at x = 10; open void beyond.
    assert!(phys.world.add_static_box(1, [-40.0, 0.0, -5.0], [50.0, 80.0, 5.0]));
    phys.world.update_queries();
    let mut cliff_intent = nvf_play::player::MoveIntent {
        forward: 1.0,
        right: 0.0,
        ..default()
    };
    constrain_intent(&mut phys, [0.0, 0.0, 0.5], std::f32::consts::FRAC_PI_2, &mut cliff_intent);
    assert_eq!((cliff_intent.forward, cliff_intent.right), (0.0, 0.0), "stepping off cliff into void must stop");
}

#[test]
fn parent_activate_only_and_activation_refused_doors_excluded() {
    let mut state = fixture(true, 9100, "Gate", true);
    let game = &mut state.rt.as_mut().unwrap().game;
    let door = FormId(9104);
    assert_eq!(collect_openable_doors_from_refs(game, [door.0]), [door.0]);

    // 1. Mark the winning placed door as destroyed (`activation_refused`).
    game.extra.entry(door).or_default().destroyed = true;
    assert!(game.activation_refused(door));
    assert!(collect_openable_doors_from_refs(game, [door.0]).is_empty());
    game.extra.entry(door).or_default().destroyed = false;
    assert_eq!(collect_openable_doors_from_refs(game, [door.0]), [door.0]);

    // 2. Build a synthetic TES4 plugin with `XAPD = 0x01` (Parent Activate Only) on the door.
    let mut bytes = header(true, &[]);
    let dbody = sub(b"EDID", b"ParentGate\0");
    bytes.extend(grup_top(b"DOOR", &rec(b"DOOR", 9201, &dbody, true), true));
    let mut rbody = sub(b"NAME", &9201u32.to_le_bytes());
    rbody.extend(sub(b"XAPD", &[0x01]));
    rbody.extend(sub(b"DATA", &[0; 24]));
    let placed = rec(b"REFR", 9204, &rbody, true);
    let mut cell = rec(b"CELL", 9207, &sub(b"EDID", b"GateCell\0"), true);
    cell.extend(group(9207, 6, &group(9207, 8, &placed, true), true));
    bytes.extend(grup_top(b"CELL", &cell, true));
    let p = fnv_esm::Plugin::parse(&bytes, "ParentGate.esm".into()).unwrap();
    let st = ScriptState::over_plugins(&[p]);
    let g = &st.rt.as_ref().unwrap().game;
    assert!(g.parent_activate_only(FormId(9204)), "fixture must decode XAPD Parent Activate Only");
    assert!(
        collect_openable_doors_from_refs(g, [9204]).is_empty(),
        "parent_activate_only door must NOT be admitted as openable"
    );
}

#[test]
fn trigger_contact_seeds_pre_inside_player() {
    let mut state = fixture(true, 9300, "Trig", false);
    let rt = state.rt.as_mut().unwrap();
    let trig = FormId(9309);
    rt.triggers.inside.insert((trig, FormId::PLAYER_REF));
    let c = TriggerContact::for_move(rt, trig);
    assert_eq!(c.target, Some(trig));
    assert!(c.entered);
}

#[test]
fn wall_slide_checks_floor_along_reachable_tangent() {
    for floor_end in [100., 10.] {
        let mut phys = scene();
        assert!(phys
            .world
            .add_static_box(1, [0., floor_end - 100., -5.], [100., 100., 5.]));
        assert!(phys.world.add_static_box(2, [25., 0., 70.], [2., 150., 70.]));
        phys.world.update_queries();
        let mut intent = nvf_play::player::MoveIntent {
            forward: 1.,
            right: 0.2,
            jump: true,
            ..default()
        };
        constrain_intent(&mut phys, [0., 0., 0.5], 0., &mut intent);
        if floor_end > 50. {
            assert_eq!((intent.forward, intent.right, intent.jump), (1., 0.2, true));
        } else {
            assert_eq!((intent.forward, intent.right), (0., 0.));
        }
    }
}

#[test]
fn endpoint_requires_support_under_the_center() {
    let mut phys = scene();
    assert!(phys.world.add_static_box(1, [-60., 0., -5.], [60., 100., 5.]));
    phys.world.update_queries();
    assert!(safe_walk(&mut phys, [-50., 0., 0.5], [-2., 0., 0.5]));
    assert!(!safe_walk(&mut phys, [-50., 0., 0.5], [3., 0., 0.5]));
}

#[test]
fn ceiling_limits_probe_lift_but_not_legal_walks() {
    for extra in [8., -4.] {
        let mut phys = scene();
        let height = phys.player.as_ref().unwrap().params.height;
        assert!(phys.world.add_static_box(1, [0., 0., -4.], [180., 90., 4.]));
        assert!(phys
            .world
            .add_static_box(2, [0., 0., height + extra + 5.], [180., 90., 5.]));
        phys.world.update_queries();
        assert_eq!(
            safe_walk(&mut phys, [-40., 0., 0.5], [40., 0., 0.5]),
            extra > 0.,
            "extra={extra}"
        );
    }
}

#[test]
fn slope_boundaries_and_steep_neighbor() {
    for angle in [25_f32, 35., 60.] {
        let mut phys = scene();
        let rise = angle.to_radians().tan() * 200.;
        let verts = [[0., -100., 0.], [200., -100., rise], [200., 100., rise], [0., 100., 0.]];
        assert!(phys.world.add_static_trimesh(9, &verts, &[[0, 1, 2], [0, 2, 3]]));
        phys.world.update_queries();
        let lo = supported(&mut phys, [30., 0., rise * 0.15 + 2.], 34., 40.);
        let hi = supported(&mut phys, [170., 0., rise * 0.85 + 2.], 34., 40.);
        if angle < 45. {
            let (lo, hi) = (lo.unwrap(), hi.unwrap());
            assert!(safe_walk(&mut phys, lo, hi), "ascending {angle}");
            assert!(safe_walk(&mut phys, hi, lo), "descending {angle}");
        } else {
            assert!(lo.is_none() && hi.is_none());
        }
    }
    let mut phys = scene();
    assert!(phys.world.add_static_box(1, [-60., 0., -5.], [60., 100., 5.]));
    let verts = [[0., -80., 0.], [60., -80., -104.], [60., 80., -104.], [0., 80., 0.]];
    assert!(phys.world.add_static_trimesh(2, &verts, &[[0, 1, 2], [0, 2, 3]]));
    phys.world.update_queries();
    assert!(supported(&mut phys, [3., 0., 1.], 34., 34.).is_none());
}

#[test]
fn classic_refused_hinge_never_reappears_even_on_forced_search() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let state = fixture(true, 5100, "Cerrada", false);
    let world = &state.rt.as_ref().unwrap().game.world;
    let door = 5104;
    let side = 5108;
    assert!(requires_missing_key(&state.rt.as_ref().unwrap().game, door));
    assert!(!world.locked_against(FormId::PLAYER_REF, FormId(side)));
    let from = Place {
        space: Space::Interior(10),
        pos: [0., 0., 3.],
    };
    let goal = Place {
        pos: [320., 0., 3.],
        ..from
    };
    for alternate in [true, false] {
        let mut phys = scene();
        assert!(phys.world.add_static_box(1, [160., 0., -5.], [260., 200., 5.]));
        assert!(phys
            .world
            .add_static_box(door, [160., 0., 70.], [5., if alternate { 70. } else { 250. }, 70.]));
        if alternate {
            assert!(phys.world.add_static_box(side, [160., 140., 70.], [5., 35., 70.]));
        }
        phys.world.update_queries();
        let mut refused_path = straight(from.pos, goal.pos);
        assert!(!add_hinge_stop(&mut refused_path, world, &mut phys, &[door]));
        assert!(refused_path.legs[0].door_stops.is_empty());
        let mut pts = vec![from.pos, goal.pos];
        let mut edges = vec![vec![1], vec![0]];
        if alternate {
            pts.extend([[0., 140., 3.], [320., 140., 3.]]);
            edges = vec![vec![1, 2], vec![0, 3], vec![0, 3], vec![1, 2]];
        }
        let grid = PathGrid {
            cell: 10,
            form_id: 11,
            points: pts
                .iter()
                .map(|&pos| PathGridPoint {
                    pos,
                    connection_count: 2,
                    auto_generated: false,
                    enabled: true,
                })
                .collect(),
            adjacency: edges,
            inter_cell: vec![],
            ref_links: vec![],
        };
        let grids = fnv_nav::pathgrid::PathGrids::assemble([(10, grid)].into(), |_| Some(from.space));
        for forced in [false, true, false, true] {
            let params = fnv_nav::PathParams {
                refused_doors: vec![door],
                open_locked: forced,
                ..default()
            };
            let result = route_for_mode(
                crate::nav::OblivionNavMode::ClassicPgrd,
                &grids,
                from,
                goal,
                &params,
                &fnv_nav::NavGraph::default(),
                &mut phys,
                None,
                &[door, side],
            );
            if !alternate {
                assert!(result.is_err());
                continue;
            }
            let (mut path, _) = result.unwrap();
            assert!(add_hinge_stop(&mut path, world, &mut phys, &params.refused_doors));
            assert_eq!(path.legs[0].door_stops.len(), 1);
            assert_eq!(path.legs[0].door_stops[0].door, side);
            assert!(path.legs[0].points.iter().any(|p| p[1].abs() > 90.));
        }
    }
}

#[test]
fn trigger_enter_action_latches_player_contact_on_creation() {
    let mut state = fixture(true, 8400, "Camino", false);
    let rt = state.rt.as_mut().unwrap();
    let id = FormId(8404);
    let action = fnv_game::runner::parse_action_value(&serde_json::json!({
        "op": "trigger_enter", "trigger": format!("0x{:08X}", id.0)
    })).unwrap();
    rt.triggers.inside.insert((id, FormId(8405)));
    let before = TriggerContact::for_action(&action, rt, id);
    assert_eq!(before.target, Some(id));
    assert!(!before.entered);
    rt.triggers.inside.insert((id, FormId::PLAYER_REF));
    let mut contact = TriggerContact::for_action(&action, rt, id);
    rt.triggers.inside.clear();
    contact.observe(&rt.triggers.inside);
    assert!(contact.entered);
    assert!(!TriggerContact::for_action(&action, rt, id).entered);
}

#[test]
fn repeated_refusals_are_idempotent_and_bounded() {
    let mut tried = vec![];
    let mut used = 0;
    assert!(retry_refused_door(&mut tried, 57, "locked", &mut used, 3));
    for _ in 0..300 {
        assert!(!retry_refused_door(&mut tried, 57, "locked", &mut used, 3));
    }
    assert_eq!((used, tried.len()), (1, 1));
    assert!(retry_refused_door(&mut tried, 58, "locked", &mut used, 3));
    assert!(!retry_refused_door(&mut tried, 59, "locked", &mut used, 3));
    assert_eq!(used, 3);
    used = u8::MAX;
    assert!(!retry_refused_door(&mut tried, 60, "locked", &mut used, 3));
    assert_eq!(used, u8::MAX);
}

#[test]
fn trigger_goal_routes_around_obstacle_via_navmesh_and_steps() {
    use nvf_play::script_events::{Capsule, TriggerKind, TriggerShape};
    // Positive control 1: L-bend around an interior partition wall so direct
    // `safe_walk` fails and `connection` MUST route via the baked navmesh.
    let mut phys = scene();
    assert!(phys.world.add_static_box(1, [160., 80., -8.], [260., 220., 8.]));
    // Partition wall blocking the straight line from [0, 0] to [260, 0], leaving
    // a wide open corridor around y = +140..+240.
    assert!(phys.world.add_static_box(2, [130., -20., 80.], [12., 120., 80.]));
    phys.world.update_queries();
    let shape = TriggerShape {
        pos: [260., 0., 50.],
        rot: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.0,
        kind: TriggerKind::Box {
            half_extents: [36., 36., 50.],
        },
    };
    let at = trigger_goal(&mut phys, Space::Interior(901), [0., 0., 0.5], &[shape])
        .expect("navmesh route around partition wall must reach trigger");
    assert!(shape.touches(&Capsule {
        feet: at,
        radius: 22.,
        height: fnv_phys::character::HEIGHT,
    }));

    // Positive control 2: player standing on a floor-flush/stepped ramp (feet at
    // floor z = 24.0 without +skin, stepping down two 12u treads to a raised-step
    // trigger at z = 12.0).
    let mut stair_phys = scene();
    assert!(stair_phys.world.add_static_box(1, [0., 0., 16.], [60., 120., 8.]));
    assert!(stair_phys.world.add_static_box(2, [80., 0., 4.], [40., 120., 8.]));
    assert!(stair_phys.world.add_static_box(3, [160., 0., -8.], [60., 120., 8.]));
    assert!(stair_phys.world.add_static_box(4, [240., 0., 4.], [40., 120., 8.]));
    stair_phys.world.update_queries();
    let step_trigger = TriggerShape {
        pos: [250., 0., 60.],
        rot: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.0,
        kind: TriggerKind::Box {
            half_extents: [24., 40., 50.],
        },
    };
    let stair_at = trigger_goal(&mut stair_phys, Space::Interior(902), [0., 0., 24.0], &[step_trigger])
        .expect("stepped floor and raised-step trigger must be reachable");
    assert!(step_trigger.touches(&Capsule {
        feet: stair_at,
        radius: 22.,
        height: fnv_phys::character::HEIGHT,
    }));

    // Positive control 3: thin wall-flush trigger box where interior center is
    // closer than capsule radius to the wall, yet standing in front of it touches it.
    let mut wall_phys = scene();
    assert!(wall_phys.world.add_static_box(1, [100., 0., -8.], [160., 120., 8.]));
    assert!(wall_phys.world.add_static_box(2, [190., 0., 80.], [10., 120., 80.]));
    wall_phys.world.update_queries();
    let wall_trigger = TriggerShape {
        pos: [174., 0., 50.],
        rot: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.0,
        kind: TriggerKind::Box {
            half_extents: [6., 40., 50.],
        },
    };
    let wall_at = trigger_goal(&mut wall_phys, Space::Interior(903), [0., 0., 0.5], &[wall_trigger])
        .expect("wall-flush trigger reachable by capsule touch must resolve");
    assert!(wall_trigger.touches(&Capsule {
        feet: wall_at,
        radius: 22.,
        height: fnv_phys::character::HEIGHT,
    }));
}

#[test]
fn trigger_goal_rejects_cliff_sheer_ledge_and_sealed_wall() {
    use nvf_play::script_events::{TriggerKind, TriggerShape};
    let shape_at = |x, z| TriggerShape {
        pos: [x, 0., z],
        rot: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.0,
        kind: TriggerKind::Box {
            half_extents: [30., 30., 50.],
        },
    };

    // Negative control 1: trigger across an unwalkable chasm / cliff drop.
    let mut cliff = scene();
    assert!(cliff.world.add_static_box(1, [0., 0., -8.], [60., 120., 8.]));
    assert!(cliff.world.add_static_box(2, [220., 0., -108.], [60., 120., 8.]));
    cliff.world.update_queries();
    assert_eq!(
        trigger_goal(&mut cliff, Space::Interior(904), [0., 0., 0.5], &[shape_at(220., -50.)]),
        None
    );

    // Negative control 2: trigger on a sheer ledge higher than stair_step_height.
    let mut ledge = scene();
    assert!(ledge.world.add_static_box(1, [40., 0., -8.], [100., 120., 8.]));
    assert!(ledge.world.add_static_box(2, [190., 0., 46.], [80., 120., 8.]));
    ledge.world.update_queries();
    assert_eq!(
        trigger_goal(&mut ledge, Space::Interior(905), [0., 0., 0.5], &[shape_at(200., 100.)]),
        None
    );

    // Negative control 3: trigger sealed behind a full-width solid wall.
    let mut sealed = scene();
    assert!(sealed.world.add_static_box(1, [120., 0., -8.], [200., 120., 8.]));
    assert!(sealed.world.add_static_box(2, [110., 0., 80.], [10., 140., 80.]));
    sealed.world.update_queries();
    assert_eq!(
        trigger_goal(&mut sealed, Space::Interior(906), [0., 0., 0.5], &[shape_at(200., 50.)]),
        None
    );
}

#[test]
fn beveled_stairs_and_cobblestone_steps_pass_while_cliffs_and_steep_slopes_stop() {
    use nvf_play::script_events::{Capsule, TriggerKind, TriggerShape};

    // Positive control 1: Beveled stone staircase (flat treads connected by 6u-wide
    // 68-degree beveled risers rising 15u per step, well within stair_step_height).
    // Both `constrain_intent`, `safe_walk`, and `trigger_goal` MUST pass ascending
    // and descending without freezing on the narrow bevel face.
    let mut bevel_phys = scene();
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut tris: Vec<[u32; 3]> = Vec::new();
    let mut add_quad = |x0: f32, z0: f32, x1: f32, z1: f32| {
        let base = verts.len() as u32;
        verts.push([x0, -80.0, z0]);
        verts.push([x1, -80.0, z1]);
        verts.push([x1, 80.0, z1]);
        verts.push([x0, 80.0, z0]);
        tris.push([base, base + 1, base + 2]);
        tris.push([base, base + 2, base + 3]);
    };
    // Flat bottom approach: x in [-40, 20], z = 0
    add_quad(-40.0, 0.0, 20.0, 0.0);
    // 3 beveled steps: 6u bevel rising 15u (angle ~68.2 deg, normal.z ~0.37 < 0.682) + 34u flat tread
    let mut x = 20.0_f32;
    let mut z = 0.0_f32;
    for _ in 0..3 {
        add_quad(x, z, x + 6.0, z + 15.0);
        x += 6.0;
        z += 15.0;
        add_quad(x, z, x + 34.0, z);
        x += 34.0;
    }
    // Flat top landing: x in [140, 200], z = 45
    add_quad(x, z, x + 60.0, z);
    assert!(bevel_phys.world.add_static_trimesh(100, &verts, &tris));
    bevel_phys.world.update_queries();

    let lo = supported(&mut bevel_phys, [10.0, 0.0, 1.0], 24.0, 24.0).expect("bottom tread");
    let hi = supported(&mut bevel_phys, [160.0, 0.0, 46.0], 24.0, 24.0).expect("top landing");

    // 1a. `constrain_intent` crossing a beveled riser ascending & descending must NOT zero intent.
    let mut asc = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut bevel_phys, [10.0, 0.0, lo[2]], std::f32::consts::FRAC_PI_2, &mut asc);
    assert_eq!(asc.forward, 1.0, "ascending beveled stair riser must preserve forward intent");
    let mut desc = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut bevel_phys, [110.0, 0.0, 45.5], -std::f32::consts::FRAC_PI_2, &mut desc);
    assert_eq!(desc.forward, 1.0, "descending beveled stair riser must preserve forward intent");
    // Standing right before a bevel where `origin + radius` lands mid-bevel must look ahead to the tread.
    let mut mid = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut bevel_phys, [1.0, 0.0, lo[2]], std::f32::consts::FRAC_PI_2, &mut mid);
    assert_eq!(mid.forward, 1.0, "step ending mid-bevel with walkable tread immediately beyond must pass");

    // 1b. `safe_walk` and `trigger_goal` across beveled risers must pass both ways.
    assert!(safe_walk(&mut bevel_phys, lo, hi), "safe_walk ascending beveled stairs must pass");
    assert!(safe_walk(&mut bevel_phys, hi, lo), "safe_walk descending beveled stairs must pass");
    let trig = TriggerShape {
        pos: [165.0, 0.0, 95.0],
        rot: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.0,
        kind: TriggerKind::Box { half_extents: [24., 40., 55.] },
    };
    let goal = trigger_goal(&mut bevel_phys, Space::Interior(910), lo, &[trig])
        .expect("trigger_goal up beveled stairs must succeed");
    assert!(trig.touches(&Capsule { feet: goal, radius: 22., height: fnv_phys::character::HEIGHT }));

    // Negative control 1: Continuous 60-degree steep cliff slope (> max bevel span) MUST stop.
    let mut steep_phys = scene();
    let s_verts = [
        [-40.0, -80.0, 0.0], [10.0, -80.0, 0.0], [10.0, 80.0, 0.0], [-40.0, 80.0, 0.0],
        [70.0, -80.0, -104.0], [70.0, 80.0, -104.0],
    ];
    let s_tris = [[0, 1, 2], [0, 2, 3], [1, 4, 5], [1, 5, 2]];
    assert!(steep_phys.world.add_static_trimesh(101, &s_verts, &s_tris));
    steep_phys.world.update_queries();
    let mut steep_intent = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut steep_phys, [0.0, 0.0, 0.5], std::f32::consts::FRAC_PI_2, &mut steep_intent);
    assert_eq!((steep_intent.forward, steep_intent.right), (0.0, 0.0), "continuous 60-deg cliff drop must stop");

    // Negative control 2: Narrow 6u steep bevel transitioning into open void MUST stop.
    let mut bevel_void = scene();
    let bv_verts = [
        [-40.0, -80.0, 0.0], [10.0, -80.0, 0.0], [10.0, 80.0, 0.0], [-40.0, 80.0, 0.0],
        [16.0, -80.0, -12.0], [16.0, 80.0, -12.0],
    ];
    let bv_tris = [[0, 1, 2], [0, 2, 3], [1, 4, 5], [1, 5, 2]];
    assert!(bevel_void.world.add_static_trimesh(102, &bv_verts, &bv_tris));
    bevel_void.world.update_queries();
    let mut bv_intent = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut bevel_void, [0.0, 0.0, 0.5], std::f32::consts::FRAC_PI_2, &mut bv_intent);
    assert_eq!((bv_intent.forward, bv_intent.right), (0.0, 0.0), "bevel dropping into void must stop");

    // Negative control 3: Narrow 6u sheer cliff drop exceeding stair_step_height (50u) MUST stop.
    let mut sheer = scene();
    let sh_verts = [
        [-40.0, -80.0, 0.0], [10.0, -80.0, 0.0], [10.0, 80.0, 0.0], [-40.0, 80.0, 0.0],
        [16.0, -80.0, -50.0], [16.0, 80.0, -50.0],
        [80.0, -80.0, -50.0], [80.0, 80.0, -50.0],
    ];
    let sh_tris = [[0, 1, 2], [0, 2, 3], [1, 4, 5], [1, 5, 2], [4, 6, 7], [4, 7, 5]];
    assert!(sheer.world.add_static_trimesh(103, &sh_verts, &sh_tris));
    sheer.world.update_queries();
    let mut sh_intent = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut sheer, [0.0, 0.0, 0.5], std::f32::consts::FRAC_PI_2, &mut sh_intent);
    assert_eq!((sh_intent.forward, sh_intent.right), (0.0, 0.0), "sheer drop exceeding step height must stop");
    assert!(
        !safe_walk(&mut sheer, [0.0, 0.0, 0.5], [50.0, 0.0, -49.5]),
        "safe_walk over sheer drop exceeding step height must fail"
    );
}

#[test]
fn disabled_talk_waits_for_script_enable_and_times_out_when_permanently_disabled() {
    // Positive control: target starts disabled, waits cleanly while quest script runs,
    // and proceeds immediately once enabled.
    let mut state = fixture(true, 9400, "Herald", false);
    let game = &mut state.rt.as_mut().unwrap().game;
    let npc = FormId(9405);
    game.world.set_enabled(npc, false).unwrap();

    assert_eq!(
        disabled_talk_action(
            game.world.is_enabled(npc) == Ok(true),
            0.0,
            DISABLED_TALK_WAIT_SECS,
        ),
        DisabledTalkAction::Wait
    );
    assert_eq!(
        disabled_talk_action(
            game.world.is_enabled(npc) == Ok(true),
            DISABLED_TALK_WAIT_SECS - 0.5,
            DISABLED_TALK_WAIT_SECS,
        ),
        DisabledTalkAction::Wait
    );

    // Quest startup script enables the NPC: talk proceeds immediately.
    game.world.set_enabled(npc, true).unwrap();
    assert_eq!(
        disabled_talk_action(
            game.world.is_enabled(npc) == Ok(true),
            5.0,
            DISABLED_TALK_WAIT_SECS,
        ),
        DisabledTalkAction::Proceed
    );

    // Negative control: permanently disabled NPC times out cleanly at budget expiry.
    game.world.set_enabled(npc, false).unwrap();
    assert_eq!(
        disabled_talk_action(
            game.world.is_enabled(npc) == Ok(true),
            DISABLED_TALK_WAIT_SECS,
            DISABLED_TALK_WAIT_SECS,
        ),
        DisabledTalkAction::TimedOut
    );
    assert_eq!(
        disabled_talk_action(false, DISABLED_TALK_WAIT_SECS + 5.0, DISABLED_TALK_WAIT_SECS),
        DisabledTalkAction::TimedOut
    );
}

#[test]
fn scripted_portal_door_retries_after_cooldown_and_permanently_blocked_door_still_blacklists() {
    let portal = 0x0009_5001;
    let locked_door = 0x0009_5002;
    let refused_door = 0x0009_5003;

    // Positive control: unlocked scripted portal whose cutscene opens on attempt 2.
    let mut failures = DoorFailures::default();
    let mut tried = Vec::new();
    failures.note_activation(portal, true);
    assert_eq!(
        failures.on_timeout(portal, 10.0, false, false, &mut tried),
        DoorFailureAction::CooldownRetry
    );
    assert!(tried.is_empty(), "temporary script-gated portal must not be blacklisted on attempt 1");
    assert!(failures.in_cooldown(portal, 10.0 + SCRIPTED_DOOR_COOLDOWN_SECS - 0.1));
    assert!(!failures.in_cooldown(portal, 10.0 + SCRIPTED_DOOR_COOLDOWN_SECS));

    // Cooldown elapses, pilot re-activates and crosses: reset clears streak/cooldown.
    failures.note_activation(portal, true);
    assert!(!failures.in_cooldown(portal, 10.0 + SCRIPTED_DOOR_COOLDOWN_SECS));
    failures = DoorFailures::default();
    assert!(!failures.in_cooldown(portal, 0.0));

    // Negative control 1: permanently script-refusing portal exhausts retries and
    // blacklists on the 3rd failed window (`SCRIPTED_DOOR_MAX_RETRIES == 3`).
    let mut stuck_failures = DoorFailures::default();
    let mut stuck_tried = Vec::new();
    for attempt in 0..(SCRIPTED_DOOR_MAX_RETRIES - 1) {
        let t = 20.0 + f64::from(attempt) * 25.0;
        stuck_failures.note_activation(portal, true);
        assert_eq!(
            stuck_failures.on_timeout(portal, t, false, false, &mut stuck_tried),
            DoorFailureAction::CooldownRetry
        );
        assert!(stuck_tried.is_empty());
        assert!(stuck_failures.has_pending_retry(portal));
    }
    stuck_failures.note_activation(portal, true);
    assert_eq!(
        stuck_failures.on_timeout(portal, 100.0, false, false, &mut stuck_tried),
        DoorFailureAction::Blacklist
    );
    assert_eq!(stuck_tried.len(), 1);
    assert_eq!(stuck_tried[0].0, portal);
    assert!(!stuck_failures.in_cooldown(portal, 100.0));
    assert!(!stuck_failures.has_pending_retry(portal));

    // Negative control 2: locked door NEVER enters scripted cooldown retry.
    let mut lock_failures = DoorFailures::default();
    let mut lock_tried = Vec::new();
    lock_failures.note_activation(locked_door, true);
    assert_eq!(
        lock_failures.on_timeout(locked_door, 10.0, true, false, &mut lock_tried),
        DoorFailureAction::InspectLockOrFallback
    );
    assert!(!lock_failures.in_cooldown(locked_door, 10.0));

    // Negative control 3: activation_refused / non-scripted door NEVER enters cooldown retry.
    let mut ref_failures = DoorFailures::default();
    let mut ref_tried = Vec::new();
    ref_failures.note_activation(refused_door, false);
    assert_eq!(
        ref_failures.on_timeout(refused_door, 10.0, false, false, &mut ref_tried),
        DoorFailureAction::InspectLockOrFallback
    );
    assert!(!ref_failures.in_cooldown(refused_door, 10.0));
    ref_failures.note_activation(refused_door, true);
    assert_eq!(
        ref_failures.on_timeout(refused_door, 10.0, false, true, &mut ref_tried),
        DoorFailureAction::InspectLockOrFallback
    );
    assert!(!ref_failures.in_cooldown(refused_door, 10.0));
}

#[test]
fn scripted_door_retry_revalidates_eligibility_and_requires_on_activate_ran() {
    use fnv_script::FunctionTable;
    use std::path::Path;

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let fn_table = FunctionTable::load(&repo_root.join("schemas/script/functions.json"))
        .expect("functions.json");

    let npc_base = 0x0000_960Au32;
    let npc_ref = 0x0000_960Bu32;
    let scpt_id = 0x0000_9601u32;
    let scpt_other_id = 0x0000_960Cu32;
    let door_base = 0x0000_9602u32;
    let door_other_base = 0x0000_960Du32;
    let door_ref = 0x0000_9604u32;
    let door_other_ref = 0x0000_960Eu32;
    let cell_id = 0x0000_9607u32;

    struct PortalEnv(u32);
    impl fnv_script::compile::Env for PortalEnv {
        fn form(&self, name: &str) -> Option<fnv_script::compile::FormInfo> {
            name.eq_ignore_ascii_case("OtherActorRef")
                .then_some(fnv_script::compile::FormInfo {
                    form: self.0,
                    sig: *b"ACHR",
                })
        }
        fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> {
            None
        }
        fn editor_id(&self, _: u32) -> Option<String> {
            None
        }
        fn local_form(&self, _: u32) -> Option<u32> {
            None
        }
        fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> {
            None
        }
    }

    let build_scpt = |fid: u32, edid: &str, src: &str, env: &PortalEnv| {
        let compiled = fnv_script::compile::compile(src, &fn_table, env, None);
        assert!(compiled.errors().next().is_none(), "compile {edid}: {:?}", compiled.diags);
        let mut schr = [0u8; 20];
        schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
        schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
        schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
        let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
        body.extend(sub(b"SCHR", &schr));
        body.extend(sub(b"SCDA", &compiled.bytes));
        body.extend(sub(b"SCTX", src.as_bytes()));
        for r in &compiled.refs {
            if let fnv_script::unit::RefSlot::Form(f) | fnv_script::unit::RefSlot::Unmapped(f) = r {
                body.extend(sub(b"SCRO", &f.to_le_bytes()));
            }
        }
        rec(b"SCPT", fid, &body, true)
    };

    let env = PortalEnv(npc_ref);
    let mut bytes = header(true, &[]);
    let mut scpts = build_scpt(
        scpt_id,
        "PortalGateScr",
        "scn PortalGateScr\nBegin OnActivate\nEnd\n",
        &env,
    );
    scpts.extend(build_scpt(
        scpt_other_id,
        "PortalOtherScr",
        "scn PortalOtherScr\nBegin OnActivate OtherActorRef\nEnd\n",
        &env,
    ));
    bytes.extend(grup_top(b"SCPT", &scpts, true));

    let mut door_body = sub(b"EDID", b"PortalGateBase\0");
    door_body.extend(sub(b"SCRI", &scpt_id.to_le_bytes()));
    let mut doors = rec(b"DOOR", door_base, &door_body, true);
    let mut door_other_body = sub(b"EDID", b"PortalOtherBase\0");
    door_other_body.extend(sub(b"SCRI", &scpt_other_id.to_le_bytes()));
    doors.extend(rec(b"DOOR", door_other_base, &door_other_body, true));
    bytes.extend(grup_top(b"DOOR", &doors, true));

    let mut npcs = rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Walker\0"), true);
    npcs.extend(rec(b"NPC_", npc_base, &sub(b"EDID", b"OtherActor\0"), true));
    bytes.extend(grup_top(b"NPC_", &npcs, true));

    let mut placed = Vec::new();
    for (sig, fid, edid, base) in [
        (b"REFR", door_ref, "PortalGateRef", door_base),
        (b"REFR", door_other_ref, "PortalOtherRef", door_other_base),
        (b"ACHR", npc_ref, "OtherActorRef", npc_base),
    ] {
        let mut rbody = sub(b"EDID", format!("{edid}\0").as_bytes());
        rbody.extend(sub(b"NAME", &base.to_le_bytes()));
        rbody.extend(sub(b"DATA", &[0u8; 24]));
        placed.extend(rec(sig, fid, &rbody, true));
    }
    let mut cell = rec(b"CELL", cell_id, &sub(b"EDID", b"PortalCell\0"), true);
    cell.extend(group(cell_id, 6, &group(cell_id, 8, &placed, true), true));
    bytes.extend(grup_top(b"CELL", &cell, true));

    let plugin = fnv_esm::Plugin::parse(&bytes, "Portal.esm".into()).unwrap();
    let mut state = ScriptState::over_plugins(&[plugin]);
    let game = &mut state.rt.as_mut().unwrap().game;

    // 1. Live OnActivate execution (`ran == true`) authorizes CooldownRetry.
    let before_ok = game.events.len();
    let res = game.activate(FormId::PLAYER_REF, FormId(door_ref), fnv_game::game::ActMode::Hand).unwrap();
    assert_eq!(res["result"].as_str(), Some("script"));
    assert_eq!(res["ran"].as_bool(), Some(true));
    assert!(door_on_activate_script_ran(game, door_ref, before_ok));
    assert!(scripted_door_retry_eligible(game, door_ref, false));

    let mut failures = DoorFailures::default();
    let mut tried = Vec::new();
    failures.note_activation(door_ref, door_on_activate_script_ran(game, door_ref, before_ok));
    assert_eq!(
        failures.on_timeout(door_ref, 10.0, false, false, &mut tried),
        DoorFailureAction::CooldownRetry
    );
    assert!(failures.has_pending_retry(door_ref));

    // 2. Eligibility changes during cooldown (locked / key-locked / disabled / destroyed)
    // MUST reject retry and abort cleanly without blindly re-activating.
    assert!(!scripted_door_retry_eligible(game, door_ref, true));
    game.world.lock(FormId(door_ref), Some(100)).unwrap();
    assert!(!scripted_door_retry_eligible(game, door_ref, false));
    game.world.unlock(FormId(door_ref)).unwrap();
    assert!(scripted_door_retry_eligible(game, door_ref, false));

    game.world.set_enabled(FormId(door_ref), false).unwrap();
    assert!(!scripted_door_retry_eligible(game, door_ref, false));
    game.world.set_enabled(FormId(door_ref), true).unwrap();

    game.extra.entry(FormId(door_ref)).or_default().destroyed = true;
    assert!(!scripted_door_retry_eligible(game, door_ref, false));
    game.extra.entry(FormId(door_ref)).or_default().destroyed = false;
    assert!(scripted_door_retry_eligible(game, door_ref, false));

    failures.abort_retry(door_ref, Some("locked during cooldown"), &mut tried);
    assert!(!failures.has_pending_retry(door_ref));
    assert!(!failures.in_cooldown(door_ref, 10.0));
    assert_eq!(tried.len(), 1);
    assert_eq!(tried[0].0, door_ref);

    // 3. When OnActivate did NOT run (`ran == false`, e.g. subject-filtered OnActivate
    // rejecting the player), `door_on_activate_script_ran` is false and MUST NOT retry.
    let before_blocked = game.events.len();
    let blocked = game
        .activate(FormId::PLAYER_REF, FormId(door_other_ref), fnv_game::game::ActMode::Hand)
        .unwrap();
    assert_eq!(blocked["result"].as_str(), Some("script"));
    assert_eq!(blocked["ran"].as_bool(), Some(false));
    assert!(!door_on_activate_script_ran(game, door_other_ref, before_blocked));

    let mut no_run_failures = DoorFailures::default();
    let mut no_run_tried = Vec::new();
    no_run_failures.note_activation(
        door_other_ref,
        door_on_activate_script_ran(game, door_other_ref, before_blocked),
    );
    assert_eq!(
        no_run_failures.on_timeout(door_other_ref, 20.0, false, false, &mut no_run_tried),
        DoorFailureAction::InspectLockOrFallback
    );
    assert!(!no_run_failures.has_pending_retry(door_other_ref));
}

#[test]
fn downhill_vertical_riser_stairs_128u_terrain_fold_and_sloped_start_pass_while_cliffs_reject() {
    use nvf_play::script_events::{Capsule, TriggerKind, TriggerShape};

    // 1. Steep downhill interior staircase with 90-degree vertical risers (normal.z == 0.0)
    // and cumulative drop > 72u across 4 treads (each riser = 18u <= stair_step_height,
    // tread depth = 24u, ~37 deg overall descent).
    let mut stair_phys = scene();
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut tris: Vec<[u32; 3]> = Vec::new();
    let mut add_quad = |x0: f32, z0: f32, x1: f32, z1: f32| {
        let base = verts.len() as u32;
        verts.push([x0, -80.0, z0]);
        verts.push([x1, -80.0, z1]);
        verts.push([x1, 80.0, z1]);
        verts.push([x0, 80.0, z0]);
        tris.push([base, base + 1, base + 2]);
        tris.push([base, base + 2, base + 3]);
    };
    // Top landing: x in [-40, 20], z = 72
    add_quad(-40.0, 72.0, 20.0, 72.0);
    let mut sx = 20.0_f32;
    let mut sz = 72.0_f32;
    for _ in 0..4 {
        // True 90-degree vertical riser face (normal.z == 0.0) dropping 18u
        add_quad(sx, sz, sx, sz - 18.0);
        sz -= 18.0;
        add_quad(sx, sz, sx + 24.0, sz);
        sx += 24.0;
    }
    // Bottom floor: x in [116, 200], z = 0
    add_quad(sx, sz, sx + 84.0, sz);
    assert!(stair_phys.world.add_static_trimesh(201, &verts, &tris));
    stair_phys.world.update_queries();

    let top = supported(&mut stair_phys, [10.0, 0.0, 73.0], 24.0, 24.0).expect("top landing");
    let bot = supported(&mut stair_phys, [160.0, 0.0, 1.0], 24.0, 24.0).expect("bottom floor");
    let mut desc = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut stair_phys, [10.0, 0.0, top[2]], std::f32::consts::FRAC_PI_2, &mut desc);
    assert_eq!(desc.forward, 1.0, "downhill vertical-riser staircase must preserve forward intent");
    assert!(safe_walk(&mut stair_phys, top, bot), "safe_walk down vertical-riser stairs must pass");
    assert!(safe_walk(&mut stair_phys, bot, top), "safe_walk up vertical-riser stairs must pass");

    // 2. Exterior 128u terrain slope with a 22u-wide 52-degree hillside crease
    // (normal.z = 0.616 < cos(47 deg), vertical drop = 28.2u <= stair_step_height)
    // transitioning smoothly between two walkable 20-degree 128u terrain faces.
    let mut terrain_phys = scene();
    let t_verts = [
        [-128.0, -128.0, 46.6], [0.0, -128.0, 0.0], [0.0, 128.0, 0.0], [-128.0, 128.0, 46.6],
        [22.0, -128.0, -28.2], [22.0, 128.0, -28.2],
        [150.0, -128.0, -74.8], [150.0, 128.0, -74.8],
    ];
    let t_tris = [
        [0, 1, 2], [0, 2, 3],
        [1, 4, 5], [1, 5, 2],
        [4, 6, 7], [4, 7, 5],
    ];
    assert!(terrain_phys.world.add_static_trimesh(202, &t_verts, &t_tris));
    terrain_phys.world.update_queries();

    let uphill = supported(&mut terrain_phys, [-12.0, 0.0, 5.0], 24.0, 24.0).expect("uphill face");
    let downhill = supported(&mut terrain_phys, [80.0, 0.0, -49.0], 24.0, 24.0).expect("downhill face");
    let mut hill_intent = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut terrain_phys, uphill, std::f32::consts::FRAC_PI_2, &mut hill_intent);
    assert_eq!(hill_intent.forward, 1.0, "22u hillside vertex crease with walkable landing must pass");
    assert!(
        safe_walk(&mut terrain_phys, uphill, downhill),
        "safe_walk across 22u exterior terrain crease must pass"
    );

    // 3. Sloped start pose (`i = 0`): player already standing on a 65-degree beveled
    // stair tread leading onto a flat landing and trigger volume.
    let mut start_phys = scene();
    let st_verts = [
        [-20.0, -80.0, 22.0], [0.0, -80.0, 22.0], [0.0, 80.0, 22.0], [-20.0, 80.0, 22.0],
        [10.0, -80.0, 0.0], [10.0, 80.0, 0.0],
        [140.0, -80.0, 0.0], [140.0, 80.0, 0.0],
    ];
    let st_tris = [
        [0, 1, 2], [0, 2, 3],
        [1, 4, 5], [1, 5, 2],
        [4, 6, 7], [4, 7, 5],
    ];
    assert!(start_phys.world.add_static_trimesh(203, &st_verts, &st_tris));
    start_phys.world.update_queries();
    let sloped_start = [5.0, 0.0, 11.5]; // right on the 65-degree bevel face
    assert!(
        safe_walk(&mut start_phys, sloped_start, [100.0, 0.0, 0.5]),
        "safe_walk starting on a beveled stair tread must reach walkable landing"
    );
    let trig = TriggerShape {
        pos: [100.0, 0.0, 50.0],
        rot: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.0,
        kind: TriggerKind::Box { half_extents: [24., 40., 50.] },
    };
    let trig_at = trigger_goal(&mut start_phys, Space::Interior(920), sloped_start, &[trig])
        .expect("trigger_goal starting from a sloped stair tread must succeed");
    assert!(trig.touches(&Capsule {
        feet: trig_at,
        radius: 22.,
        height: fnv_phys::character::HEIGHT,
    }));

    // 4. Negative controls: steep continuous 55-deg cliff (> limit drop) and downward overhang
    // MUST still reject both `constrain_intent` and `safe_walk`.
    let mut cliff_phys = scene();
    let c_verts = [
        [-40.0, -80.0, 0.0], [10.0, -80.0, 0.0], [10.0, 80.0, 0.0], [-40.0, 80.0, 0.0],
        [90.0, -80.0, -114.0], [90.0, 80.0, -114.0],
    ];
    let c_tris = [[0, 1, 2], [0, 2, 3], [1, 4, 5], [1, 5, 2]];
    assert!(cliff_phys.world.add_static_trimesh(204, &c_verts, &c_tris));
    cliff_phys.world.update_queries();
    let mut cliff_intent = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut cliff_phys, [0.0, 0.0, 0.5], std::f32::consts::FRAC_PI_2, &mut cliff_intent);
    assert_eq!(
        (cliff_intent.forward, cliff_intent.right),
        (0.0, 0.0),
        "continuous 55-deg cliff exceeding step height must still stop"
    );
    assert!(!safe_walk(&mut cliff_phys, [20.0, 0.0, -14.0], [80.0, 0.0, -100.0]));

    // 5. Real downward-facing overhang slab (underside normal.z == -1.0) over a void/chasm:
    // the overhang veto rejects both direct negative normal.z samples and low overhang roofs
    // hanging over open space without walkable floor beneath.
    let cos47 = fnv_phys::character::PLAYER_MAX_SLOPE_DEG.to_radians().cos();
    assert!(!floor_normal_ok(-0.5, cos47, false));
    assert!(!floor_normal_ok(-0.5, cos47, true));
    assert!(!floor_normal_ok(-1.0, cos47, true));
    assert!(floor_normal_ok(0.0, cos47, true));
    assert!(!floor_normal_ok(0.0, cos47, false));

    let mut overhang_phys = scene();
    let oh_verts = [
        // Approach floor x in [-40, 10], z = 0
        [-40.0, -80.0, 0.0], [10.0, -80.0, 0.0], [10.0, 80.0, 0.0], [-40.0, 80.0, 0.0],
        // Overhead downward-facing rock overhang ceiling at z = 95 (x in [50, 90]) over a void:
        // blocks headroom (below player height 128.9) with NO walkable floor beneath.
        [50.0, -80.0, 95.0], [90.0, -80.0, 95.0], [90.0, 80.0, 95.0], [50.0, 80.0, 95.0],
        // Undercut downward-facing rock face beneath the cliff lip (normal.z = -0.707)
        [10.0, -80.0, 0.0], [-10.0, -80.0, -20.0], [-10.0, 80.0, -20.0], [10.0, 80.0, 0.0],
    ];
    let oh_tris = [
        [0, 1, 2], [0, 2, 3],
        [4, 6, 5], [4, 7, 6],
        [8, 9, 10], [8, 10, 11],
    ];
    assert!(overhang_phys.world.add_static_trimesh(205, &oh_verts, &oh_tris));
    overhang_phys.world.update_queries();
    let oh_filter = player_filter(&overhang_phys);
    assert!(
        support_sample_with_filter(&mut overhang_phys, [70.0, 0.0, 0.5], 34.5, 34.5, &oh_filter, false).is_none(),
        "low overhang over open void must be rejected even with require_walkable_normal=false"
    );
    let mut oh_intent = nvf_play::player::MoveIntent { forward: 1.0, ..default() };
    constrain_intent(&mut overhang_phys, [0.0, 0.0, 0.5], std::f32::consts::FRAC_PI_2, &mut oh_intent);
    assert_eq!(
        (oh_intent.forward, oh_intent.right),
        (0.0, 0.0),
        "stepping past a downward-facing undercut overhang into a void must stop"
    );
}

#[test]
fn closed_non_xtel_barrier_detours_via_portal_bypass_and_passes_direct_when_open() {
    // Worldspace A (Space::World(207)) has a direct corridor x = 0..240 sealed at x = 120
    // by a closed non-XTEL physical barrier (ref 0x0009_7001).
    // An alternate multi-space load-door bypass exists:
    //   World(207) near (0, 60, 0) --[door 0x9710]--> Interior(300) --[door 0x9720]--> World(207) at (220, 60, 0).
    let mut phys = scene();
    assert!(phys.world.add_static_box(1, [120., 30., -8.], [180., 120., 8.]));
    // Full-width barrier across y in [-90, 150] at x = 120 so no same-space detour exists.
    let barrier_ref = 0x0009_7001u32;
    assert!(phys.world.add_static_box(barrier_ref, [120., 30., 80.], [6., 140., 80.]));
    phys.world.update_queries();

    let world_a = Space::World(207);
    let undercroft = Space::Interior(300);
    let from = Place { space: world_a, pos: [0., 0., 1.] };
    let goal = Place { space: world_a, pos: [240., 0., 1.] };
    let entry_pos = [10., 60., 1.];
    let exit_land = [220., 60., 1.];

    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let grid_a = PathGrid {
        cell: 207,
        form_id: 208,
        points: vec![
            [0., 0., 1.],
            [240., 0., 1.],
            entry_pos,
            exit_land,
        ]
        .into_iter()
        .map(|pos| PathGridPoint {
            pos,
            connection_count: 2,
            auto_generated: false,
            enabled: true,
        })
        .collect(),
        adjacency: vec![vec![1, 2], vec![0, 3], vec![0], vec![1]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let grid_b = PathGrid {
        cell: 300,
        form_id: 301,
        points: vec![[0., 0., 1.], [100., 0., 1.]]
            .into_iter()
            .map(|pos| PathGridPoint {
                pos,
                connection_count: 1,
                auto_generated: false,
                enabled: true,
            })
            .collect(),
        adjacency: vec![vec![1], vec![0]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let mut grids = fnv_nav::pathgrid::PathGrids::assemble(
        [(207, grid_a), (300, grid_b)].into(),
        |id| Some(if id == 207 { world_a } else { undercroft }),
    );
    let door_in = 0x0009_7100u32;
    let door_out = 0x0009_7200u32;
    grids.connect(
        Place { space: world_a, pos: entry_pos },
        Place { space: undercroft, pos: [0., 0., 1.] },
        fnv_nav::graph::DoorEdge {
            door: door_in,
            to_door: 0x0009_7101,
            arrival: [0., 0., 1.],
            arrival_heading: 0.,
            to: 0,
            door_at: Some(entry_pos),
        },
    );
    grids.connect(
        Place { space: undercroft, pos: [100., 0., 1.] },
        Place { space: world_a, pos: exit_land },
        fnv_nav::graph::DoorEdge {
            door: door_out,
            to_door: 0x0009_7201,
            arrival: exit_land,
            arrival_heading: 0.,
            to: 0,
            door_at: Some([100., 0., 1.]),
        },
    );

    let nav = fnv_nav::NavGraph::default();
    let params = fnv_nav::PathParams {
        refused_doors: vec![barrier_ref],
        opens_doors: true,
        ..default()
    };

    // 1. Barrier closed & refused: MUST detour through Undercroft load doors (3 legs: A -> B -> A).
    let (bypass, _) = route_for_mode(
        crate::nav::OblivionNavMode::Hybrid,
        &grids,
        from,
        goal,
        &params,
        &nav,
        &mut phys,
        None,
        &[],
    )
    .expect("closed barrier with valid portal bypass must route through bypass doors");
    assert_eq!(bypass.legs.len(), 3, "bypass route must traverse World -> Undercroft -> World");
    assert_eq!(bypass.legs[0].door.map(|d| d.door), Some(door_in));
    assert_eq!(bypass.legs[1].space, undercroft);
    assert_eq!(bypass.legs[1].door.map(|d| d.door), Some(door_out));
    assert_eq!(bypass.legs[2].space, world_a);

    // 2. Negative control: when bypass door is also refused (no alternate open path),
    // route MUST return Unreachable honestly instead of crossing the closed barrier.
    let sealed_params = fnv_nav::PathParams {
        refused_doors: vec![barrier_ref, door_in],
        opens_doors: true,
        ..default()
    };
    assert!(
        route_for_mode(
            crate::nav::OblivionNavMode::Hybrid,
            &grids,
            from,
            goal,
            &sealed_params,
            &nav,
            &mut phys,
            None,
            &[],
        )
        .is_err(),
        "sealed barrier with no open bypass must honestly return Unreachable"
    );

    // 3. Barrier opens (collider removed): direct same-space route passes straight through
    // even if `barrier_ref` is still in `refused_doors` (live physics checks collider!).
    assert!(phys.world.remove_ref(barrier_ref));
    phys.world.update_queries();
    let (direct, _) = route_for_mode(
        crate::nav::OblivionNavMode::Hybrid,
        &grids,
        from,
        goal,
        &params,
        &nav,
        &mut phys,
        None,
        &[],
    )
    .expect("opened barrier must route directly across same space");
    assert_eq!(direct.legs.len(), 1, "opened barrier must take direct 1-leg route");
    assert_eq!(direct.legs[0].space, world_a);
}

#[test]
fn physical_blocking_barrier_uses_winning_record_state_and_isolates_fallout() {
    // Build a synthetic TES4 plugin + patch with shifted load order, neutral/non-English
    // EditorIDs (no "gate"/"portcullis" substrings!), covering ACTI, non-XTEL DOOR,
    // teleport DOOR, disabled override, open DOOR, and Fallout isolation.
    let build_world = |tes4: bool, prefix: bool, patch_disable: bool| {
        let mut master = header(tes4, &[]);
        master.extend(grup_top(
            b"ACTI",
            &rec(b"ACTI", 0x9801, &sub(b"EDID", b"RejaDeHierro01\0"), tes4),
            tes4,
        ));
        master.extend(grup_top(
            b"DOOR",
            &rec(b"DOOR", 0x9802, &sub(b"EDID", b"TabiqueNeutral02\0"), tes4),
            tes4,
        ));
        master.extend(grup_top(
            b"STAT",
            &rec(b"STAT", 0x9803, &sub(b"EDID", b"PilarDePiedra03\0"), tes4),
            tes4,
        ));
        master.extend(grup_top(
            b"NPC_",
            &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Walker\0"), tes4),
            tes4,
        ));
        let mut placed = Vec::new();
        // 0x9810: ACTI non-teleport barrier (neutral Spanish EDID)
        let mut r_acti = sub(b"NAME", &0x9801u32.to_le_bytes());
        r_acti.extend(sub(b"DATA", &[0u8; 24]));
        placed.extend(rec(b"REFR", 0x9810, &r_acti, tes4));
        // 0x9811: closed non-teleport DOOR
        let mut r_door = sub(b"NAME", &0x9802u32.to_le_bytes());
        r_door.extend(sub(b"DATA", &[0u8; 24]));
        placed.extend(rec(b"REFR", 0x9811, &r_door, tes4));
        // 0x9812: load DOOR with XTEL (MUST NOT classify as non-XTEL barrier)
        let mut r_xtel = sub(b"NAME", &0x9802u32.to_le_bytes());
        let mut xtel = [0u8; 32];
        xtel[0..4].copy_from_slice(&0x9811u32.to_le_bytes());
        r_xtel.extend(sub(b"XTEL", &xtel));
        r_xtel.extend(sub(b"DATA", &[0u8; 24]));
        placed.extend(rec(b"REFR", 0x9812, &r_xtel, tes4));
        // 0x9813: STAT static wall (MUST NOT classify as movable barrier)
        let mut r_stat = sub(b"NAME", &0x9803u32.to_le_bytes());
        r_stat.extend(sub(b"DATA", &[0u8; 24]));
        placed.extend(rec(b"REFR", 0x9813, &r_stat, tes4));

        let mut cell = rec(b"CELL", 0x9820, &sub(b"EDID", b"PlazaNeutral\0"), tes4);
        cell.extend(group(0x9820, 6, &group(0x9820, 8, &placed, tes4), tes4));
        master.extend(grup_top(b"CELL", &cell, tes4));

        let mut plugins = Vec::new();
        if prefix {
            plugins.push(fnv_esm::Plugin::parse(&header(tes4, &[]), "Earlier.esm".into()).unwrap());
        }
        plugins.push(fnv_esm::Plugin::parse(&master, "Barrier.esm".into()).unwrap());
        if patch_disable {
            let mut patch = header(tes4, &["Barrier.esm"]);
            let mut r_dis = sub(b"NAME", &0x9801u32.to_le_bytes());
            r_dis.extend(sub(b"DATA", &[0u8; 24]));
            let mut refr = rec(b"REFR", 0x9810, &r_dis, tes4);
            // Set initially-disabled flag (0x0800) in winning override record header.
            refr[8..12].copy_from_slice(&0x0000_0800u32.to_le_bytes());
            let mut pcell = rec(b"CELL", 0x9820, &sub(b"EDID", b"PlazaNeutral\0"), tes4);
            pcell.extend(group(0x9820, 6, &group(0x9820, 8, &refr, tes4), tes4));
            patch.extend(grup_top(b"CELL", &pcell, tes4));
            plugins.push(fnv_esm::Plugin::parse(&patch, "DisableBarrier.esp".into()).unwrap());
        }
        ScriptState::over_plugins(&plugins)
    };

    // 1. Shifted load order (mod index 0x01): neutral-named ACTI & closed non-XTEL DOOR pass;
    // XTEL load door, STAT static, missing ref, and opened/disabled refs are excluded.
    let mut state = build_world(true, true, false);
    let game = &mut state.rt.as_mut().unwrap().game;
    let hi = 1u32 << 24;
    assert!(is_physical_blocking_barrier(game, hi | 0x9810));
    assert!(is_physical_blocking_barrier(game, hi | 0x9811));
    assert!(!is_physical_blocking_barrier(game, hi | 0x9812));
    assert!(!is_physical_blocking_barrier(game, hi | 0x9813));
    assert!(!is_physical_blocking_barrier(game, hi | 0x9899));
    // Opening the non-XTEL door via real activation clears its barrier status immediately.
    game.activate(FormId::PLAYER_REF, FormId(hi | 0x9811), fnv_game::game::ActMode::Hand)
        .unwrap();
    assert!(!is_physical_blocking_barrier(game, hi | 0x9811));
    let gate = FormId(hi | 0x9810);
    let resolve = |id, name, has: &[&str]| nvf_play::phys::object_group_name(
        game, id, name, |n| has.contains(&n)).to_owned();
    assert_eq!(resolve(gate, "Open", &["Forward","Backward"]), "Forward");
    assert_eq!(resolve(gate, "Close", &["Forward","Backward"]), "Backward");
    assert_eq!(resolve(gate, "Open", &["Open","Forward","Backward"]), "Open");
    assert_eq!(resolve(gate, "Open", &["Forward"]), "Open");
    for id in [0x9812, 0x9813, 0x9899] {
        assert_eq!(resolve(FormId(hi | id), "Open", &["Forward","Backward"]), "Open");
    }
    game.set_ref_open(gate, true).unwrap();
    assert_eq!(physical_barrier_action(game, gate.0, None), PhysicalBarrierAction::Ignore);
    game.set_ref_open(gate, false).unwrap();
    assert!(is_physical_blocking_barrier(game, gate.0));
    // Runtime disable clears ACTI barrier status.
    game.world.set_enabled(FormId(hi | 0x9810), false).unwrap();
    assert!(!is_physical_blocking_barrier(game, hi | 0x9810));

    // 2. Winning plugin override disabling the ACTI barrier takes effect cleanly.
    let patched = build_world(true, true, true);
    let pgame = &patched.rt.as_ref().unwrap().game;
    assert!(!is_physical_blocking_barrier(pgame, hi | 0x9810));

    // 3. Fallout / non-Oblivion isolation: always returns false.
    let fnv = build_world(false, false, false);
    let fgame = &fnv.rt.as_ref().unwrap().game;
    assert!(!fgame.is_oblivion());
    assert!(!is_physical_blocking_barrier(fgame, 0x9810));
    assert!(!is_physical_blocking_barrier(fgame, 0x9811));
}

#[test]
fn portal_bypass_rejects_disconnected_middle_and_prefers_longer_unlocked_alternative() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let mut phys = scene();
    assert!(phys.world.add_static_box(1, [120., 30., -8.], [180., 120., 8.]));
    let barrier_ref = 0x0009_9001u32;
    assert!(phys.world.add_static_box(barrier_ref, [120., 30., 80.], [6., 140., 80.]));
    phys.world.update_queries();

    let world_a = Space::World(210);
    let broken_mid = Space::Interior(310);
    let locked_mid = Space::Interior(311);
    let unlock_mid1 = Space::Interior(312);
    let unlock_mid2 = Space::Interior(313);
    let from = Place { space: world_a, pos: [0., 0., 1.] };
    let goal = Place { space: world_a, pos: [240., 0., 1.] };

    let pt = |pos| PathGridPoint { pos, connection_count: 1, auto_generated: false, enabled: true };
    let grid_a = PathGrid {
        cell: 210,
        form_id: 211,
        points: vec![
            pt([0., 0., 1.]),
            pt([240., 0., 1.]),
            pt([10., 50., 1.]),
            pt([10., -50., 1.]),
            pt([220., 50., 1.]),
            pt([220., -50., 1.]),
        ],
        adjacency: vec![vec![1, 2, 3], vec![0, 4, 5], vec![0], vec![0], vec![1], vec![1]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    // Disconnected interior 310: two disconnected PGRD islands (Room 1: 0..40, Room 2: 800..840)
    // with ZERO connecting edges between them.
    let grid_broken = PathGrid {
        cell: 310,
        form_id: 311,
        points: vec![
            pt([0., 0., 1.]),
            pt([40., 0., 1.]),
            pt([800., 0., 1.]),
            pt([840., 0., 1.]),
        ],
        adjacency: vec![vec![1], vec![0], vec![3], vec![2]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    // Shorter 2-hop bypass through locked_mid (311), whose exit door is LOCKED.
    let grid_locked = PathGrid {
        cell: 311,
        form_id: 312,
        points: vec![pt([0., 0., 1.]), pt([100., 0., 1.])],
        adjacency: vec![vec![1], vec![0]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    // Longer 3-hop UNLOCKED bypass: world_a -> unlock_mid1 (312) -> unlock_mid2 (313) -> world_a
    // AND ALSO shares a hop through locked_mid to verify locked path does not shadow unlocked path!
    let grid_u1 = PathGrid {
        cell: 312,
        form_id: 313,
        points: vec![pt([0., 0., 1.]), pt([100., 0., 1.])],
        adjacency: vec![vec![1], vec![0]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let grid_u2 = PathGrid {
        cell: 313,
        form_id: 314,
        points: vec![pt([0., 0., 1.]), pt([100., 0., 1.])],
        adjacency: vec![vec![1], vec![0]],
        inter_cell: vec![],
        ref_links: vec![],
    };

    let make_grids = || {
        fnv_nav::pathgrid::PathGrids::assemble(
            [
                (210, grid_a.clone()),
                (310, grid_broken.clone()),
                (311, grid_locked.clone()),
                (312, grid_u1.clone()),
                (313, grid_u2.clone()),
            ]
            .into(),
            |id| {
                Some(match id {
                    210 => world_a,
                    310 => broken_mid,
                    311 => locked_mid,
                    312 => unlock_mid1,
                    _ => unlock_mid2,
                })
            },
        )
    };
    let mut grids = make_grids();

    let edge = |door, to_door, door_at, arrival| fnv_nav::graph::DoorEdge {
        door,
        to_door,
        arrival,
        arrival_heading: 0.,
        to: 0,
        door_at: Some(door_at),
    };
    // Case A: Disconnected middle interior only -> MUST return Unreachable.
    let mut broken_only = make_grids();
    broken_only.connect(
        Place { space: world_a, pos: [10., 50., 1.] },
        Place { space: broken_mid, pos: [0., 0., 1.] },
        edge(0x9910, 0x9911, [10., 50., 1.], [0., 0., 1.]),
    );
    broken_only.connect(
        Place { space: broken_mid, pos: [840., 0., 1.] },
        Place { space: world_a, pos: [220., 50., 1.] },
        edge(0x9912, 0x9913, [840., 0., 1.], [220., 50., 1.]),
    );
    let params = fnv_nav::PathParams {
        refused_doors: vec![barrier_ref],
        opens_doors: true,
        open_locked: true,
        ..default()
    };
    assert!(
        route_for_mode(
            crate::nav::OblivionNavMode::Hybrid,
            &broken_only,
            from,
            goal,
            &params,
            &fnv_nav::NavGraph::default(),
            &mut phys,
            None,
            &[],
        )
        .is_err(),
        "disconnected middle interior must NOT be treated as a valid portal bypass"
    );

    // Case B: Shorter 2-hop locked path (A -> locked_mid -> A) vs longer 3-hop unlocked path
    // (A -> unlock_mid1 -> unlock_mid2 -> A, sharing unlock_mid2 with a locked shortcut from locked_mid!).
    let door_locked_in = 0x9920;
    let door_locked_mid_to_u2 = 0x9921;
    let door_u1_in = 0x9930;
    let door_u1_to_u2 = 0x9931;
    let door_u2_out = 0x9932;

    grids.connect(
        Place { space: world_a, pos: [10., 50., 1.] },
        Place { space: locked_mid, pos: [0., 0., 1.] },
        edge(door_locked_in, 0x992A, [10., 50., 1.], [0., 0., 1.]),
    );
    grids.connect(
        Place { space: locked_mid, pos: [100., 0., 1.] },
        Place { space: unlock_mid2, pos: [0., 0., 1.] },
        edge(door_locked_mid_to_u2, 0x992B, [100., 0., 1.], [0., 0., 1.]),
    );
    grids.connect(
        Place { space: world_a, pos: [10., -50., 1.] },
        Place { space: unlock_mid1, pos: [0., 0., 1.] },
        edge(door_u1_in, 0x993A, [10., -50., 1.], [0., 0., 1.]),
    );
    grids.connect(
        Place { space: unlock_mid1, pos: [100., 0., 1.] },
        Place { space: unlock_mid2, pos: [0., 0., 1.] },
        edge(door_u1_to_u2, 0x993B, [100., 0., 1.], [0., 0., 1.]),
    );
    grids.connect(
        Place { space: unlock_mid2, pos: [100., 0., 1.] },
        Place { space: world_a, pos: [220., -50., 1.] },
        edge(door_u2_out, 0x993C, [100., 0., 1.], [220., -50., 1.]),
    );
    let mut nav = fnv_nav::NavGraph::default();
    nav.door_locks.insert(
        door_locked_in,
        fnv_nav::graph::DoorLock { level: 50, key: None },
    );

    let (chosen, _) = route_for_mode(
        crate::nav::OblivionNavMode::Hybrid,
        &grids,
        from,
        goal,
        &params,
        &nav,
        &mut phys,
        None,
        &[],
    )
    .expect("longer unlocked 3-hop bypass must succeed");
    assert_eq!(
        chosen.legs[0].door.map(|d| d.door),
        Some(door_u1_in),
        "unlocked alternative must beat shorter locked path"
    );
    assert_eq!(chosen.legs.len(), 4);
}

#[test]
fn unrelated_scripted_blocking_acti_is_never_activated_on_barrier_detour() {
    use fnv_script::FunctionTable;
    use std::path::Path;

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let fn_table = FunctionTable::load(&repo_root.join("schemas/script/functions.json"))
        .expect("functions.json");

    struct EmptyEnv;
    impl fnv_script::compile::Env for EmptyEnv {
        fn form(&self, _: &str) -> Option<fnv_script::compile::FormInfo> { None }
        fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> { None }
        fn editor_id(&self, _: u32) -> Option<String> { None }
        fn local_form(&self, _: u32) -> Option<u32> { None }
        fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> { None }
    }

    let scpt_id = 0x0000_9A01u32;
    let acti_base = 0x0000_9A02u32;
    let switch_base = 0x0000_9A03u32;
    let trap_ref = 0x0000_9A10u32;
    let linked_barrier_ref = 0x0000_9A11u32;
    let switch_ref = 0x0000_9A12u32;
    let cell_id = 0x0000_9A20u32;

    let src = "scn TrapBarrierScr\nshort fired\nBegin OnActivate\nset fired to fired + 1\nEnd\n";
    let compiled = fnv_script::compile::compile(src, &fn_table, &EmptyEnv, None);
    assert!(compiled.errors().next().is_none(), "{:?}", compiled.diags);
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
    let mut sbody = sub(b"EDID", b"TrapBarrierScr\0");
    sbody.extend(sub(b"SCHR", &schr));
    sbody.extend(sub(b"SCDA", &compiled.bytes));
    sbody.extend(sub(b"SCTX", src.as_bytes()));

    let mut bytes = header(true, &[]);
    bytes.extend(grup_top(b"SCPT", &rec(b"SCPT", scpt_id, &sbody, true), true));
    let mut abody = sub(b"EDID", b"MecanismoOculto01\0");
    abody.extend(sub(b"SCRI", &scpt_id.to_le_bytes()));
    let mut actis = rec(b"ACTI", acti_base, &abody, true);
    actis.extend(rec(b"ACTI", switch_base, &sub(b"EDID", b"Palanca01\0"), true));
    bytes.extend(grup_top(b"ACTI", &actis, true));
    bytes.extend(grup_top(
        b"NPC_",
        &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Walker\0"), true),
        true,
    ));

    let mut placed = Vec::new();
    // Unrelated scripted ACTI barrier with NO linked switch.
    let mut r_trap = sub(b"NAME", &acti_base.to_le_bytes());
    r_trap.extend(sub(b"DATA", &[0u8; 24]));
    placed.extend(rec(b"REFR", trap_ref, &r_trap, true));
    // Barrier WITH explicit XESP link from switch_ref.
    let mut r_bar = sub(b"NAME", &acti_base.to_le_bytes());
    r_bar.extend(sub(b"DATA", &[0u8; 24]));
    placed.extend(rec(b"REFR", linked_barrier_ref, &r_bar, true));
    let mut r_sw = sub(b"NAME", &switch_base.to_le_bytes());
    let mut xesp = [0u8; 8];
    xesp[0..4].copy_from_slice(&linked_barrier_ref.to_le_bytes());
    r_sw.extend(sub(b"XESP", &xesp));
    r_sw.extend(sub(b"DATA", &[0u8; 24]));
    placed.extend(rec(b"REFR", switch_ref, &r_sw, true));

    let mut cell = rec(b"CELL", cell_id, &sub(b"EDID", b"TrapCell\0"), true);
    cell.extend(group(cell_id, 6, &group(cell_id, 8, &placed, true), true));
    bytes.extend(grup_top(b"CELL", &cell, true));

    let plugin = fnv_esm::Plugin::parse(&bytes, "Trap.esm".into()).unwrap();
    let mut state = ScriptState::over_plugins(&[plugin]);
    let game = &mut state.rt.as_mut().unwrap().game;

    // Repeated stall decisions on the unrelated scripted ACTI MUST refuse & detour
    // without ever activating it (`events` / `OnActivate` stays strictly 0).
    let mut tried = Vec::new();
    let mut replans = 0u8;
    for _ in 0..3 {
        let action = physical_barrier_action(game, trap_ref, Some(FormId(0x9A99)));
        assert_eq!(action, PhysicalBarrierAction::RefuseAndDetour);
        let _ = retry_refused_door(&mut tried, trap_ref, "closed physical barrier", &mut replans, 3);
    }
    let fired_count = |g: &Game<'_>| {
        g.events
            .iter()
            .filter(|ev| {
                matches!(
                    &ev.kind,
                    fnv_game::trace::EventKind::BlockRun { block, on: Some(r), .. }
                        if *r == FormId(trap_ref) && block.eq_ignore_ascii_case("OnActivate")
                )
            })
            .count()
    };
    assert_eq!(fired_count(game), 0, "unrelated scripted ACTI must NEVER be activated");
    assert_eq!(tried.len(), 1);
    assert_eq!(tried[0].0, trap_ref);

    // Cold save/restore preserves untouched state (still 0 activations).
    let snap = game.snapshot();
    let restored = Game::restore(
        game.data,
        fnv_sim::World::restore(game.world.forms, game.world.placed, &snap.sim).unwrap(),
        Default::default(),
        &snap,
    )
    .unwrap();
    assert_eq!(fired_count(&restored), 0);
    assert_eq!(
        physical_barrier_action(&restored, trap_ref, Some(FormId(0x9A99))),
        PhysicalBarrierAction::RefuseAndDetour
    );

    // Explicit interaction target ignores barrier refusal; verified linked switch
    // returns ONLY the exact verified same-cell linked switch FormId list.
    assert_eq!(
        physical_barrier_action(game, trap_ref, Some(FormId(trap_ref))),
        PhysicalBarrierAction::Ignore
    );
    assert_eq!(
        physical_barrier_action(game, linked_barrier_ref, Some(FormId(0x9A99))),
        PhysicalBarrierAction::TryVerifiedSwitch(vec![FormId(switch_ref)])
    );
    // Unrelated scripted ACTI (`trap_ref`) is NEVER included in verified_barrier_switches.
    assert_eq!(
        verified_barrier_switches(game, linked_barrier_ref),
        vec![FormId(switch_ref)]
    );
}

#[test]
fn inaccessible_verified_switch_never_authorizes_reachable_unrelated_referencing_script() {
    use fnv_script::FunctionTable;
    use std::path::Path;

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let fn_table = FunctionTable::load(&repo_root.join("schemas/script/functions.json"))
        .expect("functions.json");

    struct EmptyEnv;
    impl fnv_script::compile::Env for EmptyEnv {
        fn form(&self, _: &str) -> Option<fnv_script::compile::FormInfo> { None }
        fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> { None }
        fn editor_id(&self, _: u32) -> Option<String> { None }
        fn local_form(&self, _: u32) -> Option<u32> { None }
        fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> { None }
    }

    let barrier_base = 0x0009_E001u32;
    let verified_sw_base = 0x0009_E002u32;
    let unrelated_sw_base = 0x0009_E003u32;
    let unrelated_scpt = 0x0009_E004u32;

    let src = "scn UnrelatedRefScpt\nshort fired\nBegin OnActivate\nset fired to fired + 1\nEnd\n";
    let compiled = fnv_script::compile::compile(src, &fn_table, &EmptyEnv, None);
    assert!(compiled.errors().next().is_none(), "{:?}", compiled.diags);
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
    let mut scpt_body = sub(b"EDID", b"UnrelatedRefScpt\0");
    scpt_body.extend(sub(b"SCHR", &schr));
    scpt_body.extend(sub(b"SCDA", &compiled.bytes));
    scpt_body.extend(sub(b"SCTX", src.as_bytes()));

    let mut bytes = header(true, &[]);
    bytes.extend(grup_top(b"SCPT", &rec(b"SCPT", unrelated_scpt, &scpt_body, true), true));

    let mut actis = Vec::new();
    actis.extend(rec(b"ACTI", barrier_base, &sub(b"EDID", b"BarrierBase\0"), true));
    actis.extend(rec(b"ACTI", verified_sw_base, &sub(b"EDID", b"VerifiedSwBase\0"), true));
    let mut unrel_acti = sub(b"EDID", b"UnrelatedSwBase\0");
    unrel_acti.extend(sub(b"SCRI", &unrelated_scpt.to_le_bytes()));
    actis.extend(rec(b"ACTI", unrelated_sw_base, &unrel_acti, true));
    bytes.extend(grup_top(b"ACTI", &actis, true));
    bytes.extend(grup_top(
        b"NPC_",
        &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Walker\0"), true),
        true,
    ));

    let cell_a = 0x0009_E010u32;
    let cell_b = 0x0009_E011u32;
    let barrier_ref = 0x0009_E020u32;
    let verified_sw_ref = 0x0009_E021u32;
    let unrelated_sw_ref = 0x0009_E022u32;
    let out_of_cell_parent_ref = 0x0009_E023u32;

    let mut placed_a = Vec::new();
    let mut r_bar = sub(b"EDID", b"BarrierRef\0");
    r_bar.extend(sub(b"NAME", &barrier_base.to_le_bytes()));
    let mut xapr = [0u8; 8];
    xapr[0..4].copy_from_slice(&out_of_cell_parent_ref.to_le_bytes());
    r_bar.extend(sub(b"XAPR", &xapr));
    r_bar.extend(sub(b"DATA", &[0u8; 24]));
    placed_a.extend(rec(b"REFR", barrier_ref, &r_bar, true));

    // Verified linked switch in cell_a, positioned behind a solid wall at x = 400.
    let mut r_ver = sub(b"NAME", &verified_sw_base.to_le_bytes());
    let mut xesp = [0u8; 8];
    xesp[0..4].copy_from_slice(&barrier_ref.to_le_bytes());
    r_ver.extend(sub(b"XESP", &xesp));
    let mut ver_data = [0u8; 24];
    ver_data[0..4].copy_from_slice(&400.0f32.to_le_bytes());
    ver_data[8..12].copy_from_slice(&40.0f32.to_le_bytes());
    r_ver.extend(sub(b"DATA", &ver_data));
    placed_a.extend(rec(b"REFR", verified_sw_ref, &r_ver, true));

    // Unrelated reachable scripted ACTI in cell_a at x = 32 (right beside player!).
    let mut r_unrel = sub(b"NAME", &unrelated_sw_base.to_le_bytes());
    let mut unrel_data = [0u8; 24];
    unrel_data[0..4].copy_from_slice(&32.0f32.to_le_bytes());
    unrel_data[8..12].copy_from_slice(&40.0f32.to_le_bytes());
    r_unrel.extend(sub(b"DATA", &unrel_data));
    placed_a.extend(rec(b"REFR", unrelated_sw_ref, &r_unrel, true));

    let mut placed_b = Vec::new();
    let mut r_out = sub(b"NAME", &verified_sw_base.to_le_bytes());
    r_out.extend(sub(b"DATA", &[0u8; 24]));
    placed_b.extend(rec(b"REFR", out_of_cell_parent_ref, &r_out, true));

    let mut cells = Vec::new();
    let mut ca = rec(b"CELL", cell_a, &sub(b"EDID", b"SwitchCellA\0"), true);
    ca.extend(group(cell_a, 6, &group(cell_a, 8, &placed_a, true), true));
    cells.extend(ca);
    let mut cb = rec(b"CELL", cell_b, &sub(b"EDID", b"SwitchCellB\0"), true);
    cb.extend(group(cell_b, 6, &group(cell_b, 8, &placed_b, true), true));
    cells.extend(cb);
    bytes.extend(grup_top(b"CELL", &cells, true));

    let plugin = fnv_esm::Plugin::parse(&bytes, "SwitchAllowlist.esm".into()).unwrap();
    let mut state = ScriptState::over_plugins(&[plugin]);
    let game = &mut state.rt.as_mut().unwrap().game;

    let action = physical_barrier_action(game, barrier_ref, Some(FormId(0x9E99)));
    let PhysicalBarrierAction::TryVerifiedSwitch(allowed) = action else {
        panic!("expected TryVerifiedSwitch, got {action:?}");
    };
    assert_eq!(allowed, vec![FormId(verified_sw_ref)]);
    assert!(switch_allowed_by_verified_list(Some(&allowed), FormId(verified_sw_ref)));
    assert!(
        !switch_allowed_by_verified_list(Some(&allowed), FormId(unrelated_sw_ref)),
        "unrelated referencing OnActivate script must be rejected by verified allowlist"
    );
    assert!(
        !switch_allowed_by_verified_list(Some(&allowed), FormId(out_of_cell_parent_ref)),
        "out-of-cell activate parent must be rejected by verified allowlist"
    );

    // Verified switch is sealed behind a solid wall at x = 200 -> unreachable!
    let mut phys = scene();
    assert!(phys.world.add_static_box(1, [200., 0., -8.], [500., 120., 8.]));
    assert!(phys.world.add_static_box(2, [200., 0., 80.], [10., 200., 100.]));
    phys.world.update_queries();
    let unreachable_pose = switch_pose(
        &mut phys,
        Space::Interior(cell_a),
        [0., 0., 1.],
        [400., 0., 40.],
        |_phys, _at| false,
    );
    assert!(unreachable_pose.is_none());

    // Confirm zero OnActivate events ever fired on the unrelated referencing script.
    let unrelated_fires = game
        .events
        .iter()
        .filter(|ev| {
            matches!(
                &ev.kind,
                fnv_game::trace::EventKind::BlockRun { block, on: Some(r), .. }
                    if *r == FormId(unrelated_sw_ref) && block.eq_ignore_ascii_case("OnActivate")
            )
        })
        .count();
    assert_eq!(unrelated_fires, 0);
}

#[test]
fn portal_queue_preserves_far_exit_across_reciprocal_doors_handles_sealed_and_bounds_oscillation() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let pt = |pos| PathGridPoint { pos, connection_count: 2, auto_generated: false, enabled: true };
    let edge = |door, to_door, door_at, arrival| fnv_nav::graph::DoorEdge {
        door,
        to_door,
        arrival,
        arrival_heading: 0.,
        to: 0,
        door_at: Some(door_at),
    };

    let world_a = Space::World(220);
    let mid_b = Space::Interior(320);
    let from_a = Place { space: world_a, pos: [0., 0., 1.] };
    let goal_a = Place { space: world_a, pos: [240., 0., 1.] };
    let barrier_ref = 0x0009_B001u32;

    // World A sealed at x = 120 by closed barrier_ref.
    // Interior B has THREE exits back to World A:
    //   - door_recip (0x9B11) RIGHT AT arrival (0, 0, 1) -> leads back to blocked side (10, 60, 1) (NEAREST!)
    //   - door_far   (0x9B20) at (120, 0, 1) -> leads to goal side (220, 60, 1)
    //   - door_alt   (0x9B30) at (0, 120, 1) -> alternate exit to goal side (220, -60, 1)
    let door_in = 0x9B10;
    let door_recip = 0x9B11;
    let door_far = 0x9B20;
    let door_alt = 0x9B30;

    let grid_a = PathGrid {
        cell: 220,
        form_id: 221,
        points: vec![
            pt([0., 0., 1.]),
            pt([240., 0., 1.]),
            pt([10., 60., 1.]),
            pt([220., 60., 1.]),
            pt([220., -60., 1.]),
        ],
        adjacency: vec![vec![1, 2], vec![0, 3, 4], vec![0], vec![1], vec![1]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let grid_b = PathGrid {
        cell: 320,
        form_id: 321,
        points: vec![pt([0., 0., 1.]), pt([120., 0., 1.]), pt([0., 120., 1.])],
        adjacency: vec![vec![1, 2], vec![0], vec![0]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let mut grids = fnv_nav::pathgrid::PathGrids::assemble(
        [(220, grid_a), (320, grid_b)].into(),
        |id| Some(if id == 220 { world_a } else { mid_b }),
    );
    grids.connect(
        Place { space: world_a, pos: [10., 60., 1.] },
        Place { space: mid_b, pos: [0., 0., 1.] },
        edge(door_in, door_recip, [10., 60., 1.], [0., 0., 1.]),
    );
    // Nearer reciprocal return door right at mid_b's arrival!
    grids.connect(
        Place { space: mid_b, pos: [0., 0., 1.] },
        Place { space: world_a, pos: [10., 60., 1.] },
        edge(door_recip, door_in, [0., 0., 1.], [10., 60., 1.]),
    );
    grids.connect(
        Place { space: mid_b, pos: [120., 0., 1.] },
        Place { space: world_a, pos: [220., 60., 1.] },
        edge(door_far, 0x9B21, [120., 0., 1.], [220., 60., 1.]),
    );
    grids.connect(
        Place { space: mid_b, pos: [0., 120., 1.] },
        Place { space: world_a, pos: [220., -60., 1.] },
        edge(door_alt, 0x9B31, [0., 120., 1.], [220., -60., 1.]),
    );

    let nav = fnv_nav::NavGraph::default();
    let mut phys_a = scene();
    assert!(phys_a.world.add_static_box(1, [120., 0., -8.], [180., 140., 8.]));
    assert!(phys_a.world.add_static_box(barrier_ref, [120., 0., 80.], [6., 160., 80.]));
    phys_a.world.update_queries();

    let params = fnv_nav::PathParams {
        refused_doors: vec![barrier_ref],
        opens_doors: true,
        ..default()
    };

    // 1. Plan in World A -> installs [door_in (A->B), door_far (B->A)] in queue.
    let mut queue = PlannedPortalQueue::default();
    let mut failed_door = None;
    let (path_a, _) = route_for_mode_with_portal_queue(
        &mut queue,
        crate::nav::OblivionNavMode::Hybrid,
        &grids,
        from_a,
        goal_a,
        &params,
        &nav,
        &mut phys_a,
        None,
        &[],
        &mut failed_door,
    )
    .expect("initial portal bypass in A must succeed");
    assert_eq!(failed_door, None);
    assert_eq!(path_a.legs[0].door.map(|d| d.door), Some(door_in));
    assert_eq!(path_a.legs[1].door.map(|d| d.door), Some(door_far));

    // Simulate Follower crossing door_in into Interior B!
    let mut follower_a = fnv_nav::Follower::new(path_a);
    assert!(matches!(follower_a.steer([10., 60., 1.]), fnv_nav::Steer::Door(d) if d.door == door_in));
    queue.on_crossed(Some(door_in), mid_b).expect("transition 1 within cap");
    assert_eq!(queue.next_step().map(|s| s.door.door), Some(door_far));

    // 2. Loaded Interior B has open floor: replanning via queue MUST preserve `door_far`
    // and NOT bounce back through the nearer reciprocal `door_recip`!
    let mut phys_b = scene();
    assert!(phys_b.world.add_static_box(1, [60., 60., -8.], [180., 180., 8.]));
    phys_b.world.update_queries();
    let (path_b, _) = route_for_mode_with_portal_queue(
        &mut queue,
        crate::nav::OblivionNavMode::Hybrid,
        &grids,
        Place { space: mid_b, pos: [0., 0., 1.] },
        goal_a,
        &params,
        &nav,
        &mut phys_b,
        None,
        &[],
        &mut failed_door,
    )
    .expect("continuing planned bypass inside B must succeed");
    assert_eq!(failed_door, None);
    assert_eq!(
        path_b.legs[0].door.map(|d| d.door),
        Some(door_far),
        "queue must preserve far exit across load boundary instead of taking nearer reciprocal door"
    );

    // Cross door_far back into World A on the goal side and finish directly to goal_a!
    let mut follower_b = fnv_nav::Follower::new(path_b);
    assert!(matches!(follower_b.steer([120., 0., 1.]), fnv_nav::Steer::Door(d) if d.door == door_far));
    queue.on_crossed(Some(door_far), world_a).expect("transition 2 within cap");
    assert_eq!(queue.next_step(), None);
    let (path_a_goal, _) = route_for_mode_with_portal_queue(
        &mut queue,
        crate::nav::OblivionNavMode::Hybrid,
        &grids,
        Place { space: world_a, pos: [220., 60., 1.] },
        goal_a,
        &params,
        &nav,
        &mut phys_a,
        None,
        &[],
        &mut failed_door,
    )
    .expect("goal side of A must route directly to goal");
    assert_eq!(path_a_goal.legs.len(), 1);

    // 3. Sealed exit discovered once Interior B loads: place a refused barrier wall across x = 60
    // sealing door_far in B. Revalidation must refuse door_far cleanly (`failed_door == Some(door_far)`)
    // and re-route through the alternate exit instead of looping!
    let seal_ref = 0x0009_B099u32;
    assert!(phys_b.world.add_static_box(seal_ref, [60., 60., 80.], [6., 200., 80.]));
    phys_b.world.update_queries();
    let mut sealed_queue = PlannedPortalQueue::default();
    let (initial, _) = route_for_mode_with_portal_queue(
        &mut sealed_queue,
        crate::nav::OblivionNavMode::Hybrid,
        &grids,
        from_a,
        goal_a,
        &params,
        &nav,
        &mut phys_a,
        None,
        &[],
        &mut failed_door,
    )
    .unwrap();
    assert_eq!(initial.legs[1].door.map(|d| d.door), Some(door_far));
    sealed_queue.on_crossed(Some(door_in), mid_b).unwrap();

    let params_b = fnv_nav::PathParams {
        refused_doors: vec![barrier_ref, seal_ref, door_recip],
        opens_doors: true,
        ..default()
    };
    let (rerouted_b, _) = route_for_mode_with_portal_queue(
        &mut sealed_queue,
        crate::nav::OblivionNavMode::Hybrid,
        &grids,
        Place { space: mid_b, pos: [0., 0., 1.] },
        goal_a,
        &params_b,
        &nav,
        &mut phys_b,
        None,
        &[],
        &mut failed_door,
    )
    .expect("sealed planned exit must fall back to alternate open exit");
    assert_eq!(failed_door, Some(door_far));
    assert_eq!(rerouted_b.legs[0].door.map(|d| d.door), Some(door_alt));

    // 4. Oscillation bound: active portal bypasses refuse crossing #9 before crossing
    // and also abort in `on_crossed` if an external/scripted 9th crossing occurs.
    let mut osc = PlannedPortalQueue::default();
    let (bypass_path, _) = route_for_mode_with_portal_queue(
        &mut osc,
        crate::nav::OblivionNavMode::Hybrid,
        &grids,
        from_a,
        goal_a,
        &params,
        &nav,
        &mut phys_a,
        None,
        &[],
        &mut failed_door,
    )
    .expect("initial bypass install");
    assert!(osc.is_bypass_active());
    assert_eq!(bypass_path.legs[0].door.map(|d| d.door), Some(door_in));
    for _ in 0..MAX_PORTAL_TRANSITIONS {
        assert!(osc.on_crossed(Some(door_in), mid_b).is_ok());
    }
    assert_eq!(osc.bypass_transitions(), MAX_PORTAL_TRANSITIONS);
    // Before crossing #9, route planner refuses another bypass crossing cleanly.
    assert!(route_for_mode_with_portal_queue(
        &mut osc,
        crate::nav::OblivionNavMode::Hybrid,
        &grids,
        from_a,
        goal_a,
        &params,
        &nav,
        &mut phys_a,
        None,
        &[],
        &mut failed_door,
    )
    .is_err());
    // And an external/scripted 9th crossing also aborts cleanly.
    assert!(osc.on_crossed(Some(door_recip), world_a).is_err());
    assert_eq!(osc.next_step(), None);
}

#[test]
fn portal_bypass_does_not_prune_second_entrance_into_split_interior_and_aligns_pgrd_cost() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let pt = |pos| PathGridPoint { pos, connection_count: 2, auto_generated: false, enabled: true };
    let edge = |door, to_door, door_at, arrival| fnv_nav::graph::DoorEdge {
        door,
        to_door,
        arrival,
        arrival_heading: 0.,
        to: 0,
        door_at: Some(door_at),
    };

    let world_a = Space::World(230);
    let split_b = Space::Interior(330);
    let from_a = Place { space: world_a, pos: [0., 0., 1.] };
    let goal_a = Place { space: world_a, pos: [240., 0., 1.] };
    let barrier_ref = 0x0009_C001u32;

    let near_entry = 0x9C10;
    let far_entry = 0x9C20;
    let door_far = 0x9C30;

    // World A sealed at x = 120. Two unlocked entrances into split Interior B:
    //   - near_entry at (10, 40, 1)  (distance ~41) -> enters Room 1 of B (disconnected from door_far)
    //   - far_entry  at (10, -80, 1) (distance ~81) -> enters Room 2 of B (connected to door_far -> goal side)
    let grid_a = PathGrid {
        cell: 230,
        form_id: 231,
        points: vec![
            pt([0., 0., 1.]),
            pt([240., 0., 1.]),
            pt([10., 40., 1.]),
            pt([10., -80., 1.]),
            pt([220., 60., 1.]),
        ],
        adjacency: vec![vec![1, 2, 3], vec![0, 4], vec![0], vec![0], vec![1]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let grid_b = PathGrid {
        cell: 330,
        form_id: 331,
        points: vec![
            // Room 1 (disconnected dead-end)
            pt([0., 0., 1.]),
            pt([40., 0., 1.]),
            // Room 2 (connected to door_far)
            pt([0., 200., 1.]),
            pt([120., 200., 1.]),
        ],
        adjacency: vec![vec![1], vec![0], vec![3], vec![2]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let mut grids = fnv_nav::pathgrid::PathGrids::assemble(
        [(230, grid_a), (330, grid_b)].into(),
        |id| Some(if id == 230 { world_a } else { split_b }),
    );
    grids.connect(
        Place { space: world_a, pos: [10., 40., 1.] },
        Place { space: split_b, pos: [0., 0., 1.] },
        edge(near_entry, 0x9C11, [10., 40., 1.], [0., 0., 1.]),
    );
    grids.connect(
        Place { space: world_a, pos: [10., -80., 1.] },
        Place { space: split_b, pos: [0., 200., 1.] },
        edge(far_entry, 0x9C21, [10., -80., 1.], [0., 200., 1.]),
    );
    grids.connect(
        Place { space: split_b, pos: [120., 200., 1.] },
        Place { space: world_a, pos: [220., 60., 1.] },
        edge(door_far, 0x9C31, [120., 200., 1.], [220., 60., 1.]),
    );

    let nav = fnv_nav::NavGraph::default();
    let mut phys_a = scene();
    assert!(phys_a.world.add_static_box(1, [120., 0., -8.], [180., 160., 8.]));
    assert!(phys_a.world.add_static_box(barrier_ref, [120., 0., 80.], [6., 180., 80.]));
    phys_a.world.update_queries();

    let params = fnv_nav::PathParams {
        refused_doors: vec![barrier_ref],
        opens_doors: true,
        ..default()
    };
    let (path, _) = route_for_mode(
        crate::nav::OblivionNavMode::Hybrid,
        &grids,
        from_a,
        goal_a,
        &params,
        &nav,
        &mut phys_a,
        None,
        &[],
    )
    .expect("far unlocked entrance into Room 2 of split interior must not be pruned by Room 1");
    assert_eq!(path.legs.len(), 3);
    assert_eq!(path.legs[0].door.map(|d| d.door), Some(far_entry));
    assert_eq!(path.legs[1].door.map(|d| d.door), Some(door_far));

    // Aligned PGRD ranking cost: two unlocked single-hop interiors connecting World A:
    //   - B_zig: shorter straight-line door separation (40), but winding PGRD route (640)
    //   - B_direct: longer straight-line door separation (120), but direct PGRD route (120)
    // The planner must rank by actual PGRD route length (matching search priority), pick B_direct,
    // and report `path.length` equal to `entry_path.length + leg_dist + tail_path.length`.
    let world_r = Space::World(235);
    let zig_b = Space::Interior(335);
    let direct_b = Space::Interior(336);
    let r_barrier = 0x0009_C501u32;
    let zig_in = 0x9C50;
    let zig_out = 0x9C51;
    let dir_in = 0x9C60;
    let dir_out = 0x9C61;

    let grid_r = PathGrid {
        cell: 235,
        form_id: 236,
        points: vec![
            pt([0., 0., 1.]),
            pt([240., 0., 1.]),
            pt([10., 40., 1.]),
            pt([10., -50., 1.]),
            pt([220., 40., 1.]),
            pt([220., -50., 1.]),
        ],
        adjacency: vec![vec![1, 2, 3], vec![0, 4, 5], vec![0], vec![0], vec![1], vec![1]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let grid_zig = PathGrid {
        cell: 335,
        form_id: 336,
        points: vec![
            pt([0., 0., 1.]),
            pt([0., 300., 1.]),
            pt([40., 300., 1.]),
            pt([40., 0., 1.]),
        ],
        adjacency: vec![vec![1], vec![0, 2], vec![1, 3], vec![2]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let grid_dir = PathGrid {
        cell: 336,
        form_id: 337,
        points: vec![pt([0., 0., 1.]), pt([120., 0., 1.])],
        adjacency: vec![vec![1], vec![0]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let mut r_grids = fnv_nav::pathgrid::PathGrids::assemble(
        [(235, grid_r), (335, grid_zig), (336, grid_dir)].into(),
        |id| {
            Some(match id {
                235 => world_r,
                335 => zig_b,
                _ => direct_b,
            })
        },
    );
    r_grids.connect(
        Place { space: world_r, pos: [10., 40., 1.] },
        Place { space: zig_b, pos: [0., 0., 1.] },
        edge(zig_in, 0x9C52, [10., 40., 1.], [0., 0., 1.]),
    );
    r_grids.connect(
        Place { space: zig_b, pos: [40., 0., 1.] },
        Place { space: world_r, pos: [220., 40., 1.] },
        edge(zig_out, 0x9C53, [40., 0., 1.], [220., 40., 1.]),
    );
    r_grids.connect(
        Place { space: world_r, pos: [10., -50., 1.] },
        Place { space: direct_b, pos: [0., 0., 1.] },
        edge(dir_in, 0x9C62, [10., -50., 1.], [0., 0., 1.]),
    );
    r_grids.connect(
        Place { space: direct_b, pos: [120., 0., 1.] },
        Place { space: world_r, pos: [220., -50., 1.] },
        edge(dir_out, 0x9C63, [120., 0., 1.], [220., -50., 1.]),
    );
    let mut phys_r = scene();
    assert!(phys_r.world.add_static_box(1, [120., 0., -8.], [180., 160., 8.]));
    assert!(phys_r.world.add_static_box(r_barrier, [120., 0., 80.], [6., 180., 80.]));
    phys_r.world.update_queries();
    let r_params = fnv_nav::PathParams {
        refused_doors: vec![r_barrier],
        opens_doors: true,
        ..default()
    };
    let (ranked, _) = route_for_mode(
        crate::nav::OblivionNavMode::Hybrid,
        &r_grids,
        Place { space: world_r, pos: [0., 0., 1.] },
        Place { space: world_r, pos: [240., 0., 1.] },
        &r_params,
        &nav,
        &mut phys_r,
        None,
        &[],
    )
    .expect("direct PGRD bypass must succeed");
    assert_eq!(
        ranked.legs[0].door.map(|d| d.door),
        Some(dir_in),
        "planner must rank by actual PGRD route length, choosing direct 120u interior over 640u zigzag"
    );
    assert_eq!(ranked.legs[1].door.map(|d| d.door), Some(dir_out));
    let expected_len = (10.0f32.hypot(50.0)) + 120.0 + (20.0f32.hypot(50.0));
    assert!(
        (ranked.length - expected_len).abs() < 1.0,
        "aligned path.length ({}) must equal exact PGRD sum ({})",
        ranked.length,
        expected_len
    );
}

#[test]
fn normal_non_bypass_multi_door_walk_is_not_aborted_by_bypass_transition_cap() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let pt = |pos| PathGridPoint { pos, connection_count: 2, auto_generated: false, enabled: true };
    let edge = |door, to_door, door_at, arrival| fnv_nav::graph::DoorEdge {
        door,
        to_door,
        arrival,
        arrival_heading: 0.,
        to: 0,
        door_at: Some(door_at),
    };

    // Linear 10-door chain across 11 interiors (more than MAX_PORTAL_TRANSITIONS = 8),
    // with ZERO same-space physical barrier bypasses.
    let count = usize::from(MAX_PORTAL_TRANSITIONS) + 3;
    let mut raw = std::collections::BTreeMap::new();
    for i in 0..count {
        let cid = 400 + i as u32;
        raw.insert(
            cid,
            PathGrid {
                cell: cid,
                form_id: cid + 1000,
                points: vec![pt([0., 0., 1.]), pt([100., 0., 1.])],
                adjacency: vec![vec![1], vec![0]],
                inter_cell: vec![],
                ref_links: vec![],
            },
        );
    }
    let mut grids = fnv_nav::pathgrid::PathGrids::assemble(raw, |id| Some(Space::Interior(id)));
    for i in 0..(count - 1) {
        let a = Space::Interior(400 + i as u32);
        let b = Space::Interior(401 + i as u32);
        let door = 0x9D00 + i as u32;
        grids.connect(
            Place { space: a, pos: [100., 0., 1.] },
            Place { space: b, pos: [0., 0., 1.] },
            edge(door, door + 0x100, [100., 0., 1.], [0., 0., 1.]),
        );
    }

    let nav = fnv_nav::NavGraph::default();
    let mut phys = scene();
    assert!(phys.world.add_static_box(1, [50., 0., -8.], [120., 80., 8.]));
    phys.world.update_queries();
    let params = fnv_nav::PathParams { opens_doors: true, ..default() };

    let goal = Place {
        space: Space::Interior(400 + (count - 1) as u32),
        pos: [100., 0., 1.],
    };
    let mut queue = PlannedPortalQueue::default();
    let mut failed_door = None;
    for i in 0..(count - 1) {
        let here = Place { space: Space::Interior(400 + i as u32), pos: [0., 0., 1.] };
        let (path, _) = route_for_mode_with_portal_queue(
            &mut queue,
            crate::nav::OblivionNavMode::Hybrid,
            &grids,
            here,
            goal,
            &params,
            &nav,
            &mut phys,
            None,
            &[],
            &mut failed_door,
        )
        .expect("normal multi-door leg must remain routable");
        let expected_door = 0x9D00 + i as u32;
        assert_eq!(path.legs[0].door.map(|d| d.door), Some(expected_door));
        let next_space = Space::Interior(401 + i as u32);
        queue
            .on_crossed(Some(expected_door), next_space)
            .expect("normal non-bypass multi-door chain must not hit bypass transition cap");
    }
    assert_eq!(queue.next_step(), None);
}

#[test]
fn t330_nonplayer_creature_blow_reaches_the_damage_consumer() {
    use crate::ai::{OblivionAiSystemState, OblivionNpcAiState, step_scripted_ai, sync_actor_packages};
    use crate::oblivion_combat::{OblivionCombatSfxRequest, OblivionShieldSparkRequest};
    use fnv_game::awareness::{Awareness, State as Alert, Target};
    use nvf_play::combat::{ActorHit, ActorStrike, CombatStats, ForcedHitReaction, HitFeedback};
    use nvf_play::sim::SimState;
    let mut script = fixture(true, 6100, "Test", false);
    let g = &mut script.rt.as_mut().unwrap().game;
    let (attacker, victim) = (FormId(6105), FormId(6106));
    let mut state = OblivionAiSystemState::default();
    for (id, x) in [(attacker, 0.), (victim, 360.)] {
        g.world.get(id).unwrap().pos = [x, 0., 0.];
        state.npcs.insert(id, OblivionNpcAiState {
            form_id: id, pos: [x, 0., 0.], cell_id: 6107, is_creature: id == attacker,
            confidence: 100, aggression: 0, ..Default::default()
        });
    }
    let mut alert = Awareness { state: Alert::Combat, fighting: Some(victim), ..Default::default() };
    alert.targets.insert(victim, Target {
        band: fnv_game::detection::Band::Detected, value: 100., at: [360., 0., 0.],
        detected: Some(0.), hidden_since: None,
    });
    g.awareness.actors.insert(attacker, alert);
    g.awareness.engage.insert(attacker, (80., 100.));
    sync_actor_packages(g, &mut state);
    assert_eq!(state.melee_pursuit.get(&attacker), Some(&(victim, 80.)));
    let mut pending = Vec::new();
    let mut cooldown = 0.0;
    let mut strikes = Vec::new();
    let dt = 1. / 60.;
    for _ in 0..120 {
        step_scripted_ai(&mut state, dt, |id| (id == victim, false));
        let delta = Vec3::from(state.npcs[&victim].pos) - Vec3::from(state.npcs[&attacker].pos);
        let near = delta.truncate().length() <= g.awareness.engage[&attacker].1;
        cooldown -= dt;
        for (_, blow) in ActorStrike::take_due(&mut pending, dt) {
            if near { strikes.push(blow); }
        }
        if ActorStrike::decision_due(true, near, false, delta.z, cooldown) {
            cooldown = 1.0;
            pending.push((0.2, ActorStrike {
                attacker, target: victim, weapon: None, creature_damage: Some(6.),
                point: state.npcs[&victim].pos, dir: [1., 0., 0.], anim: None,
            }));
        }
    }
    assert_eq!(strikes.len(), 1);
    let before = g.health_now_and_full(victim).0;
    assert!(before > 0.);
    let forms = g.world.forms;
    let refs = g.world.placed;
    let sim = SimState { forms, refs, world: std::mem::replace(
        &mut g.world, fnv_sim::World::new(forms, refs, Default::default()),
    ) };
    let mut app = App::new();
    app.insert_resource(script).insert_resource(sim)
        .init_resource::<CombatStats>().init_resource::<HitFeedback>()
        .add_message::<ActorStrike>().add_message::<ActorHit>()
        .add_message::<ForcedHitReaction>().add_message::<OblivionCombatSfxRequest>()
        .add_message::<OblivionShieldSparkRequest>()
        .add_systems(Update, crate::oblivion_combat_hooks::oblivion_actor_attacks);
    for blow in strikes {
        app.world_mut().write_message(blow);
    }
    app.update();
    app.update();
    let world = app.world_mut();
    assert_eq!(world.resource::<CombatStats>().actor_strikes, 1);
    let after = world.resource_scope(|world, mut script: Mut<ScriptState>| {
        nvf_play::script::with_world(script.rt.as_mut().unwrap(), &mut world.resource_mut::<SimState>(),
            |rt| rt.game.health_now_and_full(victim).0)
    });
    assert!(after < before, "health {before} -> {after}");
}

#[test]
fn t28_grounded_step_down_requires_continuous_walkable_landing() {
    for (drop, width, grounded, allowed) in [
        (38., 160., true, true),
        (42., 160., true, true),
        (38., 160., false, false),
        (38., 6., true, false),
        (38., 0., true, false),
        (55., 160., true, false),
        (128., 160., true, false),
    ] {
        let mut phys = scene();
        phys.player.as_mut().unwrap().grounded = grounded;
        assert!(phys
            .world
            .add_static_box(91, [-40., 0., -8.], [50., 80., 8.]));
        if width > 0. {
            assert!(phys.world.add_static_box(
                377,
                [10. + width / 2., 0., -drop - 8.],
                [width / 2., 80., 8.]
            ));
        }
        phys.world.update_queries();
        let mut intent = nvf_play::player::MoveIntent {
            forward: 1.,
            ..default()
        };
        constrain_intent(
            &mut phys,
            [0., 0., 0.5],
            std::f32::consts::FRAC_PI_2,
            &mut intent,
        );
        assert_eq!(
            intent.forward > 0.,
            allowed,
            "drop={drop}, width={width}, grounded={grounded}"
        );
        assert!(!intent.jump);
    }
}

#[test]
fn t28_controller_walks_off_low_lip_without_jumping() {
    let mut phys = scene();
    assert!(phys
        .world
        .add_static_box(208, [-80., 0., -8.], [100., 90., 8.]));
    assert!(phys
        .world
        .add_static_box(142, [160., 0., -46.], [200., 90., 8.]));
    phys.world.update_queries();
    for _ in 0..120 {
        let feet = phys.player.as_ref().unwrap().feet;
        let mut intent = nvf_play::player::MoveIntent {
            forward: 1.,
            ..default()
        };
        constrain_intent(&mut phys, feet, std::f32::consts::FRAC_PI_2, &mut intent);
        let step = phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: [intent.forward * 160., 0.],
                ..default()
            },
        );
        if step.grounded && step.feet[0] > 60. && (step.feet[2] + 38.).abs() < 5. {
            return;
        }
    }
    panic!("did not reach lower floor: {:?}", phys.player.unwrap().feet);
}

#[test]
fn t28_installed_interior_lip() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
    let data = nvf_assets::data::GameData::open_for_plugins(
        &dir,
        &["Oblivion.esm"],
        &schemas.with_file_name("nif"),
    )
    .unwrap();
    let plugins = Box::leak(Box::new([
        fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(&schemas).unwrap()));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let cell = 201544;
    let d = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 0,
        interior: Some(cell),
        eye: [0.; 3],
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let ctx = nvf_play::phys::LoadCtx {
        d: &d,
        sim: &sim,
        data: Some(&data),
    };
    let mut phys = scene();
    phys.load(&ctx, nvf_play::phys::cells::PhysCell::Interior(cell));
    // Observed hybrid and classic starts, with the direction to each next waypoint.
    for (start, heading, settled) in [
        ([-323., -1281., 490.], 111f32.atan2(266.), false),
        ([-101., -1103., 490.], 3f32.atan2(82.), false),
        ([-101., -1103., 490.], 3f32.atan2(82.), true),
    ] {
        phys.world
            .place_character(phys.player.as_mut().unwrap(), start);
        phys.world.update_queries();
        if settled {
            for _ in 0..20 {
                phys.world
                    .move_character(phys.player.as_mut().unwrap(), Default::default());
            }
        } else {
            phys.player.as_mut().unwrap().grounded = true;
        }
        let (sin, cos) = heading.sin_cos();
        let reached = (0..150).any(|i| {
            let feet = phys.player.as_ref().unwrap().feet;
            let mut intent = nvf_play::player::MoveIntent {
                forward: 1.,
                ..default()
            };
            if settled && i == 20 && feet[1] < start[1] + 5. {
                assert!(unstick(&mut intent, &mut None, &mut 0, 0, 0.));
            }
            constrain_intent(&mut phys, feet, heading, &mut intent);
            let step = phys.world.move_character(
                phys.player.as_mut().unwrap(),
                fnv_phys::CharacterInput {
                    velocity: [
                        (intent.forward * sin + intent.right * cos) * 160.,
                        (intent.forward * cos - intent.right * sin) * 160.,
                    ],
                    jump: intent.jump,
                    ..default()
                },
            );
            step.grounded && step.feet[1] > start[1] + 70. && step.feet[2] < start[2] - 10.
        });
        assert!(
            reached,
            "did not descend from {start:?}: {:?}",
            phys.player.as_ref().unwrap().feet
        );
    }
}

#[test]
fn t28_offset_contact_requires_a_floor_without_a_further_drop() {
    for (depth, beyond, allowed) in [
        (120., 120., true),
        (120., 142., false),
        (120., 300., false),
        (180., 180., false),
    ] {
        let mut phys = scene();
        phys.player.as_mut().unwrap().grounded = true;
        assert!(phys
            .world
            .add_static_box(81, [-40., 0., -depth - 8.], [50., 80., 8.]));
        assert!(phys
            .world
            .add_static_box(99, [90., 0., -beyond - 8.], [80., 80., 8.]));
        phys.world.update_queries();
        let mut intent = nvf_play::player::MoveIntent {
            forward: 1.,
            ..default()
        };
        constrain_intent(
            &mut phys,
            [0., 0., 0.5],
            std::f32::consts::FRAC_PI_2,
            &mut intent,
        );
        assert_eq!(intent.forward > 0., allowed);
    }
}

#[test]
fn t50_tall_trigger_uses_reachable_flank_of_winning_placement() {
    use nvf_play::script_events::{TriggerKind, TriggerShape};
    let feet = [0., 0., 0.5];
    let mut phys = scene();
    // The floor ends short of the nearest face. Only the positive Y
    // flank has a landing, well below the center of the tall box.
    assert!(
        phys.world
            .add_static_box(1, [40., 0., -8.], [140., 260., 8.])
    );
    assert!(
        phys.world
            .add_static_box(2, [290., 160., -8.], [110., 100., 8.])
    );
    phys.world.update_queries();
    let space = Space::Interior(939);
    assert_eq!(trigger_goal(&mut phys, space, feet, &[]), None);
    for (offset, name, prefix) in [(4200u32, "Hall", false), (9190, "Galerie", true)] {
        let plugin = |patch: bool| {
            let mut bytes = header(true, if patch { &["Hall.esm"] } else { &[] });
            if !patch {
                let label = sub(b"FULL", format!("{name}\0").as_bytes());
                bytes.extend(grup_top(b"ACTI", &rec(b"ACTI", offset, &label, true), true));
            }
            let mut body = sub(b"NAME", &offset.to_le_bytes());
            let mut pose = [0u8; 24];
            pose[..4].copy_from_slice(&300f32.to_le_bytes());
            // An override lifts the whole volume out of reach.
            pose[8..12].copy_from_slice(&(if patch { 600f32 } else { 180f32 }).to_le_bytes());
            body.extend(sub(b"DATA", &pose));
            let placed = rec(b"REFR", offset + 1, &body, true);
            let mut content = rec(b"CELL", 939, &sub(b"EDID", b"Gallery\0"), true);
            content.extend(group(939, 6, &group(939, 8, &placed, true), true));
            bytes.extend(grup_top(b"CELL", &content, true));
            fnv_esm::Plugin::parse(&bytes, if patch { "Lift.esp" } else { "Hall.esm" }.into())
                .unwrap()
        };
        let mut plugins = vec![];
        if prefix {
            plugins.push(fnv_esm::Plugin::parse(&header(true, &[]), "First.esm".into()).unwrap());
        }
        let id = FormId((plugins.len() as u32) << 24 | (offset + 1));
        for patch in [false, true] {
            plugins.push(plugin(patch));
            let state = ScriptState::over_plugins(&plugins);
            let rt = state.rt.as_ref().unwrap();
            let pos = rt.game.world.placed.get(id).unwrap().pos;
            assert_eq!(pos[2], if patch { 600. } else { 180. });
            let shape = TriggerShape {
                pos,
                rot: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
                scale: 1.,
                kind: TriggerKind::Box {
                    half_extents: [30., 180., 190.],
                },
            };
            let goal = trigger_goal(&mut phys, space, feet, &[shape]);
            if patch {
                assert_eq!(goal, None);
            } else {
                let at = goal.unwrap();
                assert!(at[1] > 60. && touches_goal(&phys, at, &[shape]));
                assert!(safe_walk(&mut phys, feet, at));
            }
        }
    }
    let fallout = fixture(false, 8200, "Other", false);
    let action = serde_json::from_str(r#"{"op":"trigger_enter","trigger":"8204"}"#).unwrap();
    assert_eq!(
        TriggerContact::for_action(&action, fallout.rt.as_ref().unwrap(), FormId(8204)).target,
        None
    );
}

// Build the plugin records independently of the portal topology. The extra
// master changes global IDs without changing any relative references.
#[test]
fn t47_live_portals_follow_winning_records_and_enable_parents() {
    use fnv_nav::{graph::DoorEdge, pathgrid::PathGrids, NavGraph, PathParams};
    for (shift, label) in [(0, "Crossing"), (1u32 << 24, "Passage")] {
        let plugin = |patch: Option<bool>| {
            let mut bytes = header(true, if patch.is_some() { &["Links.esm"] } else { &[] });
            if patch.is_none() {
                for (id, flags) in [(4000, 0), (4001, 8)] {
                    let data = [
                        sub(b"FULL", format!("{label}{id}\0").as_bytes()),
                        sub(b"FNAM", &[flags]),
                    ]
                    .concat();
                    bytes.extend(grup_top(b"DOOR", &rec(b"DOOR", id, &data, true), true));
                }
            }
            let mut records = Vec::new();
            for id in 4010u32..=4014 {
                if patch.is_some() && id != 4014 {
                    continue;
                }
                let base = if id == 4010 { 4001u32 } else { 4000 };
                let mut body = sub(b"NAME", &base.to_le_bytes());
                if id == 4010 || id == 4012 {
                    body.extend(sub(
                        b"XTEL",
                        &[&(id + 1).to_le_bytes()[..], &[0; 24]].concat(),
                    ));
                }
                if id == 4010 {
                    body.extend(sub(
                        b"XESP",
                        &[&4014u32.to_le_bytes()[..], &[0; 4]].concat(),
                    ));
                }
                body.extend(sub(b"DATA", &[0; 24]));
                let mut row = rec(b"REFR", id, &body, true);
                if id == 4014 && !patch.unwrap_or(false) {
                    row[8..12].copy_from_slice(&0x800u32.to_le_bytes());
                }
                records.extend(row);
            }
            let cell = 4020u32;
            let mut room = rec(b"CELL", cell, &sub(b"DATA", &[1]), true);
            room.extend(group(cell, 6, &group(cell, 8, &records, true), true));
            bytes.extend(grup_top(b"CELL", &room, true));
            fnv_esm::Plugin::parse(
                &bytes,
                if patch.is_some() {
                    "Update.esp"
                } else {
                    "Links.esm"
                }
                .into(),
            )
            .unwrap()
        };
        let from = Place {
            space: Space::World(shift + 8000),
            pos: [0.; 3],
        };
        let goal = Place {
            space: Space::Interior(shift + 4020),
            pos: [0.; 3],
        };
        let nav = NavGraph::default();
        let mut grid = PathGrids::default();
        let link = |grid: &mut PathGrids, id, x| {
            let anchor = Place {
                pos: [x, 0., 0.],
                ..from
            };
            grid.connect(
                anchor,
                goal,
                DoorEdge {
                    door: id,
                    to_door: id + 1,
                    arrival: goal.pos,
                    arrival_heading: 0.,
                    to: 0,
                    door_at: Some(anchor.pos),
                },
            );
        };
        let pad = shift + 4010;
        let normal = shift + 4012;
        link(&mut grid, pad, 100.);
        link(&mut grid, normal, 5000.);
        // Reuse the translated, load-order shifted portal on two isolated
        // floors of one room. The winning enable parent still governs entry.
        let top = Place { pos: [0., 0., 480.], ..goal };
        let mut floors = PathGrids::default();
        floors.add_subspace(fnv_nav::pathgrid::SubSpaceVolume::from_placement(
            shift + 4021, goal.space, goal.pos, [300.; 3], [0.; 3], 1.,
        ));
        floors.connect(top, goal, DoorEdge {
            door: pad, to_door: pad + 1, arrival: goal.pos, arrival_heading: 0.,
            to: 0, door_at: Some(top.pos),
        });
        let check = |g: &Game<'_>, expected: Option<u32>| {
            for travel in [false, true] {
                let mut p = PathParams {
                    open_locked: true,
                    through_disabled: true,
                    ..Default::default()
                };
                filter_player_portals(&grid, &nav, g, &g.world, from, goal, &mut p, travel);
                let route = crate::navmesh::find_portal_chain(&grid, &nav, from, goal, &p);
                assert_eq!(route.map(|r| r[0].1.door), expected);
                let entrance = outdoor_goal(&grid, &nav, from, goal, &p, g.world.placed);
                assert_eq!(
                    entrance.map(|a| a.pos[0]),
                    expected.map(|id| if id == pad { 100. } else { 5000. })
                );
            }
        };
        let mut plugins = vec![];
        if shift != 0 {
            plugins.push(fnv_esm::Plugin::parse(&header(true, &[]), "Earlier.esm".into()).unwrap());
        }
        let empty = ScriptState::over_plugins(&[fnv_esm::Plugin::parse(
            &header(true, &[]), "Empty.esm".into(),
        ).unwrap()]);
        check(&empty.rt.as_ref().unwrap().game, None);
        plugins.push(plugin(None));
        for patch in [None, Some(true), Some(false)] {
            if patch.is_some() {
                plugins.push(plugin(patch));
            }
            let mut state = ScriptState::over_plugins(&plugins);
            let g = &mut state.rt.as_mut().unwrap().game;
            check(g, Some(normal));
            g.world.set_enabled(FormId(normal), false).unwrap();
            check(g, patch.unwrap_or(false).then_some(pad));
            let mut access = PathParams::default();
            filter_player_portals(&floors, &nav, g, &g.world, top, goal, &mut access, false);
            let via = route(&floors, top, goal, &access, &nav)
                .ok().and_then(|path| path.legs[0].door);
            assert_eq!(via.map(|edge| edge.door), patch.unwrap_or(false).then_some(pad));
            let parent = FormId(shift + 4014);
            g.world.set_enabled(parent, true).unwrap();
            check(g, Some(pad));
            g.world.set_deleted(FormId(pad), true).unwrap();
            check(g, None);
            g.world.set_deleted(FormId(pad), false).unwrap();
            g.world.set_deleted(FormId(pad + 1), true).unwrap();
            check(g, None);
            g.world.set_deleted(FormId(pad + 1), false).unwrap();
            g.world.lock(FormId(pad), Some(100)).unwrap();
            check(g, None);
            g.world.unlock(FormId(pad)).unwrap();
            check(g, Some(pad));
            g.extra.entry(FormId(pad)).or_default().destroyed = true;
            check(g, None);
            g.extra.entry(FormId(pad)).or_default().destroyed = false;
            g.world.set_enabled(FormId(normal), true).unwrap();
            g.extra.entry(FormId(pad)).or_default().minimal_use = Some(false);
            check(g, Some(pad));
            g.world.set_enabled(parent, false).unwrap();
            check(g, Some(normal));
            if patch.is_some() {
                plugins.pop();
            }
        }
    }
}

#[test]
fn t49_gate_cost_uses_walkable_edges_on_both_sides() {
    use fnv_nav::{graph::DoorEdge, pathgrid::PathGrids, NavGraph, PathParams};
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    let at = |space, x| Place {
        space,
        pos: [x, 0., 0.],
    };
    let connect = |grid: &mut PathGrids, id, from: Place, to: Place| {
        grid.connect(
            from,
            to,
            DoorEdge {
                door: id,
                to_door: id + 100,
                arrival: to.pos,
                arrival_heading: 0.,
                to: 0,
                door_at: Some(from.pos),
            },
        )
    };
    for shift in [0, 1 << 24] {
        let town = Space::World(shift + 101);
        let coast = Space::World(shift + 102);
        let from = at(town, 0.);
        let goal = at(coast, 0.);
        let shortcut = shift + 8204;
        let road = shift + 8208;
        for direct in [false, true] {
            let network = |cell, edges: Vec<Vec<u16>>| PathGrid {
                cell,
                form_id: cell + 100,
                points: [
                    [0., 0., 0.],
                    [200., 0., 0.],
                    [800., 0., 0.],
                    [200., 3000., 0.],
                ]
                .into_iter()
                .zip(&edges)
                .map(|(pos, e)| PathGridPoint {
                    pos,
                    connection_count: e.len() as u8,
                    enabled: true,
                    auto_generated: false,
                })
                .collect(),
                adjacency: edges,
                inter_cell: vec![],
                ref_links: vec![],
            };
            let edges = if direct {
                vec![vec![1, 2], vec![0], vec![0], vec![]]
            } else {
                vec![vec![2, 3], vec![3], vec![0], vec![1, 0]]
            };
            let mut grid = PathGrids::assemble(
                std::collections::BTreeMap::from([
                    (1, network(1, vec![vec![1, 2], vec![0], vec![0], vec![]])),
                    (2, network(2, edges)),
                ]),
                |c| Some(if c == 1 { town } else { coast }),
            );
            connect(&mut grid, shortcut, at(town, 200.), at(coast, 200.));
            connect(&mut grid, road, at(town, 800.), at(coast, 800.));
            let mut nav = NavGraph::default();
            let pick = |nav: &NavGraph, p: &PathParams| {
                route(&grid, from, goal, p, nav).unwrap().legs[0]
                    .door
                    .unwrap()
                    .door
            };
            let mut p = PathParams::default();
            let best = if direct { shortcut } else { road };
            let other = if direct { road } else { shortcut };
            assert_eq!(pick(&nav, &p), best);
            // The winning plugin removes the lock on the shorter gate.
            if direct {
                for patch in [false, true] {
                    let state = fixture_in_order(
                        true,
                        8200,
                        if shift == 0 { "Arch" } else { "Arco" },
                        patch,
                        shift != 0,
                    );
                    let game = &state.rt.as_ref().unwrap().game;
                    let mut live = NavGraph::default();
                    crate::resident_schedule::sync_portal_locks(
                        game, &grid, &mut live, 1, &mut None,
                    );
                    assert_eq!(pick(&live, &p), if patch { shortcut } else { road });
                }
            }
            nav.door_locks.insert(
                best + 100,
                fnv_nav::graph::DoorLock {
                    level: 100,
                    key: Some(shift + 900),
                },
            );
            assert_eq!(pick(&nav, &p), other);
            p.keys.push(shift + 900);
            assert_eq!(pick(&nav, &p), best);
            p.refused_doors.push(best);
            assert_eq!(pick(&nav, &p), other);
        }
    }
}

#[test]
fn t53_rejoin_only_with_supported_clearance_and_live_door_authority() {
    use fnv_game::game::ActMode;
    for (base, label, shift) in [(6200, "Gallery", false), (9400, "Galerie", true)] {
        for patch in [false, true] {
            let mut state = fixture_in_order(true, base, label, patch, shift);
            let game = &mut state.rt.as_mut().unwrap().game;
            let door = FormId((u32::from(shift) << 24) + base + 4);
            let grid = fnv_nav::pathgrid::PathGrids::default();
            let mut phys = scene();
            let start = [0., 0., 3.];
            let lower = [180., 0., 0.5];
            let mut path = straight(start, [320., 0., 0.5]);
            path.legs[0]
                .points
                .splice(1..1, [[-20., 0., 110.], [-45., 0., 110.], lower]);
            path.length = path.legs[0]
                .points
                .windows(2)
                .map(|p| Vec3::from_array(p[0]).distance(p[1].into()))
                .sum();
            let original = path.legs[0].points.clone();
            rejoin_stair_descent(&grid, &mut path, &mut phys);
            assert_eq!(path.legs[0].points, original, "no ground");
            assert!(
                phys.world
                    .add_static_box(77, [160., 0., -8.], [240., 80., 8.])
            );
            assert!(
                phys.world
                    .add_static_box(door.0, [80., 0., 64.], [4., 90., 64.])
            );
            phys.world.update_queries();
            rejoin_stair_descent(&grid, &mut path, &mut phys);
            assert_eq!(path.legs[0].points, original, "closed geometry");
            let _ = game.activate(FormId::PLAYER_REF, door, ActMode::Hand);
            assert_eq!(game.world.peek(door).is_some_and(|s| s.open), patch);
            if patch {
                // Simulate the door collider moving out of the path, independent of the lock.
                assert!(phys.world.remove_ref(door.0));
                phys.world.update_queries();
            }
            rejoin_stair_descent(&grid, &mut path, &mut phys);
            assert_eq!(path.legs[0].points[1] == lower, patch);
            if patch {
                assert!((path.length - 320.).abs() < 0.1);
            }
        }
    }
}

#[test]
fn t53_cross_slope_is_limited_to_grounded_traversal_of_moderate_land() {
    for (grade, heading, grounded, allowed) in [
        (1.12, 0., true, true),
        (1.12, 0., false, false),
        (1.12, std::f32::consts::FRAC_PI_2, true, false),
        (1.12, -std::f32::consts::FRAC_PI_2, true, false),
        (1.6, 0., true, false),
    ] {
        let mut phys = scene();
        let heights: Vec<f32> = (0..33 * 33)
            .map(|i| ((i % 33) as f32 * 128. - 2016.) * grade)
            .collect();
        phys.world.add_terrain((0, 0), &heights);
        phys.world.update_queries();
        phys.player.as_mut().unwrap().grounded = grounded;
        let mut intent = nvf_play::player::MoveIntent {
            forward: 1.,
            ..default()
        };
        constrain_intent(&mut phys, [2016., 2016., 6.], heading, &mut intent);
        assert_eq!(
            intent.forward > 0.,
            allowed,
            "grade={grade} heading={heading} grounded={grounded}"
        );
    }
}

#[test]
fn t57_winning_marker_proximity_and_cold_discovery() {
    use bevy::ecs::system::RunSystemOnce;
    use nvf_play::{compass, player::Player, sim::SimState, Location, PlayData, PlayWorld};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(root).unwrap()));
    for (prefix, label, radius, disabled) in [
        (false, "Field", 300, false),
        (true, "Prairie", 90, false),
        (true, "Hof", 300, true),
        (false, "Place", 0, false),
    ] {
        let local = 0x0100_2400u32;
        let cell = local + 1;
        let marker = local + 2;
        let make = |patch: bool| {
            let mut bytes = header(
                true,
                if patch {
                    &["Root.esm", "Fields.esp"]
                } else {
                    &["Root.esm"]
                },
            );
            let value: i32 = if patch { radius } else { 150 };
            bytes.extend(grup_top(
                b"GMST",
                &rec(
                    b"GMST",
                    local + 3,
                    &[
                        sub(b"EDID", b"iMapMarkerRevealDistance\0"),
                        sub(b"DATA", &value.to_le_bytes()),
                    ]
                    .concat(),
                    true,
                ),
                true,
            ));
            let mut reference = rec(
                b"REFR",
                marker,
                &[
                    sub(b"EDID", b"FarPoint\0"),
                    sub(
                        b"NAME",
                        &nvf_play::pipboy::data::read::MAP_MARKER.to_le_bytes(),
                    ),
                    sub(b"XMRK", &[]),
                    sub(b"FNAM", &[0]),
                    sub(b"FULL", format!("{label}\0").as_bytes()),
                    sub(b"TNAM", &[2, 0]),
                    sub(b"DATA", &[0; 24]),
                ]
                .concat(),
                true,
            );
            if patch && disabled {
                reference[8..12].copy_from_slice(&0x800u32.to_le_bytes());
            }
            let mut cells = rec(
                b"CELL",
                cell,
                &[sub(b"DATA", &[0]), sub(b"XCLC", &[0; 8])].concat(),
                true,
            );
            cells.extend(group(cell, 6, &group(cell, 9, &reference, true), true));
            let mut land = rec(b"WRLD", local, &sub(b"EDID", b"Land\0"), true);
            land.extend(group(local, 1, &cells, true));
            bytes.extend(grup_top(b"WRLD", &land, true));
            fnv_esm::Plugin::parse(
                &bytes,
                if patch { "Rules.esp" } else { "Fields.esp" }.into(),
            )
            .unwrap()
        };
        let mut plugins =
            vec![fnv_esm::Plugin::parse(&header(true, &[]), "Root.esm".into()).unwrap()];
        if prefix {
            plugins.push(fnv_esm::Plugin::parse(&header(true, &[]), "Earlier.esm".into()).unwrap());
        }
        plugins.extend([make(false), make(true)]);
        let plugins = Box::leak(plugins.into_boxed_slice());
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
        let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        let sim = SimState::new_with_mod_roots(lo, schema, index, &[]);
        let id = marker + if prefix { 1 << 24 } else { 0 };
        let markers = nvf_play::pipboy::data::read::markers(lo, schema, sim.refs);
        let m = markers.iter().find(|m| m.form == id).unwrap();
        assert_eq!(m.name, label);
        assert_eq!(
            sim.forms.setting_f32("iMapMarkerRevealDistance"),
            Some(radius as f32)
        );
        let mut app = App::new();
        app.add_plugins(compass::CompassPlugin);
        let w = app.world_mut();
        w.insert_resource(PlayWorld(PlayData {
            lo,
            schema,
            index,
            world: m.world,
            interior: None,
            eye: [0.; 3],
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: true,
        }));
        w.insert_resource(sim);
        w.insert_resource(ScriptState::over_plugins(plugins));
        w.init_resource::<DataState>();
        w.insert_resource(Location {
            world: m.world,
            interior: None,
        });
        w.insert_resource(Player {
            feet: [400., 0., 0.],
            heading: 0.,
            pitch: 0.,
            eye_height: 80.,
            body_view: None,
            body_eye: None,
            placed: None,
        });
        let can = |w: &World| {
            nvf_play::pipboy::data::travel::live_travel_target(
                w.resource(),
                w.get_resource(),
                w.resource(),
                m,
            )
        };
        w.run_system_once(compass::discover).unwrap();
        assert!(!can(w));
        w.resource_mut::<Player>().feet[0] = 200.;
        w.run_system_once(compass::discover).unwrap();
        assert_eq!(can(w), !disabled && radius >= 200);
        w.resource_mut::<Location>().interior = Some(cell);
        w.resource_mut::<Player>().feet[0] = 0.;
        w.run_system_once(compass::discover).unwrap();
        assert_eq!(can(w), !disabled && radius >= 200);
        w.resource_mut::<Location>().interior = None;
        w.resource_mut::<Player>().feet[0] = 0.;
        w.run_system_once(compass::discover).unwrap();
        let expected = !disabled && radius > 0;
        assert_eq!(can(w), expected);
        if radius == 0 {
            let mut s = w.resource_mut::<ScriptState>();
            let g = &mut s.rt.as_mut().unwrap().game;
            fnv_game::runner::call_value(g, "ShowMap FarPoint 0").unwrap();
            assert!(!g.marker_travel(FormId(id)));
            fnv_game::runner::call_value(g, "ShowMap FarPoint 1").unwrap();
            assert!(can(w));
        }
        let hook = w
            .resource::<nvf_play::save::SaveHooks>()
            .0
            .iter()
            .find(|h| h.key == "map_markers_found")
            .unwrap();
        let json = serde_json::to_vec(&(hook.save)(w).unwrap()).unwrap();
        let mut cold = World::new();
        (hook.load)(&mut cold, &serde_json::from_slice(&json).unwrap());
        assert_eq!(cold.resource::<DataState>().is_discovered(id), expected);
        assert!(cold
            .resource_mut::<DataState>()
            .take_newly_found(None)
            .is_empty());
        if expected {
            w.resource_mut::<SimState>()
                .world
                .set_enabled(FormId(id), false)
                .unwrap();
            assert!(!can(w));
            assert!(w.resource::<DataState>().is_discovered(id));
        }
    }
}

#[test]
fn t57_exterior_follow_detours_around_missing_tread_without_crossing_a_seal() {
    use crate::ai::*;
    for sealed in [false, true] {
        let mut phys = scene();
        phys.player = None;
        // The center ray loses support at the edge. There is a full-width
        // landing beside it, except where the wall seals the entire approach.
        assert!(phys
            .world
            .add_static_box(1, [-100., 0., -8.], [104., 500., 8.]));
        assert!(phys
            .world
            .add_static_box(2, [256., 0., -8.], [128., 500., 8.]));
        for sign in [-1., 1.] {
            assert!(phys.world.add_static_box(
                if sign < 0. { 3 } else { 4 },
                [66., sign * 260., -8.],
                [62., 210., 8.]
            ));
        }
        if sealed {
            assert!(phys
                .world
                .add_static_box(8, [66., 0., 90.], [4., 500., 90.]));
        }
        phys.world.update_queries();
        let target = [280., 0., 0.];
        let mut npc = OblivionNpcAiState {
            form_id: FormId(740),
            current_package: Some(fnv_game::oblivion_systems::OblivionPackageType::Follow),
            space: Some(Space::World(32)),
            path_waypoints: vec![target],
            ..default()
        };
        for _ in 0..160 {
            let before = npc.pos;
            if npc.path_waypoints.is_empty() {
                break;
            }
            step_along_waypoints(
                &mut npc.pos,
                &npc.path_waypoints,
                &mut npc.waypoint_idx,
                140.,
                0.065,
                WAYPOINT_ARRIVAL_RADIUS,
            );
            apply_npc_live_steering_with_doors(
                crate::nav::OblivionNavMode::ClassicPgrd,
                &mut npc,
                before,
                0.065,
                &mut phys,
                &[],
                &[],
                &[],
                0.,
                None,
                Space::World(32),
                &[],
            );
            assert!(distance(before, npc.pos) <= 9.11, "no teleport");
            if sealed {
                assert!(npc.pos[0] < 62.);
            }
            if distance(npc.pos, target) < 50. {
                break;
            }
        }
        assert_eq!(
            distance(npc.pos, target) < 50.,
            !sealed,
            "position {:?}",
            npc.pos
        );
    }
}

#[path = "pilot/shoreline_tests.rs"]
mod shoreline_tests;

#[test]
fn t54_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
    let data = nvf_assets::data::GameData::open_for_plugins(
        &dir,
        &["Oblivion.esm"],
        &schemas.with_file_name("nif"),
    )
    .unwrap();
    let plugins = Box::leak(Box::new([
        fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(&schemas).unwrap()));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let cell = 129977;
    let d = nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 0,
        interior: Some(cell),
        eye: [0.; 3],
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    };
    let ctx = nvf_play::phys::LoadCtx {
        d: &d,
        sim: &sim,
        data: Some(&data),
    };
    let mut phys = scene();
    phys.load(&ctx, nvf_play::phys::cells::PhysCell::Interior(cell));
    let mut nav = fnv_nav::NavGraph::default();
    let mut grid = fnv_nav::pathgrid::PathGrids::load(lo, schema, index, &mut nav);
    let space = Space::Interior(cell);
    let start = [1500., 1993., -447.];
    let goal = sim.refs.get(FormId(0x248b2)).unwrap().pos;
    let from = Place { space, pos: start };
    let end = Place { space, pos: goal };
    let wall = FormId(0x3e31c);
    let mut script = ScriptState::over_plugins(plugins);
    let game = &mut script.rt.as_mut().unwrap().game;
    game.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell));
    game.set_loaded([FormId(cell)].into_iter().collect());
    game.cfg.answer_ok_boxes = true;
    game.frames(3);
    assert_eq!(
        game.oblivion_scripts.linked_pathpoints_enabled.get(&wall),
        Some(&false)
    );
    let mut state = crate::ai::OblivionAiSystemState::default();
    crate::ai::sync_linked_pathpoints_with_world_grids(game, &mut state, Some(&mut grid));
    let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
    phys.world
        .place_character(phys.player.as_mut().unwrap(), start);
    phys.world.update_queries();
    phys.player.as_mut().unwrap().grounded = true;
    // The live queue must avoid the observed corner contact.
    let filter = player_filter(&phys);
    let ray = phys
        .world
        .queries_no_hitvol()
        .ray(
            [start[0], start[1], start[2] + 90.],
            [0.62, 0.78, 0.],
            100.,
            &filter,
        )
        .unwrap();
    assert!(matches!(
        ray.owner,
        fnv_phys::Owner::Ref {
            form_id: 0x23060,
            ..
        }
    ));
    // T140 rejects the disconnected interior goal before emitting a blind
    // chord. Recreate the former seed-to-goal chord only for the collision
    // control, retaining the actual grid snap at the player's feet.
    assert!(matches!(
        route(&grid, from, end, &Default::default(), &nav),
        Err(fnv_nav::PathError::Unreachable { .. })
    ));
    let mut before = route(&grid, from, from, &Default::default(), &nav).unwrap();
    assert_eq!(before.legs[0].points.len(), 3);
    before.legs[0].points[2] = goal;
    assert!(!t54_follow(&mut phys, before, goal));
    let stuck = phys.player.as_ref().unwrap().feet;
    assert!(distance(stuck, [1503., 2025., -447.]) < 5.);
    let mut queue = PlannedPortalQueue::default();
    let plan = |queue: &mut PlannedPortalQueue,
                grid: &fnv_nav::pathgrid::PathGrids,
                phys: &mut PhysState,
                cache: &mut crate::navmesh::OblivionRuntimeNavCache,
                at| {
        route_for_mode_with_portal_queue(
            queue,
            crate::nav::OblivionNavMode::ClassicPgrd,
            grid,
            Place { space, pos: at },
            end,
            &Default::default(),
            &nav,
            phys,
            Some(cache),
            &[],
            &mut None,
        )
        .unwrap()
        .0
    };
    let prefix = plan(&mut queue, &grid, &mut phys, &mut cache, start);
    phys.world
        .place_character(phys.player.as_mut().unwrap(), start);
    phys.player.as_mut().unwrap().grounded = true;
    phys.world.update_queries();
    let link = queue.waiting_link().unwrap();
    let near = prefix.end().unwrap();
    assert!(!grid.is_node_enabled(link));
    assert!(distance(near, goal) > 1000.);
    assert!(t54_follow(&mut phys, prefix, near));
    let feet = phys.player.as_ref().unwrap().feet;
    assert!(!grid.is_node_enabled(link));
    assert!(!safe_walk(&mut phys, feet, goal));
    // Supply the external actor activation to the installed script. Neither
    // pathfinding nor player movement changes the linked node or wall.
    game.world.get(FormId::PLAYER_REF).unwrap().pos = feet;
    crate::ai::activate_package(game, FormId(0x37e41), wall).unwrap();
    game.frames(30);
    assert!(crate::ai::collapsed(game, wall, None));
    crate::ai::sync_linked_pathpoints_with_world_grids(game, &mut state, Some(&mut grid));
    crate::ai::sync_dynamic_nav_obstacles_step(
        game,
        &mut phys,
        Some(space),
        Some(&mut cache),
        Some(&mut state),
        &mut Default::default(),
        &mut Default::default(),
    );
    phys.world.update_queries();
    assert!(grid.is_node_enabled(link));
    let path = plan(&mut queue, &grid, &mut phys, &mut cache, feet);
    assert!(queue.waiting_link().is_none());
    assert!(t54_follow(&mut phys, path, goal));
}

fn t54_follow(phys: &mut PhysState, path: fnv_nav::Path, goal: [f32; 3]) -> bool {
    let mut follower = fnv_nav::Follower::new(path);
    follower.arrive_radius = 28.;
    follower.goal_radius = 64.;
    for _ in 0..2400 {
        let feet = phys.player.as_ref().unwrap().feet;
        if distance(feet, goal) < 64. && (feet[2] - goal[2]).abs() < 80. {
            return true;
        }
        let fnv_nav::Steer::Walk { dir, .. } = follower.steer(feet) else {
            break;
        };
        let heading = dir[0].atan2(dir[1]);
        let mut intent = nvf_play::player::MoveIntent {
            forward: 1.,
            ..default()
        };
        constrain_intent(phys, feet, heading, &mut intent);
        let (sin, cos) = heading.sin_cos();
        phys.world.move_character(
            phys.player.as_mut().unwrap(),
            fnv_phys::CharacterInput {
                velocity: [
                    (intent.forward * sin + intent.right * cos) * 160.,
                    (intent.forward * cos - intent.right * sin) * 160.,
                ],
                jump: intent.jump,
                ..default()
            },
        );
    }
    eprintln!(
        "STOP {:?} next {}",
        phys.player.as_ref().unwrap().feet,
        follower.next
    );
    false
}
#[test]
fn t54_clearance_follows_winning_obstacle_pose() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint};
    for (base, label) in [(3100u32, "Pier"), (8500, "Pilier")] {
        let cell = base + 1;
        let space = Space::Interior(cell);
        let plugin = |patch: bool| {
            let mut data = header(true, if patch { &["Hall.esm"] } else { &[] });
            if !patch {
                data.extend(grup_top(
                    b"STAT",
                    &rec(
                        b"STAT",
                        base,
                        &sub(b"FULL", format!("{label}\0").as_bytes()),
                        true,
                    ),
                    true,
                ));
            }
            let mut items = vec![];
            for (id, pos) in [
                (base + 2, [200f32, 35., 75.]),
                (base + 3, [330., if patch { 0. } else { 900. }, 75.]),
            ] {
                let mut coords = [0; 24];
                for (i, x) in pos.into_iter().enumerate() {
                    coords[4 * i..4 * i + 4].copy_from_slice(&x.to_le_bytes());
                }
                items.extend(rec(
                    b"REFR",
                    id,
                    &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &coords)].concat(),
                    true,
                ));
            }
            let mut room = rec(b"CELL", cell, &sub(b"DATA", &[1]), true);
            room.extend(group(cell, 6, &group(cell, 9, &items, true), true));
            data.extend(grup_top(b"CELL", &room, true));
            fnv_esm::Plugin::parse(&data, if patch { "Seal.esp" } else { "Hall.esm" }.into())
                .unwrap()
        };
        let from = Place {
            space,
            pos: [0., 0., 0.7],
        };
        let goal = Place {
            space,
            pos: [500., 0., 0.7],
        };
        let pg = PathGrid {
            cell,
            form_id: base + 4,
            points: [from.pos, [100., -150., 0.7], [320., -150., 0.7], goal.pos]
                .into_iter()
                .map(|pos| PathGridPoint {
                    pos,
                    connection_count: 2,
                    enabled: true,
                    auto_generated: false,
                })
                .collect(),
            adjacency: vec![vec![3, 1], vec![0, 2], vec![1, 3], vec![0, 2]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let grid = fnv_nav::pathgrid::PathGrids::assemble([(cell, pg)].into(), |_| Some(space));
        for sealed in [false, true] {
            let mut plugins = vec![plugin(false)];
            if sealed {
                plugins.push(plugin(true));
            }
            let script = ScriptState::over_plugins(&plugins);
            let refs = script.rt.as_ref().unwrap().game.world.placed;
            let mut phys = scene();
            phys.world
                .add_static_box(base, [250., 0., -10.], [400., 240., 10.]);
            for (id, width) in [(base + 2, 20.), (base + 3, 300.)] {
                let pos = refs.get(FormId(id)).unwrap().pos;
                assert!(phys.world.add_static_box(id, pos, [15., width, 75.]));
            }
            phys.world
                .place_character(phys.player.as_mut().unwrap(), from.pos);
            phys.world.update_queries();
            phys.player.as_mut().unwrap().grounded = true;
            assert!(!safe_walk(&mut phys, from.pos, goal.pos));
            let result = route_for_mode(
                crate::nav::OblivionNavMode::ClassicPgrd,
                &grid,
                from,
                goal,
                &Default::default(),
                &Default::default(),
                &mut phys,
                None,
                &[],
            );
            if sealed {
                assert!(!result.is_ok_and(|(path, _)| t54_follow(&mut phys, path, goal.pos)));
            } else {
                let (path, _) = result.unwrap();
                assert!(path.legs[0].points.iter().any(|pos| pos[1] < -100.));
                assert!(t54_follow(&mut phys, path, goal.pos));
            }
        }
    }
}

#[path = "scripted_combat_tests.rs"]
mod scripted_combat_tests;

#[path = "transfer_arrival_tests.rs"]
mod transfer_arrival_tests;

#[test]
fn t63_only_walk_off_props_above_a_continuous_clear_room_floor() {
    for (id, drop, left, right, wall, allowed) in [
        (91, 66., -90., 150., false, true),
        (1337, 70., -90., 150., false, true),
        (91, 130., -90., 150., false, false),
        (91, 66., 12., 150., false, false),
        (91, 66., -90., 37., false, false),
        (91, 66., -90., 150., true, false),
    ] {
        let mut phys = scene();
        phys.space = nvf_play::phys::cells::Space::Interior(id);
        phys.player.as_mut().unwrap().grounded = true;
        assert!(phys
            .world
            .add_static_box(id, [-40., 0., -8.], [50., 80., 8.]));
        assert!(phys.world.add_static_box(
            id + 1,
            [(left + right) / 2., 0., -drop - 8.],
            [(right - left) / 2., 80., 8.]
        ));
        if wall {
            assert!(phys
                .world
                .add_static_box(id + 2, [44., 0., 60.], [5., 80., 140.]));
        }
        phys.world.update_queries();
        let mut intent = nvf_play::player::MoveIntent {
            forward: 1.,
            ..default()
        };
        constrain_intent(
            &mut phys,
            [0., 0., 0.5],
            std::f32::consts::FRAC_PI_2,
            &mut intent,
        );
        assert_eq!(
            intent.forward > 0.,
            allowed,
            "drop={drop}, left={left}, right={right}, wall={wall}"
        );
        assert!(!intent.jump);
    }
}

#[test]
fn t67_shallow_departure_needs_a_clear_capsule_landing() {
    for (id, wall, floor_end, allowed) in [
        (712, false, 180., true),
        (902, false, 90., false),
        (1291, true, 180., false),
    ] {
        let mut phys = scene();
        phys.space = nvf_play::phys::cells::Space::Interior(id);
        phys.player.as_mut().unwrap().grounded = true;
        // Leave the top near its long side. The center clears it after
        // ten units, but at three radii the capsule still overlaps it.
        assert!(phys.world.add_static_box(id, [10., 38., -8.], [90., 40., 8.]));
        assert!(phys.world.add_static_box(
            id + 1,
            [0., 0., -74.],
            [floor_end, 140., 8.]
        ));
        if wall {
            assert!(phys.world.add_static_box(id + 2, [108., 0., 48.], [2., 140., 140.]));
        }
        phys.world.update_queries();
        let mut intent = nvf_play::player::MoveIntent {
            forward: 1.,
            ..default()
        };
        constrain_intent(&mut phys, [0., 0., 0.5], 1.0_f32.atan2(-0.2), &mut intent);
        assert_eq!(intent.forward > 0., allowed);
        assert!(!intent.jump);
    }
}

#[test]
fn t62_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
    let data = nvf_assets::data::GameData::open_for_plugins(
        &dir,
        &["Oblivion.esm"],
        &schemas.with_file_name("nif"),
    )
    .unwrap();
    let plugins = Box::leak(Box::new([
        fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(&schemas).unwrap()));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let mut sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let mut script = ScriptState::over_plugins(plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    let mut nav = fnv_nav::NavGraph::default();
    let grid = fnv_nav::pathgrid::PathGrids::load(lo, schema, index, &mut nav);
    for (target, blocker, start) in [
        (0x127671, 0x127670, [1837.4556, 2871.6958, 6058.3877]),
        (0x2d6da, 0x2d6da, [273., 155., 99.]),
    ] {
        let rec = sim.refs.get(FormId(target)).unwrap();
        let cell = rec.cell.unwrap().0;
        let goal = rec.pos;
        let space = Space::Interior(cell);
        let id = FormId(blocker);

        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell));
        g.set_loaded([FormId(cell)].into_iter().collect());
        if cell == 184442 {
            g.cfg.answer_ok_boxes = true;
            let quest = g.data.edids["dark03accidents"];
            g.start_quest(quest);
            for stage in [10, 15] {
                g.set_stage(quest, stage);
            }
            g.frames(10);
        }
        std::mem::swap(&mut g.world, &mut sim.world);
        let d = nvf_play::PlayData {
            lo,
            schema,
            index,
            world: 0,
            interior: Some(cell),
            eye: [0.; 3],
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        let ctx = nvf_play::phys::LoadCtx {
            d: &d,
            sim: &sim,
            data: Some(&data),
        };
        let mut phys = scene();
        // Loading collision alone leaves the default exterior movement policy.
        phys.space = nvf_play::phys::cells::Space::Interior(cell);
        phys.load(&ctx, nvf_play::phys::cells::PhysCell::Interior(cell));
        std::mem::swap(&mut g.world, &mut sim.world);
        let from = Place { space, pos: start };
        let end = Place { space, pos: goal };
        phys.world
            .place_character(phys.player.as_mut().unwrap(), start);
        phys.world.update_queries();
        phys.player.as_mut().unwrap().grounded = true;
        if target == 0x127671 {
            let speaker = FormId(0x127672);
            let mut params = fnv_nav::PathParams::default();
            params.refused_doors.push(id.0);
            let gate = &phys.doors[&id.0];
            let mut group = nvf_play::phys::PosedGroup {
                pose: gate.pose.clone(),
                bodies: gate.bodies.clone(),
                shown: None,
            };
            // Replay the installed result scripts, including the intervening
            // payout. The collision pose follows the resulting simulation state.
            for (info, expected) in [(0xc0d0, true), (0x27668, false), (0xc0e6, true)] {
                let d = &g.data.infos[&FormId(info)];
                g.run_info_result(speaker, d.begin.unwrap(), d.quest);
                let open = g.world.get(id).unwrap().open;
                assert_eq!(open, expected);
                if !open {
                    assert!(g.world.lock_of(id).unwrap().locked);
                    let _ = g.activate(FormId::PLAYER_REF, id, fnv_game::game::ActMode::Hand);
                    assert!(!g.world.get(id).unwrap().open);
                }
                let clip = if open { "Open" } else { "Close" };
                let (seq, time) = nvf_play::phys::group_pose(&group.bodies.anim, None, Some(clip));
                assert!(group.pose(&mut phys.world, seq, time));
                phys.world.update_queries();
                let path = route_for_mode(
                    crate::nav::OblivionNavMode::ClassicPgrd,
                    &grid,
                    from,
                    end,
                    &params,
                    &nav,
                    &mut phys,
                    None,
                    &[],
                );
                assert_eq!(path.is_ok(), expected);
            }
            continue;
        }
        for (start, mode) in [
            (start, crate::nav::OblivionNavMode::ClassicPgrd),
            ([291., 144., 114.], crate::nav::OblivionNavMode::Hybrid),
        ] {
            phys.world
                .place_character(phys.player.as_mut().unwrap(), start);
            phys.player.as_mut().unwrap().grounded = true;
            let from = Place { space, pos: start };
            let door = 0x174b1;
            let d = &phys.doors[&door];
            let mut group = nvf_play::phys::PosedGroup {
                pose: d.pose.clone(),
                bodies: d.bodies.clone(),
                shown: None,
            };
            let (seq, time) = nvf_play::phys::group_pose(&group.bodies.anim, None, Some("Close"));
            group.pose(&mut phys.world, seq, time);
            phys.world.update_queries();
            g.set_ref_open(FormId(door), false).unwrap();
            let mut path = route_for_mode(
                mode,
                &grid,
                from,
                end,
                &Default::default(),
                &nav,
                &mut phys,
                None,
                &[],
            )
            .unwrap()
            .0;
            assert!(add_hinge_stop(&mut path, &g.world, &mut phys, &[]));
            assert_eq!(path.legs[0].door_stops[0].door, door);
            let mut follow = fnv_nav::Follower::new(path);
            follow.arrive_radius = 28.;
            follow.goal_radius = 64.;
            for i in 0..300 {
                let feet = phys.player.as_ref().unwrap().feet;
                let eye = [feet[0], feet[1], feet[2] + 110.];
                if target_reach_probe(g, id, feet, 64.).reached(&mut phys, id, feet, eye) {
                    assert!(g.world.get(FormId(door)).unwrap().open);
                    g.world.get(FormId::PLAYER_REF).unwrap().pos = feet;
                    let at = g.events.len();
                    g.activate(FormId::PLAYER_REF, id, fnv_game::game::ActMode::Hand)
                        .unwrap();
                    assert!(door_on_activate_script_ran(g, id.0, at));
                    break;
                }
                let dir = match follow.steer(feet) {
                    fnv_nav::Steer::Walk { dir, .. } => dir,
                    fnv_nav::Steer::OpenDoor { door, .. } => {
                        g.activate(
                            FormId::PLAYER_REF,
                            FormId(door),
                            fnv_game::game::ActMode::Hand,
                        )
                        .unwrap();
                        assert!(g.world.get(FormId(door)).unwrap().open);
                        let d = &phys.doors[&door];
                        let mut group = nvf_play::phys::PosedGroup {
                            pose: d.pose.clone(),
                            bodies: d.bodies.clone(),
                            shown: None,
                        };
                        let (seq, time) =
                            nvf_play::phys::group_pose(&group.bodies.anim, None, Some("Open"));
                        group.pose(&mut phys.world, seq, time);
                        phys.world.update_queries();
                        follow.door_opened();
                        continue;
                    }
                    _ => panic!("no arrival {feet:?}"),
                };
                let mut intent = nvf_play::player::MoveIntent {
                    forward: 1.,
                    ..default()
                };
                constrain_intent(&mut phys, feet, dir[0].atan2(dir[1]), &mut intent);
                phys.world.move_character(
                    phys.player.as_mut().unwrap(),
                    fnv_phys::CharacterInput {
                        velocity: [
                            dir[0] * intent.forward * 160.,
                            dir[1] * intent.forward * 160.,
                        ],
                        ..default()
                    },
                );
                assert!(i < 299, "stalled {feet:?}");
            }
        }
    }
}
#[test]
fn t62_lock_cycles_and_restore() {
    use fnv_game::{
        runner::call_value,
        snapshot_serde::{snapshot_from_slice, snapshot_to_vec},
    };
    for (tes4, b, name, prefix) in [
        (true, 7200, "Entry", false),
        (true, 8200, "Entrada", true),
        (false, 8300, "Other", false),
    ] {
        let mut script = fixture_in_order(tes4, b, name, true, prefix);
        let g = &mut script.rt.as_mut().unwrap().game;
        let id = FormId((u32::from(prefix) << 24) + b + 4);
        for _ in 0..2 {
            g.set_ref_open(id, true).unwrap();
            call_value(g, &format!("0x{:08X}.Lock 60", id.0)).unwrap();
            assert!(g.world.lock_of(id).unwrap().locked);
            assert_eq!(g.world.get(id).unwrap().open, !tes4);
            let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
            let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
            *g = Game::restore(g.data, world, Default::default(), &snap).unwrap();
            assert_eq!(g.world.get(id).unwrap().open, !tes4);
            call_value(g, &format!("0x{:08X}.Unlock", id.0)).unwrap();
            assert!(!g.world.lock_of(id).unwrap().locked);
            g.activate(FormId::PLAYER_REF, id, fnv_game::game::ActMode::Default)
                .unwrap();
            assert_eq!(g.world.get(id).unwrap().open, tes4);
        }
    }
}

#[test]
fn t62_partition_requires_opening_and_headroom() {
    for (b, label) in [(6400u32, "Handle"), (9400, "Manilla")] {
        let mut plugin = header(true, &[]);
        for (tag, base) in [(b"ACTI", b), (b"DOOR", b + 1)] {
            plugin.extend(grup_top(
                tag,
                &rec(
                    tag,
                    base,
                    &sub(b"FULL", format!("{label}\0").as_bytes()),
                    true,
                ),
                true,
            ));
        }
        let cell = b + 2;
        let door = b + 4;
        let feet = [0., -140., 0.5];
        let goal = [0., 100., 50.];
        let center = [120., 0., 72.];
        let mut refs = vec![];
        for (base, id, at) in [(b, b + 3, goal), (b + 1, door, center)] {
            let mut data = sub(b"NAME", &base.to_le_bytes());
            data.extend(sub(
                b"DATA",
                &at.into_iter()
                    .chain([0.; 3])
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>(),
            ));
            refs.extend(rec(b"REFR", id, &data, true));
        }
        let room = [
            rec(b"CELL", cell, &sub(b"DATA", &[1]), true),
            group(cell, 6, &group(cell, 9, &refs, true), true),
        ]
        .concat();
        plugin.extend(grup_top(b"CELL", &room, true));
        let mut script =
            ScriptState::over_plugins(&[
                fnv_esm::Plugin::parse(&plugin, "Hall.esm".into()).unwrap()
            ]);
        let g = &mut script.rt.as_mut().unwrap().game;
        let mut phys = scene();
        phys.world
            .place_character(phys.player.as_mut().unwrap(), feet);
        phys.player.as_mut().unwrap().grounded = true;
        assert!(phys
            .world
            .add_static_box(b + 5, [0., 0., -5.], [320., 320., 5.]));
        assert!(phys
            .world
            .add_static_box(b + 6, [-100., 0., 75.], [170., 4., 75.]));
        assert!(phys.world.add_static_box(b + 3, goal, [6.; 3]));
        assert!(phys.world.add_static_box(door, center, [48., 4., 72.]));
        phys.doors.insert(
            door,
            nvf_play::phys::PosedDoor {
                pose: fnv_phys::world::RefPose {
                    form_id: door,
                    position: center,
                    rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
                    scale: 1.,
                },
                bodies: nvf_play::phys::prepare::DoorBodies {
                    anim: Default::default(),
                    objects: vec![],
                },
                open_by_default: false,
                shown: None,
                solid: None,
            },
        );
        phys.world.update_queries();
        let plan = |g: &Game<'_>, phys: &mut PhysState| {
            partition_approach(&g.world, Some(g), phys, cell, feet, goal, &[])
        };
        assert_eq!(plan(g, &mut phys).unwrap().0, door);
        assert!(partition_approach(&g.world, Some(g), &mut phys, cell, feet, goal, &[door]).is_none());
        g.world.lock(FormId(door), Some(100)).unwrap();
        assert!(plan(g, &mut phys).is_none());
        g.world.unlock(FormId(door)).unwrap();
        for z in [98., 55.] {
            assert!(phys
                .world
                .add_static_box(b + 7, [120., 0., z], [80., 12., 32.]));
            phys.world.update_queries();
            assert!(plan(g, &mut phys).is_none());
        }
    }
}

#[path = "pilot/chord_tests.rs"]
mod chord_tests;
#[path = "pilot/t141r_tests.rs"]
mod t141r_tests;

#[test]
fn t71_winning_one_way_house_lock() {
    use fnv_nav::{pathgrid::PathGrids, NavGraph, PathParams};
    let schema = fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    for (offset, name) in [(0, "Home"), (1u32 << 24, "Maison")] {
        let mut base = header(true, &[]);
        base.extend(grup_top(
            b"DOOR",
            &rec(
                b"DOOR",
                2100,
                &sub(b"FULL", format!("{name}\\0").as_bytes()),
                true,
            ),
            true,
        ));
        let mut link = sub(b"NAME", &2100u32.to_le_bytes());
        link.extend(sub(
            b"XTEL",
            &[&2102u32.to_le_bytes()[..], &[0; 24]].concat(),
        ));
        link.extend(sub(b"DATA", &[0; 24]));
        let mut street = rec(
            b"CELL",
            2103,
            &[sub(b"DATA", &[0]), sub(b"XCLC", &[0; 8])].concat(),
            true,
        );
        street.extend(group(
            2103,
            6,
            &group(2103, 9, &rec(b"REFR", 2101, &link, true), true),
            true,
        ));
        let mut land = rec(b"WRLD", 2104, &sub(b"EDID", b"Parent\\0"), true);
        land.extend(rec(
            b"WRLD",
            2105,
            &sub(b"WNAM", &2104u32.to_le_bytes()),
            true,
        ));
        land.extend(group(2105, 1, &street, true));
        base.extend(grup_top(b"WRLD", &land, true));
        let interior = |locked| {
            let mut body = sub(b"NAME", &2100u32.to_le_bytes());
            if locked {
                let mut data = [0; 12];
                data[0] = 40;
                body.extend(sub(b"XLOC", &data));
            }
            body.extend(sub(b"DATA", &[0; 24]));
            let mut room = rec(b"CELL", 2106, &sub(b"DATA", &[1]), true);
            room.extend(group(
                2106,
                6,
                &group(2106, 8, &rec(b"REFR", 2102, &body, true), true),
                true,
            ));
            grup_top(b"CELL", &room, true)
        };
        base.extend(interior(false));
        let mut plugins = Vec::new();
        if offset != 0 {
            plugins.push(fnv_esm::Plugin::parse(&header(true, &[]), "Earlier.esm".into()).unwrap());
        }
        plugins.push(fnv_esm::Plugin::parse(&base, "Doors.esm".into()).unwrap());
        for locked in [false, true] {
            if locked {
                let mut patch = header(true, &["Doors.esm"]);
                patch.extend(interior(true));
                plugins.push(fnv_esm::Plugin::parse(&patch, "Policy.esp".into()).unwrap());
            }
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let index = fnv_world::WorldIndex::build(&lo, &schema);
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(&lo, &schema, &index, &mut nav);
            let state = ScriptState::over_plugins(&plugins);
            let g = &state.rt.as_ref().unwrap().game;
            crate::resident_schedule::sync_portal_locks(g, &grid, &mut nav, 1, &mut None);
            let from = Place {
                space: Space::World(offset + 2105),
                pos: [32., 0., 0.],
            };
            let goal = Place {
                space: Space::Interior(offset + 2106),
                pos: [140., 200., -20.],
            };
            let mut params = PathParams::default();
            exclude_unusable_oblivion_doors(&grid, &nav, g, from, goal, &[], &mut params);
            assert_eq!(
                g.world
                    .locked_against(FormId::PLAYER_REF, FormId(offset + 2101)),
                locked
            );
            assert_eq!(route(&grid, from, goal, &params, &nav).is_err(), locked);
            params.open_locked = true;
            let path = route(&grid, from, goal, &params, &nav).unwrap();
            assert_eq!(path.legs[0].points.last(), Some(&[0.; 3]));
            assert_eq!(path.legs[1].space, goal.space);
            assert_eq!(path.legs[1].points.last(), Some(&goal.pos));
        }
    }
}

#[path = "pilot/t143d_tests.rs"]
mod t143d_tests;

#[path = "pilot/t145d_tests.rs"]
pub(crate) mod t145d_tests;

#[path = "pilot/t145f_tests.rs"]
mod t145f_tests;
#[path = "pilot/t146c_tests.rs"]
mod t146c_tests;

#[path = "pilot/t147c_tests.rs"]
mod t147c_tests;

#[path = "pilot/nav1_tests.rs"]
mod nav1_tests;

#[path = "pilot/nav2_tests.rs"]
mod nav2_tests;

#[path = "pilot/nav3_tests.rs"]
mod nav3_tests;

#[path = "pilot/nav4_tests.rs"]
mod nav4_tests;

#[path = "pilot/t151d_tests.rs"]
mod t151d_tests;

#[path = "pilot/t151b_tests.rs"]
mod t151b_tests;

#[path = "pilot/t151e_tests.rs"]
mod t151e_tests;

#[path = "pilot/t153f_tests.rs"]
mod t153f_tests;

#[path = "pilot/t157a_tests.rs"]
mod t157a_tests;

#[path = "pilot/t158b_tests.rs"]
mod t158b_tests;

#[path = "pilot/t160a_tests.rs"]
mod t160a_tests;
