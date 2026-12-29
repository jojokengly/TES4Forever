use super::*;
use crate::game::GameConfig;
use crate::GameData;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_oblivion::script_state::CompanionArrival;
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use fnv_world::pathgrid::PathGridPoint;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Mutex,
};

struct ReplanNav {
    grid: PathGrid,
    source: FormId,
    peer_cell: FormId,
    door: FormId,
    blocked_edges: Mutex<Vec<(Pos, Pos)>>,
    walk_calls: AtomicUsize,
    allow_door: bool,
    allow_landing: bool,
    allow_detached: AtomicBool,
}

impl ReplanNav {
    fn new(grid: PathGrid, source: FormId, peer_cell: FormId, door: FormId, blocked: Vec<(Pos, Pos)>) -> Self {
        Self {
            grid,
            source,
            peer_cell,
            door,
            blocked_edges: Mutex::new(blocked),
            walk_calls: AtomicUsize::new(0),
            allow_door: true,
            allow_landing: true,
            allow_detached: AtomicBool::new(true),
        }
    }

    fn is_blocked(&self, from: Pos, to: Pos) -> bool {
        self.walk_calls.fetch_add(1, Ordering::SeqCst);
        let list = self.blocked_edges.lock().unwrap();
        !list.iter().any(|&(a, b)| distance(from, a) < 0.05 && distance(to, b) < 0.05)
    }

    fn set_blocked(&self, blocked: Vec<(Pos, Pos)>) {
        *self.blocked_edges.lock().unwrap() = blocked;
    }
}

impl Navigation for ReplanNav {
    fn door_contact(&self, _: &Game<'_>, _: FormId, door: FormId) -> bool {
        self.allow_door && door == self.door
    }
    fn detached_door_contact(&self, _: &Game<'_>, _: FormId, _: FormId, _: Pos, door: FormId) -> bool {
        self.allow_door && door == self.door
    }
    fn landing_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, _: Pos) -> bool {
        self.allow_landing && cell == self.peer_cell
    }
    fn remote_landing_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, _: Pos) -> bool {
        self.allow_landing && cell == self.peer_cell
    }
    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        (cell == self.source).then_some(&self.grid)
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        120.
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, from: Pos, to: Pos) -> bool {
        self.is_blocked(from, to)
    }
    fn detached_walkable(&self, _: &Game<'_>, _: FormId, cell: FormId, from: Pos, to: Pos) -> bool {
        cell == self.source && self.allow_detached.load(Ordering::SeqCst) && self.is_blocked(from, to)
    }
    fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
        true
    }
}

fn make_grid(cell: u32, pts: Vec<Pos>, edges: Vec<(usize, usize)>) -> PathGrid {
    let mut adjacency = vec![Vec::new(); pts.len()];
    for (u, v) in edges {
        adjacency[u].push(v as u16);
    }
    PathGrid {
        form_id: cell + 500,
        cell,
        points: pts
            .into_iter()
            .map(|pos| PathGridPoint {
                pos,
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            })
            .collect(),
        adjacency,
        inter_cell: vec![],
        ref_links: vec![],
    }
}

#[derive(Default)]
struct RCase {
    shift: u32,
    prefix: bool,
    rename: bool,
    follow: bool,
    follow_dist: i32,
}

