//! Comprehensive tests for Oblivion (TES4) Wave 2.4 gameplay systems:
//! Radiant AI schedules, `PGRD` linked-pathpoint toggles, Crime/Bounty/Arrest,
//! Persuasion Wheel, Tumbler Lockpicking, Mercantile Barter/Haggle, Training,
//! Sleep/Wait level-up trigger, Horses, Fast Travel, and FNV zero-regression.

use fnv_esm::raw::{Record, RecordHeader};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::{ActorDef, GameData};
use fnv_game::functions::Ctx;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_rpg::{
    OblivionAttribute, OblivionCharacterState, OblivionSkill, CLASS_FLAG_GUARD,
    MAJOR_SKILL_UPS_PER_LEVEL,
};
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_game::oblivion_systems::{
    apply_linked_pathpoint_states, award_security_xp, award_speechcraft_xp, buy_price_mult,
    can_fast_travel, dismount_horse, evaluate_barter, haggle_accepted, is_guard_actor,
    is_jail_loss_eligible, mount_horse, mounted_speed_multiplier, own_horse, record_stolen_item,
    report_crime, reset_level_training_cap, resolve_arrest, select_radiant_package,
    sell_price_mult, sleep_or_wait, train_skill, training_cost, yield_chance, ArrestChoice,
    ArrestOutcome, AutoAttemptResult, CrimeKind, FastTravelBlockReason, FastTravelCheck,
    LockTier, LockpickSession, NpcPersonality, OblivionPackageType, PersuasionAction,
    PersuasionWheel, RadiantPackageEntry, ReactionLevel, SleepWaitRequest, SleepWaitResult,
    TrainingOutcome, TumblerResult, MAX_TRAINING_PER_LEVEL,
};
use fnv_game::package::{Clock, Day, Schedule};
use fnv_script::oblivion as obl;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use fnv_world::pathgrid::PathGrid;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

fn push_record(out: &mut Vec<u8>, sig: &[u8; 4], form_id: u32, tes4: bool, subs: &[(&[u8; 4], &[u8])]) {
    let mut payload = Vec::new();
    for (ss, sd) in subs {
        payload.extend_from_slice(*ss);
        payload.extend_from_slice(&(sd.len() as u16).to_le_bytes());
        payload.extend_from_slice(sd);
    }
    out.extend_from_slice(sig);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags
    out.extend_from_slice(&form_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // vc_info
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&payload);
}

fn push_grup(out: &mut Vec<u8>, label: &[u8; 4], gtype: u32, tes4: bool, body: &[u8]) {
    let hdr_len = if tes4 { 20 } else { 24 };
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // stamp
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes()); // unknown
    }
    out.extend_from_slice(body);
}

fn synthetic_plugin_bytes(tes4: bool) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&4i32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());

    let mut payload = Vec::new();
    payload.extend_from_slice(b"HEDR");
    payload.extend_from_slice(&(hedr.len() as u16).to_le_bytes());
    payload.extend_from_slice(&hedr);

    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&payload);

    // Real MISC records for Gold001 (0x0F) and StolenCup (0x7001)
    let mut misc_body = Vec::new();
    let mut misc_data = [0u8; 8];
    misc_data[0..4].copy_from_slice(&1i32.to_le_bytes());
    push_record(
        &mut misc_body,
        b"MISC",
        0x0000_000F,
        tes4,
        &[(b"EDID", b"Gold001\0"), (b"DATA", &misc_data)],
    );
    let mut cup_data = [0u8; 8];
    cup_data[0..4].copy_from_slice(&80i32.to_le_bytes());
    push_record(
        &mut misc_body,
        b"MISC",
        0x0000_7001,
        tes4,
        &[(b"EDID", b"StolenCup\0"), (b"DATA", &cup_data)],
    );
    push_grup(&mut out, b"MISC", 0, tes4, &misc_body);

    // Player base NPC_ (0x07)
    let mut npc_body = Vec::new();
    push_record(&mut npc_body, b"NPC_", 0x0000_0007, tes4, &[(b"EDID", b"Player\0")]);
    push_grup(&mut out, b"NPC_", 0, tes4, &npc_body);

    // Cell (0x1000) containing persistent PLAYER_REF (0x14)
    let mut cell_body = Vec::new();
    push_record(&mut cell_body, b"CELL", 0x0000_1000, tes4, &[(b"EDID", b"TestCell\0"), (b"DATA", &[1u8])]);
    let mut achr_body = Vec::new();
    push_record(
        &mut achr_body,
        b"ACHR",
        0x0000_0014,
        tes4,
        &[(b"NAME", &0x0000_0007u32.to_le_bytes()), (b"DATA", &[0u8; 24])],
    );
    let mut persist_grup = Vec::new();
    push_grup(&mut persist_grup, &0x0000_1000u32.to_le_bytes(), 8, tes4, &achr_body);
    push_grup(&mut cell_body, &0x0000_1000u32.to_le_bytes(), 6, tes4, &persist_grup);
    push_grup(&mut out, b"CELL", 0, tes4, &cell_body);

    out
}

