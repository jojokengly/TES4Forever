use super::*;
use fnv_game::ai::headless::{SpellHit, SpellOwner};
use fnv_game::game::event;
use fnv_game::oblivion_magic::SPEL_FLAG_IGNORE_LOS;

type Fixture = (GameData, FormStore, RefTable);

fn walker(_: &Game<'_>, _: FormId) -> Option<Body> {
    Some(Body::walker(100., 1.))
}

fn placed_ref(id: u32, base: u32, pos: [f32; 3], tag: &[u8; 4]) -> Vec<u8> {
    let mut data = [0u8; 24];
    for i in 0..3 {
        data[i * 4..(i + 1) * 4].copy_from_slice(&pos[i].to_le_bytes());
    }
    rec(
        tag,
        id,
        0,
        &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &data)].concat(),
    )
}

fn scpt_rec(scpt_id: u32, edid: &str, block_ev: u16, quest: Option<u32>) -> Vec<u8> {
    let mut code = vec![29, 0, 0, 0, 16, 0, 6, 0];
    code.extend(block_ev.to_le_bytes());
    let mut body = vec![];
    let mut h = [0u8; 20];
    h[4] = 1;
    let mut ref_count = 0u8;
    if let Some(q) = quest {
        // SetStage quest 10
        code.extend([8, 0, 0, 0, 0x05, 0x10, 1, 0, 1, 0, b'r', 1, 0, 10, 0, 17, 0, 0, 0]);
        h[4] = 2;
        ref_count = 1;
        body.push(sub(b"SCRO", &q.to_le_bytes()));
    } else {
        code.extend([17, 0, 0, 0]);
    }
    h[8] = code.len() as u8;
    h[18] = ref_count;
    let mut all = vec![
        sub(b"EDID", format!("{edid}\0").as_bytes()),
        sub(b"SCHR", &h),
        sub(b"SCDA", &code),
    ];
    all.extend(body);
    rec(b"SCPT", scpt_id, 0, &all.concat())
}

fn entry(id: u32, base: u32, pos: [f32; 3], half: [f32; 3], sig: &[u8; 4]) -> Entry {
    Entry {
        id: FormId(id),
        base: FormId(base),
        door: None,
        speedtree: None,
        pose: RefPose {
            form_id: id,
            position: pos,
            rotation: Iso::IDENTITY.rotation,
            scale: 1.,
        },
        geometry: Some(fnv_phys::RefCollision {
            base_sig: Some(*sig),
            objects: vec![block(half)],
            water: vec![],
        }),
    }
}

struct SceneSpec<'a> {
    b: u32,
    inert: usize,
    gamemode: usize,
    listeners: usize,
    actors: usize,
    wall: Option<[f32; 3]>,
    prepend_drhe: bool,
    flags: u8,
    override_inert_to_listen: bool,
    disable_listener_script: bool,
    rename_prefix: &'a str,
}

