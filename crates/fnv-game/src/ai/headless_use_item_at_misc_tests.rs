use super::*;
use crate::game::GameConfig;
use crate::trace::EventKind;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use fnv_world::pathgrid::PathGridPoint;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

struct MiscUseNav {
    grid: PathGrid,
    cell: FormId,
    blocked: BTreeSet<FormId>,
}

impl Navigation for MiscUseNav {
    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        (cell == self.cell).then_some(&self.grid)
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        120.0
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, _: Pos, _: Pos) -> bool {
        true
    }
    fn contact(&self, _: &Game<'_>, _: FormId, target: FormId) -> bool {
        !self.blocked.contains(&target)
    }
}

fn line_grid(cell: u32, pts: Vec<Pos>) -> PathGrid {
    let mut adjacency = vec![Vec::new(); pts.len()];
    for i in 0..pts.len().saturating_sub(1) {
        adjacency[i].push((i + 1) as u16);
        adjacency[i + 1].push(i as u16);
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

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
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

fn header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let ver: f32 = if tes4 { 0.8 } else { 1.32 };
    let mut body = sub(
        b"HEDR",
        &[&ver.to_le_bytes()[..], &1u32.to_le_bytes()[..], &0x800u32.to_le_bytes()[..]].concat(),
    );
    for m in masters {
        body.extend(sub(b"MAST", &cstr(m)));
        body.extend(sub(b"DATA", &[0; 8]));
    }
    rec(b"TES4", if masters.is_empty() { 1 } else { 0 }, 0, &body, tes4)
}

fn pos_bytes(p: Pos) -> Vec<u8> {
    let mut v = Vec::with_capacity(24);
    for x in p {
        v.extend_from_slice(&x.to_le_bytes());
    }
    v.extend_from_slice(&[0; 12]);
    v
}

fn pack_rec(
    id: u32,
    edid: &str,
    pldt: Option<(i32, u32, i32)>,
    ptdt: Option<(i32, u32, i32)>,
    tes4: bool,
) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend(sub(b"PKDT", &[0, 0, 0, 0, 8, 0, 0, 0]));
    body.extend(sub(b"PSDT", &[0xFF, 0xFF, 0, 0xFF, 0, 0, 0, 0]));
    if let Some((k, f, r)) = pldt {
        body.extend(sub(b"PLDT", &[&k.to_le_bytes()[..], &f.to_le_bytes()[..], &r.to_le_bytes()[..]].concat()));
    }
    if let Some((k, f, c)) = ptdt {
        body.extend(sub(b"PTDT", &[&k.to_le_bytes()[..], &f.to_le_bytes()[..], &c.to_le_bytes()[..]].concat()));
    }
    rec(b"PACK", id, 0, &body, tes4)
}

fn cnto(item: u32, count: i32) -> Vec<u8> {
    sub(b"CNTO", &[&item.to_le_bytes()[..], &count.to_le_bytes()[..]].concat())
}

#[derive(Clone, Copy)]
struct Ids {
    cell: u32,
    npc_base: u32,
    actor: u32,
    marker_base: u32,
    marker: u32,
    marker2: u32,
    misc_base: u32,
    misc2_base: u32,
    book_base: u32,
    appa_base: u32,
    alch_base: u32,
    weap_base: u32,
    pack_misc: u32,
    pack_misc_linked: u32,
    pack_book: u32,
    pack_appa: u32,
    pack_alch: u32,
    pack_weap: u32,
    pack_bad_pldt: u32,
}

impl Ids {
    fn at(b: u32) -> Self {
        Self {
            cell: b + 0x01,
            npc_base: b + 0x02,
            actor: b + 0x03,
            marker_base: b + 0x04,
            marker: b + 0x05,
            marker2: b + 0x06,
            misc_base: b + 0x07,
            misc2_base: b + 0x08,
            book_base: b + 0x09,
            appa_base: b + 0x0A,
            alch_base: b + 0x0B,
            weap_base: b + 0x0C,
            pack_misc: b + 0x20,
            pack_misc_linked: b + 0x21,
            pack_book: b + 0x22,
            pack_appa: b + 0x23,
            pack_alch: b + 0x24,
            pack_weap: b + 0x25,
            pack_bad_pldt: b + 0x26,
        }
    }
}

