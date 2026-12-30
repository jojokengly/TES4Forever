use crate::data::GameData;
use crate::game::{Game, GameConfig, GameSnapshot, RunCtx};
use crate::trace::EventKind;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_script::compile::{self, Env, FormInfo};
use fnv_script::unit::{RefSlot, VarDecl};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::collections::BTreeSet;
use std::path::Path;

const FLAG_DELETED: u32 = 0x0000_0020;
const FLAG_INITIALLY_DISABLED: u32 = 0x0000_0800;
const PKDT_MUST_COMPLETE: u32 = 0x0000_0004;
const PK_TYPE_TRAVEL: u8 = 1;
const PK_TYPE_WANDER: u8 = 4;
const FN_GET_GLOBAL_VALUE: u16 = 74;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

fn rec(sig: &[u8; 4], id: u32, flags: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_top(label: &[u8; 4], body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_children(parent_id: u32, group_type: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&parent_id.to_le_bytes());
    out.extend_from_slice(&group_type.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn tes4_header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut body = sub(b"HEDR", &hedr);
    for m in masters {
        body.extend_from_slice(&sub(b"MAST", &cstr(m)));
        body.extend_from_slice(&sub(b"DATA", &[0u8; 8]));
    }
    rec(b"TES4", 0, 1, &body, tes4)
}

struct MiniEnv {
    forms: Vec<(String, u32, [u8; 4])>,
}

impl Env for MiniEnv {
    fn form(&self, editor_id: &str) -> Option<FormInfo> {
        self.forms
            .iter()
            .find(|(e, _, _)| e.eq_ignore_ascii_case(editor_id))
            .map(|(_, f, s)| FormInfo { form: *f, sig: *s })
    }
    fn info(&self, form: u32) -> Option<FormInfo> {
        self.forms
            .iter()
            .find(|(_, f, _)| *f == form)
            .map(|(_, f, s)| FormInfo { form: *f, sig: *s })
    }
    fn editor_id(&self, form: u32) -> Option<String> {
        self.forms
            .iter()
            .find(|(_, f, _)| *f == form)
            .map(|(e, _, _)| e.clone())
    }
    fn local_form(&self, local: u32) -> Option<u32> {
        Some(local)
    }
    fn script_vars(&self, _form: u32) -> Option<Vec<VarDecl>> {
        None
    }
}

fn compile_scpt_rec(id: u32, edid: &str, src: &str, env: &MiniEnv, tes4: bool) -> Vec<u8> {
    let table = FunctionTable::builtin().expect("builtin table");
    let c = compile::compile(src, &table, env, None);
    assert!(
        c.errors().next().is_none(),
        "script {edid} failed to compile: {:?}",
        c.diags
    );
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(c.refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(c.bytes.len() as u32).to_le_bytes());
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend_from_slice(&sub(b"SCHR", &schr));
    body.extend_from_slice(&sub(b"SCDA", &c.bytes));
    for r in &c.refs {
        if let RefSlot::Form(f) = *r {
            body.extend_from_slice(&sub(b"SCRO", &f.to_le_bytes()));
        }
    }
    rec(b"SCPT", id, 0, &body, tes4)
}

fn glob_rec(id: u32, edid: &str, value: f32, tes4: bool) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend_from_slice(&sub(b"FNAM", b"f"));
    body.extend_from_slice(&sub(b"FLTV", &value.to_le_bytes()));
    rec(b"GLOB", id, 0, &body, tes4)
}

fn ctda_global_eq(global_id: u32, value: f32, tes4: bool) -> Vec<u8> {
    let mut ctda = vec![0u8; if tes4 { 24 } else { 28 }];
    ctda[0] = 0; // ==
    ctda[4..8].copy_from_slice(&value.to_le_bytes());
    ctda[8..10].copy_from_slice(&FN_GET_GLOBAL_VALUE.to_le_bytes());
    ctda[12..16].copy_from_slice(&global_id.to_le_bytes());
    sub(b"CTDA", &ctda)
}

fn pack_rec(
    id: u32,
    edid: &str,
    flags: u32,
    ty: u8,
    loc: Option<(u32, u32, i32)>,
    cond_global: Option<(u32, f32)>,
    tes4: bool,
) -> Vec<u8> {
    let mut pkdt = [0u8; 8];
    pkdt[..4].copy_from_slice(&flags.to_le_bytes());
    pkdt[4] = ty;
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend_from_slice(&sub(b"PKDT", &pkdt));
    if let Some((kind, form, radius)) = loc {
        let mut pldt = [0u8; 12];
        pldt[0..4].copy_from_slice(&kind.to_le_bytes());
        pldt[4..8].copy_from_slice(&form.to_le_bytes());
        pldt[8..12].copy_from_slice(&radius.to_le_bytes());
        body.extend_from_slice(&sub(b"PLDT", &pldt));
    }
    if let Some((g, val)) = cond_global {
        body.extend_from_slice(&ctda_global_eq(g, val, tes4));
    }
    rec(b"PACK", id, 0, &body, tes4)
}

fn actor_base_rec(
    sig: &[u8; 4],
    id: u32,
    edid: &str,
    full: &str,
    flags: u32,
    script: Option<u32>,
    packs: &[u32],
    tes4: bool,
    zero_health: bool,
) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend_from_slice(&sub(b"FULL", &cstr(full)));
    // ACBS (24 bytes): base_health at bytes 8..10 for NPC_
    let mut acbs = [0u8; 24];
    if sig == b"NPC_" {
        let hp: u16 = if zero_health { 0 } else { 100 };
        acbs[8..10].copy_from_slice(&hp.to_le_bytes());
        body.extend_from_slice(&sub(b"ACBS", &acbs));
    } else if sig == b"CREA" {
        // TES4 CREA DATA: bytes 10..12 health
        let mut data = [0u8; 17];
        let hp: u16 = if zero_health { 0 } else { 100 };
        data[10..12].copy_from_slice(&hp.to_le_bytes());
        body.extend_from_slice(&sub(b"ACBS", &acbs));
        body.extend_from_slice(&sub(b"DATA", &data));
    }
    if let Some(s) = script {
        body.extend_from_slice(&sub(b"SCRI", &s.to_le_bytes()));
    }
    for &p in packs {
        body.extend_from_slice(&sub(b"PKID", &p.to_le_bytes()));
    }
    rec(sig, id, flags, &body, tes4)
}

