//! §4 controls for #154B:
//! (A) Multi-hop Follow/Escort companion crossing (`A->B->C`, 3-hop `A->B->C->D`,
//!     unloaded intermediate cells via #154A `remote_landing_clear`, cold `SaveLoad`
//!     mid-route preserving `companion_arrivals`, locked/scripted/non-reciprocal/
//!     uncovered/5-hop/leash/MoveTo-only/cycle fail-closed negatives).
//! (B) Ported #147 `on_final_leg` (`stance -> rev_XTEL`) inside
//!     `companion.rs::step_detached_companion` (bounded <= 128u, |dz| <= 30u,
//!     detached_walkable, reciprocal XTEL only).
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
        let p = std::env::temp_dir().join(format!("nvf-154b-{tag}-{}", std::process::id()));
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
        &[1f32.to_le_bytes(), 32u32.to_le_bytes(), 0x9000u32.to_le_bytes()].concat(),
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

fn pack_record(id: u32, edid: &str, ty: u8, target: u32, distance: i32, pldt: Option<(u32, i32)>) -> Vec<u8> {
    let mut pkdt = [0u8; 8];
    pkdt[4] = ty;
    let mut ptdt = [0u8; 12];
    ptdt[0..4].copy_from_slice(&0u32.to_le_bytes()); // reference
    ptdt[4..8].copy_from_slice(&target.to_le_bytes());
    ptdt[8..12].copy_from_slice(&distance.to_le_bytes());
    let mut body = vec![
        sub(b"EDID", format!("{edid}\0").as_bytes()),
        sub(b"PKDT", &pkdt),
        sub(b"PTDT", &ptdt),
    ];
    if let Some((goal_ref, rad)) = pldt {
        let mut pl = [0u8; 12];
        pl[0..4].copy_from_slice(&0u32.to_le_bytes());
        pl[4..8].copy_from_slice(&goal_ref.to_le_bytes());
        pl[8..12].copy_from_slice(&rad.to_le_bytes());
        body.push(sub(b"PLDT", &pl));
    }
    rec(b"PACK", id, 0, &body.concat())
}

#[derive(Default)]
struct NavState {
    blocked_remote: BTreeSet<FormId>,
    blocked_contact_at: BTreeSet<(FormId, [i32; 3])>,
    contact_hits: usize,
    remote_hits: usize,
}

struct ChainNav {
    grids: BTreeMap<FormId, PathGrid>,
    state: Mutex<NavState>,
}

impl ChainNav {
    fn key(pos: [f32; 3]) -> [i32; 3] {
        pos.map(|v| v.round() as i32)
    }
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
    fn detached_walkable(&self, _g: &Game<'_>, _a: FormId, _cell: FormId, _from: [f32; 3], _to: [f32; 3]) -> bool {
        true
    }
    fn contact(&self, _g: &Game<'_>, _a: FormId, _target: FormId) -> bool {
        self.state.lock().unwrap().contact_hits += 1;
        true
    }
    fn door_contact(&self, g: &Game<'_>, actor: FormId, _door: FormId) -> bool {
        let Some(p) = g.world.peek(actor).map(|s| s.pos) else { return false };
        !self.state.lock().unwrap().blocked_contact_at.contains(&(g.cell_of(actor).unwrap_or(FormId(0)), Self::key(p)))
    }
    fn detached_door_contact(&self, _g: &Game<'_>, _actor: FormId, cell: FormId, feet: [f32; 3], _door: FormId) -> bool {
        !self.state.lock().unwrap().blocked_contact_at.contains(&(cell, Self::key(feet)))
    }
    fn landing_clear(&self, _g: &Game<'_>, _actor: FormId, _cell: FormId, _feet: [f32; 3]) -> bool {
        true
    }
    fn remote_landing_clear(&self, _g: &Game<'_>, _actor: FormId, cell: FormId, _feet: [f32; 3]) -> bool {
        let mut st = self.state.lock().unwrap();
        st.remote_hits += 1;
        !st.blocked_remote.contains(&cell)
    }
}

struct ChainRig {
    _tmp: TmpDir,
    _plugins: Vec<Plugin>,
    forms: FormStore,
    refs: RefTable,
    data: GameData,
    nav: Arc<ChainNav>,
    cells: Vec<FormId>,
    doors_fwd: Vec<FormId>,
    _doors_back: Vec<FormId>,
    actor: FormId,
    _goal_marker: FormId,
}

