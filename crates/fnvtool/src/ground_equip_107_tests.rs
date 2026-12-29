use super::*;
use fnv_collide::Motion;
use fnv_esm::Plugin;
use fnv_game::ai::headless::DropGeometry;
use fnv_game::game::{GameConfig, GameSnapshot};
use fnv_game::trace::EventKind;
use fnv_script::compile::{self, Env, FormInfo};
use fnv_script::unit::{RefSlot, VarDecl};
use fnv_script::FunctionTable;
use fnv_sim::{FormStore, RefTable, SimConfig, World};

const FN_I_ACTIVATE_PICK_LENGTH: &str = "iActivatePickLength";

struct MiniEnv {
    forms: Vec<(String, u32, [u8; 4])>,
}

impl Env for MiniEnv {
    fn form(&self, editor_id: &str) -> Option<FormInfo> {
        self.forms
            .iter()
            .find(|(e, _, _)| e.eq_ignore_ascii_case(editor_id))
            .map(|(_, f, s)| FormInfo { form: *f, sig: *s })
    }
    fn info(&self, form: u32) -> Option<FormInfo> {
        self.forms
            .iter()
            .find(|(_, f, _)| *f == form)
            .map(|(_, f, s)| FormInfo { form: *f, sig: *s })
    }
    fn editor_id(&self, form: u32) -> Option<String> {
        self.forms
            .iter()
            .find(|(_, f, _)| *f == form)
            .map(|(e, _, _)| e.clone())
    }
    fn local_form(&self, local: u32) -> Option<u32> {
        Some(local)
    }
    fn script_vars(&self, _form: u32) -> Option<Vec<VarDecl>> {
        None
    }
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

fn sub(k: &[u8; 4], v: &[u8]) -> Vec<u8> {
    [k.as_slice(), &(v.len() as u16).to_le_bytes(), v].concat()
}

fn rec(k: &[u8; 4], id: u32, flags: u32, v: &[u8], tes4: bool) -> Vec<u8> {
    if tes4 {
        [
            k.as_slice(),
            &(v.len() as u32).to_le_bytes(),
            &flags.to_le_bytes(),
            &id.to_le_bytes(),
            &[0; 4],
            v,
        ]
        .concat()
    } else {
        [
            k.as_slice(),
            &(v.len() as u32).to_le_bytes(),
            &flags.to_le_bytes(),
            &id.to_le_bytes(),
            &[0; 4],
            &15u16.to_le_bytes(),
            &0u16.to_le_bytes(),
            v,
        ]
        .concat()
    }
}

fn group(k: &[u8; 4], kind: u32, v: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    if tes4 {
        [
            b"GRUP".as_slice(),
            &((v.len() + hdr) as u32).to_le_bytes(),
            k,
            &kind.to_le_bytes(),
            &[0; 4],
            v,
        ]
        .concat()
    } else {
        [
            b"GRUP".as_slice(),
            &((v.len() + hdr) as u32).to_le_bytes(),
            k,
            &kind.to_le_bytes(),
            &[0; 8],
            v,
        ]
        .concat()
    }
}

fn compile_scpt(id: u32, edid: &str, src: &str, env: &MiniEnv, tes4: bool) -> Vec<u8> {
    let table = FunctionTable::builtin().expect("builtin");
    let c = compile::compile(src, &table, env, None);
    assert!(
        c.errors().next().is_none(),
        "script {edid} failed: {:?}",
        c.diags
    );
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(c.refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(c.bytes.len() as u32).to_le_bytes());
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend(sub(b"SCHR", &schr));
    body.extend(sub(b"SCDA", &c.bytes));
    for r in &c.refs {
        if let RefSlot::Form(f) = *r {
            body.extend(sub(b"SCRO", &f.to_le_bytes()));
        }
    }
    rec(b"SCPT", id, 0, &body, tes4)
}

fn weap_box(half: f32) -> CollisionObject {
    CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Dynamic,
        layer: layers::CLUTTER,
        mass: 3.,
        friction: 0.5,
        restitution: 0.,
        shape: Arc::new(Shape::ConvexHull {
            points: (0..8)
                .map(|i| std::array::from_fn(|j| if i & (1 << j) == 0 { half } else { -half }))
                .collect(),
        }),
        shell: 0.,
        material: None,
        wind: false,
    }
}

