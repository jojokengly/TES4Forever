use super::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::{
    data::GameData,
    game::{Game, GameConfig},
};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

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

fn grp(k: &[u8; 4], kind: u32, v: &[u8]) -> Vec<u8> {
    [
        b"GRUP".as_slice(),
        &((v.len() + 20) as u32).to_le_bytes(),
        k,
        &kind.to_le_bytes(),
        &[0; 4],
        v,
    ]
    .concat()
}

fn pos_bytes(p: Pos) -> Vec<u8> {
    [p[0], p[1], p[2], 0.0, 0.0, 0.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect()
}

fn tes4_world_plugin(include_blocker: bool) -> Plugin {
    let mut out = rec(
        b"TES4",
        0,
        1,
        &sub(
            b"HEDR",
            &[1f32.to_le_bytes(), 8u32.to_le_bytes(), 0x9000u32.to_le_bytes()].concat(),
        ),
    );
    out.extend(grp(
        b"STAT",
        0,
        &rec(b"STAT", 0x9100, 0, &sub(b"EDID", b"BlockerStat\0")),
    ));
    let mut npc_body = sub(b"EDID", b"WalkerNpc\0");
    npc_body.extend(sub(b"ACBS", &[0u8; 16]));
    npc_body.extend(sub(b"DATA", &[5u8; 33]));
    out.extend(grp(b"NPC_", 0, &rec(b"NPC_", 0x9101, 0, &npc_body)));

    // Loaded interior cell 0x9110 containing actor 0x9120.
    let int_refs = rec(
        b"ACHR",
        0x9120,
        0,
        &[sub(b"NAME", &0x9101u32.to_le_bytes()), sub(b"DATA", &pos_bytes([0., 0., 0.]))].concat(),
    );
    let int_cell = [
        rec(b"CELL", 0x9110, 0, &[sub(b"EDID", b"IntRoom\0"), sub(b"DATA", &[1])].concat()),
        grp(&0x9110u32.to_le_bytes(), 6, &grp(&0x9110u32.to_le_bytes(), 8, &int_refs)),
    ]
    .concat();
    out.extend(grp(b"CELL", 0, &int_cell));

    // Unloaded exterior worldspace 0x9130, cell 0x9131 at grid (0, 0).
    let mut ext_refs = vec![];
    // Optional second NPC placed in exterior cell 0x9131 for actor-volume overlap check.
    ext_refs.extend(rec(
        b"ACHR",
        0x9121,
        0,
        &[sub(b"NAME", &0x9101u32.to_le_bytes()), sub(b"DATA", &pos_bytes([2500., 2500., 0.]))].concat(),
    ));
    if include_blocker {
        ext_refs.extend(rec(
            b"REFR",
            0x9122,
            0,
            &[sub(b"NAME", &0x9100u32.to_le_bytes()), sub(b"DATA", &pos_bytes([2048., 2048., 0.]))].concat(),
        ));
    }
    let ext_cell = [
        rec(
            b"CELL",
            0x9131,
            0,
            &[
                sub(b"EDID", b"ExtZero\0"),
                sub(b"DATA", &[0]),
                sub(b"XCLC", &[0i32.to_le_bytes(), 0i32.to_le_bytes()].concat()),
            ]
            .concat(),
        ),
        grp(
            &0x9131u32.to_le_bytes(),
            6,
            &grp(&0x9131u32.to_le_bytes(), 9, &ext_refs),
        ),
    ]
    .concat();
    let wrld = [
        rec(b"WRLD", 0x9130, 0, &sub(b"EDID", b"TestWorld\0")),
        grp(
            &0x9130u32.to_le_bytes(),
            1,
            &grp(&0i32.to_le_bytes(), 4, &grp(&0i32.to_le_bytes(), 5, &ext_cell)),
        ),
    ]
    .concat();
    out.extend(grp(b"WRLD", 0, &wrld));
    Plugin::parse(&out, "ExtLanding154A.esm".into()).unwrap()
}

fn make_case(has_land: bool, water: Option<f32>) -> Arc<Assets> {
    let mut cells = BTreeMap::new();
    let land = has_land.then(|| ((0, 0), vec![0.0f32; 33 * 33]));
    cells.insert(
        FormId(0x9131),
        Cell {
            drops: None,
            space: Space::World(0x9130),
            land,
            water,
            entries: vec![],
        },
    );
    Arc::new(Assets {
        beds: beds::Catalog::default(),
        grids: BTreeMap::new(),
        cells,
        spaces: HashMap::new(),
        creatures: BTreeMap::new(),
        unknown: BTreeMap::new(),
        diagnostics: BTreeMap::new(),
    })
}

fn walker_body(_: &Game<'_>, _: FormId) -> Option<Body> {
    Some(Body::walker(140.0, 1.0))
}

#[test]
fn remote_exterior_landing_154a_bit_identical_loaded_cells_and_negatives() {
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(schemas.join("oblivion")).unwrap();
    let actor = FormId(0x9120);
    let ext_cell = FormId(0x9131);
    let int_cell = FormId(0x9110);
    let feet = [2048.0, 2048.0, 0.0];

    let p_clean = [tes4_world_plugin(false)];
    let p_block = [tes4_world_plugin(true)];
    let build_game = |plugins: &[Plugin]| {
        let lo = LoadOrder::new(plugins).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let data = GameData::build(
            &lo,
            &schema,
            fnv_script::FunctionTable::builtin().unwrap(),
            &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
            &refs,
        );
        (data, forms, refs)
    };

    // 1. Clear unloaded exterior landing returns Some(true) and leaves loaded_cells bit-identical.
    let (data, forms, refs) = build_game(&p_clean);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.set_loaded([int_cell].into_iter().collect());
    let before = g.loaded_cells.clone();
    let case = Case {
        assets: make_case(true, None),
        body: walker_body,
        spells: None,
        scene: Mutex::new(SceneCache::default()),
        stair_cache: Mutex::new(StairCache::default()),
    };
    assert_eq!(case.remote_exterior_landing(&g, actor, ext_cell, feet), Some(true));
    assert!(case.remote_landing_clear(&g, actor, ext_cell, feet));
    assert_eq!(g.loaded_cells, before, "remote_exterior_landing must never mutate loaded_cells");
    // remote_segment_clear MUST remain strictly interior-only (#129B B2 invariant).
    assert!(!case.remote_segment_clear(&g, actor, ext_cell, feet, feet));

    // 2. Overlapping actor volume at landing refuses cleanly (Some(false)).
    assert_eq!(case.remote_exterior_landing(&g, actor, ext_cell, [2500.0, 2500.0, 0.0]), Some(false));
    assert!(!case.remote_landing_clear(&g, actor, ext_cell, [2500.0, 2500.0, 0.0]));

    // 3. Non-finite feet refused (None).
    assert_eq!(case.remote_exterior_landing(&g, actor, ext_cell, [f32::NAN, 2048.0, 0.0]), None);

    // 4. Missing neighbor cell inside envelope at cell border refuses (None).
    assert_eq!(case.remote_exterior_landing(&g, actor, ext_cell, [0.5, 2048.0, 0.0]), None);

    // 5. Missing LAND refuses (None).
    let no_land = Case {
        assets: make_case(false, None),
        body: walker_body,
        spells: None,
        scene: Mutex::new(SceneCache::default()),
        stair_cache: Mutex::new(StairCache::default()),
    };
    assert_eq!(no_land.remote_exterior_landing(&g, actor, ext_cell, feet), None);

    // 6. Non-finite water refuses (None).
    let bad_water = Case {
        assets: make_case(true, Some(f32::INFINITY)),
        body: walker_body,
        spells: None,
        scene: Mutex::new(SceneCache::default()),
        stair_cache: Mutex::new(StairCache::default()),
    };
    assert_eq!(bad_water.remote_exterior_landing(&g, actor, ext_cell, feet), None);

    // 7. Loaded exterior cell refuses (None).
    g.set_loaded([int_cell, ext_cell].into_iter().collect());
    assert_eq!(case.remote_exterior_landing(&g, actor, ext_cell, feet), None);

    // 8. Unaccounted static blocker ref in exterior cell refuses (None).
    let (data_b, forms_b, refs_b) = build_game(&p_block);
    let mut gb = Game::new(&data_b, World::new(&forms_b, &refs_b, SimConfig::default()), GameConfig::default());
    gb.set_loaded([int_cell].into_iter().collect());
    assert_eq!(case.remote_exterior_landing(&gb, actor, ext_cell, feet), None);
}
