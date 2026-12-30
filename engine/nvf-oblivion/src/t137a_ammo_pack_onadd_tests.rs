//! T137A generic core-engine regression & control suite:
//! - B294: TES4 carried `AMMO` mass parity across `InventoryWeight`, `TES4_AV_ENCUMBRANCE`,
//!   `World::encumbrance`, `MenuModel::listing`, movement encumbrance, cold save/reload,
//!   overrides, zero-weight ammo, and Fallout/TTW non-Hardcore isolation.
//! - B295: TES4 `PACK` `PSDT duration == 0` selection (`[H, H + 1)`) on installed
//!   `TG04AlessiaFindJewelryBox` / `TG04AlessiaCaroGetRing`, `RadiantPackageEntry`,
//!   synthetic remapped/overridden/Any controls, and Fallout/TTW isolation.
//! - B296: TES4 per-copy scripted item `OnAdd` state across `FLOR` harvests, `AddItem`,
//!   world pickup, `Drop` / menu-drop preservation, container round-trip, `RemoveItem`,
//!   `RemoveMe`, cold save/reload, winning overrides, and Fallout/TTW isolation.

use std::collections::{BTreeMap, BTreeSet};

use fnv_esm::Plugin;
use fnv_game::actor_values::INVENTORY_WEIGHT;
use fnv_game::game::{ActMode, Game, InstKey};
use fnv_game::oblivion_living_world::{compute_oblivion_movement_speed, OblivionMovementInputs};
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionCharacterState};
use fnv_game::oblivion_systems::{
    select_actor_oblivion_package, select_radiant_package, OblivionPackageType,
    RadiantPackageEntry,
};
use fnv_game::package::{Clock, PackageCheck};
use fnv_script::compile::{compile, Env, FormInfo};
use fnv_script::unit::RefSlot;
use fnv_script::vm::Value;
use fnv_script::{FunctionTable, VarDecl, VarType};
use fnv_sim::{FormId, World};
use nvf_play::menu::model::{listing as menu_listing, Command, MenuModel};
use nvf_play::script::ScriptState;

