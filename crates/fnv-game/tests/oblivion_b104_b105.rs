//! Regression tests for Oblivion `B104` (daytime unlocked owned cells falsely flagged
//! as trespassing, forced-entry lifetime & save/reload persistence) and `B105`
//! (same-faction high-aggression actors, winning TES4 `FACT.XNAM` negative rivalry,
//! active Frenzy exception, and provocation self-help suppression), using purely
//! synthetic TES4 and Fallout plugins with changed FormIDs, winning overrides, absent
//! records, and FNV default regression guards.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::awareness::{Cause, State};
use fnv_game::crime::FORM_OFF_LIMITS;
use fnv_game::data::GameData;
use fnv_game::detection::{Band, Detection};
use fnv_game::game::{Game, GameConfig};
use fnv_game::provocation::{Note, Why, ALLY, NEUTRAL};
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

fn tes4_header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&0i32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut body = sub(b"HEDR", hedr);
    for m in masters {
        body.extend(sub(b"MAST", cstr(m)));
        body.extend(sub(b"DATA", 0u64.to_le_bytes().to_vec()));
    }
    record(tes4, b"TES4", if masters.is_empty() { 1 } else { 0 }, 0, body)
}

fn build_plugin(tes4: bool, masters: &[&str], groups: Vec<Vec<u8>>) -> Vec<u8> {
    let mut out = tes4_header(tes4, masters);
    for g in groups {
        out.extend(g);
    }
    out
}

fn load_game(tes4: bool, files: &[(&str, Vec<u8>)]) -> (GameData, FormStore, RefTable) {
    let plugins: Vec<Plugin> = files
        .iter()
        .map(|(name, bytes)| Plugin::parse(bytes, (*name).into()).expect("parse synthetic plugin"))
        .collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 { fnv_esm::HeaderFormat::Tes4 } else { fnv_esm::HeaderFormat::Fallout },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("functions json");
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    (data, forms, refs)
}

fn round_trip<'a>(
    data: &'a GameData,
    forms: &'a FormStore,
    refs: &'a RefTable,
    g: &Game<'a>,
) -> Game<'a> {
    let snap = g.snapshot();
    let json = serde_json::to_string(&snap).expect("serialize snapshot");
    let decoded: fnv_game::game::GameSnapshot =
        serde_json::from_str(&json).expect("deserialize snapshot");
    let world = World::restore(forms, refs, &decoded.sim)
        .expect("restore world");
    Game::restore(data, world, GameConfig::default(), &decoded).expect("restore game")
}

fn glob_rec(tes4: bool, fid: u32, edid: &str, value: f32) -> Vec<u8> {
    let mut body = sub(b"EDID", cstr(edid));
    body.extend(sub(b"FNAM", vec![b'f']));
    body.extend(sub(b"FLTV", value.to_le_bytes().to_vec()));
    record(tes4, b"GLOB", 0, fid, body)
}

fn cell_rec(tes4: bool, fid: u32, edid: &str, hdr_flags: u32, data_flags: u8, owner: Option<u32>) -> Vec<u8> {
    let mut body = sub(b"EDID", cstr(edid));
    body.extend(sub(b"DATA", vec![data_flags]));
    if let Some(o) = owner {
        body.extend(sub(b"XOWN", o.to_le_bytes().to_vec()));
    }
    record(tes4, b"CELL", hdr_flags, fid, body)
}

fn door_refr_with_key(
    tes4: bool,
    fid: u32,
    base: u32,
    dest_door: u32,
    lock_level: Option<u8>,
    key: Option<u32>,
) -> Vec<u8> {
    let mut body = sub(b"NAME", base.to_le_bytes().to_vec());
    let mut xtel = Vec::with_capacity(28);
    xtel.extend_from_slice(&dest_door.to_le_bytes());
    xtel.extend_from_slice(&[0u8; 24]);
    body.extend(sub(b"XTEL", xtel));
    if let Some(lvl) = lock_level {
        let mut xloc = Vec::with_capacity(12);
        xloc.push(lvl);
        xloc.extend_from_slice(&[0u8; 3]);
        xloc.extend_from_slice(&key.unwrap_or(0).to_le_bytes());
        xloc.extend_from_slice(&[0u8; 4]);
        body.extend(sub(b"XLOC", xloc));
    }
    body.extend(sub(b"DATA", vec![0u8; 24]));
    record(tes4, b"REFR", 0x0000_0400, fid, body)
}

fn door_refr(tes4: bool, fid: u32, base: u32, dest_door: u32, lock_level: Option<u8>) -> Vec<u8> {
    door_refr_with_key(tes4, fid, base, dest_door, lock_level, None)
}

fn fact_rec_tes4(fid: u32, edid: &str, flags: u8, xnam: &[(u32, i32)]) -> Vec<u8> {
    let mut body = sub(b"EDID", cstr(edid));
    body.extend(sub(b"DATA", vec![flags]));
    for &(other, modifier) in xnam {
        let mut x = Vec::with_capacity(8);
        x.extend_from_slice(&other.to_le_bytes());
        x.extend_from_slice(&modifier.to_le_bytes());
        body.extend(sub(b"XNAM", x));
    }
    record(true, b"FACT", 0, fid, body)
}

fn fact_rec_fnv(fid: u32, edid: &str, flags: u16, xnam: &[(u32, i32, u32)]) -> Vec<u8> {
    let mut body = sub(b"EDID", cstr(edid));
    body.extend(sub(b"DATA", flags.to_le_bytes().to_vec()));
    for &(other, modifier, reaction) in xnam {
        let mut x = Vec::with_capacity(12);
        x.extend_from_slice(&other.to_le_bytes());
        x.extend_from_slice(&modifier.to_le_bytes());
        x.extend_from_slice(&reaction.to_le_bytes());
        body.extend(sub(b"XNAM", x));
    }
    record(false, b"FACT", 0, fid, body)
}