fn placed_ref(
    sig: &[u8; 4],
    id: u32,
    edid: &str,
    base: u32,
    pos: [f32; 3],
    flags: u32,
    xesp: Option<(u32, u32)>,
    tes4: bool,
) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend_from_slice(&sub(b"NAME", &base.to_le_bytes()));
    if let Some((parent, pflags)) = xesp {
        let mut b = [0u8; 8];
        b[0..4].copy_from_slice(&parent.to_le_bytes());
        b[4..8].copy_from_slice(&pflags.to_le_bytes());
        body.extend_from_slice(&sub(b"XESP", &b));
    }
    let mut data = [0u8; 24];
    data[0..4].copy_from_slice(&pos[0].to_le_bytes());
    data[4..8].copy_from_slice(&pos[1].to_le_bytes());
    data[8..12].copy_from_slice(&pos[2].to_le_bytes());
    body.extend_from_slice(&sub(b"DATA", &data));
    rec(sig, id, flags, &body, tes4)
}

fn cell_with_refs(cell_id: u32, edid: &str, refs: &[u8], tes4: bool) -> Vec<u8> {
    let mut cbody = sub(b"EDID", &cstr(edid));
    cbody.extend_from_slice(&sub(b"DATA", &[1])); // interior
    let cell = rec(b"CELL", cell_id, 0, &cbody, tes4);
    let persistent = grup_children(cell_id, 8, refs, tes4);
    let cell_children = grup_children(cell_id, 6, &persistent, tes4);
    let mut out = cell;
    out.extend_from_slice(&cell_children);
    out
}

fn build_game_env(tes4: bool, plugins: Vec<Plugin>) -> (GameData, FormStore, RefTable) {
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 {
            fnv_esm::HeaderFormat::Tes4
        } else {
            fnv_esm::HeaderFormat::Fallout
        },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("fn table");
    let fns: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("fn json");
    let data = GameData::build(&lo, &schema, table, &fns, &refs);
    (data, forms, refs)
}

fn headless_tes4_cfg() -> GameConfig {
    GameConfig {
        package_interval: Some(10.0),
        headless_packages: true,
        ..GameConfig::default()
    }
}

fn package_chosen_count(g: &Game<'_>, actor: FormId, pkg: Option<FormId>) -> usize {
    g.events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::PackageChosen { actor: a, package: p } if a == actor && p == pkg))
        .count()
}

fn any_package_chosen_count(g: &Game<'_>, actor: FormId) -> usize {
    g.events
        .iter()
        .filter(|e| matches!(e.kind, EventKind::PackageChosen { actor: a, .. } if a == actor))
        .count()
}

fn global_val(g: &Game<'_>, id: FormId) -> f32 {
    g.world.global(id).unwrap_or(f32::NAN)
}

