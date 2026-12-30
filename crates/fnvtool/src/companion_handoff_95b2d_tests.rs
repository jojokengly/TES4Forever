//! Synthetic §4 controls and installed differential checks for #95B.2d Stage 1
//! (single-leg detached companion door handoff across residency changes).
use super::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::game::{ActMode, Game, GameConfig};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use fnv_world::pathgrid::PathGrid;
use std::path::Path;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec(sig: &[u8; 4], id: u32, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn tes4_hdr(masters: &[&str]) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut body = sub(b"HEDR", &hedr);
    for m in masters {
        body.extend(sub(b"MAST", format!("{m}\0").as_bytes()));
        body.extend(sub(b"DATA", &[0u8; 8]));
    }
    rec(b"TES4", 0, 1, &body)
}

fn grup_top(label: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn grup_children(parent_id: u32, group_type: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&parent_id.to_le_bytes());
    out.extend_from_slice(&group_type.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn scpt_on_activate(id: u32, edid: &str) -> Vec<u8> {
    // Minimal compiled OnActivate (0x0002) empty block.
    let mut scda = Vec::new();
    scda.extend_from_slice(&0x001Du16.to_le_bytes());
    scda.extend_from_slice(&0u16.to_le_bytes());
    scda.extend_from_slice(&0x0010u16.to_le_bytes());
    scda.extend_from_slice(&6u16.to_le_bytes());
    scda.extend_from_slice(&0x0002u16.to_le_bytes());
    scda.extend_from_slice(&0u32.to_le_bytes());
    scda.extend_from_slice(&0x0011u16.to_le_bytes());
    scda.extend_from_slice(&0u16.to_le_bytes());
    let mut schr = [0u8; 20];
    schr[8..12].copy_from_slice(&(scda.len() as u32).to_le_bytes());
    rec(
        b"SCPT",
        id,
        0,
        &[
            sub(b"EDID", format!("{edid}\0").as_bytes()),
            sub(b"SCHR", &schr),
            sub(b"SCDA", &scda),
        ]
        .concat(),
    )
}

#[derive(Clone, Copy)]
enum Mode {
    Escort,
    Follow,
    Travel,
    ZeroFollow,
    NpcFollow,
}

#[derive(Clone, Copy)]
struct Opts {
    base: u32,
    mode: Mode,
    angle: f32,
    translated: bool,
    ext_dest: bool,
    ext_src: bool,
    one_way_xtel: bool,
    scripted_door: bool,
    locked_door: bool,
    locked_peer: bool,
    wrong_escort_door: bool,
    short_leash: bool,
    second_companion: bool,
    door_a_z: f32,
    start_z: f32,
    rev_pos_override: Option<Pos>,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            base: 0x0000_1000,
            mode: Mode::Escort,
            angle: 0.,
            translated: false,
            ext_dest: false,
            ext_src: false,
            one_way_xtel: false,
            scripted_door: false,
            locked_door: false,
            locked_peer: false,
            wrong_escort_door: false,
            short_leash: false,
            second_companion: false,
            door_a_z: 0.,
            start_z: 0.,
            rev_pos_override: None,
        }
    }
}

struct Rig {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
    assets: Arc<Assets>,
    actor: FormId,
    actor2: FormId,
    blocker_npc: FormId,
    cell_a: FormId,
    cell_b: FormId,
    door_a: FormId,
    pkg: FormId,
    wall_base: FormId,
    start: Pos,
    landing: Pos,
    player_start: Pos,
    player_dest: Pos,
}

fn rotate(p: Pos, angle: f32) -> Pos {
    let (s, c) = angle.sin_cos();
    [p[0] * c - p[1] * s, p[0] * s + p[1] * c, p[2]]
}

fn make_grid(cell: u32, pts: &[Pos], edges: &[(u16, u16)]) -> PathGrid {
    let mut adj = vec![Vec::new(); pts.len()];
    for &(u, v) in edges {
        adj[usize::from(u)].push(v);
        adj[usize::from(v)].push(u);
    }
    PathGrid {
        form_id: cell,
        cell,
        points: pts
            .iter()
            .map(|&pos| fnv_world::pathgrid::PathGridPoint {
                pos,
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            })
            .collect(),
        adjacency: adj,
        inter_cell: Vec::new(),
        ref_links: Vec::new(),
    }
}

fn walker_body(g: &Game<'_>, id: FormId) -> Option<Body> {
    if id == FormId::PLAYER_REF {
        return Some(Body::walker(140., 1.));
    }
    let p = g.world.placed.get(id)?;
    (g.world.forms.sig(p.base) == Some(*b"NPC_")).then(|| Body::walker(140., 1.))
}

