//! Focused unit tests for the Oblivion journal UI, BSA asset helpers, M1/L1 fixes,
//! layout toggle, and 8-slot brass Hotkey Wheel geometry.

use super::assets::{
    format_tamrielic_date, normalize_icon_path, skill_icon_path, OblivionUiLayout,
};
use super::hotkey_wheel::{slot_angle_rad, slot_center_offset, HotkeyEntry, HotkeyWheelState};
use super::inventory::{InvCategory, InvItemRow, InventorySnapshot};
use super::journal_map::{JournalMapSnapshot, MapMode, QuestFilter, QuestRow};
use super::magic::{MagicFilter, MagicSnapshot, SpellRow};
use super::stats::{grouped_skills, mastery_badge, StatsSnapshot, StatsSubTab};
use super::style::{
    compass_face_strip_left_pct, septims_label, DECOR_FLOURISH_UV, GEN_EDGE_BOTTOM_V,
    GEN_EDGE_LEFT_U, GEN_EDGE_RIGHT_U, GEN_EDGE_TOP_V, HUD_BACK_UV, HUD_FRAME_UV, MAIN_TOP_CLIP_UV,
};
use super::submenus::{tumbler_pin_geometry, LevelUpView, PersuasionWheelView};
use super::{tab_key_action, OblivionMenuState, OblivionTab};
use bevy::prelude::KeyCode;
use fnv_game::oblivion_magic::{CastDelivery, MagicSchool};
use fnv_game::oblivion_rpg::{MasteryTier, OblivionAttribute, OblivionSpecialization};
use fnv_game::oblivion_systems::{
    LockTier, NpcPersonality, PersuasionAction, PersuasionWheel, ReactionLevel,
};
use fnv_sim::forms::ItemKind;
use fnv_sim::FormId;
use std::f32::consts::FRAC_PI_2;

#[test]
fn tab_switching_handles_digits_fkeys_letters_and_wrapping() {
    assert_eq!(tab_key_action(OblivionTab::Inventory, KeyCode::Digit1), Some(OblivionTab::Stats));
    assert_eq!(tab_key_action(OblivionTab::Stats, KeyCode::Digit2), Some(OblivionTab::Inventory));
    assert_eq!(tab_key_action(OblivionTab::Stats, KeyCode::Digit3), Some(OblivionTab::Magic));
    assert_eq!(tab_key_action(OblivionTab::Stats, KeyCode::Digit4), Some(OblivionTab::JournalMap));

    assert_eq!(tab_key_action(OblivionTab::Inventory, KeyCode::F1), Some(OblivionTab::Stats));
    assert_eq!(tab_key_action(OblivionTab::Stats, KeyCode::F2), Some(OblivionTab::Inventory));
    assert_eq!(tab_key_action(OblivionTab::Stats, KeyCode::F3), Some(OblivionTab::Magic));
    assert_eq!(tab_key_action(OblivionTab::Stats, KeyCode::F4), Some(OblivionTab::JournalMap));

    assert_eq!(tab_key_action(OblivionTab::Stats, KeyCode::KeyI), Some(OblivionTab::Inventory));
    assert_eq!(tab_key_action(OblivionTab::Stats, KeyCode::KeyM), Some(OblivionTab::Magic));
    assert_eq!(tab_key_action(OblivionTab::Stats, KeyCode::KeyJ), Some(OblivionTab::JournalMap));

    assert_eq!(OblivionTab::Stats.step(-1), OblivionTab::JournalMap);
    assert_eq!(OblivionTab::JournalMap.step(1), OblivionTab::Stats);
    assert_eq!(tab_key_action(OblivionTab::Stats, KeyCode::ArrowLeft), Some(OblivionTab::JournalMap));
    assert_eq!(tab_key_action(OblivionTab::JournalMap, KeyCode::ArrowRight), Some(OblivionTab::Stats));

    assert_eq!(StatsSubTab::Character.step(-1), StatsSubTab::Misc);
    assert_eq!(StatsSubTab::Misc.step(1), StatsSubTab::Character);

    let mut st = OblivionMenuState::default();
    assert_eq!(st.tab, OblivionTab::Inventory);
    st.set_tab(OblivionTab::Magic);
    assert_eq!(st.tab, OblivionTab::Magic);
    assert_eq!(st.revision, 1);
}