fn static_slab(size: Pos) -> CollisionObject {
    CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Static,
        layer: layers::STATIC,
        mass: 0.,
        friction: 0.5,
        restitution: 0.,
        shape: Arc::new(Shape::Box { half_extents: size }),
        shell: 0.,
        material: None,
        wind: false,
    }
}

fn weap_rec(
    id: u32,
    edid: &str,
    name: &str,
    anim_type: u32,
    damage: u16,
    script: Option<u32>,
    tes4: bool,
) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend(sub(b"FULL", &cstr(name)));
    body.extend(sub(b"MODL", &cstr("weapons/test/mace.nif")));
    if let Some(s) = script {
        body.extend(sub(b"SCRI", &s.to_le_bytes()));
    }
    if tes4 {
        // TES4 WEAP DATA: type(u32), speed(f32), reach(f32), flags(u32), value(u32), health(u32), weight(f32), damage(u16)
        let mut data = [0u8; 30];
        data[0..4].copy_from_slice(&anim_type.to_le_bytes());
        data[4..8].copy_from_slice(&1.0f32.to_le_bytes());
        data[8..12].copy_from_slice(&1.0f32.to_le_bytes());
        data[16..20].copy_from_slice(&100u32.to_le_bytes());
        data[20..24].copy_from_slice(&100u32.to_le_bytes());
        data[24..28].copy_from_slice(&5.0f32.to_le_bytes());
        data[28..30].copy_from_slice(&damage.to_le_bytes());
        body.extend(sub(b"DATA", &data));
    } else {
        // Minimal FNV WEAP DATA: value(u32), health(u32), weight(f32), damage(u16), clip(u8)
        let mut data = [0u8; 15];
        data[0..4].copy_from_slice(&100u32.to_le_bytes());
        data[4..8].copy_from_slice(&100u32.to_le_bytes());
        data[8..12].copy_from_slice(&5.0f32.to_le_bytes());
        data[12..14].copy_from_slice(&damage.to_le_bytes());
        body.extend(sub(b"DATA", &data));
        let mut dnam = [0u8; 68];
        dnam[0..4].copy_from_slice(&anim_type.to_le_bytes());
        body.extend(sub(b"DNAM", &dnam));
    }
    rec(b"WEAP", id, 0, &body, tes4)
}

#[derive(Clone)]
struct SceneOpts {
    tes4: bool,
    shift: u32,
    prefix: bool,
    rename: bool,
    pick_length: i32,
    weap1_damage: u16,
    weap1_type: u32,
    weap2_damage: u16,
    weap_script: Option<&'static str>,
    add_wall: bool,
    add_npc2: bool,
    add_blocker_npc: bool,
    water: Option<f32>,
    weap_override_deleted: bool,
}

impl Default for SceneOpts {
    fn default() -> Self {
        Self {
            tes4: true,
            shift: 0,
            prefix: false,
            rename: false,
            pick_length: 200,
            weap1_damage: 10,
            weap1_type: 1, // OneHandMelee (TES4 0..=2 -> Reach::Melee)
            weap2_damage: 25,
            weap_script: None,
            add_wall: false,
            add_npc2: false,
            add_blocker_npc: false,
            water: None,
            weap_override_deleted: false,
        }
    }
}

struct Built {
    data: fnv_game::data::GameData,
    forms: FormStore,
    refs: RefTable,
    case: Arc<Case>,
    room: FormId,
    npc1: FormId,
    npc2: FormId,
    _blocker: FormId,
    weap1: FormId,
    weap2: FormId,
    g_add: FormId,
    g_equip: FormId,
    g_act: FormId,
}