fn build_rig(o: Opts) -> Rig {
    let b = o.base;
    let id = |n: u32| b + n;
    let actor = FormId(id(20));
    let actor2 = FormId(id(21));
    let blocker_npc = FormId(id(29));
    let cell_a = FormId(id(10));
    let cell_b = FormId(id(11));
    let cell_c = FormId(id(12));
    let wrld = FormId(id(15));
    let door_a = FormId(id(30));
    let door_b = FormId(id(31));
    let door_a2 = FormId(id(32));
    let door_c = FormId(id(33));
    let marker_c = FormId(id(34));
    let door_b2 = FormId(id(35));
    let door_c2 = FormId(id(36));
    let pkg = FormId(id(5));
    let pkg_alt = FormId(id(6));
    let door_base = FormId(id(3));
    let floor_base = FormId(id(4));
    let stat_base = FormId(id(7));
    let npc_base = FormId(id(8));
    let scpt_id = id(9);
    let wall_base = FormId(id(14));
    let floor_a_ref = FormId(id(40));
    let floor_b_ref = FormId(id(41));
    let key_base = id(2);

    let tf = |p: Pos| rotate(p, o.angle);
    let start = if o.ext_src { tf([200., 200., o.start_z]) } else { tf([0., 0., o.start_z]) };
    let stance = if o.ext_src { tf([264., 200., 0.]) } else { tf([64., 0., 0.]) };
    let player_start = if o.ext_src { tf([250., 200., 0.]) } else { tf([50., 0., 0.]) };
    let (landing, player_dest) = if o.ext_dest {
        (tf([1000., 1000., 0.]), tf([1060., 1000., 0.]))
    } else {
        (tf([500., 0., 0.]), tf([560., 0., 0.]))
    };
    let door_b_pos = if o.ext_dest { tf([960., 1000., 0.]) } else { tf([460., 0., 0.]) };
    let door_a_pos = if o.ext_src { tf([312., 200., o.door_a_z]) } else { tf([112., 0., o.door_a_z]) };
    let door_a2_pos = tf([-64., 0., 0.]);
    let door_c_pos = tf([900., 0., 0.]);
    let marker_c_pos = tf([960., 0., 0.]);

    let name = |en: &str, tr: &str| {
        sub(
            b"FULL",
            format!("{}\0", if o.translated { tr } else { en }).as_bytes(),
        )
    };
    let edid = |s: &str| sub(b"EDID", format!("{s}\0").as_bytes());
    let data_pos = |pos: Pos, yaw: f32| {
        let mut v = [0u8; 24];
        v[0..4].copy_from_slice(&pos[0].to_le_bytes());
        v[4..8].copy_from_slice(&pos[1].to_le_bytes());
        v[8..12].copy_from_slice(&pos[2].to_le_bytes());
        v[20..24].copy_from_slice(&yaw.to_le_bytes());
        sub(b"DATA", &v)
    };
    let xtel = |to: FormId, pos: Pos, yaw: f32| {
        let mut v = [0u8; 28];
        v[0..4].copy_from_slice(&to.0.to_le_bytes());
        v[4..8].copy_from_slice(&pos[0].to_le_bytes());
        v[8..12].copy_from_slice(&pos[1].to_le_bytes());
        v[12..16].copy_from_slice(&pos[2].to_le_bytes());
        v[24..28].copy_from_slice(&yaw.to_le_bytes());
        sub(b"XTEL", &v)
    };

    let mut bytes = tes4_hdr(&[]);
    if o.scripted_door {
        bytes.extend(grup_top(b"SCPT", &scpt_on_activate(scpt_id, "DoorGuard")));
    }
    bytes.extend(grup_top(
        b"KEYM",
        &rec(b"KEYM", key_base, 0, &[edid("TestKey"), name("Key", "Llave")].concat()),
    ));
    let mut door_body = [edid("LoadDoor"), name("Door", "Puerta")].concat();
    if o.scripted_door {
        door_body.extend(sub(b"SCRI", &scpt_id.to_le_bytes()));
    }
    bytes.extend(grup_top(b"DOOR", &rec(b"DOOR", door_base.0, 0, &door_body)));
    bytes.extend(grup_top(
        b"STAT",
        &[
            rec(b"STAT", floor_base.0, 0, &edid("Floor")),
            rec(b"STAT", stat_base.0, 0, &edid("GoalMarker")),
            rec(b"STAT", wall_base.0, 0, &edid("Wall")),
        ]
        .concat(),
    ));

    let pk_type = match o.mode {
        Mode::Follow | Mode::ZeroFollow | Mode::NpcFollow => 1u8,
        Mode::Escort => 2u8,
        Mode::Travel => 6u8,
    };
    let pkdt = [0u8, 0, 0, 0, pk_type, 0, 0, 0];
    let mut pldt = [0u8; 12];
    pldt[0] = 0; // NearReference
    pldt[4..8].copy_from_slice(&marker_c.0.to_le_bytes());
    pldt[8..12].copy_from_slice(&32i32.to_le_bytes());
    let spacing = match o.mode {
        Mode::ZeroFollow => 0u32,
        Mode::Escort if o.short_leash => 100u32,
        Mode::Escort => 800u32,
        _ => 150u32,
    };
    let target_ref = match o.mode {
        Mode::NpcFollow => blocker_npc,
        _ => FormId::PLAYER_REF,
    };
    let ptdt = [
        [0u8; 4].as_slice(),
        &target_ref.0.to_le_bytes(),
        &spacing.to_le_bytes(),
    ]
    .concat();
    let mut pkg_body = [
        edid("MainPkg"),
        sub(b"PKDT", &pkdt),
        sub(b"PSDT", &[255, 255, 0, 0, 24, 0, 0, 0]),
    ]
    .concat();
    if matches!(o.mode, Mode::Escort | Mode::Travel) {
        pkg_body.extend(sub(b"PLDT", &pldt));
    }
    if !matches!(o.mode, Mode::Travel) {
        pkg_body.extend(sub(b"PTDT", &ptdt));
    }
    let alt_body = [
        edid("AltPkg"),
        sub(b"PKDT", &[0u8, 0, 0, 0, 12u8, 0, 0, 0]),
        sub(b"PSDT", &[255, 255, 0, 0, 24, 0, 0, 0]),
    ]
    .concat();
    bytes.extend(grup_top(
        b"PACK",
        &[
            rec(b"PACK", pkg.0, 0, &pkg_body),
            rec(b"PACK", pkg_alt.0, 0, &alt_body),
        ]
        .concat(),
    ));

    let npc_body = [
        edid("CompNpc"),
        name("Companion", "Compañero"),
        sub(b"ACBS", &[0u8; 16]),
        sub(b"PKID", &pkg.0.to_le_bytes()),
    ]
    .concat();
    bytes.extend(grup_top(
        b"NPC_",
        &[
            rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &[edid("Player"), sub(b"ACBS", &[0u8; 16])].concat()),
            rec(b"NPC_", npc_base.0, 0, &npc_body),
        ]
        .concat(),
    ));

    let placed_refr = |rid: FormId, base: FormId, pos: Pos, yaw: f32, extra: Vec<u8>| {
        rec(
            b"REFR",
            rid.0,
            0x400,
            &[
                sub(b"NAME", &base.0.to_le_bytes()),
                data_pos(pos, yaw),
                extra,
            ]
            .concat(),
        )
    };
    let placed_achr = |rid: FormId, pos: Pos| {
        rec(
            b"ACHR",
            rid.0,
            0x400,
            &[
                sub(b"NAME", &npc_base.0.to_le_bytes()),
                data_pos(pos, 0.),
            ]
            .concat(),
        )
    };

    let lock_sub = || {
        let mut lock = [0u8; 12];
        lock[0] = 100;
        lock[4..8].copy_from_slice(&key_base.to_le_bytes());
        sub(b"XLOC", &lock)
    };
    let mut door_a_extra = xtel(door_b, landing, o.angle);
    if o.locked_door {
        door_a_extra.extend(lock_sub());
    }
    let mut door_b_extra = if o.one_way_xtel {
        Vec::new()
    } else {
        xtel(door_a, o.rev_pos_override.unwrap_or(stance), o.angle)
    };
    if o.locked_peer {
        door_b_extra.extend(lock_sub());
    }
    let mut cell_a_children = [
        placed_refr(floor_a_ref, floor_base, tf([0., 0., -5.]), o.angle, Vec::new()),
        placed_refr(door_a, door_base, door_a_pos, o.angle, door_a_extra),
        placed_achr(actor, start),
        placed_achr(blocker_npc, tf([0., 300., 0.])),
    ]
    .concat();
    if o.second_companion {
        cell_a_children.extend(placed_achr(actor2, tf([-120., 0., 0.])));
    }
    if o.wrong_escort_door {
        cell_a_children.extend(placed_refr(
            door_a2,
            door_base,
            door_a2_pos,
            o.angle,
            xtel(door_c, marker_c_pos, o.angle),
        ));
    }
    let cell_b_children = [
        placed_refr(floor_b_ref, floor_base, landing, o.angle, Vec::new()),
        placed_refr(door_b, door_base, door_b_pos, o.angle, door_b_extra),
        placed_refr(
            door_b2,
            door_base,
            tf([700., 0., 0.]),
            o.angle,
            xtel(door_c2, tf([880., 0., 0.]), o.angle),
        ),
    ]
    .concat();
    let cell_c_children = [
        placed_refr(marker_c, stat_base, marker_c_pos, o.angle, Vec::new()),
        placed_refr(
            door_c,
            door_base,
            door_c_pos,
            o.angle,
            xtel(door_a2, door_a2_pos, o.angle),
        ),
        placed_refr(
            door_c2,
            door_base,
            tf([880., 0., 0.]),
            o.angle,
            xtel(door_b2, tf([700., 0., 0.]), o.angle),
        ),
    ]
    .concat();

    let mut cells_grup = Vec::new();
    let int_cell = |cid: FormId, cname: &str, children: Vec<u8>| {
        [
            rec(
                b"CELL",
                cid.0,
                0,
                &[
                    edid(cname),
                    name(cname, "Sala"),
                    sub(b"DATA", &[1u8]), // Interior
                ]
                .concat(),
            ),
            grup_children(cid.0, 6, &grup_children(cid.0, 9, &children)),
        ]
        .concat()
    };
    if !o.ext_src {
        cells_grup.extend(int_cell(cell_a, "CellA", cell_a_children.clone()));
    }
    if !o.ext_dest {
        cells_grup.extend(int_cell(cell_b, "CellB", cell_b_children.clone()));
    }
    cells_grup.extend(int_cell(cell_c, "CellC", cell_c_children));
    bytes.extend(grup_top(b"CELL", &cells_grup));

    if o.ext_dest || o.ext_src {
        let mut wrld_children = Vec::new();
        if o.ext_src {
            let xclc = [0i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
            wrld_children.extend(
                [
                    rec(b"CELL", cell_a.0, 0, &[edid("ExtA"), sub(b"DATA", &[0u8]), sub(b"XCLC", &xclc)].concat()),
                    grup_children(cell_a.0, 6, &grup_children(cell_a.0, 9, &cell_a_children)),
                ]
                .concat(),
            );
        }
        if o.ext_dest {
            let xclc = [0i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
            wrld_children.extend(
                [
                    rec(b"CELL", cell_b.0, 0, &[edid("ExtB"), sub(b"DATA", &[0u8]), sub(b"XCLC", &xclc)].concat()),
                    grup_children(cell_b.0, 6, &grup_children(cell_b.0, 9, &cell_b_children)),
                ]
                .concat(),
            );
        }
        bytes.extend(grup_top(
            b"WRLD",
            &[
                rec(b"WRLD", wrld.0, 0, &[edid("TestWorld"), name("World", "Mundo")].concat()),
                grup_children(wrld.0, 1, &wrld_children),
            ]
            .concat(),
        ));
    }

    let tmp = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tmp.path(), &bytes).unwrap();
    let plugin = Plugin::open(tmp.path()).unwrap();
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    let forms = FormStore::build(&lo, &schema);
    let mut refs = RefTable::build(&lo, &schema);
    if o.ext_src {
        refs.world_grid.entry(wrld).or_default().insert((0, 0), cell_a);
        refs.cell_world.insert(cell_a, wrld);
    }
    if o.ext_dest {
        refs.world_grid.entry(wrld).or_default().insert((0, 0), cell_b);
        refs.cell_world.insert(cell_b, wrld);
    }
    let data = GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );

    let floor_entry = |eid: FormId, pos: Pos| Entry {
        id: eid,
        base: floor_base,
        pose: RefPose {
            form_id: eid.0,
            position: pos,
            rotation: fnv_world::transform::ref_rotation([0., 0., o.angle]),
            scale: 1.,
        },
        door: None,
        speedtree: None,
        geometry: Some(fnv_phys::RefCollision {
            objects: vec![block([600., 600., 5.])],
            ..Default::default()
        }),
    };
    let door_entry = |eid: FormId, pos: Pos| Entry {
        id: eid,
        base: door_base,
        pose: RefPose {
            form_id: eid.0,
            position: pos,
            rotation: fnv_world::transform::ref_rotation([0., 0., o.angle]),
            scale: 1.,
        },
        door: None,
        speedtree: None,
        geometry: Some(fnv_phys::RefCollision {
            base_sig: Some(*b"DOOR"),
            objects: vec![block([12., 32., 80.])],
            ..Default::default()
        }),
    };
    let mut entries_a = if o.wrong_escort_door {
        vec![
            floor_entry(floor_a_ref, tf([0., 0., -5.])),
            door_entry(door_a, door_a_pos),
            door_entry(door_a2, door_a2_pos),
        ]
    } else {
        vec![
            floor_entry(floor_a_ref, tf([0., 0., -5.])),
            door_entry(door_a, door_a_pos),
        ]
    };
    entries_a.sort_by_key(|e| e.id);
    let mut entries_b = vec![
        floor_entry(floor_b_ref, [landing[0], landing[1], landing[2] - 5.]),
        door_entry(door_b, door_b_pos),
        door_entry(door_b2, tf([700., 0., 0.])),
    ];
    entries_b.sort_by_key(|e| e.id);
    let cell_a_phys = Cell {
        space: if o.ext_src { Space::World(wrld.0) } else { Space::Interior(cell_a.0) },
        land: o.ext_src.then(|| ((0, 0), vec![0.; 33 * 33])),
        water: None,
        entries: entries_a,
        drops: None,
    };
    let cell_b_phys = Cell {
        space: if o.ext_dest { Space::World(wrld.0) } else { Space::Interior(cell_b.0) },
        land: o.ext_dest.then(|| ((0, 0), vec![0.; 33 * 33])),
        water: None,
        entries: entries_b,
        drops: None,
    };
    let mut grid_a_pts = vec![[start[0], start[1], 0.], stance];
    let mut grid_a_edges = vec![(0, 1)];
    if o.second_companion {
        grid_a_pts.push(tf([-120., 0., 0.]));
        grid_a_edges.push((2, 0));
    }
    let assets = Arc::new(Assets {
        cells: BTreeMap::from([(cell_a, cell_a_phys), (cell_b, cell_b_phys)]),
        grids: BTreeMap::from([(cell_a.0, make_grid(cell_a.0, &grid_a_pts, &grid_a_edges))]),
        spaces: HashMap::new(),
        beds: Default::default(),
        creatures: BTreeMap::new(),
        unknown: BTreeMap::new(),
        diagnostics: BTreeMap::new(),
    });
    Rig {
        data,
        forms,
        refs,
        assets,
        actor,
        actor2,
        blocker_npc,
        cell_a,
        cell_b,
        door_a,
        pkg,
        wall_base,
        start,
        landing,
        player_start,
        player_dest,
    }
}

