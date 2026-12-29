//! Native Oblivion 3D magic render constants, school lighting/material helpers,
//! projectile/summon/bound-gear/EFSH tracking resources, and unit tests.

use std::collections::{BTreeMap, HashMap, VecDeque};

use bevy::prelude::*;
use fnv_game::oblivion_magic::{BoundSlot, MagicSchool, MgefKind, OblivionMagicData, SpellDef};
use fnv_sim::FormId;
use nvf_assets::nif_material::NifMaterial;
use nvf_play::space;

/// Choose a live hotkey spell. Debug access relaxes spellbook membership only.
pub fn select_live_spell<'a>(
    data: &'a OblivionMagicData,
    selected_id: Option<FormId>,
    known_spells: &[FormId],
    shift_summon: bool,
) -> Option<&'a SpellDef> {
    let debug = std::env::var("NVF_OBL_DEBUG_SUMMON").is_ok_and(|v| v == "1");
    let eligible = |s: &&SpellDef| {
        s.spell_type.is_player_castable() && (debug || known_spells.contains(&s.form_id))
    };
    if shift_summon {
        return data
            .spells
            .values()
            .filter(eligible)
            .filter(|s| {
                s.effects.iter().any(|e| {
                    MgefKind::from_sig(e.effect_sig).is_some_and(MgefKind::is_summon)
                })
            })
            .min_by_key(|s| {
                let preferred = s.effects.iter().any(|e| {
                    MgefKind::from_sig(e.effect_sig) == Some(MgefKind::SummonSkeleton)
                });
                (!preferred, s.cost, s.form_id.0)
            });
    }

    selected_id
        .and_then(|id| data.spells.get(&id))
        .filter(eligible)
        .or_else(|| {
            if debug {
                data.spells.values().find(eligible)
            } else {
                known_spells
                    .iter()
                    .filter_map(|id| data.spells.get(id))
                    .find(|s| s.spell_type.is_player_castable())
            }
        })
}

/// Maximum lifetime (seconds) for a rendered flying spell projectile before auto-despawn.
pub const MAX_RENDER_PROJECTILE_LIFETIME_SECS: f32 = 10.0;

/// Maximum concurrent rendered spell projectile entities.
pub const MAX_ACTIVE_PROJECTILES: usize = 32;

/// Distance (game units) within which an impact event matches and retires a flying projectile.
pub const IMPACT_MATCH_RADIUS: f32 = 160.0;

/// Duration (seconds) for an impact NIF flash and light pulse.
pub const IMPACT_FLASH_DURATION_SECS: f32 = 0.35;

/// Duration (seconds) for a spell cast hand/camera light flash.
pub const CAST_FLASH_DURATION_SECS: f32 = 0.35;

/// Duration (seconds) for a Conjuration summon spawn light burst.
pub const SUMMON_BURST_DURATION_SECS: f32 = 1.2;

/// Forward offset (game units) for live-spawned Conjuration summons relative to the player.
pub const SUMMON_FORWARD_OFFSET: f32 = 90.0;

/// Rightward offset (game units) for live-spawned Conjuration summons relative to the player.
pub const SUMMON_RIGHT_OFFSET: f32 = 28.0;

/// Forward distance (game units) in front of the player eye for live `C`-key spell launches.
pub const LIVE_CAST_FORWARD_OFFSET: f32 = 72.0;

/// Frame-0 pre-warm window (seconds) for flying Oblivion spell projectile NIF emitters
/// so their flame/frost/shock particle trail renders crisply right after launch.
pub const PROJECTILE_PREWARM_SECS: f32 = 0.22;

/// Frame-0 pre-warm window (seconds) for Oblivion spell impact NIF flash emitters.
pub const IMPACT_PREWARM_SECS: f32 = 0.08;

/// Preferred embedded `NiControllerSequence` names (priority order, case-insensitive)
/// for flying Oblivion spell projectiles (`fireball.nif`, `frostcloud.nif`, `shockbolt.nif`, etc.).
pub const OBLIVION_PROJECTILE_SEQUENCES: &[&str] = &[
    "SpecialIdle_Projectile",
    "Bolt",
    "Projectile",
    "SpecialIdle_AreaEffect",
    "SpecialIdle_Cast",
];

