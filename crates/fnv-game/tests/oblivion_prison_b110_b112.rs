//! Generic regression tests for TES4 Oblivion `B110` (`fQuestDelayTime` quest script
//! variable), `B111` (explicit `TCLT` link precedence and `GOODBYE` self-link loop
//! termination), and `B112` (NPC ownership/faction unlocking of non-key-required locked
//! doors), using synthetic TES4 and Fallout plugins with remapped IDs, negative controls,
//! and save/reload persistence.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::game::{ActMode, Game, GameConfig};
use fnv_game::trace::EventKind;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

fn sub(sig: &[u8; 4], data: Vec<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(&data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

fn record(tes4: bool, sig: &[u8; 4], flags: u32, fid: u32, body: Vec<u8>) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&fid.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&body);
    out
}

fn grup(tes4: bool, label: [u8; 4], gtype: u32, body: Vec<u8>) -> Vec<u8> {
    let hdr = if tes4 { 20u32 } else { 24u32 };
    let mut out = Vec::new();
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&(hdr + body.len() as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(&body);
    out
}

fn cell_children(tes4: bool, cell_fid: u32, persistent: Vec<u8>) -> Vec<u8> {
    let p_grup = grup(tes4, cell_fid.to_le_bytes(), 8, persistent);
    grup(tes4, cell_fid.to_le_bytes(), 6, p_grup)
}

fn build_plugin(tes4: bool, groups: Vec<Vec<u8>>) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&0i32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut out = record(tes4, b"TES4", 1, 0, sub(b"HEDR", hedr));
    for g in groups {
        out.extend(g);
    }
    out
}

fn load_game(tes4: bool, bytes: Vec<u8>, name: &str) -> (GameData, FormStore, RefTable, FunctionTable) {
    let plugins = [Plugin::parse(&bytes, name.into()).expect("parse synthetic plugin")];
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 { fnv_esm::HeaderFormat::Tes4 } else { fnv_esm::HeaderFormat::Fallout },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin table");
    let table_data = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("functions json");
    let data = GameData::build(&lo, &schema, table_data, &functions, &refs);
    (data, forms, refs, table)
}

fn load_env() -> FunctionTable {
    FunctionTable::builtin().expect("builtin table")
}

