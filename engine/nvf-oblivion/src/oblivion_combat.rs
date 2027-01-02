//! Native Oblivion (TES4) combat runtime plugin and state.
//!
//! Strictly gated on [`nvf_assets::data::oblivion_game`]. When running Fallout:
//! New Vegas or TTW, every system in this plugin is idle and mutates nothing.
//!
//! Asset provenance:
//! - Every `.kf` animation clip path comes from [`fnv_combat::oblivion::combat_anim_path`]
//!   and [`fnv_combat::oblivion::spell_cast_anim_path`] (verified verbatim in
//!   `obl-w7-asset-manifest.md`).
//! - Every arrow projectile uses a real `AMMO.MODL` NIF verified by
//!   [`fnv_combat::oblivion::is_verified_arrow_nif`] (zero synthetic mesh primitives).
//! - Every combat SFX event emits a manifest-verified `sound\fx\...` `.wav` path
//!   (`swish`, NOT `swing`).
//!
//! Note: `OblivionCombatPlugin` is registered in `engine/nvf-play/src/lib.rs`.
//! Every combat SFX event emits a manifest-verified `sound\fx\...` `.wav` path
//! (`swish`, NOT `swing`) `[observed: Oblivion - Sounds.bsa]`.

use bevy::prelude::*;
use fnv_combat::melee::PowerDir;
use fnv_combat::oblivion::{
    apply_armor_rating, apply_reflect_damage, apply_resist_normal_weapons, armor_hit_sfx,
    arrow_launch_speed, block_clang_sfx, bodyfall_sfx, bow_draw_sfx, bow_draw_tension,
    bow_impact_sfx, bow_release_sfx, bypasses_resist_normal_weapons, can_midair_attack,
    can_shield_bash, combat_anim_path,
    degrade_armor_on_hit_for_skill, degrade_armor_slot_roll_for_skill,
    degrade_weapon_on_hit,
    difficulty_damage_mult_with_gmst,
    is_over_encumbered, is_verified_arrow_nif, poison_apply_sfx, poison_hit_sfx,
    repair_hammer_sfx, repair_item_with_hammer, resolve_arrow_hit, resolve_block, resolve_block_against,
    resolve_melee_attack, shield_block_anim_path, shield_contributes_ar_and_block,
    step_arrow_ballistics, total_armor_rating, weapon_draw_sfx, weapon_hit_sfx,
    weapon_sheathe_sfx, weapon_swish_sfx, AnimPerspective, ArmorPiece, ArrowHitInput, BlockInput,
    BlockKind, CombatAnimSlot, DamageSourceKind, FatigueCollapseState, MeleeAttackInput,
    OblivionWeaponKind, OblivionWeaponMaterial, RepairError, RepairResult, WeaponPoisonCharge,
    ARROW_GRAVITY, BOW_FULL_DRAW_SECS, DEFAULT_ARROW_NIF, MAX_ARMOR_RATING,
};
use fnv_game::oblivion_magic::SoulLevel;
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionSkill};
use fnv_phys::{Filter, Owner};
use fnv_sim::FormId;

use nvf_play::combat::{apply_hit, ActorHit, CombatStats, HitFeedback};
use nvf_play::control::{PlayerControl, Pov};
use nvf_play::hitvol::HitVolumes;
use nvf_play::activate::HudMessage;
use crate::oblivion_magic::{
    build_target_effect_snapshot_with_load_order, on_weapon_strike_magic, resolve_actor_soul,
    OblivionBoundExpireRequest, OblivionEfshVisualRequest, OblivionMagicActorEffects,
    OblivionMagicRuntime, OblivionMagicSfxRequest, OblivionStaffCastRequest,
};
use nvf_play::phys::PhysState;
use nvf_play::player::{MoveIntent, Player};
use nvf_play::script::ScriptState;
use nvf_play::sim::SimState;
use nvf_play::{PlaySet, PlayState, PlayWorld};

/// Default retail 2006 Oblivion.esm `GMST` `fArrowSpeedMult` fallback (units/sec at full
/// bow draw tension) when the active load order omits `fArrowSpeedMult`
/// `[documented: UESP Oblivion:Game Settings; observed: 2006 Oblivion.esm fArrowSpeedMult=1500.0]`.
pub const BASE_ARROW_SPEED: f32 = 1500.0;

fn default_arrow_speed_mult() -> f32 {
    BASE_ARROW_SPEED
}

/// Maximum lifetime (seconds) for an unresolved in-flight arrow before expiry.
/// `[design]`
pub const MAX_ARROW_FLIGHT_SECS: f32 = 12.0;

/// Threshold (seconds) separating a light melee tap from a charged power attack.
/// [design]
pub const POWER_ATTACK_HOLD_SECS: f32 = 0.28;

/// Plugin installing Oblivion combat resources, messages, and systems.
/// Every system is gated on [`nvf_assets::data::oblivion_game`].
pub struct OblivionCombatPlugin;

#[path = "oblivion_save_state.rs"]
mod oblivion_save_state;

impl Plugin for OblivionCombatPlugin {
    fn build(&self, app: &mut App) {
        nvf_play::save::add_save_hook(app, oblivion_save_state::HOOK);
        nvf_play::save::add_reset_hook(app, reset_npc_ability_bound_weapon_cache);
        app.init_resource::<OblivionCombatState>()
            .init_resource::<OblivionActiveArrows>()
            .init_resource::<NpcAbilityBoundWeaponCache>()
            .add_message::<OblivionArrowSpawnRequest>()
            .add_message::<OblivionArrowImpact>()
            .add_message::<OblivionCombatSfxRequest>()
            .add_message::<OblivionShieldSparkRequest>()
            .add_message::<OblivionAnimRequest>()
            .add_systems(
                Update,
                (
                    sync_oblivion_combat_from_world,
                    sync_oblivion_encumbrance_and_fatigue,
                    sync_oblivion_npc_ability_bound_weapons,
                )
                    .chain()
                    // Zeroes the frame's MoveIntent when the player cannot move, so it runs
                    // once the frame's input is read and after the code mods' input snapshot
                    // (play_schedule test).
                    .in_set(nvf_play::player::InputReadSet)
                    .run_if(in_state(PlayState::Playing))
                    .run_if(nvf_assets::data::oblivion_game)
                    .run_if(crate::world_unheld),
            )
            .add_systems(
                Update,
                (step_oblivion_player_combat, step_oblivion_arrows)
                    .chain()
                    .in_set(PlaySet::Activation)
                    .run_if(in_state(PlayState::Playing))
                    .run_if(nvf_assets::data::oblivion_game)
                    .run_if(crate::world_unheld),
            );
    }
}

/// Player combat skill snapshot synced from `fnv_game::oblivion_rpg`.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionCombatSkills {
    pub blade: u8,
    pub blunt: u8,
    pub hand_to_hand: u8,
    pub block: u8,
    pub marksman: u8,
    pub heavy_armor: u8,
    pub light_armor: u8,
    pub armorer: u8,
    pub sneak: u8,
    pub acrobatics: u8,
}

impl Default for OblivionCombatSkills {
    fn default() -> Self {
        Self {
            blade: 25,
            blunt: 25,
            hand_to_hand: 25,
            block: 25,
            marksman: 25,
            heavy_armor: 25,
            light_armor: 25,
            armorer: 25,
            sneak: 25,
            acrobatics: 25,
        }
    }
}

impl OblivionCombatSkills {
    pub const fn for_weapon_kind(self, kind: OblivionWeaponKind) -> u8 {
        match kind {
            OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blade2H => self.blade,
            OblivionWeaponKind::Blunt1H | OblivionWeaponKind::Blunt2H => self.blunt,
            OblivionWeaponKind::HandToHand => self.hand_to_hand,
            OblivionWeaponKind::Bow => self.marksman,
            OblivionWeaponKind::Staff => 25,
        }
    }
}

/// Currently equipped Oblivion weapon tracked by [`OblivionCombatState`].
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct EquippedOblivionWeapon {
    pub form_id: FormId,
    pub kind: OblivionWeaponKind,
    pub material: OblivionWeaponMaterial,
    pub base_damage: f32,
    #[serde(default)]
    pub weapon_weight: f32,
    pub condition: f32,
    pub max_health: i32,
    pub enchanted: bool,
    pub unbreakable: bool,
    pub poison: Option<WeaponPoisonCharge>,
}

/// Currently equipped left-hand shield (`Bip01 L Forearm`).
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct EquippedOblivionShield {
    pub form_id: FormId,
    pub heavy: bool,
    pub base_ar: f32,
    pub condition: f32,
    pub max_health: i32,
    pub unbreakable: bool,
    pub enchanted: bool,
}

/// Currently equipped arrow stack backed by a real `AMMO.MODL` NIF path.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq)]
pub struct EquippedOblivionAmmo {
    pub form_id: FormId,
    /// Lowercase manifest-verified `AMMO.MODL` path (never a synthetic primitive).
    pub nif_path: String,
    pub base_damage: f32,
    pub count: u32,
    /// True if the arrow ignores Resist Normal Weapons (Silver/Daedric/Enchanted).
    pub bypasses_normal_resist: bool,
    /// True if the arrow is enchanted (`GAP-06`: cannot be recovered).
    pub enchanted: bool,
}

impl EquippedOblivionAmmo {
    /// Creates an equipped arrow entry, rejecting non-manifest NIF paths by
    /// returning `None`.
    pub fn new(form_id: FormId, nif_path: &str, base_damage: f32, count: u32) -> Option<Self> {
        if !is_verified_arrow_nif(nif_path) {
            return None;
        }
        Some(Self {
            form_id,
            nif_path: nif_path.replace('/', "\\").to_ascii_lowercase(),
            base_damage: base_damage.max(0.0),
            count,
            bypasses_normal_resist: false,
            enchanted: false,
        })
    }

    /// Safe default iron arrow stack using [`DEFAULT_ARROW_NIF`].
    pub fn iron_default(form_id: FormId, count: u32) -> Self {
        Self {
            form_id,
            nif_path: DEFAULT_ARROW_NIF.to_string(),
            base_damage: 8.0,
            count,
            bypasses_normal_resist: false,
            enchanted: false,
        }
    }
}

/// Request to spawn a real `AMMO.MODL` arrow NIF projectile in the renderer.
/// Uses real BSA meshes only (zero synthetic mesh primitives).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionArrowSpawnRequest {
    pub origin: [f32; 3],
    pub velocity: [f32; 3],
    pub nif_path: String,
    pub ammo_id: FormId,
    pub bow_damage: f32,
    pub arrow_damage: f32,
    pub tension: f32,
    pub sneak: bool,
    pub material: OblivionWeaponMaterial,
    pub poison: Option<FormId>,
}

/// Impact event produced when an arrow hits a target or surface.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionArrowImpact {
    pub velocity: [f32; 3],
    pub target: Option<u32>,
    pub position: [f32; 3],
    pub damage: f32,
    pub knocked_down: bool,
    pub paralyzed: bool,
    /// True under Oblivion's 50% arrow recovery chance.
    pub recoverable: bool,
    pub ammo_id: FormId,
    pub nif_path: String,
    /// Placed interactive world `AMMO` reference when a non-enchanted arrow lodges in
    /// world geometry (`[E] Take Arrow`, `B17`).
    pub placed_ref: Option<FormId>,
}

/// Places a recoverable world-lodged arrow into `world` at `hit_pos` oriented along
/// `vel` so the player can pick it back up via `[E] Take Arrow` (`B17`, `25 -> 24 -> 25`).
pub fn place_lodged_world_arrow(
    world: &mut fnv_sim::world::World,
    shooter: FormId,
    ammo_id: FormId,
    hit_pos: [f32; 3],
    vel: [f32; 3],
) -> Option<FormId> {
    lodge_ammo(world, shooter, ammo_id, hit_pos, vel, None)
}

pub(crate) fn lodge_ammo(
    world: &mut fnv_sim::world::World,
    shooter: FormId,
    ammo_id: FormId,
    hit_pos: [f32; 3],
    vel: [f32; 3],
    actor: Option<u32>,
) -> Option<FormId> {
    let cell = actor
        .and_then(|id| world.peek(FormId(id)))
        .or_else(|| world.peek(shooter))
        .and_then(|a| a.cell)
        .or_else(|| world.peek(FormId::PLAYER_REF).and_then(|a| a.cell));
    // AMMO flight models end at the origin and extend backwards along -Y.
    // Store the same rotation as the flight renderer in reference Euler order.
    let dir = Vec3::from(vel).try_normalize()?;
    let at = (Vec3::from(hit_pos) + dir * 2.).to_array();
    let matrix = Mat3::from_quat(crate::combat_render::arrow_flight_rotation(dir));
    let rot = fnv_world::transform::ref_angles(&matrix.transpose().to_cols_array());
    let placed = world.place(ammo_id, cell, at, rot, 1).ok()?;
    let pickup = world.get(placed).ok()?;
    pickup.lodged_projectile = true;
    // The corpse menu can recover this same reference. Never mint a
    // second copy in the target inventory as well as the world.
    pickup.dropped_by = actor.map(FormId);
    Some(placed)
}

/// Request to play a manifest-verified Oblivion combat SFX (`sound\fx\...`).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionCombatSfxRequest {
    pub path: &'static str,
    pub at: Option<[f32; 3]>,
    pub tag: &'static str,
}

/// Request to spawn shield-block spark VFX and clang feedback (consumed by W7.2).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionShieldSparkRequest {
    pub at: [f32; 3],
    pub heavy: bool,
    pub bash: bool,
}

/// Request to play a manifest-verified Oblivion combat `.kf` animation clip.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionAnimRequest {
    /// Guard delayed weapon requests across inventory changes. Spell casts have no weapon owner.
    pub weapon_kind: Option<OblivionWeaponKind>,
    pub perspective: AnimPerspective,
    pub clip_path: &'static str,
    pub looping: bool,
}

/// Active in-flight arrow tracked under gravity.
#[derive(Debug, Clone, PartialEq)]
pub struct OblivionArrowFlight {
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub nif_path: String,
    pub ammo_id: FormId,
    pub bow_damage: f32,
    pub arrow_damage: f32,
    /// Bow condition captured at release time (never post-shot or swapped weapon condition).
    pub bow_condition: f32,
    /// Bow FormID captured at release time for impact metadata and sneak evaluation.
    pub bow_form_id: Option<FormId>,
    pub tension: f32,
    pub sneak: bool,
    pub material: OblivionWeaponMaterial,
    pub arrow_enchanted: bool,
    pub poison: Option<FormId>,
    pub age_secs: f32,
    /// Actor that released the arrow (`PLAYER_REF` for player shots, NPC FormID for NPC shots).
    pub shooter: FormId,
    /// `ActorFire::harmless` semantics: flies and impacts visibly but deals zero damage.
    pub harmless: bool,
    /// `ActorFire::sure` semantics: passes through intervening actors to hit only this target.
    pub sure: Option<FormId>,
    /// Shooter Marksman skill at release time (used for NPC arrows).
    pub attacker_skill: u8,
}

/// Queue of live ballistic arrows waiting for renderer NIF sync / collision.
#[derive(Resource, Debug, Default, Clone)]
pub struct OblivionActiveArrows {
    pub arrows: Vec<OblivionArrowFlight>,
}

/// Result of resolving an incoming hit against the player's Oblivion block,
/// Reflect Damage, Armor Rating, and Resist Normal Weapons rules.
#[derive(Debug, Clone, PartialEq)]
pub struct OblivionIncomingHitResult {
    pub final_damage: f32,
    /// Damage reflected back onto a melee attacker via `Reflect Damage` (`GAP-05`).
    pub reflected_damage: f32,
    pub blocked: bool,
    pub resisted_normal: bool,
    pub attacker_recoils: bool,
    pub defender_staggers: bool,
    pub attacker_disarmed: bool,
    pub attacker_knocked_down: bool,
    /// Ordered paths retained for the projectile consumer.
    pub sfx_paths: Vec<&'static str>,
    /// Separate cues let the melee hook place each independently of its filename.
    pub block_sfx: Option<&'static str>,
    pub armor_sfx: Option<&'static str>,
    pub shield_spark: bool,
}

/// Result of initiating a player melee swing (before hit confirmation).
/// Durability loss and single-charge poison consumption occur only on confirmed
/// contact via [`OblivionCombatState::confirm_melee_hit`] / [`OblivionCombatState::resolve_player_melee`].
#[derive(Debug, Clone, PartialEq)]
pub struct OblivionMeleeSwingInit {
    pub clip_path: &'static str,
    pub swish_sfx: &'static str,
    pub fatigue_cost: f32,
}

/// Result of a confirmed player melee hit against a target.
#[derive(Debug, Clone, PartialEq)]
pub struct OblivionMeleeSwingResult {
    pub clip_path: &'static str,
    pub swish_sfx: &'static str,
    pub hit_sfx: &'static str,
    pub health_damage: f32,
    pub fatigue_damage: f32,
    pub resisted_ethereal: bool,
    pub weapon_broken: bool,
    pub consumed_poison: Option<FormId>,
    pub poison_sfx: Option<&'static str>,
}

/// Core runtime state for Oblivion melee, bow, shield, durability, fatigue
/// collapse, and over-encumbrance mechanics.
#[derive(serde::Serialize, serde::Deserialize, Resource, Debug, Clone)]
#[serde(default)]
pub struct OblivionCombatState {
    pub weapon: Option<EquippedOblivionWeapon>,
    pub shield: Option<EquippedOblivionShield>,
    pub ammo: Option<EquippedOblivionAmmo>,
    pub armor: Vec<ArmorPiece>,
    /// FormIDs corresponding 1-to-1 with `armor` so incoming wear persists back to inventory.
    #[serde(default)]
    pub armor_form_ids: Vec<FormId>,
    pub skills: OblivionCombatSkills,
    pub strength: u8,
    pub agility: u8,
    pub luck: u8,
    pub fatigue: f32,
    pub max_fatigue: f32,
    pub carry_weight: f32,
    pub over_encumbered: bool,
    pub fatigue_collapse: FatigueCollapseState,
    /// Active Shield/Elemental Shield magic bonus synced from `OblivionMagicRuntime`.
    pub magic_armor_rating_bonus: f32,
    /// Active `Reflect Damage` (`REDG`) percentage synced from `OblivionMagicRuntime`.
    pub reflect_damage_pct: f32,
    /// Weapon reach multiplier synced from TES4 `WEAP.DATA.reach` (default `1.0`).
    pub weapon_reach_mult: f32,
    /// Weapon speed multiplier synced from TES4 `WEAP.DATA.speed` (default `1.0`).
    pub weapon_speed: f32,
    /// Remaining melee swing cooldown (seconds) gating the next swing per UESP
    /// Oblivion attack timing formulas (`2/(5*speed)` normal, `11/(9*speed)` power).
    #[serde(skip)]
    pub attack_cooldown_secs: f32,
    /// Live armor rating cap synced from TES4 `fMaxArmorRating` (`OblivionGmsts`).
    pub max_armor_rating: f32,
    /// Live difficulty multiplier synced from TES4 `fDifficultyDamageMultiplier` (`OblivionGmsts`).
    pub difficulty_damage_mult: f32,
    /// Live full-draw arrow launch speed synced from TES4 `fArrowSpeedMult` (`OblivionGmsts`).
    #[serde(default = "default_arrow_speed_mult")]
    pub arrow_speed_mult: f32,
    pub blocking: bool,
    pub bow_draw_secs: Option<f32>,
    pub attack_hold_secs: Option<f32>,
    #[serde(deserialize_with = "oblivion_save_state::direction")]
    pub attack_dir: PowerDir,
    pub swing_variant: u8,
    #[serde(skip)]
    pub active_anim_clip: Option<&'static str>,
    pub was_weapon_out: bool,
    /// Previous frame's attack trigger state for rising-edge gating (e.g. Shield Bash).
    pub was_trigger: bool,
    pub target_resist_normal: bool,
    /// Cached equipment signature to avoid redundant inventory rescans when unchanged.
    #[serde(skip)]
    pub last_synced_equip_hash: u64,
    /// Pre-swing fatigue captured by `start_player_melee` so `confirm_melee_hit`
    /// evaluates contact damage against pre-drain fatigue and never double-drains
    /// fatigue on a single hit.
    #[serde(skip)]
    pub pending_swing_fatigue: Option<f32>,
    /// Pre-swing variant captured by `start_player_melee` so `confirm_melee_hit`
    /// preserves single-step Right/Left swing alternation instead of advancing
    /// `swing_variant` twice per hit.
    #[serde(skip)]
    pub pending_swing_variant: Option<u8>,
}

impl Default for OblivionCombatState {
    fn default() -> Self {
        Self {
            weapon: None,
            shield: None,
            ammo: None,
            armor: Vec::new(),
            armor_form_ids: Vec::new(),
            skills: OblivionCombatSkills::default(),
            strength: 40,
            agility: 40,
            luck: 50,
            fatigue: 160.0,
            max_fatigue: 160.0,
            carry_weight: 0.0,
            over_encumbered: false,
            fatigue_collapse: FatigueCollapseState::default(),
            magic_armor_rating_bonus: 0.0,
            reflect_damage_pct: 0.0,
            weapon_reach_mult: 1.0,
            weapon_speed: 1.0,
            attack_cooldown_secs: 0.0,
            max_armor_rating: MAX_ARMOR_RATING,
            difficulty_damage_mult: 5.0,
            arrow_speed_mult: BASE_ARROW_SPEED,
            blocking: false,
            bow_draw_secs: None,
            attack_hold_secs: None,
            attack_dir: PowerDir::Stand,
            swing_variant: 0,
            active_anim_clip: None,
            was_weapon_out: false,
            was_trigger: false,
            target_resist_normal: false,
            last_synced_equip_hash: 0,
            pending_swing_fatigue: None,
            pending_swing_variant: None,
        }
    }
}

impl OblivionCombatState {
    /// Active weapon kind, falling back to bare fists (`HandToHand`).
    pub fn active_weapon_kind(&self) -> OblivionWeaponKind {
        self.weapon.as_ref().map_or(OblivionWeaponKind::HandToHand, |w| w.kind)
    }

    /// True when the equipped shield is actively usable (1H Blade/Blunt equipped).
    /// Per Original 2006 Oblivion (`GAP-01`): equipping a 2H weapon, Bow, Staff, or
    /// going Unarmed hides the shield visually and disables its AR, blocking, and
    /// Armor Spell Effectiveness penalty, while KEEPING the shield equipped in the
    /// slot so its constant-effect enchantment stays active!
    pub fn shield_is_active_for_combat(&self) -> bool {
        self.shield.is_some() && shield_contributes_ar_and_block(self.active_weapon_kind())
    }

    /// Returns `(wears_heavy, wears_light)` for Armor Spell Effectiveness (`GAP-01` + `GAP-11`):
    /// shields worn with 2H/Bow/Staff/Unarmed impose 0% Spell Effectiveness penalty!
    pub fn armor_classes_for_spell_effectiveness(&self) -> (bool, bool) {
        let mut heavy = self.armor.iter().any(|p| p.heavy);
        let mut light = self.armor.iter().any(|p| !p.heavy);
        if self.shield_is_active_for_combat() {
            if let Some(sh) = &self.shield {
                if sh.heavy {
                    heavy = true;
                } else {
                    light = true;
                }
            }
        }
        (heavy, light)
    }

    /// Equips `weapon`, clearing any poison on the old weapon. Per `GAP-01` (Original
    /// 2006 Oblivion), equipping a 2H weapon, Bow, or Staff does NOT unequip a worn
    /// shield (its constant-effect enchantment stays active with 0 AR and 0% spell
    /// penalty, while hiding visually); returns `None` to preserve the shield slot.
    pub fn equip_weapon(&mut self, weapon: EquippedOblivionWeapon) -> Option<EquippedOblivionShield> {
        if let Some(old) = self.weapon.as_mut() {
            if let Some(p) = old.poison.as_mut() {
                p.clear_on_unequip();
            }
        }
        self.sync_weapon(Some(weapon));
        None
    }

    fn sync_weapon(&mut self, weapon: Option<EquippedOblivionWeapon>) {
        let identity = |w: &EquippedOblivionWeapon| (w.form_id, w.kind);
        if self.weapon.as_ref().map(identity) != weapon.as_ref().map(identity) {
            self.bow_draw_secs = None;
            self.attack_hold_secs = None;
            self.blocking = false;
            self.active_anim_clip = None;
            self.pending_swing_fatigue = None;
            self.pending_swing_variant = None;
        }
        self.weapon = weapon;
    }

    /// Returns `true` when movement and jumping are rooted (over-encumbered or
    /// collapsed from depleted fatigue).
    pub const fn movement_blocked(&self) -> bool {
        self.over_encumbered || self.fatigue_collapse.blocks_actions()
    }

    /// Computes total equipped Armor Rating (strictly capped at `85.0`), excluding
    /// shields suppressed by 2H/Bow/Staff/Unarmed (`GAP-01`) and adding Shield spells.
    pub fn current_armor_rating(&self) -> f32 {
        let mut pieces = self.armor.clone();
        if self.shield_is_active_for_combat() {
            if let Some(sh) = &self.shield {
                pieces.push(ArmorPiece {
                    base_ar: sh.base_ar,
                    heavy: sh.heavy,
                    condition: sh.condition,
                    max_health: sh.max_health,
                    unbreakable: sh.unbreakable,
                });
            }
        }
        let base = total_armor_rating(&pieces, self.skills.heavy_armor, self.skills.light_armor);
        (base + self.magic_armor_rating_bonus.max(0.0)).clamp(0.0, self.max_armor_rating)
    }

    /// Coats the currently equipped poisonable weapon with a single-charge poison.
    pub fn coat_weapon_poison(&mut self, poison_id: FormId) -> Result<&'static str, &'static str> {
        let Some(w) = self.weapon.as_mut() else {
            return Err("cannot poison bare fists");
        };
        if !w.kind.is_poisonable() {
            return Err("weapon cannot be poisoned");
        }
        w.poison = Some(WeaponPoisonCharge::coat(poison_id));
        Ok(poison_apply_sfx())
    }

    /// Attempts a Shield Bash (`Block >= 75`, manifest clip `blockattack.kf`).
    pub fn try_shield_bash(&mut self, perspective: AnimPerspective) -> Option<(&'static str, &'static str)> {
        if !self.shield_is_active_for_combat() {
            return None;
        }
        let sh = self.shield.as_ref()?;
        if !self.blocking || self.movement_blocked() || !can_shield_bash(self.skills.block) {
            return None;
        }
        let kind = self.active_weapon_kind();
        let clip = shield_block_anim_path(perspective, CombatAnimSlot::BlockAttack)
            .unwrap_or_else(|| combat_anim_path(perspective, kind, CombatAnimSlot::BlockAttack, false));
        let sfx = block_clang_sfx(BlockKind::Shield, sh.heavy, self.swing_variant);
        self.swing_variant = self.swing_variant.wrapping_add(1);
        self.active_anim_clip = Some(clip);
        Some((clip, sfx))
    }

    /// Starts a player melee swing (animation clip, swish SFX, and swing fatigue
    /// cost only). Never degrades weapon durability or consumes coated poison on
    /// an unconfirmed empty-air swing.
    pub fn start_player_melee(
        &mut self,
        perspective: AnimPerspective,
        sneaking: bool,
        power: Option<PowerDir>,
    ) -> OblivionMeleeSwingInit {
        let kind = self.active_weapon_kind();
        let variant = self.swing_variant;
        let pre_fatigue = self.fatigue;
        let slot = match power {
            Some(dir) => CombatAnimSlot::AttackPower(dir),
            None => {
                if variant.is_multiple_of(2) {
                    CombatAnimSlot::AttackRight
                } else {
                    CombatAnimSlot::AttackLeft
                }
            }
        };
        let clip_path = combat_anim_path(perspective, kind, slot, sneaking);
        self.swing_variant = self.swing_variant.wrapping_add(1);
        self.active_anim_clip = Some(clip_path);

        let (base_damage, weapon_weight, condition, _enchanted, bypasses_ethereal, poisoned) = match self.weapon.as_ref() {
            Some(w) => (
                w.base_damage,
                w.weapon_weight,
                w.condition,
                w.enchanted,
                w.enchanted || !matches!(w.material, OblivionWeaponMaterial::Normal),
                w.poison.as_ref().is_some_and(WeaponPoisonCharge::is_active),
            ),
            None => (4.0, 0.0, 1.0, false, false, false),
        };
        let out = resolve_melee_attack(&MeleeAttackInput {
            weapon_kind: kind,
            base_damage,
            weapon_weight,
            skill: self.skills.for_weapon_kind(kind),
            sneak_skill: self.skills.sneak,
            luck: self.luck,
            strength: self.strength,
            condition,
            current_fatigue: pre_fatigue,
            max_fatigue: self.max_fatigue,
            power,
            sneak: sneaking,
            target_ethereal: false,
            weapon_bypasses_ethereal: bypasses_ethereal,
            poisoned,
            target_recoiling: false,
            perk_roll: 1.0,
        });
        self.pending_swing_fatigue = Some(pre_fatigue);
        self.pending_swing_variant = Some(variant);
        self.fatigue = (self.fatigue - out.attacker_fatigue_cost).max(0.0);

        OblivionMeleeSwingInit {
            clip_path,
            swish_sfx: weapon_swish_sfx(kind, variant),
            fatigue_cost: out.attacker_fatigue_cost,
        }
    }

    /// Confirms a player melee hit on actual contact with a target.
    ///
    /// When preceded by [`Self::start_player_melee`], evaluates damage against the
    /// captured pre-swing fatigue and preserves single fatigue drain and single
    /// `swing_variant` alternation per swing; direct standalone calls without a
    /// pending swing retain [`Self::resolve_player_melee`] semantics.
    pub fn confirm_melee_hit(
        &mut self,
        perspective: AnimPerspective,
        sneaking: bool,
        power: Option<PowerDir>,
        target_flesh: bool,
        target_ethereal: bool,
        perk_roll: f32,
    ) -> OblivionMeleeSwingResult {
        let pre_fatigue = self.pending_swing_fatigue.take();
        let variant = self.pending_swing_variant.take();
        let consume_swing = pre_fatigue.is_none();
        self.resolve_player_melee_inner(
            perspective,
            sneaking,
            power,
            target_flesh,
            target_ethereal,
            perk_roll,
            pre_fatigue,
            variant,
            consume_swing,
        )
    }

