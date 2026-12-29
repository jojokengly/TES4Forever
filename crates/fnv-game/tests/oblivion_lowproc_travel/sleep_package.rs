use super::*;
use fnv_game::ai::headless::{BedPlan, Navigation};
use fnv_game::game::FurnitureUse;

pub(super) struct Room(pub(super) TestFloor, pub(super) Option<&'static str>);
impl Navigation for Room {
    fn grid(&self, c: FormId) -> Option<&fnv_world::pathgrid::PathGrid> {
        self.0.grid(c)
    }
    fn speed(&self, g: &Game<'_>, a: FormId) -> f32 {
        self.0.speed(g, a)
    }
    fn walkable(&self, g: &Game<'_>, a: FormId, x: [f32; 3], y: [f32; 3]) -> bool {
        self.0.walkable(g, a, x, y)
    }
    fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
        false
    }
    fn bed_plan(&self, _: &Game<'_>, _: FormId, _: FormId) -> Option<BedPlan> {
        if self.1 == Some("absent") {
            return None;
        }
        Some(BedPlan {
            index: if self.1 == Some("overflow") { 30 } else { 3 },
            marker: if self.1 == Some("chair") { 12 } else { 2 },
            entry: [64., 0., 0.],
            heading: 0.,
            occupied: [84., 0., 0.],
            exit: [64., 0., 0.],
            enter_seconds: 0.25,
            exit_seconds: 0.5,
        })
    }
    fn bed_clear(&self, g: &Game<'_>, a: FormId, _: FormId, _: BedPlan) -> bool {
        self.1 != Some("blocked") && !(self.1 == Some("blocked_exit") && state(g, a) == 3)
    }
}
fn query(g: &mut Game<'_>, actor: FormId, op: &str) -> f64 {
    let a = fnv_game::runner::Action::Call {
        line: format!("{actor}.{op}"),
        label: Some("observe".into()),
    };
    fnv_game::runner::apply_now(g, &mut Default::default(), &a)
        .unwrap()
        .unwrap()
        .1["value"]
        .as_f64()
        .unwrap()
}
fn cold(g: &mut Game<'_>) {
    let snapshot: GameSnapshot =
        serde_json::from_slice(&serde_json::to_vec(&g.snapshot()).unwrap()).unwrap();
    let world = World::restore(g.world.forms, g.world.placed, &snapshot.sim).unwrap();
    *g = Game::restore(g.data, world, g.cfg, &snapshot).unwrap();
}
fn room(c: Case, run: impl FnOnce(&mut Game<'_>, FormId, FormId)) {
    fixture(Case { sleep: true, ..c }, |g, id| {
        g.cfg.headless_packages = true;
        g.set_loaded([id(10)].into_iter().collect());
        advance(g, 1.1);
        run(g, id(20), id(30));
    })
}
fn state(g: &Game<'_>, a: FormId) -> u8 {
    g.furniture_use(a).map_or(0, |u| u.state)
}
#[test]
fn sleep_package_lifecycle_and_restore() {
    for patch in [None, Some("target_only")] {
        room(
            Case {
                prefix: patch.is_some(),
                shift: 420,
                rename: true,
                patch,
                ..Default::default()
            },
            |g, a, b| {
                g.frames(10);
                assert_eq!(state(g, a), 0);
                assert!(g.world.peek(a).unwrap().pos[0] > 0.);
                cold(g);
                for _ in 0..90 {
                    g.tick();
                    if state(g, a) != 0 {
                        break;
                    }
                }
                assert_eq!(query(g, a, "GetSleeping"), 2.);
                assert_eq!(query(g, a, "GetSitting"), 0.);
                assert_eq!(query(g, a, "GetFurnitureMarkerID"), 2.);
                assert_eq!(query(g, a, &format!("IsCurrentFurnitureRef {b}")), 1.);
                g.frames(10);
                assert_eq!(state(g, a), 2);
                g.frames(8);
                assert_eq!(state(g, a), 3);
                g.extra.get_mut(&a).unwrap().unconscious = true;
                g.frames(5);
                cold(g);
                assert_eq!(query(g, a, "GetSleeping"), 3.);
                assert!(g.furniture_used_by_other(FormId::PLAYER_REF, b));
                assert!(!g.extra[&a].package_goal_met);
                g.extra.get_mut(&a).unwrap().package_activation_gen += 1;
                g.tick();
                assert_eq!(state(g, a), 4);
                g.frames(24);
                assert_eq!(state(g, a), 4);
                g.frames(9);
                assert_eq!(state(g, a), 0);
                assert!(g.extra[&a].unconscious);
                assert!(!g.extra[&a].package_goal_met);
                assert!(!g.events.iter().any(|e|matches!(e.kind,fnv_game::trace::EventKind::BlockRun{on:Some(who),..}if who==a)));
            },
        );
    }
}

#[test]
fn sleep_package_denials() {
    for mode in [
        "absent",
        "chair",
        "sit",
        "mask",
        "overflow",
        "scripted",
        "blocked",
        "wall",
        "owner",
        "other_kind",
        "second",
        "non_tes4",
        "unloaded",
        "player",
        "unopted",
    ] {
        room(
            Case {
                patch: Some(mode),
                fallout: mode == "non_tes4",
                wall: (mode == "wall").then_some(22.),
                ..Default::default()
            },
            |g, a, b| {
                if mode == "player" {
                    g.set_furniture_use(
                        FormId::PLAYER_REF,
                        Some(FurnitureUse {
                            reference: b,
                            marker_id: 2,
                            state: 3,
                        }),
                    );
                }
                if mode == "unopted" {
                    g.cfg.headless_packages = false;
                }
                if mode == "unloaded" {
                    g.set_loaded(Default::default());
                }
                g.frames(105);
                if mode == "second" {
                    let other = FormId(a.0 + 8);
                    assert_eq!(
                        [state(g, a), state(g, other)]
                            .iter()
                            .filter(|&&s| s == 3)
                            .count(),
                        1
                    );
                } else {
                    assert_eq!(state(g, a), 0, "{mode}");
                }
            },
        );
    }
}

#[test]
fn sleep_package_interruptions() {
    for mode in [
        "death",
        "knockdown",
        "mid_entry",
        "disable",
        "combat",
        "entry",
        "exit",
        "moved",
        "missing_on_restore",
        "menu",
    ] {
        room(Case::default(), |g, a, b| {
            g.frames(70);
            assert_eq!(state(g, a), 2);
            if mode == "mid_entry" {
                g.world.set_enabled(b, false).unwrap();
                g.tick();
                assert_eq!(state(g, a), 0);
                return;
            }
            if mode == "entry" {
                cold(g);
                assert_eq!(state(g, a), 0);
                return;
            }
            if mode == "menu" {
                g.open_menu(1012);
                g.frames(40);
                assert_eq!(state(g, a), 2);
                g.engine_menu_closed(1012);
            }
            g.frames(20);
            assert_eq!(state(g, a), 3);
            match mode {
                "disable" => g.world.set_enabled(b, false).unwrap(),
                "knockdown" => {
                    assert!(g.knock_out(a, fnv_game::unconscious::Cause::KnockedDown, None));
                }
                "death" => g.extra.get_mut(&a).unwrap().dead = true,
                "combat" => {
                    assert!(g.start_combat(a, FormId::PLAYER_REF));
                }
                "exit" => {
                    g.extra.get_mut(&a).unwrap().package_activation_gen += 1;
                    g.tick();
                    assert_eq!(state(g, a), 4);
                    cold(g);
                    assert_eq!(state(g, a), 0);
                    return;
                }
                "moved" => {
                    g.set_actor_place(a, g.cell_of(a), [4., 0., 0.], 0.)
                        .unwrap();
                }
                "missing_on_restore" => {
                    g.world.set_enabled(b, false).unwrap();
                    cold(g);
                }
                _ => return,
            }
            g.tick();
            assert_eq!(state(g, a), 0, "{mode}");
        });
    }
}

#[test]
fn sleep_package_blocked_exit_and_unload() {
    for mode in ["blocked_exit", "unload", "retarget"] {
        room(
            Case {
                patch: Some(mode),
                ..Default::default()
            },
            |g, a, b| {
                g.frames(100);
                assert_eq!(state(g, a), 3);
                let on = g.world.peek(a).unwrap().pos;
                match mode {
                    "unload" => g.set_loaded(Default::default()),
                    "retarget" => {
                        // End the authored schedule so the next scan cannot
                        // immediately select the same valid package again.
                        advance(g, 6.);
                    }
                    _ => g.extra.get_mut(&a).unwrap().package_activation_gen += 1,
                }
                g.tick();
                if mode == "retarget" {
                    assert_eq!(state(g, a), 4);
                    g.frames(35);
                } else {
                    assert_eq!(g.world.peek(a).unwrap().pos, on);
                }
                assert_eq!(state(g, a), 0);
                assert!(!g.furniture_used_by_other(FormId::PLAYER_REF, b));
            },
        );
    }
}
