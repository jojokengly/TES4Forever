//! #134 Targeted enchanted scroll delivery (`Action::CastScroll { item, target: Some(_) }`).
//! Covers Guardrails 1-3 and all seven AGENTS.md §4 generality controls.
use super::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::{data::GameData, oblivion_magic::OblivionMagicData, runner};
use fnv_sim::{FormStore, RefTable};
use serde_json::{json, Value};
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

fn tes4_hdr(masters: &[&str]) -> Vec<u8> {
    let mut body = sub(
        b"HEDR",
        &[1f32.to_le_bytes(), 18u32.to_le_bytes(), 0x9000u32.to_le_bytes()].concat(),
    );
    for m in masters {
        body.extend(sub(b"MAST", format!("{m}\0").as_bytes()));
        body.extend(sub(b"DATA", &[0; 8]));
    }
    rec(b"TES4", 0, u32::from(masters.is_empty()), &body)
}

fn listener_script(id: u32, quest: u32, event_code: u16, kind: u16) -> Vec<u8> {
    // Begin <event_code> / SetStage <quest> 10 / End.
    let mut code = vec![29, 0, 0, 0, 16, 0, 6, 0];
    code.extend(event_code.to_le_bytes());
    code.extend([
        14, 0, 0, 0, 0x39, 0x10, 10, 0, 2, 0, b'r', 1, 0, b'n', 10, 0, 0, 0, 17, 0, 0, 0,
    ]);
    let mut h = [0; 20];
    h[4] = 1;
    h[8] = code.len() as u8;
    h[16..18].copy_from_slice(&kind.to_le_bytes());
    h[18] = 1;
    rec(
        b"SCPT",
        id,
        0,
        &[
            sub(b"EDID", format!("Listen{id}\0").as_bytes()),
            sub(b"SCHR", &h),
            sub(b"SCDA", &code),
            sub(b"SCRO", &quest.to_le_bytes()),
        ]
        .concat(),
    )
}

fn scroll_ench(id: u32, sig: &[u8; 4], delivery: u8, ench_type: u32, scit_script: Option<u32>) -> Vec<u8> {
    let mut enit = [0u8; 16];
    enit[..4].copy_from_slice(&ench_type.to_le_bytes());
    let mut slot = [0u8; 24];
    slot[..4].copy_from_slice(sig);
    slot[4..8].copy_from_slice(&15u32.to_le_bytes()); // magnitude
    slot[12..16].copy_from_slice(&1u32.to_le_bytes()); // duration
    slot[16..20].copy_from_slice(&u32::from(delivery).to_le_bytes()); // range (0=Self,1=Touch,2=Target)
    let mut body = [
        sub(b"EDID", format!("ScrollEnch{id}\0").as_bytes()),
        sub(b"ENIT", &enit),
        sub(b"EFID", sig),
        sub(b"EFIT", &slot),
    ]
    .concat();
    if let Some(script) = scit_script {
        let mut scit = [0u8; 16];
        scit[..4].copy_from_slice(&script.to_le_bytes());
        body.extend(sub(b"SCIT", &scit));
    }
    rec(b"ENCH", id, 0, &body)
}

fn scroll_book(id: u32, ench: u32, name: &str, scroll_flag: u8) -> Vec<u8> {
    let mut data = [0u8; 10];
    data[0] = scroll_flag;
    data[1] = 0xFF; // no skill taught
    rec(
        b"BOOK",
        id,
        0,
        &[
            sub(b"EDID", format!("ScrollBook{id}\0").as_bytes()),
            sub(b"FULL", format!("{name}\0").as_bytes()),
            sub(b"DATA", &data),
            sub(b"ENAM", &ench.to_le_bytes()),
        ]
        .concat(),
    )
}

struct SceneSpec<'a> {
    base: u32,
    sig: &'a [u8; 4],
    delivery: u8,
    distance: f32,
    book_name: &'a str,
    acti_name: &'a str,
    interpose_actor: bool,
    override_ench: Option<(&'a [u8; 4], u8)>,
    scroll_flag: u8,
    ench_type: u32,
}