// ---------------------------------------------------------------------------
// Minimal synthetic ESM builders (TES4 and Fallout) + cold save/reload helper
// ---------------------------------------------------------------------------

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec(sig: &[u8; 4], fid: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(if tes4 { 20 } else { 24 } + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags
    out.extend_from_slice(&fid.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // vc_info
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_top(sig: &[u8; 4], body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(sig);
    out.extend_from_slice(&0u32.to_le_bytes()); // top group
    out.extend_from_slice(&0u32.to_le_bytes()); // stamp
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_cell(label: u32, kind: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&label.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let ver: f32 = if tes4 { 1.0 } else { 1.34 };
    let mut hedr = Vec::with_capacity(12);
    hedr.extend_from_slice(&ver.to_le_bytes());
    hedr.extend_from_slice(&0u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut body = sub(b"HEDR", &hedr);
    for m in masters {
        let mut z = m.as_bytes().to_vec();
        z.push(0);
        body.extend(sub(b"MAST", &z));
        body.extend(sub(b"DATA", &[0u8; 8]));
    }
    rec(b"TES4", 0, &body, tes4)
}

fn glob_rec(fid: u32, edid: &str, val: f32, tes4: bool) -> Vec<u8> {
    let mut z = edid.as_bytes().to_vec();
    z.push(0);
    let mut body = sub(b"EDID", &z);
    body.extend(sub(b"FNAM", b"f"));
    body.extend(sub(b"FLTV", &val.to_le_bytes()));
    rec(b"GLOB", fid, &body, tes4)
}

fn time_globals(base: u32, hour: f32, tes4: bool) -> Vec<u8> {
    let mut g = Vec::new();
    g.extend(glob_rec(base, "GameHour", hour, tes4));
    g.extend(glob_rec(base + 1, "GameDay", 15.0, tes4));
    g.extend(glob_rec(base + 2, "GameMonth", 7.0, tes4));
    g.extend(glob_rec(base + 3, "GameYear", 433.0, tes4));
    g.extend(glob_rec(base + 4, "GameDaysPassed", 1.0, tes4));
    g.extend(glob_rec(base + 5, "TimeScale", 30.0, tes4));
    grup_top(b"GLOB", &g, tes4)
}

fn tes4_ammo_rec(fid: u32, edid: &str, full: &str, weight: f32) -> Vec<u8> {
    let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
    body.extend(sub(b"FULL", format!("{full}\0").as_bytes()));
    let mut data = Vec::with_capacity(18);
    data.extend_from_slice(&1.0f32.to_le_bytes()); // speed
    data.extend_from_slice(&[0u8; 4]); // flags + unused
    data.extend_from_slice(&2i32.to_le_bytes()); // value
    data.extend_from_slice(&weight.to_le_bytes()); // weight
    data.extend_from_slice(&8u16.to_le_bytes()); // damage
    body.extend(sub(b"DATA", &data));
    rec(b"AMMO", fid, &body, true)
}

fn fnv_ammo_rec(fid: u32, edid: &str, full: &str, weight: f32) -> Vec<u8> {
    let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
    body.extend(sub(b"FULL", format!("{full}\0").as_bytes()));
    let mut data = Vec::with_capacity(13);
    data.extend_from_slice(&1.0f32.to_le_bytes());
    data.extend_from_slice(&[0u8; 4]);
    data.extend_from_slice(&2i32.to_le_bytes());
    data.push(1); // clip_rounds
    body.extend(sub(b"DATA", &data));
    let mut dat2 = Vec::with_capacity(12);
    dat2.extend_from_slice(&1u32.to_le_bytes());
    dat2.extend_from_slice(&0u32.to_le_bytes());
    dat2.extend_from_slice(&weight.to_le_bytes());
    body.extend(sub(b"DAT2", &dat2));
    rec(b"AMMO", fid, &body, false)
}

fn misc_rec(fid: u32, edid: &str, full: &str, weight: f32, scri: Option<u32>, tes4: bool) -> Vec<u8> {
    let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
    body.extend(sub(b"FULL", format!("{full}\0").as_bytes()));
    let mut data = Vec::with_capacity(8);
    data.extend_from_slice(&5i32.to_le_bytes());
    data.extend_from_slice(&weight.to_le_bytes());
    body.extend(sub(b"DATA", &data));
    if let Some(sc) = scri {
        body.extend(sub(b"SCRI", &sc.to_le_bytes()));
    }
    rec(b"MISC", fid, &body, tes4)
}

fn ingr_rec(fid: u32, edid: &str, full: &str, weight: f32, scri: Option<u32>) -> Vec<u8> {
    let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
    body.extend(sub(b"FULL", format!("{full}\0").as_bytes()));
    body.extend(sub(b"DATA", &weight.to_le_bytes()));
    if let Some(sc) = scri {
        body.extend(sub(b"SCRI", &sc.to_le_bytes()));
    }
    rec(b"INGR", fid, &body, true)
}

fn flor_rec(fid: u32, edid: &str, full: &str, pfig: u32) -> Vec<u8> {
    let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
    body.extend(sub(b"FULL", format!("{full}\0").as_bytes()));
    body.extend(sub(b"PFIG", &pfig.to_le_bytes()));
    body.extend(sub(b"PFPC", &[100u8, 100, 100, 100]));
    rec(b"FLOR", fid, &body, true)
}

fn pack_rec(
    fid: u32,
    edid: &str,
    flags: u32,
    ty: u8,
    hour: i8,
    duration: u32,
    tes4: bool,
) -> Vec<u8> {
    let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
    let mut pkdt = Vec::new();
    pkdt.extend_from_slice(&flags.to_le_bytes());
    pkdt.push(ty);
    if tes4 {
        pkdt.extend_from_slice(&[0u8; 3]);
    } else {
        pkdt.extend_from_slice(&[0u8; 7]);
    }
    body.extend(sub(b"PKDT", &pkdt));
    let mut psdt = Vec::with_capacity(8);
    psdt.push((-1i8) as u8); // month Any
    psdt.push((-1i8) as u8); // dow Any
    psdt.push(0u8); // date Any
    psdt.push(hour as u8);
    psdt.extend_from_slice(&duration.to_le_bytes());
    body.extend(sub(b"PSDT", &psdt));
    rec(b"PACK", fid, &body, tes4)
}

struct MapEnv {
    forms: BTreeMap<String, FormInfo>,
    edids: BTreeMap<u32, String>,
    vars: BTreeMap<u32, Vec<VarDecl>>,
    refs: Vec<u32>,
}

impl MapEnv {
    fn new() -> Self {
        Self {
            forms: BTreeMap::new(),
            edids: BTreeMap::new(),
            vars: BTreeMap::new(),
            refs: Vec::new(),
        }
    }

    fn add_form(&mut self, edid: &str, fid: u32, sig: [u8; 4]) {
        self.forms.insert(
            edid.to_ascii_lowercase(),
            FormInfo { form: fid, sig },
        );
        self.edids.insert(fid, edid.to_string());
    }

    fn add_vars(&mut self, form: u32, decls: Vec<VarDecl>) {
        self.vars.insert(form, decls);
    }

    fn add_ref(&mut self, fid: u32) -> u32 {
        self.refs.push(fid);
        self.refs.len() as u32
    }
}

impl Env for MapEnv {
    fn form(&self, name: &str) -> Option<FormInfo> {
        self.forms.get(&name.to_ascii_lowercase()).copied()
    }
    fn info(&self, id: u32) -> Option<FormInfo> {
        let edid = self.edids.get(&id)?;
        self.forms.get(&edid.to_ascii_lowercase()).copied()
    }
    fn editor_id(&self, id: u32) -> Option<String> {
        self.edids.get(&id).cloned()
    }
    fn local_form(&self, idx: u32) -> Option<u32> {
        self.refs.get(idx.checked_sub(1)? as usize).copied()
    }
    fn script_vars(&self, form: u32) -> Option<Vec<VarDecl>> {
        self.vars.get(&form).cloned()
    }
}

fn compile_scpt(
    fid: u32,
    edid: &str,
    src: &str,
    vars: &[(&str, u8)],
    env: &MapEnv,
    tes4: bool,
) -> Vec<u8> {
    let table = FunctionTable::load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/script/functions.json"),
    )
    .unwrap();
    let compiled = compile(src, &table, env, None);
    assert!(
        compiled.errors().next().is_none(),
        "compile failed for {edid}: {:?}",
        compiled.diags
    );
    let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    schr[12..16].copy_from_slice(&(vars.len() as u32).to_le_bytes());
    if !tes4 {
        schr[18] = 1; // FNV SCHR flags bit 0: Enabled
    }
    body.extend(sub(b"SCHR", &schr));
    body.extend(sub(b"SCDA", &compiled.bytes));
    for (idx, (name, kind)) in vars.iter().enumerate() {
        let mut slsd = [0u8; 24];
        slsd[0..4].copy_from_slice(&((idx as u32) + 1).to_le_bytes());
        slsd[16] = *kind; // 1 = short/long, 0 = float
        body.extend(sub(b"SLSD", &slsd));
        body.extend(sub(b"SCVR", format!("{name}\0").as_bytes()));
    }
    for slot in &compiled.refs {
        match *slot {
            RefSlot::Form(r) | RefSlot::Unmapped(r) => body.extend(sub(b"SCRO", &r.to_le_bytes())),
            RefSlot::Local(v) => body.extend(sub(b"SCRV", &v.to_le_bytes())),
        }
    }
    rec(b"SCPT", fid, &body, tes4)
}

fn reload(g: &mut Game<'static>) {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
    let world = World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    *g = Game::restore(g.data, world, Default::default(), &snap).unwrap();
}

// ===========================================================================
// B294: Carried AMMO Mass Parity (Installed 2006 + Synthetic/Override/FNV)
// ===========================================================================

#[test]
fn t137a_b294_installed_oblivion_ammo_weight_parity() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut script = ScriptState::over_plugins(&plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    let player = FormId::PLAYER_REF;
    assert!(g.is_oblivion());
    assert!(g.world.forms.is_tes4);
    assert!(g.world.ammo_counts_weight_default());

    let obl = g
        .player
        .oblivion
        .get_or_insert_with(OblivionCharacterState::default);
    obl.attributes[OblivionAttribute::Strength.index()] = 40;
    let capacity = f64::from(obl.carry_capacity());
    assert!((capacity - 200.0).abs() < 1e-4, "Strength 40 => 200 lb cap");

    // 0x00017829 Arrow1Iron (weight = 0.1 lb each -> 32 arrows = 3.2 lb).
    let arrow = FormId(0x0001_7829);
    let arrow_w = f64::from(g.world.forms.item(arrow).unwrap().weight.unwrap());
    assert!((arrow_w - 0.1).abs() < 1e-4, "expected 0.1 lb arrow weight, got {arrow_w}");

    // Add non-ammo cargo totaling ~199 lb (< 200 lb cap), so adding 32 arrows (+3.2 lb)
    // pushes total weight cleanly over 200 lb (reproducing live Wave A-CL27).
    let sword = g.data.edids["weapironlongsword"];
    let sword_w = f64::from(g.world.forms.item(sword).unwrap().weight.unwrap());
    assert!(sword_w > 0.0);
    let n_swords = ((capacity - 1.5) / sword_w).floor() as i32;
    g.world.add_item(player, sword, n_swords).unwrap();
    let hammer = g.data.edids["repairhammer"];
    let hammer_w = f64::from(g.world.forms.item(hammer).unwrap().weight.unwrap());
    assert!(hammer_w > 0.0);
    let rem_room = capacity - 1.0 - g.world.inspect_carried_weight(player).unwrap();
    let n_hammers = (rem_room / hammer_w).floor() as i32;
    if n_hammers > 0 {
        g.world.add_item(player, hammer, n_hammers).unwrap();
    }
    let base_w = g.world.inspect_carried_weight(player).unwrap();
    assert!(
        base_w < capacity && base_w + 32.0 * arrow_w > capacity,
        "setup must cross cap with 32 arrows: base={base_w}, arrows={}",
        32.0 * arrow_w
    );

    g.world.add_item(player, arrow, 32).unwrap();
    let expected = base_w + 32.0 * arrow_w;

    // 1. All core weight/encumbrance/UI/movement consumers must agree identically.
    let assert_all_consumers_agree = |g: &mut Game<'static>, want: f64, want_over: bool| {
        let carried = g.world.carried_weight(player).unwrap();
        let inspected = g.world.inspect_carried_weight(player).unwrap();
        let enc = g.world.encumbrance(player).unwrap();
        let av_inv = g.base_actor_value(player, INVENTORY_WEIGHT).unwrap();
        let script_inv = fnv_game::runner::call_value(g, "player.GetAV InventoryWeight").unwrap();
        let script_cap = fnv_game::runner::call_value(g, "player.GetBaseAV Encumbrance").unwrap();
        let menu_w = menu_listing(&mut g.world, player).unwrap().weight;
        let move_speed = compute_oblivion_movement_speed(&OblivionMovementInputs {
            speed: 40.0,
            athletics: 5.0,
            strength: 40.0,
            carry_weight: inspected as f32,
            ..Default::default()
        });
        assert!((carried - want).abs() < 1e-2, "carried={carried} want={want}");
        assert!((inspected - want).abs() < 1e-2, "inspected={inspected} want={want}");
        assert!((enc.weight - want).abs() < 1e-2, "enc.weight={} want={want}", enc.weight);
        assert!((av_inv - want).abs() < 1e-2, "av_inv={av_inv} want={want}");
        assert!((script_inv - want).abs() < 1e-2, "GetAV InventoryWeight={script_inv} want={want}");
        assert!((script_cap - capacity).abs() < 1e-2, "GetBaseAV Encumbrance={script_cap} want={capacity}");
        assert!((menu_w - want).abs() < 1e-2, "MenuModel::listing={menu_w} want={want}");
        assert_eq!(
            move_speed == 0.0,
            want_over,
            "movement encumbrance mismatch: speed={move_speed} want_over={want_over} w={inspected}"
        );
        assert_eq!(
            enc.weight > capacity + 1e-4,
            want_over,
            "capacity comparison mismatch: w={} cap={capacity}",
            enc.weight
        );
    };

    assert_all_consumers_agree(g, expected, true);

    // 2. Equipping & unequipping arrows preserves identical mass across all consumers.
    assert!(g.world.inventory_mut(player).unwrap().set_equipped(arrow));
    assert_all_consumers_agree(g, expected, true);
    assert!(g.world.inventory_mut(player).unwrap().clear_equipped(arrow));
    assert_all_consumers_agree(g, expected, true);

    // 3. FNV Stewie Hardcore Tweaks INI (hardcore_tweaks=true, hardcore_ammo_weight=false)
    //    must NOT silently disable Oblivion arrow weight!
    g.tweaks.hardcore_tweaks = true;
    g.tweaks.hardcore_ammo_weight = false;
    g.sync_perk_weights();
    assert_all_consumers_agree(g, expected, true);

    // 4. Cold save/reload preserves exact arrow mass across all consumers.
    reload(g);
    assert_all_consumers_agree(g, expected, true);

    // 5. Dropping 25 arrows drops below 200 lb (199.7 lb) across EVERY consumer identically.
    g.world.drop_item(player, arrow, 25).unwrap();
    assert_all_consumers_agree(g, base_w + 7.0 * arrow_w, false);

    // 6. Re-adding 25 arrows restores over-encumbrance identically.
    g.world.add_item(player, arrow, 25).unwrap();
    assert_all_consumers_agree(g, expected, true);
}

#[test]
fn t137a_b294_synthetic_remapped_translated_overridden_zero_weight_and_fnv_isolation() {
    // 1. Synthetic TES4 master with arbitrary FormIDs & Spanish names + zero-weight arrow.
    let (arrow_id, zero_arrow_id, rock_id) = (0x0000_9101, 0x0000_9102, 0x0000_9103);
    let mut base_bytes = header(true, &[]);
    base_bytes.extend(grup_top(
        b"NPC_",
        &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Heroe\0"), true),
        true,
    ));
    let ammos = [
        tes4_ammo_rec(arrow_id, "FlechaHierro", "Flecha de Prueba", 0.25),
        tes4_ammo_rec(zero_arrow_id, "PlumaCero", "Flecha Ligera", 0.0),
    ]
    .concat();
    base_bytes.extend(grup_top(b"AMMO", &ammos, true));
    base_bytes.extend(grup_top(
        b"MISC",
        &misc_rec(rock_id, "PiedraPeso", "Piedra", 10.0, None, true),
        true,
    ));
    {
        let master = Plugin::parse(&base_bytes, "SynthAmmo.esm".into()).unwrap();
        let mut script = ScriptState::over_plugins(&[master]);
        let g = &mut script.rt.as_mut().unwrap().game;
        let p = FormId::PLAYER_REF;
        g.world.add_item(p, FormId(rock_id), 1).unwrap();
        g.world.add_item(p, FormId(arrow_id), 12).unwrap(); // 12 * 0.25 = 3.0
        g.world.add_item(p, FormId(zero_arrow_id), 50).unwrap(); // 50 * 0.0 = 0.0
        let want = 13.0;
        assert!((g.world.carried_weight(p).unwrap() - want).abs() < 1e-4);
        assert!((g.base_actor_value(p, INVENTORY_WEIGHT).unwrap() - want).abs() < 1e-4);
        assert!((menu_listing(&mut g.world, p).unwrap().weight - want).abs() < 1e-4);
        // Absent-ammo control: removing arrows leaves strictly base rock mass.
        g.world.remove_item(p, FormId(arrow_id), 12).unwrap();
        assert!((g.world.carried_weight(p).unwrap() - 10.0).abs() < 1e-4);
    }

    // 2. Winning ESP override changes AMMO DATA.weight (0.25 -> 1.5) without recompiling.
    let mut patch_bytes = header(true, &["SynthAmmo.esm"]);
    patch_bytes.extend(grup_top(
        b"AMMO",
        &tes4_ammo_rec(arrow_id, "FlechaHierro", "Flecha Pesada", 1.5),
        true,
    ));
    let master = Plugin::parse(&base_bytes, "SynthAmmo.esm".into()).unwrap();
    let patch = Plugin::parse(&patch_bytes, "HeavyArrows.esp".into()).unwrap();
    {
        let mut script = ScriptState::over_plugins(&[master, patch]);
        let g = &mut script.rt.as_mut().unwrap().game;
        let p = FormId::PLAYER_REF;
        g.world.add_item(p, FormId(rock_id), 1).unwrap();
        g.world.add_item(p, FormId(arrow_id), 4).unwrap(); // 4 * 1.5 = 6.0 -> total 16.0
        assert!((g.world.carried_weight(p).unwrap() - 16.0).abs() < 1e-4);
        assert!((g.base_actor_value(p, INVENTORY_WEIGHT).unwrap() - 16.0).abs() < 1e-4);
        assert!((menu_listing(&mut g.world, p).unwrap().weight - 16.0).abs() < 1e-4);
    }

    // 3. Fallout/TTW negative control: HeaderFormat::Fallout keeps ammo weightless when
    //    hardcore == false and counts it when hardcore == true.
    let mut fnv_bytes = header(false, &[]);
    fnv_bytes.extend(grup_top(
        b"NPC_",
        &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Courier\0"), false),
        false,
    ));
    fnv_bytes.extend(grup_top(
        b"AMMO",
        &fnv_ammo_rec(arrow_id, "SynthRound", "Synth 9mm", 0.5),
        false,
    ));
    fnv_bytes.extend(grup_top(
        b"MISC",
        &misc_rec(rock_id, "SynthBrick", "Brick", 10.0, None, false),
        false,
    ));
    let fnv_plugin = Plugin::parse(&fnv_bytes, "SynthFnv.esm".into()).unwrap();
    let mut fnv_script = ScriptState::over_plugins(&[fnv_plugin]);
    let g = &mut fnv_script.rt.as_mut().unwrap().game;
    let p = FormId::PLAYER_REF;
    assert!(!g.is_oblivion());
    assert!(!g.world.forms.is_tes4);
    g.world.add_item(p, FormId(rock_id), 1).unwrap();
    g.world.add_item(p, FormId(arrow_id), 20).unwrap(); // 20 * 0.5 = 10.0 when hardcore
    assert!(
        (g.world.carried_weight(p).unwrap() - 10.0).abs() < 1e-4,
        "non-Hardcore FNV ammo must remain weightless"
    );
    assert!((g.base_actor_value(p, INVENTORY_WEIGHT).unwrap() - 10.0).abs() < 1e-4);
    assert!((menu_listing(&mut g.world, p).unwrap().weight - 10.0).abs() < 1e-4);
    g.set_hardcore(true);
    assert!(
        (g.world.carried_weight(p).unwrap() - 20.0).abs() < 1e-4,
        "Hardcore FNV ammo must count weight"
    );
    assert!((menu_listing(&mut g.world, p).unwrap().weight - 20.0).abs() < 1e-4);
}

// ===========================================================================
// B295: PACK PSDT duration == 0 Selection (Installed TG04 + Synthetic/FNV)
// ===========================================================================

#[test]
fn t137a_b295_installed_alessia_zero_duration_package_deposits_ring() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut script = ScriptState::over_plugins(&plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.0);
    g.cfg.answer_ok_boxes = true;

    let tg04 = FormId(0x0003_5DE0); // TG04Mistake
    let alessia = FormId(0x0003_5334); // AlessiaCaroRef
    let pkg_deposit = FormId(0x0000_A0F0); // TG04AlessiaFindJewelryBox (hour=23, dur=0)
    let pkg_retrieve = FormId(0x0000_A0F1); // TG04AlessiaCaroGetRing (hour=6, dur=0)
    let ring = g.data.edids["tg04ahdarjisring"];
    let jewelry_box = g.data.edids["tgalessiacarojewelrybox"];

    // Activate TG04Mistake at stage 50 (< 60) with ring held by AlessiaCaroRef.
    g.start_quest(tg04);
    assert!(g.set_stage(tg04, 50));
    let box_cnt = g.world.item_count(jewelry_box, ring).unwrap_or(0);
    if box_cnt > 0 {
        g.world.remove_item(jewelry_box, ring, box_cnt).unwrap();
    }
    if g.world.item_count(alessia, ring).unwrap_or(0) == 0 {
        g.world.add_item(alessia, ring, 1).unwrap();
    }
    assert_eq!(g.world.item_count(alessia, ring).unwrap(), 1);
    assert_eq!(g.world.item_count(jewelry_box, ring).unwrap(), 0);

    let set_hour = |g: &mut Game<'static>, hour: f32, days: f32| {
        let h = g.world.forms.by_edid("gamehour").unwrap();
        let d = g.world.forms.by_edid("gamedayspassed").unwrap();
        g.world.set_global(h, hour).unwrap();
        g.world.set_global(d, days).unwrap();
    };

    // Negative control 1: before 23:00 (22:50), duration==0 package must NOT select.
    set_hour(g, 22.83, 1.0);
    assert_eq!(g.check_package(alessia, pkg_deposit), PackageCheck::OutOfSchedule);
    assert_ne!(g.evaluate_package(alessia), Some(pkg_deposit));

    // Positive control: during 23:00..23:59 (23:12), TG04AlessiaFindJewelryBox selects
    // through Game::check_package, Game::evaluate_package, select_actor_oblivion_package,
    // AND RadiantPackageEntry::is_eligible!
    set_hour(g, 23.2, 1.0);
    assert_eq!(g.check_package(alessia, pkg_deposit), PackageCheck::Valid);
    assert_eq!(
        select_actor_oblivion_package(g, alessia).map(|(p, _)| p),
        Some(pkg_deposit)
    );
    let radiant = RadiantPackageEntry {
        form_id: pkg_deposit,
        package_type: OblivionPackageType::UseItemAt,
        schedule: g.package_def(&pkg_deposit).unwrap().schedule,
        priority: 10,
        must_complete: true,
        once_per_day: true,
        offers_services: false,
        conditions_pass: true,
    };
    let clock_2312 = g.package_clock().unwrap();
    assert_eq!(
        select_radiant_package(&[radiant.clone()], &clock_2312, &BTreeSet::new())
            .map(|e| e.form_id),
        Some(pkg_deposit)
    );
    let clock_2250 = Clock { hour: 22.83, ..clock_2312 };
    assert!(select_radiant_package(&[radiant.clone()], &clock_2250, &BTreeSet::new()).is_none());
    let clock_0005 = Clock { hour: 0.08, ..clock_2312 };
    assert!(select_radiant_package(&[radiant], &clock_0005, &BTreeSet::new()).is_none());

    assert_eq!(g.evaluate_package(alessia), Some(pkg_deposit));

    // MustComplete holds pkg_deposit across midnight until package_goal_met fires.
    set_hour(g, 0.08, 2.0);
    assert_eq!(g.update_package(alessia), Some(pkg_deposit));

    // Completing the UseItemAt package + updating transitions to Sleep and triggers
    // AlessiaCaroScript's `Begin OnPackageChange TG04AlessiaFindJewelryBox`!
    g.package_goal_met(alessia);
    let next = g.update_package(alessia);
    assert_ne!(next, Some(pkg_deposit), "must transition after goal met");
    assert_eq!(
        g.world.item_count(alessia, ring).unwrap(),
        0,
        "OnPackageChange must remove ring from AlessiaCaroRef"
    );
    assert_eq!(
        g.world.item_count(jewelry_box, ring).unwrap(),
        1,
        "OnPackageChange must deposit ring into TGAlessiaCaroJewelryBox"
    );

    // Negative control 2: with ring no longer on Alessia (CTDA fails), pkg_deposit fails
    // conditions even during 23:00..23:59 next day.
    set_hour(g, 23.25, 3.0);
    assert_eq!(g.check_package(alessia, pkg_deposit), PackageCheck::ConditionsFail);

    // Positive control 2: at 06:15 (hour=6, dur=0), TG04AlessiaCaroGetRing selects and
    // moves the ring back onto Alessia on completion/change!
    set_hour(g, 6.25, 4.0);
    assert_eq!(g.check_package(alessia, pkg_retrieve), PackageCheck::Valid);
    assert_eq!(g.evaluate_package(alessia), Some(pkg_retrieve));
    g.package_goal_met(alessia);
    let after_morning = g.update_package(alessia);
    assert_ne!(after_morning, Some(pkg_retrieve));
    assert_eq!(g.world.item_count(alessia, ring).unwrap(), 1);
    assert_eq!(g.world.item_count(jewelry_box, ring).unwrap(), 0);
}

#[test]
fn t137a_b295_synthetic_remapped_overridden_any_and_fnv_controls() {
    let base: u32 = 0x0000_A100;
    let (pkg0, pkg12, pkg23, pkg_any) = (base, base + 1, base + 2, base + 3);
    let (scpt_id, npc_base, actor_ref, cell_id, glob_base) =
        (base + 4, base + 5, base + 6, base + 7, base + 8);

    let mut env = MapEnv::new();
    env.add_form("PkgMidnight", pkg0, *b"PACK");
    env.add_form("PkgNoon", pkg12, *b"PACK");
    env.add_form("PkgLate", pkg23, *b"PACK");
    env.add_ref(pkg23);
    let script_src = "scn SynthActorScr\nshort changed\nbegin OnPackageChange PkgLate\nset changed to changed + 1\nend\n";

    let build_plugin = |tes4: bool| -> Vec<u8> {
        let mut bytes = header(tes4, &[]);
        bytes.extend(time_globals(glob_base, 22.5, tes4));
        bytes.extend(grup_top(
            b"SCPT",
            &compile_scpt(scpt_id, "SynthActorScr", script_src, &[("changed", 1)], &env, tes4),
            tes4,
        ));
        let packs = [
            pack_rec(pkg0, "PkgMidnight", 0x04, 6, 0, 0, tes4),
            pack_rec(pkg12, "PkgNoon", 0x04, 6, 12, 0, tes4),
            pack_rec(pkg23, "PkgLate", 0x04, 6, 23, 0, tes4),
            pack_rec(pkg_any, "PkgAny", 0x00, 5, -1, 0, tes4),
        ]
        .concat();
        bytes.extend(grup_top(b"PACK", &packs, tes4));
        let mut npc = sub(b"EDID", b"Vigilante\0");
        npc.extend(sub(b"FULL", b"Vigilante Nocturno\0"));
        npc.extend(sub(b"SCRI", &scpt_id.to_le_bytes()));
        for p in [pkg0, pkg12, pkg23, pkg_any] {
            npc.extend(sub(b"PKID", &p.to_le_bytes()));
        }
        bytes.extend(grup_top(b"NPC_", &rec(b"NPC_", npc_base, &npc, tes4), tes4));
        let achr = rec(
            b"ACHR",
            actor_ref,
            &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            tes4,
        );
        let room = [
            rec(b"CELL", cell_id, &sub(b"DATA", &[1]), tes4),
            grup_cell(cell_id, 6, &grup_cell(cell_id, 9, &achr, tes4), tes4),
        ]
        .concat();
        bytes.extend(grup_top(b"CELL", &room, tes4));
        bytes
    };

    // 1. TES4 synthetic plugin: 0, 12, 23 with duration 0 each select strictly in [H, H+1),
    //    fallback Any (-1, 0) fills remaining hours, and OnPackageChange fires cleanly!
    let tes4_bytes = build_plugin(true);
    {
        let tes4_master = Plugin::parse(&tes4_bytes, "SynthPack.esm".into()).unwrap();
        let mut script = ScriptState::over_plugins(&[tes4_master]);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.0);
        let h_glob = FormId(glob_base);
        let a = FormId(actor_ref);
        let set_h = |g: &mut Game<'static>, h: f32| g.world.set_global(h_glob, h).unwrap();

        set_h(g, 22.95);
        assert_eq!(g.evaluate_package(a), Some(FormId(pkg_any)));
        set_h(g, 0.25);
        assert_eq!(g.evaluate_package(a), Some(FormId(pkg0)));
        set_h(g, 1.0);
        assert_eq!(g.evaluate_package(a), Some(FormId(pkg_any)));
        set_h(g, 12.5);
        assert_eq!(g.evaluate_package(a), Some(FormId(pkg12)));
        set_h(g, 13.0);
        assert_eq!(g.evaluate_package(a), Some(FormId(pkg_any)));
        set_h(g, 23.1);
        assert_eq!(g.evaluate_package(a), Some(FormId(pkg23)));
        set_h(g, 23.95);
        assert_eq!(g.check_package(a, FormId(pkg23)), PackageCheck::Valid);
        // Transition off pkg23 at 00:10 fires OnPackageChange on actor ref script.
        set_h(g, 0.15);
        assert_eq!(g.evaluate_package(a), Some(FormId(pkg0)));
        assert_eq!(
            g.var(InstKey::Ref { reference: a }, 1),
            Value::Num(1.0),
            "OnPackageChange PkgLate must run on transition"
        );
    }

    // 2. Winning ESP override shifts PkgLate from hour=23,dur=0 to hour=14,dur=2.
    let mut patch_bytes = header(true, &["SynthPack.esm"]);
    patch_bytes.extend(grup_top(
        b"PACK",
        &pack_rec(pkg23, "PkgLate", 0x04, 6, 14, 2, true),
        true,
    ));
    let tes4_master = Plugin::parse(&tes4_bytes, "SynthPack.esm".into()).unwrap();
    let patch = Plugin::parse(&patch_bytes, "ShiftPack.esp".into()).unwrap();
    {
        let mut script = ScriptState::over_plugins(&[tes4_master, patch]);
        let g = &mut script.rt.as_mut().unwrap().game;
        let h_glob = FormId(glob_base);
        let a = FormId(actor_ref);
        g.world.set_global(h_glob, 23.25).unwrap();
        assert_eq!(g.check_package(a, FormId(pkg23)), PackageCheck::OutOfSchedule);
        g.world.set_global(h_glob, 14.5).unwrap();
        assert_eq!(g.check_package(a, FormId(pkg23)), PackageCheck::Valid);
        g.world.set_global(h_glob, 15.5).unwrap();
        assert_eq!(g.check_package(a, FormId(pkg23)), PackageCheck::Valid);
        g.world.set_global(h_glob, 16.0).unwrap();
        assert_eq!(g.check_package(a, FormId(pkg23)), PackageCheck::OutOfSchedule);
    }

    // 3. Fallout/TTW negative control: identical PACK hour=23,dur=0 stays OutOfSchedule.
    let fnv_plugin = Plugin::parse(&build_plugin(false), "SynthPackFnv.esm".into()).unwrap();
    let mut fnv_script = ScriptState::over_plugins(&[fnv_plugin]);
    let g = &mut fnv_script.rt.as_mut().unwrap().game;
    assert!(!g.is_oblivion());
    let h_glob = FormId(glob_base);
    let a = FormId(actor_ref);
    g.world.set_global(h_glob, 23.25).unwrap();
    assert_eq!(g.check_package(a, FormId(pkg23)), PackageCheck::OutOfSchedule);
    assert_eq!(g.evaluate_package(a), Some(FormId(pkg_any)));
}