fn compile_script(
    tes4: bool,
    table: &FunctionTable,
    fid: u32,
    edid: &str,
    src: &str,
    forms_map: &[(&str, u32, [u8; 4])],
) -> Vec<u8> {
    struct MapEnv<'a>(&'a [(&'a str, u32, [u8; 4])]);
    impl<'a> fnv_script::compile::Env for MapEnv<'a> {
        fn form(&self, name: &str) -> Option<fnv_script::compile::FormInfo> {
            self.0
                .iter()
                .find(|(n, _, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, f, s)| fnv_script::compile::FormInfo { form: *f, sig: *s })
        }
        fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> {
            None
        }
        fn editor_id(&self, _: u32) -> Option<String> {
            None
        }
        fn local_form(&self, _: u32) -> Option<u32> {
            None
        }
        fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> {
            None
        }
    }
    let compiled = fnv_script::compile::compile(src, table, &MapEnv(forms_map), None);
    assert!(
        compiled.errors().next().is_none(),
        "compile error in {edid}: {:?}",
        compiled.diags
    );
    let mut schr = [0u8; 20];
    if !tes4 {
        // FNV stores the Enabled bit in SCHR.flags (offset 18).
        schr[18] = 1;
    }
    schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
    // Type = 1 (Quest)
    schr[16..18].copy_from_slice(&1u16.to_le_bytes());
    let mut body = Vec::new();
    body.extend(sub(b"EDID", cstr(edid)));
    body.extend(sub(b"SCHR", schr.to_vec()));
    body.extend(sub(b"SCDA", compiled.bytes));
    body.extend(sub(b"SCTX", src.as_bytes().to_vec()));
    for v in &compiled.variables {
        let mut slsd = [0u8; 24];
        slsd[0..4].copy_from_slice(&v.index.to_le_bytes());
        slsd[16] = match v.ty {
            fnv_script::VarType::Int => 1,
            _ => 0,
        };
        body.extend(sub(b"SLSD", slsd.to_vec()));
        body.extend(sub(b"SCVR", cstr(&v.name)));
    }
    for r in &compiled.refs {
        match r {
            fnv_script::unit::RefSlot::Form(f) | fnv_script::unit::RefSlot::Unmapped(f) => {
                body.extend(sub(b"SCRO", f.to_le_bytes().to_vec()));
            }
            fnv_script::unit::RefSlot::Local(v) => {
                body.extend(sub(b"SCRV", v.to_le_bytes().to_vec()));
            }
        }
    }
    record(tes4, b"SCPT", 0, fid, body)
}

fn ctda_bytes(tes4: bool, ty: u8, val: f32, func: u16, p1: u32, p2: u32) -> Vec<u8> {
    let mut b = vec![0u8; if tes4 { 24 } else { 28 }];
    b[0] = ty;
    b[4..8].copy_from_slice(&val.to_le_bytes());
    b[8..10].copy_from_slice(&func.to_le_bytes());
    b[12..16].copy_from_slice(&p1.to_le_bytes());
    b[16..20].copy_from_slice(&p2.to_le_bytes());
    b
}

fn info_rec(
    tes4: bool,
    fid: u32,
    quest: u32,
    flags: u8,
    text: &str,
    conds: Vec<Vec<u8>>,
    tclt: &[u32],
    tclf: &[u32],
) -> Vec<u8> {
    let mut body = Vec::new();
    // TES4 INFO.DATA is 3 bytes: [type=1(Conversation), next_speaker=0, flags]
    // FNV INFO.DATA is 4 bytes: [type=1, next_speaker=0, flags_lo, flags_hi]
    if tes4 {
        body.extend(sub(b"DATA", vec![1u8, 0u8, flags]));
    } else {
        body.extend(sub(b"DATA", vec![1u8, 0u8, flags, 0u8]));
    }
    body.extend(sub(b"QSTI", quest.to_le_bytes().to_vec()));
    let mut trdt = vec![0u8; if tes4 { 16 } else { 24 }];
    trdt[12] = 1; // response #1
    body.extend(sub(b"TRDT", trdt));
    body.extend(sub(b"NAM1", cstr(text)));
    for c in conds {
        body.extend(sub(b"CTDA", c));
    }
    for &t in tclt {
        body.extend(sub(b"TCLT", t.to_le_bytes().to_vec()));
    }
    for &f in tclf {
        body.extend(sub(b"TCLF", f.to_le_bytes().to_vec()));
    }
    record(tes4, b"INFO", 0, fid, body)
}

fn make_door_rec(tes4: bool, fid: u32, edid: &str) -> Vec<u8> {
    record(tes4, b"DOOR", 0, fid, sub(b"EDID", cstr(edid)))
}

fn make_locked_door_ref(
    tes4: bool,
    fid: u32,
    base: u32,
    level: u8,
    key: u32,
    owner: Option<u32>,
) -> Vec<u8> {
    let mut body = sub(b"NAME", base.to_le_bytes().to_vec());
    let mut xloc = vec![0u8; 12];
    xloc[0] = level;
    xloc[4..8].copy_from_slice(&key.to_le_bytes());
    body.extend(sub(b"XLOC", xloc));
    if let Some(o) = owner {
        body.extend(sub(b"XOWN", o.to_le_bytes().to_vec()));
    }
    body.extend(sub(b"DATA", vec![0u8; 24]));
    record(tes4, b"REFR", 0, fid, body)
}

fn run_b110_case(tes4: bool, base_id: u32) -> (f32, f32, f32, f32, f32) {
    let table = load_env();
    let q_id = base_id + 1;
    let s_id = base_id + 2;
    let g_ticks = base_id + 3;
    let g_last_dt = base_id + 4;
    let src = "\
scn SynthDelayQuestScript
float fQuestDelayTime
Begin GameMode
  set SynthTicks to SynthTicks + 1
  set SynthLastDt to GetSecondsPassed
  if SynthTicks == 1
    set fQuestDelayTime to 0.1
  elseif SynthTicks == 3
    set fQuestDelayTime to 2.0
  elseif SynthTicks == 4
    set fQuestDelayTime to 0.0
  endif
End
";
    let scpt = compile_script(
        tes4,
        &table,
        s_id,
        "SynthDelayQuestScript",
        src,
        &[
            ("SynthTicks", g_ticks, *b"GLOB"),
            ("SynthLastDt", g_last_dt, *b"GLOB"),
        ],
    );
    let qust_data = if tes4 {
        // flags = StartGameEnabled(1), priority = 50
        vec![1u8, 50u8]
    } else {
        // flags=1, priority=50, unused 2 bytes, quest_delay=5.0f
        let mut d = vec![1u8, 50u8, 0u8, 0u8];
        d.extend_from_slice(&5.0f32.to_le_bytes());
        d
    };
    let qust = record(
        tes4,
        b"QUST",
        0,
        q_id,
        [
            sub(b"EDID", cstr("SynthDelayQuest")),
            sub(b"SCRI", s_id.to_le_bytes().to_vec()),
            sub(b"DATA", qust_data),
        ]
        .concat(),
    );
    let globs = [
        record(
            tes4,
            b"GLOB",
            0,
            g_ticks,
            [
                sub(b"EDID", cstr("SynthTicks")),
                sub(b"FNAM", b"f".to_vec()),
                sub(b"FLTV", 0.0f32.to_le_bytes().to_vec()),
            ]
            .concat(),
        ),
        record(
            tes4,
            b"GLOB",
            0,
            g_last_dt,
            [
                sub(b"EDID", cstr("SynthLastDt")),
                sub(b"FNAM", b"f".to_vec()),
                sub(b"FLTV", 0.0f32.to_le_bytes().to_vec()),
            ]
            .concat(),
        ),
    ]
    .concat();
    let bytes = build_plugin(
        tes4,
        vec![
            grup(tes4, *b"GLOB", 0, globs),
            grup(tes4, *b"SCPT", 0, scpt),
            grup(tes4, *b"QUST", 0, qust),
        ],
    );
    let (data, forms, refs, _) = load_game(tes4, bytes, "Delay.esm");
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig { frame_seconds: 0.1, ..Default::default() });
    g.new_game();

    // Advance 5.0s so tick #1 runs (default 5.0s) and sets fQuestDelayTime = 0.1.
    for _ in 0..50 {
        g.tick();
    }
    let after_5s = g.world.global(FormId(g_ticks)).unwrap();

    // Advance 0.3s (3 frames of 0.1s): TES4 runs ticks #2 & #3 (sets 2.0s); FNV stays at 1!
    for _ in 0..3 {
        g.tick();
    }
    let after_5_3s = g.world.global(FormId(g_ticks)).unwrap();
    let dt_at_fast = g.world.global(FormId(g_last_dt)).unwrap();

    // Save/reload right while fQuestDelayTime == 2.0!
    let snap = g.snapshot();
    let json = serde_json::to_string(&snap).expect("serialize snapshot");
    let decoded: fnv_game::game::GameSnapshot =
        serde_json::from_str(&json).expect("deserialize snapshot");
    let mut g = Game::restore(
        &data,
        World::restore(&forms, &refs, &decoded.sim).unwrap(),
        GameConfig { frame_seconds: 0.1, ..Default::default() },
        &decoded,
    )
    .unwrap();

    // Advance 1.0s: must NOT tick yet (2.0s delay preserved across save/reload!).
    for _ in 0..10 {
        g.tick();
    }
    let after_reload_1s = g.world.global(FormId(g_ticks)).unwrap();

    // Advance another 1.1s (total 2.1s): tick #4 runs and resets fQuestDelayTime = 0.0.
    for _ in 0..11 {
        g.tick();
    }
    let after_reload_2_1s = g.world.global(FormId(g_ticks)).unwrap();

    // Advance 3.0s: must NOT tick yet because 0.0 fell back to default 5.0s!
    for _ in 0..30 {
        g.tick();
    }
    let after_reset_3s = g.world.global(FormId(g_ticks)).unwrap();

    // Return (after_5s, after_5_3s, dt_at_fast, after_reload_1s, after_reset_3s)
    // Assert tick #4 happened here directly.
    if tes4 {
        assert_eq!(after_reload_2_1s, 4.0, "tick #4 must run at 2.0s after save/reload");
    }
    (after_5s, after_5_3s, dt_at_fast, after_reload_1s, after_reset_3s)
}

#[test]
fn b110_tes4_fquestdelaytime_dynamic_reload_reset_and_fnv_isolation() {
    let (a5, a53, dt_fast, reload_1s, reset_3s) = run_b110_case(true, 0x0002_1000);
    assert_eq!(a5, 1.0);
    assert!(a53 >= 3.0, "fQuestDelayTime=0.1 must accelerate TES4 quest script (got {a53})");
    assert!(
        (dt_fast - 0.1).abs() < 0.05,
        "GetSecondsPassed must reflect ~0.1s elapsed interval, got {dt_fast}"
    );
    assert_eq!(reload_1s, 3.0, "fQuestDelayTime=2.0 must persist across save/reload");
    assert_eq!(reset_3s, 4.0, "fQuestDelayTime=0.0 must fall back to default 5.0s");

    // Remapped IDs control.
    let (r5, r53, _, r_reload, r_reset) = run_b110_case(true, 0x0009_5000);
    assert_eq!((r5, r_reload, r_reset), (1.0, 3.0, 4.0));
    assert!(r53 >= 3.0);

    // Fallout control: FNV ignores `fQuestDelayTime` script variable and keeps 5.0s delay!
    let (fnv5, fnv53, _, fnv_r1, _) = run_b110_case(false, 0x0003_1000);
    assert_eq!(fnv5, 1.0);
    assert_eq!(fnv53, 1.0, "FNV must ignore fQuestDelayTime variable and keep 5.0s QUST delay");
    assert_eq!(fnv_r1, 1.0);
}

#[test]
fn b111_tes4_explicit_tclt_priority_and_goodbye_loop_termination() {
    let q_story = 0x0004_1001;
    let q_generic = 0x0004_1002;
    let npc_a_base = 0x0004_1101;
    let npc_b_base = 0x0004_1102;
    let npc_a_ref = 0x0004_1201;
    let npc_b_ref = 0x0004_1202;
    let cell_id = 0x0004_1301;
    let dial_hello = 0x0004_1401;
    let dial_story = 0x0004_1402;
    let dial_generic = 0x0004_1403;
    let dial_goodbye = 0x0004_1404;

    // Story quest (no repeated topics), Generic quest (ALLOW_REPEATED_TOPICS = 0x04).
    let qusts = [
        record(
            true,
            b"QUST",
            0,
            q_story,
            [sub(b"EDID", cstr("SynthStoryQ")), sub(b"DATA", vec![1u8, 60u8])].concat(),
        ),
        record(
            true,
            b"QUST",
            0,
            q_generic,
            [sub(b"EDID", cstr("SynthGenericQ")), sub(b"DATA", vec![0x05u8, 50u8])].concat(),
        ),
    ]
    .concat();
    let npcs = [
        record(true, b"NPC_", 0, npc_a_base, sub(b"EDID", cstr("SpeakerA"))),
        record(true, b"NPC_", 0, npc_b_base, sub(b"EDID", cstr("SpeakerB"))),
    ]
    .concat();
    let cell_refs = [
        record(
            true,
            b"ACHR",
            0,
            npc_a_ref,
            [sub(b"NAME", npc_a_base.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])].concat(),
        ),
        record(
            true,
            b"ACHR",
            0,
            npc_b_ref,
            [sub(b"NAME", npc_b_base.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])].concat(),
        ),
    ]
    .concat();
    let cell = [
        record(true, b"CELL", 0, cell_id, sub(b"EDID", cstr("ConvCell"))),
        cell_children(true, cell_id, cell_refs),
    ]
    .concat();

    // HELLO opener links explicitly via TCLT to dial_story; dial_generic links back via TCLF=HELLO.
    let d_hello = [
        record(
            true,
            b"DIAL",
            0,
            dial_hello,
            [sub(b"EDID", cstr("HELLO")), sub(b"DATA", vec![1u8])].concat(),
        ),
        grup(
            true,
            dial_hello.to_le_bytes(),
            7,
            info_rec(
                true,
                0x0004_1501,
                q_story,
                0,
                "Hello there.",
                vec![ctda_bytes(true, 0x00, 1.0, 0x0048, npc_a_base, 0)],
                &[dial_story],
                &[],
            ),
        ),
    ]
    .concat();
    // Story reply checks RunOn::Target (0x02) GetIsID(SpeakerA)==1 and links explicitly to GOODBYE.
    let d_story = [
        record(
            true,
            b"DIAL",
            0,
            dial_story,
            [sub(b"EDID", cstr("StoryReply")), sub(b"DATA", vec![1u8])].concat(),
        ),
        grup(
            true,
            dial_story.to_le_bytes(),
            7,
            info_rec(
                true,
                0x0004_1502,
                q_story,
                0,
                "Story reply.",
                vec![
                    ctda_bytes(true, 0x02, 1.0, 0x0048, npc_a_base, 0),
                    ctda_bytes(true, 0x00, 1.0, 0x0048, npc_b_base, 0),
                ],
                &[dial_goodbye],
                &[],
            ),
        ),
    ]
    .concat();
    // Competing generic TCLF=HELLO line that must NOT beat explicit TCLT.
    let d_generic = [
        record(
            true,
            b"DIAL",
            0,
            dial_generic,
            [sub(b"EDID", cstr("GENERIC_QUESTION")), sub(b"DATA", vec![1u8])].concat(),
        ),
        grup(
            true,
            dial_generic.to_le_bytes(),
            7,
            info_rec(true, 0x0004_1503, q_generic, 0, "Generic chatter?", vec![], &[], &[dial_hello]),
        ),
    ]
    .concat();
    // GOODBYE lines have Random flag (0x02, NO Goodbye 0x01!) and self-link via TCLF=GOODBYE.
    let d_goodbye = [
        record(
            true,
            b"DIAL",
            0,
            dial_goodbye,
            [sub(b"EDID", cstr("GOODBYE")), sub(b"DATA", vec![1u8])].concat(),
        ),
        grup(
            true,
            dial_goodbye.to_le_bytes(),
            7,
            [
                info_rec(
                    true,
                    0x0004_1504,
                    q_generic,
                    0x02,
                    "Bye!",
                    vec![],
                    &[],
                    &[dial_goodbye, dial_generic],
                ),
                info_rec(
                    true,
                    0x0004_1505,
                    q_generic,
                    0x02,
                    "Farewell!",
                    vec![],
                    &[],
                    &[dial_goodbye, dial_generic],
                ),
            ]
            .concat(),
        ),
    ]
    .concat();

    let bytes = build_plugin(
        true,
        vec![
            grup(true, *b"QUST", 0, qusts),
            grup(true, *b"NPC_", 0, npcs),
            grup(true, *b"CELL", 0, cell),
            grup(true, *b"DIAL", 0, [d_hello, d_story, d_generic, d_goodbye].concat()),
        ],
    );
    let (data, forms, refs, _) = load_game(true, bytes, "Conv.esm");
    let mut world = World::new(&forms, &refs, SimConfig::default());
    world.get(FormId(npc_a_ref)).unwrap().cell = Some(FormId(cell_id));
    world.get(FormId(npc_b_ref)).unwrap().cell = Some(FormId(cell_id));
    let mut g = Game::new(&data, world, GameConfig { frame_seconds: 0.1, ..Default::default() });
    g.new_game();

    let started = g
        .start_actor_conversation(FormId(npc_a_ref), FormId(npc_b_ref), Some(FormId(dial_hello)))
        .expect("start conversation");
    assert_eq!(started, FormId(0x0004_1501));

    // Step forward until conversation ends (bounded so an infinite loop fails fast!).
    for _ in 0..400 {
        g.tick();
        if g.events.iter().any(|e| matches!(e.kind, EventKind::ActorConversationEnded { .. })) {
            break;
        }
    }
    let said: Vec<u32> = g
        .events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::LineStarted { info, .. } => Some(info.0),
            _ => None,
        })
        .collect();
    assert_eq!(said.first(), Some(&0x0004_1501));
    assert_eq!(
        said.get(1),
        Some(&0x0004_1502),
        "explicit TCLT with RunOn::Target CTDA must beat generic TCLF=HELLO; said={said:?}"
    );
    let goodbye_count = said
        .iter()
        .filter(|&&i| i == 0x0004_1504 || i == 0x0004_1505)
        .count();
    assert!(
        (1..=2).contains(&goodbye_count),
        "TES4 GOODBYE exchange must terminate cleanly in 1..=2 lines (no loop!), got {goodbye_count}: {said:?}"
    );
    assert!(
        g.events.iter().any(|e| matches!(e.kind, EventKind::ActorConversationEnded { .. })),
        "conversation must end cleanly; said={said:?}"
    );
}

