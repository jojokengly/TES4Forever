//! Shared Gate-2 verified Oblivion BSA UI asset paths, dynamic runtime DDS cache,
//! layout toggle (`Classic` vs `Remastered`), Tamrielic calendar formatter, live 3D
//! character portrait camera helper, and real-BSA Bevy UI builders.
//!
//! Every DDS path constant in this file was empirically verified present in the official
//! vanilla Oblivion BSAs (`Oblivion - Textures - Compressed.bsa`,
//! `DLCShiveringIsles - Textures.bsa`) — zero guessed paths and zero binary assets
//! copied or embedded in git (100% runtime VFS loading via `interface::texture`).

use nvf_play::control::{PlayerControl, Portrait};
use nvf_play::interface::{bc_supported, texture};
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_game::oblivion_magic::MagicSchool;
use nvf_assets::GameData;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};

// =============================================================================
// Verified Gate-2 BSA DDS Constants (obl-w6-asset-manifest.md)
// =============================================================================

pub mod paths {
    // ---- Shared parchment / book / borders / scrollbars / buttons -----------
    pub const MAIN_BACKGROUND: &str = "textures\\menus\\shared\\main_background.dds";
    pub const SHARED_MAIN_BG_1: &str = "textures\\menus\\shared\\shared_main_background_1.dds";
    pub const SHARED_MAIN_BG_2: &str = "textures\\menus\\shared\\shared_main_background_2.dds";
    pub const MAIN_PAGE_1: &str = "textures\\menus\\shared\\main_page_1.dds";
    pub const MAIN_PAGE_2: &str = "textures\\menus\\shared\\main_page_2.dds";
    pub const MAIN_PAGE_3: &str = "textures\\menus\\shared\\main_page_3.dds";
    pub const MAIN_PAGE_4: &str = "textures\\menus\\shared\\main_page_4.dds";
    pub const MAIN_PAGE_5: &str = "textures\\menus\\shared\\main_page_5.dds";
    pub const SHARED_PAGE_1: &str = "textures\\menus\\shared\\shared_page_1.dds";
    pub const SHARED_PAGE_2: &str = "textures\\menus\\shared\\shared_page_2.dds";
    pub const SHARED_PAGE_3: &str = "textures\\menus\\shared\\shared_page_3.dds";
    pub const SHARED_PAGE_4: &str = "textures\\menus\\shared\\shared_page_4.dds";
    pub const SHARED_PAGE_5: &str = "textures\\menus\\shared\\shared_page_5.dds";
    pub const SHARED_PAPER_NO_TABS: &str = "textures\\menus\\shared\\shared_paper_no_tabs.dds";
    pub const SHARED_PAPER_SELECTOR: &str = "textures\\menus\\shared\\shared_paper_selector.dds";
    pub const MAIN_TOP_CLIP: &str = "textures\\menus\\shared\\main_top_clip.dds";
    pub const PAGE_EXTENSION: &str = "textures\\menus\\shared\\page_extention.dds";
    pub const SHARED_PAGE_TABS: &str = "textures\\menus\\shared\\shared_page_tabs.dds";
    pub const SHARED_TAB_01: &str = "textures\\menus\\shared\\shared_01_tab.dds";
    pub const SHARED_TAB_02: &str = "textures\\menus\\shared\\shared_02_tab.dds";
    pub const SHARED_TAB_03: &str = "textures\\menus\\shared\\shared_03_tab.dds";
    pub const SHARED_TAB_04: &str = "textures\\menus\\shared\\shared_04_tab.dds";
    pub const SHARED_TAB_05: &str = "textures\\menus\\shared\\shared_05_tab.dds";
    pub const TAB_SEL_ON: &str = "textures\\menus\\shared\\general_tab_selection_on.dds";
    pub const TAB_SEL_OFF: &str = "textures\\menus\\shared\\general_tab_selection_off.dds";

    pub const BORDER_H_1: &str = "textures\\menus\\shared\\shared_border_horizontal_1.dds";
    pub const BORDER_H_2: &str = "textures\\menus\\shared\\shared_border_horizontal_2.dds";
    pub const BORDER_H_3: &str = "textures\\menus\\shared\\shared_border_horizontal_3.dds";
    pub const BORDER_V_1: &str = "textures\\menus\\shared\\shared_border_vertical_1.dds";
    pub const BORDER_V_2: &str = "textures\\menus\\shared\\shared_border_vertical_2.dds";

    pub const BUTTON_SHORT_OFF: &str = "textures\\menus\\shared\\shared_button_short_off.dds";
    pub const BUTTON_SHORT_ON: &str = "textures\\menus\\shared\\shared_button_short_on.dds";
    pub const BUTTON_LONG_OFF: &str = "textures\\menus\\shared\\shared_button_long_off.dds";
    pub const BUTTON_LONG_ON: &str = "textures\\menus\\shared\\shared_button_long_on.dds";
    pub const BUTTON_XTRALONG_OFF: &str = "textures\\menus\\shared\\shared_button_xtralong_off.dds";
    pub const BUTTON_XTRALONG_ON: &str = "textures\\menus\\shared\\shared_button_xtralong_on.dds";

    pub const SCROLL_UP: &str = "textures\\menus\\shared\\general_scrollbar_up.dds";
    pub const SCROLL_DOWN: &str = "textures\\menus\\shared\\general_scrollbar_down.dds";
    pub const SCROLL_MARKER: &str = "textures\\menus\\shared\\general_scrollbar_marker.dds";
    pub const SCROLL_VERT: &str = "textures\\menus\\shared\\general_scrollbar_vert.dds";
    pub const HSCROLL_LEFT: &str = "textures\\menus\\shared\\horizontal_scrollbar_left.dds";
    pub const HSCROLL_RIGHT: &str = "textures\\menus\\shared\\horizontal_scrollbar_right.dds";
    pub const HSCROLL_LINE: &str = "textures\\menus\\shared\\horizontal_scrollbar_line.dds";
    pub const HSCROLL_MARKER: &str = "textures\\menus\\shared\\horizontal_scrollbar_marker.dds";

    pub const ARROW_LEFT: &str = "textures\\menus\\shared\\shared_arrow_left.dds";
    pub const ARROW_RIGHT: &str = "textures\\menus\\shared\\shared_arrow_right.dds";
    pub const DECOR_BLUE_LEFT: &str = "textures\\menus\\shared\\shared_decor_blue_left.dds";
    pub const DECOR_BLUE_RIGHT: &str = "textures\\menus\\shared\\shared_decor_blue_right.dds";

    pub const RIBBON_EMPTY_1: &str = "textures\\menus\\shared\\ribbon_empty_1.dds";
    pub const RIBBON_EMPTY_2: &str = "textures\\menus\\shared\\ribbon_empty_2.dds";
    pub const RIBBON_FULL_RED: &str = "textures\\menus\\shared\\ribbon_full_red.dds";
    pub const RIBBON_FULL_BLUE: &str = "textures\\menus\\shared\\ribbon_full_blue.dds";
    pub const RIBBON_FULL_GREEN: &str = "textures\\menus\\shared\\ribbon_full_green.dds";
    pub const RIBBON_SLIDER: &str = "textures\\menus\\shared\\ribbon_slider.dds";

    // ---- Generic nine-slice ornate frame (Remastered panel, Pause, etc.) ----
    pub const GEN_CENTER: &str = "textures\\menus\\genericbackground\\center_background.dds";
    pub const GEN_TL: &str = "textures\\menus\\genericbackground\\top_left_corner.dds";
    pub const GEN_TR: &str = "textures\\menus\\genericbackground\\top_right_corner.dds";
    pub const GEN_BL: &str = "textures\\menus\\genericbackground\\bottom_left_corner.dds";
    pub const GEN_BR: &str = "textures\\menus\\genericbackground\\bottom_right_corner.dds";
    pub const GEN_EDGE_TOP: &str = "textures\\menus\\genericbackground\\edge_top.dds";
    pub const GEN_EDGE_BOTTOM: &str = "textures\\menus\\genericbackground\\edge_bottom.dds";
    pub const GEN_EDGE_LEFT: &str = "textures\\menus\\genericbackground\\edge_left.dds";
    pub const GEN_EDGE_RIGHT: &str = "textures\\menus\\genericbackground\\edge_right.dds";

    // ---- HUD ----------------------------------------------------------------
    pub const HUD_FRAME: &str = "textures\\menus\\hud\\hud_frame.dds";
    pub const HUD_BACK: &str = "textures\\menus\\hud\\hud_back.dds";
    pub const HUD_BRACKET_1: &str = "textures\\menus\\hud\\hud_bracket_1.dds";
    pub const HUD_BRACKET_2: &str = "textures\\menus\\hud\\hud_bracket_2.dds";
    pub const HUD_COMPASS_FRAME: &str = "textures\\menus\\hud\\hud_compass_frame.dds";
    pub const HUD_COMPASS_FACE: &str = "textures\\menus\\hud\\hud_compass_face.dds";
    pub const HUD_COMPASS_GOAL: &str = "textures\\menus\\hud\\hud_compass_goal.dds";
    pub const HUD_RIBBON_HP_EMPTY: &str = "textures\\menus\\hud\\hud_ribbon_health_empty.dds";
    pub const HUD_RIBBON_HP_FULL: &str = "textures\\menus\\hud\\hud_ribbon_health_full.dds";
    pub const HUD_RIBBON_MP_EMPTY: &str = "textures\\menus\\hud\\hud_ribbon_magic_empty.dds";
    pub const HUD_RIBBON_MP_FULL: &str = "textures\\menus\\hud\\hud_ribbon_magic_full.dds";
    pub const HUD_RIBBON_FP_EMPTY: &str = "textures\\menus\\hud\\hud_ribbon_fatigue_empty.dds";
    pub const HUD_RIBBON_FP_FULL: &str = "textures\\menus\\hud\\hud_ribbon_fatigue_full.dds";
    pub const HUD_DEFAULT_WEAPON: &str = "textures\\menus\\icons\\icon_hud_default_weapon.dds";
    pub const HUD_DEFAULT_MAGIC: &str = "textures\\menus\\icons\\icon_hud_default_magic.dds";
    pub const HUD_RETICLE: &str = "textures\\menus\\misc\\hud_reticle.dds";
    pub const HUD_ENEMY_HEALTH: &str = "textures\\menus\\misc\\healthbar3dbw.dds";
    pub const STEALTH_EYE: &str = "textures\\menus\\icons\\icon_small_eye.dds";
    pub const BREATH_EMPTY: &str = "textures\\menus\\breathmeter\\breath_meter_empty.dds";
    pub const BREATH_FILL: &str = "textures\\menus\\breathmeter\\breath_meter_fill.dds";
    pub const LEVEL_UP_ICON: &str = "textures\\menus\\icons\\icon_level_up.dds";