fn new_game<'a>(rig: &'a Rig, data: &'a GameData) -> Game<'a> {
    let mut g = Game::new(
        data,
        World::new(&rig.forms, &rig.refs, SimConfig::default()),
        GameConfig {
            headless_packages: true,
            package_interval: Some(1.),
            frame_seconds: 0.5,
            modal_message_boxes: false,
            ..Default::default()
        },
    );
    g.set_actor_place(FormId::PLAYER_REF, Some(rig.cell_a), rig.player_start, 0.).unwrap();
    g.set_actor_place(rig.actor, Some(rig.cell_a), rig.start, 0.).unwrap();
    g.set_loaded([rig.cell_a].into_iter().collect());
    g.evaluate_package(rig.actor);
    g
}

fn cross_player(g: &mut Game<'_>, rig: &Rig) {
    g.activate(FormId::PLAYER_REF, rig.door_a, ActMode::Hand).unwrap();
    g.set_actor_place(FormId::PLAYER_REF, Some(rig.cell_b), rig.player_dest, 0.).unwrap();
    g.set_loaded([rig.cell_b].into_iter().collect());
}

fn cold_reload<'a>(g: &Game<'a>, rig: &'a Rig, data: &'a GameData, frame_seconds: f64) -> Game<'a> {
    let snap = g.snapshot();
    let mut g2 = Game::restore(
        data,
        World::restore(&rig.forms, &rig.refs, &snap.sim).unwrap(),
        GameConfig {
            headless_packages: true,
            package_interval: Some(1.),
            frame_seconds,
            modal_message_boxes: false,
            ..Default::default()
        },
        &snap,
    )
    .unwrap();
    g2.set_loaded(g.loaded_cells.clone());
    g2
}

