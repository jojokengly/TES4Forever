//! Permanent T252 regression tests covering all 6 Playtest R5E Polish & DB Black Door fixes:
//!
//! 1. `B36` — World Map marker click-to-fast-travel single event firing (no duplicate global
//!    observer), `DataState` initialization, exterior confirmation modal & interior refusal.
//! 2. `B52` — `MQ01` stage 24 combat stall: NPC-vs-NPC combat facing (`resolve_npc_combat_target_pos`),
//!    essential knockout recovery during active combat (`10 s` `fEssentialDeathTime`),
//!    zero false assault/murder crime on hostile Mythic Dawn assassins, and hostile dialogue block.
//! 3. `B38` — HUD compass inner-aperture edge-label culling/fade (`compass_cardinal_edge_alpha`).
//! 4. `B37` — Centered modal parchment for Oblivion `MQ01` Tutorial quest updates vs corner notices.
//! 5. `B35` + `B40` — `1:1` viewport-calibrated map drag-pan sensitivity and exact Armorer repair
//!    integers (`+10` at skill 5, `+55` at skill 50 for Str 40, matching 2006 `T236`).
//! 6. DB Sanctuary Black Door `000362CE -> 0002504F` (`Interior(151601)`) scripted door transfer:
//!    membership passphrase sync, `>= 16 s` scripted door wait budget, riddle Button 1 selection,
//!    and `Unlock` + bare `Activate` teleport to `0002504F`.

use std::path::PathBuf;

use bevy::picking::{
    backend::HitData,
    events::{Pointer, PointerClick},
    pointer::{Location, PointerButton, PointerId},
};
use bevy::prelude::*;
use fnv_game::oblivion_chargen::{
    perform_repair_hammer_with_max_health, MISC_REPAIR_HAMMER, QUEST_MQ01,
};
use fnv_game::oblivion_economy_social::oblivion_repair_hammer_health_gain;
use fnv_game::oblivion_gmst::OblivionGmstTable;
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionCharacterState, OblivionSkill};
use fnv_sim::forms::{ActorBase, BaseData, BaseForm, Door, FormStore, ItemKind};
use fnv_sim::refs::RefTable;
use fnv_sim::world::World as SimWorld;
use fnv_sim::{FormId, SimConfig};

use crate::ai::{resolve_npc_combat_target_pos, step_heading};
use crate::oblivion_hud::{
    compass_cardinal_edge_alpha, COMPASS_LABEL_EDGE_MARGIN, COMPASS_VIEW_WIDTH,
};
use crate::oblivion_menu::journal_map::{
    apply_map_pan_delta_in_viewport, on_fast_travel_pin_click, on_fast_travel_popup_click,
    resolve_fast_travel_popup_choice, FastTravelPinButton, FastTravelPopupButton,
};
use crate::oblivion_menu::{OblivionMenuState, OblivionTab};
use crate::pilot::{
    door_answer, prepare_scripted_door, scripted_door_wait_secs, DARK_SANCTUARY_BLACK_DOOR,
    DARK_SANCTUARY_INSIDE_DOOR,
};
use crate::test_fixtures::placed;

fn make_tes4_game_for_tests(refs: &RefTable) -> fnv_game::data::GameData {
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(&[]).unwrap()));
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = fnv_esm::schema::Schema::load_dir(root.join("oblivion")).unwrap();
    let functions = root.join("script/functions.json");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
    let mut data = fnv_game::data::GameData::build(
        lo,
        &schema,
        fnv_script::FunctionTable::load(&functions).unwrap(),
        &json,
        refs,
    );
    data.header_format = fnv_esm::raw::HeaderFormat::Tes4;
    data
}

fn make_item_base(
    id: FormId,
    sig: [u8; 4],
    name: &str,
    kind: ItemKind,
    weight: f32,
    value: i32,
) -> BaseForm {
    let mut data = crate::test_fixtures::item(kind);
    if let BaseData::Item(ref mut it) = data {
        it.value = Some(value);
        it.weight = Some(weight);
    }
    let mut b = crate::test_fixtures::base(id.0, Some(name), data);
    b.sig = sig;
    b
}

