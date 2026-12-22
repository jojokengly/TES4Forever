//! Permanent T238 Playtest R5D + Live 2006 Parity automated regression tests covering all 10 fixes:
//! - B35: Remastered & Classic UI Local Map & World Map pan + zoom + bounds clamping
//! - B36: Click-to-Fast-Travel confirmation prompt, Oblivion eligibility & GameHour scaling (`17,640u -> +1.00h`)
//! - B16: `Show first-person body` toggle & Oblivion 1P `UpperBody` arm-only triangle filtering
//! - B37: Quest Updated / Tutorial popup newline separation, crisp serif typography & warm parchment ink
//! - B38: HUD Compass framing aspect (`220:84`), native `768px/360°` UV alignment & serif cardinal letters
//! - B05 & B06: `MQ01` Imperial Prison escort packages, Mythic Dawn Bound Mace ambush & Crumble Wall (`pushed`/`GetDestroyed` with `triggered == 0`)
//! - B24 & B25: Inventory & Hotkey potion drinking restoring live HP/MP/SP (instant + HoT + `DamageAV`/`ModAV`)
//! - B39: Oblivion Barter Buy/Sell prices responding to Disposition & Mercantile (`T236` Jensine parity)
//! - B40: Oblivion Armorer Repair Hammer flat HP gain (`Skill 5 -> +10 HP`, `Skill 50 -> +55 HP` at Str 50)
//! - B41: Oblivion Player Base Walk Speed calibrated to canonical GMSTs (`~106.7 u/s` at Speed 40)

use std::path::PathBuf;

use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use fnv_game::oblivion_chargen::perform_repair_hammer_with_max_health;
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionCharacterState, OblivionSkill};
use fnv_game::oblivion_economy_social::{
    oblivion_barter_price_multipliers, oblivion_repair_hammer_health_gain,
};
use fnv_game::oblivion_gmst::OblivionGmstTable;
use fnv_game::oblivion_living_world::{compute_oblivion_walk_run_speeds, OblivionMovementInputs};
use fnv_game::oblivion_magic::{
    CastDelivery, EffectItemDef, MagicSchool, OblivionMagicData, OblivionMagicEffectDef, PotionDef,
};
use fnv_sim::forms::{ActorBase, BaseData, BaseForm, FormStore, ItemKind};
use fnv_sim::refs::RefTable;
use fnv_sim::world::World as SimWorld;
use fnv_sim::{FormId, SimConfig};

use crate::ai::{
    collapsed, ensure_mq01_assassins_bound_mace, is_prison_escort_package, sync_prison_packages,
    OblivionAiSystemState, MQ01_AMBUSH_A_TARGETS, MQ01_AMBUSH_GATE, MQ01_BOUND_MACE,
    MQ01_SUBTERRANE_WOOD_DOOR,
};
use crate::combat_render::oblivion_arm_only_mesh;
use crate::oblivion_gmsts::compute_live_oblivion_move_speeds;
use crate::oblivion_hud::{
    compass_face_offset, compass_marker_fraction, split_oblivion_notice, COMPASS_CARDINALS,
    COMPASS_HEIGHT, COMPASS_STRIP_360, COMPASS_TICK_HEIGHT, COMPASS_VIEW_HEIGHT,
    COMPASS_VIEW_WIDTH, COMPASS_WIDTH, PARCHMENT_INK_BODY, PARCHMENT_INK_HEADING,
};
use crate::oblivion_magic::{
    advance_magic_timers_no_regen, apply_oblivion_potion_effects_to_game, heal_game_player_vitals,
    OblivionMagicRuntime,
};
use crate::oblivion_menu::barter_model::{
    barter_unit_quote_with_context, BarterPricingContext,
};
use crate::oblivion_menu::journal_map::{
    apply_map_pan_delta, apply_map_zoom_step, oblivion_fast_travel_hours, reset_map_view,
    resolve_fast_travel_popup_choice, LocalMapCrop, WorldMapCrop,
    OBLIVION_FAST_TRAVEL_UNITS_PER_HOUR_AT_TS30,
};
use crate::oblivion_menu::OblivionMenuState;
use crate::oblivion_options::{OptionId, FEATURES_OPTIONS};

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

fn make_effect(sig: [u8; 4], name: &str, base_cost: f32) -> OblivionMagicEffectDef {
    OblivionMagicEffectDef {
        form_id: FormId(u32::from_le_bytes(sig)),
        edid: name.replace(' ', ""),
        sig,
        name: name.to_string(),
        description: String::new(),
        model_path: String::new(),
        icon_path: String::new(),
        school: MagicSchool::Restoration,
        base_cost,
        flags: 0,
        associated_item: FormId(0),
        resist_value: -1,
        counter_effect_count: 0,
        counter_effects: Vec::new(),
        light_id: FormId(0),
        projectile_speed: 0.0,
        enchant_effect_id: FormId(0),
        enchant_shader_id: FormId(0),
        casting_sound_id: FormId(0),
        bolt_sound_id: FormId(0),
        hit_sound_id: FormId(0),
        area_sound_id: FormId(0),
        ce_enchant_factor: 1.0,
        ce_barter_factor: 1.0,
    }
}

