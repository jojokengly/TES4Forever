//! A synthetic placed container, listener and optional moving interposer.
use super::*;
use fnv_esm::Plugin;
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
fn header(patch: bool) -> Vec<u8> {
    let mut body = sub(
        b"HEDR",
        &[1f32.to_le_bytes(), 18u32.to_le_bytes(), 0x9000u32.to_le_bytes()].concat(),
    );
    if patch {
        body.extend(sub(b"MAST", b"Source.esm\0"));
        body.extend(sub(b"DATA", &[0; 8]));
    }
    rec(b"TES4", 0, u32::from(!patch), &body)
}
fn script(id: u32, quest: u32, event: u16, kind: u16) -> Vec<u8> {
    // Begin event / SetStage <quest> 10 / End.
    let mut code = vec![29, 0, 0, 0, 16, 0, 6, 0];
    code.extend(event.to_le_bytes());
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
            sub(b"EDID", format!("Listener{id}\0").as_bytes()),
            sub(b"SCHR", &h),
            sub(b"SCDA", &code),
            sub(b"SCRO", &quest.to_le_bytes()),
        ]
        .concat(),
    )
}
fn spell(id: u32, sig: &[u8; 4], delivery: u8, power: u8) -> Vec<u8> {
    let mut info = [0; 16];
    info[4] = 10;
    info[12] = 1;
    let mut slot = [0; 24];
    slot[..4].copy_from_slice(sig);
    slot[4] = power;
    if matches!(sig, b"CHRM" | b"COHU" | b"COCR") {
        slot[12] = 3;
    }
    slot[16] = delivery;
    let mut body = [
        sub(b"EDID", format!("Signal{id}\0").as_bytes()),
        sub(b"SPIT", &info),
        sub(b"EFID", sig),
        sub(b"EFIT", &slot),
    ]
    .concat();
    if sig == b"SEFF" {
        let mut scit = [0; 16];
        scit[..4].copy_from_slice(&(id + 7).to_le_bytes());
        body.extend(sub(b"SCIT", &scit));
    }
    if sig == b"DRHE" {
        let mut first = slot;
        first[..4].copy_from_slice(b"OPEN");
        body = [
            sub(b"EDID", b"Mixed\0"),
            sub(b"SPIT", &info),
            sub(b"EFID", b"OPEN"),
            sub(b"EFIT", &first),
            sub(b"EFID", sig),
            sub(b"EFIT", &slot),
        ]
        .concat();
    }
    rec(b"SPEL", id, 0, &body)
}
pub(super) fn scene(
    b: u32,
    sig: &[u8; 4],
    range: u8,
    level: u8,
    patch: bool,
    actor: Option<ResolveBody>,
    distance: f32,
) -> (GameData, FormStore, RefTable) {
    scene_with_revision(b, sig, range, level, patch, actor, (distance, None))
}

