//! Regression tests for #159: multi-hop Travel/Ambush toward an already-loaded
//! destination cell (`A(loaded) -> B(unloaded) -> C(loaded)`).
use super::Navigation;
use crate::data::GameData;
use crate::game::{Game, GameConfig};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use fnv_world::pathgrid::PathGrid;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

struct TmpDir(std::path::PathBuf);
impl TmpDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("nvf-159-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sub(k: &[u8; 4], v: &[u8]) -> Vec<u8> {
    [k.as_slice(), &(v.len() as u16).to_le_bytes(), v].concat()
}

fn rec(k: &[u8; 4], id: u32, flags: u32, v: &[u8]) -> Vec<u8> {
    [
        k.as_slice(),
        &(v.len() as u32).to_le_bytes(),
        &flags.to_le_bytes(),
        &id.to_le_bytes(),
        &[0; 4],
        v,
    ]
    .concat()
}

fn group(label: &[u8; 4], kind: u32, v: &[u8]) -> Vec<u8> {
    [
        b"GRUP".as_slice(),
        &((v.len() + 20) as u32).to_le_bytes(),
        label,
        &kind.to_le_bytes(),
        &[0; 4],
        v,
    ]
    .concat()
}

fn tes4_hdr() -> Vec<u8> {
    let body = sub(
        b"HEDR",
        &[
            1f32.to_le_bytes(),
            32u32.to_le_bytes(),
            0x9000u32.to_le_bytes(),
        ]
        .concat(),
    );
    rec(b"TES4", 0, 1, &body)
}

fn ref_pos(pos: [f32; 3]) -> Vec<u8> {
    let mut v = [0u8; 24];
    v[0..4].copy_from_slice(&pos[0].to_le_bytes());
    v[4..8].copy_from_slice(&pos[1].to_le_bytes());
    v[8..12].copy_from_slice(&pos[2].to_le_bytes());
    sub(b"DATA", &v)
}

fn xtel(peer: u32, pos: [f32; 3]) -> Vec<u8> {
    let mut v = [0u8; 28];
    v[0..4].copy_from_slice(&peer.to_le_bytes());
    v[4..8].copy_from_slice(&pos[0].to_le_bytes());
    v[8..12].copy_from_slice(&pos[1].to_le_bytes());
    v[12..16].copy_from_slice(&pos[2].to_le_bytes());
    sub(b"XTEL", &v)
}

fn xloc(level: u8) -> Vec<u8> {
    let mut v = [0u8; 12];
    v[0] = level;
    sub(b"XLOC", &v)
}

fn pgrd_record(id: u32, pts: &[([f32; 3], &[u16])]) -> Vec<u8> {
    let mut pgrp = Vec::new();
    let mut pgrr = Vec::new();
    for (pos, adj) in pts {
        pgrp.extend_from_slice(&pos[0].to_le_bytes());
        pgrp.extend_from_slice(&pos[1].to_le_bytes());
        pgrp.extend_from_slice(&pos[2].to_le_bytes());
        pgrp.push(adj.len() as u8);
        pgrp.extend_from_slice(&[0u8; 3]);
        for &n in *adj {
            pgrr.extend_from_slice(&n.to_le_bytes());
        }
    }
    rec(
        b"PGRD",
        id,
        0,
        &[
            sub(b"DATA", &(pts.len() as u16).to_le_bytes()),
            sub(b"PGRP", &pgrp),
            sub(b"PGRR", &pgrr),
        ]
        .concat(),
    )
}

fn pack_record(
    id: u32,
    edid: &str,
    ty: u8,
    pldt: Option<(u32, u32, i32)>,
    ptdt: Option<(u32, i32)>,
) -> Vec<u8> {
    let mut pkdt = [0u8; 8];
    pkdt[4] = ty;
    let mut body = vec![sub(b"EDID", format!("{edid}\0").as_bytes()), sub(b"PKDT", &pkdt)];
    if let Some((kind, fid, rad)) = pldt {
        let mut pl = [0u8; 12];
        pl[0..4].copy_from_slice(&kind.to_le_bytes());
        pl[4..8].copy_from_slice(&fid.to_le_bytes());
        pl[8..12].copy_from_slice(&rad.to_le_bytes());
        body.push(sub(b"PLDT", &pl));
    }
    if let Some((fid, cnt)) = ptdt {
        let mut pt = [0u8; 12];
        pt[0..4].copy_from_slice(&0u32.to_le_bytes());
        pt[4..8].copy_from_slice(&fid.to_le_bytes());
        pt[8..12].copy_from_slice(&cnt.to_le_bytes());
        body.push(sub(b"PTDT", &pt));
    }
    rec(b"PACK", id, 0, &body.concat())
}

