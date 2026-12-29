use super::*;
use fnv_game::game::InstKey;

fn key(id: u32) -> InstKey {
    InstKey::Ref {
        reference: FormId(id),
    }
}

fn script(base: u32, name: &str, timer: &str, comparison: &str, pad: &str) -> Vec<u8> {
    let src = format!(
        "scn Pulse\n{pad}float {timer}
float firstRead
float secondRead
short started
short crossings
short deaths
float pageDelta
begin OnDeath
set deaths to deaths + 1
set {timer} to 4
end
begin GameMode
set firstRead to GetSecondsPassed
set secondRead to GetSecondsPassed
if started == 0
set started to 1
set {timer} to 4
endif
if {timer} > 0
set {timer} to {timer} - GetSecondsPassed
if {timer} {comparison} 0
set crossings to crossings + 1
SetStage {name} 31
endif
endif
end
begin MenuMode 1012
set pageDelta to GetSecondsPassed
end"
    );
    let mut bytes = compile_script(
        true,
        &load_env(),
        base + 1,
        "Pulse",
        &src,
        &[(name, base + 2, *b"QUST")],
    );
    // The shared fixture builds quest scripts. This one is an object script.
    let header = bytes.windows(4).position(|s| s == b"SCHR").unwrap();
    bytes[header + 6 + 16] = 0;
    bytes
}

fn room(base: u32, name: &str, timer: &str, pad: &str) -> Vec<u8> {
    let field = |sig, id: u32| sub(sig, id.to_le_bytes().to_vec());
    let npc = record(
        true,
        b"NPC_",
        0,
        base + 3,
        [sub(b"FULL", cstr(name)), field(b"SCRI", base + 1)].concat(),
    );
    let quest = record(
        true,
        b"QUST",
        0,
        base + 2,
        [
            sub(b"EDID", cstr(name)),
            sub(b"DATA", vec![1, 50]),
            sub(b"INDX", 31u16.to_le_bytes().to_vec()),
            sub(b"QSDT", vec![0]),
        ]
        .concat(),
    );
    let placed = (4..=5)
        .flat_map(|n| {
            record(
                true,
                b"ACHR",
                0,
                base + n,
                [field(b"NAME", base + 3), sub(b"DATA", vec![0; 24])].concat(),
            )
        })
        .collect();
    let cell = [
        record(true, b"CELL", 0, base, sub(b"EDID", cstr("Studio"))),
        cell_children(true, base, placed),
    ]
    .concat();
    build_plugin(
        true,
        vec![
            grup(true, *b"SCPT", 0, script(base, name, timer, "<", pad)),
            grup(true, *b"QUST", 0, quest),
            grup(true, *b"NPC_", 0, npc),
            grup(true, *b"CELL", 0, cell),
        ],
    )
}

fn start<'a>(
    data: &'a GameData,
    forms: &'a FormStore,
    refs: &'a RefTable,
    base: u32,
    dt: f64,
) -> Game<'a> {
    let mut g = Game::new(
        data,
        World::new(forms, refs, SimConfig::default()),
        GameConfig {
            frame_seconds: dt,
            ..Default::default()
        },
    );
    g.new_game();
    g.set_loaded([FormId(base)].into_iter().collect());
    g
}

#[test]
fn t154a_dead_and_living_cross_once() {
    for (base, name, timer, pad, slot) in [
        (3000, "PulseQuest", "remaining", "", 1),
        (6400, "Horloge", "duree", "short reserve\n", 2),
    ] {
        let (data, forms, refs, _) = load_game(true, room(base, name, timer, pad), "Watch.esm");
        for hz in [60, 30, 15] {
            let mut g = start(&data, &forms, &refs, base, 1. / hz as f64);
            g.tick();
            let dead = key(base + 4);
            let live = key(base + 5);
            assert_eq!(g.var(live, slot).num(), 4.);
            assert_eq!(g.var(dead, slot + 1).num(), 0.);
            assert!(g.kill(FormId(base + 4), None));
            assert_eq!(g.var(dead, slot + 5).num(), 1.);
            g.frames(4 * hz);
            let inst = &g.instances[&dead];
            eprintln!(
                "{hz}Hz prev={:?} last={:?} dt={} timer={}",
                inst.run_prev,
                inst.run_last,
                g.var(dead, slot + 1).num(),
                g.var(dead, slot).num()
            );
            for k in [dead, live] {
                assert!(g.var(k, slot).num() < 0.);
                assert_eq!(g.var(k, slot + 1), g.var(k, slot + 2));
                assert_eq!(g.var(k, slot + 4).num(), 1.);
            }
            assert!(g.quest_state(FormId(base + 2)).stages_done.contains(&31));
            g.frames(5);
            let stage_changes = g.events.iter().filter(|ev| {
                matches!(ev.kind, EventKind::StageSet { quest, stage: 31, .. } if quest == FormId(base + 2))
            });
            assert_eq!(stage_changes.count(), 1);
            assert_eq!(g.var(dead, slot + 4).num(), 1.);
            assert_eq!(g.var(dead, slot + 5).num(), 1.);
        }
    }
}