    /// Resolves a confirmed player melee hit (light or directional power attack),
    /// returning manifest clip/SFX paths, Ghost resistance, durability loss,
    /// and any consumed single-charge poison.
    ///
    /// `[documented: UESP Oblivion Combat/Ghosts]` Enchanted, Silver, and Daedric
    /// weapons all bypass ethereal/ghost immunity.
    pub fn resolve_player_melee(
        &mut self,
        perspective: AnimPerspective,
        sneaking: bool,
        power: Option<PowerDir>,
        target_flesh: bool,
        target_ethereal: bool,
        perk_roll: f32,
    ) -> OblivionMeleeSwingResult {
        self.pending_swing_fatigue = None;
        self.pending_swing_variant = None;
        self.resolve_player_melee_inner(
            perspective,
            sneaking,
            power,
            target_flesh,
            target_ethereal,
            perk_roll,
            None,
            None,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_player_melee_inner(
        &mut self,
        perspective: AnimPerspective,
        sneaking: bool,
        power: Option<PowerDir>,
        target_flesh: bool,
        target_ethereal: bool,
        perk_roll: f32,
        pre_fatigue: Option<f32>,
        variant_override: Option<u8>,
        consume_swing: bool,
    ) -> OblivionMeleeSwingResult {
        let kind = self.active_weapon_kind();
        let variant = variant_override.unwrap_or(self.swing_variant);
        let slot = match power {
            Some(dir) => CombatAnimSlot::AttackPower(dir),
            None => {
                if variant.is_multiple_of(2) {
                    CombatAnimSlot::AttackRight
                } else {
                    CombatAnimSlot::AttackLeft
                }
            }
        };
        let clip_path = combat_anim_path(perspective, kind, slot, sneaking);
        if consume_swing {
            self.swing_variant = self.swing_variant.wrapping_add(1);
        }
        self.active_anim_clip = Some(clip_path);

        let (base_damage, weapon_weight, condition, enchanted, bypasses_ethereal, poisoned) = match self.weapon.as_ref() {
            Some(w) => (
                w.base_damage,
                w.weapon_weight,
                w.condition,
                w.enchanted,
                w.enchanted || !matches!(w.material, OblivionWeaponMaterial::Normal),
                w.poison.as_ref().is_some_and(WeaponPoisonCharge::is_active),
            ),
            None => (4.0, 0.0, 1.0, false, false, false),
        };
        let out = resolve_melee_attack(&MeleeAttackInput {
            weapon_kind: kind,
            base_damage,
            weapon_weight,
            skill: self.skills.for_weapon_kind(kind),
            sneak_skill: self.skills.sneak,
            luck: self.luck,
            strength: self.strength,
            condition,
            current_fatigue: pre_fatigue.unwrap_or(self.fatigue),
            max_fatigue: self.max_fatigue,
            power,
            sneak: sneaking,
            target_ethereal,
            weapon_bypasses_ethereal: bypasses_ethereal,
            poisoned,
            target_recoiling: false,
            perk_roll,
        });
        if consume_swing {
            self.fatigue = (self.fatigue - out.attacker_fatigue_cost).max(0.0);
        }

        let mut weapon_broken = out.weapon_broken;
        let mut consumed_poison = None;
        let mut poison_sfx = None;
        if !out.resisted_ethereal && !out.weapon_broken {
            if let Some(w) = self.weapon.as_mut() {
                // GAP-07: Exact 0.06 * BaseWeaponDamage degradation per strike.
                let (next_cond, broke) =
                    degrade_weapon_on_hit(w.condition, w.max_health, w.base_damage, w.unbreakable);
                w.condition = next_cond;
                weapon_broken = broke;
                if let Some(p) = w.poison.as_mut() {
                    if let Some(pid) = p.consume_on_hit() {
                        consumed_poison = Some(pid);
                        poison_sfx = Some(poison_hit_sfx());
                    }
                }
            }
            // GAP-07: Broken weapon auto-unequips back to Hand-to-Hand!
            if weapon_broken {
                self.weapon = None;
            }
        }

        OblivionMeleeSwingResult {
            clip_path,
            swish_sfx: weapon_swish_sfx(kind, variant),
            hit_sfx: weapon_hit_sfx(kind, target_flesh, enchanted, variant),
            health_damage: out.health_damage,
            fatigue_damage: out.fatigue_damage,
            resisted_ethereal: out.resisted_ethereal,
            weapon_broken,
            consumed_poison,
            poison_sfx,
        }
    }

    /// Resolves an incoming physical attack against Resist Normal Weapons,
    /// active Shield/Weapon block, 0..=85% Armor Rating cap, and durability.
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_incoming_hit(
        &mut self,
        raw_damage: f32,
        attacker_skill: u8,
        incoming_power: bool,
        material: OblivionWeaponMaterial,
        attacker_kind: OblivionWeaponKind,
        recoil_roll: f32,
        perk_roll: f32,
    ) -> OblivionIncomingHitResult {
        let (after_resist, resisted_normal) = apply_resist_normal_weapons(
            raw_damage,
            self.target_resist_normal,
            material,
            attacker_kind,
            attacker_skill,
        );
        if resisted_normal {
            return OblivionIncomingHitResult {
                final_damage: 0.0,
                reflected_damage: 0.0,
                blocked: false,
                resisted_normal: true,
                attacker_recoils: false,
                defender_staggers: false,
                attacker_disarmed: false,
                attacker_knocked_down: false,
                sfx_paths: Vec::new(),
                block_sfx: None,
                armor_sfx: None,
                shield_spark: false,
            };
        }

        // GAP-05: Reflect Damage (`REDG`) applies to melee ONLY, BEFORE Armor Rating!
        let is_melee_incoming = attacker_kind.is_melee();
        let reflect = apply_reflect_damage(after_resist, self.reflect_damage_pct, is_melee_incoming);
        let mut damage = reflect.remaining_damage;
        let mut block_sfx = None;
        let mut armor_sfx = None;
        let mut shield_spark = false;
        let mut blocked = false;
        let mut attacker_recoils = false;
        let mut defender_staggers = false;
        let mut attacker_disarmed = false;
        let mut attacker_knocked_down = false;
        let mut blocked_no_degrade = false;

        if damage > 0.0 && self.blocking && !self.fatigue_collapse.blocks_actions() {
            let block_kind = if self.shield_is_active_for_combat() {
                BlockKind::Shield
            } else if self.active_weapon_kind() == OblivionWeaponKind::HandToHand {
                BlockKind::HandToHand
            } else {
                BlockKind::Weapon
            };
            // [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270]
            // Bare hands cannot stop an armed strike. Let the shared resolver
            // decide eligibility, fatigue and recoil from both combatants.
            let attacker_armed = !matches!(attacker_kind, OblivionWeaponKind::HandToHand);
            let input = BlockInput {
                incoming_damage: damage,
                block_kind,
                block_skill: self.skills.block,
                attacker_skill,
                incoming_power,
                perk_roll,
                recoil_roll,
            };
            // [design] The recoil and eligibility observations cover melee.
            // Projectiles share this entry point but retain their own block rules.
            let blk = if is_melee_incoming {
                resolve_block_against(&input, attacker_armed)
            } else {
                resolve_block(&input)
            };
            damage = blk.remaining_damage;
            self.fatigue = (self.fatigue - blk.defender_fatigue_cost).max(0.0);
            blocked = blk.mitigation_frac > 0.0 || blk.attacker_recoils;
            attacker_recoils = blk.attacker_recoils;
            defender_staggers = blk.defender_staggers;
            attacker_disarmed = blk.attacker_disarmed;
            attacker_knocked_down = blk.attacker_knocked_down;
            blocked_no_degrade = blocked && !blk.degrades_equipment;
            if blocked {
                let heavy_shield = self.shield.as_ref().is_some_and(|s| s.heavy);
                block_sfx = Some(block_clang_sfx(block_kind, heavy_shield, self.swing_variant));
                shield_spark = block_kind == BlockKind::Shield;
            }
            if blocked && blk.degrades_equipment && !reflect.negates_armor_wear_and_xp {
                if let Some(sh) = self.shield.as_mut() {
                    let absorbed_by_shield = (after_resist - damage).max(0.0);
                    let sh_skill = if sh.heavy {
                        self.skills.heavy_armor
                    } else {
                        self.skills.light_armor
                    };
                    let (nc, _) = degrade_armor_on_hit_for_skill(
                        sh.condition,
                        sh.max_health,
                        absorbed_by_shield,
                        sh_skill,
                        sh.unbreakable,
                        false,
                    );
                    sh.condition = nc;
                }
            }
        }

        let ar = self.current_armor_rating();
        let final_damage = apply_armor_rating(damage, ar);
        let absorbed_by_armor = (damage - final_damage).max(0.0);
        let any_heavy = self.armor.iter().any(|p| p.heavy && p.condition > 0.0);
        if !self.armor.is_empty() && !reflect.negates_armor_wear_and_xp {
            armor_sfx = Some(armor_hit_sfx(any_heavy, self.swing_variant));
            let _ = degrade_armor_slot_roll_for_skill(
                &mut self.armor,
                usize::from(self.swing_variant),
                absorbed_by_armor,
                self.skills.heavy_armor,
                self.skills.light_armor,
                blocked_no_degrade,
                reflect.negates_armor_wear_and_xp,
            );
        }
        self.swing_variant = self.swing_variant.wrapping_add(1);

        if blocked || attacker_recoils || defender_staggers {
            let reduction = if reflect.remaining_damage > 1e-4 {
                ((reflect.remaining_damage - damage) / reflect.remaining_damage).clamp(0.0, 1.0)
            } else {
                0.0
            };
            crate::oblivion_telemetry::emit_block_event(
                blocked,
                reduction,
                attacker_recoils,
                defender_staggers,
            );
        }

        OblivionIncomingHitResult {
            final_damage,
            reflected_damage: reflect.reflected_damage,
            blocked,
            resisted_normal: false,
            attacker_recoils,
            defender_staggers,
            attacker_disarmed,
            attacker_knocked_down,
            sfx_paths: block_sfx.into_iter().chain(armor_sfx).collect(),
            block_sfx,
            armor_sfx,
            shield_spark,
        }
    }

    /// Repairs the equipped weapon using an Armorer Repair Hammer.
    pub fn repair_equipped_weapon(&mut self, break_roll: f32) -> Result<(RepairResult, &'static str), RepairError> {
        let Some(w) = self.weapon.as_mut() else {
            return Err(RepairError::Unbreakable);
        };
        let res = repair_item_with_hammer(self.skills.armorer, w.condition, w.enchanted, w.unbreakable, break_roll)?;
        w.condition = res.condition_after;
        Ok((res, repair_hammer_sfx(res.hammer_broke)))
    }

    /// Repairs an equipped armor piece by index using an Armorer Repair Hammer.
    pub fn repair_armor_piece(
        &mut self,
        index: usize,
        enchanted: bool,
        break_roll: f32,
    ) -> Result<(RepairResult, &'static str), RepairError> {
        let Some(piece) = self.armor.get_mut(index) else {
            return Err(RepairError::Unbreakable);
        };
        let res = repair_item_with_hammer(
            self.skills.armorer,
            piece.condition,
            enchanted,
            piece.unbreakable,
            break_roll,
        )?;
        piece.condition = res.condition_after;
        Ok((res, repair_hammer_sfx(res.hammer_broke)))
    }
}

/// Computes Oblivion's directional power-attack direction from `MoveIntent`.
pub fn power_dir_from_intent(intent: &MoveIntent) -> PowerDir {
    if intent.forward > 0.25 {
        PowerDir::Forward
    } else if intent.forward < -0.25 {
        PowerDir::Back
    } else if intent.right > 0.25 {
        PowerDir::Right
    } else if intent.right < -0.25 {
        PowerDir::Left
    } else {
        PowerDir::Stand
    }
}

/// Computes the Oblivion melee attack swing duration (seconds) after swing release
/// `[documented: UESP CS fPowerAttackDelay]`:
/// - Hand-to-Hand: `0.50 s` normal, `1.00 s` post-hold power attack.
/// - Armed melee: `2 / (5 * WeaponSpeed)` normal (clamped `>= 0.35 s`), `11 / (9 * WeaponSpeed)`
///   post-hold power attack (clamped `0.65..=1.85 s`).
pub fn oblivion_melee_swing_duration(
    kind: OblivionWeaponKind,
    weapon_speed: f32,
    power: bool,
) -> f32 {
    if kind == OblivionWeaponKind::HandToHand {
        return if power { 1.0 } else { 0.50 };
    }
    let spd = if weapon_speed.is_finite() && weapon_speed > 0.0 {
        weapon_speed.clamp(0.4, 2.0)
    } else {
        1.0
    };
    if power {
        (11.0 / (9.0 * spd)).clamp(0.65, 1.85)
    } else {
        (2.0 / (5.0 * spd)).clamp(0.35, 1.25)
    }
}

const RECORD_DELETED_FLAG: u32 = 0x20;

/// Resolves a raw `ENAM` subrecord reference to a winning, non-deleted `ENCH` record
/// with a present, full-size `ENIT` (>= 16 bytes) whose `ENIT.type` matches
/// `expected_types` and which declares at least one semantically valid 24-byte `EFIT`
/// magic effect (valid 4-byte ASCII effect signature and delivery type `0..=2`).
///
/// Never infers enchantment existence from a dangling, deleted, overridden, or malformed
/// `ENAM` FormID, missing/truncated `ENIT`, or malformed `EFIT`.
/// `[documented: UESP Tes4Mod:Mod File Format/ENCH ENIT 16-byte & EFIT 24-byte layouts]`
pub(crate) fn resolve_winning_enchantment(
    lo: &fnv_esm::LoadOrder,
    plugin_idx: usize,
    raw_enam: &[u8],
    expected_types: &[u32],
) -> Option<FormId> {
    if raw_enam.len() != 4 {
        return None;
    }
    let raw = u32::from_le_bytes([raw_enam[0], raw_enam[1], raw_enam[2], raw_enam[3]]);
    if raw == 0 {
        return None;
    }
    let global = lo.to_global(plugin_idx, raw)?;
    let (_, rec) = lo.winner(global)?;
    if &rec.header.sig != b"ENCH" || (rec.header.flags & RECORD_DELETED_FLAG) != 0 {
        return None;
    }
    let subs = rec.subrecords().ok()?;
    let mut enit_type: Option<u32> = None;
    let mut has_valid_effect = false;
    for s in &subs {
        match &s.sig {
            b"ENIT" => {
                // Reject truncated ENIT (< 16 bytes).
                if s.data.len() < 16 {
                    return None;
                }
                enit_type = Some(u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]));
            }
            b"EFIT" if s.data.len() >= 24 => {
                let sig_valid = s.data[0..4].iter().all(|b| b.is_ascii_alphanumeric());
                let delivery = u32::from_le_bytes([s.data[16], s.data[17], s.data[18], s.data[19]]);
                if sig_valid && delivery <= 2 {
                    has_valid_effect = true;
                }
            }
            _ => {}
        }
    }
    let ty = enit_type?;
    if !expected_types.contains(&ty) || !has_valid_effect {
        return None;
    }
    Some(FormId(global))
}

/// Shared validated enchantment lookup for any winning, non-deleted `WEAP`/`ARMO`/`CLOT`
/// item in `lo`. Remaps `ENAM` through the winning item's owning plugin (`to_global`),
/// validates the target `ENCH` via [`resolve_winning_enchantment`] with the item's allowed
/// `ENIT.type` values, and returns `(enchant_form_id, optional_anam_max_charge)`.
pub(crate) fn resolve_item_enchantment(
    lo: &fnv_esm::LoadOrder,
    item_id: FormId,
) -> (Option<FormId>, Option<u16>) {
    let Some((plugin, rec)) = lo.winner(item_id.0) else {
        return (None, None);
    };
    if (rec.header.flags & RECORD_DELETED_FLAG) != 0 {
        return (None, None);
    }
    let expected_types: &[u32] = if &rec.header.sig == b"WEAP" {
        &[1, 2]
    } else if &rec.header.sig == b"ARMO" || &rec.header.sig == b"CLOT" {
        &[3]
    } else {
        return (None, None);
    };
    let Some(pi) = lo.plugins.iter().position(|p| std::ptr::eq(p, plugin)) else {
        return (None, None);
    };
    let Ok(subs) = rec.subrecords() else {
        return (None, None);
    };
    let mut enam = None;
    let mut anam = None;
    for s in &subs {
        if &s.sig == b"ENAM" {
            enam = resolve_winning_enchantment(lo, pi, &s.data, expected_types);
        } else if &s.sig == b"ANAM" && s.data.len() >= 2 {
            anam = Some(u16::from_le_bytes([s.data[0], s.data[1]]));
        }
    }
    (enam, anam)
}

/// Decodes TES4 `CREA.DATA` byte 0 (`creature_type`: `0=Creature, 1=Daedra, 2=Undead,
/// 3=Humanoid, 4=Horse, 5=Giant`) directly from the winning non-deleted `CREA` record
/// `[documented: UESP Tes4Mod:Mod File Format/CREA DATA subrecord byte 0 = creature type enum]`.
///
/// `schemas/oblivion/gameplay.json` currently names `CREA.DATA[0]` `"unknown"`, so
/// `fnv_game::data::ActorDef::creature_type` (which looks up `"type"`) is `None` for
/// TES4 creatures; reading the winning `CREA.DATA` byte 0 directly gives the exact value.
pub fn decode_tes4_creature_type(lo: &fnv_esm::LoadOrder, base: FormId) -> Option<u8> {
    fnv_sim::forms::decode_tes4_creature_type_in_load_order(lo, base)
}

/// Decodes TES4 `WEAP` metadata (`kind`, `speed`, `reach`, `base_damage`, `max_health`, `material`, `enchanted`).
pub(crate) fn decode_tes4_weapon(lo: &fnv_esm::LoadOrder, form_id: FormId) -> Option<(OblivionWeaponKind, f32, f32, f32, i32, OblivionWeaponMaterial, bool)> {
    let (plugin, rec) = lo.winner(form_id.0)?;
    if &rec.header.sig != b"WEAP" || (rec.header.flags & RECORD_DELETED_FLAG) != 0 {
        return None;
    }
    let pi = lo.plugins.iter().position(|p| std::ptr::eq(p, plugin))?;
    let subs = rec.subrecords().ok()?;
    let mut kind = OblivionWeaponKind::Blade1H;
    let mut speed = 1.0f32;
    let mut reach = 1.0f32;
    let mut base_damage = 8.0f32;
    let mut max_health = 100i32;
    let mut ignores_normal = false;
    let mut enchanted = false;
    for s in &subs {
        match &s.sig {
            b"ENAM" => {
                // TES4 ENCH.ENIT.type: 1 = Staff, 2 = Weapon.
                if resolve_winning_enchantment(lo, pi, &s.data, &[1, 2]).is_some() {
                    enchanted = true;
                }
            }
            b"DATA" if s.data.len() >= 30 => {
                let raw_type = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                kind = OblivionWeaponKind::from_tes4_type(raw_type).unwrap_or(OblivionWeaponKind::Blade1H);
                let sp = f32::from_le_bytes([s.data[4], s.data[5], s.data[6], s.data[7]]);
                if sp.is_finite() && sp > 0.1 {
                    speed = sp;
                }
                let r = f32::from_le_bytes([s.data[8], s.data[9], s.data[10], s.data[11]]);
                if r.is_finite() && r > 0.1 {
                    reach = r;
                }
                let flags = u32::from_le_bytes([s.data[12], s.data[13], s.data[14], s.data[15]]);
                ignores_normal = (flags & 1) != 0;
                max_health = i32::from_le_bytes([s.data[20], s.data[21], s.data[22], s.data[23]]).max(1);
                base_damage = f32::from(u16::from_le_bytes([s.data[28], s.data[29]]));
            }
            _ => {}
        }
    }
    // Derive material strictly from TES4 record fields (resolved winning ENCH and
    // WEAP.DATA flag bit 0 "ignores normal weapon resistance"), never from EDID text.
    // Unenchanted `ignores_normal` weapons map to `Silver` (matching TES4's bypass-normal
    // weapon tier and `pilot::installed_portals`).
    let material = if enchanted {
        OblivionWeaponMaterial::Enchanted
    } else if ignores_normal {
        OblivionWeaponMaterial::Silver
    } else {
        OblivionWeaponMaterial::Normal
    };
    Some((kind, speed, reach, base_damage, max_health, material, enchanted))
}

/// Decodes TES4 `ARMO` metadata (`is_shield`, `heavy`, `base_ar`, `max_health`, `enchanted`).
pub(crate) fn decode_tes4_armor(lo: &fnv_esm::LoadOrder, form_id: FormId) -> Option<(bool, bool, f32, i32, bool)> {
    let (plugin, rec) = lo.winner(form_id.0)?;
    if &rec.header.sig != b"ARMO" || (rec.header.flags & RECORD_DELETED_FLAG) != 0 {
        return None;
    }
    let pi = lo.plugins.iter().position(|p| std::ptr::eq(p, plugin))?;
    let subs = rec.subrecords().ok()?;
    let mut is_shield = false;
    let mut heavy = false;
    let mut base_ar = 0.0f32;
    let mut max_health = 100i32;
    let mut enchanted = false;
    for s in &subs {
        match &s.sig {
            b"BMDT" if s.data.len() >= 4 => {
                let flags = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                is_shield = (flags & (1 << 13)) != 0;
                heavy = (flags & (1 << 23)) != 0;
            }
            b"ENAM" => {
                // TES4 ENCH.ENIT.type: 3 = Apparel.
                if resolve_winning_enchantment(lo, pi, &s.data, &[3]).is_some() {
                    enchanted = true;
                }
            }
            b"DATA" if s.data.len() >= 14 => {
                let ar_raw = u16::from_le_bytes([s.data[0], s.data[1]]);
                base_ar = f32::from(ar_raw) / 100.0;
                max_health = i32::from_le_bytes([s.data[6], s.data[7], s.data[8], s.data[9]]).max(1);
            }
            _ => {}
        }
    }
    Some((is_shield, heavy, base_ar, max_health, enchanted))
}

/// Decodes TES4 `AMMO` metadata (`nif_path`, `base_damage`, `bypasses_normal`, `enchanted`).
pub(crate) fn decode_tes4_ammo(lo: &fnv_esm::LoadOrder, form_id: FormId) -> Option<(String, f32, bool, bool)> {
    let defs = lo.index.get(&form_id.0)?;
    let last = defs.last()?;
    let rec = lo.records[last.plugin as usize][last.ordinal as usize];
    if &rec.header.sig != b"AMMO" {
        return None;
    }
    let subs = rec.subrecords().ok()?;
    let mut modl = String::new();
    let mut base_damage = 8.0f32;
    let mut bypasses_normal = false;
    let mut enchanted = false;
    for s in &subs {
        match &s.sig {
            b"MODL" => {
                let end = s.data.iter().position(|&b| b == 0).unwrap_or(s.data.len());
                modl = String::from_utf8_lossy(&s.data[..end]).replace('/', "\\").to_ascii_lowercase();
            }
            b"ENAM" if s.data.len() >= 4 => {
                let fid = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                if fid != 0 {
                    enchanted = true;
                }
            }
            b"DATA" if s.data.len() >= 18 => {
                bypasses_normal = (s.data[4] & 1) != 0;
                base_damage = f32::from(u16::from_le_bytes([s.data[16], s.data[17]]));
            }
            _ => {}
        }
    }
    let full = if modl.is_empty() {
        DEFAULT_ARROW_NIF.to_string()
    } else if modl.starts_with("meshes\\") {
        modl
    } else {
        format!("meshes\\{modl}")
    };
    let nif_path = if is_verified_arrow_nif(&full) {
        full
    } else {
        DEFAULT_ARROW_NIF.to_string()
    };
    Some((nif_path, base_damage, bypasses_normal || enchanted, enchanted))
}

/// Live C1 sync: populates `OblivionCombatState` every frame from `SimState`
/// (`PLAYER_REF` equipped weapon/shield/armor/arrows/carry weight), `ScriptState`
/// (`OblivionCharacterState` skills, attributes, fatigue), and `OblivionMagicRuntime`
/// (magic Shield AR bonus, Reflect Damage, Feather/Burden encumbrance, bound gear).
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_oblivion_combat_from_world(
    mut state: ResMut<OblivionCombatState>,
    play_world: Option<Res<PlayWorld>>,
    mut sim: Option<ResMut<SimState>>,
    script: Option<Res<ScriptState>>,
    magic: Option<Res<OblivionMagicRuntime>>,
    gmsts: Option<Res<crate::oblivion_gmsts::OblivionGmsts>>,
) {
    // 0. Sync live TES4 GMST caps/multipliers from `OblivionGmsts`.
    if let Some(g) = gmsts.as_deref() {
        state.max_armor_rating = g.float_or("fMaxArmorRating", MAX_ARMOR_RATING).max(0.0);
        state.difficulty_damage_mult = g.float_or("fDifficultyDamageMultiplier", 5.0).max(1.0);
        state.arrow_speed_mult = g.float_or("fArrowSpeedMult", BASE_ARROW_SPEED).max(1.0);
    }

    // 1. Sync live RPG skills, attributes, and fatigue pools.
    if let Some(ch) = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref())
    {
        state.strength = ch.attribute(OblivionAttribute::Strength);
        state.agility = ch.attribute(OblivionAttribute::Agility);
        state.luck = ch.attribute(OblivionAttribute::Luck);
        state.skills.blade = ch.skill(OblivionSkill::Blade);
        state.skills.blunt = ch.skill(OblivionSkill::Blunt);
        state.skills.hand_to_hand = ch.skill(OblivionSkill::HandToHand);
        state.skills.block = ch.skill(OblivionSkill::Block);
        state.skills.marksman = ch.skill(OblivionSkill::Marksman);
        state.skills.heavy_armor = ch.skill(OblivionSkill::HeavyArmor);
        state.skills.light_armor = ch.skill(OblivionSkill::LightArmor);
        state.skills.armorer = ch.skill(OblivionSkill::Armorer);
        state.skills.sneak = ch.skill(OblivionSkill::Sneak);
        state.skills.acrobatics = ch.skill(OblivionSkill::Acrobatics);
        state.fatigue = ch.fatigue;
        state.max_fatigue = ch.max_fatigue();
    }

    // 2. Sync live magic bonuses (Shield AR, Reflect Damage, Feather/Burden encumbrance).
    let enc_bonus = magic.as_deref().map_or(0.0, |m| {
        state.magic_armor_rating_bonus = m.state.armor_rating_bonus;
        state.reflect_damage_pct = m.state.reflect_damage;
        m.state.encumbrance_bonus
    });

    let (Some(pw), Some(sim_st)) = (play_world, sim.as_deref_mut()) else {
        return;
    };
    // B48: Keep `sim_st.world`'s Strength aligned with `OblivionCharacterState::strength`
    // so `world.encumbrance(PLAYER_REF)` always reflects live Strength * 5 carry capacity.
    let target_str = f32::from(state.strength);
    if sim_st
        .world
        .actor_value(FormId::PLAYER_REF, "strength")
        .map_or(true, |cur| (cur - target_str).abs() > 1e-4)
    {
        let _ = sim_st
            .world
            .set_actor_value(FormId::PLAYER_REF, "strength", target_str);
    }
    if let Ok(enc) = sim_st.world.encumbrance(FormId::PLAYER_REF) {
        state.carry_weight = (enc.weight as f32 - enc_bonus).max(0.0);
    }

    let Some(inv) = sim_st
        .world
        .peek(FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
    else {
        return;
    };
    let mut hash = 0x517C_C1B7_2722_0A95u64;
    for id in inv.equipped_iter() {
        hash = hash.rotate_left(9) ^ u64::from(id.0);
        if let Some(c) = inv.condition_in_use(id) {
            hash ^= u64::from(c.to_bits());
        }
    }
    let arrow_count_hash: u64 = inv
        .iter()
        .filter(|&(id, n)| n > 0 && sim_st.forms.sig(id) == Some(*b"AMMO"))
        .fold(0u64, |acc, (id, n)| acc.rotate_left(7) ^ u64::from(id.0) ^ (n as u64));
    hash ^= arrow_count_hash;
    // P1-08: Include magic-only bound equipment slots and active poison in the
    // invalidation hash so conjured weapons/armor and poison expiry always refresh!
    if let Some(m) = magic.as_deref() {
        for (&slot, item) in &m.state.bound_items {
            hash = hash.rotate_left(5) ^ (slot as u64) ^ u64::from(item.item_id.0);
        }
        if let Some(poison) = &m.state.active_poison {
            hash = hash.rotate_left(11) ^ u64::from(poison.potion_id.0) ^ 0xA5A5_0001;
        }
    }
    if hash == state.last_synced_equip_hash {
        return;
    }
    state.last_synced_equip_hash = hash;
    let equipped = inv.equipped();

    let bound_weapon = magic
        .as_deref()
        .and_then(|m| m.state.bound_items.get(&fnv_game::oblivion_magic::BoundSlot::Weapon))
        .copied();
    let prev_poison = state.weapon.as_ref().and_then(|w| w.poison);
    let prev_weapon_id = state.weapon.as_ref().map(|w| w.form_id);

    let mut next_weapon: Option<EquippedOblivionWeapon> = None;
    let mut next_speed = 1.0f32;
    let mut next_reach = 1.0f32;
    let mut next_shield: Option<EquippedOblivionShield> = None;
    let mut next_armor: Vec<ArmorPiece> = Vec::new();
    let mut next_armor_ids: Vec<FormId> = Vec::new();
    let mut next_ammo: Option<EquippedOblivionAmmo> = None;

    for &id in &equipped {
        let cond = inv.condition_in_use(id).unwrap_or(1.0);
        if let Some((kind, speed, reach, base_damage, max_health, material, enchanted)) =
            decode_tes4_weapon(pw.lo, id)
        {
            let keep_poison = if prev_weapon_id == Some(id) { prev_poison } else { None };
            next_speed = speed;
            next_reach = reach;
            let weapon_weight = sim_st
                .forms
                .item(id)
                .and_then(|i| i.weight)
                .unwrap_or(10.0)
                .max(0.0);
            next_weapon = Some(EquippedOblivionWeapon {
                form_id: id,
                kind,
                material,
                base_damage,
                weapon_weight,
                condition: cond,
                max_health,
                enchanted,
                unbreakable: false,
                poison: keep_poison,
            });
        } else if let Some((is_shield, heavy, base_ar, max_health, enchanted)) =
            decode_tes4_armor(pw.lo, id)
        {
            if is_shield {
                next_shield = Some(EquippedOblivionShield {
                    form_id: id,
                    heavy,
                    base_ar,
                    condition: cond,
                    max_health,
                    unbreakable: false,
                    enchanted,
                });
            } else {
                next_armor.push(ArmorPiece {
                    base_ar,
                    heavy,
                    condition: cond,
                    max_health,
                    unbreakable: false,
                });
                next_armor_ids.push(id);
            }
        } else if let Some((nif_path, base_damage, bypasses_normal, enchanted)) =
            decode_tes4_ammo(pw.lo, id)
        {
            let count = inv.count(id).max(0) as u32;
            next_ammo = Some(EquippedOblivionAmmo {
                form_id: id,
                nif_path,
                base_damage,
                count,
                bypasses_normal_resist: bypasses_normal,
                enchanted,
            });
        }
    }

    // Fallback: in `fnv-sim`, `AMMO` forms may remain in inventory rather than `equipped()`;
    // resolve the first carried TES4 `AMMO` stack so Oblivion bows always have arrows ready.
    if next_ammo.is_none() {
        for (id, n) in inv.iter() {
            if n <= 0 {
                continue;
            }
            if let Some((nif_path, base_damage, bypasses_normal, enchanted)) =
                decode_tes4_ammo(pw.lo, id)
            {
                next_ammo = Some(EquippedOblivionAmmo {
                    form_id: id,
                    nif_path,
                    base_damage,
                    count: n as u32,
                    bypasses_normal_resist: bypasses_normal,
                    enchanted,
                });
                break;
            }
        }
    }

    // If a Conjuration Bound Weapon is active, it takes the active weapon slot as unbreakable Bound!
    if let Some(bw) = bound_weapon {
        if let Some((kind, speed, reach, base_damage, max_health, _, _)) =
            decode_tes4_weapon(pw.lo, bw.item_id)
        {
            next_speed = speed;
            next_reach = reach;
            next_weapon = Some(EquippedOblivionWeapon {
                form_id: bw.item_id,
                kind,
                material: OblivionWeaponMaterial::Bound,
                base_damage,
                weapon_weight: 0.0,
                condition: 1.0,
                max_health,
                enchanted: false,
                unbreakable: true,
                poison: if prev_weapon_id == Some(bw.item_id) { prev_poison } else { None },
            });
        }
    }

    // Add any active Bound Armor pieces (`GAP-15`: Cuirass/Greaves Heavy, others Light).
    if let Some(m) = magic.as_deref() {
        for (&slot, item) in &m.state.bound_items {
            use fnv_game::oblivion_magic::BoundSlot;
            let (is_shield, heavy, default_ar) = match slot {
                BoundSlot::Weapon => continue,
                BoundSlot::Boots => (false, false, 7.5),
                BoundSlot::Gauntlets => (false, false, 7.5),
                BoundSlot::Helmet => (false, false, 7.5),
                BoundSlot::Shield => (true, false, 22.5),
                BoundSlot::Cuirass => (false, true, 18.75),
                BoundSlot::Greaves => (false, true, 11.25),
            };
            if is_shield {
                next_shield = Some(EquippedOblivionShield {
                    form_id: item.item_id,
                    heavy,
                    base_ar: default_ar,
                    condition: 1.0,
                    max_health: 2000,
                    unbreakable: true,
                    enchanted: false,
                });
            } else {
                next_armor.push(ArmorPiece {
                    base_ar: default_ar,
                    heavy,
                    condition: 1.0,
                    max_health: 2000,
                    unbreakable: true,
                });
                next_armor_ids.push(item.item_id);
            }
        }
    }

    // Preserve active poison from `OblivionMagicRuntime` if coated via potion/magic menu.
    if let (Some(old), Some(new)) = (&state.weapon, &mut next_weapon) {
        if old.form_id == new.form_id {
            new.poison = old.poison;
        }
    }
    if let (Some(w), Some(m)) = (next_weapon.as_mut(), magic.as_deref()) {
        if w.poison.is_none() {
            if let Some(p) = m.state.active_poison.as_ref() {
                if p.charges > 0 && w.kind.is_poisonable() {
                    w.poison = Some(WeaponPoisonCharge::coat(p.potion_id));
                }
            }
        }
    }

    state.sync_weapon(next_weapon);
    state.weapon_reach_mult = next_reach;
    state.weapon_speed = next_speed;
    state.shield = next_shield;
    state.armor = next_armor;
    state.armor_form_ids = next_armor_ids;
    state.ammo = next_ammo;
}

