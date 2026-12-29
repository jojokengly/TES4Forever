//! `#123A` — TES4 asymmetric `XTEL` load-door shared-source `Lock` / `Unlock`
//! (`[observed, P4v2+P4v3]` GOG 1.2.0416; `B.Activate` key-unlock tagged `[hypothesis]`).
//! Preserves dual-locked `P4v2` non-reciprocity, `script_locked_refs` symmetry, and
//! F3/FNV/TTW `#2538` isolation.

use super::*;
use fnv_game::game::{ActMode, RunCtx};
use fnv_sim::{SimConfig, World};

fn assert_locked(v: &serde_json::Value, level: u8) {
    assert_eq!(v["result"].as_str(), Some("locked"), "expected locked, got {v}");
    assert_eq!(v["level"].as_u64(), Some(u64::from(level)), "wrong level in {v}");
}

fn unlocked_key(v: &serde_json::Value) -> Option<String> {
    v["unlocked_with"].as_str().map(str::to_owned)
}

fn hex_fid(id: u32) -> Option<String> {
    Some(format!("0x{id:08X}"))
}

fn xloc_bytes(level: u8, key: u32, flags: u8) -> Vec<u8> {
    let mut b = vec![0u8; 12];
    b[0] = level;
    b[4..8].copy_from_slice(&key.to_le_bytes());
    b[8] = flags;
    b
}

fn xtel_bytes(partner: u32) -> Vec<u8> {
    let mut b = vec![0u8; 28];
    b[0..4].copy_from_slice(&partner.to_le_bytes());
    b
}

fn door_ref(id: u32, edid: &str, base: u32, xtel: Option<u32>, xloc: Option<(u8, u32, u8)>, tes4: bool) -> Vec<u8> {
    let mut subs = Vec::new();
    subs.extend(sub(b"EDID", format!("{edid}\0").as_bytes()));
    subs.extend(sub(b"NAME", &base.to_le_bytes()));
    if let Some(p) = xtel {
        subs.extend(sub(b"XTEL", &xtel_bytes(p)));
    }
    if let Some((lvl, key, flags)) = xloc {
        subs.extend(sub(b"XLOC", &xloc_bytes(lvl, key, flags)));
    }
    subs.extend(sub(b"DATA", &[0u8; 24]));
    rec(b"REFR", id, 0x0400, &subs, tes4)
}

fn cell_rec(id: u32, edid: &str, refs: &[Vec<u8>], tes4: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(rec(
        b"CELL",
        id,
        0,
        &[sub(b"EDID", format!("{edid}\0").as_bytes()), sub(b"DATA", &[1])].concat(),
        tes4,
    ));
    let body = refs.concat();
    out.extend(grup_children(id, 6, &grup_children(id, 8, &body, tes4), tes4));
    out
}

#[derive(Clone, Copy)]
struct SceneCfg {
    tes4: bool,
    base_id: u32,
    prefix: &'static str,
    override_key: bool,
    non_reciprocal: bool,
}

impl Default for SceneCfg {
    fn default() -> Self {
        Self {
            tes4: true,
            base_id: 0x8100,
            prefix: "Door",
            override_key: false,
            non_reciprocal: false,
        }
    }
}

struct Ids {
    cell_a: u32,
    cell_b: u32,
    door_base: u32,
    key_a: u32,
    key_b: u32,
    a: u32, // asymmetric keyed leaf (lvl 100, key_a)
    b: u32, // asymmetric lockless leaf (XTEL -> a)
    c: u32, // independent control (lvl 50, no key)
    d: u32, // dual-locked leaf 1 (lvl 50)
    e: u32, // dual-locked leaf 2 (lvl 50)
    local: u32, // non-XTEL hinge door
}

impl Ids {
    fn new(base: u32) -> Self {
        Self {
            cell_a: base,
            cell_b: base + 1,
            door_base: base + 2,
            key_a: base + 3,
            key_b: base + 4,
            a: base + 5,
            b: base + 6,
            c: base + 7,
            d: base + 8,
            e: base + 9,
            local: base + 10,
        }
    }
}

