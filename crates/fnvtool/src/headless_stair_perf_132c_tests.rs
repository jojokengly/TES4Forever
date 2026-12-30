use super::*;
use fnv_game::ai::headless::DropGeometry;

fn dummy_stamp(id: u32, pos: Pos, open: bool) -> StampBits {
    StampBits {
        dropped: None,
        id: FormId(id),
        pos: pos_bits(pos),
        rot: pos_bits([0., 0., 0.]),
        scale: 1.0f32.to_bits(),
        open,
    }
}

fn dummy_refusal_key(idx: u32, from: Pos, vol_x: f32, water: Option<f32>, open: bool) -> StairRefusalKey {
    StairRefusalKey {
        cell: FormId(0x100),
        actor: FormId(0x200 + idx),
        from: pos_bits(from),
        edge_start: pos_bits([0., 0., 0.]),
        edge_end: pos_bits([100., 0., -40.]),
        dt: (1.0f32 / 60.0).to_bits(),
        body: body_bits(Body::walker(140., 1.)),
        water: water.map(f32::to_bits),
        stamp: vec![dummy_stamp(0x300, [0., 0., 0.], open)],
        volumes: vec![VolumeBits {
            id: 0x400,
            feet: pos_bits([vol_x, 0., 0.]),
            radius: 20.0f32.to_bits(),
            height: 120.0f32.to_bits(),
            dead: false,
        }],
    }
}

#[test]
fn stair_cache_exact_bits_eviction_epoch_and_invalidate() {
    let mut cache = StairCache::default();
    cache.sync_epoch(1);

    // +0.0 and -0.0 must be distinct bit-level keys.
    let k_pos_zero = dummy_refusal_key(0, [0.0, 0., 0.], 50.0, Some(0.0), false);
    let k_neg_zero = dummy_refusal_key(0, [-0.0, 0., 0.], 50.0, Some(0.0), false);
    let k_door_open = dummy_refusal_key(0, [0.0, 0., 0.], 50.0, Some(0.0), true);
    let k_vol_moved = dummy_refusal_key(0, [0.0, 0., 0.], 51.0, Some(0.0), false);
    let k_water_chg = dummy_refusal_key(0, [0.0, 0., 0.], 50.0, Some(-0.0), false);

    assert!(k_pos_zero != k_neg_zero);
    assert!(k_pos_zero != k_door_open);
    assert!(k_pos_zero != k_vol_moved);
    assert!(k_pos_zero != k_water_chg);

    cache.push_refusal(k_pos_zero.clone());
    assert!(cache.refusals.contains(&k_pos_zero));
    assert!(!cache.refusals.contains(&k_neg_zero));
    assert!(!cache.refusals.contains(&k_door_open));
    assert!(!cache.refusals.contains(&k_vol_moved));
    assert!(!cache.refusals.contains(&k_water_chg));

    // Strictly bounded FIFO eviction at STAIR_CACHE_CAP (64) per table.
    for i in 0..(STAIR_CACHE_CAP as u32 + 20) {
        let rk = dummy_refusal_key(i, [i as f32, 0., 0.], 50.0, None, false);
        cache.push_refusal(rk);
        let ek = EdgeClearKey {
            cell: FormId(0x100),
            edge_start: pos_bits([i as f32, 0., 0.]),
            edge_end: pos_bits([i as f32 + 100., 0., -40.]),
            body: body_bits(Body::walker(140., 1.)),
            water: None,
            stamp: vec![dummy_stamp(0x300, [0., 0., 0.], false)],
        };
        cache.push_edge_clear(ek, i % 2 == 0);
    }
    assert_eq!(cache.refusals.len(), STAIR_CACHE_CAP);
    assert_eq!(cache.edge_clears.len(), STAIR_CACHE_CAP);
    // Oldest key (0) must have been evicted; newest must remain.
    assert!(!cache.refusals.contains(&dummy_refusal_key(0, [0., 0., 0.], 50.0, None, false)));
    assert!(cache.refusals.contains(&dummy_refusal_key(
        STAIR_CACHE_CAP as u32 + 19,
        [(STAIR_CACHE_CAP + 19) as f32, 0., 0.],
        50.0,
        None,
        false
    )));

    // Epoch change flushes both tables immediately.
    cache.sync_epoch(2);
    assert!(cache.refusals.is_empty());
    assert!(cache.edge_clears.is_empty());
    assert_eq!(cache.epoch, 2);

    // DropGeometry::invalidate() clears both WalkingScene and StairCache.
    let assets = Arc::new(Assets {
        cells: BTreeMap::new(),
        grids: BTreeMap::new(),
        spaces: HashMap::new(),
        beds: Default::default(),
        creatures: BTreeMap::new(),
        unknown: BTreeMap::new(),
        diagnostics: BTreeMap::new(),
    });
    let case = Case {
        assets,
        body: |_, _| Some(Body::walker(140., 1.)),
        spells: None,
        scene: Mutex::new(SceneCache::default()),
        stair_cache: Mutex::new(StairCache {
            epoch: 7,
            dialogue_clears: Default::default(),
            refusals: [k_pos_zero].into_iter().collect(),
            edge_clears: [(
                EdgeClearKey {
                    cell: FormId(0x100),
                    edge_start: pos_bits([0., 0., 0.]),
                    edge_end: pos_bits([10., 0., -40.]),
                    body: body_bits(Body::walker(140., 1.)),
                    water: None,
                    stamp: vec![],
                },
                false,
            )]
            .into_iter()
            .collect(),
        }),
    };
    case.invalidate();
    let guard = case.stair_cache.lock().unwrap();
    assert!(guard.refusals.is_empty());
    assert!(guard.edge_clears.is_empty());
    assert_eq!(guard.epoch, 0);
}