fn build_fixture(
    c: RCase,
    grid_fn: impl FnOnce(u32) -> PathGrid,
    blocked: Vec<(Pos, Pos)>,
    run: impl FnOnce(&mut Game<'_>, &dyn Fn(u32) -> FormId, Arc<ReplanNav>),
) {
    let raw = |i: u32| 0x7000 + c.shift + i;
    let id = |i: u32| FormId(raw(i) | (u32::from(c.prefix) << 24));
    let sub = |k: &[u8; 4], v: &[u8]| [k.as_slice(), &(v.len() as u16).to_le_bytes(), v].concat();
    let rec = |k: &[u8; 4], fid: u32, flags: u32, v: &[u8]| {
        [
            k.as_slice(),
            &(v.len() as u32).to_le_bytes(),
            &flags.to_le_bytes(),
            &fid.to_le_bytes(),
            &[0; 4],
            v,
        ]
        .concat()
    };
    let grp = |k: &[u8; 4], kind: u32, v: &[u8]| {
        [
            b"GRUP".as_slice(),
            &((v.len() + 20) as u32).to_le_bytes(),
            k,
            &kind.to_le_bytes(),
            &[0; 4],
            v,
        ]
        .concat()
    };
    let label = |i: u32| {
        sub(
            b"EDID",
            format!("{}{i}\0", if c.rename { "Quartz" } else { "Amber" }).as_bytes(),
        )
    };
    let hdr = |n: u32| {
        rec(
            b"TES4",
            0,
            1,
            &sub(
                b"HEDR",
                &[1f32.to_le_bytes(), n.to_le_bytes(), 0x9000u32.to_le_bytes()].concat(),
            ),
        )
    };
    let mut plugins = Vec::new();
    if c.prefix {
        plugins.push(Plugin::parse(&hdr(0), "Prior.esm".into()).unwrap());
    }
    let mut raw_bytes = hdr(10);
    let mut globals = Vec::new();
    for (n, (k, v)) in [
        ("GameYear", 11f32),
        ("GameMonth", 2.),
        ("GameDay", 4.),
        ("GameDaysPassed", 3.),
        ("GameHour", 13.0),
    ]
    .into_iter()
    .enumerate()
    {
        globals.extend(rec(
            b"GLOB",
            raw(100 + n as u32),
            0,
            &[
                sub(b"EDID", format!("{k}\0").as_bytes()),
                sub(b"FNAM", b"f"),
                sub(b"FLTV", &v.to_le_bytes()),
            ]
            .concat(),
        ));
    }
    raw_bytes.extend(grp(b"GLOB", 0, &globals));
    raw_bytes.extend(grp(
        b"NPC_",
        0,
        &rec(
            b"NPC_",
            raw(1),
            0,
            &[label(1), sub(b"ACBS", &[0u8; 16]), sub(b"PKID", &raw(5).to_le_bytes())].concat(),
        ),
    ));
    raw_bytes.extend(grp(b"DOOR", 0, &rec(b"DOOR", raw(2), 0, &label(2))));
    raw_bytes.extend(grp(b"STAT", 0, &rec(b"STAT", raw(3), 0, &label(3))));

    let pack_body = if c.follow {
        let mut ptdt = [0u8; 12];
        ptdt[0..4].copy_from_slice(&0u32.to_le_bytes());
        ptdt[4..8].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
        ptdt[8..12].copy_from_slice(&c.follow_dist.to_le_bytes());
        let pkdt = [0u32.to_le_bytes().as_slice(), &[1, 0, 0, 0]].concat();
        [
            label(5),
            sub(b"PKDT", &pkdt),
            sub(b"PSDT", &[0xFF, 0xFF, 0xFF, 0xFF, 13, 0, 5, 0]),
            sub(b"PTDT", &ptdt),
        ]
        .concat()
    } else {
        let mut loc = [0u8; 12];
        loc[0..4].copy_from_slice(&0u32.to_le_bytes());
        loc[4..8].copy_from_slice(&raw(21).to_le_bytes());
        loc[8..12].copy_from_slice(&0i32.to_le_bytes());
        let pkdt = [
            flags::MUST_COMPLETE.to_le_bytes().as_slice(),
            &[6, 0, 0, 0],
        ]
        .concat();
        [
            label(5),
            sub(b"PKDT", &pkdt),
            sub(b"PSDT", &[0xFF, 0xFF, 0xFF, 0xFF, 13, 0, 5, 0]),
            sub(b"PLDT", &loc),
        ]
        .concat()
    };
    raw_bytes.extend(grp(b"PACK", 0, &rec(b"PACK", raw(5), 0, &pack_body)));

    let placed = |i: u32, base: u32, pos: Pos, sig: &[u8; 4], extra: &[u8]| {
        let mut d = [0u8; 24];
        for k in 0..3 {
            d[k * 4..(k + 1) * 4].copy_from_slice(&pos[k].to_le_bytes());
        }
        rec(
            sig,
            raw(i),
            0,
            &[sub(b"NAME", &raw(base).to_le_bytes()), extra.to_vec(), sub(b"DATA", &d)].concat(),
        )
    };
    let xtel = |peer: u32, pos: Pos| {
        let mut b = [0u8; 32];
        b[..4].copy_from_slice(&raw(peer).to_le_bytes());
        for k in 0..3 {
            b[4 + k * 4..8 + k * 4].copy_from_slice(&pos[k].to_le_bytes());
        }
        sub(b"XTEL", &b)
    };
    let cell_a_refs = [
        placed(20, 1, [0., 0., 0.], b"ACHR", &[]),
        placed(22, 2, [200., 0., 0.], b"REFR", &xtel(23, [450., 0., 0.])),
    ]
    .concat();
    let cell_b_refs = [
        placed(23, 2, [450., 0., 0.], b"REFR", &xtel(22, [200., 0., 0.])),
        placed(21, 3, [650., 0., 0.], b"REFR", &[]),
    ]
    .concat();
    let cell_a = [
        rec(b"CELL", raw(10), 0, &[label(10), sub(b"DATA", &[1])].concat()),
        grp(
            &raw(10).to_le_bytes(),
            6,
            &grp(&raw(10).to_le_bytes(), 8, &cell_a_refs),
        ),
    ]
    .concat();
    let cell_b = [
        rec(b"CELL", raw(11), 0, &[label(11), sub(b"DATA", &[1])].concat()),
        grp(
            &raw(11).to_le_bytes(),
            6,
            &grp(&raw(11).to_le_bytes(), 8, &cell_b_refs),
        ),
    ]
    .concat();
    raw_bytes.extend(grp(b"CELL", 0, &[cell_a, cell_b].concat()));
    plugins.push(Plugin::parse(&raw_bytes, "Replan144.esm".into()).unwrap());

    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion")).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    let grid = grid_fn(id(10).0);
    let nav = Arc::new(ReplanNav::new(grid, id(10), id(11), id(22), blocked));
    data.headless_navigation = Some(nav.clone());
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig {
            headless_packages: true,
            package_interval: Some(1.),
            ..Default::default()
        },
    );
    run(&mut g, &id, nav);
}