/// Preferred embedded `NiControllerSequence` names (priority order, case-insensitive)
/// for Oblivion spell impact / area-effect flashes.
pub const OBLIVION_IMPACT_SEQUENCES: &[&str] = &[
    "SpecialIdle_HitEffect",
    "SpecialIdle_AreaEffect",
    "Hit",
    "AreaEffect",
    "SpecialIdle_Cast",
];

/// Preferred embedded `NiControllerSequence` names (priority order, case-insensitive)
/// for Oblivion spell cast visuals.
pub const OBLIVION_CAST_SEQUENCES: &[&str] = &["SpecialIdle_Cast", "Cast"];

/// Summon AI combat & follow tuning constants (`M4`).
pub const SUMMON_AGGRO_RADIUS: f32 = 900.0;
pub const SUMMON_MELEE_REACH: f32 = 110.0;
pub const SUMMON_FOLLOW_DISTANCE: f32 = 115.0;
pub const SUMMON_MOVE_SPEED: f32 = 165.0;
pub const SUMMON_ATTACK_COOLDOWN_SECS: f32 = 1.25;

// ============================================================================
// Pure Colour / Transform / Clip-Selection Helpers (directly unit-testable)
// ============================================================================

/// Returns the display-space RGB tint for a magic school (with element overrides for Destruction).
pub fn school_light_color(school: MagicSchool, effect_sig: Option<[u8; 4]>) -> [f32; 3] {
    if school == MagicSchool::Destruction {
        if let Some(sig) = effect_sig {
            return match &sig {
                b"FIDG" | b"DGFR" => [1.0, 0.36, 0.10],
                b"FRDG" | b"FRSH" => [0.28, 0.80, 1.0],
                b"SHDG" => [0.58, 0.72, 1.0],
                _ => [1.0, 0.42, 0.16],
            };
        }
        return [1.0, 0.38, 0.12];
    }
    match school {
        MagicSchool::Alteration => [0.45, 0.90, 0.72],
        MagicSchool::Conjuration => [0.64, 0.30, 1.0],
        MagicSchool::Destruction => [1.0, 0.38, 0.12],
        MagicSchool::Illusion => [0.95, 0.86, 0.34],
        MagicSchool::Mysticism => [0.56, 0.44, 0.98],
        MagicSchool::Restoration => [1.0, 0.88, 0.42],
    }
}

/// Returns the nominal display-value brightness for a school light source.
pub const fn school_brightness(school: MagicSchool) -> f32 {
    match school {
        MagicSchool::Destruction => 1.65,
        MagicSchool::Restoration => 1.15,
        MagicSchool::Conjuration => 1.10,
        MagicSchool::Illusion => 1.00,
        MagicSchool::Mysticism => 0.95,
        MagicSchool::Alteration => 0.90,
    }
}

/// Returns `(brightness, range)` for a flying projectile's dynamic `PointLight`,
/// keeping cavern walls and floors warmly lit without clipping pure white.
pub fn projectile_light_params(school: MagicSchool, area_radius: f32) -> (f32, f32) {
    let brightness = school_brightness(school) * 1.15;
    let range = (area_radius.max(0.0) * 18.0).clamp(180.0, 320.0);
    (brightness, range)
}

/// Returns `true` for explosion / AoE disc shapes (e.g. `areaEffectFlat:0` inside
/// `fireball.nif`) that should stay hidden while a spell projectile is in flight.
pub fn is_area_effect_shape_name(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("areaeffect")
}

/// Returns the orientation quaternion for a flying projectile in game space (Z-up, +Y forward).
pub fn projectile_rotation_game(velocity: [f32; 3]) -> Quat {
    let dir = Vec3::from_array(velocity);
    if dir.length_squared() <= f32::EPSILON {
        Quat::IDENTITY
    } else {
        Quat::from_rotation_arc(Vec3::Y, dir.normalize())
    }
}

/// Returns the orientation quaternion for a flying projectile in Bevy space (Y-up, -Z forward).
pub fn projectile_rotation_bevy(velocity: [f32; 3]) -> Quat {
    let dir = space::to_bevy(velocity);
    if dir.length_squared() <= f32::EPSILON {
        Quat::IDENTITY
    } else {
        Quat::from_rotation_arc(Vec3::NEG_Z, dir.normalize())
    }
}

