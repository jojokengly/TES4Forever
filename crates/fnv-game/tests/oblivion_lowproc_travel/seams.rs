use super::*;
use fnv_world::pathgrid::{InterCellConnection, PathGrid};

pub(super) struct Floor(TestFloor, TestFloor);
pub(super) fn floor(west: FormId, east: FormId, mode: &str) -> Floor {
    let mut a = TestFloor::new(west, (mode == "wall").then_some(0.), 0.);
    let mut b = TestFloor::new(east, None, 0.);
    b.grid.form_id += 1;
    for (pt, x) in a.grid.points.iter_mut().zip([-64., -32., -8.]) {
        pt.pos[0] = x;
    }
    b.grid.points[0].pos[0] = 8.;
    b.grid.points[0].enabled = mode != "disabled";
    let link = InterCellConnection {
        point_index: 2,
        target_pos: b.grid.points[0].pos,
    };
    if mode == "reverse" {
        b.grid.inter_cell.push(InterCellConnection {
            point_index: 0,
            target_pos: a.grid.points[2].pos,
        });
    } else if mode != "missing" {
        a.grid.inter_cell.push(link);
    }
    Floor(a, b)
}

impl fnv_game::ai::headless::Navigation for Floor {
    fn covers_seams(&self) -> bool {
        true
    }
    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        self.0.grid(cell).or_else(|| self.1.grid(cell))
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        60.
    }
    fn walkable(&self, g: &Game<'_>, a: FormId, from: [f32; 3], to: [f32; 3]) -> bool {
        self.0.walkable(g, a, from, to)
    }
    fn contact(&self, g: &Game<'_>, a: FormId, t: FormId) -> bool {
        self.walkable(g, a, g.world.peek(a).unwrap().pos, g.world.peek(t).unwrap().pos)
    }
}

#[test]
fn seam95_directed_loaded_crossing_and_cold_resume() {
    for mode in ["missing", "reverse", "disabled", "unloaded", "wall", "open", "remap"] {
        fixture(
            Case {
                seam: Some(mode),
                companion: Some(1),
                rename: mode == "remap",
                prefix: mode == "remap",
                shift: if mode == "remap" { 400 } else { 0 },
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                g.cfg.headless_packages = true;
                g.set_loaded(
                    [id(10), id(11)]
                        .into_iter()
                        .filter(|&c| mode != "unloaded" || c == id(10))
                        .collect(),
                );
                g.set_actor_place(actor, Some(id(10)), [-32., 0., 0.], 0.).unwrap();
                g.set_actor_place(id(29), Some(id(11)), [64., 0., 0.], 0.).unwrap();
                advance(g, 1.1);
                assert_eq!(g.extra[&actor].current_package, Some(id(5)));
                g.frames(28);
                if matches!(mode, "open" | "remap") {
                    t160c_cold(g);
                    g.cfg.headless_packages = true;
                }
                g.frames(90);
                let pos = g.world.peek(actor).unwrap().pos;
                if matches!(mode, "open" | "remap") {
                    assert_eq!(pos[0], 48., "{mode}");
                    assert_eq!(g.cell_of(actor), Some(id(11)));
                    t160c_cold(g);
                    assert_eq!(g.cell_of(actor), Some(id(11)));
                } else {
                    assert!(pos[0] < 0., "{mode} {pos:?}");
                    assert_eq!(g.cell_of(actor), Some(id(10)));
                }
                assert!(!g.extra[&actor].package_goal_met);
            },
        );
    }
}

#[test]
fn seam95_escort_rechecks_leash_and_finishes_once() {
    use fnv_game::trace::EventKind;
    for patch in [None, Some("short_leash")] {
        fixture(
            Case {
                seam: Some("open"),
                companion: Some(2),
                patch,
                ..Default::default()
            },
            |g, id| {
                let actor = id(20);
                g.cfg.headless_packages = true;
                g.set_loaded([id(10), id(11)].into_iter().collect());
                g.set_actor_place(actor, Some(id(10)), [-32., 0., 0.], 0.).unwrap();
                g.set_actor_place(id(29), Some(id(10)), [-44., 0., 0.], 0.).unwrap();
                let marker = g.world.get(id(21)).unwrap();
                marker.cell = Some(id(11));
                marker.pos = [64., 0., 0.];
                advance(g, 1.1);
                g.frames(2);
                if patch.is_some() {
                    assert_eq!(g.world.peek(actor).unwrap().pos[0], -32.);
                    assert!(!g.extra[&actor].package_goal_met);
                    return;
                }
                assert!(g.world.peek(actor).unwrap().pos[0] > -32.);
                for _ in 0..105 {
                    let x = g.world.peek(actor).unwrap().pos[0] + 1.;
                    g.set_actor_place(id(29), Some(if x >= 0. { id(11) } else { id(10) }), [x, 0., 0.], 0.)
                        .unwrap();
                    g.tick();
                }
                assert_eq!(g.cell_of(actor), Some(id(11)));
                assert!(g.world.peek(actor).unwrap().pos[0] >= 56.);
                assert!(g.extra[&actor].package_goal_met);
                let done = |g: &Game<'_>| {
                    g.events.iter().filter(|e|matches!(&e.kind,EventKind::BlockRun{block,on:Some(r),..}if *r==actor && block=="OnPackageDone")).count()
                };
                assert_eq!(done(g), 1);
                t160c_cold(g);
                g.cfg.headless_packages = true;
                g.frames(5);
                assert_eq!(done(g), 0);
                assert!(g.extra[&actor].package_goal_met);
            },
        );
    }
}