#[derive(Default)]
struct NavState {
    blocked_remote: BTreeSet<FormId>,
    remote_hits: Vec<FormId>,
}

struct ChainNav {
    grids: BTreeMap<FormId, PathGrid>,
    state: Mutex<NavState>,
}

impl Navigation for ChainNav {
    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        self.grids.get(&cell)
    }
    fn speed(&self, _g: &Game<'_>, _a: FormId) -> f32 {
        160.0
    }
    fn walkable(&self, _g: &Game<'_>, _a: FormId, _from: [f32; 3], _to: [f32; 3]) -> bool {
        true
    }
    fn contact(&self, _g: &Game<'_>, _a: FormId, _target: FormId) -> bool {
        true
    }
    fn door_contact(&self, _g: &Game<'_>, _actor: FormId, _door: FormId) -> bool {
        true
    }
    fn landing_clear(&self, _g: &Game<'_>, _actor: FormId, _cell: FormId, _feet: [f32; 3]) -> bool {
        true
    }
    fn remote_landing_clear(
        &self,
        _g: &Game<'_>,
        _actor: FormId,
        cell: FormId,
        _feet: [f32; 3],
    ) -> bool {
        let mut st = self.state.lock().unwrap();
        st.remote_hits.push(cell);
        !st.blocked_remote.contains(&cell)
    }
}

#[derive(Clone, Copy)]
enum PkgKind {
    Travel,
    Ambush,
    WanderInCell,
}

struct LoadedChainRig {
    _tmp: TmpDir,
    _plugins: Vec<Plugin>,
    forms: FormStore,
    refs: RefTable,
    data: GameData,
    nav: Arc<ChainNav>,
    cells: [FormId; 3],
    doors_fwd: [FormId; 2],
    door_base: FormId,
    script_id: FormId,
    actor: FormId,
}

