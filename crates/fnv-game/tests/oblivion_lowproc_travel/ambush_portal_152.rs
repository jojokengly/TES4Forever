//! `#152` Stage 1: `PackageType::Ambush` cross-cell `portal_request` & `departure_goal` controls.
//!
//! Strictly synthetic data (zero Oblivion quest IDs, zero quest credit).
use super::*;
use fnv_game::ai::headless::Navigation;
use fnv_world::pathgrid::{PathGrid, PathGridPoint};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

struct AmbushNav {
    grid: PathGrid,
    source: FormId,
    peer_cell: FormId,
    door: FormId,
    allow_door: bool,
    allow_landing: bool,
    landing_calls: AtomicUsize,
}

impl Navigation for AmbushNav {
    fn door_contact(&self, _: &Game<'_>, _: FormId, door: FormId) -> bool {
        self.allow_door && door == self.door
    }
    fn landing_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, _: [f32; 3]) -> bool {
        self.landing_calls.fetch_add(1, Ordering::SeqCst);
        self.allow_landing && cell == self.peer_cell
    }
    fn remote_landing_clear(&self, _: &Game<'_>, _: FormId, cell: FormId, _: [f32; 3]) -> bool {
        self.landing_calls.fetch_add(1, Ordering::SeqCst);
        self.allow_landing && cell == self.peer_cell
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
struct ACase {
    shift: u32,
    prefix: bool,
    rename: bool,
    fallout: bool,
    npc_listener: bool,
    exterior_dest: bool,
    non_stat_marker: bool,
    listener_is_self: bool,
    npc_zero_dist: bool,
    neg_radius: bool,
    neg_dist: bool,
    missing_pldt: bool,
    missing_ptdt: bool,
    lock_door: bool,
    one_way_door: bool,
    disabled_listener: bool,
    scripted_door: bool,
    deleted_marker: bool,
    start_far_from_door: bool,
    skip_unload_dest: bool,
    on_activate_disable_listener: bool,
}

fn build_ambush_env(
    c: &ACase,
) -> (
    GameData,
    FormStore,
    RefTable,
    Box<dyn Fn(u32) -> FormId>,
    Arc<AmbushNav>,
) {
    let tes4 = !c.fallout;
    let shift = c.shift;
    let prefix = c.prefix;
    let raw = |i: u32| 0x8000 + shift + i;
    let id = Box::new(move |i: u32| FormId((0x8000 + shift + i) | (u32::from(prefix) << 24)));
    let mut plugins = Vec::new();
    if c.prefix {
        plugins.push(Plugin::parse(&tes4_header(tes4, &[]), "Prior.esm".into()).unwrap());
    }
    let mut bytes = tes4_header(tes4, &[]);
    let r = |tag: &[u8; 4], i, flags, body: &[u8]| rec(tag, raw(i), flags, body, tes4);
    let label = |i| {
        sub(
            b"EDID",
            format!("{}{i}\0", if c.rename { "Umbra" } else { "Amber" }).as_bytes(),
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

    if tes4 && c.scripted_door {
        let door_scda = build_blocks_scda(&[(fnv_game::game::event::ON_ACTIVATE, vec![])]);
        bytes.extend(grup_top(
            b"SCPT",
            &scpt_rec(raw(8), "BlockDoor", &door_scda, &[], true),
            true,
        ));
    }

    let actor_base = [
        label(1),
        sub(b"ACBS", &[0u8; 16]),
        sub(b"PKID", &raw(5).to_le_bytes()),
    ]
    .concat();
    let listener_base = [label(24), sub(b"ACBS", &[0u8; 16])].concat();
    bytes.extend(grup_top(
        b"NPC_",
        &[
            r(b"NPC_", 1, 0, &actor_base),
            r(b"NPC_", 24, 0, &listener_base),
        ]
        .concat(),
        tes4,
    ));

    let mut door_base = label(2);
    if tes4 && c.scripted_door {
        door_base.extend(sub(b"SCRI", &raw(8).to_le_bytes()));
    }
    bytes.extend(grup_top(b"DOOR", &r(b"DOOR", 2, 0, &door_base), tes4));
    bytes.extend(grup_top(b"STAT", &r(b"STAT", 3, 0, &label(3)), tes4));
    if c.non_stat_marker {
        bytes.extend(grup_top(b"CONT", &r(b"CONT", 4, 0, &label(4)), tes4));
    }

    // PACK type=9 (Ambush)
    let pkdt = if tes4 {
        [0x1000u32.to_le_bytes().as_slice(), &[9, 0, 0, 0]].concat()
    } else {
        [0x1000u32.to_le_bytes().as_slice(), &[9, 0, 0, 0, 0, 0, 0, 0]].concat()
    };
    let mut pack = [
        label(5),
        sub(b"PKDT", &pkdt),
        sub(b"PSDT", &[0xFF, 0xFF, 0xFF, 0xFF, 13, 0, 5, 0]),
    ]
    .concat();
    if !c.missing_pldt {
        let mut loc = [0u8; 12];
        loc[0..4].copy_from_slice(&0u32.to_le_bytes()); // NearReference
        loc[4..8].copy_from_slice(&raw(21).to_le_bytes());
        let rad = if c.neg_radius { -10i32 } else { 256i32 };
        loc[8..12].copy_from_slice(&rad.to_le_bytes());
        pack.extend(sub(b"PLDT", &loc));
    }
    if !c.missing_ptdt {
        let mut ptdt = [0u8; 12];
        ptdt[0..4].copy_from_slice(&0u32.to_le_bytes()); // Reference
        let listener = if c.listener_is_self {
            raw(20)
        } else if c.npc_listener {
            raw(25)
        } else {
            FormId::PLAYER_REF.0
        };
        ptdt[4..8].copy_from_slice(&listener.to_le_bytes());
        let dist = if c.neg_dist {
            -5i32
        } else if c.npc_listener && !c.npc_zero_dist {
            180i32
        } else {
            0i32
        };
        ptdt[8..12].copy_from_slice(&dist.to_le_bytes());
        pack.extend(sub(b"PTDT", &ptdt));
    }
    bytes.extend(grup_top(b"PACK", &r(b"PACK", 5, 0, &pack), tes4));

    let placed = |i, base, pos: [f32; 3], tag: &[u8; 4], flags: u32, extra: &[u8]| {
        let mut data = [0u8; 24];
        for k in 0..3 {
            data[k * 4..(k + 1) * 4].copy_from_slice(&pos[k].to_le_bytes());
        }
        r(
            tag,
            i,
            flags,
            &[
                sub(b"NAME", &raw(base).to_le_bytes()),
                extra.to_vec(),
                sub(b"DATA", &data),
            ]
            .concat(),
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

    let actor_pos = if c.start_far_from_door {
        [0., 0., 0.]
    } else {
        [60., 0., 0.]
    };
    let mut cell_a_refs = placed(20, 1, actor_pos, b"ACHR", 0, &[]);
    let door_a_extra = [
        xtel(23, [450., 0., 0.]),
        if c.lock_door { xloc(50) } else { vec![] },
    ]
    .concat();
    cell_a_refs.extend(placed(22, 2, [90., 0., 0.], b"REFR", 0, &door_a_extra));

    let door_b_extra = if c.one_way_door {
        vec![]
    } else {
        xtel(22, [60., 0., 0.])
    };
    let mut cell_b_refs = placed(23, 2, [450., 0., 0.], b"REFR", 0, &door_b_extra);
    let marker_flags = if c.deleted_marker {
        fnv_esm::raw::record_flags::DELETED
    } else {
        0
    };
    cell_b_refs.extend(placed(
        21,
        if c.non_stat_marker { 4 } else { 3 },
        [520., 0., 0.],
        b"REFR",
        marker_flags,
        &[],
    ));
    if c.npc_listener {
        let listener_flags = fnv_world::placed::ref_flags::PERSISTENT
            | if c.disabled_listener {
                fnv_world::placed::ref_flags::INITIALLY_DISABLED
            } else {
                0
            };
        let mut data = [0u8; 24];
        data[..4].copy_from_slice(&540.0f32.to_le_bytes());
        cell_b_refs.extend(r(
            b"ACHR",
            25,
            listener_flags,
            &[
                label(25),
                sub(b"NAME", &raw(24).to_le_bytes()),
                sub(b"DATA", &data),
            ]
            .concat(),
        ));
    }

    let cell_a = [
        r(b"CELL", 10, 0, &[label(10), sub(b"DATA", &[1])].concat()),
        grup_children(
            raw(10),
            6,
            &grup_children(raw(10), 8, &cell_a_refs, tes4),
            tes4,
        ),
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
        grup_children(
            raw(11),
            6,
            &grup_children(raw(11), 8, &cell_b_refs, tes4),
            tes4,
        ),
    ]
    .concat();
    if c.exterior_dest {
        let mut wrld = r(b"WRLD", 30, 0, &label(30));
        wrld.extend(grup_children(
            raw(30),
            1,
            &grup_children(0, 4, &grup_children(0, 5, &cell_b, tes4), tes4),
            tes4,
        ));
        bytes.extend(grup_top(b"CELL", &cell_a, tes4));
        bytes.extend(grup_top(b"WRLD", &wrld, tes4));
    } else {
        bytes.extend(grup_top(b"CELL", &[cell_a, cell_b].concat(), tes4));
    }

    plugins.push(Plugin::parse(&bytes, "Ambush152.esp".into()).unwrap());
    let (mut data, forms, refs) = build_env_from_plugins(tes4, plugins);
    let _ = c.on_activate_disable_listener;
    let grid = PathGrid {
        form_id: raw(40),
        cell: id(10).0,
        points: vec![[0., 0., 0.], [60., 0., 0.]]
            .into_iter()
            .map(|pos| PathGridPoint {
                pos,
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            })
            .collect(),
        adjacency: vec![vec![1], vec![0]],
        inter_cell: vec![],
        ref_links: vec![],
    };
    let nav = Arc::new(AmbushNav {
        grid,
        source: id(10),
        peer_cell: id(11),
        door: id(22),
        allow_door: true,
        allow_landing: true,
        landing_calls: AtomicUsize::new(0),
    });
    data.headless_navigation = Some(nav.clone());
    (data, forms, refs, id, nav)
}

fn with_ambush(
    c: ACase,
    run: impl FnOnce(&mut Game<'_>, &dyn Fn(u32) -> FormId, Arc<AmbushNav>),
) {
    let (data, forms, refs, id, nav) = build_ambush_env(&c);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
    g.cfg.headless_packages = true;
    g.set_actor_place(FormId::PLAYER_REF, Some(id(11)), [500., 0., 0.], 0.0)
        .unwrap();
    if c.skip_unload_dest {
        g.set_loaded([id(10)].into_iter().collect());
    } else {
        g.set_loaded([id(10), id(11)].into_iter().collect());
    }
    run(&mut g, id.as_ref(), nav);
}

fn count_teleports(g: &Game<'_>) -> usize {
    g.events
        .iter()
        .filter(|e| {
            serde_json::to_value(e)
                .ok()
                .is_some_and(|v| v["kind"] == "activated" && v["outcome"]["result"] == "teleported")
        })
        .count()
}

#[test]
fn ambush_152_loaded_peer_and_unloaded_interior_cross_once() {
    // 1a. Loaded peer interior (baseline PLAYER_REF, rename PLAYER_REF, shifted PLAYER_REF, prefix 0x01xxxxxx NPC listener)
    for (rename, shift, prefix, npc_listener) in [
        (false, 0, false, false),
        (true, 0, false, false),
        (false, 0x3100, false, false),
        (false, 0x3100, true, true),
    ] {
        with_ambush(
            ACase {
                rename,
                shift,
                prefix,
                npc_listener,
                ..Default::default()
            },
            |g, id, nav| {
                let actor = id(20);
                advance(g, 1.1);
                assert_eq!(g.extra[&actor].current_package, Some(id(5)));
                g.tick();
                assert_eq!(
                    g.cell_of(actor),
                    Some(id(11)),
                    "loaded-peer Ambush failed to cross (rename={rename}, shift={shift:#x}, prefix={prefix}, npc={npc_listener})"
                );
                assert!(nav.landing_calls.load(Ordering::SeqCst) >= 1);
                assert_eq!(count_teleports(g), 1, "expected exactly one teleport");
            },
        );
    }

    // 1b. Loaded peer interior, NPC listener (cnt=180, matching MQ13 pattern)
    with_ambush(
        ACase {
            npc_listener: true,
            ..Default::default()
        },
        |g, id, _| {
            let actor = id(20);
            advance(g, 1.1);
            assert_eq!(g.extra[&actor].current_package, Some(id(5)));
            g.tick();
            assert_eq!(g.cell_of(actor), Some(id(11)));
        },
    );

    // 1c. Loaded 1-hop exterior peer cell (remote = None path)
    with_ambush(
        ACase {
            exterior_dest: true,
            ..Default::default()
        },
        |g, id, _| {
            let actor = id(20);
            advance(g, 1.1);
            assert_eq!(g.extra[&actor].current_package, Some(id(5)));
            g.tick();
            assert_eq!(g.cell_of(actor), Some(id(11)));
        },
    );

    // 1d. Unloaded interior peer cell -> departure_goal + RemoteTarget::Travel + continue_from_portal
    with_ambush(
        ACase {
            npc_listener: true,
            skip_unload_dest: true,
            ..Default::default()
        },
        |g, id, nav| {
            let actor = id(20);
            // Move player out of peer cell id(11) so departure_goal accepts unloaded interior.
            g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [10., 0., 0.], 0.0)
                .unwrap();
            advance(g, 1.1);
            assert_eq!(g.extra[&actor].current_package, Some(id(5)));
            g.tick();
            assert_eq!(g.cell_of(actor), Some(id(11)));
            assert!(
                g.extra[&actor].low_trip.is_some(),
                "expected continue_from_portal low_trip continuation after crossing to unloaded interior"
            );
            assert!(nav.landing_calls.load(Ordering::SeqCst) >= 1);
            assert_eq!(count_teleports(g), 1);
        },
    );
}

#[test]
fn ambush_152_refuses_invalid_meeting_shape_doors_and_unloaded_exterior() {
    let negatives = [
        ("non_stat_marker", ACase { non_stat_marker: true, ..Default::default() }),
        ("listener_is_self", ACase { listener_is_self: true, ..Default::default() }),
        ("npc_zero_dist", ACase { npc_listener: true, npc_zero_dist: true, ..Default::default() }),
        ("neg_radius", ACase { neg_radius: true, ..Default::default() }),
        ("neg_dist", ACase { neg_dist: true, ..Default::default() }),
        ("missing_pldt", ACase { missing_pldt: true, ..Default::default() }),
        ("missing_ptdt", ACase { missing_ptdt: true, ..Default::default() }),
        ("lock_door", ACase { lock_door: true, ..Default::default() }),
        ("one_way_door_unloaded", ACase { one_way_door: true, npc_listener: true, skip_unload_dest: true, ..Default::default() }),
        ("disabled_listener", ACase { npc_listener: true, disabled_listener: true, ..Default::default() }),
        ("scripted_door", ACase { scripted_door: true, ..Default::default() }),
        ("deleted_marker", ACase { deleted_marker: true, ..Default::default() }),
        ("fallout_isolation", ACase { fallout: true, ..Default::default() }),
    ];
    for (name, case) in negatives {
        with_ambush(case, |g, id, _| {
            let actor = id(20);
            advance(g, 1.1);
            g.frames(10);
            assert_eq!(
                g.cell_of(actor),
                Some(id(10)),
                "negative control `{name}` unexpectedly crossed the portal"
            );
        });
    }

    // Dead listener at runtime -> refuses crossing.
    with_ambush(
        ACase {
            npc_listener: true,
            ..Default::default()
        },
        |g, id, _| {
            let actor = id(20);
            g.extra.entry(id(25)).or_default().dead = true;
            advance(g, 1.1);
            g.frames(10);
            assert_eq!(g.cell_of(actor), Some(id(10)));
        },
    );

    // Wave-4 composition (#152 S1 + #154A): unloaded exterior Ambush is now admitted
    // through #154A's `remote_landing_clear` exterior `departure_goal` (unlocking SE09).
    with_ambush(
        ACase {
            exterior_dest: true,
            npc_listener: true,
            skip_unload_dest: true,
            ..Default::default()
        },
        |g, id, _| {
            let actor = id(20);
            g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [10., 0., 0.], 0.0)
                .unwrap();
            advance(g, 1.1);
            g.frames(10);
            assert_eq!(
                g.cell_of(actor),
                Some(id(11)),
                "unloaded exterior Ambush must cross cleanly once #154A is merged"
            );
        },
    );
}

#[test]
fn ambush_152_on_activate_listener_disable_veto_and_cold_save_load() {
    // 1. OnActivate callback disables the listener -> cancels crossing & continuation cleanly.
    for unloaded_dest in [false, true] {
        with_ambush(
            ACase {
                npc_listener: true,
                skip_unload_dest: unloaded_dest,
                on_activate_disable_listener: true,
                ..Default::default()
            },
            |g, id, _| {
                let actor = id(20);
                let listener = id(25);
                if unloaded_dest {
                    g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [10., 0., 0.], 0.0)
                        .unwrap();
                }
                advance(g, 1.1);
                assert_eq!(g.extra[&actor].current_package, Some(id(5)));
                let src = "Begin Function {}\nSetEventHandler \"OnActivate\" (Begin Function {ref target, ref act}\nAmber25.Disable\nEnd)\nEnd";
                let res = g.run_query(src, fnv_game::game::RunCtx::default());
                assert!(res.is_ok(), "failed to register OnActivate handler: {res:?}");
                g.frames(5);
                assert!(
                    !g.present(listener),
                    "expected OnActivate handler to disable listener (unloaded_dest={unloaded_dest}) actor_cell={:?} events={:?}",
                    g.cell_of(actor),
                    g.events.iter().map(|e| serde_json::to_value(e).unwrap()).collect::<Vec<_>>()
                );
                assert_eq!(
                    g.cell_of(actor),
                    Some(id(10)),
                    "actor crossed after OnActivate disabled listener (unloaded_dest={unloaded_dest})"
                );
                assert!(g.extra[&actor].low_trip.is_none());
            },
        );
    }

    // 2. Cold SaveLoad mid-approach -> resumes walking and crosses exactly once.
    {
        let c = ACase {
            start_far_from_door: true,
            ..Default::default()
        };
        let (data, forms, refs, id, _nav) = build_ambush_env(&c);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
        g.cfg.headless_packages = true;
        g.set_actor_place(FormId::PLAYER_REF, Some(id(11)), [500., 0., 0.], 0.0)
            .unwrap();
        g.set_loaded([id(10), id(11)].into_iter().collect());
        let actor = id(20);
        advance(&mut g, 1.1);
        assert_eq!(g.extra[&actor].current_package, Some(id(5)));
        g.frames(5);
        let mid_x = g.world.peek(actor).unwrap().pos[0];
        assert!(mid_x > 0.0 && mid_x < 60.0, "expected mid-approach progress, got x={mid_x}");

        let save = g.snapshot();
        let mut cold =
            Game::restore(&data, World::restore(&forms, &refs, &save.sim).unwrap(), config(), &save)
                .unwrap();
        cold.cfg.headless_packages = true;
        cold.set_loaded([id(10), id(11)].into_iter().collect());
        for _ in 0..40 {
            cold.tick();
            if cold.cell_of(actor) == Some(id(11)) {
                break;
            }
        }
        assert_eq!(cold.cell_of(actor), Some(id(11)));
        cold.frames(5);
        assert_eq!(count_teleports(&cold), 1, "expected exactly one teleport across cold SaveLoad");
    }

    // 3. Cold SaveLoad immediately after crossing into unloaded interior -> preserves low_trip, no double-teleport.
    {
        let c = ACase {
            npc_listener: true,
            skip_unload_dest: true,
            ..Default::default()
        };
        let (data, forms, refs, id, _nav) = build_ambush_env(&c);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
        g.cfg.headless_packages = true;
        g.set_actor_place(FormId::PLAYER_REF, Some(id(10)), [10., 0., 0.], 0.0)
            .unwrap();
        g.set_loaded([id(10)].into_iter().collect());
        let actor = id(20);
        advance(&mut g, 1.1);
        g.tick();
        assert_eq!(g.cell_of(actor), Some(id(11)));
        assert!(g.extra[&actor].low_trip.is_some());

        let save = g.snapshot();
        let mut cold =
            Game::restore(&data, World::restore(&forms, &refs, &save.sim).unwrap(), config(), &save)
                .unwrap();
        cold.cfg.headless_packages = true;
        cold.set_loaded([id(10)].into_iter().collect());
        assert_eq!(cold.cell_of(actor), Some(id(11)));
        assert!(cold.extra[&actor].low_trip.is_some());
        cold.frames(5);
        assert_eq!(count_teleports(&cold), 0, "expected zero extra teleports after cold SaveLoad");
    }
}
