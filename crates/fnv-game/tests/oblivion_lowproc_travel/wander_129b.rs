use super::*;
use fnv_game::ai::headless::Navigation;
use fnv_world::pathgrid::{PathGrid, PathGridPoint};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};

struct WanderNav {
    grid: PathGrid,
    source: FormId,
    peer_cell: FormId,
    door: FormId,
    segment_ok: AtomicBool,
    segment_after_first: Option<bool>,
    segment_calls: AtomicUsize,
    landing_calls: AtomicUsize,
    allow_door: bool,
    allow_landing: bool,
}

impl Navigation for WanderNav {
    fn door_contact(&self, _: &Game<'_>, _: FormId, door: FormId) -> bool {
        self.allow_door && door == self.door
    }
    fn remote_landing_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, _: [f32; 3]) -> bool {
        self.landing_calls.fetch_add(1, Ordering::SeqCst);
        self.allow_landing && cell == self.peer_cell
    }
    fn remote_segment_clear(
        &self,
        _: &Game<'_>,
        _: FormId,
        cell: FormId,
        _: [f32; 3],
        _: [f32; 3],
    ) -> bool {
        let n = self.segment_calls.fetch_add(1, Ordering::SeqCst);
        if cell != self.peer_cell {
            return false;
        }
        let ok = self.segment_ok.load(Ordering::SeqCst);
        if n == 0 {
            if let Some(next) = self.segment_after_first {
                self.segment_ok.store(next, Ordering::SeqCst);
            }
        }
        ok
    }
    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        (cell == self.source).then_some(&self.grid)
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        120.
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, _: [f32; 3], _: [f32; 3]) -> bool {
        true
    }
    fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
        true
    }
}

#[derive(Default)]
struct WCase {
    shift: u32,
    prefix: bool,
    rename: bool,
    near_ref: bool,
    radius: i32,
    marker_offset: [f32; 3],
    exterior_dest: bool,
    non_stat_target: bool,
    ptdt: bool,
    no_low: bool,
    lock_door: bool,
    lock_at_location: bool,
    dz_48_edge: bool,
    fallout: bool,
    allow_segment: bool,
    block_segment_after_first: bool,
    no_segment_override: bool,
    move_marker: bool,
    already_in_dest: bool,
    parent_only_door: bool,
    scripted_door: bool,
}