struct Opts {
    tes4: bool,
    shift: u32,
    prefix: bool,
    rename: bool,
    must_complete: bool,
    override_win_to: Option<f32>,
    include_override_rm_must: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            tes4: true,
            shift: 0,
            prefix: false,
            rename: false,
            must_complete: true,
            override_win_to: None,
            include_override_rm_must: false,
        }
    }
}

fn build_fixture(o: Opts) -> (Vec<Plugin>, impl Fn(u32) -> FormId) {
    let tes4 = o.tes4;
    let shift = o.shift;
    let prefix = o.prefix;
    let raw = move |i: u32| 0x6000 + shift + i;
    let id = move |i: u32| FormId(raw(i) | (u32::from(prefix) << 24));
    let ed = |base: &str| {
        if o.rename {
            format!("Ren_{base}_X")
        } else {
            base.to_string()
        }
    };
    let disp = |base: &str| {
        if o.rename {
            format!("Bête {base}")
        } else {
            base.to_string()
        }
    };
    let mut plugins = Vec::new();
    if o.prefix {
        plugins.push(Plugin::parse(&tes4_header(tes4, &[]), "Prior.esm".into()).unwrap());
    }
    let env = MiniEnv {
        forms: vec![
            (ed("Win"), id(1).0, *b"GLOB"),
            (ed("Starts"), id(2).0, *b"GLOB"),
            (ed("StartSelf"), id(3).0, *b"GLOB"),
        ],
    };
    let on_pkg_src = format!(
        "scn {}\nbegin OnPackageStart\n  set {} to {} + 1\nend\n",
        ed("ActorScpt"),
        ed("Starts"),
        ed("Starts")
    );
    let mut bytes = tes4_header(tes4, &[]);
    bytes.extend_from_slice(&grup_top(
        b"GLOB",
        &[
            glob_rec(raw(1), &ed("Win"), 0.0, tes4),
            glob_rec(raw(2), &ed("Starts"), 0.0, tes4),
            glob_rec(raw(3), &ed("StartSelf"), 0.0, tes4),
        ]
        .concat(),
        tes4,
    ));
    bytes.extend_from_slice(&grup_top(
        b"SCPT",
        &compile_scpt_rec(raw(10), &ed("ActorScpt"), &on_pkg_src, &env, tes4),
        tes4,
    ));
    bytes.extend_from_slice(&grup_top(
        b"STAT",
        &rec(b"STAT", raw(11), 0, &sub(b"EDID", &cstr(&ed("Marker"))), tes4),
        tes4,
    ));
    let travel_flags = if o.must_complete { PKDT_MUST_COMPLETE } else { 0 };
    bytes.extend_from_slice(&grup_top(
        b"PACK",
        &[
            pack_rec(
                raw(12),
                &ed("TravelWin"),
                travel_flags,
                PK_TYPE_TRAVEL,
                Some((0, raw(20), 32)),
                Some((raw(1), 1.0)),
                tes4,
            ),
            pack_rec(
                raw(13),
                &ed("WanderFallback"),
                0,
                PK_TYPE_WANDER,
                Some((3, 0, 64)),
                None,
                tes4,
            ),
        ]
        .concat(),
        tes4,
    ));
    bytes.extend_from_slice(&grup_top(
        b"CREA",
        &actor_base_rec(
            b"CREA",
            raw(14),
            &ed("CreaBase"),
            &disp("Creature"),
            0,
            Some(raw(10)),
            &[raw(12), raw(13)],
            tes4,
            false,
        ),
        tes4,
    ));
    bytes.extend_from_slice(&grup_top(
        b"NPC_",
        &[
            actor_base_rec(
                b"NPC_",
                raw(15),
                &ed("NpcBase"),
                &disp("Humanoid"),
                0,
                Some(raw(10)),
                &[raw(12), raw(13)],
                tes4,
                false,
            ),
            actor_base_rec(
                b"NPC_",
                raw(16),
                &ed("PeerBase"),
                &disp("Peer"),
                0,
                None,
                &[raw(13)],
                tes4,
                false,
            ),
        ]
        .concat(),
        tes4,
    ));
    let refs = [
        placed_ref(b"REFR", raw(20), &ed("Goal"), raw(11), [400.0, 0.0, 0.0], 0, None, tes4),
        placed_ref(
            b"ACRE",
            raw(21),
            &ed("CreaRef"),
            raw(14),
            [0.0, 0.0, 0.0],
            FLAG_INITIALLY_DISABLED,
            None,
            tes4,
        ),
        placed_ref(
            b"ACHR",
            raw(22),
            &ed("NpcRef"),
            raw(15),
            [50.0, 0.0, 0.0],
            FLAG_INITIALLY_DISABLED,
            None,
            tes4,
        ),
        placed_ref(
            b"ACHR",
            raw(23),
            &ed("PeerRef"),
            raw(16),
            [100.0, 0.0, 0.0],
            0,
            None,
            tes4,
        ),
    ]
    .concat();
    bytes.extend_from_slice(&grup_top(
        b"CELL",
        &cell_with_refs(raw(30), &ed("CellA"), &refs, tes4),
        tes4,
    ));
    let main_name = if tes4 { "Base.esm" } else { "Base.esm" };
    plugins.push(Plugin::parse(&bytes, main_name.into()).unwrap());

    if o.override_win_to.is_some() || o.include_override_rm_must {
        let mut pbytes = tes4_header(tes4, &[main_name]);
        let flags = if o.include_override_rm_must { 0 } else { travel_flags };
        let win_target = o.override_win_to.unwrap_or(1.0);
        pbytes.extend_from_slice(&grup_top(
            b"PACK",
            &pack_rec(
                raw(12),
                &ed("TravelWin"),
                flags,
                PK_TYPE_TRAVEL,
                Some((0, raw(20), 32)),
                Some((raw(1), win_target)),
                tes4,
            ),
            tes4,
        ));
        plugins.push(Plugin::parse(&pbytes, "Override.esp".into()).unwrap());
    }
    (plugins, id)
}

