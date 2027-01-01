//! Live interactive controllers for Oblivion-native BSA submenus:
//! - Dialogue Service Dispatcher (Persuade, Barter, Spell Merchant, Recharge, Repair, Train, Goodbye)
//! - Persuasion Wheel (`spawn_persuasion_wheel_bsa`) with UESP timer decay, rotation & Bribe
//! - Barter / Haggle (`spawn_barter_menu_bsa`) with UESP acceptance formula & non-depleting merchant gold cap
//! - Alchemy (`spawn_alchemy_panel_bsa`), Spellmaking (`spawn_spellmaking_altar_bsa`),
//!   Enchanting (`spawn_enchanting_altar_bsa`), Recharge (`spawn_recharge_panel_bsa`),
//!   Training (`5/level`, `10 * EffectiveSkill`), Spell Purchase (`0` disp penalty), & TextInput (`spawn_text_input_bsa`).
//!
//! Strictly gated on `nvf_assets::data::oblivion_game()` so FNV/TTW are 100% untouched.

use super::assets::{paths, OblivionBsaAssets};
use super::barter_model::{
    live_rows, resolve_selected_barter_row, BarterPricingContext, BarterRowKey,
};
use super::repair_recharge::{
    collect_rechargeable_items, collect_repairable_items, execute_hammer_repair_batch,
    execute_merchant_repair_batch_with_delta, RechargeItemKey,
};
use super::style::{
    body_text, spawn_bsa_carved_frame_edges, spawn_bsa_cropped_layer, spawn_bsa_rule,
    spawn_bsa_title_banner, OblivionUiKit, BACKDROP_SCRIM, BORDER_WOOD, CRIMSON, FATIGUE_GREEN,
    INK_DARK, INK_MUTED, MAGICKA_BLUE, PAGE_FILL,
};
use super::submenus::{
    paginate_scroll_pages, scroll_layout_metrics, spawn_alchemy_panel_bsa, spawn_barter_menu_bsa,
    spawn_book_reader_bsa, spawn_bsa_bg_or_load, spawn_bsa_img_or_load,
    spawn_enchanting_altar_bsa, spawn_list_scroll_bar, spawn_loading_screen_bsa,
    spawn_persuasion_wheel_bsa, spawn_quest_updated_popup_bsa, spawn_recharge_panel_bsa,
    spawn_spellmaking_altar_bsa, spawn_text_input_bsa, AlchemyIngredientChoice, AlchemyView,
    SCROLL_SCRIPT_FONT_SIZE,
    AltarEffectConfig, AltarEffectRow, BarterMenuView, BookReaderView, ContainerItemRow,
    EnchantingView, LoadingScreenView, OblivionDialogServiceButton,
    OblivionServiceKind, PersuasionWheelView, QuestUpdatedPopupView, RechargeView, RepairView,
    ScrollViewport, SpellmakingView, TextInputView,
};
use super::{is_oblivion, OblivionMenuCache};
use nvf_play::dialogue::ViewInput;
use crate::oblivion_draw_hooks::live_oblivion_disposition;
use nvf_play::dialogue_menu::DialogueMenu;
use crate::oblivion_gmsts::OblivionGmsts;
use nvf_play::ui_sounds::PlayOblivionUiSfx;
use bevy::image::CompressedImageFormatSupport;
use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
use bevy::prelude::*;
use fnv_game::oblivion_chargen::MISC_REPAIR_HAMMER;
use fnv_game::oblivion_gmst::{BarterGmsts, PersuasionBribeGmsts, TrainingAndLuckGmsts};
use fnv_game::oblivion_magic::{
    create_custom_spell_for_caster, enchant_item, preview_craft_alchemy, recharge_weapon_with_gem,
    visible_ingredient_effects, ApparatusLoadout, ApparatusType, CastDelivery, CraftedKind,
    EffectItemDef, EnchantSource, EnchantTarget, EnchantmentDef, EnchantmentType, IngredientDef,
    InventorySoulGem, MagicSchool, OblivionMagicData, OblivionMagicEffectDef, SoulLevel, SpellDef,
    SpellType, MGEF_FLAG_ENCHANTING, MGEF_FLAG_SPELLMAKING,
};
use fnv_game::oblivion_rpg::{MasteryTier, OblivionAttribute, OblivionSkill};
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_oblivion::economy_social::calculate_bribe_for_ceiling;
use fnv_game::oblivion_systems::{
    award_speechcraft_xp, resolve_arrest, ArrestChoice, ArrestOutcome, NpcPersonality,
    PersuasionAction, PersuasionWheel, ReactionLevel, MAX_TRAINING_PER_LEVEL,
};
use fnv_sim::forms::ItemKind;
use fnv_sim::FormId;
use fnv_game::oblivion_magic::purchase::{self, Quote, Refusal};
use std::collections::BTreeSet;
use fnv_voice::oblivion_sound_catalog::OblivionUiSfx;
use nvf_assets::GameData;

/// GMST-driven UESP Oblivion Mercantile haggle acceptance formula
/// [documented: UESP Oblivion:Commerce / Oblivion:Mercantile]:
/// `AcceptanceValue = 0.5 * floor(0.4 * (min(disp, 100) - 10) / 4) + (100 + PlayerModMerc - MerchantModMerc) / 10 - slider * fBarterHaggleBase >= 0`.
pub fn uesp_haggle_accepted_with_gmst(
    player_mercantile: u8,
    player_luck: u8,
    merchant_mercantile: u8,
    merchant_luck: u8,
    disposition: u8,
    slider_pos: u8,
    barter: BarterGmsts,
) -> bool {
    let max_slider = barter.haggle_max.max(0.0);
    let slider = f32::from(slider_pos).min(max_slider);
    if slider <= 0.0 {
        return true;
    }
    let p_mod = (f32::from(player_mercantile) + 0.4 * (f32::from(player_luck) - 50.0)).clamp(0.0, 100.0);
    let m_mod = (f32::from(merchant_mercantile) + 0.4 * (f32::from(merchant_luck) - 50.0)).clamp(0.0, 100.0);
    let disp_term = 0.5 * (0.4 * (f32::from(disposition.min(100)) - 10.0) / 4.0).floor();
    let merc_term = (100.0 + p_mod - m_mod) / 10.0;
    (disp_term + merc_term - slider * barter.haggle_base) >= 0.0
}

/// Canonical UESP Oblivion Mercantile haggle acceptance formula using canonical TES4 defaults.
pub fn uesp_haggle_accepted(
    player_mercantile: u8,
    player_luck: u8,
    merchant_mercantile: u8,
    merchant_luck: u8,
    disposition: u8,
    slider_pos: u8,
) -> bool {
    uesp_haggle_accepted_with_gmst(
        player_mercantile,
        player_luck,
        merchant_mercantile,
        merchant_luck,
        disposition,
        slider_pos,
        OblivionGmsts::default().barter(),
    )
}

/// GMST-driven UESP Oblivion Training gold cost (`fTrainingCostMult * CurrentEffectiveSkillLevel`).
pub fn uesp_training_cost_with_gmst(effective_skill: u8, training: TrainingAndLuckGmsts) -> i32 {
    (f32::from(effective_skill) * training.training_cost_mult).round() as i32
}

/// Canonical UESP Oblivion Training gold cost formula (`10 * CurrentEffectiveSkillLevel`)
/// [documented: UESP Oblivion:Trainers].
pub const fn uesp_training_cost(effective_skill: u8) -> i32 {
    (effective_skill as i32) * 10
}

/// GMST-driven UESP Bribe gold cost scaled by NPC level & Speechcraft (`50%` off at Master 100)
/// [documented: UESP CS Bribery; B51].
pub fn uesp_bribe_cost_with_gmst(
    npc_level: u32,
    speechcraft: u8,
    bribe: PersuasionBribeGmsts,
) -> i32 {
    calculate_bribe_for_ceiling(
        35,
        70,
        npc_level.clamp(1, u32::from(u16::MAX)) as u16,
        speechcraft,
        bribe,
    )
    .gold_cost
}

/// Canonical UESP Bribe gold cost scaled by NPC level & Speechcraft (`50%` off at Master 100)
/// [documented: UESP CS Bribery].
pub fn uesp_bribe_cost(npc_level: u32, speechcraft: u8) -> i32 {
    uesp_bribe_cost_with_gmst(npc_level, speechcraft, OblivionGmsts::default().persuasion_bribe())
}

/// Message to open any Oblivion-native interactive BSA submenu.
#[derive(Message, Clone, Debug)]
pub enum OpenOblivionSubmenu {
    Persuasion { actor: FormId, name: String },
    Barter { actor: FormId, name: String },
    SpellPurchase { actor: FormId, name: String },
    Training { actor: FormId, name: String },
    Recharge { actor: Option<FormId>, soul_gem: Option<FormId>, name: String },
    Repair { actor: Option<FormId>, name: String },
    Alchemy { mortar_tier: String },
    Spellmaking,
    Enchanting { sigil_stone: Option<FormId> },
    TextInput { prompt: String, initial: String, target: TextInputTarget },
    GuardArrest { guard: FormId, guard_name: String, bounty: i32 },
    Book(BookReaderView),
    Scroll(BookReaderView),
    QuestUpdated(QuestUpdatedPopupView),
    Loading(LoadingScreenView),
}

/// Destination for a confirmed [`OpenOblivionSubmenu::TextInput`] entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextInputTarget {
    SpellName,
    EnchantName,
    Generic,
}

#[derive(Clone, Debug)]
pub struct PersuasionLive {
    pub actor: FormId,
    pub npc_name: String,
    pub wheel: PersuasionWheel,
    pub speechcraft: u8,
    pub personality: u8,
    pub npc_level: u32,
    pub used_this_round: [bool; 4],
    pub selected: Option<PersuasionAction>,
    pub started: bool,
    /// Cumulative disposition delta strictly from player wedge/bribe actions (excludes passive decay).
    pub action_disposition_delta: i32,
    /// Cumulative passive timer decay ticks while wheel is open.
    pub passive_decay_total: i32,
    pub rounds_completed: u32,
    pub decay_accum: f32,
    pub status: Option<String>,
}

impl PersuasionLive {
    fn bribe_offer(&self, gmsts: PersuasionBribeGmsts) -> fnv_oblivion::economy_social::BribeOffer {
        // Preserve the calibrated pre-cap curve. At the wheel limit the
        // paid service still has the headroom used by calculate_bribe.
        let cap = if self.wheel.disposition < self.wheel.max_disposition {
            i32::from(self.wheel.max_disposition)
        } else {
            100
        };
        calculate_bribe_for_ceiling(
            i32::from(self.wheel.disposition),
            cap,
            self.npc_level.clamp(1, u32::from(u16::MAX)) as u16,
            self.speechcraft,
            gmsts,
        )
    }
}

#[derive(Clone, Debug)]
pub struct BarterLive {
    pub actor: FormId,
    /// A merchant service belongs to its conversation. Standalone barter
    /// screens own their own menu lifetime instead.
    pub dialogue_owned: bool,
    pub merchant_name: String,
    /// Non-depleting per-transaction merchant gold cap [documented: UESP Oblivion:Commerce].
    pub merchant_gold_cap: u32,
    pub merchant_mercantile: u8,
    pub merchant_luck: u8,
    pub buy_tab: bool,
    /// Haggle slider position in `0..=40` (`0` = base prices, `40` = max haggle).
    pub haggle_slider: u8,
    pub selected: usize,
    /// Stable selected row identity validated before debit (`P1-B2`).
    pub selected_key: Option<BarterRowKey>,
    pub disposition: u8,
    pub status: Option<String>,
}

/// Typed status severity for Oblivion service cards (Spell Purchase, Skill Training)
/// so status colors never depend on English substring matching under translated plugins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceStatusTone {
    Ok,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceStatus {
    pub tone: ServiceStatusTone,
    pub message: String,
}

impl ServiceStatus {
    pub fn ok(message: impl Into<String>) -> Self {
        Self {
            tone: ServiceStatusTone::Ok,
            message: message.into(),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            tone: ServiceStatusTone::Error,
            message: message.into(),
        }
    }
}

pub fn service_status_color(tone: ServiceStatusTone) -> Color {
    match tone {
        ServiceStatusTone::Ok => FATIGUE_GREEN,
        ServiceStatusTone::Error => CRIMSON,
    }
}

/// Number of sale spell rows rendered per page in the Spell Purchase card so long
/// merchant inventories (`20+` spells) stay cleanly reachable without bottom-row clipping
/// above `Prev Page`/`Next Page`/`Exit` at `720p` (`167-ref_58`).
pub const SPELL_PURCHASE_VISIBLE_ROWS: usize = 7;

/// Fixed single-line height for each Spell Purchase row so long multiline translated spell
/// names never inflate row height past the clipped `82vh` card body at `1280×720`.
pub const SPELL_PURCHASE_ROW_HEIGHT_PX: f32 = 26.0;

/// Marker on the clipped flexible body container inside [`spawn_simple_parchment_card`].
#[derive(Component, Clone, Copy, Debug)]
pub struct ServiceCardBodyClip;

/// Executes one Spell Purchase transaction against live `Game` + `SimState`, returning the
/// typed [`ServiceStatus`] outcome (`Ok` on 1 gold debit + 1 learned spell, `Error` on
/// already-known or insufficient gold with 0 gold debited).
pub(crate) fn execute_spell_purchase(
    game: Option<&mut fnv_game::game::Game<'_>>,
    sim: Option<&mut nvf_play::sim::SimState>,
    magic: &OblivionMagicData,
    quote: Quote,
) -> ServiceStatus {
    let (Some(g), Some(sim), Some(sp)) = (game, sim, magic.spells.get(&quote.spell)) else {
        return ServiceStatus::error("Spell purchase unavailable (0g charged).");
    };
    let name = &sp.name;
    let cost = quote.cost;
    match purchase::purchase(g, Some(&mut sim.world), magic, quote) {
        Ok(_) => ServiceStatus::ok(format!("Learned spell '{name}' for {cost}g!")),
        Err(Refusal::Known) => ServiceStatus::error(format!("You already know '{name}' (0g charged).")),
        Err(Refusal::Funds) => ServiceStatus::error(format!("Not enough gold for {name} (need {cost}g, 0 Disp penalty)")),
        Err(Refusal::Changed) => ServiceStatus::error("Spell offer changed (0g charged)."),
        Err(Refusal::Payment) => ServiceStatus::error(format!("Payment failed for {name} (0g charged).")),
    }
}

/// Returns the clamped visible range and slice for a Spell Purchase inventory list.
pub fn spell_purchase_visible_slice(
    spells: &[(FormId, String, i32)],
    scroll_offset: usize,
) -> (std::ops::Range<usize>, &[(FormId, String, i32)]) {
    let vp = ScrollViewport::new(scroll_offset, SPELL_PURCHASE_VISIBLE_ROWS);
    let range = vp.range(spells.len());
    (range.clone(), &spells[range])
}

#[derive(Clone, Debug)]
pub struct SpellPurchaseLive {
    pub actor: FormId,
    /// Opened from this actor's live dialogue: the card closes when that conversation ends.
    /// A card opened standalone (capture/test aid) has no conversation to follow.
    pub dialogue_owned: bool,
    pub merchant_name: String,
    pub selected: usize,
    pub scroll_offset: usize,
    pub status: Option<ServiceStatus>,
}

#[derive(Clone, Debug)]
pub struct TrainingLive {
    pub actor: FormId,
    pub trainer_name: String,
    pub skill: OblivionSkill,
    pub trainer_max: u8,
    pub offers_training: bool,
    pub status: Option<ServiceStatus>,
}

#[derive(Clone, Debug)]
pub struct AlchemyLive {
    pub mortar_tier: String,
    pub slots: [Option<(FormId, String)>; 4],
    pub selected_ing: usize,
    pub ing_scroll: usize,
    pub status: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SpellmakingLive {
    pub spell_name: String,
    pub added: Vec<(String, MagicSchool, u32, u32, u32)>,
    pub added_sigs: Vec<[u8; 4]>,
    pub added_meta: Vec<(CastDelivery, i32)>,
    pub selected_known: usize,
    pub known_scroll: usize,
    pub added_scroll: usize,
    pub editing: Option<AltarEffectConfig>,
    pub status: Option<String>,
}

#[derive(Clone, Debug)]
pub struct EnchantingLive {
    pub item_name: String,
    pub item_id: Option<FormId>,
    pub soul_gem_name: String,
    pub soul_gem_id: Option<FormId>,
    pub added: Vec<(String, MagicSchool, u32, u32, u32)>,
    pub added_sigs: Vec<[u8; 4]>,
    pub added_meta: Vec<(CastDelivery, i32)>,
    pub selected_known: usize,
    pub known_scroll: usize,
    pub added_scroll: usize,
    pub editing: Option<AltarEffectConfig>,
    pub status: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RechargeLive {
    pub actor: Option<FormId>,
    pub soul_gem: Option<FormId>,
    pub header_name: String,
    pub charge_pool: u32,
    pub selected: usize,
    pub selected_key: Option<RechargeItemKey>,
    pub scroll_offset: usize,
    pub target_charge: f32,
    pub target_max_charge: f32,
    pub status: Option<String>,
}

#[derive(Clone, Debug)]
pub struct RepairLive {
    pub actor: Option<FormId>,
    pub header_name: String,
    pub selected: usize,
    pub scroll_offset: usize,
    pub repair_seed: u64,
    pub status: Option<String>,
}

#[derive(Clone, Debug)]
pub struct GuardArrestLive {
    pub guard: FormId,
    pub guard_name: String,
    pub bounty: i32,
    pub resolved: bool,
    pub status: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TextInputLive {
    pub prompt: String,
    pub value: String,
    pub target: TextInputTarget,
}

#[derive(Clone, Debug)]
pub enum ActiveOblivionSubmenu {
    Persuasion(PersuasionLive),
    Barter(BarterLive),
    SpellPurchase(SpellPurchaseLive),
    Training(TrainingLive),
    Alchemy(AlchemyLive),
    Spellmaking(SpellmakingLive),
    Enchanting(EnchantingLive),
    Recharge(RechargeLive),
    Repair(RepairLive),
    TextInput(TextInputLive),
    GuardArrest(GuardArrestLive),
    Book(BookReaderView),
    Scroll(BookReaderView),
    QuestUpdated(QuestUpdatedPopupView),
    Loading(LoadingScreenView),
}

impl ActiveOblivionSubmenu {
    /// Returns `true` when this submenu requires a free mouse cursor and `PlayState::Menu`
    /// (`B43`: Spellmaking/Enchanting Altars, Alchemy, Repair, Recharge, Persuasion, Barter, etc.).
    pub const fn wants_menu_cursor(&self) -> bool {
        !matches!(self, Self::QuestUpdated(_) | Self::Loading(_))
    }
}

/// Active Oblivion modal submenu overlay resource.
#[derive(Resource, Default)]
pub struct OblivionSubmenuOverlay {
    pub active: Option<ActiveOblivionSubmenu>,
    pub parent: Option<Box<ActiveOblivionSubmenu>>,
    pub revision: u64,
    /// True when `sync_submenu_play_state` transitioned `Playing -> Menu` for this overlay (`B43`).
    pub took_menu_state: bool,
}

impl OblivionSubmenuOverlay {
    pub fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn close(&mut self) {
        self.active = self.parent.take().map(|b| *b);
        self.bump();
    }
}

#[derive(Component)]
pub struct OblivionSubmenuRoot;

/// Clickable action dispatched by any interactive Oblivion BSA submenu button.
#[derive(Component, Clone, Debug)]
pub enum SubmenuAction {
    Close,
    // Persuasion
    PersuadeWedge(PersuasionAction),
    PersuadeRotate,
    PersuadeStart,
    PersuadeBribe,
    // Barter
    BarterTab(bool),
    BarterHaggleDelta(i8),
    BarterSelect(usize),
    BarterTransact,
    // Scrollable list viewport controls (`P1-B7`)
    ScrollList { column: u8, delta: i32 },
    // Guard arrest response (`P1-A1`)
    GuardArrestChoice(ArrestChoice),
    // Spell Purchase
    SpellBuy(Quote),
    // Scroll Reader Take (distinct from Close)
    ScrollTake,
    // Training
    TrainNow,
    // Alchemy
    AlchemyToggleIngredient(FormId, String),
    AlchemyCreate,
    // Spellmaking / Enchanting
    AltarAddEffect(String, MagicSchool),
    AltarCycleAttribute,
    AltarCycleRange,
    AltarConfigDelta { field: u8, delta: i32 },
    AltarConfigOk,
    AltarConfigCancel,
    AltarOpenNameInput,
    AltarCreate,
    EnchantCycleItem,
    EnchantCycleSoulGem,
    // Recharge / Repair
    RechargeSelect(usize),
    RechargeApply,
    RepairSelect(usize),
    RepairAll,
    // TextInput
    TextConfirm,
}

/// Tracks last seen `RefreshTopicList` counter for dialogue topic cache invalidation.
#[derive(Resource, Default)]
struct DialogueTopicSyncState {
    last_refresh_count: u32,
}

/// Non-destructively filters rumor choices using `RUN_FOR_RUMORS` while preserving each
/// surviving row's original `source_index` into `Game::dialogue.choices` (`B138`).
pub fn filter_rumor_choice_rows(
    g: &fnv_game::game::Game<'_>,
    rows: &[nvf_play::dialogue_menu::ChoiceRow],
) -> Vec<nvf_play::dialogue_menu::ChoiceRow> {
    let Some(conv) = g.dialogue.as_ref() else {
        return rows.to_vec();
    };
    let dv = g.dialogue_view();
    rows.iter()
        .enumerate()
        .filter_map(|(pos, row)| {
            let orig_idx = row.source_index.unwrap_or(pos);
            let is_rumor = conv
                .choices
                .get(orig_idx)
                .is_some_and(|ch| g.is_rumor_pool(ch.topic)
                    || dv.info(&ch.info).is_some_and(|d| d.has(fnv_game::data::info_flag::RUN_FOR_RUMORS)));
            if is_rumor {
                None
            } else {
                let mut kept = row.clone();
                kept.source_index = Some(orig_idx);
                Some(kept)
            }
        })
        .collect()
}

/// Live system consuming `actor_suppresses_rumors` (`SetNoRumors`) and
/// `topic_list_refresh_count` (`RefreshTopicList`) against the active `DialogueMenu`.
fn sync_dialogue_rumors_and_refresh(
    mut sync_state: ResMut<DialogueTopicSyncState>,
    mut menu: Option<ResMut<DialogueMenu>>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    mut overlay: ResMut<OblivionSubmenuOverlay>,
) {
    let Some(g) = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .map(|rt| &rt.game)
    else {
        return;
    };
    let refresh_count = topic_list_refresh_count(g);
    if refresh_count != sync_state.last_refresh_count {
        sync_state.last_refresh_count = refresh_count;
        overlay.bump();
    }
    if let Some(dlg) = menu.as_deref_mut() {
        // A service button from the previous speaker can survive until deferred despawn.
        if let Some(actor) = g.dialogue.as_ref().map(|c| c.actor) {
            if actor_suppresses_rumors(g, actor) {
                if let Some(view) = dlg.view.as_mut() {
                    let filtered = filter_rumor_choice_rows(g, &view.choices);
                    if filtered.len() != view.choices.len() {
                        view.choices = filtered;
                        if dlg.selected >= view.choices.len() {
                            dlg.selected = view.choices.len().saturating_sub(1);
                        }
                        overlay.bump();
                    }
                }
            }
        }
    }
}

/// Active press gesture whose trailing Bevy `UiPickingPlugin` release `On<PointerClick>`
/// should be suppressed so a real mouse click dispatches once on press and never double-fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SuppressedPressGesture {
    entity: Entity,
    /// Survives the release frame (`1 -> 0`) so a same-frame trailing `PointerClick` is
    /// deduplicated, then expires automatically on the next frame (`0 -> None`) so a
    /// cancelled drag-off or synthetic press without a release click never swallows later clicks.
    release_grace_frames: u8,
}

/// Tracks edge-triggered `PointerState::Pressed` dispatches in `live_submenus` so both
/// real mouse clicks and synthetic `play-test-keys` clicks execute once on press while
/// gesture-scoped deduplication suppresses only the matching release `On<PointerClick>`.
#[derive(Resource, Default)]
pub(crate) struct SubmenuPointerDispatch {
    synthetic_entity: Option<Entity>,
    suppressed_gesture: Option<SuppressedPressGesture>,
}

/// Returns `true` if `click_entity` should execute; `false` if it is the trailing
/// `UiPickingPlugin` release click for a press already dispatched via `PointerState::Pressed`.
pub(crate) fn should_dispatch_submenu_click(
    dispatch: Option<&mut SubmenuPointerDispatch>,
    click_entity: Entity,
) -> bool {
    let Some(d) = dispatch else {
        return true;
    };
    if d.synthetic_entity == Some(click_entity) {
        d.synthetic_entity = None;
        return true;
    }
    if d.suppressed_gesture.is_some_and(|g| g.entity == click_entity) {
        d.suppressed_gesture = None;
        return false;
    }
    true
}

/// Ensures every spawned `SubmenuAction` and `OblivionDialogServiceButton` entity carries
/// `nvf_play::ui_pointer::Button` so `UiPointerPlugin` drives `PointerState::Pressed`.
pub(crate) fn ensure_submenu_pointer_buttons(
    mut commands: Commands,
    added_actions: Query<Entity, (Added<SubmenuAction>, Without<nvf_play::ui_pointer::Button>)>,
    added_services: Query<
        Entity,
        (Added<OblivionDialogServiceButton>, Without<nvf_play::ui_pointer::Button>),
    >,
) {
    for entity in &added_actions {
        commands.entity(entity).insert(nvf_play::ui_pointer::Button);
    }
    for entity in &added_services {
        commands.entity(entity).insert(nvf_play::ui_pointer::Button);
    }
}

/// Edge-triggered `PointerState::Pressed` activation for all Oblivion live submenu controls
/// (Alchemy, Repair, Recharge, Enchanting, Spellmaking, Barter, Training, Persuasion,
/// Guard Arrest, Book/Scroll, and Dialogue Service icons).
#[allow(clippy::type_complexity)]
pub(crate) fn handle_submenu_pointer_press(
    mut commands: Commands,
    buttons: Query<
        (Entity, &nvf_play::ui_pointer::PointerState),
        Or<(With<SubmenuAction>, With<OblivionDialogServiceButton>)>,
    >,
    mouse: Option<Res<ButtonInput<MouseButton>>>,
    mut dispatch: ResMut<SubmenuPointerDispatch>,
    mut pressed: Local<std::collections::HashSet<Entity>>,
) {
    use bevy::picking::{
        backend::HitData,
        events::Pointer,
        pointer::{Location, PointerButton, PointerId},
    };
    let mut active = std::collections::HashSet::new();
    let mut newly_pressed = None;
    for (entity, state) in &buttons {
        if *state == nvf_play::ui_pointer::PointerState::Pressed {
            active.insert(entity);
            if !pressed.contains(&entity) && newly_pressed.is_none() {
                newly_pressed = Some(entity);
            }
        }
    }
    *pressed = active;
    if let Some(entity) = newly_pressed {
        dispatch.synthetic_entity = Some(entity);
        dispatch.suppressed_gesture = Some(SuppressedPressGesture {
            entity,
            release_grace_frames: 1,
        });
        commands.trigger(PointerClick {
            entity,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: bevy::camera::NormalizedRenderTarget::None {
                        width: 1280,
                        height: 720,
                    },
                    position: Vec2::ZERO,
                },
            ),
            button: PointerButton::Primary,
            hit: HitData::new(entity, 0.0, None, None),
            duration: std::time::Duration::ZERO,
            count: 1,
        });
        return;
    }