fn synthetic_game_data(tes4: bool) -> (GameData, FormStore, RefTable) {
    let name = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
    let plugin = Plugin::parse(&synthetic_plugin_bytes(tes4), name.into()).expect("parse plugin");
    let plugins = [plugin];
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
    let mut forms = FormStore::build(&lo, &schema);
    forms.globals.insert(FormId(0x39), 8.0);
    forms.edids.insert("gamehour".into(), FormId(0x39));
    forms.globals.insert(FormId(0x3A), 1.0);
    forms.edids.insert("gamedayspassed".into(), FormId(0x3A));
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin fn table");
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("functions json");
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    (data, forms, refs)
}

fn make_game<'a>(data: &'a GameData, world: World<'a>) -> Game<'a> {
    let mut g = Game::new(data, world, GameConfig::default());
    if data.is_oblivion() {
        g.player.oblivion = Some(OblivionCharacterState::default());
    }
    g
}

fn test_ctx(opcode: u16, on: Option<FormId>) -> Ctx {
    Ctx {
        unit: Arc::from("test|oblivion_systems"),
        opcode,
        on,
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    }
}

fn make_pgrd_with_link(link_ref: u32) -> PathGrid {
    let mut body = Vec::new();
    let push_sub = |buf: &mut Vec<u8>, sig: &[u8; 4], data: &[u8]| {
        buf.extend_from_slice(sig);
        buf.extend_from_slice(&(data.len() as u16).to_le_bytes());
        buf.extend_from_slice(data);
    };
    push_sub(&mut body, b"DATA", &4u16.to_le_bytes());
    let pts = [
        (0.0f32, 0.0f32, 0.0f32, 2u8),
        (50.0, 20.0, 0.0, 2),
        (50.0, 120.0, 0.0, 2),
        (100.0, 0.0, 0.0, 2),
    ];
    let mut pgrp = Vec::new();
    for (x, y, z, c) in pts {
        pgrp.extend_from_slice(&x.to_le_bytes());
        pgrp.extend_from_slice(&y.to_le_bytes());
        pgrp.extend_from_slice(&z.to_le_bytes());
        pgrp.push(c);
        pgrp.extend_from_slice(&[0, 0, 0]);
    }
    push_sub(&mut body, b"PGRP", &pgrp);
    let mut pgrr = Vec::new();
    for e in [1u16, 2, 0, 3, 0, 3, 1, 2] {
        pgrr.extend_from_slice(&e.to_le_bytes());
    }
    push_sub(&mut body, b"PGRR", &pgrr);
    let mut pgrl = Vec::new();
    pgrl.extend_from_slice(&link_ref.to_le_bytes());
    pgrl.extend_from_slice(&1u32.to_le_bytes());
    push_sub(&mut body, b"PGRL", &pgrl);

    let rec = Record {
        header: RecordHeader {
            sig: *b"PGRD",
            data_size: body.len() as u32,
            flags: 0,
            form_id: 0x0001_0001,
            vc_info: 0,
            form_version: 0,
            vc_info2: 0,
        },
        raw: body.into(),
        offset: 0,
    };
    PathGrid::from_record(0x0001_0001, 0x0000_2000, &rec, Some).expect("decode synthetic pgrd")
}