/// Resolves a summon spawn position ~90 game units in front-right of `feet` along `heading`.
pub fn summon_spawn_position(feet: [f32; 3], heading: f32) -> [f32; 3] {
    let fwd = space::look_dir(heading, 0.0);
    let right = [fwd[1], -fwd[0], 0.0];
    [
        feet[0] + fwd[0] * SUMMON_FORWARD_OFFSET + right[0] * SUMMON_RIGHT_OFFSET,
        feet[1] + fwd[1] * SUMMON_FORWARD_OFFSET + right[1] * SUMMON_RIGHT_OFFSET,
        feet[2],
    ]
}

/// Returns preferred player skeleton bone candidates for attaching a `BoundSlot` (`M4`).
pub const fn bound_slot_bone_candidates(slot: BoundSlot) -> &'static [&'static str] {
    match slot {
        BoundSlot::Weapon => &["Weapon", "Bip01 R Hand"],
        BoundSlot::Shield => &["Shield", "Bip01 L Forearm"],
        BoundSlot::Helmet => &["Bip01 Head"],
        BoundSlot::Cuirass => &["Bip01 Spine2", "Bip01 Spine1"],
        BoundSlot::Gauntlets => &["Bip01 L Hand", "Bip01 R Hand"],
        BoundSlot::Greaves => &["Bip01 Pelvis", "Bip01 L Thigh"],
        BoundSlot::Boots => &["Bip01 L Foot", "Bip01 R Foot"],
    }
}

/// Converts a game-space point and rotation into a `Transform` in either `WorldRoot` (game space)
/// or Bevy root space.
pub fn place_transform(pos_game: [f32; 3], rot_game: Quat, in_world_root: bool) -> Transform {
    if in_world_root {
        Transform {
            translation: Vec3::from_array(pos_game),
            rotation: rot_game,
            scale: Vec3::ONE,
        }
    } else {
        Transform {
            translation: space::to_bevy(pos_game),
            rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2) * rot_game,
            scale: Vec3::ONE,
        }
    }
}

/// Picks the best `.kf` clip path matching `keyword` (e.g. `idle`, `forward`, `attack`)
/// for a summoned creature or NPC.
pub fn pick_clip_by_keyword(
    kf_clips: &[String],
    anim_folder: &str,
    nif_path: &str,
    keyword: &str,
) -> Option<String> {
    let exact_suffix = format!("\\{keyword}.kf");
    let exact_bare = format!("{keyword}.kf");
    if let Some(exact) = kf_clips.iter().find(|p| {
        let lower = p.replace('/', "\\").to_ascii_lowercase();
        lower.ends_with(&exact_suffix) || lower == exact_bare
    }) {
        return Some(exact.clone());
    }
    if let Some(root_match) = kf_clips.iter().find(|p| {
        let lower = p.replace('/', "\\").to_ascii_lowercase();
        !lower.contains("\\idleanims\\") && lower.contains(keyword) && lower.ends_with(".kf")
    }) {
        return Some(root_match.clone());
    }
    if let Some(any_match) = kf_clips.iter().find(|p| {
        let lower = p.replace('/', "\\").to_ascii_lowercase();
        lower.contains(keyword) && lower.ends_with(".kf")
    }) {
        return Some(any_match.clone());
    }
    if keyword == "idle" {
        let folder = anim_folder.trim().replace('/', "\\");
        if !folder.is_empty() {
            let norm = if folder.ends_with('\\') { folder } else { format!("{folder}\\") };
            return Some(format!("{norm}idle.kf"));
        }
        let nif_norm = nif_path.trim().replace('/', "\\");
        return nif_norm
            .rfind('\\')
            .map(|idx| format!("{}\\idle.kf", &nif_norm[..idx]));
    }
    None
}

/// Returns `true` when an active magic effect in TES4 Oblivion must NOT paint a permanent
/// `EFSH` shader membrane over its actor (passive racial/creature abilities such as
/// `AbUndeadFleshResist` / `AbRaceBreton` and inactive condition-failed effects).
#[inline]
pub const fn skip_passive_effect_shader(permanent: bool, inactive: bool) -> bool {
    permanent || inactive
}