#[derive(Clone, Copy)]
enum PkgMode {
    Follow { distance: i32 },
    Escort { leash: i32 },
}

fn build_chain(
    tag: &str,
    base: u32,
    hops: usize,
    mode: PkgMode,
    lock_hop: Option<usize>,
    one_way_hop: Option<usize>,
    stance_to_rev_gap: f32,
    door_data_offset: [f32; 3],
) -> ChainRig {
    let n_cells = hops + 1;
    let door_base = base + 0x10;
    let stat_base = base + 0x11;
    let npc_base = base + 0x12;
    let pack = base + 0x13;
    let actor = base + 0x14;
    let goal_marker = base + 0x15;

    let cells: Vec<FormId> = (0..n_cells).map(|i| FormId(base + 0x100 + i as u32)).collect();
    let doors_fwd: Vec<FormId> = (0..hops).map(|i| FormId(base + 0x200 + i as u32)).collect();
    let doors_back: Vec<FormId> = (0..hops).map(|i| FormId(base + 0x300 + i as u32)).collect();
    let pgrds: Vec<FormId> = (0..n_cells).map(|i| FormId(base + 0x400 + i as u32)).collect();

    let mut esp = tes4_hdr();
    esp.extend(group(b"DOOR", 0, &rec(b"DOOR", door_base, 0, &sub(b"EDID", b"LinkDoor\0"))));
    esp.extend(group(b"STAT", 0, &rec(b"STAT", stat_base, 0, &sub(b"EDID", b"GoalMk\0"))));
    esp.extend(group(
        b"NPC_",
        0,
        &[
            rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &[sub(b"EDID", b"Player\0"), sub(b"ACBS", &[0; 16])].concat()),
            rec(
                b"NPC_",
                npc_base,
                0,
                &[
                    sub(b"EDID", b"Comp\0"),
                    sub(b"ACBS", &[0; 16]),
                    sub(b"PKID", &pack.to_le_bytes()),
                ]
                .concat(),
            ),
        ]
        .concat(),
    ));
    let pack_rec = match mode {
        PkgMode::Follow { distance } => pack_record(pack, "FollowPl", 1, FormId::PLAYER_REF.0, distance, None),
        PkgMode::Escort { leash } => pack_record(pack, "EscortPl", 2, FormId::PLAYER_REF.0, leash, Some((goal_marker, 64))),
    };
    esp.extend(group(b"PACK", 0, &pack_rec));

    let rev_pos = [stance_to_rev_gap, 0.0, 0.0];
    let mut cell_bytes = Vec::new();
    for i in 0..n_cells {
        let mut refs_b = Vec::new();
        if i == 0 {
            refs_b.extend(rec(b"ACHR", actor, 0x400, &[sub(b"NAME", &npc_base.to_le_bytes()), ref_pos([0.0, 0.0, 0.0])].concat()));
        }
        if i == n_cells - 1 {
            refs_b.extend(rec(b"REFR", goal_marker, 0x400, &[sub(b"NAME", &stat_base.to_le_bytes()), ref_pos([0.0, 0.0, 0.0])].concat()));
        }
        if i < hops {
            let mut d = vec![
                sub(b"NAME", &door_base.to_le_bytes()),
                ref_pos([rev_pos[0] + door_data_offset[0], rev_pos[1] + door_data_offset[1], rev_pos[2] + door_data_offset[2]]),
                xtel(doors_back[i].0, [0.0, 0.0, 0.0]),
            ];
            if lock_hop == Some(i) {
                d.push(xloc(50));
            }
            refs_b.extend(rec(b"REFR", doors_fwd[i].0, 0x400, &d.concat()));
        }
        if i > 0 {
            let mut d = vec![
                sub(b"NAME", &door_base.to_le_bytes()),
                ref_pos([0.0, 0.0, 0.0]),
            ];
            if one_way_hop != Some(i - 1) {
                d.push(xtel(doors_fwd[i - 1].0, rev_pos));
            }
            refs_b.extend(rec(b"REFR", doors_back[i - 1].0, 0x400, &d.concat()));
        }
        let pts: &[([f32; 3], &[u16])] = &[([0.0, 0.0, 0.0], &[1]), ([16.0, 0.0, 0.0], &[0])];
        cell_bytes.extend(rec(
            b"CELL",
            cells[i].0,
            0,
            &[sub(b"EDID", format!("Cell{i}\0").as_bytes()), sub(b"DATA", &[1u8])].concat(),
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
    let esp_path = tmp.path().join("chain.esp");
    std::fs::write(&esp_path, &esp).unwrap();
    let plugins = vec![Plugin::open(&esp_path).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let mut grids = BTreeMap::new();
    for i in 0..n_cells {
        let (_, r) = fnv_world::fields::winner(&lo, pgrds[i].0).unwrap();
        let pg = PathGrid::from_record(pgrds[i].0, cells[i].0, r, Some).unwrap();
        grids.insert(cells[i], pg);
    }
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
    let nav = Arc::new(ChainNav {
        grids,
        state: Mutex::new(NavState::default()),
    });
    data.headless_navigation = Some(nav.clone());
    ChainRig {
        _tmp: tmp,
        _plugins: plugins,
        forms,
        refs,
        data,
        nav,
        cells,
        doors_fwd,
        _doors_back: doors_back,
        actor: FormId(actor),
        _goal_marker: FormId(goal_marker),
    }
}

fn new_game<'a>(rig: &'a ChainRig) -> Game<'a> {
    let cfg = GameConfig {
        headless_packages: true,
        package_interval: Some(0.1),
        frame_seconds: 1.0 / 60.0,
        ..GameConfig::default()
    };
    let mut g = Game::new(&rig.data, World::new(&rig.forms, &rig.refs, SimConfig::default()), cfg);
    let _ = g.set_actor_place(rig.actor, Some(rig.cells[0]), [0.0, 0.0, 0.0], 0.0);
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(rig.cells[0]), [0.0, 0.0, 0.0], 0.0);
    g.set_loaded([rig.cells[0]].into_iter().collect());
    for _ in 0..10 {
        g.tick();
    }
    assert!(
        g.extra.get(&rig.actor).and_then(|e| e.current_package).is_some(),
        "companion package must evaluate before player crosses"
    );
    g
}