#[test]
fn radiant_ai_schedule_selection_and_package_types() {
    for code in 0..=12u8 {
        assert!(OblivionPackageType::from_oblivion_code(code).is_some());
    }
    assert_eq!(OblivionPackageType::from_oblivion_code(11), Some(OblivionPackageType::CastMagic));
    assert_eq!(OblivionPackageType::from_oblivion_code(15), Some(OblivionPackageType::Dialogue));
    assert_eq!(OblivionPackageType::from_oblivion_code(16), Some(OblivionPackageType::CombatController));

    let sleep_pkg = RadiantPackageEntry {
        form_id: FormId(0x101),
        package_type: OblivionPackageType::Sleep,
        schedule: Schedule { month: -1, day_of_week: -1, date: 0, hour: 22, duration: 8 },
        priority: 10,
        must_complete: false,
        once_per_day: false,
        offers_services: false,
        conditions_pass: true,
    };
    let shop_pkg = RadiantPackageEntry {
        form_id: FormId(0x102),
        package_type: OblivionPackageType::Wander,
        schedule: Schedule { month: -1, day_of_week: 7, date: 0, hour: 8, duration: 12 }, // Weekdays 8-20
        priority: 10,
        must_complete: false,
        once_per_day: false,
        offers_services: true,
        conditions_pass: true,
    };
    let once_pkg = RadiantPackageEntry {
        form_id: FormId(0x103),
        package_type: OblivionPackageType::Eat,
        schedule: Schedule { month: -1, day_of_week: -1, date: 0, hour: 12, duration: 2 },
        priority: 20,
        must_complete: true,
        once_per_day: true,
        offers_services: false,
        conditions_pass: true,
    };
    let fallback_pkg = RadiantPackageEntry {
        form_id: FormId(0x104),
        package_type: OblivionPackageType::Travel,
        schedule: Schedule::default(),
        priority: 0,
        must_complete: false,
        once_per_day: false,
        offers_services: false,
        conditions_pass: true,
    };
    let list = [sleep_pkg, shop_pkg, once_pkg, fallback_pkg];
    let mut completed = BTreeSet::new();

    let monday = Day { day_of_week: 1, month: 4, day: 10 };
    let sunday = Day { day_of_week: 0, month: 4, day: 9 };

    // 02:00 wraps across midnight into Sleep window started yesterday at 22:00.
    let night = Clock { hour: 2.0, today: monday, yesterday: sunday };
    assert_eq!(select_radiant_package(&list, &night, &completed).map(|p| p.form_id), Some(FormId(0x101)));

    // Monday 12:30 -> Eat (priority 20) wins until marked completed today.
    let lunch = Clock { hour: 12.5, today: monday, yesterday: sunday };
    assert_eq!(select_radiant_package(&list, &lunch, &completed).map(|p| p.form_id), Some(FormId(0x103)));
    completed.insert(FormId(0x103));
    assert_eq!(select_radiant_package(&list, &lunch, &completed).map(|p| p.form_id), Some(FormId(0x102)));

    // Sunday 12:30 -> weekday shop skipped, falls back to Travel.
    let sunday_noon = Clock { hour: 12.5, today: sunday, yesterday: Day { day_of_week: 6, month: 4, day: 8 } };
    assert_eq!(select_radiant_package(&list, &sunday_noon, &completed).map(|p| p.form_id), Some(FormId(0x104)));
}

#[test]
fn linked_pathpoint_opcodes_toggle_real_pathgrid_astar() {
    let (data, forms, refs) = synthetic_game_data(true);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = make_game(&data, world);
    let gate_ref = FormId(0x0000_7777);
    let mut grid = make_pgrd_with_link(gate_ref.0);

    assert_eq!(grid.shortest_path_indices(0, 3), Some(vec![0, 1, 3]));

    g.call_function(&test_ctx(obl::OP_DISABLE_LINKED_PATH_POINTS, Some(gate_ref)), &[]);
    assert_eq!(apply_linked_pathpoint_states(&g, &mut grid), 1);
    assert_eq!(grid.shortest_path_indices(0, 3), Some(vec![0, 2, 3]));

    g.call_function(&test_ctx(obl::OP_ENABLE_LINKED_PATH_POINTS, Some(gate_ref)), &[]);
    assert_eq!(apply_linked_pathpoint_states(&g, &mut grid), 1);
    assert_eq!(grid.shortest_path_indices(0, 3), Some(vec![0, 1, 3]));
}