fn build_fixture(spec: &SceneSpec<'_>) -> (Fixture, Vec<FormId>, Vec<FormId>, Vec<FormId>, Option<FormId>) {
    let b = spec.b;
    let room = b + 1;
    let stat_base = b + 50;
    let gm_base = b + 51;
    let listen_base = b + 52;
    let npc_base = b + 9;
    let gm_scpt = b + 40;
    let listen_scpt = b + 41;
    let seff_scpt = b + 7;
    let seff_quest = b + 6;
    let mut raw = header(false);
    raw.extend(group(
        b"NPC_",
        0,
        &[
            rec(
                b"NPC_",
                7,
                0,
                &[sub(b"EDID", b"Player\0"), sub(b"SPLO", &b.to_le_bytes())].concat(),
            ),
            rec(
                b"NPC_",
                npc_base,
                0,
                &sub(b"EDID", format!("{}Actor\0", spec.rename_prefix).as_bytes()),
            ),
        ]
        .concat(),
    ));
    raw.extend(group(
        b"STAT",
        0,
        &rec(
            b"STAT",
            stat_base,
            0,
            &sub(b"EDID", format!("{}Clutter\0", spec.rename_prefix).as_bytes()),
        ),
    ));
    raw.extend(group(
        b"ACTI",
        0,
        &rec(
            b"ACTI",
            gm_base,
            0,
            &[
                sub(b"EDID", format!("{}TickActi\0", spec.rename_prefix).as_bytes()),
                sub(b"SCRI", &gm_scpt.to_le_bytes()),
            ]
            .concat(),
        ),
    ));
    raw.extend(group(
        b"CONT",
        0,
        &rec(
            b"CONT",
            listen_base,
            0,
            &[
                sub(b"EDID", format!("{}ListenCont\0", spec.rename_prefix).as_bytes()),
                sub(b"FULL", format!("{}Box\0", spec.rename_prefix).as_bytes()),
                sub(b"SCRI", &listen_scpt.to_le_bytes()),
            ]
            .concat(),
        ),
    ));
    raw.extend(group(
        b"QUST",
        0,
        &rec(
            b"QUST",
            seff_quest,
            0,
            &[
                sub(b"EDID", b"ExtMarker\0"),
                sub(b"INDX", &10i16.to_le_bytes()),
                sub(b"QSDT", &[0]),
            ]
            .concat(),
        ),
    ));
    raw.extend(group(
        b"SCPT",
        0,
        &[
            scpt_rec(gm_scpt, "InertTick", event::GAME_MODE, None),
            scpt_rec(listen_scpt, "HitListen", event::ON_MAGIC_EFFECT_HIT, None),
            script(seff_scpt, seff_quest, event::SCRIPT_EFFECT_START, 256),
        ]
        .concat(),
    ));
    let mut mgefs = vec![];
    for (i, code) in [b"SEFF", b"DRHE"].iter().enumerate() {
        let mut d = [0u8; 64];
        d[4..8].copy_from_slice(&1f32.to_le_bytes());
        d[12] = 1;
        mgefs.extend(rec(
            b"MGEF",
            b + 11 + i as u32,
            0,
            &[sub(b"EDID", &[code.as_slice(), &[0]].concat()), sub(b"DATA", &d)].concat(),
        ));
    }
    raw.extend(group(b"MGEF", 0, &mgefs));

    // SPEL with SEFF (area=300, dur=2) + DRHE (mag=1, area=50, dur=0)
    let mut spit = [0u8; 16];
    spit[4] = 10;
    spit[12] = 1 | spec.flags;
    let mut seff_efit = [0u8; 24];
    seff_efit[..4].copy_from_slice(b"SEFF");
    seff_efit[8..12].copy_from_slice(&300u32.to_le_bytes());
    seff_efit[12..16].copy_from_slice(&2u32.to_le_bytes());
    seff_efit[16..20].copy_from_slice(&2u32.to_le_bytes());
    let mut scit = [0u8; 16];
    scit[..4].copy_from_slice(&seff_scpt.to_le_bytes());
    let mut drhe_efit = [0u8; 24];
    drhe_efit[..4].copy_from_slice(b"DRHE");
    drhe_efit[4..8].copy_from_slice(&1u32.to_le_bytes());
    drhe_efit[8..12].copy_from_slice(&50u32.to_le_bytes());
    drhe_efit[16..20].copy_from_slice(&2u32.to_le_bytes());
    let mut srec = [
        sub(b"EDID", format!("{}AreaSpell\0", spec.rename_prefix).as_bytes()),
        sub(b"FULL", format!("{}Burst\0", spec.rename_prefix).as_bytes()),
        sub(b"SPIT", &spit),
    ]
    .concat();
    if spec.prepend_drhe {
        srec.extend(sub(b"EFID", b"DRHE"));
        srec.extend(sub(b"EFIT", &drhe_efit));
        srec.extend(sub(b"EFID", b"SEFF"));
        srec.extend(sub(b"EFIT", &seff_efit));
        srec.extend(sub(b"SCIT", &scit));
    } else {
        srec.extend(sub(b"EFID", b"SEFF"));
        srec.extend(sub(b"EFIT", &seff_efit));
        srec.extend(sub(b"SCIT", &scit));
        srec.extend(sub(b"EFID", b"DRHE"));
        srec.extend(sub(b"EFIT", &drhe_efit));
    }
    raw.extend(group(b"SPEL", 0, &rec(b"SPEL", b, 0, &srec)));

    let mut refs = placed_ref(20, 7, [0., 0., 0.], b"ACHR");
    refs.extend(placed_ref(b + 10, npc_base, [90., 0., 0.], b"ACHR"));
    let mut entries = Vec::new();
    let mut inert_ids = Vec::new();
    let mut listen_ids = Vec::new();
    let mut actor_ids = Vec::new();
    for i in 0..spec.inert {
        let id = b + 200 + i as u32;
        let pos = if spec.override_inert_to_listen {
            [40., -80. - (i as f32) * 8., 64.]
        } else {
            [240., 40. + (i as f32) * 8., 64.]
        };
        refs.extend(placed_ref(id, stat_base, pos, b"REFR"));
        entries.push(entry(id, stat_base, pos, [2., 2., 2.], b"STAT"));
        inert_ids.push(FormId(id));
    }
    for i in 0..spec.gamemode {
        let id = b + 300 + i as u32;
        let pos = [240., -40. - (i as f32) * 8., 64.];
        refs.extend(placed_ref(id, gm_base, pos, b"REFR"));
        entries.push(entry(id, gm_base, pos, [2., 2., 2.], b"ACTI"));
        inert_ids.push(FormId(id));
    }
    for i in 0..spec.listeners {
        let id = b + 400 + i as u32;
        let pos = [60., 180. + (i as f32) * 14., 64.];
        refs.extend(placed_ref(id, listen_base, pos, b"REFR"));
        entries.push(entry(id, listen_base, pos, [2., 2., 2.], b"CONT"));
        listen_ids.push(FormId(id));
    }
    for i in 0..spec.actors {
        let id = b + 500 + i as u32;
        let pos = if spec.actors <= 10 {
            const DEGS: [f32; 10] = [105., 120., 135., 150., 163., -105., -120., -135., -150., -163.];
            let a = DEGS[i].to_radians();
            [60. + a.cos() * 150., a.sin() * 150., 0.]
        } else {
            let a = (i as f32) * std::f32::consts::TAU / spec.actors as f32;
            [60. + a.cos() * 300., a.sin() * 300., 0.]
        };
        refs.extend(placed_ref(id, npc_base, pos, b"ACHR"));
        actor_ids.push(FormId(id));
    }
    let wall_id = spec.wall.map(|pos| {
        let id = b + 600;
        refs.extend(placed_ref(id, stat_base, pos, b"REFR"));
        entries.push(entry(id, stat_base, pos, [4., 60., 120.], b"STAT"));
        FormId(id)
    });
    if spec.wall.is_some() {
        refs.extend(placed_ref(b + 601, npc_base, [-120., 0., 0.], b"ACHR"));
        actor_ids.push(FormId(b + 601));
    }
    raw.extend(group(
        b"CELL",
        0,
        &[
            rec(
                b"CELL",
                room,
                0,
                &[
                    sub(b"EDID", format!("{}Hall\0", spec.rename_prefix).as_bytes()),
                    sub(b"DATA", &[1]),
                ]
                .concat(),
            ),
            group(&room.to_le_bytes(), 6, &group(&room.to_le_bytes(), 8, &refs)),
        ]
        .concat(),
    ));

    let mut plugins = vec![Plugin::parse(&raw, "Source.esm".into()).unwrap()];
    if spec.override_inert_to_listen || spec.disable_listener_script {
        let mut ov = header(true);
        if spec.override_inert_to_listen {
            ov.extend(group(
                b"STAT",
                0,
                &rec(
                    b"STAT",
                    stat_base,
                    0,
                    &[
                        sub(b"EDID", b"ClutterOv\0"),
                        sub(b"SCRI", &listen_scpt.to_le_bytes()),
                    ]
                    .concat(),
                ),
            ));
        }
        if spec.disable_listener_script {
            ov.extend(group(
                b"CONT",
                0,
                &rec(b"CONT", listen_base, 0, &sub(b"EDID", b"ListenCleared\0")),
            ));
        }
        plugins.push(Plugin::parse(&ov, "Override.esp".into()).unwrap());
    }

    let lo = LoadOrder::new(&plugins).unwrap();
    let schema =
        Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"))
            .unwrap();
    let forms = FormStore::build(&lo, &schema);
    let ref_table = RefTable::build(&lo, &schema);
    let mut data = GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &ref_table,
    );
    data.headless_magic = Some(Arc::new(OblivionMagicData::load_from_load_order(&lo).unwrap()));
    data.headless_navigation = Some(Arc::new(Case {
        assets: Arc::new(Assets {
            cells: BTreeMap::from([(
                FormId(room),
                Cell {
                    space: Space::Interior(room),
                    land: None,
                    water: None,
                    entries,
                    drops: None,
                },
            )]),
            grids: BTreeMap::new(),
            spaces: HashMap::new(),
            beds: Default::default(),
            creatures: BTreeMap::new(),
            unknown: BTreeMap::new(),
            diagnostics: BTreeMap::new(),
        }),
        body: walker,
        scene: Mutex::new(SceneCache::default()),
        stair_cache: Mutex::new(StairCache::default()),
        spells: Some(spell_geometry::Spells {
            eye: |g| {
                let (_, p) = live(g, FormId::PLAYER_REF)?;
                Some([p[0], p[1], p[2] + 64.])
            },
            scene: Mutex::new(None),
        }),
    }));
    ((data, forms, ref_table), inert_ids, listen_ids, actor_ids, wall_id)
}