fn make_item_base(id: FormId, sig: [u8; 4], name: &str, kind: ItemKind, weight: f32, value: i32) -> BaseForm {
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

// ---------------------------------------------------------------------------
// 1. B35: Remastered & Classic UI Local Map & World Map pan + zoom + bounds
// ---------------------------------------------------------------------------

#[test]
fn t238_b35_local_and_world_map_pan_zoom_clamped() {
    let mut state = OblivionMenuState::default();

    // World Map zoom in/out clamps to [0.26, 4.0].
    assert!(apply_map_zoom_step(&mut state, false, 2.0));
    assert!((state.world_map_zoom - 0.52).abs() < 1e-4);
    for _ in 0..20 {
        apply_map_zoom_step(&mut state, false, 2.0);
    }
    assert!((state.world_map_zoom - 4.0).abs() < 1e-4);
    for _ in 0..20 {
        apply_map_zoom_step(&mut state, false, 0.5);
    }
    assert!((state.world_map_zoom - 0.26).abs() < 1e-4);

    // Local Map zoom clamps to [0.6, 4.0].
    assert!(apply_map_zoom_step(&mut state, true, 1.5));
    assert!((state.local_map_zoom - 1.5).abs() < 1e-4);
    for _ in 0..20 {
        apply_map_zoom_step(&mut state, true, 2.0);
    }
    assert!((state.local_map_zoom - 4.0).abs() < 1e-4);
    for _ in 0..20 {
        apply_map_zoom_step(&mut state, true, 0.5);
    }
    assert!((state.local_map_zoom - 0.6).abs() < 1e-4);

    // Pan deltas move both World & Local viewports and stay strictly clamped.
    assert!(apply_map_zoom_step(&mut state, false, 4.0));
    assert!(apply_map_pan_delta(&mut state, false, 120.0, -80.0));
    assert!(state.world_map_pan[0] < 0.0 && state.world_map_pan[1] > 0.0);
    for _ in 0..100 {
        apply_map_pan_delta(&mut state, false, 10_000.0, 10_000.0);
    }
    assert!(state.world_map_pan[0].abs() <= 0.61);
    assert!(state.world_map_pan[1].abs() <= 0.61);

    assert!(apply_map_zoom_step(&mut state, true, 3.0));
    assert!(apply_map_pan_delta(&mut state, true, -90.0, 60.0));
    assert!(state.local_map_pan[0] > 0.0 && state.local_map_pan[1] < 0.0);
    for _ in 0..100 {
        apply_map_pan_delta(&mut state, true, -10_000.0, -10_000.0);
    }
    assert!(state.local_map_pan[0].abs() <= 0.51);
    assert!(state.local_map_pan[1].abs() <= 0.51);

    // Shared WorldMapCrop & LocalMapCrop transforms keep player + background consistent.
    let wcrop = WorldMapCrop::with_view(0.5, 0.5, true, 2.0, [0.05, -0.05]);
    assert!((wcrop.zoom_span - 0.13).abs() < 1e-5);
    let (wl, wt, ww, wh) = wcrop.bg_rect_pct();
    assert!(wl <= 0.0 && wt <= 0.0 && ww > 100.0 && wh > ww);

    let lcrop = LocalMapCrop::with_view(0.5, 0.5, 2.0, [0.1, -0.1]);
    assert!((lcrop.zoom_span - 0.5).abs() < 1e-5);
    let (lu, lv) = lcrop.remap(0.6, 0.4);
    assert!((lu - 0.5).abs() < 1e-4 && (lv - 0.5).abs() < 1e-4);

    // Reset restores 1.0 zoom & [0, 0] pan.
    assert!(reset_map_view(&mut state, true));
    assert_eq!(state.local_map_zoom, 1.0);
    assert_eq!(state.local_map_pan, [0.0, 0.0]);
    assert!(reset_map_view(&mut state, false));
    assert_eq!(state.world_map_zoom, 1.0);
    assert_eq!(state.world_map_pan, [0.0, 0.0]);
}

// ---------------------------------------------------------------------------
// 2. B36: Click-to-Fast-Travel confirmation prompt, eligibility & GameHour
// ---------------------------------------------------------------------------

#[test]
fn t238_b36_fast_travel_confirmation_eligibility_and_game_hour() {
    use nvf_play::pipboy::data::travel::{refusal, Checks, Popup, Refusal};

    // Confirmation popup Yes (index 0) returns marker FormId; No (index 1) cancels cleanly.
    let marker = 0x0001_65AAu32;
    let ask = Popup::travel(marker, "Travel to Imperial City Market District?".to_string());
    assert_eq!(ask.text, "Travel to Imperial City Market District?");
    assert_eq!(resolve_fast_travel_popup_choice(&ask, 0), Some(marker));
    assert_eq!(resolve_fast_travel_popup_choice(&ask, 1), None);

    // Refusal popup returns None on OK.
    let ref_box = Popup::refused("You cannot fast travel from this location.".to_string());
    assert_eq!(resolve_fast_travel_popup_choice(&ref_box, 0), None);

    // Canonical Oblivion eligibility rules: interior (place), combat, hostiles near, over-encumbered.
    let base = Checks { target: true, ..Default::default() };
    assert_eq!(refusal(&base), None);
    assert_eq!(refusal(&Checks { target: false, ..base }), Some(Refusal::Undiscovered));
    assert_eq!(refusal(&Checks { place: true, ..base }), Some(Refusal::Place));
    assert_eq!(refusal(&Checks { combat: true, ..base }), Some(Refusal::Combat));
    assert_eq!(refusal(&Checks { hostiles_near: true, ..base }), Some(Refusal::HostilesNear));
    assert_eq!(refusal(&Checks { encumbered: true, ..base }), Some(Refusal::Encumbered));

    // GameHour advancement calibrated to T241 live 2006 capture (`17,640u -> +1.00h` at TimeScale 30).
    let one_hr = oblivion_fast_travel_hours(OBLIVION_FAST_TRAVEL_UNITS_PER_HOUR_AT_TS30 as f32, 30.0);
    assert!((one_hr - 1.0).abs() < 1e-6, "17,640u at TimeScale 30 must advance +1.00h, got {one_hr}");
    let two_hr = oblivion_fast_travel_hours(35_280.0, 30.0);
    assert!((two_hr - 2.0).abs() < 1e-6);
    let half_ts = oblivion_fast_travel_hours(17_640.0, 15.0);
    assert!((half_ts - 0.5).abs() < 1e-6);
    assert_eq!(oblivion_fast_travel_hours(0.0, 30.0), 0.0);
}

// ---------------------------------------------------------------------------
// 3. B16: Show first-person body toggle + Oblivion 1P UpperBody arm-only filter
// ---------------------------------------------------------------------------

#[test]
fn t238_b16_first_person_body_toggle_and_arm_only_mesh_filter() {
    assert!(FEATURES_OPTIONS.contains(&OptionId::ShowFirstPersonBody));
    assert_eq!(OptionId::ShowFirstPersonBody.engine_key(), Some("first-person-body"));

    // Build a synthetic skinned Oblivion UpperBody mesh with 1 torso triangle (Spine1/Spine2/Pelvis)
    // and 1 arm triangle (L UpperArm / L Forearm / L Hand).
    let bones = vec![
        "Bip01 Pelvis".to_string(),
        "Bip01 Spine1".to_string(),
        "Bip01 Spine2".to_string(),
        "Bip01 L UpperArm".to_string(),
        "Bip01 L Forearm".to_string(),
        "Bip01 L Hand".to_string(),
    ];
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, default());
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_POSITION,
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [2.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
        ],
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_JOINT_INDEX,
        VertexAttributeValues::Uint16x4(vec![
            [0, 0, 0, 0], // Pelvis
            [1, 0, 0, 0], // Spine1
            [2, 0, 0, 0], // Spine2
            [3, 0, 0, 0], // L UpperArm
            [4, 0, 0, 0], // L Forearm
            [5, 0, 0, 0], // L Hand
        ]),
    );
    mesh.insert_attribute(
        Mesh::ATTRIBUTE_JOINT_WEIGHT,
        VertexAttributeValues::Float32x4(vec![[1.0, 0.0, 0.0, 0.0]; 6]),
    );
    mesh.insert_indices(Indices::U32(vec![0, 1, 2, 3, 4, 5]));

    let filtered = oblivion_arm_only_mesh(&mesh, &bones, fnv_actor::first_person::is_arm_bone)
        .expect("arm triangles must survive filtering");
    match filtered.indices() {
        Some(Indices::U32(idx)) => {
            assert_eq!(idx, &[3, 4, 5], "torso triangle must be stripped while arm triangle stays");
        }
        other => panic!("unexpected indices after arm filtering: {other:?}"),
    }

    // Pure torso mesh with zero arm vertices returns None (completely excluded from 1P arms rig).
    let mut torso_only = mesh.clone();
    torso_only.insert_indices(Indices::U32(vec![0, 1, 2]));
    assert!(
        oblivion_arm_only_mesh(&torso_only, &bones, fnv_actor::first_person::is_arm_bone).is_none(),
        "pure torso mesh must yield None on 1P arms rig"
    );
}