#[test]
fn control1_2_3_detached_escort_follow_translated_remapped_rotated_and_exterior_source() {
    for opts in [
        Opts { mode: Mode::Escort, ..Default::default() },
        Opts { mode: Mode::Follow, ext_dest: true, ..Default::default() },
        Opts { mode: Mode::Follow, ext_src: true, ..Default::default() },
        Opts { mode: Mode::Escort, translated: true, ..Default::default() },
        Opts {
            base: 0x0002_3000,
            mode: Mode::Escort,
            angle: std::f32::consts::FRAC_PI_2,
            ..Default::default()
        },
    ] {
        let mut rig = build_rig(opts);
        let nav = rig.assets.new_case(walker_body);
        rig.data.headless_navigation = Some(nav);
        let mut g = new_game(&rig, &rig.data);
        assert_eq!(g.extra[&rig.actor].current_package, Some(rig.pkg));
        cross_player(&mut g, &rig);
        assert_eq!(g.loaded_cells, [rig.cell_b].into_iter().collect());
        assert!(g.oblivion_scripts.companion_arrivals.contains_key(&rig.actor));
        for _ in 0..10 {
            g.tick();
        }
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_b), "base={:#x} pos={:?}", opts.base, g.world.peek(rig.actor).map(|s| s.pos));
        let p = g.world.peek(rig.actor).unwrap().pos;
        for i in 0..3 {
            assert!((p[i] - rig.landing[i]).abs() < 1e-3, "base={:#x} pos={p:?} want={:?}", opts.base, rig.landing);
        }
        assert_eq!(g.loaded_cells, [rig.cell_b].into_iter().collect(), "loaded_cells must never change");
        assert!(!g.extra[&rig.actor].package_goal_met, "door handoff must never complete package");
        assert!(g.oblivion_scripts.companion_arrivals.is_empty());
        // Dual-resident parity when both cells are loaded.
        if !opts.ext_src && !opts.ext_dest && matches!(opts.mode, Mode::Follow) {
            let mut g_res = new_game(&rig, &rig.data);
            g_res.activate(FormId::PLAYER_REF, rig.door_a, ActMode::Hand).unwrap();
            g_res.set_loaded([rig.cell_a, rig.cell_b].into_iter().collect());
            for _ in 0..10 { g_res.tick(); }
            assert_eq!(g_res.cell_of(rig.actor), Some(rig.cell_b));
        }
    }
}