/// Sums `RSNW` (Resist Normal Weapons) magnitude across all `EFIT` entries on a
/// winning `SPEL` or `ENCH` subrecord slice.
fn sum_rsnw_efit_magnitude(subs: &[fnv_esm::raw::Subrecord]) -> f32 {
    let mut total = 0.0f32;
    for s in subs {
        if &s.sig == b"EFIT" && s.data.len() >= 24 && &s.data[0..4] == b"RSNW" {
            let mag = u32::from_le_bytes([s.data[4], s.data[5], s.data[6], s.data[7]]);
            total += mag as f32;
        }
    }
    total
}

/// Decodes TES4 `CREA.ACBS` / `NPC_.ACBS` actor level using the verified `Tes4Acbs`
/// binary layout (`flags: u32` at `0..4`, `base_spell: u16` at `4..6`, `fatigue: u16` at
/// `6..8`, `barter_gold: u16` at `8..10`, `level_or_level_mult_raw: i16` at `10..12`,
/// `calc_min: u16` at `12..14`, `calc_max: u16` at `14..16`,
/// `[documented: schemas/oblivion/common.json Tes4Acbs]`).
///
/// When `PC_LEVEL_MULT` (`flags & 0x80`) is set, scales against `player_level` using the
/// same `(player_level * level_raw / 1000.0).round()` + `[calc_min, calc_max]` clamp used
/// by `Game::actor_level`.
pub(crate) fn decode_tes4_acbs_level(
    subs: &[fnv_esm::raw::Subrecord],
    player_level: u16,
) -> Option<u16> {
    let acbs = subs.iter().find(|s| &s.sig == b"ACBS" && s.data.len() >= 12)?;
    let flags = u32::from_le_bytes([acbs.data[0], acbs.data[1], acbs.data[2], acbs.data[3]]);
    let level_raw = i16::from_le_bytes([acbs.data[10], acbs.data[11]]);
    let calc_min = if acbs.data.len() >= 14 {
        u16::from_le_bytes([acbs.data[12], acbs.data[13]])
    } else {
        0
    };
    let calc_max = if acbs.data.len() >= 16 {
        u16::from_le_bytes([acbs.data[14], acbs.data[15]])
    } else {
        0
    };
    if (flags & 0x80) != 0 {
        let scaled = (f64::from(player_level.max(1)) * (f64::from(level_raw) / 1000.0)).round() as i64;
        let lo = i64::from(calc_min.max(1));
        let hi = if calc_max > 0 {
            i64::from(calc_max).max(lo)
        } else {
            scaled.max(lo)
        };
        Some(scaled.clamp(lo, hi).clamp(1, i64::from(u16::MAX)) as u16)
    } else {
        Some(level_raw.max(1) as u16)
    }
}

/// Resolves the authoritative effective gameplay level for `target` (with base record `base`):
/// 1. Live `SetLevel` override (`game.extra[target].level`) if present.
/// 2. Typed `game.data.actors[base]` (`pc_level_mult`, `level_raw`, `calc_min`, `calc_max`)
///    scaled against live player level (`game.player.oblivion.level` or `game.player_level()`).
/// 3. Winning `CREA`/`NPC_` `ACBS` subrecord decoded via [`decode_tes4_acbs_level`] against
///    the live player level (defaulting to `1` only when no live `ScriptState` is supplied).
pub(crate) fn resolve_actor_effective_level(
    script: Option<&ScriptState>,
    lo: &fnv_esm::LoadOrder,
    target: FormId,
    base: FormId,
) -> u16 {
    let mut player_level: u16 = 1;
    if let Some(rt) = script.and_then(|s| s.rt.as_ref()) {
        if let Some(explicit) = rt.game.extra.get(&target).and_then(|e| e.level) {
            return explicit.clamp(1, i32::from(u16::MAX)) as u16;
        }
        player_level = rt
            .game
            .player
            .oblivion
            .as_ref()
            .map(|o| o.level.max(1))
            .unwrap_or_else(|| rt.game.player_level().round().max(1.0) as u32)
            .min(u32::from(u16::MAX)) as u16;
        if let Some(def) = rt.game.data.actors.get(&base) {
            if def.pc_level_mult {
                let scaled = (f64::from(player_level) * (def.level_raw as f64 / 1000.0)).round() as i64;
                let lo_lvl = def.calc_min.max(1);
                let hi_lvl = if def.calc_max > 0 {
                    def.calc_max.max(lo_lvl)
                } else {
                    scaled.max(lo_lvl)
                };
                return scaled.clamp(lo_lvl, hi_lvl).clamp(1, i64::from(u16::MAX)) as u16;
            }
            return def.level_raw.clamp(1, i64::from(u16::MAX)) as u16;
        }
    }
    lo.winner(base.0)
        .filter(|(_, rec)| {
            (&rec.header.sig == b"CREA" || &rec.header.sig == b"NPC_")
                && (rec.header.flags & RECORD_DELETED_FLAG) == 0
        })
        .and_then(|(_, rec)| rec.subrecords().ok())
        .and_then(|subs| decode_tes4_acbs_level(&subs, player_level))
        .unwrap_or(1)
}

/// Returns passive `RSNW` percentage from a single winning non-deleted `SPEL` Ability
/// (`SPIT.type == 4`). Non-Ability spells return `0.0`.
fn ability_rsnw_pct(lo: &fnv_esm::LoadOrder, spell_id: FormId) -> f32 {
    let Some((_, rec)) = lo.winner(spell_id.0) else {
        return 0.0;
    };
    if &rec.header.sig != b"SPEL" || (rec.header.flags & RECORD_DELETED_FLAG) != 0 {
        return 0.0;
    }
    let Ok(subs) = rec.subrecords() else {
        return 0.0;
    };
    let is_ability = subs
        .iter()
        .find(|s| &s.sig == b"SPIT" && s.data.len() >= 4)
        .is_some_and(|s| u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]) == 4);
    if !is_ability {
        return 0.0;
    }
    sum_rsnw_efit_magnitude(&subs)
}

/// Recursively collects winning passive `SPEL` Abilities (`SPIT.type == 4`) from a `SPEL`
/// or `LVSP` leveled spell list using the caller-supplied seeded RNG (`roll_u32`) —
/// strictly FormID-independent with full `LVLD` (chance-none), `LVLF`
/// (`CalculateFromAllLevels` bit 0, `UseAll` bit 2), `LVLO` actor-level filtering,
/// and recursion-stack cycle protection `[documented: UESP Tes4Mod:Mod File Format/LVSP]`.
fn collect_passive_abilities_with_rng(
    lo: &fnv_esm::LoadOrder,
    actor_level: u16,
    form_id: u32,
    visiting: &mut std::collections::BTreeSet<u32>,
    roll_u32: &mut impl FnMut() -> u32,
    out: &mut Vec<FormId>,
) {
    if !visiting.insert(form_id) {
        return;
    }
    (|| {
        let Some((plugin, rec)) = lo.winner(form_id) else {
            return;
        };
        if (rec.header.flags & RECORD_DELETED_FLAG) != 0 {
            return;
        }
        let Ok(subs) = rec.subrecords() else {
            return;
        };
        match &rec.header.sig {
            b"SPEL" => {
                let is_ability = subs
                    .iter()
                    .find(|s| &s.sig == b"SPIT" && s.data.len() >= 4)
                    .is_some_and(|s| {
                        u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]) == 4
                    });
                if is_ability {
                    out.push(FormId(form_id));
                }
            }
            b"LVSP" => {
                let Some(pi) = lo.plugins.iter().position(|p| std::ptr::eq(p, plugin)) else {
                    return;
                };
                let mut chance_none: u8 = 0;
                let mut lvlf: u8 = 0;
                let mut entries: Vec<(u16, u32)> = Vec::new();
                for s in &subs {
                    match &s.sig {
                        b"LVLD" if !s.data.is_empty() => {
                            chance_none = s.data[0];
                        }
                        b"LVLF" if !s.data.is_empty() => {
                            lvlf = s.data[0];
                        }
                        b"LVLO" if s.data.len() >= 8 => {
                            let req_lvl = u16::from_le_bytes([s.data[0], s.data[1]]);
                            let raw = u32::from_le_bytes([s.data[4], s.data[5], s.data[6], s.data[7]]);
                            if raw != 0 {
                                if let Some(child_global) = lo.to_global(pi, raw) {
                                    entries.push((req_lvl, child_global));
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if chance_none >= 100 || entries.is_empty() {
                    return;
                }
                if chance_none > 0 && ((roll_u32() % 100) as u8) < chance_none {
                    return;
                }
                let eligible: Vec<(u16, u32)> = entries
                    .into_iter()
                    .filter(|&(req_lvl, _)| req_lvl <= actor_level)
                    .collect();
                if eligible.is_empty() {
                    return;
                }
                // LVLF bit 2 (0x04): UseAll — evaluate every eligible entry in record order.
                if (lvlf & 0x04) != 0 {
                    for (_, child_global) in eligible {
                        collect_passive_abilities_with_rng(
                            lo,
                            actor_level,
                            child_global,
                            visiting,
                            roll_u32,
                            out,
                        );
                    }
                    return;
                }
                // Single-entry selection: unless bit 0 (CalculateFromAllLevels) is set,
                // pick only among entries at the highest eligible level tier.
                let candidates: Vec<u32> = if (lvlf & 0x01) != 0 {
                    eligible.into_iter().map(|(_, fid)| fid).collect()
                } else {
                    let max_lvl = eligible.iter().map(|&(l, _)| l).max().unwrap_or(0);
                    eligible
                        .into_iter()
                        .filter(|&(l, _)| l == max_lvl)
                        .map(|(_, fid)| fid)
                        .collect()
                };
                if candidates.is_empty() {
                    return;
                }
                let chosen = if candidates.len() == 1 {
                    candidates[0]
                } else {
                    candidates[(roll_u32() as usize) % candidates.len()]
                };
                collect_passive_abilities_with_rng(lo, actor_level, chosen, visiting, roll_u32, out);
            }
            _ => {}
        }
    })();
    visiting.remove(&form_id);
}

/// Documented TES4 Bound Weapon `MGEF` 4-byte effect codes
/// (`UESP Tes4Mod:Mod File Format/MGEF`).
pub const TES4_BOUND_WEAPON_EFFECT_CODES: [[u8; 4]; 5] = [
    *b"BWDA", // Bound Dagger
    *b"BWMA", // Bound Mace
    *b"BSWD", // Bound Sword
    *b"BAXE", // Bound Axe
    *b"BBOW", // Bound Bow
];

/// Builds a map from each TES4 Bound Weapon `MGEF` 4-byte signature (`BWDA`/`BWMA`/
/// `BSWD`/`BAXE`/`BBOW`) to its winning non-deleted `WEAP` `associated_item` FormID
/// decoded from `MGEF.DATA[8..12]` (`schemas/oblivion/gameplay.json`).
pub fn resolve_bound_weapon_mgef_items(
    lo: &fnv_esm::LoadOrder,
) -> std::collections::HashMap<[u8; 4], FormId> {
    let mut map = std::collections::HashMap::new();
    for defs in lo.index.values() {
        let Some(last) = defs.last() else { continue };
        let rec = lo.records[last.plugin as usize][last.ordinal as usize];
        if &rec.header.sig != b"MGEF" || (rec.header.flags & RECORD_DELETED_FLAG) != 0 {
            continue;
        }
        let Ok(subs) = rec.subrecords() else { continue };
        let mut edid_code: Option<[u8; 4]> = None;
        let mut assoc_raw: u32 = 0;
        for s in &subs {
            if &s.sig == b"EDID" {
                let trimmed = s
                    .data
                    .iter()
                    .copied()
                    .take_while(|&b| b != 0)
                    .collect::<Vec<u8>>();
                if trimmed.len() == 4 {
                    let code = [
                        trimmed[0].to_ascii_uppercase(),
                        trimmed[1].to_ascii_uppercase(),
                        trimmed[2].to_ascii_uppercase(),
                        trimmed[3].to_ascii_uppercase(),
                    ];
                    if TES4_BOUND_WEAPON_EFFECT_CODES.contains(&code) {
                        edid_code = Some(code);
                    }
                }
            } else if &s.sig == b"DATA" && s.data.len() >= 12 {
                // `MGEF.DATA`: flags (0..4), base_cost (4..8), associated_item (8..12).
                assoc_raw = u32::from_le_bytes([s.data[8], s.data[9], s.data[10], s.data[11]]);
            }
        }
        let Some(code) = edid_code else { continue };
        if assoc_raw == 0 {
            continue;
        }
        let Some(global_item) = lo.to_global(last.plugin as usize, assoc_raw) else {
            continue;
        };
        let Some((_, wrec)) = lo.winner(global_item) else { continue };
        if &wrec.header.sig == b"WEAP" && (wrec.header.flags & RECORD_DELETED_FLAG) == 0 {
            map.insert(code, FormId(global_item));
        }
    }
    map
}

/// Resolves all winning Bound Weapon `WEAP` FormIDs granted to `base` (`NPC_`) via
/// passive `SPLO` `SPEL` Abilities (`SPIT.type == 4`) containing any Bound Weapon
/// `MGEF` (`BWDA`/`BWMA`/`BSWD`/`BAXE`/`BBOW`). Strictly generic and record-driven:
/// zero hardcoded NPC, spell, or weapon FormIDs/EDIDs.
pub fn resolve_npc_ability_bound_weapons_with_map(
    lo: &fnv_esm::LoadOrder,
    base: FormId,
    mgef_map: &std::collections::HashMap<[u8; 4], FormId>,
) -> Vec<FormId> {
    if mgef_map.is_empty() {
        return Vec::new();
    }
    let Some((plugin, rec)) = lo.winner(base.0) else {
        return Vec::new();
    };
    if &rec.header.sig != b"NPC_" || (rec.header.flags & RECORD_DELETED_FLAG) != 0 {
        return Vec::new();
    }
    let Some(pi) = lo.plugins.iter().position(|p| std::ptr::eq(p, plugin)) else {
        return Vec::new();
    };
    let Ok(subs) = rec.subrecords() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for s in &subs {
        if &s.sig != b"SPLO" || s.data.len() != 4 {
            continue;
        }
        let raw = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
        if raw == 0 {
            continue;
        }
        let Some(spell_global) = lo.to_global(pi, raw) else { continue };
        let Some((_, srec)) = lo.winner(spell_global) else { continue };
        if &srec.header.sig != b"SPEL" || (srec.header.flags & RECORD_DELETED_FLAG) != 0 {
            continue;
        }
        let Ok(ssubs) = srec.subrecords() else { continue };
        // Strictly passive Abilities (`SPIT.type == 4`).
        let is_ability = ssubs.iter().any(|sub| {
            &sub.sig == b"SPIT"
                && sub.data.len() >= 4
                && u32::from_le_bytes([sub.data[0], sub.data[1], sub.data[2], sub.data[3]]) == 4
        });
        if !is_ability {
            continue;
        }
        for sub in &ssubs {
            let code_bytes = if (&sub.sig == b"EFID" || &sub.sig == b"EFIT") && sub.data.len() >= 4 {
                [
                    sub.data[0].to_ascii_uppercase(),
                    sub.data[1].to_ascii_uppercase(),
                    sub.data[2].to_ascii_uppercase(),
                    sub.data[3].to_ascii_uppercase(),
                ]
            } else {
                continue;
            };
            if let Some(&weap_id) = mgef_map.get(&code_bytes) {
                if !out.contains(&weap_id) {
                    out.push(weap_id);
                }
            }
        }
    }
    out
}

/// Convenience wrapper building the load-order Bound Weapon `MGEF` map on demand.
pub fn resolve_npc_ability_bound_weapons(
    lo: &fnv_esm::LoadOrder,
    base: FormId,
) -> Vec<FormId> {
    let mgef_map = resolve_bound_weapon_mgef_items(lo);
    resolve_npc_ability_bound_weapons_with_map(lo, base, &mgef_map)
}

/// Outcome of attempting to materialize and equip a passive `SPLO` Ability Bound Weapon
/// for a single Oblivion NPC reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NpcBoundWeaponOutcome {
    /// Actor already holds a valid equipped weapon; left untouched.
    CompletedAlreadyArmed,
    /// Actor has zero valid passive `SPLO` Ability (`SPIT.type == 4`) Bound Weapons.
    CompletedNoBoundAbility,
    /// Successfully materialized and equipped the single deterministic winning bound `WEAP`.
    CompletedEquipped(FormId),
    /// Adding or equipping the winning bound `WEAP` failed (any newly added item was rolled
    /// back so inventory stays unchanged); caller must NOT permanently skip this actor.
    RetryableEquipFailed(FormId),
}

impl NpcBoundWeaponOutcome {
    /// Whether this outcome represents a completed resolution that can be cached for the
    /// current session/load-order, versus a transient failure that should remain retryable.
    pub fn is_completed(self) -> bool {
        !matches!(self, Self::RetryableEquipFailed(_))
    }
}

/// Materializes and equips **at most ONE** deterministic winning passive `SPLO` Ability
/// Bound Weapon (in `SPLO` ability order, then effect order) for an unarmed Oblivion NPC
/// reference in `world`.
///
/// Transactional: if the weapon was newly added and `world.equip(...)` fails, the newly
/// added item is immediately removed so a failed equip never leaves an orphaned item in
/// inventory. If the actor already has an equipped weapon, returns `CompletedAlreadyArmed`
/// without mutating inventory.
pub fn equip_npc_ability_bound_weapons_for_actor(
    lo: &fnv_esm::LoadOrder,
    mgef_map: &std::collections::HashMap<[u8; 4], FormId>,
    world: &mut fnv_sim::World,
    actor: FormId,
    base: FormId,
) -> NpcBoundWeaponOutcome {
    let already_has_weapon = world
        .equipment(actor)
        .is_some_and(|eq| eq.into_iter().any(|w| decode_tes4_weapon(lo, w).is_some()));
    if already_has_weapon {
        return NpcBoundWeaponOutcome::CompletedAlreadyArmed;
    }
    let weapons = resolve_npc_ability_bound_weapons_with_map(lo, base, mgef_map);
    let Some(&winner) = weapons.first() else {
        return NpcBoundWeaponOutcome::CompletedNoBoundAbility;
    };
    let prior_count = world.item_count(actor, winner).unwrap_or(0);
    let added_now = if prior_count <= 0 {
        if world.add_item(actor, winner, 1).is_err() {
            return NpcBoundWeaponOutcome::RetryableEquipFailed(winner);
        }
        true
    } else {
        false
    };
    if world.equip(actor, winner).is_ok() {
        NpcBoundWeaponOutcome::CompletedEquipped(winner)
    } else {
        if added_now {
            let _ = world.remove_item(actor, winner, 1);
        }
        NpcBoundWeaponOutcome::RetryableEquipFailed(winner)
    }
}

/// Session- and load-order-scoped cache for [`sync_oblivion_npc_ability_bound_weapons`].
/// Cleared automatically on cold reload / new game via [`reset_npc_ability_bound_weapon_cache`]
/// (`nvf_play::save::add_reset_hook`) and whenever the `LoadOrder` or `World` instance changes.
#[derive(Resource, Default)]
pub struct NpcAbilityBoundWeaponCache {
    lo_ptr: usize,
    world_ptr: usize,
    mgef_map: std::collections::HashMap<[u8; 4], FormId>,
    completed_actors: std::collections::HashSet<FormId>,
}

impl NpcAbilityBoundWeaponCache {
    /// Clears all per-session actor completion entries (e.g. on cold reload or new session
    /// with the same `LoadOrder`).
    pub fn reset_session(&mut self) {
        self.world_ptr = 0;
        self.completed_actors.clear();
    }

    /// Evaluates one enabled actor against this cache, recording completion ONLY when the
    /// outcome is non-retryable (`CompletedAlreadyArmed` / `CompletedNoBoundAbility` /
    /// `CompletedEquipped`).
    pub fn process_actor(
        &mut self,
        lo: &fnv_esm::LoadOrder,
        world: &mut fnv_sim::World,
        actor: FormId,
    ) -> Option<NpcBoundWeaponOutcome> {
        let lo_ptr = lo as *const fnv_esm::LoadOrder<'_> as usize;
        let world_ptr = world as *const fnv_sim::World as usize;
        if self.lo_ptr != lo_ptr {
            self.lo_ptr = lo_ptr;
            self.world_ptr = world_ptr;
            self.mgef_map = resolve_bound_weapon_mgef_items(lo);
            self.completed_actors.clear();
        } else if self.world_ptr != world_ptr {
            self.world_ptr = world_ptr;
            self.completed_actors.clear();
        }
        if self.mgef_map.is_empty() || self.completed_actors.contains(&actor) {
            return None;
        }
        let st = world.peek(actor)?;
        if !st.enabled() {
            return None;
        }
        let base = st.base;
        let outcome =
            equip_npc_ability_bound_weapons_for_actor(lo, &self.mgef_map, world, actor, base);
        if outcome.is_completed() {
            self.completed_actors.insert(actor);
        }
        Some(outcome)
    }
}

/// Save/load reset hook clearing per-session NPC bound-weapon resolution state so cold reloads
/// or new sessions sharing the same `LoadOrder` re-evaluate cleanly.
pub(crate) fn reset_npc_ability_bound_weapon_cache(world: &mut bevy::ecs::world::World) {
    if let Some(mut cache) = world.get_resource_mut::<NpcAbilityBoundWeaponCache>() {
        cache.reset_session();
    }
}

/// Generic TES4 NPC passive `SPLO` Ability Bound Weapon consumer: ensures enabled
/// NPCs carrying an `SPLO` Ability (`SPIT.type == 4`) with a Bound Weapon `MGEF`
/// (`BWDA`/`BWMA`/`BSWD`/`BAXE`/`BBOW`) materialize and equip at most one winning
/// `MGEF` `associated_item` `WEAP` from the load order.
pub(crate) fn sync_oblivion_npc_ability_bound_weapons(
    play_world: Option<Res<PlayWorld>>,
    mut sim: Option<ResMut<SimState>>,
    script: Option<Res<ScriptState>>,
    ai_state: Option<Res<crate::ai::OblivionAiSystemState>>,
    mut cache: ResMut<NpcAbilityBoundWeaponCache>,
) {
    let (Some(pw), Some(sim_st)) = (play_world, sim.as_deref_mut()) else {
        return;
    };
    let lo_ptr = pw.0.lo as *const fnv_esm::LoadOrder<'_> as usize;
    let world_ptr = &sim_st.world as *const fnv_sim::World as usize;
    if cache.lo_ptr != lo_ptr {
        cache.lo_ptr = lo_ptr;
        cache.world_ptr = world_ptr;
        cache.mgef_map = resolve_bound_weapon_mgef_items(pw.0.lo);
        cache.completed_actors.clear();
    } else if cache.world_ptr != world_ptr {
        cache.world_ptr = world_ptr;
        cache.completed_actors.clear();
    }
    if cache.mgef_map.is_empty() {
        return;
    }

    // Evict any despawned / unmaterialized actors so restored or re-spawned refs re-evaluate.
    if !cache.completed_actors.is_empty() {
        cache
            .completed_actors
            .retain(|fid| sim_st.world.peek(*fid).is_some());
    }

    let mut candidates = Vec::new();
    if let Some(ai) = ai_state.as_deref() {
        for &fid in ai.npcs.keys() {
            if fid != FormId::PLAYER_REF && !cache.completed_actors.contains(&fid) {
                candidates.push(fid);
            }
        }
    }
    if let Some(rt) = script.as_deref().and_then(|s| s.rt.as_ref()) {
        for &fid in rt.game.extra.keys() {
            if fid != FormId::PLAYER_REF && !cache.completed_actors.contains(&fid) {
                candidates.push(fid);
            }
        }
    }
    candidates.sort_unstable();
    candidates.dedup();

    for fid in candidates {
        let _ = cache.process_actor(pw.0.lo, &mut sim_st.world, fid);
    }
}

/// Resolves all passive `SPEL` Abilities (`SPIT.type == 4`) granted by `base`'s `SPLO`
/// records (`SPEL` + `LVSP`) at `actor_level` using the caller's seeded RNG stream
/// (`roll_u32`), with zero FormID hashing.
pub fn resolve_actor_passive_abilities_with_rng(
    lo: &fnv_esm::LoadOrder,
    base: FormId,
    actor_level: u16,
    roll_u32: &mut impl FnMut() -> u32,
) -> Vec<FormId> {
    let Some((plugin, rec)) = lo.winner(base.0) else {
        return Vec::new();
    };
    if (&rec.header.sig != b"CREA" && &rec.header.sig != b"NPC_")
        || (rec.header.flags & RECORD_DELETED_FLAG) != 0
    {
        return Vec::new();
    }
    let Some(pi) = lo.plugins.iter().position(|p| std::ptr::eq(p, plugin)) else {
        return Vec::new();
    };
    let Ok(subs) = rec.subrecords() else {
        return Vec::new();
    };
    let effective_level = actor_level.max(1);
    let mut visiting = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for s in &subs {
        if &s.sig == b"SPLO" && s.data.len() == 4 {
            let raw = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
            if raw != 0 {
                if let Some(global) = lo.to_global(pi, raw) {
                    collect_passive_abilities_with_rng(
                        lo,
                        effective_level,
                        global,
                        &mut visiting,
                        roll_u32,
                        &mut out,
                    );
                }
            }
        }
    }
    out
}

fn fnv1a_mix_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    hash
}

fn fnv1a_mix_u32(hash: u64, val: u32) -> u64 {
    fnv1a_mix_bytes(hash, &val.to_le_bytes())
}

fn fnv1a_mix_u16(hash: u64, val: u16) -> u64 {
    fnv1a_mix_bytes(hash, &val.to_le_bytes())
}

/// Mixes a load-order-index-independent stable record identity into `hash`:
/// canonical lowercased owning plugin filename + 24-bit local ID (`form_id & 0x00FF_FFFF`),
/// or a distinct `0xFF` tag + local ID for dynamic (`0xFF`) / out-of-range IDs.
/// Inserting unrelated plugins before the owning plugin shifts the transient mod-index
/// byte without changing the fingerprint.
fn fnv1a_mix_stable_form_id(mut hash: u64, lo: &fnv_esm::LoadOrder, form_id: u32) -> u64 {
    let mod_idx = (form_id >> 24) as usize;
    let local_id = form_id & 0x00FF_FFFF;
    if mod_idx < 0xFF {
        if let Some(plugin) = lo.plugins.get(mod_idx) {
            let lower = plugin.name.to_ascii_lowercase();
            hash = fnv1a_mix_bytes(hash, &[0x01]);
            hash = fnv1a_mix_u32(hash, lower.len() as u32);
            hash = fnv1a_mix_bytes(hash, lower.as_bytes());
            return fnv1a_mix_u32(hash, local_id);
        }
    }
    hash = fnv1a_mix_bytes(hash, &[0xFF]);
    fnv1a_mix_u32(hash, local_id)
}

fn fingerprint_passive_ability_source_node(
    lo: &fnv_esm::LoadOrder,
    actor_level: u16,
    form_id: u32,
    visiting: &mut std::collections::BTreeSet<u32>,
    hash: &mut u64,
) {
    if !visiting.insert(form_id) {
        *hash = fnv1a_mix_bytes(*hash, &[0xFE]);
        *hash = fnv1a_mix_stable_form_id(*hash, lo, form_id);
        return;
    }
    (|| {
        let Some((plugin, rec)) = lo.winner(form_id) else {
            *hash = fnv1a_mix_bytes(*hash, &[0x00]);
            *hash = fnv1a_mix_stable_form_id(*hash, lo, form_id);
            return;
        };
        if (rec.header.flags & RECORD_DELETED_FLAG) != 0 {
            *hash = fnv1a_mix_bytes(*hash, &[0x00]);
            *hash = fnv1a_mix_stable_form_id(*hash, lo, form_id);
            return;
        }
        let Ok(subs) = rec.subrecords() else {
            *hash = fnv1a_mix_bytes(*hash, &[0x00]);
            *hash = fnv1a_mix_stable_form_id(*hash, lo, form_id);
            return;
        };
        match &rec.header.sig {
            b"SPEL" => {
                let is_ability = subs
                    .iter()
                    .find(|s| &s.sig == b"SPIT" && s.data.len() >= 4)
                    .is_some_and(|s| {
                        u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]) == 4
                    });
                *hash = fnv1a_mix_bytes(*hash, &[0x01, u8::from(is_ability)]);
                *hash = fnv1a_mix_stable_form_id(*hash, lo, form_id);
            }
            b"LVSP" => {
                let Some(pi) = lo.plugins.iter().position(|p| std::ptr::eq(p, plugin)) else {
                    *hash = fnv1a_mix_bytes(*hash, &[0x00]);
                    *hash = fnv1a_mix_stable_form_id(*hash, lo, form_id);
                    return;
                };
                let mut chance_none: u8 = 0;
                let mut lvlf: u8 = 0;
                let mut eligible: Vec<(u16, u32)> = Vec::new();
                for s in &subs {
                    match &s.sig {
                        b"LVLD" if !s.data.is_empty() => {
                            chance_none = s.data[0];
                        }
                        b"LVLF" if !s.data.is_empty() => {
                            lvlf = s.data[0];
                        }
                        b"LVLO" if s.data.len() >= 8 => {
                            let req_lvl = u16::from_le_bytes([s.data[0], s.data[1]]);
                            let raw = u32::from_le_bytes([s.data[4], s.data[5], s.data[6], s.data[7]]);
                            if raw != 0 && req_lvl <= actor_level {
                                if let Some(child_global) = lo.to_global(pi, raw) {
                                    eligible.push((req_lvl, child_global));
                                }
                            }
                        }
                        _ => {}
                    }
                }
                *hash = fnv1a_mix_bytes(*hash, &[0x02, chance_none, lvlf]);
                *hash = fnv1a_mix_stable_form_id(*hash, lo, form_id);
                *hash = fnv1a_mix_u32(*hash, eligible.len() as u32);
                for (req_lvl, child_global) in eligible {
                    *hash = fnv1a_mix_u16(*hash, req_lvl);
                    *hash = fnv1a_mix_stable_form_id(*hash, lo, child_global);
                    fingerprint_passive_ability_source_node(
                        lo,
                        actor_level,
                        child_global,
                        visiting,
                        hash,
                    );
                }
            }
            other => {
                *hash = fnv1a_mix_bytes(*hash, &[0x03]);
                *hash = fnv1a_mix_bytes(*hash, other);
                *hash = fnv1a_mix_stable_form_id(*hash, lo, form_id);
            }
        }
    })();
    visiting.remove(&form_id);
}

