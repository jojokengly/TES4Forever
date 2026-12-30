//! Focused synthetic regression tests for TES4 schema handoff, streamed outfits,
//! leveled creature combat/AI, targeted package dialogue, `UseItemAt` completion gating,
//! and ultrawide Classic inventory layout:
//! - TES4 `CLOT`/`LVLI`/`WEAP` schema decoding, streamed exterior outfits (before/after
//!   attach, cold reload, empty-roll & explicit-unequip controls), and winning weapon
//!   value/weight/damage tooltip coherence.
//! - Low-quadruped measured-height melee detection and shared loaded exterior hostility
//!   with LOS + interior/passive controls.
//! - Targeted `Find` package speech vs generic `GOODBYE` suppression + player exit
//!   disposition conditions (low vs normal, omitted operand).
//! - Required `UseItemAt` completion gated on accepted activation dispatch + cold
//!   reload replay guard.
//! - Ultrawide Classic book aspect cap and anchored popup clamping across viewports.

use std::collections::BTreeSet;
use std::path::PathBuf;

use fnv_combat::data::CombatForms;
use fnv_esm::raw::HeaderFormat;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_systems::OblivionPackageType;
use fnv_sim::forms::FormStore;
use fnv_sim::refs::RefTable;
use fnv_sim::{FormId, SimConfig, World};
use nvf_play::hitvol::HitVolumes;
use nvf_play::phys::PhysState;

use crate::ai::{
    commit_tes4_package_activations_and_completions, finish_tes4_package, same_space_as_player,
    step_scripted_ai_with_nav_doors_and_portals, OblivionAiSystemState, OblivionCombatDisposition,
    OblivionNpcAiState,
};
use crate::nav::OblivionNavMode;
use crate::oblivion_combat::detect_melee_target;
use crate::oblivion_menu::{
    classic_book_layout, inventory::ITEM_POPUP_WIDTH_PX, magic::SPELL_POPUP_WIDTH_PX, OblivionTab,
};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn tes4_schema() -> Schema {
    Schema::load_dir(repo_root().join("schemas").join("oblivion")).expect("load schemas/oblivion")
}

fn fnv_schema() -> Schema {
    Schema::load_dir(repo_root().join("schemas").join("fnv")).expect("load schemas/fnv")
}

fn build_game_data(lo: &LoadOrder<'_>, schema: &Schema, refs: &RefTable) -> GameData {
    let functions = repo_root().join("schemas").join("script").join("functions.json");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
    GameData::build(
        lo,
        schema,
        fnv_script::FunctionTable::load(&functions).unwrap(),
        &json,
        refs,
    )
}

fn make_phys() -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
        Default::default(),
    ));
    phys
}

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec20(sig: &[u8; 4], flags: u32, id: u32, subs: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = subs.iter().flatten().copied().collect();
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&body);
    out
}

fn grup20(label: [u8; 4], gtype: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn tes4_plugin(name: &str, masters: &[&str], groups: &[Vec<u8>]) -> Plugin {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&0.8f32.to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut tes4_subs = vec![sub(b"HEDR", &hedr)];
    for m in masters {
        let mut b = m.as_bytes().to_vec();
        b.push(0);
        tes4_subs.push(sub(b"MAST", &b));
        tes4_subs.push(sub(b"DATA", &0u64.to_le_bytes()));
    }
    let mut raw = rec20(b"TES4", if masters.is_empty() { 1 } else { 0 }, 0, &tes4_subs);
    for g in groups {
        raw.extend_from_slice(g);
    }
    let plugin = Plugin::parse(&raw, name.to_string()).expect("parse synthetic TES4 plugin");
    assert_eq!(plugin.format, HeaderFormat::Tes4);
    plugin
}

fn cstr(s: &str) -> Vec<u8> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    b
}

/// Build a canonical 30-byte TES4 `WEAP.DATA`:
/// `type(u32), speed(f32), reach(f32), flags(u32), value(u32), health(u32), weight(f32), damage(u16)`.
#[allow(clippy::too_many_arguments)]
fn tes4_weap_data(
    ty: u32,
    speed: f32,
    reach: f32,
    flags: u32,
    value: u32,
    health: u32,
    weight: f32,
    damage: u16,
) -> Vec<u8> {
    let mut b = Vec::with_capacity(30);
    b.extend_from_slice(&ty.to_le_bytes());
    b.extend_from_slice(&speed.to_le_bytes());
    b.extend_from_slice(&reach.to_le_bytes());
    b.extend_from_slice(&flags.to_le_bytes());
    b.extend_from_slice(&value.to_le_bytes());
    b.extend_from_slice(&health.to_le_bytes());
    b.extend_from_slice(&weight.to_le_bytes());
    b.extend_from_slice(&damage.to_le_bytes());
    b
}

/// Build a canonical TES4 `CLOT` with `BMDT` + 8-byte `DATA` (value, weight).
fn tes4_clot(
    id: u32,
    edid: &str,
    full: &str,
    biped_mask: u32,
    model: &str,
    value: u32,
    weight: f32,
) -> Vec<u8> {
    let mut data = Vec::with_capacity(8);
    data.extend_from_slice(&value.to_le_bytes());
    data.extend_from_slice(&weight.to_le_bytes());
    rec20(
        b"CLOT",
        0,
        id,
        &[
            sub(b"EDID", &cstr(edid)),
            sub(b"FULL", &cstr(full)),
            sub(b"BMDT", &biped_mask.to_le_bytes()),
            sub(b"MODL", &cstr(model)),
            sub(b"DATA", &data),
        ],
    )
}