fn build_scene(cfg: SceneCfg) -> (Ids, GameData, FormStore, RefTable) {
    let tes4 = cfg.tes4;
    let ids = Ids::new(cfg.base_id);
    let mut raw = tes4_header_with_masters(tes4, 16, &[]);
    raw.extend(player_groups(tes4).concat());
    raw.extend(grup_top(
        b"KEYM",
        &[
            rec(
                b"KEYM",
                ids.key_a,
                0,
                &[
                    sub(b"EDID", format!("{}KeyA\0", cfg.prefix).as_bytes()),
                    sub(b"FULL", format!("{} Key A\0", cfg.prefix).as_bytes()),
                ]
                .concat(),
                tes4,
            ),
            rec(
                b"KEYM",
                ids.key_b,
                0,
                &[
                    sub(b"EDID", format!("{}KeyB\0", cfg.prefix).as_bytes()),
                    sub(b"FULL", format!("{} Key B\0", cfg.prefix).as_bytes()),
                ]
                .concat(),
                tes4,
            ),
        ]
        .concat(),
        tes4,
    ));
    raw.extend(grup_top(
        b"DOOR",
        &rec(
            b"DOOR",
            ids.door_base,
            0,
            &[
                sub(b"EDID", format!("{}Base\0", cfg.prefix).as_bytes()),
                sub(b"FULL", format!("{} Base\0", cfg.prefix).as_bytes()),
            ]
            .concat(),
            tes4,
        ),
        tes4,
    ));
    let a_xtel = if cfg.non_reciprocal { None } else { Some(ids.b) };
    raw.extend(grup_top(
        b"CELL",
        &[
            cell_rec(
                ids.cell_a,
                &format!("{}CellA", cfg.prefix),
                &[
                    door_ref(ids.a, &format!("{}A", cfg.prefix), ids.door_base, a_xtel, Some((100, ids.key_a, 0)), tes4),
                    door_ref(ids.c, &format!("{}C", cfg.prefix), ids.door_base, None, Some((50, 0, 0)), tes4),
                    door_ref(ids.d, &format!("{}D", cfg.prefix), ids.door_base, Some(ids.e), Some((50, ids.key_a, 0)), tes4),
                    door_ref(ids.local, &format!("{}Local", cfg.prefix), ids.door_base, None, None, tes4),
                ],
                tes4,
            ),
            cell_rec(
                ids.cell_b,
                &format!("{}CellB", cfg.prefix),
                &[
                    door_ref(ids.b, &format!("{}B", cfg.prefix), ids.door_base, Some(ids.a), None, tes4),
                    door_ref(ids.e, &format!("{}E", cfg.prefix), ids.door_base, Some(ids.d), Some((50, ids.key_b, 0)), tes4),
                ],
                tes4,
            ),
        ]
        .concat(),
        tes4,
    ));
    let mut plugins = vec![Plugin::parse(&raw, "Origin.esm".into()).unwrap()];
    if cfg.override_key {
        let mut patch = tes4_header_with_masters(tes4, 4, &["Origin.esm"]);
        patch.extend(grup_top(
            b"CELL",
            &cell_rec(
                ids.cell_a,
                &format!("{}CellA", cfg.prefix),
                &[door_ref(ids.a, &format!("{}A", cfg.prefix), ids.door_base, a_xtel, Some((80, ids.key_b, 0)), tes4)],
                tes4,
            ),
            tes4,
        ));
        plugins.push(Plugin::parse(&patch, "Patch.esp".into()).unwrap());
    }
    let (data, forms, refs) = build_from_plugins(tes4, plugins);
    (ids, data, forms, refs)
}

fn new_game<'a>(data: &'a GameData, forms: &'a FormStore, refs: &'a RefTable) -> Game<'a> {
    Game::new(
        data,
        World::new(forms, refs, SimConfig::default()),
        GameConfig {
            strict: true,
            ..Default::default()
        },
    )
}

fn cmd_line(g: &mut Game<'_>, target: u32, line: &str) {
    let res = g
        .run_console_line(line, RunCtx { self_ref: Some(FormId(target)), ..Default::default() })
        .unwrap();
    assert!(res.warnings.is_empty(), "warnings for `{line}`: {:?}", res.warnings);
}

fn lock_pair(g: &Game<'_>, id: u32) -> (u8, u8) {
    let st = g.world.lock_status(FormId(id)).unwrap();
    let lvl = g.world.lock_of(FormId(id)).map_or(0, |l| l.level);
    (st, lvl)
}

