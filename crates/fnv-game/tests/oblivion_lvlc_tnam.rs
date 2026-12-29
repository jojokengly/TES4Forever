//! Synthetic regression tests for generic TES4 `LVLC.TNAM` creature-template inheritance:
//! `SCRI`, `SNAM`, `AIDT`, and `PKID` resolve from the winning `LVLC.TNAM` template (including
//! nested `LVLC -> LVLC(TNAM)` and `TNAM -> NPC_`), while model/stats stay on the picked `LVLO`
//! actor, winning plugin overrides replace/clear `TNAM`, and Fallout/FO3 remains isolated.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig, GameSnapshot, InstKey};
use fnv_script::compile::{self, Env, FormInfo};
use fnv_script::unit::RefSlot;
use fnv_script::{FunctionTable, VarDecl, VarType};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    b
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

fn plugin_header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut body = sub(b"HEDR", &hedr);
    for m in masters {
        body.extend_from_slice(&sub(b"MAST", &cstr(m)));
        body.extend_from_slice(&sub(b"DATA", &[0u8; 8]));
    }
    rec(b"TES4", 0, if masters.is_empty() { 1 } else { 0 }, &body, tes4)
}

struct MiniEnv {
    forms: HashMap<String, FormInfo>,
    vars: HashMap<u32, Vec<VarDecl>>,
}

impl Env for MiniEnv {
    fn form(&self, name: &str) -> Option<FormInfo> {
        self.forms.get(&name.to_ascii_lowercase()).copied()
    }
    fn info(&self, form: u32) -> Option<FormInfo> {
        self.forms.values().copied().find(|fi| fi.form == form)
    }
    fn editor_id(&self, id: u32) -> Option<String> {
        self.forms
            .iter()
            .find(|(_, fi)| fi.form == id)
            .map(|(k, _)| k.clone())
    }
    fn local_form(&self, local: u32) -> Option<u32> {
        Some(local)
    }
    fn script_vars(&self, form: u32) -> Option<Vec<VarDecl>> {
        self.vars.get(&form).cloned()
    }
}

fn compile_scpt(
    id: u32,
    edid: &str,
    src: &str,
    table: &FunctionTable,
    env: &MiniEnv,
    tes4: bool,
) -> Vec<u8> {
    let compiled = compile::compile(src, table, env, None);
    assert!(
        compiled.errors().next().is_none(),
        "compile {edid} failed: {:?}",
        compiled.diags
    );
    let mut body = sub(b"EDID", &cstr(edid));
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
    // TES4 SCHR flags are u16 at bytes 18..20 (0 = object/quest); FNV flags bit 0 = enabled.
    schr[16..18].copy_from_slice(&0u16.to_le_bytes());
    schr[18..20].copy_from_slice(&(if tes4 { 0u16 } else { 1u16 }).to_le_bytes());
    body.extend_from_slice(&sub(b"SCHR", &schr));
    body.extend_from_slice(&sub(b"SCDA", &compiled.bytes));
    body.extend_from_slice(&sub(b"SCTX", src.as_bytes()));
    for v in &compiled.variables {
        let mut slsd = [0u8; 24];
        slsd[0..4].copy_from_slice(&v.index.to_le_bytes());
        slsd[16] = match v.ty {
            VarType::Int => 1,
            VarType::FloatOrRef | VarType::Other(_) => 0,
        };
        body.extend_from_slice(&sub(b"SLSD", &slsd));
        body.extend_from_slice(&sub(b"SCVR", &cstr(&v.name)));
    }
    for r in &compiled.refs {
        match r {
            RefSlot::Form(f) => body.extend_from_slice(&sub(b"SCRO", &f.to_le_bytes())),
            RefSlot::Local(l) => body.extend_from_slice(&sub(b"SCRV", &l.to_le_bytes())),
            RefSlot::Unmapped(u) => body.extend_from_slice(&sub(b"SCRO", &u.to_le_bytes())),
        }
    }
    rec(b"SCPT", id, 0, &body, tes4)
}

fn tes4_acbs(level: i16) -> [u8; 16] {
    let mut acbs = [0u8; 16];
    acbs[10..12].copy_from_slice(&level.to_le_bytes());
    acbs
}

fn fnv_acbs(level: i16) -> [u8; 24] {
    let mut acbs = [0u8; 24];
    acbs[12..14].copy_from_slice(&level.to_le_bytes());
    acbs
}

fn tes4_aidt(aggression: u8, confidence: u8, energy: u8, responsibility: u8) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0] = aggression;
    b[1] = confidence;
    b[2] = energy;
    b[3] = responsibility;
    b
}

fn fnv_aidt(aggression: u8, confidence: u8, energy: u8, responsibility: u8) -> [u8; 20] {
    let mut b = [0u8; 20];
    b[0] = aggression;
    b[1] = confidence;
    b[2] = energy;
    b[3] = responsibility;
    b
}

fn snam_entry(faction: u32, rank: i8) -> [u8; 8] {
    let mut b = [0u8; 8];
    b[0..4].copy_from_slice(&faction.to_le_bytes());
    b[4] = rank as u8;
    b
}

fn lvlo_entry(level: u16, reference: u32, count: u16) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0..2].copy_from_slice(&level.to_le_bytes());
    b[4..8].copy_from_slice(&reference.to_le_bytes());
    b[8..10].copy_from_slice(&count.to_le_bytes());
    b
}

#[allow(clippy::too_many_arguments)]
fn actor_rec(
    sig: &[u8; 4],
    id: u32,
    edid: &str,
    scri: Option<u32>,
    faction: Option<(u32, i8)>,
    aidt: (u8, u8, u8, u8),
    pkid: Option<u32>,
    model: &str,
    level: i16,
    tes4: bool,
) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend_from_slice(&sub(b"FULL", &cstr(edid)));
    body.extend_from_slice(&sub(b"MODL", &cstr(model)));
    if tes4 {
        body.extend_from_slice(&sub(b"ACBS", &tes4_acbs(level)));
    } else {
        body.extend_from_slice(&sub(b"ACBS", &fnv_acbs(level)));
    }
    if let Some((f, rank)) = faction {
        body.extend_from_slice(&sub(b"SNAM", &snam_entry(f, rank)));
    }
    if let Some(s) = scri {
        body.extend_from_slice(&sub(b"SCRI", &s.to_le_bytes()));
    }
    if tes4 {
        body.extend_from_slice(&sub(b"AIDT", &tes4_aidt(aidt.0, aidt.1, aidt.2, aidt.3)));
    } else {
        body.extend_from_slice(&sub(b"AIDT", &fnv_aidt(aidt.0, aidt.1, aidt.2, aidt.3)));
    }
    if let Some(p) = pkid {
        body.extend_from_slice(&sub(b"PKID", &p.to_le_bytes()));
    }
    rec(sig, id, 0, &body, tes4)
}

fn lvlc_rec_with_chance(
    id: u32,
    edid: &str,
    chance_none: u8,
    scri: Option<u32>,
    tname: Option<u32>,
    entries: &[(u16, u32, u16)],
    tes4: bool,
) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend_from_slice(&sub(b"LVLD", &[chance_none]));
    body.extend_from_slice(&sub(b"LVLF", &[0x01u8]));
    for &(lvl, r, cnt) in entries {
        body.extend_from_slice(&sub(b"LVLO", &lvlo_entry(lvl, r, cnt)));
    }
    if let Some(s) = scri {
        body.extend_from_slice(&sub(b"SCRI", &s.to_le_bytes()));
    }
    if let Some(t) = tname {
        body.extend_from_slice(&sub(b"TNAM", &t.to_le_bytes()));
    }
    rec(b"LVLC", id, 0, &body, tes4)
}

fn lvlc_rec(
    id: u32,
    edid: &str,
    scri: Option<u32>,
    tname: Option<u32>,
    entries: &[(u16, u32, u16)],
    tes4: bool,
) -> Vec<u8> {
    lvlc_rec_with_chance(id, edid, 0, scri, tname, entries, tes4)
}

fn qust_rec(id: u32, edid: &str, scri: u32, stages: &[u16], tes4: bool) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend_from_slice(&sub(b"SCRI", &scri.to_le_bytes()));
    body.extend_from_slice(&sub(b"DATA", &[0x01u8, 50u8])); // start enabled
    for &st in stages {
        body.extend_from_slice(&sub(b"INDX", &st.to_le_bytes()));
        body.extend_from_slice(&sub(b"QSDT", &[0u8]));
        body.extend_from_slice(&sub(b"CNAM", &cstr("Stage log")));
    }
    rec(b"QUST", id, 0, &body, tes4)
}

fn fact_rec(id: u32, edid: &str, tes4: bool) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend_from_slice(&sub(b"FULL", &cstr(edid)));
    body.extend_from_slice(&sub(b"DATA", &[0u8; 4]));
    rec(b"FACT", id, 0, &body, tes4)
}

fn pack_rec(id: u32, edid: &str, tes4: bool) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    if tes4 {
        body.extend_from_slice(&sub(b"PKDT", &[0u8, 0u8, 0u8, 0u8]));
    } else {
        body.extend_from_slice(&sub(b"PKDT", &[0u8; 12]));
    }
    rec(b"PACK", id, 0, &body, tes4)
}

fn placed_actor(sig: &[u8; 4], id: u32, base: u32, pos: [f32; 3], tes4: bool) -> Vec<u8> {
    let mut body = sub(b"NAME", &base.to_le_bytes());
    let mut data = [0u8; 24];
    data[0..4].copy_from_slice(&pos[0].to_le_bytes());
    data[4..8].copy_from_slice(&pos[1].to_le_bytes());
    data[8..12].copy_from_slice(&pos[2].to_le_bytes());
    body.extend_from_slice(&sub(b"DATA", &data));
    rec(sig, id, 0x0000_0400, &body, tes4)
}