fn player_cross_chain(g: &mut Game<'_>, rig: &ChainRig) {
    g.set_actor_place(FormId::PLAYER_REF, Some(rig.cells[0]), [0.0, 0.0, 0.0], 0.0).unwrap();
    for i in 0..rig.doors_fwd.len() {
        let r = g.default_activation(FormId::PLAYER_REF, rig.doors_fwd[i], true).unwrap();
        assert_eq!(r["result"], "teleported", "player door hop {i} must teleport: {r}");
        g.set_loaded([rig.cells[i + 1]].into_iter().collect());
    }
    assert!(
        g.oblivion_scripts.companion_arrivals.contains_key(&rig.actor),
        "real player door crossing must enqueue companion_arrivals"
    );
}

#[test]
fn detached_on_final_leg_147_walks_stance_to_rev_xtel() {
    // 1-hop interior where PGRD stance (0,0,0) is outside door_contact, rev_XTEL is at (64,0,0)
    // (<= 128u, |dz| <= 30u), and DOOR.DATA is elevated at +90u above floor.
    let rig = build_chain("final-leg", 0x0000_2000, 1, PkgMode::Follow { distance: 256 }, None, None, 64.0, [0.0, 0.0, 90.0]);
    // Block contact at stance (0,0,0) and (16,0,0) so ONLY walking to rev_XTEL (64,0,0) succeeds.
    {
        let mut st = rig.nav.state.lock().unwrap();
        st.blocked_contact_at.insert((rig.cells[0], [0, 0, 0]));
        st.blocked_contact_at.insert((rig.cells[0], [16, 0, 0]));
    }
    let mut g = new_game(&rig);
    player_cross_chain(&mut g, &rig);
    assert!(!g.loaded_cells.contains(&rig.cells[0]), "source cell must be unloaded (detached path)");
    for _ in 0..120 {
        g.tick();
    }
    assert_eq!(
        g.cell_of(rig.actor),
        Some(rig.cells[1]),
        "detached companion must walk stance -> rev_XTEL and cross; pos={:?} arrivals={:?} handoffs={:?}",
        g.world.peek(rig.actor).map(|s| s.pos),
        g.oblivion_scripts.companion_arrivals,
        g.detached_handoffs,
    );
}

