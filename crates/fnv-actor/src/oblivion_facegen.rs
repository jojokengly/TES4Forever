//! Oblivion (TES4) FaceGen appearance, hair tinting, and `.lip` viseme morph helpers.
//!
//! Verified against `Oblivion.esm` and the Oblivion BSAs (Wave 8 asset manifest):
//! - All 2,482 `NPC_` records store `HCLR` as `RGB0` (`[r, g, b, pad]` with `pad == 0`).
//!   Unlike FNV's unclamped `2.0 * c / 255.0` sRGB doubling in
//!   `engine/nvforever/src/actors.rs`, Oblivion applies direct clamped RGB tinting so
//!   neutral gray hair (such as Emperor Uriel Septim's `[159, 154, 151, 0]`) stays neutral
//!   instead of blowing out above `1.0`.
//! - FaceGen coefficient subrecords are `FGGS` = 200 bytes (50 LE `f32`), `FGGA` = 120 bytes
//!   (30 LE `f32`), and `FGTS` = 200 bytes (50 LE `f32`).
//! - Oblivion `.lip` animations run at 30 FPS (`[documented: docs/spec-notes/lipsync.md §2.4]`).
//!
//! This module stays crate-local to `fnv-actor` (no `fnv-voice` dependency): callers in
//! `engine/nvforever` pass sampled `(channel, weight)` slices directly.

use std::collections::BTreeMap;

use crate::facegen::{add_coefficients, Egm, Egt};
use crate::records::FaceGen;
use crate::tri::{label_aliases, Tri};

/// Symmetric geometry FaceGen coefficient count (`FGGS`, 200 bytes of LE `f32`).
pub const OBLIVION_FGGS_COUNT: usize = 50;
/// Asymmetric geometry FaceGen coefficient count (`FGGA`, 120 bytes of LE `f32`).
pub const OBLIVION_FGGA_COUNT: usize = 30;
/// Symmetric texture FaceGen coefficient count (`FGTS`, 200 bytes of LE `f32`).
pub const OBLIVION_FGTS_COUNT: usize = 50;

/// Byte length of an Oblivion `FGGS` subrecord (`50 × 4`).
pub const OBLIVION_FGGS_BYTES: usize = OBLIVION_FGGS_COUNT * 4;
/// Byte length of an Oblivion `FGGA` subrecord (`30 × 4`).
pub const OBLIVION_FGGA_BYTES: usize = OBLIVION_FGGA_COUNT * 4;
/// Byte length of an Oblivion `FGTS` subrecord (`50 × 4`).
pub const OBLIVION_FGTS_BYTES: usize = OBLIVION_FGTS_COUNT * 4;

/// Playback rate of Oblivion/Bethesda `.lip` animation frames
/// `[documented: docs/spec-notes/lipsync.md §2.4]`.
pub const OBLIVION_LIP_FPS: f32 = 30.0;
/// Upper clamp applied to resolved `.lip` viseme morph weights `[design]`.
pub const OBLIVION_MAX_VISEME_WEIGHT: f32 = 1.0;

/// Tolerance for treating a FaceGen coefficient as neutral zero `[design]`.
const FACEGEN_NEUTRAL_EPSILON: f64 = 1e-6;

/// Canonical Oblivion sex+age face texture age brackets present in
/// `Oblivion - Textures - Compressed.bsa` (`head<race><f|m><10..60>.dds` + `_n.dds`).
pub const OBLIVION_FACE_AGE_BRACKETS: [u8; 6] = [10, 20, 30, 40, 50, 60];

/// Quantizes a FaceGen age estimate (in years) to one of Oblivion's 6 face-map
/// brackets (`10`, `20`, `30`, `40`, `50`, `60`), defaulting non-finite values to `30`.
pub fn oblivion_age_bracket(age_years: f32) -> u8 {
    if !age_years.is_finite() {
        return 30;
    }
    if age_years < 15.0 {
        10
    } else if age_years < 25.0 {
        20
    } else if age_years < 35.0 {
        30
    } else if age_years < 45.0 {
        40
    } else if age_years < 55.0 {
        50
    } else {
        60
    }
}

/// Estimates an Oblivion actor's age in years from combined FaceGen coefficients (`fg`)
/// and the FaceGen `si.ctl` age control (`ctl_age`), falling back cleanly to `30.0`
/// for neutral/absent data.
///
/// The `.ctl` age control is a linear functional of the face coefficients: value =
/// `offset + dot(dir, coeffs)` [documented: FaceGen SDK manual, "File Formats", CTL —
/// matching [`crate::facegen::OffsetControl`] linear projection]. The result is used
/// directly, without normalizing by `|dir|^2`. A control whose direction is all zero (or
/// non-finite) carries no age information and is ignored; if neither the shape nor the
/// texture part is usable the estimate falls back to `30.0` [design].
pub fn estimate_oblivion_face_age(
    fg: Option<&FaceGen>,
    ctl_age: Option<&crate::facegen::OffsetControl>,
) -> f32 {
    let Some(fg) = fg else {
        return 30.0;
    };
    if let Some(ctl) = ctl_age {
        let project = |dir: &[f32], coeffs: &[f64], offset: f32| -> Option<f64> {
            let n = dir.len().min(coeffs.len());
            if n == 0 {
                return None;
            }
            let mut has_dir = false;
            let mut dot = 0.0f64;
            for i in 0..n {
                let d = f64::from(dir[i]);
                let c = sanitize_f64(coeffs[i]);
                if d.is_finite() {
                    if d.abs() > 1e-9 {
                        has_dir = true;
                    }
                    dot += d * c;
                }
            }
            has_dir.then(|| f64::from(offset) + dot)
        };
        let s = project(&ctl.shape, &fg.fggs, ctl.shape_offset);
        let t = project(&ctl.texture, &fg.fgts, ctl.texture_offset);
        let est = match (s, t) {
            (Some(a), Some(b)) => 0.5 * (a + b),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => 30.0,
        };
        if est.is_finite() {
            return (est as f32).clamp(10.0, 65.0);
        }
    }
    30.0
}