fn splash_query(f: &Fixture, b: u32, radius: f32, ignore_los: bool) -> Result<Vec<SpellOwner>, String> {
    let mut g = Game::new(
        &f.0,
        fnv_sim::World::new(&f.1, &f.2, Default::default()),
        Default::default(),
    );
    g.new_game();
    let cell = FormId(b + 1);
    g.set_loaded([cell].into_iter().collect());
    g.set_actor_place(FormId::PLAYER_REF, Some(cell), [0., 0., 0.], 0.)
        .unwrap();
    let hit = SpellHit {
        owner: SpellOwner::Actor(FormId(b + 10)),
        point: [60., 0., 64.],
        normal: [-1., 0., 0.],
    };
    f.0.headless_navigation
        .as_ref()
        .unwrap()
        .spell_geometry()
        .unwrap()
        .extended_splash(&g, cell, hit, radius, ignore_los)
}

#[test]
fn c1_c2_c3_inert_and_gamemode_clutter_filtered_leaving_actors_and_listeners() {
    for (b, prepend, pfx) in [(0xA700, false, "Orig"), (0xA830, true, "Trans_")] {
        let (f, _, listen_ids, actor_ids, _) = build_fixture(&SceneSpec {
            b,
            inert: 40,
            gamemode: 10,
            listeners: 1,
            actors: 10,
            wall: None,
            prepend_drhe: prepend,
            flags: 0,
            override_inert_to_listen: false,
            disable_listener_script: false,
            rename_prefix: pfx,
        });
        let res = splash_query(&f, b, 6400., false).expect("clutter must not overflow budget");
        assert!(res.contains(&SpellOwner::Object(listen_ids[0])), "{res:?}");
        for &a in &actor_ids {
            assert!(res.contains(&SpellOwner::Actor(a)), "{a} missing: {res:?}");
        }
        assert_eq!(res.len(), 11, "{res:?}");
        let t = run(&f, b, json!([at_actor(b)]));
        assert!(t["steps"][0].get("error").is_none(), "{}", t["steps"]);
        let seff_idx = usize::from(prepend);
        let hit = &t["observations"][0]["impacts"][seff_idx];
        assert_eq!(hit["started"], true, "{hit}");
        assert_eq!(hit["splash"].as_array().unwrap().len(), 11, "{hit}");
    }
}