#[test]
fn multihop_follow_escort_and_cold_saveload_154b() {
    // 2-hop Follow (A -> B -> C, B unloaded) + 3-hop Follow (A -> B -> C -> D).
    for (tag, base, hops, mode) in [
        ("mh-2-follow", 0x0000_3000, 2, PkgMode::Follow { distance: 256 }),
        ("mh-2-zfollow", 0x0000_4000, 2, PkgMode::Follow { distance: 0 }),
        ("mh-2-escort", 0x0000_5000, 2, PkgMode::Escort { leash: 2048 }),
        ("mh-3-follow", 0x0000_6000, 3, PkgMode::Follow { distance: 256 }),
    ] {
        let rig = build_chain(tag, base, hops, mode, None, None, 0.0, [0.0, 0.0, 0.0]);
        let mut g = new_game(&rig);
        player_cross_chain(&mut g, &rig);
        for _ in 0..240 {
            g.tick();
        }
        assert_eq!(
            g.cell_of(rig.actor),
            Some(rig.cells[hops]),
            "{tag}: companion must cross all {hops} hops; cur={:?} pos={:?} arrivals={:?} handoffs={:?} remote_hits={}",
            g.cell_of(rig.actor),
            g.world.peek(rig.actor).map(|s| s.pos),
            g.oblivion_scripts.companion_arrivals,
            g.detached_handoffs,
            rig.nav.state.lock().unwrap().remote_hits,
        );
        assert!(rig.nav.state.lock().unwrap().remote_hits > 0, "{tag}: must check remote_landing_clear on unloaded intermediate hop");
        if matches!(mode, PkgMode::Follow { .. }) {
            assert!(!g.extra[&rig.actor].package_goal_met, "{tag}: Follow must never set package_goal_met");
        }
    }

    // Cold SaveLoad mid-route (B -> C): save after hop 1 lands in unloaded B, restore, finish hop 2.
    {
        let rig = build_chain("mh-saveload", 0x0000_7000, 2, PkgMode::Follow { distance: 256 }, None, None, 0.0, [0.0, 0.0, 0.0]);
        let mut g = new_game(&rig);
        player_cross_chain(&mut g, &rig);
        let mut mid = false;
        for _ in 0..60 {
            g.tick();
            if g.cell_of(rig.actor) == Some(rig.cells[1]) {
                mid = true;
                break;
            }
        }
        assert!(mid, "expected companion to reach intermediate unloaded cell B");
        assert!(g.oblivion_scripts.companion_arrivals.contains_key(&rig.actor), "real companion_arrivals witness must survive intermediate hop");
        let snap = g.snapshot();
        let mut g2 = Game::restore(&rig.data, World::restore(&rig.forms, &rig.refs, &snap.sim).unwrap(), GameConfig {
            headless_packages: true,
            package_interval: Some(0.1),
            frame_seconds: 1.0 / 60.0,
            ..GameConfig::default()
        }, &snap).unwrap();
        g2.set_loaded([rig.cells[2]].into_iter().collect());
        for _ in 0..120 {
            g2.tick();
        }
        assert_eq!(g2.cell_of(rig.actor), Some(rig.cells[2]), "cold SaveLoad mid-route must finish B -> C");
    }
}