fn build_wander(
    c: WCase,
    run: impl FnOnce(&mut Game<'_>, &dyn Fn(u32) -> FormId, Arc<WanderNav>),
) {
    let tes4 = !c.fallout;
    let raw = |i: u32| 0x7000 + c.shift + i;
    let id = |i: u32| FormId(raw(i) | (u32::from(c.prefix) << 24));
    let mut plugins = Vec::new();
    if c.prefix {
        plugins.push(Plugin::parse(&tes4_header(tes4, &[]), "Prior.esm".into()).unwrap());
    }
    let mut bytes = tes4_header(tes4, &[]);
    let r = |tag: &[u8; 4], i, flags, body: &[u8]| rec(tag, raw(i), flags, body, tes4);
    let label = |i| {
        sub(
            b"EDID",
            format!("{}{i}\0", if c.rename { "Noir" } else { "Sage" }).as_bytes(),
        )
    };
    let mut globals = vec![];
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
        globals.extend(r(
            b"GLOB",
            100 + n as u32,
            0,
            &[
                sub(b"EDID", format!("{k}\0").as_bytes()),
                sub(b"FNAM", b"f"),
                sub(b"FLTV", &v.to_le_bytes()),
            ]
            .concat(),
        ));
    }
    bytes.extend(grup_top(b"GLOB", &globals, tes4));

    let mut acbs = [0u8; 16];
    if c.no_low {
        acbs[..4].copy_from_slice(&32u32.to_le_bytes());
    }
    let mut actor = [label(1), sub(b"ACBS", &acbs), sub(b"PKID", &raw(5).to_le_bytes())].concat();
    if tes4 {
        let scda = build_blocks_scda(&[
            (fnv_game::game::event::ON_PACKAGE_START, vec![]),
            (fnv_game::game::event::ON_PACKAGE_DONE, vec![]),
            (fnv_game::game::event::ON_PACKAGE_CHANGE, vec![]),
        ]);
        let mut scpts = scpt_rec(raw(7), "Watch", &scda, &[], true);
        if c.scripted_door {
            let door_scda = build_blocks_scda(&[(fnv_game::game::event::ON_ACTIVATE, vec![])]);
            scpts.extend(scpt_rec(raw(8), "BlockDoor", &door_scda, &[], true));
        }
        bytes.extend(grup_top(b"SCPT", &scpts, true));
        actor.extend(sub(b"SCRI", &raw(7).to_le_bytes()));
    }
    bytes.extend(grup_top(b"NPC_", &r(b"NPC_", 1, 0, &actor), tes4));
    let mut door_base = label(2);
    if c.scripted_door {
        door_base.extend(sub(b"SCRI", &raw(8).to_le_bytes()));
    }
    bytes.extend(grup_top(b"DOOR", &r(b"DOOR", 2, 0, &door_base), tes4));
    bytes.extend(grup_top(b"STAT", &r(b"STAT", 3, 0, &label(3)), tes4));
    if c.non_stat_target {
        bytes.extend(grup_top(b"CONT", &r(b"CONT", 4, 0, &label(4)), tes4));
    }

    // Location: InCell (type 1) or NearReference (type 0)
    let mut loc = [0u8; 12];
    if c.near_ref {
        loc[0..4].copy_from_slice(&0u32.to_le_bytes());
        loc[4..8].copy_from_slice(&raw(21).to_le_bytes());
    } else {
        loc[0..4].copy_from_slice(&1u32.to_le_bytes());
        loc[4..8].copy_from_slice(&raw(11).to_le_bytes());
    }
    loc[8..12].copy_from_slice(&c.radius.to_le_bytes());

    let mut pk_flags = 0u32;
    if c.lock_at_location {
        pk_flags |= fnv_game::package::flags::LOCK_DOORS_AT_LOCATION;
    }
    let pkdt = if tes4 {
        [pk_flags.to_le_bytes().as_slice(), &[5, 0, 0, 0]].concat()
    } else {
        [pk_flags.to_le_bytes().as_slice(), &[5, 0, 0, 0, 0, 0, 0, 0]].concat()
    };
    let mut pack = [
        label(5),
        sub(b"PKDT", &pkdt),
        sub(b"PSDT", &[0xFF, 0xFF, 0xFF, 0xFF, 13, 0, 5, 0]),
        sub(b"PLDT", &loc),
    ]
    .concat();
    if c.ptdt {
        let mut ptdt = [0u8; 12];
        ptdt[4..8].copy_from_slice(&raw(21).to_le_bytes());
        pack.extend(sub(b"PTDT", &ptdt));
    }
    bytes.extend(grup_top(b"PACK", &r(b"PACK", 5, 0, &pack), tes4));

    let placed = |i, base, pos: [f32; 3], tag: &[u8; 4], extra: &[u8]| {
        let mut data = [0u8; 24];
        for k in 0..3 {
            data[k * 4..(k + 1) * 4].copy_from_slice(&pos[k].to_le_bytes());
        }
        r(
            tag,
            i,
            0,
            &[sub(b"NAME", &raw(base).to_le_bytes()), extra.to_vec(), sub(b"DATA", &data)].concat(),
        )
    };
    let xtel = |peer, pos: [f32; 3]| {
        let mut b = [0u8; 32];
        b[..4].copy_from_slice(&raw(peer).to_le_bytes());
        for k in 0..3 {
            b[4 + k * 4..8 + k * 4].copy_from_slice(&pos[k].to_le_bytes());
        }
        sub(b"XTEL", &b)
    };
    let xloc = |level: u8| {
        let mut b = [0u8; 12];
        b[0] = level;
        sub(b"XLOC", &b)
    };

    let actor_pos = if c.already_in_dest { [450., 0., 0.] } else { [0., 0., 0.] };
    let door_a_extra = [
        xtel(23, [450., 0., 0.]),
        if c.lock_door { xloc(50) } else { vec![] },
        if c.parent_only_door {
            sub(b"XAPD", &[1])
        } else {
            vec![]
        },
    ]
    .concat();
    let mut cell_a_refs = if c.already_in_dest {
        vec![]
    } else {
        placed(20, 1, actor_pos, b"ACHR", &[])
    };
    cell_a_refs.extend(placed(22, 2, [90., 0., 0.], b"REFR", &door_a_extra));

    let marker_pos = [
        450. + c.marker_offset[0],
        c.marker_offset[1],
        c.marker_offset[2],
    ];
    let mut cell_b_refs = if c.already_in_dest {
        placed(20, 1, actor_pos, b"ACHR", &[])
    } else {
        vec![]
    };
    cell_b_refs.extend(placed(23, 2, [450., 0., 0.], b"REFR", &xtel(22, [90., 0., 0.])));
    // Extra non-teleport owned door in peer interior to count Lock Doors At Location fires.
    cell_b_refs.extend(placed(
        24,
        2,
        [400., 50., 0.],
        b"REFR",
        &[xloc(50), sub(b"XOWN", &raw(1).to_le_bytes())].concat(),
    ));
    if c.near_ref {
        cell_b_refs.extend(placed(
            21,
            if c.non_stat_target { 4 } else { 3 },
            marker_pos,
            b"REFR",
            &[],
        ));
    }

    let cell_a = [
        r(b"CELL", 10, 0, &[label(10), sub(b"DATA", &[1])].concat()),
        grup_children(raw(10), 6, &grup_children(raw(10), 8, &cell_a_refs, tes4), tes4),
    ]
    .concat();
    let cell_b = [
        r(
            b"CELL",
            11,
            0,
            &[
                label(11),
                sub(b"DATA", &[u8::from(!c.exterior_dest)]),
                if c.exterior_dest {
                    sub(b"XCLC", &[0i32.to_le_bytes(), 0i32.to_le_bytes()].concat())
                } else {
                    vec![]
                },
            ]
            .concat(),
        ),
        grup_children(raw(11), 6, &grup_children(raw(11), 8, &cell_b_refs, tes4), tes4),
    ]
    .concat();

    if c.exterior_dest {
        let mut wrld = r(b"WRLD", 30, 0, &label(30));
        wrld.extend(grup_children(raw(30), 1, &cell_b, tes4));
        bytes.extend(grup_top(b"CELL", &cell_a, tes4));
        bytes.extend(grup_top(b"WRLD", &wrld, tes4));
    } else {
        bytes.extend(grup_top(b"CELL", &[cell_a, cell_b].concat(), tes4));
    }

    plugins.push(Plugin::parse(&bytes, "Wander.esm".into()).unwrap());
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(
        Path::new(env!("CARGO_MANIFEST_DIR")).join(if tes4 {
            "../../schemas/oblivion"
        } else {
            "../../schemas/fnv"
        }),
    )
    .unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(
        &lo,
        &schema,
        FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );

    let pts = if c.dz_48_edge {
        vec![[0., 0., 0.], [46., 0., -48.], [90., 0., -48.]]
    } else {
        vec![[0., 0., 0.], [90., 0., 0.]]
    };
    let mut adj = vec![Vec::new(); pts.len()];
    for i in 0..pts.len() - 1 {
        adj[i].push((i + 1) as u16);
        adj[i + 1].push(i as u16);
    }
    let grid = PathGrid {
        form_id: raw(40),
        cell: id(10).0,
        points: pts
            .into_iter()
            .map(|pos| PathGridPoint {
                pos,
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            })
            .collect(),
        adjacency: adj,
        inter_cell: vec![],
        ref_links: vec![],
    };
    let nav = Arc::new(WanderNav {
        grid,
        source: id(10),
        peer_cell: id(11),
        door: id(22),
        segment_ok: AtomicBool::new(c.allow_segment),
        segment_after_first: c.block_segment_after_first.then_some(false),
        segment_calls: AtomicUsize::new(0),
        landing_calls: AtomicUsize::new(0),
        allow_door: true,
        allow_landing: true,
    });
    if c.no_segment_override {
        struct NoSegNav(Arc<WanderNav>);
        impl Navigation for NoSegNav {
            fn door_contact(&self, g: &Game<'_>, a: FormId, d: FormId) -> bool {
                self.0.door_contact(g, a, d)
            }
            fn remote_landing_clear(
                &self,
                g: &Game<'_>,
                a: FormId,
                c: FormId,
                p: [f32; 3],
            ) -> bool {
                self.0.remote_landing_clear(g, a, c, p)
            }
            fn grid(&self, c: FormId) -> Option<&PathGrid> {
                self.0.grid(c)
            }
            fn speed(&self, g: &Game<'_>, a: FormId) -> f32 {
                self.0.speed(g, a)
            }
            fn walkable(&self, g: &Game<'_>, a: FormId, f: [f32; 3], t: [f32; 3]) -> bool {
                self.0.walkable(g, a, f, t)
            }
            fn contact(&self, g: &Game<'_>, a: FormId, t: FormId) -> bool {
                self.0.contact(g, a, t)
            }
        }
        data.headless_navigation = Some(Arc::new(NoSegNav(nav.clone())));
    } else {
        data.headless_navigation = Some(nav.clone());
    }

    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig {
            headless_packages: true,
            package_interval: Some(1.),
            ..Default::default()
        },
    );
    if c.lock_at_location {
        g.world.unlock(id(24)).unwrap();
    }
    if c.move_marker {
        g.world.get(id(21)).unwrap().pos[0] += 5.;
    }
    run(&mut g, &id, nav);
}