#[test]
fn b112_tes4_npc_faction_unlocks_non_key_door_only_with_strict_controls() {
    for tes4 in [true, false] {
        let fact_id: u32 = 0x0005_1001;
        let npc_member_base = 0x0005_1101;
        let npc_other_base = 0x0005_1102;
        let npc_member_ref = 0x0005_1201;
        let npc_other_ref = 0x0005_1202;
        let door_base = 0x0005_1301;
        let key_id = 0x0005_1350;
        let door_faction = 0x0005_1401;
        let door_key_req = 0x0005_1402;
        let door_unpickable = 0x0005_1403;
        let cell_id = 0x0005_1501;

        let snam = {
            let mut b = fact_id.to_le_bytes().to_vec();
            b.extend_from_slice(&[0u8; 4]); // rank 0
            b
        };
        let npcs = [
            record(
                tes4,
                b"NPC_",
                0,
                npc_member_base,
                [sub(b"EDID", cstr("MemberNpc")), sub(b"SNAM", snam)].concat(),
            ),
            record(tes4, b"NPC_", 0, npc_other_base, sub(b"EDID", cstr("OutsiderNpc"))),
        ]
        .concat();
        let refs = [
            record(
                tes4,
                b"ACHR",
                0,
                npc_member_ref,
                [sub(b"NAME", npc_member_base.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])].concat(),
            ),
            record(
                tes4,
                b"ACHR",
                0,
                npc_other_ref,
                [sub(b"NAME", npc_other_base.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])].concat(),
            ),
            make_locked_door_ref(tes4, door_faction, door_base, 100, 0, Some(fact_id)),
            make_locked_door_ref(tes4, door_key_req, door_base, 100, key_id, Some(fact_id)),
            make_locked_door_ref(tes4, door_unpickable, door_base, 255, 0, Some(fact_id)),
        ]
        .concat();
        let bytes = build_plugin(
            tes4,
            vec![
                grup(tes4, *b"FACT", 0, record(tes4, b"FACT", 0, fact_id, sub(b"EDID", cstr("DoorFact")))),
                grup(tes4, *b"KEYM", 0, record(tes4, b"KEYM", 0, key_id, sub(b"EDID", cstr("DoorKey")))),
                grup(tes4, *b"DOOR", 0, make_door_rec(tes4, door_base, "SynthDoor")),
                grup(tes4, *b"NPC_", 0, npcs),
                grup(
                    tes4,
                    *b"CELL",
                    0,
                    [
                        record(tes4, b"CELL", 0, cell_id, sub(b"EDID", cstr("LockCell"))),
                        cell_children(tes4, cell_id, refs),
                    ]
                    .concat(),
                ),
            ],
        );
        let (data, forms, refs_tbl, _) = load_game(tes4, bytes, "DoorLock.esm");
        let world = World::new(&forms, &refs_tbl, SimConfig::default());
        let mut g = Game::new(&data, world, GameConfig::default());
        g.new_game();

        // Player is ALWAYS locked out.
        let p_res = g.activate(FormId::PLAYER_REF, FormId(door_faction), ActMode::Hand).unwrap();
        assert_eq!(p_res["result"], "locked", "player must stay locked out (tes4={tes4})");

        // Unrelated NPC is ALWAYS locked out.
        let o_res = g.activate(FormId(npc_other_ref), FormId(door_faction), ActMode::Default).unwrap();
        assert_eq!(o_res["result"], "locked", "outsider NPC must stay locked out (tes4={tes4})");

        // Key-required and level-255 doors stay locked even for faction member without key.
        let k_res = g.activate(FormId(npc_member_ref), FormId(door_key_req), ActMode::Default).unwrap();
        assert_eq!(k_res["result"], "locked", "key-required door must stay locked without key");
        let u_res = g.activate(FormId(npc_member_ref), FormId(door_unpickable), ActMode::Default).unwrap();
        assert_eq!(u_res["result"], "locked", "level-255 door must stay locked without key");

        // Non-key faction-owned door: faction member passes in TES4 while preserving lock; stays locked in FNV!
        let m_res = g.activate(FormId(npc_member_ref), FormId(door_faction), ActMode::Default).unwrap();
        if tes4 {
            assert_ne!(m_res["result"], "locked", "TES4 faction member must pass unkeyed faction door");
            assert!(
                g.world.lock_of(FormId(door_faction)).is_some_and(|l| l.locked),
                "faction-authorized passage must preserve lock so outsiders remain blocked"
            );
            let o_after = g.activate(FormId(npc_other_ref), FormId(door_faction), ActMode::Default).unwrap();
            assert_eq!(o_after["result"], "locked", "outsider must stay locked out after member passes");
            // Runtime OBScript Lock 100 MUST block even the owning faction member!
            g.run_query(
                "Begin Function { }\nLock 100\nEnd\n",
                fnv_game::game::RunCtx {
                    self_ref: Some(FormId(door_faction)),
                    ..Default::default()
                },
            )
            .unwrap();
            let s_res = g.activate(FormId(npc_member_ref), FormId(door_faction), ActMode::Default).unwrap();
            assert_eq!(s_res["result"], "locked", "runtime script Lock 100 must block owning faction NPC");
            assert!(g.world.lock_of(FormId(door_faction)).is_some_and(|l| l.locked));
        } else {
            assert_eq!(m_res["result"], "locked", "FNV must keep non-key faction door locked without key");
        }
    }
}