#[test]
fn c1_samepass_must_complete_window_selects_synchronously_and_survives_close() {
    let (plugins, id) = build_fixture(Opts::default());
    let (data, forms, refs) = build_game_env(true, plugins);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), headless_tes4_cfg());
    g.set_loaded(BTreeSet::from([id(30)]));
    g.tick_packages();

    let crea = id(21);
    let travel = id(12);
    let win = id(1);
    let starts = id(2);

    assert_eq!(g.extra.get(&crea).and_then(|e| e.current_package), None);
    assert_eq!(global_val(&g, starts), 0.0);

    // Exact P3v3_121_SAMEPASS_WIN instruction stream: Win=1; r.Enable; Win=2
    g.run_source("set Win to 1\nCreaRef.Enable\nset Win to 2", RunCtx::default())
        .expect("run_source");

    assert_eq!(global_val(&g, win), 2.0);
    assert_eq!(
        g.extra.get(&crea).and_then(|e| e.current_package),
        Some(travel),
        "Enable must synchronously select Must Complete Travel while Win==1 before Win==2 closes window"
    );
    assert_eq!(global_val(&g, starts), 1.0, "OnPackageStart must fire exactly once");
    assert_eq!(package_chosen_count(&g, crea, Some(travel)), 1);

    // Advance past multiple package_interval ticks while Win==2: Must Complete holds Travel.
    g.frames(60 * 25);
    assert_eq!(g.extra.get(&crea).and_then(|e| e.current_package), Some(travel));
    assert_eq!(global_val(&g, starts), 1.0, "no duplicate OnPackageStart after ticks");
}

#[test]
fn c1b_samepass_non_must_complete_selects_synchronously_then_falls_back() {
    let (plugins, id) = build_fixture(Opts {
        must_complete: false,
        ..Opts::default()
    });
    let (data, forms, refs) = build_game_env(true, plugins);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), headless_tes4_cfg());
    g.set_loaded(BTreeSet::from([id(30)]));
    g.tick_packages();

    let crea = id(21);
    let travel = id(12);
    let wander = id(13);
    g.run_source("set Win to 1\nCreaRef.Enable\nset Win to 2", RunCtx::default())
        .expect("run_source");

    assert_eq!(g.extra.get(&crea).and_then(|e| e.current_package), Some(travel));
    assert_eq!(package_chosen_count(&g, crea, Some(travel)), 1);

    // Next periodic choice sees Win==2 and switches to Wander because Must Complete is absent.
    g.frames(60 * 15);
    assert_eq!(g.extra.get(&crea).and_then(|e| e.current_package), Some(wander));
}

#[test]
fn c2_c3a_renamed_and_remapped_load_order_select_synchronously() {
    let (plugins, id) = build_fixture(Opts {
        shift: 0x1200,
        prefix: true,
        rename: true,
        ..Opts::default()
    });
    let (data, forms, refs) = build_game_env(true, plugins);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), headless_tes4_cfg());
    g.set_loaded(BTreeSet::from([id(30)]));
    g.tick_packages();

    g.run_source(
        "set Ren_Win_X to 1\nRen_CreaRef_X.Enable\nset Ren_Win_X to 2",
        RunCtx::default(),
    )
    .expect("run_source");

    assert_eq!(g.extra.get(&id(21)).and_then(|e| e.current_package), Some(id(12)));
    assert_eq!(global_val(&g, id(2)), 1.0);
}