#[test]
fn wander_129b_b1_incell_crosses_once_and_cold_restores() {
    for shifted in [false, true] {
        build_wander(
            WCase {
                shift: if shifted { 730 } else { 0 },
                prefix: shifted,
                rename: shifted,
                lock_at_location: true,
                ..Default::default()
            },
            |g, id, nav| {
                let actor = id(20);
                g.set_loaded([id(10)].into_iter().collect());
                advance(g, 1.1);
                assert_eq!(g.extra[&actor].current_package, Some(id(5)));
                assert!(!g.extra[&actor].package_reached);
                if shifted {
                    t160c_cold(g);
                    g.cfg.headless_packages = true;
                }
                let serial_before_cross = g.world.lock_serial();
                for _ in 0..120 {
                    g.tick();
                    if g.cell_of(actor) == Some(id(11)) {
                        break;
                    }
                }
                assert_eq!(g.cell_of(actor), Some(id(11)));
                assert_eq!(g.world.peek(actor).unwrap().pos, [450., 0., 0.]);
                assert_eq!(g.action_refs.get(&id(22)), Some(&actor));
                assert!(!g.loaded_cells.contains(&id(11)));
                assert!(g.extra[&actor].low_trip.is_none());
                assert!(g.extra[&actor].package_reached);
                assert!(!g.extra[&actor].package_goal_met);
                // Lock Doors At Location fired on peer interior door exactly once.
                assert!(g.world.lock_of(id(24)).is_some_and(|l| l.locked));
                assert_eq!(g.world.lock_serial(), serial_before_cross + 1);
                assert_eq!(nav.landing_calls.load(Ordering::SeqCst), 2);
                assert_eq!(meeting_done_count(g, actor), 0);
                // Unlock door, cold-restore, tick again: must NOT replay crossing or location lock!
                g.world.unlock(id(24)).unwrap();
                t160c_cold(g);
                g.cfg.headless_packages = true;
                let serial_after_restore = g.world.lock_serial();
                advance(g, 1.0);
                assert_eq!(g.cell_of(actor), Some(id(11)));
                assert!(g.extra[&actor].package_reached);
                assert_eq!(nav.landing_calls.load(Ordering::SeqCst), 2);
                assert_eq!(g.world.lock_serial(), serial_after_restore);
                assert!(g.world.lock_of(id(24)).is_some_and(|l| !l.locked));
            },
        );
    }
}