// ===========================================================================
// B296: Stacked Harvested / Newly Added Scripted Item OnAdd State
// ===========================================================================

#[test]
fn t137a_b296_installed_nirnroot_harvest_stack_drop_and_reload() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut script = ScriptState::over_plugins(&plugins);
    let rt = script.rt.as_mut().unwrap();
    let player = FormId::PLAYER_REF;

    let ms39 = FormId(0x0004_E936);
    let nirnroot = FormId(0x0004_E940);
    let plant_bases = [FormId(0x0006_6538), FormId(0x0006_6A26)];
    let first_plant = FormId(0x0006_DC36);
    rt.game.cfg.answer_ok_boxes = true;
    if let Some(cell) = rt.game.world.placed.get(first_plant).and_then(|p| p.cell) {
        rt.game.world.get(player).unwrap().cell = Some(cell);
        rt.game.set_loaded([cell].into_iter().collect());
    }

    // Collect 11 distinct placed Nirnroot FLOR references starting with 0x0006DC36.
    let mut plants = vec![first_plant];
    for (&fid, placed) in rt.game.world.placed.iter() {
        if fid != first_plant
            && plant_bases.contains(&placed.base)
            && rt.game.present(fid)
        {
            plants.push(fid);
            if plants.len() == 11 {
                break;
            }
        }
    }
    assert_eq!(plants.len(), 11, "must locate 11 placed Nirnroot FLOR refs");

    let q_var = |g: &Game<'static>, name: &str| -> f64 {
        let q_script = g.data.quests[&ms39].script.unwrap();
        let unit = g.data.script(q_script).unwrap();
        let idx = unit
            .unit
            .variables
            .iter()
            .find(|v| v.name.eq_ignore_ascii_case(name))
            .unwrap()
            .index as u16;
        g.var(InstKey::Quest { quest: ms39 }, idx).num()
    };

    // Harvest #1 (0x0006DC36): fires OnAdd, starts MS39 stage 10, sets Total=1, Current=1.
    rt.player_action(|g| {
        g.activate(player, plants[0], ActMode::Hand).unwrap();
    });
    assert!(rt.game.quest_state(ms39).stage() >= 10);
    assert_eq!(rt.game.world.item_count(player, nirnroot).unwrap(), 1);
    assert_eq!(q_var(&rt.game, "NirnCountTotal"), 1.0);
    assert_eq!(q_var(&rt.game, "NirnCountCurrent"), 1.0);

    // Advance MS39 to stage 30 so MS39Script checks `NirnCountCurrent >= 10 -> stage 60`.
    assert!(rt.game.set_stage(ms39, 30));

    // Harvests #2..#10: each fresh plant increments NirnCountTotal and NirnCountCurrent by 1!
    for (idx, &plant) in plants[1..10].iter().enumerate() {
        let expected = (idx + 2) as f64;
        rt.player_action(|g| {
            g.activate(player, plant, ActMode::Hand).unwrap();
        });
        assert_eq!(
            rt.game.world.item_count(player, nirnroot).unwrap(),
            expected as i32
        );
        assert_eq!(
            q_var(&rt.game, "NirnCountTotal"),
            expected,
            "harvest #{expected} must increment NirnCountTotal"
        );
        assert_eq!(
            q_var(&rt.game, "NirnCountCurrent"),
            expected,
            "harvest #{expected} must increment NirnCountCurrent"
        );
    }

    // Running quest GameMode (past default 5s quest delay) now auto-triggers MS39 stage 60!
    rt.player_action(|g| {
        g.start_quest(ms39);
        g.cfg.frame_seconds = 0.25;
        for _ in 0..40 {
            if g.menu == Some(fnv_game::game::menus::MESSAGE) {
                let _ = g.press_button(0);
            }
            g.tick();
        }
    });
    assert!(
        rt.game.quest_state(ms39).stages_done.contains(&60),
        "MS39 stage 60 must trigger once 10 distinct Nirnroots are harvested"
    );

    // Negative control 1: scripted Drop + re-pickup MUST NOT re-increment counters!
    let dropped_script_ref = rt.player_action(|g| {
        let before: BTreeSet<FormId> = g.world.created().map(|(id, _)| id).collect();
        assert_eq!(g.drop_inventory_stack(player, nirnroot, 1).unwrap(), 1);
        g.world
            .created()
            .map(|(id, _)| id)
            .find(|id| !before.contains(id))
            .unwrap()
    });
    assert_eq!(rt.game.world.item_count(player, nirnroot).unwrap(), 9);
    rt.player_action(|g| {
        g.activate(player, dropped_script_ref, ActMode::Hand).unwrap();
    });
    assert_eq!(rt.game.world.item_count(player, nirnroot).unwrap(), 10);
    assert_eq!(
        q_var(&rt.game, "NirnCountTotal"),
        10.0,
        "re-picking scripted-dropped Nirnroot must NOT double-count"
    );
    assert_eq!(q_var(&rt.game, "NirnCountCurrent"), 10.0);

    // Negative control 2: hand/menu drop (World::player_drop_item_at + observe_inventory) +
    // re-pickup MUST NOT re-increment counters!
    let hand_dropped = rt
        .game
        .world
        .player_drop_item_at(nirnroot, 1, fnv_sim::inventory::Pick::ANY)
        .unwrap()[0];
    rt.player_action(|_| {}); // observe_inventory transfers copy locals onto `hand_dropped`
    rt.player_action(|g| {
        g.activate(player, hand_dropped, ActMode::Hand).unwrap();
    });
    assert_eq!(rt.game.world.item_count(player, nirnroot).unwrap(), 10);
    assert_eq!(
        q_var(&rt.game, "NirnCountTotal"),
        10.0,
        "re-picking menu-dropped Nirnroot must NOT double-count"
    );
    assert_eq!(q_var(&rt.game, "NirnCountCurrent"), 10.0);

    // Negative control 3: cold save/reload preserves per-copy locals with ZERO re-fire.
    reload(&mut rt.game);
    assert_eq!(q_var(&rt.game, "NirnCountTotal"), 10.0);
    assert_eq!(q_var(&rt.game, "NirnCountCurrent"), 10.0);

    // Harvest #11 after cold save/reload cleanly increments to 11.
    rt.player_action(|g| {
        g.activate(player, plants[10], ActMode::Hand).unwrap();
    });
    assert_eq!(rt.game.world.item_count(player, nirnroot).unwrap(), 11);
    assert_eq!(q_var(&rt.game, "NirnCountTotal"), 11.0);
    assert_eq!(q_var(&rt.game, "NirnCountCurrent"), 11.0);

    // Negative control 4: storing into a container and taking back MUST NOT double-count!
    let chest = rt.game.data.edids["tgalessiacarojewelrybox"];
    rt.player_action(|g| {
        assert_eq!(g.world.transfer(player, chest, nirnroot, 2).unwrap(), 2);
        g.transferred_item_events(player, chest, nirnroot, 2);
        assert_eq!(g.world.transfer(chest, player, nirnroot, 2).unwrap(), 2);
        g.transferred_item_events(chest, player, nirnroot, 2);
    });
    assert_eq!(q_var(&rt.game, "NirnCountTotal"), 11.0);
    assert_eq!(q_var(&rt.game, "NirnCountCurrent"), 11.0);
}