#[test]
fn asymmetric_xtel_lock_and_unlock_share_source_and_preserve_key() {
    let (ids, data, forms, refs) = build_scene(SceneCfg::default());
    let mut g = new_game(&data, &forms, &refs);

    // p2 Pre: A=1/100, B=1/100, C=1/50 [observed, P4v3]
    assert_eq!(lock_pair(&g, ids.a), (1, 100));
    assert_eq!(lock_pair(&g, ids.b), (1, 100));
    assert_eq!(lock_pair(&g, ids.c), (1, 50));

    // p4 B.Lock 10 -> mutates A's shared lock (lvl 10, key_a preserved!), C untouched [observed, P4v3]
    cmd_line(&mut g, ids.b, "Lock 10");
    assert_eq!(lock_pair(&g, ids.a), (1, 10));
    assert_eq!(lock_pair(&g, ids.b), (1, 10));
    assert_eq!(lock_pair(&g, ids.c), (1, 50));
    assert_eq!(g.world.lock_of(FormId(ids.a)).unwrap().key, Some(FormId(ids.key_a)));
    assert_eq!(g.world.lock_of(FormId(ids.b)).unwrap().key, Some(FormId(ids.key_a)));
    // Guardrail 2: script_locked_refs tracks BOTH B and shared source A.
    assert!(g.oblivion_scripts.script_locked_refs.contains(&FormId(ids.a)));
    assert!(g.oblivion_scripts.script_locked_refs.contains(&FormId(ids.b)));

    // [hypothesis] B.Activate without key refuses; with key_a unlocks both A and B and clears script_locked_refs.
    let no_key = g.activate(FormId::PLAYER_REF, FormId(ids.b), ActMode::Hand).unwrap();
    assert_locked(&no_key, 10);
    g.world.add_item(FormId::PLAYER_REF, FormId(ids.key_a), 1).unwrap();
    let with_key = g.activate(FormId::PLAYER_REF, FormId(ids.b), ActMode::Hand).unwrap();
    assert_eq!(unlocked_key(&with_key), hex_fid(ids.key_a));
    assert_eq!(lock_pair(&g, ids.a), (0, 10));
    assert_eq!(lock_pair(&g, ids.b), (0, 10));
    assert!(!g.oblivion_scripts.script_locked_refs.contains(&FormId(ids.a)));
    assert!(!g.oblivion_scripts.script_locked_refs.contains(&FormId(ids.b)));

    // p6 B.Lock 10 -> B.Unlock -> A=0/10, B=0/10, C=1/50 [observed, P4v3]
    cmd_line(&mut g, ids.b, "Lock 10");
    cmd_line(&mut g, ids.b, "Unlock");
    assert_eq!(lock_pair(&g, ids.a), (0, 10));
    assert_eq!(lock_pair(&g, ids.b), (0, 10));
    assert_eq!(lock_pair(&g, ids.c), (1, 50));

    // p8 A.Lock 30 -> p10 A.Unlock [observed, P4v3]
    cmd_line(&mut g, ids.a, "Lock 30");
    assert_eq!(lock_pair(&g, ids.a), (1, 30));
    assert_eq!(lock_pair(&g, ids.b), (1, 30));
    assert_eq!(lock_pair(&g, ids.c), (1, 50));
    cmd_line(&mut g, ids.a, "Unlock");
    assert_eq!(lock_pair(&g, ids.a), (0, 30));
    assert_eq!(lock_pair(&g, ids.b), (0, 30));
    assert_eq!(lock_pair(&g, ids.c), (1, 50));

    // Dual-locked P4v2 pair (D/E both own lvl 50) stays strictly non-reciprocal [observed, P4v2].
    cmd_line(&mut g, ids.d, "Lock 10");
    assert_eq!(lock_pair(&g, ids.d), (1, 10));
    assert_eq!(lock_pair(&g, ids.e), (1, 50));
    cmd_line(&mut g, ids.d, "Unlock");
    assert_eq!(lock_pair(&g, ids.d), (0, 10));
    assert_eq!(lock_pair(&g, ids.e), (1, 50));
}