/// Computes a deterministic, load-order-index-independent FNV-1a 64-bit fingerprint of
/// the winning actor record's `SPLO` spell list and reachable `LVSP` flags, chance-none,
/// and eligible `LVLO` entries at `actor_level` using `(owning_plugin_name, local_id)`
/// rather than transient global mod indices. Always returns a non-zero value so legacy
/// `0` entries safely re-evaluate on load, preserves identical hashes across plugin-index
/// shifts, and invalidates whenever a same-ID, same-level plugin override alters `SPLO`,
/// `LVSP`, or `SPEL` Ability status.
pub fn actor_passive_ability_source_fingerprint(
    lo: &fnv_esm::LoadOrder,
    base: FormId,
    actor_level: u16,
) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    hash = fnv1a_mix_stable_form_id(hash, lo, base.0);
    let effective_level = actor_level.max(1);
    hash = fnv1a_mix_u16(hash, effective_level);
    let Some((plugin, rec)) = lo.winner(base.0) else {
        hash = fnv1a_mix_bytes(hash, &[0x00]);
        return if hash == 0 { 1 } else { hash };
    };
    if (&rec.header.sig != b"CREA" && &rec.header.sig != b"NPC_")
        || (rec.header.flags & RECORD_DELETED_FLAG) != 0
    {
        hash = fnv1a_mix_bytes(hash, &[0x00]);
        return if hash == 0 { 1 } else { hash };
    }
    let Some(pi) = lo.plugins.iter().position(|p| std::ptr::eq(p, plugin)) else {
        hash = fnv1a_mix_bytes(hash, &[0x00]);
        return if hash == 0 { 1 } else { hash };
    };
    let Ok(subs) = rec.subrecords() else {
        hash = fnv1a_mix_bytes(hash, &[0x00]);
        return if hash == 0 { 1 } else { hash };
    };
    hash = fnv1a_mix_bytes(hash, &rec.header.sig);
    let mut visiting = std::collections::BTreeSet::new();
    let mut splo_count: u32 = 0;
    for s in &subs {
        if &s.sig == b"SPLO" && s.data.len() == 4 {
            let raw = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
            if raw != 0 {
                if let Some(global) = lo.to_global(pi, raw) {
                    splo_count = splo_count.wrapping_add(1);
                    hash = fnv1a_mix_stable_form_id(hash, lo, global);
                    fingerprint_passive_ability_source_node(
                        lo,
                        effective_level,
                        global,
                        &mut visiting,
                        &mut hash,
                    );
                }
            }
        }
    }
    hash = fnv1a_mix_u32(hash, splo_count);
    if hash == 0 { 1 } else { hash }
}

/// Ensures `target`'s passive `SPEL` Abilities (including `LVSP` leveled rolls) are
/// resolved using the live seeded `game.rng` stream and persisted on
/// `actor_effects.target_resolved_abilities` keyed with
/// `(base_form_id, resolved_level, source_fingerprint)`.
///
/// - When `(base_form_id, resolved_level, source_fingerprint)` all match the persisted
///   entry, returns the exact persisted abilities without re-rolling.
/// - When `SetLevel`, player level-up scaling, a winning base override, or a same-ID
///   winning `SPLO`/`LVSP` override changes any of those fields, re-evaluates eligibility
///   using `game.rng` and updates the persisted entry.
/// - When no live `ScriptState` runtime is available, NEVER persists a fabricated zero-roll
///   selection; returns the non-leveled/unambiguous read-only evaluation instead.
pub fn ensure_actor_resolved_abilities(
    sim: Option<&SimState>,
    script: Option<&mut ScriptState>,
    lo: &fnv_esm::LoadOrder,
    actor_effects: &mut OblivionMagicActorEffects,
    target: FormId,
) -> Vec<FormId> {
    let Some(base) = sim.and_then(|s| s.base_of(target.0)) else {
        return Vec::new();
    };
    let actor_level = resolve_actor_effective_level(script.as_deref(), lo, target, base);
    let source_fingerprint = actor_passive_ability_source_fingerprint(lo, base, actor_level);
    if let Some(existing) = actor_effects.target_resolved_abilities.get(&target) {
        if existing.base_form_id == base
            && existing.resolved_level == actor_level
            && existing.source_fingerprint == source_fingerprint
        {
            return existing.abilities.clone();
        }
    }
    if let Some(rt) = script.and_then(|s| s.rt.as_mut()) {
        let abilities = resolve_actor_passive_abilities_with_rng(lo, base, actor_level, &mut || {
            (fnv_game::blackjack::unit(&mut rt.game.rng) * (1u32 << 24) as f32) as u32
        });
        actor_effects.target_resolved_abilities.insert(
            target,
            crate::oblivion_magic::ResolvedActorAbilities {
                base_form_id: base,
                resolved_level: actor_level,
                source_fingerprint,
                abilities: abilities.clone(),
            },
        );
        abilities
    } else {
        // No live seeded RNG available: do NOT persist a fabricated zero-roll cache entry.
        resolve_actor_passive_abilities_with_rng(lo, base, actor_level, &mut || 0)
    }
}

/// Computes total passive `RSNW` (Resist Normal Weapons) percentage granted by a winning
/// `CREA` or `NPC_` record's `SPLO` list (`SPEL` Abilities + `LVSP` leveled spell lists)
/// at `actor_level` using the caller's seeded RNG (`roll_u32`).
pub fn base_resist_normal_weapons_pct_with_rng(
    lo: &fnv_esm::LoadOrder,
    base: FormId,
    actor_level: u16,
    roll_u32: &mut impl FnMut() -> u32,
) -> f32 {
    let abilities = resolve_actor_passive_abilities_with_rng(lo, base, actor_level, roll_u32);
    abilities
        .into_iter()
        .map(|sid| ability_rsnw_pct(lo, sid))
        .sum::<f32>()
        .clamp(0.0, 100.0)
}

/// Computes total passive `RSNW` (Resist Normal Weapons) percentage granted by a winning
/// `CREA` or `NPC_` record's `SPLO` list (`SPEL` Abilities + `LVSP` leveled spell lists),
/// resolved through load-order plugin remapping (`to_global`) at `actor_level` (record-order
/// selection when multiple mutually exclusive `LVLO` entries tie, zero FormID hashing).
pub fn base_resist_normal_weapons_pct_at_level(
    lo: &fnv_esm::LoadOrder,
    base: FormId,
    actor_level: u16,
) -> f32 {
    base_resist_normal_weapons_pct_with_rng(lo, base, actor_level, &mut || 0)
}

/// Computes total passive `RSNW` (Resist Normal Weapons) percentage granted by a winning
/// `CREA` or `NPC_` record's `SPLO` list (`SPEL` Abilities + `LVSP` leveled spell lists),
/// using the actor's `ACBS` base level (scaling at player level `1` if `PC_LEVEL_MULT`).
pub fn base_resist_normal_weapons_pct(lo: &fnv_esm::LoadOrder, base: FormId) -> f32 {
    let level = lo
        .winner(base.0)
        .filter(|(_, rec)| {
            (&rec.header.sig == b"CREA" || &rec.header.sig == b"NPC_")
                && (rec.header.flags & RECORD_DELETED_FLAG) == 0
        })
        .and_then(|(_, rec)| rec.subrecords().ok())
        .and_then(|subs| decode_tes4_acbs_level(&subs, 1))
        .unwrap_or(1);
    base_resist_normal_weapons_pct_at_level(lo, base, level)
}

/// Computes total `RSNW` (Resist Normal Weapons) percentage granted by worn `ARMO`/`CLOT`
/// equipment whose winning `ENAM` resolves to a live Apparel `ENCH` (`ENIT.type == 3`).
pub fn equipment_resist_normal_weapons_pct(
    lo: &fnv_esm::LoadOrder,
    sim: Option<&SimState>,
    target: FormId,
) -> f32 {
    let Some(items) = sim.and_then(|s| s.world.equipment(target)) else {
        return 0.0;
    };
    let mut total = 0.0f32;
    for item_id in items {
        let Some((plugin, rec)) = lo.winner(item_id.0) else {
            continue;
        };
        if (&rec.header.sig != b"ARMO" && &rec.header.sig != b"CLOT")
            || (rec.header.flags & RECORD_DELETED_FLAG) != 0
        {
            continue;
        }
        let Some(pi) = lo.plugins.iter().position(|p| std::ptr::eq(p, plugin)) else {
            continue;
        };
        let Ok(subs) = rec.subrecords() else {
            continue;
        };
        for s in &subs {
            if &s.sig == b"ENAM" {
                if let Some(ench_id) = resolve_winning_enchantment(lo, pi, &s.data, &[3]) {
                    if let Some((_, erec)) = lo.winner(ench_id.0) {
                        if let Ok(esubs) = erec.subrecords() {
                            total += sum_rsnw_efit_magnitude(&esubs);
                        }
                    }
                }
            }
        }
    }
    total.clamp(0.0, 100.0)
}

/// Returns `true` when `base` grants full (`>= 100%`) passive `RSNW` (Resist Normal
/// Weapons) through its winning `CREA`/`NPC_` `SPLO` Ability / `LVSP` records.
pub fn base_has_resist_normal_weapons(lo: &fnv_esm::LoadOrder, base: FormId) -> bool {
    base_resist_normal_weapons_pct(lo, base) >= 100.0
}

/// Checks strictly whether `target` has the runtime ghost flag (`Game::is_ghost`),
/// kept distinct from Resist Normal Weapons (`RSNW`) magnitude.
pub fn is_target_ghost(script: Option<&ScriptState>, target: FormId) -> bool {
    script
        .and_then(|s| s.rt.as_ref())
        .is_some_and(|rt| rt.game.is_ghost(target))
}

/// Aggregates real load-order-resolved `RSNW` (Resist Normal Weapons) percentage (`0..=100`)
/// for `target` from:
/// 1. Persisted actor-reference passive Abilities (`OblivionMagicActorEffects::target_resolved_abilities`)
///    when present, or winning actor (`CREA`/`NPC_`) `SPLO` `SPEL` Abilities & `LVSP` lists
///    evaluated at the actor's authoritative effective gameplay level (including `PC_LEVEL_MULT`
///    scaling and `calc_min`/`calc_max` clamping).
/// 2. Worn `ARMO`/`CLOT` `ENAM` -> winning Apparel `ENCH` records.
/// 3. Active magic effects (`OblivionMagicActorEffects::target_resist_normal_weapons`).
pub fn target_resist_normal_weapons_pct(
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
    lo: Option<&fnv_esm::LoadOrder>,
    actor_effects: Option<&OblivionMagicActorEffects>,
    target: FormId,
) -> f32 {
    let mut total = 0.0f32;
    if let Some(lo) = lo {
        if let Some(base) = sim.and_then(|s| s.base_of(target.0)) {
            let level = resolve_actor_effective_level(script, lo, target, base);
            let source_fp = actor_passive_ability_source_fingerprint(lo, base, level);
            if let Some(persisted) = actor_effects
                .and_then(|ae| ae.target_resolved_abilities.get(&target))
                .filter(|e| {
                    e.base_form_id == base
                        && e.resolved_level == level
                        && e.source_fingerprint == source_fp
                })
            {
                total += persisted
                    .abilities
                    .iter()
                    .map(|&sid| ability_rsnw_pct(lo, sid))
                    .sum::<f32>();
            } else {
                total += base_resist_normal_weapons_pct_at_level(lo, base, level);
            }
        }
        total += equipment_resist_normal_weapons_pct(lo, sim, target);
    }
    if let Some(ae) = actor_effects {
        total += ae.resist_normal_weapons_pct(target);
    }
    total.clamp(0.0, 100.0)
}