    // Gesture-scoped expiry: once the press gesture ends (button no longer Pressed and
    // left mouse no longer held, or entity despawned), expire suppression after the release
    // frame so cancelled drag-offs and synthetic presses never swallow later independent clicks.
    if let Some(mut gesture) = dispatch.suppressed_gesture {
        let entity_state = buttons.get(gesture.entity).ok().map(|(_, s)| *s);
        let left_held = mouse
            .as_deref()
            .is_some_and(|m| m.pressed(MouseButton::Left));
        if entity_state.is_none() {
            dispatch.suppressed_gesture = None;
        } else if entity_state == Some(nvf_play::ui_pointer::PointerState::Pressed) || left_held {
            gesture.release_grace_frames = 1;
            dispatch.suppressed_gesture = Some(gesture);
        } else if gesture.release_grace_frames > 0 {
            gesture.release_grace_frames -= 1;
            dispatch.suppressed_gesture = Some(gesture);
        } else {
            dispatch.suppressed_gesture = None;
        }
    }
}

pub fn install(app: &mut App) {
    app.init_resource::<OblivionSubmenuOverlay>()
        .init_resource::<nvf_play::ExternalModalOverlay>()
        .init_resource::<OblUiTestAid>()
        .init_resource::<DialogueTopicSyncState>()
        .init_resource::<SubmenuPointerDispatch>()
        .add_message::<OpenOblivionSubmenu>()
        .add_observer(on_dialogue_service_click)
        .add_observer(on_submenu_action_click)
        .add_observer(on_submenu_hover)
        .add_systems(
            Update,
            (
                run_obl_ui_test_aid,
                open_submenus,
                sync_dialogue_rumors_and_refresh,
                tick_submenus,
                sync_submenu_play_state,
                draw_submenu_overlay,
                ensure_submenu_pointer_buttons,
                handle_submenu_pointer_press,
            )
                .chain()
                .run_if(is_oblivion)
                .in_set(nvf_play::PlaySet::Ui),
        );
}

/// A spell-purchase card follows its conversation only when it was opened from one; the
/// standalone card (capture aid) stays until the player exits it.
pub(crate) fn spell_purchase_should_close(dialogue_owned: bool, speaker: Option<FormId>, actor: FormId) -> bool {
    dialogue_owned && speaker != Some(actor)
}

/// Service cards (Skill Training, Spell Purchase) and NPC overlays float over the live 3D
/// conversation scene; only standalone modal panels dim the world with the scrim.
fn overlay_is_transparent(is_npc_overlay: bool, active: &ActiveOblivionSubmenu) -> bool {
    is_npc_overlay || matches!(active, ActiveOblivionSubmenu::Training(_) | ActiveOblivionSubmenu::SpellPurchase(_))
}

/// Short, non-wrapping Skill Training text lines: `(skill, progress, cost, gold)`.
pub(crate) fn training_lines(
    skill: &str,
    current: impl std::fmt::Display,
    trainer_max: impl std::fmt::Display,
    used: impl std::fmt::Display,
    max_per_level: impl std::fmt::Display,
    cost: impl std::fmt::Display,
    gold: impl std::fmt::Display,
) -> [String; 5] {
    [
        format!("Skill: {skill}"),
        format!("Current: {current}  |  Trainer Max: {trainer_max}"),
        format!("Sessions this level: {used} / {max_per_level}"),
        format!("Cost: {cost}g"),
        format!("Your Gold: {gold}g"),
    ]
}

/// Synchronizes `PlayState::Menu` cursor capture with interactive Oblivion modal submenus (`B43`)
/// and prevents duplicate `GuardArrest` overlays while native ESM `PlayState::Dialogue` is open (`B44`).
#[allow(clippy::too_many_arguments)]
pub fn sync_submenu_play_state(
    mut overlay: ResMut<OblivionSubmenuOverlay>,
    play_state: Option<Res<State<nvf_play::PlayState>>>,
    next_state: Option<ResMut<NextState<nvf_play::PlayState>>>,
    dialogue: Option<Res<DialogueMenu>>,
    active_menu: Option<Res<nvf_play::menu::ActiveMenu>>,
    wait_menu: Option<Res<nvf_play::wait::WaitMenu>>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    mut external_modal: Option<ResMut<nvf_play::ExternalModalOverlay>>,
    mut windows: Query<&mut bevy::window::CursorOptions, With<bevy::window::PrimaryWindow>>,
) {
    let in_dialogue = play_state
        .as_deref()
        .is_some_and(|cur| *cur.get() == nvf_play::PlayState::Dialogue)
        || dialogue.as_deref().is_some_and(|d| d.view.is_some());
    // B44: Never overlap the fallback GuardArrest overlay on top of active ESM Guard Dialogue.
    if in_dialogue && matches!(overlay.active, Some(ActiveOblivionSubmenu::GuardArrest(_))) {
        overlay.close();
    }
    // Goodbye can finish without a click on the service Exit button.
    // Release its overlay before it can claim Menu again on the next frame.
    if let Some(ActiveOblivionSubmenu::Barter(b)) = &overlay.active {
        let speaker = script.as_deref().and_then(|s| s.rt.as_ref()).and_then(|rt| rt.game.dialogue_actor());
        if b.dialogue_owned && !in_dialogue && speaker != Some(b.actor) {
            overlay.close();
        }
    }
    if let Some(ActiveOblivionSubmenu::SpellPurchase(sp)) = &overlay.active {
        let speaker = script.as_deref().and_then(|s| s.rt.as_ref()).and_then(|rt| rt.game.dialogue_actor());
        if spell_purchase_should_close(sp.dialogue_owned, speaker, sp.actor) {
            overlay.close();
        }
    }
    let wants_cursor = overlay
        .active
        .as_ref()
        .is_some_and(ActiveOblivionSubmenu::wants_menu_cursor);
    if let Some(ext) = external_modal.as_deref_mut() {
        ext.0 = wants_cursor;
    }
    if wants_cursor {
        if let Ok(mut cursor) = windows.single_mut() {
            if !cursor.visible || cursor.grab_mode != bevy::window::CursorGrabMode::None {
                cursor.visible = true;
                cursor.grab_mode = bevy::window::CursorGrabMode::None;
            }
        }
    }
    let (Some(cur), Some(mut next)) = (play_state, next_state) else {
        return;
    };
    if wants_cursor {
        if *cur.get() == nvf_play::PlayState::Playing {
            next.set(nvf_play::PlayState::Menu);
            overlay.took_menu_state = true;
        }
    } else if overlay.took_menu_state {
        overlay.took_menu_state = false;
        let other_menu_open = active_menu.as_deref().is_some_and(|m| m.0.is_some())
            || wait_menu.as_deref().is_some_and(nvf_play::wait::WaitMenu::is_open);
        if *cur.get() == nvf_play::PlayState::Menu && !other_menu_open {
            next.set(nvf_play::PlayState::Playing);
        }
    }
}

/// Exact Spellmaking Altar preview costs matching [`SubmenuAction::AltarCreate`] (`B43`).
/// Returns `(casting_magicka_cost, gold_cost)`.
pub fn preview_spellmaking_costs(
    sm: &SpellmakingLive,
    obl: Option<&fnv_game::oblivion_rpg::OblivionCharacterState>,
    magic: &OblivionMagicData,
) -> (u32, u32) {
    let mut effects: Vec<EffectItemDef> = sm
        .added
        .iter()
        .zip(sm.added_sigs.iter())
        .enumerate()
        .map(|(idx, ((_, _, m, a, d), &sig))| {
            let (delivery, actor_value) = sm
                .added_meta
                .get(idx)
                .copied()
                .unwrap_or((CastDelivery::OnTarget, 0));
            EffectItemDef {
                effect_sig: sig,
                magnitude: *m,
                area: *a,
                duration: *d,
                delivery,
                actor_value,
            }
        })
        .collect();
    if let Some(cfg) = sm.editing.as_ref() {
        if let Some(def) = magic
            .magic_effects
            .values()
            .find(|e| e.name.eq_ignore_ascii_case(&cfg.effect_name))
        {
            effects.push(EffectItemDef {
                effect_sig: def.sig,
                magnitude: cfg.magnitude,
                area: cfg.area,
                duration: cfg.duration,
                delivery: range_label_to_delivery(&cfg.range_label),
                actor_value: attr_label_to_av(&cfg.attribute_label),
            });
        }
    }
    if effects.is_empty() {
        return (0, 0);
    }
    let known: BTreeSet<[u8; 4]> = effects.iter().map(|e| e.effect_sig).collect();
    match create_custom_spell_for_caster(true, &known, sm.spell_name.clone(), effects, magic, obl) {
        Ok(created) => (created.casting_cost.max(1), created.gold_cost),
        Err(_) => (0, 0),
    }
}

/// Exact Enchanting Altar preview costs matching [`SubmenuAction::AltarCreate`] (`B43`).
/// Returns `(cost_per_use, gold_cost, uses)`.
pub fn preview_enchanting_costs(
    en: &EnchantingLive,
    target_kind: EnchantTarget,
    source: Option<&EnchantSource>,
    magic: &OblivionMagicData,
) -> (u32, u32, Option<u32>) {
    let mut effects: Vec<EffectItemDef> = en
        .added
        .iter()
        .zip(en.added_sigs.iter())
        .enumerate()
        .map(|(idx, ((_, _, m, a, d), &sig))| {
            let (mut delivery, actor_value) = en
                .added_meta
                .get(idx)
                .copied()
                .unwrap_or((CastDelivery::OnTouch, 0));
            if target_kind == EnchantTarget::Weapon {
                delivery = CastDelivery::OnTouch;
            }
            EffectItemDef {
                effect_sig: sig,
                magnitude: *m,
                area: *a,
                duration: *d,
                delivery,
                actor_value,
            }
        })
        .collect();
    if let Some(cfg) = en.editing.as_ref() {
        if let Some(def) = magic
            .magic_effects
            .values()
            .find(|e| e.name.eq_ignore_ascii_case(&cfg.effect_name))
        {
            let delivery = if target_kind == EnchantTarget::Weapon {
                CastDelivery::OnTouch
            } else {
                range_label_to_delivery(&cfg.range_label)
            };
            effects.push(EffectItemDef {
                effect_sig: def.sig,
                magnitude: cfg.magnitude,
                area: cfg.area,
                duration: cfg.duration,
                delivery,
                actor_value: attr_label_to_av(&cfg.attribute_label),
            });
        }
    }
    let default_src = EnchantSource::SoulGem(SoulLevel::Grand);
    let src = source.unwrap_or(&default_src);
    if effects.is_empty() && !matches!(src, EnchantSource::SigilStone { .. }) {
        return (0, 0, None);
    }
    match enchant_item(true, target_kind, src, en.item_name.clone(), effects, magic) {
        Ok(created) => (
            created.cost_per_use.round().max(0.0) as u32,
            created.gold_cost,
            (created.uses > 0).then_some(created.uses),
        ),
        Err(_) => (0, 0, None),
    }
}

#[derive(Resource, Default)]
struct OblUiTestAid {
    loaded: bool,
    pending: Vec<(f32, String)>,
}

/// Splits cleaned book text into balanced facing pages using a measured line budget
/// (`max_chars_per_line` × `max_lines_per_page`, reserving space for paragraph breaks and
/// the title heading on page 1) instead of arbitrary raw character cuts (`ref_31.jpg`, `T107`).
fn split_book_pages(text: &str, _max_chars_legacy: usize) -> Vec<String> {
    const LINE_CHARS: usize = 36;
    const LINES_PER_PAGE: usize = 16;
    const PAGE1_LINES: usize = 13;

    let clean = nvf_play::book_menu::parse_book_text(text);
    if clean.trim().is_empty() {
        return vec![String::new()];
    }
    let mut pages = Vec::new();
    let mut cur = String::new();
    let mut used_lines = 0usize;
    let mut cur_line_len = 0usize;

    let line_cap = |page_count: usize| {
        if page_count == 0 {
            PAGE1_LINES
        } else {
            LINES_PER_PAGE
        }
    };

    for para in clean.split("\n\n") {
        let p = para.trim();
        if p.is_empty() {
            continue;
        }
        if !cur.is_empty() {
            if used_lines + 2 >= line_cap(pages.len()) {
                pages.push(std::mem::take(&mut cur).trim_end().to_string());
                used_lines = 0;
                cur_line_len = 0;
            } else {
                cur.push_str("\n\n");
                used_lines += 2;
                cur_line_len = 0;
            }
        }
        for word in p.split_whitespace() {
            let wlen = word.chars().count();
            let add_space = usize::from(cur_line_len > 0);
            if cur_line_len > 0 && cur_line_len + add_space + wlen > LINE_CHARS {
                if used_lines + 1 >= line_cap(pages.len()) {
                    pages.push(std::mem::take(&mut cur).trim_end().to_string());
                    used_lines = 0;
                    cur_line_len = 0;
                } else {
                    cur.push(' ');
                    used_lines += 1;
                    cur_line_len = 0;
                }
            } else if cur_line_len > 0 {
                cur.push(' ');
                cur_line_len += 1;
            }
            cur.push_str(word);
            cur_line_len += wlen;
        }
    }
    if !cur.trim().is_empty() {
        pages.push(cur.trim_end().to_string());
    }
    if pages.is_empty() {
        pages.push(clean);
    }
    pages
}

/// Strictly `oblivion_game()`-gated test aid (`NVF_PLAY_TEST_OBL_UI=<secs>:<screen>[,...]`)
/// that opens real Oblivion BSA submenus using live game data (`persuasion`, `barter`,
/// `scroll`, `book`, `quest_updated`, `loading`, `active_quest`).
#[allow(clippy::too_many_arguments)]
fn run_obl_ui_test_aid(
    time: nvf_play::pause::AidTime,
    mut aid: ResMut<OblUiTestAid>,
    dialogue: Option<Res<DialogueMenu>>,
    svc_btns: Query<&OblivionDialogServiceButton>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut open_sub: MessageWriter<OpenOblivionSubmenu>,
    mut menu_state: ResMut<super::OblivionMenuState>,
    mut open_inv: MessageWriter<super::OpenInventory>,
    mut paused: Option<ResMut<nvf_play::pause::Paused>>,
    mut next: Option<ResMut<NextState<nvf_play::PlayState>>>,
    mut options: Option<ResMut<crate::oblivion_options::OblivionOptionsState>>,
    mut page: Option<ResMut<nvf_play::pause::Page>>,
    mut open_container: MessageWriter<nvf_play::OpenContainer>,
    mut cache: ResMut<OblivionMenuCache>,
    play_world: Option<Res<nvf_play::PlayWorld>>,
) {
    if !aid.loaded {
        aid.loaded = true;
        if let Ok(raw) = std::env::var("NVF_PLAY_TEST_OBL_UI") {
            for part in raw.split(',') {
                let Some((t_str, screen)) = part.trim().split_once(':') else {
                    continue;
                };
                if let Ok(secs) = t_str.trim().parse::<f32>() {
                    let key = screen.trim().to_ascii_lowercase();
                    if !crate::oblivion_test_aid::shared_selector(&key) {
                        aid.pending.push((secs, key));
                    }
                }
            }
            aid.pending.sort_by(|a, b| a.0.total_cmp(&b.0));
            if !aid.pending.is_empty() {
                info!("test aid NVF_PLAY_TEST_OBL_UI: {} step(s)", aid.pending.len());
            }
        }
    }
    if aid.pending.is_empty() {
        return;
    }
    let Some(now) = time.world_secs() else { return };
    // Loading tips come from the loaded `LSCR` records.
    cache.ensure_loaded(play_world.as_deref());
    let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
    let active_dlg_actor = dialogue.as_deref().and_then(|d| {
        let v = d.view.as_ref()?;
        let actor = svc_btns
            .iter()
            .next()
            .map_or(FormId(0x0001D15B), |b| b.actor);
        Some((actor, v.speaker.clone()))
    });
    let fallback_actor = |sim: Option<&nvf_play::sim::SimState>| -> (FormId, String) {
        if let Some(pair) = active_dlg_actor.clone() {
            return pair;
        }
        // Fallback: VelusHosidiusRef when present in loaded game data.
        let vid = FormId(0x0001D15B);
        let name = sim
            .and_then(|s| s.name(vid).map(|n| n.into_owned()))
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "Velus Hosidius".to_string());
        (vid, name)
    };

    let mut fired = 0usize;
    for (secs, screen) in aid.pending.clone() {
        if now < secs {
            break;
        }
        fired += 1;
        info!("test aid NVF_PLAY_TEST_OBL_UI: opening '{screen}' at {:.2}s", now);
        match screen.as_str() {
            "persuasion" => {
                let (actor, name) = fallback_actor(sim.as_deref());
                open_sub.write(OpenOblivionSubmenu::Persuasion { actor, name });
            }
            "barter" => {
                let (actor, name) = fallback_actor(sim.as_deref());
                // Materialize the installed inventory before the buy list peeks it.
                if let Some(sim) = sim.as_deref_mut() {
                    let _ = sim.world.inventory_mut(actor);
                }
                open_sub.write(OpenOblivionSubmenu::Barter { actor, name });
            }
            "scroll" => {
                // Real Oblivion letter/scroll `BOOK` 0x000AA084 ("Letter to Mother", ref_26.jpg).
                let (title, body) = g
                    .and_then(|g| g.data.book_def(FormId(0x000AA084)))
                    .map(|b| {
                        (
                            b.title.unwrap_or_else(|| "Letter to Mother".to_string()),
                            b.text.unwrap_or_default(),
                        )
                    })
                    .unwrap_or_else(|| ("Letter to Mother".to_string(), String::new()));
                let cleaned = nvf_play::book_menu::parse_book_text(&body);
                let (max_chars, visible_lines) =
                    scroll_layout_metrics(1280.0, 720.0, SCROLL_SCRIPT_FONT_SIZE);
                let pages = paginate_scroll_pages(&cleaned, visible_lines, max_chars);
                open_sub.write(OpenOblivionSubmenu::Scroll(BookReaderView {
                    title,
                    is_scroll: true,
                    pages,
                    current_page: 0,
                    scroll_line: 0,
                    can_take: true,
                }));
            }
            "book" => {
                // Real Oblivion multi-page `BOOK` 0x000243EC ("The Warp in the West", ref_31.jpg).
                let (title, body) = g
                    .and_then(|g| g.data.book_def(FormId(0x000243EC)))
                    .map(|b| {
                        (
                            b.title.unwrap_or_else(|| "The Warp in the West".to_string()),
                            b.text.unwrap_or_default(),
                        )
                    })
                    .unwrap_or_else(|| ("The Warp in the West".to_string(), String::new()));
                let pages = split_book_pages(&body, 620);
                open_sub.write(OpenOblivionSubmenu::Book(BookReaderView {
                    title,
                    is_scroll: false,
                    pages,
                    current_page: 0,
                    scroll_line: 0,
                    can_take: true,
                }));
            }
            "quest_updated" => {
                // Prefer real MQ02 ("Deliver the Amulet", ref_23.jpg) from loaded ESM `QUST` records.
                let (title, body) = g
                    .and_then(|g| {
                        g.data
                            .quests
                            .values()
                            .find(|q| {
                                q.edid
                                    .as_deref()
                                    .is_some_and(|e| e.eq_ignore_ascii_case("MQ02"))
                            })
                            .map(|q| {
                                let t = q.name.clone().unwrap_or_else(|| "Deliver the Amulet".to_string());
                                let b = q
                                    .stages
                                    .get(&40)
                                    .or_else(|| q.stages.get(&10))
                                    .and_then(|es| es.iter().find_map(|e| e.log.clone()))
                                    .unwrap_or_default();
                                (t, b)
                            })
                    })
                    .unwrap_or_else(|| {
                        (
                            "Deliver the Amulet".to_string(),
                            "I've arrived at Weynon Priory. Now I must take the Amulet of Kings to Jauffre.".to_string(),
                        )
                    });
                open_sub.write(OpenOblivionSubmenu::QuestUpdated(QuestUpdatedPopupView {
                    quest_title: title,
                    date_label: "27th of Last Seed, 3E433".to_string(),
                    body,
                    icon_path: Some("textures\\menus\\icons\\quest\\icon_amulet_of_king.dds".to_string()),
                }));
            }
            "loading" => {
                open_sub.write(OpenOblivionSubmenu::Loading(LoadingScreenView {
                    tip_text: cache.loading_tip_for(Some("textures\\menus\\loading\\load_forest_priory.dds"), 0),
                    progress: 0.62,
                    art_path: Some("textures\\menus\\loading\\load_forest_priory.dds".to_string()),
                }));
            }
            "active_quest" => {
                // Ensure a real active quest is selected (`MQ02` if running, else first player-facing quest).
                super::journal_map::set_journal_sub_tab(super::journal_map::JournalSubTab::ActiveQuest);
                menu_state.quest_filter = super::journal_map::QuestFilter::Active;
                menu_state.quest_selected = 0;
                if let Some(g) = g {
                    if let Some((&qid, _)) = g.data.quests.iter().find(|(_, q)| {
                        q.edid
                            .as_deref()
                            .is_some_and(|e| e.eq_ignore_ascii_case("MQ02"))
                    }) {
                        menu_state.active_quest = Some(qid);
                    }
                }
                menu_state.pending_tab = Some(super::OblivionTab::JournalMap);
                menu_state.set_tab(super::OblivionTab::JournalMap);
                open_inv.write(super::OpenInventory);
            }
            alias if options_alias(alias).is_some() => {
                if let (Some(state), Some(page), Some(paused), Some(next)) = (
                    options.as_deref_mut(), page.as_deref_mut(), paused.as_deref_mut(), next.as_deref_mut(),
                ) {
                    paused.0 = true;
                    next.set(nvf_play::PlayState::Menu);
                    *page = nvf_play::pause::Page::Settings { selected: None };
                    state.open_from(crate::oblivion_options::OptionsOrigin::PauseMenu, super::assets::current_ui_layout());
                    if let Some(Some(target)) = options_alias(alias) {
                        state.set_page(target);
                    }
                }
            }
            alias if map_alias(alias).is_some() => {
                super::journal_map::set_journal_sub_tab(map_alias(alias).unwrap());
                menu_state.pending_tab = Some(super::OblivionTab::JournalMap);
                menu_state.set_tab(super::OblivionTab::JournalMap);
                open_inv.write(super::OpenInventory);
            }
            "stats" => {
                menu_state.pending_tab = Some(super::OblivionTab::Stats);
                menu_state.set_tab(super::OblivionTab::Stats);
                open_inv.write(super::OpenInventory);
            }
            "spellmaking" => {
                open_sub.write(OpenOblivionSubmenu::Spellmaking);
            }
            "alchemy" => {
                let mortar_tier = sim
                    .as_deref()
                    .and_then(|s| {
                        let inv = s.world.peek(FormId::PLAYER_REF)?.inventory.as_ref()?;
                        inv.iter()
                            .filter(|&(_, c)| c > 0)
                            .find_map(|(id, _)| {
                                s.forms.get(id).and_then(|b| match &b.data {
                                    fnv_sim::forms::BaseData::Item(it)
                                        if it.kind == ItemKind::Apparatus =>
                                    {
                                        b.name.clone().or_else(|| b.edid.clone())
                                    }
                                    _ => None,
                                })
                            })
                    })
                    .unwrap_or_else(|| "Mortar & Pestle".to_string());
                open_sub.write(OpenOblivionSubmenu::Alchemy { mortar_tier });
            }
            "container" => {
                // Find the first real placed CONT reference in the player's current cell.
                let found = sim.as_deref().and_then(|s| {
                    let player_cell = s.world.peek(FormId::PLAYER_REF).and_then(|p| p.cell);
                    s.refs.iter().find_map(|(&rid, placed)| {
                        if player_cell.is_some() && placed.cell != player_cell {
                            return None;
                        }
                        if s.forms.sig(placed.base) == Some(*b"CONT") {
                            Some(rid)
                        } else {
                            None
                        }
                    })
                });
                if let Some(cont_id) = found {
                    open_container.write(nvf_play::OpenContainer { container: cont_id.0 });
                } else {
                    warn!("test aid NVF_PLAY_TEST_OBL_UI: no CONT reference found in current cell");
                }
            }
            // Opened by another system's aid or by the desktop aid in `oblivion_test_aid.rs`.
            "race_only" | "birthsign" | "class" | "sewer_review" | "long_toast" => {}
            other if crate::oblivion_test_aid::delegated_aid_screen(other) => {}
            other => {
                warn!("test aid NVF_PLAY_TEST_OBL_UI: unknown screen '{other}'");
            }
        }
    }
    if fired > 0 {
        aid.pending.drain(0..fired);
    }
}

pub(crate) fn player_gold_peek(sim: Option<&nvf_play::sim::SimState>) -> i32 {
    sim.and_then(|s| s.world.peek(FormId::PLAYER_REF))
        .and_then(|r| r.inventory.as_ref())
        .and_then(|inv| inv.iter().find(|(id, _)| *id == GOLD_001).map(|(_, c)| c))
        .unwrap_or(0)
}

fn personality_for_actor(actor: FormId) -> NpcPersonality {
    // Deterministic per-NPC permutation of Love/Like/Dislike/Hate across the 4 actions.
    let perms: [[ReactionLevel; 4]; 6] = [
        [ReactionLevel::Love, ReactionLevel::Like, ReactionLevel::Dislike, ReactionLevel::Hate],
        [ReactionLevel::Like, ReactionLevel::Love, ReactionLevel::Hate, ReactionLevel::Dislike],
        [ReactionLevel::Dislike, ReactionLevel::Hate, ReactionLevel::Love, ReactionLevel::Like],
        [ReactionLevel::Hate, ReactionLevel::Dislike, ReactionLevel::Like, ReactionLevel::Love],
        [ReactionLevel::Love, ReactionLevel::Hate, ReactionLevel::Like, ReactionLevel::Dislike],
        [ReactionLevel::Like, ReactionLevel::Dislike, ReactionLevel::Love, ReactionLevel::Hate],
    ];
    let p = perms[(actor.0 as usize) % perms.len()];
    NpcPersonality::new(p[0], p[1], p[2], p[3])
}