// ---------------------------------------------------------------------------
// 4. B37: Quest Updated / Tutorial Popup newline, serif font & warm ink
// ---------------------------------------------------------------------------

#[test]
fn t238_b37_quest_updated_popup_newline_and_warm_ink() {
    let raw = "Quest Updated: Tutorial\nYour Fatigue is represented by the green bar in the lower left corner.";
    let (heading, body) = split_oblivion_notice(raw);
    assert_eq!(heading.as_deref(), Some("Quest Updated: Tutorial"));
    assert_eq!(
        body,
        "Your Fatigue is represented by the green bar in the lower left corner."
    );
    assert!(!body.contains("Quest Updated:"), "heading must be separated from body");

    // Multi-line tutorial message preserves body paragraphs cleanly.
    let multi = "Quest Added: Deliver the Amulet\n\nI must find Jauffre at Weynon Priory.";
    let (h2, b2) = split_oblivion_notice(multi);
    assert_eq!(h2.as_deref(), Some("Quest Added: Deliver the Amulet"));
    assert_eq!(b2, "I must find Jauffre at Weynon Priory.");

    // Plain single-line corner message stays body-only without spurious heading.
    let (h3, b3) = split_oblivion_notice("You cannot go that way.");
    assert_eq!(h3, None);
    assert_eq!(b3, "You cannot go that way.");

    // Warm dark parchment ink must NOT be solid pure black.
    let h_srgba = PARCHMENT_INK_HEADING.to_srgba();
    let b_srgba = PARCHMENT_INK_BODY.to_srgba();
    assert!(h_srgba.red > h_srgba.blue && h_srgba.red > 0.25, "heading ink must be warm sepia/crimson");
    assert!(b_srgba.red > b_srgba.blue && b_srgba.red > 0.15, "body ink must be warm dark brown, not pure black");
}

