//! Focused generic regression tests for `T329` (`B137`, `B138`, `B139`, `B142`, `B143`).

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::{info_flag, GameData};
use fnv_game::game::{event, Game, GameConfig};
use fnv_game::oblivion_systems::{evaluate_theft_crime, CrimeKind};
use fnv_script::FunctionTable;
use fnv_sim::inventory::Pick;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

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

fn record(sig: &[u8; 4], fid: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&fid.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn grup(label: [u8; 4], gtype: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn cell_children(cell_fid: u32, persistent: &[u8]) -> Vec<u8> {
    grup(cell_fid.to_le_bytes(), 6, &grup(cell_fid.to_le_bytes(), 8, persistent))
}

fn load_tes4_game(bytes: Vec<u8>, name: &str) -> (GameData, FormStore, RefTable) {
    let plugins = [Plugin::parse(&bytes, name.into()).expect("parse plugin")];
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema = Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"))
        .expect("oblivion schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table_data = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("functions json");
    let data = GameData::build(&lo, &schema, table_data, &functions, &refs);
    (data, forms, refs)
}

fn build_base_plugin(groups: Vec<Vec<u8>>) -> Vec<u8> {
    let mut hedr = [0u8; 12];
    hedr[..4].copy_from_slice(&1.0f32.to_le_bytes());
    let mut out = record(b"TES4", 0, &sub(b"HEDR", &hedr));
    for g in groups {
        out.extend(g);
    }
    out
}

#[test]
fn b139_evaluate_theft_crime_filters_ignoring_and_dead_witnesses() {
    let npc_base: u32 = 0x0003_1001;
    let alive_witness = 0x0003_1101;
    let ignored_witness = 0x0003_1102;
    let dead_witness = 0x0003_1103;
    let cell_id = 0x0003_1501;

    let refs = [
        record(b"ACHR", alive_witness, &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
        record(b"ACHR", ignored_witness, &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
        record(b"ACHR", dead_witness, &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
    ]
    .concat();
    let bytes = build_base_plugin(vec![
        grup(*b"NPC_", 0, &record(b"NPC_", npc_base, &sub(b"EDID", &cstr("WitNpc")))),
        grup(*b"CELL", 0, &[record(b"CELL", cell_id, &sub(b"EDID", &cstr("WitCell"))), cell_children(cell_id, &refs)].concat()),
    ]);
    let (data, forms, refs_tbl) = load_tes4_game(bytes, "Crime.esm");
    let mut g = Game::new(&data, World::new(&forms, &refs_tbl, SimConfig::default()), GameConfig::default());
    g.new_game();

    g.extra.entry(FormId(ignored_witness)).or_default().ignore_crime = true;
    g.extra.entry(FormId(dead_witness)).or_default().dead = true;

    // Ignored + dead only -> 0 bounty, 0 known crimes.
    assert_eq!(
        evaluate_theft_crime(&mut g, CrimeKind::Pickpocket, FormId::PLAYER_REF, 10, None, &[FormId(ignored_witness), FormId(dead_witness)]),
        0
    );
    assert_eq!(g.oblivion_scripts.crime_gold, 0);
    assert!(g.oblivion_scripts.known_crimes.is_empty());

    // Unwitnessed -> 0 bounty.
    assert_eq!(evaluate_theft_crime(&mut g, CrimeKind::Pickpocket, FormId::PLAYER_REF, 10, None, &[]), 0);

    // Witnessed by alive non-ignoring NPC -> charged exactly once (+25) and alarm recorded ONLY for alive witness.
    let total = evaluate_theft_crime(
        &mut g,
        CrimeKind::Pickpocket,
        FormId::PLAYER_REF,
        10,
        None,
        &[FormId(alive_witness), FormId(ignored_witness), FormId(dead_witness)],
    );
    assert_eq!(total, 25);
    assert_eq!(g.oblivion_scripts.crime_gold, 25);
    assert_eq!(g.oblivion_scripts.known_crimes.len(), 1);
    assert!(g.oblivion_scripts.known_crimes.iter().any(|&(_, _, w)| w == FormId(alive_witness)));
}

#[test]
fn b138_transfer_at_preserves_distinct_condition_and_live_quest_object() {
    let npc_base: u32 = 0x0004_1001;
    let merchant = 0x0004_1101;
    let sword = 0x0004_1201;
    let cell_id = 0x0004_1501;

    let refs = [
        record(b"ACHR", FormId::PLAYER_REF.0, &[sub(b"NAME", &FormId::PLAYER_BASE.0.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
        record(b"ACHR", merchant, &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
    ]
    .concat();
    let bytes = build_base_plugin(vec![
        grup(*b"WEAP", 0, &record(b"WEAP", sword, &sub(b"EDID", &cstr("CondSword")))),
        grup(
            *b"NPC_",
            0,
            &[
                record(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", &cstr("Player"))),
                record(b"NPC_", npc_base, &sub(b"EDID", &cstr("Merch"))),
            ]
            .concat(),
        ),
        grup(*b"CELL", 0, &[record(b"CELL", cell_id, &sub(b"EDID", &cstr("ShopCell"))), cell_children(cell_id, &refs)].concat()),
    ]);
    let (data, forms, refs_tbl) = load_tes4_game(bytes, "Barter.esm");
    let mut g = Game::new(&data, World::new(&forms, &refs_tbl, SimConfig::default()), GameConfig::default());
    g.new_game();

    // Two identical swords with different condition (0.25 vs 0.90).
    let low = fnv_sim::inventory::Extra { condition: Some(0.25), ..Default::default() };
    let high = fnv_sim::inventory::Extra { condition: Some(0.90), ..Default::default() };
    g.world.add_item(FormId::PLAYER_REF, FormId(sword), 0).ok();
    let inv = g.world.get(FormId::PLAYER_REF).unwrap().inventory.get_or_insert_with(Default::default);
    inv.add_extra(FormId(sword), 1, low);
    inv.add_extra(FormId(sword), 1, high);

    // Live SetQuestObject blocks selling until cleared.
    g.world.set_quest_object(FormId(sword), true);
    assert!(g.world.is_quest_item(FormId(sword)));
    g.world.set_quest_object(FormId(sword), false);
    assert!(!g.world.is_quest_item(FormId(sword)));

    // Transfer exact low-condition stack; high-condition stack stays with player.
    let moved = g
        .world
        .transfer_at(FormId::PLAYER_REF, FormId(merchant), FormId(sword), 1, Pick::row(Some(0.25), 0))
        .unwrap();
    assert_eq!(moved, 1);
    let merch_groups: Vec<_> = g.world.peek(FormId(merchant)).unwrap().inventory.as_ref().unwrap().groups().collect();
    assert_eq!(merch_groups[0].1.condition, Some(0.25));
    let player_groups: Vec<_> = g.world.peek(FormId::PLAYER_REF).unwrap().inventory.as_ref().unwrap().groups().collect();
    assert_eq!(player_groups[0].1.condition, Some(0.90));

    // Verify OnSell dispatch helper runs cleanly without panic and preserves constant contract.
    assert_eq!(event::ON_SELL, 0x17);
    let _ = g.on_sell(FormId(merchant), FormId(sword));
    assert_eq!(info_flag::RUN_FOR_RUMORS, 0x0040);
}

#[test]
fn b143_note_spell_tome_if_taught_only_records_when_spell_count_grows() {
    let book_tome = 0x0005_1001;
    let book_plain = 0x0005_1002;
    let spell_id = 0x0005_1101;
    let bytes = build_base_plugin(vec![
        grup(
            *b"BOOK",
            0,
            &[
                record(b"BOOK", book_tome, &sub(b"EDID", &cstr("SynthTome"))),
                record(b"BOOK", book_plain, &sub(b"EDID", &cstr("PlainBook"))),
            ]
            .concat(),
        ),
        grup(*b"SPEL", 0, &record(b"SPEL", spell_id, &sub(b"EDID", &cstr("SynthSpell")))),
    ]);
    let (data, forms, refs_tbl) = load_tes4_game(bytes, "Tomes.esm");
    let mut g = Game::new(&data, World::new(&forms, &refs_tbl, SimConfig::default()), GameConfig::default());
    g.new_game();

    // Non-tome book that teaches nothing must NOT record used_tomes.
    assert!(!g.note_spell_tome_if_taught(FormId(book_plain), 0));
    assert!(g.oblivion_world.dlc.spell_tomes.used_tomes.is_empty());

    // Book whose read/activation actually added a spell DOES record used_tomes.
    let before = g.player_spell_set();
    g.extra.entry(FormId::PLAYER_REF).or_default().spells.push(FormId(spell_id));
    assert!(g.note_spell_tome_delta(FormId(book_tome), &before));
    assert!(g.oblivion_world.dlc.spell_tomes.used_tomes.contains(&FormId(book_tome)));

    // Duplicate read of the same spell returns false; same-length replacement returns true!
    let before_dup = g.player_spell_set();
    assert!(!g.note_spell_tome_delta(FormId(book_plain), &before_dup));
    let spell_b = 0x0005_1102;
    g.extra.entry(FormId::PLAYER_REF).or_default().spells[0] = FormId(spell_b);
    assert!(g.note_spell_tome_delta(FormId(book_plain), &before_dup));
    assert!(g.oblivion_world.dlc.spell_tomes.used_tomes.contains(&FormId(book_plain)));
}

#[test]
fn b138_transfer_exact_distinguishes_distinct_owners_at_equal_condition() {
    let npc_base: u32 = 0x0006_1001;
    let merchant: u32 = 0x0006_1101;
    let sword: u32 = 0x0006_1201;
    let cell_id: u32 = 0x0006_1501;

    let refs = [
        record(b"ACHR", FormId::PLAYER_REF.0, &[sub(b"NAME", &FormId::PLAYER_BASE.0.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
        record(b"ACHR", merchant, &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
    ]
    .concat();
    let bytes = build_base_plugin(vec![
        grup(*b"WEAP", 0, &record(b"WEAP", sword, &sub(b"EDID", &cstr("OwnerSword")))),
        grup(
            *b"NPC_",
            0,
            &[
                record(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", &cstr("Player"))),
                record(b"NPC_", npc_base, &sub(b"EDID", &cstr("MerchOwner"))),
            ]
            .concat(),
        ),
        grup(*b"CELL", 0, &[record(b"CELL", cell_id, &sub(b"EDID", &cstr("OwnerCell"))), cell_children(cell_id, &refs)].concat()),
    ]);
    let (data, forms, refs_tbl) = load_tes4_game(bytes, "OwnerBarter.esm");
    let mut g = Game::new(&data, World::new(&forms, &refs_tbl, SimConfig::default()), GameConfig::default());
    g.new_game();

    let ex_a = fnv_sim::inventory::Extra { condition: Some(0.8), owner: Some(FormId(333)), ..Default::default() };
    let ex_b = fnv_sim::inventory::Extra { condition: Some(0.8), owner: Some(FormId(555)), ..Default::default() };
    g.world.add_item(FormId::PLAYER_REF, FormId(sword), 0).ok();
    let inv = g.world.get(FormId::PLAYER_REF).unwrap().inventory.get_or_insert_with(Default::default);
    inv.add_extra(FormId(sword), 1, ex_a);
    inv.add_extra(FormId(sword), 1, ex_b);

    // Selecting owner 555 must transfer owner 555 and leave owner 333 with the player!
    let moved = g
        .world
        .transfer_exact(FormId::PLAYER_REF, FormId(merchant), FormId(sword), 1, ex_b)
        .unwrap();
    assert_eq!(moved, 1);
    let merch_groups: Vec<_> = g.world.peek(FormId(merchant)).unwrap().inventory.as_ref().unwrap().groups().collect();
    assert_eq!(merch_groups[0].1.owner, Some(FormId(555)));
    let player_groups: Vec<_> = g.world.peek(FormId::PLAYER_REF).unwrap().inventory.as_ref().unwrap().groups().collect();
    assert_eq!(player_groups[0].1.owner, Some(FormId(333)));
}

#[test]
fn b139_report_crime_with_alarm_value_preserves_setting_and_rejects_non_faction_owner() {
    let npc_base: u32 = 0x0007_1001;
    let fact_id: u32 = 0x0007_1002;
    let witness: u32 = 0x0007_1101;
    let actor_owner: u32 = 0x0007_1102;
    let cell_id: u32 = 0x0007_1501;

    let refs = [
        record(b"ACHR", witness, &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
        record(b"ACHR", actor_owner, &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
    ]
    .concat();
    let bytes = build_base_plugin(vec![
        grup(*b"FACT", 0, &record(b"FACT", fact_id, &sub(b"EDID", &cstr("StealFact")))),
        grup(*b"NPC_", 0, &record(b"NPC_", npc_base, &sub(b"EDID", &cstr("HorseWit")))),
        grup(*b"CELL", 0, &[record(b"CELL", cell_id, &sub(b"EDID", &cstr("HorseCell"))), cell_children(cell_id, &refs)].concat()),
    ]);
    let (data, forms, refs_tbl) = load_tes4_game(bytes, "HorseCrime.esm");
    let mut g = Game::new(&data, World::new(&forms, &refs_tbl, SimConfig::default()), GameConfig::default());
    g.new_game();

    // Non-faction owner (actor FormID) must NOT pollute faction_steal!
    fnv_game::oblivion_systems::report_crime_with_alarm_value(
        &mut g,
        CrimeKind::Theft,
        FormId::PLAYER_REF,
        100,
        Some(FormId(actor_owner)),
        &[FormId(witness)],
    );
    assert_eq!(g.oblivion_scripts.crime_gold, 100);
    assert!(g.oblivion_scripts.faction_steal.is_empty(), "non-FACT owner must not enter faction_steal");
    assert_eq!(g.oblivion_scripts.known_crimes.len(), 1);

    // Real FACT owner records faction_steal and preserves explicit horse bounty setting.
    fnv_game::oblivion_systems::report_crime_with_alarm_value(
        &mut g,
        CrimeKind::HorseTheft,
        FormId::PLAYER_REF,
        250,
        Some(FormId(fact_id)),
        &[FormId(witness)],
    );
    assert_eq!(g.oblivion_scripts.crime_gold, 350);
    assert_eq!(g.oblivion_scripts.faction_steal.get(&FormId(fact_id)).copied(), Some(1));
}

#[test]
fn b139_zero_bounty_horse_theft_still_dispatches_on_alarm() {
    let npc_base: u32 = 0x0008_1001;
    let witness: u32 = 0x0008_1101;
    let cell_id: u32 = 0x0008_1501;
    let refs = record(b"ACHR", witness, &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat());
    let bytes = build_base_plugin(vec![
        grup(*b"NPC_", 0, &record(b"NPC_", npc_base, &sub(b"EDID", &cstr("ZeroWit")))),
        grup(*b"CELL", 0, &[record(b"CELL", cell_id, &sub(b"EDID", &cstr("ZeroCell"))), cell_children(cell_id, &refs)].concat()),
    ]);
    let (data, forms, refs_tbl) = load_tes4_game(bytes, "ZeroHorse.esm");
    let mut g = Game::new(&data, World::new(&forms, &refs_tbl, SimConfig::default()), GameConfig::default());
    g.new_game();

    fnv_game::oblivion_systems::report_crime_with_alarm_value(
        &mut g,
        CrimeKind::HorseTheft,
        FormId::PLAYER_REF,
        0,
        None,
        &[FormId(witness)],
    );
    assert_eq!(g.oblivion_scripts.crime_gold, 0);
    assert_eq!(g.oblivion_scripts.known_crimes.len(), 1);
}

#[test]
fn unseen_then_witnessed_theft_settles_only_the_second_stack() {
    use fnv_game::crime::{Kind, Note};
    use fnv_game::detection::{Band, Detection};
    let actor = FormId(301);
    let owner = FormId(302);
    let item = FormId(303);
    let placed = record(b"ACHR", actor.0, &[sub(b"NAME", &owner.0.to_le_bytes()), sub(b"DATA", &[0; 24])].concat());
    let groups = vec![
        grup(*b"NPC_", 0, &record(b"NPC_", owner.0, &sub(b"EDID", b"Trader\0"))),
        grup(*b"MISC", 0, &record(b"MISC", item.0, &[sub(b"EDID", b"Token\0"), sub(b"DATA", &[20,0,0,0,0,0,0,0])].concat())),
        grup(*b"CELL", 0, &[record(b"CELL", 304, &sub(b"EDID", b"Shop\0")), cell_children(304, &placed)].concat()),
    ];
    let (data, forms, refs) = load_tes4_game(build_base_plugin(groups), "Market.esm");
    let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    game.world.get(actor).unwrap().extra.owner = Some(owner);
    assert!(game.player_stole(None, Some(actor), item, 1));
    game.detection.record(actor, FormId::PLAYER_REF, Detection { band: Band::Detected, value: 99., ..Default::default() }, game.time);
    assert!(game.player_stole(None, Some(actor), item, 10));
    let notes = game.crimes.take_notes();
    let mut thefts = vec![];
    for note in notes {
        if let Note::Crime { kind: Kind::Theft, victim, theft_value, ref seen_by, .. } = note {
            thefts.push((victim, theft_value, seen_by.len()));
        }
        fnv_game::oblivion_systems::report_crime_note(&mut game, &note);
    }
    assert_eq!(thefts, [(Some(owner), 20, 0), (Some(owner), 200, 1)]);
    assert_eq!(game.oblivion_scripts.crime_gold, 100);
    assert!(game.crimes.take_notes().is_empty());
}

#[test]
fn suppressed_first_info_maps_first_visible_digit_to_second_source() {
    use fnv_game::dialogue::{Choice, Conversation};
    let (mut data, forms, refs) = load_tes4_game(build_base_plugin(vec![]), "Topics.esm");
    let actor = FormId(500);
    let choices = [501,502,503].into_iter().map(|id| {
        let mut info = fnv_game::data::InfoDef::default();
        if id == 501 { info.flags = info_flag::RUN_FOR_RUMORS; }
        data.infos.insert(FormId(id), info);
        Choice { topic: FormId(id+10), info: FormId(id), chars: 1, prompt: false, goodbye: false, darkened: false, challenge: None, dumb: false }
    }).collect();
    let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    game.dialogue = Some(Conversation { actor, choices, through: None, line: None, topic_list: true, lines: 1, then: None, ending: false });
    assert_eq!(game.visible_dialogue_choices().count(), 3);
    game.oblivion_scripts.no_rumors_actors.insert(actor);
    let rows = game.visible_dialogue_choices().map(|(i, _)| i).collect::<Vec<_>>();
    assert_eq!(rows, [1,2]);
    assert_eq!(game.choose(rows[0]).unwrap(), FormId(502));
}
