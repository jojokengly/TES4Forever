use super::*;
use fnv_collide::Motion;
use fnv_esm::Plugin;
use fnv_game::ai::headless::{DropGeometry, DropRefusal, SpellAim, SpellGeometry, SpellOwner};
use fnv_game::game::GameConfig;
use fnv_sim::{FormStore, RefTable, SimConfig, World};

fn clutter_box(half: f32) -> CollisionObject {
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

fn group(k: &[u8; 4], kind: u32, v: &[u8]) -> Vec<u8> {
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

fn build_drop_scene(
    b: u32,
    items: &[(u32, &str)],
    catalog: Option<Arc<drops::Catalog>>,
    water: Option<f32>,
    exterior: bool,
) -> (
    fnv_game::data::GameData,
    FormStore,
    RefTable,
    Arc<Case>,
    FormId,
) {
    let world_id = FormId(b + 30);
    let room = FormId(b + 1);
    let floor_id = FormId(b + 3);
    let floor_base = b + 4;
    let npc_base = b + 9;
    let npc_ref = FormId(b + 2);
    let mut raw = rec(
        b"TES4",
        0,
        1,
        &sub(
            b"HEDR",
            &[
                1f32.to_le_bytes(),
                12u32.to_le_bytes(),
                0x9000u32.to_le_bytes(),
            ]
            .concat(),
        ),
    );
    raw.extend(group(
        b"GMST",
        0,
        &rec(
            b"GMST",
            b + 40,
            0,
            &[
                sub(b"EDID", b"iActivatePickLength\0"),
                sub(b"DATA", &250i32.to_le_bytes()),
            ]
            .concat(),
        ),
    ));
    raw.extend(group(
        b"STAT",
        0,
        &rec(b"STAT", floor_base, 0, &sub(b"EDID", b"Deck\0")),
    ));
    let mut misc_bytes = Vec::new();
    for (id, label) in items {
        misc_bytes.extend(rec(
            b"MISC",
            *id,
            0,
            &[
                sub(b"EDID", format!("Item{id}\0").as_bytes()),
                sub(b"FULL", format!("{label}\0").as_bytes()),
                sub(b"DATA", &[0; 8]),
            ]
            .concat(),
        ));
    }
    raw.extend(group(b"MISC", 0, &misc_bytes));
    raw.extend(group(
        b"NPC_",
        0,
        &[
            rec(b"NPC_", 7, 0, &sub(b"EDID", b"Player\0")),
            rec(
                b"NPC_",
                npc_base,
                0,
                &[sub(b"EDID", b"Observer\0"), sub(b"DATA", &[20; 33])].concat(),
            ),
        ]
        .concat(),
    ));
    let placed = |id: u32, base: u32, x: f32, y: f32, tag: &[u8; 4]| {
        let mut pos = [0; 24];
        pos[..4].copy_from_slice(&x.to_le_bytes());
        pos[4..8].copy_from_slice(&y.to_le_bytes());
        rec(
            tag,
            id,
            0,
            &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &pos)].concat(),
        )
    };
    let mut refs_bytes = placed(20, 7, 400., 500., b"ACHR");
    refs_bytes.extend(placed(npc_ref.0, npc_base, 900., 500., b"ACHR"));
    if !exterior {
        refs_bytes.extend(placed(floor_id.0, floor_base, 500., 500., b"REFR"));
    }
    let mut cell = if exterior {
        rec(
            b"CELL",
            room.0,
            0,
            &[
                sub(b"DATA", &[0u8]),
                sub(b"XCLC", &[0i32.to_le_bytes(), 0i32.to_le_bytes()].concat()),
            ]
            .concat(),
        )
    } else {
        rec(b"CELL", room.0, 0, &sub(b"DATA", &[1u8]))
    };
    cell.extend(group(b"CELL", 6, &group(b"CELL", 8, &refs_bytes)));
    if exterior {
        let mut wrld = rec(b"WRLD", world_id.0, 0, &sub(b"EDID", b"DropWorld\0"));
        wrld.extend(group(b"WRLD", 1, &cell));
        raw.extend(group(b"WRLD", 0, &wrld));
    } else {
        raw.extend(group(b"CELL", 0, &cell));
    }

    let plugins = [Plugin::parse(&raw, "DropSynthetic.esm".into()).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let schema = fnv_esm::Schema::load_dir(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    let forms = FormStore::build(&lo, &schema);
    let mut refs = RefTable::build(&lo, &schema);
    if exterior {
        refs.world_grid.entry(world_id).or_default().insert((0, 0), room);
        refs.cell_world.insert(room, world_id);
    }
    let data = fnv_game::data::GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );

    let cell_data = if exterior {
        Cell {
            drops: catalog,
            space: Space::World(world_id.0),
            land: Some(((0, 0), vec![0.; 33 * 33])),
            water,
            entries: vec![],
        }
    } else {
        Cell {
            drops: catalog,
            space: Space::Interior(room.0),
            land: None,
            water,
            entries: vec![Entry {
                id: floor_id,
                base: FormId(floor_base),
                pose: RefPose {
                    form_id: floor_id.0,
                    position: [500., 500., -5.],
                    rotation: Iso::IDENTITY.rotation,
                    scale: 1.,
                },
                door: None,
                speedtree: None,
                geometry: Some(fnv_phys::RefCollision {
                    base_sig: Some(*b"STAT"),
                    objects: vec![static_slab([400., 400., 5.])],
                    ..Default::default()
                }),
            }],
        }
    };
    let mut cells = BTreeMap::new();
    cells.insert(room, cell_data);
    let assets = Arc::new(Assets {
        cells,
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
        stair_cache: Mutex::new(StairCache::default()),
        spells: Some(spell_geometry::Spells {
            eye: |g| {
                let p = g.world.peek(FormId::PLAYER_REF)?;
                Some([p.pos[0], p.pos[1], p.pos[2] + 100.])
            },
            scene: Mutex::new(None),
        }),
    });
    (data, forms, refs, case, room)
}

fn drop_one_at(g: &mut Game<'_>, item: FormId, pos: Pos) -> FormId {
    g.world.add_item(FormId::PLAYER_REF, item, 1).unwrap();
    let made = g.world.player_drop_item(item, 1).unwrap();
    assert_eq!(made.len(), 1);
    let id = made[0];
    g.world.get(id).unwrap().pos = pos;
    id
}

#[test]
fn walking_spell_and_hand_obstruct_and_invalidate_cleanly() {
    let b = 0x5100;
    let item_base = FormId(b + 50);
    let cat = Arc::new(drops::Catalog::from_cache(vec![(
        item_base,
        Some(Arc::new(clutter_box(20.))),
    )]));
    let (mut data, forms, refs, case, room) =
        build_drop_scene(b, &[(item_base.0, "Token")], Some(cat), None, true);
    data.headless_navigation = Some(case.clone());
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    let player = FormId::PLAYER_REF;
    g.set_loaded([room].into_iter().collect());
    g.set_actor_place(player, Some(room), [400., 500., 0.], 0.)
        .unwrap();

    // Clear ground before drop.
    assert!(case.walkable(&g, player, [400., 500., 0.], [600., 500., 0.]));

    // Drop a genuine detached player item above LAND and settle it.
    let dropped = drop_one_at(&mut g, item_base, [500., 500., 28.]);
    let settled = case.settle(&g, dropped).expect("clutter box settles on LAND");
    {
        let s = g.world.get(dropped).unwrap();
        s.pos = settled.position;
        s.rot = settled.rotation;
    }

    // Walking scene must obstruct on the dropped item.
    assert!(!case.walkable(&g, player, [400., 500., 0.], [600., 500., 0.]));

    // Spell scene ray must hit the dropped item as exact first-hit owner.
    let aim = SpellAim {
        cell: room,
        eye: [400., 500., settled.position[2]],
        direction: [1., 0., 0.],
    };
    let hit = case
        .ray(&g, aim, [400., 500., settled.position[2]], 200.)
        .unwrap()
        .expect("spell ray must hit dropped item");
    assert_eq!(hit.owner, SpellOwner::Object(dropped));

    // Hand contact succeeds when supported on LAND and unobstructed.
    assert_eq!(case.drop_contact(&g, player, dropped), Some(true));

    // Interposing NPC blocks hand contact (excluding only the reaching actor).
    let blocker = FormId(b + 2);
    g.set_actor_place(blocker, Some(room), [450., 500., 0.], 0.)
        .unwrap();
    assert_eq!(case.drop_contact(&g, player, dropped), Some(false));
    g.world.set_enabled(blocker, false).unwrap();

    // Floating / refused drop obstructs walking & spells but cannot yield hand reach.
    g.world.get(dropped).unwrap().pos = [500., 500., 60.];
    assert_eq!(case.drop_contact(&g, player, dropped), None);
    let hit_high = case
        .ray(
            &g,
            SpellAim {
                cell: room,
                eye: [400., 500., 60.],
                direction: [1., 0., 0.],
            },
            [400., 500., 60.],
            200.,
        )
        .unwrap()
        .expect("floating drop still obstructs spells");
    assert_eq!(hit_high.owner, SpellOwner::Object(dropped));

    // Cold restore invalidation preserves obstruction without ghosts.
    case.invalidate();
    assert!(!case.walkable(&g, player, [400., 500., 0.], [600., 500., 0.]));

    // Disabling/removing the dropped item + invalidation clears all ghost colliders.
    g.world.set_enabled(dropped, false).unwrap();
    case.invalidate();
    assert!(case.walkable(&g, player, [400., 500., 0.], [600., 500., 0.]));
    assert!(case
        .ray(&g, aim, [400., 500., settled.position[2]], 200.)
        .unwrap()
        .is_none());
}

#[test]
fn drop_settlement_controls_remap_water_absent_and_default_off() {
    // Control 5: default-off provider reports drop_geometry() == None.
    let (_, _, _, no_drop_case, _) = build_drop_scene(0x6100, &[], None, None, true);
    assert!(no_drop_case.drop_geometry().is_none());

    // Control 2 & 3: distinct remapped IDs with translated labels share one hull and settle identically on LAND.
    let b = 0x6200;
    let item_a = FormId(b + 50);
    let item_b = FormId(b + 51);
    let cat = Arc::new(drops::Catalog::from_cache(vec![
        (item_a, Some(Arc::new(clutter_box(4.)))),
        (item_b, Some(Arc::new(clutter_box(4.)))),
    ]));
    let (data, forms, refs, case, room) = build_drop_scene(
        b,
        &[(item_a.0, "Alpha"), (item_b.0, "Translated")],
        Some(cat),
        None,
        true,
    );
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    let player = FormId::PLAYER_REF;
    g.set_loaded([room].into_iter().collect());
    g.set_actor_place(player, Some(room), [400., 500., 0.], 0.)
        .unwrap();
    let drop_a = drop_one_at(&mut g, item_a, [500., 500., 12.]);
    let pose_a = case.settle(&g, drop_a).unwrap();
    g.world.set_enabled(drop_a, false).unwrap();

    let drop_b = drop_one_at(&mut g, item_b, [500., 500., 12.]);
    let pose_b = case.settle(&g, drop_b).unwrap();
    for i in 0..3 {
        assert_eq!(pose_a.position[i].to_bits(), pose_b.position[i].to_bits());
        assert_eq!(pose_a.rotation[i].to_bits(), pose_b.rotation[i].to_bits());
    }

    // Control 5: non-player-drop changed ref fails closed in walking and spell scenes.
    g.world.get(drop_b).unwrap().player_drop = false;
    assert!(!case.walkable(&g, player, [400., 500., 0.], [600., 500., 0.]));
    let aim = SpellAim {
        cell: room,
        eye: [400., 500., 12.],
        direction: [1., 0., 0.],
    };
    assert!(case.ray(&g, aim, [400., 500., 12.], 200.).is_err());

    // Control 5: water plane intersecting the swept sphere refuses settlement.
    let wb = 0x6300;
    let witem = FormId(wb + 50);
    let water_cat = Arc::new(drops::Catalog::from_cache(vec![(
        witem,
        Some(Arc::new(clutter_box(4.))),
    )]));
    let (wdata, wforms, wrefs, wcase, wroom) =
        build_drop_scene(wb, &[(witem.0, "Submerged")], Some(water_cat), Some(20.), true);
    let mut wg = Game::new(
        &wdata,
        World::new(&wforms, &wrefs, SimConfig::default()),
        GameConfig::default(),
    );
    wg.set_loaded([wroom].into_iter().collect());
    wg.set_actor_place(player, Some(wroom), [400., 500., 0.], 0.)
        .unwrap();
    let wdrop = drop_one_at(&mut wg, witem, [500., 500., 12.]);
    assert!(matches!(wcase.settle(&wg, wdrop), Err(DropRefusal::Coverage)));

    // Control 5: missing asset refuses with Asset.
    let mb = 0x6400;
    let mitem = FormId(mb + 50);
    let miss_cat = Arc::new(drops::Catalog::from_cache(vec![(mitem, None)]));
    let (mdata, mforms, mrefs, mcase, mroom) =
        build_drop_scene(mb, &[(mitem.0, "Missing")], Some(miss_cat), None, true);
    let mut mg = Game::new(
        &mdata,
        World::new(&mforms, &mrefs, SimConfig::default()),
        GameConfig::default(),
    );
    mg.set_loaded([mroom].into_iter().collect());
    mg.set_actor_place(player, Some(mroom), [400., 500., 0.], 0.)
        .unwrap();
    let mdrop = drop_one_at(&mut mg, mitem, [500., 500., 12.]);
    assert!(matches!(mcase.settle(&mg, mdrop), Err(DropRefusal::Asset)));

    // Documented boundary: bare STAT slab without contact_skin refuses safely (fail-closed).
    let sb = 0x6500;
    let sitem = FormId(sb + 50);
    let slab_cat = Arc::new(drops::Catalog::from_cache(vec![(
        sitem,
        Some(Arc::new(clutter_box(4.))),
    )]));
    let (sdata, sforms, srefs, scase, sroom) =
        build_drop_scene(sb, &[(sitem.0, "OnSlab")], Some(slab_cat), None, false);
    let mut sg = Game::new(
        &sdata,
        World::new(&sforms, &srefs, SimConfig::default()),
        GameConfig::default(),
    );
    sg.set_loaded([sroom].into_iter().collect());
    sg.set_actor_place(player, Some(sroom), [400., 500., 0.], 0.)
        .unwrap();
    let sdrop = drop_one_at(&mut sg, sitem, [500., 500., 12.]);
    assert!(scase.settle(&sg, sdrop).is_err());
}
