use super::*;

fn completions(g: &Game<'_>, actor: FormId) -> usize {
    use fnv_game::trace::EventKind;
    g.events.iter().filter(|e| matches!(&e.kind,
        EventKind::BlockRun { on: Some(who), block, .. } if *who == actor && block == "OnPackageDone"
    )).count()
}

fn headless_pair(g: &mut Game<'_>, id: &dyn Fn(u32) -> FormId, x: f32) {
    g.cfg.headless_packages = true;
    g.set_loaded([id(10)].into_iter().collect());
    g.set_actor_place(id(29), Some(id(10)), [x, 0., 0.], 0.)
        .unwrap();
    let marker = g.world.get(id(21)).unwrap();
    marker.cell = Some(id(10));
    marker.pos = [64., 0., 0.];
    advance(g, 1.1);
    assert_eq!(g.extra[&id(20)].current_package, Some(id(5)));
}

#[test]
fn headless_pkg_follow_tracks_moving_actor_without_finishing() {
    fixture(
        Case {
            companion: Some(1),
            navigation: true,
            rename: true,
            prefix: true,
            shift: 400,
            ..Default::default()
        },
        |g, id| {
            headless_pair(g, id, 32.);
            let actor = id(20);
            g.frames(50);
            assert_eq!(g.world.get(actor).unwrap().pos[0], 16.);
            g.set_actor_place(id(29), Some(id(10)), [64., 0., 0.], 0.)
                .unwrap();
            g.frames(80);
            assert_eq!(g.world.get(actor).unwrap().pos[0], 48.);
            assert!(!g.extra[&actor].package_goal_met);
            assert_eq!(completions(g, actor), 0);
        },
    );
}

#[test]
fn headless_pkg_escort_waits_for_leash_then_finishes_once() {
    fixture(
        Case {
            companion: Some(2),
            navigation: true,
            ..Default::default()
        },
        |g, id| {
            let actor = id(20);
            headless_pair(g, id, 32.);
            g.frames(10);
            assert_eq!(g.world.get(actor).unwrap().pos[0], 0.);
            g.set_actor_place(id(29), Some(id(10)), [0.; 3], 0.)
                .unwrap();
            g.frames(50);
            let stopped = g.world.get(actor).unwrap().pos[0];
            assert!(stopped > 0. && stopped <= 16.);
            assert!(!g.extra[&actor].package_goal_met);
            for _ in 0..100 {
                let pos = g.world.get(actor).unwrap().pos;
                g.set_actor_place(id(29), Some(id(10)), pos, 0.).unwrap();
                g.tick();
            }
            assert!(g.world.get(actor).unwrap().pos[0] >= 56.);
            assert!(g.extra[&actor].package_goal_met);
            assert_eq!(completions(g, actor), 1);
        },
    );
}

#[test]
fn headless_pkg_follow_and_escort_deny_invalid_participants_and_paths() {
    for ty in [1, 2] {
        for mode in [
            "off",
            "unknown",
            "wall",
            "link",
            "hours",
            "wait",
            "combat",
            "disabled",
            "dead",
            "deleted",
            "absent",
            "self",
            "other_cell",
            "fallout",
        ] {
            fixture(
                Case {
                    companion: Some(ty),
                    navigation: mode != "unknown",
                    fallout: mode == "fallout",
                    wall: (mode == "wall").then_some(12.),
                    patch: match mode {
                        "hours" => Some("hours"),
                        "absent" => Some("absent_other"),
                        "self" => Some("self"),
                        _ => None,
                    },
                    ..Default::default()
                },
                |g, id| {
                    let actor = id(20);
                    g.cfg.headless_packages = mode != "off";
                    g.set_loaded([id(10)].into_iter().collect());
                    let marker = g.world.get(id(21)).unwrap();
                    marker.cell = Some(id(10));
                    marker.pos = [64., 0., 0.];
                    let other = id(29);
                    if mode != "absent" {
                        let cell = if mode == "other_cell" { id(11) } else { id(10) };
                        g.set_actor_place(
                            other,
                            Some(cell),
                            [if ty == 1 { 64. } else { 0. }, 0., 0.],
                            0.,
                        )
                        .unwrap();
                    }
                    advance(g, 1.1);
                    match mode {
                        "link" => {
                            g.oblivion_scripts
                                .linked_pathpoints_enabled
                                .insert(id(22), false);
                        }
                        "disabled" => g.world.set_enabled(other, false).unwrap(),
                        "dead" => g.extra.entry(other).or_default().dead = true,
                        "deleted" => g.world.set_deleted(other, true).unwrap(),
                        "wait" => g.extra.entry(actor).or_default().waiting = Some(id(5)),
                        "combat" => {
                            assert!(g.start_combat(actor, FormId::PLAYER_REF));
                        }
                        _ => {}
                    }
                    g.frames(5);
                    assert_eq!(g.world.get(actor).unwrap().pos[0], 0., "{ty} {mode}");
                    assert!(
                        !g.extra.get(&actor).is_some_and(|e| e.package_goal_met),
                        "{ty} {mode}"
                    );
                },
            );
        }
    }
}