#[test]
fn c3b_enable_parent_fanout_opposite_and_disabled_parent() {
    let raw = |i: u32| 0x7000 + i;
    let id = |i: u32| FormId(raw(i));
    let env = MiniEnv {
        forms: vec![("Win".into(), id(1).0, *b"GLOB"), ("Starts".into(), id(2).0, *b"GLOB")],
    };
    let on_pkg_src = "scn EpScpt\nbegin OnPackageStart\n  set Starts to Starts + 1\nend\n";
    let mut bytes = tes4_header(true, &[]);
    bytes.extend_from_slice(&grup_top(
        b"GLOB",
        &[glob_rec(raw(1), "Win", 0.0, true), glob_rec(raw(2), "Starts", 0.0, true)].concat(),
        true,
    ));
    bytes.extend_from_slice(&grup_top(
        b"SCPT",
        &compile_scpt_rec(raw(10), "EpScpt", on_pkg_src, &env, true),
        true,
    ));
    bytes.extend_from_slice(&grup_top(
        b"STAT",
        &rec(b"STAT", raw(11), 0, &sub(b"EDID", &cstr("Marker")), true),
        true,
    ));
    bytes.extend_from_slice(&grup_top(
        b"PACK",
        &pack_rec(
            raw(12),
            "TravelWin",
            PKDT_MUST_COMPLETE,
            PK_TYPE_TRAVEL,
            Some((0, raw(20), 32)),
            Some((raw(1), 1.0)),
            true,
        ),
        true,
    ));
    bytes.extend_from_slice(&grup_top(
        b"CREA",
        &actor_base_rec(b"CREA", raw(14), "CreaBase", "Creature", 0, Some(raw(10)), &[raw(12)], true, false),
        true,
    ));
    let refs = [
        placed_ref(b"REFR", raw(20), "Goal", raw(11), [400.0, 0.0, 0.0], 0, None, true),
        // Disabled parent marker
        placed_ref(b"REFR", raw(21), "Parent", raw(11), [0.0, 0.0, 0.0], FLAG_INITIALLY_DISABLED, None, true),
        // Child A: non-inverted, own flag enabled -> starts !present, transitions to present when Parent enables
        placed_ref(b"ACRE", raw(22), "ChildA", raw(14), [10.0, 0.0, 0.0], 0, Some((raw(21), 0)), true),
        // Child B: inverted (OPPOSITE=1), own flag enabled -> starts present, becomes !present when Parent enables
        placed_ref(b"ACRE", raw(23), "ChildB", raw(14), [20.0, 0.0, 0.0], 0, Some((raw(21), 1)), true),
        // Child C: independent initially-disabled actor with disabled parent 2; EnableAlt detaches & enables
        placed_ref(b"REFR", raw(25), "Parent2", raw(11), [0.0, 10.0, 0.0], FLAG_INITIALLY_DISABLED, None, true),
        placed_ref(b"ACRE", raw(24), "ChildC", raw(14), [30.0, 0.0, 0.0], FLAG_INITIALLY_DISABLED, Some((raw(25), 0)), true),
    ]
    .concat();
    bytes.extend_from_slice(&grup_top(b"CELL", &cell_with_refs(raw(30), "CellEP", &refs, true), true));

    let plugins = vec![Plugin::parse(&bytes, "EP.esm".into()).unwrap()];
    let (data, forms, refs) = build_game_env(true, plugins);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), headless_tes4_cfg());
    g.set_loaded(BTreeSet::from([id(30)]));
    g.tick_packages();

    let child_a = id(22);
    let child_b = id(23);
    let child_c = id(24);
    let travel = id(12);

    // ChildB was already present at tick_packages (Win==0) so no travel.
    assert_eq!(g.extra.get(&child_a).and_then(|e| e.current_package), None);
    assert_eq!(g.extra.get(&child_b).and_then(|e| e.current_package), None);
    assert_eq!(g.extra.get(&child_c).and_then(|e| e.current_package), None);

    // Direct Enable on ChildA while Parent is disabled is ignored.
    g.run_source("set Win to 1\nChildA.Enable\nset Win to 2", RunCtx::default()).unwrap();
    assert!(!g.present(child_a));
    assert_eq!(g.extra.get(&child_a).and_then(|e| e.current_package), None);

    // Enabling Parent transitions ONLY ChildA from !present -> present.
    g.run_source("set Win to 1\nParent.Enable\nset Win to 2", RunCtx::default()).unwrap();
    assert!(g.present(child_a));
    assert!(!g.present(child_b));
    assert!(!g.present(child_c));
    assert_eq!(g.extra.get(&child_a).and_then(|e| e.current_package), Some(travel));
    assert_eq!(g.extra.get(&child_b).and_then(|e| e.current_package), None);
    assert_eq!(g.extra.get(&child_c).and_then(|e| e.current_package), None);
    assert_eq!(global_val(&g, id(2)), 1.0);

    // EnableAlt on ChildC (own flag disabled + parent enabled) via enable_change/enable_ref.
    g.run_source("set Win to 1\nChildC.EnableAlt\nset Win to 2", RunCtx::default()).unwrap();
    assert!(g.present(child_c));
    assert_eq!(g.extra.get(&child_c).and_then(|e| e.current_package), Some(travel));
    assert_eq!(global_val(&g, id(2)), 2.0);
}