#[test]
fn c4_winning_override_adding_and_removing_on_magic_effect_hit() {
    let (base, inert_ids, listen_ids, _, _) = build_fixture(&SceneSpec {
        b: 0xA900,
        inert: 1,
        gamemode: 0,
        listeners: 1,
        actors: 0,
        wall: None,
        prepend_drhe: false,
        flags: 0,
        override_inert_to_listen: false,
        disable_listener_script: false,
        rename_prefix: "Base",
    });
    assert_eq!(
        splash_query(&base, 0xA900, 6400., false).unwrap(),
        vec![SpellOwner::Object(listen_ids[0])]
    );
    let (added, _, _, _, _) = build_fixture(&SceneSpec {
        b: 0xA900,
        inert: 1,
        gamemode: 0,
        listeners: 1,
        actors: 0,
        wall: None,
        prepend_drhe: false,
        flags: 0,
        override_inert_to_listen: true,
        disable_listener_script: false,
        rename_prefix: "Add",
    });
    let added_res = splash_query(&added, 0xA900, 6400., false).unwrap();
    assert!(added_res.contains(&SpellOwner::Object(inert_ids[0])));
    assert!(added_res.contains(&SpellOwner::Object(listen_ids[0])));

    let (removed, _, _, _, _) = build_fixture(&SceneSpec {
        b: 0xA900,
        inert: 1,
        gamemode: 0,
        listeners: 1,
        actors: 0,
        wall: None,
        prepend_drhe: false,
        flags: 0,
        override_inert_to_listen: false,
        disable_listener_script: true,
        rename_prefix: "Rem",
    });
    assert!(splash_query(&removed, 0xA900, 6400., false).unwrap().is_empty());
}