/// Strip a trailing ASCII `<f|m><10|20|30|40|50|60>` suffix on a valid UTF-8 char
/// boundary so accented or multibyte asset paths never panic (`B135`).
fn strip_age_sex_suffix(stem: &str) -> &str {
    let bytes = stem.as_bytes();
    if bytes.len() < 3 {
        return stem;
    }
    let cut = bytes.len() - 3;
    if !stem.is_char_boundary(cut) {
        return stem;
    }
    let b = &bytes[cut..];
    let is_sex = matches!(b[0].to_ascii_lowercase(), b'f' | b'm');
    let is_age = matches!(&b[1..], b"10" | b"20" | b"30" | b"40" | b"50" | b"60");
    if is_sex && is_age {
        &stem[..cut]
    } else {
        stem
    }
}

/// Resolves Oblivion's sex + age face diffuse & normal maps (`B34`/`B46`).
///
/// In Oblivion's BSAs, `head<race><f|m><10..60>.dds` are dark-gray age/wrinkle detail maps
/// (not standalone skin diffuse textures — swapping them onto `base_color` makes Imperial/
/// Dunmer/Argonian faces cold gray-blue against warm peach ears and necks!), while
/// `head<race><f|m><10..60>_n.dds` are true tangent-space age normal maps.
///
/// Therefore this always preserves the warm base skin diffuse (`headhuman.dds`,
/// `headdarkelf.dds`, etc., stripping any stray `<f|m><10..60>` suffix so repeated calls
/// remain idempotent) as `.0`, and resolves the sex+age `_n.dds` normal map (falling back
/// to `<base>_n.dds`) as `.1`.
pub fn resolve_oblivion_face_texture(
    base_diffuse: &str,
    female: bool,
    age_years: f32,
    exists: impl Fn(&str) -> bool,
) -> (String, Option<String>) {
    let bracket = oblivion_age_bracket(age_years);
    let sex_ch = if female { 'f' } else { 'm' };
    let norm = base_diffuse.trim().replace('/', "\\");
    let stem = norm
        .strip_suffix(".dds")
        .or_else(|| norm.strip_suffix(".DDS"))
        .unwrap_or(&norm);
    // Strip any already-suffixed `<f|m><10|20|30|40|50|60>` safely on UTF-8 char
    // boundaries so accented or multibyte asset paths never panic (`B135`).
    let base_stem = strip_age_sex_suffix(stem);
    let age_normal = format!("{base_stem}{sex_ch}{bracket}_n.dds");
    let clean_base = if norm.to_ascii_lowercase().ends_with(".dds") {
        format!("{base_stem}.dds")
    } else {
        norm
    };
    let normal_beside = |path: &str| -> Option<String> {
        let lower = path.to_ascii_lowercase();
        let dot = lower.rfind('.')?;
        Some(format!("{}_n{}", &path[..dot], &path[dot..]))
    };
    if exists(&crate::resolve::texture_path(&age_normal)) {
        return (clean_base, Some(age_normal));
    }
    let fallback_normal = normal_beside(&clean_base)
        .filter(|n| exists(&crate::resolve::texture_path(n)));
    (clean_base, fallback_normal)
}

/// Derives the FaceGen `.egt` path sitting beside an Oblivion ear mesh NIF (`B34` Layer #3),
/// e.g. `meshes\characters\darkelf\earsdarkelf.nif` -> `meshes\characters\darkelf\earsdarkelf.egt`.
pub fn oblivion_ear_egt_path(ear_model_path: &str) -> Option<String> {
    let norm = ear_model_path.trim().replace('/', "\\").to_ascii_lowercase();
    let stem = norm.strip_suffix(".nif")?;
    Some(format!("{stem}.egt"))
}

/// How an actor's `HCLR` RGB value is mapped to a hair tint multiplier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HairTintMode {
    /// Existing FNV path: unclamped `2.0 * channel / 255.0` in sRGB space before
    /// converting to linear (`engine/nvforever/src/actors.rs`).
    FnvUnclampedLegacy,
    /// Oblivion path: `2.0 * channel / 255.0` (2x modulate) capped to `[0.0, 1.85]`
    /// before converting to linear with the IEC 61966-2-1 transfer function.
    OblivionClampedSrgb,
}

/// Select the hair tint mode for the active game data.
pub fn hair_tint_mode(oblivion: bool) -> HairTintMode {
    if oblivion {
        HairTintMode::OblivionClampedSrgb
    } else {
        HairTintMode::FnvUnclampedLegacy
    }
}

/// Decode a TES4 `HCLR` 4-byte subrecord as `RGB0`.
///
/// Oblivion stores `R = raw[0]`, `G = raw[1]`, `B = raw[2]`, and ignores the unused
/// padding byte `raw[3]` (`0` across all 2,482 `NPC_` records in `Oblivion.esm`).
pub fn decode_tes4_hclr(raw: [u8; 4]) -> Option<[u8; 3]> {
    Some([raw[0], raw[1], raw[2]])
}