fn build_plugin(ids: Ids, tes4: bool, rename: bool, neg_cnto: bool) -> Vec<u8> {
    let lbl = |en: &'static str, alt: &'static str| if rename { alt } else { en };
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
            ids.cell + 0x40 + i as u32,
            0,
            &[sub(b"EDID", &cstr(name)), sub(b"FNAM", b"f"), sub(b"FLTV", &v.to_le_bytes())].concat(),
            tes4,
        )
    })
    .collect::<Vec<_>>();
    out.extend(grp(b"GLOB", 0, &globs, tes4));
    out.extend(grp(
        b"STAT",
        0,
        &rec(b"STAT", ids.marker_base, 0, &sub(b"EDID", &cstr(lbl("StandMark", "StandPunkt"))), tes4),
        tes4,
    ));
    out.extend(grp(
        b"MISC",
        0,
        &[
            rec(b"MISC", ids.misc_base, 0, &[sub(b"EDID", &cstr(lbl("ToolA", "WerkzeugA"))), sub(b"FULL", &cstr(lbl("Tool A", "Werkzeug A")))].concat(), tes4),
            rec(b"MISC", ids.misc2_base, 0, &[sub(b"EDID", &cstr(lbl("ToolB", "WerkzeugB"))), sub(b"FULL", &cstr(lbl("Tool B", "Werkzeug B")))].concat(), tes4),
        ]
        .concat(),
        tes4,
    ));
    out.extend(grp(
        b"BOOK",
        0,
        &rec(b"BOOK", ids.book_base, 0, &[sub(b"EDID", &cstr(lbl("TomeA", "BuchA"))), sub(b"FULL", &cstr(lbl("Tome A", "Buch A")))].concat(), tes4),
        tes4,
    ));
    out.extend(grp(
        b"APPA",
        0,
        &rec(b"APPA", ids.appa_base, 0, &[sub(b"EDID", &cstr(lbl("AppaA", "GeraetA"))), sub(b"FULL", &cstr(lbl("Appa A", "Geraet A")))].concat(), tes4),
        tes4,
    ));
    out.extend(grp(
        b"ALCH",
        0,
        &rec(b"ALCH", ids.alch_base, 0, &[sub(b"EDID", &cstr(lbl("PotionA", "TrankA"))), sub(b"FULL", &cstr(lbl("Potion A", "Trank A")))].concat(), tes4),
        tes4,
    ));
    out.extend(grp(
        b"WEAP",
        0,
        &rec(b"WEAP", ids.weap_base, 0, &[sub(b"EDID", &cstr("WeapA")), sub(b"FULL", &cstr("Weap A"))].concat(), tes4),
        tes4,
    ));
    out.extend(grp(
        b"PACK",
        0,
        &[
            pack_rec(ids.pack_misc, lbl("UseMisc", "NutzMisc"), Some((0, ids.marker, 16)), Some((1, ids.misc_base, 3)), tes4),
            pack_rec(ids.pack_misc_linked, lbl("UseMiscLink", "NutzLink"), Some((6, 0, 16)), Some((1, ids.misc_base, 0)), tes4),
            pack_rec(ids.pack_book, lbl("UseBook", "NutzBuch"), Some((0, ids.marker, 16)), Some((1, ids.book_base, 0)), tes4),
            pack_rec(ids.pack_appa, lbl("UseAppa", "NutzAppa"), Some((0, ids.marker, 16)), Some((1, ids.appa_base, 5)), tes4),
            pack_rec(ids.pack_alch, lbl("UseAlch", "NutzTrank"), Some((0, ids.marker, 16)), Some((1, ids.alch_base, 1)), tes4),
            pack_rec(ids.pack_weap, "UseWeap", Some((0, ids.marker, 16)), Some((1, ids.weap_base, 1)), tes4),
            pack_rec(ids.pack_bad_pldt, "UseBadLoc", Some((3, 0, 64)), Some((1, ids.misc_base, 0)), tes4),
        ]
        .concat(),
        tes4,
    ));
    let mut npc_body = sub(b"EDID", &cstr(lbl("Artisan", "Handwerker")));
    if neg_cnto {
        npc_body.extend(cnto(ids.misc_base, -1));
    }
    out.extend(grp(
        b"NPC_",
        0,
        &[
            rec(b"NPC_", 0x07, 0, &sub(b"EDID", &cstr("Player")), tes4),
            rec(b"NPC_", ids.npc_base, 0, &npc_body, tes4),
        ]
        .concat(),
        tes4,
    ));
    let pers = [
        rec(b"ACHR", 0x14, 0, &[sub(b"NAME", &7u32.to_le_bytes()), sub(b"DATA", &pos_bytes([0., 0., 0.]))].concat(), tes4),
        rec(
            b"ACHR",
            ids.actor,
            0,
            &[
                sub(b"NAME", &ids.npc_base.to_le_bytes()),
                sub(b"DATA", &pos_bytes([0., 0., 0.])),
                sub(b"XLKR", &ids.marker.to_le_bytes()),
            ]
            .concat(),
            tes4,
        ),
        rec(b"REFR", ids.marker, 0, &[sub(b"NAME", &ids.marker_base.to_le_bytes()), sub(b"DATA", &pos_bytes([100., 0., 0.]))].concat(), tes4),
        rec(b"REFR", ids.marker2, 0, &[sub(b"NAME", &ids.marker_base.to_le_bytes()), sub(b"DATA", &pos_bytes([200., 0., 0.]))].concat(), tes4),
    ]
    .concat();
    let cell_ch = grp(
        &ids.cell.to_le_bytes(),
        6,
        &grp(&ids.cell.to_le_bytes(), 8, &pers, tes4),
        tes4,
    );
    out.extend(grp(
        b"CELL",
        0,
        &[rec(b"CELL", ids.cell, 0, &[sub(b"EDID", &cstr(lbl("Studio", "Atelier"))), sub(b"DATA", &[1])].concat(), tes4), cell_ch].concat(),
        tes4,
    ));
    out
}