fn tes4_npc(id: u32, edid: &str, full: &str, personality: u8, cntos: &[(u32, i32)]) -> Vec<u8> {
    let mut acbs = [0u8; 16];
    acbs[10..12].copy_from_slice(&5u16.to_le_bytes()); // level = 5
    let mut data = [40u8; 33];
    data[31] = personality;
    let mut subs = vec![
        sub(b"EDID", &cstr(edid)),
        sub(b"FULL", &cstr(full)),
        sub(b"ACBS", &acbs),
        sub(b"DATA", &data),
    ];
    for &(item, count) in cntos {
        let mut c = Vec::with_capacity(8);
        c.extend_from_slice(&item.to_le_bytes());
        c.extend_from_slice(&count.to_le_bytes());
        subs.push(sub(b"CNTO", &c));
    }
    rec20(b"NPC_", 0, id, &subs)
}

fn tes4_lvli(id: u32, edid: &str, chance_none: u8, entries: &[(u16, u32, u16)]) -> Vec<u8> {
    let mut subs = vec![sub(b"EDID", &cstr(edid)), sub(b"LVLD", &[chance_none])];
    for &(level, item, count) in entries {
        let mut lvlo = Vec::with_capacity(12);
        lvlo.extend_from_slice(&level.to_le_bytes());
        lvlo.extend_from_slice(&0u16.to_le_bytes());
        lvlo.extend_from_slice(&item.to_le_bytes());
        lvlo.extend_from_slice(&count.to_le_bytes());
        lvlo.extend_from_slice(&0u16.to_le_bytes());
        subs.push(sub(b"LVLO", &lvlo));
    }
    rec20(b"LVLI", 0, id, &subs)
}

fn tes4_achr(id: u32, base: u32, pos: [f32; 3]) -> Vec<u8> {
    let mut p = Vec::with_capacity(24);
    for v in pos {
        p.extend_from_slice(&v.to_le_bytes());
    }
    for _ in 0..3 {
        p.extend_from_slice(&0f32.to_le_bytes());
    }
    rec20(b"ACHR", 0, id, &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &p)])
}

