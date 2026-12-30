use super::*;

fn ends(g: &Game<'_>, actor: FormId) -> usize {
    g.events
        .iter()
        .filter(|e| {
            matches!(&e.kind,
                fnv_game::trace::EventKind::BlockRun { on: Some(who), block, .. }
                    if *who == actor && block == "OnPackageDone")
        })
        .count()
}

fn setup(g: &mut Game<'_>, id: &dyn Fn(u32) -> FormId, x: f32) {
    g.cfg.headless_packages = true;
    g.set_loaded([id(10)].into_iter().collect());
    g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [x, 0., 0.], 0.)
        .unwrap();
    advance(g, 1.1);
    assert_eq!(g.extra[&id(20)].current_package, Some(id(5)));
}

#[test]
fn travel_reacquires_player_without_greeting() {
    fixture(
        Case {
            navigation: true,
            patch: Some("live_player"),
            ..Default::default()
        },
        |g, id| {
            let actor = id(20);
            setup(g, id, 32.);
            g.frames(8);
            assert_eq!(g.world.get(actor).unwrap().pos[0], 8.);
            g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [64., 0., 0.], 0.)
                .unwrap();
            g.frames(80);
            assert_eq!(g.world.get(actor).unwrap().pos[0], 52.);
            assert_eq!(ends(g, actor), 1);
            assert!(g.dialogue_actor().is_none());
        },
    );
}

#[test]
fn travel_returns_to_winning_origin_after_cold_restore() {
    for shifted in [false, true] {
        fixture(
            Case {
                navigation: true,
                patch: Some("origin"),
                shift: if shifted { 700 } else { 0 },
                rename: shifted,
                prefix: shifted,
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                setup(g, id, 32.);
                g.set_actor_place(actor, Some(id(10)), [64., 0., 0.], 0.)
                    .unwrap();
                g.frames(10);
                assert_eq!(g.world.get(actor).unwrap().pos[0], 54.);
                assert_eq!(ends(g, actor), 0);
                t160c_cold(g);
                g.cfg.headless_packages = true;
                g.frames(80);
                assert_eq!(g.world.get(actor).unwrap().pos[0], 8.);
                assert_eq!(ends(g, actor), 1);
                t160c_cold(g);
                g.cfg.headless_packages = true;
                g.frames(10);
                assert_eq!(ends(g, actor), 0);
                assert!(g.extra[&actor].package_goal_met);
            },
        );
    }
}

#[test]
fn invalid_destinations_cannot_complete() {
    for (kind, mode) in [
        ("origin", "wall"),
        ("origin", "layer"),
        ("origin", "provider"),
        ("live_player", "wall"),
        ("live_player", "dead"),
        ("live_player", "cell"),
        ("live_player", "layer"),
        ("live_player", "disabled"),
        ("origin", "fallout"),
    ] {
        fixture(
            Case {
                navigation: mode != "provider",
                fallout: mode == "fallout",
                wall: (mode == "wall").then_some(3.),
                patch: Some(kind),
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                setup(g, id, 6.);
                let pc = FormId::PLAYER_REF;
                let z = if mode == "layer" { 200. } else { 0. };
                if kind == "origin" {
                    g.set_actor_place(actor, Some(id(10)), [6., 0., z], 0.)
                        .unwrap();
                } else {
                    g.set_actor_place(
                        pc,
                        Some(id(if mode == "cell" { 11 } else { 10 })),
                        [6., 0., z],
                        0.,
                    )
                    .unwrap();
                }
                if mode == "dead" {
                    g.extra.entry(pc).or_default().dead = true;
                }
                if mode == "disabled" {
                    g.world.set_enabled(pc, false).unwrap();
                }
                let start = g.world.get(actor).unwrap().pos;
                g.frames(5);
                assert_eq!(g.world.get(actor).unwrap().pos, start, "{mode}");
                assert_eq!(ends(g, actor), 0, "{mode}");
                assert!(!g.extra[&actor].package_goal_met, "{mode}");
            },
        );
    }
}

#[test]
// Isolate package semantics on an explicit test floor. The real single-cell
// scene can refuse the body footprint at a terrain seam even at zero range.
fn installed_persistent_travel_pair_on_test_floor() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins = ["Oblivion.esm", "Knights.esp"]
        .map(|name| Plugin::open(Path::new(&root).join("Data").join(name)).unwrap());
    let (mut data, forms, refs) = build_env_from_plugins(true, Vec::from(plugins));
    let actor = FormId(0x010026a6);
    let origin = refs.get(actor).unwrap();
    let cell = refs
        .exterior_cell_at(origin.cell.unwrap(), origin.pos)
        .unwrap();
    assert_eq!(cell, FormId(0x5ed3));
    data.headless_navigation = Some(std::sync::Arc::new(TestFloor::new(
        cell,
        None,
        origin.pos[2],
    )));
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        config(),
    );
    g.cfg.headless_packages = true;
    g.cfg.modal_message_boxes = false;
    let quest = FormId(0x01002d41);
    g.set_loaded([cell, origin.cell.unwrap()].into_iter().collect());
    g.set_actor_place(FormId::PLAYER_REF, Some(cell), origin.pos, 0.)
        .unwrap();
    assert!(g.set_stage(quest, 35));
    g.evaluate_package(actor);
    assert_eq!(g.extra[&actor].current_package, Some(FormId(0x01002e60)));
    // The stage result moved the player to the distant approach. An
    // uncovered path cannot finish this package, even with Must Complete.
    g.frames(5);
    assert!(!g.extra[&actor].package_goal_met);
    assert_eq!(g.package_held(actor), Some("must complete"));
    let generation = g.extra[&actor].package_activation_gen;
    assert!((g.world.get(FormId::PLAYER_REF).unwrap().pos[1] - origin.pos[1]).abs() > 120.);
    g.set_actor_place(FormId::PLAYER_REF, Some(cell), origin.pos, 0.)
        .unwrap();
    g.tick();
    assert_eq!(g.extra[&actor].package_activation_gen, generation);
    assert!(g.extra[&actor].package_goal_met);
    assert_eq!(g.quest_state(quest).stage(), 35);
    assert_eq!(ends(&g, actor), 0);
    // Isolate the second PLDT after the first has finished. The PACK result alone owns 50.
    assert!(g.set_stage(quest, 40));
    g.evaluate_package(actor);
    assert_eq!(g.extra[&actor].current_package, Some(FormId(0x01002e42)));
    g.frames(4);
    assert_eq!(g.quest_state(quest).stage(), 50);
    assert_eq!(ends(&g, actor), 1);
}

#[test]
fn editor_and_player_are_travel_only() {
    for (companion, patch) in [
        (Some(2), "origin"),
        (Some(2), "live_player"),
        (None, "negative_radius"),
    ] {
        fixture(
            Case {
                companion,
                patch: Some(patch),
                navigation: true,
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                setup(g, id, 2.);
                if companion.is_some() {
                    g.set_actor_place(id(29), Some(id(10)), [4., 0., 0.], 0.)
                        .unwrap();
                }
                g.frames(5);
                assert_eq!(g.world.get(actor).unwrap().pos, [0.; 3]);
                assert!(!g.extra[&actor].package_goal_met);
                assert_eq!(ends(g, actor), 0);
            },
        );
    }
}