#[test]
fn c4_override_noop_enable_fade_hold_and_nested_callback() {
    // 4a: Winning override shifts condition from Win==1 to Win==2
    let (plugins, id) = build_fixture(Opts {
        override_win_to: Some(2.0),
        ..Opts::default()
    });
    let (data, forms, refs) = build_game_env(true, plugins);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), headless_tes4_cfg());
    g.set_loaded(BTreeSet::from([id(30)]));
    g.tick_packages();

    let crea = id(21);
    let travel = id(12);
    let wander = id(13);
    g.run_source("set Win to 1\nCreaRef.Enable\nset Win to 2", RunCtx::default()).unwrap();
    assert_eq!(
        g.extra.get(&crea).and_then(|e| e.current_package),
        Some(wander),
        "winning override expects Win==2, so Enable under Win==1 selects fallback Wander"
    );

    // 4b: No-op Enable on already-enabled actor causes ZERO re-evaluation / duplicate OnPackageStart
    let starts_before = global_val(&g, id(2));
    let gen_before = g.extra.get(&crea).unwrap().package_activation_gen;
    let events_before = any_package_chosen_count(&g, crea);
    g.run_source("set Win to 2\nCreaRef.Enable\nset Win to 0", RunCtx::default()).unwrap();
    assert_eq!(g.extra.get(&crea).and_then(|e| e.current_package), Some(wander));
    assert_eq!(global_val(&g, id(2)), starts_before);
    assert_eq!(g.extra.get(&crea).unwrap().package_activation_gen, gen_before);
    assert_eq!(any_package_chosen_count(&g, crea), events_before);

    // 4c: Disable 1 fade-out hold + Enable does NOT re-evaluate (actor stayed enabled)
    g.run_source("CreaRef.Disable 1\nset Win to 2\nCreaRef.Enable", RunCtx::default()).unwrap();
    assert_eq!(g.extra.get(&crea).and_then(|e| e.current_package), Some(wander));
    assert_eq!(global_val(&g, id(2)), starts_before);
    assert_eq!(g.extra.get(&crea).unwrap().package_activation_gen, gen_before);

    // 4d: Real Disable -> Enable with Win==2 selects overridden Travel synchronously
    g.run_source("CreaRef.Disable\nset Win to 2\nCreaRef.Enable\nset Win to 0", RunCtx::default()).unwrap();
    assert_eq!(g.extra.get(&crea).and_then(|e| e.current_package), Some(travel));
    assert_eq!(global_val(&g, id(2)), starts_before + 1.0);
}

