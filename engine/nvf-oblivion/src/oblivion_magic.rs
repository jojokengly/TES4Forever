//! Native Oblivion (TES4) magic, alchemy, enchanting, summon, and bound-gear runtime plugin.
//!
//! Strictly gated on [`nvf_assets::data::oblivion_game`]. When running Fallout:
//! New Vegas or TTW, every system in this plugin is idle and mutates nothing.
//!
//! Asset provenance (all verified in `obl-w7-asset-manifest.md`):
//! - Every `.kf` spellcasting clip path comes from
//!   [`fnv_combat::oblivion::spell_cast_anim_path`] (`castself.kf`, `casttouch.kf`,
//!   `casttarget.kf`, and `onehandcast*.kf` for `_1stperson` and `_male`).
//! - Every spell projectile and impact references real `MGEF.MODL` NIFs under
//!   `meshes\magiceffects\*.nif` (zero synthetic mesh primitives).
//! - Every `EFSH` visual request carries real DDS fill/edge textures and colors
//!   from `OblivionMagicData::effect_shaders`.
//! - Every Conjuration summon references a real `CREA`, `NPC_`, or `LVLC`-resolved
//!   record and scans the creature's VFS folder for `.kf` clips when `KFFZ` is empty.
//! - Every Bound weapon/armor equips a real Daedric `WEAP`/`ARMO` NIF and
//!   auto-unequips/vanishes cleanly on expiry.
//! - Every SFX request emits an exact `sound\fx\...` `.wav` path (`sound\fx\spl\*.wav`,
//!   `sound\fx\itm\itm_potion_down.wav`, `sound\fx\spl\spl_poison_cast.wav`).

use std::collections::{BTreeMap, HashMap};

use bevy::prelude::*;
use fnv_combat::oblivion::{
    difficulty_damage_mult_with_gmst, spell_cast_anim_path, AnimPerspective, DamageSourceKind,
    F_DIFFICULTY_DAMAGE_MULT, SpellCastRange,
};
use fnv_game::oblivion_magic::{
    apply_feather_capped, armor_spell_effectiveness, capture_soul, cast_spell, cast_staff,
    execute_effect, recharge_weapon_with_gem, resolve_delivery, spell_dominant_school_and_base_cost,
    use_varla_stone, use_welkynd_stone, ActiveBoundItem, ActiveEffectRevert,
    ActiveEffectSourceKind, BirthsignKind, BoundSlot, CastDelivery, CastError, CastOutcome,
    DrinkPotionOutcome, EffectActorSnapshot, EffectExecOutcome, EffectItemDef, EffectShaderDef,
    EnchantmentDef, EnchantmentType, IncomingEffectOutcome, InventorySoulGem, MagicAiEvent,
    MagicSchool, OblivionMagicData, OblivionMagicEffectDef, OblivionMagicState, PlayableRace,
    PoisonHitOutcome, PotionDef, PotionError, RechargeOutcome, ResistKind, SoulLevel,
    SoulTrapResult, SpellDef, SpellType, SummonTargetKind, POISON_APPLY_SOUND_VFS,
    POTION_DRINK_SOUND_VFS,
};
use fnv_game::oblivion_rpg::OblivionCharacterState;
use fnv_phys::Owner;
use fnv_sim::FormId;

use nvf_play::combat::{apply_hit, ActorHit, CombatStats, HitFeedback};
use nvf_play::control::{PlayerControl, Pov};
use nvf_play::hitvol::HitVolumes;
use nvf_play::activate::HudMessage;
use nvf_play::phys::PhysState;
use nvf_play::script::ScriptState;
use nvf_play::sim::SimState;
use nvf_play::{PlaySet, PlayState, PlayWorld};

/// Maximum lifetime (seconds) for an unresolved in-flight spell projectile.
/// `[design]`
pub const MAX_PROJECTILE_LIFETIME_SECS: f32 = 10.0;

/// Verified flat `sound\fx\spl\` cast fallback paths when a record omits `SOUN`.
/// `[observed: Oblivion - Sounds.bsa / obl-w7-asset-manifest.md]`
pub const fn school_cast_sfx(school: MagicSchool) -> &'static str {
    match school {
        MagicSchool::Alteration => r"sound\fx\spl\spl_alteration_cast.wav",
        MagicSchool::Conjuration => r"sound\fx\spl\spl_conjuration_cast.wav",
        MagicSchool::Destruction => r"sound\fx\spl\spl_destruction_cast.wav",
        MagicSchool::Illusion => r"sound\fx\spl\spl_illusion_cast.wav",
        MagicSchool::Mysticism => r"sound\fx\spl\spl_mysticism_cast.wav",
        MagicSchool::Restoration => r"sound\fx\spl\spl_restoration_cast.wav",
    }
}

/// Verified flat `sound\fx\spl\` bolt/travel fallback paths when a record omits `SOUN`.
/// `[observed: Oblivion - Sounds.bsa / obl-w7-asset-manifest.md]`
pub const fn school_bolt_sfx(school: MagicSchool) -> &'static str {
    match school {
        MagicSchool::Alteration => r"sound\fx\spl\spl_alteration_travel_lp.wav",
        MagicSchool::Conjuration => r"sound\fx\spl\spl_conjuration_travel_lp.wav",
        MagicSchool::Destruction => r"sound\fx\spl\spl_destruction_travel_lp.wav",
        MagicSchool::Illusion => r"sound\fx\spl\spl_illusion_travel_lp.wav",
        MagicSchool::Mysticism => r"sound\fx\spl\spl_mysticism_travel_lp.wav",
        MagicSchool::Restoration => r"sound\fx\spl\spl_restoration_travel_lp.wav",
    }
}

/// Verified flat `sound\fx\spl\` hit fallback paths when a record omits `SOUN`.
/// `[observed: Oblivion - Sounds.bsa / obl-w7-asset-manifest.md]`
pub const fn school_hit_sfx(school: MagicSchool) -> &'static str {
    match school {
        MagicSchool::Alteration => r"sound\fx\spl\spl_alteration_hit.wav",
        MagicSchool::Conjuration => r"sound\fx\spl\spl_conjuration_hit.wav",
        MagicSchool::Destruction => r"sound\fx\spl\spl_destruction_hit.wav",
        MagicSchool::Illusion => r"sound\fx\spl\spl_illusion_hit.wav",
        MagicSchool::Mysticism => r"sound\fx\spl\spl_mysticism_hit.wav",
        MagicSchool::Restoration => r"sound\fx\spl\spl_restoration_hit.wav",
    }
}

/// Verified flat `sound\fx\spl\fail\` fail fallback paths.
/// `[observed: Oblivion - Sounds.bsa / obl-w7-asset-manifest.md]`
pub const fn school_fail_sfx(school: MagicSchool) -> &'static str {
    match school {
        MagicSchool::Alteration => r"sound\fx\spl\fail\spl_alteration_fail.wav",
        MagicSchool::Conjuration => r"sound\fx\spl\fail\spl_conjuration_fail.wav",
        MagicSchool::Destruction => r"sound\fx\spl\fail\spl_destruction_fail.wav",
        MagicSchool::Illusion => r"sound\fx\spl\fail\spl_illusion_fail.wav",
        MagicSchool::Mysticism => r"sound\fx\spl\fail\spl_mysticism_fail.wav",
        MagicSchool::Restoration => r"sound\fx\spl\fail\spl_restoration_fail.wav",
    }
}

/// Verified `meshes\magiceffects\*.nif` fallback paths when a record omits `MODL`.
/// `[observed: Oblivion - Meshes.bsa / obl-w7-asset-manifest.md]`
pub const fn school_effect_nif(school: MagicSchool) -> &'static str {
    match school {
        MagicSchool::Alteration => r"meshes\magiceffects\alteration.nif",
        MagicSchool::Conjuration => r"meshes\magiceffects\conjuration.nif",
        MagicSchool::Destruction => r"meshes\magiceffects\destruction.nif",
        MagicSchool::Illusion => r"meshes\magiceffects\illusion.nif",
        MagicSchool::Mysticism => r"meshes\magiceffects\mysticism.nif",
        MagicSchool::Restoration => r"meshes\magiceffects\restoration.nif",
    }
}

/// Verified poison hit and fail SFX paths `[observed: Oblivion - Sounds.bsa / obl-w7-asset-manifest.md]`.
pub const POISON_HIT_SOUND_VFS: &str = r"sound\fx\spl\spl_poison_hit.wav";
pub const POISON_FAIL_SOUND_VFS: &str = r"sound\fx\spl\fail\spl_poison_fail.wav";
pub const SPELL_EQUIP_SOUND_VFS: &str = r"sound\fx\spl\spl_equip.wav";

/// Maps `CastDelivery` to the matching `fnv_combat::oblivion::SpellCastRange`.
pub const fn cast_range_for_delivery(delivery: CastDelivery) -> SpellCastRange {
    match delivery {
        CastDelivery::OnSelf => SpellCastRange::SelfCast,
        CastDelivery::OnTouch => SpellCastRange::Touch,
        CastDelivery::OnTarget => SpellCastRange::Target,
    }
}

/// Extracts the parent lowercase VFS folder (with trailing `\`) for a model path.
pub fn vfs_parent_folder(model_path: &str) -> String {
    let norm = model_path.replace('/', "\\").to_ascii_lowercase();
    let trimmed = norm.trim_start_matches('\\');
    match trimmed.rfind('\\') {
        Some(idx) => trimmed[..=idx].to_owned(),
        None => String::new(),
    }
}

/// Scans a creature's VFS folder for `.kf` animation clips (used when `KFFZ` is empty,
/// as on 28 of 33 Oblivion summon `CREA` records).
pub fn scan_creature_kf_clips(vfs: &fnv_vfs::Vfs, anim_folder: &str) -> Vec<String> {
    let folder = anim_folder.replace('/', "\\").to_ascii_lowercase();
    let prefix = if folder.ends_with('\\') {
        folder
    } else if folder.is_empty() {
        return Vec::new();
    } else {
        format!("{folder}\\")
    };
    let mut clips = vfs.paths(|p| {
        let lower = p.replace('/', "\\").to_ascii_lowercase();
        lower.starts_with(&prefix) && lower.ends_with(".kf")
    });
    clips.sort();
    clips
}

/// Resolves the animation folder for a summon target (`_male` for `NPC_` summons,
/// parent directory of `model_path` for `CREA` / resolved `LVLC`).
pub fn resolve_summon_anim_folder(kind: SummonTargetKind, model_path: &str) -> String {
    match kind {
        SummonTargetKind::Npc => format!("{}\\", AnimPerspective::ThirdPerson.folder()),
        SummonTargetKind::Creature | SummonTargetKind::LeveledCreature => {
            vfs_parent_folder(model_path)
        }
    }
}

// ---- Engine Message Queues (Zero Synthetic Primitives) -----------------------

static NEXT_OBLIVION_CAST_ID: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