#[test]
fn headless_pkg_escort_winning_leash_and_restore() {
    for patch in [None, Some("short_leash")] {
        fixture(
            Case {
                companion: Some(2),
                navigation: true,
                patch,
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                headless_pair(g, id, 12.);
                g.frames(4);
                let before = g.world.get(actor).unwrap().pos;
                assert_eq!(before[0], if patch.is_some() { 0. } else { 4. });
                t160c_cold(g);
                g.cfg.headless_packages = true;
                g.tick();
                assert_eq!(
                    g.world.get(actor).unwrap().pos[0],
                    if patch.is_some() { 0. } else { 5. }
                );
                for _ in 0..80 {
                    let pos = g.world.get(actor).unwrap().pos;
                    g.set_actor_place(id(29), Some(id(10)), pos, 0.).unwrap();
                    g.tick();
                }
                assert!(g.extra[&actor].package_goal_met);
                t160c_cold(g);
                g.cfg.headless_packages = true;
                g.frames(8);
                assert!(g.extra[&actor].package_goal_met);
                assert_eq!(completions(g, actor), 0);
            },
        );
    }
}

#[test]
fn headless_pkg_follow_installed_dialogue_preserves_player_transfer() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugin = Plugin::open(Path::new(&root).join("Data/Oblivion.esm")).unwrap();
    let (mut data, forms, refs) = build_env_from_plugins(true, vec![plugin]);
    let follower = FormId(0x1e745);
    let cell = FormId(0x2a24b);
    let mut floor = TestFloor::new(cell, None, 0.);
    for p in &mut floor.grid.points {
        p.pos[0] *= 6.;
    }
    data.headless_navigation = Some(std::sync::Arc::new(floor));
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        config(),
    );
    g.cfg.headless_packages = true;
    g.set_actor_place(follower, Some(cell), [0.; 3], 0.)
        .unwrap();
    g.set_actor_place(FormId::PLAYER_REF, Some(cell), [40., 0., 0.], 0.)
        .unwrap();
    g.set_loaded([cell].into_iter().collect());
    g.cfg.modal_message_boxes = false;
    // Enter the installed dialogue quest without preselecting a package or stage.
    assert!(g.start_quest(FormId(0x1e725)));
    assert_eq!(
        g.start_dialogue(follower, Some(FormId(0x1e8cc))).unwrap(),
        FormId(0x1e8d7)
    );
    g.frames(1200);
    g.end_dialogue();
    assert_eq!(g.quest_state(FormId(0x1e725)).stage(), 60);
    g.evaluate_package(follower);
    assert_eq!(g.extra[&follower].current_package, Some(FormId(0x1e8d8)));
    g.set_actor_place(FormId::PLAYER_REF, Some(cell), [384., 0., 0.], 0.)
        .unwrap();
    g.frames(80);
    assert_eq!(g.world.get(follower).unwrap().pos[0], 34.);
    assert!(!g.extra[&follower].package_goal_met);
    let destination = FormId(0x260df);
    g.set_actor_place(FormId::PLAYER_REF, Some(destination), [0.; 3], 0.)
        .unwrap();
    let moved = g.bring_teammates(Some((Some(cell), [384., 0., 0.])));
    assert!(moved.contains(&follower));
    assert_eq!(g.cell_of(follower), Some(destination));
}

#[test]
fn headless_pkg_escort_player_and_thin_wall_arrival() {
    for blocked in [false, true] {
        fixture(
            Case {
                companion: Some(2),
                navigation: true,
                patch: Some("player"),
                wall: blocked.then_some(62.),
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [0.; 3], 0.)
                    .unwrap();
                headless_pair(g, id, 64.);
                g.frames(25);
                assert_eq!(g.world.get(actor).unwrap().pos[0], 16.);
                assert!(!g.extra[&actor].package_goal_met);
                // Inside the 8-unit arrival band, an intervening wall still vetoes contact.
                g.set_actor_place(actor, Some(id(10)), [60., 0., 0.], 0.)
                    .unwrap();
                g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [56., 0., 0.], 0.)
                    .unwrap();
                g.frames(3);
                assert_eq!(g.extra[&actor].package_goal_met, !blocked);
                assert_eq!(completions(g, actor), usize::from(!blocked));
            },
        );
    }
}
