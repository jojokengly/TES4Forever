//! Unit tests verifying Wave 13.3 live engine wiring for `T79` & `T80`:
//! - `nvf_play::oblivion_gmsts::OblivionGmsts` + live consumers in combat/magic/submenus
//! - `nvf_play::ui_sounds::{oblivion_ui_sfx, oblivion_ui_sound_path, PlayOblivionUiSfx}`
//! - `nvf_play::oblivion_audio::{OblivionAudioCatalog, strip_music_root}` + `music.rs`
//! - `nvf_play::oblivion_lip_sync::OblivionLipSyncState`

use fnv_game::oblivion_gmst::{GmstValue, OblivionGmstTable};
use fnv_sim::FormId;
use nvf_play::music::oblivion_folder_for_place;
use nvf_play::oblivion_audio::{
    all_ui_sfx_bsa_paths, strip_music_root, CreatureSoundType, OblivionAudioCatalog,
    OblivionUiSfx,
};
use crate::oblivion_combat::OblivionCombatState;
use crate::oblivion_gmsts::OblivionGmsts;
use crate::oblivion_lip_sync::{Lip, OblivionLip, OblivionLipSyncState, OblivionViseme};
use crate::oblivion_menu::live_submenus::{
    uesp_bribe_cost_with_gmst, uesp_haggle_accepted_with_gmst, uesp_training_cost_with_gmst,
};
use nvf_play::ui_sounds::{oblivion_ui_sfx, oblivion_ui_sound_path, UiEvent, UiMenu};
use std::collections::HashSet;
use std::sync::Arc;

#[test]
fn oblivion_gmsts_resource_reads_overrides_and_drives_live_consumers() {
    let defaults = OblivionGmsts::default();
    assert!(!defaults.loaded);
    assert!((defaults.float_or("fMaxArmorRating", 0.0) - 85.0).abs() < 1e-4);
    assert_eq!(defaults.barter().extra_barter_gold_master, 500);
    assert_eq!(defaults.training_and_luck().trainings_per_level, 5);
    assert!((defaults.enchanting().recharge_gold_mult - 1.0).abs() < 1e-4);

    // Override key TES4 GMSTs and verify live consumer formulas respond directly.
    let custom_table = OblivionGmstTable::from_esm_overrides([
        ("fMaxArmorRating".to_string(), GmstValue::Float(90.0)),
        ("fBarterHaggleBase".to_string(), GmstValue::Float(0.25)),
        ("fBarterHaggleMax".to_string(), GmstValue::Float(50.0)),
        ("fTrainingCostMult".to_string(), GmstValue::Float(15.0)),
        ("iTrainingSkills".to_string(), GmstValue::Int(8)),
        ("fBribeScale".to_string(), GmstValue::Float(2.0)),
        ("fDifficultyDamageMultiplier".to_string(), GmstValue::Float(6.0)),
        ("fRechargeGoldMult".to_string(), GmstValue::Float(1.5)),
    ]);
    let gmsts = OblivionGmsts::from_table(custom_table);
    assert!(gmsts.loaded);
    assert_eq!(gmsts.esm_overrides, 8);
    assert!((gmsts.float_or("fMaxArmorRating", 0.0) - 90.0).abs() < 1e-4);
    assert!((gmsts.float_or("fDifficultyDamageMultiplier", 0.0) - 6.0).abs() < 1e-4);
    assert!((gmsts.enchanting().recharge_gold_mult - 1.5).abs() < 1e-4);
    assert_eq!(gmsts.training_and_luck().trainings_per_level, 8);

    // Training cost scales with overridden `fTrainingCostMult`.
    assert_eq!(uesp_training_cost_with_gmst(20, gmsts.training_and_luck()), 300);

    // Bribe cost scales with overridden `fBribeScale`.
    let default_bribe = uesp_bribe_cost_with_gmst(10, 20, defaults.persuasion_bribe());
    let doubled_bribe = uesp_bribe_cost_with_gmst(10, 20, gmsts.persuasion_bribe());
    assert!(doubled_bribe > default_bribe);

    // Lower `fBarterHaggleBase` accepts a much steeper slider position than default.
    assert!(!uesp_haggle_accepted_with_gmst(25, 50, 30, 50, 50, 30, defaults.barter()));
    assert!(uesp_haggle_accepted_with_gmst(25, 50, 30, 50, 50, 30, gmsts.barter()));

    // Combat state armor rating cap obeys `max_armor_rating`.
    let mut combat = OblivionCombatState::default();
    assert!((combat.max_armor_rating - 85.0).abs() < 1e-4);
    combat.max_armor_rating = gmsts.float_or("fMaxArmorRating", 85.0);
    combat.magic_armor_rating_bonus = 95.0;
    assert!((combat.current_armor_rating() - 90.0).abs() < 1e-4);
}