    // ---- Stats --------------------------------------------------------------
    pub const STAT_TAB_CHAR: &str = "textures\\menus\\stats\\stat_icon_tab_char.dds";
    pub const STAT_TAB_ATTR: &str = "textures\\menus\\stats\\stat_icon_tab_attr.dds";
    pub const STAT_TAB_SKILL: &str = "textures\\menus\\stats\\stat_icon_tab_skill.dds";
    pub const STAT_TAB_FACT: &str = "textures\\menus\\stats\\stat_icon_tab_fact.dds";
    pub const STAT_TAB_MISC: &str = "textures\\menus\\stats\\stat_icon_tab_misc.dds";
    pub const STAT_SKILL_BOX: &str = "textures\\menus\\stats\\stat_skill_box.dds";
    pub const STAT_SKILL_RIBBON_EMPTY: &str = "textures\\menus\\stats\\stat_skill_level_ribbon_empty.dds";
    pub const STAT_SKILL_RIBBON_FULL: &str = "textures\\menus\\stats\\stat_skill_level_ribbon_full.dds";
    pub const STAT_SKILL_RIBBON_SLIDER: &str = "textures\\menus\\stats\\stat_skill_level_ribbon_slider.dds";
    pub const STAT_TITLE_LEFT: &str = "textures\\menus\\stats\\stat_title_left.dds";
    pub const STAT_TITLE_RIGHT: &str = "textures\\menus\\stats\\stat_title_right.dds";
    pub const STAT_ATTR_BORDER_LEFT: &str = "textures\\menus\\stats\\stat_attr_border_left.dds";
    pub const STAT_ATTR_BORDER_RIGHT: &str = "textures\\menus\\stats\\stat_attr_border_right.dds";

    // ---- Inventory ----------------------------------------------------------
    pub const INV_TAB_ALL: &str = "textures\\menus\\inventory\\inv_icon_tab_all.dds";
    pub const INV_TAB_WEAPONS: &str = "textures\\menus\\inventory\\inv_icon_tab_weapons.dds";
    pub const INV_TAB_APPAREL: &str = "textures\\menus\\inventory\\inv_icon_tab_apparel.dds";
    pub const INV_TAB_ALCHEMY: &str = "textures\\menus\\inventory\\inv_icon_tab_alchemy.dds";
    pub const INV_TAB_MISC: &str = "textures\\menus\\inventory\\inv_icon_tab_misc.dds";
    pub const INV_HEADER_WEAPON: &str = "textures\\menus\\inventory\\inv_weapon_header.dds";
    pub const INV_HEADER_ARMOR: &str = "textures\\menus\\inventory\\inv_armor_header.dds";
    pub const INV_HEADER_ALCHEMY: &str = "textures\\menus\\inventory\\inv_alchemy_header.dds";
    pub const INV_HEADER_MISC: &str = "textures\\menus\\inventory\\inv_misc_header.dds";
    pub const INV_HILITE_EQUIPPED: &str = "textures\\menus\\inventory\\inv_hilite_equipped.dds";
    pub const INV_SMALL_ARMOR: &str = "textures\\menus\\inventory\\inv_icon_small_armor.dds";
    pub const INV_SMALL_DAMAGE: &str = "textures\\menus\\inventory\\inv_icon_small_damage.dds";
    pub const INV_SMALL_HEALTH: &str = "textures\\menus\\inventory\\inv_icon_small_health.dds";
    pub const INV_SMALL_QUALITY: &str = "textures\\menus\\inventory\\inv_icon_small_quality.dds";
    pub const INV_SMALL_USES: &str = "textures\\menus\\inventory\\inv_icon_small_uses.dds";
    pub const INV_SMALL_VALUE: &str = "textures\\menus\\inventory\\inv_icon_small_value.dds";
    pub const INV_SMALL_WEIGHT: &str = "textures\\menus\\inventory\\inv_icon_small_weight.dds";
    pub const SMALL_CHARGE: &str = "textures\\menus\\icons\\icon_small_charge.dds";
    pub const SMALL_SPELL_COST: &str = "textures\\menus\\icons\\icon_small_spell_cost.dds";
    pub const SMALL_MAGNITUDE: &str = "textures\\menus\\icons\\icon_small_magnitude.dds";
    pub const ENCHANTED_BADGE: &str = "textures\\menus\\icons\\icon_enchanted_item.dds";
    pub const BROKEN_BADGE: &str = "textures\\menus\\icons\\icon_broken_item.dds";
    pub const POISONED_BADGE: &str = "textures\\menus\\icons\\icon_poisoned_weapon.dds";
    pub const DEFAULT_WEAPON_ICON: &str = "textures\\menus\\icons\\weapons\\longsword.dds";
    pub const DEFAULT_ARMOR_ICON: &str = "textures\\menus\\icons\\icon_inv_armor_1.dds";
    pub const DEFAULT_HAND_TO_HAND_ICON: &str = "textures\\menus\\icons\\weapons\\handtohand.dds";
    pub const DEFAULT_POTION_ICON: &str = "textures\\menus\\icons\\icon_magic_red.dds";
    pub const DEFAULT_CLUTTER_ICON: &str = "textures\\menus\\icons\\icon_small_item_pickup.dds";
    pub const DEFAULT_TORCH_ICON: &str = "textures\\menus\\icons\\lights\\icontorch02.dds";

    // ---- Magic --------------------------------------------------------------
    pub const MAGIC_TAB_ALL: &str = "textures\\menus\\magic\\magic_icon_tab_all.dds";
    pub const MAGIC_TAB_TARGET: &str = "textures\\menus\\magic\\magic_icon_tab_target.dds";
    pub const MAGIC_TAB_TOUCH: &str = "textures\\menus\\magic\\magic_icon_tab_touch.dds";
    pub const MAGIC_TAB_SELF: &str = "textures\\menus\\magic\\magic_icon_tab_self.dds";
    pub const MAGIC_TAB_AFFECT: &str = "textures\\menus\\magic\\magic_icon_tab_affect.dds";
    pub const MAGIC_POPUP_BG: &str = "textures\\menus\\magic\\magic_popup_background.dds";
    pub const MAGIC_POPUP_CORNER: &str = "textures\\menus\\magic\\magic_popup_border_corner.dds";
    pub const MAGIC_POPUP_EDGE_H: &str = "textures\\menus\\magic\\magic_popup_border_edge_horizontal.dds";
    pub const MAGIC_POPUP_EDGE_V: &str = "textures\\menus\\magic\\magic_popup_border_edge_vertical.dds";
    pub const MAGIC_POPUP_DIVIDER: &str = "textures\\menus\\magic\\magic_popup_divider.dds";

    // ---- Map & Quests -------------------------------------------------------
    pub const MAP_CYRODIIL: &str = "textures\\menus\\map\\world\\cyrodiil_resized.dds";
    pub const MAP_SHIVERING_ISLES: &str = "textures\\menus\\map\\world\\tes4semap.dds";
    pub const MAP_MAIN_PAGE: &str = "textures\\menus\\map\\main_page.dds";
    pub const MAP_LOCAL_PAGE: &str = "textures\\menus\\map\\local_page.dds";
    pub const MAP_LOCAL_PAPER: &str = "textures\\menus\\map\\local\\mappaper01.dds";
    pub const MAP_LOCAL_DOOR: &str = "textures\\menus\\map\\local\\local_map_icon_door_inactive.dds";
    pub const MAP_WORLD_DOOR: &str = "textures\\menus\\map\\world\\world_map_icon_door.dds";
    pub const MAP_OBLIVION_GATE: &str = "textures\\menus\\icons\\quest\\icon_oblivion_gate.dds";
    pub const MAP_BORDER_TOP: &str = "textures\\menus\\map\\map_border_top.dds";
    pub const MAP_BORDER_BOTTOM: &str = "textures\\menus\\map\\map_border_bottom.dds";
    pub const MAP_BORDER_LEFT: &str = "textures\\menus\\map\\map_border_left.dds";
    pub const MAP_BORDER_RIGHT: &str = "textures\\menus\\map\\map_border_right.dds";
    pub const MAP_TAB_LOCAL: &str = "textures\\menus\\map\\map_icon_tab_local_map.dds";
    pub const MAP_TAB_WORLD: &str = "textures\\menus\\map\\map_icon_tab_world_map.dds";
    pub const MAP_TAB_ACTIVE_Q: &str = "textures\\menus\\map\\map_icon_tab_active_quests.dds";
    pub const MAP_TAB_CURRENT_Q: &str = "textures\\menus\\map\\map_icon_tab_current_quest.dds";
    pub const MAP_TAB_ALL_Q: &str = "textures\\menus\\map\\map_icon_tab_all_quests.dds";
    pub const MAP_PLAYER_ARROW: &str = "textures\\menus\\map\\world_map_arrow_icon.dds";
    pub const MAP_FLAG_GREEN: &str = "textures\\menus\\map\\world\\world_map_marker_green_flag.dds";
    pub const MAP_FLAG_RED: &str = "textures\\menus\\map\\world\\world_map_marker_red_flag.dds";
    pub const MAP_YOU_ARE_HERE: &str = "textures\\menus\\map\\world\\world_map_marker_you_are_here.dds";