#[test]
fn inventory_category_filters_and_empty_vs_populated_formatting() {
    let empty = InventorySnapshot::default();
    assert_eq!(empty.encumbrance_text(), "0/200");
    assert!(empty.filtered(InvCategory::All).is_empty());

    let pop = InventorySnapshot {
        rows: vec![
            InvItemRow {
                section: Default::default(),
                id: FormId(1),
                name: "Iron Longsword".into(),
                count: 1,
                kind: Some(ItemKind::Weapon),
                equipped: true,
                weight: 10.0,
                value: 20,
                damage: Some(7),
                armor_rating: None,
                condition: Some(0.95),
                charges: None,
                effects: None,
                icon_path: Some("weapons/longsword.dds".into()),
                icon_handle: None,
            },
            InvItemRow {
                section: Default::default(),
                id: FormId(2),
                name: "Leather Cuirass".into(),
                count: 1,
                kind: Some(ItemKind::Armor),
                equipped: true,
                weight: 8.0,
                value: 40,
                damage: None,
                armor_rating: Some(5.0),
                condition: Some(1.0),
                charges: None,
                effects: None,
                icon_path: None,
                icon_handle: None,
            },
            InvItemRow {
                section: Default::default(),
                id: FormId(3),
                name: "Restore Health".into(),
                count: 3,
                kind: Some(ItemKind::Aid),
                equipped: false,
                weight: 0.5,
                value: 30,
                damage: None,
                armor_rating: None,
                condition: None,
                charges: None,
                effects: Some("Restore Health 25 pt".into()),
                icon_path: None,
                icon_handle: None,
            },
            InvItemRow {
                section: Default::default(),
                id: FormId(4),
                name: "Prison Cell Key".into(),
                count: 1,
                kind: Some(ItemKind::Key),
                equipped: false,
                weight: 0.0,
                value: 0,
                damage: None,
                armor_rating: None,
                condition: None,
                charges: None,
                effects: None,
                icon_path: None,
                icon_handle: None,
            },
        ],
        total_weight: 19.5,
        max_weight: 200.0,
        gold: 125,
        armor_rating: 5.0,
        hp: 80.0,
        max_hp: 80.0,
        equipped_weapon_icon: None,
    };

    assert_eq!(pop.filtered(InvCategory::All).len(), 4);
    assert_eq!(pop.filtered(InvCategory::Weapons).len(), 1);
    assert_eq!(pop.filtered(InvCategory::ArmorClothing).len(), 1);
    assert_eq!(pop.filtered(InvCategory::AlchemyPotions).len(), 1);
    assert_eq!(pop.filtered(InvCategory::MiscKeys).len(), 1);
    assert_eq!(pop.rows[2].display_name(), "Restore Health (3)");
    assert_eq!(pop.encumbrance_text(), "20/200");
    assert_eq!(
        pop.rows[0].resolved_icon_path(),
        "textures\\menus\\icons\\weapons\\longsword.dds"
    );
    assert_eq!(
        pop.rows[1].resolved_icon_path(),
        "textures\\menus\\icons\\icon_inv_armor_1.dds"
    );
}

#[test]
fn m1_unified_hp_fallback_matches_stats_snapshot() {
    let inv = InventorySnapshot::default();
    let stats = StatsSnapshot::default();
    assert_eq!(inv.hp, stats.health);
    assert_eq!(inv.max_hp, stats.max_health);
    assert_eq!(inv.hp, 80.0);
    assert_eq!(inv.max_hp, 80.0);
}

#[test]
fn l1_septims_singular_and_plural_formatting() {
    assert_eq!(septims_label(0), "0 septims");
    assert_eq!(septims_label(1), "1 septim");
    assert_eq!(septims_label(2), "2 septims");
    assert_eq!(septims_label(250), "250 septims");
}