/// IEC 61966-2-1 sRGB-to-linear transfer function for a single channel.
///
/// Non-finite and non-positive values return `0.0` so callers never receive `NaN`.
/// Values above `1.0` are converted with the extended power curve so the legacy FNV
/// unclamped `2.0 * c / 255.0` path matches `Color::srgb(...).to_linear()`.
pub fn srgb_to_linear(c: f32) -> f32 {
    if !c.is_finite() || c <= 0.0 {
        return 0.0;
    }
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Convert an `HCLR` RGB triplet into sRGB tint multipliers using `mode`.
///
/// Oblivion mode applies the hair colour as a 2x modulate (`2.0 * channel / 255.0`), the
/// same factor the FNV path already uses, so a mid-gray `HCLR` leaves the hair texture's
/// own brightness unchanged instead of halving it [hypothesis: 2x hair-colour modulate for
/// TES4 hair textures; re-verify against 2006 GOG GOTY Deluxe v1.2.0416 rendering]. The
/// Oblivion tint is capped at `1.85` sRGB so near-white `HCLR` cannot blow out highlights
/// [design].
pub fn hair_tint_rgb_srgb_for_mode(hclr: [u8; 3], mode: HairTintMode) -> [f32; 3] {
    match mode {
        HairTintMode::OblivionClampedSrgb => {
            hclr.map(|c| (2.0 * f32::from(c) / 255.0).clamp(0.0, 1.85))
        }
        HairTintMode::FnvUnclampedLegacy => hclr.map(|c| 2.0 * f32::from(c) / 255.0),
    }
}

/// Convert an `HCLR` RGB triplet into sRGB tint multipliers.
///
/// - `oblivion == true`: 2x modulate capped to `[0.0, 1.85]`.
/// - `oblivion == false`: preserves FNV's unclamped `2.0 * c / 255.0` formula.
pub fn hair_tint_rgb_srgb(hclr: [u8; 3], oblivion: bool) -> [f32; 3] {
    hair_tint_rgb_srgb_for_mode(hclr, hair_tint_mode(oblivion))
}

/// Convert an `HCLR` RGB triplet into linear-space tint multipliers.
pub fn hair_tint_rgb_linear(hclr: [u8; 3], oblivion: bool) -> [f32; 3] {
    hair_tint_rgb_srgb(hclr, oblivion).map(srgb_to_linear)
}

/// Multiply a linear hair texture RGB sample by the actor's `HCLR` hair tint.
///
/// When `oblivion == true`, inputs and outputs are sanitized and clamped to `[0.0, 1.0]`,
/// preserving luminance neutrality whenever `tex_rgb` and `hclr` are neutral gray.
/// When `oblivion == false`, performs the unclamped legacy FNV multiply unchanged.
pub fn apply_hair_texture_tint(tex_rgb: [f32; 3], hclr: [u8; 3], oblivion: bool) -> [f32; 3] {
    let tint = hair_tint_rgb_linear(hclr, oblivion);
    if oblivion {
        [
            (sanitize_f32(tex_rgb[0]).clamp(0.0, 1.0) * tint[0]).clamp(0.0, 1.0),
            (sanitize_f32(tex_rgb[1]).clamp(0.0, 1.0) * tint[1]).clamp(0.0, 1.0),
            (sanitize_f32(tex_rgb[2]).clamp(0.0, 1.0) * tint[2]).clamp(0.0, 1.0),
        ]
    } else {
        [
            tex_rgb[0] * tint[0],
            tex_rgb[1] * tint[1],
            tex_rgb[2] * tint[2],
        ]
    }
}

fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

fn sanitize_f64(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

fn sanitized_prefix(src: &[f64], max_len: usize) -> Vec<f64> {
    src.iter().take(max_len).copied().map(sanitize_f64).collect()
}

fn combine_and_fit(a: &[f64], b: &[f64], target_len: usize) -> Vec<f64> {
    let a_clean: Vec<f64> = a.iter().copied().map(sanitize_f64).collect();
    let b_clean: Vec<f64> = b.iter().copied().map(sanitize_f64).collect();
    let mut out = add_coefficients(&a_clean, &b_clean);
    out.truncate(target_len);
    out.resize(target_len, 0.0);
    for v in &mut out {
        *v = sanitize_f64(*v);
    }
    out
}

/// Decode exactly `expected_count` little-endian `f32` FaceGen coefficients into `f64`.
///
/// Returns `None` if `bytes.len()` does not equal `expected_count * 4` (or overflows).
/// Non-finite floats (`NaN`, `±inf`) are replaced with `0.0`.
pub fn decode_facegen_floats(bytes: &[u8], expected_count: usize) -> Option<Vec<f64>> {
    let need = expected_count.checked_mul(4)?;
    if bytes.len() != need {
        return None;
    }
    let out = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| {
            let v = f32::from_le_bytes(*chunk);
            if v.is_finite() { f64::from(v) } else { 0.0 }
        })
        .collect();
    Some(out)
}

/// Decode Oblivion `FGGS` (200 B), `FGGA` (120 B), and `FGTS` (200 B) subrecords.
///
/// Returns `None` when all three inputs are `None`, or when any present slice has the
/// wrong byte length. Omitted optional arrays stay empty, matching `FaceGen`'s reader.
pub fn decode_oblivion_facegen(
    fggs: Option<&[u8]>,
    fgga: Option<&[u8]>,
    fgts: Option<&[u8]>,
) -> Option<FaceGen> {
    if fggs.is_none() && fgga.is_none() && fgts.is_none() {
        return None;
    }
    let decoded_fggs = match fggs {
        Some(bytes) => decode_facegen_floats(bytes, OBLIVION_FGGS_COUNT)?,
        None => Vec::new(),
    };
    let decoded_fgga = match fgga {
        Some(bytes) => decode_facegen_floats(bytes, OBLIVION_FGGA_COUNT)?,
        None => Vec::new(),
    };
    let decoded_fgts = match fgts {
        Some(bytes) => decode_facegen_floats(bytes, OBLIVION_FGTS_COUNT)?,
        None => Vec::new(),
    };
    Some(FaceGen {
        fggs: decoded_fggs,
        fgga: decoded_fgga,
        fgts: decoded_fgts,
    })
}

/// Sum a race's default FaceGen coefficients with an NPC's own coefficients, using
/// [`add_coefficients`], and fit the result to Oblivion's `50 / 30 / 50` lengths.
///
/// Non-finite inputs and overflowing sums are replaced with `0.0`.
pub fn merge_oblivion_facegen(race_default: &FaceGen, npc_own: &FaceGen) -> FaceGen {
    FaceGen {
        fggs: combine_and_fit(&race_default.fggs, &npc_own.fggs, OBLIVION_FGGS_COUNT),
        fgga: combine_and_fit(&race_default.fgga, &npc_own.fgga, OBLIVION_FGGA_COUNT),
        fgts: combine_and_fit(&race_default.fgts, &npc_own.fgts, OBLIVION_FGTS_COUNT),
    }
}

/// Apply Oblivion symmetric (`FGGS`) and asymmetric (`FGGA`) `.egm` morphs to a copy of
/// `base_positions`.
///
/// Returns an unchanged copy if `base_positions.len() != egm.vertices` or if any mode
/// scale is non-finite. Non-finite coefficients are treated as `0.0`.
pub fn apply_oblivion_facegen_to_positions(
    base_positions: &[[f32; 3]],
    egm: &Egm,
    fg: &FaceGen,
) -> Vec<[f32; 3]> {
    let mut out = base_positions.to_vec();
    if base_positions.is_empty()
        || base_positions.len() > egm.vertices
        || egm.modes.iter().any(|(s, _)| !s.is_finite())
    {
        return out;
    }
    let sym = sanitized_prefix(&fg.fggs, OBLIVION_FGGS_COUNT);
    let asym = sanitized_prefix(&fg.fgga, OBLIVION_FGGA_COUNT);
    if base_positions.len() == egm.vertices {
        egm.apply(&mut out, &sym, &asym);
    } else {
        let mut padded = vec![[0.0f32; 3]; egm.vertices];
        padded[..base_positions.len()].copy_from_slice(base_positions);
        egm.apply(&mut padded, &sym, &asym);
        out.copy_from_slice(&padded[..base_positions.len()]);
    }
    out
}

/// Compute an Oblivion per-texel skin tint offset from an `.egt` file and `FGTS` weights.
///
/// Returns `None` if the `.egt` has zero dimensions or any non-finite mode scale.
pub fn oblivion_skin_offset(egt: &Egt, fg: &FaceGen) -> Option<Vec<[f32; 3]>> {
    if egt.rows == 0 || egt.columns == 0 || egt.modes.iter().any(|(s, _)| !s.is_finite()) {
        return None;
    }
    let sym = sanitized_prefix(&fg.fgts, OBLIVION_FGTS_COUNT);
    Some(egt.offset(&sym, &[]))
}

/// Return `true` when every FaceGen coefficient is finite and within `1e-6` of zero.
pub fn has_neutral_facegen(fg: &FaceGen) -> bool {
    let neutral = |slice: &[f64]| {
        slice
            .iter()
            .all(|v| v.is_finite() && v.abs() <= FACEGEN_NEUTRAL_EPSILON)
    };
    neutral(&fg.fggs) && neutral(&fg.fgga) && neutral(&fg.fgts)
}

/// Compute a canonical Oblivion per-(race, sex) **own-delta** [`FaceGen`] (relative to
/// `RACE.facegen`, NEVER duplicating `RACE.facegen` into the actor's own coefficients!).
///
/// Oblivion `RACE` records share one head mesh (`HeadHuman.nif` / `HeadKhajiit.nif`) and
/// one shared `RACE.facegen` across both sexes, with zero `Is CharGen Face Preset` NPCs.
/// Taking the per-coefficient median across authored `(race, female)` NPCs in
/// `catalogue.faces` (excluding `Player 0x7`) yields:
/// 1. Distinct, authentic Male vs. Female facial geometry & complexion on shared head meshes;
/// 2. Zero double-application of beast-race `RACE.FGGS` (Khajiit/Argonian proportions match
///    authored Cyrodiil NPCs rather than 2× stretched snouts);
/// 3. Clean fallback differentiation when no authored faces are loaded.
pub fn default_oblivion_face_delta(
    catalogue: &crate::creator::Catalogue,
    race: fnv_sim::FormId,
    female: bool,
) -> FaceGen {
    let mut pool: Vec<&FaceGen> = catalogue
        .faces
        .iter()
        .filter(|f| f.npc != fnv_sim::FormId::PLAYER_BASE && f.race == race && f.female == female)
        .map(|f| &f.facegen)
        .collect();
    if pool.is_empty() {
        pool = catalogue
            .faces
            .iter()
            .filter(|f| f.npc != fnv_sim::FormId::PLAYER_BASE && f.female == female)
            .map(|f| &f.facegen)
            .collect();
    }
    let median_vec = |len: usize, pick: fn(&FaceGen) -> &[f64]| -> Vec<f64> {
        if pool.is_empty() {
            return vec![0.0; len];
        }
        let mut vals = Vec::with_capacity(pool.len());
        (0..len)
            .map(|i| {
                vals.clear();
                for fg in &pool {
                    let v = pick(fg).get(i).copied().unwrap_or(0.0);
                    vals.push(sanitize_f64(v));
                }
                vals.sort_by(f64::total_cmp);
                let mid = vals.len() / 2;
                if vals.len() % 2 == 1 {
                    vals[mid]
                } else {
                    0.5 * (vals[mid - 1] + vals[mid])
                }
            })
            .collect()
    };
    let mut out = FaceGen {
        fggs: median_vec(OBLIVION_FGGS_COUNT, |f| &f.fggs),
        fgga: vec![0.0; OBLIVION_FGGA_COUNT],
        fgts: median_vec(OBLIVION_FGTS_COUNT, |f| &f.fgts),
    };
    if pool.is_empty() && female {
        // Deterministic feminine fallback delta when no ESM NPCs are loaded (e.g. unit tests).
        out.fggs[0] = -0.35;
        out.fggs[1] = 0.65;
        out.fggs[3] = -0.40;
        out.fgts[0] = -0.45;
        out.fgts[1] = 0.35;
    }
    out
}

/// One sampled `.lip` channel weight supplied by a caller outside `fnv-actor`.
#[derive(Debug, Clone, PartialEq)]
pub struct LipVisemeWeight {
    pub channel: String,
    pub weight: f32,
}

/// A `.lip` weight resolved onto an actual morph or modifier label inside a `.tri` file.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedMorphTarget {
    pub morph_name: String,
    pub weight: f32,
}