fn elapsed(g: &mut Game<'_>, inst: Option<InstKey>) -> f64 {
    let ctx = fnv_game::functions::Ctx {
        unit: "probe".into(),
        opcode: 0x100c,
        on: None,
        self_ref: None,
        action_ref: None,
        quest: None,
        inst,
        in_condition: false,
    };
    g.call_function(&ctx, &[]).num()
}

#[test]
fn t154a_clock_domain_and_long_sessions() {
    for (tes4, name) in [
        (true, "Time.esm"),
        (false, "FalloutNV.esm"),
        (false, "Fallout3.esm"),
        (false, "TaleOfTwoWastelands.esm"),
    ] {
        let (data, forms, refs, _) = load_game(tes4, build_plugin(tes4, vec![]), name);
        let mut g = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            GameConfig::default(),
        );
        assert_eq!(g.is_oblivion(), tes4);
        let k = InstKey::Effect { id: 42 };
        assert_eq!(elapsed(&mut g, None), 0.);
        assert_eq!(elapsed(&mut g, Some(k)), 0.);
        assert!(!g.instances.contains_key(&k));
        g.time = 256_123.003;
        g.mark_run(k, None);
        assert_eq!(elapsed(&mut g, Some(k)), 0.);
        for dt in [1. / 60., 0.019, 0.125, 0.25, 0.001] {
            let prev = g.time;
            g.time += dt;
            let want = if tes4 {
                f64::from((g.time - prev) as f32)
            } else {
                ((g.time * 64.).floor() - (prev * 64.).floor()) / 64.
            };
            if tes4 {
                assert_eq!(elapsed(&mut g, Some(k)), want);
            }
            g.mark_run(k, None);
            assert_eq!(elapsed(&mut g, Some(k)), want);
            assert_eq!(elapsed(&mut g, Some(k)), want);
            assert_eq!(
                g.instances[&k].run_last,
                Some(if tes4 {
                    g.time
                } else {
                    (g.time * 64.).floor() / 64.
                })
            );
        }
    }
}

fn reload<'a>(g: &Game<'a>) -> Game<'a> {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let saved = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
    Game::restore(
        g.data,
        World::restore(g.world.forms, g.world.placed, &saved.sim).unwrap(),
        g.cfg.clone(),
        &saved,
    )
    .unwrap()
}

#[test]
fn t154a_restore_at_boundaries() {
    let (data, forms, refs, _) =
        load_game(true, room(3000, "Beacon", "durationLeft", ""), "Beacon.esm");
    let k = key(3004);
    let mut g = start(&data, &forms, &refs, 3000, 1. / 60.);
    g.tick();
    assert!(g.kill(FormId(3004), None));
    g.frames(120);
    assert!(g.var(k, 1).num() > 1.);
    let mut g = reload(&g);
    g.frames(119);
    assert!((0.0..0.02).contains(&g.var(k, 1).num()));
    let mut g = reload(&g);
    g.tick();
    assert!(g.var(k, 1).num() < 0.);
    assert!(g.quest_state(FormId(3002)).stages_done.contains(&31));
    let mut g = reload(&g);
    g.frames(10);
    assert_eq!(g.var(k, 5).num(), 1.);
    assert_eq!(g.var(k, 6).num(), 1.);
    for hz in [16, 64] {
        let mut g = start(&data, &forms, &refs, 3000, 1. / hz as f64);
        g.frames(1 + 4 * hz);
        assert_eq!(g.var(k, 1).num(), 0.);
        let mut g = reload(&g);
        g.cfg.frame_seconds = 1. / 60.;
        g.frames(10);
        assert_eq!(g.var(k, 1).num(), 0.);
        assert!(!g.quest_state(FormId(3002)).stages_done.contains(&31));
    }
    let mut g = start(&data, &forms, &refs, 3000, 1. / 60.);
    g.frames(3);
    let old = fnv_game::functions::clock_now(g.time);
    let i = g.instances.get_mut(&k).unwrap();
    i.run_last = Some(old);
    i.run_prev = Some(old - 1. / 64.);
    let mut g = reload(&g);
    g.tick();
    assert_eq!(g.var(k, 2).num(), f64::from((g.time - old) as f32));
    g.tick();
    assert_eq!(g.var(k, 2).num(), f64::from(1f32 / 60.));
    let i = g.instances.get_mut(&k).unwrap();
    i.run_last = Some(g.time + 1.);
    let mut g = reload(&g);
    g.tick();
    assert_eq!(g.var(k, 2).num(), 0.);
}

