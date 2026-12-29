//! TES4 magic record definitions and binary subrecord decoders
//! (`MGEF`, `EFSH`, `SOUN`, `SPEL`, `ENCH`, `ALCH`, `INGR`, `APPA`, `SLGM`, `SGST`).
//!
//! Byte offsets verified empirically against `Oblivion.esm` (`[observed: Oblivion.esm/BSA]`).

use std::collections::BTreeMap;

use fnv_esm::raw::Record;
use fnv_esm::LoadOrder;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};

use super::{
    normalize_apparatus_quality, ApparatusType, CastDelivery, EnchantmentType, MagicSchool,
    SoulLevel, SpellType, MGEF_FLAG_DETRIMENTAL, MGEF_FLAG_HOSTILE,
    SPEL_FLAG_DISABLE_ABSORB_REFLECT, SPEL_FLAG_IGNORE_LOS, SPEL_FLAG_NO_AUTO_CALC,
};
use crate::rpg::{DecodeError, MasteryTier};

// ---- Verified VFS Path Normalization Helpers [observed: Oblivion BSAs] --------

/// Lowercases and converts `/` to `\`, trimming leading slashes.
pub fn normalize_vfs_path(raw: &str) -> String {
    raw.trim()
        .replace('/', "\\")
        .to_ascii_lowercase()
        .trim_start_matches('\\')
        .to_owned()
}

/// Resolves an Oblivion record `MODL` path into a lowercase `meshes\...` VFS path.
pub fn resolve_mesh_vfs_path(raw: &str) -> String {
    let norm = normalize_vfs_path(raw);
    if norm.is_empty() {
        return norm;
    }
    if norm.starts_with("meshes\\") {
        norm
    } else {
        format!("meshes\\{norm}")
    }
}

/// Resolves an Oblivion `EFSH` texture path (`ICON`/`ICO2`) into `textures\...`.
pub fn resolve_texture_vfs_path(raw: &str) -> String {
    let norm = normalize_vfs_path(raw);
    if norm.is_empty() {
        return norm;
    }
    if norm.starts_with("textures\\") {
        norm
    } else {
        format!("textures\\{norm}")
    }
}

/// Resolves an Oblivion `ICON` subrecord path (`MGEF`/`ALCH`/`BSGN`/`CLAS`/item)
/// into a canonical lowercase VFS path under `textures\...`.
pub fn resolve_icon_vfs_path(raw: &str) -> String {
    let norm = normalize_vfs_path(raw);
    if norm.is_empty() {
        return norm;
    }
    if norm.starts_with("textures\\") {
        norm
    } else if norm.starts_with("menus\\")
        || norm.starts_with("menus80\\")
        || norm.starts_with("menus50\\")
    {
        format!("textures\\{norm}")
    } else if norm.starts_with("icons\\") {
        format!("textures\\menus\\{norm}")
    } else {
        format!("textures\\menus\\icons\\{norm}")
    }
}

/// Resolves an Oblivion `SOUN.FNAM` path into a lowercase `sound\...` VFS path.
pub fn resolve_sound_vfs_path(raw: &str) -> String {
    let norm = normalize_vfs_path(raw);
    if norm.is_empty() {
        return norm;
    }
    if norm.starts_with("sound\\") {
        norm
    } else if norm.starts_with("fx\\") || norm.starts_with("vo\\") || norm.starts_with("amb\\") {
        format!("sound\\{norm}")
    } else {
        format!("sound\\fx\\{norm}")
    }
}

// ---- Low-level Safe Binary Readers -------------------------------------------

fn read_u8(b: &[u8], off: usize) -> Option<u8> {
    b.get(off).copied()
}

fn read_i8(b: &[u8], off: usize) -> Option<i8> {
    read_u8(b, off).map(|v| v as i8)
}