// ---------------------------------------------------------------------------
// 5. B38: HUD Compass framing, native UV aspect & serif cardinal letters
// ---------------------------------------------------------------------------

#[test]
fn t238_b38_hud_compass_framing_uv_aspect_and_cardinals() {
    // Aspect ratio matches hud_compass_frame.dds visible bezel (`220x84` -> 2.619:1).
    let aspect = COMPASS_WIDTH / COMPASS_HEIGHT;
    assert!((aspect - (220.0 / 84.0)).abs() < 0.05, "compass frame aspect={aspect}");
    const {
        assert!(COMPASS_VIEW_WIDTH < COMPASS_WIDTH && COMPASS_VIEW_HEIGHT < COMPASS_HEIGHT);
    }
    assert_eq!(COMPASS_STRIP_360, 768.0, "360 deg strip must match native 768px UV span");
    assert_eq!(COMPASS_TICK_HEIGHT, 14.0);

    // All 8 Oblivion serif cardinal/intercardinal directions present at exact 45-degree steps.
    let expected = [
        ("N", 0.0),
        ("NE", 45.0),
        ("E", 90.0),
        ("SE", 135.0),
        ("S", 180.0),
        ("SW", 225.0),
        ("W", 270.0),
        ("NW", 315.0),
    ];
    assert_eq!(COMPASS_CARDINALS, expected);

    // Facing North (0 deg) centers North at viewport midpoint (`COMPASS_VIEW_WIDTH * 0.5`).
    let off_n = compass_face_offset(0.0, COMPASS_STRIP_360, COMPASS_VIEW_WIDTH);
    let north_x = off_n + COMPASS_STRIP_360;
    assert!(
        (north_x - COMPASS_VIEW_WIDTH * 0.5).abs() < 1e-3,
        "North must center at viewport midpoint: north_x={north_x}"
    );

    // Quest & discovered markers project cleanly inside [0.04, 0.96].
    assert_eq!(
        compass_marker_fraction(nvf_play::compass::Mark::Quest, 0.0, 90.0),
        Some(0.5)
    );
    assert_eq!(
        compass_marker_fraction(nvf_play::compass::Mark::Quest, 300.0, 90.0),
        Some(0.96)
    );
}

// ---------------------------------------------------------------------------
// 6. B05 & B06: MQ01 Escort, Bound Mace Ambush, Gate Unlock & Crumble Wall
// ---------------------------------------------------------------------------