#[test]
fn control4_5_overrides_exclusions_obstructions_and_bounded_retirement() {
    // `#148` admitted zero-spacing player Follow (`Mode::ZeroFollow`) through detached handoff.
    {
        let mut rig = build_rig(Opts { mode: Mode::ZeroFollow, ..Default::default() });
        rig.data.headless_navigation = Some(rig.assets.new_case(walker_body));
        let mut g = new_game(&rig, &rig.data);
        cross_player(&mut g, &rig);
        for _ in 0..65 {
            g.tick();
        }
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_b));
        assert!(g.oblivion_scripts.companion_arrivals.is_empty());
    }
    // Excluded package modes, door overrides, one-way XTEL, wrong Escort exit, short leash.
    for opts in [
        Opts { mode: Mode::Travel, ..Default::default() },
        Opts { mode: Mode::NpcFollow, ..Default::default() },
        Opts { mode: Mode::Follow, scripted_door: true, ..Default::default() },
        Opts { mode: Mode::Follow, locked_door: true, ..Default::default() },
        Opts { mode: Mode::Follow, locked_peer: true, ..Default::default() },
        Opts { mode: Mode::Follow, one_way_xtel: true, ..Default::default() },
        Opts { mode: Mode::Escort, wrong_escort_door: true, ..Default::default() },
        Opts { mode: Mode::Escort, short_leash: true, ..Default::default() },
    ] {
        let mut rig = build_rig(opts);
        rig.data.headless_navigation = Some(rig.assets.new_case(walker_body));
        let mut g = new_game(&rig, &rig.data);
        cross_player(&mut g, &rig);
        for _ in 0..65 {
            g.tick();
        }
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_a));
        assert!(g.oblivion_scripts.companion_arrivals.is_empty());
    }

    // Default-deny Navigation (no detached_walkable / detached_door_contact override).
    struct DefaultDeny(Arc<dyn Navigation>);
    impl Navigation for DefaultDeny {
        fn grid(&self, c: FormId) -> Option<&PathGrid> { self.0.grid(c) }
        fn speed(&self, g: &Game<'_>, a: FormId) -> f32 { self.0.speed(g, a) }
        fn walkable(&self, g: &Game<'_>, a: FormId, f: Pos, t: Pos) -> bool { self.0.walkable(g, a, f, t) }
        fn contact(&self, g: &Game<'_>, a: FormId, t: FormId) -> bool { self.0.contact(g, a, t) }
        fn landing_clear(&self, g: &Game<'_>, a: FormId, c: FormId, f: Pos) -> bool { self.0.landing_clear(g, a, c, f) }
    }
    let mut rig = build_rig(Opts { mode: Mode::Follow, ..Default::default() });
    rig.data.headless_navigation = Some(Arc::new(DefaultDeny(rig.assets.new_case(walker_body))));
    let mut g = new_game(&rig, &rig.data);
    cross_player(&mut g, &rig);
    for _ in 0..65 { g.tick(); }
    assert_eq!(g.cell_of(rig.actor), Some(rig.cell_a));
    assert!(g.oblivion_scripts.companion_arrivals.is_empty());

    // MoveTo-only without CompanionArrival stays put.
    let mut rig = build_rig(Opts { mode: Mode::Follow, ..Default::default() });
    rig.data.headless_navigation = Some(rig.assets.new_case(walker_body));
    let mut g = new_game(&rig, &rig.data);
    g.set_actor_place(FormId::PLAYER_REF, Some(rig.cell_b), rig.player_dest, 0.).unwrap();
    g.set_loaded([rig.cell_b].into_iter().collect());
    for _ in 0..10 { g.tick(); }
    assert_eq!(g.cell_of(rig.actor), Some(rig.cell_a));

    // Unaccounted spawned blocker in detached source cell fails closed and retires.
    let mut rig = build_rig(Opts { mode: Mode::Follow, ..Default::default() });
    rig.data.headless_navigation = Some(rig.assets.new_case(walker_body));
    let mut g = new_game(&rig, &rig.data);
    cross_player(&mut g, &rig);
    g.world.place(rig.wall_base, Some(rig.cell_a), [32., 0., 0.], [0.; 3], 1).unwrap();
    for _ in 0..65 { g.tick(); }
    assert_eq!(g.cell_of(rig.actor), Some(rig.cell_a));
    assert!(g.oblivion_scripts.companion_arrivals.is_empty());

    // Occupied destination landing retries boundedly and retires cleanly.
    let mut rig = build_rig(Opts { mode: Mode::Follow, ..Default::default() });
    rig.data.headless_navigation = Some(rig.assets.new_case(walker_body));
    let mut g = new_game(&rig, &rig.data);
    cross_player(&mut g, &rig);
    g.set_actor_place(rig.blocker_npc, Some(rig.cell_b), rig.landing, 0.).unwrap();
    for _ in 0..65 { g.tick(); }
    assert_eq!(g.cell_of(rig.actor), Some(rig.cell_a));
    assert!(g.oblivion_scripts.companion_arrivals.is_empty());

    // Pre-existing NPC standing between companion and door blocks detached_door_contact.
    let mut rig = build_rig(Opts { mode: Mode::Follow, ..Default::default() });
    rig.data.headless_navigation = Some(rig.assets.new_case(walker_body));
    let mut g = new_game(&rig, &rig.data);
    cross_player(&mut g, &rig);
    g.set_actor_place(rig.blocker_npc, Some(rig.cell_a), [80., 0., 0.], 0.).unwrap();
    for _ in 0..65 { g.tick(); }
    assert_eq!(g.cell_of(rig.actor), Some(rig.cell_a));
    assert!(g.oblivion_scripts.companion_arrivals.is_empty());
}

#[test]
fn control6_7_multi_companion_rotation_cold_saveload_and_aba_generation() {
    // Control 6: two detached companions rotate fairly (1 step per tick).
    let mut rig = build_rig(Opts { mode: Mode::Follow, second_companion: true, ..Default::default() });
    rig.data.headless_navigation = Some(rig.assets.new_case(walker_body));
    let mut g = new_game(&rig, &rig.data);
    g.set_actor_place(rig.actor2, Some(rig.cell_a), [-120., 0., 0.], 0.).unwrap();
    g.evaluate_package(rig.actor2);
    cross_player(&mut g, &rig);
    assert_eq!(g.oblivion_scripts.companion_arrivals.len(), 2);
    g.tick();
    let p1 = g.world.peek(rig.actor).unwrap().pos;
    let p2 = g.world.peek(rig.actor2).unwrap().pos;
    let moved1 = p1 != rig.start;
    let moved2 = p2 != [-120., 0., 0.];
    assert!(moved1 ^ moved2, "exactly one detached companion may step per tick: p1={p1:?} p2={p2:?}");
    for _ in 0..20 { g.tick(); }
    let first = if g.cell_of(rig.actor) == Some(rig.cell_b) {
        assert_eq!(g.cell_of(rig.actor2), Some(rig.cell_a), "second companion must not stack on occupied landing");
        (rig.actor, rig.actor2)
    } else {
        assert_eq!(g.cell_of(rig.actor2), Some(rig.cell_b), "p1={:?} p2={:?} arr={:?} land1={} land2={}", g.world.peek(rig.actor).map(|s| (s.cell, s.pos)), g.world.peek(rig.actor2).map(|s| (s.cell, s.pos)), g.oblivion_scripts.companion_arrivals, rig.data.headless_navigation.as_ref().unwrap().landing_clear(&g, rig.actor, rig.cell_b, rig.landing), rig.data.headless_navigation.as_ref().unwrap().landing_clear(&g, rig.actor2, rig.cell_b, rig.landing));
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_a), "second companion must not stack on occupied landing");
        (rig.actor2, rig.actor)
    };
    // Once the first companion vacates the landing, the second crosses cleanly.
    g.set_actor_place(first.0, Some(rig.cell_b), [560., 120., 0.], 0.).unwrap();
    for _ in 0..20 { g.tick(); }
    assert_eq!(g.cell_of(first.1), Some(rig.cell_b));

    // Control 7a: cold SaveLoad at all 5 checkpoints.
    let mut rig = build_rig(Opts { mode: Mode::Escort, ..Default::default() });
    rig.data.headless_navigation = Some(rig.assets.new_case(walker_body));
    let g0 = new_game(&rig, &rig.data);
    let mut g1 = cold_reload(&g0, &rig, &rig.data, 0.25); // before crossing
    cross_player(&mut g1, &rig);
    let mut g2 = cold_reload(&g1, &rig, &rig.data, 0.25); // between crossing & first stride
    g2.tick();
    let mid = g2.world.peek(rig.actor).unwrap().pos;
    assert!(mid[0] > 0. && mid[0] < 64., "mid-approach {mid:?}");
    let mut g3 = cold_reload(&g2, &rig, &rig.data, 0.25); // mid-approach
    for _ in 0..10 { g3.tick(); }
    assert_eq!(g3.cell_of(rig.actor), Some(rig.cell_b));
    let mut g4 = cold_reload(&g3, &rig, &rig.data, 0.25); // after arrival
    g4.frames(5);
    assert_eq!(g4.cell_of(rig.actor), Some(rig.cell_b));
    assert!(g4.oblivion_scripts.companion_arrivals.is_empty());

    // After denial / retirement: stays retired across cold reload.
    let mut rig_d = build_rig(Opts { mode: Mode::Follow, ..Default::default() });
    rig_d.data.headless_navigation = Some(rig_d.assets.new_case(walker_body));
    let mut gd = new_game(&rig_d, &rig_d.data);
    cross_player(&mut gd, &rig_d);
    gd.set_actor_place(rig_d.blocker_npc, Some(rig_d.cell_b), rig_d.landing, 0.).unwrap();
    for _ in 0..65 { gd.tick(); }
    assert!(gd.oblivion_scripts.companion_arrivals.is_empty());
    let mut gd2 = cold_reload(&gd, &rig_d, &rig_d.data, 0.25);
    gd2.set_actor_place(rig_d.blocker_npc, Some(rig_d.cell_b), [300., 0., 0.], 0.).unwrap();
    gd2.frames(10);
    assert_eq!(gd2.cell_of(rig_d.actor), Some(rig_d.cell_a));

    // Control 7b: A -> B -> A package restart invalidates stale crossing binding.
    let mut rig_a = build_rig(Opts { mode: Mode::Follow, ..Default::default() });
    rig_a.data.headless_navigation = Some(rig_a.assets.new_case(walker_body));
    let mut ga = new_game(&rig_a, &rig_a.data);
    cross_player(&mut ga, &rig_a);
    ga.tick();
    assert!(ga.oblivion_scripts.companion_arrivals.contains_key(&rig_a.actor));
    // Simulate an A -> B -> A package restart (same FormId, newer activation generation).
    ga.extra.get_mut(&rig_a.actor).unwrap().package_activation_gen += 2;
    assert_eq!(ga.extra[&rig_a.actor].current_package, Some(rig_a.pkg));
    ga.tick();
    assert_eq!(ga.cell_of(rig_a.actor), Some(rig_a.cell_a));
    assert!(ga.oblivion_scripts.companion_arrivals.is_empty());
}

#[test]
fn anchor_95b2f_elevated_door_uses_reciprocal_xtel_floor_and_fails_closed() {
    // Controls 1, 2, 3, 6: elevated DOOR.DATA pivot (+80u/+98u, blowing anchor's |dz|<=30u)
    // with reciprocal XTEL landing on the PGRD floor (z=0.0): Follow, Escort, translated,
    // remapped + FRAC_PI_2 rotated all walk via detached_walkable and cross once.
    for opts in [
        Opts { mode: Mode::Escort, door_a_z: 80., ..Default::default() },
        Opts { mode: Mode::Follow, door_a_z: 98., ..Default::default() },
        Opts { mode: Mode::Escort, door_a_z: 80., translated: true, ..Default::default() },
        Opts {
            base: 0x0002_5000,
            mode: Mode::Escort,
            angle: std::f32::consts::FRAC_PI_2,
            door_a_z: 80.,
            ..Default::default()
        },
    ] {
        let mut rig = build_rig(opts);
        rig.data.headless_navigation = Some(rig.assets.new_case(walker_body));
        let mut g = new_game(&rig, &rig.data);
        cross_player(&mut g, &rig);
        let loaded_before = g.loaded_cells.clone();
        for _ in 0..8 {
            g.tick();
        }
        assert_eq!(g.loaded_cells, loaded_before, "loaded_cells must not change");
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_b), "elevated door_a_z={} translated={} angle={}", opts.door_a_z, opts.translated, opts.angle);
        assert_eq!(
            g.events.iter().filter(|e| matches!(e.kind, fnv_game::trace::EventKind::Activated { by, .. } if by == rig.actor)).count(),
            1,
            "must activate exactly once"
        );
    }

    // Control 4 & 5: override moving reverse XTEL away from PGRD / out of door contact,
    // airborne from.pos (start_z=80u), and one-way XTEL all refuse cleanly with zero teleport.
    for bad in [
        Opts { mode: Mode::Escort, door_a_z: 80., rev_pos_override: Some([-300., 0., 0.]), ..Default::default() },
        Opts { mode: Mode::Escort, door_a_z: 80., rev_pos_override: Some([64., 0., 80.]), ..Default::default() },
        Opts { mode: Mode::Escort, door_a_z: 80., start_z: 80., ..Default::default() },
        Opts { mode: Mode::Escort, door_a_z: 80., one_way_xtel: true, ..Default::default() },
    ] {
        let mut rig = build_rig(bad);
        rig.data.headless_navigation = Some(rig.assets.new_case(walker_body));
        let mut g = new_game(&rig, &rig.data);
        cross_player(&mut g, &rig);
        for _ in 0..8 {
            g.tick();
        }
        assert_eq!(g.cell_of(rig.actor), Some(rig.cell_a), "negative control must not cross");
    }

    // Control 7: cold SaveLoad mid-approach and after arrival -> single crossing, zero duplicate.
    let mut rig = build_rig(Opts { mode: Mode::Escort, door_a_z: 80., ..Default::default() });
    rig.data.headless_navigation = Some(rig.assets.new_case(walker_body));
    let mut g = new_game(&rig, &rig.data);
    cross_player(&mut g, &rig);
    g.tick();
    assert_eq!(g.cell_of(rig.actor), Some(rig.cell_a));
    let mut g2 = cold_reload(&g, &rig, &rig.data, 0.5);
    for _ in 0..8 {
        g2.tick();
    }
    assert_eq!(g2.cell_of(rig.actor), Some(rig.cell_b));
    assert_eq!(
        g2.events.iter().filter(|e| matches!(e.kind, fnv_game::trace::EventKind::Activated { by, .. } if by == rig.actor)).count(),
        1,
        "must activate exactly once after cold SaveLoad mid-approach"
    );
    let mut g3 = cold_reload(&g2, &rig, &rig.data, 0.5);
    for _ in 0..4 {
        g3.tick();
    }
    assert_eq!(g3.cell_of(rig.actor), Some(rig.cell_b));
    assert_eq!(
        g3.events.iter().filter(|e| matches!(e.kind, fnv_game::trace::EventKind::Activated { by, .. } if by == rig.actor)).count(),
        0,
        "must not re-activate after cold SaveLoad post-arrival"
    );
}