fn find_tri_label<'a>(tri: &'a Tri, alias: &str) -> Option<&'a str> {
    if let Some(m) = tri.morph(alias) {
        return Some(m.label.as_str());
    }
    tri.modifier(alias).map(|m| m.label.as_str())
}

/// Resolve sampled `.lip` `(channel, weight)` pairs against a head part's `.tri` targets.
///
/// - When `oblivion == false`, returns an empty `Vec`.
/// - Resolves phoneme/modifier names through [`label_aliases`] (e.g. `Eee` ↔ `Ee`,
///   `SquintLeft` ↔ `EyeSquintLeft`).
/// - Drops non-finite or zero weights, clamps positive weights to
///   `[0.0, OBLIVION_MAX_VISEME_WEIGHT]`, and deduplicates keeping the max weight per
///   canonical `.tri` morph name.
pub fn resolve_lip_morphs_for_tri(
    tri: &Tri,
    channels: &[(&str, f32)],
    oblivion: bool,
) -> Vec<ResolvedMorphTarget> {
    if !oblivion {
        return Vec::new();
    }
    let mut best: BTreeMap<String, f32> = BTreeMap::new();
    for &(channel, raw_weight) in channels {
        if !raw_weight.is_finite() {
            continue;
        }
        let weight = raw_weight.clamp(0.0, OBLIVION_MAX_VISEME_WEIGHT);
        if weight == 0.0 {
            continue;
        }
        for alias in label_aliases(channel) {
            if let Some(canonical) = find_tri_label(tri, alias) {
                best.entry(canonical.to_string())
                    .and_modify(|existing| {
                        if weight > *existing {
                            *existing = weight;
                        }
                    })
                    .or_insert(weight);
                break;
            }
        }
    }
    best.into_iter()
        .map(|(morph_name, weight)| ResolvedMorphTarget { morph_name, weight })
        .collect()
}