#[test]
fn c4b_nested_on_package_start_disable_reenable_no_recursion_or_sibling_bypass() {
    let raw = |i: u32| 0x7400 + i;
    let id = |i: u32| FormId(raw(i));
    let env = MiniEnv {
        forms: vec![
            ("Win".into(), id(1).0, *b"GLOB"),
            ("Starts".into(), id(2).0, *b"GLOB"),
            ("Child1".into(), id(22).0, *b"ACRE"),
            ("Child2".into(), id(23).0, *b"ACRE"),
        ],
    };
    // When Child1 starts its package, it disables & re-enables itself via DisableAlt/EnableAlt
    // (real flag flip, exercising enable_pkg_active re-entrancy guard) and disables Child2
    // via DisableAlt before Child2's enable evaluation runs (sibling re-read test).
    let scpt_src = "\
scn NestScpt
begin OnPackageStart
  set Starts to Starts + 1
  Child1.DisableAlt
  Child1.EnableAlt
  Child2.DisableAlt
end
";
    let mut bytes = tes4_header(true, &[]);
    bytes.extend_from_slice(&grup_top(
        b"GLOB",
        &[glob_rec(raw(1), "Win", 0.0, true), glob_rec(raw(2), "Starts", 0.0, true)].concat(),
        true,
    ));
    bytes.extend_from_slice(&grup_top(
        b"SCPT",
        &compile_scpt_rec(raw(10), "NestScpt", scpt_src, &env, true),
        true,
    ));
    bytes.extend_from_slice(&grup_top(
        b"STAT",
        &rec(b"STAT", raw(11), 0, &sub(b"EDID", &cstr("Marker")), true),
        true,
    ));
    bytes.extend_from_slice(&grup_top(
        b"PACK",
        &pack_rec(
            raw(12),
            "TravelWin",
            PKDT_MUST_COMPLETE,
            PK_TYPE_TRAVEL,
            Some((0, raw(20), 32)),
            Some((raw(1), 1.0)),
            true,
        ),
        true,
    ));
    bytes.extend_from_slice(&grup_top(
        b"CREA",
        &[
            actor_base_rec(b"CREA", raw(14), "Base1", "C1", 0, Some(raw(10)), &[raw(12)], true, false),
            actor_base_rec(b"CREA", raw(15), "Base2", "C2", 0, None, &[raw(12)], true, false),
        ]
        .concat(),
        true,
    ));
    let refs = [
        placed_ref(b"REFR", raw(20), "Goal", raw(11), [400.0, 0.0, 0.0], 0, None, true),
        placed_ref(b"REFR", raw(21), "Parent", raw(11), [0.0, 0.0, 0.0], FLAG_INITIALLY_DISABLED, None, true),
        placed_ref(b"ACRE", raw(22), "Child1", raw(14), [10.0, 0.0, 0.0], 0, Some((raw(21), 0)), true),
        placed_ref(b"ACRE", raw(23), "Child2", raw(15), [20.0, 0.0, 0.0], 0, Some((raw(21), 0)), true),
    ]
    .concat();
    bytes.extend_from_slice(&grup_top(b"CELL", &cell_with_refs(raw(30), "CellNest", &refs, true), true));

    let plugins = vec![Plugin::parse(&bytes, "Nest.esm".into()).unwrap()];
    let (data, forms, refs) = build_game_env(true, plugins);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), headless_tes4_cfg());
    g.set_loaded(BTreeSet::from([id(30)]));
    g.tick_packages();

    g.run_source("set Win to 1\nParent.Enable\nset Win to 2", RunCtx::default()).unwrap();
    // Child1 started exactly once (nested Enable did not recurse/double-start).
    assert_eq!(global_val(&g, id(2)), 1.0);
    assert_eq!(package_chosen_count(&g, id(22), Some(id(12))), 1);
    // Child2 was disabled by Child1's OnPackageStart and must NOT have evaluated.
    assert_eq!(g.extra.get(&id(23)).and_then(|e| e.current_package), None);
}

#[test]
fn c5_runtime_gates_block_sync_enable_eval() {
    for gate in [
        "dead",
        "restrained",
        "in_combat",
        "ai_off_actor",
        "ai_off_global",
        "menu",
        "loading",
        "time_frozen",
        "guest",
        "unloaded",
        "deleted_base",
    ] {
        let (mut plugins, id) = build_fixture(Opts::default());
        if gate == "deleted_base" {
            let mut pbytes = tes4_header(true, &["Base.esm"]);
            pbytes.extend_from_slice(&grup_top(
                b"CREA",
                &rec(b"CREA", 0x6000 + 14, FLAG_DELETED, &[], true),
                true,
            ));
            plugins.push(Plugin::parse(&pbytes, "Del.esp".into()).unwrap());
        }
        let (data, forms, refs) = build_game_env(true, plugins);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), headless_tes4_cfg());
        if gate != "unloaded" {
            g.set_loaded(BTreeSet::from([id(30)]));
        }
        g.tick_packages();

        let crea = id(21);
        match gate {
            "dead" => g.extra.entry(crea).or_default().dead = true,
            "restrained" => g.extra.entry(crea).or_default().restrained = true,
            "in_combat" => {
                g.awareness.actors.entry(crea).or_default().state = crate::awareness::State::Combat;
            }
            "ai_off_actor" => g.extra.entry(crea).or_default().ai_off = true,
            "ai_off_global" => g.toggles.actors_ai_off = true,
            "menu" => g.menu = Some(1),
            "loading" => g.loading = true,
            "time_frozen" => g.gaps.jip3.time_frozen = true,
            "guest" => g.world_logic_off = true,
            _ => {}
        }

        g.run_source("set Win to 1\nCreaRef.Enable\nset Win to 2", RunCtx::default()).unwrap();
        assert_eq!(
            g.extra.get(&crea).and_then(|e| e.current_package),
            None,
            "gate '{gate}' must block synchronous enable-time package evaluation"
        );
        assert_eq!(global_val(&g, id(2)), 0.0, "gate '{gate}' must not fire OnPackageStart");
    }
}