#[test]
fn c5_budgets_still_fail_closed() {
    let (f_actors, _, _, _, _) = build_fixture(&SceneSpec {
        b: 0xAA00,
        inert: 0,
        gamemode: 0,
        listeners: 0,
        actors: 32,
        wall: None,
        prepend_drhe: false,
        flags: 0,
        override_inert_to_listen: false,
        disable_listener_script: false,
        rename_prefix: "Act",
    });
    assert!(splash_query(&f_actors, 0xAA00, 6400., false).unwrap_err().contains("budget"));

    let (f_listen, _, _, _, _) = build_fixture(&SceneSpec {
        b: 0xAB00,
        inert: 0,
        gamemode: 0,
        listeners: 32,
        actors: 0,
        wall: None,
        prepend_drhe: false,
        flags: 0,
        override_inert_to_listen: false,
        disable_listener_script: false,
        rename_prefix: "Lst",
    });
    assert!(splash_query(&f_listen, 0xAB00, 6400., false).unwrap_err().contains("budget"));
}

#[test]
fn c6_inert_wall_excluded_from_splash_but_still_blocks_los() {
    let (f, _, _, actor_ids, wall_id) = build_fixture(&SceneSpec {
        b: 0xAD00,
        inert: 0,
        gamemode: 0,
        listeners: 0,
        actors: 0,
        wall: Some([-40., 0., 64.]),
        prepend_drhe: false,
        flags: 0,
        override_inert_to_listen: false,
        disable_listener_script: false,
        rename_prefix: "Wall",
    });
    let wall = wall_id.unwrap();
    let rear = actor_ids[0];
    let los = splash_query(&f, 0xAD00, 6400., false).unwrap();
    assert!(!los.contains(&SpellOwner::Object(wall)), "{los:?}");
    assert!(!los.contains(&SpellOwner::Actor(rear)), "wall must occlude: {los:?}");

    let ignore = splash_query(&f, 0xAD00, 6400., true).unwrap();
    assert!(!ignore.contains(&SpellOwner::Object(wall)), "{ignore:?}");
    assert!(ignore.contains(&SpellOwner::Actor(rear)), "{ignore:?}");
}

#[test]
fn c7_repeat_cast_and_cold_save_load_zero_drift() {
    let (f, _, _, _, _) = build_fixture(&SceneSpec {
        b: 0xAE00,
        inert: 35,
        gamemode: 5,
        listeners: 1,
        actors: 0,
        wall: None,
        prepend_drhe: false,
        flags: SPEL_FLAG_IGNORE_LOS,
        override_inert_to_listen: false,
        disable_listener_script: false,
        rename_prefix: "Rep",
    });
    let t = run(&f, 0xAE00, json!([at_actor(0xAE00), {"op": "save_load"}, at_actor(0xAE00)]));
    assert!(
        t["steps"].as_array().unwrap().iter().all(|s| s.get("error").is_none()),
        "{}",
        t["steps"]
    );
    let casts: Vec<_> = t["observations"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|o| o.get("impacts").is_some())
        .collect();
    assert_eq!(casts.len(), 2, "{}", t["observations"]);
    assert_eq!(casts[0]["impacts"][0]["splash"].as_array().unwrap().len(), 1);
    assert_eq!(casts[1]["impacts"][0]["splash"].as_array().unwrap().len(), 1);
}