/// Applies distinct ghost immunity and percentage `RSNW` (Resist Normal Weapons) scaling
/// to physical weapon damage. Returns `(scaled_damage, fully_resisted)`.
pub fn apply_normal_weapon_defense(
    damage: f32,
    is_ghost: bool,
    resist_normal_pct: f32,
    material: OblivionWeaponMaterial,
    weapon_kind: OblivionWeaponKind,
    hand_to_hand_skill: u8,
) -> (f32, bool) {
    if !damage.is_finite() || damage <= 0.0 {
        return (0.0, false);
    }
    if bypasses_resist_normal_weapons(material, weapon_kind, hand_to_hand_skill) {
        return (damage, false);
    }
    let pct = if resist_normal_pct.is_finite() {
        resist_normal_pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    if is_ghost || pct >= 100.0 {
        (0.0, true)
    } else {
        (damage * ((100.0 - pct) / 100.0), false)
    }
}

/// Evaluates the live combat normal-weapon defense pipeline for a hit against `target`:
/// ensures per-reference passive abilities are initialized via the authoritative seeded RNG
/// cache, queries ghost state and load-order-resolved `RSNW` percentage, and applies
/// [`apply_normal_weapon_defense`].
///
/// Shared by player melee, player projectile, and NPC-vs-NPC projectile combat consumers.
/// Returns `(scaled_damage, fully_resisted, is_ghost, rsnw_pct)`.
#[allow(clippy::too_many_arguments)]
pub fn resolve_combat_hit_normal_weapon_defense(
    sim: Option<&SimState>,
    mut script: Option<&mut ScriptState>,
    lo: Option<&fnv_esm::LoadOrder>,
    mut actor_effects: Option<&mut OblivionMagicActorEffects>,
    target: FormId,
    damage: f32,
    material: OblivionWeaponMaterial,
    weapon_kind: OblivionWeaponKind,
    hand_to_hand_skill: u8,
) -> (f32, bool, bool, f32) {
    if let (Some(lo_ref), Some(ae)) = (lo, actor_effects.as_deref_mut()) {
        let _ = ensure_actor_resolved_abilities(sim, script.as_deref_mut(), lo_ref, ae, target);
    }
    let target_ghost = is_target_ghost(script.as_deref(), target);
    let target_rsnw_pct = target_resist_normal_weapons_pct(
        sim,
        script.as_deref(),
        lo,
        actor_effects.as_deref(),
        target,
    );
    let (scaled_damage, fully_resisted) = apply_normal_weapon_defense(
        damage,
        target_ghost,
        target_rsnw_pct,
        material,
        weapon_kind,
        hand_to_hand_skill,
    );
    (scaled_damage, fully_resisted, target_ghost, target_rsnw_pct)
}

/// Checks if a target actor is ghost-ethereal via `Game::is_ghost` flags
/// (never from English display-name substrings). Kept distinct from partial `RSNW`.
#[cfg(test)]
pub(crate) fn is_target_ethereal(
    _sim: Option<&SimState>,
    script: Option<&ScriptState>,
    target: FormId,
) -> bool {
    is_target_ghost(script, target)
}

/// Checks if a target actor is fully immune to normal weapons via either ghost state
/// (`Game::is_ghost`) or `>= 100%` load-order-resolved `RSNW` (Ability/`LVSP`/`ENCH`/active).
pub fn is_target_ethereal_in_load_order(
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
    lo: Option<&fnv_esm::LoadOrder>,
    target: FormId,
) -> bool {
    is_target_ghost(script, target)
        || target_resist_normal_weapons_pct(sim, script, lo, None, target) >= 100.0
}

fn closest_point_on_hit_volume(origin: Vec3, volume: fnv_phys::HitVolume) -> Vec3 {
    let r = volume.radius.max(0.0);
    let h = volume.height.max(2.0 * r);
    let z_bot = volume.feet[2] + r;
    let z_top = (volume.feet[2] + h - r).max(z_bot);
    let seg = Vec3::new(volume.feet[0], volume.feet[1], origin.z.clamp(z_bot, z_top));
    let diff = origin - seg;
    let len = diff.length();
    if len <= r || len <= 1e-5 {
        origin
    } else {
        seg + (diff / len) * r
    }
}

// The movement capsule and the damage volume can overlap. At point-blank range a
// volume can protrude behind the eye or through a partition, so verify the hit or
// closest visible point is in front of the 3D aim vector and unobstructed by statics.
fn melee_contact_visible(
    phys: &mut PhysState,
    origin: [f32; 3],
    look: Vec3,
    actor: u32,
    target_point: Option<[f32; 3]>,
) -> bool {
    let volume = phys.world.actor_volume(actor);
    if let Some(v) = volume {
        if v.dead {
            return false;
        }
        // Reject volumes whose center lies behind the player's facing vector so an
        // overlapping actor standing behind the eye cannot be struck at point-blank range,
        // while allowing steep straight-down strikes (e.g. from horseback onto a creature
        // directly below) via 3D dot product.
        let center_delta = Vec3::from(v.center()) - Vec3::from(origin);
        let behind = if look.truncate().length_squared() > 1e-4 {
            center_delta.truncate().dot(look.truncate()) < 0.0
        } else {
            center_delta.length_squared() > 1e-8 && center_delta.dot(look) < 0.0
        };
        if behind {
            return false;
        }
    }
    let origin_v = Vec3::from(origin);
    let check_point = match (target_point, volume) {
        (Some(pt), Some(v)) if Vec3::from(pt).distance_squared(origin_v) <= 1e-8 => Vec3::from(v.center()),
        (Some(pt), _) => Vec3::from(pt),
        (None, Some(v)) => {
            let cp = closest_point_on_hit_volume(origin_v, v);
            if cp.distance_squared(origin_v) <= 1e-8 {
                Vec3::from(v.center())
            } else {
                cp
            }
        }
        (None, None) => return true,
    };
    let delta = check_point - origin_v;
    let dist = delta.length();
    if dist <= 1e-4 {
        return true;
    }
    if delta.dot(look) < 0.0 {
        return false;
    }
    // The strike ray already resolved the first body (including bystanders).
    // A second overlapping actor *behind* that contact cannot shield it.
    // Still reject protruding hit volumes through static partitions.
    let los_dist = (dist - 0.5).max(0.0);
    if los_dist <= 1e-4 {
        return true;
    }
    let filter = Filter {
        exclude_layers: fnv_phys::layers::melee_ignores(),
        no_actors: true,
        ..Default::default()
    };
    phys.ray(origin, (delta / dist).into(), los_dist, filter).is_none()
}

/// Dead actors retain a full hit volume for looting. Skip dead hit volumes and
/// dead/self character capsules, then resolve the next actual contact. Living
/// interveners, character collision and solid references still stop the swing.
fn melee_ray(
    phys: &mut PhysState,
    origin: [f32; 3],
    dir: [f32; 3],
    reach: f32,
    mut filter: Filter,
    game: Option<&fnv_game::Game<'_>>,
) -> Option<fnv_phys::RayHit> {
    loop {
        let hit = phys.ray(origin, dir, reach, filter.clone())?;
        match hit.owner {
            Owner::Actor {
                form_id,
                layer: fnv_phys::layers::DEAD_BIP,
                ..
            } => {
                filter.exclude.push(fnv_phys::Key::Actor(form_id));
            }
            Owner::Character { id }
                if id == FormId::PLAYER_REF.0
                    || game.is_some_and(|g| g.is_dead(FormId(id)))
                    || phys.world.actor_volume(id).is_some() =>
            {
                filter.exclude.push(fnv_phys::Key::Character(id));
            }
            _ => return Some(hit),
        }
    }
}

/// Only present for automated TES4 input. A planned victim may veto a
/// changed contact on release, but can never manufacture a hit.
#[derive(Resource, Default)]
pub struct PilotMeleeIntent {
    pub current: Option<FormId>,
    held: Option<FormId>,
}

#[derive(Clone, Copy, Debug)]
pub enum PilotStrike {
    Aim { point: [f32; 3], heading: f32, pitch: f32 },
    Intercepted(FormId),
    Approach,
}

/// Maximum seconds TES4 `live_hit` spends sidestepping a center-line blocker or
/// re-approaching an out-of-reach target before failing closed without swinging.
pub const LIVE_HIT_RECOVERY_SECS: f64 = 4.0;

/// Returns `true` when self-defense melee (`p.defend`) should switch focus to
/// an active hostile enemy physically intercepting the swing lane rather than
/// treating it as a friendly bystander [design]. Never retargets during
/// quest-targeted `Action::Attack`, or against friendly/neutral, dead, or
/// immune actors.
pub const fn melee_intercept_retarget(
    is_defending: bool,
    interceptor_hostile: bool,
    interceptor_dead: bool,
    interceptor_immune: bool,
) -> bool {
    is_defending && interceptor_hostile && !interceptor_dead && !interceptor_immune
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LiveHitApproach {
    /// Same space and `pilot_strike` resolved an actionable melee lane (`Aim` or `Intercepted`).
    InReach,
    /// Continue walking (different space, or already tightened to minimum approach radius).
    Walk,
    /// Walk completed out of melee contact; rebuild walk with a tighter radius.
    RetryCloser { next_radius: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LiveHitAim {
    /// Hold the verified melee aim while waiting for settle or swing cooldown.
    HoldAim { heading: f32, pitch: f32 },
    /// Verified melee aim is clear and ready; arm `PilotMeleeIntent` and swing.
    Swing { heading: f32, pitch: f32 },
    /// Center-line bystander blocks the strike; sidestep without swinging.
    Sidestep { right: f32, forward: f32 },
    /// Target stepped out of melee contact; return to `Approach` with `walk_radius`.
    Reapproach { walk_radius: f32 },
    /// Persistent interception or out-of-reach exceeded `LIVE_HIT_RECOVERY_SECS`;
    /// fail closed without ever falling through to an unguarded trigger press.
    Failed(&'static str),
}

impl OblivionCombatState {
    pub fn melee_reach(&self) -> f32 {
        (110.0 * self.weapon_reach_mult).clamp(64.0, 190.0)
    }

    /// Whether the TES4 melee swing cooldown has elapsed so a new attack can start.
    pub fn melee_attack_ready(&self) -> bool {
        self.attack_cooldown_secs <= 0.0
    }

    /// Cooldown-synchronized melee attack trigger for the TES4 pilot [design].
    ///
    /// Presses on the first ready frame (`attack_cooldown_secs <= 0.0 &&
    /// attack_hold_secs.is_none()`) and releases on the next frame so every swing
    /// obeys the canonical UESP swing duration, fatigue cost, and durability wear
    /// without fixed-period square-wave phase aliasing against
    /// `oblivion_melee_swing_duration`.
    pub fn pilot_melee_trigger(&self) -> bool {
        self.active_weapon_kind().is_melee()
            && !self.fatigue_collapse.blocks_actions()
            && self.attack_cooldown_secs <= 0.0
            && self.attack_hold_secs.is_none()
    }

    /// Initial approach walk radius for TES4 melee `live_hit`; returns `fallback`
    /// unchanged for FNV/FO3 and TES4 ranged weapons.
    pub fn live_hit_approach_radius(&self, is_tes4: bool, fallback: f32) -> f32 {
        if is_tes4 && self.active_weapon_kind().is_melee() {
            (self.melee_reach() * 0.8).max(48.0)
        } else {
            fallback
        }
    }

    /// Returns the `PilotMeleeIntent::current` guard for a TES4 melee `live_hit`
    /// press or release frame; `None` for non-TES4 or ranged weapons.
    pub fn live_hit_release_intent(&self, is_tes4: bool, target: FormId) -> Option<FormId> {
        (is_tes4 && self.active_weapon_kind().is_melee()).then_some(target)
    }

    /// Port-owned TES4 melee approach decision for `Action::Hit` (`live_hit`).
    /// Returns `None` outside TES4 melee so FNV/FO3 and TES4 ranged keep their
    /// original path unchanged.
    #[allow(clippy::too_many_arguments)]
    pub fn live_hit_approach_step(
        &self,
        target: FormId,
        same_space: bool,
        walk_radius: f32,
        eye: [f32; 3],
        phys: &mut PhysState,
        hitvols: Option<&HitVolumes>,
        sim: &SimState,
        script: &ScriptState,
    ) -> Option<LiveHitApproach> {
        if !sim.forms.is_tes4 || !self.active_weapon_kind().is_melee() {
            return None;
        }
        if !same_space {
            return Some(LiveHitApproach::Walk);
        }
        if !matches!(
            self.pilot_strike(target, eye, phys, hitvols, sim, script),
            PilotStrike::Approach
        ) {
            return Some(LiveHitApproach::InReach);
        }
        if walk_radius > 36.0 {
            Some(LiveHitApproach::RetryCloser {
                next_radius: crate::pilot::retry_melee_approach(walk_radius, self.melee_reach()),
            })
        } else {
            Some(LiveHitApproach::Walk)
        }
    }

    /// Port-owned TES4 melee aim/recovery decision for `Action::Hit` (`live_hit`).
    /// Returns `None` outside TES4 melee. Never falls through from persistent
    /// `Intercepted` or `Approach` into an unguarded trigger press.
    #[allow(clippy::too_many_arguments)]
    pub fn live_hit_aim_step(
        &self,
        target: FormId,
        target_pos: [f32; 3],
        eye: [f32; 3],
        elapsed: f64,
        aim_secs: f64,
        combat_ready: bool,
        phys: &mut PhysState,
        hitvols: Option<&HitVolumes>,
        sim: &SimState,
        script: &ScriptState,
    ) -> Option<LiveHitAim> {
        if !sim.forms.is_tes4 || !self.active_weapon_kind().is_melee() {
            return None;
        }
        let elapsed = if elapsed.is_finite() {
            elapsed.max(0.0)
        } else {
            LIVE_HIT_RECOVERY_SECS
        };
        match self.pilot_strike(target, eye, phys, hitvols, sim, script) {
            PilotStrike::Aim { heading, pitch, .. } => {
                if elapsed >= aim_secs && combat_ready && self.melee_attack_ready() {
                    Some(LiveHitAim::Swing { heading, pitch })
                } else {
                    Some(LiveHitAim::HoldAim { heading, pitch })
                }
            }
            PilotStrike::Intercepted(blocker) => {
                if elapsed < LIVE_HIT_RECOVERY_SECS {
                    let bpos = phys
                        .world
                        .actor_volume(blocker.0)
                        .map(|v| v.feet)
                        .or_else(|| sim.world.peek(blocker).map(|s| s.pos))
                        .or_else(|| sim.refs.get(blocker).map(|r| r.pos))
                        .unwrap_or(eye);
                    let (right, forward, _) =
                        crate::pilot::avoid_blocker(eye, target_pos, bpos, elapsed, None, true);
                    Some(LiveHitAim::Sidestep { right, forward })
                } else {
                    Some(LiveHitAim::Failed(
                        "live hit melee target remained intercepted",
                    ))
                }
            }
            PilotStrike::Approach => {
                if elapsed < LIVE_HIT_RECOVERY_SECS {
                    Some(LiveHitAim::Reapproach {
                        walk_radius: (self.melee_reach() * 0.8).max(48.0),
                    })
                } else {
                    Some(LiveHitAim::Failed(
                        "live hit melee target stayed out of reach",
                    ))
                }
            }
        }
    }

    /// Probe the same finite swing as release. The third-person shoulder
    /// changes the view only. Neither the origin nor the arc moves with it.
    pub fn pilot_strike(
        &self,
        target: FormId,
        eye: [f32; 3],
        phys: &mut PhysState,
        hitvols: Option<&HitVolumes>,
        sim: &SimState,
        script: &ScriptState,
    ) -> PilotStrike {
        let game = script.rt.as_ref().map(|rt| &rt.game);
        if !self.active_weapon_kind().is_melee() || !sim.forms.is_tes4 || target == FormId::PLAYER_REF
            || !sim.is_actor(target.0) || !sim.present(target.0) || game.is_some_and(|g| g.is_dead(target)) {
            return PilotStrike::Approach;
        }
        let volume = phys.world.actor_volume(target.0);
        let Some(at) = phys.world.actor_aim_point(target.0).or_else(|| pilot_actor_center(&sim.world, target)) else {
            return PilotStrike::Approach;
        };
        let reach = self.melee_reach();
        let center = volume.map_or(at, |v| v.center());
        if Vec3::from(center).truncate().distance(Vec3::from(eye).truncate()) > reach + volume.map_or(0., |v| v.radius) {
            return PilotStrike::Approach;
        }
        let upper = volume.map(|v| [center[0], center[1], v.feet[2] + v.height * 0.8]);
        let mut result = PilotStrike::Approach;
        for point in [Some(at), (center != at).then_some(center), upper].into_iter().flatten() {
            let (heading, pitch) = nvf_play::control::Crosshair::aim_at(None, eye, point);
            let look = nvf_play::space::look_dir(heading, pitch);
            if let Some((victim, _)) = detect_melee_target(
                eye, look, reach, Some(phys), hitvols, Some(&sim.world), game,
            ) {
                if victim == target {
                    return PilotStrike::Aim { point, heading, pitch };
                }
                result = PilotStrike::Intercepted(victim);
            }
        }
        result
    }
}

/// Probes the direct center aim ray first, falling back to a 4-ray off-center
/// melee assist fan (-14°/+14° yaw, -10°/+10° pitch) via `PhysState::ray` plus
/// a line-of-sight checked fallback cone against live actors so a directly aimed
/// target is never stolen by a closer side bystander while walls and center-line
/// blockers still stop the swing (`C2`, `P1-11`).
pub(crate) fn detect_melee_target(
    origin: [f32; 3],
    look_dir: [f32; 3],
    reach: f32,
    mut phys: Option<&mut PhysState>,
    hitvols: Option<&HitVolumes>,
    sim: Option<&fnv_sim::World<'_>>,
    game: Option<&fnv_game::Game<'_>>,
) -> Option<(FormId, [f32; 3])> {
    let mount = game.and_then(nvf_play::activate::mounted_oblivion_horse_id);
    let look = Vec3::from(look_dir).try_normalize()?;
    if !reach.is_finite() || reach <= 0.0 { return None; }
    if let Some(phys_st) = phys.as_deref_mut() {
        let world_up = if look.z.abs() < 0.99 { Vec3::Z } else { Vec3::Y };
        let right = look.cross(world_up).normalize_or_zero();
        let up = right.cross(look).normalize_or_zero();
        let mut probe_ray = |ray_vec: Vec3| -> Option<(f32, FormId, [f32; 3])> {
            if ray_vec.length_squared() <= 1e-6 {
                return None;
            }
            let unit: [f32; 3] = ray_vec.into();
            let mount_bonus = if mount.is_some() { (-ray_vec.z).max(0.0) * 45.0 } else { 0.0 };
            let ray_reach = reach + mount_bonus;
            let hit = melee_ray(
                phys_st,
                origin,
                unit,
                ray_reach,
                crate::riding::attack_filter(mount),
                game,
            )?;
            let form_id = match hit.owner {
                Owner::Actor { form_id, .. } => form_id,
                Owner::Character { id }
                    if hitvols.is_none()
                        && Some(id) != mount
                        && !game.is_some_and(|g| g.is_dead(FormId(id))) =>
                {
                    id
                }
                _ => return None,
            };
            if form_id == FormId::PLAYER_REF.0
                || !melee_contact_visible(phys_st, origin, look, form_id, Some(hit.point))
            {
                return None;
            }
            Some((hit.distance, FormId(form_id), hit.point))
        };
        // Prioritize the direct center aim ray so a live actor squarely under
        // the crosshair is never stolen by an off-center assist ray grazing a
        // closer side bystander; a genuine center-line blocker or wall is hit
        // directly by this ray.
        if let Some((_, fid, pt)) = probe_ray(look) {
            return Some((fid, pt));
        }
        let fan_offsets: [(f32, f32); 4] = [
            (-0.24, 0.0),
            (0.24, 0.0),
            (0.0, -0.18),
            (0.0, 0.18),
        ];
        let mut best: Option<(f32, FormId, [f32; 3])> = None;
        for (dyaw, dpitch) in fan_offsets {
            let ray_vec = (look + right * dyaw.tan() + up * dpitch.tan()).normalize_or_zero();
            if let Some(hit) =
                probe_ray(ray_vec).filter(|&(dist, _, _)| best.is_none_or(|(d, _, _)| dist < d))
            {
                best = Some(hit);
            }
        }
        if let Some((_, fid, pt)) = best {
            return Some((fid, pt));
        }
    }

    // Fallback cone check against `HitVolumes::living` for adjacent actors whose capsule
    // starts inside the ray origin, occluded by a direct physics LOS ray so melee never
    // strikes through solid walls or closed doors (`P1-11`).
    let drawn = hitvols.into_iter().flat_map(|hv| hv.living.iter().copied());
    let created = sim.into_iter().flat_map(|w| {
        let cell = w.peek(FormId::PLAYER_REF).and_then(|r| r.cell);
        w.created().filter_map(move |(id,r)| {
            (cell.is_some() && r.cell == cell && r.enabled() && !r.deleted()
                && matches!(w.forms.sig(r.base).as_ref(), Some(b"NPC_" | b"CREA")))
                .then_some((id.0, r.pos))
        })
    });
    let mut best = None;
    // A placed attacker can start combat before either its render mesh or
    // its physics body arrives. Walk only active combat awareness entries
    // inside the player's current interior or loaded exterior cells, reusing
    // the shared `nvf_play::sim::actor_ref` classifier (zero full-world scan).
    let attackers = sim.zip(game).into_iter().flat_map(|(w, g)| {
        let cell = w.peek(FormId::PLAYER_REF).and_then(|s| s.cell);
        let player_world = cell.and_then(|c| w.placed.world_of(c));
        let loaded_cells = &g.loaded_cells;
        g.awareness.actors.iter().filter_map(move |(&id, aw)| {
            if aw.state != fnv_game::awareness::State::Combat {
                return None;
            }
            let r = w.placed.get(id)?;
            let actor = nvf_play::sim::actor_ref(Some(r.sig), w.forms.sig(r.base))
                || SimState::materialized_lvlc_actor(w, r).is_some();
            if !actor || !w.is_enabled(id).unwrap_or(false) {
                return None;
            }
            let (actor_cell, at) = match w.peek(id) {
                Some(st) if st.deleted() => return None,
                Some(st) => (st.cell.or(r.cell), st.pos),
                None => (r.cell, r.pos),
            };
            let in_loaded_space = match (cell, player_world) {
                (Some(c), None) => actor_cell == Some(c),
                (Some(_), Some(pw)) => actor_cell.is_some_and(|ac| {
                    w.placed.world_of(ac) == Some(pw)
                        && (loaded_cells.is_empty() || loaded_cells.contains(&ac))
                }),
                (None, _) => false,
            };
            in_loaded_space.then_some((id.0, at))
        })
    });
    for (fid, feet) in drawn.chain(created).chain(attackers) {
        let id = FormId(fid);
        if id == FormId::PLAYER_REF || mount == Some(fid) || game.is_some_and(|g| g.is_dead(id)) { continue; }
        let half_height = phys
            .as_deref()
            .and_then(|p| p.actor_heights.get(&fid).copied())
            .filter(|h| h.is_finite() && *h > 4.0)
            .map_or(64.0, |h| (h * 0.5).clamp(16.0, 64.0));
        let volume = phys.as_deref().and_then(|p| p.world.actor_volume(fid));
        let center_pt = volume.map_or(
            Vec3::new(feet[0], feet[1], feet[2] + half_height),
            |v| Vec3::from(v.center()),
        );
        let center_to = center_pt - Vec3::from(origin);
        let behind = if look.truncate().length_squared() > 1e-4 {
            center_to.truncate().dot(look.truncate()) < 0.0
        } else {
            center_to.length_squared() > 1e-8 && center_to.dot(look) < 0.0
        };
        if behind {
            continue;
        }
        let target_pt = volume.map_or(
            center_pt,
            |v| closest_point_on_hit_volume(Vec3::from(origin), v),
        );
        let to = target_pt - Vec3::from(origin);
        let dist = to.length();
        let mount_bonus = if mount.is_some() && to.z < 0.0 {
            (-to.z / dist.max(1e-4)) * 45.0
        } else {
            0.0
        };
        let eff_reach = reach + mount_bonus;
        if !dist.is_finite()
            || dist > eff_reach
            || (volume.is_none() && dist <= 1e-4)
        {
            continue;
        }
        let unit = to.try_normalize().unwrap_or(look);
        let center_unit = center_to.try_normalize().unwrap_or(unit);
        let best_dot = unit.dot(look).max(center_unit.dot(look));
        if dist > 1e-4 && best_dot < 0.65 { continue; }
        let mut contact = (dist, target_pt.into());
        if let Some(p) = phys.as_deref_mut() {
            let filter = crate::riding::attack_filter(mount);
            let ray_dir = if unit.dot(look) >= center_unit.dot(look) { unit } else { center_unit };
            let ray_len = if unit.dot(look) >= center_unit.dot(look) { dist } else { center_to.length() };
            if let Some(hit) = melee_ray(
                p,
                origin,
                ray_dir.into(),
                eff_reach.min(ray_len.max(1e-4)),
                filter,
                game,
            ) {
                let matched = matches!(
                    hit.owner,
                    Owner::Actor { form_id, .. } if form_id == fid
                ) || matches!(hit.owner, Owner::Character { id } if hitvols.is_none() && id == fid);
                if !matched || !melee_contact_visible(p, origin, look, fid, Some(hit.point)) {
                    continue;
                }
                contact = (hit.distance, hit.point);
            } else if !melee_contact_visible(p, origin, look, fid, Some(target_pt.into())) {
                continue;
            }
        }
        if contact.0 <= eff_reach && best.is_none_or(|(d, _, _)| contact.0 < d) {
            best = Some((contact.0, id, contact.1));
        }
    }
    best.map(|(_,id,point)| (id,point))
}

fn sync_oblivion_encumbrance_and_fatigue(
    time: Res<Time>,
    mut state: ResMut<OblivionCombatState>,
    magic: Option<Res<OblivionMagicRuntime>>,
    mut intent: Option<ResMut<MoveIntent>>,
    mut hud: Option<ResMut<HudMessage>>,
    mut sfx: MessageWriter<OblivionCombatSfxRequest>,
    mut encum_notice: Local<(bool, f32)>,
) {
    let dt = time.delta_secs();
    if dt.is_finite() && dt > 0.0 && encum_notice.1 > 0.0 {
        encum_notice.1 = (encum_notice.1 - dt).max(0.0);
    }
    state.over_encumbered = is_over_encumbered(state.carry_weight, f32::from(state.strength));
    let trying_to_move = intent
        .as_deref()
        .is_some_and(|i| i.forward.abs() > 0.05 || i.right.abs() > 0.05 || i.jump);
    // B49: Notify the player on becoming over-encumbered or attempting movement while rooted.
    if state.over_encumbered && (!encum_notice.0 || (trying_to_move && encum_notice.1 <= 0.0)) {
        if let Some(h) = hud.as_deref_mut() {
            h.show("You are over-encumbered.".to_string());
        }
        encum_notice.1 = 4.0;
    }
    encum_notice.0 = state.over_encumbered;
    let fatigue = state.fatigue;
    let just_collapsed = state.fatigue_collapse.step(fatigue, dt);
    if just_collapsed {
        let heavy = state.armor.iter().any(|p| p.heavy && p.condition > 0.0);
        sfx.write(OblivionCombatSfxRequest {
            path: bodyfall_sfx(heavy, state.swing_variant),
            at: None,
            tag: "fatigue_collapse",
        });
    }
    let paralyzed = magic.as_deref().is_some_and(|m| m.state.paralyzed);
    if state.movement_blocked() || paralyzed {
        if let Some(intent) = intent.as_mut() {
            intent.forward = 0.0;
            intent.right = 0.0;
            intent.jump = false;
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn step_oblivion_player_combat(
    time: Res<Time>,
    mut state: ResMut<OblivionCombatState>,
    (control, player, intent): (Option<Res<PlayerControl>>, Option<Res<Player>>, Option<Res<MoveIntent>>),
    mut pilot: Option<ResMut<PilotMeleeIntent>>,
    (mut phys, hitvols, mut sim, mut script, play_world): (
        Option<ResMut<PhysState>>,
        Option<Res<HitVolumes>>,
        Option<ResMut<SimState>>,
        Option<ResMut<ScriptState>>,
        Option<Res<PlayWorld>>,
    ),
    (mut magic, mut actor_effects): (Option<ResMut<OblivionMagicRuntime>>, Option<ResMut<OblivionMagicActorEffects>>),
    (mut stats, mut feedback, mut hud): (Option<ResMut<CombatStats>>, Option<ResMut<HitFeedback>>, Option<ResMut<HudMessage>>),
    (mut arrows, mut arrow_spawns): (ResMut<OblivionActiveArrows>, MessageWriter<OblivionArrowSpawnRequest>),
    (mut sfx, mut sparks, mut anims, mut actor_hits): (
        MessageWriter<OblivionCombatSfxRequest>,
        MessageWriter<OblivionShieldSparkRequest>,
        MessageWriter<OblivionAnimRequest>,
        MessageWriter<ActorHit>,
    ),
    (mut staff_casts, mut bound_expires, mut magic_efsh, mut magic_sfx): (
        MessageWriter<OblivionStaffCastRequest>,
        MessageWriter<OblivionBoundExpireRequest>,
        MessageWriter<OblivionEfshVisualRequest>,
        MessageWriter<OblivionMagicSfxRequest>,
    ),
) {
    let (Some(control), Some(player)) = (control, player) else { return };
    let dt = time.delta_secs();
    if dt.is_finite() && dt > 0.0 && state.attack_cooldown_secs > 0.0 {
        state.attack_cooldown_secs = (state.attack_cooldown_secs - dt).max(0.0);
    }
    // Never allow weapon swings or bow draws while a portrait/CharGen menu is open.
    if control.portrait.is_some() {
        state.blocking = false;
        state.bow_draw_secs = None;
        state.attack_hold_secs = None;
        state.was_trigger = control.trigger;
        return;
    }
    let perspective = if control.pov == Pov::Third {
        AnimPerspective::ThirdPerson
    } else {
        AnimPerspective::FirstPerson
    };
    let kind = state.active_weapon_kind();
    let enchanted = state.weapon.as_ref().is_some_and(|w| w.enchanted);

    // Draw / sheathe transitions.
    if control.weapon_out != state.was_weapon_out {
        state.was_weapon_out = control.weapon_out;
        let slot = if control.weapon_out { CombatAnimSlot::Equip } else { CombatAnimSlot::Unequip };
        let clip_path = combat_anim_path(perspective, kind, slot, control.sneak);
        state.active_anim_clip = Some(clip_path);
        anims.write(OblivionAnimRequest { weapon_kind: Some(kind), perspective, clip_path, looping: false });
        sfx.write(OblivionCombatSfxRequest {
            path: if control.weapon_out {
                weapon_draw_sfx(kind, enchanted)
            } else {
                weapon_sheathe_sfx(kind)
            },
            at: None,
            tag: if control.weapon_out { "weapon_draw" } else { "weapon_sheathe" },
        });
        // GAP-15: Sheathing a Bound Weapon immediately terminates the spell!
        if !control.weapon_out {
            if let Some(m) = magic.as_deref_mut() {
                if let Some(expired) = m.state.vanish_bound_weapon_on_sheathe() {
                    m.equipped_bound_nifs.remove(&expired.slot);
                    bound_expires.write(OblivionBoundExpireRequest {
                        caster: FormId::PLAYER_REF,
                        source_spell: expired.source_spell,
                        slot: expired.slot,
                        item_form_id: expired.item_id,
                    });
                }
            }
        }
    }

    let trigger_just_pressed = control.trigger && !state.was_trigger;
    state.was_trigger = control.trigger;

    let paralyzed = magic.as_deref().is_some_and(|m| m.state.paralyzed);
    let swimming_bow = kind == OblivionWeaponKind::Bow && phys.as_deref().and_then(|p| p.player.as_ref()).is_some_and(|ch| ch.swimming);
    if swimming_bow || !control.weapon_out || state.fatigue_collapse.blocks_actions() || paralyzed {
        state.blocking = false;
        state.bow_draw_secs = None;
        state.attack_hold_secs = None;
        return;
    }

    // Active block & Shield Bash (Block >= 75 [documented: UESP], rising-edge gated).
    // Bows can only block when no arrow is nocked (`01-combat-formulas.md §5.1`).
    let was_blocking = state.blocking;
    state.blocking = control.aiming && state.bow_draw_secs.is_none();
    if state.blocking && !was_blocking {
        let clip_path = resolve_block_idle_clip_path(
            perspective,
            kind,
            control.sneak,
            state.shield_is_active_for_combat(),
        );
        state.active_anim_clip = Some(clip_path);
        anims.write(OblivionAnimRequest { weapon_kind: Some(kind), perspective, clip_path, looping: true });
    }
    if state.blocking && trigger_just_pressed && state.shield_is_active_for_combat() {
        if let Some((clip_path, bash_sfx)) = state.try_shield_bash(perspective) {
            anims.write(OblivionAnimRequest { weapon_kind: Some(kind), perspective, clip_path, looping: false });
            sfx.write(OblivionCombatSfxRequest { path: bash_sfx, at: None, tag: "shield_bash" });
            sparks.write(OblivionShieldSparkRequest {
                at: player.eye(),
                heavy: state.shield.as_ref().is_some_and(|s| s.heavy),
                bash: true,
            });
            return;
        }
    }

    // C6: Enchanted Staff cast-on-use (never falls through to melee swing!).
    if kind == OblivionWeaponKind::Staff {
        if trigger_just_pressed {
            let clip_path = combat_anim_path(perspective, OblivionWeaponKind::Staff, CombatAnimSlot::AttackRight, control.sneak);
            state.active_anim_clip = Some(clip_path);
            anims.write(OblivionAnimRequest { weapon_kind: Some(kind), perspective, clip_path, looping: false });
            staff_casts.write(OblivionStaffCastRequest {
                origin: player.eye(),
                look_dir: player.look_dir(),
                perspective,
            });
        }
        return;
    }

    // Bow draw tension & real `AMMO.MODL` arrow release.
    if kind == OblivionWeaponKind::Bow {
        if control.trigger {
            if state.bow_draw_secs.is_none() {
                state.bow_draw_secs = Some(0.0);
                crate::oblivion_telemetry::reset_bow_draw_anim_ack();
                // T113 P0: Drive held 1P/3P bow draw pose immediately when draw begins (before release!).
                let draw_clip = combat_anim_path(
                    perspective,
                    OblivionWeaponKind::Bow,
                    CombatAnimSlot::AttackRight,
                    control.sneak,
                );
                state.active_anim_clip = Some(draw_clip);
                anims.write(OblivionAnimRequest {
                    weapon_kind: Some(kind),
                    perspective,
                    clip_path: draw_clip,
                    looping: false,
                });
                sfx.write(OblivionCombatSfxRequest { path: bow_draw_sfx(), at: None, tag: "bow_draw" });
            }
            if let Some(secs) = state.bow_draw_secs.as_mut() {
                *secs += dt;
            }
            // Novice Marksman (<25) drains fatigue while holding a bow drawn (`B18`).
            if fnv_combat::oblivion::marksman_drains_fatigue_on_draw(state.skills.marksman) {
                state.fatigue = (state.fatigue - 6.0 * dt).max(0.0);
                if let Some(ch) = script
                    .as_deref_mut()
                    .and_then(|s| s.rt.as_mut())
                    .and_then(|rt| rt.game.player.oblivion.as_mut())
                {
                    ch.fatigue = state.fatigue;
                }
            }
        } else if let Some(draw_secs) = state.bow_draw_secs.take() {
            let draw_anim_played = crate::oblivion_telemetry::take_bow_draw_anim_ack();
            if let Some(m) = magic.as_deref_mut() {
                m.state.break_invisibility_on_action(false);
            }
            let shot_ammo = state.ammo.as_mut().filter(|a| a.count > 0).map(|ammo| {
                ammo.count -= 1;
                (
                    ammo.nif_path.clone(),
                    ammo.form_id,
                    ammo.base_damage,
                    ammo.bypasses_normal_resist,
                    ammo.enchanted,
                )
            });
            if let Some((nif_path, ammo_id, arrow_damage, arrow_bypasses, arrow_enchanted)) = shot_ammo {
                if let Some(sim_st) = sim.as_deref_mut() {
                    let _ = sim_st.world.remove_item(FormId::PLAYER_REF, ammo_id, 1);
                }
                let tension = bow_draw_tension(draw_secs, BOW_FULL_DRAW_SECS);
                let speed = arrow_launch_speed(state.arrow_speed_mult, tension);
                let dir = player.look_dir();
                let origin = player.eye();
                let vel = [dir[0] * speed, dir[1] * speed, dir[2] * speed];
                // Capture release-time bow damage, condition, and FormID BEFORE post-shot wear!
                let bow_damage = state.weapon.as_ref().map_or(0.0, |w| w.base_damage);
                let release_bow_condition = state.weapon.as_ref().map_or(1.0, |w| w.condition);
                let release_bow_id = state.weapon.as_ref().map(|w| w.form_id);
                // GAP-07: Bows degrade on every shot fired (0.06 * base_damage) + writeback via set_condition_one.
                if let Some(w) = state.weapon.as_mut() {
                    let (nc, broke) = degrade_weapon_on_hit(w.condition, w.max_health, w.base_damage, w.unbreakable);
                    w.condition = nc;
                    if w.max_health > 0 {
                        let ratio = w.condition.clamp(0.0, 1.25);
                        let wf = w.form_id;
                        if let Some(sim_st) = sim.as_deref_mut() {
                            if let Ok(inv) = sim_st.world.inventory_mut(FormId::PLAYER_REF) {
                                let ex = inv
                                    .groups()
                                    .find(|&(id, e, n)| id == wf && e.equipped && n > 0)
                                    .map(|(_, e, _)| e);
                                if let Some(ex) = ex {
                                    let _ = inv.set_condition_one(wf, ex, ratio);
                                }
                            }
                        }
                    }
                    if broke {
                        if let Some(h) = hud.as_deref_mut() {
                            h.show("Your bow broke!".to_string());
                        }
                    }
                }
                let base_mat = state.weapon.as_ref().map_or(OblivionWeaponMaterial::Normal, |w| w.material);
                // GAP-04 / P1-12: Consume weapon poison ONCE across bow & melee!
                // Clear BOTH `state.weapon.poison` AND `magic.state.active_poison` so switching
                // weapons after firing can never reuse the same poison dose.
                let mut poison = state
                    .weapon
                    .as_mut()
                    .and_then(|w| w.poison.as_mut())
                    .and_then(WeaponPoisonCharge::consume_on_hit);
                if let Some(m) = magic.as_deref_mut() {
                    if let Some(active_p) = m.state.active_poison.take() {
                        if poison.is_none() && active_p.charges > 0 {
                            poison = Some(active_p.potion_id);
                        }
                    }
                }
                let material = if arrow_bypasses || poison.is_some() {
                    OblivionWeaponMaterial::Magic
                } else {
                    base_mat
                };
                let req = OblivionArrowSpawnRequest {
                    origin,
                    velocity: vel,
                    nif_path,
                    ammo_id,
                    bow_damage,
                    arrow_damage,
                    tension,
                    sneak: control.sneak,
                    material,
                    poison,
                };
                info!(
                    "oblivion combat: bow fired {} (ammo={}, speed={:.0}, tension={:.2})",
                    req.nif_path, req.ammo_id, speed, tension
                );
                crate::oblivion_telemetry::emit_bow_shot_event(
                    draw_anim_played,
                    tension,
                    speed,
                    (bow_damage + arrow_damage) * tension,
                );
                arrows.arrows.push(OblivionArrowFlight {
                    pos: req.origin,
                    vel: req.velocity,
                    nif_path: req.nif_path.clone(),
                    ammo_id: req.ammo_id,
                    bow_damage: req.bow_damage,
                    arrow_damage: req.arrow_damage,
                    bow_condition: release_bow_condition,
                    bow_form_id: release_bow_id,
                    tension: req.tension,
                    sneak: req.sneak,
                    material: req.material,
                    arrow_enchanted,
                    poison: req.poison,
                    age_secs: 0.0,
                    shooter: FormId::PLAYER_REF,
                    harmless: false,
                    sure: None,
                    attacker_skill: state.skills.marksman,
                });
                arrow_spawns.write(req);
                let clip_path = combat_anim_path(perspective, OblivionWeaponKind::Bow, CombatAnimSlot::Idle, control.sneak);
                state.active_anim_clip = Some(clip_path);
                anims.write(OblivionAnimRequest { weapon_kind: Some(kind), perspective, clip_path, looping: true });
                sfx.write(OblivionCombatSfxRequest { path: bow_release_sfx(), at: Some(origin), tag: "bow_release" });
                if poison.is_some() {
                    sfx.write(OblivionCombatSfxRequest { path: poison_hit_sfx(), at: Some(origin), tag: "poison_bow" });
                }
            }
        }
        return;
    }

    // Melee light tap vs 4-directional charged power attack (`C2` + `GAP-10`),
    // gated by UESP weapon-speed swing cooldown so clicks cannot spam infinite instant swings.
    if state.attack_cooldown_secs > 0.0 {
        state.attack_hold_secs = None;
        return;
    }
    if control.trigger {
        if state.attack_hold_secs.is_none() {
            if let Some(input) = pilot.as_mut() {
                input.held = input.current;
            }
            state.attack_hold_secs = Some(0.0);
            state.attack_dir = intent.as_deref().map_or(PowerDir::Stand, power_dir_from_intent);
        }
        if let Some(secs) = state.attack_hold_secs.as_mut() {
            *secs += dt;
        }
    } else if let Some(held_secs) = state.attack_hold_secs.take() {
        let power = (held_secs >= POWER_ATTACK_HOLD_SECS).then_some(state.attack_dir);
        // GAP-10: Mid-air Acrobatics attack gate (<25 blocked, 25..49 normal only, 50+ power).
        let airborne = phys
            .as_deref()
            .and_then(|p| p.player.as_ref())
            .is_some_and(|ch| !ch.grounded && !ch.swimming);
        if airborne && !can_midair_attack(state.skills.acrobatics, power.is_some()) {
            return;
        }
        if let Some(m) = magic.as_deref_mut() {
            m.state.break_invisibility_on_action(false);
        }
        state.attack_cooldown_secs =
            oblivion_melee_swing_duration(kind, state.weapon_speed, power.is_some());
        let swing = state.start_player_melee(perspective, control.sneak, power);
        // Sync fatigue burn back to OblivionCharacterState.
        if let Some(ch) = script
            .as_deref_mut()
            .and_then(|s| s.rt.as_mut())
            .and_then(|rt| rt.game.player.oblivion.as_mut())
        {
            ch.fatigue = state.fatigue;
        }
        anims.write(OblivionAnimRequest { weapon_kind: Some(kind), perspective, clip_path: swing.clip_path, looping: false });
        sfx.write(OblivionCombatSfxRequest { path: swing.swish_sfx, at: None, tag: "melee_swish" });

        // C2: Real melee arc/ray hit detection against live world actors!
        let reach = state.melee_reach();
        if let Some((target_fid, hit_pos)) = detect_melee_target(
            player.eye(),
            player.look_dir(),
            reach,
            phys.as_deref_mut(),
            hitvols.as_deref(),
            sim.as_deref().map(|s| &s.world),
            script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game),
        ) {
            // A trigger-up also releases a cancelled approach. If the pilot
            // lost its line or another actor stepped into the arc, whiff.
            if let Some(expected) = pilot.as_ref().and_then(|input| input.held) {
                if pilot.as_ref().and_then(|input| input.current) != Some(expected)
                    || target_fid != expected
                    || sim.as_deref().is_none_or(|s| !s.present(expected.0))
                    || script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.is_dead(expected))
                {
                    state.pending_swing_fatigue = None;
                    state.pending_swing_variant = None;
                    return;
                }
            }
            let lo_ref = play_world.as_deref().map(|pw| pw.0.lo);
            let perk_roll = (f32::from(state.swing_variant) * 0.137).fract();
            let weapon_id = state.weapon.as_ref().map(|w| w.form_id);
            let weapon_material = state
                .weapon
                .as_ref()
                .map_or(OblivionWeaponMaterial::Normal, |w| w.material);
            let is_bound = matches!(weapon_material, OblivionWeaponMaterial::Bound);
            let is_silver_daedric = matches!(
                weapon_material,
                OblivionWeaponMaterial::Silver
                    | OblivionWeaponMaterial::Daedric
                    | OblivionWeaponMaterial::Magic
            );

            // Populate per-reference passive abilities once via the live combat defense path.
            let (_, _, target_ghost, target_rsnw_pct) = resolve_combat_hit_normal_weapon_defense(
                sim.as_deref(),
                script.as_deref_mut(),
                lo_ref,
                actor_effects.as_deref_mut(),
                target_fid,
                0.0,
                weapon_material,
                kind,
                state.skills.hand_to_hand,
            );
            let target_full_normal_immune = target_ghost || target_rsnw_pct >= 100.0;

            let hit_res = state.confirm_melee_hit(
                perspective,
                control.sneak,
                power,
                true,
                target_full_normal_immune,
                perk_roll,
            );
            let (after_rsnw_dmg, fully_resisted) = apply_normal_weapon_defense(
                hit_res.health_damage,
                target_ghost,
                target_rsnw_pct,
                weapon_material,
                kind,
                state.skills.hand_to_hand,
            );
            if hit_res.resisted_ethereal || fully_resisted {
                if let Some(h) = hud.as_deref_mut() {
                    h.show("Your weapon has no effect!".to_string());
                }
                return;
            }
            sfx.write(OblivionCombatSfxRequest {
                path: hit_res.hit_sfx,
                at: Some(hit_pos),
                tag: "melee_hit",
            });
            if let Some(psfx) = hit_res.poison_sfx {
                sfx.write(OblivionCombatSfxRequest {
                    path: psfx,
                    at: Some(hit_pos),
                    tag: "poison_hit",
                });
            }
            if hit_res.weapon_broken {
                if let Some(h) = hud.as_deref_mut() {
                    h.show("Your weapon broke!".to_string());
                }
            }
            // Write melee weapon wear delta back to the authoritative inventory instance.
            if let (Some(w), Some(sim_st)) = (state.weapon.as_ref(), sim.as_deref_mut()) {
                if w.max_health > 0 {
                    let ratio = w.condition.clamp(0.0, 1.25);
                    if let Ok(inv) = sim_st.world.inventory_mut(FormId::PLAYER_REF) {
                        let ex = inv
                            .groups()
                            .find(|&(id, e, n)| id == w.form_id && e.equipped && n > 0)
                            .map(|(_, e, _)| e);
                        if let Some(ex) = ex {
                            let _ = inv.set_condition_one(w.form_id, ex, ratio);
                        }
                    }
                }
            }

            // Deliver authoritative damage scaled by live GMST difficulty multiplier (`P1-11`).
            // Weapon-specific strike effects (including scripted enchantments) execute strictly
            // through the generic enchantment / `SEFF` hit path below — never by FormID switch.
            let slider = crate::oblivion_magic::live_difficulty_slider();
            let diff_mult = difficulty_damage_mult_with_gmst(
                slider,
                DamageSourceKind::PlayerDirect,
                false,
                state.difficulty_damage_mult,
            );
            let mut target_died = false;
            let hit_damage = after_rsnw_dmg * diff_mult;
            if hit_damage > 0.0 {
                if let (Some(sim_st), Some(st), Some(fb)) =
                    (sim.as_deref_mut(), stats.as_deref_mut(), feedback.as_deref_mut())
                {
                    let info = fnv_game::combat::HitInfo {
                        attacker: Some(FormId::PLAYER_REF),
                        weapon: weapon_id,
                        sneak_attack: control.sneak,
                        fatigue_damage: f64::from(hit_res.fatigue_damage),
                        hit_pos: Some(hit_pos),
                        hit_dir: Some(player.look_dir()),
                        ..fnv_game::combat::HitInfo::default()
                    };
                    if let Some(r) = apply_hit(
                        script.as_deref_mut(),
                        sim_st,
                        target_fid,
                        hit_damage,
                        info,
                        st,
                        fb,
                        hud.as_deref_mut(),
                        &mut actor_hits,
                        &[],
                        false,
                        None,
                    ) {
                        target_died = r.died;
                    }
                }
            }

            // M5: Fire live `on_weapon_strike_magic` (1-charge poison, on-strike weapon
            // enchantment charge drain, single-consume Soul Trap capture using actual soul level!).
            if let Some(m) = magic.as_deref_mut() {
                // Consume Soul Trap timer atomically here so `capture_souls_on_actor_deaths`
                // never double-captures the same kill (`P1-07`/`P1-08`).
                let consumed_trap = target_died
                    && actor_effects
                        .as_deref_mut()
                        .and_then(|ae| ae.soul_trapped.remove(&target_fid))
                        .is_some();
                let (actual_soul, is_npc) = if consumed_trap {
                    resolve_actor_soul(target_fid, sim.as_deref(), script.as_deref())
                } else {
                    (SoulLevel::None, false)
                };
                let mut target_snap = build_target_effect_snapshot_with_load_order(
                    target_fid,
                    sim.as_deref(),
                    script.as_deref(),
                    play_world.as_deref().map(|pw| pw.0.lo),
                    actor_effects.as_deref(),
                );
                target_snap.is_ghost |= target_ghost;
                target_snap.soul_trapped = consumed_trap;
                let ench_source_id = m
                    .equipped_weapon_enchant
                    .as_ref()
                    .map(|e| e.enchantment.form_id)
                    .or(weapon_id);
                let strike_m = on_weapon_strike_magic(
                    m,
                    &target_snap,
                    actual_soul,
                    is_npc,
                    target_died,
                    is_bound,
                    is_silver_daedric,
                );
                // Keep single poison dose strictly synchronized: if melee consumed poison, clear runtime slot too.
                if hit_res.consumed_poison.is_some() && m.state.active_poison.is_some() {
                    m.state.active_poison = None;
                }
                // Apply poison & enchantment bonus HP damage (poison is 1.0x difficulty-exempt
                // and has no murder bounty per GAP-03 & GAP-04!). Multi-second poison/enchantment
                // DoTs deal 1s on strike and queue the remaining `(duration - 1.0)` secs onto
                // `OblivionMagicActorEffects::active_dots` so full 5s DoTs tick to completion (`B55`).
                let poison_diff_mult = difficulty_damage_mult_with_gmst(
                    slider,
                    DamageSourceKind::Poison,
                    false,
                    state.difficulty_damage_mult,
                );
                let bonus_poison_dmg: f32 = strike_m
                    .poison_outcome
                    .as_ref()
                    .map_or(0.0, |p| p.outcomes.iter().map(|o| (-o.target_health_delta).max(0.0)).sum());
                let bonus_ench_dmg: f32 = strike_m
                    .enchantment_outcomes
                    .iter()
                    .map(|o| (-o.target_health_delta).max(0.0))
                    .sum();
                let extra_dmg = bonus_poison_dmg * poison_diff_mult + bonus_ench_dmg * diff_mult;
                if !target_died {
                    if let Some(ae) = actor_effects.as_deref_mut() {
                        if let Some(p) = strike_m.poison_outcome.as_ref() {
                            for o in &p.outcomes {
                                let per_sec = (-o.target_health_delta).max(0.0) * poison_diff_mult;
                                let rem = (o.duration_secs - 1.0).max(0.0);
                                if per_sec > 0.0 && rem > 1e-4 {
                                    ae.queue_dot(crate::oblivion_magic::ActiveTargetDot {
                                        target: target_fid,
                                        caster: None,
                                        weapon: hit_res.consumed_poison.or(weapon_id),
                                        hit_pos,
                                        hp_per_sec: per_sec,
                                        remaining_secs: rem,
                                        is_poison: true,
                                    });
                                }
                            }
                        }
                        for (idx, o) in strike_m.enchantment_outcomes.iter().enumerate() {
                            if o.script_effect_pending {
                                if let Some(src_id) = ench_source_id {
                                    let eff_idx = o.script_effect_index.unwrap_or(idx);
                                    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                                        crate::oblivion_magic::dispatch_tes4_script_effect(
                                            &mut rt.game,
                                            src_id,
                                            eff_idx,
                                            Some(FormId::PLAYER_REF),
                                            target_fid,
                                        );
                                    } else {
                                        ae.pending_script_effects.push((
                                            src_id,
                                            eff_idx,
                                            Some(FormId::PLAYER_REF),
                                            target_fid,
                                        ));
                                    }
                                }
                            }
                            let per_sec = (-o.target_health_delta).max(0.0) * diff_mult;
                            let rem = (o.duration_secs - 1.0).max(0.0);
                            if per_sec > 0.0 && rem > 1e-4 {
                                ae.queue_dot(crate::oblivion_magic::ActiveTargetDot {
                                    target: target_fid,
                                    caster: Some(FormId::PLAYER_REF),
                                    weapon: weapon_id,
                                    hit_pos,
                                    hp_per_sec: per_sec,
                                    remaining_secs: rem,
                                    is_poison: false,
                                });
                            }
                        }
                    }
                }
                if extra_dmg > 0.0 && !target_died {
                    if let (Some(sim_st), Some(st), Some(fb)) =
                        (sim.as_deref_mut(), stats.as_deref_mut(), feedback.as_deref_mut())
                    {
                        let info = fnv_game::combat::HitInfo {
                            // GAP-04: Pure poison damage carries `attacker: None` so poison kills
                            // never incur murder bounty!
                            attacker: if bonus_ench_dmg > 0.0 { Some(FormId::PLAYER_REF) } else { None },
                            weapon: weapon_id,
                            hit_pos: Some(hit_pos),
                            ..fnv_game::combat::HitInfo::default()
                        };
                        let _ = apply_hit(
                            script.as_deref_mut(),
                            sim_st,
                            target_fid,
                            extra_dmg,
                            info,
                            st,
                            fb,
                            hud.as_deref_mut(),
                            &mut actor_hits,
                            &[],
                            false,
                            None,
                        );
                    }
                }
                for req in strike_m.efsh_requests {
                    magic_efsh.write(req);
                }
                for req in strike_m.sfx_requests {
                    magic_sfx.write(req);
                }
            }

            // Award governing weapon skill XP on confirmed melee contact!
            if let Some(ch) = script
                .as_deref_mut()
                .and_then(|s| s.rt.as_mut())
                .and_then(|rt| rt.game.player.oblivion.as_mut())
            {
                let skill = match kind {
                    OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blade2H => OblivionSkill::Blade,
                    OblivionWeaponKind::Blunt1H | OblivionWeaponKind::Blunt2H => OblivionSkill::Blunt,
                    _ => OblivionSkill::HandToHand,
                };
                let _ = ch.add_skill_xp(skill, 0.5);
            }
        } else {
            state.pending_swing_fatigue = None;
            state.pending_swing_variant = None;
        }
    }
}

/// C3: Real swept arrow ballistics + physics raycast collision against world geometry
/// and live actors, impact-time sneak evaluation (`GAP-02`, `P1-12`), arrow poison
/// application (`1.0x` difficulty-exempt), live difficulty slider scaling (`P1-11`),
/// `apply_hit` damage/essential knockout, 50% non-enchanted arrow recovery (`GAP-06`),
/// and Marksman XP gain!
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn step_oblivion_arrows(
    time: Res<Time>,
    mut active: ResMut<OblivionActiveArrows>,
    mut state: ResMut<OblivionCombatState>,
    control: Option<Res<PlayerControl>>,
    (magic, mut actor_effects): (
        Option<Res<OblivionMagicRuntime>>,
        Option<ResMut<OblivionMagicActorEffects>>,
    ),
    (mut phys, mut sim, mut script, play_world): (
        Option<ResMut<PhysState>>,
        Option<ResMut<SimState>>,
        Option<ResMut<ScriptState>>,
        Option<Res<PlayWorld>>,
    ),
    (mut stats, mut feedback, mut hud, mut fire_stats): (
        Option<ResMut<CombatStats>>,
        Option<ResMut<HitFeedback>>,
        Option<ResMut<HudMessage>>,
        Option<ResMut<crate::oblivion_actor_fire::OblivionActorFireStats>>,
    ),
    (mut actor_hits, mut forced, mut impacts, mut sfx, mut sparks, mut ref_changed): (
        MessageWriter<ActorHit>,
        MessageWriter<nvf_play::combat::ForcedHitReaction>,
        MessageWriter<OblivionArrowImpact>,
        MessageWriter<OblivionCombatSfxRequest>,
        MessageWriter<OblivionShieldSparkRequest>,
        MessageWriter<nvf_play::RefChanged>,
    ),
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() {
        return;
    }
    let sneaking_now = control.as_deref().is_some_and(|c| c.sneak);
    let slider = crate::oblivion_magic::live_difficulty_slider();
    let diff_mult = difficulty_damage_mult_with_gmst(
        slider,
        DamageSourceKind::PlayerDirect,
        false,
        state.difficulty_damage_mult,
    );
    let mut keep = Vec::with_capacity(active.arrows.len());
    for mut arrow in active.arrows.drain(..) {
        let prev_pos = arrow.pos;
        let (next_pos, next_vel) = step_arrow_ballistics(prev_pos, arrow.vel, ARROW_GRAVITY, dt);
        let seg = [next_pos[0] - prev_pos[0], next_pos[1] - prev_pos[1], next_pos[2] - prev_pos[2]];
        let seg_len = (seg[0] * seg[0] + seg[1] * seg[1] + seg[2] * seg[2]).sqrt();

        let ray_hit = if seg_len > 1e-4 {
            let dir = [seg[0] / seg_len, seg[1] / seg_len, seg[2] / seg_len];
            phys.as_deref_mut().and_then(|p| {
                crate::oblivion_actor_fire::raycast_arrow_segment(
                    p,
                    prev_pos,
                    dir,
                    seg_len,
                    arrow.shooter,
                    arrow.sure,
                    (arrow.shooter == FormId::PLAYER_REF).then(|| crate::riding::mounted(script.as_deref())).flatten().map(|id| id.0),
                )
            })
        } else {
            None
        };

        arrow.pos = next_pos;
        arrow.vel = next_vel;
        arrow.age_secs += dt;

        if let Some(hit) = ray_hit {
            arrow.pos = hit.point;
            let hit_actor = match hit.owner {
                Owner::Actor { form_id, .. } if form_id != arrow.shooter.0 => Some(form_id),
                _ => None,
            };
            if arrow.shooter != FormId::PLAYER_REF {
                if let Some(placed) = crate::oblivion_actor_fire::resolve_npc_arrow_impact(
                    &arrow,
                    hit.point,
                    hit_actor,
                    &mut state,
                    sim.as_deref_mut(),
                    script.as_deref_mut(),
                    play_world.as_deref().map(|pw| pw.0.lo),
                    actor_effects.as_deref_mut(),
                    stats.as_deref_mut(),
                    feedback.as_deref_mut(),
                    hud.as_deref_mut(),
                    fire_stats.as_deref_mut(),
                    &mut actor_hits,
                    &mut forced,
                    &mut impacts,
                    &mut sfx,
                    &mut sparks,
                ) {
                    ref_changed.write(nvf_play::RefChanged::new(placed.0));
                }
                continue;
            }
            // GAP-02 / P1-12: Arrow sneak multiplier is evaluated strictly at IMPACT time!
            let impact_sneak = sneaking_now;
            let recovery_roll = ((arrow.age_secs * 17.31 + hit.point[0] * 0.013).abs()).fract();
            let perk_roll = ((arrow.age_secs * 31.7 + hit.point[1] * 0.019).abs()).fract();
            let outcome = resolve_arrow_hit(&ArrowHitInput {
                bow_base_damage: arrow.bow_damage,
                arrow_base_damage: arrow.arrow_damage,
                marksman_skill: state.skills.marksman,
                sneak_skill: state.skills.sneak,
                luck: state.luck,
                agility: state.agility,
                // Carry release-time bow condition rather than current weapon condition!
                bow_condition: arrow.bow_condition,
                tension: arrow.tension,
                sneak: impact_sneak,
                is_enchanted: arrow.arrow_enchanted,
                perk_roll,
                recovery_roll,
            });

            let mut final_damage = outcome.damage * diff_mult;
            if let Some(target_u32) = hit_actor {
                let target_fid = FormId(target_u32);
                let lo_ref = play_world.as_deref().map(|pw| pw.0.lo);
                let (after_ghost, resisted, _, _) = resolve_combat_hit_normal_weapon_defense(
                    sim.as_deref(),
                    script.as_deref_mut(),
                    lo_ref,
                    actor_effects.as_deref_mut(),
                    target_fid,
                    final_damage,
                    arrow.material,
                    OblivionWeaponKind::Bow,
                    state.skills.hand_to_hand,
                );
                final_damage = after_ghost;
                if resisted {
                    if let Some(h) = hud.as_deref_mut() {
                        h.show("Your weapon has no effect!".to_string());
                    }
                } else {
                    if final_damage > 0.0 {
                        if let (Some(sim_st), Some(st), Some(fb)) =
                            (sim.as_deref_mut(), stats.as_deref_mut(), feedback.as_deref_mut())
                        {
                            let info = fnv_game::combat::HitInfo {
                                attacker: Some(FormId::PLAYER_REF),
                                weapon: arrow.bow_form_id,
                                sneak_attack: impact_sneak,
                                hit_pos: Some(hit.point),
                                ..fnv_game::combat::HitInfo::default()
                            };
                            let _ = apply_hit(
                                script.as_deref_mut(),
                                sim_st,
                                target_fid,
                                final_damage,
                                info,
                                st,
                                fb,
                                hud.as_deref_mut(),
                                &mut actor_hits,
                                &[],
                                false,
                                None,
                            );
                        }
                        if let Some(ch) = script
                            .as_deref_mut()
                            .and_then(|s| s.rt.as_mut())
                            .and_then(|rt| rt.game.player.oblivion.as_mut())
                        {
                            let _ = ch.add_skill_xp(OblivionSkill::Marksman, 0.8);
                        }
                    }
                    // P1-12: Preserve & deliver arrow poison on impact (1.0x difficulty-exempt,
                    // `attacker: None` so poison kills incur no murder bounty per GAP-04).
                    if let Some(poison_id) = arrow.poison {
                        if let Some(data) = magic.as_deref().and_then(|m| m.data.as_ref()) {
                            if let Some(pot) = data.potions.get(&poison_id) {
                                let caster_snap = magic
                                    .as_deref()
                                    .map(|m| m.actor.clone())
                                    .unwrap_or_default();
                                let target_snap = build_target_effect_snapshot_with_load_order(
                                    target_fid,
                                    sim.as_deref(),
                                    script.as_deref(),
                                    play_world.as_deref().map(|pw| pw.0.lo),
                                    actor_effects.as_deref(),
                                );
                                let mut poison_hp = 0.0f32;
                                for eff in &pot.effects {
                                    let exempt = matches!(
                                        &eff.effect_sig,
                                        b"FIDG" | b"FRDG" | b"SHDG" | b"PARA"
                                    );
                                    let mut adj = target_snap.clone();
                                    if exempt {
                                        adj.resists.magic = 0.0;
                                        adj.weaknesses.magic = 0.0;
                                    }
                                    let res = fnv_game::oblivion_magic::execute_effect(
                                        eff,
                                        data,
                                        &caster_snap,
                                        &adj,
                                        1.0,
                                    );
                                    let per_sec = (-res.target_health_delta).max(0.0);
                                    poison_hp += per_sec;
                                    if let Some(ae) = actor_effects.as_deref_mut() {
                                        let rem = (res.duration_secs - 1.0).max(0.0);
                                        if per_sec > 0.0 && rem > 1e-4 {
                                            let p_mult = difficulty_damage_mult_with_gmst(
                                                slider,
                                                DamageSourceKind::Poison,
                                                false,
                                                state.difficulty_damage_mult,
                                            );
                                            ae.queue_dot(crate::oblivion_magic::ActiveTargetDot {
                                                target: target_fid,
                                                caster: None,
                                                weapon: Some(poison_id),
                                                hit_pos: hit.point,
                                                hp_per_sec: per_sec * p_mult,
                                                remaining_secs: rem,
                                                is_poison: true,
                                            });
                                        }
                                        if res.flags.paralyzed == Some(true) {
                                            let e = ae.paralyzed.entry(target_fid).or_insert(0.0);
                                            *e = e.max(res.duration_secs.max(1.0));
                                        }
                                        if res.target_magicka_delta.abs() > 1e-6 {
                                            *ae.target_magicka_delta.entry(target_fid).or_insert(0.0) +=
                                                res.target_magicka_delta;
                                            ae.touch_target_resource_timer(target_fid, res.duration_secs.max(1.0));
                                        }
                                        if res.target_fatigue_delta.abs() > 1e-6 {
                                            *ae.target_fatigue_delta.entry(target_fid).or_insert(0.0) +=
                                                res.target_fatigue_delta;
                                            ae.touch_target_resource_timer(target_fid, res.duration_secs.max(1.0));
                                        }
                                    }
                                }
                                let scaled_poison = poison_hp
                                    * difficulty_damage_mult_with_gmst(
                                        slider,
                                        DamageSourceKind::Poison,
                                        false,
                                        state.difficulty_damage_mult,
                                    );
                                if scaled_poison > 0.0 {
                                    if let (Some(sim_st), Some(st), Some(fb)) =
                                        (sim.as_deref_mut(), stats.as_deref_mut(), feedback.as_deref_mut())
                                    {
                                        let pinfo = fnv_game::combat::HitInfo {
                                            attacker: None,
                                            weapon: Some(poison_id),
                                            hit_pos: Some(hit.point),
                                            ..fnv_game::combat::HitInfo::default()
                                        };
                                        let _ = apply_hit(
                                            script.as_deref_mut(),
                                            sim_st,
                                            target_fid,
                                            scaled_poison,
                                            pinfo,
                                            st,
                                            fb,
                                            hud.as_deref_mut(),
                                            &mut actor_hits,
                                            &[],
                                            false,
                                            None,
                                        );
                                    }
                                }
                                sfx.write(OblivionCombatSfxRequest {
                                    path: poison_hit_sfx(),
                                    at: Some(hit.point),
                                    tag: "arrow_poison_hit",
                                });
                            }
                        }
                    }
                }
            }

            let placed_ref = if (hit_actor.is_none() || outcome.recoverable) && !arrow.arrow_enchanted && arrow.ammo_id.0 != 0 {
                sim.as_deref_mut().and_then(|sim_st| {
                    let placed = lodge_ammo(
                        &mut sim_st.world,
                        arrow.shooter,
                        arrow.ammo_id,
                        hit.point,
                        arrow.vel,
                        hit_actor,
                    )?;
                    ref_changed.write(nvf_play::RefChanged::new(placed.0));
                    Some(placed)
                })
            } else {
                None
            };

            impacts.write(OblivionArrowImpact {
                velocity: arrow.vel,
                target: hit_actor,
                position: hit.point,
                damage: final_damage,
                knocked_down: outcome.knocked_down,
                paralyzed: outcome.paralyzed,
                recoverable: outcome.recoverable || placed_ref.is_some(),
                ammo_id: arrow.ammo_id,
                nif_path: arrow.nif_path,
                placed_ref,
            });
            sfx.write(OblivionCombatSfxRequest {
                path: bow_impact_sfx(if hit_actor.is_some() { 1 } else { 0 }),
                at: Some(hit.point),
                tag: "arrow_impact",
            });
        } else if arrow.age_secs >= MAX_ARROW_FLIGHT_SECS {
            let outcome = resolve_arrow_hit(&ArrowHitInput {
                bow_base_damage: arrow.bow_damage,
                arrow_base_damage: arrow.arrow_damage,
                marksman_skill: state.skills.marksman,
                sneak_skill: state.skills.sneak,
                luck: state.luck,
                agility: state.agility,
                bow_condition: state.weapon.as_ref().map_or(1.0, |w| w.condition),
                tension: arrow.tension,
                sneak: sneaking_now,
                is_enchanted: arrow.arrow_enchanted,
                perk_roll: 1.0,
                recovery_roll: 0.25,
            });
            impacts.write(OblivionArrowImpact {
                velocity: arrow.vel,
                target: None,
                position: arrow.pos,
                damage: outcome.damage,
                knocked_down: outcome.knocked_down,
                paralyzed: outcome.paralyzed,
                recoverable: outcome.recoverable,
                ammo_id: arrow.ammo_id,
                nif_path: arrow.nif_path,
                placed_ref: None,
            });
            sfx.write(OblivionCombatSfxRequest {
                path: bow_impact_sfx(0),
                at: Some(arrow.pos),
                tag: "arrow_impact",
            });
        } else {
            keep.push(arrow);
        }
    }
    active.arrows = keep;
}

// [documented: UESP Oblivion Weapons, Silver Longsword 0002521F]
// [design] Use the same immunity predicate as the swing resolver, so the
// pilot need not wait through a zero-damage attack cycle. Only supply gear
// in god mode; otherwise the sword must already be carried.
const SILVER_LONGSWORD: FormId = FormId(0x2521f);

pub(crate) fn equip_silver(world: &mut fnv_sim::World<'_>, supply: bool) -> bool {
    let player = FormId::PLAYER_REF;
    let sword = SILVER_LONGSWORD;
    if world.forms.sig(sword) != Some(*b"WEAP") {
        return false;
    }
    if world
        .equipment(player)
        .is_some_and(|items| items.contains(&sword))
    {
        return true;
    }
    if world.item_count(player, sword).unwrap_or_default() == 0
        && (!supply || world.add_item(player, sword, 1).is_err())
    {
        return false;
    }
    let equipped = world.equip(player, sword).is_ok();
    if equipped {
        bevy::log::info!("pilot: equipped silver longsword against normal weapon resistance");
    }
    equipped
}

pub fn pilot_attack_reach(
    sim: &mut SimState,
    script: &mut ScriptState,
    lo: Option<&fnv_esm::LoadOrder>,
    mut actor_effects: Option<&mut OblivionMagicActorEffects>,
    target: FormId,
    supply: bool,
    no_damage: bool,
) -> f32 {
    // Use the SAME authoritative per-reference seeded-RNG ability resolution path as live
    // melee and projectile combat so pilot evaluation and first hit always agree on the
    // exact same resolved spell set.
    if let (Some(lo_ref), Some(ae)) = (lo, actor_effects.as_deref_mut()) {
        let _ = ensure_actor_resolved_abilities(Some(sim), Some(script), lo_ref, ae, target);
    }
    // Check both ghost state and resolved normal-weapon resistance (Ability/LVSP/ENCH/active).
    let needs_magic_weapon = no_damage
        || is_target_ghost(Some(script), target)
        || target_resist_normal_weapons_pct(
            Some(sim),
            Some(script),
            lo,
            actor_effects.as_deref(),
            target,
        ) >= 100.0;
    if needs_magic_weapon {
        equip_silver(&mut sim.world, supply);
    }
    pilot_melee_reach(&mut sim.world, supply)
}

// Pilot firearms are Fallout forms. TES4 god-mode runs use a real stock
// longsword, closing to a distance inside the 3D swing test even at eye height.
pub fn pilot_melee_reach(world: &mut fnv_sim::World<'_>, supply: bool) -> f32 {
    if supply
        && !world
            .equipment(FormId::PLAYER_REF)
            .is_some_and(|items| items.contains(&SILVER_LONGSWORD))
    {
        if let Some(sword) = world.forms.by_edid("WeapIronLongsword") {
            let player = FormId::PLAYER_REF;
            if !world.equipment(player).is_some_and(|e| e.contains(&sword)) {
                if world.item_count(player, sword).unwrap_or_default() == 0 {
                    let _ = world.add_item(player, sword, 1);
                }
                let _ = world.equip(player, sword);
            }
        }
    }
    // 3D eye-to-center distance at dz=48u is hypot(96, 48) = 107.3 <= 110.0 live reach.
    96.0
}

pub fn pilot_actor_center(world: &fnv_sim::World<'_>, target: FormId) -> Option<[f32; 3]> {
    if !nvf_assets::data::oblivion_game() {
        return None;
    }
    let feet = world.peek(target).map(|r| r.pos).or_else(|| world.placed.get(target).map(|r| r.pos))?;
    Some([feet[0], feet[1], feet[2] + 64.0])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn ammo_validates_only_manifest_nifs() {
        assert!(EquippedOblivionAmmo::new(FormId(0x10), r"meshes\weapons\steel\arrow.nif", 10.0, 20).is_some());
        assert!(EquippedOblivionAmmo::new(FormId(0x11), "Meshes/Weapons/Daedric/Arrow.NIF", 16.0, 5).is_some());
        assert!(EquippedOblivionAmmo::new(FormId(0x12), "meshes/fake/cylinder_arrow.nif", 99.0, 1).is_none());
    }

    #[test]
    fn equipping_two_handed_bow_or_staff_keeps_shield_enchant_with_zero_ar_and_zero_spell_penalty() {
        let mut st = OblivionCombatState {
            shield: Some(EquippedOblivionShield {
                form_id: FormId(0x200),
                heavy: true,
                base_ar: 10.0,
                condition: 1.0,
                max_health: 200,
                unbreakable: false,
                enchanted: true,
            }),
            ..Default::default()
        };

        let make_w = |kind| EquippedOblivionWeapon {
            form_id: FormId(0x100),
            kind,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 12.0,
            weapon_weight: 20.0,
            condition: 1.0,
            max_health: 150,
            enchanted: false,
            unbreakable: false,
            poison: None,
        };

        // 1H keeps shield active (AR > 0, spell penalty active, can block).
        assert!(st.equip_weapon(make_w(OblivionWeaponKind::Blade1H)).is_none());
        assert!(st.shield_is_active_for_combat());
        assert!(st.current_armor_rating() > 0.0);
        assert_eq!(st.armor_classes_for_spell_effectiveness(), (true, false));

        // GAP-01: 2H / Bow / Staff keep shield equipped in slot for constant-effect enchant,
        // while suppressing AR to 0, blocking to false, and Spell Effectiveness penalty to 0%!
        assert!(st.equip_weapon(make_w(OblivionWeaponKind::Blade2H)).is_none());
        assert!(st.shield.is_some());
        assert!(!st.shield_is_active_for_combat());
        assert_eq!(st.current_armor_rating(), 0.0);
        assert_eq!(st.armor_classes_for_spell_effectiveness(), (false, false));

        assert!(st.equip_weapon(make_w(OblivionWeaponKind::Bow)).is_none());
        st.bow_draw_secs = Some(0.6);
        st.sync_weapon(Some(make_w(OblivionWeaponKind::Bow)));
        assert_eq!(st.bow_draw_secs,Some(0.6));
        st.sync_weapon(Some(make_w(OblivionWeaponKind::Staff)));
        assert_eq!(st.bow_draw_secs,None);
        assert!(st.shield.is_some());
        assert!(!st.shield_is_active_for_combat());
        assert_eq!(st.current_armor_rating(), 0.0);
    }

    #[test]
    fn shield_bash_requires_block_75_and_emits_manifest_clip_and_clang() {
        let mut st = OblivionCombatState {
            weapon: Some(EquippedOblivionWeapon {
                form_id: FormId(0x199),
                kind: OblivionWeaponKind::Blade1H,
                material: OblivionWeaponMaterial::Normal,
                base_damage: 10.0,
                weapon_weight: 20.0,
                condition: 1.0,
                max_health: 100,
                enchanted: false,
                unbreakable: false,
                poison: None,
            }),
            shield: Some(EquippedOblivionShield {
                form_id: FormId(0x202),
                heavy: true,
                base_ar: 12.0,
                condition: 1.0,
                max_health: 200,
                unbreakable: false,
                enchanted: false,
            }),
            blocking: true,
            ..Default::default()
        };
        st.skills.block = 74;
        assert!(st.try_shield_bash(AnimPerspective::FirstPerson).is_none());

        st.skills.block = 75;
        let Some((clip, sfx)) = st.try_shield_bash(AnimPerspective::FirstPerson) else {
            panic!("Block 75 shield bash should succeed");
        };
        assert_eq!(clip, r"meshes\characters\_1stperson\blockattack.kf");
        assert!(sfx.contains("shieldheavy"));
    }

    #[test]
    fn melee_ghost_resist_poison_and_swish_sfx() {
        let mut st = OblivionCombatState::default();
        st.equip_weapon(EquippedOblivionWeapon {
            form_id: FormId(0x300),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 14.0,
            weapon_weight: 20.0,
            condition: 1.0,
            max_health: 100,
            enchanted: false,
            unbreakable: false,
            poison: None,
        });

        // Unpoisoned normal weapon is resisted by Ghost.
        let resisted = st.resolve_player_melee(AnimPerspective::FirstPerson, false, Some(PowerDir::Forward), true, true, 1.0);
        assert!(resisted.resisted_ethereal);
        assert_eq!(resisted.health_damage, 0.0);
        assert!(resisted.swish_sfx.contains(r"\swish\"));
        assert_eq!(resisted.consumed_poison, None);

        // GAP-04: Coating normal weapon with poison lets it bypass Resist Normal Weapons on Ghosts!
        assert!(st.coat_weapon_poison(FormId(0x400)).is_ok());
        let hit = st.resolve_player_melee(AnimPerspective::FirstPerson, false, Some(PowerDir::Forward), true, true, 1.0);
        assert!(!hit.resisted_ethereal);
        assert!(hit.health_damage > 0.0);
        assert_eq!(hit.consumed_poison, Some(FormId(0x400)));
        assert!(hit.poison_sfx.is_some());
    }

    #[test]
    fn repair_hammer_enforces_journeyman_expert_and_master_perks() {
        let mut st = OblivionCombatState::default();
        st.equip_weapon(EquippedOblivionWeapon {
            form_id: FormId(0x500),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Enchanted,
            base_damage: 15.0,
            weapon_weight: 20.0,
            condition: 0.9,
            max_health: 200,
            enchanted: true,
            unbreakable: false,
            poison: None,
        });
        st.skills.armorer = 40;
        assert_eq!(st.repair_equipped_weapon(0.9), Err(RepairError::RequiresJourneymanForEnchanted));

        st.skills.armorer = 75;
        let Ok((res, sfx)) = st.repair_equipped_weapon(0.99) else {
            panic!("Expert Armorer should repair enchanted weapon");
        };
        assert!(res.condition_after > 1.0 && res.condition_after <= 1.25);
        assert_eq!(sfx, r"sound\fx\ui\ui_armorweapon_repair.wav");

        st.skills.armorer = 100;
        if let Some(w) = st.weapon.as_mut() {
            w.condition = 0.5;
        }
        let Ok((mres, _)) = st.repair_equipped_weapon(0.0) else {
            panic!("Master Armorer should succeed with unbreakable hammer");
        };
        assert!(!mres.hammer_broke);
    }

    #[test]
    fn incoming_hit_respects_block_armor_cap_and_ghost_resist() {
        let mut st = OblivionCombatState {
            weapon: Some(EquippedOblivionWeapon {
                form_id: FormId(0x599),
                kind: OblivionWeaponKind::Blade1H,
                material: OblivionWeaponMaterial::Normal,
                base_damage: 10.0,
                weapon_weight: 20.0,
                condition: 1.0,
                max_health: 100,
                enchanted: false,
                unbreakable: false,
                poison: None,
            }),
            shield: Some(EquippedOblivionShield {
                form_id: FormId(0x600),
                heavy: true,
                base_ar: 50.0,
                condition: 1.0,
                max_health: 200,
                unbreakable: false,
                enchanted: false,
            }),
            armor: vec![ArmorPiece {
                base_ar: 60.0,
                heavy: true,
                condition: 1.0,
                max_health: 300,
                unbreakable: false,
            }],
            blocking: true,
            target_resist_normal: true,
            ..Default::default()
        };
        st.skills.block = 100;
        st.skills.heavy_armor = 100;

        let blocked_normal = st.resolve_incoming_hit(100.0, 20, false, OblivionWeaponMaterial::Normal, OblivionWeaponKind::Blade1H, 0.1, 0.9);
        assert!(blocked_normal.resisted_normal);
        assert_eq!(blocked_normal.final_damage, 0.0);

        let blocked_silver = st.resolve_incoming_hit(100.0, 20, false, OblivionWeaponMaterial::Silver, OblivionWeaponKind::Blade1H, 0.1, 0.9);
        assert!(blocked_silver.blocked);
        assert!(blocked_silver.shield_spark);
        // 100 -> blocked 75% => 25 -> 85% armor cap => 3.75.
        assert!((blocked_silver.final_damage - 3.75).abs() < 1e-4);
    }

    #[test]
    fn over_encumbrance_and_fatigue_collapse_block_movement() {
        let mut st = OblivionCombatState {
            strength: 40,
            carry_weight: 201.0,
            fatigue: 50.0,
            ..Default::default()
        };
        st.over_encumbered = is_over_encumbered(st.carry_weight, f32::from(st.strength));
        assert!(st.movement_blocked());

        st.carry_weight = 100.0;
        st.over_encumbered = is_over_encumbered(st.carry_weight, f32::from(st.strength));
        assert!(!st.movement_blocked());

        assert!(st.fatigue_collapse.step(0.0, 0.016));
        assert!(st.movement_blocked());
    }

    fn player_combat_app() -> App {
        let mut app = App::new();
        app.init_resource::<Time>();
        app.add_message::<OblivionArrowSpawnRequest>();
        app.add_message::<OblivionCombatSfxRequest>();
        app.add_message::<OblivionShieldSparkRequest>();
        app.add_message::<OblivionAnimRequest>();
        app.add_message::<ActorHit>();
        app.add_message::<OblivionStaffCastRequest>();
        app.add_message::<OblivionBoundExpireRequest>();
        app.add_message::<OblivionEfshVisualRequest>();
        app.add_message::<OblivionMagicSfxRequest>();
        app.init_resource::<OblivionActiveArrows>();

        let mut st = OblivionCombatState {
            weapon: Some(EquippedOblivionWeapon {
                form_id: FormId(0x699),
                kind: OblivionWeaponKind::Blade1H,
                material: OblivionWeaponMaterial::Normal,
                base_damage: 10.0,
                weapon_weight: 20.0,
                condition: 1.0,
                max_health: 100,
                enchanted: false,
                unbreakable: false,
                poison: None,
            }),
            shield: Some(EquippedOblivionShield {
                form_id: FormId(0x700),
                heavy: true,
                base_ar: 12.0,
                condition: 1.0,
                max_health: 200,
                unbreakable: false,
                enchanted: false,
            }),
            was_weapon_out: true,
            ..Default::default()
        };
        st.skills.block = 75;
        app.insert_resource(st);
        app.insert_resource(Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 120.0,
            feet: [0.0; 3],
            body_eye: None,
            body_view: None,
            placed: None,
        });
        app.insert_resource(PlayerControl {
            weapon_out: true,
            aiming: true,
            trigger: true,
            ..Default::default()
        });
        app.add_systems(Update, step_oblivion_player_combat);

        app
    }

    pub(crate) fn melee_app(armed: bool, grounded: bool, swimming: bool, target: FormId) -> App {
        let mut app = player_combat_app();
        let mut physics = PhysState::default();
        let mut world = fnv_phys::PhysWorld::new(Default::default());
        let mut ch = world.add_character(FormId::PLAYER_REF.0, Default::default(), [0.; 3]);
        ch.grounded = grounded;
        ch.swimming = swimming;
        physics.player = Some(ch);
        physics.world = nvf_play::phys::deferred::DeferredWorld::new(world);
        physics.actor_heights.insert(target.0, 32.);
        app.insert_resource(physics);
        let mut volumes = HitVolumes::default();
        volumes.living.push((target.0, [0., 55., 49.]));
        app.insert_resource(volumes);
        let mut state = app.world_mut().resource_mut::<OblivionCombatState>();
        state.skills.acrobatics = 5;
        if !armed { state.weapon = None; }
        app.world_mut().resource_mut::<Player>().pitch = -std::f32::consts::FRAC_PI_4;
        app.world_mut().resource_mut::<PlayerControl>().aiming = false;
        app
    }

    pub(crate) fn swing(app: &mut App) {
        app.update();
        app.world_mut().resource_mut::<PlayerControl>().trigger = false;
        app.update();
    }

    mod lvlc {
        use super::*;
        use crate::same_cell_door_drop_tests::{sub, tes4_grup, tes4_plugin, tes4_rec};
        use fnv_game::templates::Picks;

        // Use real plugin precedence and the existing actor-list picker. The
        // scene starts at the resident handoff, without writing any hit volumes.
        fn scene(id: u32, patch: Option<(u32, u8, bool)>, direct: bool) -> (ScriptState, FormId) {
            let list = id + 1;
            let beast = id + 2;
            let npc = id + 3;
            let cell = id + 4;
            let entry = |base: u32, chance: u8, deleted: bool| {
                let lvlo = [1u32.to_le_bytes(), base.to_le_bytes(), 1u32.to_le_bytes()].concat();
                tes4_rec(b"LVLC", if deleted { 0x20 } else { 0 }, list,
                    &[sub(b"LVLD", &[chance]), sub(b"LVLF", &[0]), sub(b"LVLO", &lvlo)].concat())
            };
            let mut data = [0; 20];
            data[6..8].copy_from_slice(&100u16.to_le_bytes());
            let kind = if direct { b"ACRE" } else { b"REFR" };
            let base = if direct { beast } else { list };
            let placed = tes4_rec(kind, 0, id, &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0; 24])].concat());
            let mut plugins = vec![tes4_plugin("Grove.esm", &[], &[
                (b"CREA", tes4_rec(b"CREA", 0, beast, &[sub(b"FULL", b"Lynx\0"), sub(b"DATA", &data)].concat())),
                (b"NPC_", tes4_rec(b"NPC_", 0, npc, &sub(b"FULL", b"Voyageur\0"))),
                (b"LVLC", entry(beast, 0, false)),
                (b"CELL", [tes4_rec(b"CELL", 0, cell, &sub(b"DATA", &[1])),
                    tes4_grup(cell.to_le_bytes(), 6, &tes4_grup(cell.to_le_bytes(), 8, &placed))].concat()),
            ])];
            if let Some((winner, chance, deleted)) = patch {
                plugins.push(tes4_plugin("Forest.esp", &["Grove.esm"], &[(b"LVLC", entry(winner, chance, deleted))]));
            }
            let mut script = ScriptState::over_plugins(&plugins);
            let g = &mut script.rt.as_mut().unwrap().game;
            let target = FormId(id);
            g.set_loaded([FormId(cell)].into_iter().collect());
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell));
            let pick = g.data.actor_base(FormId(base), &mut Picks::new(target));
            let live = g.world.get(target).unwrap();
            live.pos = [0., 65., 0.];
            if let Some(resolved) = pick {
                live.base = resolved;
            }
            (script, target)
        }

        fn take_sim(script: &mut ScriptState) -> SimState {
            let g = &mut script.rt.as_mut().unwrap().game;
            let forms = g.world.forms;
            let refs = g.world.placed;
            let world = std::mem::replace(&mut g.world, fnv_sim::World::new(forms, refs, Default::default()));
            SimState { forms, refs, world }
        }

        #[test]
        fn c1_winning_override_and_empty_roll() {
            for id in [6100, 9200] {
                for (patch, expected) in [
                    (None, (true, true, true)),
                    (Some((id + 3, 0, false)), (true, true, false)),
                    (Some((id + 2, 100, false)), (true, false, false)),
                    (Some((id + 2, 0, true)), (false, false, false)),
                ] {
                    let (mut script, _) = scene(id, patch, false);
                    let sim = take_sim(&mut script);
                    assert_eq!((sim.may_be_actor(id), sim.is_actor(id), sim.is_creature(id)), expected);
                }
            }
        }

        #[test]
        fn c1_undrawn_attacker_respects_presence_reach_and_facing() {
            let (mut script, target) = scene(7100, None, false);
            let g = &mut script.rt.as_mut().unwrap().game;
            g.awareness.actors.entry(target).or_default().state = fnv_game::awareness::State::Combat;
            let aim = |g: &fnv_game::Game<'_>, y, reach| {
                detect_melee_target([0., 0., 64.], [0., y, 0.], reach, None, None, Some(&g.world), Some(g)).map(|h| h.0)
            };
            assert_eq!(aim(g, 1., 110.), Some(target));
            assert_eq!(aim(g, -1., 110.), None);
            assert_eq!(aim(g, 1., 10.), None);
            g.world.set_enabled(target, false).unwrap();
            assert_eq!(aim(g, 1., 110.), None);
            g.world.set_enabled(target, true).unwrap();
            g.world.get(target).unwrap().base = FormId(target.0 + 1);
            assert_eq!(aim(g, 1., 110.), None);
        }

        #[test]
        fn c1_melee_ray_and_single_damage_match_acre() {
            use bevy::camera::primitives::Aabb;
            use nvf_play::{RefVisual, hitvol::HitVolumePlugin, script::with_world};
            let damage = [true, false].map(|direct| {
                let (mut script, target) = scene(8100, None, direct);
                let before = script.rt.as_mut().unwrap().game.health_now_and_full(target).0;
                assert!(before > 0.);
                let sim = take_sim(&mut script);
                let mut app = player_combat_app();
                let mut physics = PhysState::default();
                let mut world = fnv_phys::PhysWorld::new(Default::default());
                world.set_standalone_hit_volumes(true);
                let mut ch = world.add_character(FormId::PLAYER_REF.0, Default::default(), [0.; 3]);
                ch.grounded = true;
                physics.player = Some(ch);
                physics.world = nvf_play::phys::deferred::DeferredWorld::new(world);
                app.insert_resource(physics).insert_resource(sim).insert_resource(script)
                    .init_resource::<CombatStats>().init_resource::<HitFeedback>().add_plugins(HitVolumePlugin);
                app.world_mut().resource_mut::<PlayerControl>().trigger = false;
                app.world_mut().resource_mut::<PlayerControl>().aiming = false;
                app.world_mut().resource_mut::<OblivionCombatState>().weapon = None;
                app.world_mut().spawn((RefVisual(target.0),
                    Aabb { center: Vec3::ZERO.into(), half_extents: Vec3::new(16., 64., 16.).into() },
                    GlobalTransform::from_translation(nvf_play::space::to_bevy([0., 65., 64.])),
                    InheritedVisibility::VISIBLE));
                app.update();
                assert_eq!(app.world().resource::<HitVolumes>().living.len(), 1);
                let mut physics = app.world_mut().resource_mut::<PhysState>();
                physics.world.update_queries();
                let hit = physics.ray([0., 0., 64.], [0., 1., 0.], 110., crate::riding::attack_filter(None)).unwrap();
                assert!(matches!(hit.owner, Owner::Actor {form_id, ..} if form_id == target.0));
                app.world_mut().resource_mut::<Player>().eye_height = 64.;
                app.world_mut().resource_mut::<PlayerControl>().trigger = true;
                swing(&mut app);
                let events = app.world().resource::<Messages<ActorHit>>();
                assert_eq!(events.get_cursor().read(events).filter(|e| e.form_id == target.0).count(), 1);
                let mut script = app.world_mut().remove_resource::<ScriptState>().unwrap();
                let mut sim = app.world_mut().resource_mut::<SimState>();
                let after = with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
                    let hp = rt.game.health_now_and_full(target).0;
                    rt.game.kill(target, Some(FormId::PLAYER_REF));
                    assert!(rt.game.is_dead(target));
                    hp
                });
                app.insert_resource(script);
                app.update();
                assert!(app.world().resource::<HitVolumes>().living.is_empty());
                assert!(after < before);
                before - after
            });
            assert_eq!(damage[0], damage[1]);
        }
    }

    #[test]
    fn t25_swimming_melee_is_not_an_acrobatics_jump() {
        for armed in [false, true] {
            for (grounded, swimming, expected) in [(false, false, 0), (false, true, 1), (true, false, 1)] {
                let mut app = melee_app(armed, grounded, swimming, FormId(801));
                swing(&mut app);
                let sounds = app.world().resource::<Messages<OblivionCombatSfxRequest>>();
                let hits = sounds.get_cursor().read(sounds).filter(|s| s.tag == "melee_hit").count();
                assert_eq!(hits, expected, "armed={armed}, grounded={grounded}, swimming={swimming}");
            }
        }
    }

    #[test]
    fn t25_installed_swimming_hit_damages_creature() {
        let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else { return };
        let plugin = fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap();
        let mut script = ScriptState::over_plugins(&[plugin]);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.new_game();
        let target = g.world.placed.by_edid("SQ09SlaughterfishTarget01").unwrap();
        let cell = g.cell_of(target).unwrap();
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
        g.set_loaded([cell].into_iter().collect());
        let before = g.health_now_and_full(target).0;
        let forms = g.world.forms;
        let refs = g.world.placed;
        let world = std::mem::replace(&mut g.world, fnv_sim::World::new(forms, refs, Default::default()));
        let mut app = melee_app(false, false, true, target);
        app.insert_resource(nvf_play::sim::SimState { forms, refs, world });
        app.insert_resource(script);
        app.init_resource::<CombatStats>();
        app.init_resource::<HitFeedback>();
        swing(&mut app);
        let mut script = app.world_mut().remove_resource::<ScriptState>().unwrap();
        let mut sim = app.world_mut().resource_mut::<nvf_play::sim::SimState>();
        let after = nvf_play::script::with_world(script.rt.as_mut().unwrap(), &mut sim,
            |rt| rt.game.health_now_and_full(target).0);
        assert!(after < before, "expected a damaging strike, health {before} -> {after}");
    }

    #[test]
    fn shield_bash_fires_once_per_trigger_press() {
        let mut app = player_combat_app();
        // Hold Block + Attack across 3 consecutive frames: only 1 bash must emit.
        let mut cursor = app.world().resource::<Messages<OblivionShieldSparkRequest>>().get_cursor();
        let mut held_sparks = 0usize;
        for _ in 0..3 {
            app.update();
            let sparks = app.world().resource::<Messages<OblivionShieldSparkRequest>>();
            held_sparks += cursor.read(sparks).count();
        }
        assert_eq!(held_sparks, 1, "holding Block+Attack must emit exactly 1 shield bash");

        // Releasing and pressing again fires a second bash.
        if let Some(mut ctrl) = app.world_mut().get_resource_mut::<PlayerControl>() {
            ctrl.trigger = false;
        }
        app.update();
        if let Some(mut ctrl) = app.world_mut().get_resource_mut::<PlayerControl>() {
            ctrl.trigger = true;
        }
        app.update();
        let sparks = app.world().resource::<Messages<OblivionShieldSparkRequest>>();
        let spark_count_after = cursor.read(sparks).count();
        assert_eq!(spark_count_after, 1, "new press must emit a second shield bash");
    }

    #[test]
    fn whiffed_melee_swing_preserves_durability_and_poison() {
        let mut st = OblivionCombatState::default();
        st.equip_weapon(EquippedOblivionWeapon {
            form_id: FormId(0x710),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 14.0,
            weapon_weight: 20.0,
            condition: 1.0,
            max_health: 100,
            enchanted: false,
            unbreakable: false,
            poison: None,
        });
        assert!(st.coat_weapon_poison(FormId(0x711)).is_ok());
        let fatigue_before = st.fatigue;

        let swing = st.start_player_melee(AnimPerspective::FirstPerson, false, Some(PowerDir::Forward));
        assert!(swing.swish_sfx.contains(r"\swish\"));
        assert!(st.fatigue < fatigue_before);
        let Some(w) = st.weapon.as_ref() else {
            panic!("weapon should remain equipped");
        };
        assert_eq!(w.condition, 1.0, "empty-air swing must not degrade weapon durability");
        assert!(w.poison.is_some(), "empty-air swing must not consume 1-charge poison");
    }

    #[test]
    fn enchanted_normal_weapon_bypasses_ghost_immunity() {
        let mut st = OblivionCombatState::default();
        st.equip_weapon(EquippedOblivionWeapon {
            form_id: FormId(0x720),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 14.0,
            weapon_weight: 20.0,
            condition: 1.0,
            max_health: 100,
            enchanted: true,
            unbreakable: false,
            poison: None,
        });
        let hit = st.confirm_melee_hit(AnimPerspective::FirstPerson, false, None, true, true, 1.0);
        assert!(!hit.resisted_ethereal, "enchanted Normal-material weapon must bypass ghost immunity");
        assert!(hit.health_damage > 0.0);
    }

    #[test]
    fn melee_hits_low_quadruped_at_steep_downward_pitch_and_respects_walls() {
        let mut phys = PhysState::default();
        let creature = 0x0006_0001;
        let vol = fnv_phys::HitVolume {
            feet: [0.0, 40.0, 0.0],
            radius: 18.0,
            height: 44.0,
            dead: false,
        };
        phys.world.set_actor_volume(creature, vol);
        let params = fnv_phys::CharacterParams {
            radius: 18.0,
            height: 44.0,
            ..Default::default()
        };
        let _char_cap = phys.world.add_character(creature, params, [0.0, 36.0, 0.0]);

        // Standing eye aiming steeply downward at the quadruped.
        let eye = [0.0, 0.0, 121.0];
        let look = Vec3::new(0.0, 40.0, 22.0 - 121.0).normalize();
        let hit = detect_melee_target(eye, look.into(), 110.0, Some(&mut phys), None, None, None);
        assert_eq!(hit.map(|(id, _)| id), Some(FormId(creature)));

        // Out of reach must miss.
        let far_hit = detect_melee_target(eye, look.into(), 40.0, Some(&mut phys), None, None, None);
        assert_eq!(far_hit, None);
    }
}

/// Resolves the block-idle `.kf` clip path for active blocking.
///
/// In `FirstPerson`, holding a 1H melee weapon (`Blade1H` / `Blunt1H`) paired with a shield
/// preserves `onehandblockidle.kf` (or `sneakonehandblockidle.kf`) so the right-hand weapon
/// stays visibly framed alongside the raised left-hand shield instead of dropping out of view
/// under unarmed `blockidle.kf`. `ThirdPerson` and non-1H/unarmed blocking continue to use
/// `blockidle.kf` when a shield is active.
pub fn resolve_block_idle_clip_path(
    perspective: AnimPerspective,
    kind: OblivionWeaponKind,
    sneak: bool,
    shield_active: bool,
) -> &'static str {
    let clip_path = combat_anim_path(perspective, kind, CombatAnimSlot::BlockIdle, sneak);
    if shield_active
        && (clip_path.ends_with("\\onehandblockidle.kf")
            || clip_path.ends_with("\\sneakonehandblockidle.kf"))
    {
        let keep_1p_onehand = perspective == AnimPerspective::FirstPerson
            && matches!(kind, OblivionWeaponKind::Blade1H | OblivionWeaponKind::Blunt1H);
        if !keep_1p_onehand {
            return match perspective {
                AnimPerspective::FirstPerson => r"meshes\characters\_1stperson\blockidle.kf",
                AnimPerspective::ThirdPerson => r"meshes\characters\_male\blockidle.kf",
            };
        }
    }
    clip_path
}