#[test]
fn b89_b90_b96_tes4_schema_decodes_clot_and_weap_and_streamed_outfits_survive_cold_reload() {
    const CLOT_SHIRT: u32 = 0x0000_0901;
    const CLOT_PANTS: u32 = 0x0000_0902;
    const LVLI_INNER: u32 = 0x0000_0903;
    const LVLI_OUTER: u32 = 0x0000_0904;
    const LVLI_EMPTY: u32 = 0x0000_0905;
    const WEAP_SWORD: u32 = 0x0000_0906;
    const WEAP_ZERO: u32 = 0x0000_0907;
    const MISC_TRINKET: u32 = 0x0000_0908;
    const NPC_DRESSED: u32 = 0x0000_0910;
    const NPC_EMPTY_ROLL: u32 = 0x0000_0911;
    const REF_DRESSED: u32 = 0x0000_0920;
    const REF_EMPTY: u32 = 0x0000_0921;
    const CELL_EXT: u32 = 0x0000_0930;

    let shirt = tes4_clot(
        CLOT_SHIRT,
        "SynthTunic",
        "Woven Tunic",
        1 << 2,
        "clothes\\tunic.nif",
        15,
        2.0,
    );
    let pants = tes4_clot(
        CLOT_PANTS,
        "SynthTrousers",
        "Linen Trousers",
        1 << 3,
        "clothes\\trousers.nif",
        12,
        1.5,
    );
    let lvli_inner = tes4_lvli(LVLI_INNER, "SynthInnerLvli", 0, &[(1, CLOT_PANTS, 1)]);
    let lvli_outer = tes4_lvli(LVLI_OUTER, "SynthOuterLvli", 0, &[(1, LVLI_INNER, 1)]);
    let lvli_empty = tes4_lvli(LVLI_EMPTY, "SynthEmptyLvli", 100, &[(1, CLOT_SHIRT, 1)]);
    let sword = rec20(
        b"WEAP",
        0,
        WEAP_SWORD,
        &[
            sub(b"EDID", &cstr("SynthBlade")),
            sub(b"FULL", &cstr("Translated Blade")),
            sub(b"MODL", &cstr("weapons\\blade.nif")),
            sub(b"DATA", &tes4_weap_data(0, 1.0, 1.0, 0, 40, 154, 18.0, 11)),
        ],
    );
    let zero_weap = rec20(
        b"WEAP",
        0,
        WEAP_ZERO,
        &[
            sub(b"EDID", &cstr("SynthZeroBlade")),
            sub(b"FULL", &cstr("Practice Stick")),
            sub(b"MODL", &cstr("weapons\\stick.nif")),
            sub(b"DATA", &tes4_weap_data(0, 1.0, 1.0, 0, 0, 10, 1.0, 0)),
        ],
    );
    let mut misc_data = Vec::with_capacity(8);
    misc_data.extend_from_slice(&5u32.to_le_bytes());
    misc_data.extend_from_slice(&0.5f32.to_le_bytes());
    let misc = rec20(
        b"MISC",
        0,
        MISC_TRINKET,
        &[
            sub(b"EDID", &cstr("SynthMisc")),
            sub(b"FULL", &cstr("Pewter Cup")),
            sub(b"DATA", &misc_data),
        ],
    );
    let npc_dressed = tes4_npc(
        NPC_DRESSED,
        "SynthTraveler",
        "Traveler",
        50,
        &[(CLOT_SHIRT, 1), (LVLI_OUTER, 1)],
    );
    let npc_empty = tes4_npc(
        NPC_EMPTY_ROLL,
        "SynthChanceNone",
        "Empty Roll",
        50,
        &[(LVLI_EMPTY, 1)],
    );

    let cell_rec = rec20(b"CELL", 0, CELL_EXT, &[sub(b"EDID", &cstr("SynthExt"))]);
    let refs_body = [
        tes4_achr(REF_DRESSED, NPC_DRESSED, [100.0, 0.0, 0.0]),
        tes4_achr(REF_EMPTY, NPC_EMPTY_ROLL, [200.0, 0.0, 0.0]),
    ]
    .concat();
    let cell_group = grup20(
        *b"CELL",
        0,
        &[
            cell_rec,
            grup20(
                CELL_EXT.to_le_bytes(),
                6,
                &grup20(CELL_EXT.to_le_bytes(), 9, &refs_body),
            ),
        ]
        .concat(),
    );

    let base_plugin = tes4_plugin(
        "SynthBase.esm",
        &[],
        &[
            grup20(*b"CLOT", 0, &[shirt, pants].concat()),
            grup20(*b"LVLI", 0, &[lvli_inner, lvli_outer, lvli_empty].concat()),
            grup20(*b"WEAP", 0, &[sword, zero_weap].concat()),
            grup20(*b"MISC", 0, &[misc].concat()),
            grup20(*b"NPC_", 0, &[npc_dressed, npc_empty].concat()),
            cell_group,
        ],
    );
    let override_sword = rec20(
        b"WEAP",
        0,
        WEAP_SWORD,
        &[
            sub(b"EDID", &cstr("SynthBlade")),
            sub(b"FULL", &cstr("Tempered Blade")),
            sub(b"MODL", &cstr("weapons\\blade.nif")),
            sub(b"DATA", &tes4_weap_data(0, 1.1, 1.0, 0, 95, 220, 16.5, 23)),
        ],
    );
    let override_plugin = tes4_plugin(
        "SynthOverride.esp",
        &["SynthBase.esm"],
        &[grup20(*b"WEAP", 0, &override_sword)],
    );

    let obl = tes4_schema();
    let fnv = fnv_schema();

    // Control: decoding TES4 with FNV schema reproduces the reload mismatch
    // (CLOT has no slots and WEAP value/damage decode as 0).
    let base_slice = [base_plugin];
    let lo_base = LoadOrder::new(&base_slice).expect("load order");
    let wrong_forms = FormStore::build(&lo_base, &fnv);
    let wrong_combat = CombatForms::build(&lo_base, &fnv);
    assert_eq!(wrong_forms.item(FormId(CLOT_SHIRT)).and_then(|i| i.slots).unwrap_or(0), 0);
    assert_eq!(wrong_forms.item(FormId(WEAP_SWORD)).and_then(|i| i.value), Some(0));
    assert_eq!(wrong_combat.weapons.get(&FormId(WEAP_SWORD)).map(|w| w.base_damage), Some(0));

    // Under `schemas/oblivion`, CLOT slots and WEAP stats decode accurately.
    let forms = FormStore::build(&lo_base, &obl);
    let combat = CombatForms::build(&lo_base, &obl);
    let refs = RefTable::build(&lo_base, &obl);
    assert_eq!(forms.item(FormId(CLOT_SHIRT)).and_then(|i| i.slots), Some(1 << 2));
    assert_eq!(forms.item(FormId(CLOT_PANTS)).and_then(|i| i.slots), Some(1 << 3));
    let sword_item = forms.item(FormId(WEAP_SWORD)).expect("WEAP item");
    assert_eq!(sword_item.value, Some(40));
    assert_eq!(sword_item.weight, Some(18.0));
    assert_eq!(combat.weapons.get(&FormId(WEAP_SWORD)).map(|w| w.base_damage), Some(11));
    // Genuine zero-stat weapon retains 0; non-weapon MISC omits weapon damage.
    assert_eq!(forms.item(FormId(WEAP_ZERO)).and_then(|i| i.value), Some(0));
    assert_eq!(combat.weapons.get(&FormId(WEAP_ZERO)).map(|w| w.base_damage), Some(0));
    assert!(!combat.weapons.contains_key(&FormId(MISC_TRINKET)));

    // Direct CLOT + nested LVLI produce identical equipped garments before/after outfit()
    // and survive cold snapshot/hydrate reload without rerolling; chance-none and explicit
    // unequip stay empty (never refilled).
    let mut sim = World::new(&forms, &refs, SimConfig::default());
    let _ = sim.item_count(FormId(REF_DRESSED), FormId(CLOT_SHIRT)).unwrap();
    let pre_outfit = sim.equipment(FormId(REF_DRESSED)).expect("pre-outfit equipment");
    assert!(pre_outfit.contains(&FormId(CLOT_SHIRT)), "direct CLOT equipped: {pre_outfit:?}");
    assert!(pre_outfit.contains(&FormId(CLOT_PANTS)), "nested LVLI CLOT equipped: {pre_outfit:?}");
    assert!(sim.outfit(FormId(REF_DRESSED)).unwrap());
    let post_outfit = sim.equipment(FormId(REF_DRESSED)).expect("post-outfit equipment");
    assert_eq!(post_outfit, pre_outfit);

    let snap = sim.snapshot();
    let mut reloaded = World::restore(&forms, &refs, &snap).unwrap();
    assert_eq!(reloaded.equipment(FormId(REF_DRESSED)), Some(post_outfit.clone()));

    // Chance-none empty roll stays empty.
    let _ = reloaded.item_count(FormId(REF_EMPTY), FormId(CLOT_SHIRT)).unwrap();
    let _ = reloaded.outfit(FormId(REF_EMPTY)).unwrap();
    assert_eq!(reloaded.equipment(FormId(REF_EMPTY)), Some(Vec::new()));

    // Explicit unequip removes garments and stays empty across a second cold reload.
    for item in post_outfit {
        let _ = reloaded.unequip(FormId(REF_DRESSED), item);
    }
    assert_eq!(reloaded.equipment(FormId(REF_DRESSED)), Some(Vec::new()));
    let snap2 = reloaded.snapshot();
    let reloaded2 = World::restore(&forms, &refs, &snap2).unwrap();
    assert_eq!(reloaded2.equipment(FormId(REF_DRESSED)), Some(Vec::new()));

    // Swapping the winning plugin updates decoded value/weight/damage coherently.
    let [base_plugin] = base_slice;
    let ovr_slice = [base_plugin, override_plugin];
    let lo_ovr = LoadOrder::new(&ovr_slice).expect("override load order");
    let ovr_forms = FormStore::build(&lo_ovr, &obl);
    let ovr_combat = CombatForms::build(&lo_ovr, &obl);
    assert_eq!(ovr_forms.item(FormId(WEAP_SWORD)).and_then(|i| i.value), Some(95));
    assert_eq!(ovr_forms.item(FormId(WEAP_SWORD)).and_then(|i| i.weight), Some(16.5));
    assert_eq!(ovr_combat.weapons.get(&FormId(WEAP_SWORD)).map(|w| w.base_damage), Some(23));
}