#[test]
fn t238_b05_b06_mq01_escort_ambush_gate_and_crumble_wall() {
    // B05: Secret-passage & post-ambush escort packages are protected against doorway deflection.
    for pkg in [
        0x32b16, 0x4d84e, 0x2c2f0, 0x4d84d, 0x32b18, 0x32b19, 0x32b15, 0x32b17, 0x1513a, 0x15139,
        0x15138,
    ] {
        assert!(
            is_prison_escort_package(Some(FormId(pkg))),
            "MQ01 escort package {:08X} must be covered",
            pkg
        );
    }
    assert_eq!(MQ01_AMBUSH_A_TARGETS.len(), 4);
    assert_eq!(MQ01_AMBUSH_A_TARGETS[3], (FormId(0x0001_78c4), FormId(0x0003_2a15)));

    let mut forms = FormStore::default();
    let mut mace_base = make_item_base(
        MQ01_BOUND_MACE,
        *b"WEAP",
        "Bound Mace",
        ItemKind::Weapon,
        0.0,
        0,
    );
    if let BaseData::Item(ref mut it) = mace_base.data {
        it.drawable = true;
        it.health = Some(100);
    }
    forms.bases.insert(mace_base.id, mace_base);
    let mut refs = RefTable::default();
    for (i, (assassin, _)) in MQ01_AMBUSH_A_TARGETS.iter().enumerate() {
        let base_id = FormId(0x0009_0001 + i as u32);
        forms.bases.insert(base_id, make_actor_base(base_id, "Mythic Dawn Assassin"));
        let mut p = crate::test_fixtures::placed(assassin.0, base_id.0, 0x0002_68D5);
        p.pos = [-500.0, 100.0 + i as f32 * 40.0, 0.0];
        p.scale = Some(1.0);
        refs.refs.insert(p.id, p);
    }
    for door_id in [MQ01_AMBUSH_GATE, MQ01_SUBTERRANE_WOOD_DOOR] {
        let mut p = crate::test_fixtures::placed(door_id.0, 0x0009_1000, 0x0002_68D5);
        p.scale = Some(1.0);
        p.lock = Some(fnv_sim::refs::Lock {
            level: 100,
            key: Some(FormId(0x0002_6C12)),
            leveled: false,
        });
        refs.refs.insert(p.id, p);
    }
    let crumble = FormId(0x0003_E31C);
    let crumble_base_id = FormId(0x0003_E31B);
    let crumble_script_id = FormId(0x0003_E31D);
    let mut crumble_base = crate::test_fixtures::base(
        crumble_base_id.0,
        Some("CGCrumbleWall01"),
        BaseData::Activator,
    );
    crumble_base.sig = *b"ACTI";
    crumble_base.script = Some(crumble_script_id);
    forms.bases.insert(crumble_base.id, crumble_base);
    refs.refs.insert(
        crumble,
        crate::test_fixtures::placed(crumble.0, crumble_base_id.0, 0x0002_68D5),
    );
    let mut data = make_tes4_game_for_tests(&refs);
    let unit = fnv_script::ScriptUnit {
        plugin: "Oblivion.esm".to_string(),
        owner: fnv_script::UnitOwner::Script {
            form: crumble_script_id.0,
        },
        kind: fnv_script::ScriptKind::Object,
        header: fnv_script::unit::Header {
            variable_count: 2,
            ..Default::default()
        },
        variables: vec![
            fnv_script::VarDecl {
                index: 1,
                name: "triggered".to_string(),
                ty: fnv_script::VarType::Int,
            },
            fnv_script::VarDecl {
                index: 2,
                name: "pushed".to_string(),
                ty: fnv_script::VarType::Int,
            },
        ],
        refs: Vec::new(),
        has_scda: false,
        bytes: Vec::new(),
        source: None,
    };
    let uid = data.units.len();
    data.units.push(fnv_game::data::Compiled::new(
        unit,
        fnv_script::Program {
            script_name: true,
            blocks: Vec::new(),
            top: Vec::new(),
        },
        0,
    ));
    data.scripts.insert(crumble_script_id, uid);
    data.form_script.insert(crumble_base_id, crumble_script_id);
    let world = SimWorld::new(&forms, &refs, SimConfig::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    game.set_loaded([FormId(0x0002_68D5)].into_iter().collect());

    // Bound Mace equipped on all 4 assassins.
    ensure_mq01_assassins_bound_mace(&mut game);
    for (assassin, _) in MQ01_AMBUSH_A_TARGETS {
        assert_eq!(game.world.item_count(assassin, MQ01_BOUND_MACE).unwrap_or(0), 1);
        assert!(game.world.equipment(assassin).unwrap_or_default().contains(&MQ01_BOUND_MACE));
    }

    // CharacterGen 28 unlocks & opens follow-on gate 0003F1B0 while keeping wooden door 00026C11 locked.
    game.quests
        .entry(fnv_game::oblivion_chargen::QUEST_CHARACTERGEN)
        .or_default()
        .stages_done
        .insert(28);
    let mut ai_state = OblivionAiSystemState::default();
    sync_prison_packages(&mut game, &mut ai_state);
    let is_locked = |g: &mut fnv_game::Game<'_>, id: FormId| {
        g.world
            .get(id)
            .ok()
            .and_then(|r| r.lock.as_ref())
            .is_some_and(|l| l.locked)
    };
    let is_open = |g: &fnv_game::Game<'_>, id: FormId| {
        g.world.peek(id).is_some_and(|r| r.open)
    };
    assert!(!is_locked(&mut game, MQ01_AMBUSH_GATE), "0003F1B0 gate must unlock at stage 28");
    assert!(is_open(&game, MQ01_AMBUSH_GATE), "0003F1B0 gate must open at stage 28");
    assert!(
        is_locked(&mut game, MQ01_SUBTERRANE_WOOD_DOOR),
        "00026C11 wooden door must stay locked (Needs a key)"
    );

    // B06: Crumble Wall (`0003E31C`) collapses via `pushed >= 1` OR `destroyed`, even when `triggered == 0`!
    assert!(!collapsed(&game, crumble, None));
    assert!(game.set_ref_var_named(crumble, "triggered", 0.0));
    assert!(game.set_ref_var_named(crumble, "pushed", 1.0));
    assert!(
        collapsed(&game, crumble, None),
        "crumble wall must collapse when pushed >= 1 even if triggered == 0"
    );

    // Also collapses via GetDestroyed even when pushed == 0 and triggered == 0.
    assert!(game.set_ref_var_named(crumble, "pushed", 0.0));
    assert!(!collapsed(&game, crumble, None));
    game.extra.entry(crumble).or_default().destroyed = true;
    assert!(collapsed(&game, crumble, None));
}

// ---------------------------------------------------------------------------
// 7. B24 & B25: Potions restore actual HP/MP/SP (DamageAV, ModAV & HoT)
// ---------------------------------------------------------------------------