/// Allocates a strictly monotonic, non-zero cast correlation ID for Oblivion spell/staff casts.
pub fn next_oblivion_cast_id() -> u64 {
    NEXT_OBLIVION_CAST_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Triggers a real Oblivion casting `.kf` clip and casting SFX (`sound\fx\spl\`).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionSpellCastRequest {
    pub cast_id: u64,
    pub caster: FormId,
    pub spell_id: FormId,
    pub school: MagicSchool,
    pub delivery: CastDelivery,
    pub perspective: AnimPerspective,
    pub clip_path: &'static str,
    pub cast_sound_path: String,
    pub magicka_cost: f32,
    /// Optional world-space cast origin for NPC casters (`None` uses the player's eye).
    pub origin: Option<[f32; 3]>,
}

/// Requests spawning a real `MGEF.MODL` projectile NIF from `meshes\magiceffects\`.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionMagicProjectileSpawn {
    pub cast_id: u64,
    pub projectile_id: u64,
    pub caster: FormId,
    pub spell_id: FormId,
    pub effect_sig: [u8; 4],
    pub school: MagicSchool,
    pub delivery: CastDelivery,
    /// Verified `MGEF.MODL` NIF path (never a synthetic mesh primitive).
    pub nif_path: String,
    pub origin: [f32; 3],
    pub velocity: [f32; 3],
    pub area_radius: f32,
    pub bolt_sound_path: String,
    pub light_id: FormId,
}

/// Emitted alongside [`OblivionMagicImpactEvent`] when an in-flight projectile lands,
/// carrying its monotonic `projectile_id` so telemetry correlates overlapping casts of
/// the same spell cleanly without conflating flight timestamps.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionMagicProjectileImpact {
    pub projectile_id: u64,
    pub spell_id: FormId,
    pub target: FormId,
    pub effect_sig: [u8; 4],
}

/// Emitted when an `OnSelf`, `OnTouch`, or `OnTarget` magic effect lands on a target.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionMagicImpactEvent {
    pub cast_id: u64,
    pub caster: FormId,
    pub target: FormId,
    pub spell_id: FormId,
    pub position: [f32; 3],
    pub effect_sig: [u8; 4],
    pub school: MagicSchool,
    /// Verified hit/area `MGEF.MODL` NIF path (`meshes\magiceffects\*.nif`).
    pub nif_path: String,
    pub efsh: Option<EffectShaderDef>,
    pub hit_sound_path: String,
    pub area_sound_path: String,
    pub outcome: EffectExecOutcome,
}

/// Usage slot for an `EFSH` shader visual effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EfshUsage {
    Cast,
    Hit,
    Shield,
    EnchantedWeapon,
}

/// Requests rendering a real `EFSH` shader using verified DDS fill/edge textures.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionEfshVisualRequest {
    pub target: FormId,
    pub shader_id: FormId,
    pub usage: EfshUsage,
    pub fill_texture: String,
    pub edge_texture: String,
    pub fill_color: [u8; 4],
    pub edge_color: [u8; 4],
    pub duration_secs: f32,
}

/// Requests spawning a real animated `CREA`/`NPC_`/`LVLC` summon allied to `caster`.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionSummonSpawnRequest {
    pub cast_id: u64,
    pub caster: FormId,
    pub source_spell: FormId,
    pub target_kind: SummonTargetKind,
    pub target_form_id: FormId,
    pub target_edid: String,
    pub nif_path: String,
    pub anim_folder: String,
    /// Populated by scanning `anim_folder` in the VFS when `KFFZ` is empty.
    pub kf_clips: Vec<String>,
    pub allied_to_caster: bool,
    pub duration_secs: f32,
}

/// Confirmed post-spawn notification emitted ONLY AFTER a Conjuration summon entity has
/// actually been spawned in the world, carrying its real observed game-space world position.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionSummonSpawned {
    pub cast_id: u64,
    pub caster: FormId,
    pub spell_id: FormId,
    pub creature_id: FormId,
    pub summon_ref: Option<FormId>,
    /// Observed world position of the spawned summon entity in native game units.
    pub spawn_pos: Vec3,
}

/// Requests despawning an expired or replaced Conjuration summon.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionSummonDespawnRequest {
    pub caster: FormId,
    pub source_spell: FormId,
    pub target_kind: SummonTargetKind,
    pub target_form_id: FormId,
    pub replaced_by_recast: bool,
}

/// Requests equipping a real Daedric `WEAP`/`ARMO` NIF for a Bound spell.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionBoundEquipRequest {
    pub caster: FormId,
    pub source_spell: FormId,
    pub slot: BoundSlot,
    pub item_form_id: FormId,
    pub item_edid: String,
    pub nif_paths: Vec<String>,
    pub duration_secs: f32,
}

/// Requests auto-unequipping and vanishing an expired Bound weapon/armor piece.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionBoundExpireRequest {
    pub caster: FormId,
    pub source_spell: FormId,
    pub slot: BoundSlot,
    pub item_form_id: FormId,
}

/// Logical category of an Oblivion magic audio request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MagicSfxKind {
    Cast,
    Bolt,
    Hit,
    Area,
    PotionDrink,
    PoisonApply,
    PoisonHit,
    Equip,
    Fail,
}

/// Requests playing an exact `sound\fx\...` `.wav` path.
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionMagicSfxRequest {
    pub kind: MagicSfxKind,
    pub path: String,
    pub at: Option<[f32; 3]>,
}

pub(crate) mod drink;

/// Request to drink a potion (`ALCH`) through the 4-potion cap runtime (`M5`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionPotionDrinkRequest {
    pub potion_id: FormId,
}

/// Request to coat the equipped weapon with a 1-charge poison (`ALCH`) (`M5`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionPoisonApplyRequest {
    pub poison_id: FormId,
}

/// Request to recharge the equipped enchanted weapon with a filled soul gem (`M5`).
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionWeaponRechargeRequest {
    pub gem_index: usize,
}

/// Request to fire an equipped enchanted Staff (`C6` + `M5`).
#[derive(Message, Debug, Clone, PartialEq)]
pub struct OblivionStaffCastRequest {
    pub origin: [f32; 3],
    pub look_dir: [f32; 3],
    pub perspective: AnimPerspective,
}

/// Persistent custom player-created Spell FormID base (outside `0xFE00_0000` light-plugin sentinel space).
pub const CUSTOM_SPELL_ID_BASE: u32 = 0xFD00_0001;
/// Persistent custom player-created Enchantment FormID base (outside `0xFE00_0000` light-plugin sentinel space).
pub const CUSTOM_ENCHANT_ID_BASE: u32 = 0xFD80_0001;
/// Current schema version for serialized custom Spellmaking/Enchanting definition tables.
pub const CUSTOM_DEFS_VERSION: u32 = 1;

/// Returns `true` when `id` belongs to the persistent custom Spell/Enchantment ID range (`0xFD00_0000..=0xFDFF_FFFF`).
#[inline]
pub const fn is_custom_magic_id(id: u32) -> bool {
    (id & 0xFF00_0000) == 0xFD00_0000
}

/// Active per-second Damage-over-Time effect ticking on a live NPC/creature target (`B55`).
/// Poison DoTs carry `caster: None` and `is_poison: true` so poison kills remain
/// difficulty-exempt (`1.0x`) and never incur murder bounty per `GAP-03` & `GAP-04`.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveTargetDot {
    pub target: FormId,
    pub caster: Option<FormId>,
    pub weapon: Option<FormId>,
    pub hit_pos: [f32; 3],
    pub hp_per_sec: f32,
    pub remaining_secs: f32,
    pub is_poison: bool,
}

/// One frame's drained DoT damage tick emitted by [`OblivionMagicActorEffects::drain_dot_ticks`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetDotTick {
    pub target: FormId,
    pub caster: Option<FormId>,
    pub weapon: Option<FormId>,
    pub hit_pos: [f32; 3],
    pub damage: f32,
    pub is_poison: bool,
}

/// One active Resist Normal Weapons (`RSNW`) magic effect contribution on an NPC/creature
/// target with its own independent remaining duration and source spell.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActiveRsnwEffect {
    pub source_spell: FormId,
    pub magnitude: f32,
    pub remaining_secs: f32,
}

/// One active Frenzy (`FRNZ`) magic effect contribution on an NPC/creature target with
/// its own independent remaining duration and source spell (`B105`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ActiveFrenzyEffect {
    pub source_spell: FormId,
    pub remaining_secs: f32,
}

/// Persisted passive `SPEL` Abilities resolved for one actor reference together with the
/// `(base_form_id, resolved_level, source_fingerprint)` metadata under which the leveled
/// roll occurred. Re-evaluates automatically whenever `SetLevel`, player level-up scaling,
/// a winning base override, or a winning `SPLO`/`LVSP` override changes any of those fields,
/// while preserving the exact granted set across repeated hits and save/reload when unchanged.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ResolvedActorAbilities {
    pub base_form_id: FormId,
    pub resolved_level: u16,
    #[serde(default)]
    pub source_fingerprint: u64,
    pub abilities: Vec<FormId>,
}

/// Live per-actor magic effect state tracked for NPCs & creatures (`M3`: Soul Trap,
/// Paralyze, Illusion mind-control, Reanimate, Disintegrate, drained resources/stats,
/// and multi-second poison/spell DoTs `B55`).
#[derive(Resource, Debug, Default, Clone)]
pub struct OblivionMagicActorEffects {
    /// Active Soul Trap timers on actors (`FormId -> remaining secs`).
    pub soul_trapped: HashMap<FormId, f32>,
    /// Active Paralyze timers on actors (`FormId -> remaining secs`).
    pub paralyzed: HashMap<FormId, f32>,
    /// Active Illusion / Turn Undead AI effect events (`FormId -> (MagicAiEvent, remaining secs)`).
    pub ai_effects: HashMap<FormId, (MagicAiEvent, f32)>,
    /// The recipient of each charmed actor's extra disposition. The clock
    /// and magnitude stay in the same AI slot used by spells and scrolls.
    pub charm_casters: BTreeMap<FormId, FormId>,
    /// Active multi-second poison / spell Damage-over-Time ticks on NPC/creature targets (`B55`).
    pub active_dots: Vec<ActiveTargetDot>,
    /// Remaining duration for target resource/attribute/skill delta maps (`FormId -> remaining secs`).
    pub target_resource_timers: HashMap<FormId, f32>,
    /// Cumulative drained/damaged Magicka offsets per NPC/creature target.
    pub target_magicka_delta: HashMap<FormId, f32>,
    /// Cumulative drained/damaged Fatigue offsets per NPC/creature target.
    pub target_fatigue_delta: HashMap<FormId, f32>,
    /// Active attribute modifier deltas per NPC/creature target (`av_code -> delta`).
    pub target_attribute_deltas: HashMap<FormId, BTreeMap<u16, f32>>,
    /// Active skill modifier deltas per NPC/creature target (`av_code -> delta`).
    pub target_skill_deltas: HashMap<FormId, BTreeMap<u16, f32>>,
    /// Active Resist Normal Weapons (`RSNW`) effect contributions per target actor,
    /// each tracked with its own independent source spell and remaining duration.
    pub target_resist_normal_weapons: HashMap<FormId, Vec<ActiveRsnwEffect>>,
    /// Active Frenzy (`FRNZ`) effect contributions per target actor, each tracked with
    /// its own independent source spell and remaining duration (`B105`).
    pub active_frenzies: HashMap<FormId, Vec<ActiveFrenzyEffect>>,
    /// Persisted passive `SPEL` Abilities resolved per actor reference (`FormId -> ResolvedActorAbilities`),
    /// including rolled `LVSP` leveled spell grants and `(base_form_id, resolved_level)` cache
    /// validity metadata so passive resistance stays consistent across hits/reloads yet
    /// refreshes whenever `SetLevel`, player level scaling, or base identity changes.
    pub target_resolved_abilities: HashMap<FormId, ResolvedActorAbilities>,
    /// Pending Reanimate corpse targets (`FormId -> max_level`).
    pub pending_reanimates: Vec<(FormId, u32)>,
    /// Pending OBScript `SEFF` script-effect dispatches `(source, effect_index, caster, target)`.
    /// Populated only when immediate `ScriptState` dispatch was unavailable so
    /// `ScriptEffectStart`/`Update`/`Finish` and `OnMagicEffectHit` fire once per slot.
    pub pending_script_effects: Vec<(FormId, usize, Option<FormId>, FormId)>,
}

impl OblivionMagicActorEffects {
    /// Refreshes the expiry timer for a target's resource/attribute/skill deltas.
    pub fn touch_target_resource_timer(&mut self, target: FormId, duration_secs: f32) {
        let dur = duration_secs.max(1.0);
        let entry = self.target_resource_timers.entry(target).or_insert(0.0);
        *entry = entry.max(dur);
    }

    /// Adds or refreshes an independent active `RSNW` (Resist Normal Weapons) effect on
    /// `target`. Recasting from the same `source_spell` refreshes that entry in place
    /// instead of stacking infinitely; distinct source spells expire independently.
    pub fn add_resist_normal_weapons(
        &mut self,
        target: FormId,
        source_spell: FormId,
        magnitude: f32,
        duration_secs: f32,
    ) {
        if !magnitude.is_finite() || magnitude <= 0.0 || !duration_secs.is_finite() {
            return;
        }
        let dur = duration_secs.max(1.0);
        let list = self.target_resist_normal_weapons.entry(target).or_default();
        if let Some(existing) = list.iter_mut().find(|e| e.source_spell == source_spell) {
            existing.magnitude = magnitude;
            existing.remaining_secs = dur;
        } else {
            list.push(ActiveRsnwEffect {
                source_spell,
                magnitude,
                remaining_secs: dur,
            });
        }
    }

    /// Dispels active `RSNW` effects on `target` (`max_magnitude == None` clears all;
    /// `Some(power)` removes effects whose magnitude is `<= power` or all if `power >= 100`).
    pub fn dispel_resist_normal_weapons(&mut self, target: FormId, max_magnitude: Option<f32>) {
        match max_magnitude {
            None => {
                self.target_resist_normal_weapons.remove(&target);
            }
            Some(power) if power.is_finite() && power > 0.0 => {
                if let Some(list) = self.target_resist_normal_weapons.get_mut(&target) {
                    list.retain(|e| power < 100.0 && e.magnitude > power);
                    if list.is_empty() {
                        self.target_resist_normal_weapons.remove(&target);
                    }
                }
            }
            Some(_) => {}
        }
    }

    /// Sums all currently active `RSNW` effect magnitudes on `target`, clamped to `0..=100`.
    pub fn resist_normal_weapons_pct(&self, target: FormId) -> f32 {
        let Some(list) = self.target_resist_normal_weapons.get(&target) else {
            return 0.0;
        };
        list.iter()
            .filter(|e| e.remaining_secs > 0.0 && e.magnitude.is_finite() && e.magnitude > 0.0)
            .map(|e| e.magnitude)
            .sum::<f32>()
            .clamp(0.0, 100.0)
    }

    /// Adds or refreshes an active Frenzy (`FRNZ`) source on `target` (`B105`).
    pub fn add_frenzy_source(&mut self, target: FormId, source_spell: FormId, duration_secs: f32) {
        if !duration_secs.is_finite() || duration_secs <= 0.0 {
            return;
        }
        let list = self.active_frenzies.entry(target).or_default();
        if let Some(existing) = list.iter_mut().find(|e| e.source_spell == source_spell) {
            existing.remaining_secs = existing.remaining_secs.max(duration_secs);
        } else {
            list.push(ActiveFrenzyEffect {
                source_spell,
                remaining_secs: duration_secs,
            });
        }
    }

    /// Dispels all active Frenzy (`FRNZ`) sources on `target` (`B105`).
    pub fn dispel_frenzies(&mut self, target: FormId) {
        self.active_frenzies.remove(&target);
        if matches!(
            self.ai_effects.get(&target),
            Some((MagicAiEvent::Frenzy { .. }, _))
        ) {
            self.ai_effects.remove(&target);
        }
    }

    /// Number of currently active Frenzy (`FRNZ`) sources on `target` (`B105`).
    pub fn active_frenzy_count(&self, target: FormId) -> usize {
        self.active_frenzies
            .get(&target)
            .map_or(0, |list| {
                list.iter()
                    .filter(|e| e.remaining_secs.is_finite() && e.remaining_secs > 0.0)
                    .count()
            })
    }

    /// Whether `target` is actively frenzied via an independent `active_frenzies` entry
    /// or a legacy single-slot `ai_effects` `MagicAiEvent::Frenzy` entry (`B105`).
    pub fn is_actor_frenzied(&self, target: FormId) -> bool {
        self.active_frenzy_count(target) > 0
            || matches!(
                self.ai_effects.get(&target),
                Some((MagicAiEvent::Frenzy { .. }, rem)) if rem.is_finite() && *rem > 0.0
            )
    }

    /// Schedules a multi-second Damage-over-Time effect on `dot.target` (`B55`).
    pub fn queue_dot(&mut self, dot: ActiveTargetDot) {
        if dot.hp_per_sec.is_finite()
            && dot.hp_per_sec > 0.0
            && dot.remaining_secs.is_finite()
            && dot.remaining_secs > 1e-4
        {
            self.active_dots.push(dot);
        }
    }

    /// Advances all active NPC/creature DoT timers by `dt_secs` and returns each
    /// damage slice to deliver this frame, removing finished DoTs cleanly (`B55`).
    pub fn drain_dot_ticks(&mut self, dt_secs: f32) -> Vec<TargetDotTick> {
        if dt_secs <= 0.0 || !dt_secs.is_finite() || self.active_dots.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(self.active_dots.len());
        self.active_dots.retain_mut(|dot| {
            let step = dt_secs.min(dot.remaining_secs.max(0.0));
            dot.remaining_secs -= step;
            let dmg = dot.hp_per_sec * step;
            if dmg > 0.0 && dmg.is_finite() {
                out.push(TargetDotTick {
                    target: dot.target,
                    caster: dot.caster,
                    weapon: dot.weapon,
                    hit_pos: dot.hit_pos,
                    damage: dmg,
                    is_poison: dot.is_poison,
                });
            }
            dot.remaining_secs > 1e-4
        });
        out
    }

    pub fn tick(&mut self, dt_secs: f32) {
        if dt_secs <= 0.0 || !dt_secs.is_finite() {
            return;
        }
        self.soul_trapped.retain(|_, rem| {
            *rem -= dt_secs;
            *rem > 0.0
        });
        self.paralyzed.retain(|_, rem| {
            *rem -= dt_secs;
            *rem > 0.0
        });
        self.ai_effects.retain(|_, (_, rem)| {
            *rem -= dt_secs;
            *rem > 0.0
        });
        self.charm_casters.retain(|id, _| matches!(
            self.ai_effects.get(id), Some((MagicAiEvent::Charm { .. }, _))
        ));
        self.active_frenzies.retain(|_, effects| {
            effects.retain_mut(|e| {
                e.remaining_secs -= dt_secs;
                e.remaining_secs > 0.0
            });
            !effects.is_empty()
        });
        let mut expired_targets = Vec::new();
        self.target_resource_timers.retain(|&fid, rem| {
            *rem -= dt_secs;
            if *rem <= 0.0 {
                expired_targets.push(fid);
                false
            } else {
                true
            }
        });
        for fid in expired_targets {
            self.target_magicka_delta.remove(&fid);
            self.target_fatigue_delta.remove(&fid);
            self.target_attribute_deltas.remove(&fid);
            self.target_skill_deltas.remove(&fid);
        }
        // Clean up any orphaned delta entries that never had a timer registered.
        let active_timers = &self.target_resource_timers;
        self.target_magicka_delta.retain(|fid, _| active_timers.contains_key(fid));
        self.target_fatigue_delta.retain(|fid, _| active_timers.contains_key(fid));
        self.target_attribute_deltas.retain(|fid, _| active_timers.contains_key(fid));
        self.target_skill_deltas.retain(|fid, _| active_timers.contains_key(fid));
        // Tick each active RSNW contribution independently of target_resource_timers.
        self.target_resist_normal_weapons.retain(|_, effects| {
            effects.retain_mut(|e| {
                e.remaining_secs -= dt_secs;
                e.remaining_secs > 0.0 && e.magnitude.is_finite() && e.magnitude > 0.0
            });
            !effects.is_empty()
        });
    }

    pub fn is_soul_trapped(&self, target: FormId) -> bool {
        self.soul_trapped.get(&target).copied().unwrap_or(0.0) > 0.0
    }

    pub fn is_paralyzed(&self, target: FormId) -> bool {
        self.paralyzed.get(&target).copied().unwrap_or(0.0) > 0.0
    }
}

// ---- Runtime Tracking Structs ------------------------------------------------

/// Live in-flight real `MGEF.MODL` spell projectile.
#[derive(Debug, Clone, PartialEq)]
pub struct OblivionProjectile {
    pub cast_id: u64,
    pub id: u64,
    pub caster: FormId,
    pub spell_id: FormId,
    pub source_kind: ActiveEffectSourceKind,
    pub effect: EffectItemDef,
    /// Slot index within the owning `SPEL` / `ENCH` effect list for indexed `SCIT`
    /// script-effect dispatch (`B137`).
    pub effect_index: usize,
    pub school: MagicSchool,
    pub delivery: CastDelivery,
    pub nif_path: String,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub area_radius: f32,
    pub ignores_los: bool,
    pub effectiveness: f32,
    pub disable_reflect_absorb: bool,
    pub magicka_cost: f32,
    pub bolt_sound_path: String,
    pub hit_sound_path: String,
    pub area_sound_path: String,
    pub light_id: FormId,
    pub efsh: Option<EffectShaderDef>,
    pub age_secs: f32,
}

/// Active Conjuration summon instance tracked by [`OblivionMagicRuntime`].
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OblivionSummonInstance {
    pub caster: FormId,
    pub source_spell: FormId,
    pub target_kind: SummonTargetKind,
    pub target_form_id: FormId,
    pub target_edid: String,
    pub nif_path: String,
    pub anim_folder: String,
    pub kf_clips: Vec<String>,
    pub remaining_secs: f32,
    pub allied_to_caster: bool,
}

/// Active enchanted gear entry tracked for charge drain and apparel recomputation.
#[derive(Debug, Clone, PartialEq)]
pub struct EquippedEnchantedItem {
    pub form_id: FormId,
    pub enchantment: EnchantmentDef,
    pub current_charge: f32,
    pub max_charge: f32,
}

/// Bundle of engine events produced by casting a spell.
#[derive(Debug, Default, Clone)]
pub struct MagicCastEvents {
    pub cast_requests: Vec<OblivionSpellCastRequest>,
    pub projectile_spawns: Vec<OblivionMagicProjectileSpawn>,
    pub impacts: Vec<OblivionMagicImpactEvent>,
    pub efsh_requests: Vec<OblivionEfshVisualRequest>,
    pub summon_spawns: Vec<OblivionSummonSpawnRequest>,
    pub summon_despawns: Vec<OblivionSummonDespawnRequest>,
    pub bound_equips: Vec<OblivionBoundEquipRequest>,
    pub sfx_requests: Vec<OblivionMagicSfxRequest>,
}

/// Bundle of engine events produced by stepping active magic timers.
#[derive(Debug, Default, Clone)]
pub struct MagicTickEvents {
    pub summon_despawns: Vec<OblivionSummonDespawnRequest>,
    pub bound_expires: Vec<OblivionBoundExpireRequest>,
    pub expired_effect_count: usize,
    pub expired_potion_count: usize,
}

/// Bundle of engine events produced by advancing in-flight spell projectiles.
#[derive(Debug, Default, Clone)]
pub struct ProjectileStepEvents {
    pub impacts: Vec<OblivionMagicImpactEvent>,
    pub efsh_requests: Vec<OblivionEfshVisualRequest>,
    pub sfx_requests: Vec<OblivionMagicSfxRequest>,
}

/// Outcome of resolving a physical weapon strike for magic/poison/ghost/soul hooks.
#[derive(Debug, Clone, PartialEq)]
pub struct WeaponStrikeMagicOutcome {
    pub physical_bypasses_ghost: bool,
    pub poison_outcome: Option<PoisonHitOutcome>,
    pub enchantment_outcomes: Vec<EffectExecOutcome>,
    pub charge_consumed: f32,
    pub remaining_charge: f32,
    pub soul_captured: Option<SoulTrapResult>,
    pub efsh_requests: Vec<OblivionEfshVisualRequest>,
    pub sfx_requests: Vec<OblivionMagicSfxRequest>,
}

/// Errors returned when casting through [`OblivionMagicRuntime`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeCastError {
    DataNotLoaded,
    InvalidAttribute,
    Silenced,
    PowerOnCooldown,
    Cast(CastError),
    Reflected,
    Absorbed,
}

impl std::fmt::Display for RuntimeCastError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DataNotLoaded => f.write_str("magic data is not loaded"),
            Self::InvalidAttribute => f.write_str("invalid self attribute effect"),
            Self::Silenced => f.write_str("caster is silenced and cannot cast spells"),
            Self::PowerOnCooldown => f.write_str("greater power is still on 24-hour cooldown"),
            Self::Cast(err) => write!(f, "{err}"),
            Self::Reflected => f.write_str("incoming spell was reflected back to caster"),
            Self::Absorbed => f.write_str("incoming spell was absorbed"),
        }
    }
}

impl std::error::Error for RuntimeCastError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cast(err) => Some(err),
            _ => None,
        }
    }
}

impl From<CastError> for RuntimeCastError {
    fn from(err: CastError) -> Self {
        Self::Cast(err)
    }
}

/// Custom player-created enchantment attached to an inventory weapon or apparel item.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomEnchantAttachment {
    pub enchant_id: FormId,
    pub is_apparel: bool,
    pub max_charge: f32,
}

/// Content-based cache entry for [`OblivionMagicRuntime::sync_player_origin_from_load_order`].
/// Uses a deterministic content digest of the active plugin list, winning `RACE`/`BSGN`
/// records, and all referenced `SPLO` `SPEL` records (never raw memory addresses) plus the
/// character attributes and applied bonus snapshot, and is cleared on hydration/reset/writes.
#[derive(Debug, Clone, PartialEq)]
pub struct OriginSyncCache {
    pub content_digest: u64,
    pub race_id: Option<FormId>,
    pub birthsign_id: Option<FormId>,
    pub splo_ids: Vec<FormId>,
    pub character_attributes: [u8; 8],
    pub applied_origin_bonus: fnv_game::oblivion_magic::OriginBonusSummary,
}

fn fnv1a_bytes(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn collect_origin_splo_ids(
    lo: &fnv_esm::LoadOrder<'_>,
    race_id: Option<FormId>,
    birthsign_id: Option<FormId>,
) -> Vec<FormId> {
    const RECORD_DELETED_FLAG: u32 = 0x20;
    let mut ids = Vec::new();
    for origin_id in [race_id, birthsign_id].into_iter().flatten() {
        let Some((plugin, rec)) = lo.winner(origin_id.0) else {
            continue;
        };
        if (&rec.header.sig != b"RACE" && &rec.header.sig != b"BSGN")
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
            if &s.sig != b"SPLO" || s.data.len() != 4 {
                continue;
            }
            let raw = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
            if raw == 0 {
                continue;
            }
            if let Some(global) = lo.to_global(pi, raw) {
                ids.push(FormId(global));
            }
        }
    }
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn hash_origin_content(
    lo: &fnv_esm::LoadOrder<'_>,
    race_id: Option<FormId>,
    birthsign_id: Option<FormId>,
    splo_ids: &[FormId],
) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    h = fnv1a_bytes(h, &(lo.plugins.len() as u64).to_le_bytes());
    for p in lo.plugins {
        h = fnv1a_bytes(h, p.name.as_bytes());
        h = fnv1a_bytes(h, &[0xff]);
        for m in &p.header.masters {
            h = fnv1a_bytes(h, m.name.as_bytes());
            h = fnv1a_bytes(h, &[0xfe]);
        }
    }
    for origin_id in [race_id, birthsign_id] {
        match origin_id {
            None => h = fnv1a_bytes(h, &[0]),
            Some(id) => {
                h = fnv1a_bytes(h, &[1]);
                h = fnv1a_bytes(h, &id.0.to_le_bytes());
                if let Some((plugin, rec)) = lo.winner(id.0) {
                    let pi = lo
                        .plugins
                        .iter()
                        .position(|p| std::ptr::eq(p, plugin))
                        .unwrap_or(usize::MAX) as u64;
                    h = fnv1a_bytes(h, &[2]);
                    h = fnv1a_bytes(h, &pi.to_le_bytes());
                    h = fnv1a_bytes(h, &rec.header.sig);
                    h = fnv1a_bytes(h, &rec.header.flags.to_le_bytes());
                    h = fnv1a_bytes(h, &(rec.raw.len() as u64).to_le_bytes());
                    h = fnv1a_bytes(h, rec.raw.as_ref());
                } else {
                    h = fnv1a_bytes(h, &[3]);
                }
            }
        }
    }
    h = fnv1a_bytes(h, &(splo_ids.len() as u64).to_le_bytes());
    for &splo_id in splo_ids {
        h = fnv1a_bytes(h, &splo_id.0.to_le_bytes());
        if let Some((_, srec)) = lo.winner(splo_id.0) {
            h = fnv1a_bytes(h, &[4]);
            h = fnv1a_bytes(h, &srec.header.sig);
            h = fnv1a_bytes(h, &srec.header.flags.to_le_bytes());
            h = fnv1a_bytes(h, &(srec.raw.len() as u64).to_le_bytes());
            h = fnv1a_bytes(h, srec.raw.as_ref());
        } else {
            h = fnv1a_bytes(h, &[5]);
        }
    }
    h
}

/// Primary Bevy resource holding all live Oblivion magic runtime state.
#[derive(Resource, Debug, Default)]
pub struct OblivionMagicRuntime {
    pub data: Option<std::sync::Arc<OblivionMagicData>>,
    pub load_attempted: bool,
    pub state: OblivionMagicState,
    pub actor: EffectActorSnapshot,
    pub next_projectile_id: u64,
    pub projectiles: Vec<OblivionProjectile>,
    pub active_summon: Option<OblivionSummonInstance>,
    pub equipped_bound_nifs: BTreeMap<BoundSlot, Vec<String>>,
    pub equipped_weapon_enchant: Option<EquippedEnchantedItem>,
    pub equipped_apparel_enchants: BTreeMap<FormId, EnchantmentDef>,
    /// Persistent per-item remaining weapon charge preserved across gear swaps.
    pub item_charges: BTreeMap<FormId, f32>,
    /// Persistent per-instance remaining weapon charge keyed by `(base_form_id, instance_key)`
    /// so duplicate enchanted copies of the same base item track independent charges (`P1-B6`).
    pub item_instance_charges: BTreeMap<(FormId, u32), f32>,
    /// Player-created enchantments attached to real inventory FormIDs.
    pub custom_item_enchants: BTreeMap<FormId, CustomEnchantAttachment>,
    /// Versioned persistent table of player-created custom Spellmaking spells (`0xFD00_0001..`).
    pub custom_spells: BTreeMap<FormId, SpellDef>,
    /// Versioned persistent table of player-created custom Alchemy potions/poisons (`0xFD40_0001..`).
    pub custom_potions: BTreeMap<FormId, PotionDef>,
    /// Versioned persistent table of player-created custom Enchanting definitions (`0xFD80_0001..`).
    pub custom_enchantments: BTreeMap<FormId, EnchantmentDef>,
    pub soul_gems: Vec<InventorySoulGem>,
    pub race: Option<PlayableRace>,
    pub birthsign: Option<BirthsignKind>,
    /// Revision guard so racial/birthsign profile is applied once per origin change.
    pub last_origin_applied: Option<(Option<PlayableRace>, Option<BirthsignKind>)>,
    /// Transient content-digest cache so steady gameplay frames skip re-parsing ESM
    /// `RACE`/`BSGN`/`SPEL` records while save hydration, resets, winning plugin/spell
    /// overrides, and character attribute changes always invalidate immediately.
    pub last_origin_lo_key: Option<OriginSyncCache>,
    pub one_hand_weapon_out: bool,
    /// Cached signature of last synced apparel + weapon equipment to avoid redundant recomputes.
    pub last_synced_equip_hash: u64,
    /// Current carried weight synced for capped `Feather` calculation (`GAP-18`).
    pub carried_weight: f32,
    /// Live potion cap synced from TES4 `iMagicMaxPotions*` (`OblivionGmsts`).
    pub max_active_potions: usize,
    /// Live recharge gold multiplier synced from TES4 `fRechargeGoldMult` (`OblivionGmsts`).
    pub recharge_gold_mult: f32,
    /// Live difficulty damage multiplier synced from TES4 `fDifficultyDamageMultiplier`.
    pub difficulty_damage_mult: f32,
    /// Live timescale synced from TES4 `fTimeScale` (default `30.0`).
    pub timescale: f32,
    /// Live base projectile speed synced from TES4 `fMagicProjectileBaseSpeed`
    /// (default [`DEFAULT_PROJECTILE_SPEED`] = `1000.0` u/s).
    pub projectile_base_speed: f32,
    /// Single-owner monotonic clock timestamp for `tick_oblivion_vitals_guarded`.
    pub last_vitals_tick_secs: Option<f64>,
    /// Set by `Cure Disease` (`CUDI`) so [`sync_player_passive_diseases`] strips all
    /// `SpellType::Disease` spells from `Game::extra` & `OblivionCharacterState::known_spells` (`B56`).
    pub pending_disease_cure: bool,
}

impl OblivionMagicRuntime {
    /// Returns a mutable reference to the loaded [`OblivionMagicData`] using copy-on-write
    /// (`Arc::make_mut`), preserving zero-copy `Arc::clone` on every read frame.
    pub fn data_mut(&mut self) -> Option<&mut OblivionMagicData> {
        self.data.as_mut().map(std::sync::Arc::make_mut)
    }

    /// Applies record-decoded passive racial & birthsign profiles from winning loaded
    /// `RACE`/`BSGN`/`SPEL` records and syncs the magic actor snapshot.
    pub fn apply_origin_profiles(
        &mut self,
        character: &mut OblivionCharacterState,
        race_id: Option<FormId>,
        race_profile: Option<&fnv_game::oblivion_magic::LoadedOriginProfile>,
        birthsign_id: Option<FormId>,
        birthsign_profile: Option<&fnv_game::oblivion_magic::LoadedOriginProfile>,
    ) {
        self.last_origin_lo_key = None;
        self.state.apply_origin_profiles(
            character,
            race_id,
            race_profile,
            birthsign_id,
            birthsign_profile,
        );
        self.sync_actor_from_character(character);
    }

    /// Resolves winning `RACE`/`BSGN` passive Ability profiles from `lo` and applies them
    /// idempotently to `character` and `self.state`.
    pub fn apply_origin_from_load_order(
        &mut self,
        character: &mut OblivionCharacterState,
        lo: &fnv_esm::LoadOrder<'_>,
        race_id: Option<FormId>,
        birthsign_id: Option<FormId>,
    ) {
        self.last_origin_lo_key = None;
        self.state
            .apply_origin_from_load_order(character, lo, race_id, birthsign_id);
        self.sync_actor_from_character(character);
    }

    /// Live player origin sync: resolves winning `RACE` and `BSGN` passive Ability profiles
    /// directly from `lo` and applies them idempotently whenever either `(race_id, birthsign)`
    /// changed OR a winning plugin override changed the resolved profile bonuses (reverting
    /// prior origin bonuses cleanly on update). Returns `true` when updated.
    pub fn sync_player_origin_from_load_order(
        &mut self,
        character: &mut OblivionCharacterState,
        race_id: Option<FormId>,
        lo: &fnv_esm::LoadOrder<'_>,
    ) -> bool {
        if let Some(cache) = self.last_origin_lo_key.as_ref() {
            if cache.race_id == race_id
                && cache.birthsign_id == character.birthsign
                && self.state.race_id == race_id
                && self.state.birthsign_id == character.birthsign
                && cache.character_attributes == character.attributes
                && cache.applied_origin_bonus == self.state.applied_origin_bonus
                && hash_origin_content(lo, race_id, character.birthsign, &cache.splo_ids)
                    == cache.content_digest
            {
                return false;
            }
        }
        let splo_ids = collect_origin_splo_ids(lo, race_id, character.birthsign);
        let content_digest = hash_origin_content(lo, race_id, character.birthsign, &splo_ids);
        let race_prof = race_id
            .and_then(|id| fnv_game::oblivion_magic::resolve_origin_profile_from_load_order(lo, id));
        let bsgn_prof = character
            .birthsign
            .and_then(|id| fnv_game::oblivion_magic::resolve_origin_profile_from_load_order(lo, id));
        let mut expected = fnv_game::oblivion_magic::OriginBonusSummary::default();
        let prev = &self.state.applied_origin_bonus;
        for p in [race_prof.as_ref(), bsgn_prof.as_ref()].into_iter().flatten() {
            expected.magicka_bonus += p.magicka_bonus;
            expected.resists.magic += p.resist_magic;
            expected.resists.fire += p.resist_fire;
            expected.resists.frost += p.resist_frost;
            expected.resists.shock += p.resist_shock;
            expected.resists.disease += p.resist_disease;
            expected.resists.poison += p.resist_poison;
            expected.resists.spell_absorb += p.spell_absorb;
            expected.weaknesses.magic += p.weakness_magic;
            expected.weaknesses.fire += p.weakness_fire;
            expected.weaknesses.frost += p.weakness_frost;
            expected.weaknesses.shock += p.weakness_shock;
            expected.water_breathing |= p.water_breathing;
            expected.stunted_magicka |= p.stunted_magicka;
            for &(attr, bonus) in &p.attribute_bonuses {
                let idx = attr.index();
                let base_attr = character.attributes[idx]
                    .saturating_sub(prev.attribute_deltas[idx])
                    .saturating_add(expected.attribute_deltas[idx]);
                let after = base_attr
                    .saturating_add(bonus)
                    .min(fnv_game::oblivion_rpg::BASE_ATTRIBUTE_MAX);
                expected.attribute_deltas[idx] =
                    expected.attribute_deltas[idx].saturating_add(after.saturating_sub(base_attr));
            }
        }
        if self.state.race_id == race_id
            && self.state.birthsign_id == character.birthsign
            && self.state.applied_origin_bonus == expected
        {
            self.last_origin_lo_key = Some(OriginSyncCache {
                content_digest,
                race_id,
                birthsign_id: character.birthsign,
                splo_ids,
                character_attributes: character.attributes,
                applied_origin_bonus: self.state.applied_origin_bonus.clone(),
            });
            return false;
        }
        self.apply_origin_profiles(
            character,
            race_id,
            race_prof.as_ref(),
            character.birthsign,
            bsgn_prof.as_ref(),
        );
        self.last_origin_lo_key = Some(OriginSyncCache {
            content_digest,
            race_id,
            birthsign_id: character.birthsign,
            splo_ids,
            character_attributes: character.attributes,
            applied_origin_bonus: self.state.applied_origin_bonus.clone(),
        });
        true
    }

    /// Merges all persistent player-created Spellmaking/Alchemy/Enchanting definitions into `self.data`.
    pub fn merge_custom_defs_into_data(&mut self) {
        if self.custom_spells.is_empty()
            && self.custom_potions.is_empty()
            && self.custom_enchantments.is_empty()
        {
            return;
        }
        if let Some(d) = self.data.as_mut().map(std::sync::Arc::make_mut) {
            for (&id, def) in &self.custom_spells {
                d.spells.insert(id, def.clone());
            }
            for (&id, def) in &self.custom_potions {
                d.potions.insert(id, def.clone());
            }
            for (&id, def) in &self.custom_enchantments {
                d.enchantments.insert(id, def.clone());
            }
        }
    }

    /// Allocates and registers a persistent custom brewed Alchemy potion/poison (`P1-B4`)
    /// with its exact crafted effects, weight, value, and poison flag into `custom_potions`
    /// and `self.data`.
    pub fn register_custom_potion(
        &mut self,
        sim: &mut SimState,
        crafted: &fnv_game::oblivion_magic::CraftedAlchemyItem,
    ) -> Result<PotionDef, &'static str> {
        if crafted.effects.is_empty() {
            return Err("Crafted potion has no effects");
        }
        let mut next_id = 0xFD40_0001u32;
        while next_id < 0xFD7F_FFFF
            && (self.custom_potions.contains_key(&FormId(next_id))
                || sim.forms.get(FormId(next_id)).is_some())
        {
            next_id += 1;
        }
        if next_id >= 0xFD7F_FFFF {
            return Err("Custom potion FormID space exhausted");
        }
        let form_id = FormId(next_id);
        let is_poison = crafted.kind == fnv_game::oblivion_magic::CraftedKind::Poison;
        let primary_name = self
            .data
            .as_ref()
            .and_then(|d| d.effect_by_sig(crafted.effects[0].effect_sig))
            .map(|e| e.name.as_str())
            .filter(|n| !n.is_empty());
        let name = match (is_poison, primary_name) {
            (true, Some(n)) => format!("Poison of {n}"),
            (false, Some(n)) => format!("Potion of {n}"),
            (true, None) => "Custom Poison".to_string(),
            (false, None) => "Custom Potion".to_string(),
        };
        let icon_path = if is_poison {
            r"textures\menus\icons\potions\poison_01.dds".to_string()
        } else {
            r"textures\menus\icons\potions\potion_01.dds".to_string()
        };
        let effects: Vec<EffectItemDef> = crafted
            .effects
            .iter()
            .map(|e| EffectItemDef {
                effect_sig: e.effect_sig,
                magnitude: e.magnitude.round().max(1.0) as u32,
                area: 0,
                duration: e.duration.round().max(0.0) as u32,
                delivery: CastDelivery::OnSelf,
                actor_value: -1,
            })
            .collect();
        let def = PotionDef {
            form_id,
            edid: format!("OblCustomAlch_{:08X}", form_id.0),
            name,
            model_path: String::new(),
            icon_path,
            weight: if crafted.weight.is_finite() && crafted.weight > 0.0 {
                crafted.weight
            } else {
                0.5
            },
            value: crafted.value.max(1),
            flags: 0,
            effects,
        };
        sim.world.register_custom_item(form_id, def.weight, def.value);
        self.custom_potions.insert(form_id, def.clone());
        if let Some(d) = self.data_mut() {
            d.potions.insert(form_id, def.clone());
        }
        Ok(def)
    }

    /// Removes a previously registered custom potion (used for atomic rollback if inventory commit fails).
    pub fn unregister_custom_potion(&mut self, form_id: FormId) {
        self.custom_potions.remove(&form_id);
        if let Some(d) = self.data_mut() {
            d.potions.remove(&form_id);
        }
    }

    /// Returns the stored charge for an enchanted item instance, falling back to base-item charge
    /// or `max_charge` if never depleted.
    pub fn instance_charge(&self, form_id: FormId, instance_key: u32, max_charge: f32) -> f32 {
        if let Some(&c) = self.item_instance_charges.get(&(form_id, instance_key)) {
            return c.clamp(0.0, max_charge);
        }
        if let Some(&c) = self.item_charges.get(&form_id) {
            return c.clamp(0.0, max_charge);
        }
        max_charge.max(0.0)
    }

    /// Updates the stored charge for one specific enchanted item instance (`P1-B6`).
    pub fn set_instance_charge(
        &mut self,
        form_id: FormId,
        instance_key: u32,
        charge: f32,
        is_equipped: bool,
    ) {
        let clamped = charge.max(0.0);
        self.item_instance_charges.insert((form_id, instance_key), clamped);
        if is_equipped {
            self.item_charges.insert(form_id, clamped);
            if let Some(w) = self.equipped_weapon_enchant.as_mut().filter(|w| w.form_id == form_id) {
                w.current_charge = clamped.min(w.max_charge);
            }
        }
    }

    /// Synchronizes the runtime `EffectActorSnapshot` with `OblivionCharacterState`
    /// and `OblivionMagicState` (resists, weaknesses, stunted Magicka, flags).
    pub fn sync_actor_from_character(&mut self, character: &OblivionCharacterState) {
        self.actor.health = character.health;
        self.actor.max_health = character.max_health;
        self.actor.magicka = character.magicka;
        self.actor.max_magicka = character.max_magicka();
        self.actor.fatigue = character.fatigue;
        self.actor.max_fatigue = character.max_fatigue();
        self.actor.resists = self.state.resists;
        self.actor.weaknesses = self.state.weaknesses;
        self.actor.resist_normal_weapons = self.state.resist_normal_weapons;
        self.actor.weakness_normal_weapons = self.state.weakness_normal_weapons;
        self.actor.reflect_damage = self.state.reflect_damage;
        self.actor.stunted_magicka = self.state.stunted_magicka;
        self.actor.magicka_multiplier_bonus = self.state.magicka_multiplier_bonus;
        self.actor.encumbrance_bonus = self.state.encumbrance_bonus;
        self.actor.armor_rating_bonus = self.state.armor_rating_bonus;
        self.actor.paralyzed = self.state.paralyzed;
        self.actor.silenced = self.state.silenced;
        self.actor.invisible = self.state.invisible;
        self.actor.chameleon = self.state.chameleon;
        self.actor.water_breathing = self.state.water_breathing;
        self.actor.water_walking = self.state.water_walking;
        self.actor.night_eye = self.state.night_eye;
        self.actor.light_radius = self
            .state
            .active_effects
            .iter()
            .map(|e| e.revert.light_radius)
            .fold(0.0f32, f32::max);
        self.actor.detect_life_radius = self
            .state
            .active_effects
            .iter()
            .map(|e| e.revert.detect_life_radius)
            .fold(0.0f32, f32::max);
        self.actor.telekinesis_range = self
            .state
            .active_effects
            .iter()
            .map(|e| e.revert.telekinesis_range)
            .fold(0.0f32, f32::max);
    }

    /// Ensures `OblivionMagicData` is loaded from `lo` once when in Oblivion.
    pub fn ensure_loaded(&mut self, lo: &fnv_esm::LoadOrder) {
        if self.data.is_some() || self.load_attempted {
            return;
        }
        self.load_attempted = true;
        match OblivionMagicData::load_from_load_order(lo) {
            Ok(data) => {
                info!(
                    "OblivionMagicRuntime loaded {} MGEF, {} EFSH, {} SOUN, {} SPEL, {} summon targets, {} bound items",
                    data.magic_effects.len(),
                    data.effect_shaders.len(),
                    data.sounds.len(),
                    data.spells.len(),
                    data.summon_targets.len(),
                    data.bound_items.len(),
                );
                self.data = Some(std::sync::Arc::new(data));
                self.merge_custom_defs_into_data();
            }
            Err(err) => {
                warn!("OblivionMagicRuntime failed to load magic data: {err}");
            }
        }
    }

    /// Allocates a unique projectile ID.
    fn alloc_projectile_id(&mut self) -> u64 {
        self.next_projectile_id = self.next_projectile_id.saturating_add(1);
        self.next_projectile_id
    }

    /// Current active potion count (always capped at [`MAX_ACTIVE_POTIONS`] = 4).
    pub fn active_potion_count(&self) -> usize {
        self.state.active_potions.len()
    }

    /// Current active bound gear map (slot -> `ActiveBoundItem`).
    pub fn active_bound_items(&self) -> &BTreeMap<BoundSlot, ActiveBoundItem> {
        &self.state.bound_items
    }

    /// Computes armor spell effectiveness (`1.0` unarmored, `0.85..=0.95` armored).
    pub fn spell_effectiveness(
        wears_heavy: bool,
        wears_light: bool,
        heavy_armor_skill: u8,
        light_armor_skill: u8,
    ) -> f32 {
        armor_spell_effectiveness(wears_heavy, wears_light, heavy_armor_skill, light_armor_skill)
    }

    /// Uses a Welkynd Stone to restore full Magicka (works even with Atronach stunt).
    pub fn use_welkynd_stone(&mut self, character: &mut OblivionCharacterState) -> f32 {
        let restored = use_welkynd_stone(character);
        self.actor.magicka = character.magicka;
        restored
    }

    /// Uses a Varla Stone to fully recharge all carried enchanted items.
    pub fn use_varla_stone(&mut self, extra_items: &mut [(f32, f32)]) -> usize {
        let mut count = use_varla_stone(extra_items);
        if let Some(w) = self.equipped_weapon_enchant.as_mut() {
            if w.max_charge > 0.0 && w.current_charge < w.max_charge {
                w.current_charge = w.max_charge;
                count += 1;
            }
        }
        count
    }

    /// Resolves an incoming spell effect against the player's `SpellReflect`,
    /// `SpellAbsorb` (incl. Atronach 50%), and `ResistMagic`/elemental resists.
    #[allow(clippy::too_many_arguments)]
    pub fn receive_incoming_effect(
        &mut self,
        character: Option<&mut OblivionCharacterState>,
        source: FormId,
        effect: &EffectItemDef,
        caster_magicka_cost: f32,
        disable_reflect_absorb: bool,
        roll_reflect: f32,
        roll_absorb: f32,
    ) -> IncomingEffectOutcome {
        let mgef = self.data.as_ref().and_then(|d| d.effect_by_sig(effect.effect_sig));
        self.state.apply_incoming_effect(
            character,
            source,
            effect,
            mgef,
            caster_magicka_cost,
            disable_reflect_absorb,
            roll_reflect,
            roll_absorb,
        )
    }
}

/// Resolves a real loaded `EFSH` shader for casting `effect_sig` in `school`.
/// Prefers `MGEF.DATA[0x20]` (`effect_shader_id`), then `MGEF.DATA[0x24]`
/// (`enchant_shader_id`), then the matching vanilla `Oblivion.esm` school shader
/// (e.g. `effectEnchantConjuration` for `ZSKE`, which leaves `MGEF.DATA[0x20] = 0`).
pub(crate) fn resolve_effect_shader_for_cast<'a>(
    data: &'a OblivionMagicData,
    cues: &fnv_game::oblivion_magic::SpellCuePaths,
    school: MagicSchool,
) -> Option<&'a EffectShaderDef> {
    data.effect_shader(cues.effect_shader_id)
        .or_else(|| data.effect_shader(cues.enchant_shader_id))
        .or_else(|| {
            let candidates: &[&str] = match school {
                MagicSchool::Conjuration => &["effectEnchantConjuration", "effectSummonMythicDawn"],
                MagicSchool::Destruction => &["effectFireDamage", "effectEnchantFireDamage"],
                MagicSchool::Restoration => &["effectRestoreHealth", "effectFortifyHealth"],
                MagicSchool::Alteration => &["effectShield", "effectFireShield"],
                MagicSchool::Illusion => &["effectLight", "effectNightEye"],
                MagicSchool::Mysticism => &["effectEnchantMysticism", "effectSoulTrap"],
            };
            candidates.iter().find_map(|want| {
                data.effect_shaders
                    .values()
                    .find(|sh| sh.edid.eq_ignore_ascii_case(want))
            })
        })
        .or_else(|| data.effect_shaders.values().next())
}

/// Builds an `OblivionEfshVisualRequest` from a resolved `EffectShaderDef`.
fn build_efsh_request(
    target: FormId,
    efsh: &EffectShaderDef,
    usage: EfshUsage,
    duration_secs: f32,
) -> OblivionEfshVisualRequest {
    OblivionEfshVisualRequest {
        target,
        shader_id: efsh.form_id,
        usage,
        fill_texture: efsh.fill_texture.clone(),
        edge_texture: efsh.edge_texture.clone(),
        fill_color: efsh.fill_color,
        edge_color: efsh.edge_color,
        duration_secs: duration_secs.max(0.1),
    }
}

/// Resolves the best verified NIF path for a magic effect (`MGEF.MODL` or school fallback).
fn resolve_effect_nif(mgef: Option<&OblivionMagicEffectDef>, school: MagicSchool) -> String {
    match mgef {
        Some(m) if !m.model_path.is_empty() => m.model_path.clone(),
        _ => school_effect_nif(school).to_owned(),
    }
}

/// Resolves verified SFX paths `(cast, bolt, hit, area)` for an effect.
fn resolve_effect_sfx(
    data: &OblivionMagicData,
    effect_sig: [u8; 4],
    school: MagicSchool,
) -> (String, String, String, String) {
    let cues = data.effect_cues(effect_sig);
    let cast = if cues.cast_sound_path.is_empty() {
        school_cast_sfx(school).to_owned()
    } else {
        cues.cast_sound_path
    };
    let bolt = if cues.bolt_sound_path.is_empty() {
        school_bolt_sfx(school).to_owned()
    } else {
        cues.bolt_sound_path
    };
    let hit = if cues.hit_sound_path.is_empty() {
        school_hit_sfx(school).to_owned()
    } else {
        cues.hit_sound_path
    };
    let area = if cues.area_sound_path.is_empty() {
        hit.clone()
    } else {
        cues.area_sound_path
    };
    (cast, bolt, hit, area)
}

/// Apply the evaluated effect once, independently of its lifetime policy.
fn apply_self_deltas(
    runtime: &mut OblivionMagicRuntime,
    character: &mut OblivionCharacterState,
    source_kind: ActiveEffectSourceKind,
    outcome: &EffectExecOutcome,
    include_caster_deltas: bool,
) -> ActiveEffectRevert {
    let mut revert = ActiveEffectRevert::default();
    let timed = outcome.duration_secs > 0.0;

    // A second potion drain can bottom out a partially depleted pool.
    // Its expiry may only return the points that this row took.
    let temporary_delta = |requested: f32, before: f32, after: f32| {
        if source_kind == ActiveEffectSourceKind::Potion { after - before } else { requested }
    };

    // M6 fix: FortifyHealth/Magicka/Fatigue raise max pool caps temporarily instead of
    // clamping to existing max, and revert cleanly on expiry!
    if outcome.max_health_delta != 0.0 {
        character.max_health = (character.max_health + outcome.max_health_delta).max(1.0);
        character.health = (character.health + outcome.max_health_delta).clamp(0.0, character.max_health);
        revert.max_health_delta = outcome.max_health_delta;
    } else {
        let health_delta = outcome.target_health_delta
            + if include_caster_deltas { outcome.caster_health_delta } else { 0.0 };
        if health_delta != 0.0 {
            let before = character.health;
            character.health = (before + health_delta).clamp(0.0, character.max_health);
            if outcome.is_temporary_modifier && timed {
                revert.temp_health_delta = temporary_delta(health_delta, before, character.health);
            }
        }
    }

    if outcome.max_magicka_delta != 0.0 {
        character.magicka_bonus += outcome.max_magicka_delta;
        character.magicka = (character.magicka + outcome.max_magicka_delta).clamp(0.0, character.max_magicka());
        revert.max_magicka_delta = outcome.max_magicka_delta;
    } else {
        let magicka_delta = outcome.target_magicka_delta
            + if include_caster_deltas { outcome.caster_magicka_delta } else { 0.0 };
        if magicka_delta != 0.0 {
            let before = character.magicka;
            character.magicka = (before + magicka_delta).clamp(0.0, character.max_magicka());
            if outcome.is_temporary_modifier && timed {
                revert.temp_magicka_delta = temporary_delta(magicka_delta, before, character.magicka);
            }
        }
    }

    if outcome.max_fatigue_delta != 0.0 {
        // Fatigue max is derived from attributes; allow over-cap Fortify Fatigue (`GAP-08`)!
        character.fatigue = (character.fatigue + outcome.max_fatigue_delta).max(0.0);
        revert.max_fatigue_delta = outcome.max_fatigue_delta;
    } else {
        let fatigue_delta = outcome.target_fatigue_delta
            + if include_caster_deltas { outcome.caster_fatigue_delta } else { 0.0 };
        if fatigue_delta != 0.0 {
            let before = character.fatigue;
            character.fatigue = (before + fatigue_delta).clamp(0.0, character.max_fatigue());
            if outcome.is_temporary_modifier && timed {
                revert.temp_fatigue_delta = temporary_delta(fatigue_delta, before, character.fatigue);
            }
        }
    }

    let track_revert = (outcome.is_temporary_modifier && timed)
        || source_kind == ActiveEffectSourceKind::Disease;
    for &(attr, delta) in &outcome.attribute_deltas {
        let applied = fnv_game::oblivion_magic::apply_attribute_delta(character, attr, delta);
        if track_revert && applied != 0.0 {
            revert.attribute_deltas.push((attr, applied));
        }
    }
    for &(skill, delta) in &outcome.skill_deltas {
        if let Some(slot) = character.skills.get_mut(skill.index()) {
            let cur = f32::from(*slot);
            let next = (cur + delta).round().clamp(0.0, 100.0) as u8;
            let applied = f32::from(next) - cur;
            *slot = next;
            if track_revert && applied != 0.0 {
                revert.skill_deltas.push((skill, applied));
            }
        }
    }
    for &(rk, delta) in &outcome.resist_updates {
        match rk {
            ResistKind::Magic => runtime.state.resists.magic += delta,
            ResistKind::Fire => runtime.state.resists.fire += delta,
            ResistKind::Frost => runtime.state.resists.frost += delta,
            ResistKind::Shock => runtime.state.resists.shock += delta,
            ResistKind::Poison => runtime.state.resists.poison += delta,
            ResistKind::Disease => runtime.state.resists.disease += delta,
            ResistKind::Paralysis => runtime.state.resists.paralysis += delta,
        }
        revert.resist_updates.push((rk, delta));
    }
    for &(wk, delta) in &outcome.weakness_updates {
        match wk {
            ResistKind::Magic => runtime.state.weaknesses.magic += delta,
            ResistKind::Fire => runtime.state.weaknesses.fire += delta,
            ResistKind::Frost => runtime.state.weaknesses.frost += delta,
            ResistKind::Shock => runtime.state.weaknesses.shock += delta,
            ResistKind::Poison => runtime.state.weaknesses.poison += delta,
            ResistKind::Disease => runtime.state.weaknesses.disease += delta,
            ResistKind::Paralysis => runtime.state.weaknesses.paralysis += delta,
        }
        revert.weakness_updates.push((wk, delta));
    }
    if outcome.resist_normal_weapons_delta != 0.0 {
        runtime.state.resist_normal_weapons += outcome.resist_normal_weapons_delta;
        revert.resist_normal_weapons_delta = outcome.resist_normal_weapons_delta;
    }
    if outcome.weakness_normal_weapons_delta != 0.0 {
        runtime.state.weakness_normal_weapons += outcome.weakness_normal_weapons_delta;
        revert.weakness_normal_weapons_delta = outcome.weakness_normal_weapons_delta;
    }
    if outcome.reflect_spell_delta != 0.0 {
        runtime.state.resists.spell_reflect += outcome.reflect_spell_delta;
        revert.reflect_spell_delta = outcome.reflect_spell_delta;
    }
    if outcome.absorb_spell_delta != 0.0 {
        runtime.state.resists.spell_absorb += outcome.absorb_spell_delta;
        revert.absorb_spell_delta = outcome.absorb_spell_delta;
    }
    if outcome.reflect_damage_delta != 0.0 {
        runtime.state.reflect_damage += outcome.reflect_damage_delta;
        revert.reflect_damage_delta = outcome.reflect_damage_delta;
    }
    if outcome.armor_rating_delta != 0.0 {
        runtime.state.armor_rating_bonus += outcome.armor_rating_delta;
        revert.armor_rating_delta = outcome.armor_rating_delta;
    }
    if outcome.encumbrance_bonus_delta != 0.0 {
        // GAP-18: Feather caps at current carried weight when positive.
        let eff_enc = if outcome.encumbrance_bonus_delta > 0.0 && runtime.carried_weight > 0.0 {
            apply_feather_capped(runtime.carried_weight, outcome.encumbrance_bonus_delta)
        } else {
            outcome.encumbrance_bonus_delta
        };
        runtime.state.encumbrance_bonus += eff_enc;
        revert.encumbrance_bonus_delta = eff_enc;
    }
    if outcome.magicka_multiplier_delta != 0.0 {
        runtime.state.magicka_multiplier_bonus += outcome.magicka_multiplier_delta;
        revert.magicka_multiplier_delta = outcome.magicka_multiplier_delta;
    }
    if let Some(v) = outcome.flags.paralyzed {
        runtime.state.paralyzed = v;
        if v {
            revert.sets_paralyzed = true;
        }
    }
    if let Some(v) = outcome.flags.silenced {
        runtime.state.silenced = v;
        if v {
            revert.sets_silenced = true;
        }
    }
    if let Some(v) = outcome.flags.invisible {
        runtime.state.invisible = v;
        if v {
            revert.sets_invisible = true;
        }
    }
    if let Some(c) = outcome.flags.chameleon {
        let before = runtime.state.chameleon;
        runtime.state.chameleon = (before + c).clamp(0.0, 100.0);
        revert.chameleon_delta = runtime.state.chameleon - before;
    }
    if let Some(v) = outcome.flags.water_breathing {
        runtime.state.water_breathing = v;
        if v {
            revert.sets_water_breathing = true;
        }
    }
    if let Some(v) = outcome.flags.water_walking {
        runtime.state.water_walking = v;
        if v {
            revert.sets_water_walking = true;
        }
    }
    if let Some(v) = outcome.flags.night_eye {
        runtime.state.night_eye = v;
        if v {
            revert.sets_night_eye = true;
        }
    }
    if let Some(r) = outcome.flags.light_radius {
        revert.light_radius = r.max(0.0);
    }
    if let Some(r) = outcome.flags.detect_life_radius {
        revert.detect_life_radius = r.max(0.0);
    }
    if let Some(r) = outcome.telekinesis_range {
        revert.telekinesis_range = r.max(0.0);
    }
    if let Some(v) = outcome.flags.stunted_magicka {
        runtime.state.stunted_magicka = v;
        if v {
            revert.sets_stunted_magicka = true;
        }
    }
    if outcome.cure_disease {
        runtime.pending_disease_cure = true;
        let removed: Vec<_> = runtime
            .state
            .active_effects
            .iter()
            .filter(|e| e.source_kind == ActiveEffectSourceKind::Disease)
            .cloned()
            .collect();
        runtime
            .state
            .active_effects
            .retain(|e| e.source_kind != ActiveEffectSourceKind::Disease);
        for eff in &removed {
            runtime.state.revert_expired_effect(eff, Some(character));
        }
    }
    if outcome.cure_poison {
        let removed: Vec<_> = runtime
            .state
            .active_effects
            .iter()
            .filter(|e| e.source_kind == ActiveEffectSourceKind::Poison)
            .cloned()
            .collect();
        runtime
            .state
            .active_effects
            .retain(|e| e.source_kind != ActiveEffectSourceKind::Poison);
        for eff in &removed {
            runtime.state.revert_expired_effect(eff, Some(character));
        }
    }
    if outcome.cure_paralysis {
        runtime.state.paralyzed = false;
        runtime.state.active_effects.retain(|e| !e.revert.sets_paralyzed);
    }
    if let Some(power) = outcome.dispel_power {
        let removed = runtime.state.dispel_returning(power, None);
        runtime.state.revert_batch(&removed, Some(character));
    }
    revert
}

/// Applies non-summon/non-bound `EffectExecOutcome` state deltas onto an actor snapshot
/// and magic state (used for `OnSelf` spells and reflected hostile effects), registering
/// a timed `ActiveMagicEffect` with exact `ActiveEffectRevert` deltas whenever `duration_secs > 0`
/// so temporary buffs/debuffs (`Fortify*`, `Drain*`, `Shield`, `Invisibility`, `Chameleon`,
/// `Light`, `DetectLife`, `NightEye`, `WaterWalking`, `WaterBreathing`, `Paralyze`, `Silence`,
/// `Reflect*`, `Absorb*`, `Resist*`, `Weakness*`) cleanly expire and revert (`M6`).
///
/// Set `include_caster_deltas` to `true` for `OnSelf` casts (where caster == target)
/// and `false` for reflected hostile hits (where the original caster is only the target).
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_self_effect_outcome(
    runtime: &mut OblivionMagicRuntime,
    character: &mut OblivionCharacterState,
    source_spell: FormId,
    school: MagicSchool,
    actual_cast_cost: f32,
    source_kind: ActiveEffectSourceKind,
    outcome: &EffectExecOutcome,
    include_caster_deltas: bool,
) {
    let timed = outcome.duration_secs > 0.0;
    let revert = apply_self_deltas(runtime, character, source_kind, outcome, include_caster_deltas);
    // M6 fix: Register timed ActiveMagicEffect so EVERY OnSelf/reflected duration effect expires!
    // B56: Passive `SpellType::Disease` spells (which have `duration == 0` in Oblivion.esm, e.g.
    // Ataxia's Drain Strength 5 + Drain Agility 5) are also registered as permanent Disease effects
    // without clobbering sibling effects sharing `effect_sig` (`DRAT`) so Cure Disease reverts all.
    if timed {
        // Same-spell recast replaces prior effect from the same source first (reverts prior delta).
        let replaced: Vec<_> = runtime
            .state
            .active_effects
            .iter()
            .filter(|e| e.effect_index.is_none() && !e.permanent && e.source == source_spell && e.effect_sig == outcome.sig)
            .cloned()
            .collect();
        if !replaced.is_empty() {
            runtime
                .state
                .active_effects
                .retain(|e| e.effect_index.is_some() || e.permanent || e.source != source_spell || e.effect_sig != outcome.sig);
            for old in &replaced {
                runtime.state.revert_expired_effect(old, Some(character));
            }
        }
        runtime.state.add_or_refresh_effect_detailed(
            source_spell,
            outcome.sig,
            school,
            outcome.effective_magnitude,
            outcome.duration_secs,
            false,
            !include_caster_deltas,
            -1,
            actual_cast_cost,
            source_kind,
            revert,
        );
    } else if source_kind == ActiveEffectSourceKind::Disease {
        let next_id = runtime.state.active_effects.iter().map(|e| e.id).max().unwrap_or(0).saturating_add(1);
        runtime.state.active_effects.push(fnv_game::oblivion_magic::ActiveMagicEffect {
            effect_index: None,
            id: next_id,
            source: source_spell,
            effect_sig: outcome.sig,
            school,
            magnitude: outcome.effective_magnitude,
            // Permanent disease effects never expire (`tick_timers` skips `permanent: true`);
            // keep `remaining_secs` finite (`0.0`, matching `ActiveEffectSourceKind::Enchantment`)
            // so JSON save/reload snapshots never serialize `Infinity` as `null` (`B60`).
            remaining_secs: 0.0,
            permanent: true,
            is_hostile: true,
            resist_value: -1,
            actual_cast_cost,
            source_kind: ActiveEffectSourceKind::Disease,
            revert,
        });
    }

    runtime.sync_actor_from_character(character);
}

/// Synchronizes passive Oblivion `SPEL` type `Disease` spells (e.g. `Ataxia` `0x0009840B`:
/// `Drain Strength 5`, `Drain Agility 5`) between `Game::extra[PLAYER_REF].spells` /
/// `OblivionCharacterState::known_spells`, `OblivionMagicRuntime::state.active_effects`,
/// `OblivionCharacterState` attributes/skills, and unified `Game` carry capacity (`B56`).
///
/// - Newly added diseases (`AddSpell` or combat contraction) apply all of their `EFIT`
///   penalties once and record reversible `ActiveEffectSourceKind::Disease` entries.
/// - `Cure Disease` (`runtime.pending_disease_cure`) strips all `SpellType::Disease` spells
///   from `Game` & `known_spells`, clears `game.oblivion_world.diseases`, and restores stats.
/// - External `RemoveSpell` cleanly reverts any removed disease's penalties.
pub fn sync_player_passive_diseases(
    runtime: &mut OblivionMagicRuntime,
    game: &mut fnv_game::game::Game<'_>,
) {
    if !game.is_oblivion() {
        return;
    }
    let Some(data) = runtime.data.clone() else {
        return;
    };

    let mut stats_changed = false;

    // 1. Honor any pending `Cure Disease` (`CUDI`) from potions, spells, or scripted
    //    `Cast AltarNine Player` (`B59`) by removing all Disease SPEL records from
    //    `Game::extra`, `known_spells`, and `oblivion_world.diseases`.
    if runtime.pending_disease_cure || game.oblivion_scripts.pending_disease_cure {
        runtime.pending_disease_cure = false;
        game.oblivion_scripts.pending_disease_cure = false;
        let is_disease = |fid: &FormId| {
            data.spells
                .get(fid)
                .is_some_and(|sp| sp.spell_type == SpellType::Disease)
        };
        if let Some(extra) = game.extra.get_mut(&FormId::PLAYER_REF) {
            extra.spells.retain(|id| !is_disease(id));
        }
        if let Some(ch) = game.player.oblivion.as_mut() {
            ch.known_spells.retain(|id| !is_disease(id));
        }
        let _ = fnv_game::oblivion_living_world::cure_all_diseases(&mut game.oblivion_world.vampirism);
        stats_changed = true;
    }

    // 2. Collect currently present Disease SPEL FormIDs on the player.
    let mut current_diseases: Vec<FormId> = Vec::new();
    if let Some(extra) = game.extra.get(&FormId::PLAYER_REF) {
        for &sid in &extra.spells {
            if data
                .spells
                .get(&sid)
                .is_some_and(|sp| sp.spell_type == SpellType::Disease)
                && !current_diseases.contains(&sid)
            {
                current_diseases.push(sid);
            }
        }
    }
    if let Some(ch) = game.player.oblivion.as_ref() {
        for &sid in &ch.known_spells {
            if data
                .spells
                .get(&sid)
                .is_some_and(|sp| sp.spell_type == SpellType::Disease)
                && !current_diseases.contains(&sid)
            {
                current_diseases.push(sid);
            }
        }
    }

    // 3. Revert any active Disease effect whose source spell was removed externally (`RemoveSpell`).
    let removed: Vec<_> = runtime
        .state
        .active_effects
        .iter()
        .filter(|e| {
            e.source_kind == ActiveEffectSourceKind::Disease && !current_diseases.contains(&e.source)
        })
        .cloned()
        .collect();
    if !removed.is_empty() {
        runtime.state.active_effects.retain(|e| {
            !(e.source_kind == ActiveEffectSourceKind::Disease
                && !current_diseases.contains(&e.source))
        });
        if let Some(ch) = game.player.oblivion.as_mut() {
            for eff in &removed {
                runtime.state.revert_expired_effect(eff, Some(ch));
            }
            runtime.sync_actor_from_character(ch);
        }
        stats_changed = true;
    }

    // 4. Apply any newly contracted Disease SPEL not yet tracked in `runtime.state.active_effects`.
    for disease_id in current_diseases {
        let already_applied = runtime.state.active_effects.iter().any(|e| {
            e.source_kind == ActiveEffectSourceKind::Disease && e.source == disease_id
        });
        if already_applied {
            continue;
        }
        let Some(spell) = data.spells.get(&disease_id) else {
            continue;
        };
        let ch = game
            .player
            .oblivion
            .get_or_insert_with(OblivionCharacterState::default);
        runtime.sync_actor_from_character(ch);
        let mut snap = runtime.actor.clone();
        // Already-contracted diseases are not halved by Resist Magic [documented: UESP Oblivion:Disease].
        snap.resists.magic = 0.0;
        snap.weaknesses.magic = 0.0;
        for eff in &spell.effects {
            let exec = execute_effect(eff, &data, &snap, &snap, 1.0);
            let school = data
                .effect_by_sig(eff.effect_sig)
                .map_or(MagicSchool::Destruction, |m| m.school);
            apply_self_effect_outcome(
                runtime,
                ch,
                disease_id,
                school,
                0.0,
                ActiveEffectSourceKind::Disease,
                &exec,
                false,
            );
        }
        stats_changed = true;
    }

    if stats_changed {
        fnv_game::oblivion_systems::sync_oblivion_world_carry_capacity(game);
        game.player.oblivion_magic = Some(runtime.state.clone());
    }
}

pub use fnv_game::oblivion_magic::{resolve_hostile_magic_hit, HostileHitResolution};

/// Launch parameters shared by spell and scroll effect slots.
pub(crate) struct ProjectileCast {
    pub cast_id: u64,
    pub caster: FormId,
    pub source: FormId,
    pub kind: ActiveEffectSourceKind,
    pub origin: [f32; 3],
    pub look_dir: [f32; 3],
    pub effectiveness: f32,
    pub ignores_los: bool,
    pub disable_reflect_absorb: bool,
    pub magicka_cost: f32,
}

/// Resolves effective `OnTarget` magic projectile velocity (world units/sec) from
/// the winning `GMST fMagicProjectileBaseSpeed` (default `DEFAULT_PROJECTILE_SPEED = 1000.0`)
/// multiplied by the winning `MGEF.DATA.projectile_speed` factor (falling back cleanly
/// to `1.0` when `mgef` is absent, `<= 0.0`, or non-finite).
pub fn resolve_mgef_projectile_speed(
    mgef: Option<&OblivionMagicEffectDef>,
    base_speed_gmst: Option<f32>,
) -> f32 {
    let base = base_speed_gmst
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(fnv_oblivion::magic::DEFAULT_PROJECTILE_SPEED);
    let mult = mgef
        .map(|m| m.projectile_speed)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(1.0);
    base * mult
}

pub(crate) fn launch_projectile(
    runtime: &mut OblivionMagicRuntime,
    events: &mut MagicCastEvents,
    cast: &ProjectileCast,
    eff: &EffectItemDef,
    eff_idx: usize,
    eff_school: MagicSchool,
) {
    let proj_id = runtime.alloc_projectile_id();
    let data = runtime.data.as_ref().expect("validated magic data");
    let mgef = data.effect_by_sig(eff.effect_sig);
    let delivery_spec = resolve_delivery(eff, mgef, cast.ignores_los);
    let nif_path = resolve_effect_nif(mgef, eff_school);
    let cues = data.effect_cues(eff.effect_sig);
    let (_, bolt_sfx, hit_sfx, area_sfx) = resolve_effect_sfx(data, eff.effect_sig, eff_school);
    let efsh = resolve_effect_shader_for_cast(data, &cues, eff_school).cloned();
    let origin = cast.origin;
    let look_dir = cast.look_dir;
    let speed = resolve_mgef_projectile_speed(mgef, Some(runtime.projectile_base_speed));
    let velocity = [look_dir[0] * speed, look_dir[1] * speed, look_dir[2] * speed];
    let proj = OblivionProjectile {
        cast_id: cast.cast_id,
        id: proj_id,
        caster: cast.caster,
        spell_id: cast.source,
        source_kind: cast.kind,
        effect: *eff,
        effect_index: eff_idx,
        school: eff_school,
        delivery: CastDelivery::OnTarget,
        nif_path: nif_path.clone(),
        pos: origin,
        vel: velocity,
        area_radius: delivery_spec.area_radius,
        ignores_los: cast.ignores_los,
        effectiveness: cast.effectiveness,
        disable_reflect_absorb: cast.disable_reflect_absorb,
        magicka_cost: cast.magicka_cost,
        bolt_sound_path: bolt_sfx.clone(),
        hit_sound_path: hit_sfx,
        area_sound_path: area_sfx,
        light_id: cues.light_id,
        efsh,
        age_secs: 0.0,
    };
    runtime.projectiles.push(proj);
    events.projectile_spawns.push(OblivionMagicProjectileSpawn {
        cast_id: cast.cast_id,
        projectile_id: proj_id,
        caster: cast.caster,
        spell_id: cast.source,
        effect_sig: eff.effect_sig,
        school: eff_school,
        delivery: CastDelivery::OnTarget,
        nif_path,
        origin,
        velocity,
        area_radius: delivery_spec.area_radius,
        bolt_sound_path: bolt_sfx.clone(),
        light_id: cues.light_id,
    });
    events.sfx_requests.push(OblivionMagicSfxRequest {
        kind: MagicSfxKind::Bolt,
        path: bolt_sfx,
        at: Some(origin),
    });
}

/// Launches an `OnTarget` spell's projectiles on behalf of any non-player actor (e.g.
/// combat mages) through the exact same `OblivionMagicRuntime` projectile, NIF, light,
/// impact, and SFX pipeline used by player spells. Returns the number of projectiles fired.
pub fn launch_actor_spell_projectile(
    runtime: &mut OblivionMagicRuntime,
    caster: FormId,
    spell: &SpellDef,
    origin: [f32; 3],
    look_dir: [f32; 3],
    effectiveness: f32,
    magicka_cost: f32,
) -> (usize, MagicCastEvents) {
    let mut events = MagicCastEvents::default();
    let Some(data) = runtime.data.clone() else {
        return (0, events);
    };
    let len = (look_dir[0] * look_dir[0] + look_dir[1] * look_dir[1] + look_dir[2] * look_dir[2]).sqrt();
    if !len.is_finite() || len <= 1e-4 {
        return (0, events);
    }
    let dir = [look_dir[0] / len, look_dir[1] / len, look_dir[2] / len];
    let primary_sig = spell.effects.first().map_or([0; 4], |e| e.effect_sig);
    let primary_school = data.effect_by_sig(primary_sig).map_or(MagicSchool::Destruction, |m| m.school);
    let (primary_cast_sfx, _, _, _) = resolve_effect_sfx(&data, primary_sig, primary_school);
    let clip_path = spell_cast_anim_path(AnimPerspective::ThirdPerson, SpellCastRange::Target, false);
    let disable_ra = spell.disables_absorb_reflect();
    let ignores_los = spell.ignores_los();
    let cast_id = next_oblivion_cast_id();
    let mut launched = 0usize;
    for (eff_idx, eff) in spell.effects.iter().enumerate() {
        if eff.delivery != CastDelivery::OnTarget {
            continue;
        }
        let eff_school = data.effect_by_sig(eff.effect_sig).map_or(primary_school, |m| m.school);
        let cast = ProjectileCast {
            cast_id,
            caster,
            source: spell.form_id,
            kind: ActiveEffectSourceKind::Spell,
            origin,
            look_dir: dir,
            effectiveness,
            ignores_los,
            disable_reflect_absorb: disable_ra,
            magicka_cost,
        };
        launch_projectile(runtime, &mut events, &cast, eff, eff_idx, eff_school);
        launched += 1;
    }
    if launched > 0 {
        events.cast_requests.push(OblivionSpellCastRequest {
            cast_id,
            caster,
            spell_id: spell.form_id,
            school: primary_school,
            delivery: CastDelivery::OnTarget,
            perspective: AnimPerspective::ThirdPerson,
            clip_path,
            cast_sound_path: primary_cast_sfx.clone(),
            magicka_cost,
            origin: Some(origin),
        });
        events.sfx_requests.push(OblivionMagicSfxRequest {
            kind: MagicSfxKind::Cast,
            path: primary_cast_sfx,
            at: Some(origin),
        });
    }
    (launched, events)
}

/// Casts an Oblivion spell through [`OblivionMagicRuntime`], executing ALL 145
/// `MGEF`s via [`execute_effect`], enforcing mastery/Magicka/silence/24h Power
/// cooldowns, handling Reflect/Absorb/Resists on direct targets, and emitting
/// real `.kf`, `MGEF.MODL` NIF, `EFSH`, summon, bound-gear, and `sound\fx\spl\` events.
#[allow(clippy::too_many_arguments)]
pub fn cast_oblivion_spell(
    runtime: &mut OblivionMagicRuntime,
    character: &mut OblivionCharacterState,
    spell: &SpellDef,
    perspective: AnimPerspective,
    origin: [f32; 3],
    look_dir: [f32; 3],
    effectiveness: f32,
    direct_target: Option<&EffectActorSnapshot>,
    vfs: Option<&fnv_vfs::Vfs>,
    roll_reflect: f32,
    roll_absorb: f32,
) -> Result<(CastOutcome, MagicCastEvents), RuntimeCastError> {
    cast_spell_with_contact(runtime, character, spell, perspective, origin, look_dir,
        effectiveness, direct_target, vfs, roll_reflect, roll_absorb, false)
}

/// A physical touch on scenery has no actor snapshot. It can run a script,
/// but must never grant actor-only absorption, reflected damage or skill XP.
#[allow(clippy::too_many_arguments)]
pub fn cast_spell_with_contact(
    runtime: &mut OblivionMagicRuntime,
    character: &mut OblivionCharacterState,
    spell: &SpellDef,
    perspective: AnimPerspective,
    origin: [f32; 3],
    look_dir: [f32; 3],
    effectiveness: f32,
    direct_target: Option<&EffectActorSnapshot>,
    vfs: Option<&fnv_vfs::Vfs>,
    roll_reflect: f32,
    roll_absorb: f32,
    object_touch: bool,
) -> Result<(CastOutcome, MagicCastEvents), RuntimeCastError> {
    cast_with_owner(runtime, SpellCaster::Standalone(character), spell, perspective, origin,
        look_dir, effectiveness, direct_target, vfs, roll_reflect, roll_absorb, object_touch)
}

/// Standalone previews have only the character. Live spells also own the
/// game's actor values and must commit changes before the next effect.
pub enum SpellCaster<'a, 'data> {
    Standalone(&'a mut OblivionCharacterState),
    Player(&'a mut fnv_game::Game<'data>),
}

impl SpellCaster<'_, '_> {
    fn character(&mut self) -> Result<&mut OblivionCharacterState, RuntimeCastError> {
        match self {
            Self::Standalone(ch) => Ok(ch),
            Self::Player(game) => game.player.oblivion.as_mut().ok_or(RuntimeCastError::DataNotLoaded),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn cast_with_owner(
    runtime: &mut OblivionMagicRuntime,
    mut owner: SpellCaster<'_, '_>,
    spell: &SpellDef,
    perspective: AnimPerspective,
    origin: [f32; 3],
    look_dir: [f32; 3],
    effectiveness: f32,
    direct_target: Option<&EffectActorSnapshot>,
    vfs: Option<&fnv_vfs::Vfs>,
    roll_reflect: f32,
    roll_absorb: f32,
    object_touch: bool,
) -> Result<(CastOutcome, MagicCastEvents), RuntimeCastError> {
    let character = owner.character()?;
    if runtime.state.silenced {
        return Err(RuntimeCastError::Silenced);
    }
    if spell.spell_type == SpellType::Power && !runtime.state.can_use_greater_power(spell.form_id) {
        return Err(RuntimeCastError::PowerOnCooldown);
    }
    let data = runtime.data.clone().ok_or(RuntimeCastError::DataNotLoaded)?;

    use fnv_game::oblivion_magic::{MgefKind, TimedAttribute};
    use fnv_game::oblivion_rpg::OblivionAttribute;
    let timed_attribute = |item: &EffectItemDef| {
        spell.spell_type.is_player_castable() && item.delivery == CastDelivery::OnSelf
            && item.duration > 0 && matches!(MgefKind::from_sig(item.effect_sig),
                Some(MgefKind::FortifyAttribute | MgefKind::DrainAttribute))
    };
    let mut has_attributes = false;
    for item in spell.effects.iter().filter(|item| timed_attribute(item)) {
        if OblivionAttribute::from_av(item.actor_value).is_none() || data.effect_by_sig(item.effect_sig).is_none() {
            return Err(RuntimeCastError::InvalidAttribute);
        }
        has_attributes = true;
    }

    // Casting any spell breaks active Invisibility (`M6` + `GAP-18`).
    runtime.state.break_invisibility_on_action(false);

    let (_, spell_base_cost) = spell_dominant_school_and_base_cost(spell, &data);
    let hit_valid = direct_target.is_some();
    let outcome = cast_spell(character, spell, &data, effectiveness, hit_valid)?;
    if has_attributes {
        runtime.state.remove_timed_attributes(character, Some(spell.form_id));
    }
    if spell.spell_type == SpellType::Power {
        runtime.state.trigger_greater_power(spell.form_id);
    }
    // GAP-12: Telekinesis checks caster's own Spell Absorption (restoring Base Magicka Cost!).
    if spell.effects.iter().any(|e| e.effect_sig == *b"TELE") && !spell.disables_absorb_reflect() {
        let absorb = runtime.state.resists.absorb_pct();
        if absorb > 0.0 && roll_absorb * 100.0 < absorb {
            character.magicka = (character.magicka + spell_base_cost).min(character.max_magicka());
        }
    }
    runtime.sync_actor_from_character(character);
    let source_kind = match spell.spell_type {
        SpellType::Power | SpellType::LesserPower => ActiveEffectSourceKind::Power,
        SpellType::Ability => ActiveEffectSourceKind::Ability,
        SpellType::Disease => ActiveEffectSourceKind::Disease,
        SpellType::Poison => ActiveEffectSourceKind::Poison,
        SpellType::Spell => ActiveEffectSourceKind::Spell,
    };

    let mut events = MagicCastEvents::default();
    let primary_delivery = spell
        .effects
        .first()
        .map_or(CastDelivery::OnSelf, |e| e.delivery);
    let primary_sig = spell.effects.first().map_or([0; 4], |e| e.effect_sig);
    let (primary_cast_sfx, _, _, _) = resolve_effect_sfx(&data, primary_sig, outcome.school);
    let clip_path = spell_cast_anim_path(
        perspective,
        cast_range_for_delivery(primary_delivery),
        runtime.one_hand_weapon_out,
    );

    let cast_id = next_oblivion_cast_id();
    events.cast_requests.push(OblivionSpellCastRequest {
        cast_id,
        caster: runtime.actor.form_id,
        spell_id: spell.form_id,
        school: outcome.school,
        delivery: primary_delivery,
        perspective,
        clip_path,
        cast_sound_path: primary_cast_sfx.clone(),
        magicka_cost: outcome.magicka_cost,
        origin: None,
    });
    events.sfx_requests.push(OblivionMagicSfxRequest {
        kind: MagicSfxKind::Cast,
        path: primary_cast_sfx,
        at: Some(origin),
    });

    let caster_snapshot = runtime.actor.clone();
    let disable_ra = spell.disables_absorb_reflect();

    for (eff_idx, eff) in spell.effects.iter().enumerate() {
        let character = owner.character()?;
        let mgef = data.effect_by_sig(eff.effect_sig);
        let eff_school = mgef.map_or(outcome.school, |m| m.school);
        let cues = data.effect_cues(eff.effect_sig);
        let efsh = resolve_effect_shader_for_cast(&data, &cues, eff_school).cloned();
        let enchant_efsh = data.effect_shader(cues.enchant_shader_id).cloned();

        if let Some(sh) = efsh.as_ref() {
            events.efsh_requests.push(build_efsh_request(
                runtime.actor.form_id,
                sh,
                EfshUsage::Cast,
                (eff.duration as f32).max(1.0),
            ));
        }

        match eff.delivery {
            CastDelivery::OnTarget => {
                launch_projectile(runtime, &mut events, &ProjectileCast {
                    cast_id,
                    caster: runtime.actor.form_id, source: spell.form_id, kind: source_kind,
                    origin, look_dir, effectiveness: outcome.effectiveness,
                    ignores_los: spell.ignores_los(), disable_reflect_absorb: disable_ra,
                    magicka_cost: outcome.magicka_cost,
                }, eff, eff_idx, eff_school);
            }
            CastDelivery::OnSelf | CastDelivery::OnTouch => {
                let nif_path = resolve_effect_nif(mgef, eff_school);
                let (_, _, hit_sfx, area_sfx) = resolve_effect_sfx(&data, eff.effect_sig, eff_school);
                let target_snap = if eff.delivery == CastDelivery::OnSelf {
                    &caster_snapshot
                } else if let Some(t) = direct_target {
                    t
                } else if object_touch {
                    events.sfx_requests.push(OblivionMagicSfxRequest {
                        kind: MagicSfxKind::Hit, path: hit_sfx, at: Some(origin),
                    });
                    continue;
                } else {
                    // Whiffed OnTouch cast: fizzle cleanly without hitting caster.
                    events.sfx_requests.push(OblivionMagicSfxRequest {
                        kind: MagicSfxKind::Fail,
                        path: school_fail_sfx(eff_school).to_owned(),
                        at: Some(origin),
                    });
                    continue;
                };

                // Check Reflect / Absorb on hostile OnTouch hits via the single authoritative
                // defense pipeline shared with OnTarget projectiles (`GAP-12`, `P1-06`).
                let mut exec = if eff.delivery == CastDelivery::OnTouch {
                    match resolve_hostile_magic_hit(
                        eff_idx,
                        eff,
                        &data,
                        &caster_snapshot,
                        target_snap,
                        outcome.effectiveness,
                        spell_base_cost.max(outcome.magicka_cost),
                        disable_ra,
                        roll_reflect,
                        roll_absorb,
                    ) {
                        HostileHitResolution::Reflected {
                            caster_absorbed,
                            caster_magicka_restored,
                            outcome: reflected_exec,
                        } => {
                            if caster_absorbed {
                                character.magicka = (character.magicka + caster_magicka_restored)
                                    .min(character.max_magicka());
                                runtime.sync_actor_from_character(character);
                                continue;
                            }
                            apply_self_effect_outcome(
                                runtime,
                                character,
                                spell.form_id,
                                eff_school,
                                outcome.magicka_cost,
                                source_kind,
                                &reflected_exec,
                                false,
                            );
                            if let Some(sh) = efsh.as_ref() {
                                events.efsh_requests.push(build_efsh_request(
                                    caster_snapshot.form_id,
                                    sh,
                                    EfshUsage::Hit,
                                    (eff.duration as f32).max(1.0),
                                ));
                            }
                            events.sfx_requests.push(OblivionMagicSfxRequest {
                                kind: MagicSfxKind::Hit,
                                path: hit_sfx.clone(),
                                at: Some(origin),
                            });
                            events.impacts.push(OblivionMagicImpactEvent {
                                cast_id,
                                caster: target_snap.form_id,
                                target: caster_snapshot.form_id,
                                spell_id: spell.form_id,
                                position: origin,
                                effect_sig: eff.effect_sig,
                                school: eff_school,
                                nif_path,
                                efsh,
                                hit_sound_path: hit_sfx,
                                area_sound_path: area_sfx,
                                outcome: reflected_exec,
                            });
                            continue;
                        }
                        HostileHitResolution::Absorbed {
                            magicka_restored,
                            outcome: absorb_outcome,
                        } => {
                            if target_snap.form_id == caster_snapshot.form_id {
                                character.magicka = (character.magicka + magicka_restored)
                                    .min(character.max_magicka());
                                runtime.sync_actor_from_character(character);
                            }
                            if let Some(sh) = efsh.as_ref() {
                                events.efsh_requests.push(build_efsh_request(
                                    target_snap.form_id,
                                    sh,
                                    EfshUsage::Hit,
                                    (eff.duration as f32).max(1.0),
                                ));
                            }
                            events.sfx_requests.push(OblivionMagicSfxRequest {
                                kind: MagicSfxKind::Hit,
                                path: hit_sfx.clone(),
                                at: Some(origin),
                            });
                            events.impacts.push(OblivionMagicImpactEvent {
                                cast_id,
                                caster: runtime.actor.form_id,
                                target: target_snap.form_id,
                                spell_id: spell.form_id,
                                position: origin,
                                effect_sig: eff.effect_sig,
                                school: eff_school,
                                nif_path,
                                efsh,
                                hit_sound_path: hit_sfx,
                                area_sound_path: area_sfx,
                                outcome: absorb_outcome,
                            });
                            continue;
                        }
                        HostileHitResolution::Applied { outcome: applied } => applied,
                    }
                } else {
                    execute_effect(eff, &data, &caster_snapshot, target_snap, outcome.effectiveness)
                };
                if exec.script_effect_pending {
                    exec.script_effect_index = Some(eff_idx);
                }

                // M6 fix: For OnTouch AbsorbHealth/Magicka/Fatigue/Attribute/Skill, apply caster gains!
                if eff.delivery == CastDelivery::OnTouch {
                    if exec.caster_health_delta != 0.0 {
                        character.health = (character.health + exec.caster_health_delta).clamp(0.0, character.max_health);
                    }
                    if exec.caster_magicka_delta != 0.0 {
                        character.magicka = (character.magicka + exec.caster_magicka_delta).clamp(0.0, character.max_magicka());
                    }
                    if exec.caster_fatigue_delta != 0.0 {
                        character.fatigue = (character.fatigue + exec.caster_fatigue_delta).clamp(0.0, character.max_fatigue());
                    }
                    if !exec.caster_attribute_deltas.is_empty() || !exec.caster_skill_deltas.is_empty() {
                        let mut caster_buff = EffectExecOutcome {
                            kind: exec.kind,
                            sig: exec.sig,
                            effective_magnitude: exec.effective_magnitude,
                            duration_secs: exec.duration_secs,
                            is_temporary_modifier: true,
                            attribute_deltas: exec.caster_attribute_deltas.clone(),
                            skill_deltas: exec.caster_skill_deltas.clone(),
                            ..Default::default()
                        };
                        let _ = &mut caster_buff;
                        apply_self_effect_outcome(
                            runtime,
                            character,
                            spell.form_id,
                            eff_school,
                            outcome.magicka_cost,
                            source_kind,
                            &caster_buff,
                            false,
                        );
                    }
                }

                // Handle Conjuration summon spawn / replace.
                if let Some(sreq) = exec.summon_request.as_ref() {
                    if let Some(prev) = runtime.active_summon.take() {
                        events.summon_despawns.push(OblivionSummonDespawnRequest {
                            caster: prev.caster,
                            source_spell: prev.source_spell,
                            target_kind: prev.target_kind,
                            target_form_id: prev.target_form_id,
                            replaced_by_recast: true,
                        });
                    }
                    let anim_folder = resolve_summon_anim_folder(sreq.target_kind, &sreq.target_model_path);
                    let kf_clips = vfs
                        .map(|v| scan_creature_kf_clips(v, &anim_folder))
                        .unwrap_or_default();
                    let dur = sreq.duration_secs.max(1.0);
                    let _ = runtime.state.summon_target(
                        sreq.target_kind,
                        sreq.target_form_id,
                        spell.form_id,
                        dur,
                    );
                    runtime.active_summon = Some(OblivionSummonInstance {
                        caster: runtime.actor.form_id,
                        source_spell: spell.form_id,
                        target_kind: sreq.target_kind,
                        target_form_id: sreq.target_form_id,
                        target_edid: sreq.target_edid.clone(),
                        nif_path: sreq.target_model_path.clone(),
                        anim_folder: anim_folder.clone(),
                        kf_clips: kf_clips.clone(),
                        remaining_secs: dur,
                        allied_to_caster: true,
                    });
                    events.summon_spawns.push(OblivionSummonSpawnRequest {
                        cast_id,
                        caster: runtime.actor.form_id,
                        source_spell: spell.form_id,
                        target_kind: sreq.target_kind,
                        target_form_id: sreq.target_form_id,
                        target_edid: sreq.target_edid.clone(),
                        nif_path: sreq.target_model_path.clone(),
                        anim_folder,
                        kf_clips,
                        allied_to_caster: true,
                        duration_secs: dur,
                    });
                }

                // Handle Bound weapon / armor conjure & equip (real Daedric NIFs).
                if let Some(breq) = exec.bound_request.as_ref() {
                    let dur = breq.duration_secs.max(1.0);
                    let _ = runtime.state.conjure_bound_item(
                        breq.slot,
                        breq.item_form_id,
                        spell.form_id,
                        dur,
                    );
                    runtime.equipped_bound_nifs.insert(breq.slot, breq.model_paths.clone());
                    events.bound_equips.push(OblivionBoundEquipRequest {
                        caster: runtime.actor.form_id,
                        source_spell: spell.form_id,
                        slot: breq.slot,
                        item_form_id: breq.item_form_id,
                        item_edid: breq.item_edid.clone(),
                        nif_paths: breq.model_paths.clone(),
                        duration_secs: dur,
                    });
                    if let Some(sh) = enchant_efsh.as_ref().or(efsh.as_ref()) {
                        events.efsh_requests.push(build_efsh_request(
                            breq.item_form_id,
                            sh,
                            EfshUsage::EnchantedWeapon,
                            dur,
                        ));
                    }
                }

                if eff.delivery == CastDelivery::OnSelf {
                    // Preserve the delivered outcome for impacts and active-effect
                    // bookkeeping, but do not apply its Health gain a second time.
                    let delivered = exec.target_health_delta;
                    if let (SpellCaster::Player(game), Some(fnv_game::oblivion_magic::MgefKind::RestoreHealth)) =
                        (&mut owner, exec.kind)
                    {
                        fnv_game::functions::actor::restore_oblivion_health(game, FormId::PLAYER_REF, delivered);
                        exec.target_health_delta = 0.0;
                    }
                    if timed_attribute(eff) {
                        let attr = OblivionAttribute::from_av(eff.actor_value).expect("validated attribute");
                        let change = TimedAttribute::resolve(attr, &exec).ok_or(RuntimeCastError::InvalidAttribute)?;
                        runtime.state.start_timed_attribute(
                            owner.character()?, spell.form_id, eff_idx, source_kind, eff_school, outcome.magicka_cost, change,
                        );
                    } else {
                        apply_self_effect_outcome(
                            runtime, owner.character()?, spell.form_id, eff_school,
                            outcome.magicka_cost, source_kind, &exec, true,
                        );
                    }
                    exec.target_health_delta = delivered;
                    if exec.armor_rating_delta > 0.0 {
                        if let Some(sh) = efsh.as_ref() {
                            events.efsh_requests.push(build_efsh_request(
                                runtime.actor.form_id,
                                sh,
                                EfshUsage::Shield,
                                (eff.duration as f32).max(1.0),
                            ));
                        }
                    }
                }

                if let Some(sh) = efsh.as_ref() {
                    events.efsh_requests.push(build_efsh_request(
                        target_snap.form_id,
                        sh,
                        EfshUsage::Hit,
                        (eff.duration as f32).max(1.0),
                    ));
                }

                events.sfx_requests.push(OblivionMagicSfxRequest {
                    kind: MagicSfxKind::Hit,
                    path: hit_sfx.clone(),
                    at: Some(origin),
                });
                events.impacts.push(OblivionMagicImpactEvent {
                    cast_id,
                    caster: runtime.actor.form_id,
                    target: target_snap.form_id,
                    spell_id: spell.form_id,
                    position: origin,
                    effect_sig: eff.effect_sig,
                    school: eff_school,
                    nif_path,
                    efsh,
                    hit_sound_path: hit_sfx,
                    area_sound_path: area_sfx,
                    outcome: exec,
                });
            }
        }
    }

    Ok((outcome, events))
}

/// Drinks a potion (`ALCH`), enforcing Oblivion's mastery-scaled active potion
/// cap (`runtime.max_active_potions`, synced from `iMagicMaxPotions*`, defaulting
/// to `4`; supports overrides above `4` per `T103 M1`) and emitting
/// [`POTION_DRINK_SOUND_VFS`].
pub fn drink_oblivion_potion(
    runtime: &mut OblivionMagicRuntime,
    potion: &PotionDef,
) -> Result<(DrinkPotionOutcome, OblivionMagicSfxRequest), PotionError> {
    let data = runtime.data.as_ref().ok_or(PotionError::EmptyPotion)?;
    let cap = if runtime.max_active_potions > 0 {
        runtime.max_active_potions
    } else {
        fnv_game::oblivion_magic::MAX_ACTIVE_POTIONS
    };
    let out = runtime.state.drink_potion_with_cap(potion, data, cap)?;
    let sfx = OblivionMagicSfxRequest {
        kind: MagicSfxKind::PotionDrink,
        path: POTION_DRINK_SOUND_VFS.to_owned(),
        at: None,
    };
    Ok((out, sfx))
}

/// Coats the active weapon with a 1-charge alchemy poison and emits [`POISON_APPLY_SOUND_VFS`].
pub fn apply_oblivion_poison(
    runtime: &mut OblivionMagicRuntime,
    potion: &PotionDef,
) -> Option<OblivionMagicSfxRequest> {
    let data = runtime.data.as_ref()?;
    if runtime.state.apply_weapon_poison(potion, data) {
        Some(OblivionMagicSfxRequest {
            kind: MagicSfxKind::PoisonApply,
            path: POISON_APPLY_SOUND_VFS.to_owned(),
            at: None,
        })
    } else {
        None
    }
}

/// Resolves poison (1-charge), on-strike weapon enchantment charge drain,
/// Soul Trap capture hook, and Ghost immunity bypass (Magic / Enchanted / Bound).
pub fn on_weapon_strike_magic(
    runtime: &mut OblivionMagicRuntime,
    target: &EffectActorSnapshot,
    target_soul: SoulLevel,
    is_npc: bool,
    target_died: bool,
    is_bound_weapon: bool,
    is_silver_or_daedric: bool,
) -> WeaponStrikeMagicOutcome {
    let is_enchanted = runtime.equipped_weapon_enchant.is_some();
    let physical_bypasses_ghost = is_enchanted || is_bound_weapon || is_silver_or_daedric;

    let mut poison_outcome = None;
    let mut enchantment_outcomes = Vec::new();
    let mut charge_consumed = 0.0;
    let mut remaining_charge = 0.0;
    let mut efsh_requests = Vec::new();
    let mut sfx_requests = Vec::new();

    if let Some(data) = runtime.data.clone() {
        let caster_snap = runtime.actor.clone();

        if let Some(p_out) = runtime.state.consume_poison_hit(&data, &caster_snap, target) {
            sfx_requests.push(OblivionMagicSfxRequest {
                kind: MagicSfxKind::PoisonHit,
                path: if p_out.resisted_all {
                    POISON_FAIL_SOUND_VFS.to_owned()
                } else {
                    POISON_HIT_SOUND_VFS.to_owned()
                },
                at: None,
            });
            poison_outcome = Some(p_out);
        }

        if let Some(mut weapon_ench) = runtime.equipped_weapon_enchant.take() {
            if let Ok(strike) = runtime.state.strike_with_enchanted_weapon(
                &weapon_ench.enchantment,
                &mut weapon_ench.current_charge,
                &data,
                &caster_snap,
                target,
            ) {
                charge_consumed = strike.charge_consumed;
                remaining_charge = strike.remaining_charge;
                for exec in &strike.outcomes {
                    if let Some(sh) = data
                        .effect_shader(exec.vfx.enchant_shader_id)
                        .or_else(|| data.effect_shader(exec.vfx.effect_shader_id))
                    {
                        efsh_requests.push(build_efsh_request(
                            target.form_id,
                            sh,
                            EfshUsage::EnchantedWeapon,
                            exec.duration_secs.max(0.5),
                        ));
                    }
                    let school = exec.kind.map_or(MagicSchool::Destruction, |k| k.school());
                    let (_, _, hit_sfx, _) = resolve_effect_sfx(&data, exec.sig, school);
                    sfx_requests.push(OblivionMagicSfxRequest {
                        kind: MagicSfxKind::Hit,
                        path: hit_sfx,
                        at: None,
                    });
                }
                enchantment_outcomes = strike.outcomes;
            } else {
                remaining_charge = weapon_ench.current_charge;
            }
            runtime.item_charges.insert(weapon_ench.form_id, weapon_ench.current_charge);
            runtime.equipped_weapon_enchant = Some(weapon_ench);
        }
    }

    let soul_captured = if target_died && target.soul_trapped {
        Some(capture_soul(&mut runtime.soul_gems, target_soul, is_npc, true))
    } else {
        None
    };

    WeaponStrikeMagicOutcome {
        physical_bypasses_ghost,
        poison_outcome,
        enchantment_outcomes,
        charge_consumed,
        remaining_charge,
        soul_captured,
        efsh_requests,
        sfx_requests,
    }
}

/// Recomputes constant-effect apparel enchantments cleanly without double-counting.
pub fn recompute_oblivion_apparel_enchants(runtime: &mut OblivionMagicRuntime) {
    let Some(data) = runtime.data.clone() else {
        return;
    };
    let pairs: Vec<(FormId, &EnchantmentDef)> = runtime
        .equipped_apparel_enchants
        .iter()
        .map(|(&fid, ench)| (fid, ench))
        .collect();
    let _ = runtime.state.recompute_apparel_enchantments(&pairs, &data);
    runtime.actor.resists = runtime.state.resists;
    runtime.actor.weaknesses = runtime.state.weaknesses;
    runtime.actor.resist_normal_weapons = runtime.state.resist_normal_weapons;
    runtime.actor.reflect_damage = runtime.state.reflect_damage;
    runtime.actor.armor_rating_bonus = runtime.state.armor_rating_bonus;
    runtime.actor.encumbrance_bonus = runtime.state.encumbrance_bonus;
    runtime.actor.magicka_multiplier_bonus = runtime.state.magicka_multiplier_bonus;
    runtime.actor.chameleon = runtime.state.chameleon;
    runtime.actor.water_breathing = runtime.state.water_breathing;
    runtime.actor.water_walking = runtime.state.water_walking;
    runtime.actor.night_eye = runtime.state.night_eye;
}

/// Recharges the equipped enchanted weapon with the soul gem at `gem_index`
/// (reusable Azura's Star is emptied in place rather than removed).
pub fn recharge_oblivion_weapon(
    runtime: &mut OblivionMagicRuntime,
    gem_index: usize,
) -> Option<RechargeOutcome> {
    let weapon = runtime.equipped_weapon_enchant.as_mut()?;
    let gem = runtime.soul_gems.get_mut(gem_index)?;
    let out = recharge_weapon_with_gem(weapon.current_charge, weapon.max_charge, gem)?;
    weapon.current_charge = out.new_charge;
    let wid = weapon.form_id;
    let new_charge = out.new_charge;
    if out.gem_consumed {
        runtime.soul_gems.remove(gem_index);
    }
    runtime.item_charges.insert(wid, new_charge);
    Some(out)
}

/// Advances active magic effects, max-4 potion timers, summon expiry, bound-gear
/// expiry, Atronach-aware Magicka regen, and 24-hour Greater Power cooldowns.
pub fn advance_magic_timers(
    runtime: &mut OblivionMagicRuntime,
    mut character: Option<&mut OblivionCharacterState>,
    dt_secs: f32,
    game_dt_secs: f32,
    running: bool,
) -> MagicTickEvents {
    let mut events = MagicTickEvents::default();
    if dt_secs <= 0.0 || !dt_secs.is_finite() {
        return events;
    }

    let report = runtime.state.tick_timers(dt_secs);
    events.expired_effect_count = report.expired_effects.len();
    events.expired_potion_count = report.expired_potions.len();

    // M6 fix: Revert all expired temporary buffs/debuffs/flags cleanly!
    runtime.state.revert_batch(&report.expired_effects, character.as_deref_mut());

    if let Some(expired_sum) = report.expired_summon {
        if runtime.active_summon.as_ref().is_some_and(|s| s.source_spell == expired_sum.source_spell) {
            runtime.active_summon = None;
        }
        events.summon_despawns.push(OblivionSummonDespawnRequest {
            caster: runtime.actor.form_id,
            source_spell: expired_sum.source_spell,
            target_kind: expired_sum.target_kind,
            target_form_id: expired_sum.creature_id,
            replaced_by_recast: false,
        });
    } else if let Some(s) = runtime.active_summon.as_mut() {
        s.remaining_secs = (s.remaining_secs - dt_secs).max(0.0);
    }

    for expired_bound in report.expired_bound_items {
        runtime.equipped_bound_nifs.remove(&expired_bound.slot);
        events.bound_expires.push(OblivionBoundExpireRequest {
            caster: runtime.actor.form_id,
            source_spell: expired_bound.source_spell,
            slot: expired_bound.slot,
            item_form_id: expired_bound.item_id,
        });
    }

    if let Some(ch) = character {
        runtime.state.tick_regen_respecting_stunted(ch, dt_secs, running);
        runtime.sync_actor_from_character(ch);
    }
    runtime.state.tick_power_cooldowns(game_dt_secs);

    events
}

/// Advances active magic effects, potion timers, summon expiry, bound-gear expiry,
/// and 24-hour Greater Power cooldowns WITHOUT calling a duplicate regen writer.
/// Callers own vitals regen via `fnv_game::oblivion_living_world::tick_oblivion_vitals_guarded`.
pub fn advance_magic_timers_no_regen(
    runtime: &mut OblivionMagicRuntime,
    mut character: Option<&mut OblivionCharacterState>,
    dt_secs: f32,
    game_dt_secs: f32,
) -> MagicTickEvents {
    let mut events = MagicTickEvents::default();
    if dt_secs <= 0.0 || !dt_secs.is_finite() {
        return events;
    }

    let report = runtime.state.tick_timers(dt_secs);
    events.expired_effect_count = report.expired_effects.len();
    events.expired_potion_count = report.expired_potions.len();

    runtime.state.revert_batch(&report.expired_effects, character.as_deref_mut());

    if let Some(expired_sum) = report.expired_summon {
        if runtime.active_summon.as_ref().is_some_and(|s| s.source_spell == expired_sum.source_spell) {
            runtime.active_summon = None;
        }
        events.summon_despawns.push(OblivionSummonDespawnRequest {
            caster: runtime.actor.form_id,
            source_spell: expired_sum.source_spell,
            target_kind: expired_sum.target_kind,
            target_form_id: expired_sum.creature_id,
            replaced_by_recast: false,
        });
    } else if let Some(s) = runtime.active_summon.as_mut() {
        s.remaining_secs = (s.remaining_secs - dt_secs).max(0.0);
    }

    for expired_bound in report.expired_bound_items {
        runtime.equipped_bound_nifs.remove(&expired_bound.slot);
        events.bound_expires.push(OblivionBoundExpireRequest {
            caster: runtime.actor.form_id,
            source_spell: expired_bound.source_spell,
            slot: expired_bound.slot,
            item_form_id: expired_bound.item_id,
        });
    }

    if let Some(ch) = character {
        // Tick over-time Restore Health / Magicka / Fatigue for active timed potions
        // (`duration > 1`, since 1s worth of restoration applies immediately on drink).
        for pot in &runtime.state.active_potions {
            for eff in &pot.effects {
                if eff.duration <= 1 {
                    continue;
                }
                let mag = eff.magnitude as f32 * dt_secs;
                match fnv_game::oblivion_magic::MgefKind::from_sig(eff.effect_sig) {
                    Some(fnv_game::oblivion_magic::MgefKind::RestoreHealth) => {
                        ch.health = (ch.health + mag).clamp(0.0, ch.max_health);
                    }
                    Some(fnv_game::oblivion_magic::MgefKind::RestoreMagicka) => {
                        ch.magicka = (ch.magicka + mag).clamp(0.0, ch.max_magicka());
                    }
                    Some(fnv_game::oblivion_magic::MgefKind::RestoreFatigue) => {
                        ch.fatigue = (ch.fatigue + mag).clamp(0.0, ch.max_fatigue());
                    }
                    _ => {}
                }
            }
        }
        runtime.sync_actor_from_character(ch);
    }
    runtime.state.tick_power_cooldowns(game_dt_secs);

    events
}

/// Advances real `MGEF.MODL` projectiles and resolves impacts against `impact_target`.
pub fn advance_oblivion_projectiles(
    runtime: &mut OblivionMagicRuntime,
    dt_secs: f32,
    impact_target: Option<&EffectActorSnapshot>,
) -> ProjectileStepEvents {
    let mut events = ProjectileStepEvents::default();
    if dt_secs <= 0.0 || !dt_secs.is_finite() {
        return events;
    }
    let Some(data) = runtime.data.clone() else {
        return events;
    };
    let caster_snap = runtime.actor.clone();
    let pending = std::mem::take(&mut runtime.projectiles);
    let mut keep = Vec::with_capacity(pending.len());

    for mut proj in pending {
        proj.pos[0] += proj.vel[0] * dt_secs;
        proj.pos[1] += proj.vel[1] * dt_secs;
        proj.pos[2] += proj.vel[2] * dt_secs;
        proj.age_secs += dt_secs;

        if let Some(target_snap) = impact_target {
            let outcome = execute_effect(
                &proj.effect,
                &data,
                &caster_snap,
                target_snap,
                proj.effectiveness,
            );
            if let Some(sh) = proj.efsh.as_ref() {
                events.efsh_requests.push(build_efsh_request(
                    target_snap.form_id,
                    sh,
                    EfshUsage::Hit,
                    (proj.effect.duration as f32).max(1.0),
                ));
            }
            events.sfx_requests.push(OblivionMagicSfxRequest {
                kind: if proj.area_radius > 0.0 {
                    MagicSfxKind::Area
                } else {
                    MagicSfxKind::Hit
                },
                path: if proj.area_radius > 0.0 {
                    proj.area_sound_path.clone()
                } else {
                    proj.hit_sound_path.clone()
                },
                at: Some(proj.pos),
            });
            events.impacts.push(OblivionMagicImpactEvent {
                cast_id: proj.cast_id,
                caster: proj.caster,
                target: target_snap.form_id,
                spell_id: proj.spell_id,
                position: proj.pos,
                effect_sig: proj.effect.effect_sig,
                school: proj.school,
                nif_path: proj.nif_path,
                efsh: proj.efsh,
                hit_sound_path: proj.hit_sound_path,
                area_sound_path: proj.area_sound_path,
                outcome,
            });
        } else if proj.age_secs >= MAX_PROJECTILE_LIFETIME_SECS {
            // Expired projectile with no hit: fizzle cleanly without hitting caster.
            events.sfx_requests.push(OblivionMagicSfxRequest {
                kind: MagicSfxKind::Fail,
                path: school_fail_sfx(proj.school).to_owned(),
                at: Some(proj.pos),
            });
        } else {
            keep.push(proj);
        }
    }
    runtime.projectiles = keep;
    events
}

/// Serializable snapshot of live Oblivion magic runtime state (zero Bevy `Entity` IDs)
/// persisted via [`SAVE_HOOK`] and synchronized with `Game::player.oblivion_magic`
/// so `M/magic.rs`, `M/stats.rs`, and native saves share one authoritative source.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OblivionMagicRuntimeSnapshot {
    pub active_spell: Option<FormId>,
    pub summon: Option<OblivionSummonInstance>,
    pub pending_reanimates: Vec<(FormId, u32)>,
    pub bound_nifs: BTreeMap<BoundSlot, Vec<String>>,
    pub state: OblivionMagicState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equipped_weapon_form: Option<u32>,
    #[serde(default)]
    pub equipped_weapon_charge: f32,
    #[serde(default)]
    pub equipped_weapon_max_charge: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub item_charges: Vec<(u32, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub item_instance_charges: Vec<(u32, u32, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_item_enchants: Vec<(u32, CustomEnchantAttachment)>,
    #[serde(default)]
    pub custom_defs_version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_spells: Vec<SpellDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_potions: Vec<PotionDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_enchantments: Vec<EnchantmentDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub soul_gems: Vec<InventorySoulGem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub soul_trapped_actors: Vec<(u32, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paralyzed_actors: Vec<(u32, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ai_effect_actors: Vec<(u32, MagicAiEvent, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub charm_casters: Vec<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_resource_timers: Vec<(u32, f32)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_resist_normal_weapons: Vec<(u32, ActiveRsnwEffect)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_frenzies: Vec<(u32, ActiveFrenzyEffect)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_resolved_abilities: Vec<(u32, ResolvedActorAbilities)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub race: Option<PlayableRace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub birthsign: Option<BirthsignKind>,
    #[serde(default)]
    pub max_active_potions: usize,
    #[serde(default)]
    pub recharge_gold_mult: f32,
}

/// Captures a pure, entity-free snapshot of `runtime`.
pub fn snapshot_oblivion_magic_state(runtime: &OblivionMagicRuntime) -> OblivionMagicRuntimeSnapshot {
    snapshot_oblivion_magic_state_with_actors(runtime, None)
}

/// Captures both `OblivionMagicRuntime` and active per-actor magic effect timers.
pub fn snapshot_oblivion_magic_state_with_actors(
    runtime: &OblivionMagicRuntime,
    actor_effects: Option<&OblivionMagicActorEffects>,
) -> OblivionMagicRuntimeSnapshot {
    let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
    let mut item_charges: Vec<(u32, f32)> = runtime
        .item_charges
        .iter()
        .map(|(&fid, &c)| (fid.0, finite(c)))
        .collect();
    if let Some(w) = runtime.equipped_weapon_enchant.as_ref() {
        let cur = finite(w.current_charge);
        if let Some(slot) = item_charges.iter_mut().find(|(id, _)| *id == w.form_id.0) {
            slot.1 = cur;
        } else {
            item_charges.push((w.form_id.0, cur));
        }
    }
    item_charges.sort_by_key(|&(id, _)| id);
    let mut item_instance_charges: Vec<(u32, u32, f32)> = runtime
        .item_instance_charges
        .iter()
        .map(|(&(fid, inst), &c)| (fid.0, inst, finite(c)))
        .collect();
    item_instance_charges.sort_by_key(|&(fid, inst, _)| (fid, inst));
    let mut custom_item_enchants: Vec<(u32, CustomEnchantAttachment)> = runtime
        .custom_item_enchants
        .iter()
        .map(|(&fid, att)| (fid.0, att.clone()))
        .collect();
    custom_item_enchants.sort_by_key(|(fid, _)| *fid);
    let mut custom_spells: Vec<SpellDef> = runtime.custom_spells.values().cloned().collect();
    custom_spells.sort_by_key(|s| s.form_id.0);
    let mut custom_potions: Vec<PotionDef> = runtime.custom_potions.values().cloned().collect();
    custom_potions.sort_by_key(|p| p.form_id.0);
    let mut custom_enchantments: Vec<EnchantmentDef> =
        runtime.custom_enchantments.values().cloned().collect();
    custom_enchantments.sort_by_key(|e| e.form_id.0);
    // Preserve exact positional order of `soul_gems` (indexed positionally by soul-gem
    // operations) and FIFO order of `pending_reanimates` across save/reload round-trips.
    let soul_gems = runtime.soul_gems.clone();
    let pending_reanimates = actor_effects
        .map(|a| a.pending_reanimates.clone())
        .unwrap_or_default();
    let mut charm_casters: Vec<(u32, u32)> = actor_effects
        .into_iter()
        .flat_map(|ae| ae.charm_casters.iter())
        .map(|(actor, caster)| (actor.0, caster.0))
        .collect();
    charm_casters.sort_by_key(|&(actor, caster)| (actor, caster));
    let (
        mut soul_trapped_actors,
        mut paralyzed_actors,
        mut ai_effect_actors,
        mut target_resource_timers,
        mut target_resist_normal_weapons,
        mut active_frenzies,
        mut target_resolved_abilities,
    ) = match actor_effects {
        Some(ae) => (
            ae.soul_trapped.iter().map(|(&id, &t)| (id.0, finite(t))).collect(),
            ae.paralyzed.iter().map(|(&id, &t)| (id.0, finite(t))).collect(),
            ae.ai_effects.iter().map(|(&id, &(ev, t))| (id.0, ev, finite(t))).collect(),
            ae.target_resource_timers.iter().map(|(&id, &t)| (id.0, finite(t))).collect(),
            ae.target_resist_normal_weapons
                .iter()
                .flat_map(|(&id, list)| {
                    list.iter().filter(|e| e.remaining_secs > 0.0 && e.magnitude > 0.0).map(move |e| {
                        (
                            id.0,
                            ActiveRsnwEffect {
                                source_spell: e.source_spell,
                                magnitude: finite(e.magnitude),
                                remaining_secs: finite(e.remaining_secs),
                            },
                        )
                    })
                })
                .collect(),
            ae.active_frenzies
                .iter()
                .flat_map(|(&id, list)| {
                    list.iter().filter(|e| e.remaining_secs > 0.0).map(move |e| {
                        (
                            id.0,
                            ActiveFrenzyEffect {
                                source_spell: e.source_spell,
                                remaining_secs: finite(e.remaining_secs),
                            },
                        )
                    })
                })
                .collect(),
            ae.target_resolved_abilities
                .iter()
                .map(|(&id, entry)| (id.0, entry.clone()))
                .collect(),
        ),
        None => (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new()),
    };
    soul_trapped_actors.sort_by_key(|&(id, _)| id);
    paralyzed_actors.sort_by_key(|&(id, _)| id);
    ai_effect_actors.sort_by_key(|&(id, _, _)| id);
    target_resource_timers.sort_by_key(|&(id, _)| id);
    target_resist_normal_weapons.sort_by_key(|&(id, e)| {
        (
            id,
            e.source_spell.0,
            e.magnitude.to_bits(),
            e.remaining_secs.to_bits(),
        )
    });
    active_frenzies.sort_by_key(|&(id, e)| (id, e.source_spell.0, e.remaining_secs.to_bits()));
    target_resolved_abilities.sort_by_key(|(id, _)| *id);
    let mut state = runtime.state.clone();
    for eff in &mut state.active_effects {
        if !eff.remaining_secs.is_finite() {
            eff.remaining_secs = 0.0;
        }
    }
    if let Some(s) = state.active_summon.as_mut() {
        if !s.remaining_secs.is_finite() {
            s.remaining_secs = 0.0;
        }
    }
    for b in state.bound_items.values_mut() {
        if !b.remaining_secs.is_finite() {
            b.remaining_secs = 0.0;
        }
    }
    for p in &mut state.active_potions {
        if !p.remaining_secs.is_finite() {
            p.remaining_secs = 0.0;
        }
    }
    OblivionMagicRuntimeSnapshot {
        active_spell: None,
        summon: runtime.active_summon.clone(),
        pending_reanimates,
        bound_nifs: runtime.equipped_bound_nifs.clone(),
        state,
        equipped_weapon_form: runtime.equipped_weapon_enchant.as_ref().map(|w| w.form_id.0),
        equipped_weapon_charge: runtime
            .equipped_weapon_enchant
            .as_ref()
            .map_or(0.0, |w| finite(w.current_charge)),
        equipped_weapon_max_charge: runtime
            .equipped_weapon_enchant
            .as_ref()
            .map_or(0.0, |w| finite(w.max_charge)),
        item_charges,
        item_instance_charges,
        custom_item_enchants,
        custom_defs_version: CUSTOM_DEFS_VERSION,
        custom_spells,
        custom_potions,
        custom_enchantments,
        soul_gems,
        soul_trapped_actors,
        paralyzed_actors,
        ai_effect_actors,
        charm_casters,
        target_resource_timers,
        target_resist_normal_weapons,
        active_frenzies,
        target_resolved_abilities,
        race: runtime.race,
        birthsign: runtime.birthsign,
        max_active_potions: runtime.max_active_potions,
        recharge_gold_mult: runtime.recharge_gold_mult,
    }
}

/// Hydrates per-actor magic effects (`OblivionMagicActorEffects`) from a persisted snapshot,
/// preserving independent per-effect `RSNW` lifetimes across save/reload.
pub fn hydrate_oblivion_magic_actor_effects(
    ae: &mut OblivionMagicActorEffects,
    snap: &OblivionMagicRuntimeSnapshot,
) {
    ae.pending_reanimates.clone_from(&snap.pending_reanimates);
    ae.soul_trapped = snap
        .soul_trapped_actors
        .iter()
        .filter(|&&(_, t)| t > 0.0)
        .map(|&(id, t)| (FormId(id), t))
        .collect();
    ae.paralyzed = snap
        .paralyzed_actors
        .iter()
        .filter(|&&(_, t)| t > 0.0)
        .map(|&(id, t)| (FormId(id), t))
        .collect();
    ae.ai_effects = snap
        .ai_effect_actors
        .iter()
        .filter(|&&(_, _, t)| t > 0.0)
        .map(|&(id, ev, t)| (FormId(id), (ev, t)))
        .collect();
    ae.charm_casters = snap.charm_casters.iter()
        .map(|&(actor, caster)| (FormId(actor), FormId(caster))).collect();
    ae.target_resource_timers = snap
        .target_resource_timers
        .iter()
        .filter(|&&(_, t)| t > 0.0)
        .map(|&(id, t)| (FormId(id), t))
        .collect();
    ae.target_resist_normal_weapons.clear();
    for &(id, eff) in &snap.target_resist_normal_weapons {
        if eff.remaining_secs.is_finite()
            && eff.remaining_secs > 0.0
            && eff.magnitude.is_finite()
            && eff.magnitude > 0.0
        {
            ae.target_resist_normal_weapons
                .entry(FormId(id))
                .or_default()
                .push(eff);
        }
    }
    ae.active_frenzies.clear();
    for &(id, eff) in &snap.active_frenzies {
        if eff.remaining_secs.is_finite() && eff.remaining_secs > 0.0 {
            ae.active_frenzies
                .entry(FormId(id))
                .or_default()
                .push(eff);
        }
    }
    ae.target_resolved_abilities = snap
        .target_resolved_abilities
        .iter()
        .map(|(id, entry)| (FormId(*id), entry.clone()))
        .collect();
}

/// Hydrates `runtime` from a persisted snapshot, dropping stale disposable
/// render/projectile handles and forcing equipment hash resync.
pub fn hydrate_oblivion_magic_state(
    runtime: &mut OblivionMagicRuntime,
    snap: &OblivionMagicRuntimeSnapshot,
) {
    // Restore persistent custom definitions FIRST, before resolving equipped items or active spell!
    runtime.custom_spells = snap
        .custom_spells
        .iter()
        .map(|sp| (sp.form_id, sp.clone()))
        .collect();
    runtime.custom_potions = snap
        .custom_potions
        .iter()
        .map(|pot| (pot.form_id, pot.clone()))
        .collect();
    runtime.custom_enchantments = snap
        .custom_enchantments
        .iter()
        .map(|en| (en.form_id, en.clone()))
        .collect();
    runtime.merge_custom_defs_into_data();
    runtime.state = snap.state.clone();
    runtime.item_charges = snap
        .item_charges
        .iter()
        .map(|&(id, c)| (FormId(id), c.max(0.0)))
        .collect();
    runtime.item_instance_charges = snap
        .item_instance_charges
        .iter()
        .map(|&(id, inst, c)| ((FormId(id), inst), c.max(0.0)))
        .collect();
    runtime.custom_item_enchants = snap
        .custom_item_enchants
        .iter()
        .map(|(id, att)| (FormId(*id), att.clone()))
        .collect();
    runtime.soul_gems = snap.soul_gems.clone();
    runtime.race = snap.race;
    runtime.birthsign = snap.birthsign;
    runtime.last_origin_applied = Some((snap.race, snap.birthsign));
    runtime.last_origin_lo_key = None;
    if snap.max_active_potions > 0 {
        runtime.max_active_potions = snap.max_active_potions;
    }
    if snap.recharge_gold_mult.is_finite() && snap.recharge_gold_mult >= 0.0 {
        runtime.recharge_gold_mult = snap.recharge_gold_mult;
    }
    runtime.projectiles.clear();
    runtime.active_summon.clone_from(&snap.summon);
    runtime.equipped_bound_nifs.clone_from(&snap.bound_nifs);
    runtime.last_synced_equip_hash = 0;
    runtime.last_vitals_tick_secs = None;
    if let Some(wf) = snap.equipped_weapon_form {
        runtime
            .item_charges
            .entry(FormId(wf))
            .or_insert(snap.equipped_weapon_charge.max(0.0));
        if let Some(ench) = runtime
            .equipped_weapon_enchant
            .as_mut()
            .filter(|w| w.form_id.0 == wf)
        {
            let max_c = snap.equipped_weapon_max_charge.max(1.0);
            ench.max_charge = max_c;
            ench.current_charge = snap.equipped_weapon_charge.clamp(0.0, max_c);
        }
    }
}

/// Clears all stale runtime magic state on New Game, Load, or profile switch.
pub fn reset_oblivion_magic_runtime(runtime: &mut OblivionMagicRuntime) {
    runtime.state = OblivionMagicState::default();
    runtime.actor = EffectActorSnapshot::default();
    runtime.projectiles.clear();
    runtime.active_summon = None;
    runtime.equipped_bound_nifs.clear();
    runtime.equipped_weapon_enchant = None;
    runtime.equipped_apparel_enchants.clear();
    runtime.item_charges.clear();
    runtime.item_instance_charges.clear();
    runtime.custom_item_enchants.clear();
    runtime.custom_spells.clear();
    runtime.custom_potions.clear();
    runtime.custom_enchantments.clear();
    runtime.soul_gems.clear();
    runtime.race = None;
    runtime.birthsign = None;
    runtime.last_origin_applied = None;
    runtime.last_origin_lo_key = None;
    runtime.last_synced_equip_hash = 0;
    runtime.carried_weight = 0.0;
    runtime.last_vitals_tick_secs = None;
}

/// Save hook persisting live Oblivion magic runtime state into `EngineSnapshot::extra`.
pub const SAVE_HOOK: nvf_play::save::SaveHook = nvf_play::save::SaveHook {
    key: "oblivion_magic_v1",
    save: save_oblivion_magic_hook,
    load: load_oblivion_magic_hook,
    remap: Some(remap_oblivion_magic_hook),
};

/// Concrete single-format JSON boundary for [`OblivionMagicRuntimeSnapshot`] so
/// `nvf-oblivion` only monomorphizes `serde_json::to_vec` / `from_slice` once (instead of
/// duplicating `Value` `MapDeserializer`/`SeqDeserializer`/`Serializer` + `StrRead`).
pub(crate) fn magic_snapshot_to_vec(
    snap: &OblivionMagicRuntimeSnapshot,
) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(snap)
}

pub(crate) fn magic_snapshot_from_slice(
    bytes: &[u8],
) -> Result<OblivionMagicRuntimeSnapshot, serde_json::Error> {
    serde_json::from_slice(bytes)
}

pub(crate) fn magic_snapshot_to_value(
    snap: &OblivionMagicRuntimeSnapshot,
) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::from_slice(&magic_snapshot_to_vec(snap)?)
}

pub(crate) fn magic_snapshot_from_value(
    value: &serde_json::Value,
) -> Result<OblivionMagicRuntimeSnapshot, serde_json::Error> {
    magic_snapshot_from_slice(&serde_json::to_vec(value)?)
}

fn save_oblivion_magic_hook(world: &World) -> Option<serde_json::Value> {
    if !nvf_assets::data::oblivion_game() {
        return None;
    }
    let runtime = world.get_resource::<OblivionMagicRuntime>()?;
    let actor_effects = world.get_resource::<OblivionMagicActorEffects>();
    let mut snap = snapshot_oblivion_magic_state_with_actors(runtime, actor_effects);
    snap.active_spell = world.get_resource::<crate::oblivion_menu::OblivionMenuState>()
        .and_then(|menu| menu.active_spell);
    magic_snapshot_to_value(&snap).ok()
}

fn sanitize_magic_snapshot_json(value: &mut serde_json::Value) {
    // Backward compatibility for saves written when permanent Disease active effects
    // stored `remaining_secs: f32::INFINITY` (serialized to JSON `null`, `B60`).
    if let Some(state) = value.get_mut("state").and_then(|v| v.as_object_mut()) {
        if let Some(effects) = state.get_mut("active_effects").and_then(|v| v.as_array_mut()) {
            for eff in effects {
                if let Some(rem) = eff.get_mut("remaining_secs") {
                    if rem.is_null() {
                        *rem = serde_json::json!(0.0);
                    }
                }
            }
        }
        if let Some(potions) = state.get_mut("active_potions").and_then(|v| v.as_array_mut()) {
            for pot in potions {
                if let Some(rem) = pot.get_mut("remaining_secs") {
                    if rem.is_null() {
                        *rem = serde_json::json!(0.0);
                    }
                }
            }
        }
        if let Some(summon) = state.get_mut("active_summon").and_then(|v| v.as_object_mut()) {
            if let Some(rem) = summon.get_mut("remaining_secs") {
                if rem.is_null() {
                    *rem = serde_json::json!(0.0);
                }
            }
        }
        if let Some(bounds) = state.get_mut("bound_items").and_then(|v| v.as_object_mut()) {
            for item in bounds.values_mut() {
                if let Some(rem) = item.get_mut("remaining_secs") {
                    if rem.is_null() {
                        *rem = serde_json::json!(0.0);
                    }
                }
            }
        }
    }
}

fn load_oblivion_magic_hook(world: &mut World, value: &serde_json::Value) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    let mut sanitized = value.clone();
    sanitize_magic_snapshot_json(&mut sanitized);
    let snap = match magic_snapshot_from_value(&sanitized) {
        Ok(s) => s,
        Err(err) => {
            warn!("oblivion_magic: failed to deserialize oblivion_magic_v1 snapshot: {err}");
            return;
        }
    };
    if let Some(mut runtime) = world.get_resource_mut::<OblivionMagicRuntime>() {
        hydrate_oblivion_magic_state(&mut runtime, &snap);
    }
    if !snap.custom_potions.is_empty() {
        if let Some(mut cache) =
            world.get_resource_mut::<crate::oblivion_menu::OblivionMenuCache>()
        {
            for pot in &snap.custom_potions {
                cache.magic.potions.insert(pot.form_id, pot.clone());
            }
        }
    }
    if let Some(mut menu) = world.get_resource_mut::<crate::oblivion_menu::OblivionMenuState>() {
        menu.active_spell = snap.active_spell;
    }
    if let Some(mut ae) = world.get_resource_mut::<OblivionMagicActorEffects>() {
        hydrate_oblivion_magic_actor_effects(&mut ae, &snap);
    }
    if world.contains_resource::<ScriptState>() {
        world.resource_scope(|world, mut script: Mut<ScriptState>| {
            if let Some(rt) = script.rt.as_mut() {
                rt.game.player.oblivion_magic = Some(snap.state.clone());
                if let Some(ae) = world.get_resource::<OblivionMagicActorEffects>() {
                    sync_charm_disposition(ae, &mut rt.game);
                }
            }
        });
    }
}

fn remap_u32_in_place(id: &mut u32, remap: &fnv_save::PluginRemap) {
    if is_custom_magic_id(*id) {
        return;
    }
    if let Some(mapped) = remap.map(*id) {
        *id = mapped;
    }
}

/// Remaps an optional `FormId` reference, dropping it (`None`) when its owning plugin
/// is missing from the current load order so reused slots never alias unrelated plugins.
fn remap_opt_form_or_drop(slot: &mut Option<FormId>, remap: &fnv_save::PluginRemap) {
    let Some(fid) = *slot else {
        return;
    };
    if is_custom_magic_id(fid.0) {
        return;
    }
    *slot = remap.map(fid.0).map(FormId);
}

pub(crate) fn remap_oblivion_magic_hook(value: &mut serde_json::Value, remap: &fnv_save::PluginRemap) {
    let Ok(mut snap) = magic_snapshot_from_value(value) else {
        return;
    };
    for slot in [&mut snap.active_spell, &mut snap.state.race_id, &mut snap.state.birthsign_id] {
        remap_opt_form_or_drop(slot, remap);
    }
    if let Some(sum) = &mut snap.summon {
        for id in [&mut sum.caster, &mut sum.source_spell, &mut sum.target_form_id] {
            remap_u32_in_place(&mut id.0, remap);
        }
    }
    for (id, _) in &mut snap.pending_reanimates {
        remap_u32_in_place(&mut id.0, remap);
    }
    for (id, _) in &mut snap.target_resource_timers {
        remap_u32_in_place(id, remap);
    }
    for (id, eff) in &mut snap.target_resist_normal_weapons {
        remap_u32_in_place(id, remap);
        remap_u32_in_place(&mut eff.source_spell.0, remap);
    }
    for (id, entry) in &mut snap.target_resolved_abilities {
        remap_u32_in_place(id, remap);
        remap_u32_in_place(&mut entry.base_form_id.0, remap);
        for spell_id in &mut entry.abilities {
            remap_u32_in_place(&mut spell_id.0, remap);
        }
    }
    for effect in &mut snap.state.apparel_enchant_effects {
        remap_u32_in_place(&mut effect.source.0, remap);
    }
    if let Some(wf) = snap.equipped_weapon_form.as_mut() {
        remap_u32_in_place(wf, remap);
    }
    for (id, _) in &mut snap.item_charges {
        remap_u32_in_place(id, remap);
    }
    for (id, att) in &mut snap.custom_item_enchants {
        remap_u32_in_place(id, remap);
        remap_u32_in_place(&mut att.enchant_id.0, remap);
    }
    for gem in &mut snap.soul_gems {
        remap_u32_in_place(&mut gem.form_id.0, remap);
    }
    for (id, _) in &mut snap.soul_trapped_actors {
        remap_u32_in_place(id, remap);
    }
    for (id, _) in &mut snap.paralyzed_actors {
        remap_u32_in_place(id, remap);
    }
    for (id, _, _) in &mut snap.ai_effect_actors {
        remap_u32_in_place(id, remap);
    }
    for (actor, caster) in &mut snap.charm_casters {
        remap_u32_in_place(actor, remap);
        remap_u32_in_place(caster, remap);
    }
    for (id, eff) in &mut snap.active_frenzies {
        remap_u32_in_place(id, remap);
        remap_u32_in_place(&mut eff.source_spell.0, remap);
    }
    for eff in &mut snap.state.active_effects {
        remap_u32_in_place(&mut eff.source.0, remap);
    }
    let remapped_cooldowns = snap
        .state
        .power_cooldowns
        .iter()
        .filter_map(|(&fid, &rem)| {
            if is_custom_magic_id(fid.0) {
                Some((fid, rem))
            } else {
                remap.map(fid.0).map(|mapped| (FormId(mapped), rem))
            }
        })
        .collect();
    snap.state.power_cooldowns = remapped_cooldowns;
    for bound in snap.state.bound_items.values_mut() {
        remap_u32_in_place(&mut bound.item_id.0, remap);
        remap_u32_in_place(&mut bound.source_spell.0, remap);
    }
    if let Some(sum) = snap.state.active_summon.as_mut() {
        remap_u32_in_place(&mut sum.creature_id.0, remap);
        remap_u32_in_place(&mut sum.source_spell.0, remap);
    }
    for pot in &mut snap.state.active_potions {
        remap_u32_in_place(&mut pot.potion_id.0, remap);
    }
    if let Some(p) = snap.state.active_poison.as_mut() {
        remap_u32_in_place(&mut p.potion_id.0, remap);
    }
    if let Ok(encoded) = magic_snapshot_to_value(&snap) {
        *value = encoded;
    }
}

/// Returns the GMST key matching `alchemy_skill` mastery tier for `iMagicMaxPotions*`.
pub fn max_potions_gmst_for_skill(alchemy_skill: u8) -> &'static str {
    match alchemy_skill {
        0..=24 => "iMagicMaxPotionsNovice",
        25..=49 => "iMagicMaxPotionsApprentice",
        50..=74 => "iMagicMaxPotionsJourneyman",
        75..=99 => "iMagicMaxPotionsExpert",
        _ => "iMagicMaxPotionsMaster",
    }
}

// ---- Bevy Plugin & Systems (all strictly gated on `oblivion_game()`) ---------

/// Plugin installing Oblivion magic runtime resources, messages, and systems.
/// Every system is strictly gated on [`nvf_assets::data::oblivion_game`].
pub struct OblivionMagicPlugin;

fn in_playing_or_menu(state: Option<Res<State<PlayState>>>) -> bool {
    state.is_some_and(|s| matches!(s.get(), PlayState::Playing | PlayState::Menu))
}

impl Plugin for OblivionMagicPlugin {
    fn build(&self, app: &mut App) {
        nvf_play::save::add_save_hook(app, SAVE_HOOK);
        app.init_resource::<OblivionMagicRuntime>()
            .init_resource::<OblivionMagicActorEffects>()
            .add_message::<OblivionSpellCastRequest>()
            .add_message::<OblivionMagicProjectileSpawn>()
            .add_message::<OblivionMagicProjectileImpact>()
            .add_message::<OblivionMagicImpactEvent>()
            .add_message::<OblivionEfshVisualRequest>()
            .add_message::<OblivionSummonSpawnRequest>()
            .add_message::<OblivionSummonSpawned>()
            .add_message::<OblivionSummonDespawnRequest>()
            .add_message::<OblivionBoundEquipRequest>()
            .add_message::<OblivionBoundExpireRequest>()
            .add_message::<OblivionMagicSfxRequest>()
            .add_message::<OblivionPotionDrinkRequest>()
            .add_message::<drink::CheckedDrink>()
            .add_message::<OblivionPoisonApplyRequest>()
            .add_message::<OblivionWeaponRechargeRequest>()
            .add_message::<OblivionStaffCastRequest>()
            .add_systems(
                Update,
                (
                    init_oblivion_magic_data
                        .in_set(PlaySet::Input)
                        .run_if(in_playing_or_menu)
                        .run_if(nvf_assets::data::oblivion_game),
                    sync_oblivion_magic_equipment
                        .in_set(PlaySet::Input)
                        .after(init_oblivion_magic_data)
                        .run_if(in_state(PlayState::Playing))
                        .run_if(nvf_assets::data::oblivion_game)
                        .run_if(crate::world_unheld),
                ),
            )
            .add_systems(
                Update,
                (
                    process_oblivion_magic_item_requests
                        .in_set(PlaySet::Activation)
                        .run_if(in_playing_or_menu)
                        .run_if(nvf_assets::data::oblivion_game),
                    (
                        tick_magic_timers,
                        step_oblivion_projectiles,
                        capture_souls_on_actor_deaths,
                    )
                        .chain()
                        .in_set(PlaySet::Activation)
                        .after(process_oblivion_magic_item_requests)
                        .run_if(in_state(PlayState::Playing))
                        .run_if(nvf_assets::data::oblivion_game)
                        .run_if(crate::world_unheld),
                ),
            );
    }
}

fn init_oblivion_magic_data(
    mut runtime: ResMut<OblivionMagicRuntime>,
    play_world: Option<Res<PlayWorld>>,
    control: Option<Res<PlayerControl>>,
    mut script: Option<ResMut<ScriptState>>,
    gmsts: Option<Res<crate::oblivion_gmsts::OblivionGmsts>>,
) {
    if let Some(ctrl) = control {
        runtime.one_hand_weapon_out = ctrl.weapon_out && ctrl.pov == Pov::First;
    }
    if let Some(g) = gmsts.as_deref() {
        let alchemy_skill = script
            .as_deref()
            .and_then(|s| s.rt.as_ref())
            .and_then(|rt| rt.game.player.oblivion.as_ref())
            .map_or(0, |ch| ch.skill(fnv_game::oblivion_rpg::OblivionSkill::Alchemy));
        let key = max_potions_gmst_for_skill(alchemy_skill);
        let fallback = g.int_or("iMagicMaxPotionsNovice", 4).max(1);
        runtime.max_active_potions = g.int_or(key, fallback).max(1) as usize;
        runtime.recharge_gold_mult = g.float_or("fRechargeGoldMult", 1.0).max(0.0);
        runtime.difficulty_damage_mult = g
            .float_or("fDifficultyDamageMultiplier", F_DIFFICULTY_DAMAGE_MULT)
            .max(1.0);
        runtime.timescale = g.float_or("fTimeScale", 30.0).max(0.0);
        let base_speed = g.float_or(
            "fMagicProjectileBaseSpeed",
            fnv_oblivion::magic::DEFAULT_PROJECTILE_SPEED,
        );
        runtime.projectile_base_speed = if base_speed.is_finite() && base_speed > 0.0 {
            base_speed
        } else {
            fnv_oblivion::magic::DEFAULT_PROJECTILE_SPEED
        };
    }
    if runtime.data.is_none() && !runtime.load_attempted {
        if let Some(pw) = play_world {
            runtime.ensure_loaded(pw.lo);
        }
    }
    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
        sync_player_passive_diseases(&mut runtime, &mut rt.game);
    }
}

/// Publish the accepted runtime state to script and condition queries
/// without depending on the next input tick or reapplying any effects.
pub fn publish_magic_state(runtime: &OblivionMagicRuntime, game: &mut fnv_game::Game<'_>) {
    if game.is_oblivion() && game.player.oblivion_magic.as_ref() != Some(&runtime.state) {
        game.player.oblivion_magic = Some(runtime.state.clone());
    }
}

/// Live equipment sync (`M5` + `GAP-01`): keeps `equipped_apparel_enchants` (including
/// shield constant-effect enchants even when wielding 2H/Bow/Unarmed!), `equipped_weapon_enchant`,
/// `soul_gems`, and `carried_weight` synchronized with `PLAYER_REF`'s live inventory.
pub(crate) fn sync_oblivion_magic_equipment(
    mut runtime: ResMut<OblivionMagicRuntime>,
    play_world: Option<Res<PlayWorld>>,
    mut sim: Option<ResMut<SimState>>,
    mut script: Option<ResMut<ScriptState>>,
) {
    let (Some(pw), Some(sim)) = (play_world, sim.as_deref_mut()) else {
        return;
    };
    if let Ok(enc) = sim.world.encumbrance(FormId::PLAYER_REF) {
        runtime.carried_weight = enc.weight as f32;
    }
    // Keep `Game::player.oblivion_magic` and `OblivionMagicRuntime::state` synced
    // to ONE authoritative source, resolving winning `RACE`/`BSGN` passive Ability profiles
    // from `pw.lo` whenever the player's chosen race or birthsign changes in chargen/play.
    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
        let player_race = rt.game.player.race;
        if let Some(ch) = rt.game.player.oblivion.as_mut() {
            let _ = runtime.sync_player_origin_from_load_order(ch, player_race, pw.lo);
            runtime.actor.form_id = FormId::PLAYER_REF;
            runtime.actor.level = ch.level as u16;
            runtime.sync_actor_from_character(ch);
        }
        publish_magic_state(&runtime, &mut rt.game);
    }
    let Some(inv) = sim.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()) else {
        return;
    };
    let rt_ref = &mut *runtime;
    let Some(data) = rt_ref.data.as_ref() else {
        return;
    };
    let mut hash = 0x9E37_79B9_7F4A_7C15u64;
    for id in inv.equipped_iter() {
        hash = hash.rotate_left(7) ^ u64::from(id.0);
    }
    hash ^= (rt_ref.custom_item_enchants.len() as u64).rotate_left(19);
    let slgm_count: u64 = inv
        .iter()
        .filter(|&(id, c)| c > 0 && data.soul_gems.contains_key(&id))
        .map(|(id, c)| u64::from(id.0) ^ (c as u64))
        .sum();
    hash ^= slgm_count.rotate_left(13);
    if hash == rt_ref.last_synced_equip_hash {
        return;
    }
    rt_ref.last_synced_equip_hash = hash;
    let equipped = inv.equipped();

    // Persist outgoing equipped weapon's remaining charge across gear swaps!
    if let Some((prev_id, prev_charge)) = rt_ref
        .equipped_weapon_enchant
        .as_ref()
        .map(|w| (w.form_id, w.current_charge))
    {
        rt_ref.item_charges.insert(prev_id, prev_charge);
    }

    // 1. Recompute constant-effect apparel enchantments (including worn shield even with 2H/Bow!).
    let mut next_apparel = BTreeMap::new();
    let mut next_weapon_ench: Option<EquippedEnchantedItem> = None;
    for &item_id in &equipped {
        let custom_att = rt_ref.custom_item_enchants.get(&item_id).cloned();
        let (enam, anam) = if let Some(ref att) = custom_att {
            (Some(att.enchant_id), Some(att.max_charge.round().max(1.0) as u16))
        } else {
            crate::oblivion_combat::resolve_item_enchantment(pw.lo, item_id)
        };
        let Some(ench_id) = enam else { continue };
        let Some(ench_def) = data.enchantments.get(&ench_id) else { continue };
        match ench_def.enchantment_type {
            EnchantmentType::Apparel => {
                next_apparel.insert(item_id, ench_def.clone());
            }
            EnchantmentType::Weapon | EnchantmentType::Staff => {
                let max_charge = custom_att
                    .as_ref()
                    .map(|a| a.max_charge)
                    .filter(|&c| c > 0.0)
                    .or_else(|| anam.map(f32::from).filter(|&c| c > 0.0))
                    .unwrap_or_else(|| (ench_def.charge_amount as f32).max(100.0));
                let cur_charge = rt_ref
                    .item_charges
                    .get(&item_id)
                    .copied()
                    .or_else(|| {
                        rt_ref
                            .equipped_weapon_enchant
                            .as_ref()
                            .filter(|w| w.form_id == item_id)
                            .map(|w| w.current_charge)
                    })
                    .unwrap_or(max_charge)
                    .clamp(0.0, max_charge);
                rt_ref.item_charges.insert(item_id, cur_charge);
                next_weapon_ench = Some(EquippedEnchantedItem {
                    form_id: item_id,
                    enchantment: ench_def.clone(),
                    current_charge: cur_charge,
                    max_charge,
                });
            }
            EnchantmentType::Scroll => {}
        }
    }
    rt_ref.equipped_apparel_enchants = next_apparel;
    rt_ref.equipped_weapon_enchant = next_weapon_ench;

    // 2. Reconcile carried Soul Gems without truncating stacks > 32, preserving
    //    any already-captured souls in existing runtime slots.
    let mut existing_by_id: HashMap<FormId, Vec<InventorySoulGem>> = HashMap::new();
    for gem in rt_ref.soul_gems.drain(..) {
        existing_by_id.entry(gem.form_id).or_default().push(gem);
    }
    let mut reconciled = Vec::new();
    for (id, count) in inv.iter() {
        if count <= 0 {
            continue;
        }
        let Some(def) = data.soul_gems.get(&id) else {
            continue;
        };
        let mut prior = existing_by_id.remove(&id).unwrap_or_default();
        // Keep filled souls first when reconciling trimmed stacks.
        prior.sort_by_key(|g| if g.soul != SoulLevel::None { 0u8 } else { 1u8 });
        let target_n = count as usize;
        for idx in 0..target_n {
            if let Some(g) = prior.get(idx) {
                reconciled.push(*g);
            } else {
                reconciled.push(InventorySoulGem::from_def(def));
            }
        }
    }
    rt_ref.soul_gems = reconciled;
    recompute_oblivion_apparel_enchants(&mut runtime);
    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
        publish_magic_state(&runtime, &mut rt.game);
    }
}

/// Applies positive restored Health / Fatigue back into `Game`'s authoritative actor-value
/// damage pools (`av_damage`, legacy `extra.damage`, and negative `av_permanent` modifiers
/// such as `ModAV Health -N`) so HUD health, `GetAV Health`, and live combat reflect potion
/// healing identically to original 2006 Oblivion (`B24`/`B25`).
pub fn heal_game_player_vitals(
    game: &mut fnv_game::game::Game<'_>,
    hp_delta: f32,
    sp_delta: f32,
) {
    if hp_delta > 0.0 && hp_delta.is_finite() {
        let mut rem = f64::from(hp_delta);
        let extra = game.extra.entry(FormId::PLAYER_REF).or_default();
        if let Some(dmg) = extra.damage.as_mut() {
            *dmg = (*dmg - rem).max(0.0);
        }
        if let Some(av_dmg) = extra.av_damage.get_mut(&fnv_game::combat::HEALTH) {
            let take = (*av_dmg).min(rem);
            *av_dmg = (*av_dmg - take).max(0.0);
            rem -= take;
            if *av_dmg <= 1e-6 {
                extra.av_damage.remove(&fnv_game::combat::HEALTH);
            }
        }
        if rem > 1e-6 {
            if let Some(perm) = extra.av_permanent.get_mut(&fnv_game::combat::HEALTH) {
                if *perm < 0.0 {
                    let take = (-*perm).min(rem);
                    *perm += take;
                    if perm.abs() <= 1e-6 {
                        extra.av_permanent.remove(&fnv_game::combat::HEALTH);
                    }
                }
            }
        }
    }
    if sp_delta > 0.0 && sp_delta.is_finite() {
        let rem = f64::from(sp_delta);
        let extra = game.extra.entry(FormId::PLAYER_REF).or_default();
        if let Some(av_dmg) = extra.av_damage.get_mut(&fnv_game::actor_values::FATIGUE) {
            let take = (*av_dmg).min(rem);
            *av_dmg = (*av_dmg - take).max(0.0);
            if *av_dmg <= 1e-6 {
                extra.av_damage.remove(&fnv_game::actor_values::FATIGUE);
            }
        }
    }
}

/// Synchronizes `OblivionCharacterState`'s live Health/Fatigue with `Game`'s authoritative
/// actor-value pools (including combat `DamageAV` and console `ModAV`), applies all `EFIT`
/// effects of `pot`, and writes any restored Health/Fatigue back to `Game` (`B24`/`B25`).
pub fn apply_oblivion_potion_effects_to_game(
    runtime: &mut OblivionMagicRuntime,
    game: &mut fnv_game::game::Game<'_>,
    data: &OblivionMagicData,
    pot: &PotionDef,
) -> (f32, f32, f32) {
    // Standalone effect-only application has no inventory or dose admission.
    if game.player.oblivion.is_none() {
        return (0., 0., 0.);
    }
    let ids = runtime.state.standalone_potion_effects(pot, data);
    apply_potion_rows(runtime, game, data, pot, &ids)
}

/// Finalize the ordered admission receipt. Earlier doses and sibling
/// attributes can share both the ALCH form and the effect signature.
pub(crate) fn apply_potion_rows(
    runtime: &mut OblivionMagicRuntime,
    game: &mut fnv_game::game::Game<'_>,
    data: &OblivionMagicData,
    pot: &PotionDef,
    ids: &[u64],
) -> (f32, f32, f32) {
    let matches = |row: &fnv_game::oblivion_magic::ActiveMagicEffect, id, sig| {
        row.id == id
            && row.source == pot.form_id
            && row.effect_sig == sig
            && row.source_kind == ActiveEffectSourceKind::Potion
            && !row.permanent
    };
    if ids.len() != pot.effects.len()
        || !ids.windows(2).all(|pair| pair[0] < pair[1])
        || !pot.effects.iter().zip(ids).all(|(eff, &id)| {
            runtime
                .state
                .active_effects
                .iter()
                .any(|row| matches(row, id, eff.effect_sig))
        })
    {
        return (0., 0., 0.);
    }
    let live_hp = fnv_game::functions::actor_health(game, FormId::PLAYER_REF)
        .ok()
        .filter(|v| v.is_finite())
        .map(|v| v as f32);
    let live_hp_dmg = game
        .extra
        .get(&FormId::PLAYER_REF)
        .and_then(|e| e.av_damage.get(&fnv_game::combat::HEALTH).copied())
        .unwrap_or(0.0) as f32;
    let live_legacy_dmg = game
        .extra
        .get(&FormId::PLAYER_REF)
        .and_then(|e| e.damage)
        .unwrap_or(0.0) as f32;
    let live_sp_dmg = game
        .extra
        .get(&FormId::PLAYER_REF)
        .and_then(|e| e.av_damage.get(&fnv_game::actor_values::FATIGUE).copied())
        .unwrap_or(0.0) as f32;

    let (mut hp_delta, mut mp_delta, mut sp_delta) = (0.0f32, 0.0f32, 0.0f32);
    if let Some(ch) = game.player.oblivion.as_mut() {
        let max_hp = ch.max_health.max(1.0);
        // Reconcile stale `ch.health` with authoritative live `Game` HP before healing.
        let mut effective_hp = ch.health.clamp(0.0, max_hp);
        if let Some(hp) = live_hp {
            effective_hp = effective_hp.min(hp.clamp(0.0, max_hp));
        }
        let max_dmg = live_hp_dmg.max(live_legacy_dmg).max(0.0);
        if max_dmg > 0.0 {
            effective_hp = effective_hp.min((max_hp - max_dmg).clamp(0.0, max_hp));
        }
        ch.health = effective_hp;
        if live_sp_dmg > 0.0 {
            let max_sp = ch.max_fatigue().max(1.0);
            ch.fatigue = ch.fatigue.min((max_sp - live_sp_dmg).clamp(0.0, max_sp));
        }

        let (hp0, mp0, sp0) = (ch.health, ch.magicka, ch.fatigue);
        runtime.sync_actor_from_character(ch);
        let snap = runtime.actor.clone();
        for (eff, &id) in pot.effects.iter().zip(ids) {
            let exec = execute_effect(eff, data, &snap, &snap, 1.0);
            let revert = apply_self_deltas(runtime, ch, ActiveEffectSourceKind::Potion, &exec, true);
            // A cure or dispel can shift indices during evaluation. Admission
            // already supplied the winning school, hostility and resistance.
            if let Some(row) = runtime.state.active_effects.iter_mut().find(|r| matches(r, id, exec.sig)) {
                row.magnitude = exec.effective_magnitude;
                row.remaining_secs = exec.duration_secs;
                row.revert = revert;
            }
        }
        runtime.state.active_effects.retain(|e| e.remaining_secs > 0. || !ids.contains(&e.id));
        hp_delta = ch.health - hp0;
        mp_delta = ch.magicka - mp0;
        sp_delta = ch.fatigue - sp0;
        runtime.sync_actor_from_character(ch);
    }
    heal_game_player_vitals(game, hp_delta, sp_delta);
    sync_player_passive_diseases(runtime, game);
    game.player.oblivion_magic = Some(runtime.state.clone());
    (hp_delta, mp_delta, sp_delta)
}

/// Processes live Potion drinking (max-4 cap), Poison coating, Soul Gem weapon recharging,
/// and Staff cast-on-use requests (`C6` + `M5`).
#[allow(clippy::too_many_arguments)]
fn process_oblivion_magic_item_requests(
    mut runtime: ResMut<OblivionMagicRuntime>,
    play_world: Option<Res<PlayWorld>>,
    mut sim: Option<ResMut<SimState>>,
    mut script: Option<ResMut<ScriptState>>,
    mut hud: Option<ResMut<HudMessage>>,
    mut drink_reqs: MessageReader<OblivionPotionDrinkRequest>,
    mut checked: MessageReader<drink::CheckedDrink>,
    admission: drink::Admission,
    mut poison_reqs: MessageReader<OblivionPoisonApplyRequest>,
    mut recharge_reqs: MessageReader<OblivionWeaponRechargeRequest>,
    mut staff_reqs: MessageReader<OblivionStaffCastRequest>,
    mut cast_reqs: MessageWriter<OblivionSpellCastRequest>,
    mut proj_spawns: MessageWriter<OblivionMagicProjectileSpawn>,
    mut sfx_out: MessageWriter<OblivionMagicSfxRequest>,
) {
    if runtime.data.is_none() && !runtime.load_attempted {
        if let Some(pw) = play_world.as_deref() {
            runtime.ensure_loaded(pw.lo);
        }
    }
    if checked.is_empty()
        && drink_reqs.is_empty()
        && poison_reqs.is_empty()
        && recharge_reqs.is_empty()
        && staff_reqs.is_empty()
    {
        return;
    }
    let Some(data) = runtime.data.clone() else {
        for req in checked.read() {
            if let Some(reply) = req.reply.upgrade() {
                let _ = reply.set(Err("magic catalog unavailable".into()));
            }
        }
        drink_reqs.clear();
        poison_reqs.clear();
        recharge_reqs.clear();
        staff_reqs.clear();
        return;
    };

    // 1. Potions (enforcing GMST-scaled active potion cap + checked removal).
    for (req, ticket) in drink_reqs
        .read()
        .map(|req| (req, None))
        .chain(checked.read().map(|input| (&input.request, Some(input))))
    {
        // A cancelled step has no live owner. Never reinterpret it as a hotkey.
        let receipt = if let Some(input) = ticket {
            let Some(reply) = input.reply.upgrade() else {
                continue;
            };
            if reply.get().is_some() {
                continue;
            }
            if !admission.allowed()
                || sim.is_none()
                || script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .is_none_or(|rt| {
                        rt.session_epoch() != input.epoch || !drink::player_ready(&rt.game)
                    })
            {
                let _ = reply.set(Err("consume lost live player or controls".into()));
                continue;
            }
            Some(reply)
        } else {
            None
        };
        let finish = |outcome: Result<usize, String>| {
            if let Some(reply) = &receipt {
                let _ = reply.set(outcome);
            }
        };
        let Some(pot) = data.potions.get(&req.potion_id) else {
            finish(Err("drink unavailable".into()));
            continue;
        };
        if pot.effects.is_empty() || drink::poison(pot, &data) {
            finish(Err("not a drinkable potion".into()));
            continue;
        }
        if let Some(sim_st) = sim.as_deref() {
            if let Err(reason) = drink::request(sim_st, &data, req.potion_id) {
                finish(Err(reason));
                continue;
            }
        }
        let cap = if runtime.max_active_potions > 0 {
            runtime.max_active_potions
        } else {
            fnv_game::oblivion_magic::MAX_ACTIVE_POTIONS
        };
        if runtime.state.active_potions.len() >= cap {
            finish(Err("active potion limit reached".into()));
            if let Some(h) = hud.as_deref_mut() {
                h.show(format!(
                    "Cannot drink more than {cap} potions at once ({}/{cap}).",
                    runtime.state.active_potions.len()
                ));
            }
            sfx_out.write(OblivionMagicSfxRequest {
                kind: MagicSfxKind::Fail,
                path: school_fail_sfx(MagicSchool::Restoration).to_owned(),
                at: None,
            });
            crate::oblivion_telemetry::emit(
                "potion_consume",
                serde_json::json!({
                    "potion_id": format!("{:08X}", req.potion_id.0),
                    "count_delta": 0,
                    "hp_delta": 0.0,
                    "mp_delta": 0.0,
                    "sp_delta": 0.0,
                    "drink_sfx_played": false,
                    "fifth_potion_blocked": true,
                    "active_potion_count": runtime.state.active_potions.len(),
                }),
            );
            let by_hotkey = crate::oblivion_telemetry::take_potion_drink_source(req.potion_id);
            crate::oblivion_telemetry::emit_potion_consume_event(
                &pot.edid,
                by_hotkey,
                false,
                true,
                runtime.state.active_potions.len() as u32,
                0,
                0.0,
                0.0,
                0.0,
                Some(false),
            );
            continue;
        }
        // Cap, catalog and quantity are checked before any debit. No other
        // system can interleave between this check and drink_potion_with_cap.
        if let Some(sim_st) = sim.as_deref_mut() {
            let removed = if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                nvf_play::script::with_world(rt, sim_st, |rt| {
                    rt.player_action(|g| {
                        if ticket.is_some() && !drink::player_ready(g) {
                            return false;
                        }
                        let player = FormId::PLAYER_REF;
                        let item = req.potion_id;
                        if g.world.remove_item(player, item, 1).ok() != Some(1) {
                            return false;
                        }
                        let remaining = g.world.item_count(player, item).unwrap_or_default();
                        g.pop_item_locals(player, item, 1, remaining);
                        g.emit(fnv_game::trace::EventKind::ItemRemoved {
                            from: player,
                            item,
                            count: 1,
                            silent: false,
                        });
                        true
                    })
                })
            } else {
                sim_st
                    .world
                    .remove_item(FormId::PLAYER_REF, req.potion_id, 1)
                    .ok()
                    == Some(1)
            };
            if !removed {
                finish(Err("drink could not be removed".into()));
                continue;
            }
        }
        match drink_oblivion_potion(&mut runtime, pot) {
            Ok((out, sfx)) => {
                let (hp_delta, mp_delta, sp_delta) =
                    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
                        if let Some(sim_st) = sim.as_deref_mut() {
                            nvf_play::script::with_world(rt, sim_st, |rt| {
                                apply_potion_rows(
                                    &mut runtime,
                                    &mut rt.game,
                                    &data,
                                    pot,
                                    &out.immediate_effect_ids,
                                )
                            })
                        } else {
                            apply_potion_rows(
                                &mut runtime,
                                &mut rt.game,
                                &data,
                                pot,
                                &out.immediate_effect_ids,
                            )
                        }
                    } else {
                        (0., 0., 0.)
                    };
                finish(Ok(out.immediate_effect_ids.len()));
                let by_hotkey = crate::oblivion_telemetry::take_potion_drink_source(pot.form_id);
                crate::oblivion_telemetry::stage_potion_consume(
                    crate::oblivion_telemetry::PendingPotionConsume {
                        item_edid: pot.edid.clone(),
                        sfx_path: sfx.path.clone(),
                        by_hotkey,
                        active_potion_count: out.active_potion_count as u32,
                        count_delta: -1,
                        hp_delta,
                        mp_delta,
                        sp_delta,
                    },
                );
                sfx_out.write(sfx);
                crate::oblivion_telemetry::emit(
                    "potion_consume",
                    serde_json::json!({
                        "potion_id": format!("{:08X}", pot.form_id.0),
                        "potion_name": pot.name,
                        "count_delta": -1,
                        "hp_delta": hp_delta,
                        "mp_delta": mp_delta,
                        "sp_delta": sp_delta,
                        "fifth_potion_blocked": false,
                        "active_potion_count": out.active_potion_count,
                    }),
                );
                info!(
                    "oblivion magic: drank potion {} ({}/{cap} active)",
                    pot.name, out.active_potion_count,
                );
            }
            Err(PotionError::PotionCapReached { active, max }) => {
                finish(Err("drink was refused".into()));
                if let Some(sim_st) = sim.as_deref_mut() {
                    let _ = sim_st.world.add_item(FormId::PLAYER_REF, req.potion_id, 1);
                }
                if let Some(h) = hud.as_deref_mut() {
                    h.show(format!(
                        "Cannot drink more than {max} potions at once ({active}/{max})."
                    ));
                }
                sfx_out.write(OblivionMagicSfxRequest {
                    kind: MagicSfxKind::Fail,
                    path: school_fail_sfx(MagicSchool::Restoration).to_owned(),
                    at: None,
                });
                crate::oblivion_telemetry::emit(
                    "potion_consume",
                    serde_json::json!({
                        "potion_id": format!("{:08X}", req.potion_id.0),
                        "count_delta": 0,
                        "hp_delta": 0.0,
                        "mp_delta": 0.0,
                        "sp_delta": 0.0,
                        "drink_sfx_played": false,
                        "fifth_potion_blocked": true,
                        "active_potion_count": active,
                    }),
                );
                let by_hotkey = crate::oblivion_telemetry::take_potion_drink_source(req.potion_id);
                crate::oblivion_telemetry::emit_potion_consume_event(
                    &pot.edid,
                    by_hotkey,
                    false,
                    true,
                    active as u32,
                    0,
                    0.0,
                    0.0,
                    0.0,
                    Some(false),
                );
            }
            Err(PotionError::EmptyPotion) => {
                finish(Err("drink was refused".into()));
                if let Some(sim_st) = sim.as_deref_mut() {
                    let _ = sim_st.world.add_item(FormId::PLAYER_REF, req.potion_id, 1);
                }
            }
        }
    }
    // 2. Poisons (1-charge coating on poisonable weapon + checked removal).
    for req in poison_reqs.read() {
        let Some(pot) = data.potions.get(&req.poison_id) else {
            continue;
        };
        if !pot.is_poison(&data) {
            continue;
        }
        if let Some(sim_st) = sim.as_deref_mut() {
            if sim_st.world.item_count(FormId::PLAYER_REF, req.poison_id).unwrap_or(0) < 1 {
                continue;
            }
        }
        if let Some(sim_st) = sim.as_deref_mut() {
            if sim_st.world.remove_item(FormId::PLAYER_REF, req.poison_id, 1).ok() != Some(1) {
                continue;
            }
        }
        if let Some(sfx) = apply_oblivion_poison(&mut runtime, pot) {
            sfx_out.write(sfx);
            if let Some(h) = hud.as_deref_mut() {
                h.show(format!("Poisoned weapon with {}.", pot.name));
            }
        } else if let Some(sim_st) = sim.as_deref_mut() {
            let _ = sim_st.world.add_item(FormId::PLAYER_REF, req.poison_id, 1);
        }
    }

    // 3. Soul Gem Recharge (Azura's Star empties cleanly without consumption).
    for req in recharge_reqs.read() {
        if let Some(out) = recharge_oblivion_weapon(&mut runtime, req.gem_index) {
            if let Some(h) = hud.as_deref_mut() {
                h.show(format!("Recharged weapon (+{:.0} charge).", out.charge_restored));
            }
            sfx_out.write(OblivionMagicSfxRequest {
                kind: MagicSfxKind::Equip,
                path: SPELL_EQUIP_SOUND_VFS.to_owned(),
                at: None,
            });
        }
    }

    // 4. Enchanted Staff Cast-on-Use (`C6`).
    for req in staff_reqs.read() {
        let Some(mut staff_item) = runtime.equipped_weapon_enchant.take() else {
            continue;
        };
        match cast_staff(&staff_item.enchantment, &mut staff_item.current_charge, &data, false) {
            Ok(specs) => {
                runtime.state.break_invisibility_on_action(false);
                let first_sig = staff_item.enchantment.effects.first().map_or([0; 4], |e| e.effect_sig);
                let primary_school = data
                    .effect_by_sig(first_sig)
                    .map_or(MagicSchool::Destruction, |m| m.school);
                let (cast_sfx, _, _, _) = resolve_effect_sfx(&data, first_sig, primary_school);
                let clip_path = spell_cast_anim_path(req.perspective, SpellCastRange::Target, false);
                let cast_id = next_oblivion_cast_id();
                cast_reqs.write(OblivionSpellCastRequest {
                    cast_id,
                    caster: FormId::PLAYER_REF,
                    spell_id: staff_item.form_id,
                    school: primary_school,
                    delivery: CastDelivery::OnTarget,
                    perspective: req.perspective,
                    clip_path,
                    cast_sound_path: cast_sfx.clone(),
                    magicka_cost: 0.0,
                    origin: Some(req.origin),
                });
                sfx_out.write(OblivionMagicSfxRequest {
                    kind: MagicSfxKind::Cast,
                    path: cast_sfx,
                    at: Some(req.origin),
                });
                // Staff projectiles carry their resolved ENCH FormID (used by `script_effects`),
                // not the weapon/staff equipment FormID (`B137`).
                for (eff_idx, (eff, spec)) in staff_item.enchantment.effects.iter().zip(specs.iter()).enumerate() {
                    let mgef = data.effect_by_sig(eff.effect_sig);
                    let school = mgef.map_or(primary_school, |m| m.school);
                    let nif_path = resolve_effect_nif(mgef, school);
                    let (_, bolt_sfx, hit_sfx, area_sfx) = resolve_effect_sfx(&data, eff.effect_sig, school);
                    let cues = data.effect_cues(eff.effect_sig);
                    let efsh = data.effect_shader(cues.effect_shader_id).cloned();
                    let speed = resolve_mgef_projectile_speed(mgef, Some(runtime.projectile_base_speed));
                    let vel = [req.look_dir[0] * speed, req.look_dir[1] * speed, req.look_dir[2] * speed];
                    let proj_id = runtime.alloc_projectile_id();
                    runtime.projectiles.push(OblivionProjectile {
                        cast_id,
                        id: proj_id,
                        caster: FormId::PLAYER_REF,
                        spell_id: staff_item.enchantment.form_id,
                        source_kind: ActiveEffectSourceKind::Enchantment,
                        effect: *eff,
                        effect_index: eff_idx,
                        school,
                        delivery: CastDelivery::OnTarget,
                        nif_path: nif_path.clone(),
                        pos: req.origin,
                        vel,
                        area_radius: spec.area_radius,
                        ignores_los: false,
                        effectiveness: 1.0,
                        disable_reflect_absorb: false,
                        magicka_cost: staff_item.enchantment.enchant_cost as f32,
                        bolt_sound_path: bolt_sfx.clone(),
                        hit_sound_path: hit_sfx,
                        area_sound_path: area_sfx,
                        light_id: cues.light_id,
                        efsh,
                        age_secs: 0.0,
                    });
                    proj_spawns.write(OblivionMagicProjectileSpawn {
                        cast_id,
                        projectile_id: proj_id,
                        caster: FormId::PLAYER_REF,
                        spell_id: staff_item.form_id,
                        effect_sig: eff.effect_sig,
                        school,
                        delivery: CastDelivery::OnTarget,
                        nif_path,
                        origin: req.origin,
                        velocity: vel,
                        area_radius: spec.area_radius,
                        bolt_sound_path: bolt_sfx.clone(),
                        light_id: cues.light_id,
                    });
                    sfx_out.write(OblivionMagicSfxRequest {
                        kind: MagicSfxKind::Bolt,
                        path: bolt_sfx,
                        at: Some(req.origin),
                    });
                }
            }
            Err(CastError::InsufficientCharge { .. }) => {
                if let Some(h) = hud.as_deref_mut() {
                    h.show("Staff does not have enough charge.".to_string());
                }
                sfx_out.write(OblivionMagicSfxRequest {
                    kind: MagicSfxKind::Fail,
                    path: school_fail_sfx(MagicSchool::Destruction).to_owned(),
                    at: Some(req.origin),
                });
            }
            Err(_) => {}
        }
        runtime.equipped_weapon_enchant = Some(staff_item);
    }
}

/// Live timer tick (`M2` + `M6`): converts real `dt` to in-game seconds for
/// 24h Greater Power cooldowns, reverts expired temporary buffs/debuffs, and ticks NPC timers
/// and multi-second poison/spell DoTs (`B55`).
///
/// Note: Vitals regen is owned exclusively by the single pause-aware vitals tick.
#[allow(clippy::too_many_arguments)]
fn tick_magic_timers(
    time: Res<Time>,
    mut runtime: ResMut<OblivionMagicRuntime>,
    mut actor_effects: ResMut<OblivionMagicActorEffects>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: Option<ResMut<SimState>>,
    mut stats: Option<ResMut<CombatStats>>,
    mut feedback: Option<ResMut<HitFeedback>>,
    mut hud: Option<ResMut<HudMessage>>,
    mut actor_hits: MessageWriter<ActorHit>,
    mut summon_despawns: MessageWriter<OblivionSummonDespawnRequest>,
    mut bound_expires: MessageWriter<OblivionBoundExpireRequest>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() {
        return;
    }
    let scale = if runtime.timescale.is_finite() && runtime.timescale >= 0.0 {
        runtime.timescale
    } else {
        30.0
    };
    let game_dt = dt * scale;
    let events = if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
        sync_player_passive_diseases(&mut runtime, &mut rt.game);
        // Sync live `Game` HP before over-time potion ticks so HoT potions also heal
        // `av_damage` / `extra.damage` (`B24`/`B25`).
        let has_active_potions = !runtime.state.active_potions.is_empty();
        if has_active_potions {
            let live_hp = fnv_game::functions::actor_health(&mut rt.game, FormId::PLAYER_REF)
                .ok()
                .filter(|v| v.is_finite())
                .map(|v| v as f32);
            if let (Some(ch), Some(hp)) = (rt.game.player.oblivion.as_mut(), live_hp) {
                let max_hp = ch.max_health.max(1.0);
                ch.health = ch.health.min(hp.clamp(0.0, max_hp));
            }
        }
        let (hp0, sp0) = rt
            .game
            .player
            .oblivion
            .as_ref()
            .map_or((0.0, 0.0), |c| (c.health, c.fatigue));
        let ev = advance_magic_timers_no_regen(
            &mut runtime,
            rt.game.player.oblivion.as_mut(),
            dt,
            game_dt,
        );
        publish_magic_state(&runtime, &mut rt.game);
        if has_active_potions {
            if let Some(ch) = rt.game.player.oblivion.as_ref() {
                let hp_gain = (ch.health - hp0).max(0.0);
                let sp_gain = (ch.fatigue - sp0).max(0.0);
                if hp_gain > 0.0 || sp_gain > 0.0 {
                    heal_game_player_vitals(&mut rt.game, hp_gain, sp_gain);
                }
            }
        }
        ev
    } else {
        advance_magic_timers_no_regen(&mut runtime, None, dt, game_dt)
    };
    actor_effects.tick(dt);
    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
        sync_charm_disposition(&actor_effects, &mut rt.game);
    }
    let dot_ticks = actor_effects.drain_dot_ticks(dt);
    if !dot_ticks.is_empty() {
        if let (Some(sim_st), Some(st), Some(fb)) =
            (sim.as_deref_mut(), stats.as_deref_mut(), feedback.as_deref_mut())
        {
            for tick in dot_ticks {
                if tick.target == FormId::PLAYER_REF || tick.damage <= 0.0 {
                    continue;
                }
                let dead = script
                    .as_deref()
                    .and_then(|s| s.rt.as_ref())
                    .is_some_and(|rt| rt.game.is_dead(tick.target));
                if dead {
                    continue;
                }
                let info = fnv_game::combat::HitInfo {
                    attacker: if tick.is_poison { None } else { tick.caster },
                    weapon: tick.weapon,
                    hit_pos: Some(tick.hit_pos),
                    ..fnv_game::combat::HitInfo::default()
                };
                let _ = apply_hit(
                    script.as_deref_mut(),
                    sim_st,
                    tick.target,
                    tick.damage,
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
    }
    for ev in events.summon_despawns {
        summon_despawns.write(ev);
    }
    for ev in events.bound_expires {
        bound_expires.write(ev);
    }
}

/// Converts the live Oblivion UI difficulty slider (`0..=100`, default `50`) to
/// the normalized formula slider (`-1.0..=1.0`, default `0.0`).
#[inline]
pub fn live_difficulty_slider() -> f32 {
    (f32::from(crate::oblivion_menu::assets::current_difficulty()) - 50.0) / 50.0
}

/// Resolves an actor's canonical Oblivion soul size and NPC flag from live
/// `SimState` / `ScriptState` records (`NPC_` -> `Grand`, `is_npc = true`;
/// `CREA` -> level-scaled `SoulLevel`, `is_npc = false`).
pub fn resolve_actor_soul(
    target_id: FormId,
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
) -> (SoulLevel, bool) {
    let base = sim.and_then(|s| s.base_of(target_id.0)).unwrap_or(target_id);
    if let Some(rt) = script.and_then(|s| s.rt.as_ref()) {
        if let Some(def) = rt.game.data.actors.get(&base) {
            if &def.sig == b"NPC_" {
                return (SoulLevel::Grand, true);
            }
            let lvl = if def.pc_level_mult {
                let plvl = rt.game.player.oblivion.as_ref().map_or(1u32, |o| o.level).max(1);
                let scaled = (f64::from(plvl) * (def.level_raw as f64 / 1000.0)).round() as i64;
                let lo = def.calc_min.max(1);
                let hi = if def.calc_max > 0 { def.calc_max.max(lo) } else { scaled.max(lo) };
                scaled.clamp(lo, hi) as u16
            } else {
                def.level_raw.max(1) as u16
            };
            let soul = match lvl {
                0..=3 => SoulLevel::Petty,
                4..=7 => SoulLevel::Lesser,
                8..=13 => SoulLevel::Common,
                14..=19 => SoulLevel::Greater,
                _ => SoulLevel::Grand,
            };
            return (soul, false);
        }
    }
    (SoulLevel::Common, false)
}

/// Atomically consumes a target's Soul Trap timer (at-most-once) and captures
/// its actual soul level into `runtime.soul_gems`.
pub fn try_capture_soul_once(
    runtime: &mut OblivionMagicRuntime,
    actor_effects: &mut OblivionMagicActorEffects,
    target: FormId,
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
) -> Option<SoulTrapResult> {
    actor_effects.soul_trapped.remove(&target)?;
    let (soul, is_npc) = resolve_actor_soul(target, sim, script);
    Some(capture_soul(&mut runtime.soul_gems, soul, is_npc, true))
}

/// Builds a target [`EffectActorSnapshot`] populated from live `SimState`,
/// `ScriptState`, and `OblivionMagicActorEffects` records (level, creature/undead
/// classification, live resource pools, defenses, and active statuses; `P1-06`/`P1-07`).
pub fn build_target_effect_snapshot(
    target_id: FormId,
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
) -> EffectActorSnapshot {
    build_target_effect_snapshot_with_effects(target_id, sim, script, None)
}

/// Variant of [`build_target_effect_snapshot`] that also folds in live per-actor
/// Soul Trap, Paralyze, Magicka, and Fatigue deltas from `OblivionMagicActorEffects`.
pub fn build_target_effect_snapshot_with_effects(
    target_id: FormId,
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
    actor_effects: Option<&OblivionMagicActorEffects>,
) -> EffectActorSnapshot {
    build_target_effect_snapshot_with_load_order(target_id, sim, script, None, actor_effects)
}

/// Variant of [`build_target_effect_snapshot_with_effects`] that additionally decodes
/// TES4 `CREA.DATA[0]` creature type directly from `load_order` when `data.rs`'s schema
/// omits `"type"` (in `schemas/oblivion/gameplay.json`, `CREA.DATA[0]` is named `"unknown"`).
pub fn build_target_effect_snapshot_with_load_order(
    target_id: FormId,
    sim: Option<&SimState>,
    script: Option<&ScriptState>,
    load_order: Option<&fnv_esm::LoadOrder>,
    actor_effects: Option<&OblivionMagicActorEffects>,
) -> EffectActorSnapshot {
    let mut snap = EffectActorSnapshot {
        form_id: target_id,
        ..Default::default()
    };
    if let Some(sim_st) = sim {
        if let Some(base) = sim_st.base_of(target_id.0) {
            if let Some(rt) = script.and_then(|s| s.rt.as_ref()) {
                if let Some(def) = rt.game.data.actors.get(&base) {
                    let raw = if def.pc_level_mult {
                        let plvl = rt.game.player.oblivion.as_ref().map_or(1u32, |o| o.level).max(1);
                        let scaled = (f64::from(plvl) * (def.level_raw as f64 / 1000.0)).round() as i64;
                        let lo = def.calc_min.max(1);
                        let hi = if def.calc_max > 0 { def.calc_max.max(lo) } else { scaled.max(lo) };
                        scaled.clamp(lo, hi) as u16
                    } else {
                        def.level_raw.max(1) as u16
                    };
                    snap.level = raw;
                    let is_creature = &def.sig == b"CREA";
                    snap.is_creature = is_creature;
                    // Derive undead/ghost strictly from TES4 record flags (`CREA.DATA[0] == 2`
                    // Undead and `Game::is_ghost`), never from EditorID substrings.
                    snap.is_ghost = rt.game.is_ghost(target_id);
                    let crea_type = def.creature_type.or_else(|| {
                        load_order
                            .and_then(|l| crate::oblivion_combat::decode_tes4_creature_type(l, base))
                            .map(i64::from)
                    });
                    snap.is_undead = is_creature && crea_type == Some(2);
                    // Baseline max pools from actor record level & base health.
                    let max_hp = (def.base_health.max(1) as f32).max(20.0 + f32::from(raw) * 10.0);
                    let max_mp = (40.0 + f32::from(raw) * 8.0).max(40.0);
                    let max_fp = (100.0 + f32::from(raw) * 6.0).max(100.0);
                    snap.max_health = max_hp;
                    snap.health = max_hp;
                    snap.max_magicka = max_mp;
                    snap.magicka = max_mp;
                    snap.max_fatigue = max_fp;
                    snap.fatigue = max_fp;
                    if snap.is_undead {
                        snap.resists.frost = snap.resists.frost.max(50.0);
                        snap.resists.poison = 100.0;
                        snap.resists.disease = 100.0;
                    }
                    if let Some(extra) = rt.game.extra.get(&target_id) {
                        snap.paralyzed = extra.unconscious;
                        let damage = fnv_game::functions::actor::damage(&rt.game, target_id, fnv_game::combat::HEALTH);
                        snap.health = (snap.max_health - damage as f32).clamp(0.0, snap.max_health);
                    }
                } else if let Some(extra) = rt.game.extra.get(&target_id) {
                    snap.paralyzed = extra.unconscious;
                }
            }
        }
    }
    if let Some(ae) = actor_effects {
        snap.soul_trapped |= ae.is_soul_trapped(target_id);
        snap.paralyzed |= ae.is_paralyzed(target_id);
        if let Some(&dm) = ae.target_magicka_delta.get(&target_id) {
            snap.magicka = (snap.magicka + dm).clamp(0.0, snap.max_magicka.max(snap.magicka));
        }
        if let Some(&df) = ae.target_fatigue_delta.get(&target_id) {
            snap.fatigue = (snap.fatigue + df).clamp(0.0, snap.max_fatigue.max(snap.fatigue));
        }
        if let Some(attr_map) = ae.target_attribute_deltas.get(&target_id) {
            for (&idx, &delta) in attr_map {
                if let Some(slot) = snap.attributes.get_mut(idx as usize) {
                    *slot = (*slot + delta).max(0.0);
                }
            }
        }
        if let Some(skill_map) = ae.target_skill_deltas.get(&target_id) {
            for (&idx, &delta) in skill_map {
                if let Some(slot) = snap.skills.get_mut(idx as usize) {
                    *slot = (*slot + delta).max(0.0);
                }
            }
        }
    }
    snap
}

/// Applies a resolved MGEF outcome onto an NPC/creature target in the live world
/// (`M2` + `M3` + `P1-06` + `P1-07`: health damage/healing via `apply_hit`,
/// Soul Trap registration, Paralyze, Mind Control `MagicAiEvent`, Disintegrate,
/// Reanimate, and `SEFF` script effect dispatch).
#[allow(clippy::too_many_arguments)]
pub fn apply_magic_outcome_to_target(
    target_id: FormId,
    caster_id: FormId,
    spell_id: FormId,
    pos: [f32; 3],
    outcome: &EffectExecOutcome,
    actor_effects: &mut OblivionMagicActorEffects,
    script: Option<&mut ScriptState>,
    sim: Option<&mut SimState>,
    stats: Option<&mut CombatStats>,
    feedback: Option<&mut HitFeedback>,
    hud: Option<&mut HudMessage>,
    actor_hits: &mut MessageWriter<ActorHit>,
) {
    apply_magic_outcome_to_target_with_gmst(
        target_id,
        caster_id,
        spell_id,
        pos,
        outcome,
        F_DIFFICULTY_DAMAGE_MULT,
        actor_effects,
        script,
        sim,
        stats,
        feedback,
        hud,
        actor_hits,
    );
}

/// Variant of [`apply_magic_outcome_to_target`] accepting the live GMST
/// `fDifficultyDamageMultiplier` instead of a hardcoded constant.
#[allow(clippy::too_many_arguments)]
pub fn apply_magic_outcome_to_target_with_gmst(
    target_id: FormId,
    caster_id: FormId,
    spell_id: FormId,
    pos: [f32; 3],
    outcome: &EffectExecOutcome,
    difficulty_damage_mult: f32,
    actor_effects: &mut OblivionMagicActorEffects,
    mut script: Option<&mut ScriptState>,
    mut sim: Option<&mut SimState>,
    stats: Option<&mut CombatStats>,
    feedback: Option<&mut HitFeedback>,
    hud: Option<&mut HudMessage>,
    actor_hits: &mut MessageWriter<ActorHit>,
) {
    let slider = live_difficulty_slider();
    // Direct Health damage goes through authoritative `apply_hit` (`rt.game.hit` ->
    // `is_essential` unconsciousness, `ON_HIT`, `ON_DEATH`, `ActorHit`).
    if outcome.target_health_delta < 0.0 && target_id != FormId::PLAYER_REF {
        let raw_dmg = -outcome.target_health_delta;
        let source = if caster_id == FormId::PLAYER_REF {
            DamageSourceKind::PlayerDirect
        } else {
            DamageSourceKind::NpcVsNpc
        };
        let scaled = raw_dmg
            * difficulty_damage_mult_with_gmst(
                slider,
                source,
                false,
                difficulty_damage_mult.max(1.0),
            );
        if let (Some(sim_st), Some(st), Some(fb)) = (sim.as_deref_mut(), stats, feedback) {
            let info = fnv_game::combat::HitInfo {
                attacker: Some(caster_id),
                weapon: Some(spell_id),
                hit_pos: Some(pos),
                ..fnv_game::combat::HitInfo::default()
            };
            let _ = apply_hit(
                script.as_deref_mut(),
                sim_st,
                target_id,
                scaled,
                info,
                st,
                fb,
                hud,
                actor_hits,
                &[],
                false,
                None,
            );
        }
    } else if target_id != FormId::PLAYER_REF
        && outcome.kind == Some(fnv_game::oblivion_magic::MgefKind::RestoreHealth)
    {
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            let heal = |rt: &mut nvf_play::script::Runtime| {
                fnv_game::functions::actor::restore_oblivion_health(&mut rt.game, target_id, outcome.target_health_delta);
            };
            match sim.as_deref_mut() {
                Some(world) => nvf_play::script::with_world(rt, world, heal),
                None => heal(rt),
            }
        }
    }
    // One authoritative application. Do not also post a timed offset
    // for instant restoration or queue a script that already started.
    let restore_fatigue = outcome.kind == Some(fnv_game::oblivion_magic::MgefKind::RestoreFatigue)
        && target_id != FormId::PLAYER_REF;
    if restore_fatigue || outcome.script_effect_pending {
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            let apply = |rt: &mut nvf_play::script::Runtime| {
                rt.game.apply_oblivion_actor_impact(spell_id, caster_id, target_id, outcome)
            };
            let applied = match sim.as_deref_mut() {
                Some(world) => nvf_play::script::with_world(rt, world, apply),
                None => apply(rt),
            };
            if applied.is_some() { return; }
        }
        if restore_fatigue { return; }
    }
    // Debit/restore target Magicka, Fatigue, attributes, and skills on ABFA/ABSP/Drain/Damage/Absorb.
    let res_dur = outcome.duration_secs.max(1.0);
    if outcome.target_magicka_delta.abs() > 1e-6 && target_id != FormId::PLAYER_REF {
        *actor_effects.target_magicka_delta.entry(target_id).or_insert(0.0) +=
            outcome.target_magicka_delta;
        actor_effects.touch_target_resource_timer(target_id, res_dur);
    }
    if outcome.target_fatigue_delta.abs() > 1e-6 && target_id != FormId::PLAYER_REF {
        *actor_effects.target_fatigue_delta.entry(target_id).or_insert(0.0) +=
            outcome.target_fatigue_delta;
        actor_effects.touch_target_resource_timer(target_id, res_dur);
    }
    if !outcome.attribute_deltas.is_empty() && target_id != FormId::PLAYER_REF {
        let map = actor_effects.target_attribute_deltas.entry(target_id).or_default();
        for &(attr, delta) in &outcome.attribute_deltas {
            *map.entry(attr.index() as u16).or_insert(0.0) += delta;
        }
        actor_effects.touch_target_resource_timer(target_id, res_dur);
    }
    if !outcome.skill_deltas.is_empty() && target_id != FormId::PLAYER_REF {
        let map = actor_effects.target_skill_deltas.entry(target_id).or_default();
        for &(skill, delta) in &outcome.skill_deltas {
            *map.entry(skill.index() as u16).or_insert(0.0) += delta;
        }
        actor_effects.touch_target_resource_timer(target_id, res_dur);
    }
    if outcome.sig == *b"RSNW" && outcome.effective_magnitude > 0.0 {
        actor_effects.add_resist_normal_weapons(
            target_id,
            spell_id,
            outcome.effective_magnitude,
            outcome.duration_secs,
        );
    }
    if let Some(power) = outcome.dispel_power {
        actor_effects.dispel_resist_normal_weapons(target_id, Some(power));
        actor_effects.dispel_frenzies(target_id);
        if matches!(actor_effects.ai_effects.get(&target_id), Some((MagicAiEvent::Charm { .. }, _))) {
            actor_effects.ai_effects.remove(&target_id);
            actor_effects.charm_casters.remove(&target_id);
        }
    }
    if let Some(dur) = outcome.soul_trap_duration {
        let entry = actor_effects.soul_trapped.entry(target_id).or_insert(0.0);
        *entry = entry.max(dur.max(1.0));
    }
    if outcome.flags.paralyzed == Some(true) {
        let entry = actor_effects.paralyzed.entry(target_id).or_insert(0.0);
        *entry = entry.max(outcome.duration_secs.max(1.0));
    } else if outcome.flags.paralyzed == Some(false) {
        actor_effects.paralyzed.remove(&target_id);
    }
    if let Some(ai_ev) = outcome.ai_event {
        if let MagicAiEvent::Frenzy { duration_secs, .. } = ai_ev {
            actor_effects.add_frenzy_source(
                target_id,
                spell_id,
                outcome.duration_secs.max(duration_secs).max(1.0),
            );
        }
        if matches!(ai_ev, MagicAiEvent::Charm { .. }) {
            actor_effects.charm_casters.insert(target_id, caster_id);
        } else {
            actor_effects.charm_casters.remove(&target_id);
        }
        actor_effects
            .ai_effects
            .insert(target_id, (ai_ev, outcome.duration_secs.max(1.0)));
    }
    if outcome.ai_event.is_some() || outcome.dispel_power.is_some() {
        if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
            sync_charm_disposition(actor_effects, &mut rt.game);
        }
    }
    if let Some(lvl) = outcome.reanimate_level {
        actor_effects.pending_reanimates.push((target_id, lvl));
    }
    if let (Some(index), Some(rt), Some(sim)) = (
        outcome.script_effect_index.filter(|_| outcome.script_effect_pending),
        script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim,
    ) {
        nvf_play::script::with_world(rt, sim, |rt| {
            dispatch_tes4_script_effect(&mut rt.game, spell_id, index, Some(caster_id), target_id);
        });
    } else {
        dispatch_or_queue_script_effect(actor_effects, script, spell_id, caster_id, target_id, outcome);
    }
}

/// Project the active slot into dialogue queries. Rebuilding from the timer
/// avoids stacking a modifier each frame or storing it in scripted disposition.
pub fn sync_charm_disposition(ae: &OblivionMagicActorEffects, game: &mut fnv_game::Game<'_>) {
    game.oblivion_charms.clear();
    for (&actor, &caster) in &ae.charm_casters {
        if let Some(&(MagicAiEvent::Charm { disposition_bonus, .. }, remaining)) = ae.ai_effects.get(&actor) {
            if remaining > 0. && disposition_bonus.is_finite() {
                game.oblivion_charms.insert(actor, (caster, disposition_bonus.round().clamp(0., 100.) as u8));
            }
        }
    }
}

/// Commit one applied slot, retaining its identity until the script runtime is available.
pub fn dispatch_or_queue_script_effect(
    actor_effects: &mut OblivionMagicActorEffects,
    script: Option<&mut ScriptState>,
    source: FormId,
    caster: FormId,
    target: FormId,
    outcome: &EffectExecOutcome,
) {
    let Some(index) = outcome.script_effect_index.filter(|_| outcome.script_effect_pending) else {
        return;
    };
    if let Some(rt) = script.and_then(|s| s.rt.as_mut()) {
        dispatch_tes4_script_effect(&mut rt.game, source, index, Some(caster), target);
    } else {
        actor_effects.pending_script_effects.push((source, index, Some(caster), target));
    }
}

/// Starts an indexed TES4 `SCIT` scripted magic effect (`ScriptEffectStart`,
/// `ScriptEffectUpdate`, `ScriptEffectFinish`) without dropping `effect_index` or
/// `caster`, and dispatches ONLY this slot's base effect to `OnMagicEffectHit` blocks
/// (never replaying unrelated slots on the same source, `B137`).
pub fn dispatch_tes4_script_effect(
    game: &mut fnv_game::Game<'_>,
    source: FormId,
    effect_index: usize,
    caster: Option<FormId>,
    target: FormId,
) -> bool {
    game.dispatch_oblivion_slot(source, effect_index, caster, target).0
}

/// Synchronizes `Game::set_oblivion_frenzied()` with live `OblivionMagicActorEffects`
/// across application, overlapping Frenzy sources, expiry, dispel, and save hydration
/// (`B105`).
pub fn sync_oblivion_frenzy_states(
    ae: &OblivionMagicActorEffects,
    game: &mut fnv_game::game::Game<'_>,
) {
    let mut actors: std::collections::BTreeSet<FormId> =
        game.awareness.oblivion_frenzied.iter().copied().collect();
    actors.extend(ae.active_frenzies.keys().copied());
    for (&fid, &(ev, _)) in &ae.ai_effects {
        if matches!(ev, MagicAiEvent::Frenzy { .. }) {
            actors.insert(fid);
        }
    }
    for actor in actors {
        game.set_oblivion_frenzied(actor, ae.is_actor_frenzied(actor));
    }
}

/// Reflected hits use the player stat path but retain the reflector as script caster.
pub(crate) fn apply_reflected_player_projectile(
    runtime: &mut OblivionMagicRuntime,
    actor_effects: &mut OblivionMagicActorEffects,
    mut script: Option<&mut ScriptState>,
    proj: &OblivionProjectile,
    reflector: FormId,
    outcome: &EffectExecOutcome,
) {
    if let Some(ch) = script.as_deref_mut()
        .and_then(|s| s.rt.as_mut())
        .and_then(|rt| rt.game.player.oblivion.as_mut())
    {
        apply_self_effect_outcome(
            runtime, ch, proj.spell_id, proj.school, proj.magicka_cost,
            proj.source_kind, outcome, false,
        );
    }
    dispatch_or_queue_script_effect(
        actor_effects, script, proj.spell_id, reflector, proj.caster, outcome,
    );
}

/// Real spell projectile collision & MGEF delivery (`M2` + `M3` + `GAP-12` + `GAP-18`):
/// raycasts every in-flight projectile segment via `PhysState::ray`, resolves actor/world/lock
/// hits immediately, applies AoE splash via `HitVolumes::living`, executes `apply_hit`,
/// `Open Lock` (0 bounty), `Soul Trap`, `Paralyze`, `MagicAiEvent`, and awards school XP.
#[allow(clippy::too_many_arguments)]
pub(crate) fn step_oblivion_projectiles(
    mut flight: Option<ResMut<crate::scroll::ScrollFlight>>,
    time: Res<Time>,
    mut runtime: ResMut<OblivionMagicRuntime>,
    mut actor_effects: ResMut<OblivionMagicActorEffects>,
    mut phys: Option<ResMut<PhysState>>,
    hitvols: Option<Res<HitVolumes>>,
    mut sim: Option<ResMut<SimState>>,
    mut script: Option<ResMut<ScriptState>>,
    mut stats: Option<ResMut<CombatStats>>,
    mut feedback: Option<ResMut<HitFeedback>>,
    mut hud: Option<ResMut<HudMessage>>,
    mut actor_hits: MessageWriter<ActorHit>,
    (mut impacts, mut proj_impacts): (
        MessageWriter<OblivionMagicImpactEvent>,
        MessageWriter<OblivionMagicProjectileImpact>,
    ),
    mut efsh: MessageWriter<OblivionEfshVisualRequest>,
    mut sfx: MessageWriter<OblivionMagicSfxRequest>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() || runtime.projectiles.is_empty() {
        return;
    }
    let Some(data) = runtime.data.clone() else {
        return;
    };
    let caster_snap = runtime.actor.clone();
    let pending = std::mem::take(&mut runtime.projectiles);
    let mut keep = Vec::with_capacity(pending.len());

    for mut proj in pending {
        let prev = proj.pos;
        let step = [proj.vel[0] * dt, proj.vel[1] * dt, proj.vel[2] * dt];
        let seg_len = (step[0] * step[0] + step[1] * step[1] + step[2] * step[2]).sqrt();
        let next = [prev[0] + step[0], prev[1] + step[1], prev[2] + step[2]];

        let mount = if proj.caster == FormId::PLAYER_REF {
            crate::riding::mounted(script.as_deref()).map(|id| id.0)
        } else { None };
        let ray_hit = if seg_len > 1e-4 {
            let dir = [step[0] / seg_len, step[1] / seg_len, step[2] / seg_len];
            phys.as_deref_mut()
                .and_then(|p| p.ray(prev, dir, seg_len, crate::riding::attack_filter(mount)))
        } else {
            None
        };

        if let Some(hit) = ray_hit {
            proj.pos = hit.point;
            let mut hit_actors: Vec<FormId> = Vec::new();
            let mut hit_ref: Option<FormId> = None;

            match hit.owner {
                Owner::Actor { form_id, .. }
                    if form_id != FormId::PLAYER_REF.0 && form_id != proj.caster.0 =>
                {
                    hit_actors.push(FormId(form_id));
                }
                Owner::Character { id: form_id }
                    if form_id != FormId::PLAYER_REF.0
                        && form_id != proj.caster.0
                        && Some(form_id) != mount
                        && !script
                            .as_deref()
                            .and_then(|s| s.rt.as_ref())
                            .is_some_and(|rt| rt.game.is_dead(FormId(form_id))) =>
                {
                    hit_actors.push(FormId(form_id));
                }
                Owner::Ref { form_id, .. } => {
                    hit_ref = Some(FormId(form_id));
                }
                _ => {}
            }

            // Do this independently of actor splash. An area hit can reach
            // both an object and living actors, each once for this slot.
            if hit_ref.is_some() || proj.area_radius > 0. {
                if let (Some(p), Some(s), Some(world)) =
                    (phys.as_deref_mut(), script.as_deref_mut(), sim.as_deref_mut())
                {
                    let contact = crate::magic_contact::Contact::from_hit(&hit);
                    if contact.deliver(p, s, world, proj.spell_id, proj.caster, proj.effect_index, &proj.effect, &data) {
                        if let (Some(pending), Some(target)) = (flight.as_deref_mut(), hit_ref) {
                            pending.applied(proj.id, target);
                        }
                    }
                }
            }

            // AoE splash hits living actors within `area_radius` (`HitVolumes::living`).
            if proj.area_radius > 0.0 {
                let r_sq = proj.area_radius * proj.area_radius;
                if let Some(hv) = hitvols.as_deref() {
                    for &(fid, feet) in &hv.living {
                        let dx = feet[0] - hit.point[0];
                        let dy = feet[1] - hit.point[1];
                        let dz = (feet[2] + 64.0) - hit.point[2];
                        if dx * dx + dy * dy + dz * dz <= r_sq {
                            let id = FormId(fid);
                            if id != proj.caster && !hit_actors.contains(&id) {
                                hit_actors.push(id);
                            }
                        }
                    }
                }
            }

            // Handle `Open Lock` (`OPEN`) on targeted locked door/container (0 crime bounty, `GAP-18`).
            if proj.effect.effect_sig == *b"OPEN" {
                if let (Some(ref_id), Some(sim_st)) = (hit_ref, sim.as_deref_mut()) {
                    let power = (proj.effect.magnitude as f32 * proj.effectiveness).floor() as u8;
                    let locked_lvl = sim_st
                        .world
                        .peek(ref_id)
                        .and_then(|r| r.lock.as_ref())
                        .filter(|l| l.locked)
                        .map(|l| l.level);
                    if let Some(lvl) = locked_lvl {
                        if lvl < 100 && power >= lvl {
                            let _ = sim_st.world.unlock(ref_id);
                            if let Some(h) = hud.as_deref_mut() {
                                h.show("Lock opened by magic.".to_string());
                            }
                            info!("oblivion magic: Open Lock (power={power}) unlocked {ref_id} (0 bounty)");
                        } else if let Some(h) = hud.as_deref_mut() {
                            h.show("Lock is too hard for this Open spell.".to_string());
                        }
                    }
                }
            }

            if hit_actors.is_empty() {
                let dummy = EffectActorSnapshot { form_id: hit_ref.unwrap_or(FormId(0)), ..Default::default() };
                let mut outcome = execute_effect(&proj.effect, &data, &caster_snap, &dummy, proj.effectiveness);
                if outcome.script_effect_pending {
                    outcome.script_effect_index = Some(proj.effect_index);
                }
                sfx.write(OblivionMagicSfxRequest {
                    kind: if proj.area_radius > 0.0 { MagicSfxKind::Area } else { MagicSfxKind::Hit },
                    path: if proj.area_radius > 0.0 { proj.area_sound_path.clone() } else { proj.hit_sound_path.clone() },
                    at: Some(hit.point),
                });
                proj_impacts.write(OblivionMagicProjectileImpact {
                    projectile_id: proj.id,
                    spell_id: proj.spell_id,
                    target: dummy.form_id,
                    effect_sig: proj.effect.effect_sig,
                });
                impacts.write(OblivionMagicImpactEvent {
                    cast_id: proj.cast_id,
                    caster: proj.caster,
                    target: dummy.form_id,
                    spell_id: proj.spell_id,
                    position: hit.point,
                    effect_sig: proj.effect.effect_sig,
                    school: proj.school,
                    nif_path: proj.nif_path,
                    efsh: proj.efsh,
                    hit_sound_path: proj.hit_sound_path,
                    area_sound_path: proj.area_sound_path,
                    outcome,
                });
            } else {
                // Award school XP on hitting a valid actor target.
                if let Some(ch) = script
                    .as_deref_mut()
                    .and_then(|s| s.rt.as_mut())
                    .and_then(|rt| rt.game.player.oblivion.as_mut())
                {
                    let _ = ch.add_skill_xp(proj.school.as_skill(), proj.school.cast_xp());
                }
                for target_id in hit_actors {
                    let target_snap = build_target_effect_snapshot_with_effects(
                        target_id,
                        sim.as_deref(),
                        script.as_deref(),
                        Some(&actor_effects),
                    );
                    let roll_reflect = ((proj.age_secs * 13.7 + hit.point[0] * 0.017 + target_id.0 as f32 * 0.003).abs()).fract();
                    let roll_absorb = ((proj.age_secs * 29.3 + hit.point[1] * 0.019 + target_id.0 as f32 * 0.007).abs()).fract();
                    let resolution = resolve_hostile_magic_hit(
                        proj.effect_index,
                        &proj.effect,
                        &data,
                        &caster_snap,
                        &target_snap,
                        proj.effectiveness,
                        proj.magicka_cost,
                        proj.disable_reflect_absorb,
                        roll_reflect,
                        roll_absorb,
                    );
                    let (impact_caster, impact_target, mut outcome) = match resolution {
                        HostileHitResolution::Reflected {
                            caster_absorbed,
                            caster_magicka_restored,
                            outcome: refl_out,
                        } => {
                            if caster_absorbed {
                                if proj.caster == FormId::PLAYER_REF {
                                    if let Some(ch) = script
                                        .as_deref_mut()
                                        .and_then(|s| s.rt.as_mut())
                                        .and_then(|rt| rt.game.player.oblivion.as_mut())
                                    {
                                        ch.magicka = (ch.magicka + caster_magicka_restored)
                                            .min(ch.max_magicka());
                                        runtime.sync_actor_from_character(ch);
                                    }
                                }
                                (target_id, proj.caster, refl_out)
                            } else {
                                if proj.caster == FormId::PLAYER_REF {
                                    apply_reflected_player_projectile(
                                        &mut runtime, &mut actor_effects, script.as_deref_mut(),
                                        &proj, target_id, &refl_out,
                                    );
                                } else {
                                    apply_magic_outcome_to_target_with_gmst(
                                        proj.caster,
                                        target_id,
                                        proj.spell_id,
                                        hit.point,
                                        &refl_out,
                                        runtime.difficulty_damage_mult,
                                        &mut actor_effects,
                                        script.as_deref_mut(),
                                        sim.as_deref_mut(),
                                        stats.as_deref_mut(),
                                        feedback.as_deref_mut(),
                                        hud.as_deref_mut(),
                                        &mut actor_hits,
                                    );
                                }
                                (target_id, proj.caster, refl_out)
                            }
                        }
                        HostileHitResolution::Absorbed {
                            magicka_restored,
                            outcome: abs_out,
                        } => {
                            *actor_effects.target_magicka_delta.entry(target_id).or_insert(0.0) +=
                                magicka_restored;
                            actor_effects.touch_target_resource_timer(target_id, abs_out.duration_secs.max(1.0));
                            (proj.caster, target_id, abs_out)
                        }
                        HostileHitResolution::Applied { outcome: app_out } => {
                            // Apply Absorb* caster gains onto player when casting projectiles.
                            if proj.caster == FormId::PLAYER_REF
                                && (app_out.caster_health_delta != 0.0
                                    || app_out.caster_magicka_delta != 0.0
                                    || app_out.caster_fatigue_delta != 0.0)
                            {
                                if let Some(ch) = script
                                    .as_deref_mut()
                                    .and_then(|s| s.rt.as_mut())
                                    .and_then(|rt| rt.game.player.oblivion.as_mut())
                                {
                                    if app_out.caster_health_delta != 0.0 {
                                        ch.health = (ch.health + app_out.caster_health_delta)
                                            .clamp(0.0, ch.max_health);
                                    }
                                    if app_out.caster_magicka_delta != 0.0 {
                                        ch.magicka = (ch.magicka + app_out.caster_magicka_delta)
                                            .clamp(0.0, ch.max_magicka());
                                    }
                                    if app_out.caster_fatigue_delta != 0.0 {
                                        ch.fatigue = (ch.fatigue + app_out.caster_fatigue_delta)
                                            .clamp(0.0, ch.max_fatigue());
                                    }
                                    runtime.sync_actor_from_character(ch);
                                }
                            }
                            apply_magic_outcome_to_target_with_gmst(
                                target_id,
                                proj.caster,
                                proj.spell_id,
                                hit.point,
                                &app_out,
                                runtime.difficulty_damage_mult,
                                &mut actor_effects,
                                script.as_deref_mut(),
                                sim.as_deref_mut(),
                                stats.as_deref_mut(),
                                feedback.as_deref_mut(),
                                hud.as_deref_mut(),
                                &mut actor_hits,
                            );
                            // Scripted slots already deliver their hit callback during SCIT dispatch.
                            if proj.source_kind == ActiveEffectSourceKind::Scroll && !app_out.script_effect_pending {
                                if let (Some(rt), Some(sim)) = (
                                    script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut(),
                                ) {
                                    nvf_play::script::with_world(rt, sim, |rt| {
                                        if let Some(slot) = rt.game.data.effect_items.get(&proj.spell_id)
                                            .and_then(|items| items.get(proj.effect_index)) {
                                            rt.game.on_magic_effect_hit_code(target_id, slot.effect, Some(proj.caster));
                                        }
                                    });
                                }
                            }
                            if let Some(pending) = flight.as_deref_mut() {
                                pending.applied(proj.id, target_id);
                            }
                            (proj.caster, target_id, app_out)
                        }
                    };
                    let _ = &mut outcome;
                    if let Some(sh) = proj.efsh.as_ref() {
                        efsh.write(build_efsh_request(
                            impact_target,
                            sh,
                            EfshUsage::Hit,
                            outcome.duration_secs.max(1.0),
                        ));
                    }
                    proj_impacts.write(OblivionMagicProjectileImpact {
                        projectile_id: proj.id,
                        spell_id: proj.spell_id,
                        target: impact_target,
                        effect_sig: proj.effect.effect_sig,
                    });
                    impacts.write(OblivionMagicImpactEvent {
                        cast_id: proj.cast_id,
                        caster: impact_caster,
                        target: impact_target,
                        spell_id: proj.spell_id,
                        position: hit.point,
                        effect_sig: proj.effect.effect_sig,
                        school: proj.school,
                        nif_path: proj.nif_path.clone(),
                        efsh: proj.efsh.clone(),
                        hit_sound_path: proj.hit_sound_path.clone(),
                        area_sound_path: proj.area_sound_path.clone(),
                        outcome,
                    });
                }
                sfx.write(OblivionMagicSfxRequest {
                    kind: if proj.area_radius > 0.0 { MagicSfxKind::Area } else { MagicSfxKind::Hit },
                    path: if proj.area_radius > 0.0 { proj.area_sound_path } else { proj.hit_sound_path },
                    at: Some(hit.point),
                });
            }
            continue;
        }

        proj.pos = next;
        proj.age_secs += dt;
        if proj.age_secs >= MAX_PROJECTILE_LIFETIME_SECS {
            sfx.write(OblivionMagicSfxRequest {
                kind: MagicSfxKind::Fail,
                path: school_fail_sfx(proj.school).to_owned(),
                at: Some(proj.pos),
            });
        } else {
            keep.push(proj);
        }
    }
    runtime.projectiles = keep;
}

/// Captures souls into player's smallest suitable Soul Gem (Black Soul Gems before
/// Azura's Star per `GAP-17`) whenever a Soul-Trapped actor dies (`M3` + `M5`).
/// Consumes each trap at most once using the actor's actual soul level.
fn capture_souls_on_actor_deaths(
    mut runtime: ResMut<OblivionMagicRuntime>,
    mut actor_effects: ResMut<OblivionMagicActorEffects>,
    sim: Option<Res<SimState>>,
    script: Option<Res<ScriptState>>,
    mut hits: MessageReader<ActorHit>,
    mut hud: Option<ResMut<HudMessage>>,
    mut sfx: MessageWriter<OblivionMagicSfxRequest>,
) {
    for hit in hits.read() {
        if !hit.died {
            continue;
        }
        let target = FormId(hit.form_id);
        if let Some(res) = try_capture_soul_once(
            &mut runtime,
            &mut actor_effects,
            target,
            sim.as_deref(),
            script.as_deref(),
        ) {
            match res {
                SoulTrapResult::Captured { soul, .. } => {
                    if let Some(h) = hud.as_deref_mut() {
                        h.show(format!("Captured a {:?} soul!", soul));
                    }
                    sfx.write(OblivionMagicSfxRequest {
                        kind: MagicSfxKind::Hit,
                        path: school_hit_sfx(MagicSchool::Mysticism).to_owned(),
                        at: None,
                    });
                }
                SoulTrapResult::NpcRequiresBlackSoulGem => {
                    if let Some(h) = hud.as_deref_mut() {
                        h.show("No Black Soul Gem available to trap this soul.".to_string());
                    }
                }
                SoulTrapResult::NoSuitableGem => {
                    if let Some(h) = hud.as_deref_mut() {
                        h.show("No soul gem large enough to hold this soul.".to_string());
                    }
                }
                SoulTrapResult::TargetNotSoulTrapped => {}
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use fnv_game::oblivion_magic::{
        ALL_OBLIVION_MGEF_SIGS, BoundItemDef, EnchantmentType, LeveledSummonEntry, MgefKind,
        SoundRefDef, SummonTargetRef, MAX_ACTIVE_POTIONS, MGEF_FLAG_DETRIMENTAL, MGEF_FLAG_HOSTILE,
    };

    fn make_mgef(fid: u32, sig: [u8; 4], school: MagicSchool, flags: u32, nif: &str, assoc: u32, efsh: u32) -> OblivionMagicEffectDef {
        OblivionMagicEffectDef {
            form_id: FormId(fid),
            edid: String::from_utf8_lossy(&sig).into_owned(),
            sig,
            name: String::from_utf8_lossy(&sig).into_owned(),
            description: String::new(),
            model_path: nif.to_owned(),
            icon_path: String::new(),
            flags,
            base_cost: 2.0,
            associated_item: FormId(assoc),
            school,
            resist_value: -1,
            counter_effect_count: 0,
            counter_effects: Vec::new(),
            light_id: FormId(0x900),
            projectile_speed: 0.8,
            enchant_effect_id: FormId(efsh),
            enchant_shader_id: FormId(efsh),
            casting_sound_id: FormId(0x701),
            bolt_sound_id: FormId(0x702),
            hit_sound_id: FormId(0x703),
            area_sound_id: FormId(0x704),
            ce_enchant_factor: 1.0,
            ce_barter_factor: 1.0,
        }
    }

    fn make_test_magic_data() -> OblivionMagicData {
        let mut data = OblivionMagicData::default();
        for (idx, &sig) in ALL_OBLIVION_MGEF_SIGS.iter().enumerate() {
            let kind = MgefKind::from_sig(sig);
            let school = kind.map_or(MagicSchool::Alteration, MgefKind::school);
            let fid = 0x1000 + idx as u32;
            let flags = match &sig {
                b"FIDG" | b"FRDG" | b"SHDG" | b"DGHE" | b"POSN" | b"PARA" => {
                    MGEF_FLAG_HOSTILE | MGEF_FLAG_DETRIMENTAL
                }
                _ => 0,
            };
            let (nif, assoc) = match &sig {
                b"FIDG" => (r"meshes\magiceffects\fireball.nif", 0),
                b"REHE" => (r"meshes\magiceffects\restoration.nif", 0),
                b"SHLD" => (r"meshes\magiceffects\alteration.nif", 0),
                b"ZSCA" => (r"meshes\magiceffects\summondaedra.nif", 0x2001),
                b"ZDRE" => (r"meshes\magiceffects\summondaedra.nif", 0x2002),
                b"Z004" => (r"meshes\magiceffects\summonundead.nif", 0x2003),
                b"BWSW" => (r"meshes\magiceffects\binditem.nif", 0x3001),
                b"BACU" => (r"meshes\magiceffects\binditem.nif", 0x3002),
                _ => (school_effect_nif(school), 0),
            };
            let def = make_mgef(fid, sig, school, flags, nif, assoc, 0x801);
            data.magic_effects_by_sig.insert(sig, FormId(fid));
            data.magic_effects.insert(FormId(fid), def);
        }

        let efsh = EffectShaderDef {
            form_id: FormId(0x801),
            edid: "TestFireEFSH".to_owned(),
            flags: 0,
            fill_texture: r"textures\effects\firefill.dds".to_owned(),
            edge_texture: r"textures\effects\fireedge.dds".to_owned(),
            fill_color: [255, 128, 32, 200],
            edge_color: [255, 220, 120, 255],
            fill_alpha_fade_in: 0.1,
            fill_full_alpha_time: 1.0,
            fill_alpha_fade_out: 0.3,
            fill_persist_alpha_ratio: 0.5,
            fill_alpha_pulse_amp: 0.0,
            fill_alpha_pulse_freq: 0.0,
            tex_anim_uv: [0.0, 0.0],
            edge_falloff: 1.0,
            edge_alpha_fade_in: 0.1,
            edge_full_alpha_time: 1.0,
            edge_alpha_fade_out: 0.3,
            edge_persist_alpha_ratio: 0.5,
            edge_alpha_pulse_amp: 0.0,
            edge_alpha_pulse_freq: 0.0,
            fill_full_alpha_ratio: 1.0,
            edge_full_alpha_ratio: 1.0,
            mem_src_blend: 0,
            mem_blend_op: 0,
            mem_ztest: 0,
            mem_dest_blend: 0,
            data_size: 224,
        };
        data.effect_shaders.insert(FormId(0x801), efsh);

        for (id, path) in [
            (0x701u32, r"sound\fx\spl\spl_fireball_cast.wav"),
            (0x702, r"sound\fx\spl\spl_fireball_travel_lp.wav"),
            (0x703, r"sound\fx\spl\spl_fireball_hit.wav"),
            (0x704, r"sound\fx\spl\spl_fireball_hit.wav"),
        ] {
            data.sound_paths.insert(FormId(id), path.to_owned());
            data.sounds.insert(
                FormId(id),
                SoundRefDef {
                    form_id: FormId(id),
                    edid: format!("SPL_{id}"),
                    raw_path: path.to_owned(),
                    vfs_path: path.to_owned(),
                    min_dist: 0,
                    max_dist: 100,
                    freq_adj: 0,
                    flags: 0,
                    static_atten: 0,
                },
            );
        }

        // CREA summon (Scamp)
        data.summon_targets.insert(
            FormId(0x2001),
            SummonTargetRef {
                kind: SummonTargetKind::Creature,
                form_id: FormId(0x2001),
                edid: "CreatureScamp".to_owned(),
                name: "Scamp".to_owned(),
                model_path: r"meshes\creatures\scamp\skeleton.nif".to_owned(),
                lvlc_entries: Vec::new(),
            },
        );
        // NPC_ summon (Dremora)
        data.summon_targets.insert(
            FormId(0x2002),
            SummonTargetRef {
                kind: SummonTargetKind::Npc,
                form_id: FormId(0x2002),
                edid: "DremoraSummon".to_owned(),
                name: "Dremora".to_owned(),
                model_path: r"meshes\characters\_male\skeleton.nif".to_owned(),
                lvlc_entries: Vec::new(),
            },
        );
        // LVLC summon (Leveled Flesh Atronach)
        data.summon_targets.insert(
            FormId(0x2003),
            SummonTargetRef {
                kind: SummonTargetKind::LeveledCreature,
                form_id: FormId(0x2003),
                edid: "LLFleshAtronach".to_owned(),
                name: "Flesh Atronach".to_owned(),
                model_path: r"meshes\creatures\fleshatronach\skeleton.nif".to_owned(),
                lvlc_entries: vec![
                    LeveledSummonEntry { level: 1, ref_form_id: FormId(0x2010), count: 1 },
                    LeveledSummonEntry { level: 10, ref_form_id: FormId(0x2020), count: 1 },
                ],
            },
        );

        // Bound Daedric Sword + Cuirass
        data.bound_items.insert(
            FormId(0x3001),
            BoundItemDef {
                form_id: FormId(0x3001),
                edid: "BoundSword".to_owned(),
                name: "Bound Sword".to_owned(),
                is_weapon: true,
                model_paths: vec![r"meshes\weapons\daedric\longsword.nif".to_owned()],
            },
        );
        data.bound_items.insert(
            FormId(0x3002),
            BoundItemDef {
                form_id: FormId(0x3002),
                edid: "BoundCuirass".to_owned(),
                name: "Bound Cuirass".to_owned(),
                is_weapon: false,
                model_paths: vec![r"meshes\armor\daedric\m\cuirass.nif".to_owned()],
            },
        );

        data
    }

    pub(crate) fn make_runtime() -> (OblivionMagicRuntime, OblivionCharacterState) {
        let ch = OblivionCharacterState { magicka_bonus: 500.0, magicka: 500.0, ..Default::default() };
        let mut rt = OblivionMagicRuntime {
            data: Some(std::sync::Arc::new(make_test_magic_data())),
            ..Default::default()
        };
        rt.actor.form_id = FormId(0x14);
        rt.actor.level = 12;
        rt.sync_actor_from_character(&ch);
        (rt, ch)
    }

    pub(crate) fn make_spell(id: u32, sig: [u8; 4], delivery: CastDelivery, mag: u32, dur: u32, area: u32) -> SpellDef {
        SpellDef {
            form_id: FormId(id),
            edid: format!("Test_{id}"),
            name: format!("Test {id}"),
            spell_type: SpellType::Spell,
            cost: 10,
            mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: sig,
                magnitude: mag,
                area,
                duration: dur,
                delivery,
                actor_value: 0,
            }],
        }
    }

    #[test]
    fn self_attr_live_refresh_keeps_sibling_slots_and_reverts_once() {
        let (mut rt, mut ch) = make_runtime();
        let before = ch.attributes;
        let mut spell = make_spell(0x182, *b"FOAT", CastDelivery::OnSelf, 6, 3, 0);
        spell.flags = fnv_game::oblivion_magic::SPEL_FLAG_NO_AUTO_CALC;
        let mut second = spell.effects[0].clone();
        second.actor_value = 5;
        spell.effects.push(second);
        let mut cast = |spell: &SpellDef, ch: &mut OblivionCharacterState| {
            cast_oblivion_spell(
                &mut rt, ch, spell, AnimPerspective::FirstPerson, [0.; 3], [0., 1., 0.], 1., None, None, 1., 1.,
            )
        };
        for _ in 0..2 {
            assert!(cast(&spell, &mut ch).is_ok());
            assert_eq!(ch.attributes[0], before[0] + 6);
            assert_eq!(ch.attributes[5], before[5] + 6);
        }
        let paid = ch.magicka;
        spell.effects[1].actor_value = 99;
        assert!(matches!(cast(&spell, &mut ch), Err(RuntimeCastError::InvalidAttribute)));
        assert_eq!(ch.magicka, paid);
        assert_eq!(rt.state.active_effects.len(), 2);
        advance_magic_timers(&mut rt, Some(&mut ch), 4., 4., false);
        assert_eq!(ch.attributes, before);
        assert!(rt.state.active_effects.is_empty());
    }

    #[test]
    fn cast_self_touch_target_emit_real_nif_efsh_and_sfx() {
        let (mut rt, mut ch) = make_runtime();

        let self_spell = make_spell(0x101, *b"REHE", CastDelivery::OnSelf, 20, 1, 0);
        let Ok((_, self_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &self_spell,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            None,
            None,
            1.0,
            1.0,
        ) else {
            panic!("OnSelf cast should succeed");
        };
        assert_eq!(self_ev.cast_requests[0].clip_path, r"meshes\characters\_1stperson\castself.kf");
        assert_eq!(self_ev.impacts[0].nif_path, r"meshes\magiceffects\restoration.nif");
        assert!(!self_ev.efsh_requests.is_empty());
        assert_eq!(self_ev.efsh_requests[0].fill_texture, r"textures\effects\firefill.dds");

        let touch_spell = make_spell(0x102, *b"FIDG", CastDelivery::OnTouch, 15, 1, 0);
        let target = EffectActorSnapshot { form_id: FormId(0x99), health: 100.0, max_health: 100.0, ..Default::default() };
        let Ok((_, touch_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &touch_spell,
            AnimPerspective::ThirdPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            Some(&target),
            None,
            1.0,
            1.0,
        ) else {
            panic!("OnTouch cast should succeed");
        };
        assert_eq!(touch_ev.cast_requests[0].clip_path, r"meshes\characters\_male\casttouch.kf");
        assert_eq!(touch_ev.impacts[0].nif_path, r"meshes\magiceffects\fireball.nif");
        assert_eq!(touch_ev.sfx_requests[0].path, r"sound\fx\spl\spl_fireball_cast.wav");

        let target_spell = make_spell(0x103, *b"FIDG", CastDelivery::OnTarget, 25, 1, 10);
        let Ok((_, tgt_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &target_spell,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            None,
            None,
            1.0,
            1.0,
        ) else {
            panic!("OnTarget cast should succeed");
        };
        assert_eq!(tgt_ev.projectile_spawns.len(), 1);
        assert_eq!(tgt_ev.projectile_spawns[0].nif_path, r"meshes\magiceffects\fireball.nif");
        assert_eq!(tgt_ev.projectile_spawns[0].bolt_sound_path, r"sound\fx\spl\spl_fireball_travel_lp.wav");

        let step_ev = advance_oblivion_projectiles(&mut rt, 0.2, Some(&target));
        assert_eq!(step_ev.impacts.len(), 1);
        assert_eq!(step_ev.impacts[0].outcome.target_health_delta, -25.0);
        assert!(!step_ev.efsh_requests.is_empty());
        assert_eq!(step_ev.sfx_requests[0].kind, MagicSfxKind::Area);
    }

    #[test]
    fn summon_spawn_replace_expire_handles_crea_npc_and_lvlc() {
        let (mut rt, mut ch) = make_runtime();

        // 1. CREA summon
        let scamp = make_spell(0x201, *b"ZSCA", CastDelivery::OnSelf, 0, 20, 0);
        let Ok((_, ev1)) = cast_oblivion_spell(&mut rt, &mut ch, &scamp, AnimPerspective::FirstPerson, [0.0; 3], [0.0, 1.0, 0.0], 1.0, None, None, 1.0, 1.0) else {
            panic!("Scamp summon should succeed");
        };
        assert_eq!(ev1.summon_spawns[0].target_kind, SummonTargetKind::Creature);
        assert_eq!(ev1.summon_spawns[0].anim_folder, r"meshes\creatures\scamp\");
        assert!(ev1.summon_spawns[0].allied_to_caster);

        // 2. NPC_ summon replaces prior CREA summon
        let dremora = make_spell(0x202, *b"ZDRE", CastDelivery::OnSelf, 0, 30, 0);
        let Ok((_, ev2)) = cast_oblivion_spell(&mut rt, &mut ch, &dremora, AnimPerspective::FirstPerson, [0.0; 3], [0.0, 1.0, 0.0], 1.0, None, None, 1.0, 1.0) else {
            panic!("Dremora summon should succeed");
        };
        assert_eq!(ev2.summon_despawns.len(), 1);
        assert!(ev2.summon_despawns[0].replaced_by_recast);
        assert_eq!(ev2.summon_spawns[0].target_kind, SummonTargetKind::Npc);
        assert_eq!(ev2.summon_spawns[0].anim_folder, r"meshes\characters\_male\");

        // 3. LVLC summon resolves level-10 entry (caster level 12)
        let flesh = make_spell(0x203, *b"Z004", CastDelivery::OnSelf, 0, 10, 0);
        let Ok((_, ev3)) = cast_oblivion_spell(&mut rt, &mut ch, &flesh, AnimPerspective::FirstPerson, [0.0; 3], [0.0, 1.0, 0.0], 1.0, None, None, 1.0, 1.0) else {
            panic!("LVLC summon should succeed");
        };
        assert_eq!(ev3.summon_spawns[0].target_kind, SummonTargetKind::LeveledCreature);
        assert_eq!(ev3.summon_spawns[0].target_form_id, FormId(0x2020));

        // 4. Expiry emits despawn
        let tick = advance_magic_timers(&mut rt, Some(&mut ch), 11.0, 11.0, false);
        assert_eq!(tick.summon_despawns.len(), 1);
        assert!(!tick.summon_despawns[0].replaced_by_recast);
        assert!(rt.active_summon.is_none());
    }

    #[test]
    fn bound_gear_equips_real_daedric_nif_and_auto_vanishes_on_expiry() {
        let (mut rt, mut ch) = make_runtime();
        let bw = make_spell(0x301, *b"BWSW", CastDelivery::OnSelf, 0, 15, 0);
        let Ok((_, ev)) = cast_oblivion_spell(&mut rt, &mut ch, &bw, AnimPerspective::FirstPerson, [0.0; 3], [0.0, 1.0, 0.0], 1.0, None, None, 1.0, 1.0) else {
            panic!("Bound Sword should succeed");
        };
        assert_eq!(ev.bound_equips[0].slot, BoundSlot::Weapon);
        assert_eq!(ev.bound_equips[0].nif_paths, vec![r"meshes\weapons\daedric\longsword.nif".to_owned()]);
        assert!(rt.state.is_bound_item_unbreakable(FormId(0x3001)));

        let tick = advance_magic_timers(&mut rt, Some(&mut ch), 16.0, 16.0, false);
        assert_eq!(tick.bound_expires.len(), 1);
        assert_eq!(tick.bound_expires[0].slot, BoundSlot::Weapon);
        assert!(!rt.state.is_bound_item_unbreakable(FormId(0x3001)));
        assert!(rt.equipped_bound_nifs.is_empty());
    }

    #[test]
    fn potion_cap_enforces_max_4_and_emits_verified_sfx() {
        let (mut rt, _) = make_runtime();
        let make_pot = |id| PotionDef {
            form_id: FormId(id),
            edid: format!("Pot_{id}"),
            name: "Restore Health".to_owned(),
            model_path: String::new(),
            icon_path: String::new(),
            weight: 0.5,
            value: 20,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: *b"REHE",
                magnitude: 10,
                area: 0,
                duration: 30,
                delivery: CastDelivery::OnSelf,
                actor_value: 0,
            }],
        };
        for i in 1..=4 {
            let Ok((_, sfx)) = drink_oblivion_potion(&mut rt, &make_pot(0x400 + i)) else {
                panic!("Potion {i} should succeed");
            };
            assert_eq!(sfx.path, POTION_DRINK_SOUND_VFS);
        }
        assert_eq!(rt.active_potion_count(), MAX_ACTIVE_POTIONS);
        assert!(matches!(
            drink_oblivion_potion(&mut rt, &make_pot(0x405)),
            Err(PotionError::PotionCapReached { active: 4, max: 4 })
        ));
    }

    #[test]
    fn poison_one_charge_weapon_enchant_drain_and_ghost_bypass() {
        let (mut rt, _) = make_runtime();
        let poison = PotionDef {
            form_id: FormId(0x501),
            edid: "PoisonDamageHealth".to_owned(),
            name: "Poison".to_owned(),
            model_path: String::new(),
            icon_path: String::new(),
            weight: 0.1,
            value: 15,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: *b"DGHE",
                magnitude: 12,
                area: 0,
                duration: 1,
                delivery: CastDelivery::OnTouch,
                actor_value: 0,
            }],
        };
        let Some(apply_sfx) = apply_oblivion_poison(&mut rt, &poison) else {
            panic!("Poison apply should succeed");
        };
        assert_eq!(apply_sfx.path, POISON_APPLY_SOUND_VFS);

        rt.equipped_weapon_enchant = Some(EquippedEnchantedItem {
            form_id: FormId(0x550),
            enchantment: EnchantmentDef {
                form_id: FormId(0x551),
                edid: "EnchFire".to_owned(),
                enchantment_type: EnchantmentType::Weapon,
                charge_amount: 100,
                enchant_cost: 25,
                flags: 0,
                effects: vec![EffectItemDef {
                    effect_sig: *b"FIDG",
                    magnitude: 15,
                    area: 0,
                    duration: 1,
                    delivery: CastDelivery::OnTouch,
                    actor_value: 0,
                }],
            },
            current_charge: 100.0,
            max_charge: 100.0,
        });

        let ghost = EffectActorSnapshot {
            form_id: FormId(0x600),
            is_ghost: true,
            health: 80.0,
            max_health: 80.0,
            soul_trapped: true,
            ..Default::default()
        };
        let hit1 = on_weapon_strike_magic(&mut rt, &ghost, SoulLevel::Common, false, false, false, false);
        assert!(hit1.physical_bypasses_ghost);
        assert!(hit1.poison_outcome.is_some());
        assert_eq!(hit1.charge_consumed, 25.0);
        assert_eq!(hit1.remaining_charge, 75.0);

        // Second strike has no poison charge left, still drains weapon enchant.
        let hit2 = on_weapon_strike_magic(&mut rt, &ghost, SoulLevel::Common, false, false, true, false);
        assert!(hit2.poison_outcome.is_none());
        assert_eq!(hit2.remaining_charge, 50.0);
    }

    #[test]
    fn atronach_stunts_magicka_regen_and_absorbs_50_percent() {
        let (mut rt, mut ch) = make_runtime();
        let stunted_absorb = fnv_game::oblivion_magic::LoadedOriginProfile {
            magicka_bonus: 150.0,
            spell_absorb: 50.0,
            stunted_magicka: true,
            ..Default::default()
        };
        rt.apply_origin_profiles(&mut ch, None, None, Some(FormId(0x9001)), Some(&stunted_absorb));
        assert!(rt.state.stunted_magicka);
        assert!((rt.state.resists.spell_absorb - 50.0).abs() < 1e-4);

        ch.magicka = 50.0;
        let _ = advance_magic_timers(&mut rt, Some(&mut ch), 5.0, 5.0, false);
        assert!((ch.magicka - 50.0).abs() < 1e-4, "Atronach must not passively regen Magicka");

        let incoming = EffectItemDef {
            effect_sig: *b"FIDG",
            magnitude: 20,
            area: 0,
            duration: 1,
            delivery: CastDelivery::OnTarget,
            actor_value: 0,
        };
        let absorbed = rt.receive_incoming_effect(Some(&mut ch), FormId(0x777), &incoming, 40.0, false, 0.99, 0.25);
        assert_eq!(absorbed, IncomingEffectOutcome::Absorbed { magicka_restored: 40.0 });
        assert!((ch.magicka - 90.0).abs() < 1e-4);
    }

    #[test]
    fn all_145_mgef_signatures_execute_through_runtime() {
        let base_data = std::sync::Arc::new(make_test_magic_data());
        for (idx, &sig) in ALL_OBLIVION_MGEF_SIGS.iter().enumerate() {
            let mut ch = OblivionCharacterState { magicka_bonus: 500.0, magicka: 500.0, ..Default::default() };
            let mut rt = OblivionMagicRuntime {
                data: Some(base_data.clone()),
                ..Default::default()
            };
            rt.actor.form_id = FormId(0x14);
            rt.actor.level = 12;
            rt.sync_actor_from_character(&ch);
            let spell = make_spell(0x9000 + idx as u32, sig, CastDelivery::OnSelf, 10, 5, 0);
            let res = cast_oblivion_spell(
                &mut rt,
                &mut ch,
                &spell,
                AnimPerspective::FirstPerson,
                [0.0; 3],
                [0.0, 1.0, 0.0],
                1.0,
                None,
                None,
                1.0,
                1.0,
            );
            assert!(res.is_ok(), "MGEF {:?} failed to execute through runtime", String::from_utf8_lossy(&sig));
            let Ok((_, ev)) = res else { return };
            assert!(!ev.impacts.is_empty(), "MGEF {:?} emitted no impact", String::from_utf8_lossy(&sig));
            assert!(!ev.impacts[0].nif_path.is_empty(), "MGEF {:?} had empty NIF path", String::from_utf8_lossy(&sig));
        }
    }

    #[test]
    fn expired_ontarget_projectile_fizzles_without_hitting_caster() {
        let (mut rt, mut ch) = make_runtime();
        let initial_hp = ch.health;
        let target_spell = make_spell(0x9501, *b"FIDG", CastDelivery::OnTarget, 30, 1, 0);
        let Ok((_, cast_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &target_spell,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            None,
            None,
            1.0,
            1.0,
        ) else {
            panic!("OnTarget cast should succeed");
        };
        assert_eq!(cast_ev.projectile_spawns.len(), 1);

        let step = advance_oblivion_projectiles(&mut rt, MAX_PROJECTILE_LIFETIME_SECS + 1.0, None);
        assert!(rt.projectiles.is_empty(), "expired projectile must be removed");
        assert!(step.impacts.is_empty(), "expired projectile must NOT hit caster");
        assert_eq!(ch.health, initial_hp, "caster health must remain untouched");
        assert_eq!(step.sfx_requests.len(), 1);
        assert_eq!(step.sfx_requests[0].kind, MagicSfxKind::Fail);
    }

    #[test]
    fn whiffed_ontouch_cast_fizzles_without_hitting_caster() {
        let (mut rt, mut ch) = make_runtime();
        let initial_hp = ch.health;
        let touch_spell = make_spell(0x9502, *b"FIDG", CastDelivery::OnTouch, 30, 1, 0);
        let Ok((_, ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &touch_spell,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            None,
            None,
            1.0,
            1.0,
        ) else {
            panic!("OnTouch whiff cast should emit cast anim and fizzle");
        };
        assert_eq!(ev.cast_requests.len(), 1);
        assert!(ev.impacts.is_empty(), "whiffed OnTouch must NOT hit caster");
        assert_eq!(ch.health, initial_hp, "caster health must remain untouched");
        assert!(ev.sfx_requests.iter().any(|s| s.kind == MagicSfxKind::Fail));
    }

    #[test]
    fn ontouch_reflect_hits_caster_and_absorb_restores_target_magicka() {
        let (mut rt, mut ch) = make_runtime();
        ch.health = 100.0;
        ch.max_health = 100.0;
        rt.sync_actor_from_character(&ch);

        let touch_fire = make_spell(0x9503, *b"FIDG", CastDelivery::OnTouch, 20, 1, 0);
        let reflector = EffectActorSnapshot {
            form_id: FormId(0xA1),
            resists: fnv_game::oblivion_magic::ResistProfile {
                spell_reflect: 100.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let Ok((_, refl_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &touch_fire,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            Some(&reflector),
            None,
            0.0,
            1.0,
        ) else {
            panic!("reflected OnTouch should succeed");
        };
        assert_eq!(refl_ev.impacts.len(), 1);
        assert_eq!(refl_ev.impacts[0].caster, FormId(0xA1));
        assert_eq!(refl_ev.impacts[0].target, rt.actor.form_id);
        assert!((ch.health - 80.0).abs() < 1e-4, "caster must take reflected damage");

        let absorber = EffectActorSnapshot {
            form_id: FormId(0xA2),
            magicka: 10.0,
            max_magicka: 100.0,
            resists: fnv_game::oblivion_magic::ResistProfile {
                spell_absorb: 100.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let Ok((cast_out, abs_ev)) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &touch_fire,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            Some(&absorber),
            None,
            1.0,
            0.0,
        ) else {
            panic!("absorbed OnTouch should succeed");
        };
        assert_eq!(abs_ev.impacts.len(), 1);
        assert_eq!(abs_ev.impacts[0].target, FormId(0xA2));
        assert_eq!(abs_ev.impacts[0].outcome.target_health_delta, 0.0);
        assert!(
            (abs_ev.impacts[0].outcome.target_magicka_delta - cast_out.magicka_cost).abs() < 1e-4,
            "absorbed OnTouch must restore magicka_cost to target"
        );
    }

    #[test]
    fn self_effect_outcome_applies_weaknesses_normal_resist_attributes_and_skills() {
        let (mut rt, mut ch) = make_runtime();
        let initial_str = ch.attribute(fnv_game::oblivion_rpg::OblivionAttribute::Strength);
        let initial_blade = ch.skill(fnv_game::oblivion_rpg::OblivionSkill::Blade);
        let outcome = EffectExecOutcome {
            caster_health_delta: 5.0,
            weakness_updates: vec![(fnv_game::oblivion_magic::ResistKind::Fire, 25.0)],
            resist_normal_weapons_delta: 15.0,
            weakness_normal_weapons_delta: 10.0,
            attribute_deltas: vec![(fnv_game::oblivion_rpg::OblivionAttribute::Strength, 7.0)],
            skill_deltas: vec![(fnv_game::oblivion_rpg::OblivionSkill::Blade, 5.0)],
            ..Default::default()
        };
        ch.health = 50.0;
        ch.max_health = 100.0;
        apply_self_effect_outcome(
            &mut rt,
            &mut ch,
            FormId(1),
            MagicSchool::Restoration,
            0.0,
            ActiveEffectSourceKind::Spell,
            &outcome,
            true,
        );
        assert!((ch.health - 55.0).abs() < 1e-4);
        assert!((rt.state.weaknesses.fire - 25.0).abs() < 1e-4);
        assert!((rt.state.resist_normal_weapons - 15.0).abs() < 1e-4);
        assert!((rt.state.weakness_normal_weapons - 10.0).abs() < 1e-4);
        assert_eq!(ch.attribute(fnv_game::oblivion_rpg::OblivionAttribute::Strength), initial_str + 7);
        assert_eq!(ch.skill(fnv_game::oblivion_rpg::OblivionSkill::Blade), initial_blade + 5);
    }

    #[test]
    fn wave_h_magic_cold_load() {
        let empty = magic_snapshot_from_slice(b"{}").unwrap();
        assert!(empty.active_spell.is_none());
        let mut runtime = OblivionMagicRuntime::default();
        let spell = make_spell(0xfd000001, *b"REHE", CastDelivery::OnSelf, 20, 1, 0);
        let enchant = EnchantmentDef {
            form_id: FormId(0xfd800001),
            edid: "ench".into(),
            enchantment_type: EnchantmentType::Weapon,
            charge_amount: 80,
            enchant_cost: 4,
            flags: 0,
            effects: spell.effects.clone(),
        };
        runtime.custom_spells.insert(spell.form_id, spell.clone());
        runtime.custom_enchantments.insert(enchant.form_id, enchant.clone());
        runtime.item_charges.insert(FormId(0x01000005), 12.0);
        let mut snap = snapshot_oblivion_magic_state(&runtime);
        snap.active_spell = Some(spell.form_id);
        snap.pending_reanimates.push((FormId(0x01000006), 5));
        let mut wire = magic_snapshot_to_value(&snap).unwrap();
        let saved = ["base", "mod"].map(|name| fnv_save::PluginEntry { name: name.into(), size: 1 });
        let order = fnv_save::PluginRemap::from_names(&saved, &["base".into(), "new".into(), "mod".into()]);
        remap_oblivion_magic_hook(&mut wire, &order);
        let back = magic_snapshot_from_value(&wire).unwrap();
        let mut cold = OblivionMagicRuntime::default();
        hydrate_oblivion_magic_state(&mut cold, &back);
        assert_eq!(back.active_spell, Some(spell.form_id));
        assert_eq!(back.pending_reanimates, [(FormId(0x02000006), 5)]);
        assert_eq!(cold.item_charges[&FormId(0x02000005)], 12.0);
        assert_eq!(cold.custom_spells[&spell.form_id], spell);
        assert_eq!(cold.custom_enchantments[&enchant.form_id], enchant);
    }

    #[test]
    fn p0_5_magic_snapshot_hydrate_reset_and_alchemy_tier_gmst() {
        let mut rt = OblivionMagicRuntime {
            race: Some(PlayableRace::HighElf),
            birthsign: Some(BirthsignKind::Atronach),
            max_active_potions: 6,
            recharge_gold_mult: 1.5,
            ..Default::default()
        };
        rt.state.power_cooldowns.insert(FormId(0x0001_2345), 120.0);
        rt.state.stunted_magicka = true;
        rt.state.water_breathing = true;
        rt.soul_gems.push(InventorySoulGem {
            form_id: FormId(0x0003_82DF),
            capacity: SoulLevel::Grand,
            soul: SoulLevel::Grand,
            is_reusable: false,
            is_black: false,
        });

        let snap = snapshot_oblivion_magic_state(&rt);
        let json = magic_snapshot_to_vec(&snap).expect("serialize magic snapshot");
        let back = magic_snapshot_from_slice(&json).expect("deserialize");

        let mut rt2 = OblivionMagicRuntime::default();
        hydrate_oblivion_magic_state(&mut rt2, &back);
        assert_eq!(rt2.race, Some(PlayableRace::HighElf));
        assert_eq!(rt2.birthsign, Some(BirthsignKind::Atronach));
        assert_eq!(rt2.max_active_potions, 6);
        assert!((rt2.recharge_gold_mult - 1.5).abs() < 1e-4);
        assert_eq!(rt2.state.power_cooldowns.get(&FormId(0x0001_2345)), Some(&120.0));
        assert!(rt2.state.stunted_magicka);
        assert!(rt2.state.water_breathing);
        assert_eq!(rt2.soul_gems.len(), 1);
        assert!(rt2.projectiles.is_empty());
        assert!(rt2.active_summon.is_none());

        reset_oblivion_magic_runtime(&mut rt2);
        assert!(rt2.state.power_cooldowns.is_empty());
        assert!(!rt2.state.stunted_magicka);
        assert!(rt2.soul_gems.is_empty());
        assert_eq!(rt2.race, None);

        assert_eq!(max_potions_gmst_for_skill(10), "iMagicMaxPotionsNovice");
        assert_eq!(max_potions_gmst_for_skill(30), "iMagicMaxPotionsApprentice");
        assert_eq!(max_potions_gmst_for_skill(60), "iMagicMaxPotionsJourneyman");
        assert_eq!(max_potions_gmst_for_skill(80), "iMagicMaxPotionsExpert");
        assert_eq!(max_potions_gmst_for_skill(100), "iMagicMaxPotionsMaster");
    }

    #[test]
    fn w15_b17_2_reflect_absorb_pipeline_single_soul_trap_and_remap() {
        let (mut rt, _) = make_runtime();
        let eff = EffectItemDef {
            effect_sig: *b"FIDG",
            magnitude: 25,
            area: 0,
            duration: 0,
            delivery: CastDelivery::OnTarget,
            actor_value: 0,
        };
        let data = rt.data.as_ref().expect("magic data");
        let caster = EffectActorSnapshot {
            form_id: FormId::PLAYER_REF,
            magicka: 50.0,
            max_magicka: 200.0,
            resists: fnv_game::oblivion_magic::ResistProfile {
                spell_absorb: 100.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut target = EffectActorSnapshot {
            form_id: FormId(0x55),
            magicka: 10.0,
            max_magicka: 100.0,
            resists: fnv_game::oblivion_magic::ResistProfile {
                spell_reflect: 100.0,
                ..Default::default()
            },
            ..Default::default()
        };
        // Reflect -> caster 50% reflected Spell Absorption (roll 0.1 < 50% -> absorbed!).
        let r = resolve_hostile_magic_hit(0, &eff, data, &caster, &target, 1.0, 20.0, false, 0.0, 0.1);
        assert!(matches!(
            r,
            HostileHitResolution::Reflected {
                caster_absorbed: true,
                caster_magicka_restored,
                ..
            } if (caster_magicka_restored - 20.0).abs() < 1e-4
        ));
        // Target absorbs when no reflect.
        target.resists.spell_reflect = 0.0;
        target.resists.spell_absorb = 100.0;
        let a = resolve_hostile_magic_hit(0, &eff, data, &caster, &target, 1.0, 30.0, false, 0.5, 0.1);
        assert!(matches!(
            a,
            HostileHitResolution::Absorbed { magicka_restored, .. }
                if (magicka_restored - 30.0).abs() < 1e-4
        ));

        // Single-consume Soul Trap.
        let mut ae = OblivionMagicActorEffects::default();
        ae.soul_trapped.insert(FormId(0x77), 30.0);
        rt.soul_gems.push(InventorySoulGem {
            form_id: FormId(0x0003_82DF),
            capacity: SoulLevel::Grand,
            soul: SoulLevel::None,
            is_reusable: false,
            is_black: false,
        });
        rt.soul_gems.push(InventorySoulGem {
            form_id: FormId(0x0003_82DF),
            capacity: SoulLevel::Grand,
            soul: SoulLevel::None,
            is_reusable: false,
            is_black: false,
        });
        assert!(matches!(
            try_capture_soul_once(&mut rt, &mut ae, FormId(0x77), None, None),
            Some(SoulTrapResult::Captured { .. })
        ));
        assert!(
            try_capture_soul_once(&mut rt, &mut ae, FormId(0x77), None, None).is_none(),
            "second capture attempt must not fire"
        );
        assert_eq!(
            rt.soul_gems.iter().filter(|g| g.soul != SoulLevel::None).count(),
            1
        );

        // Save snapshot preserves item_charges, custom_item_enchants, and actor_effects,
        // and remaps plugin-owned FormIDs across load-order shifts.
        rt.item_charges.insert(FormId(0x0100_1234), 420.0);
        rt.custom_item_enchants.insert(
            FormId(0x0100_1234),
            CustomEnchantAttachment {
                enchant_id: FormId(0xFE80_0001),
                is_apparel: false,
                max_charge: 1600.0,
            },
        );
        ae.paralyzed.insert(FormId(0x0100_0088), 4.5);
        let snap = snapshot_oblivion_magic_state_with_actors(&rt, Some(&ae));
        let mut val = magic_snapshot_to_value(&snap).expect("serialize snap");
        let saved = [
            fnv_save::PluginEntry { name: "Oblivion.esm".into(), size: 0 },
            fnv_save::PluginEntry { name: "ModA.esp".into(), size: 0 },
        ];
        let current = ["Oblivion.esm".to_string(), "ModX.esp".to_string(), "ModA.esp".to_string()];
        let remap = fnv_save::PluginRemap::from_names(&saved, &current);
        remap_oblivion_magic_hook(&mut val, &remap);
        let roundtrip = magic_snapshot_from_value(&val).expect("deserialize remapped snap");
        let mut rt2 = OblivionMagicRuntime::default();
        hydrate_oblivion_magic_state(&mut rt2, &roundtrip);
        assert_eq!(rt2.item_charges.get(&FormId(0x0200_1234)), Some(&420.0));
        assert!(rt2.custom_item_enchants.contains_key(&FormId(0x0200_1234)));
        assert_eq!(roundtrip.paralyzed_actors, vec![(0x0200_0088, 4.5)]);
    }

    #[test]
    fn cast_all_four_schools_deducts_magicka_and_emits_efsh() {
        use fnv_game::oblivion_magic::{EffectShaderDef, OblivionMagicEffectDef};
        let mut data = OblivionMagicData::default();
        for (fid, edid) in [
            (0x0008_52FE, "effectFireDamage"),
            (0x0005_62C3, "effectRestoreHealth"),
            (0x0017_7E4F, "effectShield"),
            (0x0018_B576, "effectEnchantConjuration"),
        ] {
            data.effect_shaders.insert(
                FormId(fid),
                EffectShaderDef {
                    form_id: FormId(fid),
                    edid: edid.into(),
                    flags: 0,
                    fill_texture: String::new(),
                    edge_texture: String::new(),
                    fill_color: [128, 128, 255, 255],
                    edge_color: [255, 255, 255, 255],
                    fill_alpha_fade_in: 0.0,
                    fill_full_alpha_time: 0.0,
                    fill_alpha_fade_out: 0.0,
                    fill_persist_alpha_ratio: 1.0,
                    fill_alpha_pulse_amp: 0.0,
                    fill_alpha_pulse_freq: 0.0,
                    tex_anim_uv: [0.0, 0.0],
                    edge_falloff: 1.0,
                    edge_alpha_fade_in: 0.0,
                    edge_full_alpha_time: 0.0,
                    edge_alpha_fade_out: 0.0,
                    edge_persist_alpha_ratio: 1.0,
                    edge_alpha_pulse_amp: 0.0,
                    edge_alpha_pulse_freq: 0.0,
                    fill_full_alpha_ratio: 1.0,
                    edge_full_alpha_ratio: 1.0,
                    mem_src_blend: 0,
                    mem_blend_op: 0,
                    mem_ztest: 0,
                    mem_dest_blend: 0,
                    data_size: 96,
                },
            );
        }
        for (fid, sig, school, efsh_id) in [
            (0x1872, *b"FIDG", MagicSchool::Destruction, 0x0008_52FE),
            (0x188C, *b"REHE", MagicSchool::Restoration, 0x0005_62C3),
            (0x189C, *b"SHLD", MagicSchool::Alteration, 0x0017_7E4F),
            // Intentionally 0x0 to mirror vanilla Oblivion.esm `ZSKE`!
            (0x18BC, *b"ZSKE", MagicSchool::Conjuration, 0),
        ] {
            let name = String::from_utf8_lossy(&sig).into_owned();
            data.magic_effects_by_sig.insert(sig, FormId(fid));
            data.magic_effects.insert(
                FormId(fid),
                OblivionMagicEffectDef {
                    form_id: FormId(fid),
                    edid: name.clone(),
                    sig,
                    name,
                    description: String::new(),
                    model_path: String::new(),
                    icon_path: String::new(),
                    flags: 0,
                    base_cost: 1.0,
                    associated_item: FormId(0),
                    school,
                    resist_value: -1,
                    counter_effect_count: 0,
                    counter_effects: Vec::new(),
                    light_id: FormId(0),
                    projectile_speed: 0.0,
                    enchant_effect_id: FormId(efsh_id),
                    enchant_shader_id: FormId(0),
                    casting_sound_id: FormId(0),
                    bolt_sound_id: FormId(0),
                    hit_sound_id: FormId(0),
                    area_sound_id: FormId(0),
                    ce_enchant_factor: 1.0,
                    ce_barter_factor: 1.0,
                },
            );
        }
        let mut rt = OblivionMagicRuntime {
            data: Some(std::sync::Arc::new(data)),
            ..Default::default()
        };
        let mut ch = OblivionCharacterState {
            magicka: 200.0,
            max_health: 100.0,
            health: 50.0,
            ..Default::default()
        };
        ch.skills[fnv_game::oblivion_rpg::OblivionSkill::Destruction.index()] = 25;
        ch.skills[fnv_game::oblivion_rpg::OblivionSkill::Restoration.index()] = 25;
        ch.skills[fnv_game::oblivion_rpg::OblivionSkill::Alteration.index()] = 25;
        ch.skills[fnv_game::oblivion_rpg::OblivionSkill::Conjuration.index()] = 25;
        let cases = [
            (0xA97DF, *b"FIDG", CastDelivery::OnTarget, 10),
            (0x27442, *b"REHE", CastDelivery::OnSelf, 10),
            (0xA97A7, *b"SHLD", CastDelivery::OnSelf, 10),
            (0xAA05F, *b"ZSKE", CastDelivery::OnSelf, 20),
        ];
        for (fid, sig, delivery, cost) in cases {
            let spell = SpellDef {
                form_id: FormId(fid),
                edid: format!("Probe_{fid:X}"),
                name: format!("Probe_{fid:X}"),
                spell_type: SpellType::Spell,
                cost,
                mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
                flags: 0,
                effects: vec![EffectItemDef {
                    effect_sig: sig,
                    magnitude: 8,
                    area: 0,
                    duration: 10,
                    delivery,
                    actor_value: -1,
                }],
            };
            let mp_before = ch.magicka;
            let (_outcome, events) = cast_oblivion_spell(
                &mut rt,
                &mut ch,
                &spell,
                AnimPerspective::FirstPerson,
                [0.0; 3],
                [0.0, 1.0, 0.0],
                1.0,
                None,
                None,
                1.0,
                1.0,
            )
            .expect("probe school cast succeeds");
            assert!(ch.magicka < mp_before, "spell {fid:X} must deduct magicka");
            assert!(!events.cast_requests.is_empty(), "spell {fid:X} must emit cast_request");
            assert!(!events.efsh_requests.is_empty(), "spell {fid:X} must emit efsh_request");
        }
    }

    #[test]
    fn b141_remap_drops_missing_plugin_selection_and_cooldown_prevents_slot_alias() {
        let mut snap = OblivionMagicRuntimeSnapshot::default();
        snap.active_spell = Some(FormId(0x0100_1234));
        snap.state.race_id = Some(FormId(0x0200_0001));
        snap.state.power_cooldowns.insert(FormId(0x0100_5555), 3600.0);
        snap.state.power_cooldowns.insert(FormId(0x0200_6666), 7200.0);

        let mut val = magic_snapshot_to_value(&snap).unwrap();
        let remap = fnv_save::PluginRemap::from_names(
            &[
                fnv_save::PluginEntry { name: "Base.esm".into(), size: 0 },
                fnv_save::PluginEntry { name: "Removed.esp".into(), size: 0 },
                fnv_save::PluginEntry { name: "Moved.esp".into(), size: 0 },
            ],
            &["Base.esm".into(), "Moved.esp".into()],
        );
        remap_oblivion_magic_hook(&mut val, &remap);
        let out = magic_snapshot_from_value(&val).unwrap();
        assert_eq!(out.active_spell, None, "missing plugin active spell must drop instead of aliasing slot 01");
        assert_eq!(out.state.race_id, Some(FormId(0x0100_0001)), "retained plugin moved 02 -> 01");
        assert!(
            !out.state.power_cooldowns.contains_key(&FormId(0x0100_5555)),
            "missing plugin cooldown must drop instead of colliding on reused slot 01"
        );
        assert_eq!(
            out.state.power_cooldowns.get(&FormId(0x0100_6666)).copied(),
            Some(7200.0),
            "moved plugin cooldown remaps 02 -> 01"
        );
    }

    #[test]
    fn record_driven_spell_cost_and_heal_magnitude_respect_spit_skill_luck_and_effectiveness() {
        use fnv_game::oblivion_magic::{
            actual_spell_casting_cost, SPEL_FLAG_NO_AUTO_CALC,
        };
        use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionSkill};

        let mut data = OblivionMagicData::default();
        let rehe_fid = FormId(0x00FE_0100);
        data.magic_effects_by_sig.insert(*b"REHE", rehe_fid);
        data.magic_effects.insert(
            rehe_fid,
            fnv_game::oblivion_magic::OblivionMagicEffectDef {
                form_id: rehe_fid,
                edid: "REHE".into(),
                sig: *b"REHE",
                name: "Restore Health".into(),
                description: String::new(),
                model_path: String::new(),
                icon_path: String::new(),
                flags: 0,
                base_cost: 10.0,
                associated_item: FormId(0),
                school: MagicSchool::Restoration,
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
            },
        );

        let auto_calc_spell = SpellDef {
            form_id: FormId(0x00FE_0001),
            edid: "SyntheticMend".into(),
            name: "Synthetic Mend".into(),
            spell_type: SpellType::Spell,
            cost: 999,
            mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: *b"REHE",
                magnitude: 10,
                area: 0,
                duration: 0,
                delivery: CastDelivery::OnSelf,
                actor_value: -1,
            }],
        };

        let mut ch = OblivionCharacterState::default();
        ch.skills[OblivionSkill::Restoration.index()] = 5;
        ch.attributes[OblivionAttribute::Luck.index()] = 50;
        ch.magicka = 100.0;
        ch.health = 50.0;
        ch.max_health = 100.0;

        assert_eq!(actual_spell_casting_cost(&auto_calc_spell, &data, &ch), 25.0);

        ch.skills[OblivionSkill::Restoration.index()] = 50;
        assert_eq!(actual_spell_casting_cost(&auto_calc_spell, &data, &ch), 15.0);

        let mut manual_spell = auto_calc_spell.clone();
        manual_spell.flags = SPEL_FLAG_NO_AUTO_CALC;
        manual_spell.cost = 12;
        assert_eq!(actual_spell_casting_cost(&manual_spell, &data, &ch), 9.0);

        let mut rt = OblivionMagicRuntime::default();
        rt.data = Some(std::sync::Arc::new(data));
        let (out_full, _) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &auto_calc_spell,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            1.0,
            None,
            None,
            1.0,
            1.0,
        )
        .expect("unarmored heal succeeds");
        assert_eq!(out_full.magicka_cost, 15.0);
        assert!((ch.health - 60.0).abs() < 1e-4, "100% effectiveness restores 10 HP");

        ch.health = 50.0;
        let _ = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &auto_calc_spell,
            AnimPerspective::FirstPerson,
            [0.0; 3],
            [0.0, 1.0, 0.0],
            0.80,
            None,
            None,
            1.0,
            1.0,
        )
        .expect("armored heal succeeds");
        assert!((ch.health - 58.0).abs() < 1e-4, "80% armor effectiveness scales 10 HP -> 8 HP");
    }

    #[test]
    fn w10_magic_snapshot_order_invariance() {
        use fnv_game::oblivion_rpg::MasteryTier;
        let mk_spell = |id: u32, name: &str| SpellDef {
            form_id: FormId(id),
            edid: format!("TestSpell{id}"),
            name: name.to_string(),
            spell_type: SpellType::Spell,
            cost: 15,
            mastery: MasteryTier::Novice,
            flags: 0,
            effects: Vec::new(),
        };
        let mk_potion = |id: u32, name: &str| PotionDef {
            form_id: FormId(id),
            edid: format!("TestPotion{id}"),
            name: name.to_string(),
            weight: 0.5,
            value: 10,
            flags: 0,
            effects: Vec::new(),
            model_path: String::new(),
            icon_path: String::new(),
        };
        let mk_ench = |id: u32| EnchantmentDef {
            form_id: FormId(id),
            edid: format!("TestEnch{id}"),
            enchantment_type: EnchantmentType::Weapon,
            charge_amount: 500,
            enchant_cost: 25,
            flags: 0,
            effects: Vec::new(),
        };
        let mk_att = |ench_id: u32| CustomEnchantAttachment {
            enchant_id: FormId(ench_id),
            is_apparel: false,
            max_charge: 500.0,
        };
        let gem_a = InventorySoulGem {
            form_id: FormId(0x0001_5B8E),
            capacity: SoulLevel::Lesser,
            soul: SoulLevel::Petty,
            is_black: false,
            is_reusable: false,
        };
        let gem_b = InventorySoulGem {
            form_id: FormId(0x0003_82E0),
            capacity: SoulLevel::Grand,
            soul: SoulLevel::Grand,
            is_black: false,
            is_reusable: false,
        };

        let mut rt_a = OblivionMagicRuntime::default();
        let mut ae_a = OblivionMagicActorEffects::default();
        rt_a.item_instance_charges.insert((FormId(0x100), 1), 50.0);
        rt_a.item_instance_charges.insert((FormId(0x200), 2), 75.0);
        rt_a.custom_item_enchants.insert(FormId(0x100), mk_att(0xFD80_0001));
        rt_a.custom_item_enchants.insert(FormId(0x200), mk_att(0xFD80_0002));
        rt_a.custom_spells.insert(FormId(0xFD00_0001), mk_spell(0xFD00_0001, "Alpha"));
        rt_a.custom_spells.insert(FormId(0xFD00_0002), mk_spell(0xFD00_0002, "Beta"));
        rt_a.custom_potions.insert(FormId(0xFD40_0001), mk_potion(0xFD40_0001, "Tonic A"));
        rt_a.custom_potions.insert(FormId(0xFD40_0002), mk_potion(0xFD40_0002, "Tonic B"));
        rt_a.custom_enchantments.insert(FormId(0xFD80_0001), mk_ench(0xFD80_0001));
        rt_a.custom_enchantments.insert(FormId(0xFD80_0002), mk_ench(0xFD80_0002));
        rt_a.soul_gems = vec![gem_a, gem_b];
        ae_a.soul_trapped.insert(FormId(0x301), 10.0);
        ae_a.soul_trapped.insert(FormId(0x302), 20.0);
        ae_a.paralyzed.insert(FormId(0x303), 5.0);
        ae_a.paralyzed.insert(FormId(0x304), 8.0);
        ae_a.pending_reanimates = vec![(FormId(0x401), 5), (FormId(0x402), 10)];
        ae_a.charm_casters.insert(FormId(0x501), FormId(0x14));
        ae_a.charm_casters.insert(FormId(0x502), FormId(0x14));

        // Populate a second runtime/actor-effects in strictly reversed insertion order.
        let mut rt_b = OblivionMagicRuntime::default();
        let mut ae_b = OblivionMagicActorEffects::default();
        rt_b.item_instance_charges.insert((FormId(0x200), 2), 75.0);
        rt_b.item_instance_charges.insert((FormId(0x100), 1), 50.0);
        rt_b.custom_item_enchants.insert(FormId(0x200), mk_att(0xFD80_0002));
        rt_b.custom_item_enchants.insert(FormId(0x100), mk_att(0xFD80_0001));
        rt_b.custom_spells.insert(FormId(0xFD00_0002), mk_spell(0xFD00_0002, "Beta"));
        rt_b.custom_spells.insert(FormId(0xFD00_0001), mk_spell(0xFD00_0001, "Alpha"));
        rt_b.custom_potions.insert(FormId(0xFD40_0002), mk_potion(0xFD40_0002, "Tonic B"));
        rt_b.custom_potions.insert(FormId(0xFD40_0001), mk_potion(0xFD40_0001, "Tonic A"));
        rt_b.custom_enchantments.insert(FormId(0xFD80_0002), mk_ench(0xFD80_0002));
        rt_b.custom_enchantments.insert(FormId(0xFD80_0001), mk_ench(0xFD80_0001));
        rt_b.soul_gems = vec![gem_a, gem_b];
        ae_b.soul_trapped.insert(FormId(0x302), 20.0);
        ae_b.soul_trapped.insert(FormId(0x301), 10.0);
        ae_b.paralyzed.insert(FormId(0x304), 8.0);
        ae_b.paralyzed.insert(FormId(0x303), 5.0);
        ae_b.pending_reanimates = vec![(FormId(0x401), 5), (FormId(0x402), 10)];
        ae_b.charm_casters.insert(FormId(0x502), FormId(0x14));
        ae_b.charm_casters.insert(FormId(0x501), FormId(0x14));

        let snap_a = snapshot_oblivion_magic_state_with_actors(&rt_a, Some(&ae_a));
        let snap_b = snapshot_oblivion_magic_state_with_actors(&rt_b, Some(&ae_b));
        let json_a = serde_json::to_string(&snap_a).expect("serialize snap_a");
        let json_b = serde_json::to_string(&snap_b).expect("serialize snap_b");
        assert_eq!(json_a, json_b, "reversed insertion order must yield byte-identical JSON");
        let sha_a = fnv_util::sha256::hex(json_a.as_bytes());
        let sha_b = fnv_util::sha256::hex(json_b.as_bytes());
        assert_eq!(sha_a, sha_b, "reversed insertion order must yield identical SHA-256");

        // Negative control: mutating one charge must change the canonical digest.
        rt_b.item_instance_charges.insert((FormId(0x100), 1), 49.0);
        let snap_mut = snapshot_oblivion_magic_state_with_actors(&rt_b, Some(&ae_b));
        let json_mut = serde_json::to_string(&snap_mut).expect("serialize snap_mut");
        let sha_mut = fnv_util::sha256::hex(json_mut.as_bytes());
        assert_ne!(sha_a, sha_mut, "mutating one charge must change canonical SHA-256");
    }

    #[test]
    fn w10_mgef_projectile_speed_override() {
        let mut mgef_1x = make_mgef(
            0x9001,
            *b"FIDG",
            MagicSchool::Destruction,
            MGEF_FLAG_HOSTILE | MGEF_FLAG_DETRIMENTAL,
            r"meshes\magiceffects\bolt.nif",
            0,
            0,
        );
        mgef_1x.projectile_speed = 1.0;

        let mut mgef_2x = mgef_1x.clone();
        mgef_2x.form_id = FormId(0x9002);
        mgef_2x.sig = *b"SHDG";
        mgef_2x.projectile_speed = 2.0;

        let base = fnv_oblivion::magic::DEFAULT_PROJECTILE_SPEED;
        let speed_1x = resolve_mgef_projectile_speed(Some(&mgef_1x), None);
        let speed_2x = resolve_mgef_projectile_speed(Some(&mgef_2x), None);
        assert!((speed_1x - base).abs() < 1e-4);
        assert!(
            (speed_2x - 2.0 * speed_1x).abs() < 1e-4,
            "MGEF projectile_speed = 2.0 must double velocity vs 1.0 (got {speed_2x} vs {speed_1x})"
        );

        // Live launch_projectile consumer: overriding winning MGEF changes projectile velocity without recompiling.
        let mut mgef_shdg_1x = mgef_1x.clone();
        mgef_shdg_1x.form_id = FormId(0x9002);
        mgef_shdg_1x.sig = *b"SHDG";
        let mut data = OblivionMagicData::default();
        data.magic_effects_by_sig.insert(*b"SHDG", mgef_shdg_1x.form_id);
        data.magic_effects.insert(mgef_shdg_1x.form_id, mgef_shdg_1x);
        let eff = EffectItemDef {
            effect_sig: *b"SHDG",
            magnitude: 20,
            area: 0,
            duration: 0,
            delivery: CastDelivery::OnTarget,
            actor_value: -1,
        };
        let cast = ProjectileCast {
            cast_id: 1,
            caster: FormId::PLAYER_REF,
            source: FormId(0x9010),
            kind: ActiveEffectSourceKind::Spell,
            origin: [0.0; 3],
            look_dir: [0.0, 1.0, 0.0],
            effectiveness: 1.0,
            ignores_los: false,
            disable_reflect_absorb: false,
            magicka_cost: 20.0,
        };
        let mut rt = OblivionMagicRuntime::default();
        rt.data = Some(std::sync::Arc::new(data));
        let mut ev1 = MagicCastEvents::default();
        launch_projectile(&mut rt, &mut ev1, &cast, &eff, 0, MagicSchool::Destruction);
        let v1 = ev1.projectile_spawns[0].velocity[1];

        // Override winning MGEF projectile_speed to 2.0x in-place (simulating plugin override).
        let dmut = rt.data_mut().expect("magic data");
        dmut.magic_effects_by_sig.insert(*b"SHDG", mgef_2x.form_id);
        dmut.magic_effects.insert(mgef_2x.form_id, mgef_2x);
        let mut ev2 = MagicCastEvents::default();
        launch_projectile(&mut rt, &mut ev2, &cast, &eff, 0, MagicSchool::Destruction);
        let v2 = ev2.projectile_spawns[0].velocity[1];
        assert!(
            (v2 - 2.0 * v1).abs() < 1e-4,
            "overriding MGEF.projectile_speed to 2.0 must double launched projectile velocity ({v1} -> {v2})"
        );

        // Negative controls: absent MGEF, 0.0, negative, and NaN all fall back cleanly to 1.0x.
        assert!((resolve_mgef_projectile_speed(None, None) - base).abs() < 1e-4);
        for bad in [0.0_f32, -3.5_f32, f32::NAN, f32::INFINITY] {
            let mut mgef_bad = mgef_1x.clone();
            mgef_bad.projectile_speed = bad;
            assert!(
                (resolve_mgef_projectile_speed(Some(&mgef_bad), None) - base).abs() < 1e-4,
                "invalid MGEF projectile_speed {bad} must fall back to 1.0x ({base})"
            );
        }
    }

    #[test]
    fn w10_r2_magic_snapshot_preserves_soul_gem_and_reanimate_order_on_round_trip() {
        let gem_a = InventorySoulGem {
            form_id: FormId(0x0001_5B8E),
            capacity: SoulLevel::Lesser,
            soul: SoulLevel::Petty,
            is_black: false,
            is_reusable: false,
        };
        let gem_b = InventorySoulGem {
            form_id: FormId(0x0003_82E0),
            capacity: SoulLevel::Grand,
            soul: SoulLevel::Grand,
            is_black: false,
            is_reusable: false,
        };
        let reanim_a = (FormId(0x0004_0001), 5u32);
        let reanim_b = (FormId(0x0004_0002), 10u32);

        // Populate soul_gems and pending_reanimates deliberately out of FormId order,
        // while inserting HashMap-backed actor effects in opposite orders across two runtimes.
        let mut rt_1 = OblivionMagicRuntime::default();
        let mut ae_1 = OblivionMagicActorEffects::default();
        rt_1.soul_gems = vec![gem_b, gem_a];
        ae_1.pending_reanimates = vec![reanim_b, reanim_a];
        ae_1.soul_trapped.insert(FormId(0x301), 10.0);
        ae_1.soul_trapped.insert(FormId(0x302), 20.0);

        let mut rt_2 = OblivionMagicRuntime::default();
        let mut ae_2 = OblivionMagicActorEffects::default();
        rt_2.soul_gems = vec![gem_b, gem_a];
        ae_2.pending_reanimates = vec![reanim_b, reanim_a];
        ae_2.soul_trapped.insert(FormId(0x302), 20.0);
        ae_2.soul_trapped.insert(FormId(0x301), 10.0);

        let snap_1 = snapshot_oblivion_magic_state_with_actors(&rt_1, Some(&ae_1));
        let snap_2 = snapshot_oblivion_magic_state_with_actors(&rt_2, Some(&ae_2));
        let json_1 = serde_json::to_string(&snap_1).expect("serialize snap_1");
        let json_2 = serde_json::to_string(&snap_2).expect("serialize snap_2");
        assert_eq!(
            fnv_util::sha256::hex(json_1.as_bytes()),
            fnv_util::sha256::hex(json_2.as_bytes()),
            "reversed HashMap insertion order must still produce identical digest"
        );

        let decoded: OblivionMagicRuntimeSnapshot =
            serde_json::from_str(&json_1).expect("deserialize snapshot");
        let mut restored_rt = OblivionMagicRuntime::default();
        let mut restored_ae = OblivionMagicActorEffects::default();
        hydrate_oblivion_magic_state(&mut restored_rt, &decoded);
        hydrate_oblivion_magic_actor_effects(&mut restored_ae, &decoded);

        assert_eq!(
            restored_rt.soul_gems,
            vec![gem_b, gem_a],
            "positional soul_gems[0] order must survive snapshot -> JSON -> restore"
        );
        assert_eq!(
            restored_ae.pending_reanimates,
            vec![reanim_b, reanim_a],
            "FIFO pending_reanimates[0] order must survive snapshot -> JSON -> restore"
        );
    }
}