#[test]
fn b91_quadruped_measured_height_melee_and_cross_cell_exterior_hostility_respect_los_and_controls() {
    // 1. Low quadruped (`height = 36`) melee aim hits at torso height (`feet + 18`) instead of
    //    aiming over its back at hardcoded `feet + 64`.
    let wolf_id = 0x0000_0A01u32;
    let mut phys = make_phys();
    phys.actor_heights.insert(wolf_id, 36.0);
    let mut hitvols = HitVolumes::default();
    hitvols.living.push((wolf_id, [100.0, 0.0, 0.0]));

    let origin = [0.0, 0.0, 40.0];
    let to_wolf = [100.0_f32, 0.0, -22.0];
    let len = (to_wolf[0] * to_wolf[0] + to_wolf[2] * to_wolf[2]).sqrt();
    let look = [to_wolf[0] / len, 0.0, to_wolf[2] / len];
    let hit = detect_melee_target(origin, look, 140.0, Some(&mut phys), Some(&hitvols), None, None);
    assert_eq!(hit.map(|(id, _)| id), Some(FormId(wolf_id)));
    let (_, pt) = hit.unwrap();
    assert!(
        (pt[2] - 18.0).abs() < 1.0,
        "low quadruped aim center must track measured half-height (18), got {pt:?}"
    );

    // 2. Hostile creature in an adjacent loaded exterior cell engages across the cell seam
    //    when LOS is clear, is blocked by a solid wall, and never engages when passive, in
    //    a separate interior, or in an unloaded/other world cell.
    let ext_player_cell = 0x2001u32;
    let ext_adjacent_cell = 0x2002u32;
    let unloaded_other_cell = 0x2099u32;
    let hostile_wolf = FormId(0x0000_0A10);
    let passive_deer = FormId(0x0000_0A11);
    let far_world_wolf = FormId(0x0000_0A12);

    let mk_creature = |id: FormId, cell: u32, pos: [f32; 3], aggression: u8| OblivionNpcAiState {
        form_id: id,
        cell_id: cell,
        pos,
        is_creature: true,
        aggression,
        confidence: 100,
        move_speed: 200.0,
        ..Default::default()
    };

    let mut state = OblivionAiSystemState {
        player_cell_id: ext_player_cell,
        player_in_exterior: true,
        loaded_exterior_cells: BTreeSet::from([ext_player_cell, ext_adjacent_cell]),
        player_pos: [0.0, 0.0, 0.0],
        ..Default::default()
    };
    assert!(same_space_as_player(&state, ext_adjacent_cell));
    assert!(!same_space_as_player(&state, unloaded_other_cell));

    state.npcs.insert(hostile_wolf, mk_creature(hostile_wolf, ext_adjacent_cell, [90.0, 0.0, 0.0], 95));
    state.npcs.insert(passive_deer, mk_creature(passive_deer, ext_adjacent_cell, [90.0, 40.0, 0.0], 5));
    state.npcs.insert(far_world_wolf, mk_creature(far_world_wolf, unloaded_other_cell, [90.0, -40.0, 0.0], 95));

    // Open exterior LOS: adjacent hostile wolf engages & starts melee windup; passive & unloaded stay idle.
    let mut open_phys = make_phys();
    step_scripted_ai_with_nav_doors_and_portals(
        &mut state,
        0.1,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        fnv_nav::Space::World(0x3C),
        Some(&mut open_phys),
        None,
        |_| &[],
        |_| &[],
    );
    assert_eq!(state.npcs[&hostile_wolf].current_disposition, OblivionCombatDisposition::Hostile);
    assert!(state.npcs[&hostile_wolf].combat_target_player, "adjacent exterior wolf must engage player");
    assert!(!state.pending_melee_windups.is_empty(), "adjacent melee-range wolf must initiate windup");
    assert!(!state.npcs[&passive_deer].combat_target_player, "passive creature must stay non-hostile");
    assert!(!state.npcs[&far_world_wolf].combat_target_player, "unloaded/other-world creature must not engage");

    // Solid wall between adjacent-cell wolf and player blocks unprovoked cross-cell LOS engagement.
    let mut walled_phys = make_phys();
    let verts = [
        [50.0, -200.0, -20.0],
        [50.0, 200.0, -20.0],
        [50.0, 200.0, 200.0],
        [50.0, -200.0, 200.0],
    ];
    let tris = [[0, 1, 2], [0, 2, 3], [0, 2, 1], [0, 3, 2]];
    assert!(walled_phys.world.add_static_trimesh(0x9999, &verts, &tris));
    let mut walled_state = OblivionAiSystemState {
        player_cell_id: ext_player_cell,
        player_in_exterior: true,
        loaded_exterior_cells: BTreeSet::from([ext_player_cell, ext_adjacent_cell]),
        player_pos: [0.0, 0.0, 0.0],
        ..Default::default()
    };
    walled_state.npcs.insert(hostile_wolf, mk_creature(hostile_wolf, ext_adjacent_cell, [200.0, 0.0, 0.0], 95));
    step_scripted_ai_with_nav_doors_and_portals(
        &mut walled_state,
        0.1,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        fnv_nav::Space::World(0x3C),
        Some(&mut walled_phys),
        None,
        |_| &[],
        |_| &[],
    );
    assert!(
        !walled_state.npcs[&hostile_wolf].combat_target_player,
        "solid wall must block unprovoked cross-cell exterior engagement"
    );

    // Separate interior cells never share exterior space.
    let mut interior_state = OblivionAiSystemState {
        player_cell_id: 0x3001,
        player_in_exterior: false,
        loaded_exterior_cells: BTreeSet::from([0x3001, 0x3002]),
        player_pos: [0.0, 0.0, 0.0],
        ..Default::default()
    };
    assert!(!same_space_as_player(&interior_state, 0x3002));
    interior_state.npcs.insert(hostile_wolf, mk_creature(hostile_wolf, 0x3002, [80.0, 0.0, 0.0], 95));
    step_scripted_ai_with_nav_doors_and_portals(
        &mut interior_state,
        0.1,
        |_| (false, false),
        OblivionNavMode::ClassicPgrd,
        fnv_nav::Space::Interior(0x3001),
        None,
        None,
        |_| &[],
        |_| &[],
    );
    assert!(!interior_state.npcs[&hostile_wolf].combat_target_player);
}

