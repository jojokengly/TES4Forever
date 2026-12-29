//! Standalone sentence service and live isolation.
use super::super::{
    t141s_fixture_given_tests::{sub, tes4_rec as rec, tes4_top as top},
    *,
};
use crate::oblivion_systems as jail;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_script::FunctionTable;
use std::path::Path;

const PC: FormId = FormId::PLAYER_REF;
fn data(plugins: Vec<Plugin>) -> (GameData, FormStore, RefTable) {
    let schema = Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion")).unwrap();
    let lo = LoadOrder::new(&plugins).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let catalogue = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    (GameData::build(&lo, &schema, FunctionTable::builtin().unwrap(), &catalogue, &refs), forms, refs)
}
fn num(x: u32) -> Vec<u8> {
    x.to_le_bytes().to_vec()
}
fn room(id: u32, inside: bool, refs: Vec<u8>) -> Vec<u8> {
    let group = |kind: u32, b: &[u8]| {
        let mut r = top(&id.to_le_bytes(), b);
        r[12..16].copy_from_slice(&num(kind));
        r
    };
    let mut cell = rec(b"CELL", id, &sub(b"DATA", vec![inside as u8]));
    if inside {
        cell[8..12].copy_from_slice(&num(crate::crime::FORM_CANT_WAIT));
    }
    [cell, group(6, &group(8, &refs))].concat()
}
fn placed(id: u32, base: u32, extra: Vec<u8>) -> Vec<u8> {
    rec(
        if id == 20 { b"ACHR" } else { b"REFR" },
        id,
        &[sub(b"NAME", num(base)), extra, sub(b"DATA", vec![0; 24])].concat(),
    )
}
fn exercise(b: u32, patch: bool, test: impl FnOnce(&mut Game<'_>)) {
    let header = || rec(b"TES4", 0, &sub(b"HEDR", [num(1f32.to_bits()), num(18), num(0x800)].concat()));
    let mut raw = header();
    raw.extend(top(b"NPC_", &rec(b"NPC_", 7, &sub(b"EDID", b"Player\0".to_vec()))));
    raw.extend(top(b"STAT", &rec(b"STAT", 4, &sub(b"EDID", b"Marker\0".to_vec()))));
    raw.extend(top(b"MISC", &rec(b"MISC", b + 8, &sub(b"DATA", vec![0; 8]))));
    let furn = |sleep: bool| {
        top(
            b"FURN",
            &rec(
                b"FURN",
                b,
                &[
                    sub(b"FULL", if b == 0x9100 { b"Cot\0".to_vec() } else { b"Lit\0".to_vec() }),
                    sub(b"MNAM", num(if sleep { 0x80000001 } else { 0x40000001 })),
                ]
                .concat(),
            ),
        )
    };
    raw.extend(furn(true));
    let mut globals = vec![];
    for (i, (name, value)) in [
        ("GameYear", 1f32),
        ("GameMonth", 2.),
        ("GameDay", 4.),
        ("GameHour", 9.),
        ("GameDaysPassed", 20.),
        ("TimeScale", 30.),
    ]
    .into_iter()
    .enumerate()
    {
        globals.extend(rec(
            b"GLOB",
            b + 20 + i as u32,
            &[
                sub(b"EDID", format!("{name}\0").into_bytes()),
                sub(b"FNAM", vec![b'f']),
                sub(b"FLTV", num(value.to_bits())),
            ]
            .concat(),
        ));
    }
    raw.extend(top(b"GLOB", &globals));
    let link = sub(b"XTEL", [num(b + 5), num(80f32.to_bits()), vec![0; 16], num(1f32.to_bits())].concat());
    raw.extend(top(
        b"CELL",
        &[
            room(b + 2, true, [placed(20, 7, vec![]), placed(b + 1, b, vec![]), placed(b + 3, 4, link)].concat()),
            room(b + 4, false, placed(b + 5, 4, vec![])),
            room(b + 6, false, placed(b + 7, 4, vec![])),
        ]
        .concat(),
    ));
    let mut plugins = vec![Plugin::parse(&raw, "Oblivion.esm".into()).unwrap()];
    if patch {
        let mut h = header();
        let master = [sub(b"MAST", b"Oblivion.esm\0".to_vec()), sub(b"DATA", vec![0; 8])].concat();
        h.extend(master);
        let len = h.len() - 20;
        h[4..8].copy_from_slice(&num(len as u32));
        h.extend(furn(false));
        plugins.push(Plugin::parse(&h, "Patch.esp".into()).unwrap());
    }
    let (data, forms, mut refs) = data(plugins);
    // The fixture authors CELL groups directly. Supply the exterior index
    // normally built from their enclosing WRLD and grid coordinates.
    let world = FormId(b + 9);
    refs.cell_world.insert(FormId(b + 4), world);
    refs.cell_world.insert(FormId(b + 6), world);
    refs.world_grid.entry(world).or_default().extend([((0, 0), FormId(b + 4)), ((1, 0), FormId(b + 6))]);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.world.get(PC).unwrap();
    g.player_entered(Some(FormId(b + 2)));
    g.oblivion_scripts.crime_gold = 200;
    g.oblivion_scripts.jail_cell_override = Some(FormId(b + 2));
    g.world.add_item(PC, FormId(b + 8), 3).unwrap();
    jail::record_stolen_item(&mut g, FormId(b + 8), 1);
    jail::send_player_to_jail(&mut g, 0);
    assert_eq!(g.oblivion_scripts.pending_jail_days, 2);
    assert_eq!(g.cell_of(PC), Some(FormId(b + 2)));
    assert_eq!(jail::resolve_prison_exterior_destination(&g).unwrap().0, FormId(b + 4));
    test(&mut g)
}
fn hand(b: u32) -> Action {
    Action::PlayerActivate { target: FormId(b + 1).to_string(), actor: None, label: None }
}
fn state() -> RunState {
    RunState { standalone: true, ..Default::default() }
}
#[test]
fn sentence_once_translated_remapped_and_cold() {
    for b in [0x9100, 0xb500] {
        exercise(b, false, |g| {
            let mut st = state();
            save_and_load(g, true).unwrap();
            let days = g.world.calendar().unwrap().days_passed;
            assert!(g.oblivion_scripts.player_in_jail);
            step(g, &mut st, &hand(b)).unwrap();
            assert!(!g.oblivion_scripts.player_in_jail);
            assert_eq!(g.world.peek(PC).unwrap().pos, [80., 0., 0.]);
            assert_eq!(g.cell_of(PC), Some(FormId(b + 4)));
            assert!(g.loaded_cells.contains(&FormId(b + 4)));
            assert!(st.bed.is_none() && !g.in_menu());
            assert!(step(g, &mut st, &Action::ConfirmSleep { hours: Some(1) }).is_err());
            assert_eq!(g.player_heading, Some(1.));
            save_and_load(g, true).unwrap();
            let _ = step(g, &mut st, &hand(b));
            assert_eq!(g.world.calendar().unwrap().days_passed, days + 2.);
            assert_eq!(g.oblivion_scripts.pending_jail_days, 0);
            assert_eq!(g.oblivion_scripts.jail_cell_override, None);
            assert_eq!(g.oblivion_scripts.crime_gold, 0);
            assert_eq!(g.oblivion_world.evidence_chest.count(FormId(b + 8)), 1);
            assert_eq!(g.world.item_count(PC, FormId(b + 8)).unwrap(), 2);
        });
    }
}
#[test]
fn refusal_missing_exit_override_or_live() {
    let b = 0x9100;
    for case in 0..8 {
        exercise(b, case == 0, |g| {
            let mut st = state();
            match case {
                0 => assert_eq!(g.data.furniture[&FormId(b)], 0x40000001),
                1 => g.world.set_enabled(FormId(b + 5), false).unwrap(),
                2 => g.oblivion_scripts.jail_cell_override = Some(FormId(b + 10)),
                3 => st.standalone = false,
                5 => g.world.set_deleted(FormId(b + 5), true).unwrap(),
                6 => g.world.set_enabled(FormId(b + 1), false).unwrap(),
                4 => g.world.set_enabled(FormId(b + 3), false).unwrap(),
                _ => g.world.get(FormId(b + 1)).unwrap().pos[0] = 300.,
            }
            let _ = step(g, &mut st, &hand(b));
            assert!(g.oblivion_scripts.player_in_jail);
            assert_eq!(g.oblivion_scripts.pending_jail_days, 2);
            assert_eq!(g.cell_of(PC), Some(FormId(b + 2)));
            assert!(st.bed.is_none());
        });
    }
}

#[test]
fn ordinary_rest_is_still_vetoed_and_live_does_not_release() {
    let b = 0x9100;
    exercise(b, false, |g| {
        let _ = apply_now(g, &mut Applier::default(), &hand(b));
        assert!(g.oblivion_scripts.player_in_jail);
        g.oblivion_scripts.player_in_jail = false;
        let mut st = state();
        st.confirm_bed = true;
        assert!(g.cant_wait_here().is_some());
        assert!(matches!(step(g, &mut st, &hand(b)), Err(e) if e.contains("cannot rest here")));
        assert!(st.bed.is_none());
        assert_eq!(g.cell_of(PC), Some(FormId(b + 2)));
    });
}

// Optional private gameplay replay. The input supplies actions and load order,
// never a release destination. Compare the actual cells around the activation.
#[test]
fn installed_sentence_replay() {
    let Ok(path) = std::env::var("NVF_JAIL_REPLAY") else {
        return;
    };
    let root = std::path::PathBuf::from(std::env::var("NVF_OBLIVION_DATA").unwrap()).join("Data");
    let mut raw: Json = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let plugins = raw["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| Plugin::open(root.join(p.as_str().unwrap())).unwrap())
        .collect();
    let (data, forms, refs) = data(plugins);
    let actions = raw["actions"].as_array_mut().unwrap();
    let bed = actions.iter().rposition(|v| v["op"] == "player_activate").unwrap();
    actions.insert(bed, json!({"op":"get_ref","of":"player","label":"intake"}));
    let trace = run(&data, &forms, &refs, &parse_input_value(&raw).unwrap()).unwrap();
    assert_eq!(trace["given_errors"], json!([]));
    for s in trace["steps"].as_array().unwrap() {
        assert!(s["error"].is_null(), "{s}");
    }
    let obs = |name: &str| trace["observations"].as_array().unwrap().iter().find(|v| v["label"] == name).unwrap();
    let before = obs("intake");
    let after = obs("released");
    assert_eq!(obs("jailed")["value"], 1.);
    assert!(before["cell"].is_string() && after["cell"].is_string());
    assert_ne!(before["cell"], after["cell"], "{before} -> {after}");
    eprintln!("intake {before}, released {after}");
    assert!(trace["events"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| !matches!(e["kind"].as_str(), Some("script_error" | "call_failed"))));
}