#[test]
fn t137a_b296_synthetic_remapped_translated_overridden_additem_drop_and_fnv_controls() {
    let base: u32 = 0x0000_B200;
    let (q_scpt, qust_id, item_scpt, rm_scpt) = (base, base + 1, base + 2, base + 3);
    let (ingr_id, rm_item_id, flor_id, cell_id) = (base + 4, base + 5, base + 6, base + 7);
    let (plant1, plant2, plant3, plant4, loose_ref) =
        (base + 8, base + 9, base + 10, base + 11, base + 12);
    let (alt_ingr_id, chest_base, chest_ref) = (base + 13, base + 14, base + 15);
    let (dropme_scpt, dropme_item_id) = (base + 16, base + 17);

    let q_env = MapEnv::new();
    let q_src = "scn LunarQuestScr\nshort seen_total\nshort removed_total\n";

    let mut item_env = MapEnv::new();
    item_env.add_form("LunarQuest", qust_id, *b"QUST");
    item_env.add_vars(
        qust_id,
        vec![
            VarDecl {
                name: "seen_total".into(),
                index: 1,
                ty: VarType::Int,
            },
            VarDecl {
                name: "removed_total".into(),
                index: 2,
                ty: VarType::Int,
            },
        ],
    );
    item_env.add_ref(qust_id);
    let item_src = "scn LunarRootScr\nshort seen\nbegin OnAdd player\nif seen == 0\nset seen to 1\nset LunarQuest.seen_total to LunarQuest.seen_total + 1\nendif\nend\n";

    let rm_src = "scn LunarSelfRmScr\nshort consumed\nbegin OnAdd player\nif consumed == 0\nset consumed to 1\nset LunarQuest.removed_total to LunarQuest.removed_total + 1\nRemoveMe\nendif\nend\n";
    let dropme_src = "scn LunarDropMeScr\nshort seen\nbegin OnAdd player\nif seen == 0\nset seen to 1\nset LunarQuest.removed_total to LunarQuest.removed_total + 1\nDropMe\nendif\nend\n";

    let build_tes4 = || -> Vec<u8> {
        let mut bytes = header(true, &[]);
        bytes.extend(grup_top(
            b"NPC_",
            &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Viajero\0"), true),
            true,
        ));
        let scpts = [
            compile_scpt(
                q_scpt,
                "LunarQuestScr",
                q_src,
                &[("seen_total", 1), ("removed_total", 1)],
                &q_env,
                true,
            ),
            compile_scpt(item_scpt, "LunarRootScr", item_src, &[("seen", 1)], &item_env, true),
            compile_scpt(
                rm_scpt,
                "LunarSelfRmScr",
                rm_src,
                &[("consumed", 1)],
                &item_env,
                true,
            ),
            compile_scpt(
                dropme_scpt,
                "LunarDropMeScr",
                dropme_src,
                &[("seen", 1)],
                &item_env,
                true,
            ),
        ]
        .concat();
        bytes.extend(grup_top(b"SCPT", &scpts, true));
        let mut q_body = sub(b"EDID", b"LunarQuest\0");
        q_body.extend(sub(b"SCRI", &q_scpt.to_le_bytes()));
        q_body.extend(sub(b"DATA", &[1u8, 0]));
        bytes.extend(grup_top(b"QUST", &rec(b"QUST", qust_id, &q_body, true), true));
        let ingrs = [
            ingr_rec(ingr_id, "RaizLunar", "Raiz Lunar", 0.2, Some(item_scpt)),
            ingr_rec(alt_ingr_id, "RaizInerte", "Raiz Inerte", 0.2, None),
        ]
        .concat();
        bytes.extend(grup_top(b"INGR", &ingrs, true));
        let miscs = [
            misc_rec(rm_item_id, "FichaAuto", "Ficha Auto", 0.1, Some(rm_scpt), true),
            misc_rec(
                dropme_item_id,
                "FichaCaida",
                "Ficha Caida",
                0.1,
                Some(dropme_scpt),
                true,
            ),
        ]
        .concat();
        bytes.extend(grup_top(b"MISC", &miscs, true));
        bytes.extend(grup_top(
            b"FLOR",
            &flor_rec(flor_id, "PlantaLunar", "Planta Lunar", ingr_id),
            true,
        ));
        bytes.extend(grup_top(
            b"CONT",
            &rec(b"CONT", chest_base, &sub(b"FULL", b"Cofre\0"), true),
            true,
        ));
        let mut refs = Vec::new();
        for p in [plant1, plant2, plant3, plant4] {
            refs.extend(rec(
                b"REFR",
                p,
                &[sub(b"NAME", &flor_id.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
                true,
            ));
        }
        refs.extend(rec(
            b"REFR",
            loose_ref,
            &[sub(b"NAME", &ingr_id.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            true,
        ));
        refs.extend(rec(
            b"REFR",
            chest_ref,
            &[sub(b"NAME", &chest_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            true,
        ));
        let room = [
            rec(b"CELL", cell_id, &sub(b"DATA", &[1]), true),
            grup_cell(cell_id, 6, &grup_cell(cell_id, 9, &refs, true), true),
        ]
        .concat();
        bytes.extend(grup_top(b"CELL", &room, true));
        bytes
    };

    let tes4_bytes = build_tes4();
    {
        let tes4_master = Plugin::parse(&tes4_bytes, "LunarRoot.esm".into()).unwrap();
        let mut script = ScriptState::over_plugins(&[tes4_master]);
        let rt = script.rt.as_mut().unwrap();
        let p = FormId::PLAYER_REF;
        let qk = InstKey::Quest {
            quest: FormId(qust_id),
        };
        rt.game.start_quest(FormId(qust_id));

        // 1. Harvest 4 distinct synthetic FLOR plants -> seen_total = 1..4.
        for (i, r) in [plant1, plant2, plant3, plant4].into_iter().enumerate() {
            rt.player_action(|g| {
                g.activate(p, FormId(r), ActMode::Hand).unwrap();
            });
            assert_eq!(rt.game.var(qk, 1), Value::Num((i + 1) as f64));
        }

        // 2. Scripted AddItem (single + stacked count=3) -> 4 -> 5 -> 8.
        rt.player_action(|g| {
            fnv_game::runner::call_value(g, &format!("player.AddItem 0x{ingr_id:08X} 1")).unwrap();
        });
        assert_eq!(rt.game.var(qk, 1), Value::Num(5.0));
        rt.player_action(|g| {
            fnv_game::runner::call_value(g, &format!("player.AddItem 0x{ingr_id:08X} 3")).unwrap();
        });
        assert_eq!(rt.game.var(qk, 1), Value::Num(8.0));
        assert_eq!(rt.game.world.item_count(p, FormId(ingr_id)).unwrap(), 8);

        // 3. Scripted Drop of 2 + re-pickup MUST NOT re-increment!
        let dropped_stack = rt.player_action(|g| {
            let before: BTreeSet<FormId> = g.world.created().map(|(id, _)| id).collect();
            assert_eq!(g.drop_inventory_stack(p, FormId(ingr_id), 2).unwrap(), 2);
            g.world
                .created()
                .map(|(id, _)| id)
                .find(|id| !before.contains(id))
                .unwrap()
        });
        rt.player_action(|g| {
            g.activate(p, dropped_stack, ActMode::Hand).unwrap();
        });
        assert_eq!(rt.game.var(qk, 1), Value::Num(8.0));
        assert_eq!(rt.game.world.item_count(p, FormId(ingr_id)).unwrap(), 8);

        // 4. MenuModel Command::Drop (+ Confirm for >5 stack) + observe_inventory +
        //    re-pickup MUST NOT re-increment!
        let before: BTreeSet<FormId> = rt.game.world.created().map(|(id, _)| id).collect();
        let mut menu = MenuModel::open_inventory(&mut rt.game.world).unwrap();
        menu.apply(&mut rt.game.world, Command::Drop);
        if menu.quantity.is_some() {
            menu.apply(&mut rt.game.world, Command::AmountOk);
        }
        let menu_dropped = rt
            .game
            .world
            .created()
            .map(|(id, _)| id)
            .find(|id| !before.contains(id))
            .unwrap();
        rt.player_action(|_| {});
        rt.player_action(|g| {
            g.activate(p, menu_dropped, ActMode::Hand).unwrap();
        });
        assert_eq!(rt.game.var(qk, 1), Value::Num(8.0));
        assert_eq!(rt.game.world.item_count(p, FormId(ingr_id)).unwrap(), 8);

        // 5. Fresh untouched placed world INGR REFR increments 8 -> 9!
        rt.player_action(|g| {
            g.activate(p, FormId(loose_ref), ActMode::Hand).unwrap();
        });
        assert_eq!(rt.game.var(qk, 1), Value::Num(9.0));
        assert_eq!(rt.game.world.item_count(p, FormId(ingr_id)).unwrap(), 9);

        // 6. RemoveItem 5 prunes stale slots cleanly, then adding 1 fresh copy increments 9 -> 10!
        rt.player_action(|g| {
            fnv_game::runner::call_value(g, &format!("player.RemoveItem 0x{ingr_id:08X} 5"))
                .unwrap();
        });
        let held_key = InstKey::Item {
            holder: p,
            item: FormId(ingr_id),
        };
        assert!(
            rt.game.instances[&held_key]
                .item_locals
                .keys()
                .all(|&slot| slot < 4),
            "RemoveItem must prune stale item_locals slots >= remaining"
        );
        rt.player_action(|g| {
            fnv_game::runner::call_value(g, &format!("player.AddItem 0x{ingr_id:08X} 1")).unwrap();
        });
        assert_eq!(rt.game.var(qk, 1), Value::Num(10.0));

        // 7. Cold save/reload preserves locals with zero re-increment, including post-reload drop/pickup.
        reload(&mut rt.game);
        assert_eq!(rt.game.var(qk, 1), Value::Num(10.0));
        let post_drop = rt.player_action(|g| {
            let before: BTreeSet<FormId> = g.world.created().map(|(id, _)| id).collect();
            g.drop_inventory_stack(p, FormId(ingr_id), 1).unwrap();
            g.world
                .created()
                .map(|(id, _)| id)
                .find(|id| !before.contains(id))
                .unwrap()
        });
        rt.player_action(|g| {
            g.activate(p, post_drop, ActMode::Hand).unwrap();
        });
        assert_eq!(rt.game.var(qk, 1), Value::Num(10.0));

        // 8. Self-removing OnAdd (`RemoveMe`): adding 3 copies runs OnAdd 3 times and leaves
        //    zero dead instance behind.
        rt.player_action(|g| {
            fnv_game::runner::call_value(g, &format!("player.AddItem 0x{rm_item_id:08X} 3"))
                .unwrap();
        });
        assert_eq!(rt.game.var(qk, 2), Value::Num(3.0));
        assert_eq!(rt.game.world.item_count(p, FormId(rm_item_id)).unwrap(), 0);
        assert!(
            !rt.game.instances.contains_key(&InstKey::Item {
                holder: p,
                item: FormId(rm_item_id),
            }),
            "RemoveMe consuming all copies must not leave a dead script instance"
        );

        // 8b. DropMe inside OnAdd preserves the executing copy's locals (`seen = 1`) on the
        //     created world ref so picking it back up does NOT re-increment or re-drop!
        let dropme_ref = rt.player_action(|g| {
            let before: BTreeSet<FormId> = g.world.created().map(|(id, _)| id).collect();
            fnv_game::runner::call_value(g, &format!("player.AddItem 0x{dropme_item_id:08X} 1"))
                .unwrap();
            g.world
                .created()
                .map(|(id, _)| id)
                .find(|id| !before.contains(id))
                .expect("DropMe must create a dropped world ref")
        });
        assert_eq!(rt.game.var(qk, 2), Value::Num(4.0));
        assert_eq!(rt.game.world.item_count(p, FormId(dropme_item_id)).unwrap(), 0);
        rt.player_action(|g| {
            g.activate(p, dropme_ref, ActMode::Hand).unwrap();
        });
        assert_eq!(
            rt.game.var(qk, 2),
            Value::Num(4.0),
            "picking up a DropMe world ref must preserve seen == 1 and not re-increment"
        );
        assert_eq!(
            rt.game.world.item_count(p, FormId(dropme_item_id)).unwrap(),
            1,
            "picked-up DropMe item with seen == 1 must stay in inventory"
        );
    }

    // 9. Winning ESP override changes FLOR's PFIG to unscripted INGR -> 0 OnAdd increments!
    let mut patch_bytes = header(true, &["LunarRoot.esm"]);
    patch_bytes.extend(grup_top(
        b"FLOR",
        &flor_rec(flor_id, "PlantaLunar", "Planta Inerte", alt_ingr_id),
        true,
    ));
    let tes4_master = Plugin::parse(&tes4_bytes, "LunarRoot.esm".into()).unwrap();
    let patch = Plugin::parse(&patch_bytes, "MuteFlora.esp".into()).unwrap();
    {
        let mut script = ScriptState::over_plugins(&[tes4_master, patch]);
        let rt = script.rt.as_mut().unwrap();
        let p = FormId::PLAYER_REF;
        let qk = InstKey::Quest {
            quest: FormId(qust_id),
        };
        rt.game.start_quest(FormId(qust_id));
        rt.player_action(|g| {
            g.activate(p, FormId(plant1), ActMode::Hand).unwrap();
            g.activate(p, FormId(plant2), ActMode::Hand).unwrap();
        });
        assert_eq!(rt.game.world.item_count(p, FormId(alt_ingr_id)).unwrap(), 2);
        assert_eq!(rt.game.world.item_count(p, FormId(ingr_id)).unwrap(), 0);
        assert_eq!(rt.game.var(qk, 1), Value::Num(0.0));
    }

    // 10. Fallout/TTW negative control: HeaderFormat::Fallout preserves single-instance
    //     InstKey::Item OnAdd semantics (no TES4 item_locals fanout).
    let mut fnv_bytes = header(false, &[]);
    fnv_bytes.extend(grup_top(
        b"NPC_",
        &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Courier\0"), false),
        false,
    ));
    let fnv_scpts = [
        compile_scpt(
            q_scpt,
            "LunarQuestScr",
            q_src,
            &[("seen_total", 1), ("removed_total", 1)],
            &q_env,
            false,
        ),
        compile_scpt(item_scpt, "LunarRootScr", item_src, &[("seen", 1)], &item_env, false),
    ]
    .concat();
    fnv_bytes.extend(grup_top(b"SCPT", &fnv_scpts, false));
    let mut q_body = sub(b"EDID", b"LunarQuest\0");
    q_body.extend(sub(b"SCRI", &q_scpt.to_le_bytes()));
    q_body.extend(sub(b"DATA", &[1u8, 0]));
    fnv_bytes.extend(grup_top(b"QUST", &rec(b"QUST", qust_id, &q_body, false), false));
    fnv_bytes.extend(grup_top(
        b"MISC",
        &misc_rec(ingr_id, "FnvToken", "FNV Token", 0.2, Some(item_scpt), false),
        false,
    ));
    let fnv_plugin = Plugin::parse(&fnv_bytes, "FnvOnAdd.esm".into()).unwrap();
    let mut fnv_script = ScriptState::over_plugins(&[fnv_plugin]);
    let g = &mut fnv_script.rt.as_mut().unwrap().game;
    assert!(!g.is_oblivion());
    g.start_quest(FormId(qust_id));
    fnv_game::runner::call_value(g, &format!("player.AddItem 0x{ingr_id:08X} 1")).unwrap();
    fnv_game::runner::call_value(g, &format!("player.AddItem 0x{ingr_id:08X} 1")).unwrap();
    assert_eq!(
        g.var(InstKey::Quest { quest: FormId(qust_id) }, 1),
        Value::Num(1.0),
        "FNV/TTW must preserve single-instance item OnAdd semantics (cnt={}, script={:?}, events={:?})",
        g.world.item_count(FormId::PLAYER_REF, FormId(ingr_id)).unwrap_or(-1),
        g.data.script_of_base(FormId(ingr_id)),
        g.events
    );
    assert!(
        g.instances[&InstKey::Item {
            holder: FormId::PLAYER_REF,
            item: FormId(ingr_id),
        }]
        .item_locals
        .is_empty(),
        "FNV/TTW must not allocate TES4 item_locals"
    );
}


// ===========================================================================
// Cycle-2 Regressions: H1 (Multi-Row LVLI), H2 (DropMe / RemoveMe <dest>),
//                      H3 (Zero-Alloc Unscripted & Saturated Scripted Deltas)
// ===========================================================================

fn lvli_each_rec(id: u32, edid: &str, item_id: u32, entry_count: i16, tes4: bool) -> Vec<u8> {
    let mut body = sub(b"EDID", &format!("{edid}\0").into_bytes());
    body.extend(sub(b"LVLD", &[0u8])); // 0% chance none
    body.extend(sub(b"LVLF", &[0x03u8])); // all levels <= PC | calculate for each item in count
    let mut lvlo = Vec::with_capacity(12);
    lvlo.extend(1i16.to_le_bytes()); // level
    lvlo.extend([0u8; 2]); // unused
    lvlo.extend(item_id.to_le_bytes()); // form
    lvlo.extend(entry_count.to_le_bytes()); // count
    lvlo.extend([0u8; 2]); // unused
    body.extend(sub(b"LVLO", &lvlo));
    rec(b"LVLI", id, &body, tes4)
}

#[test]
fn t137a_c2_h1_leveled_list_multi_row_same_base_slots_reload_transfer_and_drop() {
    let base: u32 = 0x0000_C100;
    let (q_scpt, qust_id, item_scpt, item_id, lvli_id) =
        (base, base + 1, base + 2, base + 3, base + 4);
    let (chest_base, chest_ref, cell_id) = (base + 5, base + 6, base + 7);

    let q_env = MapEnv::new();
    let q_src = "scn RollQuestScr\nshort add_count\nshort next_serial\n";

    let mut item_env = MapEnv::new();
    item_env.add_form("RollQuest", qust_id, *b"QUST");
    item_env.add_vars(
        qust_id,
        vec![
            VarDecl { name: "add_count".into(), index: 1, ty: VarType::Int },
            VarDecl { name: "next_serial".into(), index: 2, ty: VarType::Int },
        ],
    );
    item_env.add_ref(qust_id);
    let item_src = concat!(
        "scn RollTokenScr\n",
        "short seen\n",
        "short serial\n",
        "begin OnAdd player\n",
        "if seen == 0\n",
        "set seen to 1\n",
        "set RollQuest.next_serial to RollQuest.next_serial + 1\n",
        "set serial to RollQuest.next_serial\n",
        "set RollQuest.add_count to RollQuest.add_count + 1\n",
        "endif\n",
        "end\n",
    );

    let build_plugin = |tes4: bool| -> Plugin {
        let mut bytes = header(tes4, &[]);
        bytes.extend(grup_top(
            b"NPC_",
            &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Roller\0"), tes4),
            tes4,
        ));
        let scpts = [
            compile_scpt(
                q_scpt,
                "RollQuestScr",
                q_src,
                &[("add_count", 1), ("next_serial", 1)],
                &q_env,
                tes4,
            ),
            compile_scpt(
                item_scpt,
                "RollTokenScr",
                item_src,
                &[("seen", 1), ("serial", 1)],
                &item_env,
                tes4,
            ),
        ]
        .concat();
        bytes.extend(grup_top(b"SCPT", &scpts, tes4));
        let mut q_body = sub(b"EDID", b"RollQuest\0");
        q_body.extend(sub(b"SCRI", &q_scpt.to_le_bytes()));
        q_body.extend(sub(b"DATA", &[1u8, 0]));
        bytes.extend(grup_top(b"QUST", &rec(b"QUST", qust_id, &q_body, tes4), tes4));
        bytes.extend(grup_top(
            b"MISC",
            &misc_rec(item_id, "RollToken", "Roll Token", 0.2, Some(item_scpt), tes4),
            tes4,
        ));
        bytes.extend(grup_top(
            b"LVLI",
            &lvli_each_rec(lvli_id, "RollEachList", item_id, 1, tes4),
            tes4,
        ));
        bytes.extend(grup_top(
            b"CONT",
            &rec(b"CONT", chest_base, &sub(b"FULL", b"RollChest\0"), tes4),
            tes4,
        ));
        let cell_refs = rec(
            b"REFR",
            chest_ref,
            &[sub(b"NAME", &chest_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            tes4,
        );
        let cell_data = [
            rec(b"CELL", cell_id, &sub(b"DATA", &[1]), tes4),
            grup_cell(cell_id, 6, &grup_cell(cell_id, 9, &cell_refs, tes4), tes4),
        ]
        .concat();
        bytes.extend(grup_top(b"CELL", &cell_data, tes4));
        Plugin::parse(&bytes, if tes4 { "RollTes4.esm" } else { "RollFnv.esm" }.into()).unwrap()
    };

    // 1. TES4: each-roll LVLI returning two rows for the same scripted base.
    let tes4_plugin = build_plugin(true);
    let mut script = ScriptState::over_plugins(&[tes4_plugin]);
    let rt = script.rt.as_mut().unwrap();
    let p = FormId::PLAYER_REF;
    let qk = InstKey::Quest { quest: FormId(qust_id) };
    let held = InstKey::Item { holder: p, item: FormId(item_id) };
    let chest = FormId(chest_ref);
    rt.game.start_quest(FormId(qust_id));

    // Empty inventory: AddItem LVLI 2 -> 2 rows of (item_id, 1) -> distinct slots 0 and 1!
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{lvli_id:08X} 2")).unwrap();
    });
    assert_eq!(rt.game.world.item_count(p, FormId(item_id)).unwrap(), 2);
    assert_eq!(rt.game.var(qk, 1), Value::Num(2.0), "two resolved rows must fire OnAdd twice");
    assert_eq!(rt.game.instances[&held].vars.get(&1), Some(&Value::Num(1.0)));
    assert_eq!(rt.game.instances[&held].vars.get(&2), Some(&Value::Num(1.0)));
    assert_eq!(rt.game.instances[&held].item_locals[&1].get(&1), Some(&Value::Num(1.0)));
    assert_eq!(rt.game.instances[&held].item_locals[&1].get(&2), Some(&Value::Num(2.0)));

    // Drop both copies and pick them back up -> zero duplicate OnAdd!
    let dropped_two: Vec<FormId> = rt.player_action(|g| {
        let before: BTreeSet<FormId> = g.world.created().map(|(id, _)| id).collect();
        g.drop_inventory_stack(p, FormId(item_id), 2).unwrap();
        g.world
            .created()
            .map(|(id, _)| id)
            .filter(|id| !before.contains(id))
            .collect()
    });
    assert!(!dropped_two.is_empty());
    rt.player_action(|g| {
        for r in &dropped_two {
            g.activate(p, *r, ActMode::Hand).unwrap();
        }
    });
    assert_eq!(
        rt.game.var(qk, 1),
        Value::Num(2.0),
        "dropping and picking up both multi-row copies must NOT re-fire OnAdd"
    );
    assert_eq!(rt.game.world.item_count(p, FormId(item_id)).unwrap(), 2);

    // Pre-existing stock (2 copies) + another each-roll LVLI 2 -> 4 distinct serials across slots 0..4!
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{lvli_id:08X} 2")).unwrap();
    });
    assert_eq!(rt.game.world.item_count(p, FormId(item_id)).unwrap(), 4);
    assert_eq!(rt.game.var(qk, 1), Value::Num(4.0));
    let collect_serials = |g: &Game<'_>, holder: FormId| -> Vec<f64> {
        let k = InstKey::Item { holder, item: FormId(item_id) };
        let inst = &g.instances[&k];
        let mut out = Vec::new();
        if let Some(Value::Num(v)) = inst.vars.get(&2) {
            out.push(*v);
        }
        for vmap in inst.item_locals.values() {
            if let Some(Value::Num(v)) = vmap.get(&2) {
                out.push(*v);
            }
        }
        out
    };
    let mut serials_before = collect_serials(&rt.game, p);
    serials_before.sort_by(|a, b| a.total_cmp(b));
    assert_eq!(serials_before, vec![1.0, 2.0, 3.0, 4.0]);

    // Cold save/reload preserves all 4 distinct copy locals.
    reload(&mut rt.game);
    let mut serials_reloaded = collect_serials(&rt.game, p);
    serials_reloaded.sort_by(|a, b| a.total_cmp(b));
    assert_eq!(serials_reloaded, vec![1.0, 2.0, 3.0, 4.0]);
    assert_eq!(rt.game.var(qk, 1), Value::Num(4.0));

    // Partial container transfer (2 of 4 -> chest -> back) preserves all 4 distinct serials without re-firing OnAdd!
    rt.player_action(|g| {
        assert_eq!(g.world.transfer(p, chest, FormId(item_id), 2).unwrap(), 2);
        g.transferred_item_events(p, chest, FormId(item_id), 2);
    });
    assert_eq!(collect_serials(&rt.game, p).len(), 2);
    assert_eq!(collect_serials(&rt.game, chest).len(), 2);
    rt.player_action(|g| {
        assert_eq!(g.world.transfer(chest, p, FormId(item_id), 2).unwrap(), 2);
        g.transferred_item_events(chest, p, FormId(item_id), 2);
    });
    let mut serials_after_xfer = collect_serials(&rt.game, p);
    serials_after_xfer.sort_by(|a, b| a.total_cmp(b));
    assert_eq!(serials_after_xfer, vec![1.0, 2.0, 3.0, 4.0]);
    assert_eq!(rt.game.var(qk, 1), Value::Num(4.0));

    // Drop all 4 and pick them back up -> still 4!
    let dropped_four: Vec<FormId> = rt.player_action(|g| {
        let before: BTreeSet<FormId> = g.world.created().map(|(id, _)| id).collect();
        g.drop_inventory_stack(p, FormId(item_id), 4).unwrap();
        g.world
            .created()
            .map(|(id, _)| id)
            .filter(|id| !before.contains(id))
            .collect()
    });
    rt.player_action(|g| {
        for r in &dropped_four {
            g.activate(p, *r, ActMode::Hand).unwrap();
        }
    });
    assert_eq!(rt.game.var(qk, 1), Value::Num(4.0));
    let mut serials_final = collect_serials(&rt.game, p);
    serials_final.sort_by(|a, b| a.total_cmp(b));
    assert_eq!(serials_final, vec![1.0, 2.0, 3.0, 4.0]);

    // 2. Fallout/TTW control: each-roll LVLI preserves exact FNV event order & single-instance OnAdd.
    let fnv_plugin = build_plugin(false);
    let mut fnv_script = ScriptState::over_plugins(&[fnv_plugin]);
    let g = &mut fnv_script.rt.as_mut().unwrap().game;
    assert!(!g.is_oblivion());
    g.start_quest(FormId(qust_id));
    g.events.clear();
    fnv_game::runner::call_value(g, &format!("player.AddItem 0x{lvli_id:08X} 2")).unwrap();
    let added_events = g
        .events
        .iter()
        .filter(|e| matches!(e.kind, fnv_game::trace::EventKind::ItemAdded { item, .. } if item == FormId(item_id)))
        .count();
    assert_eq!(added_events, 2, "FNV each-roll must emit one ItemAdded per resolved row");
    assert_eq!(g.var(qk, 1), Value::Num(1.0), "FNV must keep single-instance OnAdd");
    assert!(g.instances[&held].item_locals.is_empty());
}

#[test]
fn t137a_c2_h2_dropme_and_removeme_dest_preserve_distinct_copy_identities() {
    let base: u32 = 0x0000_C200;
    let (q_scpt, qust_id, dual_scpt, dual_id) = (base, base + 1, base + 2, base + 3);
    let (move_scpt, move_id, vault_base, vault_ref, cell_id) =
        (base + 4, base + 5, base + 6, base + 7, base + 8);

    let q_env = MapEnv::new();
    let q_src = "scn IdQuestScr\nshort next_id\nshort mode_drop\nshort mode_move\n";

    let mut item_env = MapEnv::new();
    item_env.add_form("IdQuest", qust_id, *b"QUST");
    item_env.add_form("VaultRef", vault_ref, *b"REFR");
    item_env.add_vars(
        qust_id,
        vec![
            VarDecl { name: "next_id".into(), index: 1, ty: VarType::Int },
            VarDecl { name: "mode_drop".into(), index: 2, ty: VarType::Int },
            VarDecl { name: "mode_move".into(), index: 3, ty: VarType::Int },
        ],
    );
    item_env.add_ref(qust_id);
    item_env.add_ref(vault_ref);

    let dual_src = concat!(
        "scn DualModeScr\n",
        "short serial\n",
        "begin OnAdd player\n",
        "if serial == 0\n",
        "set IdQuest.next_id to IdQuest.next_id + 1\n",
        "set serial to IdQuest.next_id\n",
        "endif\n",
        "if IdQuest.mode_drop == 1\n",
        "if serial == 4\n",
        "DropMe\n",
        "endif\n",
        "endif\n",
        "if IdQuest.mode_drop == 2\n",
        "if serial == 5\n",
        "DropMe\n",
        "endif\n",
        "endif\n",
        "end\n",
        "begin GameMode\n",
        "if IdQuest.mode_drop == 3\n",
        "set IdQuest.mode_drop to 0\n",
        "DropMe\n",
        "endif\n",
        "if IdQuest.mode_move == 1\n",
        "set IdQuest.mode_move to 0\n",
        "RemoveMe VaultRef\n",
        "endif\n",
        "end\n",
    );

    let move_src = concat!(
        "scn MoveModeScr\n",
        "short serial\n",
        "begin OnAdd player\n",
        "if serial == 0\n",
        "set IdQuest.next_id to IdQuest.next_id + 1\n",
        "set serial to IdQuest.next_id\n",
        "endif\n",
        "if IdQuest.mode_move == 2\n",
        "RemoveMe VaultRef\n",
        "endif\n",
        "end\n",
    );

    let mut bytes = header(true, &[]);
    bytes.extend(grup_top(
        b"NPC_",
        &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Bearer\0"), true),
        true,
    ));
    let scpts = [
        compile_scpt(
            q_scpt,
            "IdQuestScr",
            q_src,
            &[("next_id", 1), ("mode_drop", 1), ("mode_move", 1)],
            &q_env,
            true,
        ),
        compile_scpt(dual_scpt, "DualModeScr", dual_src, &[("serial", 1)], &item_env, true),
        compile_scpt(move_scpt, "MoveModeScr", move_src, &[("serial", 1)], &item_env, true),
    ]
    .concat();
    bytes.extend(grup_top(b"SCPT", &scpts, true));
    let mut q_body = sub(b"EDID", b"IdQuest\0");
    q_body.extend(sub(b"SCRI", &q_scpt.to_le_bytes()));
    q_body.extend(sub(b"DATA", &[1u8, 0]));
    bytes.extend(grup_top(b"QUST", &rec(b"QUST", qust_id, &q_body, true), true));
    let miscs = [
        misc_rec(dual_id, "DualToken", "Dual Token", 0.2, Some(dual_scpt), true),
        misc_rec(move_id, "MoveToken", "Move Token", 0.2, Some(move_scpt), true),
    ]
    .concat();
    bytes.extend(grup_top(b"MISC", &miscs, true));
    bytes.extend(grup_top(
        b"CONT",
        &rec(b"CONT", vault_base, &sub(b"FULL", b"Vault\0"), true),
        true,
    ));
    let vault_ref_rec = rec(
        b"REFR",
        vault_ref,
        &[sub(b"NAME", &vault_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
        true,
    );
    let cell_data = [
        rec(b"CELL", cell_id, &sub(b"DATA", &[1]), true),
        grup_cell(cell_id, 6, &grup_cell(cell_id, 9, &vault_ref_rec, true), true),
    ]
    .concat();
    bytes.extend(grup_top(b"CELL", &cell_data, true));

    let plugin = Plugin::parse(&bytes, "DropMoveId.esm".into()).unwrap();
    let mut script = ScriptState::over_plugins(&[plugin]);
    let rt = script.rt.as_mut().unwrap();
    let p = FormId::PLAYER_REF;
    let vault = FormId(vault_ref);
    let qk = InstKey::Quest { quest: FormId(qust_id) };
    let dual_key = InstKey::Item { holder: p, item: FormId(dual_id) };
    rt.game.start_quest(FormId(qust_id));

    // 1. GameMode DropMe on two distinct copies [A=1, B=2]: must produce ref(A=1) + inv(B=2), NOT A,A!
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{dual_id:08X} 2")).unwrap();
    });
    assert_eq!(rt.game.instances[&dual_key].vars.get(&1), Some(&Value::Num(1.0)));
    assert_eq!(rt.game.instances[&dual_key].item_locals[&1].get(&1), Some(&Value::Num(2.0)));

    let ref_a = rt.player_action(|g| {
        let before: BTreeSet<FormId> = g.world.created().map(|(id, _)| id).collect();
        g.instances.get_mut(&qk).unwrap().vars.insert(2, Value::Num(3.0)); // mode_drop = 3 -> GameMode DropMe
        g.tick();
        g.world
            .created()
            .map(|(id, _)| id)
            .find(|id| !before.contains(id))
            .expect("GameMode DropMe must drop copy A")
    });
    assert_eq!(rt.game.world.item_count(p, FormId(dual_id)).unwrap(), 1);
    assert_eq!(
        rt.game.instances[&InstKey::Ref { reference: ref_a }].vars.get(&1),
        Some(&Value::Num(1.0)),
        "dropped ref must carry copy A's serial (1)"
    );
    assert_eq!(
        rt.game.instances[&dual_key].vars.get(&1),
        Some(&Value::Num(2.0)),
        "remaining inventory must compact copy B's serial (2) into vars, NOT keep A"
    );
    assert!(rt.game.instances[&dual_key].item_locals.is_empty());

    // Round-trip remaining copy B via GameMode DropMe too, then pick up B and A separately!
    let ref_b = rt.player_action(|g| {
        let before: BTreeSet<FormId> = g.world.created().map(|(id, _)| id).collect();
        g.instances.get_mut(&qk).unwrap().vars.insert(2, Value::Num(3.0));
        g.tick();
        g.world
            .created()
            .map(|(id, _)| id)
            .find(|id| !before.contains(id))
            .expect("second GameMode DropMe must drop copy B")
    });
    assert_eq!(rt.game.world.item_count(p, FormId(dual_id)).unwrap(), 0);
    assert!(!rt.game.instances.contains_key(&dual_key));
    assert_eq!(
        rt.game.instances[&InstKey::Ref { reference: ref_b }].vars.get(&1),
        Some(&Value::Num(2.0))
    );
    rt.player_action(|g| {
        g.activate(p, ref_b, ActMode::Hand).unwrap();
        g.activate(p, ref_a, ActMode::Hand).unwrap();
    });
    assert_eq!(rt.game.var(qk, 1), Value::Num(2.0), "re-picking up A and B must not re-mint serials");
    assert_eq!(rt.game.instances[&dual_key].vars.get(&1), Some(&Value::Num(2.0)));
    assert_eq!(rt.game.instances[&dual_key].item_locals[&1].get(&1), Some(&Value::Num(1.0)));

    // Clear inventory for OnAdd DropMe tests (next_id is currently 2).
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.RemoveItem 0x{dual_id:08X} 2")).unwrap();
    });

    // 2. OnAdd DropMe on LATER copy (slot 1, serial=4) while slot 0 holds copy serial=3.
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{dual_id:08X} 1")).unwrap();
    });
    assert_eq!(rt.game.instances[&dual_key].vars.get(&1), Some(&Value::Num(3.0)));
    let ref_4 = rt.player_action(|g| {
        let before: BTreeSet<FormId> = g.world.created().map(|(id, _)| id).collect();
        g.instances.get_mut(&qk).unwrap().vars.insert(2, Value::Num(1.0)); // mode_drop = 1 -> serial==4 calls DropMe in OnAdd
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{dual_id:08X} 1")).unwrap();
        g.instances.get_mut(&qk).unwrap().vars.insert(2, Value::Num(0.0));
        g.world
            .created()
            .map(|(id, _)| id)
            .find(|id| !before.contains(id))
            .expect("OnAdd DropMe on slot 1 must create world ref")
    });
    assert_eq!(rt.game.world.item_count(p, FormId(dual_id)).unwrap(), 1);
    assert_eq!(rt.game.instances[&dual_key].vars.get(&1), Some(&Value::Num(3.0)));
    assert_eq!(rt.game.instances[&InstKey::Ref { reference: ref_4 }].vars.get(&1), Some(&Value::Num(4.0)));
    rt.player_action(|g| {
        g.activate(p, ref_4, ActMode::Hand).unwrap();
    });
    assert_eq!(rt.game.var(qk, 1), Value::Num(4.0));
    assert_eq!(rt.game.instances[&dual_key].vars.get(&1), Some(&Value::Num(3.0)));
    assert_eq!(rt.game.instances[&dual_key].item_locals[&1].get(&1), Some(&Value::Num(4.0)));

    // 3. OnAdd DropMe on FIRST copy (slot 0, serial=5) of a 2-copy batch (AddItem 2 -> serials 5, 6).
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.RemoveItem 0x{dual_id:08X} 2")).unwrap();
    });
    let ref_5 = rt.player_action(|g| {
        let before: BTreeSet<FormId> = g.world.created().map(|(id, _)| id).collect();
        g.instances.get_mut(&qk).unwrap().vars.insert(2, Value::Num(2.0)); // mode_drop = 2 -> serial==5 calls DropMe in OnAdd
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{dual_id:08X} 2")).unwrap();
        g.instances.get_mut(&qk).unwrap().vars.insert(2, Value::Num(0.0));
        g.world
            .created()
            .map(|(id, _)| id)
            .find(|id| !before.contains(id))
            .expect("OnAdd DropMe on slot 0 must create world ref")
    });
    assert_eq!(rt.game.world.item_count(p, FormId(dual_id)).unwrap(), 1);
    assert_eq!(rt.game.instances[&InstKey::Ref { reference: ref_5 }].vars.get(&1), Some(&Value::Num(5.0)));
    assert_eq!(rt.game.instances[&dual_key].vars.get(&1), Some(&Value::Num(6.0)));

    // 4. GameMode RemoveMe <dest> on [6, 7]: must move copy 6 to VaultRef and compact copy 7 into player vars!
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{dual_id:08X} 1")).unwrap();
        g.instances.get_mut(&qk).unwrap().vars.insert(3, Value::Num(1.0)); // mode_move = 1 -> GameMode RemoveMe VaultRef
        g.tick();
    });
    let vault_dual_key = InstKey::Item { holder: vault, item: FormId(dual_id) };
    assert_eq!(rt.game.world.item_count(p, FormId(dual_id)).unwrap(), 1);
    assert_eq!(rt.game.world.item_count(vault, FormId(dual_id)).unwrap(), 1);
    assert_eq!(
        rt.game.instances[&vault_dual_key].vars.get(&1),
        Some(&Value::Num(6.0)),
        "RemoveMe <dest> must carry extracted copy A (serial 6) to recipient"
    );
    assert_eq!(
        rt.game.instances[&dual_key].vars.get(&1),
        Some(&Value::Num(7.0)),
        "RemoveMe <dest> must compact survivor copy B (serial 7) into player vars"
    );
    // Transfer copy 6 back from VaultRef to player -> must NOT mint a new serial!
    rt.player_action(|g| {
        assert_eq!(g.world.transfer(vault, p, FormId(dual_id), 1).unwrap(), 1);
        g.transferred_item_events(vault, p, FormId(dual_id), 1);
    });
    assert_eq!(rt.game.var(qk, 1), Value::Num(7.0));
    assert_eq!(rt.game.instances[&dual_key].vars.get(&1), Some(&Value::Num(7.0)));
    assert_eq!(rt.game.instances[&dual_key].item_locals[&1].get(&1), Some(&Value::Num(6.0)));

    // 5. OnAdd RemoveMe <dest> on slot 1 (serial=9) while slot 0 holds serial=8.
    let move_player_key = InstKey::Item { holder: p, item: FormId(move_id) };
    let move_vault_key = InstKey::Item { holder: vault, item: FormId(move_id) };
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{move_id:08X} 1")).unwrap();
        g.instances.get_mut(&qk).unwrap().vars.insert(3, Value::Num(2.0)); // mode_move = 2 -> OnAdd RemoveMe VaultRef
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{move_id:08X} 1")).unwrap();
        g.instances.get_mut(&qk).unwrap().vars.insert(3, Value::Num(0.0));
    });
    assert_eq!(rt.game.world.item_count(p, FormId(move_id)).unwrap(), 1);
    assert_eq!(rt.game.world.item_count(vault, FormId(move_id)).unwrap(), 1);
    assert_eq!(rt.game.instances[&move_player_key].vars.get(&1), Some(&Value::Num(8.0)));
    assert_eq!(rt.game.instances[&move_vault_key].vars.get(&1), Some(&Value::Num(9.0)));
}