#[test]
fn b94_find_completion_suppresses_generic_goodbye_while_preserving_targeted_lines_and_player_exits() {
    const QUST_GEN: u32 = 0x0000_0B01;
    const DIAL_GOODBYE: u32 = 0x0000_0B02;
    const INFO_CURT: u32 = 0x0000_0B03;
    const INFO_FRIENDLY: u32 = 0x0000_0B04;
    const INFO_TARGETED: u32 = 0x0000_0B05;
    const NPC_GUARD_A: u32 = 0x0000_0B10;
    const NPC_GUARD_B: u32 = 0x0000_0B11;
    const NPC_SPECIAL_TARGET: u32 = 0x0000_0B12;
    const REF_GUARD_A: u32 = 0x0000_0B20;
    const REF_GUARD_B: u32 = 0x0000_0B21;
    const REF_SPECIAL: u32 = 0x0000_0B22;
    const PACK_FIND_RELIEF: u32 = 0x0000_0B30;
    const PACK_FIND_TARGETED: u32 = 0x0000_0B31;
    const CELL_ID: u32 = 0x0000_0B40;

    fn ctda(op_byte: u8, val: f32, func: u16, p1: u32) -> Vec<u8> {
        let mut b = Vec::with_capacity(24);
        b.push(op_byte);
        b.extend_from_slice(&[0u8; 3]);
        b.extend_from_slice(&val.to_le_bytes());
        b.extend_from_slice(&(func as u32).to_le_bytes());
        b.extend_from_slice(&p1.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        sub(b"CTDA", &b)
    }

    fn info_rec(id: u32, qsti: u32, text: &str, conds: Vec<Vec<u8>>) -> Vec<u8> {
        let mut subs = vec![
            sub(b"DATA", &[1, 0, 1]), // type=Conversation, flags=Goodbye
            sub(b"QSTI", &qsti.to_le_bytes()),
            sub(b"TRDT", &[0u8; 16]),
            sub(b"NAM1", &cstr(text)),
        ];
        subs.extend(conds);
        rec20(b"INFO", 0, id, &subs)
    }

    fn find_pack(id: u32, edid: &str, target_ref: u32) -> Vec<u8> {
        let mut pkdt = [0u8; 8];
        pkdt[0..4].copy_from_slice(&0x0000_0404u32.to_le_bytes()); // MUST_COMPLETE | ONCE_PER_DAY
        pkdt[4] = 0; // Find
        let mut ptdt = Vec::with_capacity(12);
        ptdt.extend_from_slice(&0u32.to_le_bytes()); // Reference
        ptdt.extend_from_slice(&target_ref.to_le_bytes());
        ptdt.extend_from_slice(&100i32.to_le_bytes());
        rec20(
            b"PACK",
            0,
            id,
            &[sub(b"EDID", &cstr(edid)), sub(b"PKDT", &pkdt), sub(b"PTDT", &ptdt)],
        )
    }

    let qust = rec20(
        b"QUST",
        0,
        QUST_GEN,
        &[sub(b"EDID", &cstr("SynthGeneric")), sub(b"DATA", &[1u8, 50])], // start game enabled
    );
    let dial = rec20(
        b"DIAL",
        0,
        DIAL_GOODBYE,
        &[sub(b"EDID", &cstr("GOODBYE")), sub(b"DATA", &[1u8])], // Conversation
    );
    let info_targeted = info_rec(
        INFO_TARGETED,
        QUST_GEN,
        "Report received, commander.",
        vec![ctda(0x02, 1.0, 72, NPC_SPECIAL_TARGET)], // == 1, RunOn::Target, GetIsID
    );
    let info_curt = info_rec(
        INFO_CURT,
        QUST_GEN,
        "Curt generic farewell.",
        vec![ctda(0x80, 20.0, 76, 0)], // < 20, omitted operand 0, GetDisposition
    );
    let info_friendly = info_rec(
        INFO_FRIENDLY,
        QUST_GEN,
        "Warm generic farewell.",
        vec![ctda(0x60, 30.0, 76, 0)], // >= 30, omitted operand 0, GetDisposition
    );
    let dial_group = grup20(
        *b"DIAL",
        0,
        &[
            dial,
            grup20(
                DIAL_GOODBYE.to_le_bytes(),
                7,
                &[info_targeted, info_curt, info_friendly].concat(),
            ),
        ]
        .concat(),
    );
    let npcs = [
        tes4_npc(NPC_GUARD_A, "SynthGuardA", "Guard A", 50, &[]),
        tes4_npc(NPC_GUARD_B, "SynthGuardB", "Guard B", 50, &[]),
        tes4_npc(NPC_SPECIAL_TARGET, "SynthCommander", "Commander", 50, &[]),
    ]
    .concat();
    let packs = [
        find_pack(PACK_FIND_RELIEF, "SynthGuardRelief", REF_GUARD_B),
        find_pack(PACK_FIND_TARGETED, "SynthReportToCommander", REF_SPECIAL),
    ]
    .concat();
    let cell_rec = rec20(b"CELL", 0, CELL_ID, &[sub(b"EDID", &cstr("SynthPlaza"))]);
    let refs_body = [
        tes4_achr(REF_GUARD_A, NPC_GUARD_A, [0.0, 0.0, 0.0]),
        tes4_achr(REF_GUARD_B, NPC_GUARD_B, [40.0, 0.0, 0.0]),
        tes4_achr(REF_SPECIAL, NPC_SPECIAL_TARGET, [80.0, 0.0, 0.0]),
    ]
    .concat();
    let cell_group = grup20(
        *b"CELL",
        0,
        &[
            cell_rec,
            grup20(CELL_ID.to_le_bytes(), 6, &grup20(CELL_ID.to_le_bytes(), 9, &refs_body)),
        ]
        .concat(),
    );

    let plugin = tes4_plugin(
        "SynthFindSpeech.esm",
        &[],
        &[
            grup20(*b"QUST", 0, &qust),
            grup20(*b"NPC_", 0, &npcs),
            grup20(*b"PACK", 0, &packs),
            dial_group,
            cell_group,
        ],
    );
    let schema = tes4_schema();
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("load order");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = build_game_data(&lo, &schema, &refs);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.start_quest(FormId(QUST_GEN));

    // 1. Generic guard shift-relief Find completion must speak ZERO GOODBYE lines (even if low disposition!).
    g.extra.entry(FormId(REF_GUARD_A)).or_default().dispositions.insert(FormId(REF_GUARD_B), 5.0);
    g.extra.entry(FormId(REF_GUARD_A)).or_default().current_package = Some(FormId(PACK_FIND_RELIEF));
    finish_tes4_package(&mut g, FormId(REF_GUARD_A), FormId(PACK_FIND_RELIEF));
    assert!(
        g.speech.is_empty(),
        "non-dialogue Find completion must not bark generic GOODBYE: {:?}",
        g.speech
    );

    // 2. Even a GOODBYE INFO with a RunOn::Target condition matching the Find target must NOT
    //    fire on nonplayer Find completion without an explicit authored speech link.
    g.extra.entry(FormId(REF_GUARD_A)).or_default().current_package = Some(FormId(PACK_FIND_TARGETED));
    finish_tes4_package(&mut g, FormId(REF_GUARD_A), FormId(PACK_FIND_TARGETED));
    assert!(
        g.speech.is_empty(),
        "unrelated target-matching GOODBYE must not fire on Find without an explicit speech link: {:?}",
        g.speech
    );

    // 3. Explicit authored SayTo still speaks target-conditioned lines cleanly.
    assert_eq!(
        g.say(FormId(REF_GUARD_A), Some(FormId(REF_SPECIAL)), FormId(DIAL_GOODBYE), true),
        Some(FormId(INFO_TARGETED))
    );
    g.speech.clear();

    // 4. Legitimate player dialogue GOODBYE exits obey disposition conditions cleanly:
    //    normal disposition -> INFO_FRIENDLY; explicit low override (10) -> INFO_CURT.
    assert_eq!(
        g.say(FormId(REF_GUARD_A), Some(FormId::PLAYER_REF), FormId(DIAL_GOODBYE), true),
        Some(FormId(INFO_FRIENDLY))
    );
    g.speech.clear();
    g.extra.entry(FormId(REF_GUARD_A)).or_default().dispositions.insert(FormId::PLAYER_REF, 10.0);
    assert_eq!(
        g.say(FormId(REF_GUARD_A), Some(FormId::PLAYER_REF), FormId(DIAL_GOODBYE), true),
        Some(FormId(INFO_CURT))
    );
}

#[test]
fn b95_required_use_item_at_completion_ties_to_accepted_activation_and_guards_reload() {
    const NPC_BASE: u32 = 0x0000_0C01;
    const ACTI_BASE: u32 = 0x0000_0C02;
    const NPC_REF: u32 = 0x0000_0C10;
    const SWITCH_REF: u32 = 0x0000_0C11;
    const OTHER_SWITCH_REF: u32 = 0x0000_0C12;
    const MISSING_TARGET: u32 = 0x0000_0C99;
    const PACK_USE: u32 = 0x0000_0C20;
    const CELL_ID: u32 = 0x0000_0C30;

    let mut pkdt = [0u8; 8];
    pkdt[0..4].copy_from_slice(&0x0000_0004u32.to_le_bytes()); // MUST_COMPLETE
    pkdt[4] = 8; // UseItemAt
    let mut ptdt = Vec::with_capacity(12);
    ptdt.extend_from_slice(&0u32.to_le_bytes());
    ptdt.extend_from_slice(&SWITCH_REF.to_le_bytes());
    ptdt.extend_from_slice(&1i32.to_le_bytes());
    let pack = rec20(
        b"PACK",
        0,
        PACK_USE,
        &[sub(b"EDID", &cstr("SynthUseSwitch")), sub(b"PKDT", &pkdt), sub(b"PTDT", &ptdt)],
    );
    let acti = rec20(b"ACTI", 0, ACTI_BASE, &[sub(b"EDID", &cstr("SynthSwitch"))]);
    let npc = tes4_npc(NPC_BASE, "SynthActor", "Actor", 50, &[]);
    let cell = rec20(b"CELL", 0, CELL_ID, &[sub(b"EDID", &cstr("SynthRoom"))]);
    let switch_refr = rec20(
        b"REFR",
        0,
        SWITCH_REF,
        &[sub(b"NAME", &ACTI_BASE.to_le_bytes()), sub(b"DATA", &[0u8; 24])],
    );
    let other_refr = rec20(
        b"REFR",
        0,
        OTHER_SWITCH_REF,
        &[sub(b"NAME", &ACTI_BASE.to_le_bytes()), sub(b"DATA", &[0u8; 24])],
    );
    let refs_body = [
        tes4_achr(NPC_REF, NPC_BASE, [0.0, 0.0, 0.0]),
        switch_refr,
        other_refr,
    ]
    .concat();
    let cell_group = grup20(
        *b"CELL",
        0,
        &[
            cell,
            grup20(CELL_ID.to_le_bytes(), 6, &grup20(CELL_ID.to_le_bytes(), 9, &refs_body)),
        ]
        .concat(),
    );

    let plugin = tes4_plugin(
        "SynthUseItemAt.esm",
        &[],
        &[
            grup20(*b"NPC_", 0, &npc),
            grup20(*b"ACTI", 0, &acti),
            grup20(*b"PACK", 0, &pack),
            cell_group,
        ],
    );
    let schema = tes4_schema();
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("load order");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = build_game_data(&lo, &schema, &refs);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    g.extra.entry(FormId(NPC_REF)).or_default().current_package = Some(FormId(PACK_USE));

    let mut ai_state = OblivionAiSystemState::default();
    ai_state.npcs.insert(
        FormId(NPC_REF),
        OblivionNpcAiState {
            form_id: FormId(NPC_REF),
            cell_id: CELL_ID,
            authoritative_package_id: Some(FormId(PACK_USE)),
            current_package: Some(OblivionPackageType::UseItemAt),
            reported_goal_met_pkg: Some(FormId(PACK_USE)),
            ..Default::default()
        },
    );

    // 1. Injected activation error (missing/unplaced target) must NOT mark package_goal_met
    //    and must clear reported_goal_met_pkg so the actor can retry.
    let err_res = commit_tes4_package_activations_and_completions(
        &mut g,
        &mut ai_state,
        vec![(FormId(NPC_REF), FormId(MISSING_TARGET), FormId(PACK_USE))],
        vec![(FormId(NPC_REF), FormId(PACK_USE))],
    );
    assert_eq!(err_res.len(), 1);
    assert!(err_res[0].2.is_err());
    assert!(
        !g.extra[&FormId(NPC_REF)].package_goal_met,
        "failed UseItemAt activation must not complete the package"
    );
    assert_eq!(ai_state.npcs[&FormId(NPC_REF)].reported_goal_met_pkg, None);

    // 2. Mismatched queued target (OTHER_SWITCH_REF != PACK_USE's SWITCH_REF) must be rejected
    //    without completing the package.
    ai_state.npcs.get_mut(&FormId(NPC_REF)).unwrap().reported_goal_met_pkg = Some(FormId(PACK_USE));
    let mismatch_res = commit_tes4_package_activations_and_completions(
        &mut g,
        &mut ai_state,
        vec![(FormId(NPC_REF), FormId(OTHER_SWITCH_REF), FormId(PACK_USE))],
        vec![(FormId(NPC_REF), FormId(PACK_USE))],
    );
    assert_eq!(mismatch_res.len(), 1);
    assert!(mismatch_res[0].2.is_err());
    assert!(!g.extra[&FormId(NPC_REF)].package_goal_met);
    assert_eq!(ai_state.npcs[&FormId(NPC_REF)].reported_goal_met_pkg, None);

    // 3. Pre-dispatch refusal returning Ok({"result": "destroyed"}) must NOT mark
    //    package_goal_met or persist goal completion across snapshot/restore!
    g.extra.entry(FormId(SWITCH_REF)).or_default().destroyed = true;
    ai_state.npcs.get_mut(&FormId(NPC_REF)).unwrap().reported_goal_met_pkg = Some(FormId(PACK_USE));
    let refused_res = commit_tes4_package_activations_and_completions(
        &mut g,
        &mut ai_state,
        vec![(FormId(NPC_REF), FormId(SWITCH_REF), FormId(PACK_USE))],
        vec![(FormId(NPC_REF), FormId(PACK_USE))],
    );
    assert_eq!(refused_res.len(), 1);
    assert!(refused_res[0].2.is_err(), "destroyed refusal must be treated as failure");
    assert!(
        !g.extra[&FormId(NPC_REF)].package_goal_met,
        "pre-dispatch destroyed refusal must not complete the package"
    );
    assert_eq!(ai_state.npcs[&FormId(NPC_REF)].reported_goal_met_pkg, None);
    let refused_snap = g.snapshot();
    let refused_world = World::restore(&forms, &refs, &g.world.snapshot()).unwrap();
    let refused_restored = Game::restore(&data, refused_world, GameConfig::default(), &refused_snap).unwrap();
    assert!(!refused_restored.extra[&FormId(NPC_REF)].package_goal_met);

    // 4. Valid non-destroyed switch target accepts activation and marks package_goal_met once.
    g.extra.entry(FormId(SWITCH_REF)).or_default().destroyed = false;
    ai_state.npcs.get_mut(&FormId(NPC_REF)).unwrap().reported_goal_met_pkg = Some(FormId(PACK_USE));
    let ok_res = commit_tes4_package_activations_and_completions(
        &mut g,
        &mut ai_state,
        vec![(FormId(NPC_REF), FormId(SWITCH_REF), FormId(PACK_USE))],
        vec![(FormId(NPC_REF), FormId(PACK_USE))],
    );
    assert_eq!(ok_res.len(), 1);
    assert!(ok_res[0].2.is_ok());
    assert!(g.extra[&FormId(NPC_REF)].package_goal_met);

    // 5. Cold reload preserving `package_goal_met == true` while `current_package` stays active
    //    blocks duplicate dispatch on re-entry.
    let snap = g.snapshot();
    let world_snap = g.world.snapshot();
    let restored_world = World::restore(&forms, &refs, &world_snap).unwrap();
    let mut restored = Game::restore(&data, restored_world, GameConfig::default(), &snap).unwrap();
    assert!(restored.extra[&FormId(NPC_REF)].package_goal_met);
    assert_eq!(restored.extra[&FormId(NPC_REF)].current_package, Some(FormId(PACK_USE)));
    let dup_res = commit_tes4_package_activations_and_completions(
        &mut restored,
        &mut ai_state,
        vec![(FormId(NPC_REF), FormId(SWITCH_REF), FormId(PACK_USE))],
        vec![(FormId(NPC_REF), FormId(PACK_USE))],
    );
    assert!(dup_res.is_empty(), "already-completed package must never duplicate activation dispatch");
}

#[test]
fn b96_classic_inventory_caps_ultrawide_stretch_and_anchors_popups_within_viewport() {
    for (vw, vh) in [
        (1280.0_f32, 720.0_f32),
        (1920.0_f32, 1080.0_f32),
        (2560.0_f32, 1080.0_f32),
        (3440.0_f32, 1369.0_f32),
        (640.0_f32, 480.0_f32),
    ] {
        let inv = classic_book_layout(OblivionTab::Inventory, vw, vh);
        let magic = classic_book_layout(OblivionTab::Magic, vw, vh);
        let map = classic_book_layout(OblivionTab::JournalMap, vw, vh);
        assert_eq!(inv, magic);
        assert!(inv.book_width_px <= vw * 0.455 + 0.5, "{vw}x{vh}: {inv:?}");
        assert!(inv.book_width_px <= inv.book_height_px * 0.80 + 0.5, "{vw}x{vh}: {inv:?}");
        assert!(map.book_width_px >= inv.book_width_px, "{vw}x{vh}: map should be at least as wide as single page");

        for popup_w in [ITEM_POPUP_WIDTH_PX, SPELL_POPUP_WIDTH_PX] {
            let left = inv.popup_left_px(vw, popup_w);
            assert!(left >= inv.margin_left_px + 16.0 - 0.5, "{vw}x{vh}: left={left}");
            assert!(left + popup_w <= vw - 16.0 + 0.5, "{vw}x{vh}: popup overflows right edge (left={left}, w={popup_w})");
        }
    }

    let uw = classic_book_layout(OblivionTab::Inventory, 3440.0, 1369.0);
    assert!(uw.book_width_px < 1050.0, "ultrawide book must be aspect-capped, got {}", uw.book_width_px);
    let uw_popup_left = uw.popup_left_px(3440.0, ITEM_POPUP_WIDTH_PX);
    assert!(
        (uw_popup_left - (uw.margin_left_px + uw.book_width_px + 12.0)).abs() < 1.0,
        "popup must hug capped book right edge: {uw_popup_left} vs {}",
        uw.margin_left_px + uw.book_width_px + 12.0
    );
    assert!(uw_popup_left < 1100.0, "popup must not drift to old 46% (1582px), got {uw_popup_left}");
}