fn build_rig(tag: &str, base: u32, kind: PkgKind, lock_hop1: bool) -> LoadedChainRig {
    let door_base = base + 0x10;
    let stat_base = base + 0x11;
    let npc_base = base + 0x12;
    let listener_base = base + 0x13;
    let pack = base + 0x14;
    let actor = base + 0x15;
    let listener = base + 0x16;
    let goal_marker = base + 0x17;
    let script_id = base + 0x18;

    let cells = [FormId(base + 0x100), FormId(base + 0x101), FormId(base + 0x102)];
    let doors_fwd = [FormId(base + 0x200), FormId(base + 0x201)];
    let doors_back = [FormId(base + 0x300), FormId(base + 0x301)];
    let pgrds = [FormId(base + 0x400), FormId(base + 0x401), FormId(base + 0x402)];

    let mut esp = tes4_hdr();
    let mut globals = Vec::new();
    for (n, (key, v)) in [
        ("GameYear", 433f32),
        ("GameMonth", 7.),
        ("GameDay", 27.),
        ("GameDaysPassed", 3.),
        ("GameHour", 12.),
    ]
    .into_iter()
    .enumerate()
    {
        globals.extend(rec(
            b"GLOB",
            base + 0x50 + n as u32,
            0,
            &[
                sub(b"EDID", format!("{key}\0").as_bytes()),
                sub(b"FNAM", b"f"),
                sub(b"FLTV", &v.to_le_bytes()),
            ]
            .concat(),
        ));
    }
    esp.extend(group(b"GLOB", 0, &globals));
    let end = [0x11u16.to_le_bytes(), 0u16.to_le_bytes()].concat();
    let blk_hdr = [0x02u16.to_le_bytes().as_slice(), &(end.len() as u32).to_le_bytes()].concat();
    let mut scda = [0x1Du16.to_le_bytes(), 0u16.to_le_bytes()].concat(); // ScriptName
    scda.extend(0x10u16.to_le_bytes()); // Begin
    scda.extend((blk_hdr.len() as u16).to_le_bytes());
    scda.extend(blk_hdr);
    scda.extend(end);
    let schr = [
        0u32.to_le_bytes(),
        0u32.to_le_bytes(),
        (scda.len() as u32).to_le_bytes(),
        0u32.to_le_bytes(),
        0u32.to_le_bytes(),
    ]
    .concat();
    esp.extend(group(
        b"SCPT",
        0,
        &rec(
            b"SCPT",
            script_id,
            0,
            &[
                sub(b"EDID", b"GateScpt\0"),
                sub(b"SCHR", &schr),
                sub(b"SCDA", &scda),
            ]
            .concat(),
        ),
    ));
    esp.extend(group(
        b"DOOR",
        0,
        &rec(b"DOOR", door_base, 0, &sub(b"EDID", b"LinkDoor\0")),
    ));
    esp.extend(group(
        b"STAT",
        0,
        &rec(b"STAT", stat_base, 0, &sub(b"EDID", b"GoalMk\0")),
    ));
    esp.extend(group(
        b"NPC_",
        0,
        &[
            rec(
                b"NPC_",
                FormId::PLAYER_BASE.0,
                0,
                &[sub(b"EDID", b"Player\0"), sub(b"ACBS", &[0; 16])].concat(),
            ),
            rec(
                b"NPC_",
                npc_base,
                0,
                &[
                    sub(b"EDID", b"Walker\0"),
                    sub(b"ACBS", &[0; 16]),
                    sub(b"PKID", &pack.to_le_bytes()),
                ]
                .concat(),
            ),
            rec(
                b"NPC_",
                listener_base,
                0,
                &[sub(b"EDID", b"Listener\0"), sub(b"ACBS", &[0; 16])].concat(),
            ),
        ]
        .concat(),
    ));
    let pack_rec = match kind {
        PkgKind::Travel => pack_record(pack, "TravelGoal", 6, Some((0, goal_marker, 0)), None),
        PkgKind::Ambush => pack_record(
            pack,
            "AmbushGoal",
            9,
            Some((0, goal_marker, 500)),
            Some((listener, 180)),
        ),
        PkgKind::WanderInCell => {
            pack_record(pack, "WanderCell", 5, Some((1, cells[2].0, 128)), None)
        }
    };
    esp.extend(group(b"PACK", 0, &pack_rec));

    let mut cell_bytes = Vec::new();
    for i in 0..3 {
        let mut refs_b = Vec::new();
        if i == 0 {
            refs_b.extend(rec(
                b"ACHR",
                actor,
                0x400,
                &[sub(b"NAME", &npc_base.to_le_bytes()), ref_pos([0.0, 0.0, 0.0])].concat(),
            ));
        }
        if i == 2 {
            refs_b.extend(rec(
                b"REFR",
                goal_marker,
                0x400,
                &[sub(b"NAME", &stat_base.to_le_bytes()), ref_pos([0.0, 0.0, 0.0])].concat(),
            ));
            refs_b.extend(rec(
                b"ACHR",
                listener,
                0x400,
                &[
                    sub(b"NAME", &listener_base.to_le_bytes()),
                    ref_pos([64.0, 0.0, 0.0]),
                ]
                .concat(),
            ));
        }
        if i < 2 {
            let mut d = vec![
                sub(b"NAME", &door_base.to_le_bytes()),
                ref_pos([0.0, 0.0, 0.0]),
                xtel(doors_back[i].0, [0.0, 0.0, 0.0]),
            ];
            if lock_hop1 && i == 1 {
                d.push(xloc(50));
            }
            refs_b.extend(rec(b"REFR", doors_fwd[i].0, 0x400, &d.concat()));
        }
        if i > 0 {
            let d = vec![
                sub(b"NAME", &door_base.to_le_bytes()),
                ref_pos([0.0, 0.0, 0.0]),
                xtel(doors_fwd[i - 1].0, [0.0, 0.0, 0.0]),
            ];
            refs_b.extend(rec(b"REFR", doors_back[i - 1].0, 0x400, &d.concat()));
        }
        let pts: &[([f32; 3], &[u16])] = &[([0.0, 0.0, 0.0], &[1]), ([16.0, 0.0, 0.0], &[0])];
        cell_bytes.extend(rec(
            b"CELL",
            cells[i].0,
            0,
            &[
                sub(b"EDID", format!("Cell{i}\0").as_bytes()),
                sub(b"DATA", &[1u8]),
            ]
            .concat(),
        ));
        cell_bytes.extend(group(
            &cells[i].0.to_le_bytes(),
            6,
            &[
                pgrd_record(pgrds[i].0, pts),
                group(&cells[i].0.to_le_bytes(), 9, &refs_b),
            ]
            .concat(),
        ));
    }
    esp.extend(group(b"CELL", 0, &cell_bytes));

    let tmp = TmpDir::new(tag);
    let esp_path = tmp.path().join("loaded_mh.esp");
    std::fs::write(&esp_path, &esp).unwrap();
    let plugins = vec![Plugin::open(&esp_path).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let mut grids = BTreeMap::new();
    for i in 0..3 {
        let (_, r) = fnv_world::fields::winner(&lo, pgrds[i].0).unwrap();
        let pg = PathGrid::from_record(pgrds[i].0, cells[i].0, r, Some).unwrap();
        grids.insert(cells[i], pg);
    }
    let schema =
        Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"))
            .unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    let nav = Arc::new(ChainNav {
        grids,
        state: Mutex::new(NavState::default()),
    });
    data.headless_navigation = Some(nav.clone());
    LoadedChainRig {
        _tmp: tmp,
        _plugins: plugins,
        forms,
        refs,
        data,
        nav,
        cells,
        doors_fwd,
        door_base: FormId(door_base),
        script_id: FormId(script_id),
        actor: FormId(actor),
    }
}

fn new_game<'a>(rig: &'a LoadedChainRig) -> Game<'a> {
    let cfg = GameConfig {
        headless_packages: true,
        package_interval: Some(0.1),
        frame_seconds: 1.0 / 60.0,
        ..GameConfig::default()
    };
    let mut g = Game::new(
        &rig.data,
        World::new(&rig.forms, &rig.refs, SimConfig::default()),
        cfg,
    );
    g.set_actor_place(rig.actor, Some(rig.cells[0]), [0.0, 0.0, 0.0], 0.0)
        .unwrap();
    g.set_actor_place(FormId::PLAYER_REF, Some(rig.cells[2]), [0.0, 0.0, 0.0], 0.0)
        .unwrap();
    g.set_loaded([rig.cells[0], rig.cells[2]].into_iter().collect());
    g
}