#[test]
fn assets_normalizer_calendar_skill_icons_and_layout_toggle() {
    assert_eq!(
        normalize_icon_path("Weapons/IronLongsword.DDS"),
        "textures\\menus\\icons\\weapons\\ironlongsword.dds"
    );
    assert_eq!(
        normalize_icon_path("icons/clutter/gem.dds"),
        "textures\\menus\\icons\\clutter\\gem.dds"
    );
    assert_eq!(
        normalize_icon_path("textures/menus/icons/armor/cuirass.dds"),
        "textures\\menus\\icons\\armor\\cuirass.dds"
    );

    assert_eq!(
        format_tamrielic_date(433, 8, 27, 12.0 + 4.0 / 60.0),
        "Last Seed 27, 3E433 12:04 pm"
    );
    assert_eq!(
        format_tamrielic_date(33, 1, 1, 0.5),
        "Morning Star 1, 3E433 12:30 am"
    );

    assert_eq!(
        skill_icon_path("Blade"),
        "textures\\menus\\class\\attributes\\load_image_blade_small.dds"
    );
    assert_eq!(
        skill_icon_path("Hand to Hand"),
        "textures\\menus\\class\\attributes\\load_image_hand to hand_small.dds"
    );
    assert_eq!(
        skill_icon_path("Heavy Armor"),
        "textures\\menus\\class\\attributes\\load_image_heavy_armor_small.dds"
    );

    assert_eq!(OblivionUiLayout::Classic.toggle(), OblivionUiLayout::Remastered);
    assert_eq!(OblivionUiLayout::Remastered.toggle(), OblivionUiLayout::Classic);
}

#[test]
fn hotkey_wheel_slot_angles_and_assignment() {
    // Slot 0 (key 1) sits at 12 o'clock (-PI/2 => 3*PI/2 in [0, 2*PI)).
    let (dx0, dy0) = slot_center_offset(0, 100.0);
    assert!(dx0.abs() < 0.01);
    assert!((dy0 + 100.0).abs() < 0.01);

    // Slot 2 (key 3) sits at 3 o'clock (0 rad).
    let (dx2, dy2) = slot_center_offset(2, 100.0);
    assert!((dx2 - 100.0).abs() < 0.01);
    assert!(dy2.abs() < 0.01);

    // Slot 4 (key 5) sits at 6 o'clock (+PI/2).
    assert!((slot_angle_rad(4) - FRAC_PI_2).abs() < 0.001);

    let mut wheel = HotkeyWheelState::default();
    assert!(!wheel.open);
    wheel.toggle();
    assert!(wheel.open);

    wheel.assign(
        1,
        HotkeyEntry::Item {
            id: FormId(0x22),
            name: "Steel Shortsword".into(),
            icon_path: Some("textures\\menus\\icons\\weapons\\longsword.dds".into()),
        },
    );
    assert_eq!(wheel.selected_slot, 1);
    assert_eq!(wheel.selected_entry().map(|e| e.name()), Some("Steel Shortsword"));
    wheel.clear(1);
    assert!(wheel.selected_entry().is_none());
}

#[test]
fn skills_group_into_exact_seven_per_specialization_and_mastery_tiers() {
    let groups = grouped_skills();
    assert_eq!(groups[0].0, OblivionSpecialization::Combat);
    assert_eq!(groups[0].1.len(), 7);
    assert_eq!(groups[1].0, OblivionSpecialization::Magic);
    assert_eq!(groups[1].1.len(), 7);
    assert_eq!(groups[2].0, OblivionSpecialization::Stealth);
    assert_eq!(groups[2].1.len(), 7);

    assert_eq!(mastery_badge(MasteryTier::from_skill_level(10)).0, "Novice");
    assert_eq!(mastery_badge(MasteryTier::from_skill_level(30)).0, "Apprentice");
    assert_eq!(mastery_badge(MasteryTier::from_skill_level(55)).0, "Journeyman");
    assert_eq!(mastery_badge(MasteryTier::from_skill_level(80)).0, "Expert");
    assert_eq!(mastery_badge(MasteryTier::from_skill_level(100)).0, "Master");
}