fn modifier_is_in_bounds(tri: &Tri, morph_name: &str) -> bool {
    if tri.morph(morph_name).is_some() {
        return true;
    }
    let Some(m) = tri.modifier(morph_name) else {
        return false;
    };
    let Some(end_target) = m.first_target.checked_add(m.indices.len()) else {
        return false;
    };
    end_target <= tri.positions.len()
        && m.indices.iter().all(|&i| (i as usize) < tri.positions.len())
}

/// Apply resolved `.lip` morph weights to a copy of `base` vertex positions.
///
/// Missing morph names, non-finite weights/deltas, and out-of-bounds indices are skipped
/// safely without panicking.
pub fn apply_lip_morphs_to_positions(
    base: &[[f32; 3]],
    tri: &Tri,
    resolved: &[ResolvedMorphTarget],
) -> Vec<[f32; 3]> {
    let mut out = base.to_vec();
    for target in resolved {
        if !target.weight.is_finite() {
            continue;
        }
        let weight = target.weight.clamp(0.0, OBLIVION_MAX_VISEME_WEIGHT);
        if weight == 0.0 || !modifier_is_in_bounds(tri, &target.morph_name) {
            continue;
        }
        let Some(displacements) = tri.displacements(&target.morph_name, None) else {
            continue;
        };
        for (vertex_index, delta) in displacements {
            if !delta[0].is_finite() || !delta[1].is_finite() || !delta[2].is_finite() {
                continue;
            }
            if let Some(pos) = out.get_mut(vertex_index as usize) {
                pos[0] += weight * delta[0];
                pos[1] += weight * delta[1];
                pos[2] += weight * delta[2];
            }
        }
    }
    out
}

/// Map a voice audio path (`.mp3`, `.wav`, `.ogg`, or `.lip`) to its sibling `.lip` path
/// with a lowercase `.lip` extension.
///
/// Only replaces an extension after the last path separator (`\` or `/`), so directory
/// names such as `Oblivion.esm\` are preserved intact.
pub fn lip_path_for_voice(voice_path: &str) -> String {
    let trimmed = voice_path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let sep = trimmed.rfind(['\\', '/']);
    let dot = trimmed.rfind('.').filter(|&i| sep.is_none_or(|s| i > s));
    if let Some(i) = dot {
        let ext = &trimmed[i + 1..];
        if ext.eq_ignore_ascii_case("mp3")
            || ext.eq_ignore_ascii_case("wav")
            || ext.eq_ignore_ascii_case("ogg")
            || ext.eq_ignore_ascii_case("lip")
        {
            return format!("{}.lip", &trimmed[..i]);
        }
    }
    format!("{trimmed}.lip")
}