#[test]
fn t137a_c2_h3_unscripted_huge_stack_zero_alloc_and_saturated_scripted_delta() {
    let base: u32 = 0x0000_C300;
    let (q_scpt, qust_id, sat_scpt, passive_scpt) = (base, base + 1, base + 2, base + 3);
    let (plain_id, sat_id, passive_id, normal_id) = (base + 4, base + 5, base + 6, base + 7);

    let q_env = MapEnv::new();
    let q_src = "scn SatQuestScr\nshort add_count\n";

    let mut item_env = MapEnv::new();
    item_env.add_form("SatQuest", qust_id, *b"QUST");
    item_env.add_vars(
        qust_id,
        vec![VarDecl { name: "add_count".into(), index: 1, ty: VarType::Int }],
    );
    item_env.add_ref(qust_id);
    let sat_src = concat!(
        "scn SatTokenScr\n",
        "short seen\n",
        "begin OnAdd player\n",
        "if seen == 0\n",
        "set seen to 1\n",
        "set SatQuest.add_count to SatQuest.add_count + 1\n",
        "endif\n",
        "end\n",
    );
    let passive_src = "scn PassiveScr\nshort idle\nbegin GameMode\nset idle to 1\nend\n";

    let build_plugin = |tes4: bool| -> Plugin {
        let mut bytes = header(tes4, &[]);
        bytes.extend(grup_top(
            b"NPC_",
            &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Hoarder\0"), tes4),
            tes4,
        ));
        let scpts = [
            compile_scpt(q_scpt, "SatQuestScr", q_src, &[("add_count", 1)], &q_env, tes4),
            compile_scpt(sat_scpt, "SatTokenScr", sat_src, &[("seen", 1)], &item_env, tes4),
            compile_scpt(passive_scpt, "PassiveScr", passive_src, &[("idle", 1)], &q_env, tes4),
        ]
        .concat();
        bytes.extend(grup_top(b"SCPT", &scpts, tes4));
        let mut q_body = sub(b"EDID", b"SatQuest\0");
        q_body.extend(sub(b"SCRI", &q_scpt.to_le_bytes()));
        q_body.extend(sub(b"DATA", &[1u8, 0]));
        bytes.extend(grup_top(b"QUST", &rec(b"QUST", qust_id, &q_body, tes4), tes4));
        let miscs = [
            misc_rec(plain_id, "PlainCoin", "Plain Coin", 0.0, None, tes4),
            misc_rec(sat_id, "SatToken", "Sat Token", 0.0, Some(sat_scpt), tes4),
            misc_rec(passive_id, "PassiveGem", "Passive Gem", 0.0, Some(passive_scpt), tes4),
            misc_rec(normal_id, "NormalToken", "Normal Token", 0.0, Some(sat_scpt), tes4),
        ]
        .concat();
        bytes.extend(grup_top(b"MISC", &miscs, tes4));
        Plugin::parse(&bytes, if tes4 { "SatTes4.esm" } else { "SatFnv.esm" }.into()).unwrap()
    };

    // 1. TES4: Huge unscripted AddItem/RemoveItem (zero per-unit allocation) + saturation deltas.
    let tes4_plugin = build_plugin(true);
    let mut script = ScriptState::over_plugins(&[tes4_plugin]);
    let rt = script.rt.as_mut().unwrap();
    let p = FormId::PLAYER_REF;
    let qk = InstKey::Quest { quest: FormId(qust_id) };
    rt.game.start_quest(FormId(qust_id));

    let t0 = std::time::Instant::now();
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{plain_id:08X} 1000000000"))
            .unwrap();
    });
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(2),
        "huge unscripted AddItem must short-circuit in O(1), took {:?}",
        t0.elapsed()
    );
    assert_eq!(rt.game.world.item_count(p, FormId(plain_id)).unwrap(), 1_000_000_000);
    assert!(
        !rt.game.instances.contains_key(&InstKey::Item { holder: p, item: FormId(plain_id) }),
        "unscripted item must create zero script instances"
    );

    // Overflowing add saturates cleanly to i32::MAX and reports exact delta.
    rt.game.events.clear();
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{plain_id:08X} 1500000000"))
            .unwrap();
    });
    assert_eq!(rt.game.world.item_count(p, FormId(plain_id)).unwrap(), i32::MAX);
    assert!(rt.game.events.iter().any(|e| matches!(
        e.kind,
        fnv_game::trace::EventKind::ItemAdded { item, count, .. }
            if item == FormId(plain_id) && count == (i32::MAX - 1_000_000_000)
    )));

    // Already saturated -> AddItem emits 0 ItemAdded events.
    rt.game.events.clear();
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{plain_id:08X} 500")).unwrap();
    });
    assert_eq!(rt.game.world.item_count(p, FormId(plain_id)).unwrap(), i32::MAX);
    assert!(rt.game.events.iter().all(|e| !matches!(
        e.kind,
        fnv_game::trace::EventKind::ItemAdded { item, .. } if item == FormId(plain_id)
    )));

    // Large unscripted RemoveItem completes instantaneously too.
    let t1 = std::time::Instant::now();
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.RemoveItem 0x{plain_id:08X} 500000000"))
            .unwrap();
    });
    assert!(t1.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(rt.game.world.item_count(p, FormId(plain_id)).unwrap(), i32::MAX - 500_000_000);

    // 2. Large scripted item WITHOUT OnAdd block: short-circuits with zero per-unit allocation.
    let t2 = std::time::Instant::now();
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{passive_id:08X} 100000000"))
            .unwrap();
    });
    assert!(t2.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(rt.game.world.item_count(p, FormId(passive_id)).unwrap(), 100_000_000);
    assert!(!rt.game.instances.contains_key(&InstKey::Item { holder: p, item: FormId(passive_id) }));

    // 3. Saturated scripted stack: add 1 copy via AddItem (slot 0 seen=1, add_count=1),
    //    fill headroom up to i32::MAX - 1, then AddItem 5 -> actual delta = 1 ->
    //    OnAdd fires ONCE (add_count=2, NOT +5) and follow-up saturated AddItem 5 fires 0 times!
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{sat_id:08X} 1")).unwrap();
        g.world.add_item(p, FormId(sat_id), i32::MAX - 2).unwrap();
    });
    assert_eq!(rt.game.world.item_count(p, FormId(sat_id)).unwrap(), i32::MAX - 1);
    assert_eq!(rt.game.var(qk, 1), Value::Num(1.0));
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{sat_id:08X} 5")).unwrap();
    });
    assert_eq!(rt.game.world.item_count(p, FormId(sat_id)).unwrap(), i32::MAX);
    assert_eq!(
        rt.game.var(qk, 1),
        Value::Num(2.0),
        "saturated scripted AddItem 5 with headroom 1 must fire OnAdd exactly once"
    );
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{sat_id:08X} 5")).unwrap();
    });
    assert_eq!(
        rt.game.var(qk, 1),
        Value::Num(2.0),
        "fully saturated scripted AddItem must fire 0 OnAdd events and never re-fire existing copies"
    );

    // 4. Normal scripted stack still runs OnAdd once per added copy (3 copies -> +3 -> total 5).
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{normal_id:08X} 3")).unwrap();
    });
    assert_eq!(rt.game.var(qk, 1), Value::Num(5.0));

    // 5. Fallout/TTW saturation control stays intact and separate.
    let fnv_plugin = build_plugin(false);
    let mut fnv_script = ScriptState::over_plugins(&[fnv_plugin]);
    let g = &mut fnv_script.rt.as_mut().unwrap().game;
    assert!(!g.is_oblivion());
    fnv_game::runner::call_value(g, &format!("player.AddItem 0x{plain_id:08X} 1000000000")).unwrap();
    fnv_game::runner::call_value(g, &format!("player.AddItem 0x{plain_id:08X} 1500000000")).unwrap();
    assert_eq!(g.world.item_count(p, FormId(plain_id)).unwrap(), i32::MAX);
}