#[test]
fn magic_delivery_filters_and_affordability_work() {
    let snap = MagicSnapshot {
        spells: vec![
            SpellRow {
                id: FormId(0x10),
                name: "Flare".into(),
                school: MagicSchool::Destruction,
                delivery: CastDelivery::OnTarget,
                mastery: MasteryTier::Novice,
                cost: 12,
                summary: "Fire Damage 6 pt".into(),
                icon_path: "textures\\menus\\icons\\magic\\destruction_icons\\fire_damage.dds",
                icon_handle: None,
                effect_lines: Vec::new(),
            },
            SpellRow {
                id: FormId(0x11),
                name: "Heal Minor Wounds".into(),
                school: MagicSchool::Restoration,
                delivery: CastDelivery::OnSelf,
                mastery: MasteryTier::Novice,
                cost: 14,
                summary: "Restore Health 8 pt".into(),
                icon_path: "textures\\menus\\icons\\magic\\restoration_icons\\restore_restoration.dds",
                icon_handle: None,
                effect_lines: Vec::new(),
            },
        ],
        magicka: 13.0,
        ..Default::default()
    };

    assert_eq!(snap.filtered_spells(MagicFilter::All).len(), 2);
    assert_eq!(snap.filtered_spells(MagicFilter::Target).len(), 1);
    assert_eq!(snap.filtered_spells(MagicFilter::Touch).len(), 0);
    assert_eq!(snap.filtered_spells(MagicFilter::SelfOnly).len(), 1);
    assert_eq!(snap.filtered_spells(MagicFilter::ActiveEffects).len(), 0);
    assert!(snap.can_afford(12));
    assert!(!snap.can_afford(14));
}

#[test]
fn persuasion_wheel_and_tumbler_geometry_and_levelup_rules() {
    let personality = NpcPersonality::new(
        ReactionLevel::Love,
        ReactionLevel::Like,
        ReactionLevel::Dislike,
        ReactionLevel::Hate,
    );
    let wheel = PersuasionWheel::new(50, personality, 25, 40);
    let view = PersuasionWheelView::from_wheel("Baurus", &wheel, Some(PersuasionAction::Admire));
    assert_eq!(view.wedges.len(), 4);
    assert_eq!(view.disposition, 50);

    let pins = tumbler_pin_geometry(LockTier::Easy, &[true, false, false, false, false]);
    assert_eq!(pins.len(), 5);
    assert!(pins[0].is_set);
    assert!(!pins[1].is_set);
    assert!(pins[2].is_set && pins[3].is_set && pins[4].is_set);

    let mut lv = LevelUpView {
        next_level: 2,
        attr_skill_ups: [10, 5, 3, 1, 0, 8, 2, 10],
        chosen: Vec::new(),
        message: String::new(),
    };
    assert_eq!(lv.bonus_for(OblivionAttribute::Strength), 5);
    assert_eq!(lv.bonus_for(OblivionAttribute::Intelligence), 3);
    assert_eq!(lv.bonus_for(OblivionAttribute::Luck), 1);

    lv.toggle_attribute(OblivionAttribute::Strength);
    lv.toggle_attribute(OblivionAttribute::Intelligence);
    lv.toggle_attribute(OblivionAttribute::Endurance);
    lv.toggle_attribute(OblivionAttribute::Speed);
    assert_eq!(lv.chosen.len(), 3);
    assert!(!lv.chosen.contains(&OblivionAttribute::Speed));
}

#[test]
fn journal_quest_filters_and_map_mode_toggle() {
    let snap = JournalMapSnapshot {
        quests: vec![
            QuestRow {
                id: FormId(1),
                title: "Deliver the Amulet".into(),
                stage: 20,
                log_text: "Speak to Jauffre.".into(),
                history: vec![
                    (20, "Speak to Jauffre.".into()),
                    (10, "Escape the Imperial Prison.".into()),
                ],
                is_active: true,
                completed: false,
                failed: false,
            },
            QuestRow {
                id: FormId(2),
                title: "Tutorial".into(),
                stage: 100,
                log_text: "Escaped the sewers.".into(),
                history: vec![(100, "Escaped the sewers.".into())],
                is_active: false,
                completed: true,
                failed: false,
            },
        ],
        ..Default::default()
    };
    assert_eq!(snap.filtered_quests(QuestFilter::Active).len(), 1);
    assert_eq!(snap.filtered_quests(QuestFilter::Current).len(), 1);
    assert_eq!(snap.filtered_quests(QuestFilter::Completed).len(), 1);
    assert_eq!(MapMode::World.toggle(), MapMode::Local);
}