#[test]
fn wander_129b_b2_near_reference_requires_radius_and_segment_proof() {
    // Positive: radius == 0 exact landing match, segment clear before AND after hook.
    build_wander(
        WCase {
            near_ref: true,
            radius: 0,
            marker_offset: [0., 0., 0.],
            allow_segment: true,
            lock_at_location: true,
            ..Default::default()
        },
        |g, id, nav| {
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            advance(g, 1.1);
            for _ in 0..120 {
                g.tick();
                if g.cell_of(actor) == Some(id(11)) {
                    break;
                }
            }
            assert_eq!(g.cell_of(actor), Some(id(11)));
            assert_eq!(g.world.peek(actor).unwrap().pos, [450., 0., 0.]);
            assert_eq!(nav.segment_calls.load(Ordering::SeqCst), 2);
            assert!(g.extra[&actor].package_reached);
            assert!(!g.extra[&actor].package_goal_met);
            assert!(g.world.lock_of(id(24)).is_some_and(|l| l.locked));
            assert_eq!(g.world.lock_serial(), 2);
            assert_eq!(meeting_done_count(g, actor), 0);
        },
    );

    // Positive: within authored radius (landing stays at exact XTEL pose, NO marker snap!).
    build_wander(
        WCase {
            near_ref: true,
            radius: 10,
            marker_offset: [8., 0., 0.],
            allow_segment: true,
            ..Default::default()
        },
        |g, id, nav| {
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            advance(g, 1.1);
            for _ in 0..120 {
                g.tick();
                if g.cell_of(actor) == Some(id(11)) {
                    break;
                }
            }
            assert_eq!(g.cell_of(actor), Some(id(11)));
            assert_eq!(g.world.peek(actor).unwrap().pos, [450., 0., 0.]);
            assert_eq!(nav.segment_calls.load(Ordering::SeqCst), 2);
        },
    );

    // Negatives: outside radius, default-deny segment, blocked after hook, non-STAT, moved marker.
    for (name, c) in [
        (
            "outside_zero_radius",
            WCase {
                near_ref: true,
                radius: 0,
                marker_offset: [0.5, 0., 0.],
                allow_segment: true,
                ..Default::default()
            },
        ),
        (
            "outside_radius",
            WCase {
                near_ref: true,
                radius: 5,
                marker_offset: [8., 0., 0.],
                allow_segment: true,
                ..Default::default()
            },
        ),
        (
            "default_deny_segment",
            WCase {
                near_ref: true,
                radius: 10,
                no_segment_override: true,
                ..Default::default()
            },
        ),
        (
            "segment_blocked_after_hook",
            WCase {
                near_ref: true,
                radius: 10,
                allow_segment: true,
                block_segment_after_first: true,
                ..Default::default()
            },
        ),
        (
            "non_stat_target",
            WCase {
                near_ref: true,
                radius: 10,
                non_stat_target: true,
                allow_segment: true,
                ..Default::default()
            },
        ),
        (
            "moved_marker",
            WCase {
                near_ref: true,
                radius: 10,
                move_marker: true,
                allow_segment: true,
                ..Default::default()
            },
        ),
    ] {
        build_wander(c, |g, id, _| {
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            advance(g, 1.1);
            g.frames(120);
            assert_eq!(g.cell_of(actor), Some(id(10)), "{name}");
            assert!(!g.extra.get(&actor).is_some_and(|e| e.package_reached), "{name}");
        });
    }
}