    // ---- Quick-Keys Hotkey Wheel --------------------------------------------
    pub const WHEEL_PAPER: &str = "textures\\menus\\quick-keys\\background_paper.dds";
    pub const WHEEL_METAL: &str = "textures\\menus\\quick-keys\\metal_wheel.dds";
    pub const WHEEL_NUMBERS: &str = "textures\\menus\\quick-keys\\pc_background_paper_numbers.dds";
    pub const WHEEL_SELECTOR: &str = "textures\\menus\\quick-keys\\selector.dds";

    // ---- Container / Loot ---------------------------------------------------
    pub const CONT_BG: &str = "textures\\menus\\container\\cont_background.dds";
    pub const CONT_BOX_BG_1: &str = "textures\\menus\\container\\cont_box_background_1.dds";
    pub const CONT_BOX_BG_2: &str = "textures\\menus\\container\\cont_box_background_2.dds";
    pub const CONT_BTN_SHORT_OFF: &str = "textures\\menus\\container\\cont_button_short_off.dds";
    pub const CONT_BTN_SHORT_ON: &str = "textures\\menus\\container\\cont_button_short_on.dds";
    pub const CONT_BTN_LONG_OFF: &str = "textures\\menus\\container\\cont_button_long_off.dds";
    pub const CONT_BTN_LONG_ON: &str = "textures\\menus\\container\\cont_button_long_on.dds";
    pub const CONT_ICON_CONT_OFF: &str = "textures\\menus\\container\\cont_icon_cont_off.dds";
    pub const CONT_ICON_CONT_ON: &str = "textures\\menus\\container\\cont_icon_cont_on.dds";
    pub const CONT_ICON_INV_OFF: &str = "textures\\menus\\container\\cont_icon_inv_off.dds";
    pub const CONT_ICON_INV_ON: &str = "textures\\menus\\container\\cont_icon_inv_on.dds";
    pub const CONT_SELECT_FRAME: &str = "textures\\menus\\container\\cont_select_frame.dds";

    // ---- Dialog & Services --------------------------------------------------
    pub const DLG_BARTER: &str = "textures\\menus\\dialog\\dialog_button_barter.dds";
    pub const DLG_BARTER_HIT: &str = "textures\\menus\\dialog\\dialog_button_barter_hit.dds";
    pub const DLG_GOODBYE: &str = "textures\\menus\\dialog\\dialog_button_goodbye.dds";
    pub const DLG_GOODBYE_HIT: &str = "textures\\menus\\dialog\\dialog_button_goodbye_hit.dds";
    pub const DLG_PERSUASION: &str = "textures\\menus\\dialog\\dialog_button_persuasion.dds";
    pub const DLG_PERSUASION_HIT: &str = "textures\\menus\\dialog\\dialog_button_persuasion_hit.dds";
    pub const DLG_RECHARGING: &str = "textures\\menus\\dialog\\dialog_button_recharging.dds";
    pub const DLG_RECHARGING_HIT: &str = "textures\\menus\\dialog\\dialog_button_recharging_hit.dds";
    pub const DLG_REPAIRING: &str = "textures\\menus\\dialog\\dialog_button_repairing.dds";
    pub const DLG_REPAIRING_HIT: &str = "textures\\menus\\dialog\\dialog_button_repairing_hit.dds";
    pub const DLG_SPELL_BARTER: &str = "textures\\menus\\dialog\\dialog_button_spell_bartering.dds";
    pub const DLG_SPELL_BARTER_HIT: &str = "textures\\menus\\dialog\\dialog_button_spell_bartering_hit.dds";
    pub const DLG_TRAINING: &str = "textures\\menus\\dialog\\dialog_button_training.dds";
    pub const DLG_TRAINING_HIT: &str = "textures\\menus\\dialog\\dialog_button_training_hit.dds";
    pub const DLG_SEL_FULL: &str = "textures\\menus\\dialog\\dialog_selection_full.dds";
    pub const DLG_SCROLL_UP: &str = "textures\\menus\\dialog\\dialog_scrollbar_up.dds";
    pub const DLG_SCROLL_DOWN: &str = "textures\\menus\\dialog\\dialog_scrollbar_down.dds";
    pub const DLG_SCROLL_LINE: &str = "textures\\menus\\dialog\\dialog_scrollbar_line.dds";
    pub const DLG_SCROLL_MARKER: &str = "textures\\menus\\dialog\\dialog_scrollbar_marker.dds";

    // ---- Persuasion Wheel ---------------------------------------------------
    pub const PERS_FRAME: &str = "textures\\menus\\persuasion\\frame.dds";
    pub const PERS_GLASS: &str = "textures\\menus\\persuasion\\glass.dds";
    pub const PERS_SELECTOR: &str = "textures\\menus\\persuasion\\selector.dds";
    pub const PERS_BALL: &str = "textures\\menus\\persuasion\\ball_cursor.dds";
    pub const PERS_ADMIRE_25: &str = "textures\\menus\\persuasion\\new\\admire\\admire_25.dds";
    pub const PERS_ADMIRE_50: &str = "textures\\menus\\persuasion\\new\\admire\\admire_50.dds";
    pub const PERS_ADMIRE_75: &str = "textures\\menus\\persuasion\\new\\admire\\admire_75.dds";
    pub const PERS_ADMIRE_100: &str = "textures\\menus\\persuasion\\new\\admire\\admire_100.dds";

    // ---- Lockpicking --------------------------------------------------------
    pub const LOCK_BASE: &str = "textures\\menus\\lockpicking\\base.dds";
    pub const LOCK_BOLT: &str = "textures\\menus\\lockpicking\\bolt.dds";
    pub const LOCK_MECH: &str = "textures\\menus\\lockpicking\\mech.dds";
    pub const LOCK_GEAR_L: &str = "textures\\menus\\lockpicking\\gearleft.dds";
    pub const LOCK_GEAR_R: &str = "textures\\menus\\lockpicking\\gearriht.dds";
    pub const LOCK_TUMBLER: &str = "textures\\menus\\lockpicking\\tumbler.dds";
    pub const LOCK_SPRING: &str = "textures\\menus\\lockpicking\\spring.dds";
    pub const LOCK_PICK: &str = "textures\\menus\\lockpicking\\pick.dds";
    pub const LOCK_LOOP: &str = "textures\\menus\\lockpicking\\loop.dds";
    pub const LOCK_SKELETON_KEY: &str = "textures\\menus\\lockpicking\\skeletonkeypickb.dds";
    pub const LOCK_WINDOW: &str = "textures\\menus\\lockpicking\\window.dds";

    // ---- Altars, Crafting, Books, Level-Up, Messages ------------------------
    pub const ALCHEMY_BG: &str = "textures\\menus\\alchemy\\alchemy.dds";
    pub const REPAIR_BG: &str = "textures\\menus\\armorrepair\\armor_repair.dds";
    pub const RECHARGE_BG: &str = "textures\\menus\\recharge\\recharge_background.dds";
    pub const SPELLMAKING_BG: &str = "textures\\menus\\spellmaking\\spellmaking.dds";
    pub const ENCHANTING_BG: &str = "textures\\menus\\enchanting\\enchanting.dds";
    pub const BOOK_BG: &str = "textures\\menus\\book\\book_background.dds";
    pub const BOOK_MARK: &str = "textures\\menus\\book\\book_mark.dds";
    pub const SCROLL_BG: &str = "textures\\menus\\book\\scroll_background.dds";
    pub const SCROLL_ROLL: &str = "textures\\menus\\book\\scroll_roll.dds";
    pub const LEVEL_UP_BG: &str = "textures\\menus\\level_up\\level_up_background.dds";
    pub const LEVEL_UP_TRIM: &str = "textures\\menus\\level_up\\level_up_trimming.dds";
    pub const MSG_BG: &str = "textures\\menus\\message\\msg_background.dds";
    pub const MSG_BG_BOTTOM: &str = "textures\\menus\\message\\msg_background_bottom.dds";
    pub const MSG_FRAME_TOP: &str = "textures\\menus\\message\\msg_frame_top.dds";
    pub const MSG_FRAME_BOTTOM: &str = "textures\\menus\\message\\msg_frame_bottom.dds";

    // ---- Loading Screen -----------------------------------------------------
    pub const LOADING_BG: &str = "textures\\menus\\loading\\loading_background.dds";
    pub const LOADING_FRAME_NORMAL: &str = "textures\\menus\\loading\\loading_save_normal_frame.dds";
    pub const LOADING_FRAME_WIDE: &str = "textures\\menus\\loading\\loading_save_wide_frame.dds";
    pub const LOADING_DEFAULT_ART: &str = "textures\\menus\\loading\\load_in_game_default.dds";
    pub const HUD_ACTIVATE_HAND: &str = "textures\\menus\\icons\\icon_large_activate_pull_push.dds";