fn npc_rec(tes4: bool, fid: u32, edid: &str, aggression: u8, assistance: u8, factions: &[u32]) -> Vec<u8> {
    let mut body = sub(b"EDID", cstr(edid));
    for &f in factions {
        let mut snam = Vec::with_capacity(8);
        snam.extend_from_slice(&f.to_le_bytes());
        snam.push(0);
        snam.extend_from_slice(&[0u8; 3]);
        body.extend(sub(b"SNAM", snam));
    }
    if tes4 {
        let mut aidt = [0u8; 12];
        aidt[0] = aggression;
        aidt[1] = 80;
        aidt[2] = 50;
        body.extend(sub(b"AIDT", aidt.to_vec()));
    } else {
        let mut fnv_aidt = [0u8; 20];
        fnv_aidt[0] = aggression;
        fnv_aidt[1] = 3;
        fnv_aidt[2] = 50;
        fnv_aidt[17] = assistance;
        body.extend(sub(b"AIDT", fnv_aidt.to_vec()));
    }
    record(tes4, b"NPC_", 0, fid, body)
}

fn achr_rec(tes4: bool, fid: u32, base: u32, pos: [f32; 3]) -> Vec<u8> {
    let mut body = sub(b"NAME", base.to_le_bytes().to_vec());
    let mut data = Vec::with_capacity(24);
    for c in pos {
        data.extend_from_slice(&c.to_le_bytes());
    }
    data.extend_from_slice(&[0u8; 12]);
    body.extend(sub(b"DATA", data));
    record(tes4, b"ACHR", 0x0000_0400, fid, body)
}

fn set_game_hour(g: &mut Game, hour: f32) {
    let id = g.world.forms.global_by_edid("GameHour").expect("GameHour exists").0;
    g.world.set_global(id, hour).expect("set GameHour");
}

fn put_in_cell(g: &mut Game, r: FormId, cell: FormId, pos: [f32; 3]) {
    let s = g.world.get(r).expect("actor ref state");
    s.cell = Some(cell);
    s.pos = pos;
}

fn set_detected(g: &mut Game, watcher: FormId, target: FormId) {
    g.detection.pairs.insert(
        (watcher, target),
        (Detection { value: 50.0, band: Band::Detected, ..Detection::default() }, g.time),
    );
}

#[test]
fn b104_oblivion_daytime_unlocked_owned_cell_and_precedence() {
    let f_hour = 0x0000_0801;
    let f_owner = 0x0000_0802;
    let f_door_base = 0x0000_0803;
    let f_cell_shop = 0x0000_0810;
    let f_cell_pub = 0x0000_0811;
    let f_cell_offlimits = 0x0000_0812;
    let f_cell_override = 0x0000_0813;
    let f_cell_outside = 0x0000_0814;
    let f_door_unlocked = 0x0000_0820;
    let f_door_locked = 0x0000_0821;
    let f_door_inside = 0x0000_0822;
    let f_door_other = 0x0000_0823;

    let mut cells = Vec::new();
    cells.extend(cell_rec(true, f_cell_shop, "SynShop", 0, 0x01, Some(f_owner)));
    cells.extend(cell_children(true, f_cell_shop, door_refr(true, f_door_inside, f_door_base, f_door_unlocked, None)));
    cells.extend(cell_rec(true, f_cell_pub, "SynInn", 0, 0x21, Some(f_owner)));
    cells.extend(cell_rec(true, f_cell_offlimits, "SynVault", FORM_OFF_LIMITS, 0x01, Some(f_owner)));
    cells.extend(cell_rec(true, f_cell_override, "SynOverride", 0, 0x01, Some(f_owner)));
    cells.extend(cell_rec(true, f_cell_outside, "SynOut", 0, 0x01, None));
    cells.extend(cell_children(
        true,
        f_cell_outside,
        [
            door_refr(true, f_door_unlocked, f_door_base, f_door_inside, None),
            door_refr(true, f_door_locked, f_door_base, f_door_inside, Some(25)),
            door_refr(true, f_door_other, f_door_base, f_door_inside, Some(25)),
        ]
        .concat(),
    ));

    let master = build_plugin(
        true,
        &[],
        vec![
            grup(true, *b"GLOB", 0, glob_rec(true, f_hour, "GameHour", 12.0)),
            grup(true, *b"FACT", 0, fact_rec_tes4(f_owner, "SynOwnerFact", 0x01, &[])),
            grup(true, *b"DOOR", 0, record(true, b"DOOR", 0, f_door_base, sub(b"EDID", cstr("SynDoor")))),
            grup(true, *b"CELL", 0, cells),
        ],
    );
    let patch = build_plugin(
        true,
        &["Oblivion.esm"],
        vec![grup(true, *b"CELL", 0, cell_rec(true, f_cell_override, "SynOverride", 0, 0x21, Some(f_owner)))],
    );

    let (data, forms, refs) = load_game(true, &[("Oblivion.esm", master), ("Patch.esp", patch)]);
    assert!(data.is_oblivion());
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());

    // Daytime unlocked owned cell: NOT trespassing.
    set_game_hour(&mut g, 12.0);
    g.arrived_through(FormId(f_door_unlocked), Some(FormId(f_cell_shop)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_shop), [0.0; 3]);
    assert_eq!(g.trespass_cell(), None);

    // Nighttime boundaries: IS trespassing.
    for h in [23.0, 7.5, 20.5] {
        set_game_hour(&mut g, h);
        assert_eq!(g.trespass_cell().map(|(c, _)| c), Some(FormId(f_cell_shop)));
    }
    // Public cell and winning override setting 0x20 remain non-trespassing at night.
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_pub), [0.0; 3]);
    assert_eq!(g.trespass_cell(), None);
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_override), [0.0; 3]);
    assert_eq!(g.trespass_cell(), None);

    // Precedence: FORM_OFF_LIMITS trespasses at noon; SetCellPublicFlag 1 overrides it;
    // SetCellPublicFlag 0 forces public cell to trespass at noon.
    set_game_hour(&mut g, 12.0);
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_offlimits), [0.0; 3]);
    assert_eq!(g.trespass_cell().map(|(c, _)| c), Some(FormId(f_cell_offlimits)));
    g.forms.public_cells.insert(FormId(f_cell_offlimits), true);
    assert_eq!(g.trespass_cell(), None, "SetCellPublicFlag 1 overrides FORM_OFF_LIMITS");
    g.forms.public_cells.remove(&FormId(f_cell_offlimits));

    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_pub), [0.0; 3]);
    assert_eq!(g.trespass_cell(), None);
    g.forms.public_cells.insert(FormId(f_cell_pub), false);
    assert_eq!(g.trespass_cell().map(|(c, _)| c), Some(FormId(f_cell_pub)));
}