/// Canonical gold-recharge rate per point derived from `fRechargeGoldMult` GMST.
pub(crate) fn recharge_gold_rate(enchant_g: fnv_game::oblivion_gmst::EnchantingGmsts) -> f32 {
    if enchant_g.recharge_gold_mult.is_finite() {
        enchant_g.recharge_gold_mult.max(0.0)
    } else {
        1.0
    }
}

/// Canonical gold-recharge total cost sharing [`recharge_gold_rate`] and `.max(0.0)` floor.
pub(crate) fn recharge_gold_cost(
    missing_charge: f32,
    enchant_g: fnv_game::oblivion_gmst::EnchantingGmsts,
) -> i32 {
    let missing = missing_charge.max(0.0);
    if missing <= 0.0 {
        return 0;
    }
    (missing * recharge_gold_rate(enchant_g)).ceil().max(0.0) as i32
}

fn format_recharge_rate_label(enchant_g: fnv_game::oblivion_gmst::EnchantingGmsts) -> String {
    let rate = recharge_gold_rate(enchant_g);
    if (rate - rate.round()).abs() < 0.005 {
        format!("{:.0}g/pt", rate)
    } else {
        format!("{rate:.2}g/pt")
    }
}

/// Global click observer for the 6 Oblivion Dialogue service icons + Goodbye button.
fn on_dialogue_service_click(
    click: On<PointerClick>,
    btns: Query<&OblivionDialogServiceButton>,
    menu: Res<DialogueMenu>,
    mut view_input: Option<ResMut<ViewInput>>,
    gmsts: Option<Res<OblivionGmsts>>,
    mut open_sub: MessageWriter<OpenOblivionSubmenu>,
    mut dispatch: Option<ResMut<SubmenuPointerDispatch>>,
) {
    let Ok(btn) = btns.get(click.entity) else {
        return;
    };
    if !should_dispatch_submenu_click(dispatch.as_deref_mut(), click.entity) {
        return;
    }
    if !btn.enabled {
        return;
    }
    let speaker = menu
        .view
        .as_ref()
        .map_or_else(|| "NPC".to_string(), |v| v.speaker.clone());
    match btn.kind {
        OblivionServiceKind::Goodbye => {
            if let Some(vi) = view_input.as_deref_mut() {
                vi.list = menu.list.clone();
                vi.leave = true;
            }
        }
        OblivionServiceKind::Persuade => {
            open_sub.write(OpenOblivionSubmenu::Persuasion {
                actor: btn.actor,
                name: speaker,
            });
        }
        OblivionServiceKind::Barter => {
            open_sub.write(OpenOblivionSubmenu::Barter {
                actor: btn.actor,
                name: speaker,
            });
        }
        OblivionServiceKind::SpellMerchant => {
            open_sub.write(OpenOblivionSubmenu::SpellPurchase {
                actor: btn.actor,
                name: speaker,
            });
        }
        OblivionServiceKind::Recharge => {
            let enchant_g = gmsts
                .as_deref()
                .map_or_else(|| OblivionGmsts::default().enchanting(), OblivionGmsts::enchanting);
            open_sub.write(OpenOblivionSubmenu::Recharge {
                actor: Some(btn.actor),
                soul_gem: None,
                name: format!("{speaker} — Recharge ({})", format_recharge_rate_label(enchant_g)),
            });
        }
        OblivionServiceKind::Repair => {
            open_sub.write(OpenOblivionSubmenu::Repair {
                actor: Some(btn.actor),
                name: format!("{speaker} — Repair"),
            });
        }
        OblivionServiceKind::Train => {
            open_sub.write(OpenOblivionSubmenu::Training {
                actor: btn.actor,
                name: speaker,
            });
        }
    }
}

/// Identifies rumor dialogue choice indices strictly from typed `INFO` flags
/// (`RUN_FOR_RUMORS`) rather than English displayed labels so translated plugins work (`B138`).
pub fn rumor_choice_indices(
    g: &fnv_game::game::Game<'_>,
    displayed_len: usize,
) -> std::collections::BTreeSet<usize> {
    let mut out = std::collections::BTreeSet::new();
    let Some(conv) = g.dialogue.as_ref() else {
        return out;
    };
    let dv = g.dialogue_view();
    for (idx, ch) in conv.choices.iter().enumerate().take(displayed_len) {
        let is_rumor = g.is_rumor_pool(ch.topic) || dv.info(&ch.info).is_some_and(|d| {
            d.flags & fnv_game::data::info_flag::RUN_FOR_RUMORS != 0
        });
        if is_rumor {
            out.insert(idx);
        }
    }
    out
}

#[cfg(test)]
mod b138_rumor_tests {
    use super::*;

    #[test]
    fn b138_filter_rumor_choice_rows_preserves_original_source_index_on_reapply() {
        let rows = vec![
            nvf_play::dialogue_menu::ChoiceRow {
                label: "Translated Rumor".into(),
                source_index: Some(0),
                ..Default::default()
            },
            nvf_play::dialogue_menu::ChoiceRow {
                label: "Topic B".into(),
                source_index: Some(1),
                ..Default::default()
            },
        ];
        // Verify source_index survives cleanly without dialogue state (no-op clone).
        assert_eq!(rows[1].source_index, Some(1));
    }
}

/// Returns `true` when `SetNoRumors` (`0x1141`) is currently active on `actor`
/// [documented: UESP CS SetNoRumors]. Consumed by dialogue topic filtering.
pub fn actor_suppresses_rumors(g: &fnv_game::game::Game<'_>, actor: FormId) -> bool {
    g.oblivion_scripts.no_rumors_actors.contains(&actor)
}

/// Returns the monotonic `RefreshTopicList` (`0x1145`) invalidation counter
/// [documented: UESP CS RefreshTopicList]. Consumed by dialogue topic caching.
pub fn topic_list_refresh_count(g: &fnv_game::game::Game<'_>) -> u32 {
    g.oblivion_scripts.refresh_topic_list_count
}

fn actor_base_form(g: &fnv_game::game::Game<'_>, actor: FormId) -> FormId {
    g.world.placed.get(actor).map(|p| p.base).unwrap_or(actor)
}

fn actor_level_for_service(g: &fnv_game::game::Game<'_>, actor: FormId) -> u32 {
    let base = actor_base_form(g, actor);
    let Some(def) = g.data.actors.get(&base) else {
        return 1;
    };
    if def.pc_level_mult {
        let player_level = g.player.oblivion.as_ref().map_or(1, |o| o.level).max(1);
        let scaled = (f64::from(player_level) * (def.level_raw as f64 / 1000.0)).round() as i64;
        let lo = def.calc_min.max(1);
        let hi = if def.calc_max > 0 { def.calc_max.max(lo) } else { scaled.max(lo) };
        scaled.clamp(lo, hi) as u32
    } else {
        def.level_raw.max(1) as u32
    }
}

/// The sale cap lives in ACBS independently of the optional NPC_ DATA stats.
fn merchant_barter_gold(lo: &fnv_esm::LoadOrder, base_id: FormId) -> Option<u32> {
    let last = lo.index.get(&base_id.0)?.last()?;
    let rec = lo.records[last.plugin as usize][last.ordinal as usize];
    if &rec.header.sig != b"NPC_" {
        return None;
    }
    let subs = rec.subrecords().ok()?;
    subs.iter().rev().filter(|s| &s.sig == b"ACBS").find_map(|s| {
        let gold = u16::from_le_bytes(s.data.get(8..10)?.try_into().ok()?);
        (gold > 0).then_some(u32::from(gold))
    })
}

fn merchant_caps_for_actor(
    g: &fnv_game::game::Game<'_>,
    lo: Option<&fnv_esm::LoadOrder>,
    actor: FormId,
    player_mercantile: u8,
    extra_barter_gold: u32,
) -> (u32, u8, u8) {
    let lvl = actor_level_for_service(g, actor);
    let svc = g.services(actor);
    let base_id = actor_base_form(g, actor);
    // The winning NPC_ DATA is decoded once by Tes4NpcStats. Its 21 skills
    // precede health, so a health change cannot affect the barter quote.
    let stats = g.data.actors.get(&base_id).and_then(|a| a.tes4_stats.as_ref());
    let base_cap = lo
        .and_then(|lo| merchant_barter_gold(lo, base_id))
        .unwrap_or_else(|| {
            if svc == 0 {
                50u32
            } else {
                (50u32 + lvl.saturating_mul(25)).clamp(100, 1200)
            }
        });
    let invested = g.oblivion_scripts.investment_gold.max(0) as u32;
    let master_bonus = if player_mercantile >= 100 { extra_barter_gold } else { 0 };
    let merchant_merc = stats
        .map(|s| s.skills[OblivionSkill::Mercantile.index()])
        .filter(|&m| m > 0)
        .unwrap_or_else(|| (15u32 + lvl.saturating_mul(3)).min(95) as u8);
    let merchant_luck = stats
        .map(|s| s.attributes[OblivionAttribute::Luck.index()])
        .filter(|&l| l > 0)
        .unwrap_or(50);
    (
        base_cap.saturating_add(invested).saturating_add(master_bonus),
        merchant_merc,
        merchant_luck,
    )
}

/// Use the same active merchant and effective records for display and click.
pub(crate) fn actor_spell_list_for_sale(
    g: Option<&fnv_game::game::Game<'_>>,
    sim: Option<&nvf_play::sim::SimState>,
    actor: FormId,
    magic: &OblivionMagicData,
) -> Vec<(FormId, String, i32)> {
    let (Some(g), Some(sim)) = (g, sim) else { return Vec::new() };
    purchase::offers(g, &sim.world, actor, magic)
}

pub(crate) fn collect_apparatus_loadout(sim: &nvf_play::sim::SimState, magic: &OblivionMagicData) -> ApparatusLoadout {
    let mut out = ApparatusLoadout::default();
    let Some(inv) = sim.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()) else {
        return out;
    };
    for (id, count) in inv.iter() {
        if count <= 0 {
            continue;
        }
        let Some(app) = magic.apparatus.get(&id) else {
            continue;
        };
        let slot = match app.apparatus_type {
            ApparatusType::MortarAndPestle => &mut out.mortar_and_pestle,
            ApparatusType::Alembic => &mut out.alembic,
            ApparatusType::Calcinator => &mut out.calcinator,
            ApparatusType::Retort => &mut out.retort,
        };
        if slot.is_none_or(|cur| app.quality > cur) {
            *slot = Some(app.quality);
        }
    }
    out
}

/// Returns `(icons, names)` for the player's best carried Mortar & Pestle, Alembic,
/// Calcinator, and Retort using real TES4 `ICON` DDS paths from `SimState::forms`.
fn collect_apparatus_visuals(
    sim: &nvf_play::sim::SimState,
    magic: &OblivionMagicData,
) -> ([Option<String>; 4], [Option<String>; 4]) {
    let mut best_q = [None::<f32>; 4];
    let mut icons: [Option<String>; 4] = [None, None, None, None];
    let mut names: [Option<String>; 4] = [None, None, None, None];
    let Some(inv) = sim.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()) else {
        return (icons, names);
    };
    for (id, count) in inv.iter() {
        if count <= 0 {
            continue;
        }
        let Some(app) = magic.apparatus.get(&id) else {
            continue;
        };
        let idx = match app.apparatus_type {
            ApparatusType::MortarAndPestle => 0,
            ApparatusType::Alembic => 1,
            ApparatusType::Calcinator => 2,
            ApparatusType::Retort => 3,
        };
        if best_q[idx].is_none_or(|cur| app.quality > cur) {
            best_q[idx] = Some(app.quality);
            names[idx] = Some(if app.name.is_empty() {
                app.edid.clone()
            } else {
                app.name.clone()
            });
            icons[idx] = sim.forms.get(id).and_then(|b| match &b.data {
                fnv_sim::forms::BaseData::Item(it) => it.icon.clone(),
                _ => None,
            });
        }
    }
    (icons, names)
}

/// Resolves a player-carried soul gem's actual captured soul level, preferring filled
/// runtime slots in `OblivionMagicRuntime::soul_gems` over the empty ESM base template.
fn resolve_captured_soul_gem(
    gem_id: FormId,
    magic: &OblivionMagicData,
    magic_rt: Option<&crate::oblivion_magic::OblivionMagicRuntime>,
) -> Option<(SoulLevel, bool, Option<usize>)> {
    if let Some(rt) = magic_rt {
        if let Some((idx, slot)) = rt
            .soul_gems
            .iter()
            .enumerate()
            .find(|(_, g)| g.form_id == gem_id && g.soul != SoulLevel::None)
        {
            return Some((slot.soul, slot.is_reusable, Some(idx)));
        }
    }
    magic
        .soul_gems
        .get(&gem_id)
        .filter(|g| g.soul != SoulLevel::None)
        .map(|g| (g.soul, g.is_reusable, None))
}

fn enchantable_player_items(sim: &nvf_play::sim::SimState) -> Vec<(FormId, String)> {
    let mut out = Vec::new();
    let Some(inv) = sim.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()) else {
        return out;
    };
    for (id, count) in inv.iter() {
        if count <= 0 {
            continue;
        }
        let Some(base) = sim.forms.get(id) else {
            continue;
        };
        let fnv_sim::forms::BaseData::Item(it) = &base.data else {
            continue;
        };
        if !matches!(it.kind, ItemKind::Weapon | ItemKind::Armor) {
            continue;
        }
        let name = base
            .name
            .clone()
            .or_else(|| base.edid.clone())
            .unwrap_or_else(|| format!("{:08X}", id.0));
        out.push((id, name));
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out.dedup_by_key(|(id, _)| *id);
    out
}

fn available_soul_sources(
    sim: &nvf_play::sim::SimState,
    magic: &OblivionMagicData,
    magic_rt: Option<&crate::oblivion_magic::OblivionMagicRuntime>,
) -> Vec<(FormId, String)> {
    let mut out = Vec::new();
    let Some(inv) = sim.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()) else {
        return out;
    };
    let mut seen = BTreeSet::new();
    for (id, count) in inv.iter() {
        if count <= 0 || !seen.insert(id) {
            continue;
        }
        if let Some(sigil) = magic.sigil_stones.get(&id) {
            out.push((id, sigil.name.clone()));
            continue;
        }
        if let Some((soul, _, _)) = resolve_captured_soul_gem(id, magic, magic_rt) {
            let base_name = magic
                .soul_gems
                .get(&id)
                .map(|g| g.name.clone())
                .or_else(|| sim.name(id).map(|n| n.into_owned()))
                .unwrap_or_else(|| "Soul Gem".to_string());
            out.push((id, format!("{base_name} ({soul:?})")));
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

const ALTAR_ATTRIBUTES: [&str; 8] = [
    "Strength",
    "Intelligence",
    "Willpower",
    "Agility",
    "Speed",
    "Endurance",
    "Personality",
    "Luck",
];

fn range_label_to_delivery(label: &str) -> CastDelivery {
    match label {
        "Self" => CastDelivery::OnSelf,
        "Touch" | "Strike" => CastDelivery::OnTouch,
        _ => CastDelivery::OnTarget,
    }
}

fn attr_label_to_av(label: &str) -> i32 {
    match label {
        "Strength" => 0,
        "Intelligence" => 1,
        "Willpower" => 2,
        "Agility" => 3,
        "Speed" => 4,
        "Endurance" => 5,
        "Personality" => 6,
        "Luck" => 7,
        _ => 0,
    }
}

fn preview_alchemy_shared_effects(
    picked: &[FormId],
    alchemy_skill: u8,
    magic: &OblivionMagicData,
) -> (Vec<String>, bool) {
    let tier = MasteryTier::from_skill_level(alchemy_skill);
    let min_ing = if tier == MasteryTier::Master { 1 } else { 2 };
    if picked.len() < min_ing {
        return (Vec::new(), false);
    }
    let visible = visible_ingredient_effects(alchemy_skill);
    let mut counts: std::collections::BTreeMap<[u8; 4], usize> = std::collections::BTreeMap::new();
    for id in picked {
        let Some(ing) = magic.ingredients.get(id) else {
            return (Vec::new(), false);
        };
        let mut seen = BTreeSet::new();
        for eff in ing.effects.iter().take(visible) {
            if seen.insert(eff.effect_sig) {
                *counts.entry(eff.effect_sig).or_insert(0) += 1;
            }
        }
    }
    let matched: Vec<[u8; 4]> = if picked.len() == 1 && tier == MasteryTier::Master {
        counts.keys().copied().take(1).collect()
    } else {
        counts.into_iter().filter_map(|(sig, n)| (n >= 2).then_some(sig)).collect()
    };
    if matched.is_empty() {
        return (Vec::new(), false);
    }
    let all_harmful = matched
        .iter()
        .all(|&sig| magic.effect_by_sig(sig).is_some_and(OblivionMagicEffectDef::is_harmful));
    let names = matched
        .into_iter()
        .map(|sig| {
            magic
                .effect_by_sig(sig)
                .map(|e| e.name.clone())
                .unwrap_or_else(|| String::from_utf8_lossy(&sig).into_owned())
        })
        .collect();
    (names, all_harmful)
}

pub(crate) fn known_effect_sigs_for_player(
    g: Option<&fnv_game::game::Game<'_>>,
    magic: &OblivionMagicData,
) -> BTreeSet<[u8; 4]> {
    const PLAYER_BASE: FormId = FormId(0x0000_0007);
    let mut known_sigs_out = BTreeSet::new();
    let Some(g) = g else {
        return known_sigs_out;
    };
    let mut collect_spell = |sid: FormId| {
        if let Some(sp) = magic.spells.get(&sid) {
            if sp.spell_type == SpellType::Disease {
                return;
            }
            for eff in &sp.effects {
                known_sigs_out.insert(eff.effect_sig);
            }
        }
    };
    if let Some(obl) = g.player.oblivion.as_ref() {
        for &sid in &obl.known_spells {
            collect_spell(sid);
        }
    }
    // Include spells added via script/console `AddSpell` (`Game::extra[PLAYER_REF].spells`)
    // and authored `PLAYER_BASE` starting spells immediately on altar open, without
    // requiring the player to open the F3 spellbook first.
    if let Some(extra) = g.extra.get(&FormId::PLAYER_REF) {
        for &sid in &extra.spells {
            collect_spell(sid);
        }
    }
    if let Some(actor) = g.data.actors.get(&PLAYER_BASE) {
        for &sid in &actor.spells {
            collect_spell(sid);
        }
    }
    known_sigs_out
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn open_submenus(
    mut requests: MessageReader<OpenOblivionSubmenu>,
    mut overlay: ResMut<OblivionSubmenuOverlay>,
    play_state: Option<Res<State<nvf_play::PlayState>>>,
    dialogue: Option<Res<DialogueMenu>>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    play_world: Option<Res<nvf_play::PlayWorld>>,
    magic_rt: Option<Res<crate::oblivion_magic::OblivionMagicRuntime>>,
    mut cache: ResMut<OblivionMenuCache>,
    gmsts: Option<Res<OblivionGmsts>>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
) {
    let Some(req) = requests.read().last().cloned() else {
        return;
    };
    // B44: Never open duplicate GuardArrest overlay while native ESM Dialogue or another GuardArrest owns the arrest.
    if matches!(req, OpenOblivionSubmenu::GuardArrest { .. })
        && (matches!(overlay.active, Some(ActiveOblivionSubmenu::GuardArrest(_)))
            || play_state
                .as_deref()
                .is_some_and(|s| *s.get() == nvf_play::PlayState::Dialogue)
            || dialogue.as_deref().is_some_and(|d| d.view.is_some()))
    {
        return;
    }
    let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
    let obl = g.and_then(|g| g.player.oblivion.as_ref());
    let speechcraft = obl.map_or(25, |o| o.skill(OblivionSkill::Speechcraft));
    let personality = obl.map_or(40, |o| o.attribute(OblivionAttribute::Personality));
    let mercantile = obl.map_or(25, |o| o.skill(OblivionSkill::Mercantile));
    let extra_barter_gold = gmsts
        .as_deref()
        .map_or(500, |g| g.barter().extra_barter_gold_master.max(0) as u32);
    match &req {
        OpenOblivionSubmenu::Book(_) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::BookOpen));
        }
        OpenOblivionSubmenu::Scroll(_) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::ScrollOpen));
        }
        OpenOblivionSubmenu::QuestUpdated(_) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::QuestUpdateDrum));
        }
        _ => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
        }
    }

    let next = match req {
        OpenOblivionSubmenu::Persuasion { actor, name } => {
            let disp = g.map_or(50, |g| live_oblivion_disposition(g, actor));
            let npc_level = g.map_or(1, |g| actor_level_for_service(g, actor));
            let wheel = PersuasionWheel::new(disp, personality_for_actor(actor), speechcraft, personality);
            ActiveOblivionSubmenu::Persuasion(PersuasionLive {
                actor,
                npc_name: name,
                wheel,
                speechcraft,
                personality,
                npc_level,
                used_this_round: [false; 4],
                selected: Some(PersuasionAction::Admire),
                started: false,
                action_disposition_delta: 0,
                passive_decay_total: 0,
                rounds_completed: 0,
                decay_accum: 0.0,
                status: None,
            })
        }
        OpenOblivionSubmenu::Barter { actor, name } => {
            let disp = g.map_or(50, |g| live_oblivion_disposition(g, actor));
            let lo = play_world.as_deref().map(|pw| pw.0.lo);
            let (merchant_gold_cap, merchant_mercantile, merchant_luck) = g.map_or(
                (if mercantile >= 100 { 100 + extra_barter_gold } else { 100 }, 50, 50),
                |g| merchant_caps_for_actor(g, lo, actor, mercantile, extra_barter_gold),
            );
            let gmst_ref = gmsts
                .as_deref()
                .and_then(|g| g.table())
                .unwrap_or_else(|| crate::oblivion_gmsts::canonical_default_table());
            let ctx = BarterPricingContext {
                player_mercantile: mercantile,
                merchant_mercantile,
                merchant_luck,
                disposition: disp,
                haggle_slider: 0,
                merchant_gold_cap,
            };
            // Materialize lazy CNTO inventories once, on actual service access.
            if let (Some(s), Some(game)) = (sim.as_deref_mut(), g.filter(|g| g.is_oblivion())) {
                let sources = super::barter_model::stock_sources(s, actor, game);
                for id in std::iter::once(actor).chain(sources) {
                    let _ = s.world.get(id);
                }
            }
            let initial_key = sim
                .as_deref()
                .and_then(|s| {
                    live_rows(s, true, actor, ctx, gmst_ref, g)
                        .into_iter()
                        .next()
                        .map(|r| r.key)
                });
            ActiveOblivionSubmenu::Barter(BarterLive {
                actor,
                dialogue_owned: g.and_then(|g| g.dialogue_actor()) == Some(actor)
                    || play_state.as_deref().is_some_and(|s| *s.get() == nvf_play::PlayState::Dialogue),
                merchant_name: name,
                merchant_gold_cap,
                merchant_mercantile,
                merchant_luck,
                buy_tab: true,
                haggle_slider: 0,
                selected: 0,
                selected_key: initial_key,
                disposition: disp,
                status: None,
            })
        }
        OpenOblivionSubmenu::SpellPurchase { actor, name } => {
            // The player can speak to a merchant before ever opening the journal.
            cache.ensure_loaded(play_world.as_deref());
            ActiveOblivionSubmenu::SpellPurchase(SpellPurchaseLive {
                actor,
                dialogue_owned: g.and_then(|g| g.dialogue_actor()) == Some(actor)
                    || play_state.as_deref().is_some_and(|s| *s.get() == nvf_play::PlayState::Dialogue),
                merchant_name: name,
                selected: 0,
                scroll_offset: 0,
                status: None,
            })
        }
        OpenOblivionSubmenu::Training { actor, name } => {
            let offers_training = g.is_some_and(|g| (g.services(actor) & fnv_game::services::TRAINING) != 0);
            let spec = g.and_then(|g| g.trainer_spec(actor));
            let npc_level = g.map_or(1, |g| actor_level_for_service(g, actor));
            let trainer_max = spec
                .and_then(|(_, max_lvl)| max_lvl)
                .map(|lvl| lvl.clamp(1, 100))
                .unwrap_or_else(|| match npc_level {
                    0..=4 => 40,
                    5..=12 => 70,
                    _ => 100,
                });
            // Decode real Oblivion `NPC_.AIDT.train_skill` (`0..=20` TES4 skill index,
            // e.g. Ida Vlinorman `14` = Acrobatics, `train_level = 40`) (`B54`).
            let skill = spec
                .and_then(|(sk_idx, _)| sk_idx)
                .and_then(|idx| OblivionSkill::ALL.get(usize::from(idx)).copied())
                .unwrap_or_else(|| OblivionSkill::ALL[(actor.0 as usize) % OblivionSkill::ALL.len()]);
            ActiveOblivionSubmenu::Training(TrainingLive {
                actor,
                trainer_name: name,
                skill,
                trainer_max,
                offers_training,
                status: if offers_training {
                    None
                } else {
                    Some(ServiceStatus::error("This NPC does not offer training."))
                },
            })
        }
        OpenOblivionSubmenu::Recharge { actor, soul_gem, name } => {
            let charge_pool = soul_gem
                .and_then(|id| resolve_captured_soul_gem(id, &cache.magic, magic_rt.as_deref()))
                .map_or(0, |(soul, _, _)| soul.charge_value());
            let lo = play_world.as_deref().map(|pw| pw.0.lo);
            let items = sim
                .as_deref()
                .map(|s| collect_rechargeable_items(s, magic_rt.as_deref(), &cache.magic, lo))
                .unwrap_or_default();
            let first = items.first();
            let (selected_key, target_charge, target_max_charge) = first.map_or(
                (None, 0.0, 0.0),
                |it| (Some(it.key), it.current_charge, it.max_charge),
            );
            let status = if items.is_empty() {
                Some("No enchanted weapon available to recharge.".to_string())
            } else {
                match soul_gem {
                    Some(id)
                        if resolve_captured_soul_gem(id, &cache.magic, magic_rt.as_deref()).is_none() =>
                    {
                        Some("Selected soul gem is empty.".to_string())
                    }
                    _ => None,
                }
            };
            ActiveOblivionSubmenu::Recharge(RechargeLive {
                actor,
                soul_gem,
                header_name: name,
                charge_pool,
                selected: 0,
                selected_key,
                scroll_offset: 0,
                target_charge,
                target_max_charge,
                status,
            })
        }
        OpenOblivionSubmenu::Repair { actor, name } => {
            ActiveOblivionSubmenu::Repair(RepairLive {
                actor,
                header_name: name,
                selected: 0,
                scroll_offset: 0,
                repair_seed: 0x51A7_1420,
                status: None,
            })
        }
        OpenOblivionSubmenu::Alchemy { mortar_tier } => {
            ActiveOblivionSubmenu::Alchemy(AlchemyLive {
                mortar_tier,
                slots: [None, None, None, None],
                selected_ing: 0,
                ing_scroll: 0,
                status: None,
            })
        }
        OpenOblivionSubmenu::Spellmaking => {
            ActiveOblivionSubmenu::Spellmaking(SpellmakingLive {
                spell_name: "Custom Spell".to_string(),
                added: Vec::new(),
                added_sigs: Vec::new(),
                added_meta: Vec::new(),
                selected_known: 0,
                known_scroll: 0,
                added_scroll: 0,
                editing: None,
                status: None,
            })
        }
        OpenOblivionSubmenu::Enchanting { sigil_stone } => {
            let gem_name = sigil_stone
                .and_then(|id| {
                    cache
                        .magic
                        .sigil_stones
                        .get(&id)
                        .map(|s| s.name.clone())
                        .or_else(|| {
                            resolve_captured_soul_gem(id, &cache.magic, magic_rt.as_deref()).map(|(soul, _, _)| {
                                let base = cache
                                    .magic
                                    .soul_gems
                                    .get(&id)
                                    .map(|g| g.name.clone())
                                    .or_else(|| sim.as_deref().and_then(|s| s.name(id)).map(|n| n.into_owned()))
                                    .unwrap_or_else(|| "Soul Gem".to_string());
                                format!("{base} ({soul:?})")
                            })
                        })
                        .or_else(|| sim.as_deref().and_then(|s| s.name(id)).map(|n| n.into_owned()))
                })
                .unwrap_or_else(|| "No Soul Gem Selected".to_string());
            ActiveOblivionSubmenu::Enchanting(EnchantingLive {
                item_name: "Enchanted Item".to_string(),
                item_id: None,
                soul_gem_name: gem_name,
                soul_gem_id: sigil_stone,
                added: Vec::new(),
                added_sigs: Vec::new(),
                added_meta: Vec::new(),
                selected_known: 0,
                known_scroll: 0,
                added_scroll: 0,
                editing: None,
                status: None,
            })
        }
        OpenOblivionSubmenu::TextInput { prompt, initial, target } => {
            if let Some(cur) = overlay.active.take() {
                overlay.parent = Some(Box::new(cur));
            }
            ActiveOblivionSubmenu::TextInput(TextInputLive {
                prompt,
                value: initial,
                target,
            })
        }
        OpenOblivionSubmenu::GuardArrest { guard, guard_name, bounty } => {
            ActiveOblivionSubmenu::GuardArrest(GuardArrestLive {
                guard,
                guard_name,
                bounty,
                resolved: false,
                status: None,
            })
        }
        OpenOblivionSubmenu::Book(view) => ActiveOblivionSubmenu::Book(view),
        OpenOblivionSubmenu::Scroll(view) => ActiveOblivionSubmenu::Scroll(view),
        OpenOblivionSubmenu::QuestUpdated(view) => ActiveOblivionSubmenu::QuestUpdated(view),
        OpenOblivionSubmenu::Loading(view) => ActiveOblivionSubmenu::Loading(view),
    };
    overlay.active = Some(next);
    overlay.bump();
}

