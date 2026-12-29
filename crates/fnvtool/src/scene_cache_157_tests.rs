use super::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::{
    ai::headless::DropGeometry,
    data::GameData,
    game::{Game, GameConfig},
};
use fnv_phys::HitVolume;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

fn sample_stamp(id: u32, pos: Pos) -> Stamp {
    Stamp {
        dropped: None,
        id: FormId(id),
        pos,
        rot: [0.0, 0.0, 0.0],
        scale: 1.0,
        open: false,
    }
}

fn empty_world(z: f32) -> PhysWorld {
    let mut w = PhysWorld::new(Default::default());
    w.add_terrain((0, 0), &vec![z; 33 * 33]);
    w.update_queries();
    w
}

fn exact_lookup<'a>(
    cache: &'a mut SceneCache,
    epoch: u64,
    cells: Vec<(FormId, Vec<Stamp>)>,
    build: impl FnOnce(&[(FormId, Vec<Stamp>)]) -> Option<PhysWorld>,
) -> Option<&'a mut WalkingScene> {
    cache.get_or_insert(epoch, cells, |s, want| s.epoch == epoch && s.cells == want, build)
}

#[test]
fn lru_keeps_multi_and_single_cell_scenes_hot_without_rebuilds() {
    let mut cache = SceneCache::default();
    let a = (FormId(0x100), vec![sample_stamp(1, [10., 20., 0.])]);
    let b = (FormId(0x200), vec![sample_stamp(2, [30., 40., 0.])]);
    let c = (FormId(0x300), vec![sample_stamp(3, [50., 60., 0.])]);

    let k_ab = vec![a.clone(), b.clone()];
    let k_a = vec![a];
    let k_b = vec![b];
    let k_c = vec![c];

    for (i, k) in [k_ab.clone(), k_a.clone(), k_b.clone(), k_c.clone()].into_iter().enumerate() {
        assert!(exact_lookup(&mut cache, 1, k, |_| Some(empty_world(i as f32 * 10.))).is_some());
    }
    assert_eq!(cache.builds, 4);
    assert_eq!(cache.entries.len(), 4);

    // Alternating lookups across [A,B], [A], [B], [C] (including snapshot cloning like first_hit_from)
    // must all hit cache with zero rebuilds and leave cached physics uncontaminated.
    for _ in 0..8 {
        let _ = exact_lookup(&mut cache, 1, k_ab.clone(), |_| panic!("unexpected [A,B] rebuild")).unwrap();
        let mut snap = exact_lookup(&mut cache, 1, k_a.clone(), |_| panic!("unexpected [A] rebuild"))
            .unwrap()
            .physics
            .snapshot();
        snap.set_actor_volume(
            99,
            HitVolume {
                feet: [100., 100., 0.],
                radius: 20.,
                height: 128.,
                dead: false,
            },
        );
        let _ = exact_lookup(&mut cache, 1, k_b.clone(), |_| panic!("unexpected [B] rebuild")).unwrap();
        let _ = exact_lookup(&mut cache, 1, k_c.clone(), |_| panic!("unexpected [C] rebuild")).unwrap();
    }
    assert_eq!(cache.builds, 4);
}

#[test]
fn stamp_changes_epoch_bump_and_clear_invalidate_entries() {
    let mut cache = SceneCache::default();
    let base = vec![(FormId(0x100), vec![sample_stamp(1, [0., 0., 0.])])];
    let _ = exact_lookup(&mut cache, 1, base.clone(), |_| Some(empty_world(0.))).unwrap();
    assert_eq!(cache.builds, 1);

    // Position change
    let mut moved = base.clone();
    moved[0].1[0].pos[0] = 1.0;
    let _ = exact_lookup(&mut cache, 1, moved, |_| Some(empty_world(0.))).unwrap();
    assert_eq!(cache.builds, 2);

    // Rotation change
    let mut rotated = base.clone();
    rotated[0].1[0].rot[2] = 0.25;
    let _ = exact_lookup(&mut cache, 1, rotated, |_| Some(empty_world(0.))).unwrap();
    assert_eq!(cache.builds, 3);

    // Scale change
    let mut scaled = base.clone();
    scaled[0].1[0].scale = 1.5;
    let _ = exact_lookup(&mut cache, 1, scaled, |_| Some(empty_world(0.))).unwrap();
    assert_eq!(cache.builds, 4);

    // Door open state change
    let mut opened = base.clone();
    opened[0].1[0].open = true;
    let _ = exact_lookup(&mut cache, 1, opened, |_| Some(empty_world(0.))).unwrap();
    assert_eq!(cache.builds, 5);

    // Presence epoch bump
    let _ = exact_lookup(&mut cache, 2, base.clone(), |_| Some(empty_world(0.))).unwrap();
    assert_eq!(cache.builds, 6);

    // Explicit clear (used by DropGeometry::invalidate)
    cache.clear();
    assert!(cache.entries.is_empty());
    let _ = exact_lookup(&mut cache, 2, base, |_| Some(empty_world(0.))).unwrap();
    assert_eq!(cache.builds, 7);
}