fn read_u16(b: &[u8], off: usize) -> Option<u16> {
    let slice = b.get(off..off + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_i16(b: &[u8], off: usize) -> Option<i16> {
    read_u16(b, off).map(|v| v as i16)
}

fn read_u32(b: &[u8], off: usize) -> Option<u32> {
    let slice = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_i32(b: &[u8], off: usize) -> Option<i32> {
    read_u32(b, off).map(|v| v as i32)
}

fn read_f32(b: &[u8], off: usize) -> Option<f32> {
    read_u32(b, off).map(f32::from_bits)
}

fn read_rgba(b: &[u8], off: usize) -> [u8; 4] {
    match b.get(off..off + 4) {
        Some(s) => [s[0], s[1], s[2], s[3]],
        None => [0, 0, 0, 0],
    }
}

fn finite_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

fn decode_zstring(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn sig_from_edid(edid: &str) -> [u8; 4] {
    let mut out = [0u8; 4];
    for (dst, src) in out.iter_mut().zip(edid.bytes()) {
        *dst = src;
    }
    out
}

fn mastery_from_raw(raw: u32) -> MasteryTier {
    match raw {
        0 => MasteryTier::Novice,
        1 => MasteryTier::Apprentice,
        2 => MasteryTier::Journeyman,
        3 => MasteryTier::Expert,
        4 => MasteryTier::Master,
        _ => MasteryTier::Novice,
    }
}

// ---- TES4 Record Decoders ----------------------------------------------------

/// Decoded 24-byte TES4 `EFIT` effect entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectItemDef {
    pub effect_sig: [u8; 4],
    pub magnitude: u32,
    pub area: u32,
    pub duration: u32,
    pub delivery: CastDelivery,
    pub actor_value: i32,
}

impl EffectItemDef {
    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        if data.len() < 24 {
            return None;
        }
        let effect_sig = [data[0], data[1], data[2], data[3]];
        let magnitude = read_u32(data, 4)?;
        let area = read_u32(data, 8)?;
        let duration = read_u32(data, 12)?;
        let delivery = CastDelivery::from_u32(read_u32(data, 16)?).unwrap_or(CastDelivery::OnSelf);
        let actor_value = read_i32(data, 20)?;
        Some(Self { effect_sig, magnitude, area, duration, delivery, actor_value })
    }

    pub fn sig_str(&self) -> String {
        String::from_utf8_lossy(&self.effect_sig).into_owned()
    }
}

fn zero_form_id() -> FormId {
    FormId(0)
}

/// Decoded Oblivion base magic effect (`MGEF`).
///
/// Supports both legacy 36-byte `DATA` (e.g. deprecated `DARK`) and full
/// 64-byte `DATA` (`[observed: Oblivion.esm]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OblivionMagicEffectDef {
    pub form_id: FormId,
    pub edid: String,
    pub sig: [u8; 4],
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub icon_path: String,
    pub flags: u32,
    pub base_cost: f32,
    pub associated_item: FormId,
    pub school: MagicSchool,
    pub resist_value: i32,
    #[serde(default)]
    pub counter_effect_count: u16,
    #[serde(default)]
    pub counter_effects: Vec<[u8; 4]>,
    #[serde(default = "zero_form_id")]
    pub light_id: FormId,
    pub projectile_speed: f32,
    /// Hit/body `EFSH` FormID at `MGEF.DATA` offset `0x20`.
    #[serde(default = "zero_form_id")]
    pub enchant_effect_id: FormId,
    /// Enchanted-weapon/item `EFSH` FormID at `MGEF.DATA` offset `0x24` (64B only).
    #[serde(default = "zero_form_id")]
    pub enchant_shader_id: FormId,
    #[serde(default = "zero_form_id")]
    pub casting_sound_id: FormId,
    #[serde(default = "zero_form_id")]
    pub bolt_sound_id: FormId,
    #[serde(default = "zero_form_id")]
    pub hit_sound_id: FormId,
    #[serde(default = "zero_form_id")]
    pub area_sound_id: FormId,
    pub ce_enchant_factor: f32,
    pub ce_barter_factor: f32,
}

impl OblivionMagicEffectDef {
    pub const fn has_flag(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    pub const fn is_hostile(&self) -> bool {
        self.has_flag(MGEF_FLAG_HOSTILE)
    }

    pub const fn is_detrimental(&self) -> bool {
        self.has_flag(MGEF_FLAG_DETRIMENTAL)
    }

    pub const fn is_harmful(&self) -> bool {
        self.is_hostile() || self.is_detrimental()
    }

    pub fn from_record(form_id: FormId, r: &Record) -> Result<Self, DecodeError> {
        Self::from_record_with_remap(form_id, r, &|l| Some(l))
    }

    /// Decodes an `MGEF` record while remapping nested plugin-local `FormId` links
    /// (`associated_item`, `light_id`, `enchant_effect_id`, `enchant_shader_id`, and all
    /// four sound IDs) through `map` so custom mod plugins at non-zero load-order slots
    /// resolve to their winning global IDs (`B134`).
    pub fn from_record_with_remap(
        form_id: FormId,
        r: &Record,
        map: &dyn Fn(u32) -> Option<u32>,
    ) -> Result<Self, DecodeError> {
        if &r.header.sig != b"MGEF" {
            return Err(DecodeError::WrongSignature { expected: "MGEF", got: r.sig_str() });
        }
        let map_opt = |raw: u32| -> FormId {
            if raw == 0 {
                FormId(0)
            } else {
                FormId(map(raw).unwrap_or(0))
            }
        };
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut name = String::new();
        let mut description = String::new();
        let mut model_path = String::new();
        let mut icon_path = String::new();
        let mut counter_effects = Vec::new();
        let mut data = None;

        for s in &subs {
            match &s.sig {
                b"EDID" => edid = decode_zstring(&s.data),
                b"FULL" => name = decode_zstring(&s.data),
                b"DESC" => description = decode_zstring(&s.data),
                b"MODL" => model_path = resolve_mesh_vfs_path(&decode_zstring(&s.data)),
                b"ICON" => icon_path = resolve_icon_vfs_path(&decode_zstring(&s.data)),
                b"ESCE" => {
                    let (chunks, _) = s.data.as_chunks::<4>();
                    counter_effects.extend_from_slice(chunks);
                }
                b"DATA" => data = Some(s.data.clone()),
                _ => {}
            }
        }
        let d = data.ok_or(DecodeError::MissingSubrecord("DATA"))?;
        if d.len() < 36 {
            return Err(DecodeError::InvalidField { record: "MGEF", field: "DATA" });
        }
        let flags = read_u32(&d, 0).ok_or(DecodeError::InvalidField { record: "MGEF", field: "flags" })?;
        let base_cost = read_f32(&d, 4).ok_or(DecodeError::InvalidField { record: "MGEF", field: "base_cost" })?;
        let associated_item = map_opt(
            read_u32(&d, 8).ok_or(DecodeError::InvalidField { record: "MGEF", field: "associated_item" })?,
        );
        let school_raw = read_i32(&d, 12).ok_or(DecodeError::InvalidField { record: "MGEF", field: "school" })?;
        let school = MagicSchool::from_i32(school_raw).unwrap_or(MagicSchool::Alteration);
        let resist_value =
            read_i32(&d, 16).ok_or(DecodeError::InvalidField { record: "MGEF", field: "resist_value" })?;
        let counter_effect_count = read_u16(&d, 20).unwrap_or(0);
        let light_id = map_opt(read_u32(&d, 24).unwrap_or(0));
        let projectile_speed = read_f32(&d, 28).unwrap_or(0.0);
        let enchant_effect_id = map_opt(read_u32(&d, 32).unwrap_or(0));

        // Full 64-byte MGEF.DATA layout [observed: Oblivion.esm].
        let (
            enchant_shader_id,
            casting_sound_id,
            bolt_sound_id,
            hit_sound_id,
            area_sound_id,
            ce_enchant_factor,
            ce_barter_factor,
        ) = if d.len() >= 64 {
            (
                map_opt(read_u32(&d, 36).unwrap_or(0)),
                map_opt(read_u32(&d, 40).unwrap_or(0)),
                map_opt(read_u32(&d, 44).unwrap_or(0)),
                map_opt(read_u32(&d, 48).unwrap_or(0)),
                map_opt(read_u32(&d, 52).unwrap_or(0)),
                finite_or(read_f32(&d, 56).unwrap_or(1.0), 1.0),
                finite_or(read_f32(&d, 60).unwrap_or(1.0), 1.0),
            )
        } else {
            (FormId(0), FormId(0), FormId(0), FormId(0), FormId(0), 1.0, 1.0)
        };
        let sig = sig_from_edid(&edid);

        Ok(Self {
            form_id,
            edid,
            sig,
            name,
            description,
            model_path,
            icon_path,
            flags,
            base_cost: finite_or(base_cost, 0.0).max(0.0),
            associated_item,
            school,
            resist_value,
            counter_effect_count,
            counter_effects,
            light_id,
            projectile_speed: finite_or(projectile_speed, 0.0).max(0.0),
            enchant_effect_id,
            enchant_shader_id,
            casting_sound_id,
            bolt_sound_id,
            hit_sound_id,
            area_sound_id,
            ce_enchant_factor,
            ce_barter_factor,
        })
    }
}

/// Decoded Oblivion effect shader (`EFSH`).
///
/// Handles both 96-byte and 224-byte `DATA` layouts `[observed: Oblivion.esm]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectShaderDef {
    pub form_id: FormId,
    pub edid: String,
    pub flags: u8,
    pub fill_texture: String,
    pub edge_texture: String,
    pub fill_color: [u8; 4],
    pub edge_color: [u8; 4],
    pub fill_alpha_fade_in: f32,
    pub fill_full_alpha_time: f32,
    pub fill_alpha_fade_out: f32,
    pub fill_persist_alpha_ratio: f32,
    pub fill_alpha_pulse_amp: f32,
    pub fill_alpha_pulse_freq: f32,
    pub tex_anim_uv: [f32; 2],
    pub edge_falloff: f32,
    pub edge_alpha_fade_in: f32,
    pub edge_full_alpha_time: f32,
    pub edge_alpha_fade_out: f32,
    pub edge_persist_alpha_ratio: f32,
    pub edge_alpha_pulse_amp: f32,
    pub edge_alpha_pulse_freq: f32,
    pub fill_full_alpha_ratio: f32,
    pub edge_full_alpha_ratio: f32,
    pub mem_src_blend: u32,
    pub mem_blend_op: u32,
    pub mem_ztest: u32,
    pub mem_dest_blend: u32,
    pub data_size: u16,
}

impl EffectShaderDef {
    pub fn from_record(form_id: FormId, r: &Record) -> Result<Self, DecodeError> {
        if &r.header.sig != b"EFSH" {
            return Err(DecodeError::WrongSignature { expected: "EFSH", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut fill_texture = String::new();
        let mut edge_texture = String::new();
        let mut data = Vec::new();

        for s in &subs {
            match &s.sig {
                b"EDID" => edid = decode_zstring(&s.data),
                b"ICON" => fill_texture = resolve_texture_vfs_path(&decode_zstring(&s.data)),
                b"ICO2" => edge_texture = resolve_texture_vfs_path(&decode_zstring(&s.data)),
                b"DATA" => data = s.data.clone(),
                _ => {}
            }
        }
        let d = data.as_slice();
        let (
            flags,
            mem_src_blend,
            mem_blend_op,
            mem_ztest,
            fill_color,
            fill_alpha_fade_in,
            fill_full_alpha_time,
            fill_alpha_fade_out,
            fill_persist_alpha_ratio,
            fill_alpha_pulse_amp,
            fill_alpha_pulse_freq,
            tex_anim_u,
            tex_anim_v,
            edge_falloff,
            edge_color,
            edge_alpha_fade_in,
            edge_full_alpha_time,
            edge_alpha_fade_out,
            edge_persist_alpha_ratio,
            edge_alpha_pulse_amp,
            edge_alpha_pulse_freq,
            fill_full_alpha_ratio,
            edge_full_alpha_ratio,
            mem_dest_blend,
        ) = if d.len() >= 96 {
            (
                read_u8(d, 0x00).unwrap_or(0),
                read_u32(d, 0x04).unwrap_or(0),
                read_u32(d, 0x08).unwrap_or(0),
                read_u32(d, 0x0C).unwrap_or(0),
                read_rgba(d, 0x10),
                finite_or(read_f32(d, 0x14).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x18).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x1C).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x20).unwrap_or(1.0), 1.0),
                finite_or(read_f32(d, 0x24).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x28).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x2C).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x30).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x34).unwrap_or(1.0), 1.0),
                read_rgba(d, 0x38),
                finite_or(read_f32(d, 0x3C).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x40).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x44).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x48).unwrap_or(1.0), 1.0),
                finite_or(read_f32(d, 0x4C).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x50).unwrap_or(0.0), 0.0),
                finite_or(read_f32(d, 0x54).unwrap_or(1.0), 1.0),
                finite_or(read_f32(d, 0x58).unwrap_or(1.0), 1.0),
                read_u32(d, 0x5C).unwrap_or(0),
            )
        } else {
            (
                0, 0, 0, 0, [255, 255, 255, 0], 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
                [255, 255, 255, 0], 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0,
            )
        };

        Ok(Self {
            form_id,
            edid,
            flags,
            fill_texture,
            edge_texture,
            fill_color,
            edge_color,
            fill_alpha_fade_in,
            fill_full_alpha_time,
            fill_alpha_fade_out,
            fill_persist_alpha_ratio,
            fill_alpha_pulse_amp,
            fill_alpha_pulse_freq,
            tex_anim_uv: [tex_anim_u, tex_anim_v],
            edge_falloff,
            edge_alpha_fade_in,
            edge_full_alpha_time,
            edge_alpha_fade_out,
            edge_persist_alpha_ratio,
            edge_alpha_pulse_amp,
            edge_alpha_pulse_freq,
            fill_full_alpha_ratio,
            edge_full_alpha_ratio,
            mem_src_blend,
            mem_blend_op,
            mem_ztest,
            mem_dest_blend,
            data_size: d.len().min(u16::MAX as usize) as u16,
        })
    }
}