#[test]
fn wander_129b_negatives_and_falcar_30u_gate_held() {
    for (name, c) in [
        (
            "exterior_umbacano_held",
            WCase {
                near_ref: true,
                radius: 800,
                exterior_dest: true,
                allow_segment: true,
                ..Default::default()
            },
        ),
        (
            "exterior_incell",
            WCase {
                exterior_dest: true,
                ..Default::default()
            },
        ),
        ("ptdt_present", WCase { ptdt: true, ..Default::default() }),
        ("negative_radius", WCase { radius: -1, ..Default::default() }),
        ("no_low_actor", WCase { no_low: true, ..Default::default() }),
        ("locked_door", WCase { lock_door: true, ..Default::default() }),
        ("parent_only_door", WCase { parent_only_door: true, ..Default::default() }),
        ("scripted_door", WCase { scripted_door: true, ..Default::default() }),
        // Falcar's -48z / 46XY edge stays strictly held (portal.rs 30u |dz| untouched).
        ("dz_48_edge_held", WCase { dz_48_edge: true, ..Default::default() }),
        ("fallout_isolated", WCase { fallout: true, ..Default::default() }),
    ] {
        build_wander(c, |g, id, _| {
            let actor = id(20);
            g.set_loaded([id(10)].into_iter().collect());
            advance(g, 1.1);
            g.frames(120);
            assert_eq!(g.cell_of(actor), Some(id(10)), "{name}");
            assert!(!g.extra.get(&actor).is_some_and(|e| e.package_reached), "{name}");
        });
    }

    // Actor already inside destination interior never bounces through the door.
    build_wander(
        WCase {
            already_in_dest: true,
            ..Default::default()
        },
        |g, id, nav| {
            let actor = id(20);
            g.set_loaded([id(11)].into_iter().collect());
            advance(g, 1.1);
            g.frames(60);
            assert_eq!(g.cell_of(actor), Some(id(11)));
            assert_eq!(nav.landing_calls.load(Ordering::SeqCst), 0);
        },
    );
}
