//! TES4 Oblivion canonical sky moon model (`Masser` & `Secunda`).
//!
//! Strictly data-driven by winning `CLMT.TNAM` flags (bit 7 = Masser, bit 6 = Secunda,
//! low 6 bits = phase length in days) and the live game clock (`days_passed`, `hour`).
//! Zero worldspace, cell, quest, or identifier exceptions; all FNV/FO3 sky paths remain
//! completely untouched.

use bevy::prelude::Vec3;

/// Number of lunar phase textures per moon body (`full`..`waxing_gibbous`).
pub const MOON_PHASE_COUNT: usize = 8;

/// Measured luminous disc fill fraction (`alpha >= 128`) inside both
/// `textures\sky\masser_full.dds` (`424/512`) and `textures\sky\secunda_full.dds`
/// (`212/256`) [observed: Oblivion - Textures - Compressed.bsa].
pub const TES4_MOON_DISC_FILL: f32 = 424.0 / 512.0;

/// Apparent angular diameter (degrees) of Masser's visible disc
/// [observed: live 2006 GOG v1.2.0416 ground-truth arc 22:00..02:00, 19.58°..20.76°].
pub const TES4_MASSER_DIAM_DEG: f32 = 20.4;

/// Apparent angular diameter (degrees) of Secunda's visible disc
/// [observed: live 2006 GOG v1.2.0416 ground-truth arc 20:30..22:00, 8.21°..8.22°].
pub const TES4_SECUNDA_DIAM_DEG: f32 = 8.2;

/// Per-body canonical TES4 moon evaluation for a single frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tes4MoonSample {
    /// Whether `CLMT.TNAM` enables this moon body (bit 7 = Masser, bit 6 = Secunda).
    pub enabled: bool,
    /// Whether the moon should be drawn this frame (enabled, outdoors, textured, above horizon/fade).
    pub visible: bool,
    /// Active phase texture index (`0..8`), computed strictly from `CLMT.TNAM` phase length & clock.
    pub phase: usize,
    /// Unit direction from the camera to the moon center in Bevy world space (`+X` east, `+Y` up, `-Z` north).
    pub dir_bevy: Vec3,
    /// Opacity multiplier in `0.0..=1.0`.
    pub alpha: f32,
    /// Apparent visible angular diameter in degrees.
    pub angular_diam_deg: f32,
}

/// Returns whether `CLMT.TNAM` moon byte enables `secunda` (`true` = bit 6, `false` = bit 7).
#[inline]
pub fn moon_enabled(climate_moons: u8, secunda: bool) -> bool {
    crate::landscape::moon_enabled(climate_moons, secunda)
}

/// Returns the `CLMT.TNAM` lunar phase length in days (low 6 bits; `0` means static phase 0).
#[inline]
pub fn moon_phase_length(climate_moons: u8) -> u8 {
    climate_moons & 0x3F
}

/// Cyclic 8-phase index (`0..8`) from `days_passed + hour / 24.0` and `CLMT.TNAM` low 6 bits.
/// Zero phase length is safely guarded to `0` (no division by zero or NaN).
pub fn tes4_moon_phase(days_passed: f32, hour: f32, climate_moons: u8) -> usize {
    let phase_len = moon_phase_length(climate_moons);
    if phase_len == 0 || !days_passed.is_finite() || !hour.is_finite() {
        return 0;
    }
    let day = days_passed + hour.rem_euclid(24.0) / 24.0;
    let steps = (day / f32::from(phase_len)).floor().rem_euclid(MOON_PHASE_COUNT as f32);
    (steps as usize).min(MOON_PHASE_COUNT - 1)
}