#[test]
fn b112_tes4_inherited_cell_ownership_low_rank_and_linked_lock_partner() {
    for tes4 in [true, false] {
        let fact_id: u32 = 0x0006_1001;
        let npc_member_base: u32 = 0x0006_1101;
        let npc_owner_base: u32 = 0x0006_1102;
        let npc_low_rank_base: u32 = 0x0006_1103;
        let npc_member_ref: u32 = 0x0006_1201;
        let npc_owner_ref: u32 = 0x0006_1202;
        let npc_low_rank_ref: u32 = 0x0006_1203;
        let door_base: u32 = 0x0006_1301;
        let door_cell_owned: u32 = 0x0006_1401;
        let door_direct_npc: u32 = 0x0006_1402;
        let door_high_rank: u32 = 0x0006_1403;
        let door_partner_a: u32 = 0x0006_1404;
        let door_partner_b: u32 = 0x0006_1405;
        let prop_base: u32 = 0x0006_1450;
        let prop_ref: u32 = 0x0006_1451;
        let cell_id: u32 = 0x0006_1501;
        let cell_b_id: u32 = 0x0006_1502;

        let snam_rank1 = {
            let mut b = fact_id.to_le_bytes().to_vec();
            b.extend_from_slice(&[1u8, 0, 0, 0]); // rank 1
            b
        };
        let snam_rank0 = {
            let mut b = fact_id.to_le_bytes().to_vec();
            b.extend_from_slice(&[0u8, 0, 0, 0]); // rank 0
            b
        };
        let npcs = [
            record(
                tes4,
                b"NPC_",
                0,
                npc_member_base,
                [sub(b"EDID", cstr("Rank1Member")), sub(b"SNAM", snam_rank1)].concat(),
            ),
            record(tes4, b"NPC_", 0, npc_owner_base, sub(b"EDID", cstr("DirectOwnerNpc"))),
            record(
                tes4,
                b"NPC_",
                0,
                npc_low_rank_base,
                [sub(b"EDID", cstr("Rank0Member")), sub(b"SNAM", snam_rank0)].concat(),
            ),
        ]
        .concat();

        let make_door_with_xrnk = |fid: u32, owner: Option<u32>, rank: Option<i32>| {
            let mut body = sub(b"NAME", door_base.to_le_bytes().to_vec());
            let mut xloc = vec![0u8; 12];
            xloc[0] = 100;
            body.extend(sub(b"XLOC", xloc));
            if let Some(o) = owner {
                body.extend(sub(b"XOWN", o.to_le_bytes().to_vec()));
            }
            if let Some(r) = rank {
                body.extend(sub(b"XRNK", r.to_le_bytes().to_vec()));
            }
            body.extend(sub(b"DATA", vec![0u8; 24]));
            record(tes4, b"REFR", 0, fid, body)
        };
        let mut partner_a_body = sub(b"NAME", door_base.to_le_bytes().to_vec());
        partner_a_body.extend(sub(b"XOWN", fact_id.to_le_bytes().to_vec()));
        let xtel_len = if tes4 { 28 } else { 32 };
        let mut xtel_a = vec![0u8; xtel_len];
        xtel_a[0..4].copy_from_slice(&door_partner_b.to_le_bytes());
        partner_a_body.extend(sub(b"XTEL", xtel_a));
        partner_a_body.extend(sub(b"DATA", vec![0u8; 24]));
        let mut partner_b_body = sub(b"NAME", door_base.to_le_bytes().to_vec());
        let mut xloc_b = vec![0u8; 12];
        xloc_b[0] = 80;
        partner_b_body.extend(sub(b"XLOC", xloc_b));
        let mut xtel_b = vec![0u8; xtel_len];
        xtel_b[0..4].copy_from_slice(&door_partner_a.to_le_bytes());
        partner_b_body.extend(sub(b"XTEL", xtel_b));
        partner_b_body.extend(sub(b"DATA", vec![0u8; 24]));

        let refs_a = [
            record(
                tes4,
                b"ACHR",
                0,
                npc_member_ref,
                [sub(b"NAME", npc_member_base.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])].concat(),
            ),
            record(
                tes4,
                b"ACHR",
                0,
                npc_owner_ref,
                [sub(b"NAME", npc_owner_base.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])].concat(),
            ),
            record(
                tes4,
                b"ACHR",
                0,
                npc_low_rank_ref,
                [sub(b"NAME", npc_low_rank_base.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])].concat(),
            ),
            record(
                tes4,
                b"REFR",
                0,
                prop_ref,
                [
                    sub(b"NAME", prop_base.to_le_bytes().to_vec()),
                    sub(b"XOWN", fact_id.to_le_bytes().to_vec()),
                    sub(b"DATA", vec![0u8; 24]),
                ]
                .concat(),
            ),
            // No XOWN on door_cell_owned: inherits faction from parent CELL!
            make_door_with_xrnk(door_cell_owned, None, None),
            // Direct NPC owner.
            make_door_with_xrnk(door_direct_npc, Some(npc_owner_base), None),
            // Direct faction owner requiring rank 2.
            make_door_with_xrnk(door_high_rank, Some(fact_id), Some(2)),
            // Linked load door whose partner carries the lock.
            record(tes4, b"REFR", 0, door_partner_a, partner_a_body),
        ]
        .concat();
        let refs_b = record(tes4, b"REFR", 0, door_partner_b, partner_b_body);
        let cells = [
            record(
                tes4,
                b"CELL",
                0,
                cell_id,
                [sub(b"EDID", cstr("FactionCell")), sub(b"XOWN", fact_id.to_le_bytes().to_vec())].concat(),
            ),
            cell_children(tes4, cell_id, refs_a),
            record(tes4, b"CELL", 0, cell_b_id, sub(b"EDID", cstr("PartnerCell"))),
            cell_children(tes4, cell_b_id, refs_b),
        ]
        .concat();

        let bytes = build_plugin(
            tes4,
            vec![
                grup(tes4, *b"FACT", 0, record(tes4, b"FACT", 0, fact_id, sub(b"EDID", cstr("DoorFact2")))),
                grup(tes4, *b"DOOR", 0, make_door_rec(tes4, door_base, "SynthDoor2")),
                grup(tes4, *b"MISC", 0, record(tes4, b"MISC", 0, prop_base, sub(b"EDID", cstr("NonActor")))),
                grup(tes4, *b"NPC_", 0, npcs),
                grup(tes4, *b"CELL", 0, cells),
            ],
        );
        let (data, forms, refs_tbl, _) = load_game(tes4, bytes, "DoorLockC2.esm");
        let world = World::new(&forms, &refs_tbl, SimConfig::default());
        let mut g = Game::new(&data, world, GameConfig::default());
        g.new_game();

        // Inherited CELL ownership MUST stay locked in both TES4 and FNV.
        let inherited = g.activate(FormId(npc_member_ref), FormId(door_cell_owned), ActMode::Default).unwrap();
        assert_eq!(inherited["result"], "locked", "inherited CELL ownership must stay locked (tes4={tes4})");
        assert!(g.world.lock_of(FormId(door_cell_owned)).is_some_and(|l| l.locked));

        // Non-actor activator MUST stay locked.
        let non_actor = g.activate(FormId(prop_ref), FormId(door_partner_a), ActMode::Default).unwrap();
        assert_eq!(non_actor["result"], "locked", "non-actor must never unlock door (tes4={tes4})");

        // Insufficient XRNK rank MUST stay locked.
        let low = g.activate(FormId(npc_low_rank_ref), FormId(door_high_rank), ActMode::Default).unwrap();
        assert_eq!(low["result"], "locked", "insufficient XRNK rank must stay locked (tes4={tes4})");
        let low2 = g.activate(FormId(npc_member_ref), FormId(door_high_rank), ActMode::Default).unwrap();
        assert_eq!(low2["result"], "locked", "rank 1 must stay locked when XRNK=2 (tes4={tes4})");

        // Direct NPC owner passes in TES4 only, preserving the lock; runtime Lock 100 blocks them.
        let own = g.activate(FormId(npc_owner_ref), FormId(door_direct_npc), ActMode::Default).unwrap();
        if tes4 {
            assert_ne!(own["result"], "locked", "TES4 direct NPC owner must pass unkeyed owned door");
            assert!(
                g.world.lock_of(FormId(door_direct_npc)).is_some_and(|l| l.locked),
                "NPC passage must preserve lock on owned door"
            );
            g.run_query(
                "Begin Function { }\nLock 100\nEnd\n",
                fnv_game::game::RunCtx {
                    self_ref: Some(FormId(door_direct_npc)),
                    ..Default::default()
                },
            )
            .unwrap();
            let s_own = g.activate(FormId(npc_owner_ref), FormId(door_direct_npc), ActMode::Default).unwrap();
            assert_eq!(s_own["result"], "locked", "runtime script Lock 100 must block direct NPC owner");
        } else {
            assert_eq!(own["result"], "locked", "FNV direct NPC owner must stay locked");
        }

        // Linked load door with direct XOWN on A and lock on partner B: passes in TES4 only while preserving lock on both sides!
        let partner = g.activate(FormId(npc_member_ref), FormId(door_partner_a), ActMode::Default).unwrap();
        if tes4 {
            assert_ne!(partner["result"], "locked", "TES4 direct XOWN must pass linked lock partner");
            assert!(
                g.world.lock_of(FormId(door_partner_b)).is_some_and(|l| l.locked),
                "NPC passage through linked load door must preserve lock on partner B"
            );
            let partner_back = g.activate(FormId(npc_member_ref), FormId(door_partner_b), ActMode::Default).unwrap();
            assert_ne!(partner_back["result"], "locked", "TES4 direct XOWN must pass from partner B back to A");
            assert!(
                g.world.lock_of(FormId(door_partner_b)).is_some_and(|l| l.locked),
                "lock must stay preserved from both sides"
            );
        } else {
            assert_eq!(partner["result"], "locked", "FNV must keep linked lock partner locked");
            assert!(g.world.lock_of(FormId(door_partner_b)).is_some_and(|l| l.locked));
        }
    }
}