#[test]
fn t154a_sparse_menu_and_lifecycle() {
    let (data, forms, refs, _) =
        load_game(true, room(3000, "StudioQuest", "tLeft", ""), "Studio.esm");
    let mut g = start(&data, &forms, &refs, 3000, 1. / 60.);
    let r = FormId(3004);
    let k = key(r.0);
    assert_eq!(g.var(k, 1).num(), 0.);
    g.tick();
    let first = g.time;
    g.scripts_held.insert(r);
    g.frames(5);
    assert_eq!(g.instances[&k].run_last, Some(first));
    assert_eq!(g.instances[&key(3005)].run_last, Some(g.time));
    g.scripts_held.remove(&r);
    g.tick();
    assert_eq!(g.var(k, 2).num(), f64::from((g.time - first) as f32));
    let now = g.time;
    let rem = g.var(k, 1);
    g.menu = Some(1012);
    g.frames(8);
    g.menu = None;
    g.loading = true;
    g.frames(2);
    g.loading = false;
    g.gaps.jip3.time_frozen = true;
    g.frames(6);
    assert_eq!(g.time, now);
    assert_eq!(g.var(k, 1), rem);
    g.gaps.jip3.time_frozen = false;
    g.world.set_enabled(r, false).unwrap();
    g.tick();
    assert!(g.var(k, 1).num() < rem.num());
    let last = g.var(k, 1);
    g.toggles.scripts_off = true;
    g.frames(3);
    assert_eq!(g.var(k, 1), last);
    g.toggles.scripts_off = false;
    g.set_loaded(Default::default());
    g.frames(3);
    assert_eq!(g.var(k, 1), last);
    g.set_loaded([FormId(3000)].into_iter().collect());
    g.world.set_deleted(r, true).unwrap();
    g.frames(3);
    assert_eq!(g.var(k, 1), last);
}

#[test]
fn t154a_winning_comparison_controls_exact_zero() {
    let base = 3000;
    let name = "Chronicle";
    let master = room(base, name, "tLeft", "");
    let mut patch = record(
        true,
        b"TES4",
        0,
        0,
        [
            sub(
                b"HEDR",
                [
                    1f32.to_le_bytes(),
                    0u32.to_le_bytes(),
                    2048u32.to_le_bytes(),
                ]
                .concat(),
            ),
            sub(b"MAST", cstr("First.esm")),
            sub(b"DATA", vec![0; 8]),
        ]
        .concat(),
    );
    patch.extend(grup(
        true,
        *b"SCPT",
        0,
        script(base, name, "tLeft", "<=", ""),
    ));
    let files = [
        Plugin::parse(&master, "First.esm".into()).unwrap(),
        Plugin::parse(&patch, "Second.esp".into()).unwrap(),
    ];
    for count in [1, 2] {
        let lo = LoadOrder::new(&files[..count]).unwrap();
        let schema =
            Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"))
                .unwrap();
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let data = GameData::build(
            &lo,
            &schema,
            load_env(),
            &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
            &refs,
        );
        let mut g = start(&data, &forms, &refs, base, 1. / 16.);
        g.frames(66);
        assert_eq!(g.var(key(base + 4), 1).num(), 0.);
        assert_eq!(
            g.quest_state(FormId(base + 2)).stages_done.contains(&31),
            count == 2
        );
    }
}