fn scene_with_revision(
    b: u32,
    sig: &[u8; 4],
    range: u8,
    level: u8,
    patch: bool,
    actor: Option<ResolveBody>,
    layout: (f32, Option<Vec<u8>>),
) -> (GameData, FormStore, RefTable) {
    let (distance, revision) = layout;
    let mut raw = header(false);
    let command = matches!(sig, b"COCR" | b"COHU");
    let room = b + 1;
    let npc = [sub(b"EDID", b"Player\0"), sub(b"SPLO", &b.to_le_bytes())].concat();
    raw.extend(group(
        b"NPC_",
        0,
        &[
            rec(b"NPC_", 7, 0, &npc),
            rec(
                b"NPC_",
                b + 9,
                0,
                &[
                    sub(b"EDID", b"Walker\0"),
                    sub(b"FULL", if b % 2 == 0 { b"Walker\0" } else { b"Marcheur\0" }),
                    sub(b"DATA", &[20; 33]),
                    if command {
                        [sub(b"AIDT", &[90, 80, 50, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
                         sub(b"SCRI", &(b + 4).to_le_bytes())].concat()
                    } else { vec![] },
                    sub(b"ACBS", &[0, 0, 0, 0, 40, 0, 50, 0, 1, 0, 0, 0, 0, 0, 0, 0]),
                ]
                .concat(),
            ),
        ]
        .concat(),
    ));
    if command {
        let mut time = vec![];
        for (n, (name, v)) in [("GameHour", 12f32), ("GameDay", 8.), ("GameMonth", 2.),
            ("GameYear", 5.), ("GameDaysPassed", 1.), ("TimeScale", 30.)].into_iter().enumerate()
        {
            time.extend(rec(b"GLOB", b+30+n as u32, 0, &[
                sub(b"EDID", format!("{name}\0").as_bytes()), sub(b"FNAM", b"f"), sub(b"FLTV", &v.to_le_bytes())
            ].concat()));
        }
        raw.extend(group(b"GLOB", 0, &time));
        let mut acbs = [0; 16];
        acbs[10] = level.max(1);
        let data = [
            sub(b"EDID", b"Scout\0"),
            sub(b"ACBS", &acbs),
            sub(b"AIDT", &[90, 80, 50, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            sub(b"DATA", &[20; 20]),
            sub(b"SCRI", &(b + 4).to_le_bytes()),
        ].concat();
        raw.extend(group(b"CREA", 0, &rec(b"CREA", b+22, 0, &data)));
    }
    let name = if b % 2 == 0 { b"Case\0" } else { b"Etui\0" };
    raw.extend(group(
        b"CONT",
        0,
        &rec(
            b"CONT",
            b + 2,
            0,
            &[sub(b"FULL", name), sub(b"SCRI", &(b + 4).to_le_bytes())].concat(),
        ),
    ));
    let placed = |id: u32, base: u32, x: f32, tag: &[u8; 4]| {
        let mut pos = [0; 24];
        pos[..4].copy_from_slice(&x.to_le_bytes());
        let mut body = sub(b"NAME", &base.to_le_bytes());
        if tag == b"REFR" {
            let mut lock = [0; 12];
            lock[0] = level;
            body.extend(sub(b"XLOC", &lock));
        }
        body.extend(sub(b"DATA", &pos));
        rec(tag, id, 0, &body)
    };
    let mut refs = placed(20, 7, 0., b"ACHR");
    refs.extend(placed(b + 3, b + 2, distance, b"REFR"));
    if actor.is_some() {
        if command {
            let creature = sig == b"COCR";
            let base = if creature { b + 22 } else { b + 9 };
            let tag = if creature { b"ACRE" } else { b"ACHR" };
            let leveled = creature && range == 2;
            if leveled {
                let entry = [1u16.to_le_bytes().as_slice(), &[0; 2], &base.to_le_bytes(), &[1, 0, 0, 0]].concat();
                raw.extend(group(b"LVLC", 0, &rec(b"LVLC", b + 16, 0, &[
                    sub(b"EDID", b"Reserve\0"), sub(b"LVLD", &[0]), sub(b"LVLF", &[0]), sub(b"LVLO", &entry),
                ].concat())));
            }
            refs.extend(placed(b + 10, if leveled { b + 16 } else { base }, distance / 2., tag));
            refs.extend(placed(b + 19, if creature { b + 9 } else { b + 22 }, -distance / 2.,
                if creature { b"ACHR" } else { b"ACRE" }));

        } else if sig == b"SEFF" && range == 2 {
            // A selected actor and a second living actor behind it. The
            // surface behind both is occluded from the outward splash ray.
            let entry = [1u16.to_le_bytes().as_slice(), &[0; 2], &(b + 9).to_le_bytes(), &[1, 0, 0, 0]].concat();
            let list = [
                sub(b"EDID", b"Roster\0"),
                sub(b"LVLD", &[0]),
                sub(b"LVLF", &[0]),
                sub(b"LVLO", &entry),
            ]
            .concat();
            raw.extend(group(b"LVLC", 0, &rec(b"LVLC", b + 16, 0, &list)));
            refs.extend(placed(b + 10, b + 16, distance / 2., b"ACHR"));
            refs.extend(placed(b + 17, b + 9, distance - 10., b"ACHR"));
        } else {
            refs.extend(placed(b + 10, b + 9, distance / 2., b"ACHR"));
        }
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
    let mut effects = vec![];
    for (i, code) in [b"OPEN", b"FIDG", b"SEFF", b"DRHE", b"REFA", b"CHRM", b"COCR", b"COHU"].iter().enumerate() {
        // Slot +16 belongs to the leveled interposer in script scenes.
        if matches!(*code, b"CHRM" | b"COCR" | b"COHU") && sig != *code {
            continue;
        }
        let mut d = [0; 64];
        d[4..8].copy_from_slice(&1f32.to_le_bytes());
        d[12] = 1;
        effects.extend(rec(
            b"MGEF",
            b + 11 + i as u32,
            0,
            &[sub(b"EDID", &[code.as_slice(), &[0]].concat()), sub(b"DATA", &d)].concat(),
        ));
    }
    raw.extend(group(b"MGEF", 0, &effects));
    raw.extend(group(b"SPEL", 0, &spell(b, sig, range, 20)));
    use fnv_game::game::event;
    raw.extend(group(
        b"SCPT",
        0,
        &[
            script(b + 4, b + 5, event::ON_MAGIC_EFFECT_HIT, 0),
            script(b + 7, b + 6, event::SCRIPT_EFFECT_START, 256),
        ]
        .concat(),
    ));
    for id in [b + 5, b + 6] {
        raw.extend(group(
            b"QUST",
            0,
            &rec(
                b"QUST",
                id,
                0,
                &[
                    sub(b"EDID", format!("Marker{id}\0").as_bytes()),
                    sub(b"INDX", &10i16.to_le_bytes()),
                    sub(b"QSDT", &[0]),
                ]
                .concat(),
            ),
        ));
    }
    let mut plugins = vec![Plugin::parse(&raw, "Source.esm".into()).unwrap()];
    if patch {
        let mut bytes = header(true);
        if sig == b"COHU" {
            // A winning listener that immediately dispels its own source.
            let mut code = vec![29, 0, 0, 0, 16, 0, 6, 0];
            code.extend(event::ON_MAGIC_EFFECT_HIT.to_le_bytes());
            code.extend([9, 0, 0, 0, 0x42, 0x11, 5, 0, 1, 0, b'r', 1, 0, 17, 0, 0, 0]);
            let mut h = [0; 20];
            h[4] = 1;
            h[8] = code.len() as u8;
            h[18] = 1;
            bytes.extend(group(b"SCPT", 0, &rec(b"SCPT", b + 4, 0, &[
                sub(b"EDID", b"Cleanse\0"), sub(b"SCHR", &h), sub(b"SCDA", &code),
                sub(b"SCRO", &b.to_le_bytes()),
            ].concat())));
        }
        if sig == b"SEFF" && range == 1 {
            // A winning Lesser Power override. The first slot removes the
            // learned power, the second must still restore fatigue.
            let mut info = [0; 16];
            info[0] = 3;
            info[4] = 3;
            info[12] = 1;
            let mut seff = [0; 24];
            seff[..4].copy_from_slice(b"SEFF");
            seff[16] = 1;
            let mut scit = [0; 16];
            scit[..4].copy_from_slice(&(b + 7).to_le_bytes());
            let mut restore = seff;
            restore[..4].copy_from_slice(b"REFA");
            restore[4] = 10;
            let body = [
                sub(b"EDID", b"Relief\0"),
                sub(b"SPIT", &info),
                sub(b"EFID", b"SEFF"),
                sub(b"EFIT", &seff),
                sub(b"SCIT", &scit),
                sub(b"EFID", b"REFA"),
                sub(b"EFIT", &restore),
            ]
            .concat();
            bytes.extend(group(b"SPEL", 0, &rec(b"SPEL", b, 0, &body)));
            let mut code = vec![29, 0, 0, 0, 16, 0, 6, 0];
            code.extend(event::SCRIPT_EFFECT_START.to_le_bytes());
            code.extend([13, 0, 0, 0, 28, 0, 1, 0, 29, 16, 5, 0, 1, 0, b'r', 2, 0, 17, 0, 0, 0]);
            let mut h = [0; 20];
            h[4] = 2;
            h[8] = code.len() as u8;
            h[17] = 1;
            h[18] = 1;
            let body = [
                sub(b"EDID", b"Once\0"),
                sub(b"SCHR", &h),
                sub(b"SCDA", &code),
                sub(b"SCRO", &FormId::PLAYER_REF.0.to_le_bytes()),
                sub(b"SCRO", &b.to_le_bytes()),
            ]
            .concat();
            bytes.extend(group(b"SCPT", 0, &rec(b"SCPT", b + 7, 0, &body)));
        } else {
            bytes.extend(group(b"SPEL", 0, &spell(b, sig, range, 5)));
        }
        plugins.push(Plugin::parse(&bytes, "Revision.esp".into()).unwrap());
    }
    if let Some(bytes) = revision {
        plugins.push(Plugin::parse(&bytes, "Area.esp".into()).unwrap());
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
    let target = FormId(b + 3);
    let pose = RefPose {
        form_id: b + 3,
        position: [distance, 0., 0.],
        rotation: Iso::IDENTITY.rotation,
        scale: 1.,
    };
    let geometry = fnv_phys::RefCollision {
        base_sig: Some(*b"CONT"),
        objects: vec![block([4., 20., 75.])],
        water: vec![],
    };
    let entry = Entry {
        id: target,
        base: FormId(b + 2),
        door: None,
        speedtree: None,
        pose,
        geometry: Some(geometry),
    };
    let cell = Cell {
        drops: None,
        space: Space::Interior(room),
        land: None,
        water: None,
        entries: vec![entry],
    };
    let assets = Arc::new(Assets {
        cells: BTreeMap::from([(FormId(room), cell)]),
        grids: BTreeMap::new(),
        spaces: HashMap::new(),
        beds: Default::default(),
        creatures: BTreeMap::new(),
        unknown: BTreeMap::new(),
        diagnostics: BTreeMap::new(),
    });
    data.headless_navigation = Some(
        assets.new_spell_case(actor.unwrap_or(|_, _| Some(Body::walker(100., 1.))), |g| {
            let (_, mut p) = live(g, FormId::PLAYER_REF)?;
            p[2] += 60.;
            Some(p)
        }),
    );
    (data, forms, refs)
}
fn run(f: &(GameData, FormStore, RefTable), b: u32, actions: Value) -> Value {
    let input=runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"given":[{"kind":"place","ref":"player","cell":FormId(b+1).to_string(),"pos":[0,0,0]}],"actions":actions})).unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert_eq!(t["given_errors"], json!([]));
    t
}
fn cast(b: u32) -> Value {
    json!({"op":"cast_spell","spell":FormId(b).to_string(),"target":FormId(b+3).to_string()})
}
#[test]
fn aimed_projectile_observes_real_lock_and_listener() {
    let b = 0x5010;
    let f = scene(b, b"OPEN", 2, 20, false, None, 200.);
    let t = run(
        &f,
        b,
        json!([cast(b),{"op":"save_load"},{"op":"player_activate","target":FormId(b+3).to_string()}]),
    );
    assert!(t["steps"][0]["error"].is_null(), "{:?}", t["steps"]);
    assert_eq!(t["observations"][0]["impacts"][0]["unlocked"], true);
    assert_eq!(
        t["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "stage_set")
            .count(),
        1
    );
}

fn mana(t: &Value) -> f64 {
    t["final"]["player"]["oblivion"]["magicka"].as_f64().unwrap()
}
fn no_payment(f: &(GameData, FormStore, RefTable), b: u32, a: Value) -> String {
    let before = run(f, b, json!([]));
    let t = run(f, b, json!([a]));
    assert_eq!(mana(&t), mana(&before), "{:?}", t["steps"]);
    assert_eq!(
        t["final"]["player"]["oblivion_magic"],
        before["final"]["player"]["oblivion_magic"]
    );
    assert!(!t["events"].as_array().unwrap().iter().any(|e| e["kind"] == "stage_set"));
    t["steps"][0]["error"].as_str().unwrap().into()
}
#[test]
fn aimed_lock_boundaries_and_winning_override() {
    for (b, l, patch, expected) in [
        (0x5410, 0, false, true),
        (0x5501, 10, true, false),
        (0x5501, 10, false, true),
        (0x5710, 21, false, false),
        (0x5801, 100, false, false),
    ] {
        let f = scene(b, b"OPEN", 2, l, patch, None, 190.);
        let t = run(
            &f,
            b,
            json!([cast(b),{"op":"save_load"},cast(b),{"op":"player_activate","target":FormId(b+3).to_string()}]),
        );
        assert!(
            t["steps"].as_array().unwrap().iter().all(|s| s["error"].is_null()),
            "{:?}",
            t["steps"]
        );
        assert_eq!(t["observations"][0]["impacts"][0]["unlocked"], expected);
        assert_eq!(t["observations"][1]["impacts"][0]["unlocked"], false);
        let events = t["events"].as_array().unwrap();
        let activated = events.iter().find(|e| e["kind"] == "activated").unwrap();
        assert_eq!(activated["outcome"]["result"] == "locked", !expected, "{activated}");
        assert_eq!(events.iter().filter(|e| e["block"] == "onMagicEffectHit").count(), 2);
    }
}
#[test]
fn aimed_touch_reach_element_and_script_dispatch() {
    let b = 0x6011;
    for (sig, delivery) in [(b"OPEN", 1), (b"FIDG", 2), (b"SEFF", 1), (b"SEFF", 2)] {
        let f = scene(b, sig, delivery, 10, false, None, 90.);
        let t = run(&f, b, json!([cast(b)]));
        let o = &t["observations"][0];
        assert_eq!(o["impacts"][0]["landed"], true, "{:?}", t["steps"]);
        assert_eq!(o["impacts"][0]["unlocked"], false);
        assert_eq!(o["frames"] == 0, delivery == 1);
        let events = t["events"].as_array().unwrap();
        assert_eq!(events.iter().filter(|e| e["block"] == "onMagicEffectHit").count(), 1);
        assert_eq!(
            events.iter().filter(|e| e["kind"] == "stage_set").count(),
            if sig == b"SEFF" { 2 } else { 1 }
        );
    }
    let f = scene(b, b"OPEN", 1, 10, false, None, 180.);
    assert!(no_payment(&f, b, cast(b)).contains("range"));
}
#[test]
fn aimed_actor_interposes_before_commit_and_in_flight() {
    let b = 0x6130;
    let f = scene(b, b"OPEN", 2, 10, false, Some(|_, _| Some(Body::walker(100., 1.))), 220.);
    assert!(no_payment(&f, b, cast(b)).contains("unobstructed"));
    let mut actor = cast(b);
    actor["target"] = json!(FormId(b + 10).to_string());
    assert!(no_payment(&f, b, actor).contains("non-actor"));
    let f = scene(
        b,
        b"OPEN",
        2,
        10,
        false,
        Some(|g, _| {
            // Actor rises into the ray after release.
            Some(Body {
                radius: 10.,
                height: if g.frame == 0 { 25. } else { 130. },
                speed: 100.,
            })
        }),
        360.,
    );
    let start = run(&f, b, json!([]));
    let t = run(&f, b, json!([cast(b)]));
    let o = &t["observations"][0];
    assert_eq!(o["impacts"][0]["reason"], "obstructed", "{:?}", t["steps"]);
    assert_eq!(mana(&start) - mana(&t), o["magicka_cost"].as_f64().unwrap());
    assert!(!t["events"].as_array().unwrap().iter().any(|e| e["kind"] == "stage_set"));
}
#[test]
fn aimed_invalid_second_slot_program_and_removed_effect_cost_nothing() {
    let b = 0x7200;
    let mixed = scene(b, b"DRHE", 2, 10, false, None, 200.);
    // #127B1: DRHE dur=0 is admitted on spells and reports "obstructed" on non-actor REFR surfaces; dur>0 refuses pre-payment.
    let mt = run(&mixed, b, json!([cast(b)]));
    assert_eq!(mt["observations"][0]["impacts"][1]["reason"], "obstructed", "{mt}");
    let mut mixed_dur = mixed;
    mixed_dur.0.effect_items.get_mut(&FormId(b)).unwrap()[1].duration = 5;
    Arc::make_mut(mixed_dur.0.headless_magic.as_mut().unwrap())
        .spells
        .get_mut(&FormId(b))
        .unwrap()
        .effects[1]
        .duration = 5;
    assert!(no_payment(&mixed_dur, b, cast(b)).contains("unsupported"));
    let mut f = scene(b, b"SEFF", 2, 10, false, None, 200.);
    f.0.script_effects.remove(&(FormId(b), 0));
    assert!(no_payment(&f, b, cast(b)).contains("script effect"));
    let mut f = scene(b, b"OPEN", 2, 10, false, None, 200.);
    f.0.form_flags.insert(FormId(b + 11), fnv_esm::raw::record_flags::DELETED);
    assert!(no_payment(&f, b, cast(b)).contains("slot"));
    let mut missing = cast(b);
    missing["target"] = json!("MissingObject");
    no_payment(&f, b, missing);
}
#[test]
fn aimed_thin_wall_and_missing_body_refuse_admission() {
    let b = 0x6a20;
    let f = scene(b, b"OPEN", 2, 0, false, Some(|_, _| None), 190.);
    assert!(no_payment(&f, b, cast(b)).contains("coverage"));
    let mut w = PhysWorld::new(Default::default());
    for (id, x, width) in [(b, 100., 0.05), (b + 1, 120., 10.)] {
        let pose = RefPose {
            form_id: id,
            position: [x, 0., 0.],
            rotation: Iso::IDENTITY.rotation,
            scale: 1.,
        };
        assert_eq!(w.add_ref(&pose, &[block([width, 10., 10.])]).colliders, 1);
    }
    let hit = spell_geometry::first(&mut w, [0.; 3], [1., 0., 0.], 128.).unwrap();
    assert_eq!(hit.owner, fnv_game::ai::headless::SpellOwner::Object(FormId(b)));
}
#[test]
fn aimed_spell_rejects_resource_and_area_gaps() {
    let b = 0x6140;
    let mut f = scene(b, b"OPEN", 2, 10, false, None, 170.);
    let spell = Arc::get_mut(f.0.headless_magic.as_mut().unwrap())
        .unwrap()
        .spells
        .get_mut(&FormId(b))
        .unwrap();
    spell.effects[0].area = 5;
    f.0.effect_items.get_mut(&FormId(b)).unwrap()[0].area = 5;
    assert!(no_payment(&f, b, cast(b)).contains("area"));
    let mut f = scene(b, b"OPEN", 2, 10, false, None, 170.);
    Arc::get_mut(f.0.headless_magic.as_mut().unwrap())
        .unwrap()
        .spells
        .get_mut(&FormId(b))
        .unwrap()
        .cost = 10000;
    assert!(no_payment(&f, b, cast(b)).to_lowercase().contains("magicka"));
    let mut f = scene(b, b"OPEN", 2, 10, false, None, 170.);
    f.0.actors.get_mut(&FormId::PLAYER_BASE).unwrap().spells.clear();
    assert!(no_payment(&f, b, cast(b)).contains("does not know"));
}

#[test]
fn aimed_actor_impact_starts_indexed_touch_script_once() {
    let b = 0x6121;
    let f = scene(b, b"SEFF", 1, 0, false, Some(|_, _| Some(Body::walker(100., 1.))), 180.);
    let mut action = cast(b);
    action["target"] = json!(FormId(b + 10).to_string());
    let t = run(&f, b, json!([action]));
    assert!(t["steps"][0]["error"].is_null(), "{:?}", t["steps"]);
    let events = t["events"].as_array().unwrap();
    for kind in ["effect_started", "effect_finished"] {
        assert_eq!(
            events
                .iter()
                .filter(|e| e["kind"] == kind && e["target"] == FormId(b + 10).to_string())
                .count(),
            1
        );
    }
    assert_eq!(events.iter().filter(|e| e["kind"] == "stage_set").count(), 1);
}

fn at_actor(b: u32) -> Value {
    let mut a = cast(b);
    a["target"] = json!(FormId(b + 10).to_string());
    a
}

#[test]
fn aimed_actor_impact_touch_removal_does_not_lose_fatigue_or_repeat_payment() {
    for (b, debt) in [(0x7320, 7), (0x7431, 0)] {
        let mut f = scene(b, b"SEFF", 1, 0, true, Some(|_, _| Some(Body::walker(100., 1.))), 180.);
        // Learn through AddSpell rather than a permanent inherited slot.
        f.0.actors.get_mut(&FormId::PLAYER_BASE).unwrap().spells.clear();
        let actor = FormId(b + 10).to_string();
        let t = run(
            &f,
            b,
            json!([{"op":"add_spell","spell":FormId(b).to_string()},{"op":"damage_av","of":actor,"av":"Fatigue","value":debt},at_actor(b),{"op":"save_load"},{"op":"get_av","of":actor,"name":"Fatigue","label":"pool"},at_actor(b)]),
        );
        assert!(t["steps"][2]["error"].is_null(), "{:?}", t["steps"]);
        assert_eq!(
            t["observations"][0]["impacts"][1]["restored"], debt as f64,
            "{:?}",
            t["observations"]
        );
        assert_eq!(t["observations"][1]["value"], 50.);
        assert_eq!(t["steps"][5]["error"], "player does not know this spell", "{:?}", t["steps"]);
        assert!(!t["events"].as_array().unwrap().iter().any(|e| e["kind"] == "call_failed"));
    }
}

#[test]
fn aimed_actor_impact_projectile_distinct_surface_and_actor_expire_once() {
    let b = 0x7600;
    let mut f = scene(b, b"SEFF", 2, 0, false, Some(|_, _| Some(Body::walker(100., 1.))), 110.);
    let set = |f: &mut (GameData, FormStore, RefTable), area| {
        let slot = &mut f.0.effect_items.get_mut(&FormId(b)).unwrap()[0];
        slot.duration = 2;
        slot.area = area;
        let item = &mut Arc::get_mut(f.0.headless_magic.as_mut().unwrap())
            .unwrap()
            .spells
            .get_mut(&FormId(b))
            .unwrap()
            .effects[0];
        item.duration = 2;
        item.area = area;
    };
    set(&mut f, 5);
    let t = run(
        &f,
        b,
        json!([at_actor(b),{"op":"save_load"},{"op":"wait_frames","frames":150}]),
    );
    let hit = &t["observations"][0]["impacts"][0];
    assert_eq!(hit["started"], true, "{:?}", t["steps"]);
    assert_eq!(hit["base"], FormId(b + 9).to_string());
    assert_eq!(hit["splash"].as_array().unwrap().len(), 1, "{hit}");
    assert_eq!(hit["splash"][0]["actor"], FormId(b + 17).to_string(), "{hit}");
    let events = t["events"].as_array().unwrap();
    for k in ["effect_started", "effect_finished"] {
        assert_eq!(events.iter().filter(|x| x["kind"] == k).count(), 2);
    }
    // Unknown geometry must still reject extended areas before payment.
    set(&mut f, 300);
    let provider = f.0.headless_navigation.take();
    assert!(no_payment(&f, b, at_actor(b)).contains("geometry"));
    f.0.headless_navigation = provider;
    set(&mut f, 1);
    f.0.leveled_actors.get_mut(&FormId(b + 16)).unwrap().chance_none = 100;
    no_payment(&f, b, at_actor(b));
}

#[path = "charm_102_tests.rs"]
mod charm_102;
#[path = "command_108_tests.rs"]
mod command_108;
#[path = "area_127_tests.rs"]
mod area_127;
#[path = "drhe_dur0_127b1_tests.rs"]
mod drhe_dur0_127b1;
#[path = "extended_splash_142_tests.rs"]
mod extended_splash_142;