#[test]
fn b104_oblivion_forced_entry_consumption_and_save_reload() {
    let f_hour = 0x0000_0801;
    let f_owner = 0x0000_0802;
    let f_door_base = 0x0000_0803;
    let f_cell_shop = 0x0000_0810;
    let f_cell_outside = 0x0000_0814;
    let f_door_unlocked = 0x0000_0820;
    let f_door_locked = 0x0000_0821;
    let f_door_inside = 0x0000_0822;
    let f_door_other = 0x0000_0823;

    let mut cells = Vec::new();
    cells.extend(cell_rec(true, f_cell_shop, "SynShop", 0, 0x01, Some(f_owner)));
    cells.extend(cell_children(true, f_cell_shop, door_refr(true, f_door_inside, f_door_base, f_door_unlocked, None)));
    cells.extend(cell_rec(true, f_cell_outside, "SynOut", 0, 0x01, None));
    cells.extend(cell_children(
        true,
        f_cell_outside,
        [
            door_refr(true, f_door_unlocked, f_door_base, f_door_inside, None),
            door_refr(true, f_door_locked, f_door_base, f_door_inside, Some(25)),
            door_refr(true, f_door_other, f_door_base, f_door_inside, Some(25)),
        ]
        .concat(),
    ));

    let master = build_plugin(
        true,
        &[],
        vec![
            grup(true, *b"GLOB", 0, glob_rec(true, f_hour, "GameHour", 12.0)),
            grup(true, *b"FACT", 0, fact_rec_tes4(f_owner, "SynOwnerFact", 0x01, &[])),
            grup(true, *b"DOOR", 0, record(true, b"DOOR", 0, f_door_base, sub(b"EDID", cstr("SynDoor")))),
            grup(true, *b"CELL", 0, cells),
        ],
    );
    let (data, forms, refs) = load_game(true, &[("Oblivion.esm", master)]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    set_game_hour(&mut g, 12.0);
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_outside), [0.0; 3]);

    // (1) Pick + actually unlock door -> save BEFORE arrival -> reload -> enter -> trespassing.
    g.world.unlock(FormId(f_door_locked)).expect("unlock picked door");
    assert!(!g.world.lock_of(FormId(f_door_locked)).is_some_and(|l| l.locked), "door must be unlocked before arrival");
    g.player_opened_lock(FormId(f_door_locked));
    let mut g = round_trip(&data, &forms, &refs, &g);
    assert!(g.crimes.picked_locks.contains(&FormId(f_door_locked)), "pending pick survives save/reload");
    assert!(!g.world.lock_of(FormId(f_door_locked)).is_some_and(|l| l.locked), "unlocked state survives save/reload");
    g.arrived_through(FormId(f_door_locked), Some(FormId(f_cell_shop)));
    assert!(!g.crimes.picked_locks.contains(&FormId(f_door_locked)), "arriving consumes pending pick");
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_shop), [0.0; 3]);
    assert_eq!(g.trespass_cell().map(|(c, _)| c), Some(FormId(f_cell_shop)));

    // (2) Save INSIDE broken-into cell -> reload -> STILL trespassing.
    let mut g = round_trip(&data, &forms, &refs, &g);
    assert_eq!(g.crimes.locked_entry_cell, Some(FormId(f_cell_shop)));
    assert_eq!(g.trespass_cell().map(|(c, _)| c), Some(FormId(f_cell_shop)));

    // (3) Exit -> tick -> re-enter same now-unlocked door during open hours -> NOT trespassing.
    g.arrived_through(FormId(f_door_inside), Some(FormId(f_cell_outside)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_outside), [0.0; 3]);
    g.crime_tick();
    assert_eq!(g.crimes.locked_entry_cell, None);
    g.arrived_through(FormId(f_door_locked), Some(FormId(f_cell_shop)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_shop), [0.0; 3]);
    assert_eq!(g.trespass_cell(), None, "unlocked re-entry must not stay forced forever");

    // (4) Relock + re-pick + unlock -> trespassing again.
    g.arrived_through(FormId(f_door_inside), Some(FormId(f_cell_outside)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_outside), [0.0; 3]);
    g.crime_tick();
    g.world.lock(FormId(f_door_locked), Some(25)).expect("relock door");
    g.world.unlock(FormId(f_door_locked)).expect("unlock after re-pick");
    assert!(!g.world.lock_of(FormId(f_door_locked)).is_some_and(|l| l.locked));
    g.player_opened_lock(FormId(f_door_locked));
    g.arrived_through(FormId(f_door_locked), Some(FormId(f_cell_shop)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_shop), [0.0; 3]);
    assert_eq!(g.trespass_cell().map(|(c, _)| c), Some(FormId(f_cell_shop)));

    // (5) Authorized key unlock (no player_opened_lock) -> NOT forced-entry.
    g.arrived_through(FormId(f_door_inside), Some(FormId(f_cell_outside)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_outside), [0.0; 3]);
    g.crime_tick();
    g.world.lock(FormId(f_door_locked), Some(25)).expect("relock");
    g.world.unlock(FormId(f_door_locked)).expect("authorized key unlock");
    assert!(!g.world.lock_of(FormId(f_door_locked)).is_some_and(|l| l.locked));
    g.arrived_through(FormId(f_door_locked), Some(FormId(f_cell_shop)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_shop), [0.0; 3]);
    assert_eq!(g.trespass_cell(), None, "key unlock must not mark forced entry");

    // (6) Picking an unrelated door does not flag entry through an unlocked door.
    g.arrived_through(FormId(f_door_inside), Some(FormId(f_cell_outside)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_outside), [0.0; 3]);
    g.crime_tick();
    g.world.unlock(FormId(f_door_other)).expect("unlock unrelated door");
    assert!(!g.world.lock_of(FormId(f_door_other)).is_some_and(|l| l.locked));
    g.player_opened_lock(FormId(f_door_other));
    g.arrived_through(FormId(f_door_unlocked), Some(FormId(f_cell_shop)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_shop), [0.0; 3]);
    assert_eq!(g.trespass_cell(), None, "unrelated picked door must not affect unlocked door");
    assert!(g.crimes.picked_locks.contains(&FormId(f_door_other)));
}