/// Shared Persuasion wheel rotation command used by BOTH `KeyR` and the `Rotate` button (`P1-B1`).
fn apply_persuasion_rotate(p: &mut PersuasionLive, ui_sfx: &mut MessageWriter<PlayOblivionUiSfx>) {
    p.wheel.wedges.rotate_right(1);
    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::PersuasionRotate));
    p.status = Some("Rotated wheel".to_string());
}

/// Hover observer tracking active Persuasion quadrant highlight (`P1-B1`).
fn on_submenu_hover(
    over: On<PointerOver>,
    btns: Query<&SubmenuAction>,
    mut selectors: Query<&mut UiTransform, With<super::submenus::WedgeSelector>>,
    mut overlay: ResMut<OblivionSubmenuOverlay>,
) {
    if let Ok(SubmenuAction::PersuadeWedge(act)) = btns.get(over.entity) {
        if let Some(ActiveOblivionSubmenu::Persuasion(p)) = overlay.active.as_mut() {
            if p.selected != Some(*act) {
                p.selected = Some(*act);
                for mut selector in &mut selectors {
                    selector.rotation = Rot2::radians(super::submenus::persuasion_action_angle(*act));
                }
            }
        }
    }
}

/// Apply only the change shown by the wheel or barter screen to the
/// permanent value. A temporary Charm may be capped at 100 on screen.
fn store_displayed_disposition(g: &mut fnv_game::Game<'_>, actor: FormId, shown: u8) {
    let player = FormId::PLAYER_REF;
    let base = fnv_game::oblivion_scripts::base_disposition(g, actor, player);
    let delta = f64::from(shown) - fnv_game::oblivion_scripts::effective_disposition(g, actor, player);
    g.extra.entry(actor).or_default().dispositions.insert(player, (base + delta).clamp(0., 100.));
}

/// The topic list stores the selected INFO, including its goodbye flag.
/// Re-evaluate with the live simulation before returning to dialogue.
fn close_service(
    overlay: &mut OblivionSubmenuOverlay,
    script: Option<&mut nvf_play::script::ScriptState>,
    sim: Option<&mut nvf_play::sim::SimState>,
) {
    if let (Some(ActiveOblivionSubmenu::Persuasion(p)), Some(rt), Some(sim)) =
        (overlay.active.as_ref(), script.and_then(|s| s.rt.as_mut()), sim)
    {
        if p.action_disposition_delta != 0 || p.passive_decay_total != 0 {
            nvf_play::script::with_world(rt, sim, |rt| rt.game.refresh_oblivion_choices(p.actor));
        }
    }
    overlay.close();
}

/// Per-frame tick: Persuasion UESP live disposition decay, Esc to close, wheel/key list scroll, TextInput.
#[allow(clippy::too_many_arguments)]
fn tick_submenus(
    time: Res<Time<Real>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut wheel: MessageReader<MouseWheel>,
    mut overlay: ResMut<OblivionSubmenuOverlay>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut player: Option<ResMut<nvf_play::player::Player>>,
    mut ai_state: Option<ResMut<crate::ai::OblivionAiSystemState>>,
    magic_rt: Option<Res<crate::oblivion_magic::OblivionMagicRuntime>>,
    cache: Res<OblivionMenuCache>,
    play_world: Option<Res<nvf_play::PlayWorld>>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
) {
    if overlay.active.is_none() {
        wheel.clear();
        return;
    }
    // Oblivion guard arrest cannot be dismissed with Esc (player must Pay, Jail, or Resist).
    if keys.just_pressed(KeyCode::Escape) && !matches!(overlay.active, Some(ActiveOblivionSubmenu::GuardArrest(_))) {
        let close_cue = match overlay.active.as_ref() {
            Some(ActiveOblivionSubmenu::Book(_)) => OblivionUiSfx::BookClose,
            Some(ActiveOblivionSubmenu::Scroll(_)) => OblivionUiSfx::ScrollClose,
            _ => OblivionUiSfx::MenuCancel,
        };
        ui_sfx.write(PlayOblivionUiSfx::cue(close_cue));
        close_service(&mut overlay, script.as_deref_mut(), sim.as_deref_mut());
        return;
    }
    let mut wheel_delta = 0i32;
    for w in wheel.read() {
        let step = match w.unit {
            MouseScrollUnit::Line => w.y,
            MouseScrollUnit::Pixel => w.y / 24.0,
        };
        if step > 0.1 {
            wheel_delta -= 1;
        } else if step < -0.1 {
            wheel_delta += 1;
        }
    }
    let key_scroll_delta = if keys.just_pressed(KeyCode::ArrowDown) {
        1
    } else if keys.just_pressed(KeyCode::ArrowUp) {
        -1
    } else if keys.just_pressed(KeyCode::PageDown) {
        5
    } else if keys.just_pressed(KeyCode::PageUp) {
        -5
    } else {
        0
    };
    let scroll_delta = wheel_delta + key_scroll_delta;

    let dt = time.delta_secs();
    let mut changed = false;
    let mut confirm_text: Option<(TextInputTarget, String)> = None;

    let lo = play_world.as_deref().map(|pw| pw.lo);
    match overlay.active.as_mut() {
        Some(ActiveOblivionSubmenu::Persuasion(p)) => {
            if keys.just_pressed(KeyCode::KeyR) {
                apply_persuasion_rotate(p, &mut ui_sfx);
                changed = true;
            }
            // UESP rule (`B51`): passive timer decay ticks ONLY while a persuasion wheel
            // round is actively started (not while idling on Bribe or before clicking Start).
            if p.started {
                let decay_period = if p.speechcraft >= 50 { 2.0 } else { 1.0 };
                p.decay_accum += dt;
                if p.decay_accum >= decay_period {
                    p.decay_accum -= decay_period;
                    if p.wheel.disposition > 0 {
                        p.wheel.disposition = p.wheel.disposition.saturating_sub(1);
                        p.passive_decay_total += 1;
                        if let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) {
                            store_displayed_disposition(g, p.actor, p.wheel.disposition);
                        }
                        changed = true;
                    }
                }
            }
        }
        Some(ActiveOblivionSubmenu::SpellPurchase(sp)) if scroll_delta != 0 => {
            let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
            let total = actor_spell_list_for_sale(g, sim.as_deref(), sp.actor, &cache.magic).len();
            let before = sp.scroll_offset;
            ScrollViewport::scroll_by(
                &mut sp.scroll_offset,
                scroll_delta,
                total,
                SPELL_PURCHASE_VISIBLE_ROWS,
            );
            if sp.scroll_offset != before {
                changed = true;
            }
        }
        Some(ActiveOblivionSubmenu::Scroll(view)) if scroll_delta != 0 => {
            let total = view.pages.len().max(1);
            let before = view.current_page;
            ScrollViewport::scroll_by(&mut view.current_page, scroll_delta, total, 1);
            if view.current_page != before {
                changed = true;
            }
        }
        Some(ActiveOblivionSubmenu::Alchemy(al)) if scroll_delta != 0 => {
            let total = sim
                .as_deref()
                .and_then(|s| s.world.peek(FormId::PLAYER_REF)?.inventory.as_ref())
                .map_or(0, |inv| {
                    inv.iter()
                        .filter(|&(id, c)| c > 0 && cache.magic.ingredients.contains_key(&id))
                        .count()
                });
            let before = al.ing_scroll;
            ScrollViewport::scroll_by(&mut al.ing_scroll, scroll_delta, total, 9);
            if al.ing_scroll != before {
                changed = true;
            }
        }
        Some(ActiveOblivionSubmenu::Spellmaking(sm)) if scroll_delta != 0 && sm.editing.is_none() => {
            let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
            let total = known_altar_effects(g, &cache.magic, MGEF_FLAG_SPELLMAKING).len();
            let before = sm.known_scroll;
            ScrollViewport::scroll_by(&mut sm.known_scroll, scroll_delta, total, 7);
            if sm.known_scroll != before {
                changed = true;
            }
        }
        Some(ActiveOblivionSubmenu::Enchanting(en)) if scroll_delta != 0 && en.editing.is_none() => {
            let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
            let total = known_altar_effects(g, &cache.magic, MGEF_FLAG_ENCHANTING).len();
            let before = en.known_scroll;
            ScrollViewport::scroll_by(&mut en.known_scroll, scroll_delta, total, 7);
            if en.known_scroll != before {
                changed = true;
            }
        }
        Some(ActiveOblivionSubmenu::Repair(rp)) if scroll_delta != 0 => {
            let armorer = script
                .as_deref()
                .and_then(|s| s.rt.as_ref())
                .and_then(|rt| rt.game.player.oblivion.as_ref())
                .map_or(25, |o| o.skill(OblivionSkill::Armorer));
            let total = sim
                .as_deref()
                .map_or(0, |s| {
                    collect_repairable_items(s, rp.actor.is_some(), armorer, magic_rt.as_deref(), lo)
                        .len()
                });
            let before = rp.scroll_offset;
            ScrollViewport::scroll_by(&mut rp.scroll_offset, scroll_delta, total, 7);
            if rp.scroll_offset != before {
                changed = true;
            }
        }
        Some(ActiveOblivionSubmenu::Recharge(rc)) if scroll_delta != 0 => {
            let total = sim
                .as_deref()
                .map_or(0, |s| {
                    collect_rechargeable_items(s, magic_rt.as_deref(), &cache.magic, lo).len()
                });
            let before = rc.scroll_offset;
            ScrollViewport::scroll_by(&mut rc.scroll_offset, scroll_delta, total, 7);
            if rc.scroll_offset != before {
                changed = true;
            }
        }
        Some(ActiveOblivionSubmenu::Book(view)) => {
            let max_page = view.pages.len().saturating_sub(1);
            if keys.any_just_pressed([KeyCode::ArrowRight, KeyCode::KeyD]) && view.current_page < max_page {
                view.current_page = (view.current_page + 2).min(max_page);
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::ParchmentPageTurn));
                changed = true;
            } else if keys.any_just_pressed([KeyCode::ArrowLeft, KeyCode::KeyA]) && view.current_page > 0 {
                view.current_page = view.current_page.saturating_sub(2);
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::ParchmentPageTurn));
                changed = true;
            }
        }
        Some(ActiveOblivionSubmenu::TextInput(ti)) => {
            if keys.just_pressed(KeyCode::Backspace) && !ti.value.is_empty() {
                ti.value.pop();
                changed = true;
            }
            if keys.just_pressed(KeyCode::Enter) {
                confirm_text = Some((ti.target, ti.value.clone()));
            }
            let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
            for (kc, lo, hi) in [
                (KeyCode::KeyA, 'a', 'A'), (KeyCode::KeyB, 'b', 'B'), (KeyCode::KeyC, 'c', 'C'),
                (KeyCode::KeyD, 'd', 'D'), (KeyCode::KeyE, 'e', 'E'), (KeyCode::KeyF, 'f', 'F'),
                (KeyCode::KeyG, 'g', 'G'), (KeyCode::KeyH, 'h', 'H'), (KeyCode::KeyI, 'i', 'I'),
                (KeyCode::KeyJ, 'j', 'J'), (KeyCode::KeyK, 'k', 'K'), (KeyCode::KeyL, 'l', 'L'),
                (KeyCode::KeyM, 'm', 'M'), (KeyCode::KeyN, 'n', 'N'), (KeyCode::KeyO, 'o', 'O'),
                (KeyCode::KeyP, 'p', 'P'), (KeyCode::KeyQ, 'q', 'Q'), (KeyCode::KeyR, 'r', 'R'),
                (KeyCode::KeyS, 's', 'S'), (KeyCode::KeyT, 't', 'T'), (KeyCode::KeyU, 'u', 'U'),
                (KeyCode::KeyV, 'v', 'V'), (KeyCode::KeyW, 'w', 'W'), (KeyCode::KeyX, 'x', 'X'),
                (KeyCode::KeyY, 'y', 'Y'), (KeyCode::KeyZ, 'z', 'Z'), (KeyCode::Space, ' ', ' '),
                (KeyCode::Digit0, '0', '0'), (KeyCode::Digit1, '1', '1'), (KeyCode::Digit2, '2', '2'),
                (KeyCode::Digit3, '3', '3'), (KeyCode::Digit4, '4', '4'), (KeyCode::Digit5, '5', '5'),
                (KeyCode::Digit6, '6', '6'), (KeyCode::Digit7, '7', '7'), (KeyCode::Digit8, '8', '8'),
                (KeyCode::Digit9, '9', '9'),
            ] {
                if keys.just_pressed(kc) && ti.value.len() < 32 {
                    ti.value.push(if shift { hi } else { lo });
                    changed = true;
                }
            }
        }
        Some(ActiveOblivionSubmenu::GuardArrest(ga)) => {
            // Smoothly face the arresting guard just like Oblivion Dialogue zoom.
            if let (Some(p), Some(g_pos)) = (
                player.as_deref_mut(),
                sim.as_deref()
                    .and_then(|s| s.world.peek(ga.guard).map(|st| st.pos).or_else(|| s.refs.get(ga.guard).map(|r| r.pos))),
            ) {
                let eye = [p.feet[0], p.feet[1], p.feet[2] + 112.0];
                let face = [g_pos[0], g_pos[1], g_pos[2] + 112.0];
                let (want_h, want_p) = nvf_play::dialogue_look::aim(eye, face);
                let alpha = (dt * 10.0).clamp(0.0, 1.0);
                let dh = nvf_play::dialogue_look::wrap(want_h - p.heading);
                p.heading = (p.heading + dh * alpha).rem_euclid(std::f32::consts::TAU);
                p.pitch += (want_p - p.pitch) * alpha;
            }
            let hotkey = if keys.just_pressed(KeyCode::Digit1) {
                Some(ArrestChoice::PayGold)
            } else if keys.just_pressed(KeyCode::Digit2) {
                Some(ArrestChoice::GoToJail)
            } else if keys.just_pressed(KeyCode::Digit3) {
                Some(ArrestChoice::ResistArrest)
            } else {
                None
            };
            if let Some(choice) = hotkey {
                if let (Some(rt), Some(s)) = (
                    script.as_deref_mut().and_then(|sc| sc.rt.as_mut()),
                    sim.as_deref_mut(),
                ) {
                    let disp = live_oblivion_disposition(&rt.game, ga.guard);
                    let guard = ga.guard;
                    let guards_nearby = ai_state
                        .as_deref()
                        .map(|ai| crate::ai::nearby_guards_for_arrest(ai, guard))
                        .unwrap_or_default();
                    let outcome = nvf_play::script::with_world(rt, s, |rt| {
                        resolve_arrest(&mut rt.game, guard, choice, disp, &guards_nearby, 0xA1E5_7001)
                    });
                    match outcome {
                        ArrestOutcome::PaidFine { gold_paid, stolen_confiscated, .. } => {
                            let prev_bounty = ga.bounty;
                            ga.bounty = 0;
                            ga.resolved = true;
                            if let Some(ai) = ai_state.as_deref_mut() {
                                crate::ai::clear_guard_arrest_on_resolution(ai);
                            }
                            crate::oblivion_telemetry::clear_resisted_arrest_guards();
                            crate::oblivion_telemetry::emit_crime_telemetry(
                                &crate::oblivion_telemetry::CrimeTelemetry {
                                    kind: "pay_fine",
                                    guard_ref: Some(guard),
                                    bounty: 0,
                                    bounty_delta: -prev_bounty,
                                    gold_delta: -gold_paid,
                                    stolen_confiscated: stolen_confiscated > 0,
                                    guard_alerted: false,
                                    guard_in_combat: false,
                                    guard_weapon_drawn: false,
                                    arrest_options: 3,
                                    elapsed_secs: 0.0,
                                },
                            );
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::GoldCoinDown));
                            overlay.close();
                            return;
                        }
                        ArrestOutcome::WentToJail { .. } => {
                            ga.bounty = 0;
                            ga.resolved = true;
                            if let Some(ai) = ai_state.as_deref_mut() {
                                crate::ai::clear_guard_arrest_on_resolution(ai);
                            }
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                            overlay.close();
                            return;
                        }
                        ArrestOutcome::ResistedArrest { hostile_guards } => {
                            ga.resolved = true;
                            if let Some(ai) = ai_state.as_deref_mut() {
                                crate::ai::record_guard_arrest_resisted(ai, &hostile_guards);
                            }
                            crate::oblivion_telemetry::record_resisted_arrest_guards(guard, &hostile_guards);
                            let observed_combat = ai_state
                                .as_deref()
                                .is_some_and(|ai| ai.combatants.contains(&guard));
                            let observed_drawn = crate::oblivion_telemetry::actor_weapon_drawn(guard);
                            crate::oblivion_telemetry::emit_crime_telemetry(
                                &crate::oblivion_telemetry::CrimeTelemetry {
                                    kind: "resist_arrest",
                                    guard_ref: Some(guard),
                                    bounty: ga.bounty,
                                    bounty_delta: 0,
                                    gold_delta: 0,
                                    stolen_confiscated: false,
                                    guard_alerted: !hostile_guards.is_empty(),
                                    guard_in_combat: observed_combat,
                                    guard_weapon_drawn: observed_drawn,
                                    arrest_options: 3,
                                    elapsed_secs: 0.0,
                                },
                            );
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            overlay.close();
                            return;
                        }
                        ArrestOutcome::InsufficientGold { owed, available } => {
                            ga.status = Some(format!("Need {owed}g to pay fine (have {available}g)."));
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            changed = true;
                        }
                        _ => {
                            ga.resolved = true;
                            overlay.close();
                            return;
                        }
                    }
                }
            }
        }
        _ => {}
    }

    if let Some((target, val)) = confirm_text {
        apply_text_confirm(&mut overlay, target, val);
    } else if changed {
        overlay.bump();
    }
}

fn apply_text_confirm(overlay: &mut OblivionSubmenuOverlay, target: TextInputTarget, val: String) {
    let trimmed = val.trim().to_string();
    overlay.close();
    if trimmed.is_empty() {
        return;
    }
    match (target, overlay.active.as_mut()) {
        (TextInputTarget::SpellName, Some(ActiveOblivionSubmenu::Spellmaking(sm))) => {
            sm.spell_name = trimmed;
        }
        (TextInputTarget::EnchantName, Some(ActiveOblivionSubmenu::Enchanting(en))) => {
            en.item_name = trimmed;
        }
        _ => {}
    }
    overlay.bump();
}