#[test]
fn lru_capacity_cap_evicts_least_recently_used_entry() {
    let mut cache = SceneCache::default();
    let key = |i: u32| vec![(FormId(0x1000 + i), vec![sample_stamp(i, [i as f32, 0., 0.])])];

    for i in 1..=(SCENE_CACHE_CAP as u32) {
        let _ = exact_lookup(&mut cache, 1, key(i), |_| Some(empty_world(0.))).unwrap();
    }
    assert_eq!(cache.builds, SCENE_CACHE_CAP);
    assert_eq!(cache.entries.len(), SCENE_CACHE_CAP);

    // Promote key(1) to MRU so key(2) becomes the LRU victim.
    let _ = exact_lookup(&mut cache, 1, key(1), |_| panic!("key(1) should hit cache")).unwrap();
    assert_eq!(cache.builds, SCENE_CACHE_CAP);

    // Insert key(9): evicts key(2), keeps key(1).
    let _ = exact_lookup(&mut cache, 1, key(SCENE_CACHE_CAP as u32 + 1), |_| Some(empty_world(0.))).unwrap();
    assert_eq!(cache.builds, SCENE_CACHE_CAP + 1);
    assert_eq!(cache.entries.len(), SCENE_CACHE_CAP);

    // key(1) still hits; key(2) was evicted and rebuilds.
    let _ = exact_lookup(&mut cache, 1, key(1), |_| panic!("key(1) must remain cached")).unwrap();
    assert_eq!(cache.builds, SCENE_CACHE_CAP + 1);
    let _ = exact_lookup(&mut cache, 1, key(2), |_| Some(empty_world(0.))).unwrap();
    assert_eq!(cache.builds, SCENE_CACHE_CAP + 2);
    assert_eq!(cache.entries.len(), SCENE_CACHE_CAP);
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
    [p[0], p[1], p[2], 0., 0., 0.].iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn cell_with_land(grid: (i32, i32), z: f32) -> Cell {
    Cell {
        space: Space::World(0xA100),
        land: Some((grid, vec![z; 33 * 33])),
        water: None,
        entries: vec![],
        drops: None,
    }
}

#[test]
fn case_queries_reuse_cache_match_uncached_and_invalidate_clears_all() {
    use fnv_game::ai::headless::Surface;

    let mut out = rec(
        b"TES4",
        0,
        1,
        &sub(b"HEDR", &[1f32.to_le_bytes(), 6u32.to_le_bytes(), 0xA000u32.to_le_bytes()].concat()),
    );
    let mut npc = sub(b"EDID", b"TestNpc\0");
    npc.extend(sub(b"ACBS", &[0u8; 16]));
    npc.extend(sub(b"DATA", &[5u8; 33]));
    out.extend(grp(b"NPC_", 0, &rec(b"NPC_", 0xA101, 0, &npc)));

    let ws_refs_a = rec(b"ACHR", 0xA120, 0, &[sub(b"NAME", &0xA101u32.to_le_bytes()), sub(b"DATA", &pos_bytes([2048., 2048., 0.]))].concat());
    let ws_refs_b = rec(b"ACHR", 0xA121, 0, &[sub(b"NAME", &0xA101u32.to_le_bytes()), sub(b"DATA", &pos_bytes([2048., 6144., 0.]))].concat());
    let cell_a_rec = [
        rec(b"CELL", 0xA110, 0, &[sub(b"DATA", &[0]), sub(b"XCLC", &[0i32.to_le_bytes(), 0i32.to_le_bytes()].concat())].concat()),
        grp(&0xA110u32.to_le_bytes(), 6, &grp(&0xA110u32.to_le_bytes(), 9, &ws_refs_a)),
    ]
    .concat();
    let cell_b_rec = [
        rec(b"CELL", 0xA111, 0, &[sub(b"DATA", &[0]), sub(b"XCLC", &[0i32.to_le_bytes(), 1i32.to_le_bytes()].concat())].concat()),
        grp(&0xA111u32.to_le_bytes(), 6, &grp(&0xA111u32.to_le_bytes(), 9, &ws_refs_b)),
    ]
    .concat();
    let wrld = [
        rec(b"WRLD", 0xA100, 0, &sub(b"EDID", b"TestWorld\0")),
        grp(
            &0xA100u32.to_le_bytes(),
            1,
            &grp(&0i32.to_le_bytes(), 4, &grp(&0i32.to_le_bytes(), 5, &[cell_a_rec, cell_b_rec].concat())),
        ),
    ]
    .concat();
    out.extend(grp(b"WRLD", 0, &wrld));

    let plugin = Plugin::parse(&out, "TestCache.esm".into()).unwrap();
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = Schema::load_dir(&schema_dir).unwrap();
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = fnv_script::FunctionTable::builtin().unwrap();
    let j: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &j, &refs);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.new_game();
    g.set_loaded([FormId(0xA110), FormId(0xA111)].into_iter().collect());

    let mut cells = BTreeMap::new();
    cells.insert(FormId(0xA110), cell_with_land((0, 0), 0.0));
    cells.insert(FormId(0xA111), cell_with_land((0, 1), 0.0));
    let case = Case {
        assets: Arc::new(Assets {
            cells,
            grids: BTreeMap::new(),
            spaces: HashMap::new(),
            beds: Default::default(),
            creatures: BTreeMap::new(),
            unknown: BTreeMap::new(),
            diagnostics: BTreeMap::new(),
        }),
        body: |_, _| Some(Body::walker(128., 1.)),
        spells: None,
        scene: Mutex::new(SceneCache::default()),
        stair_cache: Mutex::new(StairCache::default()),
    };

    // Uncached ground truth for both cells.
    let mut ua = case.assets.cells[&FormId(0xA110)].build(&[]).unwrap();
    let mut ub = case.assets.cells[&FormId(0xA111)].build(&[]).unwrap();
    let body = Body::walker(128., 1.);
    let exp_a = clear(&mut ua, [2048., 2048., 0.], [2048., 2048., 0.], body, None);
    let exp_b = clear(&mut ub, [2048., 6144., 0.], [2048., 6144., 0.], body, None);
    let filter = Filter {
        exclude_layers: layers::character_ignores(),
        ..Default::default()
    };
    let exp_sa = ua
        .queries()
        .ray([2048., 2048., 2.0], [0.0, 0.0, -1.0], 65_536.0, &filter)
        .map(|h| h.point[2])
        .unwrap();
    let exp_sb = ub
        .queries()
        .ray([2048., 6144., 2.0], [0.0, 0.0, -1.0], 65_536.0, &filter)
        .map(|h| h.point[2])
        .unwrap();

    // Interleave surface_below + covered_segment (single-cell & 2-cell seam) + first_hit_from.
    let s1 = case.surface_below(&g, FormId(0xA120), FormId(0xA110), [2048., 2048., 0.]);
    let s2 = case.surface_below(&g, FormId(0xA121), FormId(0xA111), [2048., 6144., 0.]);
    let w1 = case.covered_segment(&g, FormId(0xA120), FormId(0xA110), [2048., 2048., 0.], [2048., 2048., 0.]);
    let w2 = case.covered_segment(&g, FormId(0xA121), FormId(0xA111), [2048., 6144., 0.], [2048., 6144., 0.]);
    let ws = case.covered_segment(&g, FormId(0xA120), FormId(0xA110), [2048., 4090., 0.], [2048., 4102., 0.]);
    let h1 = case.first_hit_from(&g, FormId(0xA120), FormId(0xA120), FormId(0xA110), [2048., 2048., 0.]);
    let builds_after_warm = case.scene.lock().unwrap().builds;
    assert_eq!(builds_after_warm, 3);

    assert_eq!(s1, Surface::Solid { z: exp_sa });
    assert_eq!(s2, Surface::Solid { z: exp_sb });
    assert_eq!(w1, Some(exp_a));
    assert_eq!(w2, Some(exp_b));
    assert_eq!(ws, Some(true));
    assert!(h1.is_some());

    // Repeat the full alternating cycle: zero extra builds.
    for _ in 0..5 {
        assert_eq!(case.surface_below(&g, FormId(0xA120), FormId(0xA110), [2048., 2048., 0.]), s1);
        assert_eq!(case.surface_below(&g, FormId(0xA121), FormId(0xA111), [2048., 6144., 0.]), s2);
        assert_eq!(case.covered_segment(&g, FormId(0xA120), FormId(0xA110), [2048., 2048., 0.], [2048., 2048., 0.]), w1);
        assert_eq!(case.covered_segment(&g, FormId(0xA121), FormId(0xA111), [2048., 6144., 0.], [2048., 6144., 0.]), w2);
        assert_eq!(case.covered_segment(&g, FormId(0xA120), FormId(0xA110), [2048., 4090., 0.], [2048., 4102., 0.]), ws);
        assert_eq!(case.first_hit_from(&g, FormId(0xA120), FormId(0xA120), FormId(0xA110), [2048., 2048., 0.]), h1);
    }
    assert_eq!(case.scene.lock().unwrap().builds, builds_after_warm);

    // DropGeometry::invalidate clears all cached scenes.
    DropGeometry::invalidate(&case);
    assert!(case.scene.lock().unwrap().entries.is_empty());
    let _ = case.surface_below(&g, FormId(0xA120), FormId(0xA110), [2048., 2048., 0.]);
    assert_eq!(case.scene.lock().unwrap().builds, builds_after_warm + 1);
}