fn build_scene(o: SceneOpts) -> Built {
    let tes4 = o.tes4;
    let raw = |i: u32| 0x8000 + o.shift + i;
    let fid = |i: u32| FormId(raw(i) | (u32::from(o.prefix) << 24));
    let ed = |s: &str| {
        if o.rename {
            format!("Ren_{s}_Z")
        } else {
            s.to_string()
        }
    };
    let disp = |s: &str| {
        if o.rename {
            format!("Épée {s}")
        } else {
            s.to_string()
        }
    };
    let mut plugins = Vec::new();
    if o.prefix {
        let mut hedr = vec![];
        hedr.extend((if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
        hedr.extend(1u32.to_le_bytes());
        hedr.extend(0x800u32.to_le_bytes());
        let mut p = rec(b"TES4", 0, 1, &sub(b"HEDR", &hedr), tes4);
        p.extend(group(b"NPC_", 0, &rec(b"NPC_", 7, 0, &sub(b"EDID", b"Player\0"), tes4), tes4));
        plugins.push(Plugin::parse(&p, "Prior.esm".into()).unwrap());
    }

    let mut hedr = vec![];
    hedr.extend((if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend(1u32.to_le_bytes());
    hedr.extend(0x800u32.to_le_bytes());
    let mut bytes = rec(b"TES4", 0, 1, &sub(b"HEDR", &hedr), tes4);

    // GMST iActivatePickLength
    let mut gmst = sub(b"EDID", &cstr(FN_I_ACTIVATE_PICK_LENGTH));
    gmst.extend(sub(b"DATA", &o.pick_length.to_le_bytes()));
    bytes.extend(group(b"GMST", 0, &rec(b"GMST", raw(50), 0, &gmst, tes4), tes4));

    // Globals for counting OnAdd / OnEquip / OnActivate
    let mut globs = Vec::new();
    for (i, n) in [(1, "AddCnt"), (2, "EquipCnt"), (3, "ActCnt")] {
        let mut g = sub(b"EDID", &cstr(&ed(n)));
        g.extend(sub(b"FNAM", b"f"));
        g.extend(sub(b"FLTV", &0.0f32.to_le_bytes()));
        globs.extend(rec(b"GLOB", raw(i), 0, &g, tes4));
    }
    bytes.extend(group(b"GLOB", 0, &globs, tes4));

    let env = MiniEnv {
        forms: vec![
            (ed("AddCnt"), fid(1).0, *b"GLOB"),
            (ed("EquipCnt"), fid(2).0, *b"GLOB"),
            (ed("ActCnt"), fid(3).0, *b"GLOB"),
            (ed("NpcRef1"), fid(21).0, *b"ACHR"),
            (ed("WeapOne"), fid(11).0, *b"WEAP"),
        ],
    };
    let scpt_body = o.weap_script.unwrap_or(
        "begin OnAdd\n  set AddCnt to AddCnt + 1\nend\nbegin OnEquip\n  set EquipCnt to EquipCnt + 1\nend\n",
    );
    let scpt_src = format!(
        "scn {}\n{}",
        ed("WeapScpt"),
        scpt_body
            .replace("AddCnt", &ed("AddCnt"))
            .replace("EquipCnt", &ed("EquipCnt"))
            .replace("ActCnt", &ed("ActCnt"))
            .replace("NpcRef1", &ed("NpcRef1"))
            .replace("WeapOne", &ed("WeapOne"))
    );
    bytes.extend(group(
        b"SCPT",
        0,
        &compile_scpt(raw(10), &ed("WeapScpt"), &scpt_src, &env, tes4),
        tes4,
    ));

    // WEAP 1 & WEAP 2
    let mut weaps = weap_rec(
        raw(11),
        &ed("WeapOne"),
        &disp("Mace1"),
        o.weap1_type,
        o.weap1_damage,
        Some(raw(10)),
        tes4,
    );
    weaps.extend(weap_rec(
        raw(12),
        &ed("WeapTwo"),
        &disp("Mace2"),
        1,
        o.weap2_damage,
        None,
        tes4,
    ));
    bytes.extend(group(b"WEAP", 0, &weaps, tes4));

    // STAT floor & optional wall
    let mut stats = rec(b"STAT", raw(14), 0, &sub(b"EDID", &cstr(&ed("Floor"))), tes4);
    if o.add_wall {
        stats.extend(rec(b"STAT", raw(15), 0, &sub(b"EDID", &cstr(&ed("Wall"))), tes4));
    }
    bytes.extend(group(b"STAT", 0, &stats, tes4));

    // NPC base (including engine PLAYER_BASE 7 so local_volumes covers PLAYER_REF)
    let mut acbs = [0u8; 24];
    acbs[8..10].copy_from_slice(&200u16.to_le_bytes());
    let mut npc = sub(b"EDID", &cstr(&ed("NpcBase")));
    npc.extend(sub(b"FULL", &cstr(&disp("Fighter"))));
    npc.extend(sub(b"ACBS", &acbs));
    let mut npcs = Vec::new();
    if !o.prefix {
        npcs.extend(rec(b"NPC_", 7, 0, &sub(b"EDID", b"Player\0"), tes4));
    }
    npcs.extend(rec(b"NPC_", raw(16), 0, &npc, tes4));
    bytes.extend(group(b"NPC_", 0, &npcs, tes4));

    // Placed refs
    let ref_rec = |id: u32, edid: &str, base: u32, pos: Pos, sig: &[u8; 4]| {
        let mut d = sub(b"EDID", &cstr(edid));
        d.extend(sub(b"NAME", &base.to_le_bytes()));
        let mut p = [0u8; 24];
        p[0..4].copy_from_slice(&pos[0].to_le_bytes());
        p[4..8].copy_from_slice(&pos[1].to_le_bytes());
        p[8..12].copy_from_slice(&pos[2].to_le_bytes());
        d.extend(sub(b"DATA", &p));
        rec(sig, id, 0, &d, tes4)
    };
    let mut refs_bytes = Vec::new();
    if !o.prefix {
        refs_bytes.extend(ref_rec(0x14, "PlayerRef", 7, [380., 500., 0.], b"ACHR"));
    }
    if o.add_wall {
        refs_bytes.extend(ref_rec(raw(25), &ed("WallRef"), raw(15), [540., 500., 50.], b"REFR"));
    }
    refs_bytes.extend(ref_rec(raw(21), &ed("NpcRef1"), raw(16), [500., 500., 0.], b"ACHR"));
    if o.add_npc2 {
        refs_bytes.extend(ref_rec(raw(22), &ed("NpcRef2"), raw(16), [500., 530., 0.], b"ACHR"));
    }
    if o.add_blocker_npc {
        refs_bytes.extend(ref_rec(raw(23), &ed("Blocker"), raw(16), [540., 500., 0.], b"ACHR"));
    }
    let pers = group(&raw(30).to_le_bytes(), 8, &refs_bytes, tes4);
    let children = group(&raw(30).to_le_bytes(), 6, &pers, tes4);
    let mut cell_b = sub(b"EDID", &cstr(&ed("Room")));
    cell_b.extend(sub(b"DATA", &[0u8]));
    cell_b.extend(sub(b"XCLC", &[0i32.to_le_bytes(), 0i32.to_le_bytes()].concat()));
    let mut cell_g = rec(b"CELL", raw(30), 0, &cell_b, tes4);
    cell_g.extend(children);
    let mut wrld = rec(b"WRLD", raw(31), 0, &sub(b"EDID", &cstr(&ed("TestWorld"))), tes4);
    wrld.extend(group(&raw(31).to_le_bytes(), 1, &cell_g, tes4));
    bytes.extend(group(b"WRLD", 0, &wrld, tes4));
    plugins.push(Plugin::parse(&bytes, "Base.esm".into()).unwrap());

    if o.weap_override_deleted {
        let mut ph = vec![];
        ph.extend((if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
        ph.extend(1u32.to_le_bytes());
        ph.extend(0x800u32.to_le_bytes());
        let mut pb = rec(b"TES4", 0, 1, &sub(b"HEDR", &ph), tes4);
        pb.extend(group(b"WEAP", 0, &rec(b"WEAP", raw(11), 0x20, &[], tes4), tes4));
        plugins.push(Plugin::parse(&pb, "Del.esp".into()).unwrap());
    }

    let lo = LoadOrder::new(&plugins).unwrap();
    let schema_dir = fnv_esm::schema::schema_dir_for(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 {
            fnv_esm::HeaderFormat::Tes4
        } else {
            fnv_esm::HeaderFormat::Fallout
        },
    );
    let schema = Schema::load_dir(&schema_dir).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let mut refs = RefTable::build(&lo, &schema);
    let room = fid(30);
    let world_id = fid(31);
    refs.world_grid.entry(world_id).or_default().insert((0, 0), room);
    refs.cell_world.insert(room, world_id);
    let table = FunctionTable::builtin().unwrap();
    let fns: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let mut data = fnv_game::data::GameData::build(&lo, &schema, table, &fns, &refs);

    let mut entries = Vec::new();
    if o.add_wall {
        entries.push(Entry {
            id: fid(25),
            base: fid(15),
            pose: RefPose {
                form_id: fid(25).0,
                position: [540., 500., 50.],
                rotation: Iso::IDENTITY.rotation,
                scale: 1.,
            },
            door: None,
            speedtree: None,
            geometry: Some(fnv_phys::RefCollision {
                base_sig: Some(*b"STAT"),
                objects: vec![static_slab([4., 80., 100.])],
                water: vec![],
            }),
        });
    }
    let drops_cat = Arc::new(drops::Catalog::from_cache(vec![
        (fid(11), Some(Arc::new(weap_box(4.)))),
        (fid(12), Some(Arc::new(weap_box(4.)))),
    ]));
    let cell = Cell {
        space: Space::World(world_id.0),
        land: Some(((0, 0), vec![0.; 33 * 33])),
        water: o.water,
        entries,
        drops: Some(drops_cat),
    };
    let assets = Arc::new(Assets {
        cells: BTreeMap::from([(room, cell)]),
        grids: BTreeMap::new(),
        spaces: HashMap::new(),
        beds: Default::default(),
        creatures: BTreeMap::new(),
        unknown: BTreeMap::new(),
        diagnostics: BTreeMap::new(),
    });
    let case = Arc::new(Case {
        assets,
        body: |_, _| Some(Body::walker(140., 1.)),
        scene: Mutex::new(SceneCache::default()),
        spells: None,
        stair_cache: Default::default(),
    });
    data.headless_navigation = Some(case.clone());
    Built {
        data,
        forms,
        refs,
        case,
        room,
        npc1: fid(21),
        npc2: fid(22),
        _blocker: fid(23),
        weap1: fid(11),
        weap2: fid(12),
        g_add: fid(1),
        g_equip: fid(2),
        g_act: fid(3),
    }
}

fn cfg() -> GameConfig {
    GameConfig {
        package_interval: Some(10.0),
        headless_packages: true,
        ..GameConfig::default()
    }
}

fn put_fighting(g: &mut Game<'_>, npc: FormId) {
    assert!(g.start_combat(npc, FormId::PLAYER_REF), "start_combat must succeed");
    g.combat_blocks();
    assert!(g.fighting.contains(&npc), "npc must enter Game::fighting");
}

fn drop_settled(g: &mut Game<'_>, case: &Case, room: FormId, item: FormId, pos: Pos) -> FormId {
    let id = g.world.place(item, Some(room), pos, [0., 0., 0.], 1).unwrap();
    let s = g.world.get(id).unwrap();
    s.player_drop = true;
    s.dropped_by = None;
    let settled = case.settle(g, id).expect("settle drop");
    let s = g.world.get(id).unwrap();
    s.pos = settled.position;
    s.rot = settled.rotation;
    id
}

fn count_item(g: &Game<'_>, actor: FormId, item: FormId) -> i32 {
    g.world
        .peek(actor)
        .and_then(|s| s.inventory.as_ref())
        .map_or(0, |i| i.count(item))
}

fn equipped_weap(g: &Game<'_>, actor: FormId) -> Option<FormId> {
    g.held_weapon(actor).map(|(w, _)| w)
}

fn glob(g: &Game<'_>, id: FormId) -> f32 {
    g.world.global(id).unwrap_or(f32::NAN)
}

#[test]
fn c1_c2_c3_pickup_equip_events_rename_and_remap() {
    for opts in [
        SceneOpts::default(),
        SceneOpts {
            shift: 0x1100,
            prefix: true,
            rename: true,
            ..SceneOpts::default()
        },
    ] {
        let b = build_scene(opts);
        let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
        g.set_loaded(BTreeSet::from([b.room]));
        let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
        put_fighting(&mut g, b.npc1);
        let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [580., 500., 12.]);
        assert_eq!(b.case.hand_contact(&g, b.npc1, dropped), Some(true));

        g.tick();

        assert_eq!(count_item(&g, b.npc1, b.weap1), 1, "npc1 must pick up dropped weapon");
        assert!(!g.present(dropped), "world drop must be consumed once");
        assert_eq!(equipped_weap(&g, b.npc1), Some(b.weap1), "arm_by_style must equip it");
        assert_eq!(glob(&g, b.g_add), 1.0, "OnAdd must fire once");
        assert_eq!(glob(&g, b.g_equip), 1.0, "OnEquip must fire once");

        // Extra ticks must not duplicate events or fail.
        g.frames(10);
        assert_eq!(glob(&g, b.g_add), 1.0);
        assert_eq!(glob(&g, b.g_equip), 1.0);
        let added = g
            .events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::ItemAdded { to, item, .. } if to == b.npc1 && item == b.weap1))
            .count();
        assert_eq!(added, 1);
    }
}

#[test]
fn c4_overrides_on_activate_veto_on_add_consume_and_prevent_switch() {
    // 4a: OnActivate veto keeps weapon on the ground
    let b = build_scene(SceneOpts {
        weap_script: Some("begin OnActivate\n  set ActCnt to ActCnt + 1\nend\n"),
        ..SceneOpts::default()
    });
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [580., 500., 12.]);
    g.tick();
    assert_eq!(glob(&g, b.g_act), 1.0, "OnActivate must run");
    assert!(g.present(dropped), "vetoed OnActivate must leave drop present");
    assert_eq!(count_item(&g, b.npc1, b.weap1), 0);
    assert_eq!(equipped_weap(&g, b.npc1), None);

    // 4b: OnAdd consumes item -> no equip
    let b = build_scene(SceneOpts {
        weap_script: Some(
            "begin OnAdd\n  set AddCnt to AddCnt + 1\n  NpcRef1.RemoveItem WeapOne 1\nend\nbegin OnEquip\n  set EquipCnt to EquipCnt + 1\nend\n",
        ),
        ..SceneOpts::default()
    });
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [580., 500., 12.]);
    g.tick();
    assert!(!g.present(dropped));
    assert_eq!(glob(&g, b.g_add), 1.0);
    assert_eq!(glob(&g, b.g_equip), 0.0, "consumed weapon must not equip");
    assert_eq!(equipped_weap(&g, b.npc1), None);

    // 4c: SetPreventWeaponSwitch blocks pickup
    let b = build_scene(SceneOpts::default());
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    g.other.itr.kept.prevent_weapon_switch.insert(b.npc1);
    let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [580., 500., 12.]);
    g.tick();
    assert!(g.present(dropped));
    assert_eq!(count_item(&g, b.npc1, b.weap1), 0);

    // 4d: Winning override deletes weapon
    let b = build_scene(SceneOpts {
        weap_override_deleted: true,
        ..SceneOpts::default()
    });
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let dropped = g.world.place(b.weap1, Some(b.room), [580., 500., 5.], [0., 0., 0.], 1).unwrap();
    g.world.get(dropped).unwrap().player_drop = true;
    g.tick();
    assert_eq!(count_item(&g, b.npc1, b.weap1), 0);
}