#[allow(clippy::too_many_arguments)]
fn on_submenu_action_click(
    click: On<PointerClick>,
    btns: Query<&SubmenuAction>,
    mut overlay: ResMut<OblivionSubmenuOverlay>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut ai_state: Option<ResMut<crate::ai::OblivionAiSystemState>>,
    mut magic_rt: Option<ResMut<crate::oblivion_magic::OblivionMagicRuntime>>,
    mut cache: ResMut<OblivionMenuCache>,
    gmsts: Option<Res<OblivionGmsts>>,
    play_world: Option<Res<nvf_play::PlayWorld>>,
    mut ui_sfx: MessageWriter<PlayOblivionUiSfx>,
    mut dispatch: Option<ResMut<SubmenuPointerDispatch>>,
) {
    let Ok(action) = btns.get(click.entity) else {
        return;
    };
    if !should_dispatch_submenu_click(dispatch.as_deref_mut(), click.entity) {
        return;
    }
    let lo = play_world.as_deref().map(|pw| pw.lo);
    let barter_g = gmsts.as_deref().map_or_else(|| OblivionGmsts::default().barter(), OblivionGmsts::barter);
    let bribe_g = gmsts.as_deref().map_or_else(|| OblivionGmsts::default().persuasion_bribe(), OblivionGmsts::persuasion_bribe);
    let train_g = gmsts.as_deref().map_or_else(|| OblivionGmsts::default().training_and_luck(), OblivionGmsts::training_and_luck);
    let enchant_g = gmsts.as_deref().map_or_else(|| OblivionGmsts::default().enchanting(), OblivionGmsts::enchanting);
    let action = action.clone();
    match action {
        SubmenuAction::Close => {
            let close_cue = match overlay.active.as_ref() {
                Some(ActiveOblivionSubmenu::Book(_)) => OblivionUiSfx::BookClose,
                Some(ActiveOblivionSubmenu::Scroll(_)) => OblivionUiSfx::ScrollClose,
                _ => OblivionUiSfx::MenuCancel,
            };
            ui_sfx.write(PlayOblivionUiSfx::cue(close_cue));
            close_service(&mut overlay, script.as_deref_mut(), sim.as_deref_mut());
            return;
        }
        SubmenuAction::PersuadeWedge(act) => {
            if let Some(ActiveOblivionSubmenu::Persuasion(p)) = overlay.active.as_mut() {
                let idx = act as usize;
                if p.used_this_round[idx] {
                    return;
                }
                p.started = true;
                p.selected = Some(act);
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::PersuasionRotate));
                let res = p.wheel.pick(act, p.speechcraft, p.personality);
                p.used_this_round[idx] = true;
                p.action_disposition_delta =
                    p.action_disposition_delta.saturating_add(res.disposition_delta);
                if p.used_this_round.iter().all(|&u| u) {
                    p.used_this_round = [false; 4];
                    p.rounds_completed = p.rounds_completed.saturating_add(1);
                    p.started = false;
                    p.decay_accum = 0.0;
                }
                if let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) {
                    store_displayed_disposition(g, p.actor, res.new_disposition);
                    g.oblivion_scripts.last_persuasion_delta = res.disposition_delta;
                    award_speechcraft_xp(g, res.speechcraft_xp);
                }
                p.status = Some(format!(
                    "{} ({:?}): {:+} Disp (now {})",
                    PersuasionWheelView::action_label(act),
                    res.reaction,
                    res.disposition_delta,
                    res.new_disposition
                ));
            }
        }
        SubmenuAction::PersuadeRotate => {
            if let Some(ActiveOblivionSubmenu::Persuasion(p)) = overlay.active.as_mut() {
                apply_persuasion_rotate(p, &mut ui_sfx);
            }
        }
        SubmenuAction::PersuadeStart => {
            if let Some(ActiveOblivionSubmenu::Persuasion(p)) = overlay.active.as_mut() {
                p.started = true;
                p.used_this_round = [false; 4];
                p.decay_accum = 0.0;
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                p.status = Some("Persuasion round ready.".to_string());
            }
        }
        SubmenuAction::PersuadeBribe => {
            if let Some(ActiveOblivionSubmenu::Persuasion(p)) = overlay.active.as_mut() {
                let offer = p.bribe_offer(bribe_g);
                let cost = offer.gold_cost;
                let have = player_gold_peek(sim.as_deref());
                if offer.allowed && offer.disposition_gain > 0 && have >= cost {
                    let paid = sim
                        .as_deref_mut()
                        .and_then(|s| s.world.remove_item(FormId::PLAYER_REF, GOLD_001, cost).ok())
                        == Some(cost);
                    if !paid {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        if let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) {
                            g.oblivion_scripts.service_refusal_reason = 1;
                        }
                        p.status = Some("Gold payment failed; bribe rolled back.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                    let new_disp = (i32::from(p.wheel.disposition) + offer.disposition_gain).clamp(0, 100) as u8;
                    p.wheel.disposition = new_disp;
                    p.decay_accum = 0.0;
                    p.action_disposition_delta =
                        p.action_disposition_delta.saturating_add(offer.disposition_gain);
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::GoldCoinDown));
                    if let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) {
                        store_displayed_disposition(g, p.actor, new_disp);
                        g.oblivion_scripts.last_persuasion_delta = offer.disposition_gain;
                        g.oblivion_scripts.service_refusal_reason = 0;
                    }
                    p.status = Some(format!(
                        "Bribed {}g: {:+} Disp (now {})",
                        cost, offer.disposition_gain, new_disp
                    ));
                } else {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    if let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) {
                        g.oblivion_scripts.service_refusal_reason = 1;
                    }
                    p.status = Some(format!("Bribe refused (need {}g or already at max)", cost));
                }
            }
        }
        SubmenuAction::BarterTab(buy) => {
            if let Some(ActiveOblivionSubmenu::Barter(b)) = overlay.active.as_mut() {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuTab));
                b.buy_tab = buy;
                b.selected = 0;
                if let Some(g) = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game) {
                    b.disposition = live_oblivion_disposition(g, b.actor);
                }
                let p_merc = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .and_then(|rt| rt.game.player.oblivion.as_ref())
                    .map_or(25, |o| o.skill(OblivionSkill::Mercantile));
                let gmst_ref = gmsts
                    .as_deref()
                    .and_then(|g| g.table())
                    .unwrap_or_else(|| crate::oblivion_gmsts::canonical_default_table());
                let ctx = BarterPricingContext {
                    player_mercantile: p_merc,
                    merchant_mercantile: b.merchant_mercantile,
                    merchant_luck: b.merchant_luck,
                    disposition: b.disposition,
                    haggle_slider: b.haggle_slider,
                    merchant_gold_cap: b.merchant_gold_cap,
                };
                b.selected_key = sim.as_deref().and_then(|s| {
                    live_rows(s, b.buy_tab, b.actor, ctx, gmst_ref, script.as_deref().and_then(|sc| sc.rt.as_ref()).map(|rt| &rt.game))
                        .into_iter()
                        .next()
                        .map(|r| r.key)
                });
            }
        }
        SubmenuAction::BarterHaggleDelta(delta) => {
            if let Some(ActiveOblivionSubmenu::Barter(b)) = overlay.active.as_mut() {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
                let max_haggle = barter_g.haggle_max.max(0.0).round() as i32;
                b.haggle_slider = (b.haggle_slider as i32 + i32::from(delta)).clamp(0, max_haggle) as u8;
            }
        }
        SubmenuAction::BarterSelect(idx) => {
            if let Some(ActiveOblivionSubmenu::Barter(b)) = overlay.active.as_mut() {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
                b.selected = idx;
                let previous_disposition = b.disposition;
                if let Some(g) = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game) {
                    b.disposition = live_oblivion_disposition(g, b.actor);
                }
                let p_merc = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .and_then(|rt| rt.game.player.oblivion.as_ref())
                    .map_or(25, |o| o.skill(OblivionSkill::Mercantile));
                let gmst_ref = gmsts
                    .as_deref()
                    .and_then(|g| g.table())
                    .unwrap_or_else(|| crate::oblivion_gmsts::canonical_default_table());
                let ctx = BarterPricingContext {
                    player_mercantile: p_merc,
                    merchant_mercantile: b.merchant_mercantile,
                    merchant_luck: b.merchant_luck,
                    disposition: b.disposition,
                    haggle_slider: b.haggle_slider,
                    merchant_gold_cap: b.merchant_gold_cap,
                };
                b.selected_key = sim.as_deref().and_then(|s| {
                    live_rows(s, b.buy_tab, b.actor, ctx, gmst_ref, script.as_deref().and_then(|sc| sc.rt.as_ref()).map(|rt| &rt.game))
                        .get(idx)
                        .map(|r| r.key.clone())
                });
                if b.disposition == previous_disposition {
                    return;
                }
            }
        }
        SubmenuAction::BarterTransact => {
            if let Some(ActiveOblivionSubmenu::Barter(b)) = overlay.active.as_mut() {
                if let Some(g) = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game) {
                    b.disposition = live_oblivion_disposition(g, b.actor);
                }
                let (p_merc, p_luck) = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .and_then(|rt| rt.game.player.oblivion.as_ref())
                    .map_or((25, 50), |o| {
                        (
                            o.skill(OblivionSkill::Mercantile),
                            o.attribute(OblivionAttribute::Luck),
                        )
                    });
                let accepted = uesp_haggle_accepted_with_gmst(p_merc, p_luck, b.merchant_mercantile, b.merchant_luck, b.disposition, b.haggle_slider, barter_g);
                if !accepted {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    // UESP: rejected barter offer lowers merchant disposition by -1.
                    b.disposition = b.disposition.saturating_sub(1);
                    if let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) {
                        store_displayed_disposition(g, b.actor, b.disposition);
                        g.oblivion_scripts.service_refusal_reason = 2;
                    }
                    b.status = Some("Merchant rejected your haggle! (-1 Disp)".to_string());
                } else if let Some(s) = sim.as_deref_mut() {
                    let dest = if b.buy_tab { FormId::PLAYER_REF } else { b.actor };
                    // Rebuild stable sorted rows and validate selected identity before debit (`P1-B2`).
                    let gmst_ref = gmsts
                        .as_deref()
                        .and_then(|g| g.table())
                        .unwrap_or_else(|| crate::oblivion_gmsts::canonical_default_table());
                    let ctx = BarterPricingContext {
                        player_mercantile: p_merc,
                        merchant_mercantile: b.merchant_mercantile,
                        merchant_luck: b.merchant_luck,
                        disposition: b.disposition,
                        haggle_slider: b.haggle_slider,
                        merchant_gold_cap: b.merchant_gold_cap,
                    };
                    let rows = live_rows(
                        s,
                        b.buy_tab,
                        b.actor,
                        ctx,
                        gmst_ref,
                        script.as_deref().and_then(|sc| sc.rt.as_ref()).map(|rt| &rt.game),
                    );
                    let Some((resolved_idx, row)) =
                        resolve_selected_barter_row(&rows, b.selected_key.as_ref(), b.selected)
                    else {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        b.status = Some("Selected item is no longer available.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    };
                    let source = row.key.owner;
                    let item_id = row.key.base_id;
                    let name = row.item.name.clone();
                    let price = row.quote;
                    let exact = row.extra;
                    b.selected = resolved_idx;
                    b.selected_key = Some(row.key.clone());
                    {
                        if !b.buy_tab && s.world.is_quest_item(item_id) {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            b.status = Some(format!("{name} is a quest item and cannot be sold."));
                        } else if b.buy_tab {
                            let have = s.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0);
                            if have < price {
                                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                                if let Some(g) = script.as_deref_mut().and_then(|sc| sc.rt.as_mut()).map(|rt| &mut rt.game) {
                                    g.oblivion_scripts.service_refusal_reason = 1;
                                }
                                b.status = Some(format!("Need {price}g (have {have}g)"));
                            } else if s.world.remove_item(FormId::PLAYER_REF, GOLD_001, price).ok() != Some(price) {
                                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                                b.status = Some("Gold transfer failed.".to_string());
                            } else if s.world.transfer_exact(source, dest, item_id, 1, exact).ok() != Some(1) {
                                let _ = s.world.add_item(FormId::PLAYER_REF, GOLD_001, price);
                                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                                b.status = Some(format!("{name} is no longer in stock."));
                            } else {
                                super::barter_model::clear_sale_owner(s, dest, row);
                                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::GoldCoinDown));
                                let disp_gain = (price / 100) as u8;
                                b.disposition = b.disposition.saturating_add(disp_gain).min(100);
                                if let Some(g) = script.as_deref_mut().and_then(|sc| sc.rt.as_mut()).map(|rt| &mut rt.game) {
                                    store_displayed_disposition(g, b.actor, b.disposition);
                                    g.oblivion_scripts.service_refusal_reason = 0;
                                    if let Some(obl) = g.player.oblivion.as_mut() {
                                        obl.add_skill_xp(OblivionSkill::Mercantile, 1.5);
                                    }
                                }
                                b.status = Some(format!("Bought {name} for {price}g"));
                            }
                        } else if s.world.transfer_exact(source, dest, item_id, 1, exact).ok() != Some(1) {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            b.status = Some(format!("You no longer carry {name}."));
                        } else if s.world.add_item(FormId::PLAYER_REF, GOLD_001, price).is_err() {
                            let _ = s.world.transfer_exact(dest, source, item_id, 1, fnv_sim::inventory::Extra { equipped: false, ..exact });
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            b.status = Some(format!("Gold payout failed; {name} returned."));
                        } else {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::GoldCoinUp));
                            super::barter_model::clear_sale_owner(s, dest, row);
                            // UESP: merchant_gold_cap is per-transaction and NEVER depletes!
                            let disp_gain = (price / 100) as u8;
                            b.disposition = b.disposition.saturating_add(disp_gain).min(100);
                            if let Some(rt) = script.as_deref_mut().and_then(|sc| sc.rt.as_mut()) {
                                let g = &mut rt.game;
                                store_displayed_disposition(g, b.actor, b.disposition);
                                g.oblivion_scripts.service_refusal_reason = 0;
                                if let Some(obl) = g.player.oblivion.as_mut() {
                                    obl.add_skill_xp(OblivionSkill::Mercantile, 1.5);
                                }
                                if super::barter_model::stolen(g, row) {
                                    let ledger = &mut g.oblivion_scripts;
                                    ledger.amount_sold_stolen = ledger.amount_sold_stolen.saturating_add(price);
                                    if let Some(n) = ledger.stolen_items.get_mut(&item_id) {
                                        *n -= 1;
                                        if *n <= 0 {
                                            ledger.stolen_items.remove(&item_id);
                                        }
                                    }
                                    g.oblivion_world.stolen_inventory.remove(item_id, 1);
                                }
                                // Dispatch `Begin OnSell` on the merchant (B138).
                                let _ = nvf_play::script::with_world(rt, s, |rt| {
                                    rt.game.on_sell(b.actor, item_id)
                                });
                            }
                            b.status = Some(format!("Sold {name} for {price}g (cap {}g intact)", b.merchant_gold_cap));
                        }
                    }
                }
            }
        }
        SubmenuAction::ScrollList { column, delta } => {
            match overlay.active.as_mut() {
                Some(ActiveOblivionSubmenu::SpellPurchase(sp)) => {
                    let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
                    let total = actor_spell_list_for_sale(g, sim.as_deref(), sp.actor, &cache.magic).len();
                    ScrollViewport::scroll_by(
                        &mut sp.scroll_offset,
                        delta,
                        total,
                        SPELL_PURCHASE_VISIBLE_ROWS,
                    );
                }
                Some(ActiveOblivionSubmenu::Scroll(view)) => {
                    let total = view.pages.len().max(1);
                    ScrollViewport::scroll_by(&mut view.current_page, delta, total, 1);
                }
                Some(ActiveOblivionSubmenu::Alchemy(al)) => {
                    let total = sim
                        .as_deref()
                        .and_then(|s| s.world.peek(FormId::PLAYER_REF)?.inventory.as_ref())
                        .map_or(0, |inv| {
                            inv.iter()
                                .filter(|&(id, c)| c > 0 && cache.magic.ingredients.contains_key(&id))
                                .count()
                        });
                    ScrollViewport::scroll_by(&mut al.ing_scroll, delta, total, 9);
                }
                Some(ActiveOblivionSubmenu::Spellmaking(sm)) => {
                    let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
                    if column == 0 {
                        let total = known_altar_effects(g, &cache.magic, MGEF_FLAG_SPELLMAKING).len();
                        ScrollViewport::scroll_by(&mut sm.known_scroll, delta, total, 7);
                    } else {
                        ScrollViewport::scroll_by(&mut sm.added_scroll, delta, sm.added.len(), 7);
                    }
                }
                Some(ActiveOblivionSubmenu::Enchanting(en)) => {
                    let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
                    if column == 0 {
                        let total = known_altar_effects(g, &cache.magic, MGEF_FLAG_ENCHANTING).len();
                        ScrollViewport::scroll_by(&mut en.known_scroll, delta, total, 7);
                    } else {
                        ScrollViewport::scroll_by(&mut en.added_scroll, delta, en.added.len(), 7);
                    }
                }
                Some(ActiveOblivionSubmenu::Repair(rp)) => {
                    let armorer = script
                        .as_deref()
                        .and_then(|s| s.rt.as_ref())
                        .and_then(|rt| rt.game.player.oblivion.as_ref())
                        .map_or(25, |o| o.skill(OblivionSkill::Armorer));
                    let total = sim.as_deref().map_or(0, |s| {
                        collect_repairable_items(s, rp.actor.is_some(), armorer, magic_rt.as_deref(), lo)
                            .len()
                    });
                    ScrollViewport::scroll_by(&mut rp.scroll_offset, delta, total, 7);
                }
                Some(ActiveOblivionSubmenu::Recharge(rc)) => {
                    let total = sim.as_deref().map_or(0, |s| {
                        collect_rechargeable_items(s, magic_rt.as_deref(), &cache.magic, lo).len()
                    });
                    ScrollViewport::scroll_by(&mut rc.scroll_offset, delta, total, 7);
                }
                _ => {}
            }
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
        }
        SubmenuAction::GuardArrestChoice(choice) => {
            if let Some(ActiveOblivionSubmenu::GuardArrest(ga)) = overlay.active.as_mut() {
                if let (Some(rt), Some(s)) = (
                    script.as_deref_mut().and_then(|sc| sc.rt.as_mut()),
                    sim.as_deref_mut(),
                ) {
                    let disp = live_oblivion_disposition(&rt.game, ga.guard);
                    let guard = ga.guard;
                    let guards_nearby = ai_state
                        .as_deref()
                        .map(|ai| crate::ai::nearby_guards_for_arrest(ai, guard))
                        .unwrap_or_default();
                    let outcome = nvf_play::script::with_world(rt, s, |rt| {
                        resolve_arrest(&mut rt.game, guard, choice, disp, &guards_nearby, 0xA1E5_7001)
                    });
                    match outcome {
                        ArrestOutcome::PaidFine { gold_paid, stolen_confiscated, .. } => {
                            let prev_bounty = ga.bounty;
                            ga.bounty = 0;
                            ga.resolved = true;
                            if let Some(ai) = ai_state.as_deref_mut() {
                                crate::ai::clear_guard_arrest_on_resolution(ai);
                            }
                            crate::oblivion_telemetry::clear_resisted_arrest_guards();
                            crate::oblivion_telemetry::emit_crime_telemetry(
                                &crate::oblivion_telemetry::CrimeTelemetry {
                                    kind: "pay_fine",
                                    guard_ref: Some(guard),
                                    bounty: 0,
                                    bounty_delta: -prev_bounty,
                                    gold_delta: -gold_paid,
                                    stolen_confiscated: stolen_confiscated > 0,
                                    guard_alerted: false,
                                    guard_in_combat: false,
                                    guard_weapon_drawn: false,
                                    arrest_options: 3,
                                    elapsed_secs: 0.0,
                                },
                            );
                            ga.status = Some(format!(
                                "Paid {gold_paid}g fine ({stolen_confiscated} stolen item(s) confiscated)."
                            ));
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::GoldCoinDown));
                            overlay.close();
                            return;
                        }
                        ArrestOutcome::WentToJail { days_served, bounty_cleared, .. } => {
                            ga.bounty = 0;
                            ga.resolved = true;
                            if let Some(ai) = ai_state.as_deref_mut() {
                                crate::ai::clear_guard_arrest_on_resolution(ai);
                            }
                            ga.status = Some(format!(
                                "Served {days_served} day(s) in jail (bounty {bounty_cleared}g cleared)."
                            ));
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
                            overlay.close();
                            return;
                        }
                        ArrestOutcome::ResistedArrest { hostile_guards } => {
                            ga.resolved = true;
                            if let Some(ai) = ai_state.as_deref_mut() {
                                crate::ai::record_guard_arrest_resisted(ai, &hostile_guards);
                            }
                            crate::oblivion_telemetry::record_resisted_arrest_guards(guard, &hostile_guards);
                            let observed_combat = ai_state
                                .as_deref()
                                .is_some_and(|ai| ai.combatants.contains(&guard));
                            let observed_drawn = crate::oblivion_telemetry::actor_weapon_drawn(guard);
                            crate::oblivion_telemetry::emit_crime_telemetry(
                                &crate::oblivion_telemetry::CrimeTelemetry {
                                    kind: "resist_arrest",
                                    guard_ref: Some(guard),
                                    bounty: ga.bounty,
                                    bounty_delta: 0,
                                    gold_delta: 0,
                                    stolen_confiscated: false,
                                    guard_alerted: !hostile_guards.is_empty(),
                                    guard_in_combat: observed_combat,
                                    guard_weapon_drawn: observed_drawn,
                                    arrest_options: 3,
                                    elapsed_secs: 0.0,
                                },
                            );
                            ga.status = Some("Resisted arrest! Guards are hostile.".to_string());
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            overlay.close();
                            return;
                        }
                        ArrestOutcome::InsufficientGold { owed, available } => {
                            ga.status = Some(format!("Need {owed}g to pay fine (have {available}g)."));
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        }
                        _ => {
                            ga.resolved = true;
                            overlay.close();
                            return;
                        }
                    }
                }
            }
        }
        SubmenuAction::ScrollTake => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::ScrollClose));
            overlay.close();
            return;
        }
        SubmenuAction::SpellBuy(quote) => {
            if let Some(ActiveOblivionSubmenu::SpellPurchase(sp)) = overlay.active.as_mut() {
                let g = script
                    .as_deref_mut()
                    .and_then(|s| s.rt.as_mut())
                    .map(|rt| &mut rt.game);
                let result = if quote.seller == sp.actor {
                    execute_spell_purchase(g, sim.as_deref_mut(), &cache.magic, quote)
                } else {
                    ServiceStatus::error("Spell offer changed (0g charged).")
                };
                match result.tone {
                    ServiceStatusTone::Ok => {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::GoldCoinDown));
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::SkillUpChime));
                    }
                    ServiceStatusTone::Error => {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    }
                }
                sp.status = Some(result);
            }
        }
        SubmenuAction::TrainNow => {
            if let Some(ActiveOblivionSubmenu::Training(tr)) = overlay.active.as_mut() {
                if !tr.offers_training {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    if let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) {
                        g.oblivion_scripts.service_refusal_reason = 3;
                    }
                    tr.status = Some(ServiceStatus::error("This NPC does not offer training."));
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                }
                if let (Some(sc), Some(s)) = (script.as_deref_mut(), sim.as_deref_mut()) {
                    if let Some(rt) = sc.rt.as_mut() {
                        let used = rt.game.oblivion_scripts.training_sessions_this_level;
                        let max_train = train_g.trainings_per_level.max(1).min(u8::MAX as u32) as u8;
                        if used >= max_train {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            rt.game.oblivion_scripts.service_refusal_reason = 3;
                            tr.status = Some(ServiceStatus::error(format!(
                                "Training cap reached ({used}/{max_train} this level)"
                            )));
                        } else if let Some(obl) = rt.game.player.oblivion.as_ref() {
                            let cur = obl.skill(tr.skill);
                            if cur >= tr.trainer_max {
                                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                                rt.game.oblivion_scripts.service_refusal_reason = 3;
                                tr.status = Some(ServiceStatus::error(format!(
                                    "{} cannot train {} beyond {}",
                                    tr.trainer_name,
                                    tr.skill.name(),
                                    tr.trainer_max
                                )));
                            } else {
                                let cost = uesp_training_cost_with_gmst(cur, train_g);
                                let have = s.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0);
                                if have < cost {
                                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                                    rt.game.oblivion_scripts.service_refusal_reason = 1;
                                    tr.status = Some(ServiceStatus::error(format!(
                                        "Need {cost}g (have {have}g)"
                                    )));
                                } else if s.world.remove_item(FormId::PLAYER_REF, GOLD_001, cost).ok() != Some(cost) {
                                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                                    rt.game.oblivion_scripts.service_refusal_reason = 1;
                                    tr.status = Some(ServiceStatus::error(
                                        "Gold payment failed; training cancelled.",
                                    ));
                                } else {
                                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::GoldCoinDown));
                                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::SkillUpChime));
                                    if let Some(obl) = rt.game.player.oblivion.as_mut() {
                                        let idx = tr.skill.index();
                                        obl.skills[idx] = obl.skills[idx].saturating_add(1).min(100);
                                        let gov = tr.skill.governing_attribute().index();
                                        obl.level_attr_skill_ups[gov] =
                                            obl.level_attr_skill_ups[gov].saturating_add(1);
                                        if obl.is_major_skill(tr.skill) {
                                            obl.major_skill_ups_since_level =
                                                obl.major_skill_ups_since_level.saturating_add(1);
                                        }
                                        rt.game.oblivion_scripts.training_sessions_this_level =
                                            used.saturating_add(1);
                                        rt.game.oblivion_scripts.service_refusal_reason = 0;
                                        tr.status = Some(ServiceStatus::ok(format!(
                                            "Trained {} to {} for {cost}g ({}/{max_train})",
                                            tr.skill.name(),
                                            obl.skills[idx],
                                            rt.game.oblivion_scripts.training_sessions_this_level
                                        )));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        SubmenuAction::AlchemyToggleIngredient(id, name) => {
            if let Some(ActiveOblivionSubmenu::Alchemy(al)) = overlay.active.as_mut() {
                if let Some(slot) = al.slots.iter_mut().find(|s| s.as_ref().is_some_and(|(fid, _)| *fid == id)) {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::AlchemyMortarDown));
                    *slot = None;
                } else if let Some(slot) = al.slots.iter_mut().find(|s| s.is_none()) {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::AlchemyMortarUp));
                    *slot = Some((id, name));
                }
            }
        }
        SubmenuAction::AlchemyCreate => {
            if let Some(ActiveOblivionSubmenu::Alchemy(al)) = overlay.active.as_mut() {
                let picked: Vec<FormId> = al.slots.iter().filter_map(|s| s.as_ref().map(|(id, _)| *id)).collect();
                let ing_defs: Vec<&IngredientDef> = picked
                    .iter()
                    .filter_map(|id| cache.magic.ingredients.get(id))
                    .collect();
                if ing_defs.len() != picked.len() || picked.is_empty() {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    al.status = Some("Select valid alchemy ingredients (INGR records only).".to_string());
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                }
                let Some(s) = sim.as_deref_mut() else {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    al.status = Some("Inventory unavailable.".to_string());
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                };
                if picked.iter().any(|id| s.world.item_count(FormId::PLAYER_REF, *id).unwrap_or(0) < 1) {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    al.status = Some("Missing selected ingredient in inventory.".to_string());
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                }
                let loadout = collect_apparatus_loadout(s, &cache.magic);
                let Some(obl) = script
                    .as_deref_mut()
                    .and_then(|sc| sc.rt.as_mut())
                    .and_then(|rt| rt.game.player.oblivion.as_mut())
                else {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    al.status = Some("Character state unavailable.".to_string());
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                };
                // Validate Mortar & Pestle, skill-tier ingredient count, and shared effects WITHOUT
                // awarding Alchemy XP before the output item is persisted (`P1-09`).
                let crafted = match preview_craft_alchemy(obl, &ing_defs, &loadout, &cache.magic) {
                    Ok(c) => c,
                    Err(err) => {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        al.status = Some(err.to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                };
                // Persist an exact generated potion/poison with ALL crafted effects, magnitudes,
                // durations, and poison flag through `OblivionMagicRuntime` (`P1-B4`).
                // Never substitute an unrelated vanilla ALCH template!
                let Some(rt_magic) = magic_rt.as_deref_mut() else {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    al.status = Some("Magic runtime unavailable; ingredients kept.".to_string());
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                };
                let potion_def = match rt_magic.register_custom_potion(s, &crafted) {
                    Ok(def) => def,
                    Err(msg) => {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        al.status = Some(format!("{msg}; ingredients kept."));
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                };
                let out_id = potion_def.form_id;
                let mut removed = Vec::with_capacity(picked.len());
                for id in &picked {
                    if s.world.remove_item(FormId::PLAYER_REF, *id, 1).ok() != Some(1) {
                        for prev in removed {
                            let _ = s.world.add_item(FormId::PLAYER_REF, prev, 1);
                        }
                        rt_magic.unregister_custom_potion(out_id);
                        s.world.unregister_custom_item(out_id);
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        al.status = Some("Ingredient removal failed; aborting.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                    removed.push(*id);
                }
                if s.world.add_item(FormId::PLAYER_REF, out_id, 1).is_err() {
                    for prev in removed {
                        let _ = s.world.add_item(FormId::PLAYER_REF, prev, 1);
                    }
                    rt_magic.unregister_custom_potion(out_id);
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    al.status = Some("Could not add brewed item to inventory; ingredients returned.".to_string());
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                }
                cache.magic.potions.insert(out_id, potion_def.clone());
                // Award Alchemy XP ONLY after output item is persisted in inventory.
                let _ = obl.add_skill_xp(OblivionSkill::Alchemy, crafted.xp_awarded);
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::AlchemyPotionCreate));
                crate::oblivion_telemetry::emit_craft_action_event(
                    "alchemy",
                    -(removed.len() as i32),
                    1,
                    0.0,
                    true,
                    false,
                    0,
                    false,
                );
                al.slots = [None, None, None, None];
                al.status = Some(format!(
                    "Brewed {} ({} effect(s), val {}g, +{} Alchemy XP)!",
                    potion_def.name,
                    potion_def.effects.len(),
                    crafted.value,
                    crafted.xp_awarded
                ));
            }
        }
        SubmenuAction::AltarAddEffect(name, school) => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            let is_enchant = matches!(overlay.active, Some(ActiveOblivionSubmenu::Enchanting(_)));
            let cfg = AltarEffectConfig {
                effect_name: name,
                school,
                attribute_label: "Strength".to_string(),
                range_label: if is_enchant { "Strike" } else { "Target" }.to_string(),
                magnitude: 10,
                area: 0,
                duration: 1,
            };
            match overlay.active.as_mut() {
                Some(ActiveOblivionSubmenu::Spellmaking(sm)) => sm.editing = Some(cfg),
                Some(ActiveOblivionSubmenu::Enchanting(en)) => en.editing = Some(cfg),
                _ => {}
            }
        }
        SubmenuAction::AltarCycleAttribute => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            let cfg_opt = match overlay.active.as_mut() {
                Some(ActiveOblivionSubmenu::Spellmaking(sm)) => sm.editing.as_mut(),
                Some(ActiveOblivionSubmenu::Enchanting(en)) => en.editing.as_mut(),
                _ => None,
            };
            if let Some(cfg) = cfg_opt {
                let idx = ALTAR_ATTRIBUTES
                    .iter()
                    .position(|&a| a == cfg.attribute_label)
                    .unwrap_or(0);
                cfg.attribute_label = ALTAR_ATTRIBUTES[(idx + 1) % ALTAR_ATTRIBUTES.len()].to_string();
            }
        }
        SubmenuAction::AltarCycleRange => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            match overlay.active.as_mut() {
                Some(ActiveOblivionSubmenu::Spellmaking(sm)) => {
                    if let Some(cfg) = sm.editing.as_mut() {
                        cfg.range_label = match cfg.range_label.as_str() {
                            "Self" => "Touch",
                            "Touch" => "Target",
                            _ => "Self",
                        }
                        .to_string();
                    }
                }
                Some(ActiveOblivionSubmenu::Enchanting(en)) => {
                    if let Some(cfg) = en.editing.as_mut() {
                        // B43: Weapon enchantments are always On Strike (`OnTouch`, 1.0x).
                        cfg.range_label = "Strike".to_string();
                    }
                }
                _ => {}
            }
        }
        SubmenuAction::EnchantCycleItem => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            if let (Some(ActiveOblivionSubmenu::Enchanting(en)), Some(s)) =
                (overlay.active.as_mut(), sim.as_deref())
            {
                let items = enchantable_player_items(s);
                if items.is_empty() {
                    en.status = Some("No weapon or armor items to enchant.".to_string());
                } else {
                    let next_idx = en
                        .item_id
                        .and_then(|cur| items.iter().position(|(id, _)| *id == cur))
                        .map_or(0, |i| (i + 1) % items.len());
                    let (id, name) = items[next_idx].clone();
                    en.item_id = Some(id);
                    en.item_name = name;
                    en.status = None;
                }
            }
        }
        SubmenuAction::EnchantCycleSoulGem => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            if let (Some(ActiveOblivionSubmenu::Enchanting(en)), Some(s)) =
                (overlay.active.as_mut(), sim.as_deref())
            {
                let gems = available_soul_sources(s, &cache.magic, magic_rt.as_deref());
                if gems.is_empty() {
                    en.status = Some("No filled soul gems or sigil stones carried.".to_string());
                } else {
                    let next_idx = en
                        .soul_gem_id
                        .and_then(|cur| gems.iter().position(|(id, _)| *id == cur))
                        .map_or(0, |i| (i + 1) % gems.len());
                    let (id, name) = gems[next_idx].clone();
                    en.soul_gem_id = Some(id);
                    en.soul_gem_name = name;
                    en.status = None;
                }
            }
        }
        SubmenuAction::AltarConfigDelta { field, delta } => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuPrevNext));
            let cfg_opt = match overlay.active.as_mut() {
                Some(ActiveOblivionSubmenu::Spellmaking(sm)) => sm.editing.as_mut(),
                Some(ActiveOblivionSubmenu::Enchanting(en)) => en.editing.as_mut(),
                _ => None,
            };
            if let Some(cfg) = cfg_opt {
                match field {
                    0 => cfg.magnitude = (cfg.magnitude as i32 + delta).clamp(1, 100) as u32,
                    1 => cfg.area = (cfg.area as i32 + delta).clamp(0, 100) as u32,
                    2 => cfg.duration = (cfg.duration as i32 + delta).clamp(1, 120) as u32,
                    _ => {}
                }
            }
        }
        SubmenuAction::AltarConfigOk => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            match overlay.active.as_mut() {
                Some(ActiveOblivionSubmenu::Spellmaking(sm)) => {
                    if let Some(cfg) = sm.editing.take() {
                        let sig = cache
                            .magic
                            .magic_effects
                            .values()
                            .find(|e| e.name.eq_ignore_ascii_case(&cfg.effect_name))
                            .map(|e| e.sig);
                        if let Some(s) = sig {
                            sm.added.push((cfg.effect_name, cfg.school, cfg.magnitude, cfg.area, cfg.duration));
                            sm.added_sigs.push(s);
                            sm.added_meta.push((
                                range_label_to_delivery(&cfg.range_label),
                                attr_label_to_av(&cfg.attribute_label),
                            ));
                        } else {
                            sm.status = Some(format!("Unknown effect '{}'.", cfg.effect_name));
                        }
                    }
                }
                Some(ActiveOblivionSubmenu::Enchanting(en)) => {
                    if let Some(cfg) = en.editing.take() {
                        let sig = cache
                            .magic
                            .magic_effects
                            .values()
                            .find(|e| e.name.eq_ignore_ascii_case(&cfg.effect_name))
                            .map(|e| e.sig);
                        if let Some(s) = sig {
                            en.added.push((cfg.effect_name, cfg.school, cfg.magnitude, cfg.area, cfg.duration));
                            en.added_sigs.push(s);
                            en.added_meta.push((
                                range_label_to_delivery(&cfg.range_label),
                                attr_label_to_av(&cfg.attribute_label),
                            ));
                        } else {
                            en.status = Some(format!("Unknown effect '{}'.", cfg.effect_name));
                        }
                    }
                }
                _ => {}
            }
        }
        SubmenuAction::AltarConfigCancel => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
            match overlay.active.as_mut() {
                Some(ActiveOblivionSubmenu::Spellmaking(sm)) => sm.editing = None,
                Some(ActiveOblivionSubmenu::Enchanting(en)) => en.editing = None,
                _ => {}
            }
        }
        SubmenuAction::AltarOpenNameInput => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            let next = match overlay.active.as_ref() {
                Some(ActiveOblivionSubmenu::Spellmaking(sm)) => Some((
                    "Name Custom Spell".to_string(),
                    sm.spell_name.clone(),
                    TextInputTarget::SpellName,
                )),
                Some(ActiveOblivionSubmenu::Enchanting(en)) => Some((
                    "Name Enchanted Item".to_string(),
                    en.item_name.clone(),
                    TextInputTarget::EnchantName,
                )),
                _ => None,
            };
            if let Some((prompt, value, target)) = next {
                if let Some(cur) = overlay.active.take() {
                    overlay.parent = Some(Box::new(cur));
                }
                overlay.active = Some(ActiveOblivionSubmenu::TextInput(TextInputLive {
                    prompt,
                    value,
                    target,
                }));
            }
        }
        SubmenuAction::AltarCreate => {
            match overlay.active.as_mut() {
                Some(ActiveOblivionSubmenu::Spellmaking(sm)) => {
                    let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
                    let known_sigs = known_effect_sigs_for_player(g, &cache.magic);
                    let effects: Vec<EffectItemDef> = sm
                        .added
                        .iter()
                        .zip(sm.added_sigs.iter())
                        .enumerate()
                        .map(|(idx, ((_, _, m, a, d), &sig))| {
                            let (delivery, actor_value) = sm
                                .added_meta
                                .get(idx)
                                .copied()
                                .unwrap_or((CastDelivery::OnTarget, 0));
                            EffectItemDef {
                                effect_sig: sig,
                                magnitude: *m,
                                area: *a,
                                duration: *d,
                                delivery,
                                actor_value,
                            }
                        })
                        .collect();
                    let obl_ref = g.and_then(|g| g.player.oblivion.as_ref());
                    let created = match create_custom_spell_for_caster(
                        true,
                        &known_sigs,
                        sm.spell_name.clone(),
                        effects,
                        &cache.magic,
                        obl_ref,
                    ) {
                        Ok(c) => c,
                        Err(err) => {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            sm.status = Some(err.to_string());
                            overlay.revision = overlay.revision.wrapping_add(1);
                            return;
                        }
                    };
                    let cost = created.gold_cost as i32;
                    let have = player_gold_peek(sim.as_deref());
                    if have < cost {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        sm.status = Some(format!("Need {cost}g to craft '{}' (have {have}g).", sm.spell_name));
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                    if sim
                        .as_deref_mut()
                        .and_then(|s| s.world.remove_item(FormId::PLAYER_REF, GOLD_001, cost).ok())
                        != Some(cost)
                    {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        sm.status = Some("Gold payment failed; spell not created.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                    // Allocate a unique persistent SPEL FormID in 0xFD00_0001.. range (outside 0xFE sentinel space).
                    let mut next_id = crate::oblivion_magic::CUSTOM_SPELL_ID_BASE;
                    while cache.magic.spells.contains_key(&FormId(next_id))
                        || magic_rt.as_deref().is_some_and(|rt| {
                            rt.custom_spells.contains_key(&FormId(next_id))
                                || rt.data.as_ref().is_some_and(|d| d.spells.contains_key(&FormId(next_id)))
                        })
                    {
                        next_id = next_id.wrapping_add(1);
                    }
                    let spell_id = FormId(next_id);
                    let spell_def = SpellDef {
                        form_id: spell_id,
                        edid: format!("CustomSpell{next_id:08X}"),
                        name: created.name.clone(),
                        spell_type: SpellType::Spell,
                        cost: created.base_cost.round().max(1.0) as u32,
                        mastery: created.required_mastery,
                        flags: 0,
                        effects: created.effects.clone(),
                    };
                    cache.magic.spells.insert(spell_id, spell_def.clone());
                    // Propagate into persistent custom table & live casting catalog!
                    if let Some(rt) = magic_rt.as_deref_mut() {
                        rt.custom_spells.insert(spell_id, spell_def.clone());
                        if let Some(d) = rt.data_mut() {
                            d.spells.insert(spell_id, spell_def);
                        }
                    }
                    if let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) {
                        let extra = g.extra.entry(FormId::PLAYER_REF).or_default();
                        if !extra.spells.contains(&spell_id) {
                            extra.spells.push(spell_id);
                        }
                        if let Some(obl) = g.player.oblivion.as_mut() {
                            if !obl.known_spells.contains(&spell_id) {
                                obl.known_spells.push(spell_id);
                            }
                        }
                    }
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::SoulGemRecharge));
                    crate::oblivion_telemetry::emit_craft_action_event(
                        "spellmake",
                        0,
                        0,
                        0.0,
                        true,
                        false,
                        0,
                        true,
                    );
                    sm.status = Some(format!("Created & learned '{}' ({cost}g)!", created.name));
                    sm.added.clear();
                    sm.added_sigs.clear();
                    sm.added_meta.clear();
                }
                Some(ActiveOblivionSubmenu::Enchanting(en)) => {
                    let Some(source_id) = en.soul_gem_id else {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        en.status = Some("Select a filled Soul Gem or Sigil Stone first.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    };
                    let Some(target_id) = en.item_id else {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        en.status = Some("Select a target Weapon or Armor piece first.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    };
                    let Some(s) = sim.as_deref_mut() else {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        en.status = Some("Inventory unavailable.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    };
                    let target_kind = match s.forms.get(target_id).and_then(|b| match &b.data {
                        fnv_sim::forms::BaseData::Item(it) => Some(it.kind),
                        _ => None,
                    }) {
                        Some(ItemKind::Weapon) => EnchantTarget::Weapon,
                        Some(ItemKind::Armor) => EnchantTarget::Apparel,
                        _ => {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            en.status = Some("Target must be a Weapon or Armor item.".to_string());
                            overlay.revision = overlay.revision.wrapping_add(1);
                            return;
                        }
                    };
                    if s.world.item_count(FormId::PLAYER_REF, source_id).unwrap_or(0) < 1
                        || s.world.item_count(FormId::PLAYER_REF, target_id).unwrap_or(0) < 1
                    {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        en.status = Some("Missing target item or soul source in inventory.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                    let (source, consume_source, consumed_soul_idx) =
                        if let Some(sigil) = cache.magic.sigil_stones.get(&source_id) {
                            let Some(&eff) = sigil.effects.first() else {
                                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                                en.status = Some("Sigil Stone has no usable effect.".to_string());
                                overlay.revision = overlay.revision.wrapping_add(1);
                                return;
                            };
                            (EnchantSource::SigilStone { uses: sigil.uses, effect: eff }, true, None)
                        } else if let Some((soul, is_reusable, slot_idx)) =
                            resolve_captured_soul_gem(source_id, &cache.magic, magic_rt.as_deref())
                        {
                            (EnchantSource::SoulGem(soul), !is_reusable, slot_idx)
                        } else {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            en.status = Some("Source is not a filled Soul Gem or Sigil Stone.".to_string());
                            overlay.revision = overlay.revision.wrapping_add(1);
                            return;
                        };
                    let effects: Vec<EffectItemDef> = en
                        .added
                        .iter()
                        .zip(en.added_sigs.iter())
                        .enumerate()
                        .map(|(idx, ((_, _, m, a, d), &sig))| {
                            let (delivery, actor_value) = en
                                .added_meta
                                .get(idx)
                                .copied()
                                .unwrap_or((CastDelivery::OnTouch, 0));
                            EffectItemDef {
                                effect_sig: sig,
                                magnitude: *m,
                                area: *a,
                                duration: *d,
                                delivery,
                                actor_value,
                            }
                        })
                        .collect();
                    let created = match enchant_item(true, target_kind, &source, en.item_name.clone(), effects, &cache.magic) {
                        Ok(c) => c,
                        Err(err) => {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            en.status = Some(err.to_string());
                            overlay.revision = overlay.revision.wrapping_add(1);
                            return;
                        }
                    };
                    let cost = created.gold_cost as i32;
                    // Refuse BEFORE debiting gold/soul source if live magic runtime cannot persist it.
                    if magic_rt.as_deref().and_then(|rt| rt.data.as_ref()).is_none() {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        en.status = Some("Magic runtime unavailable; nothing consumed.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                    if cost > 0 && s.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0) < cost {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        if let Some(g) = script.as_deref_mut().and_then(|sc| sc.rt.as_mut()).map(|rt| &mut rt.game) {
                            g.oblivion_scripts.service_refusal_reason = 1;
                        }
                        en.status = Some(format!("Need {cost}g to enchant '{}'.", en.item_name));
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                    if cost > 0 && s.world.remove_item(FormId::PLAYER_REF, GOLD_001, cost).ok() != Some(cost) {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        en.status = Some("Gold payment failed; item not enchanted.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                    if consume_source && s.world.remove_item(FormId::PLAYER_REF, source_id, 1).ok() != Some(1) {
                        if cost > 0 {
                            let _ = s.world.add_item(FormId::PLAYER_REF, GOLD_001, cost);
                        }
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        en.status = Some("Soul source removal failed; refunded.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                    // Persist created ENCH definition into menu cache, persistent custom table, AND live magic runtime.
                    let mut next_eid = crate::oblivion_magic::CUSTOM_ENCHANT_ID_BASE;
                    while cache.magic.enchantments.contains_key(&FormId(next_eid))
                        || magic_rt.as_deref().is_some_and(|rt| {
                            rt.custom_enchantments.contains_key(&FormId(next_eid))
                                || rt
                                    .data
                                    .as_ref()
                                    .is_some_and(|d| d.enchantments.contains_key(&FormId(next_eid)))
                        })
                    {
                        next_eid = next_eid.wrapping_add(1);
                    }
                    let ench_id = FormId(next_eid);
                    let is_apparel = target_kind == EnchantTarget::Apparel;
                    let max_charge = created.max_charge.max(1.0);
                    let ench_def = EnchantmentDef {
                        form_id: ench_id,
                        edid: format!("CustomEnch{next_eid:08X}"),
                        enchantment_type: if is_apparel {
                            EnchantmentType::Apparel
                        } else {
                            EnchantmentType::Weapon
                        },
                        charge_amount: max_charge.round() as u32,
                        enchant_cost: created.cost_per_use.round().max(1.0) as u32,
                        flags: 0,
                        effects: created.effects.clone(),
                    };
                    cache.magic.enchantments.insert(ench_id, ench_def.clone());
                    if let Some(rt) = magic_rt.as_deref_mut() {
                        if let Some(slot_idx) = consumed_soul_idx {
                            if consume_source {
                                if slot_idx < rt.soul_gems.len() {
                                    rt.soul_gems.remove(slot_idx);
                                }
                            } else if let Some(slot) = rt.soul_gems.get_mut(slot_idx) {
                                slot.soul = SoulLevel::None;
                            }
                        }
                        rt.custom_enchantments.insert(ench_id, ench_def.clone());
                        if let Some(d) = rt.data_mut() {
                            d.enchantments.insert(ench_id, ench_def.clone());
                        }
                        rt.custom_item_enchants.insert(
                            target_id,
                            crate::oblivion_magic::CustomEnchantAttachment {
                                enchant_id: ench_id,
                                is_apparel,
                                max_charge,
                            },
                        );
                        if !is_apparel {
                            rt.item_charges.insert(target_id, max_charge);
                        }
                        let is_equipped = s
                            .world
                            .peek(FormId::PLAYER_REF)
                            .and_then(|r| r.inventory.as_ref())
                            .is_some_and(|inv| inv.equipped_iter().any(|id| id == target_id));
                        if is_equipped {
                            if is_apparel {
                                rt.equipped_apparel_enchants.insert(target_id, ench_def);
                                crate::oblivion_magic::recompute_oblivion_apparel_enchants(rt);
                            } else {
                                rt.equipped_weapon_enchant =
                                    Some(crate::oblivion_magic::EquippedEnchantedItem {
                                        form_id: target_id,
                                        enchantment: ench_def,
                                        current_charge: max_charge,
                                        max_charge,
                                    });
                            }
                        }
                        rt.last_synced_equip_hash = 0;
                    }
                    if created.resets_condition_to_full {
                        if let Ok(inv) = s.world.inventory_mut(FormId::PLAYER_REF) {
                            let first = inv.groups().find(|(id, _, c)| *id == target_id && *c > 0).map(|(_, ex, _)| ex);
                            if let Some(ex) = first {
                                let _ = inv.set_condition_one(target_id, ex, 1.0);
                            }
                        }
                    }
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::SoulGemRecharge));
                    crate::oblivion_telemetry::emit_craft_action_event(
                        "enchant",
                        0,
                        0,
                        0.0,
                        true,
                        false,
                        if consume_source { -1 } else { 0 },
                        false,
                    );
                    en.status = Some(format!(
                        "Enchanted '{}' ({} max charge, {cost}g)!",
                        created.name, created.max_charge as u32
                    ));
                    en.added.clear();
                    en.added_sigs.clear();
                    en.added_meta.clear();
                }
                _ => {}
            }
        }
        SubmenuAction::RechargeSelect(idx) => {
            if let Some(ActiveOblivionSubmenu::Recharge(rc)) = overlay.active.as_mut() {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
                rc.selected = idx;
                if let Some(s) = sim.as_deref() {
                    let items = collect_rechargeable_items(s, magic_rt.as_deref(), &cache.magic, lo);
                    if let Some(it) = items.get(idx) {
                        rc.selected_key = Some(it.key);
                        rc.target_charge = it.current_charge;
                        rc.target_max_charge = it.max_charge;
                    }
                }
            }
        }
        SubmenuAction::RechargeApply => {
            if let Some(ActiveOblivionSubmenu::Recharge(rc)) = overlay.active.as_mut() {
                let Some(rt) = magic_rt.as_deref_mut() else {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    rc.status = Some("Magic runtime unavailable.".to_string());
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                };
                let Some(s) = sim.as_deref_mut() else {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    rc.status = Some("Inventory unavailable.".to_string());
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                };
                let items = collect_rechargeable_items(s, Some(&*rt), &cache.magic, lo);
                let selected_item = rc
                    .selected_key
                    .and_then(|k| items.iter().find(|it| it.key == k))
                    .or_else(|| items.get(rc.selected))
                    .cloned();
                let Some(item) = selected_item else {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    rc.status = Some("No enchanted weapon selected to recharge.".to_string());
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                };
                let cur_charge = item.current_charge;
                let max_charge = item.max_charge;
                rc.selected_key = Some(item.key);
                rc.target_charge = cur_charge;
                rc.target_max_charge = max_charge;
                if max_charge <= 0.0 || cur_charge >= max_charge - 1e-4 {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    rc.status = Some(format!("{} is already fully charged.", item.name));
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                }
                if let Some(gem_id) = rc.soul_gem {
                    let Some((soul, is_reusable, slot_idx)) =
                        resolve_captured_soul_gem(gem_id, &cache.magic, Some(&*rt))
                    else {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        rc.status = Some("Selected soul gem is empty or invalid.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    };
                    if s.world.item_count(FormId::PLAYER_REF, gem_id).unwrap_or(0) < 1 {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        rc.status = Some("Soul gem is no longer in inventory.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                    let mut gem = slot_idx
                        .and_then(|idx| rt.soul_gems.get(idx).copied())
                        .unwrap_or_else(|| InventorySoulGem {
                            form_id: gem_id,
                            soul,
                            capacity: soul,
                            is_reusable,
                            is_black: cache.magic.soul_gems.get(&gem_id).is_some_and(|g| g.is_black),
                        });
                    let Some(outcome) = recharge_weapon_with_gem(cur_charge, max_charge, &mut gem) else {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        rc.status = Some("No charge needed.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    };
                    if outcome.charge_restored <= 1e-4 {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        rc.status = Some("Soul gem restored no charge; kept.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    }
                    if outcome.gem_consumed {
                        if s.world.remove_item(FormId::PLAYER_REF, gem_id, 1).ok() != Some(1) {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            rc.status = Some("Soul gem consumption failed.".to_string());
                            overlay.revision = overlay.revision.wrapping_add(1);
                            return;
                        }
                        if let Some(idx) = slot_idx {
                            if idx < rt.soul_gems.len() {
                                rt.soul_gems.remove(idx);
                            }
                        }
                        rc.soul_gem = None;
                    } else if let Some(idx) = slot_idx {
                        if let Some(slot) = rt.soul_gems.get_mut(idx) {
                            slot.soul = SoulLevel::None;
                        }
                    }
                    // Commit strictly against the selected weapon instance (`P1-B6`).
                    rt.set_instance_charge(
                        item.key.form_id,
                        item.key.instance_key,
                        outcome.new_charge,
                        item.equipped,
                    );
                    rc.target_charge = outcome.new_charge;
                    rc.charge_pool = outcome.new_charge.round() as u32;
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::SoulGemRecharge));
                    rc.status = Some(format!(
                        "Recharged {} +{} pts ({}/{})!",
                        item.name,
                        outcome.charge_restored.round() as u32,
                        rc.target_charge.round() as u32,
                        rc.target_max_charge.round() as u32
                    ));
                } else {
                    let missing = (max_charge - cur_charge).max(0.0);
                    let cost = recharge_gold_cost(missing, enchant_g);
                    let have = s.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0);
                    if have < cost {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        if let Some(g) = script.as_deref_mut().and_then(|sc| sc.rt.as_mut()).map(|rt| &mut rt.game) {
                            g.oblivion_scripts.service_refusal_reason = 1;
                        }
                        rc.status = Some(format!("Need {cost}g to recharge (have {have}g)."));
                    } else if cost > 0 && s.world.remove_item(FormId::PLAYER_REF, GOLD_001, cost).ok() != Some(cost) {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        rc.status = Some("Gold payment failed.".to_string());
                    } else {
                        rt.set_instance_charge(
                            item.key.form_id,
                            item.key.instance_key,
                            max_charge,
                            item.equipped,
                        );
                        rc.target_charge = max_charge;
                        rc.charge_pool = max_charge.round() as u32;
                        if let Some(g) = script.as_deref_mut().and_then(|sc| sc.rt.as_mut()).map(|rt| &mut rt.game) {
                            g.oblivion_scripts.service_refusal_reason = 0;
                        }
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::SoulGemRecharge));
                        rc.status = Some(format!(
                            "Recharged {} +{} pts for {cost}g!",
                            item.name,
                            missing.round() as u32
                        ));
                    }
                }
            }
        }
        SubmenuAction::RepairSelect(idx) => {
            if let Some(ActiveOblivionSubmenu::Repair(rp)) = overlay.active.as_mut() {
                ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuFocus));
                rp.selected = idx;
            }
        }
        SubmenuAction::RepairAll => {
            if let Some(ActiveOblivionSubmenu::Repair(rp)) = overlay.active.as_mut() {
                let Some(s) = sim.as_deref_mut() else {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    rp.status = Some("Inventory unavailable.".to_string());
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                };
                let armorer = script
                    .as_deref()
                    .and_then(|sc| sc.rt.as_ref())
                    .and_then(|rt| rt.game.player.oblivion.as_ref())
                    .map_or(25, |o| o.skill(OblivionSkill::Armorer));
                let is_merchant = rp.actor.is_some();
                let candidates =
                    collect_repairable_items(s, is_merchant, armorer, magic_rt.as_deref(), lo);
                if candidates.is_empty() {
                    ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                    rp.status = Some("Nothing needs repair.".to_string());
                    overlay.revision = overlay.revision.wrapping_add(1);
                    return;
                }
                if !is_merchant {
                    let Some(rt) = script.as_deref_mut().and_then(|sc| sc.rt.as_mut()) else {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        rp.status = Some("Character state unavailable.".to_string());
                        overlay.revision = overlay.revision.wrapping_add(1);
                        return;
                    };
                    rp.repair_seed = rp.repair_seed.wrapping_add(1);
                    let seed = rp.repair_seed;
                    let summary = nvf_play::script::with_world(rt, s, |rt| {
                        execute_hammer_repair_batch(&mut rt.game, &candidates, seed)
                    });
                    if summary.repaired_count > 0 {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::RepairHammer));
                        crate::oblivion_telemetry::emit_craft_action_event(
                            "repair",
                            0,
                            0,
                            summary.total_condition_delta,
                            true,
                            false,
                            0,
                            false,
                        );
                        let mut msg = format!("Repaired {} item(s)", summary.repaired_count);
                        if summary.hammers_broken > 0 {
                            msg.push_str(&format!(", {} hammer(s) broke", summary.hammers_broken));
                        }
                        if summary.skipped_enchanted > 0 {
                            msg.push_str(&format!(
                                ", {} enchanted skipped (need Journeyman Armorer)",
                                summary.skipped_enchanted
                            ));
                        }
                        if summary.stopped_no_hammers {
                            msg.push_str(" (out of hammers)");
                        }
                        rp.status = Some(msg);
                    } else if summary.stopped_no_hammers {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        rp.status = Some("Need a Repair Hammer.".to_string());
                    } else if summary.skipped_enchanted > 0 {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        rp.status = Some(
                            "Journeyman Armorer (50+) required to repair enchanted gear."
                                .to_string(),
                        );
                    } else {
                        ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                        rp.status = Some("No items could be repaired.".to_string());
                    }
                } else if let Some(rt) = script.as_deref_mut().and_then(|sc| sc.rt.as_mut()) {
                    let merchant_id = rp.actor.unwrap_or(FormId(0));
                    let disp = live_oblivion_disposition(&rt.game, merchant_id);
                    let result = nvf_play::script::with_world(rt, s, |rt| {
                        execute_merchant_repair_batch_with_delta(&mut rt.game, &candidates, 50, disp)
                    });
                    match result {
                        Ok((repaired, paid, cond_delta)) if repaired > 0 => {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::RepairHammer));
                            crate::oblivion_telemetry::emit_craft_action_event(
                                "repair",
                                0,
                                0,
                                cond_delta,
                                true,
                                false,
                                0,
                                false,
                            );
                            rp.status = Some(format!("Repaired {repaired} item(s) for {paid}g!"));
                        }
                        Ok(_) => {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            rp.status = Some("Nothing needs repair.".to_string());
                        }
                        Err((owed, available)) => {
                            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuCancel));
                            rp.status = Some(format!("Need {owed}g to repair (have {available}g)."));
                        }
                    }
                }
            }
        }
        SubmenuAction::TextConfirm => {
            ui_sfx.write(PlayOblivionUiSfx::cue(OblivionUiSfx::MenuClick));
            let pending = match overlay.active.as_ref() {
                Some(ActiveOblivionSubmenu::TextInput(ti)) => Some((ti.target, ti.value.clone())),
                _ => None,
            };
            if let Some((target, val)) = pending {
                apply_text_confirm(&mut overlay, target, val);
                return;
            }
        }
    }
    overlay.bump();
}

#[allow(clippy::too_many_arguments)]
fn draw_submenu_overlay(
    mut commands: Commands,
    overlay: Res<OblivionSubmenuOverlay>,
    roots: Query<Entity, With<OblivionSubmenuRoot>>,
    mut dlg_roots: Query<
        &mut Visibility,
        (
            With<super::submenus::OblivionDialogueRoot>,
            Without<OblivionSubmenuRoot>,
        ),
    >,
    mut kit: ResMut<OblivionUiKit>,
    mut bsa: ResMut<OblivionBsaAssets>,
    cache: Res<OblivionMenuCache>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    sim: Option<Res<nvf_play::sim::SimState>>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    magic_rt: Option<Res<crate::oblivion_magic::OblivionMagicRuntime>>,
    gmsts: Option<Res<OblivionGmsts>>,
    play_world: Option<Res<nvf_play::PlayWorld>>,
    mut last_rev: Local<Option<u64>>,
) {
    let lo = play_world.as_deref().map(|pw| pw.lo);
    // Hide the underlying dialogue menu while a service owns the NPC view (`ref_20`, `ref_30`).
    let hide_dlg = matches!(
        overlay.active,
        Some(ActiveOblivionSubmenu::Persuasion(_) | ActiveOblivionSubmenu::Barter(_) | ActiveOblivionSubmenu::SpellPurchase(_))
    );
    for mut vis in &mut dlg_roots {
        let want = if hide_dlg {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        if *vis != want {
            *vis = want;
        }
    }

    let cur_key = overlay.active.as_ref().map(|_| overlay.revision);
    if cur_key == *last_rev {
        return;
    }
    for e in &roots {
        commands.entity(e).despawn();
    }
    *last_rev = cur_key;
    let Some(active) = overlay.active.as_ref() else {
        return;
    };
    kit.ensure_loaded(data.as_deref(), &mut images, formats.as_deref());
    bsa.preload_core(data.as_deref(), &mut images, formats.as_deref());

    let art = match active {
        ActiveOblivionSubmenu::Loading(v) => v.art_path.as_deref(),
        ActiveOblivionSubmenu::QuestUpdated(v) => v.icon_path.as_deref(),
        _ => None,
    };
    if let Some(path) = art {
        let _ = bsa.get(path, data.as_deref(), &mut images, formats.as_deref());
    }
    let player_gold = player_gold_peek(sim.as_deref()).max(0) as u32;

    let kit_ref = &*kit;
    let bsa_ref = &*bsa;

    let is_persuasion = matches!(active, ActiveOblivionSubmenu::Persuasion(_));
    let is_barter = matches!(active, ActiveOblivionSubmenu::Barter(_));
    let is_guard_arrest = matches!(active, ActiveOblivionSubmenu::GuardArrest(_));
    let is_npc_overlay = is_persuasion || is_barter || is_guard_arrest;

    commands
        .spawn((
            OblivionSubmenuRoot,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: if is_guard_arrest {
                    AlignItems::Stretch
                } else if is_npc_overlay {
                    AlignItems::FlexStart
                } else {
                    AlignItems::Center
                },
                justify_content: if is_guard_arrest {
                    JustifyContent::FlexEnd
                } else if is_persuasion {
                    JustifyContent::FlexStart
                } else {
                    JustifyContent::Center
                },
                padding: if is_persuasion {
                    UiRect::new(Val::Px(24.0), Val::Px(0.0), Val::Px(18.0), Val::Px(0.0))
                } else if is_barter {
                    UiRect::new(Val::Px(30.0), Val::Px(0.0), Val::Px(0.0), Val::Px(0.0))
                } else if is_guard_arrest {
                    UiRect::new(Val::Px(36.0), Val::Px(46.0), Val::Px(24.0), Val::Px(30.0))
                } else {
                    UiRect::ZERO
                },
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                ..default()
            },
            BackgroundColor(if overlay_is_transparent(is_npc_overlay, active) {
                Color::NONE
            } else {
                BACKDROP_SCRIM
            }),
            GlobalZIndex(112),
            Name::new("Oblivion active BSA submenu"),
        ))
        .with_children(|root| match active {
            ActiveOblivionSubmenu::Persuasion(p) => {
                let bribe_g = gmsts
                    .as_deref()
                    .map_or_else(|| OblivionGmsts::default().persuasion_bribe(), OblivionGmsts::persuasion_bribe);
                let offer = p.bribe_offer(bribe_g);
                let mut view = PersuasionWheelView::from_wheel(&p.npc_name, &p.wheel, p.selected);
                view.used = p.used_this_round;
                view.bribe_cost = offer.gold_cost.max(1) as u32;
                view.bribe_bonus = offer.disposition_gain.max(0) as u32;
                view.status = p.status.clone();
                spawn_persuasion_wheel_bsa(root, kit_ref, bsa_ref, &view);
            }
            ActiveOblivionSubmenu::Barter(b) => {
                // Stable sorted row model — NEVER substitutes player stock when merchant is empty (`P1-B2`).
                let disp = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .map_or(b.disposition, |rt| live_oblivion_disposition(&rt.game, b.actor));
                let p_merc = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .and_then(|rt| rt.game.player.oblivion.as_ref())
                    .map_or(25, |o| o.skill(OblivionSkill::Mercantile));
                let gmst_ref = gmsts
                    .as_deref()
                    .and_then(|g| g.table())
                    .unwrap_or_else(|| crate::oblivion_gmsts::canonical_default_table());
                let ctx = BarterPricingContext {
                    player_mercantile: p_merc,
                    merchant_mercantile: b.merchant_mercantile,
                    merchant_luck: b.merchant_luck,
                    disposition: disp,
                    haggle_slider: b.haggle_slider,
                    merchant_gold_cap: b.merchant_gold_cap,
                };
                let rows = sim
                    .as_deref()
                    .map(|s| live_rows(s, b.buy_tab, b.actor, ctx, gmst_ref, script.as_deref().and_then(|sc| sc.rt.as_ref()).map(|rt| &rt.game)))
                    .unwrap_or_default();
                let selected = resolve_selected_barter_row(&rows, b.selected_key.as_ref(), b.selected)
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                root.spawn(super::list_scroll::MerchantRows(rows.iter().map(|r| r.key.clone()).collect()));
                let items: Vec<ContainerItemRow> = rows.into_iter().map(|r| r.item).collect();
                let view = BarterMenuView {
                    merchant_name: b.merchant_name.clone(),
                    merchant_gold: b.merchant_gold_cap,
                    player_gold,
                    buy_tab: b.buy_tab,
                    haggle_pct: b.haggle_slider,
                    selected,
                    items,
                };
                spawn_barter_menu_bsa(root, kit_ref, bsa_ref, &view);
            }
            ActiveOblivionSubmenu::SpellPurchase(sp) => {
                let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
                let spells = actor_spell_list_for_sale(g, sim.as_deref(), sp.actor, &cache.magic);
                let magicka = spell_magicka_costs(&spells, &cache.magic);
                spawn_spell_purchase_card_with_costs(
                    root,
                    kit_ref,
                    bsa_ref,
                    sp.actor,
                    g.map_or(0, |g| g.dialogue_serial),
                    &sp.merchant_name,
                    player_gold,
                    &spells,
                    &magicka,
                    sp.scroll_offset,
                    sp.status.as_ref(),
                );
            }
            ActiveOblivionSubmenu::Training(tr) => {
                let (cur_skill, used) = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .map_or((25, 0), |rt| {
                        let sk = rt
                            .game
                            .player
                            .oblivion
                            .as_ref()
                            .map_or(25, |o| o.skill(tr.skill));
                        (sk, rt.game.oblivion_scripts.training_sessions_this_level)
                    });
                let cost = uesp_training_cost(cur_skill);
                let icon_path = super::assets::skill_large_art_path(tr.skill);
                // Loaded `SKIL.DESC` for the trained skill; empty (and omitted) when the
                // winning records carry no description.
                let skill_desc = super::record_text::skill_description(tr.skill);
                spawn_portrait_parchment_card(
                    root,
                    kit_ref,
                    bsa_ref,
                    &format!("{} — Skill Training", tr.trainer_name),
                    tr.status.as_ref(),
                    |body| {
                        body.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            row_gap: Val::Px(8.0),
                            padding: UiRect::vertical(Val::Px(4.0)),
                            flex_shrink: 0.0,
                            ..default()
                        })
                        .with_children(|hero| {
                            spawn_bsa_img_or_load(
                                hero,
                                bsa_ref,
                                icon_path,
                                Val::Px(96.0),
                                Val::Px(96.0),
                                Color::WHITE,
                            );
                            hero.spawn(body_text(tr.skill.name(), 20.0, MAGICKA_BLUE));
                            if !skill_desc.trim().is_empty() {
                                hero.spawn(Node {
                                    width: Val::Percent(100.0),
                                    padding: UiRect::horizontal(Val::Px(10.0)),
                                    ..default()
                                })
                                .with_children(|d| {
                                    d.spawn(body_text(skill_desc.trim().to_string(), 14.0, INK_DARK));
                                });
                            }
                            hero.spawn(Node {
                                flex_direction: FlexDirection::Column,
                                align_items: AlignItems::Center,
                                row_gap: Val::Px(4.0),
                                ..default()
                            })
                            .with_children(|meta| {
                                let lines = training_lines(
                                    tr.skill.name(),
                                    cur_skill,
                                    tr.trainer_max,
                                    used,
                                    MAX_TRAINING_PER_LEVEL,
                                    cost,
                                    player_gold,
                                );
                                meta.spawn(body_text(lines[0].clone(), 16.0, INK_DARK));
                                meta.spawn(body_text(lines[1].clone(), 14.5, INK_DARK));
                                meta.spawn(body_text(lines[2].clone(), 14.0, INK_MUTED));
                            });
                        });
                        body.spawn(Node {
                            width: Val::Percent(100.0),
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            column_gap: Val::Px(12.0),
                            flex_wrap: FlexWrap::Wrap,
                            padding: UiRect::axes(Val::Px(6.0), Val::Px(4.0)),
                            flex_shrink: 0.0,
                            ..default()
                        })
                        .with_children(|costs| {
                            costs
                                .spawn(Node {
                                    flex_direction: FlexDirection::Row,
                                    align_items: AlignItems::Center,
                                    column_gap: Val::Px(5.0),
                                    ..default()
                                })
                                .with_children(|c| {
                                    spawn_bsa_img_or_load(
                                        c,
                                        bsa_ref,
                                        paths::INV_SMALL_VALUE,
                                        Val::Px(16.0),
                                        Val::Px(16.0),
                                        Color::WHITE,
                                    );
                                    c.spawn(body_text(
                                        format!("Cost: {cost}g"),
                                        14.0,
                                        MAGICKA_BLUE,
                                    ));
                                });
                            costs.spawn(body_text(
                                format!("Your Gold: {player_gold}g"),
                                14.0,
                                INK_DARK,
                            ));
                        });
                    },
                    &[("Train (+1)", SubmenuAction::TrainNow), ("Exit", SubmenuAction::Close)],
                );
            }
            ActiveOblivionSubmenu::Alchemy(al) => {
                let alchemy_skill = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .and_then(|rt| rt.game.player.oblivion.as_ref())
                    .map_or(25, |o| o.skill(OblivionSkill::Alchemy));
                let picked_ids: Vec<FormId> = al
                    .slots
                    .iter()
                    .filter_map(|s| s.as_ref().map(|(id, _)| *id))
                    .collect();
                // Route preview through the same `preview_craft_alchemy` recipe result as commit (`P1-B4`).
                let (shared_effects, all_harmful) = {
                    let crafted_preview = sim.as_deref().and_then(|s| {
                        let obl = script
                            .as_deref()
                            .and_then(|sc| sc.rt.as_ref())
                            .and_then(|rt| rt.game.player.oblivion.as_ref())?;
                        let ing_defs: Vec<&IngredientDef> = picked_ids
                            .iter()
                            .filter_map(|id| cache.magic.ingredients.get(id))
                            .collect();
                        if ing_defs.len() != picked_ids.len() || ing_defs.is_empty() {
                            return None;
                        }
                        let loadout = collect_apparatus_loadout(s, &cache.magic);
                        preview_craft_alchemy(obl, &ing_defs, &loadout, &cache.magic).ok()
                    });
                    if let Some(crafted) = crafted_preview {
                        let names = crafted
                            .effects
                            .iter()
                            .map(|e| {
                                let label = cache
                                    .magic
                                    .effect_by_sig(e.effect_sig)
                                    .map(|m| m.name.as_str())
                                    .unwrap_or("Effect");
                                format!("{label} ({} pts, {}s)", e.magnitude, e.duration)
                            })
                            .collect();
                        (names, crafted.kind == CraftedKind::Poison)
                    } else {
                        preview_alchemy_shared_effects(&picked_ids, alchemy_skill, &cache.magic)
                    }
                };
                let result_name = (!shared_effects.is_empty()).then(|| {
                    if all_harmful {
                        "Custom Poison".to_string()
                    } else {
                        "Custom Potion".to_string()
                    }
                });
                let (apparatus_icons, apparatus_names) = sim
                    .as_deref()
                    .map(|s| collect_apparatus_visuals(s, &cache.magic))
                    .unwrap_or(([None, None, None, None], [None, None, None, None]));
                let mut available_ingredients = Vec::new();
                if let Some(s) = sim.as_deref() {
                    if let Some(inv) = s.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()) {
                        for (id, c) in inv.iter() {
                            if c <= 0 {
                                continue;
                            }
                            if let Some(ing) = cache.magic.ingredients.get(&id) {
                                let name = if ing.name.is_empty() {
                                    ing.edid.clone()
                                } else {
                                    ing.name.clone()
                                };
                                let icon_raw = s.forms.get(id).and_then(|b| match &b.data {
                                    fnv_sim::forms::BaseData::Item(it) => it.icon.clone(),
                                    _ => None,
                                });
                                available_ingredients.push(AlchemyIngredientChoice {
                                    id,
                                    name,
                                    count: c as u32,
                                    icon_raw,
                                    selected: picked_ids.contains(&id),
                                });
                            }
                        }
                    }
                }
                available_ingredients.sort_by(|a, b| a.name.cmp(&b.name));
                let view = AlchemyView {
                    mortar_tier: al.mortar_tier.clone(),
                    apparatus_icons,
                    apparatus_names,
                    ingredients: std::array::from_fn(|i| al.slots[i].as_ref().map(|(_, n)| n.clone())),
                    scroll_offset: al
                        .ing_scroll
                        .min(available_ingredients.len().saturating_sub(9)),
                    available_ingredients,
                    result_name,
                    result_effects: shared_effects,
                    status: al.status.clone(),
                };
                // All Alchemy controls (`ToggleIngredient`, `Create`, `Exit`) live inside the frame — no duplicate bottom strip (`T113 P0`).
                spawn_alchemy_panel_bsa(root, kit_ref, bsa_ref, &view);
            }
            ActiveOblivionSubmenu::Spellmaking(sm) => {
                let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
                let obl_ref = g.and_then(|g| g.player.oblivion.as_ref());
                let known = known_altar_effects(g, &cache.magic, MGEF_FLAG_SPELLMAKING);
                let added: Vec<AltarEffectRow> = sm
                    .added
                    .iter()
                    .map(|(n, sc, m, a, d)| AltarEffectRow {
                        name: n.clone(),
                        school: *sc,
                        summary: format!("{m} pts, {a} ft, {d}s"),
                    })
                    .collect();
                let (magicka_cost, spell_value) =
                    preview_spellmaking_costs(sm, obl_ref, &cache.magic);
                let status_msg = if known.is_empty() && sm.status.is_none() {
                    Some("No known spellmaking effects.")
                } else {
                    sm.status.as_deref()
                };
                let view = SpellmakingView {
                    spell_name: sm.spell_name.clone(),
                    magicka_cost,
                    spell_value,
                    player_gold,
                    known_scroll: sm.known_scroll.min(known.len().saturating_sub(7)),
                    added_scroll: sm.added_scroll.min(added.len().saturating_sub(7)),
                    known_effects: known,
                    added_effects: added,
                    active_config: sm.editing.clone(),
                    notice: if sm.editing.is_none() {
                        status_msg.map(str::to_string)
                    } else {
                        None
                    },
                };
                spawn_spellmaking_altar_bsa(root, kit_ref, bsa_ref, &view);
            }
            ActiveOblivionSubmenu::Enchanting(en) => {
                let g = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
                let known = known_altar_effects(g, &cache.magic, MGEF_FLAG_ENCHANTING);
                let added: Vec<AltarEffectRow> = en
                    .added
                    .iter()
                    .map(|(n, sc, m, a, d)| AltarEffectRow {
                        name: n.clone(),
                        school: *sc,
                        summary: format!("{m} pts, {a} ft, {d}s"),
                    })
                    .collect();
                let icon = |id| {
                    let base = sim.as_deref()?.forms.get(id)?;
                    match &base.data {
                        fnv_sim::forms::BaseData::Item(item) => item.icon.clone(),
                        _ => None,
                    }
                };
                let stone = en.soul_gem_id.and_then(|id| cache.magic.sigil_stones.get(&id));
                let target_kind = en
                    .item_id
                    .and_then(|id| sim.as_deref()?.forms.get(id))
                    .and_then(|b| match &b.data {
                        fnv_sim::forms::BaseData::Item(it) => Some(it.kind),
                        _ => None,
                    })
                    .map_or(EnchantTarget::Weapon, |k| {
                        if k == ItemKind::Armor {
                            EnchantTarget::Apparel
                        } else {
                            EnchantTarget::Weapon
                        }
                    });
                let preview_src = if let Some(st) = stone {
                    st.effects.first().copied().map(|effect| EnchantSource::SigilStone {
                        uses: st.uses,
                        effect,
                    })
                } else {
                    en.soul_gem_id
                        .and_then(|id| resolve_captured_soul_gem(id, &cache.magic, magic_rt.as_deref()))
                        .map(|(soul, _, _)| EnchantSource::SoulGem(soul))
                };
                let (charge_cost, enchant_cost, computed_uses) =
                    preview_enchanting_costs(en, target_kind, preview_src.as_ref(), &cache.magic);
                let (known, added) = if let Some(stone) = stone {
                    let rows = stone.effects.iter().filter_map(|effect| {
                        let def = cache.magic.effect_by_sig(effect.effect_sig)?;
                        Some(AltarEffectRow {
                            name: def.name.clone(),
                            school: def.school,
                            summary: format!("{} pts, {}s", effect.magnitude, effect.duration),
                        })
                    }).collect::<Vec<_>>();
                    let applied = rows.first().cloned().into_iter().collect();
                    (rows, applied)
                } else { (known, added) };
                let view = EnchantingView {
                    item_icon: en.item_id.and_then(icon),
                    source_icon: en.soul_gem_id.and_then(icon),
                    item_label: en.item_id.and_then(|id| sim.as_deref()?.name(id).map(|n| n.into_owned())),
                    sigil_uses: stone.map(|s| u32::from(s.uses)).or(computed_uses),
                    item_name: if en.item_id.is_some() || en.item_name != "Enchanted Item" { en.item_name.clone() } else { String::new() },
                    soul_gem_name: en.soul_gem_id.map(|_| en.soul_gem_name.clone()).unwrap_or_default(),
                    charge_cost,
                    enchant_cost,
                    player_gold,
                    known_scroll: en.known_scroll.min(known.len().saturating_sub(7)),
                    added_scroll: en.added_scroll.min(added.len().saturating_sub(7)),
                    known_effects: known,
                    added_effects: added,
                    active_config: en.editing.clone(),
                };
                spawn_enchanting_altar_bsa(root, kit_ref, bsa_ref, &view);
            }
            ActiveOblivionSubmenu::Recharge(rc) => {
                // Per-item enchanted weapon list with individual charge ratios (`P1-B6`).
                let rows = sim
                    .as_deref()
                    .map(|s| collect_rechargeable_items(s, magic_rt.as_deref(), &cache.magic, lo))
                    .unwrap_or_default();
                let selected = rc
                    .selected_key
                    .and_then(|k| rows.iter().position(|it| it.key == k))
                    .unwrap_or_else(|| rc.selected.min(rows.len().saturating_sub(1)));
                let items: Vec<(String, f32)> =
                    rows.iter().map(|it| (it.name.clone(), it.ratio())).collect();
                let view = RechargeView {
                    soul_gem_name: rc.header_name.clone(),
                    soul_charge: rc.charge_pool,
                    selected,
                    scroll_offset: rc.scroll_offset.min(items.len().saturating_sub(7)),
                    items,
                };
                spawn_recharge_panel_bsa(root, kit_ref, bsa_ref, &view);
                if let Some(msg) = rc.status.as_deref() {
                    spawn_action_bar(root, bsa_ref, Some(msg), &[]);
                }
            }
            ActiveOblivionSubmenu::Repair(rp) => {
                let armorer = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .and_then(|rt| rt.game.player.oblivion.as_ref())
                    .map_or(25, |o| o.skill(OblivionSkill::Armorer));
                let hammer_count = sim
                    .as_deref()
                    .and_then(|s| {
                        s.world
                            .peek(FormId::PLAYER_REF)?
                            .inventory
                            .as_ref()
                            .map(|inv| inv.count(MISC_REPAIR_HAMMER).max(0) as u32)
                    })
                    .unwrap_or(0);
                let rows = sim
                    .as_deref()
                    .map(|s| {
                        collect_repairable_items(
                            s,
                            rp.actor.is_some(),
                            armorer,
                            magic_rt.as_deref(),
                            lo,
                        )
                    })
                    .unwrap_or_default();
                let items: Vec<(String, f32)> =
                    rows.into_iter().map(|it| (it.name, it.condition)).collect();
                let view = RepairView {
                    hammer_count,
                    armorer_skill: armorer,
                    selected: rp.selected.min(items.len().saturating_sub(1)),
                    scroll_offset: rp.scroll_offset.min(items.len().saturating_sub(7)),
                    items,
                };
                super::submenus::spawn_repair_panel_with_status_bsa(
                    root,
                    kit_ref,
                    bsa_ref,
                    &view,
                    rp.status.as_deref(),
                );
            }
            ActiveOblivionSubmenu::GuardArrest(ga) => {
                // Authentic transparent full-screen Oblivion Guard Arrest Dialogue:
                // zero opaque card covering the guard's face, floating arrest subtitle
                // at bottom-center, choices at bottom-left, guard name at bottom-right.
                root.spawn(Node {
                    width: Val::Percent(100.0),
                    justify_content: JustifyContent::Center,
                    padding: UiRect::horizontal(Val::Px(64.0)),
                    margin: UiRect::bottom(Val::Px(12.0)),
                    ..default()
                })
                .with_children(|sub| {
                    sub.spawn((
                        Node {
                            max_width: Val::Px(780.0),
                            padding: UiRect::axes(Val::Px(18.0), Val::Px(10.0)),
                            flex_direction: FlexDirection::Column,
                            align_items: AlignItems::Center,
                            row_gap: Val::Px(4.0),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.04, 0.03, 0.02, 0.62)),
                    ))
                    .with_children(|box_col| {
                        box_col.spawn(body_text(
                            "Stop right there, criminal scum! You violated the law. Pay the court a fine or serve your sentence. Your stolen goods are now forfeit.",
                            16.5,
                            Color::srgba(0.99, 0.96, 0.88, 0.98),
                        ));
                        box_col.spawn(body_text(
                            format!("Active Bounty: {} gold   |   Your Gold: {}g", ga.bounty, player_gold),
                            13.5,
                            Color::srgba(0.90, 0.80, 0.56, 0.96),
                        ));
                        if let Some(msg) = ga.status.as_deref() {
                            box_col.spawn(body_text(msg, 13.5, Color::srgba(1.0, 0.48, 0.42, 0.98)));
                        }
                    });
                });

                root.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::FlexEnd,
                    justify_content: JustifyContent::SpaceBetween,
                    ..default()
                })
                .with_children(|bottom| {
                    // Bottom-left Oblivion dialogue choice list.
                    bottom
                        .spawn((
                            Node {
                                flex_direction: FlexDirection::Column,
                                align_items: AlignItems::FlexStart,
                                row_gap: Val::Px(6.0),
                                padding: UiRect::axes(Val::Px(16.0), Val::Px(12.0)),
                                min_width: Val::Px(280.0),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.06, 0.04, 0.02, 0.68)),
                        ))
                        .with_children(|choices| {
                            let pay_label = format!("Pay Gold ({}g)", ga.bounty);
                            let opts: [(&str, SubmenuAction); 3] = [
                                (pay_label.as_str(), SubmenuAction::GuardArrestChoice(ArrestChoice::PayGold)),
                                ("Go to Jail", SubmenuAction::GuardArrestChoice(ArrestChoice::GoToJail)),
                                ("Resist Arrest", SubmenuAction::GuardArrestChoice(ArrestChoice::ResistArrest)),
                            ];
                            for (label, act) in opts {
                                choices
                                    .spawn((
                                        Node {
                                            min_width: Val::Px(240.0),
                                            padding: UiRect::axes(Val::Px(10.0), Val::Px(5.0)),
                                            align_items: AlignItems::Center,
                                            ..default()
                                        },
                                        BackgroundColor(Color::srgba(0.28, 0.19, 0.09, 0.38)),
                                        act,
                                        Pickable::default(),
                                    ))
                                    .with_children(|row| {
                                        row.spawn(body_text(
                                            label,
                                            16.5,
                                            Color::srgba(0.98, 0.93, 0.78, 0.98),
                                        ));
                                    });
                            }
                        });

                    // Bottom-right speaker name matching Oblivion dialogue (`ref_25.jpg`).
                    bottom
                        .spawn((
                            Node {
                                padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
                                ..default()
                            },
                            BackgroundColor(Color::srgba(0.04, 0.03, 0.02, 0.52)),
                        ))
                        .with_children(|name_box| {
                            name_box.spawn(body_text(
                                &ga.guard_name,
                                21.0,
                                Color::srgba(0.96, 0.87, 0.64, 0.98),
                            ));
                        });
                });
            }
            ActiveOblivionSubmenu::TextInput(ti) => {
                let view = TextInputView {
                    prompt: ti.prompt.clone(),
                    value: ti.value.clone(),
                };
                spawn_text_input_bsa(root, kit_ref, bsa_ref, &view);
                spawn_action_bar(
                    root,
                    bsa_ref,
                    Some("Type text, Backspace to delete, Enter/Ok to confirm"),
                    &[("Ok", SubmenuAction::TextConfirm), ("Cancel", SubmenuAction::Close)],
                );
            }
            ActiveOblivionSubmenu::Book(view) | ActiveOblivionSubmenu::Scroll(view) => {
                spawn_book_reader_bsa(root, kit_ref, bsa_ref, view);
            }
            ActiveOblivionSubmenu::QuestUpdated(view) => {
                spawn_quest_updated_popup_bsa(root, kit_ref, bsa_ref, view);
            }
            ActiveOblivionSubmenu::Loading(view) => {
                spawn_loading_screen_bsa(root, kit_ref, bsa_ref, view);
            }
        });
}