/// Applies an `EFSH` shader tint cleanly onto a cloned `NifMaterial` without mutating the source.
pub fn efsh_tinted_material(
    base_mat: &NifMaterial,
    fill_color: [u8; 4],
    edge_color: [u8; 4],
) -> NifMaterial {
    let mut out = base_mat.clone();
    let f_a = (f32::from(fill_color[3]) / 255.0).clamp(0.0, 1.0);
    let e_a = (f32::from(edge_color[3]) / 255.0).clamp(0.0, 1.0);
    let strength = (0.28 * f_a + 0.36 * e_a).clamp(0.08, 0.75);
    let fr = f32::from(fill_color[0]) / 255.0;
    let fg = f32::from(fill_color[1]) / 255.0;
    let fb = f32::from(fill_color[2]) / 255.0;
    let er = f32::from(edge_color[0]) / 255.0;
    let eg = f32::from(edge_color[1]) / 255.0;
    let eb = f32::from(edge_color[2]) / 255.0;

    let base_em = out.base.emissive;
    out.base.emissive = LinearRgba::new(
        base_em.red + (fr * 0.5 + er * 0.5) * strength,
        base_em.green + (fg * 0.5 + eg * 0.5) * strength,
        base_em.blue + (fb * 0.5 + eb * 0.5) * strength,
        base_em.alpha,
    );

    let tint_mix = (0.22 * f_a).clamp(0.0, 0.35);
    let bc = out.base.base_color.to_linear();
    out.base.base_color = Color::LinearRgba(LinearRgba::new(
        bc.red * (1.0 - tint_mix) + fr * tint_mix,
        bc.green * (1.0 - tint_mix) + fg * tint_mix,
        bc.blue * (1.0 - tint_mix) + fb * tint_mix,
        bc.alpha,
    ));
    out
}

/// Applies translucent alpha fade for `Invisibility` / `Chameleon` (`M3`).
pub fn stealth_cloak_material(base_mat: &NifMaterial, alpha: f32) -> NifMaterial {
    let mut out = base_mat.clone();
    let a = alpha.clamp(0.08, 1.0);
    let bc = out.base.base_color.to_linear();
    out.base.base_color = Color::LinearRgba(LinearRgba::new(bc.red, bc.green, bc.blue, a));
    out.base.alpha_mode = AlphaMode::Blend;
    out
}

/// Checks whether a live projectile has exceeded its maximum render lifetime.
#[inline]
pub fn projectile_expired(age_secs: f32) -> bool {
    !age_secs.is_finite() || age_secs >= MAX_RENDER_PROJECTILE_LIFETIME_SECS
}

/// Computes the squared distance between two 3D points in game space.
#[inline]
pub fn dist_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

// ============================================================================
// Tracking Resources & Components
// ============================================================================

/// Active flying spell projectile state tracked by [`ActiveOblivionProjectiles`].
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ActiveProjectileEntry {
    pub projectile_id: u64,
    pub spell_id: FormId,
    pub entity: Entity,
    pub position: [f32; 3],
    pub velocity: [f32; 3],
    pub age_secs: f32,
    pub in_world_root: bool,
}

/// Resource tracking live flying Oblivion spell projectile NIF entities (capped at 32).
#[derive(Resource, Debug, Default)]
pub struct ActiveOblivionProjectiles {
    pub entries: VecDeque<ActiveProjectileEntry>,
}

impl ActiveOblivionProjectiles {
    /// Steps every active projectile by `velocity * dt`, returning entries that expired.
    pub fn step(&mut self, dt_secs: f32) -> Vec<Entity> {
        let dt = if dt_secs.is_finite() && dt_secs > 0.0 { dt_secs } else { 0.0 };
        let mut expired = Vec::new();
        self.entries.retain_mut(|entry| {
            entry.position[0] += entry.velocity[0] * dt;
            entry.position[1] += entry.velocity[1] * dt;
            entry.position[2] += entry.velocity[2] * dt;
            entry.age_secs += dt;
            if projectile_expired(entry.age_secs) {
                expired.push(entry.entity);
                false
            } else {
                true
            }
        });
        expired
    }

    /// Inserts a new projectile, returning the evicted oldest entity if the cap is exceeded.
    pub fn push(&mut self, entry: ActiveProjectileEntry) -> Option<Entity> {
        let evicted = if self.entries.len() >= MAX_ACTIVE_PROJECTILES {
            self.entries.pop_front().map(|old| old.entity)
        } else {
            None
        };
        self.entries.push_back(entry);
        evicted
    }