#[test]
fn multihop_154b_fail_closed_negatives() {
    // Locked intermediate door B -> C (locked after player crossed): companion stops honestly in B.
    {
        let rig = build_chain("neg-lock", 0x0000_8000, 2, PkgMode::Follow { distance: 256 }, None, None, 0.0, [0.0, 0.0, 0.0]);
        let mut g = new_game(&rig);
        player_cross_chain(&mut g, &rig);
        g.world.lock(rig.doors_fwd[1], Some(50)).unwrap();
        for _ in 0..120 { g.tick(); }
        assert_ne!(g.cell_of(rig.actor), Some(rig.cells[2]), "must never cross locked intermediate door");
    }
    // Non-reciprocal intermediate XTEL: refused cleanly.
    {
        let rig = build_chain("neg-oneway", 0x0000_9000, 2, PkgMode::Follow { distance: 256 }, None, Some(1), 0.0, [0.0, 0.0, 0.0]);
        let mut g = new_game(&rig);
        player_cross_chain(&mut g, &rig);
        for _ in 0..120 { g.tick(); }
        assert_ne!(g.cell_of(rig.actor), Some(rig.cells[2]), "must never cross non-reciprocal intermediate XTEL");
    }
    // Uncovered unloaded intermediate cell B (`remote_landing_clear == false`): refused in A.
    {
        let rig = build_chain("neg-uncov", 0x0000_A000, 2, PkgMode::Follow { distance: 256 }, None, None, 0.0, [0.0, 0.0, 0.0]);
        rig.nav.state.lock().unwrap().blocked_remote.insert(rig.cells[1]);
        let mut g = new_game(&rig);
        player_cross_chain(&mut g, &rig);
        for _ in 0..120 { g.tick(); }
        assert_eq!(g.cell_of(rig.actor), Some(rig.cells[0]), "uncovered unloaded intermediate cell must block crossing");
    }
    // 5-hop route (`> HOPS = 4`): refused cleanly.
    {
        let rig = build_chain("neg-5hop", 0x0000_B000, 5, PkgMode::Follow { distance: 256 }, None, None, 0.0, [0.0, 0.0, 0.0]);
        let mut g = new_game(&rig);
        player_cross_chain(&mut g, &rig);
        for _ in 0..120 { g.tick(); }
        assert_eq!(g.cell_of(rig.actor), Some(rig.cells[0]), "5-hop route (> HOPS=4) must fail closed");
    }
    // MoveTo without real companion_arrivals witness: refused cleanly.
    {
        let rig = build_chain("neg-moveto", 0x0000_C000, 2, PkgMode::Follow { distance: 256 }, None, None, 0.0, [0.0, 0.0, 0.0]);
        let mut g = new_game(&rig);
        g.set_actor_place(FormId::PLAYER_REF, Some(rig.cells[2]), [0.0, 0.0, 0.0], 0.0).unwrap();
        g.set_loaded([rig.cells[2]].into_iter().collect());
        assert!(g.oblivion_scripts.companion_arrivals.is_empty());
        for _ in 0..120 { g.tick(); }
        assert_eq!(g.cell_of(rig.actor), Some(rig.cells[0]), "MoveTo-only without companion_arrivals must fail closed");
    }
    // Player returns B -> A (companion's origin space): witness dropped cleanly.
    {
        let rig = build_chain("neg-return", 0x0000_D000, 1, PkgMode::Follow { distance: 256 }, None, None, 0.0, [0.0, 0.0, 0.0]);
        let mut g = new_game(&rig);
        player_cross_chain(&mut g, &rig);
        assert!(g.oblivion_scripts.companion_arrivals.contains_key(&rig.actor));
        let back = g.default_activation(FormId::PLAYER_REF, rig._doors_back[0], true).unwrap();
        assert_eq!(back["result"], "teleported");
        assert!(g.oblivion_scripts.companion_arrivals.is_empty(), "returning to origin space must drop witness");
    }
    // Escort final-hop leash exceeded: stops honestly in B, never enters C.
    {
        let rig = build_chain("neg-leash", 0x0000_E000, 2, PkgMode::Escort { leash: 128 }, None, None, 0.0, [0.0, 0.0, 0.0]);
        let mut g = new_game(&rig);
        player_cross_chain(&mut g, &rig);
        g.set_actor_place(FormId::PLAYER_REF, Some(rig.cells[2]), [500.0, 0.0, 0.0], 0.0).unwrap();
        for _ in 0..180 { g.tick(); }
        assert_ne!(g.cell_of(rig.actor), Some(rig.cells[2]), "Escort must refuse final hop beyond leash");
    }
    // Detached `on_final_leg` > 128u bound refused cleanly when stance has no door contact.
    {
        let rig = build_chain("neg-far-rev", 0x0000_F000, 1, PkgMode::Follow { distance: 256 }, None, None, 200.0, [0.0, 0.0, 90.0]);
        {
            let mut st = rig.nav.state.lock().unwrap();
            st.blocked_contact_at.insert((rig.cells[0], [0, 0, 0]));
            st.blocked_contact_at.insert((rig.cells[0], [16, 0, 0]));
        }
        let mut g = new_game(&rig);
        player_cross_chain(&mut g, &rig);
        for _ in 0..120 { g.tick(); }
        assert_eq!(g.cell_of(rig.actor), Some(rig.cells[0]), "rev_XTEL > 128u from stance must refuse on_final_leg");
    }
}