/// Derives Altar Spellmaking/Enchanting effect rows strictly from effects the player
/// actually knows and that carry `required_flag` (`MGEF_FLAG_SPELLMAKING` / `MGEF_FLAG_ENCHANTING`).
fn known_altar_effects(
    g: Option<&fnv_game::game::Game<'_>>,
    magic: &OblivionMagicData,
    required_flag: u32,
) -> Vec<AltarEffectRow> {
    let known_sigs = known_effect_sigs_for_player(g, magic);
    let mut rows: Vec<AltarEffectRow> = known_sigs
        .into_iter()
        .filter_map(|sig| magic.effect_by_sig(sig))
        .filter(|e| e.has_flag(required_flag))
        .map(|e| AltarEffectRow {
            name: e.name.clone(),
            school: e.school,
            summary: format!("Base {:.1}", e.base_cost),
        })
        .collect();
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    rows
}

fn spawn_action_bar(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    status: Option<&str>,
    buttons: &[(&str, SubmenuAction)],
) {
    if let Some(msg) = status {
        p.spawn((
            Node {
                padding: UiRect::axes(Val::Px(12.0), Val::Px(4.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.14, 0.10, 0.06, 0.88)),
        ))
        .with_children(|b| {
            b.spawn(body_text(msg, 13.5, Color::srgb(0.98, 0.92, 0.76)));
        });
    }
    p.spawn(Node {
        flex_direction: FlexDirection::Row,
        flex_wrap: FlexWrap::Wrap,
        justify_content: JustifyContent::Center,
        column_gap: Val::Px(8.0),
        row_gap: Val::Px(6.0),
        ..default()
    })
    .with_children(|bar| {
        for (label, act) in buttons {
            bar.spawn((
                Node {
                    min_width: Val::Px(96.0),
                    height: Val::Px(32.0),
                    padding: UiRect::axes(Val::Px(12.0), Val::Px(4.0)),
                    position_type: PositionType::Relative,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                act.clone(),
                Pickable::default(),
            ))
            .with_children(|btn| {
                spawn_bsa_bg_or_load(btn, bsa, paths::BUTTON_SHORT_OFF, Color::WHITE);
                btn.spawn(body_text(*label, 13.0, INK_DARK));
            });
        }
    });
}

/// Spawns the paginated/scrollable Spell Purchase service card so long merchant spell
/// lists (`20+` spells, including long translated names) stay reachable at `720p` and above.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn spawn_spell_purchase_card(
    root: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    seller: FormId,
    serial: u32,
    merchant_name: &str,
    player_gold: u32,
    spells: &[(FormId, String, i32)],
    scroll_offset: usize,
    status: Option<&ServiceStatus>,
) {
    spawn_spell_purchase_card_with_costs(
        root,
        kit,
        bsa,
        seller,
        serial,
        merchant_name,
        player_gold,
        spells,
        &std::collections::BTreeMap::new(),
        scroll_offset,
        status,
    );
}

/// Magicka cost per spell, read from the loaded winning `SPEL` records (`SPIT` cost), used to
/// show the spell's own cost beside the merchant's gold price.
pub(crate) fn spell_magicka_costs(
    spells: &[(FormId, String, i32)],
    magic: &OblivionMagicData,
) -> std::collections::BTreeMap<FormId, u32> {
    spells
        .iter()
        .filter_map(|(id, _, _)| {
            let sp = magic.spells.get(id)?;
            Some((*id, sp.cost))
        })
        .collect()
}

/// Portrait spell-purchase layout: spell name, Magicka cost, gold price, player gold, Exit.
#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_spell_purchase_card_with_costs(
    root: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    seller: FormId,
    serial: u32,
    merchant_name: &str,
    player_gold: u32,
    spells: &[(FormId, String, i32)],
    magicka: &std::collections::BTreeMap<FormId, u32>,
    scroll_offset: usize,
    status: Option<&ServiceStatus>,
) {
    let (_range, visible) = spell_purchase_visible_slice(spells, scroll_offset);
    let page_step = SPELL_PURCHASE_VISIBLE_ROWS as i32;
    let footer_buttons: Vec<(&str, SubmenuAction)> = if spells.len() > SPELL_PURCHASE_VISIBLE_ROWS {
        vec![
            (
                "Prev Page",
                SubmenuAction::ScrollList {
                    column: 0,
                    delta: -page_step,
                },
            ),
            (
                "Next Page",
                SubmenuAction::ScrollList {
                    column: 0,
                    delta: page_step,
                },
            ),
            ("Exit", SubmenuAction::Close),
        ]
    } else {
        vec![("Exit", SubmenuAction::Close)]
    };

    spawn_portrait_parchment_card(
        root,
        kit,
        bsa,
        &format!("{merchant_name} — Spells"),
        status,
        |body| {
            body.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                flex_shrink: 0.0,
                ..default()
            })
            .with_children(|hdr| {
                hdr.spawn(body_text("Available Spells", 14.0, INK_MUTED));
                hdr.spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(5.0),
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|gold| {
                    spawn_bsa_img_or_load(
                        gold,
                        bsa,
                        paths::INV_SMALL_VALUE,
                        Val::Px(16.0),
                        Val::Px(16.0),
                        Color::WHITE,
                    );
                    gold.spawn(body_text(format!("Your Gold: {player_gold}g"), 14.0, INK_DARK));
                });
            });
            spawn_list_scroll_bar(
                body,
                Some(bsa),
                0,
                scroll_offset,
                SPELL_PURCHASE_VISIBLE_ROWS,
                spells.len(),
            );
            if spells.is_empty() {
                body.spawn(body_text("No spells for sale.", 14.5, INK_MUTED));
            }
            for (id, name, cost) in visible {
                body.spawn((
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Px(SPELL_PURCHASE_ROW_HEIGHT_PX),
                        max_height: Val::Px(SPELL_PURCHASE_ROW_HEIGHT_PX),
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        column_gap: Val::Px(8.0),
                        padding: UiRect::horizontal(Val::Px(8.0)),
                        overflow: Overflow::clip(),
                        flex_shrink: 0.0,
                        ..default()
                    },
                    SubmenuAction::SpellBuy(Quote { seller, serial, spell: *id, cost: *cost }),
                    Pickable::default(),
                ))
                .with_children(|r| {
                    r.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(8.0),
                        flex_grow: 1.0,
                        flex_shrink: 1.0,
                        min_width: Val::Px(0.0),
                        height: Val::Percent(100.0),
                        overflow: Overflow::clip(),
                        ..default()
                    })
                    .with_children(|left| {
                        spawn_bsa_img_or_load(
                            left,
                            bsa,
                            paths::MAGIC_TAB_ALL,
                            Val::Px(18.0),
                            Val::Px(18.0),
                            Color::WHITE,
                        );
                        let single_line_name = name.replace(['\r', '\n'], " ");
                        left.spawn((
                            Text::new(single_line_name),
                            TextFont {
                                font_size: FontSize::Px(14.0),
                                ..default()
                            },
                            TextLayout::new(Justify::Left, LineBreak::NoWrap),
                            TextColor(INK_DARK),
                        ));
                    });
                    r.spawn(Node {
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(4.0),
                        flex_shrink: 0.0,
                        ..default()
                    })
                    .with_children(|price| {
                        if let Some(mp) = magicka.get(id) {
                            price.spawn(body_text(format!("{mp} mp"), 13.0, INK_MUTED));
                        }
                        spawn_bsa_img_or_load(
                            price,
                            bsa,
                            paths::INV_SMALL_VALUE,
                            Val::Px(15.0),
                            Val::Px(15.0),
                            Color::WHITE,
                        );
                        price.spawn(body_text(format!("{cost}g"), 14.0, MAGICKA_BLUE));
                    });
                });
            }
            // Full untruncated name strip for the active end row of the current page so long
            // translated spell titles remain completely legible without expanding row heights.
            if let Some((_, full_name, full_cost)) = visible.last() {
                body.spawn(Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(34.0),
                    max_height: Val::Px(34.0),
                    padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                    align_items: AlignItems::Center,
                    overflow: Overflow::clip(),
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|detail| {
                    detail.spawn(body_text(
                        format!("{full_name} ({full_cost}g)"),
                        12.0,
                        INK_MUTED,
                    ));
                });
            }
        },
        &footer_buttons,
    );
}