#[test]
fn c5_blocked_wall_interposer_out_of_reach_owned_and_floating_fail_closed() {
    // 5a: Solid wall between actor and weapon
    let b = build_scene(SceneOpts {
        add_wall: true,
        ..SceneOpts::default()
    });
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [580., 500., 12.]);
    assert_eq!(b.case.hand_contact(&g, b.npc1, dropped), Some(false));
    g.tick();
    assert!(g.present(dropped));

    // 5b: Interposing living NPC blocks hand ray
    let b = build_scene(SceneOpts {
        add_blocker_npc: true,
        ..SceneOpts::default()
    });
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [580., 500., 12.]);
    g.tick();
    assert!(g.present(dropped), "interposing NPC must block grab");
    assert_eq!(count_item(&g, b.npc1, b.weap1), 0);

    // 5c: Out of reach (beyond iActivatePickLength)
    let b = build_scene(SceneOpts {
        pick_length: 60,
        ..SceneOpts::default()
    });
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [620., 500., 12.]);
    g.tick();
    assert!(g.present(dropped));

    // 5d: Owned by someone else (fail closed)
    let b = build_scene(SceneOpts::default());
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [580., 500., 12.]);
    g.world.get(dropped).unwrap().extra.owner = Some(FormId::PLAYER_BASE);
    g.tick();
    assert!(g.present(dropped), "player-owned drop must not be taken");

    // 5e: Unsupported floating drop (not settled onto ground)
    let b = build_scene(SceneOpts::default());
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let floating = g.world.place(b.weap1, Some(b.room), [580., 500., 90.], [0., 0., 0.], 1).unwrap();
    g.world.get(floating).unwrap().player_drop = true;
    g.tick();
    assert!(g.present(floating), "floating unsupported drop must not be grabbed");
}

