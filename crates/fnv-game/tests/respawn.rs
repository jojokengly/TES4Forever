//! Cell resets (fnv_game::respawn, docs/spec-notes/dead-on-spawn.md §4): dead actors whose
//! base (or template, with "Base Data") has Respawn come back alive when their cell is
//! loaded again after iHoursToRespawnCell (72 h without a setting); on a synthetic plugin.

use crate::common;

use common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig};
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

/// Base Health 0 and Respawn: a corpse that comes back alive.
const RESPAWN_CORPSE: u32 = 0x830;
/// Base Health 0 without Respawn: stays a corpse.
const CORPSE: u32 = 0x831;
/// Alive, Respawn: killed, then back.
const RESPAWN_LIVING: u32 = 0x832;
/// Alive, no Respawn: killed, stays dead.
const LIVING: u32 = 0x833;
/// No Respawn of its own; its template (RESPAWN_LIVING) supplies the base data.
const FROM_TEMPLATE: u32 = 0x834;
/// Respawn of its own; its template (LIVING) supplies the base data.
const OWN_FLAG_IGNORED: u32 = 0x835;
const CELL_A: u32 = 0x200;
const CELL_B: u32 = 0x201;
const CELL_RESPAWN: u32 = 0x202;
const CELL_SAFE: u32 = 0x203;
const CELL_CONT: u32 = 0x204;
const ZONE_RESPAWN: u32 = 0x100;
const ZONE_SAFE: u32 = 0x101;
const LOOT: u32 = 0x860;
const STASH: u32 = 0x861;
const CHEST_BASE: u32 = 0x870;
const SAFE_CHEST_BASE: u32 = 0x871;
const CHEST_RESPAWN: u32 = 0x350;
const CHEST_SAFE: u32 = 0x351;
const ACTOR_SAFE: u32 = 0x352;
const CONT_CHEST_RESPAWN: u32 = 0x360;
const CONT_CHEST_SAFE: u32 = 0x361;
const MERCHANT_RESPAWN_BOX: u32 = 0x362;
const MERCHANT_SAFE_BOX: u32 = 0x363;
const MERCHANT_A: u32 = 0x364;
const MERCHANT_B: u32 = 0x365;
const BASES: [u32; 6] = [RESPAWN_CORPSE, CORPSE, RESPAWN_LIVING, LIVING, FROM_TEMPLATE, OWN_FLAG_IGNORED];
const RESPAWN: u32 = 0x8;
const BASE_DATA: u16 = 0x80;

fn reference(base: u32) -> FormId {
    FormId(0x300 + (base - 0x800))
}

fn acbs(flags: u32, template_flags: u16) -> fnv_esm::raw::Subrecord {
    let mut d = flags.to_le_bytes().to_vec();
    d.extend([0u8; 16]);
    d.extend(0i16.to_le_bytes());
    d.extend(template_flags.to_le_bytes());
    sub(b"ACBS", d)
}

fn npc(fid: u32, edid: &str, health: i32, flags: u32, template: Option<u32>) -> Vec<u8> {
    let mut subs = vec![sub(b"EDID", z(edid)), acbs(flags, if template.is_some() { BASE_DATA } else { 0 })];
    if let Some(t) = template {
        subs.push(sub(b"TPLT", t.to_le_bytes().to_vec()));
    }
    subs.push(sub(b"DATA", [health.to_le_bytes().to_vec(), vec![5; 7]].concat()));
    record(b"NPC_", 0, fid, &subs)
}

fn glob(fid: u32, edid: &str, v: f32) -> Vec<u8> {
    record(b"GLOB", 0, fid, &[sub(b"EDID", z(edid)), sub(b"FNAM", vec![b'f']), sub(b"FLTV", v.to_le_bytes().to_vec())])
}