#[test]
fn b111_tes4_explicit_goodbye_self_links_capped_and_distinct_topic_preserved() {
    fn run_goodbye_case(with_third_topic: bool, third_ctda_passes: bool) -> (Vec<u32>, bool) {
        let q_id = 0x0007_1001;
        let npc_a_base = 0x0007_1101;
        let npc_b_base = 0x0007_1102;
        let npc_a_ref = 0x0007_1201;
        let npc_b_ref = 0x0007_1202;
        let cell_id = 0x0007_1301;
        let dial_goodbye = 0x0007_1401;
        let dial_generic = 0x0007_1402;
        let dial_third = 0x0007_1403;

        let qust = record(
            true,
            b"QUST",
            0,
            q_id,
            [sub(b"EDID", cstr("GoodbyeCapQ")), sub(b"DATA", vec![0x01u8 | 0x04u8, 50u8])].concat(),
        );
        let npcs = [
            record(true, b"NPC_", 0, npc_a_base, sub(b"EDID", cstr("SpeakerOne"))),
            record(true, b"NPC_", 0, npc_b_base, sub(b"EDID", cstr("SpeakerTwo"))),
        ]
        .concat();
        let cell = [
            record(true, b"CELL", 0, cell_id, sub(b"EDID", cstr("ConvCell2"))),
            cell_children(
                true,
                cell_id,
                [
                    record(true, b"ACHR", 0, npc_a_ref, [sub(b"NAME", npc_a_base.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])].concat()),
                    record(true, b"ACHR", 0, npc_b_ref, [sub(b"NAME", npc_b_base.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])].concat()),
                ]
                .concat(),
            ),
        ]
        .concat();
        let gb_tclt: Vec<u32> = if with_third_topic {
            vec![dial_goodbye, dial_third]
        } else {
            vec![dial_goodbye]
        };
        let d_goodbye = [
            record(true, b"DIAL", 0, dial_goodbye, [sub(b"EDID", cstr("GOODBYE")), sub(b"DATA", vec![1u8])].concat()),
            grup(
                true,
                dial_goodbye.to_le_bytes(),
                7,
                [
                    info_rec(true, 0x0007_1501, q_id, 0x02, "Closing A", vec![], &gb_tclt, &[dial_goodbye, dial_generic]),
                    info_rec(true, 0x0007_1502, q_id, 0x02, "Closing B", vec![], &gb_tclt, &[dial_goodbye, dial_generic]),
                ]
                .concat(),
            ),
        ]
        .concat();
        let d_generic = [
            record(true, b"DIAL", 0, dial_generic, [sub(b"EDID", cstr("GENERIC_FALLBACK")), sub(b"DATA", vec![1u8])].concat()),
            grup(true, dial_generic.to_le_bytes(), 7, info_rec(true, 0x0007_1503, q_id, 0, "Fallback", vec![], &[], &[])),
        ]
        .concat();
        let third_cond = if third_ctda_passes {
            vec![]
        } else {
            // GetIsID on an unrelated NPC base (false for BOTH speakers, negative control)
            vec![ctda_bytes(true, 0, 1.0, 0x0048, 0x0007_1199, 0)]
        };
        let d_third = [
            record(true, b"DIAL", 0, dial_third, [sub(b"EDID", cstr("DISTINCT_TOPIC")), sub(b"DATA", vec![1u8])].concat()),
            grup(
                true,
                dial_third.to_le_bytes(),
                7,
                info_rec(true, 0x0007_1504, q_id, 0x01, "Distinct third topic", third_cond, &[], &[]),
            ),
        ]
        .concat();
        let bytes = build_plugin(
            true,
            vec![
                grup(true, *b"QUST", 0, qust),
                grup(true, *b"NPC_", 0, npcs),
                grup(true, *b"CELL", 0, cell),
                grup(true, *b"DIAL", 0, [d_goodbye, d_generic, d_third].concat()),
            ],
        );
        let (data, forms, refs, _) = load_game(true, bytes, "GoodbyeCap.esm");
        let mut world = World::new(&forms, &refs, SimConfig::default());
        world.get(FormId(npc_a_ref)).unwrap().cell = Some(FormId(cell_id));
        world.get(FormId(npc_b_ref)).unwrap().cell = Some(FormId(cell_id));
        let mut g = Game::new(&data, world, GameConfig { frame_seconds: 0.1, ..Default::default() });
        g.new_game();
        g.start_actor_conversation(FormId(npc_a_ref), FormId(npc_b_ref), Some(FormId(dial_goodbye))).unwrap();
        let mut ended = false;
        for _ in 0..400 {
            g.tick();
            if g.events.iter().any(|e| matches!(e.kind, EventKind::ActorConversationEnded { .. })) {
                ended = true;
                break;
            }
        }
        let said = g.events.iter().filter_map(|e| match &e.kind {
            EventKind::LineStarted { info, .. } => Some(info.0),
            _ => None,
        }).collect();
        (said, ended)
    }

    // 1. Explicit TCLT=GOODBYE self-links on both closing INFOs MUST terminate in <= 2 lines.
    let (said_self, ended_self) = run_goodbye_case(false, false);
    assert!(ended_self, "explicit GOODBYE self-link must terminate cleanly; said={said_self:?}");
    assert!(
        said_self.len() == 2 && !said_self.contains(&0x0007_1503),
        "explicit GOODBYE self-links must cap at 2 closing lines without looping or falling into generic; said={said_self:?}"
    );

    // 2. Negative CTDA on explicit TCLT=DISTINCT falls back cleanly to TCLF (never stuck).
    let (said_neg, ended_neg) = run_goodbye_case(true, false);
    assert!(ended_neg, "negative CTDA fallback must terminate; said={said_neg:?}");
    assert!(
        !said_neg.contains(&0x0007_1504),
        "distinct topic failing CTDA must not play; said={said_neg:?}"
    );
    let gb_neg_count = said_neg.iter().filter(|&&i| i == 0x0007_1501 || i == 0x0007_1502).count();
    assert!((1..=2).contains(&gb_neg_count), "closing lines must stay capped at <= 2; said={said_neg:?}");

    // 3. Valid explicit TCLT to a distinct non-closing third topic IS preserved.
    let (said_third, ended_third) = run_goodbye_case(true, true);
    assert!(ended_third, "distinct third topic path must end cleanly; said={said_third:?}");
    assert!(
        said_third.contains(&0x0007_1504),
        "explicit TCLT to distinct valid topic from GOODBYE must still play; said={said_third:?}"
    );
}