#[test]
fn c6_two_actor_contest_best_rank_and_isolation_controls() {
    // 6a: Two fighting unarmed NPCs contest one weapon -> exactly one winner
    let b = build_scene(SceneOpts {
        add_npc2: true,
        ..SceneOpts::default()
    });
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    put_fighting(&mut g, b.npc2);
    let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [580., 500., 12.]);
    g.tick();
    assert!(!g.present(dropped));
    let total = count_item(&g, b.npc1, b.weap1) + count_item(&g, b.npc2, b.weap1);
    assert_eq!(total, 1, "exactly one actor must claim the weapon");
    assert_eq!(glob(&g, b.g_add), 1.0);
    assert_eq!(glob(&g, b.g_equip), 1.0);

    // 6b: Chooses higher-damage melee weapon (weap2 > weap1)
    let b = build_scene(SceneOpts::default());
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let d1 = drop_settled(&mut g, &b.case, b.room, b.weap1, [560., 480., 12.]);
    let d2 = drop_settled(&mut g, &b.case, b.room, b.weap2, [580., 520., 12.]);
    g.tick();
    assert!(g.present(d1), "lower-damage weapon left alone");
    assert!(!g.present(d2), "higher-damage weapon claimed");
    assert_eq!(equipped_weap(&g, b.npc1), Some(b.weap2));

    // 6c: Non-combat NPC, better-carried weapon, headless_packages=false, and FNV isolation
    let b = build_scene(SceneOpts::default());
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [580., 500., 12.]);
    g.tick(); // not in combat
    assert!(g.present(dropped));

    put_fighting(&mut g, b.npc1);
    let _ = g.world.add_item(b.npc1, b.weap2, 1);
    g.tick(); // already carries usable weapon
    assert!(g.present(dropped));

    let b = build_scene(SceneOpts::default());
    let mut g = Game::new(
        &b.data,
        World::new(&b.forms, &b.refs, SimConfig::default()),
        GameConfig {
            headless_packages: false,
            ..cfg()
        },
    );
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [580., 500., 12.]);
    g.tick();
    assert!(g.present(dropped), "headless_packages=false must not pick up");

    let b = build_scene(SceneOpts {
        tes4: false,
        ..SceneOpts::default()
    });
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let dropped = g.world.place(b.weap1, Some(b.room), [580., 500., 5.], [0., 0., 0.], 1).unwrap();
    g.world.get(dropped).unwrap().player_drop = true;
    g.tick();
    assert!(g.present(dropped), "non-TES4 must remain untouched");
}