/// Decoded Oblivion sound reference (`SOUN`) with resolved `sound\...` VFS path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundRefDef {
    pub form_id: FormId,
    pub edid: String,
    pub raw_path: String,
    pub vfs_path: String,
    pub min_dist: u8,
    pub max_dist: u8,
    pub freq_adj: i8,
    pub flags: u16,
    pub static_atten: i16,
}

impl SoundRefDef {
    pub fn from_record(form_id: FormId, r: &Record) -> Result<Self, DecodeError> {
        if &r.header.sig != b"SOUN" {
            return Err(DecodeError::WrongSignature { expected: "SOUN", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut raw_path = String::new();
        let mut min_dist = 0;
        let mut max_dist = 0;
        let mut freq_adj = 0;
        let mut flags = 0;
        let mut static_atten = 0;

        for s in &subs {
            match &s.sig {
                b"EDID" => edid = decode_zstring(&s.data),
                b"FNAM" => raw_path = decode_zstring(&s.data),
                b"SNDX" | b"SNDD" if s.data.len() >= 8 => {
                    min_dist = read_u8(&s.data, 0).unwrap_or(0);
                    max_dist = read_u8(&s.data, 1).unwrap_or(0);
                    freq_adj = read_i8(&s.data, 2).unwrap_or(0);
                    flags = read_u16(&s.data, 4).unwrap_or(0);
                    if s.data.len() >= 10 {
                        static_atten = read_i16(&s.data, 8).unwrap_or(0);
                    }
                }
                _ => {}
            }
        }
        let vfs_path = resolve_sound_vfs_path(&raw_path);
        Ok(Self { form_id, edid, raw_path, vfs_path, min_dist, max_dist, freq_adj, flags, static_atten })
    }
}

/// Kind of record referenced by a Conjuration summon `MGEF.associated_item`.
///
/// `[observed: Oblivion.esm]` 39 summon `MGEF`s target 33 `CREA`, 4 `NPC_`
/// (`Z009`, `Z010`, `ZDRE`, `ZDRL`), and 2 `LVLC` (`Z004`, `Z011`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SummonTargetKind {
    #[default]
    Creature,
    Npc,
    LeveledCreature,
}

/// One entry in a leveled creature list (`LVLC.LVLO`) for leveled summons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeveledSummonEntry {
    pub level: u16,
    pub ref_form_id: FormId,
    pub count: u16,
}

/// Lightweight target metadata for a Conjuration summon `MGEF`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummonTargetRef {
    pub kind: SummonTargetKind,
    pub form_id: FormId,
    pub edid: String,
    pub name: String,
    pub model_path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lvlc_entries: Vec<LeveledSummonEntry>,
}