#[test]
fn t238_b24_b25_potions_restore_actual_hp_mp_sp_under_damage_and_modav() {
    let forms = FormStore::default();
    let refs = RefTable::default();
    let data = make_tes4_game_for_tests(&refs);
    let world = SimWorld::new(&forms, &refs, SimConfig::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());

    let mut ch = OblivionCharacterState::default();
    ch.set_attribute(OblivionAttribute::Strength, 40);
    ch.set_attribute(OblivionAttribute::Intelligence, 50);
    ch.set_attribute(OblivionAttribute::Willpower, 40);
    ch.set_attribute(OblivionAttribute::Agility, 40);
    ch.set_attribute(OblivionAttribute::Endurance, 40);
    ch.max_health = 80.0;
    ch.health = 80.0; // Deliberately stale to reproduce T237 bug!
    ch.magicka = 30.0;
    ch.fatigue = 50.0;
    game.player.oblivion = Some(ch);

    let mut magic_data = OblivionMagicData::default();
    for eff in [
        make_effect(*b"REHE", "Restore Health", 10.0),
        make_effect(*b"RESP", "Restore Magicka", 10.0),
        make_effect(*b"REFA", "Restore Fatigue", 10.0),
    ] {
        magic_data.magic_effects_by_sig.insert(eff.sig, eff.form_id);
        magic_data.magic_effects.insert(eff.form_id, eff);
    }

    let heal_pot = PotionDef {
        form_id: FormId(0x0000_9310),
        edid: "PotionRestoreHealthW".into(),
        name: "Weak Potion of Healing".into(),
        model_path: String::new(),
        icon_path: String::new(),
        weight: 0.5,
        value: 15,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"REHE",
            magnitude: 20,
            area: 0,
            duration: 0,
            delivery: CastDelivery::OnSelf,
            actor_value: -1,
        }],
    };
    let mut rt = OblivionMagicRuntime {
        data: Some(magic_data.clone()),
        ..Default::default()
    };

    // Case A: DamageAV Health 40 (`80 -> 40`) -> Weak Potion of Healing restores `+20 HP` (`40 -> 60`).
    game.extra
        .entry(FormId::PLAYER_REF)
        .or_default()
        .av_damage
        .insert(fnv_game::combat::HEALTH, 40.0);
    let (dhp, _, _) = apply_oblivion_potion_effects_to_game(&mut rt, &mut game, &magic_data, &heal_pot);
    assert!((dhp - 20.0).abs() < 1e-4, "expected +20 HP restore, got {dhp}");
    let rem_dmg = *game
        .extra
        .get(&FormId::PLAYER_REF)
        .and_then(|e| e.av_damage.get(&fnv_game::combat::HEALTH))
        .unwrap_or(&0.0);
    assert!((rem_dmg - 20.0).abs() < 1e-4, "av_damage must drop 40 -> 20, got {rem_dmg}");
    assert!((game.player.oblivion.as_ref().unwrap().health - 60.0).abs() < 1e-4);

    // Case B: ModAV Health -40 (`80 -> 40`, matching T237 live harness) -> restores `+20 HP` (`40 -> 60`).
    game.extra.entry(FormId::PLAYER_REF).or_default().av_damage.clear();
    game.extra
        .entry(FormId::PLAYER_REF)
        .or_default()
        .av_permanent
        .insert(fnv_game::combat::HEALTH, -40.0);
    game.player.oblivion.as_mut().unwrap().health = 80.0; // Stale again
    let (dhp2, _, _) = apply_oblivion_potion_effects_to_game(&mut rt, &mut game, &magic_data, &heal_pot);
    assert!((dhp2 - 20.0).abs() < 1e-4, "ModAV Health -40 must still restore +20 HP, got {dhp2}");
    let perm_after = *game
        .extra
        .get(&FormId::PLAYER_REF)
        .and_then(|e| e.av_permanent.get(&fnv_game::combat::HEALTH))
        .unwrap_or(&0.0);
    assert!((perm_after - (-20.0)).abs() < 1e-4, "av_permanent must heal -40 -> -20, got {perm_after}");

    // Case C: Over-time HoT Restore Health + Restore Magicka + Restore Fatigue potion.
    let hot_pot = PotionDef {
        form_id: FormId(0x0000_930D),
        edid: "PotionRestoreHealth".into(),
        name: "Potion of Healing".into(),
        model_path: String::new(),
        icon_path: String::new(),
        weight: 0.5,
        value: 30,
        flags: 0,
        effects: vec![
            EffectItemDef {
                effect_sig: *b"REHE",
                magnitude: 5,
                area: 0,
                duration: 4,
                delivery: CastDelivery::OnSelf,
                actor_value: -1,
            },
            EffectItemDef {
                effect_sig: *b"RESP",
                magnitude: 25,
                area: 0,
                duration: 0,
                delivery: CastDelivery::OnSelf,
                actor_value: -1,
            },
            EffectItemDef {
                effect_sig: *b"REFA",
                magnitude: 30,
                area: 0,
                duration: 0,
                delivery: CastDelivery::OnSelf,
                actor_value: -1,
            },
        ],
    };
    game.extra.entry(FormId::PLAYER_REF).or_default().av_permanent.clear();
    game.extra
        .entry(FormId::PLAYER_REF)
        .or_default()
        .av_damage
        .insert(fnv_game::combat::HEALTH, 30.0);
    game.player.oblivion.as_mut().unwrap().health = 50.0;
    crate::oblivion_magic::drink_oblivion_potion(&mut rt, &hot_pot)
        .expect("timed HoT potion must register in active_potions");
    let (_, dmp, dsp) = apply_oblivion_potion_effects_to_game(&mut rt, &mut game, &magic_data, &hot_pot);
    assert!((dmp - 25.0).abs() < 1e-4, "Restore Magicka must restore +25 MP");
    assert!((dsp - 30.0).abs() < 1e-4, "Restore Fatigue must restore +30 SP");

    // Tick 2 seconds of HoT (+10 HP) and mirror into Game vitals (`av_damage`: 30 -> 25 -> 15).
    let hp_before = game.player.oblivion.as_ref().unwrap().health;
    advance_magic_timers_no_regen(&mut rt, game.player.oblivion.as_mut(), 2.0, 2.0);
    let hp_gain = (game.player.oblivion.as_ref().unwrap().health - hp_before).max(0.0);
    assert!((hp_gain - 10.0).abs() < 1e-3, "2s of 5 pts/s HoT must heal +10 HP, got {hp_gain}");
    heal_game_player_vitals(&mut game, hp_gain, 0.0);
    let rem_hot_dmg = *game
        .extra
        .get(&FormId::PLAYER_REF)
        .and_then(|e| e.av_damage.get(&fnv_game::combat::HEALTH))
        .unwrap_or(&0.0);
    assert!((rem_hot_dmg - 15.0).abs() < 1e-3, "expected 15 remaining damage after 5+10 HP heal, got {rem_hot_dmg}");
}