fn build_env(tes4: bool, plugins: Vec<Plugin>) -> (crate::data::GameData, FormStore, RefTable) {
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 { fnv_esm::HeaderFormat::Tes4 } else { fnv_esm::HeaderFormat::Fallout },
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

fn nav_for(ids: Ids, blocked: &[u32]) -> Arc<dyn Navigation> {
    Arc::new(MiscUseNav {
        grid: line_grid(ids.cell, vec![[0., 0., 0.], [50., 0., 0.], [100., 0., 0.], [200., 0., 0.]]),
        cell: FormId(ids.cell),
        blocked: blocked.iter().map(|&f| FormId(f)).collect(),
    })
}

fn setup<'a>(data: &'a crate::data::GameData, forms: &'a FormStore, refs: &'a RefTable, ids: Ids, pack: u32) -> Game<'a> {
    let mut g = Game::new(
        data,
        World::new(forms, refs, SimConfig::default()),
        GameConfig {
            headless_packages: true,
            package_interval: Some(0.1),
            frame_seconds: 0.1,
            ..GameConfig::default()
        },
    );
    g.new_game();
    g.set_loaded([FormId(ids.cell)].into_iter().collect());
    g.extra.entry(FormId(ids.actor)).or_default().current_package = Some(FormId(pack));
    g.extra.entry(FormId(ids.actor)).or_default().package_activation_gen = 1;
    g
}

fn done_count(g: &Game<'_>, actor: u32) -> usize {
    g.events
        .iter()
        .filter(|e| matches!(&e.kind, EventKind::BlockRun { on: Some(w), block, .. } if *w == FormId(actor) && block == "OnPackageDone"))
        .count()
}

fn activated_any(g: &Game<'_>, actor: u32) -> Vec<FormId> {
    g.events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Activated { reference, by, .. } if *by == FormId(actor) => Some(*reference),
            _ => None,
        })
        .collect()
}