#[test]
fn b104_oblivion_abandoned_pick_superseded_by_key_unlock() {
    let f_hour = 0x0000_0801;
    let f_owner = 0x0000_0802;
    let f_door_base = 0x0000_0803;
    let f_key = 0x0000_0804;
    let f_cell_shop = 0x0000_0810;
    let f_cell_outside = 0x0000_0814;
    let f_door_a = 0x0000_0820;
    let f_door_b = 0x0000_0821;
    let f_door_inside = 0x0000_0822;

    let mut cells = Vec::new();
    cells.extend(cell_rec(true, f_cell_shop, "SynShopKey", 0, 0x01, Some(f_owner)));
    cells.extend(cell_children(
        true,
        f_cell_shop,
        door_refr(true, f_door_inside, f_door_base, f_door_a, None),
    ));
    cells.extend(cell_rec(true, f_cell_outside, "SynOutKey", 0, 0x01, None));
    cells.extend(cell_children(
        true,
        f_cell_outside,
        [
            door_refr_with_key(true, f_door_a, f_door_base, f_door_inside, Some(25), Some(f_key)),
            door_refr(true, f_door_b, f_door_base, f_door_inside, None),
        ]
        .concat(),
    ));

    let master = build_plugin(
        true,
        &[],
        vec![
            grup(true, *b"GLOB", 0, glob_rec(true, f_hour, "GameHour", 12.0)),
            grup(true, *b"FACT", 0, fact_rec_tes4(f_owner, "SynOwnerFact", 0x01, &[])),
            grup(true, *b"DOOR", 0, record(true, b"DOOR", 0, f_door_base, sub(b"EDID", cstr("SynDoor")))),
            grup(true, *b"KEYM", 0, record(true, b"KEYM", 0, f_key, sub(b"EDID", cstr("SynKey")))),
            grup(true, *b"NPC_", 0, npc_rec(true, FormId::PLAYER_BASE.0, "Player", 0, 0, &[])),
            grup(true, *b"CELL", 0, cells),
        ],
    );

    let (data, forms, refs) = load_game(true, &[("Oblivion.esm", master)]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    set_game_hour(&mut g, 12.0);
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_outside), [0.0; 3]);

    // Abandoned pick on door A, then enter/exit via door B, tick, and save/reload.
    g.world.unlock(FormId(f_door_a)).expect("unlock picked door A");
    g.player_opened_lock(FormId(f_door_a));
    g.arrived_through(FormId(f_door_b), Some(FormId(f_cell_shop)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_shop), [0.0; 3]);
    g.arrived_through(FormId(f_door_inside), Some(FormId(f_cell_outside)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_outside), [0.0; 3]);
    g.crime_tick();
    let mut g = round_trip(&data, &forms, &refs, &g);
    assert!(g.crimes.picked_locks.contains(&FormId(f_door_a)));

    // Relock A with its key, give the player the key, and activate A via default_activation_by_hand.
    g.world.lock(FormId(f_door_a), Some(25)).expect("relock door A");
    g.world.add_item(FormId::PLAYER_REF, FormId(f_key), 1).expect("give key");
    let hand = g
        .default_activation_by_hand(FormId(f_door_a))
        .expect("key unlock activation")
        .expect("hand activation");
    assert_eq!(hand.activation.unlocked_with, Some(FormId(f_key)));
    assert!(!g.crimes.picked_locks.contains(&FormId(f_door_a)), "key unlock must clear stale pick");
    assert_eq!(g.crimes.locked_entry_cell, None);
    assert_eq!(g.trespass_cell(), None, "authorized key entry must not trespass");

    // Exit via door B, tick, relock A, and perform a fresh pick -> must trespass again.
    g.arrived_through(FormId(f_door_inside), Some(FormId(f_cell_outside)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_outside), [0.0; 3]);
    g.crime_tick();
    g.world.lock(FormId(f_door_a), Some(25)).expect("relock door A again");
    g.world.unlock(FormId(f_door_a)).expect("unlock after fresh pick");
    g.player_opened_lock(FormId(f_door_a));
    g.arrived_through(FormId(f_door_a), Some(FormId(f_cell_shop)));
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell_shop), [0.0; 3]);
    assert_eq!(g.crimes.locked_entry_cell, Some(FormId(f_cell_shop)));
    assert_eq!(g.trespass_cell().map(|(c, _)| c), Some(FormId(f_cell_shop)));
}