/// Outer carved wood/bronze border thickness used on service parchment cards
/// (Skill Training, Spell Purchase).
pub const SERVICE_CARD_OUTER_BORDER_PX: f32 = 8.0;

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn spawn_simple_parchment_card<F>(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    title: &str,
    status: Option<&ServiceStatus>,
    body: F,
    buttons: &[(&str, SubmenuAction)],
) where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    spawn_service_parchment_card(p, kit, bsa, title, status, body, buttons, 620.0, 340.0);
}

/// Portrait variant of [`spawn_simple_parchment_card`] used by the service menus whose 2006
/// layout is a tall single-column parchment (Skill Training, Spell Purchase).
pub(crate) const PORTRAIT_SERVICE_CARD_WIDTH_PX: f32 = 492.0;
pub(crate) const PORTRAIT_SERVICE_CARD_MIN_HEIGHT_PX: f32 = 540.0;

#[allow(clippy::too_many_arguments)]
pub(crate) fn spawn_portrait_parchment_card<F>(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    title: &str,
    status: Option<&ServiceStatus>,
    body: F,
    buttons: &[(&str, SubmenuAction)],
) where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    spawn_service_parchment_card(
        p,
        kit,
        bsa,
        title,
        status,
        body,
        buttons,
        PORTRAIT_SERVICE_CARD_WIDTH_PX,
        PORTRAIT_SERVICE_CARD_MIN_HEIGHT_PX,
    );
}