    /// Removes and returns the closest active projectile matching `spell_id` near `pos`.
    pub fn take_matching(&mut self, spell_id: FormId, pos: [f32; 3]) -> Option<ActiveProjectileEntry> {
        let max_sq = IMPACT_MATCH_RADIUS * IMPACT_MATCH_RADIUS;
        let idx = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.spell_id == spell_id && dist_sq(e.position, pos) <= max_sq)
            .min_by(|(_, a), (_, b)| {
                dist_sq(a.position, pos)
                    .partial_cmp(&dist_sq(b.position, pos))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i)?;
        self.entries.remove(idx)
    }
}

/// Unique key identifying a live Conjuration summon owned by a caster.
pub type SummonKey = (FormId, FormId, FormId);

/// Active summoned creature/NPC entity tracked by [`ActiveOblivionSummons`].
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ActiveSummonEntry {
    pub entity: Entity,
    pub remaining_secs: f32,
}

/// Resource tracking live Oblivion Conjuration summon entities.
#[derive(Resource, Debug, Default)]
pub struct ActiveOblivionSummons {
    pub entries: BTreeMap<SummonKey, ActiveSummonEntry>,
}

impl ActiveOblivionSummons {
    /// Inserts or replaces a summon entry, returning any previous entity to despawn.
    pub fn insert(&mut self, key: SummonKey, entry: ActiveSummonEntry) -> Option<Entity> {
        self.entries.insert(key, entry).map(|prev| prev.entity)
    }

    /// Removes a summon entry matching `key`, returning its entity to despawn.
    pub fn remove(&mut self, key: &SummonKey) -> Option<Entity> {
        self.entries.remove(key).map(|entry| entry.entity)
    }

    /// Removes all summons matching `(caster, source_spell)`, returning their entities.
    pub fn remove_by_spell(&mut self, caster: FormId, source_spell: FormId) -> Vec<Entity> {
        let keys: Vec<SummonKey> = self
            .entries
            .keys()
            .copied()
            .filter(|&(c, s, _)| c == caster && s == source_spell)
            .collect();
        keys.into_iter()
            .filter_map(|k| self.entries.remove(&k).map(|v| v.entity))
            .collect()
    }
}

/// Unique key identifying a live bound weapon or armor piece.
pub type BoundGearKey = (FormId, BoundSlot);

/// Active bound Daedric item entry tracked by [`ActiveOblivionBoundGear`].
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ActiveBoundGearEntry {
    pub entities: Vec<Entity>,
    pub remaining_secs: f32,
}

/// Resource tracking live Oblivion bound weapon and armor entities.
#[derive(Resource, Debug, Default)]
pub struct ActiveOblivionBoundGear {
    pub entries: BTreeMap<BoundGearKey, ActiveBoundGearEntry>,
}

impl ActiveOblivionBoundGear {
    /// Inserts or replaces a bound gear entry, returning any prior entities to despawn.
    pub fn insert(&mut self, key: BoundGearKey, entry: ActiveBoundGearEntry) -> Vec<Entity> {
        self.entries
            .insert(key, entry)
            .map(|prev| prev.entities)
            .unwrap_or_default()
    }

    /// Removes a bound gear entry matching `(caster, slot)` and returns its entities.
    pub fn remove(&mut self, key: &BoundGearKey) -> Vec<Entity> {
        self.entries
            .remove(key)
            .map(|entry| entry.entities)
            .unwrap_or_default()
    }
}

/// Active `EFSH` visual overlay record storing original handles for lossless restoration.
#[derive(Debug, Clone)]
pub struct ActiveEfshEntry {
    pub remaining_secs: f32,
    pub restored_handles: Vec<(Entity, Handle<NifMaterial>)>,
}

/// Resource tracking live `EFSH` shader overlays on actor meshes.
#[derive(Resource, Debug, Default)]
pub struct ActiveOblivionEfshOverlays {
    pub by_target: HashMap<FormId, ActiveEfshEntry>,
}

impl ActiveOblivionEfshOverlays {
    /// Steps overlay timers and returns expired entries whose original materials must be restored.
    pub fn step(&mut self, dt_secs: f32) -> Vec<ActiveEfshEntry> {
        let dt = if dt_secs.is_finite() && dt_secs > 0.0 { dt_secs } else { 0.0 };
        let expired_keys: Vec<FormId> = self
            .by_target
            .iter_mut()
            .filter_map(|(&fid, entry)| {
                entry.remaining_secs -= dt;
                (entry.remaining_secs <= 0.0).then_some(fid)
            })
            .collect();
        expired_keys
            .into_iter()
            .filter_map(|fid| self.by_target.remove(&fid))
            .collect()
    }
}