#[test]
fn carried_misc_book_appa_complete_once_without_activation_or_consumption() {
    let ids = Ids::at(0x900);
    let p = Plugin::parse(&build_plugin(ids, true, false, false), "Test.esm".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p]);
    data.headless_navigation = Some(nav_for(ids, &[]));

    for (pack, item) in [
        (ids.pack_misc, ids.misc_base),
        (ids.pack_misc_linked, ids.misc_base),
        (ids.pack_book, ids.book_base),
        (ids.pack_appa, ids.appa_base),
    ] {
        let mut g = setup(&data, &forms, &refs, ids, pack);
        g.world.add_item(FormId(ids.actor), FormId(item), 1).unwrap();
        for _ in 0..30 {
            g.frame += 1;
            g.tick_headless_packages(0.1);
        }
        assert!(g.extra[&FormId(ids.actor)].package_goal_met, "pack {pack:#x} must finish once");
        assert_eq!(g.extra[&FormId(ids.actor)].ai_phase, Some(AiPhase::There));
        assert!(activated_any(&g, ids.actor).is_empty(), "anchor/item must NEVER be activated");
        assert_eq!(g.world.item_count(FormId(ids.actor), FormId(item)).unwrap(), 1, "item must not be consumed");
        assert_eq!(done_count(&g, ids.actor), 0, "no extra script done on scriptless actor");
    }

    // TES4 CNTO -1 loads as quantity 1 and completes without fabrication.
    let pn = Plugin::parse(&build_plugin(ids, true, false, true), "NegCnto.esm".into()).unwrap();
    let (mut d2, f2, r2) = build_env(true, vec![pn]);
    d2.headless_navigation = Some(nav_for(ids, &[]));
    let mut g = setup(&d2, &f2, &r2, ids, ids.pack_misc);
    assert_eq!(g.world.item_count(FormId(ids.actor), FormId(ids.misc_base)).unwrap(), 1);
    for _ in 0..30 {
        g.frame += 1;
        g.tick_headless_packages(0.1);
    }
    assert!(g.extra[&FormId(ids.actor)].package_goal_met);
    assert_eq!(g.world.item_count(FormId(ids.actor), FormId(ids.misc_base)).unwrap(), 1);
}

#[test]
fn missing_item_unreached_blocked_and_held_families_refuse_and_suppress_timeout() {
    let ids = Ids::at(0xB00);
    let p = Plugin::parse(&build_plugin(ids, true, false, false), "Test.esm".into()).unwrap();
    let (mut data, forms, refs) = build_env(true, vec![p]);
    data.headless_navigation = Some(nav_for(ids, &[]));

    // Missing item: actor never moves, never completes, and SetPackDuration expiry suppresses Done.
    let mut g = setup(&data, &forms, &refs, ids, ids.pack_misc);
    for _ in 0..20 {
        g.frame += 1;
        g.tick_headless_packages(0.1);
    }
    assert_eq!(g.world.get(FormId(ids.actor)).unwrap().pos[0], 0.0);
    assert!(!g.extra[&FormId(ids.actor)].package_goal_met);
    g.extra.entry(FormId(ids.actor)).or_default().package_ends = Some((FormId(ids.pack_misc), 0.5));
    g.end_timed_packages();
    assert!(g.extra[&FormId(ids.actor)].package_ends.is_none());
    assert!(!g.extra[&FormId(ids.actor)].package_goal_met);

    // Blocked anchor contact: refuses completion even when carrying item.
    data.headless_navigation = Some(nav_for(ids, &[ids.marker]));
    let mut g2 = setup(&data, &forms, &refs, ids, ids.pack_misc);
    g2.world.add_item(FormId(ids.actor), FormId(ids.misc_base), 1).unwrap();
    for _ in 0..30 {
        g2.frame += 1;
        g2.tick_headless_packages(0.1);
    }
    assert!(!g2.extra[&FormId(ids.actor)].package_goal_met);

    // Held/unsupported families (ALCH, WEAP, bad PLDT) and non-TES4 stay rejected.
    data.headless_navigation = Some(nav_for(ids, &[]));
    for (pack, item) in [
        (ids.pack_alch, Some(ids.alch_base)),
        (ids.pack_weap, Some(ids.weap_base)),
        (ids.pack_bad_pldt, Some(ids.misc_base)),
    ] {
        let mut g3 = setup(&data, &forms, &refs, ids, pack);
        if let Some(i) = item {
            let _ = g3.world.add_item(FormId(ids.actor), FormId(i), 1);
        }
        for _ in 0..20 {
            g3.frame += 1;
            g3.tick_headless_packages(0.1);
        }
        assert!(!g3.extra[&FormId(ids.actor)].package_goal_met, "held pack {pack:#x} must not finish");
    }

    // Non-TES4 untouched.
    let fp = Plugin::parse(&build_plugin(ids, false, false, false), "Fnv.esm".into()).unwrap();
    let (mut fd, ff, fr) = build_env(false, vec![fp]);
    fd.headless_navigation = Some(nav_for(ids, &[]));
    let mut fg = setup(&fd, &ff, &fr, ids, ids.pack_misc);
    fg.world.add_item(FormId(ids.actor), FormId(ids.misc_base), 1).unwrap();
    for _ in 0..20 {
        fg.frame += 1;
        fg.tick_headless_packages(0.1);
    }
    assert!(!fg.extra[&FormId(ids.actor)].package_goal_met);
}