    // ---- Remastered / Gamepad Prompt Icons ----------------------------------
    pub const PROMPT_A: &str = "textures\\menus\\icons\\icon_xbox_a.dds";
    pub const PROMPT_B: &str = "textures\\menus\\icons\\icon_xbox_b.dds";
    pub const PROMPT_X: &str = "textures\\menus\\icons\\icon_xbox_x.dds";
    pub const PROMPT_Y: &str = "textures\\menus\\icons\\icon_xbox_y.dds";
    pub const PROMPT_LB: &str = "textures\\menus\\icons\\icon_xbox_lb.dds";
    pub const PROMPT_RB: &str = "textures\\menus\\icons\\icon_xbox_rb.dds";
    pub const PROMPT_LT: &str = "textures\\menus\\icons\\icon_xbox_lt.dds";
    pub const PROMPT_RT: &str = "textures\\menus\\icons\\icon_xbox_rt.dds";
    pub const PROMPT_LS: &str = "textures\\menus\\icons\\icon_xbox_ls.dds";
    pub const PROMPT_RS: &str = "textures\\menus\\icons\\icon_xbox_rs.dds";
}

// =============================================================================
// Oblivion UI Layout Toggle (Classic 2006 vs Optional Remastered) & Difficulty
// =============================================================================

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OblivionUiLayout {
    #[default]
    Classic,
    Remastered,
}

impl OblivionUiLayout {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic (2006)",
            Self::Remastered => "Remastered",
        }
    }

    pub const fn ini_value(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Remastered => "Remastered",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::Classic => Self::Remastered,
            Self::Remastered => Self::Classic,
        }
    }
}

static UI_LAYOUT_ATOMIC: AtomicU8 = AtomicU8::new(0);
static DIFFICULTY_ATOMIC: AtomicU8 = AtomicU8::new(50);

/// Read the active Oblivion UI layout globally (also readable by capture aids/pause).
pub fn current_ui_layout() -> OblivionUiLayout {
    if UI_LAYOUT_ATOMIC.load(Ordering::Relaxed) == 1 {
        OblivionUiLayout::Remastered
    } else {
        OblivionUiLayout::Classic
    }
}

/// Set the active Oblivion UI layout (0 = Classic, 1 = Remastered).
pub fn set_ui_layout(layout: OblivionUiLayout) {
    UI_LAYOUT_ATOMIC.store(u8::from(layout == OblivionUiLayout::Remastered), Ordering::Relaxed);
    info!("oblivion ui: layout switched to {}", layout.label());
}

/// Read the current Oblivion difficulty slider (0..=100, default 50).
pub fn current_difficulty() -> u8 {
    DIFFICULTY_ATOMIC.load(Ordering::Relaxed).min(100)
}

/// Set the Oblivion difficulty slider (0..=100).
pub fn set_difficulty(val: u8) {
    let clamped = val.min(100);
    DIFFICULTY_ATOMIC.store(clamped, Ordering::Relaxed);
}

/// Bevy resource mirroring the active layout & difficulty (initialized from env/defaults).
#[derive(Resource, Clone, Copy, Debug)]
pub struct OblivionUiSettings {
    pub layout: OblivionUiLayout,
    pub difficulty: u8,
}

impl Default for OblivionUiSettings {
    fn default() -> Self {
        let layout = match std::env::var("NVF_OBLIVION_UI_LAYOUT").ok().as_deref() {
            Some("remastered" | "Remastered" | "REMASTERED" | "1") => {
                UI_LAYOUT_ATOMIC.store(1, Ordering::Relaxed);
                OblivionUiLayout::Remastered
            }
            _ => current_ui_layout(),
        };
        Self {
            layout,
            difficulty: current_difficulty(),
        }
    }
}

impl OblivionUiSettings {
    pub fn sync_from_global(&mut self) {
        self.layout = current_ui_layout();
        self.difficulty = current_difficulty();
    }

    pub fn set_layout(&mut self, layout: OblivionUiLayout) {
        self.layout = layout;
        set_ui_layout(layout);
    }

    pub fn set_difficulty(&mut self, d: u8) {
        let clamped = d.min(100);
        self.difficulty = clamped;
        set_difficulty(clamped);
    }
}

// =============================================================================
// Dynamic Real-BSA Texture Cache (Gate 4 Affirmative Asset-Load Proof)
// =============================================================================

#[derive(Resource, Default)]
pub struct OblivionBsaAssets {
    cache: HashMap<String, Option<Handle<Image>>>,
    pub core_preloaded: bool,
    pub loaded_count: usize,
    pub missing_count: usize,
}

impl OblivionBsaAssets {
    /// Load any verified BSA DDS texture path once and cache the handle.
    pub fn get(
        &mut self,
        path: &str,
        data: Option<&GameData>,
        images: &mut Assets<Image>,
        formats: Option<&CompressedImageFormatSupport>,
    ) -> Option<Handle<Image>> {
        let key = path.replace('/', "\\").to_ascii_lowercase();
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }
        let d = data?;
        let bc = bc_supported(formats);
        let loaded = texture(&key, d, images, bc).map(|(h, _)| h);
        if loaded.is_some() {
            self.loaded_count += 1;
        } else {
            self.missing_count += 1;
            debug!("oblivion ui: BSA texture miss: {key}");
        }
        self.cache.insert(key, loaded.clone());
        loaded
    }

    #[cfg(test)]
    pub(crate) fn insert_cached(&mut self, path: &str, handle: Option<Handle<Image>>) {
        let key = path.replace('/', "\\").to_ascii_lowercase();
        self.cache.insert(key, handle);
    }

    /// Preload the core verified UI shell/tab/map/wheel/HUD textures once and emit
    /// an affirmative Gate-4 log line confirming exact loaded vs missing counts.
    pub fn preload_core(
        &mut self,
        data: Option<&GameData>,
        images: &mut Assets<Image>,
        formats: Option<&CompressedImageFormatSupport>,
    ) {
        if self.core_preloaded || data.is_none() {
            return;
        }
        self.core_preloaded = true;
        const CORE: &[&str] = &[
            paths::SHARED_MAIN_BG_1,
            paths::MAIN_PAGE_1,
            paths::MAIN_PAGE_2,
            paths::MAIN_PAGE_3,
            paths::MAIN_PAGE_4,
            paths::MAIN_PAGE_5,
            paths::SHARED_PAPER_NO_TABS,
            paths::SHARED_PAPER_SELECTOR,
            paths::MAIN_TOP_CLIP,
            paths::BORDER_H_1,
            paths::BORDER_V_1,
            paths::BUTTON_SHORT_OFF,
            paths::BUTTON_SHORT_ON,
            paths::BUTTON_LONG_OFF,
            paths::BUTTON_LONG_ON,
            paths::GEN_CENTER,
            paths::GEN_TL,
            paths::GEN_TR,
            paths::GEN_BL,
            paths::GEN_BR,
            paths::GEN_EDGE_TOP,
            paths::GEN_EDGE_BOTTOM,
            paths::GEN_EDGE_LEFT,
            paths::GEN_EDGE_RIGHT,
            paths::SCROLL_UP,
            paths::SCROLL_DOWN,
            paths::SCROLL_MARKER,
            paths::SCROLL_VERT,
            paths::RIBBON_EMPTY_1,
            paths::RIBBON_FULL_RED,
            paths::RIBBON_FULL_BLUE,
            paths::RIBBON_FULL_GREEN,
            paths::STAT_TAB_CHAR,
            paths::STAT_TAB_ATTR,
            paths::STAT_TAB_SKILL,
            paths::STAT_TAB_FACT,
            paths::STAT_TAB_MISC,
            paths::STAT_SKILL_RIBBON_EMPTY,
            paths::STAT_SKILL_RIBBON_FULL,
            paths::STAT_SKILL_RIBBON_SLIDER,
            paths::INV_TAB_ALL,
            paths::INV_TAB_WEAPONS,
            paths::INV_TAB_APPAREL,
            paths::INV_TAB_ALCHEMY,
            paths::INV_TAB_MISC,
            paths::INV_HEADER_WEAPON,
            paths::INV_HEADER_ARMOR,
            paths::INV_HEADER_ALCHEMY,
            paths::INV_HEADER_MISC,
            paths::INV_SMALL_ARMOR,
            paths::INV_SMALL_DAMAGE,
            paths::INV_SMALL_HEALTH,
            paths::INV_SMALL_VALUE,
            paths::INV_SMALL_WEIGHT,
            paths::MAGIC_TAB_ALL,
            paths::MAGIC_TAB_TARGET,
            paths::MAGIC_TAB_TOUCH,
            paths::MAGIC_TAB_SELF,
            paths::MAGIC_TAB_AFFECT,
            paths::MAGIC_POPUP_BG,
            paths::MAP_CYRODIIL,
            paths::MAP_MAIN_PAGE,
            paths::MAP_LOCAL_PAGE,
            paths::MAP_TAB_LOCAL,
            paths::MAP_TAB_WORLD,
            paths::MAP_TAB_ACTIVE_Q,
            paths::MAP_TAB_CURRENT_Q,
            paths::MAP_TAB_ALL_Q,
            paths::MAP_PLAYER_ARROW,
            paths::WHEEL_PAPER,
            paths::WHEEL_METAL,
            paths::WHEEL_NUMBERS,
            paths::WHEEL_SELECTOR,
            paths::CONT_BG,
            paths::CONT_BOX_BG_1,
            paths::CONT_BTN_SHORT_OFF,
            paths::CONT_BTN_LONG_OFF,
            paths::CONT_SELECT_FRAME,
            paths::SPELLMAKING_BG,
            paths::ENCHANTING_BG,
            paths::ALCHEMY_BG,
            paths::REPAIR_BG,
            paths::BOOK_BG,
            paths::BOOK_MARK,
            paths::SCROLL_BG,
            paths::SCROLL_ROLL,
            paths::LEVEL_UP_BG,
            paths::LOADING_BG,
            paths::LOADING_DEFAULT_ART,
            paths::LOCK_LOOP,
            paths::MSG_BG,
            paths::MSG_FRAME_TOP,
            paths::MSG_FRAME_BOTTOM,
        ];
        for p in CORE {
            let _ = self.get(p, data, images, formats);
        }
        info!(
            "oblivion ui: preloaded {}/{} core BSA UI textures ({} missing)",
            self.loaded_count,
            CORE.len(),
            self.missing_count
        );
    }

    /// Look up a previously cached handle without borrowing `GameData`.
    pub fn peek(&self, path: &str) -> Option<Handle<Image>> {
        let key = path.replace('/', "\\").to_ascii_lowercase();
        self.cache.get(&key).and_then(|v| v.clone())
    }
}