fn build_scene(spec: &SceneSpec<'_>) -> (GameData, FormStore, RefTable) {
    let b = spec.base;
    let room = b + 1;
    let acti_base = b + 2;
    let acti_ref = b + 3;
    let hit_script = b + 4;
    let quest = b + 5;
    let ench_id = b + 6;
    let book_id = b + 7;
    let seff_script = b + 8;
    let walker_base = b + 9;
    let walker_ref = b + 10;

    let mut raw = tes4_hdr(&[]);
    raw.extend(group(
        b"NPC_",
        0,
        &[
            rec(b"NPC_", 7, 0, &sub(b"EDID", b"Player\0")),
            rec(
                b"NPC_",
                walker_base,
                0,
                &[
                    sub(b"EDID", b"Walker\0"),
                    sub(b"FULL", b"Walker\0"),
                    sub(b"DATA", &[20; 33]),
                    sub(b"ACBS", &[0, 0, 0, 0, 40, 0, 50, 0, 1, 0, 0, 0, 0, 0, 0, 0]),
                ]
                .concat(),
            ),
        ]
        .concat(),
    ));
    raw.extend(group(
        b"ACTI",
        0,
        &rec(
            b"ACTI",
            acti_base,
            0,
            &[
                sub(b"EDID", b"Pillar\0"),
                sub(b"FULL", format!("{}\0", spec.acti_name).as_bytes()),
                sub(b"SCRI", &hit_script.to_le_bytes()),
            ]
            .concat(),
        ),
    ));
    raw.extend(group(b"QUST", 0, &rec(b"QUST", quest, 0, &sub(b"EDID", b"TestQ\0"))));
    raw.extend(group(
        b"SCPT",
        0,
        &[
            listener_script(hit_script, quest, fnv_game::game::event::ON_MAGIC_EFFECT_HIT, 0),
            listener_script(seff_script, quest, fnv_game::game::event::SCRIPT_EFFECT_START, 0x100),
        ]
        .concat(),
    ));

    let mut effects = vec![];
    for (i, code) in [b"FIDG", b"FRDG", b"DGSP", b"FOSP", b"OPEN", b"SEFF", b"CHRM", b"COCR", b"COHU", b"DRHE"]
        .iter()
        .enumerate()
    {
        let mut d = [0u8; 64];
        d[4..8].copy_from_slice(&1f32.to_le_bytes()); // base_cost
        d[12] = 1; // school
        effects.extend(rec(
            b"MGEF",
            b + 20 + i as u32,
            0,
            &[sub(b"EDID", &[code.as_slice(), &[0]].concat()), sub(b"DATA", &d)].concat(),
        ));
    }
    raw.extend(group(b"MGEF", 0, &effects));

    let scit = (*spec.sig == *b"SEFF").then_some(seff_script);
    raw.extend(group(
        b"ENCH",
        0,
        &scroll_ench(ench_id, spec.sig, spec.delivery, spec.ench_type, scit),
    ));
    raw.extend(group(
        b"BOOK",
        0,
        &scroll_book(book_id, ench_id, spec.book_name, spec.scroll_flag),
    ));

    let placed = |id: u32, base: u32, x: f32, tag: &[u8; 4]| {
        let mut pos = [0u8; 24];
        pos[..4].copy_from_slice(&x.to_le_bytes());
        rec(
            tag,
            id,
            0,
            &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &pos)].concat(),
        )
    };
    let mut refs = placed(20, 7, 0., b"ACHR");
    refs.extend(placed(acti_ref, acti_base, spec.distance, b"REFR"));
    if spec.interpose_actor {
        refs.extend(placed(walker_ref, walker_base, spec.distance / 2., b"ACHR"));
    }
    raw.extend(group(
        b"CELL",
        0,
        &[
            rec(b"CELL", room, 0, &sub(b"DATA", &[1])),
            group(&room.to_le_bytes(), 6, &group(&room.to_le_bytes(), 8, &refs)),
        ]
        .concat(),
    ));

    let mut plugins = vec![Plugin::parse(&raw, "ScrollTest.esm".into()).unwrap()];
    if let Some((ov_sig, ov_delivery)) = spec.override_ench {
        let mut ov = tes4_hdr(&["ScrollTest.esm"]);
        let ov_scit = (*ov_sig == *b"SEFF").then_some(seff_script);
        ov.extend(group(
            b"ENCH",
            0,
            &scroll_ench(ench_id, ov_sig, ov_delivery, 0, ov_scit),
        ));
        plugins.push(Plugin::parse(&ov, "ScrollOverride.esp".into()).unwrap());
    }
    let lo = LoadOrder::new(&plugins).unwrap();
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
    data.headless_magic = Some(Arc::new(OblivionMagicData::load_from_load_order(&lo).unwrap()));

    let pose = RefPose {
        form_id: acti_ref,
        position: [spec.distance, 0., 0.],
        rotation: Iso::IDENTITY.rotation,
        scale: 1.,
    };
    let entry = Entry {
        id: FormId(acti_ref),
        base: FormId(acti_base),
        door: None,
        speedtree: None,
        pose,
        geometry: Some(fnv_phys::RefCollision {
            base_sig: Some(*b"ACTI"),
            objects: vec![block([4., 20., 75.])],
            water: vec![],
        }),
    };
    let assets = Arc::new(Assets {
        cells: BTreeMap::from([(
            FormId(room),
            Cell {
                space: Space::Interior(room),
                land: None,
                water: None,
                entries: vec![entry],
                drops: None,
            },
        )]),
        grids: BTreeMap::new(),
        spaces: HashMap::new(),
        beds: Default::default(),
        creatures: BTreeMap::new(),
        unknown: BTreeMap::new(),
        diagnostics: BTreeMap::new(),
    });
    data.headless_navigation = Some(assets.new_spell_case(
        |_, _| Some(Body::walker(100., 1.)),
        |g| {
            let (_, mut p) = live(g, FormId::PLAYER_REF)?;
            p[2] += 60.;
            Some(p)
        },
    ));
    (data, forms, refs)
}