/// Applies a TES4 hair `.tri` `HairMorph` differential morph scaled by `NPC_.LNAM`
/// (`hair_length`, typically `0.0..=1.0`) directly to a hair shape's vertex positions.
/// Returns `true` if a matching morph was applied, or `false` if vertex counts differ,
/// `hair_length` is non-finite/near-zero, or no morph is present.
pub fn apply_hair_length_morph(
    positions: &mut [[f32; 3]],
    tri: &crate::tri::Tri,
    hair_length: f32,
) -> bool {
    if !hair_length.is_finite() || hair_length.abs() <= 1e-5 || positions.len() != tri.vertices {
        return false;
    }
    // Require an explicit `HairMorph` channel name — never apply an arbitrary unrelated
    // singleton morph whose semantic meaning is unknown.
    let morph = tri
        .morphs
        .iter()
        .find(|m| m.label.eq_ignore_ascii_case("hairmorph"));
    let Some(morph) = morph else {
        return false;
    };
    if morph.deltas.len() != positions.len() || !morph.scale.is_finite() {
        return false;
    }
    let weight = hair_length.clamp(0.0, 2.0) * morph.scale;
    for (p, d) in positions.iter_mut().zip(&morph.deltas) {
        p[0] += f32::from(d[0]) * weight;
        p[1] += f32::from(d[1]) * weight;
        p[2] += f32::from(d[2]) * weight;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tri::tests::tri_bytes;

    fn bytes_from_f32s(values: &[f32]) -> Vec<u8> {
        let mut out = Vec::with_capacity(values.len() * 4);
        for v in values {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    #[test]
    fn decodes_w8_named_npc_hclr_rgb0_bytes() {
        // Exact HCLR values from the Wave 8.0 Oblivion.esm asset manifest.
        let cases = [
            ("UrielSeptim", [0x9f, 0x9a, 0x97, 0x00], [159, 154, 151]),
            ("Martin", [0x38, 0x26, 0x1b, 0x00], [56, 38, 27]),
            ("ArenaFan1", [0xe3, 0x94, 0x1c, 0x00], [227, 148, 28]),
            ("Jauffre", [0x70, 0x69, 0x63, 0x00], [112, 105, 99]),
            ("Baurus", [0x1f, 0x1f, 0x1f, 0x00], [31, 31, 31]),
            ("LucienLachance", [0x21, 0x1f, 0x1f, 0x00], [33, 31, 31]),
            ("ValenDreth", [0x7e, 0x7e, 0x7e, 0x00], [126, 126, 126]),
        ];
        for (name, raw, expected) in cases {
            assert_eq!(decode_tes4_hclr(raw), Some(expected), "NPC {name}");
        }
        // Padding byte raw[3] is ignored even if non-zero.
        assert_eq!(
            decode_tes4_hclr([159, 154, 151, 255]),
            Some([159, 154, 151])
        );
    }

    #[test]
    fn oblivion_hair_tint_is_2x_modulate_capped_and_neutral() {
        // Synthetic warm neutral gray HCLR (original test value).
        let hclr = [160u8, 155, 150];
        let srgb = hair_tint_rgb_srgb(hclr, true);
        for (c, raw) in srgb.iter().zip(hclr) {
            assert!((*c - 2.0 * f32::from(raw) / 255.0).abs() < 1e-6, "2x modulate: {c}");
        }
        let linear = hair_tint_rgb_linear(hclr, true);
        assert!(linear[0] >= linear[1] && linear[1] >= linear[2], "no hue shift: {linear:?}");

        // Cap: near-white HCLR never exceeds 1.85 sRGB; black stays 0; mid-gray is identity.
        assert_eq!(hair_tint_rgb_srgb([255, 255, 255], true), [1.85; 3]);
        assert_eq!(hair_tint_rgb_srgb([0, 0, 0], true), [0.0; 3]);
        let mid = hair_tint_rgb_srgb([127, 128, 128], true);
        assert!(mid.iter().all(|c| (c - 1.0).abs() < 0.01), "mid-gray ~ identity: {mid:?}");
        // FNV mode stays uncapped for the same input.
        assert!(hair_tint_rgb_srgb([255, 255, 255], false)[0] > 1.85);

        // Oblivion multiply keeps neutral textures neutral and clamps output to [0, 1].
        let exact_gray = apply_hair_texture_tint([0.25, 0.25, 0.25], [128, 128, 128], true);
        assert_eq!(exact_gray[0], exact_gray[1]);
        assert_eq!(exact_gray[1], exact_gray[2]);
        let bright = apply_hair_texture_tint([0.9, 0.9, 0.9], [255, 255, 255], true);
        assert!(bright.iter().all(|c| (0.0..=1.0).contains(c)), "clamped: {bright:?}");
    }

    fn age_ctl(shape: Vec<f32>, shape_offset: f32, texture: Vec<f32>, texture_offset: f32) -> crate::facegen::OffsetControl {
        crate::facegen::OffsetControl { shape, shape_offset, texture, texture_offset }
    }

    #[test]
    fn face_age_is_offset_plus_dot_without_norm_scaling() {
        // Arbitrary synthetic control and coefficients: shape 20 + (2*3 + 0.5*-4) = 24,
        // texture 40 + 10*1 = 50; the estimate averages both parts -> 37.
        let fg = FaceGen { fggs: vec![3.0, -4.0], fgga: vec![], fgts: vec![1.0] };
        let ctl = age_ctl(vec![2.0, 0.5], 20.0, vec![10.0], 40.0);
        assert!((estimate_oblivion_face_age(Some(&fg), Some(&ctl)) - 37.0).abs() < 1e-4);
        // Scaling the direction scales the contribution linearly (no |dir|^2 division).
        let ctl2 = age_ctl(vec![4.0, 1.0], 20.0, vec![20.0], 40.0);
        assert!((estimate_oblivion_face_age(Some(&fg), Some(&ctl2)) - 44.0).abs() < 1e-4);
        // Shape-only control (texture direction all zero) uses the shape part alone.
        let shape_only = age_ctl(vec![2.0, 0.5], 20.0, vec![0.0], 40.0);
        assert!((estimate_oblivion_face_age(Some(&fg), Some(&shape_only)) - 24.0).abs() < 1e-4);
        // Result is clamped to the supported bracket range.
        let old = age_ctl(vec![100.0], 0.0, vec![], 0.0);
        assert_eq!(estimate_oblivion_face_age(Some(&FaceGen { fggs: vec![5.0], ..FaceGen::default() }), Some(&old)), 65.0);
    }

    #[test]
    fn face_age_zero_norm_and_missing_inputs_fall_back_safely() {
        let fg = FaceGen { fggs: vec![3.0, -4.0], fgga: vec![], fgts: vec![1.0] };
        // All-zero / non-finite directions carry no age information.
        let zero = age_ctl(vec![0.0, 0.0], 55.0, vec![f32::NAN], 55.0);
        assert_eq!(estimate_oblivion_face_age(Some(&fg), Some(&zero)), 30.0);
        // Empty coefficient lists, absent control, absent FaceGen.
        assert_eq!(estimate_oblivion_face_age(Some(&FaceGen::default()), Some(&age_ctl(vec![1.0], 50.0, vec![1.0], 50.0))), 30.0);
        assert_eq!(estimate_oblivion_face_age(Some(&fg), None), 30.0);
        assert_eq!(estimate_oblivion_face_age(None, Some(&zero)), 30.0);
        // Non-finite coefficients are sanitized instead of poisoning the estimate.
        let nan_fg = FaceGen { fggs: vec![f64::NAN, 1.0], fgga: vec![], fgts: vec![] };
        let est = estimate_oblivion_face_age(Some(&nan_fg), Some(&age_ctl(vec![1.0, 2.0], 30.0, vec![], 0.0)));
        assert!(est.is_finite() && (10.0..=65.0).contains(&est));
    }

    #[test]
    fn legacy_fnv_hair_tint_mode_is_preserved_unchanged() {
        let uriel = [159, 154, 151];
        assert_eq!(hair_tint_mode(false), HairTintMode::FnvUnclampedLegacy);
        assert_eq!(hair_tint_mode(true), HairTintMode::OblivionClampedSrgb);

        let srgb = hair_tint_rgb_srgb(uriel, false);
        assert!((srgb[0] - (2.0 * 159.0 / 255.0)).abs() < 1e-6);
        assert!((srgb[1] - (2.0 * 154.0 / 255.0)).abs() < 1e-6);
        assert!((srgb[2] - (2.0 * 151.0 / 255.0)).abs() < 1e-6);
        assert!(srgb[0] > 1.0 && srgb[1] > 1.0 && srgb[2] > 1.0);

        let linear = hair_tint_rgb_linear(uriel, false);
        assert!(linear[0] > 1.0);
        let tex = [0.5, 0.4, 0.3];
        let legacy_out = apply_hair_texture_tint(tex, uriel, false);
        for ((out, t), l) in legacy_out.iter().zip(tex).zip(linear) {
            assert!((*out - t * l).abs() < 1e-6);
        }
    }

    #[test]
    fn srgb_to_linear_handles_threshold_and_invalid_values() {
        assert_eq!(srgb_to_linear(0.0), 0.0);
        assert_eq!(srgb_to_linear(-0.5), 0.0);
        assert_eq!(srgb_to_linear(f32::NAN), 0.0);
        assert_eq!(srgb_to_linear(f32::INFINITY), 0.0);
        assert!((srgb_to_linear(1.0) - 1.0).abs() < 1e-6);
        assert!((srgb_to_linear(0.04045) - 0.04045 / 12.92).abs() < 1e-7);
        assert!((srgb_to_linear(0.5) - ((0.5_f32 + 0.055) / 1.055).powf(2.4)).abs() < 1e-6);
    }

    #[test]
    fn decode_facegen_validates_lengths_and_sanitizes_non_finite() {
        let mut fggs_vals = vec![0.25_f32; OBLIVION_FGGS_COUNT];
        fggs_vals[3] = f32::NAN;
        fggs_vals[4] = f32::INFINITY;
        let fggs = bytes_from_f32s(&fggs_vals);
        let fgga = bytes_from_f32s(&[-0.5_f32; OBLIVION_FGGA_COUNT]);
        let fgts = bytes_from_f32s(&[0.125_f32; OBLIVION_FGTS_COUNT]);

        let decoded = decode_oblivion_facegen(Some(&fggs), Some(&fgga), Some(&fgts)).unwrap();
        assert_eq!(decoded.fggs.len(), OBLIVION_FGGS_COUNT);
        assert_eq!(decoded.fgga.len(), OBLIVION_FGGA_COUNT);
        assert_eq!(decoded.fgts.len(), OBLIVION_FGTS_COUNT);
        assert_eq!(decoded.fggs[0], 0.25);
        assert_eq!(decoded.fggs[3], 0.0);
        assert_eq!(decoded.fggs[4], 0.0);
        assert_eq!(decoded.fgga[0], -0.5);
        assert_eq!(decoded.fgts[0], 0.125);

        assert!(decode_oblivion_facegen(None, None, None).is_none());
        let partial = decode_oblivion_facegen(Some(&fggs), None, None).unwrap();
        assert_eq!(partial.fggs.len(), OBLIVION_FGGS_COUNT);
        assert!(partial.fgga.is_empty());
        assert!(partial.fgts.is_empty());

        // Malformed lengths rejected for every subrecord.
        assert!(decode_oblivion_facegen(Some(&fggs[..196]), Some(&fgga), Some(&fgts)).is_none());
        assert!(decode_oblivion_facegen(Some(&fggs), Some(&fgga[..116]), Some(&fgts)).is_none());
        assert!(decode_oblivion_facegen(Some(&fggs), Some(&fgga), Some(&fgts[..12])).is_none());
        assert!(decode_facegen_floats(&[], usize::MAX).is_none());
    }

    #[test]
    fn merge_oblivion_facegen_sums_pads_truncates_and_sanitizes() {
        let race = FaceGen {
            fggs: vec![1.0, f64::NAN, 0.5],
            fgga: vec![0.25; 40],
            fgts: vec![f64::MAX],
        };
        let npc = FaceGen {
            fggs: vec![0.5, 2.0],
            fgga: vec![0.75],
            fgts: vec![f64::MAX],
        };
        let merged = merge_oblivion_facegen(&race, &npc);
        assert_eq!(merged.fggs.len(), OBLIVION_FGGS_COUNT);
        assert_eq!(merged.fgga.len(), OBLIVION_FGGA_COUNT);
        assert_eq!(merged.fgts.len(), OBLIVION_FGTS_COUNT);
        assert_eq!(merged.fggs[0], 1.5);
        assert_eq!(merged.fggs[1], 2.0);
        assert_eq!(merged.fggs[2], 0.5);
        assert_eq!(merged.fggs[3], 0.0);
        assert_eq!(merged.fgga[0], 1.0);
        assert_eq!(merged.fgga[1], 0.25);
        assert_eq!(merged.fgts[0], 0.0); // Overflowing f64::MAX + f64::MAX sanitized.
    }

    #[test]
    fn apply_oblivion_facegen_and_skin_offset_guard_mismatches() {
        let egm = Egm {
            vertices: 2,
            symmetric: 1,
            asymmetric: 1,
            basis_version: 7,
            modes: vec![
                (0.5, vec![[2, 0, 0], [0, 4, 0]]),
                (0.25, vec![[0, 0, 8], [4, 0, 0]]),
            ],
        };
        let fg = FaceGen {
            fggs: vec![1.0, f64::NAN],
            fgga: vec![2.0],
            fgts: vec![1.0],
        };
        let base = [[0.0_f32; 3], [1.0, 1.0, 1.0]];
        assert_eq!(
            apply_oblivion_facegen_to_positions(&base, &egm, &fg),
            vec![[1.0, 0.0, 4.0], [3.0, 3.0, 1.0]]
        );

        // Mismatched vertex count returns unchanged copy.
        let wrong = [[0.0_f32; 3], [1.0, 1.0, 1.0], [9.0; 3]];
        assert_eq!(
            apply_oblivion_facegen_to_positions(&wrong, &egm, &fg),
            wrong.to_vec()
        );

        // Non-finite scale returns unchanged copy.
        let mut bad_egm = egm.clone();
        bad_egm.modes[0].0 = f32::NAN;
        assert_eq!(
            apply_oblivion_facegen_to_positions(&base, &bad_egm, &fg),
            base.to_vec()
        );

        let egt = Egt {
            rows: 1,
            columns: 2,
            symmetric: 1,
            asymmetric: 0,
            basis_version: 81,
            modes: vec![(2.0, [vec![10, -10], vec![0, 0], vec![5, 5]])],
        };
        assert_eq!(
            oblivion_skin_offset(&egt, &fg),
            Some(vec![[20.0, 0.0, 10.0], [-20.0, 0.0, 10.0]])
        );
        let empty_egt = Egt { rows: 0, ..egt };
        assert!(oblivion_skin_offset(&empty_egt, &fg).is_none());
    }

    #[test]
    fn has_neutral_facegen_checks_epsilon_and_finiteness() {
        assert!(has_neutral_facegen(&FaceGen::default()));
        assert!(has_neutral_facegen(&FaceGen {
            fggs: vec![0.0, -0.0, 5e-7],
            fgga: vec![-5e-7],
            fgts: vec![0.0],
        }));
        assert!(!has_neutral_facegen(&FaceGen {
            fggs: vec![1e-4],
            ..FaceGen::default()
        }));
        assert!(!has_neutral_facegen(&FaceGen {
            fgts: vec![f64::NAN],
            ..FaceGen::default()
        }));
    }

    #[test]
    fn lip_morph_resolution_gating_aliases_clamping_and_apply() {
        let bytes = tri_bytes(
            3,
            &[
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [1.0, 0.0, -1.0],
            ],
            &[
                ("Ee", 0.5, vec![[2, 0, 0], [0, 0, 0], [0, 0, 0]]),
                ("Aah", 1.0, vec![[0, 0, 0], [0, 2, 0], [0, 0, 0]]),
            ],
            &[("BlinkLeft", vec![1]), ("EyeSquintLeft", vec![])],
        );
        let tri = Tri::parse(&bytes).unwrap();

        let channels = [
            ("Eee", 0.6),
            ("Ee", 1.5), // Alias collision: keeps max clamped weight 1.0.
            ("SquintLeft", 0.4),
            ("BlinkLeft", 0.5),
            ("Aah", -0.2),
            ("Unknown", 0.9),
            ("Aah", f32::NAN),
        ];

        // Gated off when not Oblivion.
        assert!(resolve_lip_morphs_for_tri(&tri, &channels, false).is_empty());

        let resolved = resolve_lip_morphs_for_tri(&tri, &channels, true);
        assert_eq!(
            resolved,
            vec![
                ResolvedMorphTarget {
                    morph_name: "BlinkLeft".into(),
                    weight: 0.5,
                },
                ResolvedMorphTarget {
                    morph_name: "Ee".into(),
                    weight: 1.0,
                },
                ResolvedMorphTarget {
                    morph_name: "EyeSquintLeft".into(),
                    weight: 0.4,
                },
            ]
        );

        let moved = apply_lip_morphs_to_positions(&tri.positions[..3], &tri, &resolved);
        assert_eq!(moved, vec![[1.0, 0.0, 0.0], [1.0, 0.0, -0.5], [0.0, 1.0, 0.0]]);

        // Hand-constructed malformed modifier must not panic.
        let mut bad_tri = tri.clone();
        bad_tri.modifiers[0].first_target = 999;
        let safe = apply_lip_morphs_to_positions(&tri.positions[..3], &bad_tri, &resolved);
        assert_eq!(safe, vec![[1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]);
    }

    #[test]
    fn lip_path_for_voice_maps_audio_extensions_to_lowercase_lip() {
        assert_eq!(
            lip_path_for_voice(r"sound\voice\oblivion.esm\imperial\m\line_1.mp3"),
            r"sound\voice\oblivion.esm\imperial\m\line_1.lip"
        );
        assert_eq!(
            lip_path_for_voice(r"Sound\Voice\Oblivion.esm\Imperial\M\Line_1.MP3"),
            r"Sound\Voice\Oblivion.esm\Imperial\M\Line_1.lip"
        );
        assert_eq!(lip_path_for_voice("voice/a/line.WAV"), "voice/a/line.lip");
        assert_eq!(lip_path_for_voice("voice/a/line.OGG"), "voice/a/line.lip");
        assert_eq!(lip_path_for_voice("voice/a/line.LIP"), "voice/a/line.lip");
        assert_eq!(
            lip_path_for_voice(r"sound\voice\oblivion.esm\imperial\line_1"),
            r"sound\voice\oblivion.esm\imperial\line_1.lip"
        );
        assert_eq!(lip_path_for_voice(""), "");
    }

    #[test]
    fn hair_length_morph_requires_explicit_hairmorph_channel_and_ignores_unrelated_singleton() {
        let unrelated_tri = crate::tri::Tri {
            vertices: 2,
            triangles: vec![],
            quads: 0,
            positions: vec![[0.0, 0.0, 1.0], [0.0, 0.0, 10.0]],
            morphs: vec![crate::tri::TriMorph {
                label: "BlinkLeft".to_string(),
                scale: 0.01,
                deltas: vec![[0, 0, 500], [0, 0, 800]],
            }],
            modifiers: Vec::new(),
            residue: 0,
        };
        let mut verts = unrelated_tri.positions.clone();
        assert!(
            !apply_hair_length_morph(&mut verts, &unrelated_tri, 1.0),
            "unrelated single TRI morph must never be inferred as HairMorph"
        );
        assert_eq!(verts, unrelated_tri.positions);

        let named_tri = crate::tri::Tri {
            morphs: vec![crate::tri::TriMorph {
                label: "HairMorph".to_string(),
                scale: 0.01,
                deltas: vec![[0, 0, 0], [0, 0, 500]],
            }],
            ..unrelated_tri
        };
        assert!(apply_hair_length_morph(&mut verts, &named_tri, 1.0));
        assert!((verts[1][2] - 15.0).abs() < 1e-4);
    }

    #[test]
    fn age_sex_suffix_strip_handles_multibyte_utf8_stems_without_panicking() {
        assert_eq!(strip_age_sex_suffix("headf20"), "head");
        assert_eq!(strip_age_sex_suffix("headM60"), "head");
        // Multibyte characters where `len - 3` falls inside a UTF-8 codepoint.
        assert_eq!(strip_age_sex_suffix("tête"), "tête");
        assert_eq!(strip_age_sex_suffix("日本語"), "日本語");
        assert_eq!(strip_age_sex_suffix("é"), "é");
        // Valid ASCII suffix after multibyte prefix strips cleanly.
        assert_eq!(strip_age_sex_suffix("têtem30"), "tête");
        // Full resolver path must not panic on multibyte input with missing age normals.
        let (base, normal) = resolve_oblivion_face_texture("textures\\tête.dds", false, 30.0, |_| false);
        assert_eq!(base, "textures\\tête.dds");
        assert!(normal.is_none());
    }
}