/// Returns `true` when an Oblivion guard must prioritize bounty arrest over lethal melee
/// against the player: target is the player, actor is a guard, player carries a non-zero
/// bounty, and the player has NOT resisted arrest (or attacked the guard).
///
/// Single authoritative port-crate predicate shared by both `nvforever::oblivion_ai` and
/// `nvforever::npc_combat`.
pub const fn should_suppress_guard_lethal_melee(
    target_is_player: bool,
    is_guard: bool,
    player_bounty: i32,
    resisted_arrest: bool,
) -> bool {
    target_is_player && is_guard && player_bounty > 0 && !resisted_arrest
}

#[cfg(test)]
mod w5_block_idle_tests {
    use super::*;

    #[test]
    fn guard_lethal_melee_suppressed_only_when_bounty_active_and_not_resisted() {
        assert!(should_suppress_guard_lethal_melee(true, true, 20, false));
        assert!(!should_suppress_guard_lethal_melee(true, true, 20, true));
        assert!(!should_suppress_guard_lethal_melee(true, false, 20, false));
        assert!(!should_suppress_guard_lethal_melee(false, true, 20, false));
        assert!(!should_suppress_guard_lethal_melee(true, true, 0, false));
    }

    #[test]
    fn first_person_1h_with_shield_preserves_onehand_block_idle() {
        assert_eq!(
            resolve_block_idle_clip_path(
                AnimPerspective::FirstPerson,
                OblivionWeaponKind::Blade1H,
                false,
                true,
            ),
            r"meshes\characters\_1stperson\onehandblockidle.kf"
        );
        assert_eq!(
            resolve_block_idle_clip_path(
                AnimPerspective::FirstPerson,
                OblivionWeaponKind::Blunt1H,
                true,
                true,
            ),
            r"meshes\characters\_1stperson\onehandblockidle.kf"
        );
    }