#[test]
fn rename_remap_winning_overrides_and_cold_saveload() {
    let ids = Ids::at(0x1600);
    let base = build_plugin(ids, true, true, false);
    // Override swaps PTDT item to misc2_base and PLDT anchor to marker2 (x=200).
    let mut over = header(true, &["Test.esm"]);
    over.extend(grp(
        b"PACK",
        0,
        &pack_rec(ids.pack_misc, "NutzMiscOver", Some((0, ids.marker2, 16)), Some((1, ids.misc2_base, 0)), true),
        true,
    ));
    let (mut data, forms, refs) = build_env(
        true,
        vec![
            Plugin::parse(&base, "Test.esm".into()).unwrap(),
            Plugin::parse(&over, "Over.esp".into()).unwrap(),
        ],
    );
    data.headless_navigation = Some(nav_for(ids, &[]));

    // Carrying only original misc_base (not override misc2_base) must refuse.
    let mut g_miss = setup(&data, &forms, &refs, ids, ids.pack_misc);
    g_miss.world.add_item(FormId(ids.actor), FormId(ids.misc_base), 1).unwrap();
    for _ in 0..20 {
        g_miss.frame += 1;
        g_miss.tick_headless_packages(0.1);
    }
    assert!(!g_miss.extra[&FormId(ids.actor)].package_goal_met);

    // Carrying override misc2_base walks to override marker2 (x=200), survives cold SaveLoad.
    let mut g = setup(&data, &forms, &refs, ids, ids.pack_misc);
    g.world.add_item(FormId(ids.actor), FormId(ids.misc2_base), 1).unwrap();
    for _ in 0..3 {
        g.frame += 1;
        g.tick_headless_packages(0.1);
    }
    assert!(!g.extra[&FormId(ids.actor)].package_goal_met);
    let snap: crate::game::GameSnapshot =
        serde_json::from_str(&serde_json::to_string(&g.checked_snapshot().unwrap()).unwrap()).unwrap();
    let w2 = World::restore(&forms, &refs, &snap.sim).unwrap();
    let mut g2 = Game::restore(
        &data,
        w2,
        GameConfig {
            headless_packages: true,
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
    assert!(g2.world.get(FormId(ids.actor)).unwrap().pos[0] >= 184.0);
    assert!(g2.extra[&FormId(ids.actor)].package_goal_met);
    assert!(activated_any(&g2, ids.actor).is_empty());
    assert_eq!(g2.world.item_count(FormId(ids.actor), FormId(ids.misc2_base)).unwrap(), 1);
}