#[test]
fn w10_2_compass_arc_periodicity_and_bsa_uv_crop_bounds() {
    // 2048px compass face with 768px per 360 deg cycle => 90 deg (192px) visible => 1066.67%.
    let (left0, strip_pct) = compass_face_strip_left_pct(0.0);
    assert!((strip_pct - (2048.0 / 192.0 * 100.0)).abs() < 0.01);
    let (left_tau, _) = compass_face_strip_left_pct(std::f32::consts::TAU);
    assert!((left0 - left_tau).abs() < 0.01);
    let (left_pi, _) = compass_face_strip_left_pct(std::f32::consts::PI);
    // Half a turn shifts the strip by exactly half of one 768px cycle (384px = 200% of 192px bay).
    assert!(((left0 - left_pi) - 200.0).abs() < 0.05);
    let (left_nan, _) = compass_face_strip_left_pct(f32::NAN);
    assert_eq!(left_nan, left0);

    // Every verified BSA alpha-crop constant must stay strictly within (0, 1].
    for (u, v) in [MAIN_TOP_CLIP_UV, HUD_FRAME_UV, HUD_BACK_UV, DECOR_FLOURISH_UV] {
        assert!(u > 0.0 && u <= 1.0);
        assert!(v > 0.0 && v <= 1.0);
    }
    for f in [GEN_EDGE_TOP_V, GEN_EDGE_BOTTOM_V, GEN_EDGE_LEFT_U, GEN_EDGE_RIGHT_U] {
        assert!(f > 0.0 && f <= 1.0);
    }
}

#[test]
fn tnam_map_marker_icons_and_oblivion_gate_resolve_without_name_guessing() {
    use super::assets::{map_marker_icon_path_for_tnam, paths};
    // "Vilverin" has no English keyword, yet TNAM=4 (Elven Ruin) gives the exact Elven Ruin icon!
    assert_eq!(
        map_marker_icon_path_for_tnam(4, "Vilverin", true),
        "textures\\menus\\map\\world\\world_map_icon_elven_ruin.dds"
    );
    assert_eq!(
        map_marker_icon_path_for_tnam(4, "Vilverin", false),
        "textures\\menus\\map\\world\\world_map_icon_elven_ruin_inactive.dds"
    );
    // TNAM=11 (Oblivion Gate) resolves to verified Oblivion Gate icon.
    assert_eq!(
        map_marker_icon_path_for_tnam(11, "Oblivion Gate", true),
        paths::MAP_OBLIVION_GATE
    );
    // TNAM=7 (Landmark) resolves to mountain peak icon.
    assert_eq!(
        map_marker_icon_path_for_tnam(7, "Dive Rock", true),
        "textures\\menus\\map\\world\\world_map_icon_mountain_peak.dds"
    );
    // Verified world player arrow path lives directly under `textures\menus\map\`.
    assert_eq!(
        paths::MAP_PLAYER_ARROW,
        "textures\\menus\\map\\world_map_arrow_icon.dds"
    );
}