fn run_until_mid(g: &mut Game<'_>, rig: &LoadedChainRig) -> bool {
    for _ in 0..80 {
        g.tick();
        if g.cell_of(rig.actor) == Some(rig.cells[1]) {
            return true;
        }
    }
    false
}

#[test]
fn travel_2hop_into_loaded_dest_159() {
    let rig = build_rig("travel", 0x0001_2000, PkgKind::Travel, false);
    let mut g = new_game(&rig);
    let loaded_before = g.loaded_cells.clone();
    assert!(
        run_until_mid(&mut g, &rig),
        "Travel must cross A(loaded) -> B(unloaded) toward C(loaded)"
    );
    assert_eq!(g.loaded_cells, loaded_before, "loaded_cells must not change");
    assert!(
        rig.nav.state.lock().unwrap().remote_hits.contains(&rig.cells[1]),
        "hop-1 into unloaded B must consult remote_landing_clear"
    );
    assert!(
        g.extra.get(&rig.actor).is_some_and(|e| e.low_trip.is_some()),
        "hop-1 must hand off B -> C to low_trip"
    );
    g.world.advance_hours(1.1).unwrap();
    for _ in 0..20 {
        g.tick();
    }
    assert_eq!(
        g.cell_of(rig.actor),
        Some(rig.cells[2]),
        "low_trip continuation must land actor in loaded C"
    );
}