fn diamond_grid(cell: u32) -> PathGrid {
    // 0: start [0, 0, 0]
    // 1: shorter upper detour [100, 40, 0]  (0->1->3 = 215.4u)
    // 2: longer lower detour [100, -80, 0]  (0->2->3 = 256.1u)
    // 3: goal/door [200, 0, 0]
    make_grid(
        cell,
        vec![[0., 0., 0.], [100., 40., 0.], [100., -80., 0.], [200., 0., 0.]],
        vec![(0, 1), (1, 0), (1, 3), (3, 1), (0, 2), (2, 0), (2, 3), (3, 2)],
    )
}

#[test]
fn replan_144_walk_point_detour_toggle_and_directed_edges() {
    let blocked = vec![([0., 0., 0.], [100., 40., 0.])];
    build_fixture(RCase::default(), diamond_grid, blocked, |g, id, nav| {
        let cell = id(10);
        let actor = id(20);
        g.set_loaded([cell].into_iter().collect());
        let from = Pose { cell, pos: [0., 0., 0.], heading: 0. };
        let goal = [200., 0., 0.];
        // Blocked shorter edge (0->1) detours via node 2 [100, -80, 0].
        assert_eq!(
            walk_point(g, nav.as_ref(), actor, &nav.grid, from, goal),
            Some(WalkProposal::Ordinary([100., -80., 0.]))
        );
        // Mid-stride on detour edge (0->2) while (0->1) stays blocked must continue
        // to node 2 (no tick-2 ping-pong back to node 0).
        let mid_detour = Pose { cell, pos: [1.5617376, -1.2493901, 0.], heading: 0. };
        assert_eq!(
            walk_point(g, nav.as_ref(), actor, &nav.grid, mid_detour, goal),
            Some(WalkProposal::Ordinary([100., -80., 0.]))
        );
        // Once (0->1) clears, mid-detour returns to node 0 to take shorter (0->1).
        nav.set_blocked(vec![]);
        assert_eq!(
            walk_point(g, nav.as_ref(), actor, &nav.grid, mid_detour, goal),
            Some(WalkProposal::Ordinary([0., 0., 0.]))
        );
        // Clearing (0->1) resumes shorter path via node 1 [100, 40, 0].
        assert_eq!(
            walk_point(g, nav.as_ref(), actor, &nav.grid, from, goal),
            Some(WalkProposal::Ordinary([100., 40., 0.]))
        );
        // Directed-only check: blocking (0->1) must NOT block reverse (1->0).
        nav.set_blocked(vec![([0., 0., 0.], [100., 40., 0.])]);
        assert_eq!(
            walk_point(
                g,
                nav.as_ref(),
                actor,
                &nav.grid,
                Pose { cell, pos: [100., 40., 0.], heading: 0. },
                [0., 0., 0.]
            ),
            Some(WalkProposal::Ordinary([0., 0., 0.]))
        );
        // Blocking both outgoing edges fails closed with None.
        nav.set_blocked(vec![
            ([0., 0., 0.], [100., 40., 0.]),
            ([0., 0., 0.], [100., -80., 0.]),
        ]);
        assert_eq!(walk_point(g, nav.as_ref(), actor, &nav.grid, from, goal), None);
        // Mid-stride on (0->2) with both (0->1) and (0->2) blocked must NOT leak
        // stale Iteration-1 `chosen = Some(Ordinary(node 0))` when replanning fails.
        nav.set_blocked(vec![
            ([0., 0., 0.], [100., 40., 0.]),
            ([0., 0., 0.], [100., -80., 0.]),
            (mid_detour.pos, [100., -80., 0.]),
        ]);
        assert_eq!(
            walk_point(g, nav.as_ref(), actor, &nav.grid, mid_detour, goal),
            None
        );
    });
}