#[test]
fn door_lock_key_controls_2_to_7() {
    // Controls 2 & 3: Renamed labels + remapped FormIDs.
    let (ids, data, forms, refs) = build_scene(SceneCfg {
        base_id: 0x9200,
        prefix: "RenamedAlt",
        ..Default::default()
    });
    let mut g = new_game(&data, &forms, &refs);
    cmd_line(&mut g, ids.b, "Lock 15");
    assert_eq!(lock_pair(&g, ids.a), (1, 15));
    assert_eq!(lock_pair(&g, ids.b), (1, 15));
    assert_eq!(g.world.lock_of(FormId(ids.b)).unwrap().key, Some(FormId(ids.key_a)));

    // Control 4: Winning override replaces XLOC level/key -> winning key_b opens B after B.Lock 12.
    let (ids4, data4, forms4, refs4) = build_scene(SceneCfg {
        override_key: true,
        ..Default::default()
    });
    let mut g4 = new_game(&data4, &forms4, &refs4);
    cmd_line(&mut g4, ids4.b, "Lock 12");
    g4.world.add_item(FormId::PLAYER_REF, FormId(ids4.key_a), 1).unwrap();
    assert_locked(&g4.activate(FormId::PLAYER_REF, FormId(ids4.b), ActMode::Hand).unwrap(), 12);
    g4.world.add_item(FormId::PLAYER_REF, FormId(ids4.key_b), 1).unwrap();
    assert_eq!(
        unlocked_key(&g4.activate(FormId::PLAYER_REF, FormId(ids4.b), ActMode::Hand).unwrap()),
        hex_fid(ids4.key_b)
    );

    // Control 5: Non-reciprocal, wrong key, player_ignores_keys, deleted partner.
    let (ids5, data5, forms5, refs5) = build_scene(SceneCfg {
        non_reciprocal: true,
        ..Default::default()
    });
    let mut g5 = new_game(&data5, &forms5, &refs5);
    cmd_line(&mut g5, ids5.b, "Lock 20");
    assert_eq!(lock_pair(&g5, ids5.a), (1, 20)); // one-way XTEL from B->A still follows lock_source
    g5.world.set_player_ignores_keys(true);
    g5.world.add_item(FormId::PLAYER_REF, FormId(ids5.key_a), 1).unwrap();
    assert_locked(&g5.activate(FormId::PLAYER_REF, FormId(ids5.b), ActMode::Hand).unwrap(), 20);

    // Control 6a: Local non-XTEL door shuts on Lock; Control 6b: FNV sibling stays untouched (World::lock unchanged).
    let (ids_l, data_l, forms_l, refs_l) = build_scene(SceneCfg::default());
    let mut gl = new_game(&data_l, &forms_l, &refs_l);
    gl.set_ref_open(FormId(ids_l.local), true).unwrap();
    cmd_line(&mut gl, ids_l.local, "Lock 25");
    assert!(!gl.world.peek(FormId(ids_l.local)).unwrap().open);

    let (ids_fnv, data_fnv, forms_fnv, refs_fnv) = build_scene(SceneCfg {
        tes4: false,
        ..Default::default()
    });
    let mut gf = new_game(&data_fnv, &forms_fnv, &refs_fnv);
    cmd_line(&mut gf, ids_fnv.b, "Lock 10");
    assert_eq!(lock_pair(&gf, ids_fnv.b), (1, 10));
    assert_eq!(lock_pair(&gf, ids_fnv.a), (1, 100)); // FNV unchanged!
    assert_eq!(gf.world.lock_of(FormId(ids_fnv.b)).unwrap().key, None);

    // Control 7: Cold SaveLoad after B.Lock 10, after key-unlock, and after relock.
    let (ids7, data7, forms7, refs7) = build_scene(SceneCfg::default());
    let mut g7 = new_game(&data7, &forms7, &refs7);
    cmd_line(&mut g7, ids7.b, "Lock 10");
    let snap1 = g7.snapshot();
    drop(g7);
    let mut g7b = Game::restore(
        &data7,
        World::restore(&forms7, &refs7, &snap1.sim).unwrap(),
        GameConfig { strict: true, ..Default::default() },
        &snap1,
    )
    .unwrap();
    assert_eq!(lock_pair(&g7b, ids7.a), (1, 10));
    assert_eq!(lock_pair(&g7b, ids7.b), (1, 10));
    assert_eq!(g7b.world.lock_of(FormId(ids7.b)).unwrap().key, Some(FormId(ids7.key_a)));
    assert!(g7b.oblivion_scripts.script_locked_refs.contains(&FormId(ids7.a)));
    assert!(g7b.oblivion_scripts.script_locked_refs.contains(&FormId(ids7.b)));
    g7b.world.add_item(FormId::PLAYER_REF, FormId(ids7.key_a), 1).unwrap();
    assert_eq!(
        unlocked_key(&g7b.activate(FormId::PLAYER_REF, FormId(ids7.b), ActMode::Hand).unwrap()),
        hex_fid(ids7.key_a)
    );
    let snap2 = g7b.snapshot();
    drop(g7b);
    let mut g7c = Game::restore(
        &data7,
        World::restore(&forms7, &refs7, &snap2.sim).unwrap(),
        GameConfig { strict: true, ..Default::default() },
        &snap2,
    )
    .unwrap();
    assert_eq!(lock_pair(&g7c, ids7.a), (0, 10));
    assert_eq!(lock_pair(&g7c, ids7.b), (0, 10));
    assert!(!g7c.oblivion_scripts.script_locked_refs.contains(&FormId(ids7.a)));
    cmd_line(&mut g7c, ids7.b, "Lock 40");
    let snap3 = g7c.snapshot();
    drop(g7c);
    let g7d = Game::restore(
        &data7,
        World::restore(&forms7, &refs7, &snap3.sim).unwrap(),
        GameConfig { strict: true, ..Default::default() },
        &snap3,
    )
    .unwrap();
    assert_eq!(lock_pair(&g7d, ids7.a), (1, 40));
    assert_eq!(lock_pair(&g7d, ids7.b), (1, 40));
    assert_eq!(g7d.world.lock_of(FormId(ids7.a)).unwrap().key, Some(FormId(ids7.key_a)));
}