#[test]
fn c7_cold_saveload_before_and_after_pickup_equip() {
    let b = build_scene(SceneOpts::default());
    let mut g = Game::new(&b.data, World::new(&b.forms, &b.refs, SimConfig::default()), cfg());
    g.set_loaded(BTreeSet::from([b.room]));
    let _ = g.set_actor_place(FormId::PLAYER_REF, Some(b.room), [380., 500., 0.], 0.);
    put_fighting(&mut g, b.npc1);
    let dropped = drop_settled(&mut g, &b.case, b.room, b.weap1, [580., 500., 12.]);

    // Cold SaveLoad BEFORE pickup
    let snap1: GameSnapshot = serde_json::from_slice(&serde_json::to_vec(&g.snapshot()).unwrap()).unwrap();
    let w1 = World::restore(&b.forms, &b.refs, &snap1.sim).unwrap();
    let mut g = Game::restore(&b.data, w1, cfg(), &snap1).unwrap();
    g.tick();
    assert!(!g.present(dropped));
    assert_eq!(count_item(&g, b.npc1, b.weap1), 1);
    assert_eq!(equipped_weap(&g, b.npc1), Some(b.weap1));
    assert_eq!(glob(&g, b.g_add), 1.0);
    assert_eq!(glob(&g, b.g_equip), 1.0);

    // Cold SaveLoad AFTER pickup & equip
    let snap2: GameSnapshot = serde_json::from_slice(&serde_json::to_vec(&g.snapshot()).unwrap()).unwrap();
    let w2 = World::restore(&b.forms, &b.refs, &snap2.sim).unwrap();
    let mut g2 = Game::restore(&b.data, w2, cfg(), &snap2).unwrap();
    g2.frames(10);
    assert_eq!(count_item(&g2, b.npc1, b.weap1), 1);
    assert_eq!(equipped_weap(&g2, b.npc1), Some(b.weap1));
    assert_eq!(glob(&g2, b.g_add), 1.0);
    assert_eq!(glob(&g2, b.g_equip), 1.0);
}