#[test]
fn replan_144_portal_detours_renamed_remapped_and_cold_restores() {
    for shifted in [false, true] {
        let blocked = vec![([0., 0., 0.], [100., 40., 0.])];
        build_fixture(
            RCase {
                shift: if shifted { 820 } else { 0 },
                prefix: shifted,
                rename: shifted,
                ..Default::default()
            },
            diamond_grid,
            blocked,
            |g, id, nav| {
                let actor = id(20);
                g.set_loaded([id(10)].into_iter().collect());
                g.tick_packages();
                g.set_package(actor, Some(id(5)));
                if shifted {
                    let bytes = crate::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
                    let snap = crate::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
                    let w = World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
                    let mut restored = Game::restore(g.data, w, g.cfg, &snap).unwrap();
                    restored.set_loaded([id(10)].into_iter().collect());
                    restored.tick_packages();
                    for _ in 0..240 {
                        restored.tick_headless_packages(1. / 60.);
                        if restored.cell_of(actor) == Some(id(11)) {
                            break;
                        }
                    }
                    assert_eq!(
                        restored.cell_of(actor),
                        Some(id(11)),
                        "pos={:?} req={:?} extra={:?} nav_calls={}",
                        restored.world.peek(actor).map(|s| s.pos),
                        restored.portal_request(actor).is_some(),
                        restored.extra.get(&actor).map(|e| (
                            e.current_package,
                            e.package_goal_met,
                            e.package_invalidated,
                            e.package_relocated,
                            e.low_trip.is_some(),
                        )),
                        nav.walk_calls.load(Ordering::SeqCst),
                    );
                    assert_eq!(restored.action_refs.get(&id(22)), Some(&actor));
                    return;
                }
                let mut saw_detour_y = false;
                for _ in 0..240 {
                    g.tick_headless_packages(1. / 60.);
                    if let Some(s) = g.world.peek(actor) {
                        if s.cell == Some(id(10)) && s.pos[1] < -1. {
                            saw_detour_y = true;
                        }
                    }
                    if g.cell_of(actor) == Some(id(11)) {
                        break;
                    }
                }
                assert!(saw_detour_y, "portal actor must detour via lower node 2");
                assert_eq!(g.cell_of(actor), Some(id(11)));
                assert_eq!(g.action_refs.get(&id(22)), Some(&actor));
                assert!(nav.walk_calls.load(Ordering::SeqCst) > 0);
            },
        );
    }
}