/// Billboard quad width at `distance` so the visible luminous disc (`TES4_MOON_DISC_FILL`)
/// subtends the calibrated angular diameter (`TES4_MASSER_DIAM_DEG` / `TES4_SECUNDA_DIAM_DEG`).
pub fn tes4_moon_quad_size(distance: f32, secunda: bool) -> f32 {
    if !distance.is_finite() || distance <= 0.0 {
        return 0.0;
    }
    let diam_deg = if secunda {
        TES4_SECUNDA_DIAM_DEG
    } else {
        TES4_MASSER_DIAM_DEG
    };
    2.0 * distance * (diam_deg.to_radians() * 0.5).tan() / TES4_MOON_DISC_FILL
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Converts azimuth (degrees clockwise from North) and elevation (degrees above horizon)
/// into a Bevy-space unit direction (`+X` east, `+Y` up, `-Z` north), matching `space::to_bevy`.
pub fn az_el_to_bevy_dir(az_deg: f32, el_deg: f32) -> Vec3 {
    let az = az_deg.to_radians();
    let el = el_deg.to_radians();
    let (el_sin, el_cos) = el.sin_cos();
    let (az_sin, az_cos) = az.sin_cos();
    Vec3::new(el_cos * az_sin, el_sin, -el_cos * az_cos).normalize_or_zero()
}

/// Signed hour offset from `anchor_hour` wrapped into `[-12.0, 12.0)`.
fn signed_hour_delta(hour: f32, anchor_hour: f32) -> f32 {
    let mut d = (hour - anchor_hour).rem_euclid(24.0);
    if d >= 12.0 {
        d -= 24.0;
    }
    d
}

/// Evaluates the canonical TES4 moon direction, phase, visibility, and alpha for one body.
///
/// The night arc `[design]` is calibrated to timed live 2006 GOG `v1.2.0416` observations
/// (`27 Last Seed`, `GameDaysPassed = 1.0`, `20:30 -> 04:00`: Masser peaking at `00:00`
/// `az=104.0°, el=60.3°`, passing `22:00` `(64.5°, 51.7°)` and `02:00` `(134.0°, 50.8°)` and
/// setting by `04:00`; Secunda passing `20:30` `(96.2°, 39.8°)` and `22:00` `(112.4°, 34.1°)`
/// and setting before `00:00`), while remaining strictly gated on `CLMT.TNAM` flags,
/// `indoors`, and actual texture residency (`has_texture`).
pub fn sample_tes4_moon(
    climate_moons: u8,
    indoors: bool,
    days_passed: f32,
    hour: f32,
    has_texture: bool,
    secunda: bool,
) -> Tes4MoonSample {
    let enabled = moon_enabled(climate_moons, secunda);
    let phase = tes4_moon_phase(days_passed, hour, climate_moons);
    let angular_diam_deg = if secunda {
        TES4_SECUNDA_DIAM_DEG
    } else {
        TES4_MASSER_DIAM_DEG
    };
    let h = if hour.is_finite() {
        hour.rem_euclid(24.0)
    } else {
        0.0
    };

    let (az_deg, el_deg, alpha) = if !secunda {
        // [design] Masser night arc anchored at midnight (`00:00`, `az = 104°`, `el = 60.3°`).
        let dt = signed_hour_delta(h, 0.0);
        let az = 104.0 + 17.4 * dt;
        let el = 60.3 * ((dt / 5.45) * std::f32::consts::FRAC_PI_2).cos();
        let rise_fade = smoothstep(-3.25, -2.5, dt);
        let set_fade = 1.0 - smoothstep(3.0, 3.75, dt);
        let horizon_fade = smoothstep(-2.0, 4.0, el);
        (az, el, (rise_fade * set_fade * horizon_fade).clamp(0.0, 1.0))
    } else {
        // [design] Secunda evening/early-night arc passing `(96.2°, 39.8°)` at 20:30 and
        // `(112.4°, 34.1°)` at 22:00, setting before 00:00, with faint late-afternoon presence.
        let dt_2030 = signed_hour_delta(h, 20.5);
        let az = 96.2 + 10.8 * dt_2030;
        let dt_peak = signed_hour_delta(h, 19.25);
        let el = 41.2 * ((dt_peak / 6.0) * std::f32::consts::FRAC_PI_2).cos();
        let rise_fade = smoothstep(-5.25, -4.0, dt_peak);
        let set_fade = 1.0 - smoothstep(3.25, 4.25, dt_peak);
        let horizon_fade = smoothstep(-2.0, 4.0, el);
        // Subtle daytime translucency before dusk, full brightness at night.
        let dusk = smoothstep(18.5, 20.0, h);
        let day_or_night_gain = 0.28 + 0.72 * dusk;
        let a = (rise_fade * set_fade * horizon_fade * day_or_night_gain).clamp(0.0, 1.0);
        (az, el, a)
    };

    let dir_bevy = az_el_to_bevy_dir(az_deg, el_deg);
    let visible = enabled && !indoors && has_texture && alpha > 0.001 && el_deg > -2.0;

    Tes4MoonSample {
        enabled,
        visible,
        phase,
        dir_bevy,
        alpha: if visible { alpha } else { 0.0 },
        angular_diam_deg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH_MOONS_3D: u8 = 0x80 | 0x40 | 3;
    const MASSER_ONLY_3D: u8 = 0x80 | 3;
    const SECUNDA_ONLY_3D: u8 = 0x40 | 3;
    const NO_MOONS: u8 = 3;

    #[test]
    fn clmt_bits_gate_primary_and_secondary_independently() {
        let m_only_primary = sample_tes4_moon(MASSER_ONLY_3D, false, 1.0, 22.0, true, false);
        let m_only_secondary = sample_tes4_moon(MASSER_ONLY_3D, false, 1.0, 22.0, true, true);
        assert!(m_only_primary.enabled && m_only_primary.visible);
        assert!(!m_only_secondary.enabled && !m_only_secondary.visible && m_only_secondary.alpha == 0.0);

        let s_only_primary = sample_tes4_moon(SECUNDA_ONLY_3D, false, 1.0, 22.0, true, false);
        let s_only_secondary = sample_tes4_moon(SECUNDA_ONLY_3D, false, 1.0, 22.0, true, true);
        assert!(!s_only_primary.enabled && !s_only_primary.visible && s_only_primary.alpha == 0.0);
        assert!(s_only_secondary.enabled && s_only_secondary.visible);

        // Overriding CLMT to clear both bits disables both bodies immediately.
        assert!(!sample_tes4_moon(NO_MOONS, false, 1.0, 22.0, true, false).visible);
        assert!(!sample_tes4_moon(NO_MOONS, false, 1.0, 22.0, true, true).visible);
    }

    #[test]
    fn indoors_and_missing_texture_suppress_moon_draw() {
        let indoors_m = sample_tes4_moon(BOTH_MOONS_3D, true, 1.0, 22.0, true, false);
        let indoors_s = sample_tes4_moon(BOTH_MOONS_3D, true, 1.0, 22.0, true, true);
        assert!(!indoors_m.visible && indoors_m.alpha == 0.0);
        assert!(!indoors_s.visible && indoors_s.alpha == 0.0);

        let missing_tex = sample_tes4_moon(BOTH_MOONS_3D, false, 1.0, 22.0, false, false);
        assert!(missing_tex.enabled);
        assert!(!missing_tex.visible && missing_tex.alpha == 0.0);

        // Absent climate (moons == 0) draws neither body.
        assert!(!sample_tes4_moon(0, false, 1.0, 22.0, true, false).visible);
        assert!(!sample_tes4_moon(0, false, 1.0, 22.0, true, true).visible);
    }

    #[test]
    fn phase_rolls_cleanly_across_midnight_wrap_and_guards_zero_length() {
        // Zero phase length never panics or divides by zero.
        assert_eq!(tes4_moon_phase(12.5, 22.0, 0x80 | 0x40), 0);
        assert_eq!(tes4_moon_phase(f32::NAN, 22.0, BOTH_MOONS_3D), 0);

        // Phase length = 3 days: days 0..3 -> 0, 3..6 -> 1, ..., 24..27 -> wraps back to 0.
        assert_eq!(tes4_moon_phase(2.0, 23.9, BOTH_MOONS_3D), 0);
        assert_eq!(tes4_moon_phase(3.0, 0.1, BOTH_MOONS_3D), 1);
        assert_eq!(tes4_moon_phase(23.0, 23.5, BOTH_MOONS_3D), 7);
        assert_eq!(tes4_moon_phase(24.0, 0.1, BOTH_MOONS_3D), 0);

        // Overridden CLMT phase length (1 day per phase) takes effect immediately.
        let one_day_clmt = 0x80 | 0x40 | 1;
        assert_eq!(tes4_moon_phase(1.0, 22.0, one_day_clmt), 1);
        assert_eq!(tes4_moon_phase(2.0, 22.0, one_day_clmt), 2);
    }

    #[test]
    fn calibrated_2006_night_arc_and_angular_diameters() {
        // 20:30: Secunda visible, Masser not yet visible.
        assert!(!sample_tes4_moon(BOTH_MOONS_3D, false, 1.0, 20.5, true, false).visible);
        let s_2030 = sample_tes4_moon(BOTH_MOONS_3D, false, 1.0, 20.5, true, true);
        assert!(s_2030.visible && s_2030.alpha > 0.9);
        assert!((s_2030.dir_bevy.y.asin().to_degrees() - 39.8).abs() < 2.0);

        // 22:00: BOTH Masser and Secunda visible at observed elevations & azimuths.
        let m_2200 = sample_tes4_moon(BOTH_MOONS_3D, false, 1.0, 22.0, true, false);
        let s_2200 = sample_tes4_moon(BOTH_MOONS_3D, false, 1.0, 22.0, true, true);
        assert!(m_2200.visible && s_2200.visible);
        let m_el = m_2200.dir_bevy.y.asin().to_degrees();
        let s_el = s_2200.dir_bevy.y.asin().to_degrees();
        assert!((m_el - 51.7).abs() < 2.5, "Masser 22:00 el={m_el}");
        assert!((s_el - 34.1).abs() < 3.5, "Secunda 22:00 el={s_el}");

        // 00:00: Masser peaks near 60.3°, Secunda set.
        let m_0000 = sample_tes4_moon(BOTH_MOONS_3D, false, 2.0, 0.0, true, false);
        let s_0000 = sample_tes4_moon(BOTH_MOONS_3D, false, 2.0, 0.0, true, true);
        assert!(m_0000.visible);
        assert!((m_0000.dir_bevy.y.asin().to_degrees() - 60.3).abs() < 1.0);
        assert!(!s_0000.visible);

        // 02:00: Masser still visible near 50.8°.
        let m_0200 = sample_tes4_moon(BOTH_MOONS_3D, false, 2.0, 2.0, true, false);
        assert!(m_0200.visible);
        assert!((m_0200.dir_bevy.y.asin().to_degrees() - 50.8).abs() < 2.5);

        // 04:00: Both set/faded.
        assert!(!sample_tes4_moon(BOTH_MOONS_3D, false, 2.0, 4.0, true, false).visible);
        assert!(!sample_tes4_moon(BOTH_MOONS_3D, false, 2.0, 4.0, true, true).visible);

        // Apparent disc diameter calibration from quad size * disc fill.
        let d = 1000.0;
        let m_w = tes4_moon_quad_size(d, false) * TES4_MOON_DISC_FILL;
        let s_w = tes4_moon_quad_size(d, true) * TES4_MOON_DISC_FILL;
        let m_deg = 2.0 * (m_w / (2.0 * d)).atan().to_degrees();
        let s_deg = 2.0 * (s_w / (2.0 * d)).atan().to_degrees();
        assert!((m_deg - TES4_MASSER_DIAM_DEG).abs() < 0.05);
        assert!((s_deg - TES4_SECUNDA_DIAM_DEG).abs() < 0.05);
    }
}