// =============================================================================
// Record Icon & Art Path Normalizers (100% Manifest-Verified)
// =============================================================================

/// Normalize a TES4 `ICON` subrecord path into a lowercase `textures\menus\icons\...`
/// VFS path.
pub fn normalize_icon_path(raw: &str) -> String {
    let cleaned = raw.trim().replace('/', "\\").to_ascii_lowercase();
    let trimmed = cleaned.trim_start_matches('\\');
    if trimmed.starts_with("textures\\") {
        trimmed.to_string()
    } else if trimmed.starts_with("menus\\") {
        format!("textures\\{trimmed}")
    } else if trimmed.starts_with("icons\\") {
        format!("textures\\menus\\{trimmed}")
    } else {
        format!("textures\\menus\\icons\\{trimmed}")
    }
}

/// Verified small skill icon DDS for all 21 Oblivion skills.
pub fn skill_icon_path(name: &str) -> &'static str {
    match name.trim().to_ascii_lowercase().as_str() {
        "acrobatics" => "textures\\menus\\class\\attributes\\load_image_acrobatics_small.dds",
        "alchemy" => "textures\\menus\\class\\attributes\\load_image_alchemy_small.dds",
        "alteration" => "textures\\menus\\class\\attributes\\load_image_alteration_small.dds",
        "armorer" => "textures\\menus\\class\\attributes\\load_image_armorer_small.dds",
        "athletics" => "textures\\menus\\class\\attributes\\load_image_athletics_small.dds",
        "blade" => "textures\\menus\\class\\attributes\\load_image_blade_small.dds",
        "block" => "textures\\menus\\class\\attributes\\load_image_block_small.dds",
        "blunt" => "textures\\menus\\class\\attributes\\load_image_blunt_small.dds",
        "conjuration" => "textures\\menus\\class\\attributes\\load_image_conjuration_small.dds",
        "destruction" => "textures\\menus\\class\\attributes\\load_image_destruction_small.dds",
        "hand to hand" | "hand-to-hand" => "textures\\menus\\class\\attributes\\load_image_hand to hand_small.dds",
        "heavy armor" => "textures\\menus\\class\\attributes\\load_image_heavy_armor_small.dds",
        "illusion" => "textures\\menus\\class\\attributes\\load_image_illusion_small.dds",
        "light armor" => "textures\\menus\\class\\attributes\\load_image_light_armor_small.dds",
        "marksman" => "textures\\menus\\class\\attributes\\load_image_marksman_small.dds",
        "mercantile" => "textures\\menus\\class\\attributes\\load_image_mercantile_small.dds",
        "mysticism" => "textures\\menus\\class\\attributes\\load_image_mysticism_small.dds",
        "restoration" => "textures\\menus\\class\\attributes\\load_image_restoration_small.dds",
        "security" => "textures\\menus\\class\\attributes\\load_image_security_small.dds",
        "sneak" => "textures\\menus\\class\\attributes\\load_image_sneak_small.dds",
        "speechcraft" => "textures\\menus\\class\\attributes\\load_image_speechcraft_small.dds",
        _ => "textures\\menus\\class\\attributes\\load_image_blade_small.dds",
    }
}

/// Large attribute illustration DDS under `textures\menus\level_up\attributes_icons\`.
pub fn attribute_large_art_path(attr: fnv_game::oblivion_rpg::OblivionAttribute) -> &'static str {
    use fnv_game::oblivion_rpg::OblivionAttribute::*;
    match attr {
        Strength => "textures\\menus\\level_up\\attributes_icons\\attributes_icon_large_strength.dds",
        Intelligence => "textures\\menus\\level_up\\attributes_icons\\attributes_icon_large_intelligence.dds",
        Willpower => "textures\\menus\\level_up\\attributes_icons\\attributes_icon_large_willpower.dds",
        Agility => "textures\\menus\\level_up\\attributes_icons\\attributes_icon_large_agility.dds",
        Speed => "textures\\menus\\level_up\\attributes_icons\\attributes_icon_large_speed.dds",
        Endurance => "textures\\menus\\level_up\\attributes_icons\\attributes_icon_large_endurance.dds",
        Personality => "textures\\menus\\level_up\\attributes_icons\\attributes_icon_large_personality.dds",
        Luck => "textures\\menus\\level_up\\attributes_icons\\attributes_icon_large_luck.dds",
    }
}

/// Large skill illustration DDS under `textures\menus\class\attributes\`.
pub fn skill_large_art_path(skill: fnv_game::oblivion_rpg::OblivionSkill) -> &'static str {
    use fnv_game::oblivion_rpg::OblivionSkill::*;
    match skill {
        Armorer => "textures\\menus\\class\\attributes\\load_image_armorer.dds",
        Athletics => "textures\\menus\\class\\attributes\\load_image_athletics.dds",
        Blade => "textures\\menus\\class\\attributes\\load_image_blade.dds",
        Block => "textures\\menus\\class\\attributes\\load_image_block.dds",
        Blunt => "textures\\menus\\class\\attributes\\load_image_blunt.dds",
        HandToHand => "textures\\menus\\class\\attributes\\load_image_hand to hand.dds",
        HeavyArmor => "textures\\menus\\class\\attributes\\load_image_heavy_armor.dds",
        Alchemy => "textures\\menus\\class\\attributes\\load_image_alchemy.dds",
        Alteration => "textures\\menus\\class\\attributes\\load_image_alteration.dds",
        Conjuration => "textures\\menus\\class\\attributes\\load_image_conjuration.dds",
        Destruction => "textures\\menus\\class\\attributes\\load_image_destruction.dds",
        Illusion => "textures\\menus\\class\\attributes\\load_image_illusion.dds",
        Mysticism => "textures\\menus\\class\\attributes\\load_image_mysticism.dds",
        Restoration => "textures\\menus\\class\\attributes\\load_image_restoration.dds",
        Acrobatics => "textures\\menus\\class\\attributes\\load_image_acrobatics.dds",
        LightArmor => "textures\\menus\\class\\attributes\\load_image_light_armor.dds",
        Marksman => "textures\\menus\\class\\attributes\\load_image_marksman.dds",
        Mercantile => "textures\\menus\\class\\attributes\\load_image_mercantile.dds",
        Security => "textures\\menus\\class\\attributes\\load_image_security.dds",
        Sneak => "textures\\menus\\class\\attributes\\load_image_sneak.dds",
        Speechcraft => "textures\\menus\\class\\attributes\\load_image_speechcraft.dds",
    }
}

/// Verified attribute icon DDS for all 8 Oblivion attributes.
pub fn attribute_icon_path(name: &str) -> &'static str {
    match name.trim().to_ascii_lowercase().as_str() {
        "strength" => "textures\\menus\\stats\\stat_icon_large_strength.dds",
        "intelligence" => "textures\\menus\\stats\\stat_icon_large_intelligence.dds",
        "willpower" => "textures\\menus\\stats\\stat_icon_large_willpower.dds",
        "agility" => "textures\\menus\\stats\\stat_icon_large_agility.dds",
        "speed" => "textures\\menus\\stats\\stat_icon_large_speed.dds",
        "endurance" => "textures\\menus\\stats\\stat_icon_large_endurance.dds",
        "personality" => "textures\\menus\\stats\\stat_icon_large_personality.dds",
        "luck" => "textures\\menus\\stats\\stat_icon_large_luck.dds",
        _ => "textures\\menus\\stats\\stat_icon_large_strength.dds",
    }
}

/// Verified small birthsign icon DDS (`small_the_*.dds`).
pub fn birthsign_small_icon_path(name: &str) -> Option<&'static str> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "the apprentice" | "apprentice" => "textures\\menus\\stats\\small_birthsign\\small_the_apprentice.dds",
        "the atronach" | "atronach" => "textures\\menus\\stats\\small_birthsign\\small_the_atronach.dds",
        "the lady" | "lady" => "textures\\menus\\stats\\small_birthsign\\small_the_lady.dds",
        "the lord" | "lord" => "textures\\menus\\stats\\small_birthsign\\small_the_lord.dds",
        "the lover" | "lover" => "textures\\menus\\stats\\small_birthsign\\small_the_lover.dds",
        "the mage" | "mage" => "textures\\menus\\stats\\small_birthsign\\small_the_mage.dds",
        "the ritual" | "ritual" => "textures\\menus\\stats\\small_birthsign\\small_the_ritual.dds",
        "the serpent" | "serpent" => "textures\\menus\\stats\\small_birthsign\\small_the_serpent.dds",
        "the shadow" | "shadow" => "textures\\menus\\stats\\small_birthsign\\small_the_shadow.dds",
        "the steed" | "steed" => "textures\\menus\\stats\\small_birthsign\\small_the_steed.dds",
        "the thief" | "thief" => "textures\\menus\\stats\\small_birthsign\\small_the_thief.dds",
        "the tower" | "tower" => "textures\\menus\\stats\\small_birthsign\\small_the_tower.dds",
        "the warrior" | "warrior" => "textures\\menus\\stats\\small_birthsign\\small_the_warrior.dds",
        _ => return None,
    })
}