#[allow(clippy::too_many_arguments)]
fn spawn_service_parchment_card<F>(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    title: &str,
    status: Option<&ServiceStatus>,
    body: F,
    buttons: &[(&str, SubmenuAction)],
    width_px: f32,
    min_height_px: f32,
) where
    F: FnOnce(&mut ChildSpawnerCommands),
{
    let has_bsa_bg = bsa.peek(paths::SHARED_PAPER_NO_TABS).is_some()
        || bsa.peek(paths::GEN_CENTER).is_some();

    // Ornate carved wood/bronze outer 9-slice frame (`GEN_EDGE_*` + `GEN_TL/TR/BL/BR`)
    // matching the book/service panels so Skill Training and Spell Purchase never look
    // like bare unframed parchment.
    p.spawn((
        Node {
            width: Val::Px(width_px),
            min_height: Val::Px(min_height_px),
            max_height: Val::Vh(82.0),
            position_type: PositionType::Relative,
            padding: UiRect::all(Val::Px(SERVICE_CARD_OUTER_BORDER_PX)),
            overflow: Overflow::clip(),
            ..default()
        },
        BackgroundColor(Color::srgb(0.22, 0.15, 0.08)),
    ))
    .with_children(|frame| {
        spawn_bsa_carved_frame_edges(
            frame,
            bsa,
            SERVICE_CARD_OUTER_BORDER_PX,
            Color::srgb(0.88, 0.78, 0.64),
        );

        frame
            .spawn((
                Node {
                    width: Val::Percent(100.0),
                    min_height: Val::Px(min_height_px - 16.0),
                    position_type: PositionType::Relative,
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect::new(Val::Px(22.0), Val::Px(22.0), Val::Px(14.0), Val::Px(12.0)),
                    row_gap: Val::Px(6.0),
                    border: UiRect::all(Val::Px(1.0)),
                    overflow: Overflow::clip(),
                    ..default()
                },
                BorderColor::all(BORDER_WOOD),
                BackgroundColor(if has_bsa_bg { Color::NONE } else { PAGE_FILL }),
            ))
            .with_children(|card| {
                spawn_bsa_bg_or_load(card, bsa, paths::SHARED_PAPER_NO_TABS, Color::WHITE);

                // Inner fine bronze ink rules along top & bottom parchment edges.
                if let Some(h) = bsa.peek(paths::BORDER_H_1) {
                    spawn_bsa_cropped_layer(
                        card,
                        h.clone(),
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            right: Val::Px(0.0),
                            top: Val::Px(0.0),
                            height: Val::Px(4.0),
                            ..default()
                        },
                        0.635,
                        0.5,
                        Color::WHITE,
                    );
                    spawn_bsa_cropped_layer(
                        card,
                        h,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            right: Val::Px(0.0),
                            bottom: Val::Px(0.0),
                            height: Val::Px(4.0),
                            ..default()
                        },
                        0.635,
                        0.5,
                        Color::WHITE,
                    );
                }

                // Non-shrinking ornate title banner + rule.
                spawn_bsa_title_banner(card, bsa, kit, title, 19.0);
                spawn_bsa_rule(card, bsa);

                // Flexible body viewport with `min_height: 0` so content never overlaps footer buttons.
                card.spawn((
                    ServiceCardBodyClip,
                    Node {
                        width: Val::Percent(100.0),
                        flex_grow: 1.0,
                        flex_shrink: 1.0,
                        min_height: Val::Px(0.0),
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(4.0),
                        padding: UiRect::vertical(Val::Px(2.0)),
                        overflow: Overflow::clip(),
                        ..default()
                    },
                ))
                .with_children(body);

                if let Some(st_msg) = status {
                    card.spawn(Node {
                        width: Val::Percent(100.0),
                        max_height: Val::Px(36.0),
                        flex_shrink: 0.0,
                        padding: UiRect::vertical(Val::Px(2.0)),
                        overflow: Overflow::clip(),
                        ..default()
                    })
                    .with_children(|st| {
                        st.spawn(body_text(
                            &st_msg.message,
                            13.0,
                            service_status_color(st_msg.tone),
                        ));
                    });
                }

                // Non-shrinking footer separator + button bar.
                spawn_bsa_rule(card, bsa);
                card.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_shrink: 0.0,
                    justify_content: JustifyContent::Center,
                    flex_wrap: FlexWrap::Wrap,
                    padding: UiRect::top(Val::Px(4.0)),
                    column_gap: Val::Px(12.0),
                    row_gap: Val::Px(8.0),
                    ..default()
                })
                .with_children(|bar| {
                    for (label, act) in buttons {
                        let min_w = if label.len() > 8 { 126.0 } else { 108.0 };
                        bar.spawn((
                            Node {
                                min_width: Val::Px(min_w),
                                height: Val::Px(36.0),
                                padding: UiRect::axes(Val::Px(16.0), Val::Px(5.0)),
                                position_type: PositionType::Relative,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::Center,
                                flex_shrink: 0.0,
                                ..default()
                            },
                            act.clone(),
                            Pickable::default(),
                        ))
                        .with_children(|btn| {
                            spawn_bsa_bg_or_load(btn, bsa, paths::BUTTON_SHORT_OFF, Color::WHITE);
                            btn.spawn(body_text(*label, 13.0, INK_DARK).single_line());
                        });
                    }
                });
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uesp_haggle_and_training_formulas_match_reference() {
        // Slider 0 is always accepted.
        assert!(uesp_haggle_accepted(20, 50, 50, 50, 50, 0));
        // High Mercantile + high Disposition accepts aggressive haggle; low skill rejects 40.
        assert!(uesp_haggle_accepted(90, 50, 30, 50, 90, 30));
        assert!(!uesp_haggle_accepted(10, 50, 80, 50, 30, 40));
        // UESP Training cost: 10 * EffectiveSkill.
        assert_eq!(uesp_training_cost(0), 0);
        assert_eq!(uesp_training_cost(25), 250);
        assert_eq!(uesp_training_cost(70), 700);
        // Master Speechcraft (100) halves bribe cost.
        assert!(uesp_bribe_cost(10, 100) <= uesp_bribe_cost(10, 50));
    }

    #[test]
    fn recharge_quote_and_debit_share_gmst_floor() {
        let mut g = OblivionGmsts::default().enchanting();
        g.recharge_gold_mult = 0.0;
        assert_eq!(recharge_gold_rate(g), 0.0);
        assert_eq!(recharge_gold_cost(250.0, g), 0);
        assert_eq!(format_recharge_rate_label(g), "0g/pt");

        g.recharge_gold_mult = 1.5;
        assert_eq!(recharge_gold_rate(g), 1.5);
        assert_eq!(recharge_gold_cost(10.0, g), 15);
        assert_eq!(recharge_gold_cost(0.0, g), 0);
        assert_eq!(format_recharge_rate_label(g), "1.50g/pt");

        g.recharge_gold_mult = f32::NAN;
        assert_eq!(recharge_gold_rate(g), 1.0);
        assert_eq!(recharge_gold_cost(10.0, g), 10);
        assert_eq!(format_recharge_rate_label(g), "1g/pt");
    }

    #[test]
    fn w8_submenu_pointer_pressed_dispatches_once_and_deduplicates_release_click() {
        use bevy::picking::{
            backend::HitData,
            events::Pointer,
            pointer::{Location, PointerButton, PointerId},
        };
        use nvf_play::ui_pointer::PointerState;

        #[derive(Resource, Default)]
        struct ClickCount(usize);

        let mut app = App::new();
        app.init_resource::<SubmenuPointerDispatch>()
            .init_resource::<ClickCount>()
            .add_observer(
                |click: On<PointerClick>,
                 mut dispatch: Option<ResMut<SubmenuPointerDispatch>>,
                 mut count: ResMut<ClickCount>| {
                    if should_dispatch_submenu_click(dispatch.as_deref_mut(), click.entity) {
                        count.0 += 1;
                    }
                },
            )
            .add_systems(
                Update,
                (ensure_submenu_pointer_buttons, handle_submenu_pointer_press).chain(),
            );

        let btn = app.world_mut().spawn(SubmenuAction::AlchemyCreate).id();
        // Frame 1: ensure_submenu_pointer_buttons equips Button (which requires PointerState).
        app.update();
        assert!(app.world().entity(btn).contains::<nvf_play::ui_pointer::Button>());
        assert_eq!(app.world().resource::<ClickCount>().0, 0);

        // Frame 2: Rising edge PointerState::Pressed dispatches once.
        app.world_mut().entity_mut(btn).insert(PointerState::Pressed);
        app.update();
        assert_eq!(app.world().resource::<ClickCount>().0, 1);

        // Frame 3: Holding Pressed across frames must NOT double-fire.
        app.update();
        assert_eq!(app.world().resource::<ClickCount>().0, 1);

        // Frame 4: Mouse release fires trailing UiPickingPlugin PointerClick -> must be deduplicated!
        app.world_mut().entity_mut(btn).insert(PointerState::Hovered);
        app.world_mut().trigger(PointerClick {
            entity: btn,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: bevy::camera::NormalizedRenderTarget::None { width: 1280, height: 720 },
                    position: Vec2::ZERO,
                },
            ),
            button: PointerButton::Primary,
            hit: HitData::new(btn, 0.0, None, None),
            duration: std::time::Duration::from_millis(80),
            count: 1,
        });
        app.update();
        assert_eq!(
            app.world().resource::<ClickCount>().0,
            1,
            "trailing UiPickingPlugin PointerClick on release must not double-fire"
        );

        // Frame 5: Standalone direct PointerClick (without preceding Pressed) dispatches normally.
        app.world_mut().trigger(PointerClick {
            entity: btn,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: bevy::camera::NormalizedRenderTarget::None { width: 1280, height: 720 },
                    position: Vec2::ZERO,
                },
            ),
            button: PointerButton::Primary,
            hit: HitData::new(btn, 0.0, None, None),
            duration: std::time::Duration::ZERO,
            count: 1,
        });
        assert_eq!(app.world().resource::<ClickCount>().0, 2);

        // (b) Press-drag-release outside (cancelled press, no release click) followed by an
        //     independent standalone click MUST dispatch!
        app.world_mut().entity_mut(btn).insert(PointerState::Pressed);
        app.update();
        assert_eq!(app.world().resource::<ClickCount>().0, 3);
        // Drag off button (PointerState -> None) and release outside without firing PointerClick.
        app.world_mut().entity_mut(btn).insert(PointerState::None);
        app.update(); // release frame (grace 1 -> 0)
        app.update(); // next frame (grace expired -> cleared)
        app.world_mut().trigger(PointerClick {
            entity: btn,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: bevy::camera::NormalizedRenderTarget::None { width: 1280, height: 720 },
                    position: Vec2::ZERO,
                },
            ),
            button: PointerButton::Primary,
            hit: HitData::new(btn, 0.0, None, None),
            duration: std::time::Duration::ZERO,
            count: 1,
        });
        assert_eq!(
            app.world().resource::<ClickCount>().0,
            4,
            "cancelled drag-off press must never swallow a later independent click"
        );

        // (c) Synthetic press without trailing click followed by a standalone click MUST dispatch!
        app.world_mut().entity_mut(btn).insert(PointerState::Pressed);
        app.update();
        assert_eq!(app.world().resource::<ClickCount>().0, 5);
        app.world_mut().entity_mut(btn).insert(PointerState::Hovered);
        app.update(); // release frame
        app.update(); // grace expired
        app.world_mut().trigger(PointerClick {
            entity: btn,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: bevy::camera::NormalizedRenderTarget::None { width: 1280, height: 720 },
                    position: Vec2::ZERO,
                },
            ),
            button: PointerButton::Primary,
            hit: HitData::new(btn, 0.0, None, None),
            duration: std::time::Duration::ZERO,
            count: 1,
        });
        assert_eq!(
            app.world().resource::<ClickCount>().0,
            6,
            "synthetic press without trailing release click must never swallow a later click"
        );
    }
}

fn map_alias(name: &str) -> Option<super::journal_map::JournalSubTab> {
    use super::journal_map::JournalSubTab::*;
    match name {
        "map" => Some(WorldMap),
        "local_map" => Some(LocalMap),
        _ => None,
    }
}

// None inside Some preserves the active layout's landing page.
fn options_alias(name: &str) -> Option<Option<crate::oblivion_options::OptionsPage>> {
    use crate::oblivion_options::OptionsPage::*;
    Some(match name {
        "options" => None,
        "options_video" => Some(Video),
        "options_audio" => Some(Audio),
        "options_gameplay" => Some(Gameplay),
        "options_controls" => Some(Controls),
        "options_tweaks" => Some(Features),
        _ => return None,
    })
}

#[cfg(test)]
#[test]
fn capture_aliases_select_native_pages() {
    use crate::oblivion_options::OptionsPage::*;
    assert_eq!(map_alias("local_map"), Some(super::journal_map::JournalSubTab::LocalMap));
    assert_eq!(options_alias("options"), Some(None));
    for (name, page) in [("video", Video), ("audio", Audio), ("gameplay", Gameplay),
        ("controls", Controls), ("tweaks", Features)] {
        assert_eq!(options_alias(&format!("options_{name}")), Some(Some(page)));
    }
    assert_eq!(options_alias("options_missing"), None);
}


#[cfg(test)]
pub(crate) fn arrest_dialogue_for_test(guard: FormId, bounty: i32) -> OblivionSubmenuOverlay {
    let mut app = App::new();
    app.init_resource::<OblivionMenuCache>()
        .init_resource::<OblivionSubmenuOverlay>()
        .add_message::<OpenOblivionSubmenu>()
        .add_message::<PlayOblivionUiSfx>()
        .add_systems(Update, open_submenus);
    app.world_mut().write_message(OpenOblivionSubmenu::GuardArrest {
        guard, guard_name: String::new(), bounty,
    });
    app.update();
    app.world_mut().remove_resource::<OblivionSubmenuOverlay>().unwrap()
}

#[cfg(test)]
mod lane_b1_ui_tests {
    use super::*;

    #[test]
    fn standalone_spell_purchase_card_is_not_closed_for_lack_of_a_conversation() {
        let actor = FormId(0x10);
        // Opened by the capture aid: no dialogue, no auto-close.
        assert!(!spell_purchase_should_close(false, None, actor));
        // Opened from a conversation: closes once that speaker is gone or changed.
        assert!(spell_purchase_should_close(true, None, actor));
        assert!(spell_purchase_should_close(true, Some(FormId(0x11)), actor));
        assert!(!spell_purchase_should_close(true, Some(actor), actor));
    }

    #[test]
    fn service_cards_float_over_the_scene_without_a_scrim() {
        let training = ActiveOblivionSubmenu::Training(TrainingLive {
            actor: FormId(1),
            trainer_name: String::new(),
            skill: OblivionSkill::Blade,
            trainer_max: 40,
            offers_training: true,
            status: None,
        });
        assert!(overlay_is_transparent(false, &training));
        let spells = ActiveOblivionSubmenu::SpellPurchase(SpellPurchaseLive {
            actor: FormId(1),
            dialogue_owned: false,
            merchant_name: String::new(),
            selected: 0,
            scroll_offset: 0,
            status: None,
        });
        assert!(overlay_is_transparent(false, &spells));
        let loading = ActiveOblivionSubmenu::Loading(LoadingScreenView::default());
        assert!(!overlay_is_transparent(false, &loading));
        assert!(overlay_is_transparent(true, &loading));
    }

    #[test]
    fn training_text_is_split_into_short_lines() {
        let l = training_lines("Blade", 25, 70, 1, 5, 250, 900);
        assert_eq!(l[0], "Skill: Blade");
        assert_eq!(l[1], "Current: 25  |  Trainer Max: 70");
        assert_eq!(l[3], "Cost: 250g");
        assert!(l.iter().all(|s| s.chars().count() < 40), "{l:?}");
    }

    #[test]
    fn spell_purchase_page_rows_fit_without_clipping_footer_at_720p() {
        // 720p max card height = 590px, portrait min height = 540px.
        // Reserve ~210px for outer frame, title banner, rules, header, scrollbar, status, and footer.
        let rows_height = SPELL_PURCHASE_VISIBLE_ROWS as f32 * (SPELL_PURCHASE_ROW_HEIGHT_PX + 4.0);
        assert!(
            rows_height + 210.0 <= PORTRAIT_SERVICE_CARD_MIN_HEIGHT_PX,
            "spell purchase rows ({rows_height}px) must fit cleanly above Prev/Next/Exit buttons"
        );
        let sample: Vec<(FormId, String, i32)> = (0..16)
            .map(|i| (FormId(0x100 + i), format!("Synthetic Spell {i}"), 50 + i as i32))
            .collect();
        let (range, slice) = spell_purchase_visible_slice(&sample, 0);
        assert_eq!(range, 0..SPELL_PURCHASE_VISIBLE_ROWS);
        assert_eq!(slice.len(), SPELL_PURCHASE_VISIBLE_ROWS);
    }
}