fn cell_group(cell_id: u32, edid: &str, refs: &[Vec<u8>], tes4: bool) -> Vec<u8> {
    let mut cell_body = sub(b"EDID", &cstr(edid));
    cell_body.extend_from_slice(&sub(b"DATA", &[1u8]));
    let mut cells = rec(b"CELL", cell_id, 0, &cell_body, tes4);
    let mut persist = Vec::new();
    for r in refs {
        persist.extend_from_slice(r);
    }
    let persist_grup = grup_children(cell_id, 8, &persist, tes4);
    let cell_children = grup_children(cell_id, 6, &persist_grup, tes4);
    cells.extend_from_slice(&cell_children);
    grup_top(b"CELL", &cells, tes4)
}

fn build_world(plugins: &[Plugin], tes4: bool) -> (GameData, FormStore, RefTable) {
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 {
            fnv_esm::HeaderFormat::Tes4
        } else {
            fnv_esm::HeaderFormat::Fallout
        },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let lo = LoadOrder::new(plugins).expect("load order");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin fn table");
    let catalog: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("fn json");
    let data = GameData::build(&lo, &schema, table, &catalog, &refs);
    (data, forms, refs)
}

fn dismiss_boxes(g: &mut Game) {
    for _ in 0..4 {
        if g.front_box().is_some() {
            let _ = g.set_front_box_button(0);
            g.close_menu();
            g.tick();
        } else if g.in_menu() {
            g.close_menu();
        } else {
            break;
        }
    }
}

struct TrialNames<'a> {
    quest: &'a str,
    tmpl_crea: &'a str,
    picked_crea: &'a str,
    lvlc_both: &'a str,
    lvlc_tname_only: &'a str,
    faction: &'a str,
    package: &'a str,
    cell: &'a str,
}

fn build_trial_plugin_bytes(
    tes4: bool,
    names: &TrialNames<'_>,
    kill_threshold: u32,
    extra_refs: usize,
) -> Vec<u8> {
    let table = FunctionTable::builtin().expect("builtin fn table");

    let q_id = 0x0000_2001u32;
    let s_quest_id = 0x0000_2002u32;
    let s_tmpl_id = 0x0000_2003u32;
    let s_spawner_id = 0x0000_2004u32;
    let fact_id = 0x0000_2010u32;
    let pack_id = 0x0000_2011u32;
    let tmpl_crea_id = 0x0000_2020u32;
    let picked_crea_id = 0x0000_2021u32;
    let lvlc_both_id = 0x0000_2030u32;
    let lvlc_tname_only_id = 0x0000_2031u32;
    let cell_id = 0x0000_2040u32;

    let mut env = MiniEnv {
        forms: HashMap::new(),
        vars: HashMap::new(),
    };
    env.forms.insert(
        names.quest.to_ascii_lowercase(),
        FormInfo {
            form: q_id,
            sig: *b"QUST",
        },
    );
    env.vars.insert(
        q_id,
        vec![VarDecl {
            index: 1,
            name: "killedCount".to_string(),
            ty: VarType::Int,
        }],
    );

    let q_src = format!("scn {}Script\nshort killedCount\n", names.quest);
    let tmpl_src = format!(
        "scn {}Script\nshort done\n\
         Begin OnLoad\n\
           if GetStage {q} < 70\n\
             SetStage {q} 70\n\
           endif\n\
         End\n\
         Begin GameMode\n\
           if done == 0\n\
             if GetDead == 1\n\
               set done to 1\n\
               set {q}.killedCount to {q}.killedCount + 1\n\
               if {q}.killedCount >= {k}\n\
                 SetStage {q} 80\n\
               endif\n\
             endif\n\
           endif\n\
         End\n",
        names.tmpl_crea,
        q = names.quest,
        k = kill_threshold,
    );
    let spawner_src = format!(
        "scn {}SpawnerScript\n\
         Begin GameMode\n\
           if GetStage {q} < 99\n\
             SetStage {q} 99\n\
           endif\n\
         End\n",
        names.lvlc_both,
        q = names.quest,
    );

    let mut bytes = plugin_header(tes4, &[]);
    let npcs = actor_rec(
        b"NPC_",
        FormId::PLAYER_BASE.0,
        "Player",
        None,
        None,
        (0, 50, 50, 50),
        None,
        "meshes\\player.nif",
        1,
        tes4,
    );
    bytes.extend_from_slice(&grup_top(b"NPC_", &npcs, tes4));

    let mut scpts = compile_scpt(
        s_quest_id,
        &format!("{}Script", names.quest),
        &q_src,
        &table,
        &env,
        tes4,
    );
    scpts.extend_from_slice(&compile_scpt(
        s_tmpl_id,
        &format!("{}Script", names.tmpl_crea),
        &tmpl_src,
        &table,
        &env,
        tes4,
    ));
    scpts.extend_from_slice(&compile_scpt(
        s_spawner_id,
        &format!("{}SpawnerScript", names.lvlc_both),
        &spawner_src,
        &table,
        &env,
        tes4,
    ));
    bytes.extend_from_slice(&grup_top(b"SCPT", &scpts, tes4));

    bytes.extend_from_slice(&grup_top(b"FACT", &fact_rec(fact_id, names.faction, tes4), tes4));
    bytes.extend_from_slice(&grup_top(b"PACK", &pack_rec(pack_id, names.package, tes4), tes4));
    bytes.extend_from_slice(&grup_top(
        b"QUST",
        &qust_rec(q_id, names.quest, s_quest_id, &[70, 80, 99], tes4),
        tes4,
    ));

    let mut creas = actor_rec(
        b"CREA",
        tmpl_crea_id,
        names.tmpl_crea,
        Some(s_tmpl_id),
        Some((fact_id, 0)),
        (95, 88, 50, 10),
        Some(pack_id),
        "meshes\\template_only.nif",
        25,
        tes4,
    );
    creas.extend_from_slice(&actor_rec(
        b"CREA",
        picked_crea_id,
        names.picked_crea,
        None,
        None,
        (5, 20, 10, 0),
        None,
        "meshes\\picked_body.nif",
        4,
        tes4,
    ));
    bytes.extend_from_slice(&grup_top(b"CREA", &creas, tes4));

    let mut lvlcs = lvlc_rec(
        lvlc_both_id,
        names.lvlc_both,
        Some(s_spawner_id),
        Some(tmpl_crea_id),
        &[(1, picked_crea_id, 1)],
        tes4,
    );
    lvlcs.extend_from_slice(&lvlc_rec(
        lvlc_tname_only_id,
        names.lvlc_tname_only,
        None,
        Some(tmpl_crea_id),
        &[(1, picked_crea_id, 1)],
        tes4,
    ));
    bytes.extend_from_slice(&grup_top(b"LVLC", &lvlcs, tes4));

    let mut refs = vec![
        placed_actor(b"ACHR", FormId::PLAYER_REF.0, FormId::PLAYER_BASE.0, [0.0, 0.0, 0.0], tes4),
        placed_actor(b"ACRE", 0x0000_2050, lvlc_both_id, [100.0, 0.0, 0.0], tes4),
        placed_actor(b"ACRE", 0x0000_2051, lvlc_tname_only_id, [200.0, 0.0, 0.0], tes4),
    ];
    for i in 0..extra_refs {
        refs.push(placed_actor(
            b"ACRE",
            0x0000_2052 + i as u32,
            lvlc_tname_only_id,
            [300.0 + i as f32 * 50.0, 0.0, 0.0],
            tes4,
        ));
    }
    bytes.extend_from_slice(&cell_group(cell_id, names.cell, &refs, tes4));
    bytes
}