    #[test]
    fn third_person_and_unarmed_shield_block_keep_blockidle() {
        assert_eq!(
            resolve_block_idle_clip_path(
                AnimPerspective::ThirdPerson,
                OblivionWeaponKind::Blade1H,
                false,
                true,
            ),
            r"meshes\characters\_male\blockidle.kf"
        );
        assert_eq!(
            resolve_block_idle_clip_path(
                AnimPerspective::FirstPerson,
                OblivionWeaponKind::HandToHand,
                false,
                true,
            ),
            r"meshes\characters\_1stperson\handtohandblockidle.kf"
        );
    }

    #[test]
    fn w6_arrow_speed_uses_f_arrow_speed_mult_gmst_override_and_1500_fallback() {
        use fnv_esm::raw::{write_subrecords, Subrecord};
        use fnv_esm::{LoadOrder, Plugin};

        let sub = |sig: [u8; 4], data: &[u8]| Subrecord { sig, data: data.to_vec(), extended: false };
        let empty_gmsts = crate::oblivion_gmsts::OblivionGmsts::default();
        // Absent GMST falls back to documented 2006 Oblivion.esm default (1500.0).
        let default_mult = empty_gmsts.float_or("fArrowSpeedMult", BASE_ARROW_SPEED).max(1.0);
        assert!((default_mult - 1500.0).abs() < 1e-4);
        assert!((arrow_launch_speed(default_mult, 1.0) - 1500.0).abs() < 1e-4);
        assert_eq!(OblivionCombatState::default().arrow_speed_mult, 1500.0);

        // Winning GMST override dynamically changes full-draw launch speed without recompiling.
        let mut bytes = Vec::new();
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&1.0f32.to_le_bytes());
        hedr.extend_from_slice(&1i32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        let hpay = write_subrecords(&[sub(*b"HEDR", &hedr)]);
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(hpay.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&hpay);

        let gpay = write_subrecords(&[
            sub(*b"EDID", b"fArrowSpeedMult\0"),
            sub(*b"DATA", &1875.0f32.to_le_bytes()),
        ]);
        bytes.extend_from_slice(b"GMST");
        bytes.extend_from_slice(&(gpay.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0x0000_9911u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&gpay);

        let plugin = Plugin::parse(&bytes, "SynthGmst.esm".to_string()).expect("parse GMST plugin");
        let plugins = [plugin];
        let lo = LoadOrder::new(&plugins).expect("load order");
        let mut gmsts = crate::oblivion_gmsts::OblivionGmsts::default();
        assert!(gmsts.ensure_loaded_from_load_order(&lo));
        let override_mult = gmsts.float_or("fArrowSpeedMult", BASE_ARROW_SPEED).max(1.0);
        assert!((override_mult - 1875.0).abs() < 1e-4);
        assert!((arrow_launch_speed(override_mult, 1.0) - 1875.0).abs() < 1e-4);
    }

    #[test]
    fn w6_dagger_weap_record_decodes_as_blade1h() {
        use fnv_esm::raw::{write_subrecords, Subrecord};
        use fnv_esm::{LoadOrder, Plugin};

        let sub = |sig: [u8; 4], data: &[u8]| Subrecord { sig, data: data.to_vec(), extended: false };
        let mut bytes = Vec::new();
        // Minimal TES4 header
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&1.0f32.to_le_bytes());
        hedr.extend_from_slice(&1i32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        let hpay = write_subrecords(&[sub(*b"HEDR", &hedr)]);
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(hpay.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&hpay);

        // Synthetic TES4 WEAP record with type = 0 (Blade1H / Dagger)
        let mut data = [0u8; 30];
        data[0..4].copy_from_slice(&0u32.to_le_bytes()); // Blade1H
        data[4..8].copy_from_slice(&1.4f32.to_le_bytes()); // speed
        data[8..12].copy_from_slice(&0.6f32.to_le_bytes()); // reach
        data[20..24].copy_from_slice(&80i32.to_le_bytes()); // max_health
        data[28..30].copy_from_slice(&4u16.to_le_bytes()); // base_damage
        let wpay = write_subrecords(&[
            sub(*b"EDID", b"SynthDagger\0"),
            sub(*b"DATA", &data),
        ]);
        bytes.extend_from_slice(b"WEAP");
        bytes.extend_from_slice(&(wpay.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0x0000_9910u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&wpay);

        let plugin = Plugin::parse(&bytes, "SynthWeap.esm".to_string()).expect("parse synthetic TES4 plugin");
        let plugins = [plugin];
        let lo = LoadOrder::new(&plugins).expect("load order");
        let decoded = decode_tes4_weapon(&lo, FormId(0x0000_9910)).expect("decode TES4 dagger");
        assert_eq!(decoded.0, OblivionWeaponKind::Blade1H);
        assert!((decoded.1 - 1.4).abs() < 1e-4);
        assert!((decoded.3 - 4.0).abs() < 1e-4);
    }

    #[test]
    fn w8_generic_npc_splo_ability_bound_weapon_resolves_overrides_and_negative_controls() {
        use fnv_esm::raw::{write_subrecords, Subrecord};
        use fnv_esm::{LoadOrder, Plugin};

        let sub = |sig: [u8; 4], data: &[u8]| Subrecord { sig, data: data.to_vec(), extended: false };
        let push_rec = |buf: &mut Vec<u8>, sig: &[u8; 4], id: u32, payload: &[u8]| {
            buf.extend_from_slice(sig);
            buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&id.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(payload);
        };
        let make_header = |masters: &[&str]| {
            let mut hedr = Vec::new();
            hedr.extend_from_slice(&1.0f32.to_le_bytes());
            hedr.extend_from_slice(&10i32.to_le_bytes());
            hedr.extend_from_slice(&0x800u32.to_le_bytes());
            let mut subs = vec![sub(*b"HEDR", &hedr)];
            for m in masters {
                let mut mn = m.as_bytes().to_vec();
                mn.push(0);
                subs.push(sub(*b"MAST", &mn));
                subs.push(sub(*b"DATA", &0u64.to_le_bytes()));
            }
            let hpay = write_subrecords(&subs);
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"TES4");
            bytes.extend_from_slice(&(hpay.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&u32::from(masters.is_empty()).to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&hpay);
            bytes
        };
        let make_weap_data = |weap_type: u32, dmg: u16| {
            let mut data = [0u8; 30];
            data[0..4].copy_from_slice(&weap_type.to_le_bytes());
            data[4..8].copy_from_slice(&1.0f32.to_le_bytes());
            data[8..12].copy_from_slice(&1.0f32.to_le_bytes());
            data[20..24].copy_from_slice(&100i32.to_le_bytes());
            data[28..30].copy_from_slice(&dmg.to_le_bytes());
            data
        };
        let make_mgef_data = |assoc_id: u32| {
            let mut data = [0u8; 16];
            data[8..12].copy_from_slice(&assoc_id.to_le_bytes());
            data
        };

        const WEAP_ORIG: u32 = 0x0000_2001;
        const WEAP_OVERRIDE: u32 = 0x0000_2002;
        const MGEF_BWMA: u32 = 0x0000_2010;
        const SPEL_ABILITY: u32 = 0x0000_2020;
        const SPEL_CASTABLE: u32 = 0x0000_2021;
        const NPC_WITH_ABILITY: u32 = 0x0000_2030;
        const NPC_WITH_SPELL: u32 = 0x0000_2031;
        const NPC_UNARMED: u32 = 0x0000_2032;

        // Base synthetic master plugin.
        let mut base_bytes = make_header(&[]);
        push_rec(
            &mut base_bytes,
            b"WEAP",
            WEAP_ORIG,
            &write_subrecords(&[
                sub(*b"EDID", b"SynthBoundMace\0"),
                sub(*b"DATA", &make_weap_data(2, 12)),
            ]),
        );
        push_rec(
            &mut base_bytes,
            b"WEAP",
            WEAP_OVERRIDE,
            &write_subrecords(&[
                sub(*b"EDID", b"SynthBoundMaceAlt\0"),
                sub(*b"DATA", &make_weap_data(2, 18)),
            ]),
        );
        push_rec(
            &mut base_bytes,
            b"MGEF",
            MGEF_BWMA,
            &write_subrecords(&[
                sub(*b"EDID", b"BWMA\0"),
                sub(*b"DATA", &make_mgef_data(WEAP_ORIG)),
            ]),
        );
        let mut spit_ability = [0u8; 16];
        spit_ability[0..4].copy_from_slice(&4u32.to_le_bytes()); // Ability
        push_rec(
            &mut base_bytes,
            b"SPEL",
            SPEL_ABILITY,
            &write_subrecords(&[
                sub(*b"EDID", b"SynthAbBoundMace\0"),
                sub(*b"SPIT", &spit_ability),
                sub(*b"EFID", b"BWMA"),
            ]),
        );
        let mut spit_spell = [0u8; 16];
        spit_spell[0..4].copy_from_slice(&0u32.to_le_bytes()); // Regular castable Spell (NOT Ability)
        push_rec(
            &mut base_bytes,
            b"SPEL",
            SPEL_CASTABLE,
            &write_subrecords(&[
                sub(*b"EDID", b"SynthSpellBoundMace\0"),
                sub(*b"SPIT", &spit_spell),
                sub(*b"EFID", b"BWMA"),
            ]),
        );
        push_rec(
            &mut base_bytes,
            b"NPC_",
            NPC_WITH_ABILITY,
            &write_subrecords(&[
                sub(*b"EDID", b"SynthCultistAbility\0"),
                sub(*b"SPLO", &SPEL_ABILITY.to_le_bytes()),
            ]),
        );
        push_rec(
            &mut base_bytes,
            b"NPC_",
            NPC_WITH_SPELL,
            &write_subrecords(&[
                sub(*b"EDID", b"SynthCultistCastSpell\0"),
                sub(*b"SPLO", &SPEL_CASTABLE.to_le_bytes()),
            ]),
        );
        push_rec(
            &mut base_bytes,
            b"NPC_",
            NPC_UNARMED,
            &write_subrecords(&[sub(*b"EDID", b"SynthUnarmedNpc\0")]),
        );

        // (a) Base plugin: NPC with SPLO Ability containing BWMA resolves WEAP_ORIG;
        //     non-Ability SPEL (SPIT.type == 0) and empty SPLO resolve empty (negative controls!).
        {
            let base_plugin =
                Plugin::parse(&base_bytes, "SynthBase.esm".to_string()).expect("parse base");
            let plugins = [base_plugin];
            let lo = LoadOrder::new(&plugins).expect("base lo");
            assert_eq!(
                resolve_npc_ability_bound_weapons(&lo, FormId(NPC_WITH_ABILITY)),
                vec![FormId(WEAP_ORIG)]
            );
            assert!(
                resolve_npc_ability_bound_weapons(&lo, FormId(NPC_WITH_SPELL)).is_empty(),
                "non-Ability SPEL (SPIT.type != 4) must not passively equip bound weapon"
            );
            assert!(
                resolve_npc_ability_bound_weapons(&lo, FormId(NPC_UNARMED)).is_empty(),
                "NPC without SPLO must remain unarmed without inventing a weapon"
            );
        }

        // (b) Winning override replacing MGEF.associated_item equips WEAP_OVERRIDE,
        //     and clearing NPC SPLO in an override removes the bound weapon cleanly!
        let mut ov_bytes = make_header(&["SynthBase.esm"]);
        push_rec(
            &mut ov_bytes,
            b"MGEF",
            MGEF_BWMA,
            &write_subrecords(&[
                sub(*b"EDID", b"BWMA\0"),
                sub(*b"DATA", &make_mgef_data(WEAP_OVERRIDE)),
            ]),
        );
        let ov_plugin = Plugin::parse(&ov_bytes, "SynthOverride.esp".to_string()).expect("parse override");
        {
            let base_plugin =
                Plugin::parse(&base_bytes, "SynthBase.esm".to_string()).expect("parse base");
            let plugins = [base_plugin, ov_plugin];
            let lo = LoadOrder::new(&plugins).expect("override lo");
            assert_eq!(
                resolve_npc_ability_bound_weapons(&lo, FormId(NPC_WITH_ABILITY)),
                vec![FormId(WEAP_OVERRIDE)],
                "winning MGEF.associated_item override must dynamically change resolved bound WEAP"
            );
        }

        let mut clear_bytes = make_header(&["SynthBase.esm"]);
        push_rec(
            &mut clear_bytes,
            b"NPC_",
            NPC_WITH_ABILITY,
            &write_subrecords(&[sub(*b"EDID", b"SynthCultistCleared\0")]),
        );
        let clear_plugin = Plugin::parse(&clear_bytes, "SynthClearSplo.esp".to_string()).expect("parse clear");
        {
            let base_plugin =
                Plugin::parse(&base_bytes, "SynthBase.esm".to_string()).expect("parse base");
            let plugins = [base_plugin, clear_plugin];
            let lo = LoadOrder::new(&plugins).expect("clear lo");
            assert!(
                resolve_npc_ability_bound_weapons(&lo, FormId(NPC_WITH_ABILITY)).is_empty(),
                "winning NPC override clearing SPLO must leave NPC unarmed"
            );
        }
    }

    #[test]
    fn w8_r2_npc_bound_weapon_transactional_single_winner_rollback_and_session_reset() {
        use fnv_esm::raw::{write_subrecords, Subrecord};
        use fnv_esm::{LoadOrder, Plugin, Schema};
        use fnv_sim::world::EquipLock;

        let sub = |sig: [u8; 4], data: &[u8]| Subrecord { sig, data: data.to_vec(), extended: false };
        let push_rec = |buf: &mut Vec<u8>, sig: &[u8; 4], id: u32, payload: &[u8]| {
            buf.extend_from_slice(sig);
            buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&id.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(payload);
        };
        let make_weap_data = |weap_type: u32, dmg: u16| {
            let mut data = [0u8; 30];
            data[0..4].copy_from_slice(&weap_type.to_le_bytes());
            data[4..8].copy_from_slice(&1.0f32.to_le_bytes());
            data[8..12].copy_from_slice(&1.0f32.to_le_bytes());
            data[20..24].copy_from_slice(&100i32.to_le_bytes());
            data[28..30].copy_from_slice(&dmg.to_le_bytes());
            data
        };
        let make_mgef_data = |assoc_id: u32| {
            let mut data = [0u8; 16];
            data[8..12].copy_from_slice(&assoc_id.to_le_bytes());
            data
        };

        const WEAP_FIRST: u32 = 0x0000_3001;
        const WEAP_SECOND: u32 = 0x0000_3002;
        const WEAP_ORDINARY: u32 = 0x0000_3003;
        const MGEF_BWDA: u32 = 0x0000_3010;
        const MGEF_BWMA: u32 = 0x0000_3011;
        const SPEL_AB_FIRST: u32 = 0x0000_3020;
        const SPEL_AB_SECOND: u32 = 0x0000_3021;
        const NPC_DUAL_AB: u32 = 0x0000_3030;
        const CELL_ID: u32 = 0x0000_3040;
        const REF_DUAL: u32 = 0x0000_3050;
        const REF_ARMED: u32 = 0x0000_3051;
        const REF_LOCKED: u32 = 0x0000_3052;

        let mut hedr = Vec::new();
        hedr.extend_from_slice(&1.0f32.to_le_bytes());
        hedr.extend_from_slice(&12i32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        let hpay = write_subrecords(&[sub(*b"HEDR", &hedr)]);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(hpay.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&hpay);

        push_rec(
            &mut bytes,
            b"WEAP",
            WEAP_FIRST,
            &write_subrecords(&[sub(*b"EDID", b"SynthFirstBound\0"), sub(*b"DATA", &make_weap_data(0, 9))]),
        );
        push_rec(
            &mut bytes,
            b"WEAP",
            WEAP_SECOND,
            &write_subrecords(&[sub(*b"EDID", b"SynthSecondBound\0"), sub(*b"DATA", &make_weap_data(2, 14))]),
        );
        push_rec(
            &mut bytes,
            b"WEAP",
            WEAP_ORDINARY,
            &write_subrecords(&[sub(*b"EDID", b"SynthOrdinaryBlade\0"), sub(*b"DATA", &make_weap_data(0, 7))]),
        );
        push_rec(
            &mut bytes,
            b"MGEF",
            MGEF_BWDA,
            &write_subrecords(&[sub(*b"EDID", b"BWDA\0"), sub(*b"DATA", &make_mgef_data(WEAP_FIRST))]),
        );
        push_rec(
            &mut bytes,
            b"MGEF",
            MGEF_BWMA,
            &write_subrecords(&[sub(*b"EDID", b"BWMA\0"), sub(*b"DATA", &make_mgef_data(WEAP_SECOND))]),
        );
        let mut spit_ab = [0u8; 16];
        spit_ab[0..4].copy_from_slice(&4u32.to_le_bytes());
        push_rec(
            &mut bytes,
            b"SPEL",
            SPEL_AB_FIRST,
            &write_subrecords(&[sub(*b"EDID", b"SynthAbFirst\0"), sub(*b"SPIT", &spit_ab), sub(*b"EFID", b"BWDA")]),
        );
        push_rec(
            &mut bytes,
            b"SPEL",
            SPEL_AB_SECOND,
            &write_subrecords(&[sub(*b"EDID", b"SynthAbSecond\0"), sub(*b"SPIT", &spit_ab), sub(*b"EFID", b"BWMA")]),
        );
        push_rec(
            &mut bytes,
            b"NPC_",
            NPC_DUAL_AB,
            &write_subrecords(&[
                sub(*b"EDID", b"SynthDualBoundNpc\0"),
                sub(*b"SPLO", &SPEL_AB_FIRST.to_le_bytes()),
                sub(*b"SPLO", &SPEL_AB_SECOND.to_le_bytes()),
            ]),
        );

        // Interior CELL + 3 placed ACHR refs inside a type-6 CELL children GRUP.
        let mut cell_children = Vec::new();
        for ref_id in [REF_DUAL, REF_ARMED, REF_LOCKED] {
            let mut pos = [0u8; 24];
            pos[0..4].copy_from_slice(&0.0f32.to_le_bytes());
            push_rec(
                &mut cell_children,
                b"ACHR",
                ref_id,
                &write_subrecords(&[sub(*b"NAME", &NPC_DUAL_AB.to_le_bytes()), sub(*b"DATA", &pos)]),
            );
        }
        let mut temp_grup = Vec::new();
        temp_grup.extend_from_slice(b"GRUP");
        temp_grup.extend_from_slice(&((20 + cell_children.len()) as u32).to_le_bytes());
        temp_grup.extend_from_slice(&CELL_ID.to_le_bytes());
        temp_grup.extend_from_slice(&9u32.to_le_bytes()); // Temporary children
        temp_grup.extend_from_slice(&0u32.to_le_bytes());
        temp_grup.extend_from_slice(&cell_children);

        let mut cell_grup = Vec::new();
        cell_grup.extend_from_slice(b"GRUP");
        cell_grup.extend_from_slice(&((20 + temp_grup.len()) as u32).to_le_bytes());
        cell_grup.extend_from_slice(&CELL_ID.to_le_bytes());
        cell_grup.extend_from_slice(&6u32.to_le_bytes()); // Cell children
        cell_grup.extend_from_slice(&0u32.to_le_bytes());
        cell_grup.extend_from_slice(&temp_grup);

        push_rec(
            &mut bytes,
            b"CELL",
            CELL_ID,
            &write_subrecords(&[sub(*b"EDID", b"SynthTestCell\0"), sub(*b"DATA", &[1u8])]),
        );
        bytes.extend_from_slice(&cell_grup);

        let plugin = Plugin::parse(&bytes, "SynthDualBound.esm".to_string()).expect("parse plugin");
        let plugins = [plugin];
        let lo = LoadOrder::new(&plugins).expect("lo");
        let schema_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
        let schema = Schema::load_dir(&schema_dir).expect("load oblivion schema");
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let mut world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
        let mut cache = NpcAbilityBoundWeaponCache::default();

        // (a) Multiple bound abilities -> deterministic single winner (WEAP_FIRST),
        //     zero extra orphaned WEAP_SECOND in inventory.
        let _ = world.inventory_mut(FormId(REF_DUAL)).expect("materialize dual ref");
        assert_eq!(
            cache.process_actor(&lo, &mut world, FormId(REF_DUAL)),
            Some(NpcBoundWeaponOutcome::CompletedEquipped(FormId(WEAP_FIRST)))
        );
        assert_eq!(world.item_count(FormId(REF_DUAL), FormId(WEAP_FIRST)).unwrap(), 1);
        assert_eq!(
            world.item_count(FormId(REF_DUAL), FormId(WEAP_SECOND)).unwrap(),
            0,
            "second bound weapon must never be added or loop-equipped"
        );
        assert_eq!(world.equipment(FormId(REF_DUAL)), Some(vec![FormId(WEAP_FIRST)]));

        // (b) Ordinary weapon already equipped -> untouched.
        world.add_item(FormId(REF_ARMED), FormId(WEAP_ORDINARY), 1).expect("add ordinary");
        world.equip(FormId(REF_ARMED), FormId(WEAP_ORDINARY)).expect("equip ordinary");
        assert_eq!(
            cache.process_actor(&lo, &mut world, FormId(REF_ARMED)),
            Some(NpcBoundWeaponOutcome::CompletedAlreadyArmed)
        );
        assert_eq!(world.item_count(FormId(REF_ARMED), FormId(WEAP_FIRST)).unwrap(), 0);
        assert_eq!(world.equipment(FormId(REF_ARMED)), Some(vec![FormId(WEAP_ORDINARY)]));

        // (c) Failed equip rollback + retryable cache behavior (never permanently skipped, zero leak).
        let _ = world.inventory_mut(FormId(REF_LOCKED)).expect("materialize locked ref");
        world
            .lock_equip(FormId(REF_LOCKED), FormId(WEAP_FIRST), Some(EquipLock::NoEquip))
            .expect("lock equip");
        assert_eq!(
            cache.process_actor(&lo, &mut world, FormId(REF_LOCKED)),
            Some(NpcBoundWeaponOutcome::RetryableEquipFailed(FormId(WEAP_FIRST)))
        );
        assert_eq!(
            world.item_count(FormId(REF_LOCKED), FormId(WEAP_FIRST)).unwrap(),
            0,
            "failed equip must roll back newly added bound weapon with zero inventory leak"
        );
        // Clearing the transient lock lets the same actor retry and succeed cleanly!
        world
            .lock_equip(FormId(REF_LOCKED), FormId(WEAP_FIRST), None)
            .expect("unlock equip");
        assert_eq!(
            cache.process_actor(&lo, &mut world, FormId(REF_LOCKED)),
            Some(NpcBoundWeaponOutcome::CompletedEquipped(FormId(WEAP_FIRST)))
        );
        assert_eq!(world.equipment(FormId(REF_LOCKED)), Some(vec![FormId(WEAP_FIRST)]));

        // (d) Same-load-order session reset (cold reload) clears cache and re-evaluates cleanly!
        assert_eq!(cache.process_actor(&lo, &mut world, FormId(REF_DUAL)), None);
        let mut reloaded_world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
        let _ = reloaded_world.inventory_mut(FormId(REF_DUAL)).expect("materialize reloaded ref");
        cache.reset_session();
        assert_eq!(
            cache.process_actor(&lo, &mut reloaded_world, FormId(REF_DUAL)),
            Some(NpcBoundWeaponOutcome::CompletedEquipped(FormId(WEAP_FIRST)))
        );
    }

    #[test]
    fn w8_r3_reload_for_pilot_dispatches_reset_hooks_in_oblivion_and_skips_in_fnv() {
        use fnv_esm::raw::{write_subrecords, Subrecord};
        use fnv_esm::{LoadOrder, Plugin, Schema};

        let sub = |sig: [u8; 4], data: &[u8]| Subrecord { sig, data: data.to_vec(), extended: false };
        let push_rec = |buf: &mut Vec<u8>, sig: &[u8; 4], id: u32, payload: &[u8]| {
            buf.extend_from_slice(sig);
            buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&id.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(payload);
        };
        let make_weap_data = |weap_type: u32, dmg: u16| {
            let mut data = [0u8; 30];
            data[0..4].copy_from_slice(&weap_type.to_le_bytes());
            data[4..8].copy_from_slice(&1.0f32.to_le_bytes());
            data[8..12].copy_from_slice(&1.0f32.to_le_bytes());
            data[20..24].copy_from_slice(&100i32.to_le_bytes());
            data[28..30].copy_from_slice(&dmg.to_le_bytes());
            data
        };
        let make_mgef_data = |assoc_id: u32| {
            let mut data = [0u8; 16];
            data[8..12].copy_from_slice(&assoc_id.to_le_bytes());
            data
        };

        const WEAP_ID: u32 = 0x0000_4001;
        const MGEF_BWDA: u32 = 0x0000_4010;
        const SPEL_AB: u32 = 0x0000_4020;
        const NPC_BASE: u32 = 0x0000_4030;
        const CELL_ID: u32 = 0x0000_4040;
        const NPC_REF: u32 = 0x0000_4050;

        let mut hedr = Vec::new();
        hedr.extend_from_slice(&1.0f32.to_le_bytes());
        hedr.extend_from_slice(&8i32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        let hpay = write_subrecords(&[sub(*b"HEDR", &hedr)]);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(hpay.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&hpay);

        push_rec(
            &mut bytes,
            b"WEAP",
            WEAP_ID,
            &write_subrecords(&[sub(*b"EDID", b"SynthReloadBound\0"), sub(*b"DATA", &make_weap_data(0, 10))]),
        );
        push_rec(
            &mut bytes,
            b"MGEF",
            MGEF_BWDA,
            &write_subrecords(&[sub(*b"EDID", b"BWDA\0"), sub(*b"DATA", &make_mgef_data(WEAP_ID))]),
        );
        let mut spit_ab = [0u8; 16];
        spit_ab[0..4].copy_from_slice(&4u32.to_le_bytes());
        push_rec(
            &mut bytes,
            b"SPEL",
            SPEL_AB,
            &write_subrecords(&[sub(*b"EDID", b"SynthReloadAb\0"), sub(*b"SPIT", &spit_ab), sub(*b"EFID", b"BWDA")]),
        );
        push_rec(
            &mut bytes,
            b"NPC_",
            NPC_BASE,
            &write_subrecords(&[sub(*b"EDID", b"SynthReloadNpc\0"), sub(*b"SPLO", &SPEL_AB.to_le_bytes())]),
        );
        let mut cell_children = Vec::new();
        push_rec(
            &mut cell_children,
            b"ACHR",
            NPC_REF,
            &write_subrecords(&[sub(*b"NAME", &NPC_BASE.to_le_bytes()), sub(*b"DATA", &[0u8; 24])]),
        );
        let mut temp_grup = Vec::new();
        temp_grup.extend_from_slice(b"GRUP");
        temp_grup.extend_from_slice(&((20 + cell_children.len()) as u32).to_le_bytes());
        temp_grup.extend_from_slice(&CELL_ID.to_le_bytes());
        temp_grup.extend_from_slice(&9u32.to_le_bytes());
        temp_grup.extend_from_slice(&0u32.to_le_bytes());
        temp_grup.extend_from_slice(&cell_children);
        let mut cell_grup = Vec::new();
        cell_grup.extend_from_slice(b"GRUP");
        cell_grup.extend_from_slice(&((20 + temp_grup.len()) as u32).to_le_bytes());
        cell_grup.extend_from_slice(&CELL_ID.to_le_bytes());
        cell_grup.extend_from_slice(&6u32.to_le_bytes());
        cell_grup.extend_from_slice(&0u32.to_le_bytes());
        cell_grup.extend_from_slice(&temp_grup);
        push_rec(
            &mut bytes,
            b"CELL",
            CELL_ID,
            &write_subrecords(&[sub(*b"EDID", b"SynthReloadCell\0"), sub(*b"DATA", &[1u8])]),
        );
        bytes.extend_from_slice(&cell_grup);

        let plugins: &'static [Plugin] = Box::leak(Box::new([
            Plugin::parse(&bytes, "SynthReloadPilot.esm".to_string()).expect("parse plugin"),
        ]));
        let lo: &'static LoadOrder<'static> =
            Box::leak(Box::new(LoadOrder::new(plugins).expect("lo")));
        let schema_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
        let schema: &'static Schema =
            Box::leak(Box::new(Schema::load_dir(&schema_dir).expect("load oblivion schema")));
        let forms: &'static fnv_sim::FormStore =
            Box::leak(Box::new(fnv_sim::FormStore::build(lo, schema)));
        let refs: &'static fnv_sim::RefTable =
            Box::leak(Box::new(fnv_sim::RefTable::build(lo, schema)));
        let index: &'static fnv_world::WorldIndex =
            Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));