#[test]
fn b110_tes4_stage0_result_script_and_menumode_fquestdelaytime() {
    let table = load_env();
    let q_stage = 0x0008_1001;
    let s_stage = 0x0008_1002;
    let g_stage_ticks = 0x0008_1003;
    let q_menu = 0x0008_1011;
    let s_menu = 0x0008_1012;
    let g_menu_ticks = 0x0008_1013;

    let stage_src = "\
scn SynthStageDelayScript
float fQuestDelayTime
Begin GameMode
  set StageTicks to StageTicks + 1
End
";
    let result_src = "set SynthStageDelayQ.fQuestDelayTime to 0.1\n";
    let menu_src = "\
scn SynthMenuDelayScript
float fQuestDelayTime
Begin MenuMode
  set MenuTicks to MenuTicks + 1
  if MenuTicks == 1
    set fQuestDelayTime to 0.1
  endif
End
";
    let scpt_stage = compile_script(
        true,
        &table,
        s_stage,
        "SynthStageDelayScript",
        stage_src,
        &[("StageTicks", g_stage_ticks, *b"GLOB")],
    );
    let scpt_menu = compile_script(
        true,
        &table,
        s_menu,
        "SynthMenuDelayScript",
        menu_src,
        &[("MenuTicks", g_menu_ticks, *b"GLOB")],
    );

    // Stage-0 result script compiled directly into QUST.INDX/SCHR/SCDA/SCTX.
    struct StageEnv;
    impl fnv_script::compile::Env for StageEnv {
        fn form(&self, name: &str) -> Option<fnv_script::compile::FormInfo> {
            name.eq_ignore_ascii_case("SynthStageDelayQ")
                .then_some(fnv_script::compile::FormInfo { form: 0x0008_1001, sig: *b"QUST" })
        }
        fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> { None }
        fn editor_id(&self, _: u32) -> Option<String> { None }
        fn local_form(&self, _: u32) -> Option<u32> { None }
        fn script_vars(&self, fid: u32) -> Option<Vec<fnv_script::VarDecl>> {
            (fid == 0x0008_1001 || fid == 0x0008_1002).then(|| vec![fnv_script::VarDecl {
                index: 1,
                name: "fQuestDelayTime".into(),
                ty: fnv_script::VarType::FloatOrRef,
            }])
        }
    }
    let stage_res = fnv_script::compile::compile(result_src, &table, &StageEnv, None);
    assert!(stage_res.errors().next().is_none(), "stage result compile err: {:?}", stage_res.diags);
    let mut r_schr = [0u8; 20];
    r_schr[4..8].copy_from_slice(&(stage_res.refs.len() as u32).to_le_bytes());
    r_schr[8..12].copy_from_slice(&(stage_res.bytes.len() as u32).to_le_bytes());
    r_schr[12..16].copy_from_slice(&(stage_res.variables.len() as u32).to_le_bytes());
    let mut qust_stage_body = [
        sub(b"EDID", cstr("SynthStageDelayQ")),
        sub(b"SCRI", s_stage.to_le_bytes().to_vec()),
        sub(b"DATA", vec![0u8, 50u8]),
        sub(b"INDX", 0u16.to_le_bytes().to_vec()),
        sub(b"QSDT", vec![0u8]),
        sub(b"SCHR", r_schr.to_vec()),
        sub(b"SCDA", stage_res.bytes),
        sub(b"SCTX", result_src.as_bytes().to_vec()),
    ]
    .concat();
    for r in &stage_res.refs {
        if let fnv_script::unit::RefSlot::Form(f) | fnv_script::unit::RefSlot::Unmapped(f) = r {
            qust_stage_body.extend(sub(b"SCRO", f.to_le_bytes().to_vec()));
        }
    }
    let qust_stage = record(true, b"QUST", 0, q_stage, qust_stage_body);
    let qust_menu = record(
        true,
        b"QUST",
        0,
        q_menu,
        [sub(b"EDID", cstr("SynthMenuDelayQ")), sub(b"SCRI", s_menu.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8, 50u8])].concat(),
    );
    let globs = [
        record(true, b"GLOB", 0, g_stage_ticks, [sub(b"EDID", cstr("StageTicks")), sub(b"FNAM", b"f".to_vec()), sub(b"FLTV", 0.0f32.to_le_bytes().to_vec())].concat()),
        record(true, b"GLOB", 0, g_menu_ticks, [sub(b"EDID", cstr("MenuTicks")), sub(b"FNAM", b"f".to_vec()), sub(b"FLTV", 0.0f32.to_le_bytes().to_vec())].concat()),
    ]
    .concat();
    let bytes = build_plugin(
        true,
        vec![
            grup(true, *b"GLOB", 0, globs),
            grup(true, *b"SCPT", 0, [scpt_stage, scpt_menu].concat()),
            grup(true, *b"QUST", 0, [qust_stage, qust_menu].concat()),
        ],
    );
    let (data, forms, refs, _) = load_game(true, bytes, "StageMenuDelay.esm");
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig { frame_seconds: 0.1, ..Default::default() });
    g.new_game();

    // Stage-0 result script writes fQuestDelayTime = 0.1 to the quest instance.
    assert!(g.set_stage(FormId(q_stage), 0));
    for _ in 0..4 {
        g.tick();
    }
    let stage_ticks = g.world.global(FormId(g_stage_ticks)).unwrap();
    assert!(
        stage_ticks >= 3.0,
        "stage-0 result script setting fQuestDelayTime=0.1 must accelerate GameMode ticks (got {stage_ticks})"
    );

    // start_chargen_quest runs MenuMode once immediately (sets fQuestDelayTime=0.1), and
    // subsequent MenuMode ticks run at the accelerated cadence while a menu is open.
    assert!(g.start_chargen_quest(FormId(q_menu)));
    let after_start = g.world.global(FormId(g_menu_ticks)).unwrap();
    assert_eq!(after_start, 1.0, "start_chargen_quest must execute MenuMode once");
    g.open_menu(fnv_game::game::menus::INVENTORY);
    for _ in 0..4 {
        g.tick();
    }
    let after_menu = g.world.global(FormId(g_menu_ticks)).unwrap();
    assert!(
        after_menu >= 3.0,
        "MenuMode ticks must honor fQuestDelayTime=0.1 set during start_chargen_quest (got {after_menu})"
    );
}