#[test]
fn tumbler_physics_pin_counts_and_uesp_speed_persistence() {
    use nvf_play::lockpick::{OblivionTumblerState, TumblerPhase};
    use fnv_game::lockpick::Level;
    // Pin counts match 1..=5 per lock tier.
    assert_eq!(OblivionTumblerState::new(Level::VeryEasy, 25, 50, 5, false, 1).active_count(), 1);
    assert_eq!(OblivionTumblerState::new(Level::Easy, 25, 50, 5, false, 1).active_count(), 2);
    assert_eq!(OblivionTumblerState::new(Level::Average, 25, 50, 5, false, 1).active_count(), 3);
    assert_eq!(OblivionTumblerState::new(Level::Hard, 25, 50, 5, false, 1).active_count(), 4);
    assert_eq!(OblivionTumblerState::new(Level::VeryHard, 25, 50, 5, false, 1).active_count(), 5);

    // UESP speed-persistence rule: re-pushing before touching bottom preserves exact speed.
    let mut st = OblivionTumblerState::new(Level::Hard, 40, 50, 10, false, 42);
    assert!(st.push_selected());
    let first_speed = st.pins[0].speed;
    assert!(!st.pins[0].touched_bottom);
    st.step_physics(0.1);
    assert!(st.pins[0].height > 0.0);
    // Re-push while still airborne -> speed MUST remain identical!
    assert!(st.push_selected());
    assert_eq!(st.pins[0].speed, first_speed);
    assert_eq!(st.pins[0].phase, TumblerPhase::Rising);
}

#[test]
fn oblivion_havok_stairs_do_not_map_to_fnv_clutter() {
    use nvf_play::world_sounds::{havok_name_for, phy_sound_for};
    // Code 15: Oblivion STONE_STAIRS vs FNV ELEVATOR.
    assert_eq!(havok_name_for(15, true), "STONE_STAIRS");
    assert_eq!(havok_name_for(15, false), "ELEVATOR");
    assert_eq!(phy_sound_for(15, true, true), Some("PHYGenericConcMediumH"));
    // Code 24: Oblivion WOOD_STAIRS vs FNV BOTTLE.
    assert_eq!(havok_name_for(24, true), "WOOD_STAIRS");
    assert_eq!(havok_name_for(24, false), "BOTTLE");
    assert_eq!(phy_sound_for(24, false, true), Some("CWoodSmall"));
    // Code 25: Oblivion HEAVY_STONE_STAIRS vs FNV SODA_CAN.
    assert_eq!(havok_name_for(25, true), "HEAVY_STONE_STAIRS");
    assert_eq!(havok_name_for(25, false), "SODA_CAN");
    // Code 28: Oblivion CHAIN_STAIRS vs FNV SHOPPING_CART.
    assert_eq!(havok_name_for(28, true), "CHAIN_STAIRS");
    assert_eq!(havok_name_for(28, false), "SHOPPING_CART");
}

#[test]
fn dialogue_service_flags_and_parchment_ui_sounds() {
    use super::submenus::{OblivionDialogServices, OblivionServiceKind};
    use nvf_play::ui_sounds::{oblivion_ui_sound_path, UiEvent, UiMenu};
    let mask = fnv_game::services::WEAPONS
        | fnv_game::services::REPAIR
        | fnv_game::services::TRAINING
        | OblivionDialogServices::TES4_SPELLS;
    let svc = OblivionDialogServices::from_mask(FormId(0x1234), mask, true);
    assert!(svc.offers(OblivionServiceKind::Persuade));
    assert!(svc.offers(OblivionServiceKind::Barter));
    assert!(svc.offers(OblivionServiceKind::SpellMerchant));
    assert!(svc.offers(OblivionServiceKind::Repair));
    assert!(svc.offers(OblivionServiceKind::Train));
    assert!(!svc.offers(OblivionServiceKind::Recharge));
    assert!(svc.offers(OblivionServiceKind::Goodbye));
    assert_eq!(
        oblivion_ui_sound_path(UiMenu::Inventory, UiEvent::Switch),
        Some("sound\\fx\\ui\\menu\\tabs\\ui_menu_tab_01.wav")
    );
    assert_eq!(
        oblivion_ui_sound_path(UiMenu::Lockpick, UiEvent::Unlocked),
        Some("sound\\fx\\ui\\lock\\ui_lock_success.wav")
    );
}