fn run_actions(f: &(GameData, FormStore, RefTable), b: u32, count: u32, actions: Value) -> Value {
    let mut given = vec![json!({"kind":"place","ref":"player","cell":FormId(b+1).to_string(),"pos":[0,0,0]})];
    if count > 0 {
        given.push(json!({"kind":"item_count","of":"player","item":FormId(b+7).to_string(),"count":count}));
    }
    let input = runner::parse_input_value(&json!({
        "format": runner::ACTIONS_FORMAT,
        "given": given,
        "actions": actions,
    }))
    .unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert_eq!(t["given_errors"], json!([]));
    t
}

fn cast_scroll_action(b: u32, target: u32) -> Value {
    json!({"op":"cast_scroll","item":FormId(b+7).to_string(),"target":FormId(target).to_string()})
}

fn count_action(b: u32, label: &str) -> Value {
    json!({"op":"call","line":format!("player.GetItemCount {}", FormId(b+7)),"label":label})
}

fn obs_val(t: &Value, label: &str) -> f64 {
    t["observations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["label"] == label)
        .unwrap()["value"]
        .as_f64()
        .unwrap()
}

fn mana(t: &Value) -> f64 {
    t["final"]["player"]["oblivion"]["magicka"].as_f64().unwrap()
}

fn xp(t: &Value) -> Value {
    t["final"]["player"]["oblivion"]["skill_xp"].clone()
}

fn assert_zero_consumption(f: &(GameData, FormStore, RefTable), b: u32, count: u32, action: Value) -> String {
    let before = run_actions(f, b, count, json!([count_action(b, "c")]));
    let t = run_actions(f, b, count, json!([action, count_action(b, "c")]));
    assert_eq!(obs_val(&t, "c"), f64::from(count), "scroll must not be consumed: {:?}", t["steps"]);
    assert_eq!(mana(&t), mana(&before), "zero magicka must be debited");
    assert_eq!(xp(&t), xp(&before), "zero skill XP must be awarded");
    assert!(!t["events"].as_array().unwrap().iter().any(|e| e["kind"] == "item_removed"));
    assert!(!t["events"].as_array().unwrap().iter().any(|e| e["kind"] == "stage_set"));
    t["steps"][0]["error"].as_str().unwrap().to_owned()
}

#[test]
fn targeted_scroll_controls_1_to_7() {
    // Controls 1, 2, 3, 6: OnTarget/OnTouch FIDG/FOSP/OPEN/SEFF onto synthetic ACTI,
    // renamed display data, and remapped FormID bases (0x7100, 0x8301).
    for (base, sig, delivery, book_name, acti_name, dist) in [
        (0x7100, b"FIDG", 2, "Translated Scroll", "Translated Pillar", 200.),
        (0x7200, b"FOSP", 2, "Fortify Magicka Scroll", "Column", 200.),
        (0x7300, b"OPEN", 2, "Open Scroll", "Gate", 180.),
        (0x7400, b"SEFF", 2, "Script Scroll", "Altar", 180.),
        (0x8301, b"FOSP", 1, "Touch Fortify", "Obelisk", 80.),
    ] {
        let f = build_scene(&SceneSpec {
            base,
            sig,
            delivery,
            distance: dist,
            book_name,
            acti_name,
            interpose_actor: false,
            override_ench: None,
            scroll_flag: 1,
            ench_type: 0,
        });
        let before = run_actions(&f, base, 2, json!([]));
        // Control 7: carry 2 copies, cast once, cold save/load, cast second, verify 3rd fails closed.
        let t = run_actions(
            &f,
            base,
            2,
            json!([
                cast_scroll_action(base, base + 3),
                count_action(base, "after_1"),
                {"op": "save_load"},
                count_action(base, "after_load"),
                cast_scroll_action(base, base + 3),
                count_action(base, "after_2"),
                cast_scroll_action(base, base + 3),
            ]),
        );
        assert!(t["steps"][0]["error"].is_null(), "{:?}", t["steps"]);
        assert!(t["steps"][4]["error"].is_null(), "{:?}", t["steps"]);
        assert!(t["steps"][6]["error"].is_string(), "3rd cast with 0 scrolls must fail");
        assert_eq!(obs_val(&t, "after_1"), 1.0);
        assert_eq!(obs_val(&t, "after_load"), 1.0);
        assert_eq!(obs_val(&t, "after_2"), 0.0);
        assert_eq!(t["observations"][0]["magicka_cost"], json!(0.0));
        assert_eq!(t["observations"][0]["committed"], json!(true));
        assert_eq!(t["observations"][0]["impacts"][0]["landed"], json!(true));
        assert_eq!(t["observations"][0]["frames"] == 0, delivery == 1);
        assert_eq!(mana(&t), mana(&before));
        assert_eq!(xp(&t), xp(&before));
        let hit_events = t["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["block"] == "onMagicEffectHit")
            .count();
        assert_eq!(hit_events, 2, "exactly 2 hits across 2 casts (zero replay on save_load)");
    }

    // Control 4: winning override flips OnTarget -> OnSelf (refused, 0 consumed)
    // and flips FIDG -> FRDG (takes effect without recompiling).
    let b_ov = 0x7500;
    let f_self = build_scene(&SceneSpec {
        base: b_ov,
        sig: b"FIDG",
        delivery: 2,
        distance: 200.,
        book_name: "Override Scroll",
        acti_name: "Pillar",
        interpose_actor: false,
        override_ench: Some((b"FIDG", 0)),
        scroll_flag: 1,
        ench_type: 0,
    });
    assert!(assert_zero_consumption(&f_self, b_ov, 1, cast_scroll_action(b_ov, b_ov + 3)).contains("self"));

    let b_ov2 = 0x7600;
    let f_frdg = build_scene(&SceneSpec {
        base: b_ov2,
        sig: b"FIDG",
        delivery: 2,
        distance: 200.,
        book_name: "Override Scroll",
        acti_name: "Pillar",
        interpose_actor: false,
        override_ench: Some((b"FRDG", 2)),
        scroll_flag: 1,
        ench_type: 0,
    });
    let t_ov = run_actions(&f_frdg, b_ov2, 1, json!([cast_scroll_action(b_ov2, b_ov2 + 3)]));
    assert!(t_ov["steps"][0]["error"].is_null(), "{:?}", t_ov["steps"]);
    assert_eq!(
        t_ov["observations"][0]["impacts"][0]["effect"],
        json!(FormId(b_ov2 + 21)),
        "override FRDG MGEF (+21) must fire instead of FIDG (+20): {:?}",
        t_ov["observations"][0]
    );
}

#[test]
fn targeted_scroll_zero_consumption_errors_and_spel_only_guards() {
    // Guardrail 2: SPEL-only effects (CHRM, COCR, COHU, DRHE dur=0) must be refused on aimed scrolls (0 consumed).
    for (offset, sig) in [(0, b"CHRM"), (0x100, b"COCR"), (0x200, b"COHU"), (0x300, b"DRHE")] {
        let b = 0x8000 + offset;
        let f = build_scene(&SceneSpec {
            base: b,
            sig,
            delivery: 2,
            distance: 180.,
            book_name: "Guard Scroll",
            acti_name: "Pillar",
            interpose_actor: true,
            override_ench: None,
            scroll_flag: 1,
            ench_type: 0,
        });
        let err = assert_zero_consumption(&f, b, 1, cast_scroll_action(b, b + 10));
        assert!(err.contains("unsupported aimed scroll effect"), "unexpected err for {sig:?}: {err}");
    }

    // Control 5 & Guardrail 1: obstructed, out-of-range, unowned, missing geometry, non-scroll BOOK, non-scroll ENCH.
    let b = 0x8400;
    let f_obs = build_scene(&SceneSpec {
        base: b,
        sig: b"FIDG",
        delivery: 2,
        distance: 220.,
        book_name: "Blocked",
        acti_name: "Pillar",
        interpose_actor: true,
        override_ench: None,
        scroll_flag: 1,
        ench_type: 0,
    });
    assert!(assert_zero_consumption(&f_obs, b, 1, cast_scroll_action(b, b + 3)).contains("unobstructed"));

    let b_rng = 0x8500;
    let f_rng = build_scene(&SceneSpec {
        base: b_rng,
        sig: b"FIDG",
        delivery: 1,
        distance: 180.,
        book_name: "FarTouch",
        acti_name: "Pillar",
        interpose_actor: false,
        override_ench: None,
        scroll_flag: 1,
        ench_type: 0,
    });
    assert!(assert_zero_consumption(&f_rng, b_rng, 1, cast_scroll_action(b_rng, b_rng + 3)).contains("range"));

    let b_unown = 0x8600;
    let f_unown = build_scene(&SceneSpec {
        base: b_unown,
        sig: b"FIDG",
        delivery: 2,
        distance: 200.,
        book_name: "Unowned",
        acti_name: "Pillar",
        interpose_actor: false,
        override_ench: None,
        scroll_flag: 1,
        ench_type: 0,
    });
    assert!(assert_zero_consumption(&f_unown, b_unown, 0, cast_scroll_action(b_unown, b_unown + 3)).contains("carried scroll"));

    let mut f_nogeo = build_scene(&SceneSpec {
        base: 0x8700,
        sig: b"FIDG",
        delivery: 2,
        distance: 200.,
        book_name: "NoGeo",
        acti_name: "Pillar",
        interpose_actor: false,
        override_ench: None,
        scroll_flag: 1,
        ench_type: 0,
    });
    f_nogeo.0.headless_navigation = None;
    assert!(assert_zero_consumption(&f_nogeo, 0x8700, 1, cast_scroll_action(0x8700, 0x8703)).contains("geometry"));

    let f_book = build_scene(&SceneSpec {
        base: 0x8800,
        sig: b"FIDG",
        delivery: 2,
        distance: 200.,
        book_name: "NotScroll",
        acti_name: "Pillar",
        interpose_actor: false,
        override_ench: None,
        scroll_flag: 0,
        ench_type: 0,
    });
    assert!(assert_zero_consumption(&f_book, 0x8800, 1, cast_scroll_action(0x8800, 0x8803)).contains("carried scroll"));
}

#[test]
fn installed_vahtacen_scroll_records_validate() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let data_dir = Path::new(&root).join("Data");
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let plugins = [Plugin::open(data_dir.join("Oblivion.esm")).unwrap()];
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
    let magic = Arc::new(OblivionMagicData::load_from_load_order(&lo).unwrap());
    data.headless_magic = Some(magic.clone());
    // Confirm all four Vahtacen scrolls are Scroll-type BOOK -> Scroll ENCH records
    // with exact Oblivion.esm aimed deliveries (DGSP is OnTouch; the other three OnTarget).
    for (book, expected_sig, expected_delivery) in [
        (0x0008_88BE, b"FIDG", fnv_game::oblivion_magic::CastDelivery::OnTarget),
        (0x0008_88E6, b"FRDG", fnv_game::oblivion_magic::CastDelivery::OnTarget),
        (0x0008_8883, b"DGSP", fnv_game::oblivion_magic::CastDelivery::OnTouch),
        (0x0000_8874, b"FOSP", fnv_game::oblivion_magic::CastDelivery::OnTarget),
    ] {
        let id = FormId(book);
        assert!(data.book_def(id).is_some_and(|b| b.scroll), "not a scroll: {id}");
        let ench_id = data.book_enchantments[&id];
        let ench = &magic.enchantments[&ench_id];
        assert_eq!(ench.enchantment_type, fnv_game::oblivion_magic::EnchantmentType::Scroll);
        assert_eq!(&ench.effects[0].effect_sig, expected_sig);
        assert_eq!(
            ench.effects[0].delivery,
            expected_delivery,
            "unexpected delivery for {id}: {:?}",
            ench.effects[0].delivery
        );
    }
    let _ = forms;
}