#[test]
fn installed_detached_companion_handoffs_95b2d() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = Path::new(&root).join("Data");
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let plugins = ["Oblivion.esm", "Knights.esp", "DLCShiveringIsles.esp"]
        .map(|n| Plugin::open(dir.join(n)).unwrap());
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(schemas.join("oblivion")).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    let Some(batch_dir) = std::env::var_os("NVF_PHASE2_BATCHES_DIR") else {
        return;
    };
    let batch = std::path::PathBuf::from(batch_dir);
    let cases = [
        (
            "135_ms23",
            FormId(0x0001_E078),
            FormId(0x0002_C189),
            FormId(0x0001_DB12),
            batch.join("p2-desktop-aa174e0/leg-135/e913ae36dba59a5c6ee28a4829014c9509465d3153aef3e4eae23fff58022396.actions.json"),
            vec![0x0001_DB12, 0x0002_C189],
        ),
        (
            "103_ms16a",
            FormId(0x0002_B735),
            FormId(0x0002_B72A),
            FormId(0x0000_5E10),
            batch.join("p2-desktop-aa174e0/leg-103/de532c6d9c656df40baa32e4ea75b0ec7e39deb488db8081138cdf2ae6914c6f.actions.json"),
            vec![0x0000_5E10, 0x0000_7C15, 0x0000_F406, 0x0002_B72A],
        ),
        (
            "213_ms02",
            FormId(0x0000_3A98),
            FormId(0x0003_08D1),
            FormId(0x0000_ABE7),
            batch.join("p2-desktop-aa174e0/leg-213/44239072da927ca5eb8d70b82b1686a0b4851f7ae488454f8989e6a43ed9cc5f.actions.json"),
            vec![0x0000_ABE7, 0x0001_D35F, 0x0003_08D1],
        ),
        (
            "243_se05",
            FormId(0x0001_359E),
            FormId(0x0001_2F53),
            FormId(0x0001_58C5),
            batch.join("blade14-p2-b54-e0eb8e9-si/243/261fd122552a7f84a66c040aa6b6cf08c7e6b764f10769b361a928e81665af8c.actions.json"),
            vec![0x0001_22EF, 0x0001_2F53, 0x0001_58C5],
        ),
    ];
    let mut rows = Vec::new();
    for (name, actor, origin, dest, actions_path, cells) in cases {
        let assets = Assets::open(
            &lo,
            &schema,
            &dir,
            &schemas.join("nif"),
            cells.into_iter().map(FormId),
        )
        .unwrap();
        let nav = assets.new_case(walker_body);
        data.headless_navigation = Some(nav);
        let input: fnv_game::runner::Input =
            serde_json::from_slice(&std::fs::read(&actions_path).unwrap()).unwrap();
        let out = fnv_game::runner::run(&data, &forms, &refs, &input).unwrap();
        let json = serde_json::to_value(&out).unwrap();
        let actor_hex = format!("{:#010x}", actor.0);
        let matches_actor = |v: &serde_json::Value| {
            v.as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(&actor_hex))
                || v.as_u64() == Some(u64::from(actor.0))
        };
        let door_activations: Vec<&serde_json::Value> = json["events"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["kind"] == "activated" && matches_actor(&e["by"]))
            .collect();
        let final_ref = json["final"]["references"]
            .as_object()
            .and_then(|m| {
                m.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(&actor_hex))
                    .map(|(_, v)| v.clone())
            })
            .or_else(|| {
                json["final"]["references"]
                    .as_array()
                    .and_then(|a| {
                        a.iter()
                            .find(|v| matches_actor(&v["id"]) || matches_actor(&v["ref"]))
                            .cloned()
                    })
            })
            .unwrap_or(serde_json::Value::Null);
        let row = serde_json::json!({
            "case": name,
            "actor": actor_hex,
            "origin": format!("{:#010x}", origin.0),
            "dest": format!("{:#010x}", dest.0),
            "unknown_count": assets.unknown.len(),
            "frames": json["final"]["frames"],
            "events_count": json["events"].as_array().map_or(0, |a| a.len()),
            "companion_activations": door_activations,
            "final_ref": final_ref,
            "quest_credit_claimed": false,
        });
        eprintln!("95B2D_INSTALLED {row}");
        rows.push(row);
    }
    if let Some(path) = std::env::var_os("NVF_95B2D_DIFF_OUT") {
        std::fs::write(path, serde_json::to_string_pretty(&rows).unwrap()).unwrap();
    }
}