#[test]
fn control1_tes4_lvlc_tname_inherits_four_groups_and_advances_quest_on_death() {
    let names = TrialNames {
        quest: "SynthTrialQ",
        tmpl_crea: "SynthTmplCrea",
        picked_crea: "SynthPickedCrea",
        lvlc_both: "SynthLvlcBoth",
        lvlc_tname_only: "SynthLvlcTnamOnly",
        faction: "SynthHostileFact",
        package: "SynthPatrolPkg",
        cell: "SynthArenaCell",
    };
    let bytes = build_trial_plugin_bytes(true, &names, 1, 0);
    let plugin = Plugin::parse(&bytes, "SynthTrial.esm".into()).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);

    let q_id = FormId(0x0000_2001);
    let s_tmpl = FormId(0x0000_2003);
    let fact = FormId(0x0000_2010);
    let pack = FormId(0x0000_2011);
    let tmpl_crea = FormId(0x0000_2020);
    let picked_crea = FormId(0x0000_2021);
    let lvlc_both = FormId(0x0000_2030);
    let lvlc_tname_only = FormId(0x0000_2031);
    let cell = FormId(0x0000_2040);
    let ref_both = FormId(0x0000_2050);
    let ref_tname_only = FormId(0x0000_2051);

    assert_eq!(data.leveled_actors[&lvlc_both].template, Some(tmpl_crea));
    assert_eq!(data.leveled_actors[&lvlc_tname_only].template, Some(tmpl_crea));
    assert!(data.script_through_template(lvlc_tname_only));
    assert!(
        data.scripted_by_cell.get(&cell).is_some_and(|v| v.contains(&ref_tname_only)),
        "TES4 LVLC with TNAM.SCRI and no LVLC.SCRI must be indexed for scripted GameMode & OnLoad"
    );

    let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    // SCRI: TNAM.SCRI takes precedence over LVLC.SCRI on both instances.
    assert_eq!(game.ref_script(ref_both), Some(s_tmpl));
    assert_eq!(game.ref_script(ref_tname_only), Some(s_tmpl));
    // SNAM: factions inherited from TNAM.
    assert_eq!(data.base_factions(lvlc_both, ref_both), &[(fact, 0)]);
    assert_eq!(
        game.template_source(lvlc_both, ref_both, |d| d.template_factions).map(|(id, _)| id),
        Some(tmpl_crea)
    );
    // AIDT: aggression & confidence inherited from TNAM.
    let (ai_src, ai_def) = game.template_source(lvlc_both, ref_both, |d| d.template_ai).unwrap();
    assert_eq!(ai_src, tmpl_crea);
    assert_eq!(ai_def.aggression, Some(95));
    assert_eq!(ai_def.confidence, Some(88));
    // PKID: packages inherited from TNAM.
    assert_eq!(game.package_list(ref_both), vec![pack]);
    assert_eq!(data.base_package_list(lvlc_tname_only, ref_tname_only), vec![pack]);
    // Model & stats MUST remain on picked LVLO creature, NOT TNAM.
    assert_eq!(
        data.model_base_at(lvlc_both, ref_both, fnv_sim::zones::LevelAt::plain(1)),
        picked_crea
    );
    let (stats_src, stats_def) = game.template_source(lvlc_both, ref_both, |d| d.template_stats).unwrap();
    assert_eq!(stats_src, picked_crea);
    assert_eq!(stats_def.level_raw, 4);

    // Load cell -> OnLoad sets stage 70; spawner script (stage 99) must NOT run.
    game.set_loaded(BTreeSet::from([cell]));
    dismiss_boxes(&mut game);
    assert_eq!(game.quest_state(q_id).stage(), 70);

    // Kill the TNAM-only (no LVLC.SCRI) ref -> GameMode increments counter & advances to 80.
    assert!(game.kill(ref_tname_only, Some(FormId::PLAYER_REF)));
    game.run_held_deaths();
    game.tick();
    dismiss_boxes(&mut game);
    assert_eq!(game.quest_state(q_id).stage(), 80);
}

#[test]
fn control2_tes4_lvlc_tname_renamed_non_english_editor_ids() {
    let names = TrialNames {
        quest: "QueteEpreuve02",
        tmpl_crea: "ModeleGardien02",
        picked_crea: "BeteChoisie02",
        lvlc_both: "ListeMixte02",
        lvlc_tname_only: "ListeModele02",
        faction: "FactionAdverse02",
        package: "RondePatrouille02",
        cell: "CourEpreuve02",
    };
    let bytes = build_trial_plugin_bytes(true, &names, 1, 0);
    let plugin = Plugin::parse(&bytes, "Epreuve02.esm".into()).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);
    let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());

    let q_id = FormId(0x0000_2001);
    let ref_tname_only = FormId(0x0000_2051);
    let cell = FormId(0x0000_2040);

    game.set_loaded(BTreeSet::from([cell]));
    dismiss_boxes(&mut game);
    assert_eq!(game.quest_state(q_id).stage(), 70);

    assert!(game.kill(ref_tname_only, Some(FormId::PLAYER_REF)));
    game.run_held_deaths();
    game.tick();
    dismiss_boxes(&mut game);
    assert_eq!(game.quest_state(q_id).stage(), 80);
}

#[test]
fn control3_tes4_lvlc_tname_remapped_formids_and_shifted_plugin_index() {
    let dummy_bytes = plugin_header(true, &[]);
    let dummy_master = Plugin::parse(&dummy_bytes, "BaseDummy.esm".into()).unwrap();
    let names = TrialNames {
        quest: "ShiftTrialQ",
        tmpl_crea: "ShiftTmplCrea",
        picked_crea: "ShiftPickedCrea",
        lvlc_both: "ShiftLvlcBoth",
        lvlc_tname_only: "ShiftLvlcTnamOnly",
        faction: "ShiftHostileFact",
        package: "ShiftPatrolPkg",
        cell: "ShiftArenaCell",
    };
    let shifted_bytes = build_trial_plugin_bytes(true, &names, 1, 0);
    let shifted_plugin = Plugin::parse(&shifted_bytes, "ShiftMod.esp".into()).unwrap();
    let (data, forms, refs) = build_world(&[dummy_master, shifted_plugin], true);

    let q_id = FormId(0x0100_2001);
    let s_tmpl = FormId(0x0100_2003);
    let fact = FormId(0x0100_2010);
    let pack = FormId(0x0100_2011);
    let tmpl_crea = FormId(0x0100_2020);
    let lvlc_tname_only = FormId(0x0100_2031);
    let cell = FormId(0x0100_2040);
    let ref_tname_only = FormId(0x0100_2051);

    assert_eq!(data.leveled_actors[&lvlc_tname_only].template, Some(tmpl_crea));
    let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    assert_eq!(game.ref_script(ref_tname_only), Some(s_tmpl));
    assert_eq!(data.base_factions(lvlc_tname_only, ref_tname_only), &[(fact, 0)]);
    assert_eq!(game.package_list(ref_tname_only), vec![pack]);

    game.set_loaded(BTreeSet::from([cell]));
    dismiss_boxes(&mut game);
    assert!(game.kill(ref_tname_only, Some(FormId::PLAYER_REF)));
    game.run_held_deaths();
    game.tick();
    dismiss_boxes(&mut game);
    assert_eq!(game.quest_state(q_id).stage(), 80);
}

#[test]
fn control4_tes4_lvlc_tname_winning_plugin_override_clears_or_swaps_tname() {
    let names = TrialNames {
        quest: "OverrideTrialQ",
        tmpl_crea: "OverrideTmplA",
        picked_crea: "OverridePicked",
        lvlc_both: "OverrideLvlcBoth",
        lvlc_tname_only: "OverrideLvlcOnly",
        faction: "OverrideFactA",
        package: "OverridePkgA",
        cell: "OverrideCell",
    };
    let base_bytes = build_trial_plugin_bytes(true, &names, 1, 0);
    let base_master = Plugin::parse(&base_bytes, "Base.esm".into()).unwrap();

    // Override 1: winning plugin overrides LVLC WITHOUT TNAM -> clears template!
    let mut clear_bytes = plugin_header(true, &["Base.esm"]);
    clear_bytes.extend_from_slice(&grup_top(
        b"LVLC",
        &lvlc_rec(
            0x0000_2030,
            names.lvlc_both,
            Some(0x0000_2004), // keep LVLC.SCRI
            None,              // TNAM removed by winning override
            &[(1, 0x0000_2021, 1)],
            true,
        ),
        true,
    ));
    let clear_esp = Plugin::parse(&clear_bytes, "ClearTnam.esp".into()).unwrap();
    let (data_c, forms_c, refs_c) = build_world(&[base_master, clear_esp], true);
    let game_c = Game::new(&data_c, World::new(&forms_c, &refs_c, SimConfig::default()), GameConfig::default());

    let lvlc_both = FormId(0x0000_2030);
    let ref_both = FormId(0x0000_2050);
    assert_eq!(data_c.leveled_actors[&lvlc_both].template, None);
    assert_eq!(game_c.ref_script(ref_both), Some(FormId(0x0000_2004))); // falls back to LVLC.SCRI
    assert!(data_c.base_factions(lvlc_both, ref_both).is_empty());
    assert!(game_c.package_list(ref_both).is_empty());

    // Override 2: winning plugin swaps TNAM to a new template actor in the override plugin.
    let base_master2 = Plugin::parse(&base_bytes, "Base.esm".into()).unwrap();
    let mut swap_bytes = plugin_header(true, &["Base.esm"]);
    let fact_b = 0x0100_3010u32;
    let pack_b = 0x0100_3011u32;
    let tmpl_b = 0x0100_3020u32;
    swap_bytes.extend_from_slice(&grup_top(b"FACT", &fact_rec(fact_b, "OverrideFactB", true), true));
    swap_bytes.extend_from_slice(&grup_top(b"PACK", &pack_rec(pack_b, "OverridePkgB", true), true));
    swap_bytes.extend_from_slice(&grup_top(
        b"CREA",
        &actor_rec(
            b"CREA",
            tmpl_b,
            "OverrideTmplB",
            None,
            Some((fact_b, 2)),
            (60, 77, 40, 30),
            Some(pack_b),
            "meshes\\tmpl_b.nif",
            12,
            true,
        ),
        true,
    ));
    swap_bytes.extend_from_slice(&grup_top(
        b"LVLC",
        &lvlc_rec(
            0x0000_2031,
            names.lvlc_tname_only,
            None,
            Some(tmpl_b),
            &[(1, 0x0000_2021, 1)],
            true,
        ),
        true,
    ));
    let swap_esp = Plugin::parse(&swap_bytes, "SwapTnam.esp".into()).unwrap();
    let (data_s, forms_s, refs_s) = build_world(&[base_master2, swap_esp], true);
    let game_s = Game::new(&data_s, World::new(&forms_s, &refs_s, SimConfig::default()), GameConfig::default());

    let lvlc_only = FormId(0x0000_2031);
    let ref_only = FormId(0x0000_2051);
    assert_eq!(data_s.leveled_actors[&lvlc_only].template, Some(FormId(tmpl_b)));
    assert_eq!(data_s.base_factions(lvlc_only, ref_only), &[(FormId(fact_b), 2)]);
    assert_eq!(game_s.package_list(ref_only), vec![FormId(pack_b)]);
    let (ai_src, ai_def) = game_s.template_source(lvlc_only, ref_only, |d| d.template_ai).unwrap();
    assert_eq!(ai_src, FormId(tmpl_b));
    assert_eq!(ai_def.aggression, Some(60));
    assert_eq!(ai_def.confidence, Some(77));
}