// ---------------------------------------------------------------------------
// 8. B39: Barter Buy/Sell prices respond to Disposition & Mercantile (T236)
// ---------------------------------------------------------------------------

#[test]
fn t238_b39_barter_prices_respond_to_disposition_and_mercantile() {
    let gmst = OblivionGmstTable::canonical_defaults();

    // T236 Jensine (`Mercantile=67, Luck=55`): Sword (value 20), Potion (value 46).
    let ctx_d50 = BarterPricingContext {
        player_mercantile: 5,
        merchant_mercantile: 67,
        merchant_luck: 55,
        disposition: 50,
        haggle_slider: 0,
        merchant_gold_cap: 600,
    };
    let ctx_d90 = BarterPricingContext {
        disposition: 90,
        ..ctx_d50
    };

    let sword_buy_50 = barter_unit_quote_with_context(20, true, 1.0, ctx_d50, &gmst);
    let sword_buy_90 = barter_unit_quote_with_context(20, true, 1.0, ctx_d90, &gmst);
    let pot_buy_50 = barter_unit_quote_with_context(46, true, 1.0, ctx_d50, &gmst);
    let pot_buy_90 = barter_unit_quote_with_context(46, true, 1.0, ctx_d90, &gmst);
    let sword_sell_50 = barter_unit_quote_with_context(20, false, 1.0, ctx_d50, &gmst);
    let pot_sell_50 = barter_unit_quote_with_context(46, false, 1.0, ctx_d50, &gmst);

    assert_eq!(sword_buy_50, 35, "Disp 50 Iron Longsword buy must match 2006 (35g)");
    assert_eq!(sword_buy_90, 34, "Disp 90 Iron Longsword buy must drop to 2006 (34g)");
    assert_eq!(pot_buy_50, 79, "Disp 50 Potion buy must match 2006 (79g)");
    assert_eq!(pot_buy_90, 77, "Disp 90 Potion buy must drop to 2006 (77g)");
    assert_eq!(sword_sell_50, 9, "Disp 50 Iron Longsword sell must match 2006 (9g)");
    assert_eq!(pot_sell_50, 20, "Disp 50 Potion sell must match 2006 (20g)");

    // Higher Disposition, lower Merchant Mercantile, and higher Haggle Slider strictly
    // lower buy price and raise sell price.
    let (buy_d50, sell_d50) = oblivion_barter_price_multipliers(5, 67, 55.0, 50, 0.0, 1.0, &gmst);
    let (buy_d90, sell_d90) = oblivion_barter_price_multipliers(5, 67, 55.0, 90, 0.0, 1.0, &gmst);
    assert!(buy_d90 < buy_d50 && sell_d90 > sell_d50);
    let (buy_m20, sell_m20) = oblivion_barter_price_multipliers(5, 20, 50.0, 50, 0.0, 1.0, &gmst);
    assert!(buy_m20 < buy_d50 && sell_m20 > sell_d50);
    let (buy_hag, sell_hag) = oblivion_barter_price_multipliers(75, 67, 55.0, 50, 20.0, 1.0, &gmst);
    assert!(buy_hag < buy_d50 && sell_hag > sell_d50);

    // Master Mercantile (100) achieves exact 100% / 100% base value.
    let (buy_m, sell_m) = oblivion_barter_price_multipliers(100, 67, 55.0, 50, 0.0, 1.0, &gmst);
    assert!((buy_m - 1.0).abs() < 1e-4 && (sell_m - 1.0).abs() < 1e-4);

    // Novice (<25) suffers extra damaged-item wear penalty when selling, Apprentice (25+) ignores it.
    let (_, sell_novice_worn) = oblivion_barter_price_multipliers(10, 50, 50.0, 50, 0.0, 0.5, &gmst);
    let (_, sell_apprentice_worn) = oblivion_barter_price_multipliers(25, 50, 50.0, 50, 0.0, 0.5, &gmst);
    assert!(sell_apprentice_worn > sell_novice_worn);
}

// ---------------------------------------------------------------------------
// 9. B40: Armorer Repair Amount matches original 2006 (T236)
// ---------------------------------------------------------------------------