#[test]
fn c6_isolation_fallout_headless_off_and_deadlines_untouched() {
    // 6a: Fallout / FNV isolation
    let (plugins, id) = build_fixture(Opts {
        tes4: false,
        ..Opts::default()
    });
    let (data, forms, refs) = build_game_env(false, plugins);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), headless_tes4_cfg());
    g.set_loaded(BTreeSet::from([id(30)]));
    g.tick_packages();
    g.run_source("set Win to 1\nCreaRef.Enable\nset Win to 2", RunCtx::default()).unwrap();
    assert_eq!(g.extra.get(&id(21)).and_then(|e| e.current_package), None);

    // 6b: TES4 with headless_packages = false
    let (plugins, id) = build_fixture(Opts::default());
    let (data, forms, refs) = build_game_env(true, plugins);
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig {
            package_interval: Some(10.0),
            headless_packages: false,
            ..GameConfig::default()
        },
    );
    g.set_loaded(BTreeSet::from([id(30)]));
    g.tick_packages();
    g.run_source("set Win to 1\nCreaRef.Enable\nset Win to 2", RunCtx::default()).unwrap();
    assert_eq!(g.extra.get(&id(21)).and_then(|e| e.current_package), None);

    // 6c: TES4 humanoid ACHR control + package_scan_due and peer package_due untouched
    let (plugins, id) = build_fixture(Opts::default());
    let (data, forms, refs) = build_game_env(true, plugins);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), headless_tes4_cfg());
    g.set_loaded(BTreeSet::from([id(30)]));
    g.tick_packages();
    let scan_due_before = g.package_scan_due;
    let peer_due_before = g.extra.get(&id(23)).and_then(|e| e.package_due);
    assert!(peer_due_before.is_some());

    g.run_source("set Win to 1\nNpcRef.Enable\nset Win to 2", RunCtx::default()).unwrap();
    assert_eq!(g.extra.get(&id(22)).and_then(|e| e.current_package), Some(id(12)));
    assert_eq!(g.package_scan_due, scan_due_before, "global package_scan_due must not reset");
    assert_eq!(
        g.extra.get(&id(23)).and_then(|e| e.package_due),
        peer_due_before,
        "peer actor package_due must not reset"
    );
}

#[test]
fn c7_cold_saveload_before_and_after_enable_is_exact() {
    let (plugins, id) = build_fixture(Opts::default());
    let (data, forms, refs) = build_game_env(true, plugins);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), headless_tes4_cfg());
    g.set_loaded(BTreeSet::from([id(30)]));
    g.tick_packages();

    // Cold save/load BEFORE Enable
    let snap1_json = serde_json::to_string(&g.snapshot()).unwrap();
    let snap1: GameSnapshot = serde_json::from_str(&snap1_json).unwrap();
    let world1 = World::restore(&forms, &refs, &snap1.sim).unwrap();
    let mut g = Game::restore(&data, world1, headless_tes4_cfg(), &snap1).unwrap();

    g.run_source("set Win to 1\nCreaRef.Enable\nset Win to 2", RunCtx::default()).unwrap();
    let crea = id(21);
    let travel = id(12);
    assert_eq!(g.extra.get(&crea).and_then(|e| e.current_package), Some(travel));
    assert_eq!(global_val(&g, id(2)), 1.0);
    let due_after = g.extra.get(&crea).and_then(|e| e.package_due);
    let scan_after = g.package_scan_due;

    // Cold save/load AFTER Enable
    let snap2_json = serde_json::to_string(&g.snapshot()).unwrap();
    let snap2: GameSnapshot = serde_json::from_str(&snap2_json).unwrap();
    let world2 = World::restore(&forms, &refs, &snap2.sim).unwrap();
    let mut g2 = Game::restore(&data, world2, headless_tes4_cfg(), &snap2).unwrap();

    assert_eq!(g2.extra.get(&crea).and_then(|e| e.current_package), Some(travel));
    assert_eq!(g2.extra.get(&crea).and_then(|e| e.package_due), due_after);
    assert_eq!(g2.package_scan_due, scan_after);
    assert_eq!(global_val(&g2, id(2)), 1.0);
    let gen_restored = g2.extra.get(&crea).unwrap().package_activation_gen;

    g2.frames(60 * 25);
    assert_eq!(g2.extra.get(&crea).and_then(|e| e.current_package), Some(travel));
    assert_eq!(g2.extra.get(&crea).unwrap().package_activation_gen, gen_restored);
    assert_eq!(global_val(&g2, id(2)), 1.0, "no duplicate OnPackageStart after cold restore");
}