// ===========================================================================
// Cycle-3 Regressions: Saturated Transfer & Saturated World Pickup Conservation
// ===========================================================================

#[test]
fn t137a_c3_saturated_transfer_and_world_pickup_conservation() {
    let base: u32 = 0x0000_C400;
    let (q_scpt, qust_id, tok_scpt, tok_id) = (base, base + 1, base + 2, base + 3);
    let (src_base, src_ref, dst_base, dst_ref, cell_id) =
        (base + 4, base + 5, base + 6, base + 7, base + 8);

    let q_env = MapEnv::new();
    let q_src = "scn ConsQuestScr\nshort add_count\nshort next_serial\n";

    let mut item_env = MapEnv::new();
    item_env.add_form("ConsQuest", qust_id, *b"QUST");
    item_env.add_vars(
        qust_id,
        vec![
            VarDecl { name: "add_count".into(), index: 1, ty: VarType::Int },
            VarDecl { name: "next_serial".into(), index: 2, ty: VarType::Int },
        ],
    );
    item_env.add_ref(qust_id);
    let tok_src = concat!(
        "scn ConsTokScr\n",
        "short seen\n",
        "short serial\n",
        "begin OnAdd\n",
        "if seen == 0\n",
        "set seen to 1\n",
        "set ConsQuest.next_serial to ConsQuest.next_serial + 1\n",
        "set serial to ConsQuest.next_serial\n",
        "set ConsQuest.add_count to ConsQuest.add_count + 1\n",
        "endif\n",
        "end\n",
    );

    let mut bytes = header(true, &[]);
    bytes.extend(grup_top(
        b"NPC_",
        &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Keeper\0"), true),
        true,
    ));
    let scpts = [
        compile_scpt(
            q_scpt,
            "ConsQuestScr",
            q_src,
            &[("add_count", 1), ("next_serial", 1)],
            &q_env,
            true,
        ),
        compile_scpt(
            tok_scpt,
            "ConsTokScr",
            tok_src,
            &[("seen", 1), ("serial", 1)],
            &item_env,
            true,
        ),
    ]
    .concat();
    bytes.extend(grup_top(b"SCPT", &scpts, true));
    let mut q_body = sub(b"EDID", b"ConsQuest\0");
    q_body.extend(sub(b"SCRI", &q_scpt.to_le_bytes()));
    q_body.extend(sub(b"DATA", &[1u8, 0]));
    bytes.extend(grup_top(b"QUST", &rec(b"QUST", qust_id, &q_body, true), true));
    bytes.extend(grup_top(
        b"MISC",
        &misc_rec(tok_id, "ConsTok", "Cons Token", 0.0, Some(tok_scpt), true),
        true,
    ));
    let conts = [
        rec(b"CONT", src_base, &sub(b"FULL", b"SrcChest\0"), true),
        rec(b"CONT", dst_base, &sub(b"FULL", b"DstChest\0"), true),
    ]
    .concat();
    bytes.extend(grup_top(b"CONT", &conts, true));
    let refs = [
        rec(
            b"REFR",
            src_ref,
            &[sub(b"NAME", &src_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            true,
        ),
        rec(
            b"REFR",
            dst_ref,
            &[sub(b"NAME", &dst_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            true,
        ),
    ]
    .concat();
    let cell_data = [
        rec(b"CELL", cell_id, &sub(b"DATA", &[1]), true),
        grup_cell(cell_id, 6, &grup_cell(cell_id, 9, &refs, true), true),
    ]
    .concat();
    bytes.extend(grup_top(b"CELL", &cell_data, true));

    let plugin = Plugin::parse(&bytes, "ConsTes4.esm".into()).unwrap();
    let mut script = ScriptState::over_plugins(&[plugin]);
    let rt = script.rt.as_mut().unwrap();
    let p = FormId::PLAYER_REF;
    let src = FormId(src_ref);
    let dst = FormId(dst_ref);
    let tok = FormId(tok_id);
    let qk = InstKey::Quest { quest: FormId(qust_id) };
    let src_key = InstKey::Item { holder: src, item: tok };
    let dst_key = InstKey::Item { holder: dst, item: tok };
    rt.game.start_quest(FormId(qust_id));

    // Seed src with 2 distinct scripted copies: slot 0 = serial 1 (A), slot 1 = serial 2 (B).
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("0x{src_ref:08X}.AddItem 0x{tok_id:08X} 2"))
            .unwrap();
    });
    assert_eq!(rt.game.var(qk, 1), Value::Num(2.0));
    assert_eq!(rt.game.instances[&src_key].vars.get(&2), Some(&Value::Num(1.0)));
    assert_eq!(rt.game.instances[&src_key].item_locals[&1].get(&2), Some(&Value::Num(2.0)));

    // 1a. Partial saturation transfer_at (2 requested -> 1 free slot in dst):
    //     1 copy (B, serial 2) moves to dst, 1 copy (A, serial 1) stays intact in src!
    rt.player_action(|g| {
        g.world.add_item(dst, tok, i32::MAX - 1).unwrap();
        let moved = g.world.transfer(src, dst, tok, 2).unwrap();
        assert_eq!(moved, 1, "partial saturation must transfer only 1 copy");
        g.transferred_item_events(src, dst, tok, moved);
    });
    assert_eq!(rt.game.world.item_count(src, tok).unwrap(), 1);
    assert_eq!(rt.game.world.item_count(dst, tok).unwrap(), i32::MAX);
    assert_eq!(
        rt.game.instances[&src_key].vars.get(&2),
        Some(&Value::Num(1.0)),
        "rejected copy A must stay intact in src with its locals"
    );
    assert_eq!(
        rt.game.instances[&dst_key].item_locals[&(i32::MAX - 1)].get(&2),
        Some(&Value::Num(2.0)),
        "accepted copy B must arrive in dst with its locals"
    );
    assert_eq!(rt.game.var(qk, 1), Value::Num(2.0), "already-seen copy must not re-increment OnAdd");

    // 1b. Full saturation transfer_at, transfer_exact, AND transfer_all_owned (0 free slots):
    //     0 removed from src, copy A & locals untouched, 0 OnAdd fired!
    rt.player_action(|g| {
        assert_eq!(g.world.transfer(src, dst, tok, 1).unwrap(), 0);
        assert_eq!(
            g.world.transfer_exact(src, dst, tok, 1, fnv_sim::inventory::Extra::default()).unwrap(),
            0
        );
        let moved_all = g.world.transfer_all_owned(src, dst, true).unwrap();
        assert!(moved_all.is_empty(), "transfer_all_owned to full dst must return empty");
    });
    assert_eq!(rt.game.world.item_count(src, tok).unwrap(), 1);
    assert_eq!(rt.game.instances[&src_key].vars.get(&2), Some(&Value::Num(1.0)));
    assert_eq!(rt.game.var(qk, 1), Value::Num(2.0));

    // 1c. Partial saturation transfer_all_owned (RemoveAllItems <dest>):
    //     free 1 slot in dst, add 1 more copy to src (so src has 2: serial 1 & serial 3),
    //     RemoveAllItems dst -> moves 1 copy (serial 3) to dst, leaves 1 copy (serial 1) in src!
    rt.player_action(|g| {
        g.world.remove_item(dst, tok, 1).unwrap();
        g.pop_item_locals(dst, tok, 1, i32::MAX - 1);
        fnv_game::runner::call_value(g, &format!("0x{src_ref:08X}.AddItem 0x{tok_id:08X} 1"))
            .unwrap();
    });
    assert_eq!(rt.game.world.item_count(src, tok).unwrap(), 2);
    assert_eq!(rt.game.var(qk, 1), Value::Num(3.0));
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("0x{src_ref:08X}.RemoveAllItems 0x{dst_ref:08X}"))
            .unwrap();
    });
    assert_eq!(rt.game.world.item_count(src, tok).unwrap(), 1);
    assert_eq!(rt.game.world.item_count(dst, tok).unwrap(), i32::MAX);
    assert_eq!(rt.game.instances[&src_key].vars.get(&2), Some(&Value::Num(1.0)));
    assert_eq!(
        rt.game.instances[&dst_key].item_locals[&(i32::MAX - 1)].get(&2),
        Some(&Value::Num(3.0))
    );
    assert_eq!(rt.game.var(qk, 1), Value::Num(3.0));

    // 2. Saturated world pickup (full saturation added == 0 AND partial pickup added < ref_count):
    //    Give player 2 distinct copies (serial 4 & 5) and drop them as ONE stacked world ref of count 2.
    let world_stack = rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{tok_id:08X} 2")).unwrap();
        let before: BTreeSet<FormId> = g.world.created().map(|(id, _)| id).collect();
        g.drop_inventory_stack(p, tok, 2).unwrap();
        let created: Vec<FormId> = g
            .world
            .created()
            .map(|(id, _)| id)
            .filter(|id| !before.contains(id))
            .collect();
        assert_eq!(created.len(), 1);
        created[0]
    });
    let w_key = InstKey::Ref { reference: world_stack };
    assert_eq!(rt.game.var(qk, 1), Value::Num(5.0));
    assert_eq!(rt.game.world.peek(world_stack).unwrap().count, 2);
    // Drop popped LIFO: slot 0 = serial 5, slot 1 = serial 4.
    assert_eq!(rt.game.instances[&w_key].vars.get(&2), Some(&Value::Num(5.0)));
    assert_eq!(rt.game.instances[&w_key].item_locals[&1].get(&2), Some(&Value::Num(4.0)));

    // 2a. Full saturation (headroom == 0): pickup adds 0, world ref stays alive with count 2 & locals!
    rt.player_action(|g| {
        g.world.add_item(p, tok, i32::MAX).unwrap();
        g.events.clear();
        g.activate(p, world_stack, ActMode::Hand).unwrap();
    });
    assert!(!rt.game.world.peek(world_stack).unwrap().deleted(), "saturated pickup must NOT delete world ref");
    assert_eq!(rt.game.world.peek(world_stack).unwrap().count, 2);
    assert_eq!(rt.game.instances[&w_key].vars.get(&2), Some(&Value::Num(5.0)));
    assert_eq!(rt.game.instances[&w_key].item_locals[&1].get(&2), Some(&Value::Num(4.0)));
    assert_eq!(rt.game.var(qk, 1), Value::Num(5.0));

    // 2b. Partial saturation (headroom == 1): pickup takes 1 copy (serial 4) into player,
    //     world ref stays alive with count 1 and preserves remaining copy (serial 5)!
    rt.player_action(|g| {
        g.world.remove_item(p, tok, 1).unwrap();
        g.activate(p, world_stack, ActMode::Hand).unwrap();
    });
    assert_eq!(rt.game.world.item_count(p, tok).unwrap(), i32::MAX);
    assert!(!rt.game.world.peek(world_stack).unwrap().deleted(), "partial pickup must NOT delete remaining world copy");
    assert_eq!(rt.game.world.peek(world_stack).unwrap().count, 1);
    assert_eq!(
        rt.game.instances[&w_key].vars.get(&2),
        Some(&Value::Num(5.0)),
        "remaining world copy must preserve its locals"
    );
    assert!(rt.game.instances[&w_key].item_locals.is_empty());
    let p_key = InstKey::Item { holder: p, item: tok };
    assert_eq!(
        rt.game.instances[&p_key].item_locals[&(i32::MAX - 1)].get(&2),
        Some(&Value::Num(4.0)),
        "partially picked-up copy must arrive with its locals"
    );
    assert_eq!(rt.game.var(qk, 1), Value::Num(5.0));

    // 2c. Free 1 slot and pick up the final remaining world copy (serial 5) -> ref deletes cleanly,
    //     serial 5 arrives intact, zero spurious OnAdd!
    rt.player_action(|g| {
        g.world.remove_item(p, tok, 1).unwrap();
        g.pop_item_locals(p, tok, 1, i32::MAX - 1);
        g.activate(p, world_stack, ActMode::Hand).unwrap();
    });
    assert!(rt.game.world.peek(world_stack).unwrap().deleted());
    assert!(!rt.game.instances.contains_key(&w_key));
    assert_eq!(
        rt.game.instances[&p_key].item_locals[&(i32::MAX - 1)].get(&2),
        Some(&Value::Num(5.0))
    );
    assert_eq!(rt.game.var(qk, 1), Value::Num(5.0));
}