#[test]
fn ambush_2hop_into_loaded_dest_159() {
    let rig = build_rig("ambush", 0x0001_3000, PkgKind::Ambush, false);
    let mut g = new_game(&rig);
    assert!(
        run_until_mid(&mut g, &rig),
        "Ambush must cross A(loaded) -> B(unloaded) toward C(loaded)"
    );
    assert!(
        g.extra.get(&rig.actor).is_some_and(|e| e.low_trip.is_some()),
        "Ambush hop-1 must hand off B -> C to low_trip"
    );
    g.world.advance_hours(1.1).unwrap();
    for _ in 0..20 {
        g.tick();
    }
    assert_eq!(
        g.cell_of(rig.actor),
        Some(rig.cells[2]),
        "Ambush low_trip continuation must land actor in loaded C"
    );
}

#[test]
fn loaded_multihop_159_fail_closed_negatives_and_saveload() {
    // Blocked remote landing in unloaded B: stays in A.
    {
        let rig = build_rig("neg-remote", 0x0001_4000, PkgKind::Travel, false);
        rig.nav.state.lock().unwrap().blocked_remote.insert(rig.cells[1]);
        let mut g = new_game(&rig);
        assert!(!run_until_mid(&mut g, &rig));
        assert_eq!(g.cell_of(rig.actor), Some(rig.cells[0]));
    }
    // Locked intermediate door B -> C: stays in A.
    {
        let rig = build_rig("neg-lock", 0x0001_5000, PkgKind::Travel, true);
        let mut g = new_game(&rig);
        assert!(!run_until_mid(&mut g, &rig));
        assert_eq!(g.cell_of(rig.actor), Some(rig.cells[0]));
    }
    // OnActivate script attached to door A -> B: stays in A.
    {
        let rig = build_rig("neg-script", 0x0001_6000, PkgKind::Travel, false);
        let mut g = new_game(&rig);
        g.other.scripts.insert(rig.door_base, Some(rig.script_id));
        assert!(g.door_has_activate_block(rig.doors_fwd[0]), "synthetic SCPT must have compiled OnActivate block");
        assert!(!run_until_mid(&mut g, &rig));
        assert_eq!(g.cell_of(rig.actor), Some(rig.cells[0]));
        let _ = rig.doors_fwd;
    }
    // Wander targeting loaded cell C: portal_request remains None and actor stays in A.
    {
        let rig = build_rig("neg-wander", 0x0001_7000, PkgKind::WanderInCell, false);
        let mut g = new_game(&rig);
        assert!(!run_until_mid(&mut g, &rig));
        assert!(g.portal_request(rig.actor).is_none());
        assert_eq!(g.cell_of(rig.actor), Some(rig.cells[0]));
    }
    // Cold SaveLoad mid-route in unloaded B finishes B -> C cleanly.
    {
        let rig = build_rig("saveload", 0x0001_8000, PkgKind::Travel, false);
        let mut g = new_game(&rig);
        assert!(run_until_mid(&mut g, &rig));
        let snap = g.snapshot();
        let mut g2 = Game::restore(
            &rig.data,
            World::restore(&rig.forms, &rig.refs, &snap.sim).unwrap(),
            GameConfig {
                headless_packages: true,
                package_interval: Some(0.1),
                frame_seconds: 1.0 / 60.0,
                ..GameConfig::default()
            },
            &snap,
        )
        .unwrap();
        g2.set_loaded([rig.cells[0], rig.cells[2]].into_iter().collect());
        assert_eq!(g2.cell_of(rig.actor), Some(rig.cells[1]));
        assert!(g2.extra.get(&rig.actor).is_some_and(|e| e.low_trip.is_some()));
        g2.world.advance_hours(1.1).unwrap();
        for _ in 0..20 {
            g2.tick();
        }
        assert_eq!(
            g2.cell_of(rig.actor),
            Some(rig.cells[2]),
            "cold SaveLoad mid-route must finish B -> C"
        );
    }
}