#[test]
fn ribbon_crop_uv_covers_classic_hud_and_remastered_shared_ribbons() {
    use super::assets::{hud_ribbon_crop_uv, paths};
    assert_eq!(hud_ribbon_crop_uv(paths::RIBBON_EMPTY_1), (180.0 / 256.0, 38.0 / 64.0));
    assert_eq!(hud_ribbon_crop_uv(paths::RIBBON_EMPTY_2), (180.0 / 256.0, 33.0 / 64.0));
    for p in [paths::RIBBON_FULL_RED, paths::RIBBON_FULL_BLUE, paths::RIBBON_FULL_GREEN] {
        assert_eq!(hud_ribbon_crop_uv(p), (156.0 / 256.0, 12.0 / 32.0));
    }
    assert_eq!(hud_ribbon_crop_uv(paths::RIBBON_SLIDER), (12.0 / 16.0, 14.0 / 16.0));
    assert_eq!(hud_ribbon_crop_uv(paths::HUD_RIBBON_HP_EMPTY), (189.0 / 256.0, 1.0));
    assert_eq!(hud_ribbon_crop_uv(paths::HUD_RIBBON_HP_FULL), (163.0 / 256.0, 11.0 / 16.0));
}

#[test]
fn hud_dock_spawns_all_four_clickable_tab_targets() {
    use super::assets::OblivionBsaAssets;
    use super::style::{spawn_bsa_hud_dock, HudDockTabButton};
    use bevy::prelude::*;

    let mut world = World::new();
    let bsa = OblivionBsaAssets::default();
    world.commands().spawn(Node::default()).with_children(|p| {
        spawn_bsa_hud_dock(p, &bsa, 0.8, 0.6, 0.9, None, None, 0.0);
    });
    world.flush();
    let tabs: Vec<OblivionTab> = world
        .query::<&HudDockTabButton>()
        .iter(&world)
        .map(|b| b.0)
        .collect();
    assert!(tabs.contains(&OblivionTab::Stats));
    assert!(tabs.contains(&OblivionTab::Inventory));
    assert!(tabs.contains(&OblivionTab::Magic));
    assert!(tabs.contains(&OblivionTab::JournalMap));
}

#[test]
fn chargen_race_menu_exposes_tabs_all_ten_races_and_appearance_controls() {
    use super::assets::OblivionBsaAssets;
    use super::style::OblivionUiKit;
    use super::submenus::{spawn_chargen_panel_for_kind_bsa, ChargenCardView};
    use bevy::prelude::*;
    use nvf_play::chargen::CardAction;

    let races: Vec<_> = (0..10).map(|i| format!("Prisme {i}")).collect();

    for tab in 0..=2u8 {
        let mut world = World::new();
        world.init_resource::<Assets<Image>>();
        let kit = OblivionUiKit::default();
        let bsa = OblivionBsaAssets::default();
        let view = ChargenCardView {
            player_name: "Prisoner".into(),
            races: races.clone(),
            race_tab: tab,
            hair_name: "Default".into(),
            eye_name: "Blue".into(),
            race_attributes: [40; 8],
            ..Default::default()
        };
        world.commands().spawn(Node::default()).with_children(|p| {
            spawn_chargen_panel_for_kind_bsa(p, &kit, &bsa, &view, Some("Race"));
        });
        world.flush();
        let actions: Vec<CardAction> = world.query::<&CardAction>().iter(&world).copied().collect();
        assert!(actions.iter().any(|a| matches!(a, CardAction::RaceTab(0))));
        assert!(actions.iter().any(|a| matches!(a, CardAction::RaceTab(1))));
        assert!(actions.iter().any(|a| matches!(a, CardAction::RaceTab(2))));
        assert!(actions.iter().any(|a| matches!(a, CardAction::Randomize)));
        assert!(actions.iter().any(|a| matches!(a, CardAction::Accept)));
        match tab {
            0 => {
                assert!(actions.iter().any(|a| matches!(a, CardAction::ToggleNameEdit)));
                assert!(actions.iter().any(|a| matches!(a, CardAction::Gender)));
                assert!(actions.iter().any(|a| matches!(a, CardAction::Choose(9))));
            }
            1 => {
                assert!(actions.iter().any(|a| matches!(a, CardAction::Hair(1))));
                assert!(actions.iter().any(|a| matches!(a, CardAction::HairColor(0))));
                assert!(actions.iter().any(|a| matches!(a, CardAction::Eyes(1))));
            }
            _ => {
                assert!(actions.iter().any(|a| matches!(a, CardAction::FaceSlider(0, 1))));
                assert!(actions.iter().any(|a| matches!(a, CardAction::FaceSlider(5, -1))));
            }
        }
    }
}