#[test]
fn replan_144_companion_detours_and_distinguishes_retry_from_retire() {
    let blocked = vec![([0., 0., 0.], [100., 40., 0.])];
    build_fixture(
        RCase { follow: true, follow_dist: 100, ..Default::default() },
        diamond_grid,
        blocked,
        |g, id, nav| {
            let actor = id(20);
            g.set_actor_place(actor, Some(id(10)), [0., 0., 0.], 0.).unwrap();
            g.set_loaded([id(11)].into_iter().collect());
            g.set_actor_place(FormId::PLAYER_REF, Some(id(11)), [450., 0., 0.], 0.).unwrap();
            g.set_package(actor, Some(id(5)));
            g.oblivion_scripts.companion_arrivals.insert(
                actor,
                CompanionArrival {
                    origin: Some(id(10)),
                    destination: id(11),
                    door: id(22),
                    source_bits: [0., 0., 0.].map(f32::to_bits),
                    anchor_bits: [450., 0., 0.].map(f32::to_bits),
                    package: Some(id(5)),
                    yaw_bits: 0,
                    slot: 0,
                    retry_ticks: 0,
                },
            );
            // Detour succeeds when only (0->1) is blocked.
            for _ in 0..240 {
                g.tick_detached_companions(nav.as_ref(), 1. / 60.);
                if g.cell_of(actor) == Some(id(11)) {
                    break;
                }
            }
            assert_eq!(g.cell_of(actor), Some(id(11)), "detached companion must detour via lower node 2");
        },
    );
    // When all outgoing edges are blocked on a connected graph, retry (do NOT retire).
    let both_blocked = vec![
        ([0., 0., 0.], [100., 40., 0.]),
        ([0., 0., 0.], [100., -80., 0.]),
    ];
    build_fixture(
        RCase { follow: true, follow_dist: 100, ..Default::default() },
        diamond_grid,
        both_blocked,
        |g, id, nav| {
            let actor = id(20);
            g.set_actor_place(actor, Some(id(10)), [0., 0., 0.], 0.).unwrap();
            g.set_loaded([id(11)].into_iter().collect());
            g.set_actor_place(FormId::PLAYER_REF, Some(id(11)), [450., 0., 0.], 0.).unwrap();
            g.set_package(actor, Some(id(5)));
            g.oblivion_scripts.companion_arrivals.insert(
                actor,
                CompanionArrival {
                    origin: Some(id(10)),
                    destination: id(11),
                    door: id(22),
                    source_bits: [0., 0., 0.].map(f32::to_bits),
                    anchor_bits: [450., 0., 0.].map(f32::to_bits),
                    package: Some(id(5)),
                    yaw_bits: 0,
                    slot: 0,
                    retry_ticks: 0,
                },
            );
            g.tick_detached_companions(nav.as_ref(), 1. / 60.);
            assert!(
                g.oblivion_scripts.companion_arrivals.contains_key(&actor),
                "temporarily blocked companion must retry, not retire"
            );
            assert!(g.oblivion_scripts.companion_arrivals[&actor].retry_ticks > 0);
        },
    );
}

#[test]
fn replan_144_blocked_join_final_leg_and_nine_edge_cap_refuse() {
    // Blocked off-node join (from=[0, 10, 0] -> node 0=[0, 0, 0]) must fail closed immediately.
    let blocked_join = vec![([0., 10., 0.], [0., 0., 0.])];
    build_fixture(RCase::default(), diamond_grid, blocked_join, |g, id, nav| {
        let cell = id(10);
        let actor = id(20);
        g.set_loaded([cell].into_iter().collect());
        assert_eq!(
            walk_point(
                g,
                nav.as_ref(),
                actor,
                &nav.grid,
                Pose { cell, pos: [0., 10., 0.], heading: 0. },
                [200., 0., 0.]
            ),
            None
        );
        assert_eq!(nav.walk_calls.load(Ordering::SeqCst), 1, "must not replan past a blocked off-node join");
    });

    // Blocked final node-to-goal leg (path.len() == 1) must fail closed immediately.
    let blocked_final = vec![([200., 0., 0.], [210., 0., 0.])];
    build_fixture(RCase::default(), diamond_grid, blocked_final, |g, id, nav| {
        let cell = id(10);
        let actor = id(20);
        g.set_loaded([cell].into_iter().collect());
        assert_eq!(
            walk_point(
                g,
                nav.as_ref(),
                actor,
                &nav.grid,
                Pose { cell, pos: [200., 0., 0.], heading: 0. },
                [210., 0., 0.]
            ),
            None
        );
        assert_eq!(nav.walk_calls.load(Ordering::SeqCst), 1);
    });

    // 10 parallel branches where the first 9 shortest are blocked:
    // strict MAX_BLOCKED_EDGE_REPLANS = 8 means at most 9 walkable checks, never reaching branch 10.
    let mut pts = vec![[0., 0., 0.]];
    let mut edges = Vec::new();
    let mut blocked = Vec::new();
    for k in 0..10usize {
        let y = (k as f32 + 1.) * 10.;
        pts.push([100., y, 0.]);
        edges.push((0, k + 1));
        edges.push((k + 1, 11));
        if k < 9 {
            blocked.push(([0., 0., 0.], [100., y, 0.]));
        }
    }
    pts.push([200., 0., 0.]);
    build_fixture(
        RCase::default(),
        move |cell| make_grid(cell, pts, edges),
        blocked,
        |g, id, nav| {
            let cell = id(10);
            let actor = id(20);
            g.set_loaded([cell].into_iter().collect());
            assert_eq!(
                walk_point(
                    g,
                    nav.as_ref(),
                    actor,
                    &nav.grid,
                    Pose { cell, pos: [0., 0., 0.], heading: 0. },
                    [200., 0., 0.]
                ),
                None
            );
            assert_eq!(nav.walk_calls.load(Ordering::SeqCst), 9, "must stop after 8 exclusions (9 calls total)");
        },
    );
}