/// Verified large birthsign illustration DDS for Chargen (`birthsign_the *.dds`).
pub fn birthsign_large_icon_path(name: &str) -> Option<&'static str> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "the apprentice" | "apprentice" => "textures\\menus\\birthsign\\birthsign_the apprentice.dds",
        "the atronach" | "atronach" => "textures\\menus\\birthsign\\birthsign_the atronach.dds",
        "the lady" | "lady" => "textures\\menus\\birthsign\\birthsign_the lady.dds",
        "the lord" | "lord" => "textures\\menus\\birthsign\\birthsign_the lord.dds",
        "the lover" | "lover" => "textures\\menus\\birthsign\\birthsign_the lover.dds",
        "the mage" | "mage" => "textures\\menus\\birthsign\\birthsign_the mage.dds",
        "the ritual" | "ritual" => "textures\\menus\\birthsign\\birthsign_the ritual.dds",
        "the serpent" | "serpent" => "textures\\menus\\birthsign\\birthsign_the serpent.dds",
        "the shadow" | "shadow" => "textures\\menus\\birthsign\\birthsign_the shadow.dds",
        "the steed" | "steed" => "textures\\menus\\birthsign\\birthsign_the steed.dds",
        "the thief" | "thief" => "textures\\menus\\birthsign\\birthsign_the thief.dds",
        "the tower" | "tower" => "textures\\menus\\birthsign\\birthsign_the tower.dds",
        "the warrior" | "warrior" => "textures\\menus\\birthsign\\birthsign_the warrior.dds",
        _ => return None,
    })
}

/// Verified small class icon DDS (`small_*.dds`).
pub fn class_small_icon_path(name: &str) -> Option<&'static str> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "acrobat" => "textures\\menus\\stats\\small_class\\small_acrobat.dds",
        "agent" => "textures\\menus\\stats\\small_class\\small_agent.dds",
        "archer" => "textures\\menus\\stats\\small_class\\small_archer.dds",
        "assassin" => "textures\\menus\\stats\\small_class\\small_assassin.dds",
        "barbarian" => "textures\\menus\\stats\\small_class\\small_barbarian.dds",
        "bard" => "textures\\menus\\stats\\small_class\\small_bard.dds",
        "battlemage" => "textures\\menus\\stats\\small_class\\small_battlemage.dds",
        "crusader" => "textures\\menus\\stats\\small_class\\small_crusader.dds",
        "healer" => "textures\\menus\\stats\\small_class\\small_healer.dds",
        "knight" => "textures\\menus\\stats\\small_class\\small_knight.dds",
        "mage" => "textures\\menus\\stats\\small_class\\small_mage.dds",
        "monk" => "textures\\menus\\stats\\small_class\\small_monk.dds",
        "nightblade" => "textures\\menus\\stats\\small_class\\small_nightblade.dds",
        "pilgrim" => "textures\\menus\\stats\\small_class\\small_pilgrim.dds",
        "rogue" => "textures\\menus\\stats\\small_class\\small_rogue.dds",
        "scout" => "textures\\menus\\stats\\small_class\\small_scout.dds",
        "sorcerer" => "textures\\menus\\stats\\small_class\\small_sorcerer.dds",
        "spellsword" => "textures\\menus\\stats\\small_class\\small_spellsword.dds",
        "thief" => "textures\\menus\\stats\\small_class\\small_thief.dds",
        "warrior" => "textures\\menus\\stats\\small_class\\small_warrior.dds",
        "witchhunter" => "textures\\menus\\stats\\small_class\\small_witchhunter.dds",
        _ => return None,
    })
}

/// Verified spell / magic-effect icon DDS from manifest.
pub fn magic_effect_icon_path(effect_name: &str, school: MagicSchool) -> &'static str {
    let e = effect_name.to_ascii_lowercase();
    if e.contains("fire damage") || e.contains("flare") {
        "textures\\menus\\icons\\magic\\destruction_icons\\fire_damage.dds"
    } else if e.contains("frost damage") {
        "textures\\menus\\icons\\magic\\destruction_icons\\frost_damage.dds"
    } else if e.contains("shock damage") {
        "textures\\menus\\icons\\magic\\destruction_icons\\shock_damage.dds"
    } else if e.contains("poison") {
        "textures\\menus\\icons\\magic\\destruction_icons\\poison_damage.dds"
    } else if e.contains("drain") {
        "textures\\menus\\icons\\magic\\destruction_icons\\drain_damage.dds"
    } else if e.contains("weakness") {
        "textures\\menus\\icons\\magic\\destruction_icons\\weakness_damage.dds"
    } else if e.contains("disintegrate") {
        "textures\\menus\\icons\\magic\\destruction_icons\\disintegrate_damage.dds"
    } else if e.contains("absorb") {
        "textures\\menus\\icons\\magic\\restoration_icons\\absorb_restoration.dds"
    } else if e.contains("restore") || e.contains("heal") {
        "textures\\menus\\icons\\magic\\restoration_icons\\restore_restoration.dds"
    } else if e.contains("fortify") {
        "textures\\menus\\icons\\magic\\restoration_icons\\fortify_restoration.dds"
    } else if e.contains("cure") {
        "textures\\menus\\icons\\magic\\restoration_icons\\cure_restoration.dds"
    } else if e.contains("resist") {
        "textures\\menus\\icons\\magic\\restoration_icons\\resist_restoration.dds"
    } else if e.contains("feather") {
        "textures\\menus\\icons\\magic\\alteration_icons\\feather_alteration.dds"
    } else if e.contains("burden") {
        "textures\\menus\\icons\\magic\\alteration_icons\\burden_alteration.dds"
    } else if e.contains("open") {
        "textures\\menus\\icons\\magic\\alteration_icons\\open_alteration.dds"
    } else if e.contains("lock") {
        "textures\\menus\\icons\\magic\\alteration_icons\\lock_alteration.dds"
    } else if e.contains("fire shield") {
        "textures\\menus\\icons\\magic\\alteration_icons\\fire_shield_alteration.dds"
    } else if e.contains("frost shield") {
        "textures\\menus\\icons\\magic\\alteration_icons\\frost_shield_alteration.dds"
    } else if e.contains("lightning shield") {
        "textures\\menus\\icons\\magic\\alteration_icons\\lightning_shield_alteration.dds"
    } else if e.contains("shield") {
        "textures\\menus\\icons\\magic\\alteration_icons\\shield_alteration.dds"
    } else if e.contains("water breathing") {
        "textures\\menus\\icons\\magic\\alteration_icons\\water_breathing_alteration.dds"
    } else if e.contains("water walking") {
        "textures\\menus\\icons\\magic\\alteration_icons\\water_walking_alteration.dds"
    } else if e.contains("chameleon") {
        "textures\\menus\\icons\\magic\\illusion_icons\\chameleon_illusion.dds"
    } else if e.contains("invisib") {
        "textures\\menus\\icons\\magic\\illusion_icons\\invisibility_illusion.dds"
    } else if e.contains("calm") {
        "textures\\menus\\icons\\magic\\illusion_icons\\calm_illusion.dds"
    } else if e.contains("charm") {
        "textures\\menus\\icons\\magic\\illusion_icons\\charm_illusion.dds"
    } else if e.contains("frenzy") {
        "textures\\menus\\icons\\magic\\illusion_icons\\frenzy_illusion.dds"
    } else if e.contains("paralyz") {
        "textures\\menus\\icons\\magic\\illusion_icons\\paralyze_illusion.dds"
    } else if e.contains("night eye") || e.contains("night-eye") {
        "textures\\menus\\icons\\magic\\illusion_icons\\night_eye_illusion.dds"
    } else if e.contains("light") {
        "textures\\menus\\icons\\magic\\illusion_icons\\light_eye_illusion.dds"
    } else if e.contains("silence") {
        "textures\\menus\\icons\\magic\\illusion_icons\\silence_illusion.dds"
    } else if e.contains("detect life") {
        "textures\\menus\\icons\\magic\\mysticism_icons\\detect_life_mysticism.dds"
    } else if e.contains("dispel") {
        "textures\\menus\\icons\\magic\\mysticism_icons\\dispel_mysticism.dds"
    } else if e.contains("soul trap") {
        "textures\\menus\\icons\\magic\\mysticism_icons\\soul_trap_mysticism.dds"
    } else if e.contains("reflect") {
        "textures\\menus\\icons\\magic\\mysticism_icons\\reflect_mysticism.dds"
    } else if e.contains("telekinesis") {
        "textures\\menus\\icons\\magic\\mysticism_icons\\telekinesis_mysticism.dds"
    } else if e.contains("bound ") {
        if e.contains("cuirass") || e.contains("helmet") || e.contains("greaves") || e.contains("boots") || e.contains("gauntlet") || e.contains("shield") {
            "textures\\menus\\icons\\magic\\conjuration_icons\\bound_armor_conjuration.dds"
        } else {
            "textures\\menus\\icons\\magic\\conjuration_icons\\bound_weapon_conjuration.dds"
        }
    } else if e.contains("summon ") {
        "textures\\menus\\icons\\magic\\conjuration_icons\\dremora_conjuration.dds"
    } else if e.contains("turn undead") {
        "textures\\menus\\icons\\magic\\conjuration_icons\\turn_undead_conjuration.dds"
    } else {
        match school {
            MagicSchool::Alteration => "textures\\menus\\icons\\magic\\alternation_icon00.dds",
            MagicSchool::Conjuration => "textures\\menus\\icons\\magic\\conjuration_icon00.dds",
            MagicSchool::Destruction => "textures\\menus\\icons\\magic\\destructive_icon00.dds",
            MagicSchool::Illusion => "textures\\menus\\icons\\magic\\illusion_icon00.dds",
            MagicSchool::Mysticism => "textures\\menus\\icons\\magic\\mysticism_icon00.dds",
            MagicSchool::Restoration => "textures\\menus\\icons\\magic\\restoration_icon00.dds",
        }
    }
}