#[test]
fn crime_bounty_arrest_thief_fine_jail_resist_and_yield() {
    let (mut data, mut forms, refs) = synthetic_game_data(true);
    forms.settings.insert("icrimedaysinprisonmod".into(), fnv_sim::settings::Setting::Int(100));
    let guard_class = FormId(0x0000_4444);
    let guard_actor = FormId(0x0000_5555);
    let backup_guard = FormId(0x0000_5556);
    let town_faction = FormId(0x0000_6666);
    let stolen_cup = FormId(0x0000_7001);
    data.sigs.insert(town_faction, *b"FACT");
    data.class_flags.insert(guard_class, CLASS_FLAG_GUARD);
    data.actors.insert(guard_actor, ActorDef { class: Some(guard_class), ..ActorDef::default() });

    let mut world = World::new(&forms, &refs, SimConfig::default());
    let _ = world.add_item(FormId::PLAYER_REF, GOLD_001, 2000);
    let _ = world.add_item(FormId::PLAYER_REF, stolen_cup, 2);
    let mut g = make_game(&data, world);

    assert!(is_guard_actor(&g, guard_actor));
    assert!(!is_guard_actor(&g, backup_guard));

    // Report theft + murder.
    record_stolen_item(&mut g, stolen_cup, 2);
    assert_eq!(report_crime(&mut g, CrimeKind::Theft, 80, Some(town_faction)), 40);
    assert_eq!(report_crime(&mut g, CrimeKind::Murder, 0, Some(town_faction)), 1040);
    assert_eq!(g.oblivion_scripts.faction_murder.get(&town_faction), Some(&1));
    assert_eq!(g.oblivion_scripts.faction_steal.get(&town_faction), Some(&1));

    // PayFineThief: pays half (520), keeps stolen items.
    let res = resolve_arrest(&mut g, guard_actor, ArrestChoice::PayFineThief, 50, &[], 42);
    assert_eq!(
        res,
        ArrestOutcome::PaidFine {
            gold_paid: 520,
            stolen_confiscated: 0,
            half_bounty_thief: true,
        }
    );
    assert_eq!(g.oblivion_scripts.crime_gold, 0);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0), 1480);
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, stolen_cup).unwrap_or(0), 2);

    // PayGold: pays full bounty and confiscates stolen goods.
    report_crime(&mut g, CrimeKind::Assault, 0, Some(town_faction));
    let paid = resolve_arrest(&mut g, guard_actor, ArrestChoice::PayGold, 50, &[], 99);
    assert_eq!(
        paid,
        ArrestOutcome::PaidFine {
            gold_paid: 40,
            stolen_confiscated: 1,
            half_bounty_thief: false,
        }
    );
    assert_eq!(g.world.item_count(FormId::PLAYER_REF, stolen_cup).unwrap_or(0), 0);

    // GoToJail: raises skills so we can verify Alchemy/Security/Sneak are never lost.
    if let Some(obl) = g.player.oblivion.as_mut() {
        obl.skills.fill(30);
    }
    report_crime(&mut g, CrimeKind::HorseTheft, 0, Some(town_faction));
    let days_id = g.world.forms.global_by_edid("GameDaysPassed").expect("days global").0;
    let days_before = g.world.global(days_id).expect("days value");
    let jail = resolve_arrest(&mut g, guard_actor, ArrestChoice::GoToJail, 50, &[], 7);
    match jail {
        ArrestOutcome::WentToJail { days_served, bounty_cleared, skills_lost, .. } => {
            assert_eq!(days_served, 3);
            assert_eq!(bounty_cleared, 250);
            assert!(!skills_lost.is_empty());
            for (skill, _) in skills_lost {
                assert!(is_jail_loss_eligible(skill));
                assert!(!matches!(
                    skill,
                    OblivionSkill::Alchemy | OblivionSkill::Security | OblivionSkill::Sneak
                ));
            }
        }
        other => panic!("expected WentToJail, got {other:?}"),
    }
    // Sentencing queues time. Only release consumes the sentence.
    assert_eq!(g.world.global(days_id).unwrap(), days_before);
    assert_eq!(g.oblivion_scripts.pending_jail_days, 3);
    assert!(fnv_game::oblivion_systems::release_player_from_jail(&mut g));
    assert!(!fnv_game::oblivion_systems::release_player_from_jail(&mut g));
    assert!((g.world.global(days_id).expect("days after") - (days_before + 3.0)).abs() < 0.01);

    // A changed sentencing setting applies to the next arrest, even after a prior release.
    g.world.change_setting("iCrimeDaysInPrisonMod", fnv_sim::settings::Setting::Int(60)).unwrap();
    let before = g.world.global(days_id).unwrap();
    g.oblivion_scripts.crime_gold = 250;
    let again = resolve_arrest(&mut g, guard_actor, ArrestChoice::GoToJail, 50, &[], 7);
    assert!(matches!(again, ArrestOutcome::WentToJail { days_served: 5, .. }));
    assert_eq!(g.world.global(days_id).unwrap(), before);
    assert_eq!(g.oblivion_scripts.pending_jail_days, 5);
    assert!(fnv_game::oblivion_systems::release_player_from_jail(&mut g));
    assert_eq!(g.oblivion_scripts.pending_jail_days, 0);
    assert!(!fnv_game::oblivion_systems::release_player_from_jail(&mut g));
    assert!((g.world.global(days_id).unwrap() - (before + 5.0)).abs() < 0.01);

    // ResistArrest marks all nearby guards hostile.
    let resist = resolve_arrest(&mut g, guard_actor, ArrestChoice::ResistArrest, 20, &[backup_guard], 1);
    assert_eq!(resist, ArrestOutcome::ResistedArrest { hostile_guards: vec![guard_actor, backup_guard] });
    assert!(g.oblivion_scripts.hostile_guards.contains(&guard_actor));
    assert!(g.oblivion_scripts.hostile_guards.contains(&backup_guard));

    // Yield chance scales cleanly with disposition & bounty severity.
    assert!(yield_chance(90, 40, 20, 0) > yield_chance(15, 1000, 0, 20));
}