#[test]
fn t154a_page_restart_and_wait() {
    let mut bytes = room(3000, "Shift", "countdown", "");
    let unit = compile_script(
        true,
        &load_env(),
        4100,
        "Chime",
        "scn Chime\nfloat measured\nbegin GameMode\nset measured to GetSecondsPassed\nend",
        &[],
    );
    bytes.extend(grup(true, *b"SCPT", 0, unit));
    bytes.extend(grup(
        true,
        *b"QUST",
        0,
        record(
            true,
            b"QUST",
            0,
            4101,
            [
                sub(b"EDID", cstr("Bell")),
                sub(b"SCRI", 4100u32.to_le_bytes().to_vec()),
                sub(b"DATA", vec![1, 50]),
            ]
            .concat(),
        ),
    ));
    let (data, forms, refs, _) = load_game(true, bytes, "Chimes.esm");
    let mut g = start(&data, &forms, &refs, 3000, 1. / 60.);
    let q = FormId(4101);
    let inst = InstKey::Quest { quest: q };
    g.tick();
    let world = g.time;
    g.page_tick(1012);
    assert_eq!(g.var(key(3004), 7).num(), 0.);
    g.page_tick(1012);
    assert_eq!(g.var(key(3004), 7).num(), f64::from(1f32 / 60.));
    assert_eq!(g.time, world);
    assert_eq!(g.instances[&key(3004)].page_last, Some(g.page_time));
    g.mark_run(inst, Some(FormId(4100)));
    assert!(g.stop_quest(q));
    g.time += 0.037;
    assert!(g.start_quest(q));
    assert_eq!(g.instances[&inst].run_last, Some(g.time));
    assert_eq!(elapsed(&mut g, Some(inst)), 0.);
    g.menu = Some(1012);
    g.begin_rest(false, 2);
    g.run_quests_for_waited_hour(120.);
    assert_eq!(g.var(inst, 1).num(), 120.);
    assert_eq!(g.instances[&inst].run_last, Some(g.time));
    g.rest.end();
    g.menu = None;
    g.tick();
    g.mark_run(inst, Some(FormId(4100)));
    assert_eq!(elapsed(&mut g, Some(inst)), f64::from(1f32 / 60.));
}

#[test]
fn t154a_installed_death_timer_and_cold_progression() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").is_file() {
        dir.push("Data");
    }
    let files = [Plugin::open(&dir.join("Oblivion.esm")).unwrap()];
    let lo = LoadOrder::new(&files).unwrap();
    let schema =
        Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"))
            .unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(
        &lo,
        &schema,
        load_env(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    let actor = FormId(0x435b0);
    let quest = FormId(0x11f9d);
    let k = key(actor.0);
    let cell = refs.get(actor).unwrap().cell.unwrap();
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, Default::default()),
        GameConfig {
            frame_seconds: 0.066666668,
            answer_ok_boxes: true,
            ..Default::default()
        },
    );
    g.world.set_enabled(actor, true).unwrap();
    g.set_loaded([cell].into_iter().collect());
    g.tick();
    assert!(!g.quest_state(quest).stages_done.contains(&150));
    assert!(g.kill(actor, Some(FormId::PLAYER_REF)));
    // Installed fDyingTimer defers OnDeath. The dispatch tick may also
    // process the first GameMode decrement before control returns.
    for _ in 0..150 {
        if !g.is_dying(actor) {
            break;
        }
        g.tick();
    }
    assert!(!g.is_dying(actor));
    let armed = g.var(k, 14).num();
    assert!((3.9..=4.).contains(&armed), "timer after death {armed}");
    g.frames(30);
    let left = g.var(k, 14).num();
    assert!(left > 0. && left < 4., "remaining {left}");
    let mut g = reload(&g);
    assert!(g.is_dead(actor));
    assert!(!g.kill(actor, None));
    g.frames(31);
    assert!(g.var(k, 14).num() < 0.);
    assert!(g.quest_state(quest).stages_done.contains(&150));
    assert_eq!(
        g.events
            .iter()
            .filter(|ev| matches!(ev.kind,EventKind::StageSet{quest:q,stage:150,..} if q==quest))
            .count(),
        1
    );
    let mut g = reload(&g);
    g.frames(5);
    assert!(g.quest_state(quest).stages_done.contains(&150));
    for item in [FormId(0x120fb), FormId(0x120fc)] {
        assert_eq!(g.world.item_count(actor, item).unwrap(), 1);
    }
}