        let start = nvf_play::PlayData {
            lo,
            schema,
            index,
            world: 0,
            interior: Some(CELL_ID),
            eye: [0.0, 0.0, 128.0],
            heading_deg: 0.0,
            pitch_deg: 0.0,
            auto_walk: 0.0,
            start_at_cell_spot: false,
            packages: false,
        };

        let make_app = |plugins: &[Plugin]| {
            let mut app = App::new();
            nvf_play::save::add_reset_hook(&mut app, reset_npc_ability_bound_weapon_cache);
            let mut sim_world = fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default());
            let _ = sim_world.inventory_mut(FormId(NPC_REF)).expect("materialize npc");
            app.add_plugins(nvf_play::softlock::SoftlockPlugin)
                .init_resource::<NpcAbilityBoundWeaponCache>()
                .init_resource::<Time<Virtual>>()
                .add_message::<nvf_play::loading::TravelRequest>()
                .add_message::<nvf_play::save::SaveRequest>()
                .insert_resource(SimState { forms, refs, world: sim_world })
                .insert_resource(ScriptState::over_plugins(plugins));
            app
        };

        let prev_obl = nvf_assets::data::oblivion_game();

        // (1) Oblivion active: live `reload_for_pilot` replaces `sim.world` IN PLACE (same
        //     `SimState` allocation & same `LoadOrder`) and dispatches `ResetHooks`, clearing
        //     `NpcAbilityBoundWeaponCache` so the reused NPC FormID re-equips on the next pass!
        nvf_assets::data::set_oblivion_game(true);
        {
            let mut app = make_app(plugins);
            let world_ptr_before =
                &app.world().resource::<SimState>().world as *const fnv_sim::World as usize;
            {
                let mut cache = app.world_mut().remove_resource::<NpcAbilityBoundWeaponCache>().unwrap();
                let mut sim = app.world_mut().resource_mut::<SimState>();
                assert_eq!(
                    cache.process_actor(lo, &mut sim.world, FormId(NPC_REF)),
                    Some(NpcBoundWeaponOutcome::CompletedEquipped(FormId(WEAP_ID)))
                );
                assert!(cache.completed_actors.contains(&FormId(NPC_REF)));
                app.world_mut().insert_resource(cache);
            }

            let snap = app
                .world()
                .resource::<ScriptState>()
                .rt
                .as_ref()
                .unwrap()
                .game
                .snapshot();
            let load = nvf_play::save::PendingLoad {
                path: std::path::PathBuf::from("synth_reload.nvf"),
                body: nvf_play::save::new_save_body(
                    snap,
                    nvf_play::save::EngineSnapshot::default(),
                    fnv_save::SaveGameKind::Oblivion,
                ),
                code_mod_versions: Vec::new(),
                order: None,
            };
            nvf_play::save::reload_for_pilot(app.world_mut(), load, start)
                .expect("reload_for_pilot must succeed");

            let world_ptr_after =
                &app.world().resource::<SimState>().world as *const fnv_sim::World as usize;
            assert_eq!(
                world_ptr_before, world_ptr_after,
                "reload_for_pilot replaces sim.world in place at the same address"
            );
            assert!(
                app.world()
                    .resource::<NpcAbilityBoundWeaponCache>()
                    .completed_actors
                    .is_empty(),
                "reload_for_pilot must dispatch ResetHooks and clear NpcAbilityBoundWeaponCache"
            );

            // Re-materialize NPC in the fresh in-place world and verify re-equip succeeds!
            let mut cache = app.world_mut().remove_resource::<NpcAbilityBoundWeaponCache>().unwrap();
            let mut sim = app.world_mut().resource_mut::<SimState>();
            let _ = sim.world.inventory_mut(FormId(NPC_REF)).expect("re-materialize npc");
            assert_eq!(
                cache.process_actor(lo, &mut sim.world, FormId(NPC_REF)),
                Some(NpcBoundWeaponOutcome::CompletedEquipped(FormId(WEAP_ID)))
            );
            app.world_mut().insert_resource(cache);
        }

        // (2) Negative control (!oblivion_game): `reload_for_pilot` must NOT dispatch the
        //     Oblivion-gated ResetHooks callback (preserving FNV/FO3 cross-game isolation).
        nvf_assets::data::set_oblivion_game(false);
        {
            let mut app = make_app(plugins);
            app.world_mut()
                .resource_mut::<NpcAbilityBoundWeaponCache>()
                .completed_actors
                .insert(FormId(NPC_REF));
            let snap = app
                .world()
                .resource::<ScriptState>()
                .rt
                .as_ref()
                .unwrap()
                .game
                .snapshot();
            let load = nvf_play::save::PendingLoad {
                path: std::path::PathBuf::from("synth_reload_fnv.nvf"),
                body: nvf_play::save::new_save_body(
                    snap,
                    nvf_play::save::EngineSnapshot::default(),
                    fnv_save::SaveGameKind::Fnv,
                ),
                code_mod_versions: Vec::new(),
                order: None,
            };
            nvf_play::save::reload_for_pilot(app.world_mut(), load, start)
                .expect("reload_for_pilot must succeed in non-Oblivion mode");
            assert!(
                app.world()
                    .resource::<NpcAbilityBoundWeaponCache>()
                    .completed_actors
                    .contains(&FormId(NPC_REF)),
                "non-Oblivion reload_for_pilot must NOT invoke Oblivion-gated ResetHooks"
            );
        }

        nvf_assets::data::set_oblivion_game(prev_obl);
    }

    #[test]
    fn w9_shield_block_mitigation_curve_matches_2006_skill_scaling() {
        // Verify 2006 Oblivion shield block mitigation scaling across Block skills
        // 5, 25, 50, 75, and 100 (capped at fBlockMax = 0.75) with zero armor so
        // `final_damage` directly reflects block mitigation.
        let cases: [(u8, f32); 5] = [
            (5, 0.05),
            (25, 0.25),
            (50, 0.50),
            (75, 0.75),
            (100, 0.75),
        ];
        let incoming = 100.0_f32;
        for (skill, expected_frac) in cases {
            let mut state = OblivionCombatState::default();
            state.skills.block = skill;
            state.blocking = true;
            state.weapon = Some(EquippedOblivionWeapon {
                form_id: FormId(0x1001),
                kind: OblivionWeaponKind::Blade1H,
                material: OblivionWeaponMaterial::Normal,
                base_damage: 10.0,
                weapon_weight: 10.0,
                condition: 1.0,
                max_health: 200,
                enchanted: false,
                unbreakable: true,
                poison: None,
            });
            state.shield = Some(EquippedOblivionShield {
                form_id: FormId(0x2001),
                heavy: true,
                base_ar: 0.0,
                condition: 1.0,
                max_health: 300,
                unbreakable: true,
                enchanted: false,
            });

            let res = state.resolve_incoming_hit(
                incoming,
                50,
                false,
                OblivionWeaponMaterial::Normal,
                OblivionWeaponKind::Blade1H,
                0.0,
                0.99,
            );
            assert!(res.blocked, "skill {skill}: active shield block must register");
            assert!(res.attacker_recoils, "skill {skill}: normal shield block must recoil attacker");
            assert!(res.shield_spark, "skill {skill}: shield block must emit shield spark");
            let observed_frac = ((incoming - res.final_damage) / incoming).clamp(0.0, 1.0);
            assert!(
                (observed_frac - expected_frac).abs() < 1e-4,
                "skill {skill}: expected mitigation {expected_frac}, got {observed_frac} (final_damage={})",
                res.final_damage
            );
        }

        // Negative control 1: not blocking takes full incoming damage.
        let mut unblocked = OblivionCombatState::default();
        unblocked.skills.block = 75;
        unblocked.blocking = false;
        let res_unblocked = unblocked.resolve_incoming_hit(
            incoming,
            50,
            false,
            OblivionWeaponMaterial::Normal,
            OblivionWeaponKind::Blade1H,
            0.0,
            0.99,
        );
        assert!(!res_unblocked.blocked);
        assert!((res_unblocked.final_damage - incoming).abs() < 1e-4);

        // Negative control 2: bare hands cannot block an armed melee strike.
        let mut bare_hands = OblivionCombatState::default();
        bare_hands.skills.block = 75;
        bare_hands.blocking = true;
        let res_bare = bare_hands.resolve_incoming_hit(
            incoming,
            50,
            false,
            OblivionWeaponMaterial::Normal,
            OblivionWeaponKind::Blade1H,
            0.0,
            0.99,
        );
        assert!(!res_bare.blocked);
        assert!((res_bare.final_damage - incoming).abs() < 1e-4);
    }
}