#[test]
fn b104_oblivion_missing_gamehour_stays_strict() {
    let f_owner = 0x0000_0901;
    let f_cell = 0x0000_0910;
    let master = build_plugin(
        true,
        &[],
        vec![
            grup(true, *b"FACT", 0, fact_rec_tes4(f_owner, "OwnerNoHour", 0x01, &[])),
            grup(true, *b"CELL", 0, cell_rec(true, f_cell, "NoHourShop", 0, 0x01, Some(f_owner))),
        ],
    );
    let (data, forms, refs) = load_game(true, &[("Oblivion.esm", master)]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell), [0.0; 3]);
    assert_eq!(g.trespass_cell().map(|(c, _)| c), Some(FormId(f_cell)));
}

#[test]
fn b104_fnv_trespassing_stays_strict_at_noon() {
    let f_hour = 0x0000_0801;
    let f_owner = 0x0000_0802;
    let f_cell = 0x0000_0810;
    let master = build_plugin(
        false,
        &[],
        vec![
            grup(false, *b"GLOB", 0, glob_rec(false, f_hour, "GameHour", 12.0)),
            grup(false, *b"FACT", 0, fact_rec_fnv(f_owner, "FnvOwner", 0x01, &[])),
            grup(false, *b"CELL", 0, cell_rec(false, f_cell, "FnvShop", 0, 0x01, Some(f_owner))),
        ],
    );
    let (data, forms, refs) = load_game(false, &[("FalloutNV.esm", master)]);
    assert!(!data.is_oblivion());
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    put_in_cell(&mut g, FormId::PLAYER_REF, FormId(f_cell), [0.0; 3]);
    assert_eq!(
        g.trespass_cell().map(|(c, _)| c),
        Some(FormId(f_cell)),
        "FNV owned non-public cell must still trespass at noon"
    );
}