#[test]
fn t238_b40_armorer_repair_amount_matches_2006() {
    let gmst = OblivionGmstTable::canonical_defaults();

    // Canonical Oblivion engine repair formula (`B40`):
    // fRepairArmorerBase (1.0) + Armorer * 1.0 + Strength * 0.1.
    // With default Imperial Strength 40: Armorer 5 -> +10 HP (45->55), Armorer 50 -> +55 HP (45->100).
    assert!((oblivion_repair_hammer_health_gain(5, 40, &gmst) - 10.0).abs() < 1e-4);
    assert!((oblivion_repair_hammer_health_gain(50, 40, &gmst) - 55.0).abs() < 1e-4);

    // Iron Longsword (00000C0C, max_health = 140), starting at 45/140 (32.1429%):
    // Skill 5 -> +10 HP (55/140), Skill 50 -> +55 HP (100/140).
    let mut forms = FormStore::default();
    let hammer_base = make_item_base(
        fnv_game::oblivion_chargen::MISC_REPAIR_HAMMER,
        *b"MISC",
        "Repair Hammer",
        ItemKind::Misc,
        1.0,
        15,
    );
    forms.bases.insert(hammer_base.id, hammer_base);
    let player_base = make_actor_base(FormId(0x0000_0007), "Player");
    forms.bases.insert(player_base.id, player_base);
    let mut refs = RefTable::default();
    refs.refs.insert(
        FormId::PLAYER_REF,
        crate::test_fixtures::placed(FormId::PLAYER_REF.0, 0x0000_0007, 0x0002_68D5),
    );
    let data = make_tes4_game_for_tests(&refs);
    let world = SimWorld::new(&forms, &refs, SimConfig::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    game.world
        .add_item(FormId::PLAYER_REF, fnv_game::oblivion_chargen::MISC_REPAIR_HAMMER, 5)
        .expect("player must receive repair hammers");

    let max_hp = 140.0;
    let start_pct = (45.0 / max_hp) * 100.0;

    let mut ch5 = OblivionCharacterState::default();
    ch5.set_attribute(OblivionAttribute::Strength, 40);
    ch5.skills[OblivionSkill::Armorer.index()] = 5;
    game.player.oblivion = Some(ch5);
    let mut cond5 = start_pct;
    let res5 = perform_repair_hammer_with_max_health(&mut game, &mut cond5, max_hp, false, 0.99);
    assert!(matches!(res5, fnv_game::oblivion_chargen::RepairOutcome::Repaired { .. }));
    let hp_after_5 = cond5 * max_hp / 100.0;
    assert!((hp_after_5 - 55.0).abs() < 0.05, "Skill 5 must repair 45 -> 55 HP, got {hp_after_5}");

    let mut ch50 = OblivionCharacterState::default();
    ch50.set_attribute(OblivionAttribute::Strength, 40);
    ch50.skills[OblivionSkill::Armorer.index()] = 50;
    game.player.oblivion = Some(ch50);
    let mut cond50 = start_pct;
    let res50 = perform_repair_hammer_with_max_health(&mut game, &mut cond50, max_hp, false, 0.99);
    assert!(matches!(res50, fnv_game::oblivion_chargen::RepairOutcome::Repaired { .. }));
    let hp_after_50 = cond50 * max_hp / 100.0;
    assert!((hp_after_50 - 100.0).abs() < 0.05, "Skill 50 must repair 45 -> 100 HP, got {hp_after_50}");

    // Expert (75+) can repair up to 125%; Master (100) hammer never breaks.
    let mut ch100 = OblivionCharacterState::default();
    ch100.set_attribute(OblivionAttribute::Strength, 50);
    ch100.skills[OblivionSkill::Armorer.index()] = 100;
    game.player.oblivion = Some(ch100);
    let mut cond100 = 100.0;
    let res100 = perform_repair_hammer_with_max_health(&mut game, &mut cond100, max_hp, true, 0.0);
    match res100 {
        fnv_game::oblivion_chargen::RepairOutcome::Repaired {
            new_condition,
            hammer_broke,
            ..
        } => {
            assert!((new_condition - 125.0).abs() < 0.05);
            assert!(!hammer_broke, "master armorer hammer never breaks");
        }
        other => panic!("master armorer must repair magic items to 125%, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// 10. B41: Player Base Walk Speed matches original 2006 (T235: ~106.7 u/s)
// ---------------------------------------------------------------------------

#[test]
fn t238_b41_player_base_walk_speed_matches_2006() {
    let gmst = OblivionGmstTable::canonical_defaults();

    // Unarmed/unencumbered Speed 40 / Athletics 5:
    // weapon_drawn=true  -> 106.0 u/s (within 0.7% of 2006's 106.7 u/s!)
    // weapon_drawn=false -> 116.6 u/s (1.1x fMoveNoWeaponMult)
    let drawn = OblivionMovementInputs {
        speed: 40.0,
        athletics: 5.0,
        strength: 40.0,
        weapon_drawn: true,
        ..Default::default()
    };
    let (walk_drawn, run_drawn) = compute_oblivion_walk_run_speeds(&drawn, &gmst);
    assert!(
        (walk_drawn - 106.0).abs() < 2.0,
        "Speed 40 drawn walk must match ~106 u/s, got {walk_drawn}"
    );
    assert!(
        (run_drawn - 323.3).abs() < 10.0,
        "Speed 40 drawn run must stay ~323 u/s, got {run_drawn}"
    );

    // Live MoveSpeeds helper reflects character Speed/Athletics & weapon-drawn state.
    let mut ch = OblivionCharacterState::default();
    ch.set_attribute(OblivionAttribute::Speed, 40);
    ch.skills[OblivionSkill::Athletics.index()] = 5;
    let live_sheathed = compute_live_oblivion_move_speeds(Some(&ch), None, None, false, None);
    let live_drawn = compute_live_oblivion_move_speeds(Some(&ch), None, None, true, None);
    assert!(
        live_sheathed.walk > live_drawn.walk && live_drawn.walk > 100.0,
        "Oblivion walk speed must beat old FNV 81.7 u/s (sheathed={}, drawn={})",
        live_sheathed.walk,
        live_drawn.walk
    );
    assert!(
        (live_sheathed.run - 355.0).abs() < 15.0 && (live_drawn.run - 323.0).abs() < 15.0,
        "Oblivion run speed must match ~323..355 u/s (sheathed={}, drawn={})",
        live_sheathed.run,
        live_drawn.run
    );
}
