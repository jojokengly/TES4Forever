use super::*;
use crate::game::GameConfig;
use crate::trace::EventKind;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use fnv_world::pathgrid::PathGridPoint;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

struct UseNav {
    grid: PathGrid,
    cell: FormId,
    blocked_targets: BTreeSet<FormId>,
    allow_walk: bool,
    speed: f32,
}

impl Navigation for UseNav {
    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        (cell == self.cell).then_some(&self.grid)
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        self.speed
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, _: Pos, _: Pos) -> bool {
        self.allow_walk
    }
    fn contact(&self, _: &Game<'_>, _: FormId, target: FormId) -> bool {
        self.allow_walk && !self.blocked_targets.contains(&target)
    }
}

fn minimal_grid(cell: u32, pts: Vec<Pos>, edges: Vec<(usize, usize)>) -> PathGrid {
    let mut adjacency = vec![Vec::new(); pts.len()];
    for (u, v) in edges {
        adjacency[u].push(v as u16);
    }
    PathGrid {
        form_id: cell + 100,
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

fn sub(k: &[u8; 4], v: &[u8]) -> Vec<u8> {
    [k.as_slice(), &(v.len() as u16).to_le_bytes(), v].concat()
}

fn rec(k: &[u8; 4], id: u32, flags: u32, v: &[u8], tes4: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(k);
    out.extend_from_slice(&(v.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    if !tes4 {
        out.extend_from_slice(&[0; 4]);
    }
    out.extend_from_slice(v);
    out
}

fn grp(k: &[u8; 4], kind: u32, v: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::new();
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((v.len() + hdr) as u32).to_le_bytes());
    out.extend_from_slice(k);
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    if !tes4 {
        out.extend_from_slice(&[0; 4]);
    }
    out.extend_from_slice(v);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    [s.as_bytes(), &[0]].concat()
}

fn pos_bytes(x: f32, y: f32, z: f32) -> Vec<u8> {
    [x, y, z, 0.0, 0.0, 0.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

fn pkdt(flags: u32, ty: u8) -> Vec<u8> {
    [&flags.to_le_bytes()[..], &[ty, 0, 0, 0]].concat()
}

fn pldt(kind: i32, form: u32, radius: i32) -> Vec<u8> {
    [
        &kind.to_le_bytes()[..],
        &form.to_le_bytes()[..],
        &radius.to_le_bytes()[..],
    ]
    .concat()
}

fn ptdt(kind: i32, form: u32, count: i32) -> Vec<u8> {
    pldt(kind, form, count)
}

fn psdt_any() -> [u8; 8] {
    [0xFF, 0xFF, 0x00, 0xFF, 0, 0, 0, 0]
}

fn header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let ver: f32 = if tes4 { 0.8 } else { 1.32 };
    let mut body = sub(
        b"HEDR",
        &[
            &ver.to_le_bytes()[..],
            &1u32.to_le_bytes()[..],
            &0x800u32.to_le_bytes()[..],
        ]
        .concat(),
    );
    for m in masters {
        body.extend(sub(b"MAST", &cstr(m)));
        body.extend(sub(b"DATA", &[0; 8]));
    }
    rec(b"TES4", if masters.is_empty() { 1 } else { 0 }, 0, &body, tes4)
}

fn build_env(
    tes4: bool,
    plugins: Vec<Plugin>,
) -> (crate::data::GameData, FormStore, RefTable) {
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 {
            fnv_esm::HeaderFormat::Tes4
        } else {
            fnv_esm::HeaderFormat::Fallout
        },
    );
    let schema = Schema::load_dir(&schema_dir).unwrap();
    let lo = LoadOrder::new(&plugins).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = fnv_script::FunctionTable::builtin().unwrap();
    let j: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = crate::data::GameData::build(&lo, &schema, table, &j, &refs);
    (data, forms, refs)
}

#[derive(Clone, Copy)]
struct Ids {
    cell: u32,
    actor_base: u32,
    actor: u32,
    other_actor: u32,
    marker_base: u32,
    marker: u32,
    acti_base: u32,
    acti: u32,
    acti2: u32,
    cont_base: u32,
    cont: u32,
    locked_cont: u32,
    key: u32,
    misc_base: u32,
    spel_base: u32,
    book_base: u32,
    appa_base: u32,
    alch_base: u32,
    pack_ptdt0: u32,
    pack_cont: u32,
    pack_locked: u32,
    pack_travel: u32,
    pack_actor_target: u32,
    pack_misc: u32,
    pack_spel: u32,
    pack_book: u32,
    pack_appa: u32,
    pack_alch: u32,
    pack_stat: u32,
    pack_acti_base: u32,
    pack_ptdt2: u32,
    pack_none: u32,
    pack_bad_pldt: u32,
}

impl Ids {
    fn at(b: u32) -> Self {
        Self {
            cell: b + 0x01,
            actor_base: b + 0x02,
            actor: b + 0x03,
            other_actor: b + 0x04,
            marker_base: b + 0x05,
            marker: b + 0x06,
            acti_base: b + 0x07,
            acti: b + 0x08,
            acti2: b + 0x09,
            cont_base: b + 0x0A,
            cont: b + 0x0B,
            locked_cont: b + 0x0C,
            key: b + 0x0D,
            misc_base: b + 0x0E,
            spel_base: b + 0x0F,
            book_base: b + 0x10,
            appa_base: b + 0x11,
            alch_base: b + 0x12,
            pack_ptdt0: b + 0x20,
            pack_cont: b + 0x21,
            pack_locked: b + 0x22,
            pack_travel: b + 0x23,
            pack_actor_target: b + 0x24,
            pack_misc: b + 0x25,
            pack_spel: b + 0x26,
            pack_book: b + 0x27,
            pack_appa: b + 0x28,
            pack_alch: b + 0x29,
            pack_stat: b + 0x2A,
            pack_acti_base: b + 0x2B,
            pack_ptdt2: b + 0x2C,
            pack_none: b + 0x2D,
            pack_bad_pldt: b + 0x2E,
        }
    }
}

fn pack_rec(id: u32, edid: &str, ty: u8, loc: Option<(i32, u32, i32)>, tgt: Option<(i32, u32, i32)>, tes4: bool) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend(sub(b"PKDT", &pkdt(0, ty)));
    if let Some((k, f, r)) = loc {
        body.extend(sub(b"PLDT", &pldt(k, f, r)));
    }
    body.extend(sub(b"PSDT", &psdt_any()));
    if let Some((k, f, c)) = tgt {
        body.extend(sub(b"PTDT", &ptdt(k, f, c)));
    }
    rec(b"PACK", id, 0, &body, tes4)
}

fn build_plugin_bytes(ids: Ids, tes4: bool, translated: bool) -> Vec<u8> {
    let lbl = |en: &'static str, fr: &'static str| if translated { fr } else { en };
    let mut out = header(tes4, &[]);
    let globs = [
        ("GameYear", 433.0f32),
        ("GameMonth", 8.0),
        ("GameDay", 1.0),
        ("GameHour", 12.0),
        ("GameDaysPassed", 1.0),
    ]
    .into_iter()
    .enumerate()
    .flat_map(|(i, (name, v))| {
        rec(
            b"GLOB",
            0x900 + i as u32,
            0,
            &[sub(b"EDID", &cstr(name)), sub(b"FNAM", b"f"), sub(b"FLTV", &v.to_le_bytes())].concat(),
            tes4,
        )
    })
    .collect::<Vec<_>>();
    out.extend(grp(b"GLOB", 0, &globs, tes4));
    out.extend(grp(b"KEYM", 0, &rec(b"KEYM", ids.key, 0, &sub(b"EDID", &cstr(lbl("TestKey", "CleTest"))), tes4), tes4));
    out.extend(grp(b"MISC", 0, &rec(b"MISC", ids.misc_base, 0, &sub(b"EDID", &cstr(lbl("TestMisc", "DiversTest"))), tes4), tes4));
    out.extend(grp(b"SPEL", 0, &rec(b"SPEL", ids.spel_base, 0, &sub(b"EDID", &cstr(lbl("TestSpel", "SortTest"))), tes4), tes4));
    out.extend(grp(b"BOOK", 0, &rec(b"BOOK", ids.book_base, 0, &sub(b"EDID", &cstr(lbl("TestBook", "LivreTest"))), tes4), tes4));
    out.extend(grp(b"APPA", 0, &rec(b"APPA", ids.appa_base, 0, &sub(b"EDID", &cstr(lbl("TestAppa", "AppaTest"))), tes4), tes4));
    out.extend(grp(b"ALCH", 0, &rec(b"ALCH", ids.alch_base, 0, &sub(b"EDID", &cstr(lbl("TestAlch", "AlchTest"))), tes4), tes4));
    out.extend(grp(b"STAT", 0, &rec(b"STAT", ids.marker_base, 0, &sub(b"EDID", &cstr(lbl("StandMarker", "Balise"))), tes4), tes4));
    out.extend(grp(b"ACTI", 0, &rec(b"ACTI", ids.acti_base, 0, &[sub(b"EDID", &cstr(lbl("TestLever", "Levier"))), sub(b"FULL", &cstr(lbl("Lever", "Levier")))].concat(), tes4), tes4));
    out.extend(grp(b"CONT", 0, &rec(b"CONT", ids.cont_base, 0, &[sub(b"EDID", &cstr(lbl("TestChest", "Coffre"))), sub(b"DATA", &[&[0u8][..], &10f32.to_le_bytes()[..]].concat())].concat(), tes4), tes4));
    let mut npc_body = sub(b"EDID", &cstr(lbl("WorkerNpc", "Ouvrier")));
    npc_body.extend(sub(b"ACBS", &vec![0u8; if tes4 { 16 } else { 24 }]));
    npc_body.extend(sub(b"DATA", &vec![5u8; if tes4 { 33 } else { 11 }]));
    out.extend(grp(b"NPC_", 0, &rec(b"NPC_", ids.actor_base, 0, &npc_body, tes4), tes4));

    let packs = [
        pack_rec(ids.pack_ptdt0, lbl("UseLever", "UtilLevier"), 8, Some((0, ids.marker, 16)), Some((0, ids.acti, 0)), tes4),
        pack_rec(ids.pack_cont, lbl("UseCont", "UtilCoffre"), 8, Some((0, ids.marker, 32)), Some((1, ids.cont_base, 0)), tes4),
        pack_rec(ids.pack_locked, lbl("UseLocked", "UtilVerrou"), 8, Some((0, ids.marker, 16)), Some((0, ids.locked_cont, 0)), tes4),
        pack_rec(ids.pack_travel, lbl("JustTravel", "Voyage"), 0, Some((0, ids.marker, 16)), None, tes4),
        pack_rec(ids.pack_actor_target, lbl("UseActor", "UtilActeur"), 8, Some((0, ids.marker, 16)), Some((0, ids.other_actor, 0)), tes4),
        pack_rec(ids.pack_misc, lbl("UseMisc", "UtilDivers"), 8, Some((0, ids.marker, 16)), Some((1, ids.misc_base, 0)), tes4),
        pack_rec(ids.pack_spel, lbl("UseSpel", "UtilSort"), 8, Some((0, ids.marker, 16)), Some((1, ids.spel_base, 5)), tes4),
        pack_rec(ids.pack_book, lbl("UseBook", "UtilLivre"), 8, Some((0, ids.marker, 16)), Some((1, ids.book_base, 0)), tes4),
        pack_rec(ids.pack_appa, lbl("UseAppa", "UtilAppa"), 8, Some((0, ids.marker, 16)), Some((1, ids.appa_base, 0)), tes4),
        pack_rec(ids.pack_alch, lbl("UseAlch", "UtilAlch"), 8, Some((0, ids.marker, 16)), Some((1, ids.alch_base, 0)), tes4),
        pack_rec(ids.pack_stat, lbl("UseStat", "UtilStat"), 8, Some((0, ids.marker, 16)), Some((1, ids.marker_base, 0)), tes4),
        pack_rec(ids.pack_acti_base, lbl("UseActiBase", "UtilActiBase"), 8, Some((0, ids.marker, 16)), Some((1, ids.acti_base, 0)), tes4),
        pack_rec(ids.pack_ptdt2, lbl("UseObjType", "UtilType"), 8, Some((0, ids.marker, 16)), Some((2, 0x19, 1)), tes4),
        pack_rec(ids.pack_none, lbl("UseNone", "UtilRien"), 8, Some((0, ids.marker, 16)), None, tes4),
        pack_rec(ids.pack_bad_pldt, lbl("UseBadLoc", "UtilMauvLoc"), 8, Some((3, 0, 0)), Some((0, ids.acti, 0)), tes4),
    ]
    .concat();
    out.extend(grp(b"PACK", 0, &packs, tes4));

    let xloc = [&[50u8, 0, 0, 0][..], &ids.key.to_le_bytes()[..], &[0u8; 4]].concat();
    let refs = [
        rec(b"ACHR", ids.actor, 0, &[sub(b"NAME", &ids.actor_base.to_le_bytes()), sub(b"DATA", &pos_bytes(0.0, 0.0, 0.0))].concat(), tes4),
        rec(b"ACHR", ids.other_actor, 0, &[sub(b"NAME", &ids.actor_base.to_le_bytes()), sub(b"DATA", &pos_bytes(100.0, 40.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.marker, 0, &[sub(b"NAME", &ids.marker_base.to_le_bytes()), sub(b"DATA", &pos_bytes(100.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.acti, 0, &[sub(b"NAME", &ids.acti_base.to_le_bytes()), sub(b"DATA", &pos_bytes(110.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.acti2, 0, &[sub(b"NAME", &ids.acti_base.to_le_bytes()), sub(b"DATA", &pos_bytes(115.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.cont, 0, &[sub(b"NAME", &ids.cont_base.to_le_bytes()), sub(b"DATA", &pos_bytes(120.0, 0.0, 0.0))].concat(), tes4),
        rec(b"REFR", ids.locked_cont, 0, &[sub(b"NAME", &ids.cont_base.to_le_bytes()), sub(b"XLOC", &xloc), sub(b"DATA", &pos_bytes(125.0, 0.0, 0.0))].concat(), tes4),
    ]
    .concat();
    let cell = rec(b"CELL", ids.cell, 0, &[sub(b"EDID", &cstr(lbl("SynthRoom", "Salle"))), sub(b"DATA", &[1u8])].concat(), tes4);
    let children = grp(&ids.cell.to_le_bytes(), 6, &grp(&ids.cell.to_le_bytes(), 9, &refs, tes4), tes4);
    out.extend(grp(b"CELL", 0, &grp(&0i32.to_le_bytes(), 2, &grp(&0i32.to_le_bytes(), 3, &[cell, children].concat(), tes4), tes4), tes4));
    out
}

fn setup_game<'a>(
    data: &'a crate::data::GameData,
    forms: &'a FormStore,
    refs: &'a RefTable,
    ids: Ids,
    pack: u32,
) -> Game<'a> {
    let mut g = Game::new(
        data,
        World::new(forms, refs, SimConfig::default()),
        GameConfig {
            package_interval: Some(0.1),
            frame_seconds: 0.1,
            ..GameConfig::default()
        },
    );
    g.new_game();
    g.set_loaded([FormId(ids.cell)].into_iter().collect());
    g.extra.entry(FormId(ids.actor)).or_default().current_package = Some(FormId(pack));
    g.extra.entry(FormId(ids.actor)).or_default().script_package = Some(FormId(pack));
    g
}

fn nav_for(ids: Ids, blocked: &[u32]) -> Arc<dyn Navigation> {
    Arc::new(UseNav {
        grid: minimal_grid(
            ids.cell,
            vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
            vec![(0, 1), (1, 0)],
        ),
        cell: FormId(ids.cell),
        blocked_targets: blocked.iter().copied().map(FormId).collect(),
        allow_walk: true,
        speed: 100.0,
    })
}

fn activated_targets(g: &Game<'_>, actor: u32) -> Vec<FormId> {
    g.events
        .iter()
        .filter_map(|e| match e.kind {
            EventKind::Activated { reference, by, .. } if by == FormId(actor) => Some(reference),
            _ => None,
        })
        .collect()
}

#[test]
fn ptdt0_acti_walks_activates_once_never_activates_marker() {
    let ids = Ids::at(0x800);
    let p = Plugin::parse(&build_plugin_bytes(ids, true, false), "Test.esm".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p]);
    data.headless_navigation = Some(nav_for(ids, &[]));
    let mut g = setup_game(&data, &forms, &refs, ids, ids.pack_ptdt0);
    for _ in 0..30 {
        g.frame += 1;
        g.tick_headless_packages(0.1);
    }
    assert_eq!(activated_targets(&g, ids.actor), vec![FormId(ids.acti)], "must activate PTDT ACTI once and never PLDT marker");
    assert!(g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));
    // Re-ticking must never double-activate.
    for _ in 0..10 {
        g.frame += 1;
        g.tick_headless_packages(0.1);
    }
    assert_eq!(activated_targets(&g, ids.actor).len(), 1);
}

#[test]
fn ptdt1_cont_spatial_lookup_activates_container_once() {
    let ids = Ids::at(0x800);
    let p = Plugin::parse(&build_plugin_bytes(ids, true, false), "Test.esm".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p]);
    data.headless_navigation = Some(nav_for(ids, &[]));
    let mut g = setup_game(&data, &forms, &refs, ids, ids.pack_cont);
    for _ in 0..30 {
        g.frame += 1;
        g.tick_headless_packages(0.1);
    }
    assert_eq!(activated_targets(&g, ids.actor), vec![FormId(ids.cont)]);
    assert!(g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));
}

#[test]
fn unsupported_families_and_non_tes4_strictly_rejected() {
    let ids = Ids::at(0x800);
    let p = Plugin::parse(&build_plugin_bytes(ids, true, false), "Test.esm".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p]);
    data.headless_navigation = Some(nav_for(ids, &[]));
    for pack in [
        ids.pack_actor_target,
        ids.pack_spel,
        ids.pack_alch,
        ids.pack_stat,
        ids.pack_acti_base,
        ids.pack_ptdt2,
        ids.pack_none,
        ids.pack_bad_pldt,
    ] {
        let mut g = setup_game(&data, &forms, &refs, ids, pack);
        for _ in 0..20 {
            g.frame += 1;
            g.tick_headless_packages(0.1);
        }
        assert!(activated_targets(&g, ids.actor).is_empty(), "unsupported pack {pack:#x} must not activate");
        assert!(!g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met), "unsupported pack {pack:#x} must not finish");
    }

    // Non-TES4 (Fallout) strictly excluded.
    let fp = Plugin::parse(&build_plugin_bytes(ids, false, false), "Fnv.esm".into()).unwrap();
    let (mut fdata, fforms, frefs) = build_env(false, vec![fp]);
    fdata.headless_navigation = Some(nav_for(ids, &[]));
    let mut fg = setup_game(&fdata, &fforms, &frefs, ids, ids.pack_ptdt0);
    for _ in 0..20 {
        fg.frame += 1;
        fg.tick_headless_packages(0.1);
    }
    assert!(activated_targets(&fg, ids.actor).is_empty());
    assert!(!fg.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));
}

#[test]
fn contact_mismatch_lock_without_key_and_keyed_unlock() {
    let ids = Ids::at(0x800);
    let p = Plugin::parse(&build_plugin_bytes(ids, true, false), "Test.esm".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p]);

    // Blocked target contact (marker reachable, ACTI unreachable): never activates or completes.
    data.headless_navigation = Some(nav_for(ids, &[ids.acti]));
    let mut g = setup_game(&data, &forms, &refs, ids, ids.pack_ptdt0);
    for _ in 0..30 {
        g.frame += 1;
        g.tick_headless_packages(0.1);
    }
    assert!(activated_targets(&g, ids.actor).is_empty());
    assert!(!g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // Locked CONT without key: fails closed.
    data.headless_navigation = Some(nav_for(ids, &[]));
    let mut g = setup_game(&data, &forms, &refs, ids, ids.pack_locked);
    for _ in 0..30 {
        g.frame += 1;
        g.tick_headless_packages(0.1);
    }
    assert!(activated_targets(&g, ids.actor).is_empty());
    assert!(!g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // Locked CONT WITH key: unlocks and succeeds once.
    let mut g = setup_game(&data, &forms, &refs, ids, ids.pack_locked);
    g.world.add_item(FormId(ids.actor), FormId(ids.key), 1).unwrap();
    for _ in 0..30 {
        g.frame += 1;
        g.tick_headless_packages(0.1);
    }
    assert_eq!(activated_targets(&g, ids.actor), vec![FormId(ids.locked_cont)]);
    assert!(g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));
}

#[test]
fn set_pack_duration_expiry_skips_admitted_use_item_at_only() {
    let ids = Ids::at(0x800);
    let p = Plugin::parse(&build_plugin_bytes(ids, true, false), "Test.esm".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p]);
    data.headless_navigation = Some(nav_for(ids, &[ids.acti]));

    // Admitted Stage-1 UseItemAt with expired deadline before use: clears timer, does NOT complete.
    let mut g = setup_game(&data, &forms, &refs, ids, ids.pack_ptdt0);
    g.extra.entry(FormId(ids.actor)).or_default().package_ends = Some((FormId(ids.pack_ptdt0), 0.5));
    g.end_timed_packages();
    assert!(g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_ends.is_none()));
    assert!(!g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // Control: Travel package with expired deadline still completes as before.
    let mut g2 = setup_game(&data, &forms, &refs, ids, ids.pack_travel);
    g2.extra.entry(FormId(ids.actor)).or_default().package_ends = Some((FormId(ids.pack_travel), 0.5));
    g2.end_timed_packages();
    assert!(g2.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // Control: Held non-Stage-1 UseItemAt (PTDT 1 -> ALCH) keeps existing timed behavior untouched.
    let mut g3 = setup_game(&data, &forms, &refs, ids, ids.pack_alch);
    g3.extra.entry(FormId(ids.actor)).or_default().package_ends = Some((FormId(ids.pack_alch), 0.5));
    g3.end_timed_packages();
    assert!(g3.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));
}

#[test]
fn translate_remap_override_and_cold_save_reload() {
    let ids = Ids::at(0x1400);
    let base = build_plugin_bytes(ids, true, true);
    let mut over = header(true, &["Test.esm"]);
    over.extend(grp(
        b"PACK",
        0,
        &pack_rec(
            ids.pack_ptdt0,
            "UtilLevierOver",
            8,
            Some((0, ids.marker, 16)),
            Some((0, ids.acti2, 0)),
            true,
        ),
        true,
    ));
    let p0 = Plugin::parse(&base, "Test.esm".into()).unwrap();
    let p1 = Plugin::parse(&over, "Over.esp".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p0, p1]);
    data.headless_navigation = Some(nav_for(ids, &[]));
    let mut g = setup_game(&data, &forms, &refs, ids, ids.pack_ptdt0);

    // Step partway toward PLDT, cold-save and restore from JSON.
    for _ in 0..3 {
        g.frame += 1;
        g.tick_headless_packages(0.1);
    }
    assert!(!g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));
    let snap: crate::game::GameSnapshot =
        serde_json::from_str(&serde_json::to_string(&g.checked_snapshot().unwrap()).unwrap()).unwrap();
    let w2 = World::restore(&forms, &refs, &snap.sim).unwrap();
    let mut g2 = Game::restore(
        &data,
        w2,
        GameConfig {
            package_interval: Some(0.1),
            frame_seconds: 0.1,
            ..GameConfig::default()
        },
        &snap,
    )
    .unwrap();
    g2.set_loaded([FormId(ids.cell)].into_iter().collect());
    for _ in 0..30 {
        g2.frame += 1;
        g2.tick_headless_packages(0.1);
    }
    assert_eq!(activated_targets(&g2, ids.actor), vec![FormId(ids.acti2)], "winning override target used once after cold restore");
    assert!(g2.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));
}

#[test]
fn reentrant_replacement_and_death_suppress_stale_done() {
    let ids = Ids::at(0x800);
    let mut base = build_plugin_bytes(ids, true, false);
    // Attach an OnActivate script (event 0x04) to a second ACTI base that calls AddScriptPackage
    // (0x1097) on the actor (ref slot 1), replacing the active package with `pack_travel`.
    let scpt_id = ids.acti + 0x50;
    let acti_reent_base = ids.acti + 0x51;
    let pack_reent = ids.acti + 0x52;
    let ref_reent = ids.acti + 0x53;
    let le16 = |v: u16| v.to_le_bytes().to_vec();
    let le32 = |v: u32| v.to_le_bytes().to_vec();
    let ref_arg = |slot: u16| [vec![b'r'], le16(slot)].concat();
    let call_args = [le16(1), ref_arg(2)].concat(); // argc=1, pack_travel (ref slot 2)
    // `0x001C` + `ref_index` (2 bytes) directly prefixes `[opcode(2), len(2), body(len)]`.
    let call_stmt = [
        le16(0x1C),
        le16(1), // actor (ref slot 1)
        le16(0x1097),
        le16(call_args.len() as u16),
        call_args,
    ]
    .concat();
    let end = [le16(0x11), le16(0)].concat();
    let blk_hdr = [le16(0x02), le32((call_stmt.len() + end.len()) as u32)].concat();
    let mut scda = [le16(0x1D), le16(0)].concat(); // ScriptName
    scda.extend(le16(0x10));
    scda.extend(le16(blk_hdr.len() as u16));
    scda.extend(blk_hdr);
    scda.extend(call_stmt);
    scda.extend(end);
    let schr = [le32(0), le32(2), le32(scda.len() as u32), le32(0), le32(0)].concat();
    let scpt_body = [
        sub(b"EDID", &cstr("ReentActivateScript")),
        sub(b"SCHR", &schr),
        sub(b"SCDA", &scda),
        sub(b"SCRO", &le32(ids.actor)),
        sub(b"SCRO", &le32(ids.pack_travel)),
    ]
    .concat();
    base.extend(grp(b"SCPT", 0, &rec(b"SCPT", scpt_id, 0, &scpt_body, true), true));
    base.extend(grp(
        b"ACTI",
        0,
        &rec(
            b"ACTI",
            acti_reent_base,
            0,
            &[sub(b"EDID", &cstr("ReentLever")), sub(b"SCRI", &le32(scpt_id))].concat(),
            true,
        ),
        true,
    ));
    base.extend(grp(
        b"PACK",
        0,
        &pack_rec(pack_reent, "UseReent", 8, Some((0, ids.marker, 16)), Some((0, ref_reent, 0)), true),
        true,
    ));
    let r_reent = rec(
        b"REFR",
        ref_reent,
        0,
        &[sub(b"NAME", &le32(acti_reent_base)), sub(b"DATA", &pos_bytes(105.0, 0.0, 0.0))].concat(),
        true,
    );
    let cell_extra = grp(&ids.cell.to_le_bytes(), 6, &grp(&ids.cell.to_le_bytes(), 9, &r_reent, true), true);
    let cell_rec = rec(b"CELL", ids.cell, 0, &[sub(b"EDID", &cstr("SynthRoom")), sub(b"DATA", &[1u8])].concat(), true);
    base.extend(grp(b"CELL", 0, &grp(&0i32.to_le_bytes(), 2, &grp(&0i32.to_le_bytes(), 3, &[cell_rec, cell_extra].concat(), true), true), true));

    let p = Plugin::parse(&base, "Test.esm".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p]);
    data.headless_navigation = Some(nav_for(ids, &[]));

    // 1. Pre-activation stale generation: refuses without activating.
    let mut g = setup_game(&data, &forms, &refs, ids, ids.pack_ptdt0);
    let nav = nav_for(ids, &[]);
    let def = g.package_def(&FormId(ids.pack_ptdt0)).unwrap();
    g.world.get(FormId(ids.actor)).unwrap().pos = [100.0, 0.0, 0.0];
    assert!(!g.activate_use_item_at_s1(
        FormId(ids.actor),
        FormId(ids.pack_ptdt0),
        999,
        def,
        FormId(ids.acti),
        nav.as_ref(),
    ));
    assert!(activated_targets(&g, ids.actor).is_empty());
    assert!(!g.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // 2. Dead actor cannot activate or complete.
    assert!(g.kill(FormId(ids.actor), None));
    assert!(!g.activate_use_item_at_s1(
        FormId(ids.actor),
        FormId(ids.pack_ptdt0),
        g.extra.get(&FormId(ids.actor)).unwrap().package_activation_gen,
        def,
        FormId(ids.acti),
        nav.as_ref(),
    ));
    assert!(activated_targets(&g, ids.actor).is_empty());

    // 3. Disabled target fails closed.
    let mut g2 = setup_game(&data, &forms, &refs, ids, ids.pack_ptdt0);
    g2.world.set_enabled(FormId(ids.acti), false).unwrap();
    for _ in 0..30 {
        g2.frame += 1;
        g2.tick_headless_packages(0.1);
    }
    assert!(activated_targets(&g2, ids.actor).is_empty());
    assert!(!g2.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));

    // 4. Reentrant OnActivate calling AddScriptPackage swaps package & bumps generation:
    // activation fires once on `ref_reent`, and post-activation revalidation MUST suppress
    // stale `package_goal_met` on the replacement `pack_travel`.
    let mut g3 = setup_game(&data, &forms, &refs, ids, pack_reent);
    let rdef = g3.package_def(&FormId(pack_reent)).unwrap();
    g3.world.get(FormId(ids.actor)).unwrap().pos = [100.0, 0.0, 0.0];
    let gen_before = g3.extra.get(&FormId(ids.actor)).unwrap().package_activation_gen;
    let finished = g3.activate_use_item_at_s1(
        FormId(ids.actor),
        FormId(pack_reent),
        gen_before,
        rdef,
        FormId(ref_reent),
        nav.as_ref(),
    );
    assert_eq!(
        g3.extra.get(&FormId(ids.actor)).unwrap().current_package,
        Some(FormId(ids.pack_travel)),
        "OnActivate AddScriptPackage must replace active package"
    );
    assert_eq!(
        g3.extra.get(&FormId(ids.actor)).unwrap().package_activation_gen,
        gen_before.wrapping_add(1),
        "reentrant replacement must bump package_activation_gen"
    );
    assert!(!finished, "reentrant AddScriptPackage must suppress stale Done");
    assert!(!g3.extra.get(&FormId(ids.actor)).is_some_and(|e| e.package_goal_met));
}