#[test]
fn b105_oblivion_xnam_modifiers_incidental_factions_and_frenzy() {
    let f_pos = 0x0000_0850;
    let f_zero = 0x0000_0851;
    let f_neg = 0x0000_0852;
    let f_guards = 0x0000_0853;
    let f_inc = 0x0000_0854;
    let f_side_a = 0x0000_0855;
    let f_side_b = 0x0000_0856;
    let b_leader = 0x0000_0860;
    let b_pos_a = 0x0000_0861;
    let b_pos_b = 0x0000_0862;
    let b_zero_a = 0x0000_0863;
    let b_zero_b = 0x0000_0864;
    let b_neg_a = 0x0000_0865;
    let b_neg_b = 0x0000_0866;
    let b_guard = 0x0000_0867;
    let b_inc_a = 0x0000_0868;
    let b_inc_b = 0x0000_0869;
    let f_cell = 0x0000_0870;
    let r_leader = 0x0000_0880;
    let r_pos_a = 0x0000_0881;
    let r_pos_b = 0x0000_0882;
    let r_zero_a = 0x0000_0883;
    let r_zero_b = 0x0000_0884;
    let r_neg_a = 0x0000_0885;
    let r_neg_b = 0x0000_0886;
    let r_guard = 0x0000_0887;
    let r_inc_a = 0x0000_0888;
    let r_inc_b = 0x0000_0889;

    let master = build_plugin(
        true,
        &[],
        vec![
            grup(
                true,
                *b"FACT",
                0,
                [
                    fact_rec_tes4(f_pos, "SynPos", 0x02, &[(f_pos, 100)]),
                    fact_rec_tes4(f_zero, "SynZero", 0x02, &[(f_zero, 0)]),
                    fact_rec_tes4(f_neg, "SynNeg", 0x02, &[(f_neg, -100)]),
                    fact_rec_tes4(f_guards, "SynGuards", 0x01, &[(f_guards, 50)]),
                    fact_rec_tes4(f_inc, "SynIncidental", 0x00, &[]),
                    fact_rec_tes4(f_side_a, "SynSideA", 0x02, &[(f_side_a, 100)]),
                    fact_rec_tes4(f_side_b, "SynSideB", 0x02, &[(f_side_b, 100)]),
                ]
                .concat(),
            ),
            grup(
                true,
                *b"NPC_",
                0,
                [
                    npc_rec(true, b_leader, "SynLeader", 0, 0, &[f_pos]),
                    npc_rec(true, b_pos_a, "SynPosA", 100, 0, &[f_pos]),
                    npc_rec(true, b_pos_b, "SynPosB", 100, 0, &[f_pos]),
                    npc_rec(true, b_zero_a, "SynZeroA", 100, 0, &[f_zero]),
                    npc_rec(true, b_zero_b, "SynZeroB", 100, 0, &[f_zero]),
                    npc_rec(true, b_neg_a, "SynNegA", 100, 0, &[f_neg]),
                    npc_rec(true, b_neg_b, "SynNegB", 100, 0, &[f_neg]),
                    npc_rec(true, b_guard, "SynGuard", 5, 0, &[f_guards]),
                    npc_rec(true, b_inc_a, "SynIncA", 100, 0, &[f_inc, f_side_a]),
                    npc_rec(true, b_inc_b, "SynIncB", 100, 0, &[f_inc, f_side_b]),
                ]
                .concat(),
            ),
            grup(
                true,
                *b"CELL",
                0,
                [
                    cell_rec(true, f_cell, "SynBattle", 0, 0x01, None),
                    cell_children(
                        true,
                        f_cell,
                        [
                            achr_rec(true, r_leader, b_leader, [0.0; 3]),
                            achr_rec(true, r_pos_a, b_pos_a, [100.0, 0.0, 0.0]),
                            achr_rec(true, r_pos_b, b_pos_b, [200.0, 0.0, 0.0]),
                            achr_rec(true, r_zero_a, b_zero_a, [300.0, 0.0, 0.0]),
                            achr_rec(true, r_zero_b, b_zero_b, [400.0, 0.0, 0.0]),
                            achr_rec(true, r_neg_a, b_neg_a, [500.0, 0.0, 0.0]),
                            achr_rec(true, r_neg_b, b_neg_b, [600.0, 0.0, 0.0]),
                            achr_rec(true, r_guard, b_guard, [700.0, 0.0, 0.0]),
                            achr_rec(true, r_inc_a, b_inc_a, [800.0, 0.0, 0.0]),
                            achr_rec(true, r_inc_b, b_inc_b, [900.0, 0.0, 0.0]),
                        ]
                        .concat(),
                    ),
                ]
                .concat(),
            ),
        ],
    );

    let (data, forms, refs) = load_game(true, &[("Oblivion.esm", master)]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.loaded_cells.insert(FormId(f_cell));
    for r in [r_leader, r_pos_a, r_pos_b, r_zero_a, r_zero_b, r_neg_a, r_neg_b, r_guard, r_inc_a, r_inc_b] {
        put_in_cell(&mut g, FormId(r), FormId(f_cell), [0.0; 3]);
    }

    // +100 and 0 stay peaceful kin; -100 rivalry is NOT suppressed as kin.
    assert!(!g.is_frenzied(FormId(r_guard)));
    assert!(!g.is_frenzied(FormId(r_pos_a)));
    assert_eq!(g.reaction_to(FormId(r_pos_a), FormId(r_pos_b)), ALLY);
    assert!(!g.would_attack(FormId(r_pos_a), FormId(r_pos_b)));
    assert!(!g.would_attack(FormId(r_pos_a), FormId(r_leader)));
    assert!(!g.attacked_by(FormId(r_pos_a), FormId(r_pos_b)));
    assert_eq!(g.reaction_to(FormId(r_zero_a), FormId(r_zero_b)), ALLY);
    assert!(!g.would_attack(FormId(r_zero_a), FormId(r_zero_b)));
    assert!(!g.kin(FormId(r_neg_a), FormId(r_neg_b)), "-100 same-faction XNAM must not be kin");
    assert_eq!(g.reaction_to(FormId(r_neg_a), FormId(r_neg_b)), NEUTRAL);
    assert!(g.would_attack(FormId(r_neg_a), FormId(r_neg_b)));

    // Shared incidental faction does not make opposing modifier-bearing factions kin.
    assert!(!g.kin(FormId(r_inc_a), FormId(r_inc_b)));
    assert!(g.would_attack(FormId(r_inc_a), FormId(r_inc_b)));

    // Runtime modifier override flipping -100 -> +100 restores peace; +100 -> -100 breaks kin.
    g.forms.faction_modifiers.entry(FormId(f_neg)).or_default().insert(FormId(f_neg), 100);
    assert!(g.kin(FormId(r_neg_a), FormId(r_neg_b)));
    assert!(!g.would_attack(FormId(r_neg_a), FormId(r_neg_b)));
    g.forms.faction_modifiers.entry(FormId(f_neg)).or_default().remove(&FormId(f_neg));
    assert!(g.would_attack(FormId(r_neg_a), FormId(r_neg_b)));

    // Explicit SetAlly keeps -100 peaceful; explicit SetEnemy turns +100 hostile.
    g.forms.faction_reactions.entry(FormId(f_neg)).or_default().insert(FormId(f_neg), ALLY);
    assert!(!g.would_attack(FormId(r_neg_a), FormId(r_neg_b)));
    g.forms.faction_reactions.entry(FormId(f_pos)).or_default().insert(FormId(f_guards), 1);
    assert!(g.would_attack(FormId(r_pos_a), FormId(r_guard)));

    // Active Frenzy bypasses kin protection; clearing Frenzy restores peace.
    g.set_oblivion_frenzied(FormId(r_pos_a), true);
    assert!(g.is_frenzied(FormId(r_pos_a)));
    assert!(g.would_attack(FormId(r_pos_a), FormId(r_pos_b)));
    g.set_oblivion_frenzied(FormId(r_pos_a), false);
    assert!(!g.is_frenzied(FormId(r_pos_a)));
    assert!(!g.would_attack(FormId(r_pos_a), FormId(r_pos_b)));
}

fn run_provocation_self_help_and_assist(tes4: bool) {
    let f_alpha = 0x0000_0890;
    let f_beta = 0x0000_0891;
    let b_victim = 0x0000_08A0;
    let b_helper = 0x0000_08A1;
    let b_attacker = 0x0000_08A2;
    let b_victim2 = 0x0000_08A3;
    let f_cell = 0x0000_08B0;
    let r_victim = 0x0000_08C0;
    let r_helper = 0x0000_08C1;
    let r_attacker = 0x0000_08C2;
    let r_victim2 = 0x0000_08C3;

    let facts = if tes4 {
        [
            fact_rec_tes4(f_alpha, "SynAlpha", 0x01, &[(f_alpha, 100)]),
            fact_rec_tes4(f_beta, "SynBeta", 0x02, &[(f_beta, 100)]),
        ]
        .concat()
    } else {
        [
            fact_rec_fnv(f_alpha, "SynAlpha", 0x01, &[(f_alpha, 0, 2)]),
            fact_rec_fnv(f_beta, "SynBeta", 0x02, &[(f_beta, 0, 2)]),
        ]
        .concat()
    };
    let (calm, agg) = if tes4 { (5, 100) } else { (1, 2) };
    let master = build_plugin(
        tes4,
        &[],
        vec![
            grup(tes4, *b"FACT", 0, facts),
            grup(
                tes4,
                *b"NPC_",
                0,
                [
                    npc_rec(tes4, b_victim, "SynVictim", calm, 0, &[f_alpha]),
                    npc_rec(tes4, b_victim2, "SynVictim2", calm, 0, &[f_alpha]),
                    npc_rec(tes4, b_helper, "SynHelper", calm, 2, &[f_alpha]),
                    npc_rec(tes4, b_attacker, "SynAttacker", agg, 0, &[f_beta]),
                ]
                .concat(),
            ),
            grup(
                tes4,
                *b"CELL",
                0,
                [
                    cell_rec(tes4, f_cell, "SynArena", 0, 0x01, None),
                    cell_children(
                        tes4,
                        f_cell,
                        [
                            achr_rec(tes4, r_victim, b_victim, [0.0, 0.0, 0.0]),
                            achr_rec(tes4, r_victim2, b_victim2, [20.0, 0.0, 0.0]),
                            achr_rec(tes4, r_helper, b_helper, [80.0, 0.0, 0.0]),
                            achr_rec(tes4, r_attacker, b_attacker, [150.0, 0.0, 0.0]),
                        ]
                        .concat(),
                    ),
                ]
                .concat(),
            ),
        ],
    );

    let name = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
    let (data, forms, refs) = load_game(tes4, &[(name, master)]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.loaded_cells.insert(FormId(f_cell));
    for (r, pos) in [
        (r_victim, [0.0, 0.0, 0.0]),
        (r_victim2, [20.0, 0.0, 0.0]),
        (r_helper, [80.0, 0.0, 0.0]),
        (r_attacker, [150.0, 0.0, 0.0]),
    ] {
        put_in_cell(&mut g, FormId(r), FormId(f_cell), pos);
    }

    let t = g.awareness.timers.unwrap_or_default();
    let att_aw = g.awareness.actors.entry(FormId(r_attacker)).or_default();
    att_aw.state = State::Combat;
    att_aw.observe(FormId(r_victim2), &Detection { value: 50.0, band: Band::Detected, ..Detection::default() }, [20.0, 0.0, 0.0], g.time, &t);
    set_detected(&mut g, FormId(r_victim2), FormId(r_attacker));

    // victim is in combat hurt by attacker; helper detects victim (real 3-distinct-actor assist).
    let vic_aw = g.awareness.actors.entry(FormId(r_victim)).or_default();
    vic_aw.state = State::Combat;
    vic_aw.alarm(FormId(r_attacker), [150.0, 0.0, 0.0], 50.0, Cause::Hurt, g.time, &t);
    set_detected(&mut g, FormId(r_helper), FormId(r_victim));
    // Degenerate self-detection pair covers call_allies' helper == victim guard.
    set_detected(&mut g, FormId(r_victim), FormId(r_victim));
    // Ensure helper Assistance=2 (Helps Friends and Allies) in both TES4 and FNV.
    g.extra
        .entry(FormId(r_helper))
        .or_default()
        .av_permanent
        .insert(fnv_game::actor_values::ASSISTANCE, 2.0);

    g.call_allies();
    let notes = g.provocations.take_notes();
    assert!(
        g.provocations.grudges.get(&(FormId(r_victim2), FormId(r_attacker))).is_some_and(|gr| gr.why == Why::Assault),
        "self-defense Assault grudge preserved (tes4={tes4})"
    );
    assert!(
        !notes.iter().any(|n| matches!(n, Note::Assists { helper, victim, attacker } if helper == victim || helper == attacker)),
        "must never emit self-help Assist note (tes4={tes4}): {notes:?}"
    );
    assert!(
        notes.iter().any(|n| matches!(n, Note::Assists { helper, victim, attacker } if *helper == FormId(r_helper) && *victim == FormId(r_victim) && *attacker == FormId(r_attacker))),
        "genuine 3-actor Assist note must fire (tes4={tes4}): {notes:?}"
    );
}

#[test]
fn b105_provocation_self_help_and_real_assist_tes4_and_fnv() {
    run_provocation_self_help_and_assist(true);
    run_provocation_self_help_and_assist(false);
}

#[test]
fn b105_fnv_frenzied_aggression_3_unchanged() {
    let f_team = 0x0000_0850;
    let b_frenzied = 0x0000_0860;
    let b_mate = 0x0000_0861;
    let f_cell = 0x0000_0870;
    let r_frenzied = 0x0000_0880;
    let r_mate = 0x0000_0881;

    let master = build_plugin(
        false,
        &[],
        vec![
            grup(false, *b"FACT", 0, fact_rec_fnv(f_team, "FnvTeam", 0x01, &[(f_team, 0, 2)])),
            grup(
                false,
                *b"NPC_",
                0,
                [
                    npc_rec(false, b_frenzied, "FnvFrenzied", 3, 0, &[f_team]),
                    npc_rec(false, b_mate, "FnvMate", 1, 0, &[f_team]),
                ]
                .concat(),
            ),
            grup(
                false,
                *b"CELL",
                0,
                [
                    cell_rec(false, f_cell, "FnvCell", 0, 0x01, None),
                    cell_children(
                        false,
                        f_cell,
                        [
                            achr_rec(false, r_frenzied, b_frenzied, [0.0; 3]),
                            achr_rec(false, r_mate, b_mate, [100.0, 0.0, 0.0]),
                        ]
                        .concat(),
                    ),
                ]
                .concat(),
            ),
        ],
    );

    let (data, forms, refs) = load_game(false, &[("FalloutNV.esm", master)]);
    assert!(!data.is_oblivion());
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    for r in [r_frenzied, r_mate] {
        put_in_cell(&mut g, FormId(r), FormId(f_cell), [0.0; 3]);
    }
    assert!(g.is_frenzied(FormId(r_frenzied)));
    assert!(!g.is_frenzied(FormId(r_mate)));
    assert_eq!(g.reaction_to(FormId(r_frenzied), FormId(r_mate)), NEUTRAL);
    assert!(g.would_attack(FormId(r_frenzied), FormId(r_mate)));
}

#[test]
fn t151a_local_key_override_reload_and_fallout_isolation() {
    use fnv_game::game::ActMode::Hand;
    for (tes4, patch, seed, label) in [
        (true, false, 4200u32, "Gallery"),
        (true, true, 8700, "Galerie"),
        (false, false, 9200, "Cortile"),
        (false, true, 9500, "Atrium"),
    ] {
        let cell = seed + 1;
        let hinge = seed + 2;
        let key_a = seed + 3;
        let key_b = seed + 4;
        let actor = seed + 5;
        let entry = |id: u32, base: u32, key: u32| {
            let mut body = sub(b"NAME", base.to_le_bytes().to_vec());
            let mut lock = vec![45, 0, 0, 0];
            lock.extend(key.to_le_bytes());
            lock.extend([0; 4]);
            body.extend(sub(b"XLOC", lock));
            let mut pose = vec![0; 20];
            pose.extend((if patch { 1.5f32 } else { 0. }).to_le_bytes());
            body.extend(sub(b"DATA", pose));
            record(tes4, b"REFR", 0x400, id, body)
        };
        let room = |refs| {
            let mut cells = cell_rec(tes4, cell, label, 0, 1, None);
            cells.extend(cell_children(tes4, cell, refs));
            grup(tes4, *b"CELL", 0, cells)
        };
        let simple = |tag, id| {
            let mut body = sub(b"EDID", cstr(&format!("{label}{id}")));
            body.extend(sub(b"FULL", cstr(label)));
            record(tes4, tag, 0, id, body)
        };
        let player = npc_rec(tes4, FormId::PLAYER_BASE.0, "Player", 0, 0, &[]);
        let mut actors = npc_rec(tes4, actor, if patch { "Gardien" } else { "Porter" }, 0, 0, &[]);
        if !patch {
            actors.extend_from_slice(&player);
        }
        let master = build_plugin(tes4, &[], vec![
            grup(tes4, *b"DOOR", 0, simple(b"DOOR", hinge)),
            grup(tes4, *b"CONT", 0, simple(b"CONT", seed + 6)),
            grup(tes4, *b"KEYM", 0, [simple(b"KEYM", key_a), simple(b"KEYM", key_b)].concat()),
            grup(tes4, *b"NPC_", 0, actors),
            room([
                entry(seed + 10, hinge, key_a),
                achr_rec(tes4, seed + 11, actor, if patch { [18., -12., 0.] } else { [12., 18., 0.] }),
                achr_rec(tes4, seed + 12, actor, [-12., 18., 0.]),
                entry(seed + 13, seed + 6, key_a),
                door_refr_with_key(tes4, seed + 14, hinge, seed + 10, Some(45), Some(key_a)),
            ].concat()),
        ]);
        let mut files = vec![];
        if patch {
            files.push(("Prefix.esm", build_plugin(tes4, &[], vec![grup(tes4, *b"NPC_", 0, player)])));
        }
        files.push(("Latch.esm", master));
        if patch {
            files.push(("Change.esp", build_plugin(tes4, &["Latch.esm"], vec![
                room(entry(seed + 10, hinge, key_b)),
            ])));
        }
        let (data, forms, refs) = load_game(tes4, &files);
        assert_eq!(data.is_oblivion(), tes4);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        let id = |n| FormId((u32::from(patch) << 24) | (seed + n));
        let (door, carrier, outsider) = (id(10), id(11), id(12));
        let key = if patch { id(4) } else { id(3) };
        assert_eq!(g.world.lock_of(door).unwrap().key, Some(key));
        g.world.add_item(carrier, id(3), 1).unwrap();
        if patch {
            assert_eq!(g.activate(carrier, door, Hand).unwrap()["result"], "locked");
            g.world.add_item(carrier, key, 1).unwrap();
        }
        g.activate(carrier, door, Hand).unwrap();
        assert!(g.world.peek(door).unwrap().open);
        assert_eq!(g.world.lock_of(door).unwrap().locked, tes4);
        g.world.get(door).unwrap().open = false;
        let mut g = round_trip(&data, &forms, &refs, &g);
        assert_eq!(g.world.lock_of(door).unwrap().locked, tes4);
        if tes4 {
            assert_eq!(g.activate(outsider, door, Hand).unwrap()["result"], "locked");
            assert!(!g.world.peek(door).unwrap().open);
            g.world.set_enabled(door, false).unwrap();
            g.activate(carrier, door, Hand).unwrap();
            assert!(g.world.lock_of(door).unwrap().locked);
            assert!(!g.world.peek(door).unwrap().open);
            g.world.set_enabled(door, true).unwrap();
            g.world.add_item(outsider, key, 1).unwrap();
            g.activate(outsider, door, Hand).unwrap();
            assert!(g.world.peek(door).unwrap().open);
            assert!(g.world.lock_of(door).unwrap().locked);
            g.world.get(door).unwrap().open = false;
            g.world.add_item(FormId::PLAYER_REF, key, 1).unwrap();
            g.activate(FormId::PLAYER_REF, door, Hand).unwrap();
            assert!(!g.world.lock_of(door).unwrap().locked);
            g = round_trip(&data, &forms, &refs, &g);
            assert!(!g.world.lock_of(door).unwrap().locked);
        }
        let absent = id(15);
        assert!(g.world.placed.get(absent).is_none());
        assert!(g.activate(carrier, absent, Hand).is_err());
        assert!(g.world.peek(absent).is_none());
        for target in [id(13), id(14)] {
            assert!(g.world.lock_of(target).unwrap().locked);
            g.activate(carrier, target, Hand).unwrap();
            assert!(!g.world.lock_of(target).unwrap().locked);
        }
    }
}