/// Lightweight item metadata for a Bound Weapon or Bound Armor `MGEF`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundItemDef {
    pub form_id: FormId,
    pub edid: String,
    pub name: String,
    pub is_weapon: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_paths: Vec<String>,
}

/// Owned, resolved VFS cue bundle attached to effect execution outcomes for W7.2.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpellCuePaths {
    pub model_path: String,
    pub icon_path: String,
    pub light_id: FormId,
    pub effect_shader_id: FormId,
    pub enchant_shader_id: FormId,
    pub cast_sound_path: String,
    pub bolt_sound_path: String,
    pub hit_sound_path: String,
    pub area_sound_path: String,
}

impl Default for SpellCuePaths {
    fn default() -> Self {
        Self {
            model_path: String::new(),
            icon_path: String::new(),
            light_id: FormId(0),
            effect_shader_id: FormId(0),
            enchant_shader_id: FormId(0),
            cast_sound_path: String::new(),
            bolt_sound_path: String::new(),
            hit_sound_path: String::new(),
            area_sound_path: String::new(),
        }
    }
}

/// Decoded Oblivion spell (`SPEL`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpellDef {
    pub form_id: FormId,
    pub edid: String,
    pub name: String,
    pub spell_type: SpellType,
    pub cost: u32,
    pub mastery: MasteryTier,
    pub flags: u8,
    pub effects: Vec<EffectItemDef>,
}

impl SpellDef {
    pub const fn ignores_los(&self) -> bool {
        self.flags & SPEL_FLAG_IGNORE_LOS != 0
    }

    pub const fn disables_absorb_reflect(&self) -> bool {
        self.flags & SPEL_FLAG_DISABLE_ABSORB_REFLECT != 0
    }

    pub const fn is_no_auto_calc(&self) -> bool {
        self.flags & SPEL_FLAG_NO_AUTO_CALC != 0
    }