#[test]
fn control5_absent_tname_preserves_lvlc_scri_and_missing_tname_degrades_cleanly() {
    let table = FunctionTable::builtin().expect("builtin fn table");
    let env = MiniEnv {
        forms: HashMap::new(),
        vars: HashMap::new(),
    };
    let s_spawner = 0x0000_4001u32;
    let s_picked = 0x0000_4002u32;
    let fact_picked = 0x0000_4010u32;
    let crea_plain = 0x0000_4020u32;
    let crea_scripted = 0x0000_4021u32;
    let crea_tmpl_no_scri = 0x0000_4022u32;
    let lvlc_no_tname = 0x0000_4030u32;
    let lvlc_tname_no_scri = 0x0000_4031u32;
    let lvlc_dangling_tname = 0x0000_4032u32;
    let cell_id = 0x0000_4040u32;

    let mut bytes = plugin_header(true, &[]);
    bytes.extend_from_slice(&grup_top(
        b"NPC_",
        &actor_rec(b"NPC_", FormId::PLAYER_BASE.0, "Player", None, None, (0, 50, 50, 50), None, "p.nif", 1, true),
        true,
    ));
    let mut scpts = compile_scpt(s_spawner, "SpawnerOnlyScript", "scn SpawnerOnlyScript\nBegin GameMode\nEnd\n", &table, &env, true);
    scpts.extend_from_slice(&compile_scpt(s_picked, "PickedOnlyScript", "scn PickedOnlyScript\nBegin GameMode\nEnd\n", &table, &env, true));
    bytes.extend_from_slice(&grup_top(b"SCPT", &scpts, true));
    bytes.extend_from_slice(&grup_top(b"FACT", &fact_rec(fact_picked, "PickedFact", true), true));

    let mut creas = actor_rec(b"CREA", crea_plain, "PlainPicked", None, Some((fact_picked, 1)), (12, 34, 10, 0), None, "plain.nif", 3, true);
    creas.extend_from_slice(&actor_rec(b"CREA", crea_scripted, "ScriptedPicked", Some(s_picked), Some((fact_picked, 1)), (12, 34, 10, 0), None, "scr.nif", 3, true));
    creas.extend_from_slice(&actor_rec(b"CREA", crea_tmpl_no_scri, "TmplNoScri", None, None, (80, 90, 50, 10), None, "tmpl.nif", 9, true));
    bytes.extend_from_slice(&grup_top(b"CREA", &creas, true));

    let mut lvlcs = lvlc_rec(lvlc_no_tname, "LvlcNoTnam", Some(s_spawner), None, &[(1, crea_plain, 1)], true);
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_tname_no_scri, "LvlcTnamNoScri", Some(s_spawner), Some(crea_tmpl_no_scri), &[(1, crea_scripted, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_dangling_tname, "LvlcDanglingTnam", Some(s_spawner), Some(0x0000_DEAD), &[(1, crea_plain, 1)], true));
    bytes.extend_from_slice(&grup_top(b"LVLC", &lvlcs, true));

    let refs = vec![
        placed_actor(b"ACHR", FormId::PLAYER_REF.0, FormId::PLAYER_BASE.0, [0.0; 3], true),
        placed_actor(b"ACRE", 0x0000_4050, lvlc_no_tname, [10.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_4051, lvlc_tname_no_scri, [20.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_4052, lvlc_dangling_tname, [30.0, 0.0, 0.0], true),
    ];
    bytes.extend_from_slice(&cell_group(cell_id, "FallbackCell", &refs, true));

    let plugin = Plugin::parse(&bytes, "Fallback.esm".into()).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);
    let game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());

    // Absent TNAM keeps LVLC.SCRI working.
    assert_eq!(game.ref_script(FormId(0x0000_4050)), Some(FormId(s_spawner)));
    // TNAM without SCRI falls back cleanly to picked LVLO actor's script.
    assert_eq!(game.ref_script(FormId(0x0000_4051)), Some(FormId(s_picked)));
    // Dangling/missing TNAM degrades cleanly without panic to picked LVLO factions/AI and no script crash.
    assert_eq!(data.base_factions(FormId(lvlc_dangling_tname), FormId(0x0000_4052)), &[(FormId(fact_picked), 1)]);
    assert_eq!(
        game.template_source(FormId(lvlc_dangling_tname), FormId(0x0000_4052), |d| d.template_ai).map(|(id, _)| id),
        Some(FormId(crea_plain))
    );
    assert_eq!(game.ref_script(FormId(0x0000_4052)), None);
}