fn placed(base: u32, x: f32) -> Vec<u8> {
    let data = [x, 0.0, 0.0, 0.0, 0.0, 1.0].iter().flat_map(|v| v.to_le_bytes()).collect();
    record(b"ACHR", 0, reference(base).0, &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", data)])
}

fn cell_with_zone(fid: u32, edid: &str, zone: Option<u32>, refs: &[u8]) -> Vec<u8> {
    let mut subs = vec![sub(b"EDID", z(edid))];
    if let Some(z) = zone {
        subs.push(sub(b"XEZN", z.to_le_bytes().to_vec()));
    }
    let c = record(b"CELL", 0, fid, &subs);
    [c, group(fid.to_le_bytes(), 6, &group(fid.to_le_bytes(), 9, refs))].concat()
}

fn cell(fid: u32, edid: &str, refs: &[u8]) -> Vec<u8> {
    cell_with_zone(fid, edid, None, refs)
}

fn plugin_bytes() -> Vec<u8> {
    let item = |fid: u32, edid: &str| record(b"MISC", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", [1i32.to_le_bytes(), 1f32.to_le_bytes()].concat())]);
    let cnto = |item: u32, count: i32| sub(b"CNTO", [item.to_le_bytes(), count.to_le_bytes()].concat());
    let cont = |fid: u32, edid: &str, flags: u8| {
        record(b"CONT", 0, fid, &[sub(b"EDID", z(edid)), cnto(LOOT, 1), sub(b"DATA", [&[flags][..], &10f32.to_le_bytes()[..]].concat())])
    };
    let refr = |fid: u32, base: u32| record(b"REFR", 0, fid, &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])]);
    let named_refr = |fid: u32, edid: &str, base: u32| {
        record(b"REFR", 0, fid, &[sub(b"EDID", z(edid)), sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])])
    };
    let merchant = |fid: u32, box_fid: u32| {
        record(b"ACHR", 0, fid, &[sub(b"NAME", LIVING.to_le_bytes().to_vec()), sub(b"XMRC", box_fid.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])])
    };
    let eczn = |fid: u32, edid: &str, flags: u8| {
        record(b"ECZN", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", [0u32.to_le_bytes().to_vec(), vec![0, 0, flags, 0]].concat())])
    };
    let npcs = [
        npc(RESPAWN_CORPSE, "TestFiendDEAD", 0, RESPAWN, None),
        npc(CORPSE, "TestGhoulDEAD", 0, 0, None),
        npc(RESPAWN_LIVING, "TestFiend", 30, RESPAWN, None),
        npc(LIVING, "TestSettler", 30, 0, None),
        npc(FROM_TEMPLATE, "TestFiendCopy", 30, 0, Some(RESPAWN_LIVING)),
        npc(OWN_FLAG_IGNORED, "TestSettlerCopy", 30, RESPAWN, Some(LIVING)),
    ]
    .concat();
    let globs = [
        glob(0x900, "GameYear", 2281.0),
        glob(0x901, "GameMonth", 9.0),
        glob(0x902, "GameDay", 19.0),
        glob(0x903, "GameHour", 9.0),
        glob(0x904, "GameDaysPassed", 1.0),
    ]
    .concat();
    let refs: Vec<u8> = BASES.iter().enumerate().flat_map(|(i, &b)| placed(b, 100.0 * i as f32)).collect();
    let safe_actor = record(b"ACHR", 0, ACTOR_SAFE, &[sub(b"NAME", RESPAWN_LIVING.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])]);
    let cont_refs = [
        named_refr(CONT_CHEST_RESPAWN, "ChestRespawnRef", CHEST_BASE),
        named_refr(CONT_CHEST_SAFE, "ChestSafeRef", SAFE_CHEST_BASE),
        named_refr(MERCHANT_RESPAWN_BOX, "MerchantRespawnBox", CHEST_BASE),
        named_refr(MERCHANT_SAFE_BOX, "MerchantSafeBox", SAFE_CHEST_BASE),
        merchant(MERCHANT_A, MERCHANT_RESPAWN_BOX),
        merchant(MERCHANT_B, MERCHANT_SAFE_BOX),
    ]
    .concat();
    let cells = [
        cell(CELL_A, "TestCellA", &refs),
        cell(CELL_B, "TestCellB", &[]),
        cell_with_zone(CELL_RESPAWN, "RespawnZoneCell", Some(ZONE_RESPAWN), &refr(CHEST_RESPAWN, CHEST_BASE)),
        cell_with_zone(CELL_SAFE, "SafeZoneCell", Some(ZONE_SAFE), &[refr(CHEST_SAFE, CHEST_BASE), safe_actor].concat()),
        cell(CELL_CONT, "TestContCell", &cont_refs),
    ]
    .concat();
    // The ash pile AttachAshPile places (`fnv_game::ash_piles::ASH_PILE`, #7044).
    let ash = record(b"ACTI", 0, 0x1B, &[sub(b"EDID", z("DefaultAshPile1")), sub(b"FULL", z("Ash Pile")), sub(b"MODL", z("Effects\\AshPile01.NIF"))]);
    [
        tes4(),
        top(b"ACTI", &ash),
        top(b"GLOB", &globs),
        top(b"MISC", &[item(LOOT, "RespawnLoot"), item(STASH, "PlayerStash")].concat()),
        top(b"CONT", &[cont(CHEST_BASE, "RespawnChest", 2), cont(SAFE_CHEST_BASE, "SafeChest", 0)].concat()),
        top(b"NPC_", &npcs),
        top(b"ECZN", &[eczn(ZONE_RESPAWN, "RespawnZone", 0), eczn(ZONE_SAFE, "SafeZone", 1)].concat()),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cells))),
    ]
    .concat()
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let plugins = vec![Plugin::parse(&plugin_bytes(), "Respawn.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let table = FunctionTable::load(&p).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &j, &refs);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    let world = World::new(&f.forms, &f.refs, SimConfig::default());
    fnv_extender::new_game(&f.data, world, GameConfig::default())
}

fn dead(g: &Game, bases: &[u32]) -> Vec<u32> {
    bases.iter().copied().filter(|&b| g.is_dead(reference(b))).collect()
}

#[test]
fn the_respawn_flag_follows_the_base_data_template_flag() {
    let f = fixture();
    let g = game(&f);
    let respawns: Vec<u32> = BASES.iter().copied().filter(|&b| g.respawns(reference(b))).collect();
    assert_eq!(respawns, vec![RESPAWN_CORPSE, RESPAWN_LIVING, FROM_TEMPLATE]);
}

#[test]
fn respawning_actors_come_back_when_their_cell_is_entered_after_three_days() {
    let f = fixture();
    let mut g = game(&f);
    g.new_game();
    g.player_entered(Some(FormId(CELL_A)));
    assert_eq!(dead(&g, &BASES), vec![RESPAWN_CORPSE, CORPSE]);
    for b in [RESPAWN_LIVING, LIVING, FROM_TEMPLATE, OWN_FLAG_IGNORED] {
        assert!(g.kill(reference(b), Some(FormId::PLAYER_REF)));
    }
    // The killed Fiend lies elsewhere.
    g.world.get(reference(RESPAWN_LIVING)).unwrap().pos = [900.0, 900.0, 0.0];
    let everyone_dead = BASES.to_vec();
    assert_eq!(dead(&g, &BASES), everyone_dead);

    // Back after 71 hours: too early (and the clock starts again when it is left).
    g.player_entered(Some(FormId(CELL_B)));
    g.world.advance_hours(71.0).unwrap();
    g.player_entered(Some(FormId(CELL_A)));
    assert_eq!(dead(&g, &BASES), everyone_dead, "71 h is not enough");
    assert!(g.take_cell_resets().is_empty());

    g.player_entered(Some(FormId(CELL_B)));
    g.world.advance_hours(72.0).unwrap();
    g.player_entered(Some(FormId(CELL_A)));
    assert_eq!(dead(&g, &BASES), vec![CORPSE, LIVING, OWN_FLAG_IGNORED], "the ones flagged Respawn came back");
    let resets = g.take_cell_resets();
    assert_eq!(resets.len(), 1);
    assert_eq!(resets[0].cell, FormId(CELL_A));
    assert!((resets[0].hours_away - 72.0).abs() < 0.01, "{}", resets[0].hours_away);
    assert_eq!(resets[0].respawned, [RESPAWN_CORPSE, RESPAWN_LIVING, FROM_TEMPLATE].map(reference).to_vec());
    // At its authored place, with no killer, and moved for the AI to pick it up there.
    let s = g.world.peek(reference(RESPAWN_LIVING)).unwrap();
    assert_eq!(s.pos, [200.0, 0.0, 0.0]);
    assert!(g.extra.get(&reference(RESPAWN_LIVING)).is_none_or(|e| e.killer.is_none()));
    assert!(g.take_teleported().contains(&reference(RESPAWN_LIVING)));
    // Staying in the cell resets nothing more.
    g.world.advance_hours(100.0).unwrap();
    g.player_entered(Some(FormId(CELL_A)));
    assert!(g.take_cell_resets().is_empty());
}

/// #7044: a Respawn actor turned to ash comes back without its pile, which no longer opens
/// its inventory, and without the death shaders scripts played on its body; its culled
/// body is listed for the engine to draw again.
#[test]
fn a_respawned_actor_leaves_no_ash_pile_or_death_shader_behind() {
    let f = fixture();
    let mut g = game(&f);
    g.new_game();
    g.player_entered(Some(FormId(CELL_A)));
    let fiend = reference(RESPAWN_LIVING);
    assert!(g.kill(fiend, Some(FormId::PLAYER_REF)));
    let pile = g.attach_ash_pile(fiend, 1).unwrap();
    let (goo, other) = (FormId(0x0009BA49), FormId(0x0009BA4B));
    assert!(g.script_looks.play(fiend, goo, None, |_| None));
    assert!(g.script_looks.play(FormId::PLAYER_REF, other, None, |_| None));
    g.extra.get_mut(&fiend).unwrap().critical_stage = fnv_game::functions::CRITICAL_DISINTEGRATE_END;
    assert!(g.culled(fiend));
    g.script_looks.critical_changed.clear();

    g.player_entered(Some(FormId(CELL_B)));
    g.world.advance_hours(72.0).unwrap();
    g.player_entered(Some(FormId(CELL_A)));
    assert!(g.take_cell_resets()[0].respawned.contains(&fiend));
    assert!(!g.is_dead(fiend));
    assert!(g.world.peek(pile).is_none_or(|s| s.deleted()), "the pile goes");
    assert_eq!(g.ash_pile_source(pile), None, "and leads to no inventory");
    let on = |g: &Game, r: FormId| g.script_looks.shaders.iter().filter(|p| p.on == r).map(|p| p.shader).collect::<Vec<_>>();
    assert!(on(&g, fiend).is_empty(), "its death shaders stop");
    assert_eq!(on(&g, FormId::PLAYER_REF), [other]);
    assert!(!g.culled(fiend));
    assert!(g.script_looks.critical_changed.contains(&fiend), "drawn again");
}

/// #7044 follow-up: what the dead instance left outside its extra data does not come back
/// with the respawned actor: effects that outlived its death, its fights and the fights
/// scripts ordered, the yield it forgave, a pending walk-up greeting and a held Look.
/// Crimes against the player stay, and so does an effect on another actor.
#[test]
fn a_respawned_actor_keeps_no_effect_fight_or_script_order_of_the_dead_one() {
    let f = fixture();
    let mut g = game(&f);
    g.new_game();
    g.player_entered(Some(FormId(CELL_A)));
    let (fiend, p) = (reference(RESPAWN_LIVING), FormId::PLAYER_REF);
    assert!(g.kill(fiend, Some(p)));
    // A burn with "No Death Dispel" still running and a spell a script added (permanent),
    // both on the body; one on the player that must stay.
    let effect = |id: u32, target: FormId, permanent: bool| fnv_game::game::ActiveEffect {
        id,
        target,
        source: FormId(0x0009_0001),
        effect: FormId(0x0009_0002),
        index: 0,
        magnitude: 5,
        duration: 1.0e6,
        elapsed: 0.0,
        permanent,
        caster: None,
        script: None,
        change: None,
        usage: 0.0,
        worn: None,
        inactive: false,
        scripted: false,
        flags: 0,
        aid_state: Default::default(),
    };
    let base = g.next_effect;
    g.effects.push(effect(base, fiend, false));
    g.effects.push(effect(base + 1, fiend, true));
    g.effects.push(effect(base + 2, p, false));
    g.next_effect = base + 3;
    g.awareness.forced.insert((fiend, p));
    g.fighting.insert(fiend);
    g.provocations.forgiven.insert(fiend, 1.0);
    g.walk_up_greets.insert(fiend, None);
    g.senses.looks.insert(fiend, fnv_game::functions::senses::Look { target: p, rotate_body: false });
    g.player.crime_enemies.insert(fiend);

    g.player_entered(Some(FormId(CELL_B)));
    g.world.advance_hours(72.0).unwrap();
    g.player_entered(Some(FormId(CELL_A)));
    assert!(g.take_cell_resets()[0].respawned.contains(&fiend));
    assert!(!g.effects.iter().any(|e| e.target == fiend), "its effects end: {:?}", g.effects);
    assert!(g.effects.iter().any(|e| e.id == base + 2), "the player's stays");
    assert!(!g.awareness.forced.iter().any(|&(a, _)| a == fiend), "no StartCombat order left");
    assert!(!g.fighting.contains(&fiend));
    assert!(!g.provocations.forgiven.contains_key(&fiend));
    assert!(!g.walk_up_greets.contains_key(&fiend), "no walk-up greeting left");
    assert!(!g.senses.looks.contains_key(&fiend), "no Look held");
    assert!(g.player.crime_enemies.contains(&fiend), "crimes against the player stay");
}

/// Fallout 3's ResetInterior: the cell resets at its next load whenever it was left, and
/// no dead actor comes back (respawn.rs, module notes).
#[test]
fn reset_interior_resets_at_the_next_load_without_bringing_actors_back() {
    let f = fixture();
    let mut g = game(&f);
    g.new_game();
    g.player_entered(Some(FormId(CELL_A)));
    assert!(g.kill(reference(RESPAWN_LIVING), Some(FormId::PLAYER_REF)));
    let ctx = fnv_game::functions::Ctx { unit: "test".into(), opcode: 0x1127, on: None, self_ref: None, action_ref: None, quest: None, inst: None, in_condition: false };
    g.call_function(&ctx, &[fnv_script::vm::ArgValue::Value(fnv_script::vm::Value::Ref(CELL_A))]);
    assert!(g.forms.expired_cells.contains(&FormId(CELL_A)));
    // Staying does not reset it: it is reset when loaded again, an hour later.
    g.player_entered(Some(FormId(CELL_A)));
    assert!(g.take_cell_resets().is_empty());
    g.player_entered(Some(FormId(CELL_B)));
    g.world.advance_hours(1.0).unwrap();
    g.player_entered(Some(FormId(CELL_A)));
    let resets = g.take_cell_resets();
    assert_eq!(resets.len(), 1);
    assert!(resets[0].respawned.is_empty(), "a scripted reset brings nobody back");
    assert!(g.is_dead(reference(RESPAWN_LIVING)));
    assert!(g.forms.expired_cells.is_empty());
    // Once only.
    g.player_entered(Some(FormId(CELL_B)));
    g.player_entered(Some(FormId(CELL_A)));
    assert!(g.take_cell_resets().is_empty());
}

/// Session `SetZoneFlag` bit 1 and `SetCellEncounterZone` overrides must govern both
/// respawning containers (`World::attach_cell_with_never_resets`) and respawning actors
/// inside `Game::cell_entered`.
#[test]
fn session_zone_overrides_govern_container_and_actor_cell_resets() {
    let f = fixture();
    let mut g = game(&f);
    let q = |g: &mut Game, body: &str| {
        g.run_query(&format!("Begin Function {{}}\n{body}\nEnd\n"), fnv_game::game::RunCtx::default()).unwrap()
    };
    g.new_game();

    // (a) Turning Never Resets ON via session SetZoneFlag prevents container wipe in RespawnZoneCell.
    g.player_entered(Some(FormId(CELL_RESPAWN)));
    assert_eq!(g.world.item_count(FormId(CHEST_RESPAWN), FormId(LOOT)).unwrap(), 1);
    g.world.remove_item(FormId(CHEST_RESPAWN), FormId(LOOT), 1).unwrap();
    g.world.add_item(FormId(CHEST_RESPAWN), FormId(STASH), 1).unwrap();
    q(&mut g, "SetZoneFlag RespawnZone 1 1");
    g.player_entered(Some(FormId(CELL_B)));
    g.world.advance_hours(72.0).unwrap();
    g.player_entered(Some(FormId(CELL_RESPAWN)));
    assert!(g.take_cell_resets().is_empty(), "SetZoneFlag 1 1 must suppress timed cell reset");
    assert_eq!(g.world.item_count(FormId(CHEST_RESPAWN), FormId(STASH)).unwrap(), 1, "container stash must not be wiped under SetZoneFlag 1 1");
    assert_eq!(g.world.item_count(FormId(CHEST_RESPAWN), FormId(LOOT)).unwrap(), 0);

    // (b) Reassigning RespawnZoneCell to SafeZone via SetCellEncounterZone also preserves containers.
    q(&mut g, "SetZoneFlag RespawnZone 1 0\nSetCellEncounterZone RespawnZoneCell SafeZone");
    g.player_entered(Some(FormId(CELL_B)));
    g.world.advance_hours(72.0).unwrap();
    g.player_entered(Some(FormId(CELL_RESPAWN)));
    assert!(g.take_cell_resets().is_empty(), "SetCellEncounterZone SafeZone must suppress timed cell reset");
    assert_eq!(g.world.item_count(FormId(CHEST_RESPAWN), FormId(STASH)).unwrap(), 1, "container stash must not be wiped under SetCellEncounterZone SafeZone");

    // (c) Turning Never Resets OFF on authored SafeZone via SetZoneFlag 1 0 resets BOTH
    // respawning containers and dead respawning actors after 72 h.
    g.player_entered(Some(FormId(CELL_SAFE)));
    assert_eq!(g.world.item_count(FormId(CHEST_SAFE), FormId(LOOT)).unwrap(), 1);
    g.world.remove_item(FormId(CHEST_SAFE), FormId(LOOT), 1).unwrap();
    g.world.add_item(FormId(CHEST_SAFE), FormId(STASH), 1).unwrap();
    assert!(g.kill(FormId(ACTOR_SAFE), Some(FormId::PLAYER_REF)));
    q(&mut g, "SetZoneFlag SafeZone 1 0");
    g.player_entered(Some(FormId(CELL_B)));
    g.world.advance_hours(72.0).unwrap();
    g.player_entered(Some(FormId(CELL_SAFE)));
    let resets = g.take_cell_resets();
    assert_eq!(resets.len(), 1, "SetZoneFlag SafeZone 1 0 must enable timed cell reset");
    assert_eq!(resets[0].cell, FormId(CELL_SAFE));
    assert_eq!(resets[0].containers, vec![FormId(CHEST_SAFE)], "respawning container must be reset under SetZoneFlag 1 0");
    assert_eq!(resets[0].respawned, vec![FormId(ACTOR_SAFE)]);
    assert!(!g.is_dead(FormId(ACTOR_SAFE)));
    assert_eq!(g.world.item_count(FormId(CHEST_SAFE), FormId(LOOT)).unwrap(), 1, "container authored loot must be restored");
    assert_eq!(g.world.item_count(FormId(CHEST_SAFE), FormId(STASH)).unwrap(), 0, "container stash must be cleared on reset");
}

/// Session `SetContainerRespawns` overrides must reach `GetContainerRespawns`, timed cell
/// container resets, `ResetInterior`, and merchant restocking, while ignoring non-containers,
/// resetting on a fresh-run restore, and surviving a same-run `WorldSession` load (#2272).
#[test]
fn set_container_respawns_reaches_cell_reset_reset_interior_and_merchant_restock() {
    let f = fixture();
    let mut g = game(&f);
    let q = |g: &mut Game, body: &str| {
        g.run_query(&format!("Begin Function {{}}\n{body}\nEnd\n"), fnv_game::game::RunCtx::default()).unwrap()
    };
    let num = |g: &mut Game, expr: &str| match q(g, &format!("SetFunctionValue ({expr})")) {
        fnv_script::vm::XVal::Num(n) => n,
        other => panic!("{expr}: expected number, got {other:?}"),
    };
    let swap_to_stash = |g: &mut Game, chest: u32| {
        assert_eq!(g.world.item_count(FormId(chest), FormId(LOOT)).unwrap(), 1);
        g.world.remove_item(FormId(chest), FormId(LOOT), 1).unwrap();
        g.world.add_item(FormId(chest), FormId(STASH), 1).unwrap();
    };
    g.new_game();

    // Baseline authored flags and non-container guard.
    assert_eq!(num(&mut g, "GetContainerRespawns RespawnChest"), 1.0);
    assert_eq!(num(&mut g, "GetContainerRespawns SafeChest"), 0.0);
    assert_eq!(num(&mut g, "ChestRespawnRef.GetContainerRespawns"), 1.0);
    assert_eq!(num(&mut g, "ChestSafeRef.GetContainerRespawns"), 0.0);
    q(&mut g, "SetContainerRespawns 1 RespawnLoot");
    assert_eq!(num(&mut g, "GetContainerRespawns RespawnLoot"), 0.0, "non-CONT form must stay 0");

    // Flip both bases: explicit base arg turns RespawnChest off; reference receiver turns SafeChest on.
    q(&mut g, "SetContainerRespawns 0 RespawnChest\nChestSafeRef.SetContainerRespawns 1");
    assert_eq!(num(&mut g, "GetContainerRespawns RespawnChest"), 0.0);
    assert_eq!(num(&mut g, "ChestRespawnRef.GetContainerRespawns"), 0.0);
    assert_eq!(num(&mut g, "GetContainerRespawns SafeChest"), 1.0);
    assert_eq!(num(&mut g, "ChestSafeRef.GetContainerRespawns"), 1.0);

    // 1. Timed 72 h cell respawn: RespawnChest preserves stash; SafeChest resets to authored loot.
    g.player_entered(Some(FormId(CELL_CONT)));
    swap_to_stash(&mut g, CONT_CHEST_RESPAWN);
    swap_to_stash(&mut g, CONT_CHEST_SAFE);
    g.player_entered(Some(FormId(CELL_B)));
    g.world.advance_hours(72.0).unwrap();
    g.player_entered(Some(FormId(CELL_CONT)));
    let resets = g.take_cell_resets();
    assert_eq!(resets.len(), 1);
    assert!(resets[0].containers.contains(&FormId(CONT_CHEST_SAFE)));
    assert!(!resets[0].containers.contains(&FormId(CONT_CHEST_RESPAWN)));
    assert_eq!(g.world.item_count(FormId(CONT_CHEST_RESPAWN), FormId(STASH)).unwrap(), 1, "disabled respawn container must preserve stash");
    assert_eq!(g.world.item_count(FormId(CONT_CHEST_RESPAWN), FormId(LOOT)).unwrap(), 0);
    assert_eq!(g.world.item_count(FormId(CONT_CHEST_SAFE), FormId(LOOT)).unwrap(), 1, "enabled respawn container must reset to authored loot");
    assert_eq!(g.world.item_count(FormId(CONT_CHEST_SAFE), FormId(STASH)).unwrap(), 0);

    // 2. ResetInterior (0x1127) obeys the same session SetContainerRespawns overrides.
    swap_to_stash(&mut g, CONT_CHEST_SAFE);
    let ctx = fnv_game::functions::Ctx { unit: "test".into(), opcode: 0x1127, on: None, self_ref: None, action_ref: None, quest: None, inst: None, in_condition: false };
    g.call_function(&ctx, &[fnv_script::vm::ArgValue::Value(fnv_script::vm::Value::Ref(CELL_CONT))]);
    g.player_entered(Some(FormId(CELL_B)));
    g.world.advance_hours(1.0).unwrap();
    g.player_entered(Some(FormId(CELL_CONT)));
    let resets = g.take_cell_resets();
    assert_eq!(resets.len(), 1);
    assert!(resets[0].containers.contains(&FormId(CONT_CHEST_SAFE)));
    assert!(!resets[0].containers.contains(&FormId(CONT_CHEST_RESPAWN)));
    assert_eq!(g.world.item_count(FormId(CONT_CHEST_RESPAWN), FormId(STASH)).unwrap(), 1);
    assert_eq!(g.world.item_count(FormId(CONT_CHEST_SAFE), FormId(LOOT)).unwrap(), 1);

    // 3. Merchant restocking across a restock midnight obeys SetContainerRespawns.
    swap_to_stash(&mut g, MERCHANT_RESPAWN_BOX);
    swap_to_stash(&mut g, MERCHANT_SAFE_BOX);
    // Advance 96 h (4 full days) so GameDaysPassed is guaranteed to cross a restock midnight (day % 7 in {0, 3}).
    g.world.advance_hours(96.0).unwrap();
    assert_eq!(g.world.item_count(FormId(MERCHANT_RESPAWN_BOX), FormId(STASH)).unwrap(), 1, "merchant box overridden to 0 must not restock");
    assert_eq!(g.world.item_count(FormId(MERCHANT_RESPAWN_BOX), FormId(LOOT)).unwrap(), 0);
    assert_eq!(g.world.item_count(FormId(MERCHANT_SAFE_BOX), FormId(LOOT)).unwrap(), 1, "merchant box overridden to 1 must restock");
    assert_eq!(g.world.item_count(FormId(MERCHANT_SAFE_BOX), FormId(STASH)).unwrap(), 0);

    // 4a. Fresh-run restore (without WorldSession transfer) resets session-only overrides to authored CONT flags.
    let snap: fnv_game::game::GameSnapshot = serde_json::from_str(&serde_json::to_string(&g.checked_snapshot().unwrap()).unwrap()).unwrap();
    let fresh_world = World::restore(&f.forms, &f.refs, &snap.sim).unwrap();
    let mut fresh = fnv_extender::restore(&f.data, fresh_world, GameConfig::default(), &snap).unwrap();
    assert_eq!(num(&mut fresh, "GetContainerRespawns RespawnChest"), 1.0);
    assert_eq!(num(&mut fresh, "GetContainerRespawns SafeChest"), 0.0);

    // 4b. Same-run restore transferring WorldSession preserves SetContainerRespawns overrides (e.g., gr_*.txt / MenuMode 1013 startup scripts).
    let world_session = g.world.take_session();
    assert!(!world_session.is_empty());
    let game_session = g.take_session();
    let mut same_run_world = World::restore(&f.forms, &f.refs, &snap.sim).unwrap();
    same_run_world.put_session(world_session);
    let mut same_run = fnv_extender::restore(&f.data, same_run_world, GameConfig::default(), &snap).unwrap();
    same_run.put_session(game_session);
    assert_eq!(num(&mut same_run, "GetContainerRespawns RespawnChest"), 0.0);
    assert_eq!(num(&mut same_run, "GetContainerRespawns SafeChest"), 1.0);
    swap_to_stash(&mut same_run, CONT_CHEST_SAFE);
    same_run.call_function(&ctx, &[fnv_script::vm::ArgValue::Value(fnv_script::vm::Value::Ref(CELL_CONT))]);
    same_run.player_entered(Some(FormId(CELL_B)));
    same_run.world.advance_hours(1.0).unwrap();
    same_run.player_entered(Some(FormId(CELL_CONT)));
    assert_eq!(same_run.world.item_count(FormId(CONT_CHEST_RESPAWN), FormId(STASH)).unwrap(), 1, "same-run override must keep RespawnChest safe after load");
    assert_eq!(same_run.world.item_count(FormId(CONT_CHEST_SAFE), FormId(LOOT)).unwrap(), 1, "same-run override must keep SafeChest respawning after load");
}

// ============================================================================
// #139 · TES4 next-whole-hour `iHoursToRespawnCell` cell respawn controls
// ============================================================================
mod tes4_cell_respawn_139 {
    use super::*;
    use std::path::Path;

    fn tes4_rec(sig: &[u8; 4], flags: u32, fid: u32, subs: &[fnv_esm::raw::Subrecord]) -> Vec<u8> {
        let mut body = Vec::new();
        for s in subs {
            body.extend_from_slice(&s.sig);
            body.extend_from_slice(&(s.data.len() as u16).to_le_bytes());
            body.extend_from_slice(&s.data);
        }
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // TES4 version_control_info
        out.extend_from_slice(&body);
        out
    }

    fn tes4_group(label: [u8; 4], kind: i32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // TES4 stamp
        out.extend_from_slice(body);
        out
    }

    fn tes4_top(sig: &[u8; 4], body: &[u8]) -> Vec<u8> {
        tes4_group(*sig, 0, body)
    }

    fn tes4_cell(fid: u32, edid: &str, refs: &[u8]) -> Vec<u8> {
        let c = tes4_rec(b"CELL", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", vec![0x01])]);
        [c, tes4_group(fid.to_le_bytes(), 6, &tes4_group(fid.to_le_bytes(), 9, refs))].concat()
    }

    fn tes4_glob(fid: u32, edid: &str, v: f32) -> Vec<u8> {
        tes4_rec(b"GLOB", 0, fid, &[sub(b"EDID", z(edid)), sub(b"FNAM", vec![b'f']), sub(b"FLTV", v.to_le_bytes().to_vec())])
    }

    fn tes4_hdr(masters: &[&str]) -> Vec<u8> {
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&0.8f32.to_le_bytes());
        hedr.extend_from_slice(&1u32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        let mut subs = vec![sub(b"HEDR", hedr)];
        for m in masters {
            subs.push(sub(b"MAST", z(m)));
            subs.push(sub(b"DATA", vec![0u8; 8]));
        }
        tes4_rec(b"TES4", 0, if masters.is_empty() { 1 } else { 0 }, &subs)
    }

    fn tes4_acbs(flags: u32) -> fnv_esm::raw::Subrecord {
        let mut d = [0u8; 16];
        d[0..4].copy_from_slice(&flags.to_le_bytes());
        sub(b"ACBS", d.to_vec())
    }

    fn tes4_crea(fid: u32, edid: &str, name: &str, flags: u32, health: u16) -> Vec<u8> {
        let mut data = [0u8; 17];
        data[0] = 2;
        data[3..5].copy_from_slice(&health.to_le_bytes());
        tes4_rec(
            b"CREA",
            0,
            fid,
            &[
                sub(b"EDID", z(edid)),
                sub(b"FULL", z(name)),
                tes4_acbs(flags),
                sub(b"DATA", data.to_vec()),
            ],
        )
    }

    fn tes4_cont(fid: u32, edid: &str, name: &str, flags: u8, item: u32) -> Vec<u8> {
        let cnto = [item.to_le_bytes(), 1i32.to_le_bytes()].concat();
        let data = [&[flags][..], &10f32.to_le_bytes()[..]].concat();
        tes4_rec(
            b"CONT",
            0,
            fid,
            &[
                sub(b"EDID", z(edid)),
                sub(b"FULL", z(name)),
                sub(b"CNTO", cnto),
                sub(b"DATA", data),
            ],
        )
    }

    fn tes4_ingr(fid: u32, edid: &str, name: &str) -> Vec<u8> {
        tes4_rec(
            b"INGR",
            0,
            fid,
            &[
                sub(b"EDID", z(edid)),
                sub(b"FULL", z(name)),
                sub(b"DATA", 1.0f32.to_le_bytes().to_vec()),
                sub(b"ENIT", [1i32.to_le_bytes().to_vec(), 0u32.to_le_bytes().to_vec()].concat()),
            ],
        )
    }

    fn tes4_flor(fid: u32, edid: &str, name: &str, ingr: u32) -> Vec<u8> {
        tes4_rec(
            b"FLOR",
            0,
            fid,
            &[
                sub(b"EDID", z(edid)),
                sub(b"FULL", z(name)),
                sub(b"PFIG", ingr.to_le_bytes().to_vec()),
                sub(b"PFPC", vec![100u8; 4]),
            ],
        )
    }

    fn tes4_gmst_i32(fid: u32, edid: &str, val: i32) -> Vec<u8> {
        tes4_rec(b"GMST", 0, fid, &[sub(b"EDID", z(edid)), sub(b"DATA", val.to_le_bytes().to_vec())])
    }

    fn tes4_acre(fid: u32, base: u32, x: f32) -> Vec<u8> {
        let data: Vec<u8> = [x, 0.0, 0.0, 0.0, 0.0, 0.0].iter().flat_map(|v| v.to_le_bytes()).collect();
        tes4_rec(b"ACRE", 0, fid, &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", data)])
    }

    fn tes4_refr(fid: u32, base: u32, script: Option<u32>, x: f32) -> Vec<u8> {
        let data: Vec<u8> = [x, 0.0, 0.0, 0.0, 0.0, 0.0].iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut subs = vec![sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", data)];
        if let Some(s) = script {
            subs.push(sub(b"SCRI", s.to_le_bytes().to_vec()));
        }
        tes4_rec(b"REFR", 0, fid, &subs)
    }

    struct Tes4Ids {
        cell_a: u32,
        cell_b: u32,
        cell_unvisited: u32,
        crea_resp: u32,
        crea_stay: u32,
        cont_resp: u32,
        cont_safe: u32,
        ingr_loot: u32,
        ingr_stash: u32,
        flor_base: u32,
        stat_base: u32,
        scpt_reset: u32,
        ref_crea_resp: u32,
        ref_crea_stay: u32,
        ref_cont_resp: u32,
        ref_cont_safe: u32,
        ref_loose_ingr: u32,
        ref_flor: u32,
        ref_marker: u32,
    }

    impl Tes4Ids {
        fn shifted(base: u32) -> Self {
            Self {
                cell_a: base + 0x10,
                cell_b: base + 0x11,
                cell_unvisited: base + 0x12,
                crea_resp: base + 0x20,
                crea_stay: base + 0x21,
                cont_resp: base + 0x30,
                cont_safe: base + 0x31,
                ingr_loot: base + 0x40,
                ingr_stash: base + 0x41,
                flor_base: base + 0x50,
                stat_base: base + 0x60,
                scpt_reset: base + 0x70,
                ref_crea_resp: base + 0x80,
                ref_crea_stay: base + 0x81,
                ref_cont_resp: base + 0x82,
                ref_cont_safe: base + 0x83,
                ref_loose_ingr: base + 0x84,
                ref_flor: base + 0x85,
                ref_marker: base + 0x86,
            }
        }
    }

    fn tes4_on_reset_script(fid: u32, edid: &str) -> Vec<u8> {
        let body = script(&[(0x1E, None, set(var(b's', 1), ex(&[var(b's', 1), a("1"), a("+")])))]);
        let scpt = [vec![sub(b"EDID", z(edid))], unit(0, &body, &[(1, "nReset", 1)], &[])].concat();
        tes4_rec(b"SCPT", 0, fid, &scpt)
    }

    fn build_tes4_plugin(ids: &Tes4Ids, translated: bool, gmst_hours: Option<i32>) -> Vec<u8> {
        let lbl = |en: &'static str, fr: &'static str| if translated { fr } else { en };
        let globs = [
            tes4_glob(0x900, "GameYear", 433.0),
            tes4_glob(0x901, "GameMonth", 8.0),
            tes4_glob(0x902, "GameDay", 27.0),
            tes4_glob(0x903, "GameHour", 9.0),
            tes4_glob(0x904, "GameDaysPassed", 1.0),
        ]
        .concat();
        let mut out = tes4_hdr(&[]);
        if let Some(h) = gmst_hours {
            out.extend_from_slice(&tes4_top(b"GMST", &tes4_gmst_i32(ids.cell_a + 0x90, "iHoursToRespawnCell", h)));
        }
        out.extend_from_slice(&tes4_top(b"GLOB", &globs));
        out.extend_from_slice(&tes4_top(
            b"INGR",
            &[
                tes4_ingr(ids.ingr_loot, lbl("SynthLoot", "ButinSynth"), lbl("Synth Loot", "Butin")),
                tes4_ingr(ids.ingr_stash, lbl("SynthStash", "ReserveSynth"), lbl("Synth Stash", "Reserve")),
            ]
            .concat(),
        ));
        out.extend_from_slice(&tes4_top(
            b"CONT",
            &[
                tes4_cont(ids.cont_resp, lbl("SynthRespChest", "CoffreResp"), lbl("RespChest", "CoffreR"), 2, ids.ingr_loot),
                tes4_cont(ids.cont_safe, lbl("SynthSafeChest", "CoffreSur"), lbl("SafeChest", "CoffreS"), 0, ids.ingr_loot),
            ]
            .concat(),
        ));
        out.extend_from_slice(&tes4_top(
            b"FLOR",
            &tes4_flor(ids.flor_base, lbl("SynthPlant", "PlanteSynth"), lbl("Plant", "Plante"), ids.ingr_loot),
        ));
        out.extend_from_slice(&tes4_top(
            b"ACTI",
            &tes4_rec(
                b"ACTI",
                0,
                ids.stat_base,
                &[sub(b"EDID", z(lbl("SynthMarker", "BaliseSynth"))), sub(b"SCRI", ids.scpt_reset.to_le_bytes().to_vec())],
            ),
        ));
        out.extend_from_slice(&tes4_top(b"SCPT", &tes4_on_reset_script(ids.scpt_reset, lbl("SynthResetScript", "ScriptReinit"))));
        out.extend_from_slice(&tes4_top(
            b"NPC_",
            &tes4_rec(
                b"NPC_",
                0,
                0x07,
                &[sub(b"EDID", z("Player")), sub(b"FULL", z("Player")), tes4_acbs(0), sub(b"DATA", vec![5u8; 33])],
            ),
        ));
        out.extend_from_slice(&tes4_top(
            b"CREA",
            &[
                tes4_crea(ids.crea_resp, lbl("SynthBeastResp", "BeteResp"), lbl("Respawn Beast", "Bete R"), RESPAWN, 30),
                tes4_crea(ids.crea_stay, lbl("SynthBeastStay", "BeteFixe"), lbl("Fixed Beast", "Bete F"), 0, 30),
            ]
            .concat(),
        ));
        let refs_a = [
            tes4_rec(b"ACHR", 0, 0x14, &[sub(b"NAME", 0x07u32.to_le_bytes().to_vec()), sub(b"DATA", vec![0u8; 24])]),
            tes4_acre(ids.ref_crea_resp, ids.crea_resp, 100.0),
            tes4_acre(ids.ref_crea_stay, ids.crea_stay, 200.0),
            tes4_refr(ids.ref_cont_resp, ids.cont_resp, None, 300.0),
            tes4_refr(ids.ref_cont_safe, ids.cont_safe, None, 400.0),
            tes4_refr(ids.ref_loose_ingr, ids.ingr_loot, None, 500.0),
            tes4_refr(ids.ref_flor, ids.flor_base, None, 600.0),
            tes4_refr(ids.ref_marker, ids.stat_base, None, 700.0),
        ]
        .concat();
        let cells = [
            tes4_cell(ids.cell_a, lbl("SynthCellA", "CelluleA"), &refs_a),
            tes4_cell(ids.cell_b, lbl("SynthCellB", "CelluleB"), &[]),
            tes4_cell(ids.cell_unvisited, lbl("SynthCellC", "CelluleC"), &[]),
        ]
        .concat();
        out.extend_from_slice(&tes4_top(b"CELL", &tes4_group(0i32.to_le_bytes(), 2, &tes4_group(0i32.to_le_bytes(), 3, &cells))));
        out
    }

    fn build_tes4_fixture(plugins: Vec<Plugin>) -> Fixture {
        let schema_dir = fnv_esm::schema::schema_dir_for(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
            fnv_esm::HeaderFormat::Tes4,
        );
        let schema = Schema::load_dir(&schema_dir).expect("tes4 schema");
        let lo = LoadOrder::new(&plugins).expect("load order");
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let table = FunctionTable::builtin().expect("builtin fn table");
        let j: Json = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("functions json");
        let data = GameData::build(&lo, &schema, table, &j, &refs);
        Fixture { data, forms, refs }
    }

    fn enter(g: &mut Game<'_>, cell: u32) {
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell));
        g.player_entered(Some(FormId(cell)));
    }

    #[test]
    fn tes4_next_whole_hour_exact_and_fractional_departure_boundaries() {
        let ids = Tes4Ids::shifted(0x800);
        let f = build_tes4_fixture(vec![Plugin::parse(&build_tes4_plugin(&ids, false, None), "Base.esm".into()).unwrap()]);
        let mut g = game(&f);
        assert!(g.is_oblivion());
        g.new_game();

        // Exact whole-hour departure: GameDaysPassed = 1.0 (hour 24.0).
        // TES4 next-whole-hour clock anchors at floor(24.0) + 1.0 = 25.0 -> due at 97.0 (73.0 h away).
        enter(&mut g, ids.cell_a);
        assert!(g.kill(FormId(ids.ref_crea_resp), Some(FormId::PLAYER_REF)));
        // Never-detached unvisited cell reports None.
        assert_eq!(g.cell_expired(FormId(ids.cell_unvisited)), None);
        // Staying in cell A for 100 h resets nothing.
        g.world.advance_hours(100.0).unwrap();
        enter(&mut g, ids.cell_a);
        assert!(g.take_cell_resets().is_empty());
        assert!(g.is_dead(FormId(ids.ref_crea_resp)));

        // Depart cell A at an exact whole hour.
        enter(&mut g, ids.cell_b);
        let depart = g.world.detached_since(FormId(ids.cell_a)).unwrap();
        assert!((f64::from(depart) * 24.0 - 124.0).abs() < 1e-2);

        // 72.0 h elapsed is NOT enough under TES4 next-whole-hour rule.
        g.world.advance_hours(72.0).unwrap();
        assert_eq!(g.cell_expired(FormId(ids.cell_a)), Some(false));
        enter(&mut g, ids.cell_a);
        assert!(g.take_cell_resets().is_empty(), "72.0 h exact must not reset TES4 cell departed on the hour");
        assert!(g.is_dead(FormId(ids.ref_crea_resp)));

        // 73.0 h elapsed IS enough, but zero reset occurs before re-entry.
        enter(&mut g, ids.cell_b);
        g.world.advance_hours(73.0).unwrap();
        assert_eq!(g.cell_expired(FormId(ids.cell_a)), Some(true));
        assert!(g.is_dead(FormId(ids.ref_crea_resp)), "must not respawn while player is in cell B");
        enter(&mut g, ids.cell_a);
        let resets = g.take_cell_resets();
        assert_eq!(resets.len(), 1);
        assert_eq!(resets[0].respawned, vec![FormId(ids.ref_crea_resp)]);
        assert!(!g.is_dead(FormId(ids.ref_crea_resp)));

        // Fractional-hour departure: advance 0.5 h (xx.5), leave A -> anchor xx + 1.0, due at xx.5 + 72.5.
        assert!(g.kill(FormId(ids.ref_crea_resp), Some(FormId::PLAYER_REF)));
        g.world.advance_hours(0.5).unwrap();
        enter(&mut g, ids.cell_b);
        g.world.advance_hours(72.0).unwrap();
        assert_eq!(g.cell_expired(FormId(ids.cell_a)), Some(false), "72.0 h from .5 is still 0.5 h short");
        g.world.advance_hours(0.5).unwrap();
        assert_eq!(g.cell_expired(FormId(ids.cell_a)), Some(true), "72.5 h from .5 reaches next_whole + 72");
        enter(&mut g, ids.cell_a);
        assert_eq!(g.take_cell_resets().len(), 1);
        assert!(!g.is_dead(FormId(ids.ref_crea_resp)));

        // f32 whole-hour rounding edge: set GameDaysPassed = 1.0 + 1.0/24.0 (25.0 h in f32).
        assert!(g.kill(FormId(ids.ref_crea_resp), Some(FormId::PLAYER_REF)));
        g.world.set_global(FormId(0x904), 1.0 + 1.0 / 24.0).unwrap();
        enter(&mut g, ids.cell_b);
        g.world.advance_hours(72.0).unwrap();
        assert_eq!(g.cell_expired(FormId(ids.cell_a)), Some(false), "f32 1.0 + 1.0/24.0 must not mis-floor");
        g.world.advance_hours(1.0).unwrap();
        assert_eq!(g.cell_expired(FormId(ids.cell_a)), Some(true));
        enter(&mut g, ids.cell_a);
        assert_eq!(g.take_cell_resets().len(), 1);
    }

    #[test]
    fn tes4_respawn_filters_crea_cont_flora_loose_refr_and_onreset() {
        let ids = Tes4Ids::shifted(0x800);
        let f = build_tes4_fixture(vec![Plugin::parse(&build_tes4_plugin(&ids, false, None), "Base.esm".into()).unwrap()]);
        let mut g = game(&f);
        g.new_game();
        enter(&mut g, ids.cell_a);

        // Kill both creatures (only one has ACBS bit 3 Respawn).
        assert!(g.kill(FormId(ids.ref_crea_resp), Some(FormId::PLAYER_REF)));
        assert!(g.kill(FormId(ids.ref_crea_stay), Some(FormId::PLAYER_REF)));
        // Swap loot -> stash in both containers (only one has DATA bit 1 Respawns).
        for c in [ids.ref_cont_resp, ids.ref_cont_safe] {
            g.world.remove_item(FormId(c), FormId(ids.ingr_loot), 1).unwrap();
            g.world.add_item(FormId(c), FormId(ids.ingr_stash), 1).unwrap();
        }
        // Harvest flora and pick up loose INGR REFR.
        let _ = g.activate(FormId::PLAYER_REF, FormId(ids.ref_flor), fnv_game::game::ActMode::Hand).unwrap();
        assert!(g.oblivion_world.flora.contains_key(&FormId(ids.ref_flor)));
        let _ = g.activate(FormId::PLAYER_REF, FormId(ids.ref_loose_ingr), fnv_game::game::ActMode::Hand).unwrap();
        assert!(g.world.peek(FormId(ids.ref_loose_ingr)).is_some_and(|s| s.deleted()));

        // Wait 73 h in safe cell B, then re-enter A.
        enter(&mut g, ids.cell_b);
        g.world.advance_hours(73.0).unwrap();
        enter(&mut g, ids.cell_a);
        let resets = g.take_cell_resets();
        assert_eq!(resets.len(), 1);
        assert_eq!(resets[0].respawned, vec![FormId(ids.ref_crea_resp)]);
        assert_eq!(resets[0].containers, vec![FormId(ids.ref_cont_resp)]);
        assert!(!g.is_dead(FormId(ids.ref_crea_resp)));
        assert!(g.is_dead(FormId(ids.ref_crea_stay)), "non-respawning CREA must stay dead");
        assert_eq!(g.world.item_count(FormId(ids.ref_cont_resp), FormId(ids.ingr_loot)).unwrap(), 1);
        assert_eq!(g.world.item_count(FormId(ids.ref_cont_resp), FormId(ids.ingr_stash)).unwrap(), 0);
        assert_eq!(g.world.item_count(FormId(ids.ref_cont_safe), FormId(ids.ingr_stash)).unwrap(), 1, "safe CONT must keep stash");
        assert!(!g.oblivion_world.flora.contains_key(&FormId(ids.ref_flor)), "harvested flora clears on cell reset");
        assert!(g.world.peek(FormId(ids.ref_loose_ingr)).is_some_and(|s| s.deleted()), "picked-up loose REFR must stay deleted");

        // OnReset fired once on the marker ref (short var 1 = nReset).
        let key = fnv_game::game::InstKey::Ref { reference: FormId(ids.ref_marker) };
        let reset_count = g.var(key, 1).num();
        assert_eq!(reset_count, 1.0, "OnReset must run once on cell reset");

        // Immediate leave + re-enter does not double-reset.
        enter(&mut g, ids.cell_b);
        enter(&mut g, ids.cell_a);
        assert!(g.take_cell_resets().is_empty());
        assert_eq!(g.var(key, 1).num(), 1.0);
    }

    #[test]
    fn tes4_gmst_override_translate_remap_and_cold_save_reload() {
        // Override plugin flips iHoursToRespawnCell -> 24, CREA_STAY -> Respawn, CONT_SAFE -> Respawns.
        let ids = Tes4Ids::shifted(0x1400);
        let base_bytes = build_tes4_plugin(&ids, true, Some(72));
        let mut over = tes4_hdr(&["Base.esm"]);
        over.extend_from_slice(&tes4_top(b"GMST", &tes4_gmst_i32(ids.cell_a + 0x91, "iHoursToRespawnCell", 24)));
        over.extend_from_slice(&tes4_top(b"CREA", &tes4_crea(ids.crea_stay, "BeteFixeOver", "Bete Override", RESPAWN, 30)));
        over.extend_from_slice(&tes4_top(b"CONT", &tes4_cont(ids.cont_safe, "CoffreSurOver", "Coffre Override", 2, ids.ingr_loot)));

        let f = build_tes4_fixture(vec![
            Plugin::parse(&base_bytes, "Base.esm".into()).unwrap(),
            Plugin::parse(&over, "Over.esp".into()).unwrap(),
        ]);
        let mut g = game(&f);
        assert!(g.is_oblivion());
        assert_eq!(g.world.respawn_hours(), 24.0);
        g.new_game();
        enter(&mut g, ids.cell_a);
        assert!(g.kill(FormId(ids.ref_crea_stay), Some(FormId::PLAYER_REF)));
        g.world.remove_item(FormId(ids.ref_cont_safe), FormId(ids.ingr_loot), 1).unwrap();
        g.world.add_item(FormId(ids.ref_cont_safe), FormId(ids.ingr_stash), 1).unwrap();
        enter(&mut g, ids.cell_b);

        // Advance 12 h, then cold-save and restore from JSON.
        g.world.advance_hours(12.0).unwrap();
        let snap: fnv_game::game::GameSnapshot =
            serde_json::from_str(&serde_json::to_string(&g.checked_snapshot().unwrap()).unwrap()).unwrap();
        let w2 = World::restore(&f.forms, &f.refs, &snap.sim).unwrap();
        let mut g2 = Game::restore(&f.data, w2, GameConfig::default(), &snap).unwrap();
        assert!(g2.world.detached_since(FormId(ids.cell_a)).is_some());

        // +12 h = 24.0 h total from whole hour: still NOT expired.
        g2.world.advance_hours(12.0).unwrap();
        assert_eq!(g2.cell_expired(FormId(ids.cell_a)), Some(false));
        // +1 h = 25.0 h total: expired under winning iHoursToRespawnCell=24 + next-whole-hour.
        g2.world.advance_hours(1.0).unwrap();
        assert_eq!(g2.cell_expired(FormId(ids.cell_a)), Some(true));
        enter(&mut g2, ids.cell_a);
        let resets = g2.take_cell_resets();
        assert_eq!(resets.len(), 1);
        assert!(resets[0].respawned.contains(&FormId(ids.ref_crea_stay)), "winning CREA override applies");
        assert!(resets[0].containers.contains(&FormId(ids.ref_cont_safe)), "winning CONT override applies");
        assert!(!g2.is_dead(FormId(ids.ref_crea_stay)));
        assert_eq!(g2.world.item_count(FormId(ids.ref_cont_safe), FormId(ids.ingr_loot)).unwrap(), 1);
    }
}