/// Mimics `fnvtool::headless_nav::Case::check`, which strictly requires `live(actor).feet == a`
/// in `walkable`, while exposing geometric `segment_walkable` without that constraint (`#158`).
struct FeetStrictNav {
    grid: PathGrid,
    cell: FormId,
    blocked: std::sync::Mutex<Vec<(Pos, Pos)>>,
}

impl FeetStrictNav {
    fn seg_clear(&self, a: Pos, b: Pos) -> bool {
        if (b[2] - a[2]).abs() > 30.0 {
            return false;
        }
        let blocked = self.blocked.lock().unwrap();
        !blocked.iter().any(|&(u, v)| u == a && v == b)
    }
}

impl Navigation for FeetStrictNav {
    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        (cell == self.cell).then_some(&self.grid)
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        120.0
    }
    fn walkable(&self, g: &Game<'_>, actor: FormId, a: Pos, b: Pos) -> bool {
        let Some((cell, feet)) = g.loaded_pose(actor).map(|p| (p.cell, p.pos)) else {
            return false;
        };
        cell == self.cell && feet == a && self.seg_clear(a, b)
    }
    fn segment_walkable(&self, g: &Game<'_>, actor: FormId, cell: FormId, a: Pos, b: Pos) -> bool {
        cell == self.cell
            && g.loaded_pose(actor).is_some_and(|p| p.cell == cell)
            && self.seg_clear(a, b)
    }
    fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
        true
    }
}

