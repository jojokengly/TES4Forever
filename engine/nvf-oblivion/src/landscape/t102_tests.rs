use super::*;
use std::path::Path;

#[test]
fn installed_mountain_coverage_and_vwd() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = Path::new(&root).join("Data");
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let plugins = [fnv_esm::Plugin::open(&data.join("Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let schema = fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let child = index.world_by_name("BrumaWorld").unwrap();
    let parent = index.world_by_name("Tamriel").unwrap();
    assert_eq!(index.lod_world(child.form_id), parent.form_id);
    let vfs = fnv_vfs::Vfs::open_base_archives(&data);
    let nif = fnv_nif::Schema::load_dir(&schemas.join("nif")).unwrap();
    let origins = lod_tile_origins(parent.form_id, parent.grid.keys().copied(), &vfs);
    assert!(origins.contains(&(0, 32)));
    let tile = lod_tile_mesh(parent.form_id, 0, 32);
    let bytes = vfs.read(&tile).unwrap().unwrap();
    let file = fnv_nif::NifFile::parse(&bytes, Some(&nif)).unwrap();
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &nif);
    let objects = fnv_nif::scene::scene_objects(&file, &dec);
    let root = objects.iter().find(|o| o.parent.is_none()).unwrap();
    let span = 32.0 * fnv_world::CELL_SIZE;
    assert_eq!(&root.transform.translation[..2], &[0., span]);
    let mut vertices = 0;
    for (i, block) in dec.blocks.iter().enumerate() {
        if !dec.is_a(i, "NiTriBasedGeomData") {
            continue;
        }
        let mesh = fnv_nif::scene::mesh_data(block.as_ref().unwrap());
        vertices += mesh.positions.len();
        assert!(!mesh.triangles.is_empty());
        let (lo, hi) = mesh
            .positions
            .iter()
            .fold(([f32::MAX; 3], [f32::MIN; 3]), |(a, b), p| {
                (
                    std::array::from_fn(|k| a[k].min(p[k])),
                    std::array::from_fn(|k| b[k].max(p[k])),
                )
            });
        assert_eq!(&lo[..2], &[0., 0.]);
        assert_eq!(&hi[..2], &[span, span]);
        eprintln!("tile bounds {lo:?} {hi:?}");
    }
    assert!(vertices > 0);
    let mut steep = 0;
    let mut vwd = 0;
    let mut fallback = 0;
    let mut inherited = 0;
    let mut local = 0;
    for (&(x, y), id) in &parent.grid {
        // Test both the city itself (parent stand-ins must be excluded)
        // and the surrounding horizon visible from its centre.
        let distance = ((x - 6) as f32).hypot((y - 35) as f32) * fnv_world::CELL_SIZE;
        if distance >= 125_000.0 {
            continue;
        }
        let cell = &index.cells[id];
        if let Some(h) = cell
            .land
            .filter(|_| (-5..=12).contains(&x) && (30..=44).contains(&y))
            .and_then(|id| {
                fnv_world::land::load_land(&lo, &schema, id, fnv_world::land::LandParts::HEIGHTS)
            })
            .and_then(|l| l.heights)
        {
            for row in h.chunks_exact(33) {
                steep += row
                    .windows(2)
                    .filter(|w| (w[1] - w[0]).abs() > 128.)
                    .count();
            }
        }
        for &r in &cell.refs {
            let Some((_, rec)) = lo.winner(r) else {
                continue;
            };
            if &rec.header.sig != b"REFR" || rec.header.flags & 0x8000 == 0 {
                continue;
            }
            let Some(base) = index
                .placement(&lo, &schema, r)
                .and_then(|p| p.base)
                .and_then(|b| fnv_world::placed::base_object(&lo, &schema, b))
            else {
                continue;
            };
            if &base.sig != b"STAT" {
                continue;
            }
            let Some(raw) = base.model_path() else {
                continue;
            };
            if !vfs.exists(&raw) {
                continue;
            }
            let selected =
                distant_model(raw.clone(), true, true, 8, 0., 1., |path| vfs.exists(path)).unwrap();
            assert!(vfs.exists(&selected));
            if inherited_lod_grid(
                Some(index.lod_world(child.form_id)),
                child.grid.contains_key(&(x, y)),
            )
            .is_some()
            {
                inherited += 1;
            } else {
                local += 1;
            }
            vwd += 1;
            if !far_mesh(&raw).is_some_and(|p| vfs.exists(&p)) {
                fallback += 1;
            }
        }
    }
    eprintln!("steep={steep}, VWD={vwd}, no far={fallback}");
    assert!(steep > 0 && local > 0 && inherited > 0);
    eprintln!("eligible parent VWD={inherited}");
}

#[test]
fn t102_sparse_height_slots_and_outgoing_handoff() {
    let mut present = [false; 16];
    assert_eq!(generated_mask(present.into_iter()), 0);
    present[0] = true;
    present[3] = true;
    present[15] = true;
    let mask = generated_mask(present.into_iter());
    let origin = (-2, 30);
    assert_eq!(
        generated_cells(origin, mask).collect::<Vec<_>>(),
        [(-2, 30), (1, 30), (1, 33)]
    );
    let mut full = std::collections::HashSet::new();
    assert!(!tile_restored(
        origin,
        mask,
        (-32, 0),
        true,
        &[(-2, 30)],
        &full
    ));
    assert!(!tile_restored(origin, mask, (-32, 0), false, &[], &full));
    assert!(tile_restored(origin, mask, (-32, 0), true, &[], &full));
    full.insert((-2, 30));
    assert!(tile_restored(
        origin,
        mask,
        (-32, 0),
        false,
        &[(-2, 30)],
        &full
    ));
    assert!(!tile_restored(
        origin,
        mask,
        (0, 32),
        true,
        &[(1, 33)],
        &full
    ));
    assert!(tile_restored(origin, mask, (0, 0), true, &[(1, 33)], &full));
}

#[test]
fn t102_vwd_availability_override_and_distance_bands() {
    let select = |raw: &str, vwd, stat, d, assets: &[&str]| {
        distant_model(raw.into(), vwd, stat, d, 200., 1., |p| assets.contains(&p))
    };
    let both = ["tower.nif", "tower_far.nif"];
    assert_eq!(
        select(both[0], true, true, 8, &both).as_deref(),
        Some(both[1])
    );
    assert_eq!(
        select(both[0], true, true, 8, &both[..1]).as_deref(),
        Some(both[0])
    );
    assert_eq!(select("other.nif", true, true, 8, &both), None);
    assert_eq!(
        select("other.nif", true, true, 8, &["other.nif"]).as_deref(),
        Some("other.nif")
    );
    assert_eq!(select(both[0], false, true, 8, &both), None);
    assert_eq!(select(both[0], true, false, 8, &both[..1]), None);
    assert_eq!(select(both[0], false, true, 4, &both), None);
    assert_eq!(
        select(both[0], false, true, 3, &both).as_deref(),
        Some(both[0])
    );
    assert_eq!(distant_band(2), distant_band(3));
    for d in 3..=5 {
        assert_ne!(distant_band(d), distant_band(d + 1));
    }
    assert_eq!(inherited_lod_grid(Some(77), true), None);
    assert_eq!(inherited_lod_grid(None, false), None);
    assert_eq!(inherited_lod_grid(Some(91), false), Some(91));
}

#[test]
fn t102_sparse_and_remapped_tile_origins() {
    let dir = std::env::temp_dir().join(format!("land-tiles-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let folder = dir.join("meshes/landscape/lod");
    std::fs::create_dir_all(&folder).unwrap();
    let names = [
        "711.-128.32.32.nif",
        "711.160.00.32.nif",
        "711.00.15.32.nif",
        "712.00.00.32.nif",
    ];
    for name in names {
        std::fs::write(folder.join(name), []).unwrap();
    }
    let vfs = fnv_vfs::Vfs::open(&dir, &[]).unwrap();
    let origins = lod_tile_origins(711, [(-127, 33), (0, 0), (-128, 32)].into_iter(), &vfs);
    assert_eq!(origins, [(-128, 32), (160, 0)]);
    assert!(lod_tile_origins(713, [(0, 0)].into_iter(), &vfs).is_empty());
    drop(vfs);
    for name in names {
        std::fs::remove_file(folder.join(name)).unwrap();
    }
    for sub in ["meshes/landscape/lod", "meshes/landscape", "meshes", ""] {
        std::fs::remove_dir(dir.join(sub)).unwrap();
    }
}

#[test]
fn t131_c2_m3_distant_queue_handles_slow_cap_cache_eviction_full_churn_teleport_and_clear() {
    use std::collections::{HashMap, HashSet};
    use std::sync::Arc;

    // Simulated worker-pool + evicting ModelCache + drawn entity map: every model has a
    // completion frame (`ready_at`), and `evict_unpinned()` drops any cached `Arc<String>`
    // whose `Arc::strong_count == 1` (mirroring `nvf_assets::ModelCache::release`!).
    struct MockHost {
        frame: usize,
        ready_at: HashMap<String, usize>,
        cache: HashMap<String, Arc<String>>,
        fetches: HashMap<String, usize>,
        drawn_live: HashMap<(i32, i32), (i32, Vec<String>)>,
        horizon_calls: usize,
        allow_horizon: bool,
        tp_mode: bool,
        single_key_mode: bool,
    }
    impl MockHost {
        fn new() -> Self {
            Self {
                frame: 0,
                ready_at: HashMap::new(),
                cache: HashMap::new(),
                fetches: HashMap::new(),
                drawn_live: HashMap::new(),
                horizon_calls: 0,
                allow_horizon: true,
                tp_mode: false,
                single_key_mode: false,
            }
        }
        fn evict_unpinned(&mut self) {
            self.cache.retain(|_, h| Arc::strong_count(h) > 1);
        }
    }
    impl DistantHost<Vec<String>, String, Arc<String>> for MockHost {
        fn horizon_cells(&mut self, c: (i32, i32), _far: f32) -> Vec<(i32, i32)> {
            assert!(self.allow_horizon, "horizon must NOT rebuild on unchanged-centre full delta");
            self.horizon_calls += 1;
            if self.tp_mode {
                vec![(c.0 + 1, c.1)]
            } else {
                (1..=20).map(|dx| (c.0 + dx, c.1)).collect()
            }
        }
        fn retire_drawn(&mut self, grid: (i32, i32)) {
            self.drawn_live.remove(&grid);
        }
        fn plan_cell(&mut self, g: (i32, i32), _band: i32) -> (Vec<String>, Vec<String>) {
            let keys = if self.tp_mode {
                vec![format!("tp_{}", g.0)]
            } else if self.single_key_mode {
                vec![format!("fast_{}", g.0)]
            } else {
                vec![format!("fast_{}", g.0), format!("slow_{}", g.0)]
            };
            (keys.clone(), keys)
        }
        fn reserve_models(
            &mut self,
            pending: &mut Vec<String>,
            reserved: &mut Vec<Arc<String>>,
        ) -> bool {
            let mut next = Vec::new();
            for key in pending.drain(..) {
                if let Some(h) = self.cache.get(&key) {
                    reserved.push(Arc::clone(h));
                    continue;
                }
                let due = *self.ready_at.get(&key).unwrap_or(&0);
                if self.frame >= due {
                    *self.fetches.entry(key.clone()).or_default() += 1;
                    let h = Arc::new(key.clone());
                    self.cache.insert(key, Arc::clone(&h));
                    reserved.push(h);
                } else {
                    next.push(key);
                }
            }
            *pending = next;
            pending.is_empty()
        }
        fn commit_cell(
            &mut self,
            g: (i32, i32),
            band: i32,
            items: Vec<String>,
            _reserved: Vec<Arc<String>>,
        ) {
            for path in &items {
                assert!(
                    self.cache.contains_key(path),
                    "committed {path} must be cache-resident (zero sync I/O)"
                );
            }
            self.drawn_live.insert(g, (band, items));
        }
    }

    let far = 125_000.0f32;
    let mut q: DistantQueue<Vec<String>, String, Arc<String>> = DistantQueue::new(12, 16);
    let mut host = MockHost::new();
    for dx in 1..=20 {
        host.ready_at.insert(format!("fast_{dx}"), 1);
        host.ready_at.insert(format!("slow_{dx}"), 4);
    }
    let full_empty: HashSet<(i32, i32)> = HashSet::new();

    // 1. Fill all 16 waiting slots with slow unready cells across 2 frames (`MAX_CELLS_PER_FRAME=12`, `MAX_WAITING=16`).
    for f in 0..2 {
        host.frame = f;
        let st = q.step((0, 0), far, &full_empty, 100.0, &mut host);
        if f == 0 {
            assert!(st.horizon_rebuilt);
            assert_eq!(st.planned, 12);
            assert_eq!(q.waiting_len(), 12);
        } else {
            assert!(!st.horizon_rebuilt);
            assert_eq!(st.planned, 4);
            assert_eq!(q.waiting_len(), 16);
            assert_eq!(q.pending_len(), 4);
        }
        host.evict_unpinned();
    }
    assert_eq!(host.horizon_calls, 1);

    // 2. Frame 2 & 3: all 16 waiting cells still slow (`slow_*` due at frame 4), while
    // `fast_*` finished at frame 1 and was pinned in `reserved`! Verify:
    // - backpressure pauses new planning (`planned == 0`, `waiting_len == 16`),
    // - aggressive cache eviction NEVER drops pinned `fast_*` models (0 re-fetches!).
    host.allow_horizon = false;
    for f in 2..4 {
        host.frame = f;
        let st = q.step((0, 0), far, &full_empty, 100.0, &mut host);
        assert_eq!(st.polled_waiting, 16);
        assert_eq!(st.planned, 0, "16 slow waiting cells must hold backpressure cap");
        assert_eq!(st.committed, 0);
        host.evict_unpinned();
    }
    for dx in 1..=16 {
        let k = format!("fast_{dx}");
        assert!(host.cache.contains_key(&k), "{k} must survive cache eviction via reserved handles");
        assert_eq!(host.fetches[&k], 1, "{k} must never be re-fetched under cache pressure");
    }

    // 3. Frame 4 & 5: slow models finish -> all 16 waiting cells commit atomically AND remaining 4 pending drain!
    for f in 4..=5 {
        host.frame = f;
        let _ = q.step((0, 0), far, &full_empty, 100.0, &mut host);
        host.evict_unpinned();
    }
    assert_eq!(host.drawn_live.len(), 20);
    assert_eq!(q.drawn_len(), 20);
    assert_eq!(q.waiting_len(), 0);
    assert_eq!(q.pending_len(), 0);

    // 4. `full`-set churn at unchanged `centre`: cells (1,0) and (2,0) enter `full` ->
    // immediately retired with ZERO horizon rebuild! Then (1,0) leaves `full` -> re-enqueued
    // incrementally and re-committed without touching unrelated drawn cells (3..=20)!
    host.single_key_mode = true;
    let full_12: HashSet<(i32, i32)> = [(1, 0), (2, 0)].into_iter().collect();
    host.frame = 6;
    let st_enter = q.step((0, 0), far, &full_12, 100.0, &mut host);
    assert!(!st_enter.horizon_rebuilt);
    assert_eq!(st_enter.retired_drawn, 2);
    assert!(!host.drawn_live.contains_key(&(1, 0)));
    assert!(!host.drawn_live.contains_key(&(2, 0)));
    assert_eq!(host.drawn_live.len(), 18);

    let full_2_only: HashSet<(i32, i32)> = [(2, 0)].into_iter().collect();
    host.frame = 7;
    let st_leave = q.step((0, 0), far, &full_2_only, 100.0, &mut host);
    assert_eq!(st_leave.enqueued_freed, 1);
    assert_eq!(st_leave.committed, 1);
    assert!(host.drawn_live.contains_key(&(1, 0)));
    assert!(!host.drawn_live.contains_key(&(2, 0)));

    // 5. Teleport `centre` to (500, 500): retires ALL old out-of-range drawn cells cleanly!
    host.allow_horizon = true;
    host.tp_mode = true;
    host.frame = 8;
    let st_tp = q.step((500, 500), far, &full_empty, 100.0, &mut host);
    assert!(st_tp.horizon_rebuilt);
    assert_eq!(st_tp.retired_drawn, 19);
    assert_eq!(host.drawn_live.len(), 1);
    assert!(host.drawn_live.contains_key(&(501, 500)));

    // 6. `clear()` resets queue completely and drops every reserved handle.
    let retired = q.clear();
    assert_eq!(retired, vec![(501, 500)]);
    assert_eq!(q.centre(), None);
    assert_eq!(q.drawn_len(), 0);
    assert_eq!(q.waiting_len(), 0);
    assert_eq!(q.pending_len(), 0);
}

#[test]
fn t131_tile_cut_cells_merges_full_and_generated_fine_deterministically() {
    use std::collections::HashSet;
    let chunk = (32, 0, 0);
    let full: HashSet<(i32, i32)> = [(1, 2), (5, 5), (-4, 0), (32, 0)].into_iter().collect();
    // Fine origin (4, 4) with bits 0 -> (4, 4) and 5 -> (5, 5) (duplicate with `full`).
    let cut = tile_cut_cells(chunk, &full, [((4, 4), 0b0000_0000_0010_0001u16), ((0, 0), 0)]);
    assert_eq!(cut, vec![(1, 2), (4, 4), (5, 5)]);
    // Level-4 chunk ignores fine masks and only emits full-detail cells inside its 4x4 square.
    let cut_l4 = tile_cut_cells((4, 0, 0), &full, [((0, 0), 0xFFFF)]);
    assert_eq!(cut_l4, vec![(1, 2)]);
}