/// Normalizes a TES4 `QUST.ICON` subrecord path to a lowercase VFS texture path,
/// falling back to the neutral miscellaneous quest icon when absent or empty.
pub fn normalize_quest_icon_path(icon: Option<&str>) -> String {
    let Some(raw) = icon.map(str::trim).filter(|s| !s.is_empty()) else {
        return "textures\\menus\\icons\\quest\\icon_miscellaneous.dds".to_string();
    };
    let norm = raw.replace('/', "\\").to_ascii_lowercase();
    if norm.starts_with("textures\\") {
        norm
    } else if norm.starts_with("menus\\") {
        format!("textures\\{norm}")
    } else {
        format!("textures\\menus\\icons\\{norm}")
    }
}

/// Normalizes a TES4 `WRLD.ICON` subrecord path to a lowercase VFS texture path.
pub fn normalize_world_map_icon_path(icon: Option<&str>) -> Option<String> {
    let raw = icon.map(str::trim).filter(|s| !s.is_empty())?;
    let norm = raw.replace('/', "\\").to_ascii_lowercase();
    Some(if norm.starts_with("textures\\") {
        norm
    } else {
        format!("textures\\{norm}")
    })
}

/// Neutral fallback quest icon when a quest record does not specify `QUST.ICON`.
/// Never guesses quest icons from English quest titles.
pub fn quest_fallback_icon_path(_title: &str) -> &'static str {
    "textures\\menus\\icons\\quest\\icon_miscellaneous.dds"
}

/// Verified world map marker icon DDS from TES4 `REFR.TNAM` marker type byte
/// (`1=Camp`, `2=Cave`, `3=City`, `4=Elven Ruin`, `5=Fort Ruin`, `6=Mine`, `7=Landmark`,
/// `8=Tavern`, `9=Settlement`, `10=Daedric Shrine`, `11=Oblivion Gate`) with fallback to
/// [`map_marker_icon_path`] only when `kind == 0` (None/unspecified).
pub fn map_marker_icon_path_for_tnam(kind: u8, name_fallback: &str, discovered: bool) -> &'static str {
    match kind {
        1 => if discovered { "textures\\menus\\map\\world\\world_map_icon_camp.dds" } else { "textures\\menus\\map\\world\\world_map_icon_camp_inactive.dds" },
        2 => if discovered { "textures\\menus\\map\\world\\world_map_icon_cave.dds" } else { "textures\\menus\\map\\world\\world_map_icon_cave_inactive.dds" },
        3 => if discovered { "textures\\menus\\map\\world\\world_map_icon_city.dds" } else { "textures\\menus\\map\\world\\world_map_icon_city_inactive.dds" },
        4 => if discovered { "textures\\menus\\map\\world\\world_map_icon_elven_ruin.dds" } else { "textures\\menus\\map\\world\\world_map_icon_elven_ruin_inactive.dds" },
        5 => if discovered { "textures\\menus\\map\\world\\world_map_icon_fort_ruin.dds" } else { "textures\\menus\\map\\world\\world_map_icon_fort_ruin_inactive.dds" },
        6 => if discovered { "textures\\menus\\map\\world\\world_map_icon_mine.dds" } else { "textures\\menus\\map\\world\\world_map_icon_mine_inactive.dds" },
        7 => if discovered { "textures\\menus\\map\\world\\world_map_icon_mountain_peak.dds" } else { "textures\\menus\\map\\world\\world_map_icon_mountain_peak_inactive.dds" },
        8 => if discovered { "textures\\menus\\map\\world\\world_map_icon_tavern.dds" } else { "textures\\menus\\map\\world\\world_map_icon_tavern_inactive.dds" },
        9 => if discovered { "textures\\menus\\map\\world\\world_map_icon_settlement.dds" } else { "textures\\menus\\map\\world\\world_map_icon_settlement_inactive.dds" },
        10 => if discovered { "textures\\menus\\map\\world\\world_map_icon_daedric_shrine.dds" } else { "textures\\menus\\map\\world\\world_map_icon_daedric_shrine_inactive.dds" },
        11 => paths::MAP_OBLIVION_GATE,
        _ => map_marker_icon_path(name_fallback, discovered),
    }
}

/// Neutral fallback world map marker icon DDS when `REFR.TNAM` is absent/0.
/// Never guesses marker icons from English place names.
pub fn map_marker_icon_path(_kind_hint: &str, discovered: bool) -> &'static str {
    if discovered {
        "textures\\menus\\map\\world\\world_map_icon_door.dds"
    } else {
        "textures\\menus\\map\\world\\world_map_icon_door_inactive.dds"
    }
}

// =============================================================================
// Tamrielic Calendar Formatter ([documented: UESP Lore:Calendar])
// =============================================================================

pub const TAMRIEL_MONTHS: [&str; 12] = [
    "Morning Star",
    "Sun's Dawn",
    "First Seed",
    "Rain's Hand",
    "Second Seed",
    "Midyear",
    "Sun's Height",
    "Last Seed",
    "Hearthfire",
    "Frostfall",
    "Sun's Dusk",
    "Evening Star",
];

/// Format a TES4 calendar timestamp (`year`, `month` 1-based, `day` 1-based, `hour_f` 0..24)
/// into authentic Oblivion style: `"Last Seed 27, 3E433 12:04 pm"`.
pub fn format_tamrielic_date(year: i32, month: u32, day: u32, hour_f: f32) -> String {
    let m_idx = month.saturating_sub(1).min(11) as usize;
    let m_name = TAMRIEL_MONTHS[m_idx];
    let clamped_day = day.clamp(1, 31);
    let total_mins = (hour_f.rem_euclid(24.0) * 60.0).round() as i32;
    let h24 = (total_mins / 60).rem_euclid(24);
    let mins = total_mins.rem_euclid(60);
    let (h12, suffix) = match h24 {
        0 => (12, "am"),
        1..=11 => (h24, "am"),
        12 => (12, "pm"),
        _ => (h24 - 12, "pm"),
    };
    let era_year = if year < 100 { 400 + year } else { year };
    format!("{m_name} {clamped_day}, 3E{era_year} {h12}:{mins:02} {suffix}")
}

// =============================================================================
// Live 3D Player Character Portrait Camera Constants
// =============================================================================

/// Classic left-book portrait: full-body 3/4 stance framed cleanly across the right side
/// on widescreen without clipping boots/head or letting weapons cross the face (`T115`).
pub const PORTRAIT_CLASSIC: Portrait = Portrait {
    yaw: -0.14,
    distance: 152.0,
    drop: 46.0,
    pitch: 0.02,
    shift: 54.0,
};

/// Remastered layout portrait: open 3/4 guard crop framed cleanly beside the right panel (`T115`).
pub const PORTRAIT_REMASTERED: Portrait = Portrait {
    yaw: -0.16,
    distance: 92.0,
    drop: 24.0,
    pitch: 0.02,
    shift: 36.0,
};

/// Update `PlayerControl::portrait` so the live 3D character is framed on the right half
/// while the Oblivion journal is open, and restored cleanly when closed.
pub fn sync_oblivion_portrait(
    control: Option<&mut PlayerControl>,
    journal_open: bool,
    layout: OblivionUiLayout,
    owner_flag: &mut bool,
) {
    let Some(ctrl) = control else { return };
    if journal_open {
        let want = match layout {
            OblivionUiLayout::Classic => PORTRAIT_CLASSIC,
            OblivionUiLayout::Remastered => PORTRAIT_REMASTERED,
        };
        if ctrl.portrait != Some(want) {
            ctrl.portrait = Some(want);
        }
        *owner_flag = true;
    } else if *owner_flag {
        ctrl.portrait = None;
        *owner_flag = false;
    }
}

// =============================================================================
// Real-BSA Bevy UI Node Builders (Gate 1 — Zero Fake Solid-Color Boxes)
// =============================================================================

/// Spawn an `ImageNode` backed by a real loaded BSA texture (`Handle<Image>`).
pub fn spawn_bsa_image(
    p: &mut ChildSpawnerCommands,
    handle: Handle<Image>,
    width: Val,
    height: Val,
    tint: Color,
) {
    p.spawn((
        Node {
            width,
            height,
            flex_shrink: 0.0,
            ..default()
        },
        ImageNode {
            color: tint,
            image_mode: NodeImageMode::Stretch,
            ..ImageNode::new(handle)
        },
    ));
}

/// Spawn a full-bleed background `ImageNode` covering its parent container (`Pickable::IGNORE`).
pub fn spawn_bsa_bg_layer(p: &mut ChildSpawnerCommands, handle: Handle<Image>, tint: Color) {
    p.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            top: Val::Px(0.0),
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            ..default()
        },
        ImageNode {
            color: tint,
            image_mode: NodeImageMode::Stretch,
            ..ImageNode::new(handle)
        },
        Pickable::IGNORE,
    ));
}