    pub fn from_record(form_id: FormId, r: &Record) -> Result<Self, DecodeError> {
        if &r.header.sig != b"SPEL" {
            return Err(DecodeError::WrongSignature { expected: "SPEL", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut name = String::new();
        let mut spit = None;
        let mut effects = Vec::new();

        for s in &subs {
            match &s.sig {
                b"EDID" => edid = decode_zstring(&s.data),
                b"FULL" => name = decode_zstring(&s.data),
                b"SPIT" => spit = Some(s.data.clone()),
                b"EFIT" => {
                    if let Some(eff) = EffectItemDef::from_bytes(&s.data) {
                        effects.push(eff);
                    }
                }
                _ => {}
            }
        }
        let sp = spit.ok_or(DecodeError::MissingSubrecord("SPIT"))?;
        if sp.len() < 13 {
            return Err(DecodeError::InvalidField { record: "SPEL", field: "SPIT" });
        }
        let spell_type = SpellType::from_u32(
            read_u32(&sp, 0).ok_or(DecodeError::InvalidField { record: "SPEL", field: "type" })?,
        );
        let cost = read_u32(&sp, 4).unwrap_or(0);
        let mastery = mastery_from_raw(read_u32(&sp, 8).unwrap_or(0));
        let flags = read_u8(&sp, 12).unwrap_or(0);

        Ok(Self { form_id, edid, name, spell_type, cost, mastery, flags, effects })
    }
}

/// Decoded Oblivion enchantment (`ENCH`), covering scrolls, staves, weapons, and apparel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnchantmentDef {
    pub form_id: FormId,
    pub edid: String,
    pub enchantment_type: EnchantmentType,
    pub charge_amount: u32,
    pub enchant_cost: u32,
    pub flags: u8,
    pub effects: Vec<EffectItemDef>,
}

impl EnchantmentDef {
    pub fn from_record(form_id: FormId, r: &Record) -> Result<Self, DecodeError> {
        if &r.header.sig != b"ENCH" {
            return Err(DecodeError::WrongSignature { expected: "ENCH", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut enit = None;
        let mut effects = Vec::new();

        for s in &subs {
            match &s.sig {
                b"EDID" => edid = decode_zstring(&s.data),
                b"ENIT" => enit = Some(s.data.clone()),
                b"EFIT" => {
                    if let Some(eff) = EffectItemDef::from_bytes(&s.data) {
                        effects.push(eff);
                    }
                }
                _ => {}
            }
        }
        let en = enit.ok_or(DecodeError::MissingSubrecord("ENIT"))?;
        if en.len() < 13 {
            return Err(DecodeError::InvalidField { record: "ENCH", field: "ENIT" });
        }
        let enchantment_type = EnchantmentType::from_u32(
            read_u32(&en, 0).ok_or(DecodeError::InvalidField { record: "ENCH", field: "type" })?,
        );
        let charge_amount = read_u32(&en, 4).unwrap_or(0);
        let enchant_cost = read_u32(&en, 8).unwrap_or(0);
        let flags = read_u8(&en, 12).unwrap_or(0);

        Ok(Self { form_id, edid, enchantment_type, charge_amount, enchant_cost, flags, effects })
    }
}

/// Decoded Oblivion potion/poison/food (`ALCH`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PotionDef {
    pub form_id: FormId,
    pub edid: String,
    pub name: String,
    #[serde(default)]
    pub model_path: String,
    #[serde(default)]
    pub icon_path: String,
    pub weight: f32,
    pub value: i32,
    pub flags: u8,
    pub effects: Vec<EffectItemDef>,
}

impl PotionDef {
    /// `ALCH.ENIT.flags` bit 1 marks food items (`[observed: Oblivion.esm]`).
    pub const fn is_food(&self) -> bool {
        self.flags & 0x02 != 0
    }

    /// Returns `true` when all effects are harmful according to `magic_data`
    /// (falling back to EDID/name check when `magic_data` lacks effect metadata).
    pub fn is_poison(&self, magic_data: &OblivionMagicData) -> bool {
        if self.is_food() {
            return false;
        }
        if !self.effects.is_empty()
            && self
                .effects
                .iter()
                .all(|e| magic_data.effect_by_sig(e.effect_sig).is_some_and(OblivionMagicEffectDef::is_harmful))
        {
            return true;
        }
        let ed = self.edid.to_ascii_lowercase();
        let nm = self.name.to_ascii_lowercase();
        ed.contains("poison") || nm.contains("poison")
    }

    pub fn from_record(form_id: FormId, r: &Record) -> Result<Self, DecodeError> {
        if &r.header.sig != b"ALCH" {
            return Err(DecodeError::WrongSignature { expected: "ALCH", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut name = String::new();
        let mut model_path = String::new();
        let mut icon_path = String::new();
        let mut weight = 0.0;
        let mut value = 0;
        let mut flags = 0;
        let mut effects = Vec::new();

        for s in &subs {
            match &s.sig {
                b"EDID" => edid = decode_zstring(&s.data),
                b"FULL" => name = decode_zstring(&s.data),
                b"MODL" => model_path = resolve_mesh_vfs_path(&decode_zstring(&s.data)),
                b"ICON" => icon_path = resolve_icon_vfs_path(&decode_zstring(&s.data)),
                b"DATA" => weight = read_f32(&s.data, 0).unwrap_or(0.0),
                b"ENIT" => {
                    value = read_i32(&s.data, 0).unwrap_or(0);
                    flags = read_u8(&s.data, 4).unwrap_or(0);
                }
                b"EFIT" => {
                    if let Some(eff) = EffectItemDef::from_bytes(&s.data) {
                        effects.push(eff);
                    }
                }
                _ => {}
            }
        }
        Ok(Self { form_id, edid, name, model_path, icon_path, weight, value, flags, effects })
    }
}

/// Decoded Oblivion alchemy ingredient (`INGR`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngredientDef {
    pub form_id: FormId,
    pub edid: String,
    pub name: String,
    pub weight: f32,
    pub value: i32,
    pub flags: u8,
    pub effects: Vec<EffectItemDef>,
}

impl IngredientDef {
    pub fn from_record(form_id: FormId, r: &Record) -> Result<Self, DecodeError> {
        if &r.header.sig != b"INGR" {
            return Err(DecodeError::WrongSignature { expected: "INGR", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut name = String::new();
        let mut weight = 0.0;
        let mut value = 0;
        let mut flags = 0;
        let mut effects = Vec::new();

        for s in &subs {
            match &s.sig {
                b"EDID" => edid = decode_zstring(&s.data),
                b"FULL" => name = decode_zstring(&s.data),
                b"DATA" => weight = read_f32(&s.data, 0).unwrap_or(0.0),
                b"ENIT" => {
                    value = read_i32(&s.data, 0).unwrap_or(0);
                    flags = read_u8(&s.data, 4).unwrap_or(0);
                }
                b"EFIT" => {
                    if let Some(eff) = EffectItemDef::from_bytes(&s.data) {
                        effects.push(eff);
                    }
                }
                _ => {}
            }
        }
        Ok(Self { form_id, edid, name, weight, value, flags, effects })
    }
}

/// Decoded Oblivion alchemy apparatus (`APPA`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApparatusDef {
    pub form_id: FormId,
    pub edid: String,
    pub name: String,
    pub apparatus_type: ApparatusType,
    pub value: i32,
    pub weight: f32,
    /// Raw quality from `APPA.DATA` (`10.0..=100.0` in `Oblivion.esm`).
    pub quality: f32,
}

impl ApparatusDef {
    /// Converts `APPA.DATA.quality` (`10.0..=100.0` or already `0.1..=1.0`) to `0.0..=2.0`.
    pub fn normalized_quality(&self) -> f32 {
        normalize_apparatus_quality(self.quality)
    }

    pub fn from_record(form_id: FormId, r: &Record) -> Result<Self, DecodeError> {
        if &r.header.sig != b"APPA" {
            return Err(DecodeError::WrongSignature { expected: "APPA", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut name = String::new();
        let mut data = None;

        for s in &subs {
            match &s.sig {
                b"EDID" => edid = decode_zstring(&s.data),
                b"FULL" => name = decode_zstring(&s.data),
                b"DATA" => data = Some(s.data.clone()),
                _ => {}
            }
        }
        let d = data.ok_or(DecodeError::MissingSubrecord("DATA"))?;
        if d.len() < 13 {
            return Err(DecodeError::InvalidField { record: "APPA", field: "DATA" });
        }
        let apparatus_type = ApparatusType::from_u8(read_u8(&d, 0).unwrap_or(0))
            .ok_or(DecodeError::InvalidField { record: "APPA", field: "type" })?;
        let value = read_i32(&d, 1).unwrap_or(0);
        let weight = read_f32(&d, 5).unwrap_or(0.0);
        let quality = read_f32(&d, 9).unwrap_or(10.0);

        Ok(Self { form_id, edid, name, apparatus_type, value, weight, quality })
    }
}

/// Decoded Oblivion soul gem (`SLGM`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoulGemDef {
    pub form_id: FormId,
    pub edid: String,
    pub name: String,
    pub value: i32,
    pub weight: f32,
    pub soul: SoulLevel,
    pub capacity: SoulLevel,
    pub is_black: bool,
    pub is_reusable: bool,
}

impl SoulGemDef {
    pub fn from_record(form_id: FormId, r: &Record) -> Result<Self, DecodeError> {
        if &r.header.sig != b"SLGM" {
            return Err(DecodeError::WrongSignature { expected: "SLGM", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut name = String::new();
        let mut value = 0;
        let mut weight = 0.0;
        let mut soul = SoulLevel::None;
        let mut capacity = SoulLevel::None;

        for s in &subs {
            match &s.sig {
                b"EDID" => edid = decode_zstring(&s.data),
                b"FULL" => name = decode_zstring(&s.data),
                b"DATA" => {
                    value = read_i32(&s.data, 0).unwrap_or(0);
                    weight = read_f32(&s.data, 4).unwrap_or(0.0);
                }
                b"SOUL" => soul = SoulLevel::from_u8(read_u8(&s.data, 0).unwrap_or(0)),
                b"SLCP" => capacity = SoulLevel::from_u8(read_u8(&s.data, 0).unwrap_or(0)),
                _ => {}
            }
        }
        // Some filled black soul gems in Oblivion.esm omit SLCP or leave it 0.
        if capacity == SoulLevel::None && soul != SoulLevel::None {
            capacity = soul;
        }
        let edid_lower = edid.to_ascii_lowercase();
        let is_black = edid_lower.contains("blacksoulgem");
        let is_reusable = edid_lower.contains("azura");

        Ok(Self { form_id, edid, name, value, weight, soul, capacity, is_black, is_reusable })
    }
}

/// Decoded Oblivion Sigil Stone (`SGST`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SigilStoneDef {
    pub form_id: FormId,
    pub edid: String,
    pub name: String,
    pub uses: u8,
    pub value: i32,
    pub weight: f32,
    pub effects: Vec<EffectItemDef>,
}

impl SigilStoneDef {
    pub fn from_record(form_id: FormId, r: &Record) -> Result<Self, DecodeError> {
        if &r.header.sig != b"SGST" {
            return Err(DecodeError::WrongSignature { expected: "SGST", got: r.sig_str() });
        }
        let subs = r.subrecords().map_err(|e| DecodeError::Subrecords(e.to_string()))?;
        let mut edid = String::new();
        let mut name = String::new();
        let mut uses = 1;
        let mut value = 0;
        let mut weight = 0.0;
        let mut effects = Vec::new();

        for s in &subs {
            match &s.sig {
                b"EDID" => edid = decode_zstring(&s.data),
                b"FULL" => name = decode_zstring(&s.data),
                b"DATA" => {
                    if s.data.len() >= 9 {
                        uses = read_u8(&s.data, 0).unwrap_or(1);
                        value = read_i32(&s.data, 1).unwrap_or(0);
                        weight = read_f32(&s.data, 5).unwrap_or(0.0);
                    }
                }
                b"EFIT" => {
                    if let Some(eff) = EffectItemDef::from_bytes(&s.data) {
                        effects.push(eff);
                    }
                }
                _ => {}
            }
        }
        Ok(Self { form_id, edid, name, uses, value, weight, effects })
    }
}

/// Decoded Oblivion magic/alchemy/enchanting/shader/sound records from a `LoadOrder`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OblivionMagicData {
    pub magic_effects: BTreeMap<FormId, OblivionMagicEffectDef>,
    pub magic_effects_by_sig: BTreeMap<[u8; 4], FormId>,
    pub spells: BTreeMap<FormId, SpellDef>,
    pub enchantments: BTreeMap<FormId, EnchantmentDef>,
    pub potions: BTreeMap<FormId, PotionDef>,
    pub ingredients: BTreeMap<FormId, IngredientDef>,
    pub apparatus: BTreeMap<FormId, ApparatusDef>,
    pub soul_gems: BTreeMap<FormId, SoulGemDef>,
    pub sigil_stones: BTreeMap<FormId, SigilStoneDef>,
    #[serde(default)]
    pub effect_shaders: BTreeMap<FormId, EffectShaderDef>,
    #[serde(default)]
    pub sound_paths: BTreeMap<FormId, String>,
    #[serde(default)]
    pub sounds: BTreeMap<FormId, SoundRefDef>,
    #[serde(default)]
    pub summon_targets: BTreeMap<FormId, SummonTargetRef>,
    #[serde(default)]
    pub bound_items: BTreeMap<FormId, BoundItemDef>,
}

fn decode_summon_target(fid: FormId, r: &Record) -> Option<SummonTargetRef> {
    let kind = match &r.header.sig {
        b"CREA" => SummonTargetKind::Creature,
        b"NPC_" => SummonTargetKind::Npc,
        b"LVLC" => SummonTargetKind::LeveledCreature,
        _ => return None,
    };
    let subs = r.subrecords().ok()?;
    let mut edid = String::new();
    let mut name = String::new();
    let mut model_path = String::new();
    let mut lvlc_entries = Vec::new();
    for s in &subs {
        match &s.sig {
            b"EDID" => edid = decode_zstring(&s.data),
            b"FULL" => name = decode_zstring(&s.data),
            b"MODL" => model_path = resolve_mesh_vfs_path(&decode_zstring(&s.data)),
            b"LVLO" if kind == SummonTargetKind::LeveledCreature && s.data.len() >= 10 => {
                let level = read_u16(&s.data, 0).unwrap_or(1);
                let ref_form_id = FormId(read_u32(&s.data, 4).unwrap_or(0));
                let count = read_u16(&s.data, 8).unwrap_or(1);
                lvlc_entries.push(LeveledSummonEntry { level, ref_form_id, count });
            }
            _ => {}
        }
    }
    Some(SummonTargetRef { kind, form_id: fid, edid, name, model_path, lvlc_entries })
}

fn decode_bound_item(fid: FormId, r: &Record) -> Option<BoundItemDef> {
    let is_weapon = match &r.header.sig {
        b"WEAP" => true,
        b"ARMO" => false,
        _ => return None,
    };
    let subs = r.subrecords().ok()?;
    let mut edid = String::new();
    let mut name = String::new();
    let mut model_paths = Vec::new();
    for s in &subs {
        match &s.sig {
            b"EDID" => edid = decode_zstring(&s.data),
            b"FULL" => name = decode_zstring(&s.data),
            b"MODL" | b"MOD2" | b"MOD3" | b"MOD4" => {
                let path = resolve_mesh_vfs_path(&decode_zstring(&s.data));
                if !path.is_empty() {
                    model_paths.push(path);
                }
            }
            _ => {}
        }
    }
    Some(BoundItemDef { form_id: fid, edid, name, is_weapon, model_paths })
}

impl OblivionMagicData {
    pub fn effect_by_sig(&self, sig: [u8; 4]) -> Option<&OblivionMagicEffectDef> {
        let id = self.magic_effects_by_sig.get(&sig)?;
        self.magic_effects.get(id)
    }

    pub fn sound_path(&self, id: FormId) -> Option<&str> {
        if id.0 == 0 {
            return None;
        }
        self.sound_paths.get(&id).map(String::as_str)
    }

    pub fn effect_shader(&self, id: FormId) -> Option<&EffectShaderDef> {
        if id.0 == 0 {
            return None;
        }
        self.effect_shaders.get(&id)
    }

    pub fn summon_target(&self, mgef: &OblivionMagicEffectDef) -> Option<&SummonTargetRef> {
        if mgef.associated_item.0 == 0 {
            return None;
        }
        self.summon_targets.get(&mgef.associated_item)
    }

    /// Resolves a summon `MGEF`'s target FormID for `caster_level`, selecting
    /// the highest `LVLC` entry with `entry.level <= caster_level` for leveled lists.
    pub fn resolve_summon_form_id(
        &self,
        mgef: &OblivionMagicEffectDef,
        caster_level: u16,
    ) -> Option<(SummonTargetKind, FormId)> {
        let target = self.summon_target(mgef)?;
        match target.kind {
            SummonTargetKind::Creature | SummonTargetKind::Npc => {
                Some((target.kind, target.form_id))
            }
            SummonTargetKind::LeveledCreature => {
                let best = target
                    .lvlc_entries
                    .iter()
                    .filter(|e| e.level <= caster_level && e.ref_form_id.0 != 0)
                    .max_by_key(|e| e.level)
                    .or_else(|| target.lvlc_entries.first())?;
                Some((SummonTargetKind::LeveledCreature, best.ref_form_id))
            }
        }
    }

    /// Builds resolved NIF / ICON / EFSH / SOUN VFS cue paths for `sig`.
    pub fn effect_cues(&self, sig: [u8; 4]) -> SpellCuePaths {
        let Some(m) = self.effect_by_sig(sig) else {
            return SpellCuePaths::default();
        };
        SpellCuePaths {
            model_path: m.model_path.clone(),
            icon_path: m.icon_path.clone(),
            light_id: m.light_id,
            effect_shader_id: m.enchant_effect_id,
            enchant_shader_id: m.enchant_shader_id,
            cast_sound_path: self.sound_path(m.casting_sound_id).unwrap_or_default().to_owned(),
            bolt_sound_path: self.sound_path(m.bolt_sound_id).unwrap_or_default().to_owned(),
            hit_sound_path: self.sound_path(m.hit_sound_id).unwrap_or_default().to_owned(),
            area_sound_path: self.sound_path(m.area_sound_id).unwrap_or_default().to_owned(),
        }
    }

    pub fn load_from_load_order(lo: &LoadOrder) -> Result<Self, DecodeError> {
        let mut out = Self::default();
        for (&gid, defs) in &lo.index {
            let Some(last) = defs.last() else { continue };
            let pi = last.plugin as usize;
            let rec = lo.records[pi][last.ordinal as usize];
            let fid = FormId(gid);
            match &rec.header.sig {
                b"MGEF" => {
                    let def = OblivionMagicEffectDef::from_record_with_remap(
                        fid,
                        rec,
                        &|l| lo.to_global(pi, l),
                    )?;
                    if def.sig != [0; 4] {
                        out.magic_effects_by_sig.insert(def.sig, fid);
                    }
                    out.magic_effects.insert(fid, def);
                }
                b"EFSH" => {
                    out.effect_shaders.insert(fid, EffectShaderDef::from_record(fid, rec)?);
                }
                b"SOUN" => {
                    let sdef = SoundRefDef::from_record(fid, rec)?;
                    if !sdef.vfs_path.is_empty() {
                        out.sound_paths.insert(fid, sdef.vfs_path.clone());
                    }
                    out.sounds.insert(fid, sdef);
                }
                b"SPEL" => {
                    out.spells.insert(fid, SpellDef::from_record(fid, rec)?);
                }
                b"ENCH" => {
                    out.enchantments.insert(fid, EnchantmentDef::from_record(fid, rec)?);
                }
                b"ALCH" => {
                    out.potions.insert(fid, PotionDef::from_record(fid, rec)?);
                }
                b"INGR" => {
                    out.ingredients.insert(fid, IngredientDef::from_record(fid, rec)?);
                }
                b"APPA" => {
                    out.apparatus.insert(fid, ApparatusDef::from_record(fid, rec)?);
                }
                b"SLGM" => {
                    out.soul_gems.insert(fid, SoulGemDef::from_record(fid, rec)?);
                }
                b"SGST" => {
                    out.sigil_stones.insert(fid, SigilStoneDef::from_record(fid, rec)?);
                }
                _ => {}
            }
        }

        // Second pass: resolve only the exact CREA/NPC_/LVLC/WEAP/ARMO records
        // referenced by decoded MGEF.associated_item fields.
        let mut assoc_ids: Vec<FormId> = out
            .magic_effects
            .values()
            .filter_map(|m| (m.associated_item.0 != 0).then_some(m.associated_item))
            .collect();
        assoc_ids.sort_unstable();
        assoc_ids.dedup();

        for fid in assoc_ids {
            let Some(defs) = lo.index.get(&fid.0) else { continue };
            let Some(last) = defs.last() else { continue };
            let rec = lo.records[last.plugin as usize][last.ordinal as usize];
            match &rec.header.sig {
                b"CREA" | b"NPC_" | b"LVLC" => {
                    if let Some(target) = decode_summon_target(fid, rec) {
                        out.summon_targets.insert(fid, target);
                    }
                }
                b"WEAP" | b"ARMO" => {
                    if let Some(bound) = decode_bound_item(fid, rec) {
                        out.bound_items.insert(fid, bound);
                    }
                }
                _ => {}
            }
        }

        Ok(out)
    }
}

#[cfg(test)]
mod b134_mgef_remap_tests {
    use super::*;

    #[test]
    fn from_record_with_remap_translates_plugin_local_nested_ids() {
        let mut data = vec![0u8; 64];
        data[8..12].copy_from_slice(&0x0100_0010u32.to_le_bytes()); // associated_item
        data[24..28].copy_from_slice(&0x0100_0020u32.to_le_bytes()); // light_id
        data[32..36].copy_from_slice(&0x0100_0030u32.to_le_bytes()); // enchant_effect_id
        data[36..40].copy_from_slice(&0x0100_0040u32.to_le_bytes()); // enchant_shader_id
        data[40..44].copy_from_slice(&0x0100_0050u32.to_le_bytes()); // casting_sound_id
        data[44..48].copy_from_slice(&0x0100_0051u32.to_le_bytes()); // bolt_sound_id
        data[48..52].copy_from_slice(&0x0100_0052u32.to_le_bytes()); // hit_sound_id
        data[52..56].copy_from_slice(&0x0100_0053u32.to_le_bytes()); // area_sound_id
        let mut raw = Vec::new();
        raw.extend_from_slice(b"EDID");
        raw.extend_from_slice(&(5u16).to_le_bytes());
        raw.extend_from_slice(b"CUST\0");
        raw.extend_from_slice(b"DATA");
        raw.extend_from_slice(&(data.len() as u16).to_le_bytes());
        raw.extend_from_slice(&data);
        let rec = Record {
            header: fnv_esm::raw::RecordHeader {
                sig: *b"MGEF",
                data_size: raw.len() as u32,
                flags: 0,
                form_id: 0x0100_0001,
                vc_info: 0,
                form_version: 0,
                vc_info2: 0,
            },
            raw: raw.into(),
            offset: 0,
        };
        let remap = |local: u32| Some((0x02 << 24) | (local & 0x00FF_FFFF));
        let def = OblivionMagicEffectDef::from_record_with_remap(FormId(0x0200_0001), &rec, &remap).unwrap();
        assert_eq!(def.associated_item, FormId(0x0200_0010));
        assert_eq!(def.light_id, FormId(0x0200_0020));
        assert_eq!(def.enchant_effect_id, FormId(0x0200_0030));
        assert_eq!(def.enchant_shader_id, FormId(0x0200_0040));
        assert_eq!(def.casting_sound_id, FormId(0x0200_0050));
        assert_eq!(def.bolt_sound_id, FormId(0x0200_0051));
        assert_eq!(def.hit_sound_id, FormId(0x0200_0052));
        assert_eq!(def.area_sound_id, FormId(0x0200_0053));
    }
}