#[test]
fn b114_conjured_bound_item_provenance_persists_remaps_and_excludes_player() {
    let npc_base = 0x0100_1101;
    let npc_ref = 0x0100_1201;
    let ghost_ref = 0x0100_1299;
    let bound_weap = 0x0200_1301;
    let normal_weap = 0x0100_1302;
    let cell_id = 0x0100_1501;

    let mut base_a_hedr = [0u8; 12];
    base_a_hedr[..4].copy_from_slice(&1.0f32.to_le_bytes());
    let mut base_bytes = record(true, b"TES4", 1, 0, sub(b"HEDR", base_a_hedr.to_vec()));
    base_bytes.extend(grup(true, *b"WEAP", 0, record(true, b"WEAP", 0, normal_weap & 0x00FF_FFFF, sub(b"EDID", cstr("NormalSword")))));
    base_bytes.extend(grup(true, *b"NPC_", 0, record(true, b"NPC_", 0, npc_base & 0x00FF_FFFF, sub(b"EDID", cstr("BoundNpc")))));
    let achr = record(
        true,
        b"ACHR",
        0,
        npc_ref & 0x00FF_FFFF,
        [sub(b"NAME", (npc_base & 0x00FF_FFFF).to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])].concat(),
    );
    base_bytes.extend(grup(
        true,
        *b"CELL",
        0,
        [record(true, b"CELL", 0, cell_id & 0x00FF_FFFF, sub(b"EDID", cstr("BoundCell"))), cell_children(true, cell_id & 0x00FF_FFFF, achr)].concat(),
    ));

    // Plugin 0: base master (with player base/ref so player inventory checks run cleanly).
    let master_bytes = build_plugin(
        true,
        vec![
            grup(
                true,
                *b"NPC_",
                0,
                record(true, b"NPC_", 0, FormId::PLAYER_BASE.0, sub(b"EDID", cstr("Player"))),
            ),
            grup(
                true,
                *b"CELL",
                0,
                [
                    record(true, b"CELL", 0, 0x0000_0500, sub(b"EDID", cstr("MasterCell"))),
                    cell_children(
                        true,
                        0x0000_0500,
                        record(
                            true,
                            b"ACHR",
                            0,
                            FormId::PLAYER_REF.0,
                            [
                                sub(b"NAME", FormId::PLAYER_BASE.0.to_le_bytes().to_vec()),
                                sub(b"DATA", vec![0u8; 24]),
                            ]
                            .concat(),
                        ),
                    ),
                ]
                .concat(),
            ),
        ],
    );
    let a_bytes = base_bytes;
    let b_bytes = build_plugin(
        true,
        vec![grup(true, *b"WEAP", 0, record(true, b"WEAP", 0, bound_weap & 0x00FF_FFFF, sub(b"EDID", cstr("BoundWeapon"))))],
    );
    let plugins = [
        Plugin::parse(&master_bytes, "Base.esm".into()).unwrap(),
        Plugin::parse(&a_bytes, "A.esp".into()).unwrap(),
        Plugin::parse(&b_bytes, "B.esp".into()).unwrap(),
    ];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion")).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table_data = FunctionTable::builtin().unwrap();
    let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table_data, &functions, &refs);

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.new_game();

    // Give NPC normal gear, a pre-existing real copy of bound_weap, and a conjured copy.
    g.world.add_item(FormId(npc_ref), FormId(normal_weap), 1).unwrap();
    g.world.add_item(FormId(npc_ref), FormId(bound_weap), 2).unwrap();
    g.record_conjured_bound_items(FormId(npc_ref), &[FormId(bound_weap)]);

    // Player exclusion: player ref must never record or strip conjured items.
    g.world.add_item(FormId::PLAYER_REF, FormId(bound_weap), 1).unwrap();
    g.record_conjured_bound_items(FormId::PLAYER_REF, &[FormId(bound_weap)]);
    assert!(!g.extra.get(&FormId::PLAYER_REF).is_some_and(|e| e.bound_gear_armed || !e.conjured_bound_items.is_empty()));
    assert_eq!(g.strip_conjured_bound_items(FormId::PLAYER_REF), 0);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(bound_weap)).unwrap(), 1);

    // Failed removal retention: unloaded/missing ref keeps pending provenance intact.
    g.record_conjured_bound_items(FormId(ghost_ref), &[FormId(bound_weap)]);
    assert_eq!(g.strip_conjured_bound_items(FormId(ghost_ref)), 0);
    assert_eq!(
        g.extra.get(&FormId(ghost_ref)).unwrap().conjured_bound_items,
        vec![FormId(bound_weap)],
        "failed lookup/removal must retain unresolved conjured item provenance"
    );

    // Save snapshot while armed (cold save/load + rollback check!).
    let snap = g.snapshot();
    let mut json_val = serde_json::to_value(&snap).expect("serialize snapshot");
    // Verify FormID remap moves BOTH actor key (01->02) and item ID (02->01) cleanly!
    let mut remapped_val = json_val.clone();
    let remap = fnv_save::PluginRemap::from_names(
        &[
            fnv_save::PluginEntry { name: "Base.esm".into(), size: 0 },
            fnv_save::PluginEntry { name: "A.esp".into(), size: 0 },
            fnv_save::PluginEntry { name: "B.esp".into(), size: 0 },
        ],
        &["Base.esm".into(), "B.esp".into(), "A.esp".into()],
    );
    fnv_save::remap_json(&mut remapped_val, &remap);
    let remapped_extra = &remapped_val["extra"]["0x02001201"];
    assert_eq!(
        remapped_extra["conjured_bound_items"],
        serde_json::json!(["0x01001301"]),
        "fnv_save::remap_json must remap both actor key and conjured_bound_items FormIDs"
    );

    // Cold restore into a brand-new Game (simulating full restart before death / AI tick).
    let decoded: fnv_game::game::GameSnapshot = serde_json::from_value(json_val.take()).unwrap();
    let mut g2 = Game::restore(
        &data,
        World::restore(&forms, &refs, &decoded.sim).unwrap(),
        GameConfig::default(),
        &decoded,
    )
    .unwrap();
    assert!(g2.extra.get(&FormId(npc_ref)).unwrap().bound_gear_armed);
    assert_eq!(g2.extra.get(&FormId(npc_ref)).unwrap().conjured_bound_items, vec![FormId(bound_weap)]);

    // Death before any AI tick strips EXACTLY 1 conjured copy, keeping pre-existing copy + normal sword!
    assert!(g2.die_as_in_host_game(FormId(npc_ref)));
    assert_eq!(g2.world.item_count(FormId(npc_ref), FormId(bound_weap)).unwrap(), 1, "pre-existing non-conjured copy must survive");
    assert_eq!(g2.world.item_count(FormId(npc_ref), FormId(normal_weap)).unwrap(), 1, "normal loot must survive");
    assert!(!g2.extra.get(&FormId(npc_ref)).unwrap().bound_gear_armed);
    assert!(g2.extra.get(&FormId(npc_ref)).unwrap().conjured_bound_items.is_empty());

    // Resurrection re-arms cleanly and clears any stale pending flag.
    g2.record_conjured_bound_items(FormId(npc_ref), &[]);
    assert!(g2.extra.get(&FormId(npc_ref)).unwrap().bound_gear_armed);
    g2.extra.entry(FormId(npc_ref)).or_default().dead = true;
    g2.resurrect(FormId(npc_ref), false);
    assert!(!g2.extra.get(&FormId(npc_ref)).unwrap().bound_gear_armed);

    // Same-process rollback: restoring the earlier armed snapshot restores provenance without cross-contamination.
    let mut g3 = Game::restore(
        &data,
        World::restore(&forms, &refs, &decoded.sim).unwrap(),
        GameConfig::default(),
        &decoded,
    )
    .unwrap();
    assert_eq!(g3.extra.get(&FormId(npc_ref)).unwrap().conjured_bound_items, vec![FormId(bound_weap)]);
    assert_eq!(g3.world.item_count(FormId(npc_ref), FormId(bound_weap)).unwrap(), 2);
}

#[path = "common/t154a_tests.rs"]
mod t154a_tests;