#[inline(never)]
fn spawn_bsa_nine_slice_inner(
    p: &mut ChildSpawnerCommands,
    assets: &OblivionBsaAssets,
    width: Val,
    height: Val,
    border_px: f32,
    center_tint: Color,
    content: &mut dyn FnMut(&mut ChildSpawnerCommands),
) {
    p.spawn(Node {
        width,
        height,
        position_type: PositionType::Relative,
        flex_direction: FlexDirection::Column,
        padding: UiRect::all(Val::Px(border_px)),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|root| {
        if let Some(bg) = assets.peek(paths::GEN_CENTER) {
            spawn_bsa_bg_layer(root, bg, center_tint);
        }
        super::style::spawn_bsa_carved_frame_edges(root, assets, border_px, Color::WHITE);
        content(root);
    });
}

/// Spawn a real BSA 9-slice generic ornamental frame (top/bottom/left/right edges +
/// corners + parchment center background). Used for Remastered panels, Pause menu, etc.
pub fn spawn_bsa_nine_slice<F>(
    p: &mut ChildSpawnerCommands,
    assets: &OblivionBsaAssets,
    width: Val,
    height: Val,
    border_px: f32,
    center_tint: Color,
    content: F,
) where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    let mut content = Some(content);
    spawn_bsa_nine_slice_inner(p, assets, width, height, border_px, center_tint, &mut |root| {
        if let Some(f) = content.take() {
            f(root);
        }
    });
}

/// [observed: Oblivion - Textures - Compressed.bsa, menus/shared, menus/container,
/// and menus/level_up] nonzero alpha extents, removing power-of-2 transparent padding.
pub(super) fn button_rect(path: &str) -> Option<Rect> {
    let (width, height) = match path {
        paths::BUTTON_LONG_OFF | paths::CONT_BTN_LONG_OFF => (177.0, 44.0),
        paths::BUTTON_LONG_ON | paths::CONT_BTN_LONG_ON => (176.0, 50.0),
        paths::BUTTON_SHORT_OFF | paths::CONT_BTN_SHORT_OFF => (109.0, 44.0),
        paths::BUTTON_SHORT_ON | paths::CONT_BTN_SHORT_ON => (106.0, 48.0),
        paths::BUTTON_XTRALONG_OFF => (253.0, 42.0),
        paths::BUTTON_XTRALONG_ON => (253.0, 47.0),
        paths::LEVEL_UP_BG => (820.0, 648.0),
        paths::LEVEL_UP_TRIM => (677.0, 618.0),
        _ => return None,
    };
    Some(Rect::new(0.0, 0.0, width, height))
}

pub fn spawn_bsa_button_inner(
    p: &mut ChildSpawnerCommands,
    assets: &OblivionBsaAssets,
    label: &str,
    active: bool,
    long: bool,
    text_color: Color,
) {
    let path = if long && label.len() > 16 {
        paths::BUTTON_XTRALONG_OFF
    } else if long {
        paths::BUTTON_LONG_OFF
    } else {
        paths::BUTTON_SHORT_OFF
    };
    let fallback = if long { paths::BUTTON_LONG_OFF } else { paths::BUTTON_SHORT_OFF };
    if let Some(tex) = assets.peek(path).or_else(|| assets.peek(fallback)) {
        spawn_plate(p, tex, path, active);
    }
    p.spawn((super::style::body_text(label, 16.0, text_color).single_line(), ZIndex(1)));
}

/// [design] A single crop across the hub, including when only the long asset exists.
pub(crate) fn spawn_hub_plate(
    p: &mut ChildSpawnerCommands,
    assets: &OblivionBsaAssets,
    label: &str,
    active: bool,
    text_color: Color,
) {
    if let Some((path, tex)) = [paths::BUTTON_XTRALONG_OFF, paths::BUTTON_LONG_OFF]
        .into_iter().find_map(|path| assets.peek(path).map(|tex| (path, tex)))
    {
        spawn_plate(p, tex, path, active);
    }
    let size = fitted_label_size(label, 384.0, 16.0);
    p.spawn((super::style::body_text(label, size, text_color).single_line(), ZIndex(1), Pickable::IGNORE));
}

/// Reserve a full em per character, including the serif renderer's 1.18 scale.
pub(crate) fn fitted_label_size(label: &str, available: f32, preferred: f32) -> f32 {
    preferred.min(available / (1.18 * label.chars().count().max(1) as f32))
}

fn spawn_plate(p: &mut ChildSpawnerCommands, tex: Handle<Image>, path: &str, active: bool) {
    let mut plate = ImageNode::new(tex);
    plate.rect = button_rect(path);
    plate.image_mode = NodeImageMode::Stretch;
    if !active {
        plate.color = Color::srgb(0.89, 0.85, 0.77);
    }
    p.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(0.0),
            top: Val::Px(0.0),
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            ..default()
        },
        plate,
        Pickable::IGNORE,
    ));
}

/// Painted alpha-bounds UV fraction `(u, v)` for Oblivion HUD ribbon textures
/// whose power-of-2 DDS canvases contain right/bottom transparent padding.
pub fn hud_ribbon_crop_uv(path: &str) -> (f32, f32) {
    match path {
        paths::HUD_RIBBON_HP_EMPTY
        | paths::HUD_RIBBON_MP_EMPTY
        | paths::HUD_RIBBON_FP_EMPTY => (189.0 / 256.0, 1.0),
        paths::HUD_RIBBON_HP_FULL
        | paths::HUD_RIBBON_MP_FULL
        | paths::HUD_RIBBON_FP_FULL => (163.0 / 256.0, 11.0 / 16.0),
        // Empirically measured alpha bounds in `Oblivion - Textures - Compressed.bsa`:
        // `ribbon_empty_1.dds` (256x64, x<=180, y<=38), `ribbon_empty_2.dds` (256x64, x<=180, y<=33),
        // `ribbon_full_{red,blue,green}.dds` (256x32, x<=156, y<=12), `ribbon_slider.dds` (16x16, x<=12, y<=14).
        paths::RIBBON_EMPTY_1 => (180.0 / 256.0, 38.0 / 64.0),
        paths::RIBBON_EMPTY_2 => (180.0 / 256.0, 33.0 / 64.0),
        paths::RIBBON_FULL_RED
        | paths::RIBBON_FULL_BLUE
        | paths::RIBBON_FULL_GREEN => (156.0 / 256.0, 12.0 / 32.0),
        paths::RIBBON_SLIDER => (12.0 / 16.0, 14.0 / 16.0),
        _ => (1.0, 1.0),
    }
}

/// Spawn a real BSA ribbon meter (`ribbon_empty_1.dds` + clipped `ribbon_full_*.dds`).
pub fn spawn_bsa_ribbon_meter(
    p: &mut ChildSpawnerCommands,
    assets: &OblivionBsaAssets,
    empty_path: &str,
    full_path: &str,
    frac: f32,
    height_px: f32,
) {
    let clamped = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    let (eu, ev) = hud_ribbon_crop_uv(empty_path);
    let (fu, fv) = hud_ribbon_crop_uv(full_path);
    p.spawn(Node {
        width: Val::Percent(100.0),
        height: Val::Px(height_px),
        position_type: PositionType::Relative,
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|track| {
        if let Some(empty) = assets.peek(empty_path) {
            track.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(0.0),
                    top: Val::Px(0.0),
                    width: Val::Percent(100.0 / eu),
                    height: Val::Percent(100.0 / ev),
                    ..default()
                },
                ImageNode {
                    color: Color::WHITE,
                    image_mode: NodeImageMode::Stretch,
                    ..ImageNode::new(empty)
                },
                Pickable::IGNORE,
            ));
        }
        track
            .spawn(Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                width: Val::Percent(clamped * 100.0),
                height: Val::Percent(100.0),
                overflow: Overflow::clip(),
                ..default()
            })
            .with_children(|fill| {
                if let Some(full) = assets.peek(full_path) {
                    // Counter-scale by `clamped` so the cropped fill image spans 100% of
                    // the outer trough regardless of current fill ratio.
                    let inv_fill = if clamped > 0.001 { 1.0 / clamped } else { 1.0 };
                    fill.spawn((
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent((100.0 * inv_fill) / fu),
                            height: Val::Percent(100.0 / fv),
                            ..default()
                        },
                        ImageNode {
                            color: Color::WHITE,
                            image_mode: NodeImageMode::Stretch,
                            ..ImageNode::new(full)
                        },
                        Pickable::IGNORE,
                    ));
                }
            });
    });
}

#[cfg(test)]
mod button_tests {
    use super::*;

    #[test]
    fn shared_and_container_buttons_keep_both_brass_ends() {
        for (shared, container, width, height) in [
            (paths::BUTTON_LONG_OFF, paths::CONT_BTN_LONG_OFF, 177.0, 44.0),
            (paths::BUTTON_LONG_ON, paths::CONT_BTN_LONG_ON, 176.0, 50.0),
            (paths::BUTTON_SHORT_OFF, paths::CONT_BTN_SHORT_OFF, 109.0, 44.0),
            (paths::BUTTON_SHORT_ON, paths::CONT_BTN_SHORT_ON, 106.0, 48.0),
        ] {
            let bounds = Some(Rect::new(0.0, 0.0, width, height));
            assert_eq!(button_rect(shared), bounds);
            assert_eq!(button_rect(container), bounds);
        }
        assert_eq!(button_rect(paths::GEN_CENTER), None);
    }

    #[test]
    fn level_up_textures_crop_power_of_two_alpha_padding() {
        assert_eq!(button_rect(paths::LEVEL_UP_BG), Some(Rect::new(0.0, 0.0, 820.0, 648.0)));
        assert_eq!(button_rect(paths::LEVEL_UP_TRIM), Some(Rect::new(0.0, 0.0, 677.0, 618.0)));
    }
}

#[cfg(test)]
impl OblivionBsaAssets {
    pub(crate) fn with_button_plates() -> Self {
        let mut bsa = Self::default();
        for path in [paths::BUTTON_LONG_OFF, paths::BUTTON_XTRALONG_OFF] {
            bsa.cache.insert(path.to_ascii_lowercase(), Some(Handle::default()));
        }
        bsa
    }
}