#[test]
fn control6_tname_npc_nested_lvlc_cycle_and_fallout_isolation() {
    // Part A: TES4 TNAM -> NPC_, nested LVLC -> LVLC(TNAM), outermost TNAM wins, and self-cycle.
    let table = FunctionTable::builtin().expect("builtin fn table");
    let env = MiniEnv {
        forms: HashMap::new(),
        vars: HashMap::new(),
    };
    let s_npc = 0x0000_5001u32;
    let s_outer = 0x0000_5002u32;
    let fact_npc = 0x0000_5010u32;
    let fact_outer = 0x0000_5011u32;
    let pack_npc = 0x0000_5012u32;
    let npc_tmpl = 0x0000_5020u32;
    let crea_outer_tmpl = 0x0000_5021u32;
    let crea_picked = 0x0000_5022u32;
    let lvlc_inner = 0x0000_5030u32;
    let lvlc_outer_no_tname = 0x0000_5031u32;
    let lvlc_outer_with_tname = 0x0000_5032u32;
    let lvlc_cycle = 0x0000_5033u32;
    let cell_id = 0x0000_5040u32;

    let mut bytes = plugin_header(true, &[]);
    let mut npcs = actor_rec(b"NPC_", FormId::PLAYER_BASE.0, "Player", None, None, (0, 50, 50, 50), None, "p.nif", 1, true);
    npcs.extend_from_slice(&actor_rec(b"NPC_", npc_tmpl, "NpcTemplate", Some(s_npc), Some((fact_npc, 3)), (85, 92, 60, 20), Some(pack_npc), "npc_tmpl.nif", 18, true));
    bytes.extend_from_slice(&grup_top(b"NPC_", &npcs, true));

    let mut scpts = compile_scpt(s_npc, "NpcTmplScript", "scn NpcTmplScript\nBegin GameMode\nEnd\n", &table, &env, true);
    scpts.extend_from_slice(&compile_scpt(s_outer, "OuterTmplScript", "scn OuterTmplScript\nBegin GameMode\nEnd\n", &table, &env, true));
    bytes.extend_from_slice(&grup_top(b"SCPT", &scpts, true));

    let mut facts = fact_rec(fact_npc, "NpcFact", true);
    facts.extend_from_slice(&fact_rec(fact_outer, "OuterFact", true));
    bytes.extend_from_slice(&grup_top(b"FACT", &facts, true));
    bytes.extend_from_slice(&grup_top(b"PACK", &pack_rec(pack_npc, "NpcPack", true), true));

    let mut creas = actor_rec(b"CREA", crea_outer_tmpl, "OuterTmpl", Some(s_outer), Some((fact_outer, 1)), (99, 99, 50, 0), None, "outer.nif", 30, true);
    creas.extend_from_slice(&actor_rec(b"CREA", crea_picked, "PickedLeaf", None, None, (5, 10, 10, 0), None, "leaf.nif", 2, true));
    bytes.extend_from_slice(&grup_top(b"CREA", &creas, true));

    let mut lvlcs = lvlc_rec(lvlc_inner, "InnerNpcTnam", None, Some(npc_tmpl), &[(1, crea_picked, 1)], true);
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_outer_no_tname, "OuterNoTnam", None, None, &[(1, lvlc_inner, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_outer_with_tname, "OuterWithTnam", None, Some(crea_outer_tmpl), &[(1, lvlc_inner, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_cycle, "CycleTnam", None, Some(lvlc_cycle), &[(1, crea_picked, 1)], true));
    bytes.extend_from_slice(&grup_top(b"LVLC", &lvlcs, true));

    let refs = vec![
        placed_actor(b"ACHR", FormId::PLAYER_REF.0, FormId::PLAYER_BASE.0, [0.0; 3], true),
        placed_actor(b"ACRE", 0x0000_5050, lvlc_inner, [10.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_5051, lvlc_outer_no_tname, [20.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_5052, lvlc_outer_with_tname, [30.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_5053, lvlc_cycle, [40.0, 0.0, 0.0], true),
    ];
    bytes.extend_from_slice(&cell_group(cell_id, "NestedCell", &refs, true));

    let plugin = Plugin::parse(&bytes, "Nested.esm".into()).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);
    let game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());

    // Direct TNAM -> NPC_.
    assert_eq!(game.ref_script(FormId(0x0000_5050)), Some(FormId(s_npc)));
    assert_eq!(data.base_factions(FormId(lvlc_inner), FormId(0x0000_5050)), &[(FormId(fact_npc), 3)]);
    assert_eq!(game.package_list(FormId(0x0000_5050)), vec![FormId(pack_npc)]);
    assert_eq!(data.model_base_at(FormId(lvlc_inner), FormId(0x0000_5050), fnv_sim::zones::LevelAt::plain(1)), FormId(crea_picked));

    // Nested Outer(None) -> Inner(TNAM -> NPC_).
    assert_eq!(game.ref_script(FormId(0x0000_5051)), Some(FormId(s_npc)));
    assert_eq!(data.base_factions(FormId(lvlc_outer_no_tname), FormId(0x0000_5051)), &[(FormId(fact_npc), 3)]);
    assert_eq!(game.package_list(FormId(0x0000_5051)), vec![FormId(pack_npc)]);

    // Nested Outer(TNAM) -> Inner(TNAM): outermost TNAM wins.
    assert_eq!(game.ref_script(FormId(0x0000_5052)), Some(FormId(s_outer)));
    assert_eq!(data.base_factions(FormId(lvlc_outer_with_tname), FormId(0x0000_5052)), &[(FormId(fact_outer), 1)]);

    // Self-cycle TNAM terminates cleanly and falls back to picked creature.
    assert_eq!(game.ref_script(FormId(0x0000_5053)), None);
    assert_eq!(
        game.template_source(FormId(lvlc_cycle), FormId(0x0000_5053), |d| d.template_ai).map(|(id, _)| id),
        Some(FormId(crea_picked))
    );

    // Part B: Fallout/FO3 isolation (`tes4 = false`) MUST ignore LVLC.TNAM completely.
    let fnv_names = TrialNames {
        quest: "FnvIsolationQ",
        tmpl_crea: "FnvTmplCrea",
        picked_crea: "FnvPickedCrea",
        lvlc_both: "FnvLvlcBoth",
        lvlc_tname_only: "FnvLvlcOnly",
        faction: "FnvHostileFact",
        package: "FnvPatrolPkg",
        cell: "FnvCell",
    };
    let fnv_bytes = build_trial_plugin_bytes(false, &fnv_names, 1, 0);
    let fnv_plugin = Plugin::parse(&fnv_bytes, "FnvIso.esm".into()).unwrap();
    let (fnv_data, fnv_forms, fnv_refs) = build_world(&[fnv_plugin], false);
    let fnv_game = Game::new(&fnv_data, World::new(&fnv_forms, &fnv_refs, SimConfig::default()), GameConfig::default());

    assert!(!fnv_data.is_oblivion());
    assert_eq!(fnv_data.leveled_actors[&FormId(0x0000_2031)].template, None);
    assert_eq!(fnv_game.ref_script(FormId(0x0000_2051)), None);
    assert!(fnv_data.base_factions(FormId(0x0000_2031), FormId(0x0000_2051)).is_empty());
    assert!(fnv_game.package_list(FormId(0x0000_2051)).is_empty());
}

#[test]
fn control7_multiple_lvlc_tname_deaths_across_cold_snapshot_restore() {
    let names = TrialNames {
        quest: "ColdSaveTrialQ",
        tmpl_crea: "ColdTmplCrea",
        picked_crea: "ColdPickedCrea",
        lvlc_both: "ColdLvlcBoth",
        lvlc_tname_only: "ColdLvlcOnly",
        faction: "ColdHostileFact",
        package: "ColdPatrolPkg",
        cell: "ColdArenaCell",
    };
    // 3 TNAM-only refs (0x2051, 0x2052, 0x2053); threshold = 3.
    let bytes = build_trial_plugin_bytes(true, &names, 3, 2);
    let plugin = Plugin::parse(&bytes, "ColdSave.esm".into()).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);

    let q_id = FormId(0x0000_2001);
    let cell = FormId(0x0000_2040);
    let r1 = FormId(0x0000_2051);
    let r2 = FormId(0x0000_2052);
    let r3 = FormId(0x0000_2053);

    let mut game1 = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    game1.set_loaded(BTreeSet::from([cell]));
    dismiss_boxes(&mut game1);
    assert_eq!(game1.quest_state(q_id).stage(), 70);

    // Kill first actor -> counter becomes 1, stage remains 70.
    assert!(game1.kill(r1, Some(FormId::PLAYER_REF)));
    game1.run_held_deaths();
    game1.tick();
    dismiss_boxes(&mut game1);
    assert_eq!(game1.quest_state(q_id).stage(), 70);
    assert_eq!(game1.var(InstKey::Quest { quest: q_id }, 1).num(), 1.0);

    // Cold JSON snapshot & restore into a brand new Game + World instance.
    let snap = game1.snapshot();
    let json = serde_json::to_string(&snap).expect("serialize snapshot");
    let restored: GameSnapshot = serde_json::from_str(&json).expect("deserialize snapshot");
    let restored_world = World::restore(&forms, &refs, &restored.sim).expect("restore World");
    let mut game2 = Game::restore(&data, restored_world, GameConfig::default(), &restored)
        .expect("restore Game");
    game2.set_loaded(BTreeSet::from([cell]));
    game2.tick();
    dismiss_boxes(&mut game2);
    // Must NOT double-count r1 after restore.
    assert_eq!(game2.var(InstKey::Quest { quest: q_id }, 1).num(), 1.0);
    assert_eq!(game2.quest_state(q_id).stage(), 70);

    // Kill r2 and r3 -> counter reaches 3 and advances quest to 80 strictly once.
    assert!(game2.kill(r2, Some(FormId::PLAYER_REF)));
    assert!(game2.kill(r3, Some(FormId::PLAYER_REF)));
    game2.run_held_deaths();
    game2.tick();
    dismiss_boxes(&mut game2);
    assert_eq!(game2.var(InstKey::Quest { quest: q_id }, 1).num(), 3.0);
    assert_eq!(game2.quest_state(q_id).stage(), 80);

    // Further ticks must not duplicate counts.
    game2.tick();
    assert_eq!(game2.var(InstKey::Quest { quest: q_id }, 1).num(), 3.0);
}

#[test]
fn finding1_unselected_lvlc_never_invents_tname_actor_behavior() {
    let table = FunctionTable::builtin().expect("builtin fn table");
    let q_id = 0x0000_6001u32;
    let s_quest = 0x0000_6002u32;
    let s_tmpl = 0x0000_6003u32;
    let s_list = 0x0000_6004u32;
    let fact_id = 0x0000_6010u32;
    let pack_id = 0x0000_6011u32;
    let tmpl_crea = 0x0000_6020u32;
    let picked_crea = 0x0000_6021u32;
    let lvlc_chance100 = 0x0000_6030u32;
    let lvlc_empty = 0x0000_6031u32;
    let lvlc_under_lvl = 0x0000_6032u32;
    let lvlc_cyclic_lvlo = 0x0000_6033u32;
    let lvlc_chance100_list_scri = 0x0000_6034u32;
    let cell_id = 0x0000_6040u32;

    let mut env = MiniEnv {
        forms: HashMap::new(),
        vars: HashMap::new(),
    };
    env.forms.insert("unpickq".to_string(), FormInfo { form: q_id, sig: *b"QUST" });
    env.vars.insert(
        q_id,
        vec![VarDecl { index: 1, name: "hits".to_string(), ty: VarType::Int }],
    );

    let q_src = "scn UnpickQScript\nshort hits\n";
    let tmpl_src = "scn UnpickTmplScript\n\
        Begin OnLoad\n\
          SetStage UnpickQ 70\n\
        End\n\
        Begin GameMode\n\
          set UnpickQ.hits to UnpickQ.hits + 1\n\
        End\n";
    let list_src = "scn UnpickListScript\nBegin GameMode\nEnd\n";

    let mut bytes = plugin_header(true, &[]);
    bytes.extend_from_slice(&grup_top(
        b"NPC_",
        &actor_rec(b"NPC_", FormId::PLAYER_BASE.0, "Player", None, None, (0, 50, 50, 50), None, "p.nif", 1, true),
        true,
    ));
    let mut scpts = compile_scpt(s_quest, "UnpickQScript", q_src, &table, &env, true);
    scpts.extend_from_slice(&compile_scpt(s_tmpl, "UnpickTmplScript", tmpl_src, &table, &env, true));
    scpts.extend_from_slice(&compile_scpt(s_list, "UnpickListScript", list_src, &table, &env, true));
    bytes.extend_from_slice(&grup_top(b"SCPT", &scpts, true));
    bytes.extend_from_slice(&grup_top(b"FACT", &fact_rec(fact_id, "UnpickFact", true), true));
    bytes.extend_from_slice(&grup_top(b"PACK", &pack_rec(pack_id, "UnpickPack", true), true));
    bytes.extend_from_slice(&grup_top(b"QUST", &qust_rec(q_id, "UnpickQ", s_quest, &[70], true), true));

    let mut creas = actor_rec(b"CREA", tmpl_crea, "UnpickTmpl", Some(s_tmpl), Some((fact_id, 0)), (95, 90, 50, 10), Some(pack_id), "t.nif", 10, true);
    creas.extend_from_slice(&actor_rec(b"CREA", picked_crea, "UnpickPicked", None, None, (5, 10, 10, 0), None, "c.nif", 1, true));
    bytes.extend_from_slice(&grup_top(b"CREA", &creas, true));

    let mut lvlcs = lvlc_rec_with_chance(lvlc_chance100, "LvlcChance100", 100, None, Some(tmpl_crea), &[(1, picked_crea, 1)], true);
    lvlcs.extend_from_slice(&lvlc_rec_with_chance(lvlc_empty, "LvlcEmpty", 0, None, Some(tmpl_crea), &[], true));
    lvlcs.extend_from_slice(&lvlc_rec_with_chance(lvlc_under_lvl, "LvlcUnderLvl", 0, None, Some(tmpl_crea), &[(50, picked_crea, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec_with_chance(lvlc_cyclic_lvlo, "LvlcCyclicLvlo", 0, None, Some(tmpl_crea), &[(1, lvlc_cyclic_lvlo, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec_with_chance(lvlc_chance100_list_scri, "LvlcChance100ListScri", 100, Some(s_list), Some(tmpl_crea), &[(1, picked_crea, 1)], true));
    bytes.extend_from_slice(&grup_top(b"LVLC", &lvlcs, true));

    let refs = vec![
        placed_actor(b"ACHR", FormId::PLAYER_REF.0, FormId::PLAYER_BASE.0, [0.0; 3], true),
        placed_actor(b"ACRE", 0x0000_6050, lvlc_chance100, [10.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_6051, lvlc_empty, [20.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_6052, lvlc_under_lvl, [30.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_6053, lvlc_cyclic_lvlo, [40.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_6054, lvlc_chance100_list_scri, [50.0, 0.0, 0.0], true),
    ];
    bytes.extend_from_slice(&cell_group(cell_id, "UnpickCell", &refs, true));

    let plugin = Plugin::parse(&bytes, "Unpick.esm".into()).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);
    let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());

    for (base, ref_id) in [
        (FormId(lvlc_chance100), FormId(0x0000_6050)),
        (FormId(lvlc_empty), FormId(0x0000_6051)),
        (FormId(lvlc_under_lvl), FormId(0x0000_6052)),
        (FormId(lvlc_cyclic_lvlo), FormId(0x0000_6053)),
    ] {
        assert!(data.base_factions(base, ref_id).is_empty(), "unpicked {base:?} must not inherit TNAM factions");
        assert!(game.template_source(base, ref_id, |d| d.template_ai).is_none(), "unpicked {base:?} must not inherit TNAM AI");
        assert!(game.package_list(ref_id).is_empty(), "unpicked {base:?} must not inherit TNAM packages");
        assert_eq!(game.ref_script(ref_id), None, "unpicked {base:?} must not run TNAM script");
    }

    // List-level LVLC.SCRI is still preserved when no actor spawned, while TNAM actor data stays absent.
    let list_scri_ref = FormId(0x0000_6054);
    assert_eq!(game.ref_script(list_scri_ref), Some(FormId(s_list)));
    assert!(data.base_factions(FormId(lvlc_chance100_list_scri), list_scri_ref).is_empty());
    assert!(game.template_source(FormId(lvlc_chance100_list_scri), list_scri_ref, |d| d.template_ai).is_none());
    assert!(game.package_list(list_scri_ref).is_empty());

    // Loading the cell and ticking GameMode must produce zero TNAM OnLoad/GameMode effects.
    game.set_loaded(BTreeSet::from([FormId(cell_id)]));
    game.tick();
    dismiss_boxes(&mut game);
    assert_eq!(game.quest_state(FormId(q_id)).stage(), 0);
    assert_eq!(game.var(InstKey::Quest { quest: FormId(q_id) }, 1).num(), 0.0);
}

#[test]
fn finding2_surveyed_and_runtime_template_sources_agree_and_tplt_followed() {
    let table = FunctionTable::builtin().expect("builtin fn table");
    let env = MiniEnv {
        forms: HashMap::new(),
        vars: HashMap::new(),
    };
    let s_parent = 0x0000_7001u32;
    let s_picked = 0x0000_7002u32;
    let s_list = 0x0000_7003u32;
    let crea_picked = 0x0000_7020u32;
    let crea_picked_scripted = 0x0000_7021u32;
    let crea_other = 0x0000_7022u32;
    let crea_tplt_parent = 0x0000_7023u32;
    let crea_tname_child = 0x0000_7024u32;
    let crea_tname_unscripted = 0x0000_7025u32;
    let lvlc_self_tname = 0x0000_7030u32;
    let lvlc_no_tname_other = 0x0000_7031u32;
    let lvlc_malformed_tname = 0x0000_7032u32;
    let lvlc_tplt_chain = 0x0000_7033u32;
    let lvlc_unscripted_tname = 0x0000_7034u32;
    let lvlc_compete_no_tname = 0x0000_7035u32;
    let lvlc_inner_nested_tname = 0x0000_7036u32;
    let lvlc_mid_chance100 = 0x0000_7037u32;
    let lvlc_outer_via_mid_tname = 0x0000_7038u32;
    let cell_id = 0x0000_7040u32;

    let mut bytes = plugin_header(true, &[]);
    bytes.extend_from_slice(&grup_top(
        b"NPC_",
        &actor_rec(b"NPC_", FormId::PLAYER_BASE.0, "Player", None, None, (0, 50, 50, 50), None, "p.nif", 1, true),
        true,
    ));
    let mut scpts = compile_scpt(s_parent, "ParentTpltScript", "scn ParentTpltScript\nBegin GameMode\nEnd\n", &table, &env, true);
    scpts.extend_from_slice(&compile_scpt(s_picked, "PickedActorScript", "scn PickedActorScript\nBegin GameMode\nEnd\n", &table, &env, true));
    scpts.extend_from_slice(&compile_scpt(s_list, "ListFallbackScript", "scn ListFallbackScript\nBegin GameMode\nEnd\n", &table, &env, true));
    bytes.extend_from_slice(&grup_top(b"SCPT", &scpts, true));

    let mut creas = actor_rec(b"CREA", crea_picked, "SurveyPicked", None, None, (10, 20, 10, 0), None, "a.nif", 1, true);
    creas.extend_from_slice(&actor_rec(b"CREA", crea_picked_scripted, "SurveyPickedScr", Some(s_picked), None, (10, 20, 10, 0), None, "b.nif", 1, true));
    creas.extend_from_slice(&actor_rec(b"CREA", crea_other, "SurveyOther", None, None, (30, 40, 10, 0), None, "c.nif", 1, true));
    creas.extend_from_slice(&actor_rec(b"CREA", crea_tplt_parent, "SurveyTpltParent", Some(s_parent), None, (70, 80, 10, 0), None, "d.nif", 5, true));
    creas.extend_from_slice(&actor_rec(b"CREA", crea_tname_unscripted, "SurveyUnscriptedTnam", None, None, (75, 85, 10, 0), None, "e.nif", 5, true));
    // Child creature with TPLT pointing to crea_tplt_parent (we set template_script in data overlay below).
    let mut child_body = sub(b"EDID", &cstr("SurveyTnamChild"));
    child_body.extend_from_slice(&sub(b"ACBS", &tes4_acbs(5)));
    child_body.extend_from_slice(&sub(b"TPLT", &crea_tplt_parent.to_le_bytes()));
    creas.extend_from_slice(&rec(b"CREA", crea_tname_child, 0, &child_body, true));
    bytes.extend_from_slice(&grup_top(b"CREA", &creas, true));

    let mut lvlcs = lvlc_rec(lvlc_self_tname, "SurveySelfTnam", None, Some(lvlc_self_tname), &[(1, crea_picked, 1)], true);
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_no_tname_other, "SurveyNoTnamOther", None, None, &[(1, crea_other, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_malformed_tname, "SurveyMalformedTnam", None, Some(lvlc_no_tname_other), &[(1, crea_picked, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_tplt_chain, "SurveyTpltChain", None, Some(crea_tname_child), &[(1, crea_picked, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_unscripted_tname, "SurveyUnscrTnam", Some(s_list), Some(crea_tname_unscripted), &[(1, crea_picked_scripted, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_compete_no_tname, "SurveyCompeteNoTnam", Some(s_list), None, &[(1, crea_picked_scripted, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_inner_nested_tname, "SurveyInnerNestedTnam", None, Some(crea_tplt_parent), &[(1, crea_other, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec_with_chance(lvlc_mid_chance100, "SurveyMidChance100", 100, None, None, &[(1, lvlc_inner_nested_tname, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_outer_via_mid_tname, "SurveyOuterViaMidTnam", None, Some(lvlc_mid_chance100), &[(1, crea_picked, 1)], true));
    bytes.extend_from_slice(&grup_top(b"LVLC", &lvlcs, true));

    let refs = vec![
        placed_actor(b"ACHR", FormId::PLAYER_REF.0, FormId::PLAYER_BASE.0, [0.0; 3], true),
        placed_actor(b"ACRE", 0x0000_7050, lvlc_self_tname, [10.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_7051, lvlc_malformed_tname, [20.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_7052, lvlc_tplt_chain, [30.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_7053, lvlc_unscripted_tname, [40.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_7054, lvlc_compete_no_tname, [50.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_7055, lvlc_outer_via_mid_tname, [60.0, 0.0, 0.0], true),
    ];
    bytes.extend_from_slice(&cell_group(cell_id, "SurveyCell", &refs, true));

    let plugin = Plugin::parse(&bytes, "Survey.esm".into()).unwrap();
    let (mut data, forms, refs) = build_world(&[plugin], true);
    // Mark `template_script` flag on `crea_tname_child` so its TPLT -> crea_tplt_parent chain is active.
    data.actors.get_mut(&FormId(crea_tname_child)).unwrap().template_script = true;

    let game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());

    // 1. Self-TNAM cyclic fixture: surveyed sources_into agrees with runtime fallback (`crea_picked`).
    assert_eq!(
        data.template_sources_any_pick(FormId(lvlc_self_tname), |d| d.template_ai),
        vec![FormId(crea_picked)]
    );
    assert_eq!(
        game.template_source(FormId(lvlc_self_tname), FormId(0x0000_7050), |d| d.template_ai).map(|(id, _)| id),
        Some(FormId(crea_picked))
    );

    // 2. Malformed TNAM -> list without TNAM: surveyed agrees with runtime fallback (`crea_picked`, NOT `crea_other`).
    assert_eq!(
        data.template_sources_any_pick(FormId(lvlc_malformed_tname), |d| d.template_ai),
        vec![FormId(crea_picked)]
    );
    assert_eq!(
        game.template_source(FormId(lvlc_malformed_tname), FormId(0x0000_7051), |d| d.template_ai).map(|(id, _)| id),
        Some(FormId(crea_picked))
    );

    // 3. Valid flagged TPLT chain from TNAM actor is followed by both surveyed and runtime `ref_script`.
    assert_eq!(
        data.template_sources_any_pick(FormId(lvlc_tplt_chain), |d| d.template_script),
        vec![FormId(crea_tplt_parent)]
    );
    assert_eq!(game.ref_script(FormId(0x0000_7052)), Some(FormId(s_parent)));

    // 4. Unscripted TNAM falls back to scripted LVLO pick (`s_picked`) at runtime AND in
    // surveyed `template_script` sources, while `template_factions` still includes ONLY TNAM.
    assert_eq!(game.ref_script(FormId(0x0000_7053)), Some(FormId(s_picked)));
    assert!(
        data.template_sources_any_pick(FormId(lvlc_unscripted_tname), |d| d.template_script)
            .contains(&FormId(crea_picked_scripted)),
        "surveyed template_script sources must include LVLO script fallback when TNAM is unscripted"
    );
    assert_eq!(
        data.template_sources_any_pick(FormId(lvlc_unscripted_tname), |d| d.template_factions),
        vec![FormId(crea_tname_unscripted)],
        "surveyed template_factions must keep TNAM only without leaking LVLO"
    );

    // 5. Competing LVLO.SCRI vs LVLC.SCRI when TNAM is absent prefers picked actor script (`s_picked`).
    assert_eq!(game.ref_script(FormId(0x0000_7054)), Some(FormId(s_picked)));

    // 6. Intermediate chance_none = 100 list must NOT expose nested TNAM in surveyed sources_into
    // (matching runtime Picks::pick refusal and fallback to `crea_picked`).
    assert_eq!(
        data.template_sources_any_pick(FormId(lvlc_outer_via_mid_tname), |d| d.template_ai),
        vec![FormId(crea_picked)]
    );
    assert_eq!(
        game.template_source(FormId(lvlc_outer_via_mid_tname), FormId(0x0000_7055), |d| d.template_ai)
            .map(|(id, _)| id),
        Some(FormId(crea_picked))
    );
}

#[test]
fn finding3_legacy_save_restores_onload_for_stationary_and_moved_tes4_template_refs() {
    let table = FunctionTable::builtin().expect("builtin fn table");
    let q_id = 0x0000_8001u32;
    let s_quest = 0x0000_8002u32;
    let s_onload = 0x0000_8003u32;
    let tmpl_crea = 0x0000_8020u32;
    let picked_crea = 0x0000_8021u32;
    let lvlc_id = 0x0000_8030u32;
    let cell_id = 0x0000_8040u32;
    let r_stat = FormId(0x0000_8050);
    let r_moved = FormId(0x0000_8051);

    let mut env = MiniEnv {
        forms: HashMap::new(),
        vars: HashMap::new(),
    };
    env.forms.insert("legacyq".to_string(), FormInfo { form: q_id, sig: *b"QUST" });
    env.vars.insert(
        q_id,
        vec![VarDecl { index: 1, name: "onloadCount".to_string(), ty: VarType::Int }],
    );

    let q_src = "scn LegacyQScript\nshort onloadCount\n";
    let onload_src = "scn LegacyOnLoadScript\n\
        Begin OnLoad\n\
          set LegacyQ.onloadCount to LegacyQ.onloadCount + 1\n\
        End\n";

    let mut bytes = plugin_header(true, &[]);
    bytes.extend_from_slice(&grup_top(
        b"NPC_",
        &actor_rec(b"NPC_", FormId::PLAYER_BASE.0, "Player", None, None, (0, 50, 50, 50), None, "p.nif", 1, true),
        true,
    ));
    let mut scpts = compile_scpt(s_quest, "LegacyQScript", q_src, &table, &env, true);
    scpts.extend_from_slice(&compile_scpt(s_onload, "LegacyOnLoadScript", onload_src, &table, &env, true));
    bytes.extend_from_slice(&grup_top(b"SCPT", &scpts, true));
    bytes.extend_from_slice(&grup_top(b"QUST", &qust_rec(q_id, "LegacyQ", s_quest, &[], true), true));

    let mut creas = actor_rec(b"CREA", tmpl_crea, "LegacyTmpl", Some(s_onload), None, (10, 50, 50, 0), None, "t.nif", 1, true);
    creas.extend_from_slice(&actor_rec(b"CREA", picked_crea, "LegacyPicked", None, None, (10, 50, 50, 0), None, "c.nif", 1, true));
    bytes.extend_from_slice(&grup_top(b"CREA", &creas, true));
    bytes.extend_from_slice(&grup_top(b"LVLC", &lvlc_rec(lvlc_id, "LegacyLvlc", None, Some(tmpl_crea), &[(1, picked_crea, 1)], true), true));

    let refs = vec![
        placed_actor(b"ACHR", FormId::PLAYER_REF.0, FormId::PLAYER_BASE.0, [0.0; 3], true),
        placed_actor(b"ACRE", r_stat.0, lvlc_id, [10.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", r_moved.0, lvlc_id, [20.0, 0.0, 0.0], true),
    ];
    bytes.extend_from_slice(&cell_group(cell_id, "LegacyCell", &refs, true));

    let plugin = Plugin::parse(&bytes, "Legacy.esm".into()).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);

    let mut base_game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    base_game.set_loaded(BTreeSet::from([FormId(cell_id)]));
    base_game.moved.insert(r_moved);
    // Reset counter to 0 before snapshotting to isolate restore-time OnLoad behavior.
    base_game.store(InstKey::Quest { quest: FormId(q_id) }, Some(FormId(s_quest)), 1, fnv_script::vm::Value::Num(0.0), "", true);

    // Legacy save (`template_onloads_run = false`): BOTH stationary & moved living TES4
    // template-only refs must run legacy OnLoad strictly once on restore.
    let mut legacy_snap = base_game.snapshot();
    legacy_snap.template_onloads_run = false;
    let legacy_world = World::restore(&forms, &refs, &legacy_snap.sim).unwrap();
    let mut legacy_game = Game::restore(&data, legacy_world, GameConfig::default(), &legacy_snap).unwrap();
    legacy_game.tick();
    assert_eq!(legacy_game.var(InstKey::Quest { quest: FormId(q_id) }, 1).num(), 2.0);
    legacy_game.tick();
    assert_eq!(legacy_game.var(InstKey::Quest { quest: FormId(q_id) }, 1).num(), 2.0);

    // Modern save (`template_onloads_run = true`): must NOT replay OnLoad on restore.
    let modern_snap = base_game.snapshot();
    assert!(modern_snap.template_onloads_run);
    let modern_world = World::restore(&forms, &refs, &modern_snap.sim).unwrap();
    let mut modern_game = Game::restore(&data, modern_world, GameConfig::default(), &modern_snap).unwrap();
    modern_game.tick();
    assert_eq!(modern_game.var(InstKey::Quest { quest: FormId(q_id) }, 1).num(), 0.0);
}

#[test]
fn blocker1_stationary_initially_empty_and_chance100_lvlc_schedules_across_runtime_list_edits() {
    let table = FunctionTable::builtin().expect("builtin fn table");
    let q_id = 0x0000_9001u32;
    let s_quest = 0x0000_9002u32;
    let s_tick = 0x0000_9003u32;
    let tmpl_crea = 0x0000_9020u32;
    let picked_crea = 0x0000_9021u32;
    let lvlc_empty = 0x0000_9030u32;
    let lvlc_chance100 = 0x0000_9031u32;
    let cell_id = 0x0000_9040u32;

    let mut env = MiniEnv {
        forms: HashMap::new(),
        vars: HashMap::new(),
    };
    env.forms.insert("dyneditq".to_string(), FormInfo { form: q_id, sig: *b"QUST" });
    env.vars.insert(
        q_id,
        vec![VarDecl { index: 1, name: "ticks".to_string(), ty: VarType::Int }],
    );

    let q_src = "scn DynEditQScript\nshort ticks\n";
    let tick_src = "scn DynEditTickScript\n\
        Begin GameMode\n\
          set DynEditQ.ticks to DynEditQ.ticks + 1\n\
        End\n";

    let mut bytes = plugin_header(true, &[]);
    bytes.extend_from_slice(&grup_top(
        b"NPC_",
        &actor_rec(b"NPC_", FormId::PLAYER_BASE.0, "Player", None, None, (0, 50, 50, 50), None, "p.nif", 1, true),
        true,
    ));
    let mut scpts = compile_scpt(s_quest, "DynEditQScript", q_src, &table, &env, true);
    scpts.extend_from_slice(&compile_scpt(s_tick, "DynEditTickScript", tick_src, &table, &env, true));
    bytes.extend_from_slice(&grup_top(b"SCPT", &scpts, true));
    bytes.extend_from_slice(&grup_top(b"QUST", &qust_rec(q_id, "DynEditQ", s_quest, &[], true), true));

    let mut creas = actor_rec(b"CREA", tmpl_crea, "DynEditTmpl", Some(s_tick), None, (10, 50, 50, 0), None, "t.nif", 1, true);
    creas.extend_from_slice(&actor_rec(b"CREA", picked_crea, "DynEditPicked", None, None, (10, 50, 50, 0), None, "c.nif", 1, true));
    bytes.extend_from_slice(&grup_top(b"CREA", &creas, true));

    let mut lvlcs = lvlc_rec_with_chance(lvlc_empty, "DynEditEmptyLvlc", 0, None, Some(tmpl_crea), &[], true);
    lvlcs.extend_from_slice(&lvlc_rec_with_chance(lvlc_chance100, "DynEditChance100Lvlc", 100, None, Some(tmpl_crea), &[(1, picked_crea, 1)], true));
    bytes.extend_from_slice(&grup_top(b"LVLC", &lvlcs, true));

    let refs = vec![
        placed_actor(b"ACHR", FormId::PLAYER_REF.0, FormId::PLAYER_BASE.0, [0.0; 3], true),
        placed_actor(b"ACRE", 0x0000_9050, lvlc_empty, [10.0, 0.0, 0.0], true),
        placed_actor(b"ACRE", 0x0000_9051, lvlc_chance100, [20.0, 0.0, 0.0], true),
    ];
    bytes.extend_from_slice(&cell_group(cell_id, "DynEditCell", &refs, true));

    let plugin = Plugin::parse(&bytes, "DynEdit.esm".into()).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);

    let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    game.set_loaded(BTreeSet::from([FormId(cell_id)]));

    // Before runtime edits: both stationary refs are unpickable -> 0 GameMode ticks.
    game.tick();
    assert_eq!(game.var(InstKey::Quest { quest: FormId(q_id) }, 1).num(), 0.0);

    // Add an eligible creature to the initially empty LVLC at runtime -> stationary ref ticks.
    game.run_source("AddCreatureToLeveledList DynEditEmptyLvlc DynEditPicked 1\n", Default::default()).unwrap();
    game.tick();
    assert_eq!(game.var(InstKey::Quest { quest: FormId(q_id) }, 1).num(), 1.0);

    // Lower chance_none on the LVLD=100 LVLC at runtime -> both stationary refs tick (+2).
    game.run_source("SetChanceNone DynEditChance100Lvlc 0\n", Default::default()).unwrap();
    game.tick();
    assert_eq!(game.var(InstKey::Quest { quest: FormId(q_id) }, 1).num(), 3.0);

    // Restoring chance_none = 100 stops the second ref while the first keeps ticking (+1).
    game.run_source("SetChanceNone DynEditChance100Lvlc 100\n", Default::default()).unwrap();
    game.tick();
    assert_eq!(game.var(InstKey::Quest { quest: FormId(q_id) }, 1).num(), 4.0);

    // Cold JSON snapshot/restore preserves save-persisted `AddCreatureToLeveledList`
    // scheduling for the stationary initially-empty LVLC ref (+1).
    let snap = game.snapshot();
    let json = serde_json::to_string(&snap).unwrap();
    let restored_snap: GameSnapshot = serde_json::from_str(&json).unwrap();
    let restored_world = World::restore(&forms, &refs, &restored_snap.sim).unwrap();
    let mut game2 = Game::restore(&data, restored_world, GameConfig::default(), &restored_snap).unwrap();
    game2.tick();
    assert_eq!(game2.var(InstKey::Quest { quest: FormId(q_id) }, 1).num(), 5.0);

    // Clearing the restored list stops incrementing immediately!
    game2.run_source("LeveledListClear DynEditEmptyLvlc\n", Default::default()).unwrap();
    game2.tick();
    assert_eq!(game2.var(InstKey::Quest { quest: FormId(q_id) }, 1).num(), 5.0);
}

#[test]
fn c4_medium1_and_medium2_pick_only_fallback_and_order_independent_shared_tname() {
    let table = FunctionTable::builtin().expect("builtin fn table");
    let env = MiniEnv {
        forms: HashMap::new(),
        vars: HashMap::new(),
    };
    let s_t = 0x0000_A001u32;
    let s_p = 0x0000_A002u32;
    let s_q = 0x0000_A003u32;
    let crea_u = 0x0000_A020u32; // unscripted TNAM
    let crea_t = 0x0000_A021u32; // scripted TNAM
    let crea_p = 0x0000_A022u32; // scripted LVLO actor P
    let crea_q = 0x0000_A023u32; // scripted LVLO actor Q
    let lvlc_b = 0x0000_A030u32; // TNAM T, LVLO P
    let lvlc_a = 0x0000_A031u32; // unscripted TNAM U, LVLO B
    let lvlc_c = 0x0000_A032u32; // TNAM T, LVLO Q
    let lvlc_root_bc = 0x0000_A033u32; // untemplated root [B, C]
    let lvlc_root_cb = 0x0000_A034u32; // untemplated root [C, B]
    let cell_id = 0x0000_A040u32;

    let mut bytes = plugin_header(true, &[]);
    bytes.extend_from_slice(&grup_top(
        b"NPC_",
        &actor_rec(b"NPC_", FormId::PLAYER_BASE.0, "Player", None, None, (0, 50, 50, 50), None, "p.nif", 1, true),
        true,
    ));
    let mut scpts = compile_scpt(s_t, "C4ScriptT", "scn C4ScriptT\nBegin GameMode\nEnd\n", &table, &env, true);
    scpts.extend_from_slice(&compile_scpt(s_p, "C4ScriptP", "scn C4ScriptP\nBegin GameMode\nEnd\n", &table, &env, true));
    scpts.extend_from_slice(&compile_scpt(s_q, "C4ScriptQ", "scn C4ScriptQ\nBegin GameMode\nEnd\n", &table, &env, true));
    bytes.extend_from_slice(&grup_top(b"SCPT", &scpts, true));

    let mut creas = actor_rec(b"CREA", crea_u, "C4UnscrU", None, None, (50, 50, 50, 0), None, "u.nif", 1, true);
    creas.extend_from_slice(&actor_rec(b"CREA", crea_t, "C4ScrT", Some(s_t), None, (80, 80, 50, 0), None, "t.nif", 1, true));
    creas.extend_from_slice(&actor_rec(b"CREA", crea_p, "C4ScrP", Some(s_p), None, (10, 10, 10, 0), None, "p.nif", 1, true));
    creas.extend_from_slice(&actor_rec(b"CREA", crea_q, "C4ScrQ", Some(s_q), None, (10, 10, 10, 0), None, "q.nif", 1, true));
    bytes.extend_from_slice(&grup_top(b"CREA", &creas, true));

    let mut lvlcs = lvlc_rec(lvlc_b, "C4LvlcB", None, Some(crea_t), &[(1, crea_p, 1)], true);
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_a, "C4LvlcA", None, Some(crea_u), &[(1, lvlc_b, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_c, "C4LvlcC", None, Some(crea_t), &[(1, crea_q, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_root_bc, "C4RootBC", None, None, &[(1, lvlc_b, 1), (1, lvlc_c, 1)], true));
    lvlcs.extend_from_slice(&lvlc_rec(lvlc_root_cb, "C4RootCB", None, None, &[(1, lvlc_c, 1), (1, lvlc_b, 1)], true));
    bytes.extend_from_slice(&grup_top(b"LVLC", &lvlcs, true));

    let refs = vec![
        placed_actor(b"ACHR", FormId::PLAYER_REF.0, FormId::PLAYER_BASE.0, [0.0; 3], true),
        placed_actor(b"ACRE", 0x0000_A050, lvlc_a, [10.0, 0.0, 0.0], true),
    ];
    bytes.extend_from_slice(&cell_group(cell_id, "C4Cell", &refs, true));

    let plugin = Plugin::parse(&bytes, "C4Survey.esm".into()).unwrap();
    let (data, forms, refs) = build_world(&[plugin], true);
    let game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());

    // Medium #1: Outer A(unscripted TNAM U) -> LVLO B(scripted TNAM T, LVLO P).
    // Runtime falls back to picked actor P (`s_p`), NEVER B's inner TNAM T (`s_t`).
    assert_eq!(game.ref_script(FormId(0x0000_A050)), Some(FormId(s_p)));
    let a_scripts = data.template_sources_any_pick(FormId(lvlc_a), |d| d.template_script);
    assert!(a_scripts.contains(&FormId(crea_p)), "must include picked actor P fallback: {a_scripts:?}");
    assert!(!a_scripts.contains(&FormId(crea_t)), "must NOT include inner list B's TNAM T: {a_scripts:?}");
    assert_eq!(
        data.template_sources_any_pick(FormId(lvlc_a), |d| d.template_factions),
        vec![FormId(crea_u)]
    );
    assert_eq!(
        data.template_sources_any_pick(FormId(lvlc_a), |d| d.template_ai),
        vec![FormId(crea_u)]
    );
    assert_eq!(
        data.template_sources_any_pick(FormId(lvlc_a), |d| d.template_packages),
        vec![FormId(crea_u)]
    );

    // Medium #2: Untemplated root -> [B(TNAM T, LVLO P), C(TNAM T, LVLO Q)] and reversed [C, B]
    // MUST both yield identical script sources `{T}`, excluding BOTH P and Q regardless of order!
    let bc_scripts = data.template_sources_any_pick(FormId(lvlc_root_bc), |d| d.template_script);
    let cb_scripts = data.template_sources_any_pick(FormId(lvlc_root_cb), |d| d.template_script);
    assert_eq!(bc_scripts, vec![FormId(crea_t)], "root [B, C] must yield only shared scripted TNAM T");
    assert_eq!(cb_scripts, vec![FormId(crea_t)], "root [C, B] must yield identical shared scripted TNAM T");
}

#[path = "oblivion_lvlc_tnam/leveled_hit.rs"]
mod leveled_hit;