#[test]
fn persuasion_wheel_rotates_clockwise_clamps_and_bribes() {
    let personality = NpcPersonality::new(
        ReactionLevel::Love,
        ReactionLevel::Like,
        ReactionLevel::Dislike,
        ReactionLevel::Hate,
    );
    let mut wheel = PersuasionWheel::new(50, personality, 40, 50);
    assert_eq!(wheel.wedges, [1, 2, 3, 4]);

    let s1 = wheel.pick(PersuasionAction::Admire, 40, 50);
    assert_eq!(s1.wedge_size, 1);
    assert_eq!(s1.reaction, ReactionLevel::Love);
    assert!(s1.disposition_delta > 0);
    assert!(s1.speechcraft_xp > 1.0);
    // Clockwise rotation: [1, 2, 3, 4] -> [4, 1, 2, 3]
    assert_eq!(wheel.wedges, [4, 1, 2, 3]);

    // Picking Love with wedge 4 gives a large boost, clamped to max_disposition.
    let s2 = wheel.pick(PersuasionAction::Admire, 40, 50);
    assert_eq!(s2.wedge_size, 4);
    assert!(s2.disposition_delta >= s1.disposition_delta);
    assert!(wheel.disposition <= wheel.max_disposition);
    assert_eq!(wheel.wedges, [3, 4, 1, 2]);

    // Bribe increases disposition up to max_disposition and clamps to 0..=100.
    let mut low_wheel = PersuasionWheel::new(20, personality, 80, 80);
    let b = low_wheel.bribe(100, 20, 80);
    assert!(b.accepted);
    assert_eq!(b.gold_spent, 20);
    assert!(b.new_disposition > 20);
    assert!(b.new_disposition <= 100);
}

#[test]
fn tumbler_lockpicking_tiers_skeleton_key_and_auto_attempt() {
    assert_eq!(LockTier::VeryEasy.tumbler_count(), 1);
    assert_eq!(LockTier::Easy.tumbler_count(), 2);
    assert_eq!(LockTier::Average.tumbler_count(), 3);
    assert_eq!(LockTier::Hard.tumbler_count(), 4);
    assert_eq!(LockTier::VeryHard.tumbler_count(), 5);
    assert_eq!(LockTier::from_xloc_level(255), LockTier::NeedsKey);

    let mut key_lock = LockpickSession::new(LockTier::NeedsKey, 10, true);
    assert_eq!(key_lock.attempt_tumbler(0, 0.0, 100, 0.0), TumblerResult::NeedsKey);
    assert_eq!(key_lock.auto_attempt(100, 100, 0.0), AutoAttemptResult::NeedsKey);

    // Skeleton Key grants +40 effective security and never breaks.
    assert_eq!(LockpickSession::effective_security(30, true), 70);
    assert_eq!(LockpickSession::break_chance(10, LockTier::VeryHard, true), 0.0);
    let mut sk_lock = LockpickSession::new(LockTier::Hard, 0, true);
    let miss = sk_lock.attempt_tumbler(0, 0.99, 25, 0.0);
    assert!(matches!(miss, TumblerResult::Missed { pick_broke: false, .. }));
    assert!(
        LockpickSession::auto_attempt_chance(40, LockTier::Average, true, 50)
            > LockpickSession::auto_attempt_chance(40, LockTier::Average, false, 50)
    );

    // Picking all tumblers on Average unlocks the lock.
    let mut avg = LockpickSession::new(LockTier::Average, 5, false);
    for i in 0..3 {
        let r = avg.attempt_tumbler(i, 0.0, 50, 0.99);
        assert!(matches!(r, TumblerResult::TumblerSet { unlocked, .. } if unlocked == (i == 2)));
    }
    assert!(avg.is_unlocked());

    // Normal pick breaks when roll < break_chance.
    let mut vh = LockpickSession::new(LockTier::VeryHard, 2, false);
    let brk = vh.attempt_tumbler(0, 0.99, 10, 0.01);
    assert!(matches!(brk, TumblerResult::Missed { pick_broke: true, picks_remaining: 1, .. }));
}