#[test]
fn replan_158_midpoint_past_half_with_feet_strict_nav_flat() {
    // 1. Past midpoint toward node 0: d(0, mid) = 90 < d(3, mid) = 110.
    // On unmodified b9d203c4, hop_clear(0, 1) called walkable(0, 1) with feet == mid != 0,
    // falsely blacklisting the sole bridge edge (0, 1) -> None.
    let mid_flat = [-90., 0., 0.];
    let grid_fn = |c| {
        make_grid(
            c,
            vec![[0., 0., 0.], [100., 0., 0.], [200., 0., 0.], [-200., 0., 0.]],
            vec![(3, 0), (0, 3), (0, 1), (1, 0), (1, 2), (2, 1)],
        )
    };
    build_fixture(RCase::default(), grid_fn, vec![], |g, id, _| {
        let cell = id(10);
        let actor = id(20);
        let nav = FeetStrictNav {
            grid: make_grid(
                cell.0,
                vec![[0., 0., 0.], [100., 0., 0.], [200., 0., 0.], [-200., 0., 0.]],
                vec![(3, 0), (0, 3), (0, 1), (1, 0), (1, 2), (2, 1)],
            ),
            cell,
            blocked: std::sync::Mutex::new(vec![]),
        };
        g.set_loaded([cell].into_iter().collect());
        g.set_actor_place(actor, Some(cell), mid_flat, 0.0).unwrap();
        let pose = Pose { cell, pos: mid_flat, heading: 0.0 };
        assert_eq!(
            walk_point(g, &nav, actor, &nav.grid, pose, [200., 0., 0.]),
            Some(WalkProposal::Ordinary([0., 0., 0.])),
            "midpoint on flat approach edge must not freeze when feet != path[0]"
        );

        // Cold SaveLoad at the midpoint preserves identical forward step.
        let bytes = crate::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
        let snap = crate::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
        let restored = Game::restore(
            g.data,
            World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap(),
            GameConfig::default(),
            &snap,
        )
        .unwrap();
        assert_eq!(
            walk_point(&restored, &nav, actor, &nav.grid, pose, [200., 0., 0.]),
            Some(WalkProposal::Ordinary([0., 0., 0.]))
        );

        // Mismatched cell refuses segment_walkable.
        assert!(!nav.segment_walkable(&restored, actor, id(11), [0., 0., 0.], [100., 0., 0.]));
    });

    // 2. MG04-shaped stair bridge: 3 <-> 0 (flat), 0 <-> 1 (dz=+64), 1 <-> 2 (upstairs flat).
    let stair_grid_fn = |c| {
        make_grid(
            c,
            vec![[0., 0., 0.], [100., 0., 64.], [200., 0., 64.], [-200., 0., 0.]],
            vec![(3, 0), (0, 3), (0, 1), (1, 0), (1, 2), (2, 1)],
        )
    };
    build_fixture(RCase::default(), stair_grid_fn, vec![], |g, id, _| {
        let cell = id(10);
        let actor = id(20);
        let nav = FeetStrictNav {
            grid: make_grid(
                cell.0,
                vec![[0., 0., 0.], [100., 0., 64.], [200., 0., 64.], [-200., 0., 0.]],
                vec![(3, 0), (0, 3), (0, 1), (1, 0), (1, 2), (2, 1)],
            ),
            cell,
            blocked: std::sync::Mutex::new(vec![]),
        };
        g.set_loaded([cell].into_iter().collect());
        g.set_actor_place(actor, Some(cell), mid_flat, 0.0).unwrap();
        let pose = Pose { cell, pos: mid_flat, heading: 0.0 };
        assert_eq!(
            walk_point(g, &nav, actor, &nav.grid, pose, [200., 0., 64.]),
            None,
            "non-stair walk_point must keep dz=+64 bridge unwalkable"
        );
        assert_eq!(
            walk_point_ex(g, &nav, actor, &nav.grid, pose, [200., 0., 64.], true),
            Some(WalkProposal::Ordinary([0., 0., 0.])),
            "stair-eligible walk_point_ex must not blacklist dz=+64 bridge at midpoint"
        );
    });

    // 3. Genuine blocked shorter hop (0 -> 1) on diamond grid under FeetStrictNav:
    // mid-detour on (0 -> 2) still continues to node 2 (no ping-pong back to node 0).
    let mid_detour = [1.5617376, -1.2493901, 0.];
    build_fixture(RCase::default(), diamond_grid, vec![], |g, id, _| {
        let cell = id(10);
        let actor = id(20);
        let nav = FeetStrictNav {
            grid: diamond_grid(cell.0),
            cell,
            blocked: std::sync::Mutex::new(vec![([0., 0., 0.], [100., 40., 0.])]),
        };
        g.set_loaded([cell].into_iter().collect());
        g.set_actor_place(actor, Some(cell), mid_detour, 0.0).unwrap();
        let pose = Pose { cell, pos: mid_detour, heading: 0.0 };
        assert_eq!(
            walk_point(g, &nav, actor, &nav.grid, pose, [200., 0., 0.]),
            Some(WalkProposal::Ordinary([100., -80., 0.]))
        );
    });

    // 4. Portal approach (`portal.rs:427`) past midpoint toward multi-hop door stance under FeetStrictNav.
    let portal_grid_fn = |c| {
        make_grid(
            c,
            vec![[0., 0., 0.], [100., 0., 0.], [200., 0., 0.], [-200., 0., 0.]],
            vec![(3, 0), (0, 3), (0, 1), (1, 0), (1, 2), (2, 1)],
        )
    };
    build_fixture(RCase::default(), portal_grid_fn, vec![], |g, id, _| {
        let cell = id(10);
        let actor = id(20);
        let nav = FeetStrictNav {
            grid: make_grid(
                cell.0,
                vec![[0., 0., 0.], [100., 0., 0.], [200., 0., 0.], [-200., 0., 0.]],
                vec![(3, 0), (0, 3), (0, 1), (1, 0), (1, 2), (2, 1)],
            ),
            cell,
            blocked: std::sync::Mutex::new(vec![]),
        };
        g.set_loaded([cell].into_iter().collect());
        g.set_actor_place(actor, Some(cell), mid_flat, 0.0).unwrap();
        g.tick_packages();
        g.set_package(actor, Some(id(5)));
        let req = g.portal_request(actor).expect("expected portal request");
        g.step_portal(&nav, req, 1. / 60.);
        let after_x = g.world.peek(actor).unwrap().pos[0];
        assert!(
            after_x > mid_flat[0],
            "portal midpoint approach stalled under FeetStrictNav: before={}, after={after_x}",
            mid_flat[0]
        );
    });
}