#[cfg(test)]
mod lane_b2_ui_menu_tests {
    use super::super::stats::StatsSubTab;
    use super::super::submenus::resolve_specialization_icons;
    use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionSkill, OblivionSpecialization};
    use fnv_sim::FormId;
    use nvf_play::chargen::OblivionClassEntry;

    fn class(
        id: Option<u32>,
        icon: Option<&str>,
        spec: OblivionSpecialization,
        skills: [OblivionSkill; 7],
    ) -> OblivionClassEntry {
        OblivionClassEntry {
            form_id: id.map(FormId),
            name: "synthetic".into(),
            icon: icon.map(str::to_string),
            specialization: spec,
            favored_attributes: [OblivionAttribute::Strength, OblivionAttribute::Speed],
            major_skills: skills,
        }
    }

    fn skills_of(spec: OblivionSpecialization, foreign: usize) -> [OblivionSkill; 7] {
        let own: Vec<OblivionSkill> =
            OblivionSkill::ALL.iter().copied().filter(|s| s.specialization() == spec).collect();
        let other: Vec<OblivionSkill> =
            OblivionSkill::ALL.iter().copied().filter(|s| s.specialization() != spec).collect();
        let mut out = [own[0]; 7];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = if i < foreign { other[i] } else { own[i % own.len()] };
        }
        out
    }

    #[test]
    fn specialization_icon_prefers_the_most_aligned_class_not_alphabetical_order() {
        let combat = OblivionSpecialization::Combat;
        let classes = vec![
            // Listed first (alphabetical luck) but a hybrid with foreign-school major skills.
            class(Some(0x10), Some("hybrid.dds"), combat, skills_of(combat, 2)),
            class(Some(0x30), Some("pure_late.dds"), combat, skills_of(combat, 0)),
            class(Some(0x20), Some("pure_early.dds"), combat, skills_of(combat, 0)),
            class(Some(0x05), None, combat, skills_of(combat, 0)),
        ];
        let icons = resolve_specialization_icons(&classes);
        let ci = OblivionSpecialization::ALL.iter().position(|s| *s == combat).unwrap();
        // Pure classes beat the hybrid; the lowest record id breaks the tie; icon-less skipped.
        assert_eq!(icons[ci].as_deref(), Some("pure_early.dds"));
        // Specializations without any loaded class stay empty (no invented art).
        let mi = OblivionSpecialization::ALL
            .iter()
            .position(|s| *s == OblivionSpecialization::Magic)
            .unwrap();
        assert_eq!(icons[mi], None);
    }

    #[test]
    fn specialization_icon_is_stable_for_records_without_form_ids() {
        let combat = OblivionSpecialization::Combat;
        let classes = vec![
            class(None, Some("first.dds"), combat, skills_of(combat, 0)),
            class(None, Some("second.dds"), combat, skills_of(combat, 0)),
        ];
        let ci = OblivionSpecialization::ALL.iter().position(|s| *s == combat).unwrap();
        assert_eq!(resolve_specialization_icons(&classes)[ci].as_deref(), Some("first.dds"));
    }

    #[test]
    fn stats_first_two_subtab_icons_are_unswapped() {
        use super::super::assets::paths;
        assert_eq!(StatsSubTab::Character.icon_path(), paths::STAT_TAB_ATTR);
        assert_eq!(StatsSubTab::Attributes.icon_path(), paths::STAT_TAB_CHAR);
        assert_ne!(StatsSubTab::Character.icon_path(), StatsSubTab::Attributes.icon_path());
    }

    #[test]
    fn spell_magicka_costs_follow_loaded_spel_records_and_skip_unknown_spells() {
        use super::super::live_submenus::spell_magicka_costs;
        use fnv_game::oblivion_magic::OblivionMagicData;
        let magic = OblivionMagicData::default();
        let rows = vec![(FormId(0x1234), "unloaded".to_string(), 30)];
        assert!(spell_magicka_costs(&rows, &magic).is_empty());
    }
}