// ===========================================================================
// Cycle-4 Regressions: Saturated RemoveMe <dest> & Partial Weapon XAMT/XAMC
// ===========================================================================

#[test]
fn t137a_c4_saturated_removeme_dest_and_partial_weapon_ammo_once() {
    // 1. TES4: Saturated RemoveMe <dest> preserves source copy, locals, and fires 0 OnAdd.
    let base: u32 = 0x0000_C500;
    let (q_scpt, qust_id, tok_scpt, tok_id) = (base, base + 1, base + 2, base + 3);
    let (vault_base, vault_ref, cell_id) = (base + 4, base + 5, base + 6);

    let q_env = MapEnv::new();
    let q_src = "scn RmSatQuestScr\nshort next_serial\nshort do_move\n";

    let mut item_env = MapEnv::new();
    item_env.add_form("RmSatQuest", qust_id, *b"QUST");
    item_env.add_form("SatVaultRef", vault_ref, *b"REFR");
    item_env.add_vars(
        qust_id,
        vec![
            VarDecl { name: "next_serial".into(), index: 1, ty: VarType::Int },
            VarDecl { name: "do_move".into(), index: 2, ty: VarType::Int },
        ],
    );
    item_env.add_ref(qust_id);
    item_env.add_ref(vault_ref);
    let tok_src = concat!(
        "scn RmSatTokScr\n",
        "short serial\n",
        "begin OnAdd player\n",
        "if serial == 0\n",
        "set RmSatQuest.next_serial to RmSatQuest.next_serial + 1\n",
        "set serial to RmSatQuest.next_serial\n",
        "endif\n",
        "end\n",
        "begin GameMode\n",
        "if RmSatQuest.do_move == 1\n",
        "set RmSatQuest.do_move to 0\n",
        "RemoveMe SatVaultRef\n",
        "endif\n",
        "end\n",
    );

    let mut tes4_bytes = header(true, &[]);
    tes4_bytes.extend(grup_top(
        b"NPC_",
        &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Mover\0"), true),
        true,
    ));
    let scpts = [
        compile_scpt(
            q_scpt,
            "RmSatQuestScr",
            q_src,
            &[("next_serial", 1), ("do_move", 1)],
            &q_env,
            true,
        ),
        compile_scpt(tok_scpt, "RmSatTokScr", tok_src, &[("serial", 1)], &item_env, true),
    ]
    .concat();
    tes4_bytes.extend(grup_top(b"SCPT", &scpts, true));
    let mut q_body = sub(b"EDID", b"RmSatQuest\0");
    q_body.extend(sub(b"SCRI", &q_scpt.to_le_bytes()));
    q_body.extend(sub(b"DATA", &[1u8, 0]));
    tes4_bytes.extend(grup_top(b"QUST", &rec(b"QUST", qust_id, &q_body, true), true));
    tes4_bytes.extend(grup_top(
        b"MISC",
        &misc_rec(tok_id, "RmSatTok", "RmSat Token", 0.0, Some(tok_scpt), true),
        true,
    ));
    tes4_bytes.extend(grup_top(
        b"CONT",
        &rec(b"CONT", vault_base, &sub(b"FULL", b"SatVault\0"), true),
        true,
    ));
    let vault_ref_rec = rec(
        b"REFR",
        vault_ref,
        &[sub(b"NAME", &vault_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
        true,
    );
    let cell_data = [
        rec(b"CELL", cell_id, &sub(b"DATA", &[1]), true),
        grup_cell(cell_id, 6, &grup_cell(cell_id, 9, &vault_ref_rec, true), true),
    ]
    .concat();
    tes4_bytes.extend(grup_top(b"CELL", &cell_data, true));

    let tes4_plugin = Plugin::parse(&tes4_bytes, "RmSatTes4.esm".into()).unwrap();
    let mut script = ScriptState::over_plugins(&[tes4_plugin]);
    let rt = script.rt.as_mut().unwrap();
    let p = FormId::PLAYER_REF;
    let vault = FormId(vault_ref);
    let tok = FormId(tok_id);
    let qk = InstKey::Quest { quest: FormId(qust_id) };
    let p_key = InstKey::Item { holder: p, item: tok };
    rt.game.start_quest(FormId(qust_id));

    // Player holds [serial 1, serial 2]; vault is completely saturated at i32::MAX.
    rt.player_action(|g| {
        fnv_game::runner::call_value(g, &format!("player.AddItem 0x{tok_id:08X} 2")).unwrap();
        g.world.add_item(vault, tok, i32::MAX).unwrap();
        g.events.clear();
        g.instances.get_mut(&qk).unwrap().vars.insert(2, Value::Num(1.0)); // do_move = 1
        g.tick();
    });
    assert_eq!(
        rt.game.world.item_count(p, tok).unwrap(),
        2,
        "RemoveMe to a saturated destination must NOT destroy the source copy"
    );
    assert_eq!(rt.game.world.item_count(vault, tok).unwrap(), i32::MAX);
    assert_eq!(rt.game.instances[&p_key].vars.get(&1), Some(&Value::Num(1.0)));
    assert_eq!(rt.game.instances[&p_key].item_locals[&1].get(&1), Some(&Value::Num(2.0)));
    assert!(rt.game.events.iter().all(|e| !matches!(
        e.kind,
        fnv_game::trace::EventKind::ItemAdded { to, .. } if to == vault
    )));

    // 2. Partial placed-weapon pickup with XAMT/XAMC grants attached rounds AT MOST ONCE
    //    even across cold save/reload and final pickup.
    let w_base: u32 = 0x0000_C600;
    let (ammo_id, weap_id, weap_ref, f_cell_id) = (w_base, w_base + 1, w_base + 2, w_base + 3);
    let mut fnv_bytes = header(false, &[]);
    fnv_bytes.extend(grup_top(
        b"NPC_",
        &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Courier\0"), false),
        false,
    ));
    fnv_bytes.extend(grup_top(
        b"AMMO",
        &fnv_ammo_rec(ammo_id, "SynthShell", "Synth Shell", 0.0),
        false,
    ));
    let mut weap_body = sub(b"EDID", b"SynthRifle\0");
    weap_body.extend(sub(b"FULL", b"Synth Rifle\0"));
    weap_body.extend(sub(b"DATA", &[0u8; 15]));
    fnv_bytes.extend(grup_top(b"WEAP", &rec(b"WEAP", weap_id, &weap_body, false), false));
    let weap_ref_body = [
        sub(b"NAME", &weap_id.to_le_bytes()),
        sub(b"XCNT", &2i32.to_le_bytes()),
        sub(b"XAMT", &ammo_id.to_le_bytes()),
        sub(b"XAMC", &12i32.to_le_bytes()),
        sub(b"DATA", &[0u8; 24]),
    ]
    .concat();
    let weap_ref_rec = rec(b"REFR", weap_ref, &weap_ref_body, false);
    let f_cell_data = [
        rec(b"CELL", f_cell_id, &sub(b"DATA", &[1]), false),
        grup_cell(f_cell_id, 6, &grup_cell(f_cell_id, 9, &weap_ref_rec, false), false),
    ]
    .concat();
    fnv_bytes.extend(grup_top(b"CELL", &f_cell_data, false));

    let fnv_plugin = Plugin::parse(&fnv_bytes, "WeapAmmoOnce.esm".into()).unwrap();
    let mut fnv_script = ScriptState::over_plugins(&[fnv_plugin]);
    let g = &mut fnv_script.rt.as_mut().unwrap().game;
    let weap = FormId(weap_id);
    let ammo = FormId(ammo_id);
    let wref = FormId(weap_ref);

    // Pre-fill player with i32::MAX - 1 rifles so picking up the 2-rifle placed stack takes 1.
    g.world.add_item(p, weap, i32::MAX - 1).unwrap();
    g.activate(p, wref, ActMode::Hand).unwrap();
    assert_eq!(g.world.item_count(p, weap).unwrap(), i32::MAX);
    assert_eq!(g.world.item_count(p, ammo).unwrap(), 12, "first partial pickup grants XAMT/XAMC once");
    assert!(!g.world.peek(wref).unwrap().deleted());
    assert_eq!(g.world.peek(wref).unwrap().count, 1);

    // Cold save/reload must persist placed_ammo_taken == true on the surviving world ref.
    reload(g);
    assert!(!g.world.peek(wref).unwrap().deleted());
    assert_eq!(g.world.peek(wref).unwrap().count, 1);

    // Free 1 slot and pick up the remaining rifle -> ammo must remain 12 (NOT 24)!
    g.world.remove_item(p, weap, 1).unwrap();
    g.activate(p, wref, ActMode::Hand).unwrap();
    assert!(g.world.peek(wref).unwrap().deleted());
    assert_eq!(
        g.world.item_count(p, ammo).unwrap(),
        12,
        "final pickup after cold save/reload must NOT grant XAMT/XAMC ammo a second time"
    );
}


// ===========================================================================
// Cycle-5 Regression: Saturated BookMenu::take_open_book Refusal & Positive Control
// ===========================================================================

#[test]
fn t137a_c5_m2_saturated_take_open_book_refused_and_positive_headroom() {
    let base: u32 = 0x0000_C700;
    let (book_id, book_ref, cell_id) = (base, base + 1, base + 2);
    let mut bytes = header(true, &[]);
    bytes.extend(grup_top(
        b"NPC_",
        &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Reader\0"), true),
        true,
    ));
    let mut book_body = sub(b"EDID", b"SynthTome\0");
    book_body.extend(sub(b"FULL", b"Synth Tome\0"));
    book_body.extend(sub(b"DESC", b"A synthetic test tome.\0"));
    let mut data = Vec::with_capacity(10);
    data.push(0u8); // flags
    data.push(0xFFu8); // teaches none
    data.extend_from_slice(&10i32.to_le_bytes()); // value
    data.extend_from_slice(&1.0f32.to_le_bytes()); // weight
    book_body.extend(sub(b"DATA", &data));
    bytes.extend(grup_top(b"BOOK", &rec(b"BOOK", book_id, &book_body, true), true));
    let book_ref_rec = rec(
        b"REFR",
        book_ref,
        &[sub(b"NAME", &book_id.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
        true,
    );
    let cell_data = [
        rec(b"CELL", cell_id, &sub(b"DATA", &[1]), true),
        grup_cell(cell_id, 6, &grup_cell(cell_id, 9, &book_ref_rec, true), true),
    ]
    .concat();
    bytes.extend(grup_top(b"CELL", &cell_data, true));

    let plugin = Plugin::parse(&bytes, "BookSat.esm".into()).unwrap();
    let mut script = ScriptState::over_plugins(&[plugin]);
    let g = &mut script.rt.as_mut().unwrap().game;
    let p = FormId::PLAYER_REF;
    let book = FormId(book_id);
    let bref = FormId(book_ref);

    // 1. Saturated player stack (i32::MAX): take_open_book must return Ok(false),
    //    leave BookMenu open and keep the world book ref intact.
    g.world.add_item(p, book, i32::MAX).unwrap();
    assert!(g.show_book_menu(book, Some(bref), true));
    assert_eq!(g.take_open_book().unwrap(), false, "saturated book take must be refused");
    assert_eq!(g.menu, Some(fnv_game::game::menus::BOOK));
    assert!(!g.world.peek(bref).unwrap().deleted());
    assert_eq!(g.world.peek(bref).unwrap().count, 1);

    // 2. Positive 1-unit headroom: take_open_book succeeds, deletes world ref, closes menu.
    g.world.remove_item(p, book, 1).unwrap();
    assert_eq!(g.take_open_book().unwrap(), true, "positive 1-unit headroom book take must succeed");
    assert_eq!(g.menu, None);
    assert!(g.world.peek(bref).unwrap().deleted());
    assert_eq!(g.world.item_count(p, book).unwrap(), i32::MAX);
}

#[path = "t141d_tests.rs"]
mod t141d_tests;

#[path = "t143a_use_tests.rs"]
pub(crate) mod t143a_use_tests;