#[test]
fn mercantile_haggle_training_sleep_wait_horses_and_fast_travel() {
    let (data, forms, refs) = synthetic_game_data(true);
    let mut world = World::new(&forms, &refs, SimConfig::default());
    let _ = world.add_item(FormId::PLAYER_REF, GOLD_001, 50_000);
    let mut g = make_game(&data, world);

    // Mercantile barter & haggle.
    assert!(
        buy_price_mult(80, 30, 80, 10.0) < buy_price_mult(20, 70, 30, 0.0),
        "higher Mercantile + Disposition must lower buy price"
    );
    assert!(
        sell_price_mult(80, 30, 80, 10.0) > sell_price_mult(20, 70, 30, 0.0),
        "higher Mercantile + Disposition must raise sell price"
    );
    assert!(haggle_accepted(70, 70, 30, 80, 15.0));
    assert!(!haggle_accepted(10, 30, 90, 20, 45.0));
    let rejected = evaluate_barter(100, 1, true, 10, 30, 90, 20, 45.0);
    assert!(!rejected.accepted);
    assert_eq!(rejected.disposition_delta, -2);
    assert_eq!(rejected.mercantile_xp, 0.0);

    // Training: cost tiers + 5/level cap + trainer mastery cap.
    assert_eq!(training_cost(9), 100); // target 10 * 10
    assert_eq!(training_cost(49), 2500); // target 50 * 50
    assert_eq!(training_cost(94), 9500); // target 95 * 100
    let start_blade = g.player.oblivion.as_ref().expect("obl").skill(OblivionSkill::Blade);
    for session in 1..=MAX_TRAINING_PER_LEVEL {
        let out = train_skill(&mut g, OblivionSkill::Blade, 70);
        assert!(matches!(out, TrainingOutcome::Trained { sessions_used, .. } if sessions_used == session));
    }
    assert_eq!(
        train_skill(&mut g, OblivionSkill::Blade, 70),
        TrainingOutcome::LevelCapReached { used: 5, max: 5 }
    );
    assert_eq!(
        g.player.oblivion.as_ref().expect("obl").skill(OblivionSkill::Blade),
        start_blade + 5
    );
    reset_level_training_cap(&mut g);
    assert!(matches!(
        train_skill(&mut g, OblivionSkill::Blade, start_blade + 5),
        TrainingOutcome::TrainerCapReached { .. }
    ));

    // Sleep/Wait: hostile block, Wait regenerates without level-up prompt, Sleep triggers level-up.
    let blocked = sleep_or_wait(
        &mut g,
        SleepWaitRequest {
            hours: 1,
            is_sleep: false,
            hostile_nearby: true,
            bed_allows_sleep: false,
            in_air_or_water: false,
        },
    );
    assert_eq!(blocked, SleepWaitResult::BlockedHostiles);

    if let Some(obl) = g.player.oblivion.as_mut() {
        obl.health = 10.0;
        obl.magicka = 5.0;
        obl.fatigue = 5.0;
        obl.major_skill_ups_since_level = MAJOR_SKILL_UPS_PER_LEVEL;
    }
    let waited = sleep_or_wait(
        &mut g,
        SleepWaitRequest {
            hours: 2,
            is_sleep: false,
            hostile_nearby: false,
            bed_allows_sleep: false,
            in_air_or_water: false,
        },
    );
    assert!(matches!(
        waited,
        SleepWaitResult::Completed {
            hours_elapsed: 2,
            ready_to_level_up: false,
            ..
        }
    ));

    let slept = sleep_or_wait(
        &mut g,
        SleepWaitRequest {
            hours: 8,
            is_sleep: true,
            hostile_nearby: false,
            bed_allows_sleep: true,
            in_air_or_water: false,
        },
    );
    assert!(matches!(
        slept,
        SleepWaitResult::Completed {
            hours_elapsed: 8,
            ready_to_level_up: true,
            ..
        }
    ));
    let obl = g.player.oblivion.as_ref().expect("obl");
    assert_eq!(obl.health, obl.max_health);
    assert_eq!(obl.magicka, obl.max_magicka());
    assert_eq!(obl.fatigue, obl.max_fatigue());

    // Verify Sleep level-up integration with oblivion_rpg.
    let lvl = g
        .player
        .oblivion
        .as_mut()
        .expect("obl")
        .apply_level_up([
            OblivionAttribute::Strength,
            OblivionAttribute::Endurance,
            OblivionAttribute::Agility,
        ])
        .expect("level up succeeds");
    assert_eq!(lvl.new_level, 2);

    // Horses & Fast Travel.
    let shadowmere = FormId(0x0003_2BF5);
    own_horse(&mut g, shadowmere);
    assert!(mount_horse(&mut g, shadowmere));
    assert!(g.oblivion_scripts.riding_horse);
    assert_eq!(g.oblivion_scripts.last_ridden_horse, Some(shadowmere));
    assert!(mounted_speed_multiplier(1.8, 50) > 1.8);
    assert!(dismount_horse(&mut g));
    assert!(!g.oblivion_scripts.riding_horse);
    assert_eq!(g.oblivion_scripts.last_ridden_horse, Some(shadowmere));

    // Fast travel allowed while mounted outdoors, blocked by each invalid state.
    assert_eq!(can_fast_travel(&FastTravelCheck { mounted: true, ..Default::default() }), Ok(()));
    assert_eq!(
        can_fast_travel(&FastTravelCheck { in_combat: true, ..Default::default() }),
        Err(FastTravelBlockReason::InCombat)
    );
    assert_eq!(
        can_fast_travel(&FastTravelCheck { is_interior: true, ..Default::default() }),
        Err(FastTravelBlockReason::Interior)
    );
    assert_eq!(
        can_fast_travel(&FastTravelCheck { in_oblivion_gate_interior: true, ..Default::default() }),
        Err(FastTravelBlockReason::OblivionGate)
    );
    assert_eq!(
        can_fast_travel(&FastTravelCheck { encumbered: true, ..Default::default() }),
        Err(FastTravelBlockReason::Encumbered)
    );
    assert_eq!(
        can_fast_travel(&FastTravelCheck { jumping_or_falling: true, ..Default::default() }),
        Err(FastTravelBlockReason::Airborne)
    );

    // XP helper wiring smoke.
    let _ = award_speechcraft_xp(&mut g, 5.0);
    let _ = award_security_xp(&mut g, 5.0);
}

#[test]
fn fnv_game_is_untouched_by_oblivion_systems() {
    let (data, forms, refs) = synthetic_game_data(false);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = make_game(&data, world);
    assert!(!g.is_oblivion());
    assert_eq!(report_crime(&mut g, CrimeKind::Murder, 0, None), 0);
    assert_eq!(
        resolve_arrest(&mut g, FormId(1), ArrestChoice::PayGold, 50, &[], 0),
        ArrestOutcome::NotOblivion
    );
    assert_eq!(train_skill(&mut g, OblivionSkill::Blade, 100), TrainingOutcome::NotOblivion);
    assert_eq!(
        sleep_or_wait(
            &mut g,
            SleepWaitRequest {
                hours: 4,
                is_sleep: true,
                hostile_nearby: false,
                bed_allows_sleep: true,
                in_air_or_water: false,
            }
        ),
        SleepWaitResult::NotOblivion
    );
    assert!(!mount_horse(&mut g, FormId(0x99)));
    assert!(!is_guard_actor(&g, FormId(0x99)));
    assert!(g.oblivion_scripts.is_empty());
}