/// Live Night-Eye state tracked for M3 (`NEYE`).
#[derive(Resource, Debug, Default)]
pub struct OblivionNightEyeState {
    pub active: bool,
    pub light_entity: Option<Entity>,
}

/// Live orbiting `Light` (`LGHT`) spell entity tracked for M3.
#[derive(Resource, Debug, Default)]
pub struct OblivionSpellLightState {
    pub light_entity: Option<Entity>,
    pub phase_secs: f32,
}

/// Live `Telekinesis` (`TELE`) extra grab reach exposed for activation (`M3`).
#[derive(Resource, Debug, Default)]
pub struct OblivionTelekinesisState {
    pub extra_reach_units: f32,
}

/// Tracks non-destructive player material alpha cloak for `Invisibility` / `Chameleon` (`M3`).
#[derive(Resource, Debug, Default)]
pub struct OblivionPlayerCloakState {
    pub applied_alpha: Option<f32>,
    pub restored_handles: Vec<(Entity, Handle<NifMaterial>)>,
}

/// Cumulative runtime telemetry for Oblivion magic 3D rendering.
#[derive(Resource, Debug, Default)]
pub struct OblivionMagicRenderStats {
    pub casts: u64,
    pub projectiles_spawned: u64,
    pub impacts_rendered: u64,
    pub efsh_applied: u64,
    pub impact_material_updates: u64,
    pub summons_spawned: u64,
    pub summons_despawned: u64,
    pub bound_equipped: u64,
    pub bound_expired: u64,
    pub sfx_forwarded: u64,
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b122_debug_fallback_checks_every_spell_type() {
        use fnv_game::oblivion_magic::{CastDelivery, EffectItemDef, SpellType};

        // Isolate the debug setting from all other tests in this process.
        if std::env::var("NVF_OBL_DEBUG_SUMMON").as_deref() != Ok("1") {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg(std::thread::current().name().unwrap())
                .env("NVF_OBL_DEBUG_SUMMON", "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }

        let make = |id: u32, st: SpellType, sig: [u8; 4]| SpellDef {
            form_id: FormId(id),
            edid: format!("Synth{id:x}"),
            name: format!("Synth {id:x}"),
            spell_type: st,
            cost: 10,
            mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
            flags: 0,
            effects: vec![EffectItemDef {
                effect_sig: sig,
                magnitude: 5,
                area: 0,
                duration: 0,
                delivery: CastDelivery::OnSelf,
                actor_value: 0,
            }],
        };
        for (kind, allowed) in [
            (SpellType::Disease, false),
            (SpellType::Ability, false),
            (SpellType::Poison, false),
            (SpellType::Spell, true),
            (SpellType::Power, true),
            (SpellType::LesserPower, true),
        ] {
            let mut data = OblivionMagicData::default();
            let spell = make(42, kind, *b"ZSKE");
            let id = spell.form_id;
            data.spells.insert(id, spell);
            for shift in [false, true] {
                for selected in [None, Some(id)] {
                    assert_eq!(
                        select_live_spell(&data, selected, &[], shift).map(|s| s.form_id),
                        allowed.then_some(id),
                        "{kind:?}, shift={shift}, selected={selected:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn school_colors_and_bound_bone_candidates_are_valid() {
        let fire = school_light_color(MagicSchool::Destruction, Some(*b"FIDG"));
        let frost = school_light_color(MagicSchool::Destruction, Some(*b"FRDG"));
        assert!(fire[0] > fire[2]);
        assert!(frost[2] > frost[0]);
        assert_eq!(bound_slot_bone_candidates(BoundSlot::Weapon)[0], "Weapon");
        assert_eq!(bound_slot_bone_candidates(BoundSlot::Shield)[0], "Shield");
        assert_eq!(bound_slot_bone_candidates(BoundSlot::Helmet)[0], "Bip01 Head");
    }

    #[test]
    fn projectile_tracking_steps_evicts_at_cap_and_expires() {
        let mut active = ActiveOblivionProjectiles::default();
        let e1 = Entity::from_raw_u32(1).expect("valid entity");
        assert!(active
            .push(ActiveProjectileEntry {
                projectile_id: 1,
                spell_id: FormId(0x100),
                entity: e1,
                position: [0.0, 0.0, 0.0],
                velocity: [100.0, 200.0, 0.0],
                age_secs: 0.0,
                in_world_root: true,
            })
            .is_none());

        assert!(active.step(0.5).is_empty());
        assert_eq!(active.entries[0].position, [50.0, 100.0, 0.0]);
        assert_eq!(active.take_matching(FormId(0x100), [55.0, 105.0, 0.0]).map(|m| m.entity), Some(e1));

        for i in 0..(MAX_ACTIVE_PROJECTILES + 2) {
            let e = Entity::from_raw_u32((i + 10) as u32).expect("valid entity");
            let evicted = active.push(ActiveProjectileEntry {
                projectile_id: i as u64,
                spell_id: FormId(0x200),
                entity: e,
                position: [0.0; 3],
                velocity: [0.0, 10.0, 0.0],
                age_secs: 0.0,
                in_world_root: true,
            });
            assert_eq!(evicted.is_some(), i >= MAX_ACTIVE_PROJECTILES);
        }
        assert_eq!(active.entries.len(), MAX_ACTIVE_PROJECTILES);
        assert_eq!(active.step(MAX_RENDER_PROJECTILE_LIFETIME_SECS + 0.1).len(), MAX_ACTIVE_PROJECTILES);
    }

    #[test]
    fn summon_and_bound_gear_maps_replace_and_clean_up() {
        let mut summons = ActiveOblivionSummons::default();
        let e_old = Entity::from_raw_u32(1).expect("valid entity");
        let e_new = Entity::from_raw_u32(2).expect("valid entity");
        let key: SummonKey = (FormId(0x14), FormId(0x201), FormId(0xC8BCF));
        assert!(summons.insert(key, ActiveSummonEntry { entity: e_old, remaining_secs: 20.0 }).is_none());
        assert_eq!(summons.insert(key, ActiveSummonEntry { entity: e_new, remaining_secs: 30.0 }), Some(e_old));
        assert_eq!(summons.remove(&key), Some(e_new));

        let mut bound = ActiveOblivionBoundGear::default();
        let bkey: BoundGearKey = (FormId(0x14), BoundSlot::Weapon);
        assert!(bound.insert(bkey, ActiveBoundGearEntry { entities: vec![e_old], remaining_secs: 15.0 }).is_empty());
        assert_eq!(bound.remove(&bkey), vec![e_old]);
    }

    #[test]
    fn projectile_sequences_area_effect_filter_and_lighting_are_sensible() {
        assert_eq!(OBLIVION_PROJECTILE_SEQUENCES[0], "SpecialIdle_Projectile");
        assert!(OBLIVION_PROJECTILE_SEQUENCES.contains(&"Bolt"));
        assert_eq!(OBLIVION_IMPACT_SEQUENCES[0], "SpecialIdle_HitEffect");
        assert!(OBLIVION_IMPACT_SEQUENCES.contains(&"SpecialIdle_AreaEffect"));
        assert_eq!(OBLIVION_CAST_SEQUENCES[0], "SpecialIdle_Cast");

        assert!(is_area_effect_shape_name("areaEffectFlat:0"));
        assert!(is_area_effect_shape_name("areaEffectFlat01:0"));
        assert!(!is_area_effect_shape_name("PCloud Projectile Local"));

        let (b, r) = projectile_light_params(MagicSchool::Destruction, 0.0);
        assert!(b > 1.0 && b < 3.0, "destruction projectile brightness must not clip white: {b}");
        assert!((180.0..=320.0).contains(&r), "unexpected projectile light range: {r}");
        let (_, r_wide) = projectile_light_params(MagicSchool::Destruction, 50.0);
        assert_eq!(r_wide, 320.0);
        const { assert!(LIVE_CAST_FORWARD_OFFSET >= 64.0) };

        // Passive TES4 abilities (`permanent = true`, e.g. `AbUndeadFleshResist` / `AbRaceBreton`)
        // must not permanently coat creatures/NPCs in solid red/purple EFSH membranes.
        assert!(skip_passive_effect_shader(true, false));
        assert!(skip_passive_effect_shader(false, true));
        assert!(skip_passive_effect_shader(true, true));
        assert!(!skip_passive_effect_shader(false, false));
    }
}