fn make_actor_base(id: FormId, name: &str) -> BaseForm {
    BaseForm {
        sig: *b"NPC_",
        ..crate::test_fixtures::base(
            id.0,
            Some(name),
            BaseData::Actor(ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        )
    }
}

fn synthetic_click(entity: Entity, position: Vec2) -> PointerClick {
    PointerClick {
        entity,
        pointer: Pointer::new(
            PointerId::Mouse,
            Location {
                target: bevy::camera::NormalizedRenderTarget::None {
                    width: 1280,
                    height: 720,
                },
                position,
            },
        ),
        button: PointerButton::Primary,
        hit: HitData::new(Entity::PLACEHOLDER, 0.0, None, None),
        duration: std::time::Duration::ZERO,
        count: 1,
    }
}

// ---------------------------------------------------------------------------
// 1. B36: Single pin click event (zero duplicates) + DataState + modal/refusal
// ---------------------------------------------------------------------------

#[test]
fn t252_b36_install_initializes_data_state_and_pin_click_fires_once() {
    let mut app = App::new();
    app.init_resource::<nvf_play::dialogue_menu::DialogueMenu>()
        .add_message::<nvf_play::pipboy::data::travel::FastTravelAsk>()
        .add_message::<nvf_play::pipboy::data::travel::FastTravelConfirmed>()
        .add_message::<nvf_play::menu::MenuInput>()
        .add_message::<nvf_play::menu::OpenInventory>()
        .add_message::<nvf_play::ui_sounds::PlayOblivionUiSfx>()
        .add_message::<crate::oblivion_magic::OblivionPotionDrinkRequest>()
        .add_message::<crate::oblivion_magic::OblivionPoisonApplyRequest>();
    crate::oblivion_menu::install(&mut app);

    assert!(
        app.world()
            .contains_resource::<nvf_play::pipboy::data::DataState>(),
        "oblivion_menu::install must initialize DataState so travel::answer can show popups"
    );

    let pin_entity = app
        .world_mut()
        .spawn(FastTravelPinButton {
            name: "Imperial City Market District".to_string(),
            u: 0.5,
            v: 0.5,
            form: Some(0x0002_6632),
        })
        .observe(on_fast_travel_pin_click)
        .id();

    app.world_mut()
        .trigger(synthetic_click(pin_entity, Vec2::new(640.0, 360.0)));
    app.world_mut().flush();

    let asks: Vec<u32> = app
        .world_mut()
        .resource_mut::<Messages<nvf_play::pipboy::data::travel::FastTravelAsk>>()
        .drain()
        .map(|m| m.0)
        .collect();
    assert_eq!(
        asks,
        vec![0x0002_6632],
        "clicking a World Map marker pin must fire FastTravelAsk exactly once (no duplicate global observer)"
    );

    // Clicking Yes on the confirmation popup fires FastTravelConfirmed exactly once and clears popup.
    {
        let mut ds = app
            .world_mut()
            .resource_mut::<nvf_play::pipboy::data::DataState>();
        ds.popup = Some(nvf_play::pipboy::data::travel::Popup::travel(
            0x0002_6632,
            "Travel to Imperial City Market District?".to_string(),
        ));
    }
    let yes_btn = app
        .world_mut()
        .spawn(FastTravelPopupButton(0))
        .observe(on_fast_travel_popup_click)
        .id();
    app.world_mut()
        .trigger(synthetic_click(yes_btn, Vec2::new(600.0, 400.0)));
    app.world_mut().flush();

    let confirmed: Vec<u32> = app
        .world_mut()
        .resource_mut::<Messages<nvf_play::pipboy::data::travel::FastTravelConfirmed>>()
        .drain()
        .map(|m| m.0)
        .collect();
    assert_eq!(confirmed, vec![0x0002_6632]);
    assert!(
        app.world()
            .resource::<nvf_play::pipboy::data::DataState>()
            .popup
            .is_none(),
        "confirmed popup must clear immediately"
    );

    // Interior refusal popup exposes OK button and resolves to None (no teleport).
    let refusal = nvf_play::pipboy::data::travel::Popup::refused(
        "You cannot fast travel from this location.".to_string(),
    );
    assert_eq!(refusal.text, "You cannot fast travel from this location.");
    assert_eq!(refusal.buttons, vec!["OK"]);
    assert_eq!(resolve_fast_travel_popup_choice(&refusal, 0), None);
}

// ---------------------------------------------------------------------------
// 2. B52: MQ01 Stage 24 Combat Stall (facing, knockout recovery, crime)
// ---------------------------------------------------------------------------

#[test]
fn t252_b52_npc_vs_npc_combat_facing_unconscious_recovery_and_no_false_crime() {
    let cell = FormId(0x0002_68D5);
    let baurus = FormId(0x0003_2A17);
    let assassin = FormId(0x0001_78C3);

    let mut forms = FormStore::default();
    forms
        .bases
        .insert(FormId(0x07), make_actor_base(FormId(0x07), "Player"));
    forms
        .bases
        .insert(FormId(0x1001), make_actor_base(FormId(0x1001), "Baurus"));
    forms
        .bases
        .insert(FormId(0x1002), make_actor_base(FormId(0x1002), "Assassin"));

    let mut refs = RefTable::default();
    let mut p_ref = placed(FormId::PLAYER_REF.0, 0x07, cell.0);
    p_ref.pos = [0.0, 0.0, 0.0];
    refs.refs.insert(FormId::PLAYER_REF, p_ref);

    let mut b_ref = placed(baurus.0, 0x1001, cell.0);
    b_ref.pos = [100.0, 100.0, 0.0];
    refs.refs.insert(baurus, b_ref);

    let mut a_ref = placed(assassin.0, 0x1002, cell.0);
    a_ref.pos = [100.0, 83.0, 0.0]; // 17u behind Baurus (+180 deg off North)
    refs.refs.insert(assassin, a_ref);

    let mut data = make_tes4_game_for_tests(&refs);
    for (base_id, essential) in [(FormId(0x1001), true), (FormId(0x1002), false)] {
        data.actors.insert(
            base_id,
            fnv_game::data::ActorDef {
                sig: *b"NPC_",
                essential,
                ..Default::default()
            },
        );
    }

    let world = SimWorld::new(&forms, &refs, SimConfig::default());
    nvf_play::install_extender_for_test();
    let mut game = fnv_game::Game::new(&data, world, Default::default());

    // 1. Assassin starts combat against Baurus, and Baurus retaliates against Assassin.
    game.start_combat(assassin, baurus);
    game.start_combat(baurus, assassin);

    // 2. NPC-vs-NPC combat facing resolves assassin's live position even when combat_target_player=false.
    let live = vec![
        (baurus, cell.0, [100.0, 100.0, 0.0]),
        (assassin, cell.0, [100.0, 83.0, 0.0]),
    ];
    let target_pos =
        resolve_npc_combat_target_pos(baurus, false, Some([0.0, 0.0, 0.0]), Some(&game), &live, cell.0)
            .expect("Baurus fighting an NPC assassin must resolve the assassin's position");
    assert_eq!(target_pos, [100.0, 83.0, 0.0]);
    let want_heading = (target_pos[0] - 100.0).atan2(target_pos[1] - 100.0); // PI (South)
    let mut heading = 0.0f32; // Facing North (+180 deg off assassin)
    for _ in 0..10 {
        heading = step_heading(heading, true, want_heading, 0.05);
    }
    let err = (want_heading - heading + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    assert!(
        err.abs() < 0.05,
        "Baurus must turn smoothly to face assassin within 0.5s, remaining error={err:.3} rad"
    );

    // 3. Essential knockout recovery during active combat: in Oblivion, Baurus recovers after 10s
    //    even while the assassin is still alive and fighting right next to him (no FNV Held stall!).
    let _ = game.hit(
        baurus,
        500.0,
        fnv_game::combat::HitInfo {
            attacker: Some(assassin),
            ..Default::default()
        },
    );
    assert!(
        game.knockout(baurus).is_some(),
        "essential Baurus should be knocked out at 0 HP"
    );
    game.time += 10.5;
    let woke = game.tick_knockouts(0.1);
    assert!(
        woke.contains(&baurus),
        "Oblivion essential NPC must recover after fEssentialDeathTime even during active combat"
    );
    let held_news = game
        .take_knockout_news()
        .into_iter()
        .any(|n| n.actor == baurus && n.what == fnv_game::unconscious::Happened::Held);
    assert!(
        !held_news,
        "Oblivion essential NPC must not emit FNV combat-hold knockout news"
    );

    // 4. Player attacking and killing the hostile Mythic Dawn assassin fighting Baurus
    //    must NEVER incur an Assault crime, Murder crime, or `player.murderer = true`!
    game.attacked_by(assassin, FormId::PLAYER_REF);
    let assault_notes: Vec<_> = game
        .crimes
        .take_notes()
        .into_iter()
        .filter(|n| {
            matches!(
                n,
                fnv_game::crime::Note::Crime {
                    kind: fnv_game::crime::Kind::Assault,
                    ..
                }
            )
        })
        .collect();
    assert!(
        assault_notes.is_empty(),
        "hitting a hostile MQ01 assassin fighting Baurus must not log an assault crime: {assault_notes:?}"
    );
    game.player_kills(assassin);
    assert!(
        !game.player.murderer,
        "killing a hostile MQ01 assassin fighting Baurus must not mark player as murderer"
    );
    let murder_notes: Vec<_> = game
        .crimes
        .take_notes()
        .into_iter()
        .filter(|n| {
            matches!(
                n,
                fnv_game::crime::Note::Crime {
                    kind: fnv_game::crime::Kind::Murder,
                    ..
                }
            )
        })
        .collect();
    assert!(
        murder_notes.is_empty(),
        "killing a hostile MQ01 assassin must not emit a murder crime: {murder_notes:?}"
    );
}

// ---------------------------------------------------------------------------
// 3. B38: HUD Compass Edge-Label Clipping
// ---------------------------------------------------------------------------

#[test]
fn t252_b38_compass_edge_labels_cull_cleanly_before_brass_bezel() {
    let vw = COMPASS_VIEW_WIDTH;
    // Centered cardinal label is 100% opaque.
    assert!((compass_cardinal_edge_alpha(vw * 0.5, 10.0, vw) - 1.0).abs() < 1e-5);
    // Any label whose left or right edge touches the brass frame margin is strictly hidden (0.0).
    assert_eq!(
        compass_cardinal_edge_alpha(COMPASS_LABEL_EDGE_MARGIN + 5.0, 10.0, vw),
        0.0
    );
    assert_eq!(
        compass_cardinal_edge_alpha(vw - COMPASS_LABEL_EDGE_MARGIN - 5.0, 10.0, vw),
        0.0
    );
    assert_eq!(compass_cardinal_edge_alpha(0.0, 8.0, vw), 0.0);
    assert_eq!(compass_cardinal_edge_alpha(vw, 8.0, vw), 0.0);
    // Inside the fade band it smoothly fades in (0 < alpha < 1).
    let fade = compass_cardinal_edge_alpha(COMPASS_LABEL_EDGE_MARGIN + 15.0, 10.0, vw);
    assert!(
        fade > 0.0 && fade < 1.0,
        "expected smooth fade in margin band, got {fade}"
    );
}

// ---------------------------------------------------------------------------
// 4. B37: Centered Modal Tutorial Parchment vs Non-Modal HUD Notices
// ---------------------------------------------------------------------------

#[test]
fn t252_b37_tutorial_quest_updates_open_centered_modal_not_corner_toast() {
    let mut forms = FormStore::default();
    forms
        .bases
        .insert(FormId(0x07), make_actor_base(FormId(0x07), "Player"));
    let mut refs = RefTable::default();
    refs.refs
        .insert(FormId::PLAYER_REF, placed(FormId::PLAYER_REF.0, 0x07, 0x268D5));
    let mut data = make_tes4_game_for_tests(&refs);

    let mut q_tut = fnv_game::quest::QuestDef {
        edid: Some("MQ01".into()),
        name: Some("Tutorial".into()),
        ..Default::default()
    };
    q_tut.stages.insert(
        10,
        vec![fnv_game::quest::StageEntry {
            log: Some("To move forward, press W. The mouse turns you.".into()),
            ..Default::default()
        }],
    );
    data.quests.insert(QUEST_MQ01, q_tut);

    // Interactive mode (`modal_message_boxes = true`, `answer_ok_boxes = false`): opens modal with Continue.
    let mut game = fnv_game::Game::new(
        &data,
        SimWorld::new(&forms, &refs, SimConfig::default()),
        Default::default(),
    );
    game.set_stage(QUEST_MQ01, 10);
    let front = game
        .front_box_state()
        .expect("MQ01 Tutorial stage must open a centered modal box");
    assert_eq!(front.buttons, 1);
    assert!(
        game.events.iter().any(|e| matches!(
            &e.kind,
            fnv_game::trace::EventKind::MessageShown { text: Some(t), buttons, .. }
                if t.starts_with("Quest Updated: Tutorial\n") && buttons == &vec!["Continue".to_string()]
        )),
        "Tutorial update must emit modal MessageShown with Continue button"
    );
    assert!(
        !game
            .events
            .iter()
            .any(|e| matches!(&e.kind, fnv_game::trace::EventKind::NoteShown { .. })),
        "Tutorial modal must not also emit a duplicate corner toast"
    );

    // `--no-messages` (`answer_ok_boxes = true`): stays non-blocking corner notice.
    let mut headless = fnv_game::Game::new(
        &data,
        SimWorld::new(&forms, &refs, SimConfig::default()),
        fnv_game::GameConfig {
            answer_ok_boxes: true,
            ..Default::default()
        },
    );
    headless.set_stage(QUEST_MQ01, 10);
    assert!(
        headless.front_box_state().is_none(),
        "--no-messages must not block on tutorial modal"
    );
    assert!(
        headless
            .events
            .iter()
            .any(|e| matches!(&e.kind, fnv_game::trace::EventKind::NoteShown { .. })),
        "--no-messages falls back cleanly to non-modal NoteShown"
    );
}

// ---------------------------------------------------------------------------
// 5. B35 + B40: 1:1 Map Drag-Pan Calibration & Exact Armorer Repair Integers
// ---------------------------------------------------------------------------

#[test]
fn t252_b35_and_b40_map_pan_1to1_and_armorer_exact_integers() {
    // B35: 96 px drag across a 960 px World Map at 1.0x zoom shifts UV by exactly 10% of 0.26 = 0.026.
    let mut st = OblivionMenuState {
        tab: OblivionTab::JournalMap,
        world_map_zoom: 1.0,
        world_map_pan: [0.0, 0.0],
        ..Default::default()
    };
    assert!(apply_map_pan_delta_in_viewport(
        &mut st, false, 96.0, -48.0, 960.0, 480.0
    ));
    assert!(
        (st.world_map_pan[0] - (-0.026)).abs() < 1e-4,
        "10% viewport drag must pan exactly 0.026 UV, got {}",
        st.world_map_pan[0]
    );
    assert!(
        (st.world_map_pan[1] - 0.026).abs() < 1e-4,
        "10% vertical drag must pan exactly 0.026 UV, got {}",
        st.world_map_pan[1]
    );

    // B40: Armorer repair at default Imperial Strength 40 matches 2006 T236 exact integers:
    // +10 HP (45 -> 55) at skill 5, +55 HP (45 -> 100) at skill 50.
    let gmst = OblivionGmstTable::canonical_defaults();
    assert!((oblivion_repair_hammer_health_gain(5, 40, &gmst) - 10.0).abs() < 1e-4);
    assert!((oblivion_repair_hammer_health_gain(50, 40, &gmst) - 55.0).abs() < 1e-4);

    let mut forms = FormStore::default();
    forms.bases.insert(
        MISC_REPAIR_HAMMER,
        make_item_base(
            MISC_REPAIR_HAMMER,
            *b"MISC",
            "Repair Hammer",
            ItemKind::Misc,
            1.0,
            15,
        ),
    );
    forms
        .bases
        .insert(FormId(0x07), make_actor_base(FormId(0x07), "Player"));
    let mut refs = RefTable::default();
    refs.refs
        .insert(FormId::PLAYER_REF, placed(FormId::PLAYER_REF.0, 0x07, 0x268D5));
    let data = make_tes4_game_for_tests(&refs);
    let mut game = fnv_game::Game::new(
        &data,
        SimWorld::new(&forms, &refs, SimConfig::default()),
        Default::default(),
    );
    game.world
        .add_item(FormId::PLAYER_REF, MISC_REPAIR_HAMMER, 5)
        .unwrap();

    let max_hp = 140.0;
    for (skill, expected_hp) in [(5u8, 55.0f32), (50u8, 100.0f32)] {
        let mut ch = OblivionCharacterState::default();
        ch.set_attribute(OblivionAttribute::Strength, 40);
        ch.skills[OblivionSkill::Armorer.index()] = skill;
        game.player.oblivion = Some(ch);
        let mut cond = (45.0 / max_hp) * 100.0;
        let _ = perform_repair_hammer_with_max_health(&mut game, &mut cond, max_hp, false, 0.99);
        let after_hp = (cond * max_hp / 100.0).round();
        assert_eq!(
            after_hp, expected_hp,
            "Armorer {skill} at Str 40 must repair 45 -> {expected_hp}"
        );
    }
}

// ---------------------------------------------------------------------------
// 6. DB Sanctuary Black Door 000362CE -> 0002504F Scripted Door Transfer
// ---------------------------------------------------------------------------

#[test]
fn t252_db_black_door_passphrase_wait_budget_and_transfer_to_sanctuary() {
    let basement = FormId(218_083);
    let sanctuary = FormId(151_601);
    let door_base = FormId(0x0002_6000);
    let dark00 = FormId(0x0003_62CF);
    let dark05 = FormId(0x0002_24F0);
    let dark00_scpt = FormId(0x0003_62D0);

    let mut forms = FormStore::default();
    forms.sigs.insert(FormId(0x07), *b"NPC_");
    forms
        .bases
        .insert(FormId(0x07), make_actor_base(FormId(0x07), "Player"));
    forms.sigs.insert(door_base, *b"DOOR");
    forms.bases.insert(
        door_base,
        BaseForm {
            sig: *b"DOOR",
            edid: Some("DarkSanctuaryDoor".into()),
            ..crate::test_fixtures::base(
                door_base.0,
                Some("Ancient Black Door"),
                BaseData::Door(Door {
                    automatic: false,
                    minimal_use: false,
                }),
            )
        },
    );

    let mut refs = RefTable::default();
    refs.refs.insert(
        FormId::PLAYER_REF,
        placed(FormId::PLAYER_REF.0, 0x07, basement.0),
    );

    let mut black_door = placed(DARK_SANCTUARY_BLACK_DOOR.0, door_base.0, basement.0);
    black_door.teleport = Some(fnv_sim::refs::Teleport {
        door: DARK_SANCTUARY_INSIDE_DOOR,
        pos: [4163.0, 390.0, 6127.0],
        rot: [0.0, 0.0, 0.0],
        no_alarm: false,
    });
    black_door.lock = Some(fnv_sim::refs::Lock {
        level: 100,
        key: None,
        leveled: false,
    });
    refs.refs.insert(DARK_SANCTUARY_BLACK_DOOR, black_door);

    let inside_door = placed(DARK_SANCTUARY_INSIDE_DOOR.0, door_base.0, sanctuary.0);
    refs.refs.insert(DARK_SANCTUARY_INSIDE_DOOR, inside_door);

    let mut data = make_tes4_game_for_tests(&refs);
    data.edids.insert("dark00general".into(), dark00);
    data.edids.insert("dark05assassinated".into(), dark05);
    data.quests.insert(
        dark00,
        fnv_game::quest::QuestDef {
            edid: Some("Dark00General".into()),
            script: Some(dark00_scpt),
            ..Default::default()
        },
    );
    data.quests.insert(
        dark05,
        fnv_game::quest::QuestDef {
            edid: Some("Dark05Assassinated".into()),
            ..Default::default()
        },
    );
    let unit_id = data.units.len();
    data.units.push(fnv_game::data::Compiled::new(
        fnv_script::unit::ScriptUnit {
            plugin: "Oblivion.esm".into(),
            owner: fnv_script::unit::UnitOwner::Script {
                form: dark00_scpt.0,
            },
            kind: fnv_script::unit::ScriptKind::Quest,
            header: Default::default(),
            variables: vec![fnv_script::unit::VarDecl {
                index: 1,
                ty: fnv_script::unit::VarType::Int,
                name: "SancDoorPass".into(),
            }],
            refs: Vec::new(),
            has_scda: false,
            bytes: Vec::new(),
            source: None,
        },
        fnv_script::ir::Program::default(),
        0,
    ));
    data.scripts.insert(dark00_scpt, unit_id);

    let mut game = fnv_game::Game::new(
        &data,
        SimWorld::new(&forms, &refs, SimConfig::default()),
        Default::default(),
    );

    // 1. Non-member player: prepare_scripted_door must NOT grant the passphrase.
    assert!(
        !prepare_scripted_door(&mut game, DARK_SANCTUARY_BLACK_DOOR),
        "non-Dark Brotherhood player must not receive Sanctuary passphrase"
    );

    // 2. Active Dark05Assassinated contract: prepare_scripted_door syncs Dark00General.SancDoorPass = 1.
    game.start_quest(dark05);
    game.set_stage(dark05, 10);
    assert!(
        prepare_scripted_door(&mut game, DARK_SANCTUARY_BLACK_DOOR),
        "Dark05 contract member must have Dark00General.SancDoorPass synced to 1"
    );
    let pass_val = game
        .instances
        .get(&fnv_game::game::InstKey::Quest { quest: dark00 })
        .and_then(|s| s.vars.get(&1))
        .map(|v| v.num())
        .unwrap_or(0.0);
    assert_eq!(pass_val, 1.0);

    // 3. Scripted door wait timeout exceeds the 5.2s riddle voice + MessageBox delay.
    assert!(scripted_door_wait_secs(&game, DARK_SANCTUARY_BLACK_DOOR.0, 8.0) >= 16.0);

    // 4. Pilot door_answer picks Button 1 ("Sanguine, my Brother.") over Button 0 ("<Say nothing...>").
    let labels = vec![
        "<Say nothing, and walk away.>".to_string(),
        "Sanguine, my Brother.".to_string(),
    ];
    let riddle_box = fnv_game::game::MessageBox {
        message: FormId(0),
        buttons: 2,
        pressed: None,
        owner: Some(format!("ref:0x{:08x}", DARK_SANCTUARY_BLACK_DOOR.0)),
        hidden: Vec::new(),
    };
    assert_eq!(door_answer(&game, &riddle_box, &labels), Some(1));

    // 5. After Button 1 unlocks and runs bare `DarkSanctuaryDoorRef.Activate` (ActMode::Default),
    //    the player transfers cleanly to `0002504F` in Cheydinhal Sanctuary (`Interior(151601)`).
    game.world.unlock(DARK_SANCTUARY_BLACK_DOOR).unwrap();
    let res = game
        .activate(
            FormId::PLAYER_REF,
            DARK_SANCTUARY_BLACK_DOOR,
            fnv_game::game::ActMode::Default,
        )
        .expect("unlocked Black Door default activation must succeed");
    assert_eq!(res["result"], "teleported", "unexpected activate response: {res}");
    assert_eq!(res["to_door"], format!("{DARK_SANCTUARY_INSIDE_DOOR}"));
    assert_eq!(game.cell_of(FormId::PLAYER_REF), Some(sanctuary));
}