#[test]
fn oblivion_ui_sfx_and_music_helpers_reuse_verified_catalog_paths() {
    assert_eq!(OblivionUiSfx::ALL.len(), 40);
    assert_eq!(all_ui_sfx_bsa_paths().count(), 56);

    let tab_cue = oblivion_ui_sfx(UiMenu::Inventory, UiEvent::Switch).expect("tab cue");
    assert_eq!(
        oblivion_ui_sound_path(UiMenu::Inventory, UiEvent::Switch),
        Some(tab_cue.pick_path(0))
    );
    assert_eq!(
        oblivion_ui_sound_path(UiMenu::Inventory, UiEvent::Switch),
        Some("sound\\fx\\ui\\menu\\tabs\\ui_menu_tab_01.wav")
    );
    assert_eq!(
        oblivion_ui_sound_path(UiMenu::Lockpick, UiEvent::Unlocked),
        Some("sound\\fx\\ui\\lock\\ui_lock_success.wav")
    );
    assert_eq!(
        oblivion_ui_sound_path(UiMenu::Barter, UiEvent::Traded { caps: 10 }),
        Some("sound\\fx\\itm\\itm_gold_up.wav")
    );
    assert_eq!(
        oblivion_ui_sound_path(UiMenu::Barter, UiEvent::Traded { caps: -10 }),
        Some("sound\\fx\\itm\\itm_gold_down.wav")
    );
    assert_eq!(
        oblivion_ui_sound_path(UiMenu::Repair, UiEvent::Accepted),
        Some("sound\\fx\\ui\\ui_armorweapon_repair.wav")
    );
    assert_eq!(
        oblivion_ui_sound_path(UiMenu::LevelUp, UiEvent::Accepted),
        Some("sound\\fx\\ui\\ui_stats_skillup.wav")
    );

    // Every emitted UI sound path belongs to the verified 56-WAV BSA catalog.
    let catalog_set: HashSet<&'static str> = all_ui_sfx_bsa_paths().collect();
    for menu in [
        UiMenu::Inventory,
        UiMenu::Container,
        UiMenu::Barter,
        UiMenu::Lockpick,
        UiMenu::Repair,
        UiMenu::LevelUp,
        UiMenu::Dialogue,
        UiMenu::Pause,
    ] {
        for ev in [
            UiEvent::Opened,
            UiEvent::Closed,
            UiEvent::Switch,
            UiEvent::Focus,
            UiEvent::Slider,
            UiEvent::Back,
            UiEvent::Picked,
            UiEvent::Accepted,
            UiEvent::PinMoved,
            UiEvent::Turning,
            UiEvent::Stopped,
            UiEvent::PinBroke,
            UiEvent::Unlocked,
        ] {
            if let Some(path) = oblivion_ui_sound_path(menu, ev) {
                assert!(
                    catalog_set.contains(path),
                    "UI SFX path {path} missing from verified OblivionUiSfx catalog"
                );
            }
        }
    }

    // Music subfolder routing delegates cleanly to `resolve_cell_music_folder`.
    assert_eq!(oblivion_folder_for_place(true, false, false), "battle\\");
    assert_eq!(oblivion_folder_for_place(false, true, false), "dungeon\\");
    assert_eq!(oblivion_folder_for_place(false, true, true), "public\\");
    assert_eq!(oblivion_folder_for_place(false, false, false), "explore\\");
    assert_eq!(strip_music_root("music\\special\\death.mp3"), "special\\death.mp3");
    assert_eq!(strip_music_root("music\\special\\success.mp3"), "special\\success.mp3");
    assert_eq!(strip_music_root("special\\tes4title.mp3"), "special\\tes4title.mp3");

    let catalog = OblivionAudioCatalog::default();
    assert!(!catalog.loaded);
    assert!(catalog.resolve_creature_sounds(0x0001_0001, CreatureSoundType::Attack).is_empty());
}

#[test]
fn oblivion_lip_sync_state_samples_16_visemes_and_prunes_finished_speakers() {
    let mut f0 = [0.0f32; 33];
    let mut f1 = [0.0f32; 33];
    f1[OblivionViseme::BigAah.channel()] = 0.85;
    let raw = Lip {
        version: 1,
        flag: 1,
        start_frame: 0,
        frames: vec![f0, f1, {
            f0[OblivionViseme::Oh.channel()] = 0.6;
            f0
        }],
    };
    let clip = Arc::new(OblivionLip::parse(&raw.to_bytes()).expect("parse synthetic lip"));
    let speaker = FormId(0x0002_3456);
    let mut state = OblivionLipSyncState::default();

    let pose = state
        .update_active_pose(
            speaker,
            "sound\\voice\\oblivion.esm\\high elf\\m\\q_t_00023456_1.mp3".to_string(),
            "sound\\voice\\oblivion.esm\\high elf\\m\\q_t_00023456_1.lip".to_string(),
            false,
            Arc::clone(&clip),
            1.0 / 30.0,
        )
        .expect("sample pose at frame 1");
    assert_eq!(pose.dominant_viseme, Some(OblivionViseme::BigAah));
    assert!(pose.mouth_openness > 0.7);
    assert_eq!(state.active_count(), 1);
    assert!(state.active_pose(speaker).is_some());

    // Empty speaking set prunes completed speakers cleanly.
    state.prune_inactive(&HashSet::new());
    assert_eq!(state.active_count(), 0);
    assert!(state.active_pose(speaker).is_none());
}
