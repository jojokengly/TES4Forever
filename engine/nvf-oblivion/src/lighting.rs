//! Generic TES4 Oblivion interior ambient (`CELL.XCLL`), point/spot light (`LIGH`),
//! and dialogue portrait fill calibration.
//!
//! All helpers are strictly data-driven by winning plugin `XCLL`/`LIGH` values and live
//! camera/speaker state — zero cell, light, or NPC ID/name switches, leaving FNV/FO3
//! lighting untouched.

use bevy::prelude::*;

/// [design] Ambient scale for TES4 interiors without directional light, avoiding
/// excess ambient washout in lit interior rooms while keeping dark spaces legible.
pub const TES4_INTERIOR_AMBIENT_SCALE: f32 = 0.88;

/// [design] Ambient scale for TES4 interiors that also carry a non-zero `XCLL` directional
/// light, preventing additive ambient + directional blowout.
pub const TES4_INTERIOR_AMBIENT_DIR_SCALE: f32 = 0.84;

/// Maximum per-channel interior ambient display intensity.
pub const TES4_INTERIOR_AMBIENT_MAX: f32 = 0.50;

/// [design] Subtle warm-neutral limestone bounce floor applied ONLY in very dark caves /
/// dungeons (`authored luminance < 0.16`), fading smoothly to zero in lit architectural rooms
/// and never amplifying cool blue-green casts over warm torches/braziers.
pub const TES4_INTERIOR_DARK_BOUNCE_FLOOR: f32 = 0.028;

/// [design] Calibrated TES4 `LIGH` fade multiplier (replaces prior 1.12× overshoot).
pub const TES4_LIGHT_FADE_SCALE: f32 = 0.92;

/// [design] Calibrated TES4 steady `LIGH` radius multiplier (replaces prior 1.25× overshoot).
pub const TES4_LIGHT_RADIUS_SCALE: f32 = 1.05;

/// [design] Calibrated TES4 flickering flame `LIGH` radius multiplier (replaces prior 1.15×).
pub const TES4_FLAME_RADIUS_SCALE: f32 = 1.05;

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Calibrates TES4 `CELL.XCLL` interior ambient RGB (`0..=255` display bytes) into linear-ready
/// display-space ambient color (`0.0..=TES4_INTERIOR_AMBIENT_MAX`), honoring warm/cool `XCLL`
/// colors without blowing out lit rooms or washing dark shrines in excess blue-green.
pub fn tes4_interior_ambient(ambient: [u8; 3], directional: [u8; 3]) -> [f32; 3] {
    let raw = ambient.map(|b| b as f32 / 255.0);
    let lum = 0.2126 * raw[0] + 0.7152 * raw[1] + 0.0722 * raw[2];
    let scale = if directional != [0; 3] {
        TES4_INTERIOR_AMBIENT_DIR_SCALE
    } else {
        TES4_INTERIOR_AMBIENT_SCALE
    };
    let dark_weight = 1.0 - smoothstep(0.03, 0.16, lum);
    let bounce = [
        TES4_INTERIOR_DARK_BOUNCE_FLOOR * dark_weight * 1.00,
        TES4_INTERIOR_DARK_BOUNCE_FLOOR * dark_weight * 0.96,
        TES4_INTERIOR_DARK_BOUNCE_FLOOR * dark_weight * 0.90,
    ];
    [
        (raw[0] * scale + bounce[0]).clamp(0.0, TES4_INTERIOR_AMBIENT_MAX),
        (raw[1] * scale + bounce[1]).clamp(0.0, TES4_INTERIOR_AMBIENT_MAX),
        (raw[2] * scale + bounce[2]).clamp(0.0, TES4_INTERIOR_AMBIENT_MAX),
    ]
}

/// Calibrates TES4 `LIGH` `(fade, radius)` parameters generically for steady and flickering
/// lights. Negative/non-finite fade clamps cleanly to `0.0`.
pub fn tes4_light_params(fade: f32, radius: f32, flicker: bool) -> (f32, f32) {
    let f = if fade.is_finite() { fade.max(0.0) } else { 0.0 };
    let r = if radius.is_finite() { radius.max(0.0) } else { 0.0 };
    let r_scale = if flicker {
        TES4_FLAME_RADIUS_SCALE
    } else {
        TES4_LIGHT_RADIUS_SCALE
    };
    (f * TES4_LIGHT_FADE_SCALE, r * r_scale)
}

/// [design] Subtle local camera-facing fill light during TES4 dialogue so speaker faces
/// remain readable in dim dungeons/interiors without washing out brightly lit scenes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tes4DialogueFill {
    /// Fill light world position in game coordinates (`+Z` up).
    pub pos_game: [f32; 3],
    /// Fill light strength multiplier (`0.0..=1.0`, scaled by `light_unit()` at render time).
    pub strength: f32,
    /// Local falloff radius in game units.
    pub range: f32,
    /// Warm-neutral linear RGB tint.
    pub color: [f32; 3],
}

/// Converts a normalized TES4 dialogue portrait fill `strength` into Bevy `PointLight`
/// lumens using the exact `4 * PI^2 * brightness * light_unit()` scale used by
/// `nvforever::lights::lumens`, preventing close-range highlight blowout.
pub fn dialogue_portrait_fill_lumens(strength: f32) -> f32 {
    let s = if strength.is_finite() {
        strength.clamp(0.0, 0.35)
    } else {
        0.0
    };
    4.0 * std::f32::consts::PI
        * std::f32::consts::PI
        * s
        * nvf_assets::reflection_cube::light_unit()
}

/// Computes a gentle camera-side key/fill light for an active TES4 dialogue speaker.
/// Returns `None` when speaker/camera positions are invalid or coincide.
pub fn compute_dialogue_portrait_fill(
    speaker_face: [f32; 3],
    cam_eye: [f32; 3],
    in_interior: bool,
    ambient_lum: f32,
) -> Option<Tes4DialogueFill> {
    if !speaker_face.iter().all(|v| v.is_finite()) || !cam_eye.iter().all(|v| v.is_finite()) {
        return None;
    }
    let dx = cam_eye[0] - speaker_face[0];
    let dy = cam_eye[1] - speaker_face[1];
    let dz = cam_eye[2] - speaker_face[2];
    let dist = dx.hypot(dy).hypot(dz);
    if dist < 4.0 {
        return None;
    }
    let inv = 1.0 / dist;
    let offset = (dist * 0.50).clamp(24.0, 48.0);
    let pos_game = [
        speaker_face[0] + dx * inv * offset,
        speaker_face[1] + dy * inv * offset,
        speaker_face[2] + dz * inv * offset + 10.0,
    ];
    let lum = if ambient_lum.is_finite() {
        ambient_lum.clamp(0.0, 1.0)
    } else {
        0.1
    };
    // Soft portrait fill scaled to `lights::lumens`: gentle lift in dim interiors
    // (`~0.24..0.26`, ~9.5k-10.2k lumens) tapering cleanly in lit interiors/exteriors
    // (`~0.02..0.06`, ~0.8k-2.4k lumens) so faces stay legible with zero highlight clipping.
    let darkness = 1.0 - smoothstep(0.08, 0.32, lum);
    let base = if in_interior { 0.05 } else { 0.02 };
    let strength = (base + 0.21 * darkness).clamp(0.02, 0.26);
    Some(Tes4DialogueFill {
        pos_game,
        strength,
        range: 180.0,
        color: [1.0, 0.96, 0.90],
    })
}

/// Marker component for the live TES4 dialogue portrait fill `PointLight`.
#[derive(Component)]
pub struct OblivionDialoguePortraitFill;

/// Core ECS helper maintaining the single subtle local `PointLight` illuminating an active
/// TES4 dialogue speaker's face, updating its position as the speaker or camera moves and
/// despawning it immediately when dialogue ends or when not running TES4.
pub fn sync_dialogue_portrait_fill_with_state(
    commands: &mut Commands,
    active_face: Option<[f32; 3]>,
    cam_eye: Option<[f32; 3]>,
    in_interior: bool,
    ambient_lum: f32,
    is_oblivion: bool,
    existing: &mut Query<(Entity, &mut Transform, &mut PointLight), With<OblivionDialoguePortraitFill>>,
) {
    if !is_oblivion {
        for (e, _, _) in existing.iter() {
            commands.entity(e).despawn();
        }
        return;
    }

    let fill = active_face
        .zip(cam_eye)
        .and_then(|(face, eye)| compute_dialogue_portrait_fill(face, eye, in_interior, ambient_lum));

    let Some(fill) = fill else {
        for (e, _, _) in existing.iter() {
            commands.entity(e).despawn();
        }
        return;
    };

    // Match `nvforever::lights::lumens` (`4 * PI^2 * strength * light_unit()`) so close-range
    // portrait fill sits in the same physical unit scale as world `LIGH` point lights.
    let intensity = dialogue_portrait_fill_lumens(fill.strength);
    let pos = nvf_play::space::to_bevy(fill.pos_game);
    let color = Color::srgb(fill.color[0], fill.color[1], fill.color[2]);

    if let Some((_, mut tr, mut pl)) = existing.iter_mut().next() {
        tr.translation = pos;
        pl.color = color;
        pl.intensity = intensity;
        pl.range = fill.range;
    } else {
        commands.spawn((
            Name::new("OblivionDialoguePortraitFill"),
            OblivionDialoguePortraitFill,
            PointLight {
                color,
                intensity,
                range: fill.range,
                shadow_maps_enabled: false,
                ..default()
            },
            Transform::from_translation(pos),
        ));
    }
}

/// Maintains a single subtle local `PointLight` illuminating the active TES4 dialogue
/// speaker's face so portraits in dim dungeons/interiors stay readable, removing/zeroing
/// it immediately when dialogue closes. Strictly gated on `oblivion_game()`.
pub fn sync_oblivion_dialogue_portrait_fill(
    mut commands: Commands,
    zoom: Option<Res<nvf_play::dialogue_zoom::DialogueZoom>>,
    player: Option<Res<nvf_play::player::Player>>,
    location: Option<Res<nvf_play::Location>>,
    ambient: Option<Res<GlobalAmbientLight>>,
    mut existing: Query<(Entity, &mut Transform, &mut PointLight), With<OblivionDialoguePortraitFill>>,
) {
    let active_face = zoom
        .as_deref()
        .filter(|z| z.wanted())
        .and_then(|z| z.face_point());
    let cam_eye = zoom
        .as_deref()
        .and_then(|z| z.speaker_eye_pos())
        .or_else(|| player.as_deref().map(nvf_play::player::Player::eye));
    let in_interior = location.as_deref().is_some_and(|l| l.interior.is_some());
    let ambient_lum = ambient.as_deref().map_or(0.1, |a| {
        let lin = a.color.to_linear();
        0.2126 * lin.red + 0.7152 * lin.green + 0.0722 * lin.blue
    });

    sync_dialogue_portrait_fill_with_state(
        &mut commands,
        active_face,
        cam_eye,
        in_interior,
        ambient_lum,
        nvf_assets::data::oblivion_game(),
        &mut existing,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tes4_interior_ambient_reduces_lit_overshoot_and_gives_warm_bounce_in_dark_caves() {
        // Lit directional chapel (70,70,70)+(20,20,20): strictly below authored 70/255 (~0.275),
        // eliminating the prior 1.42x over-bright blowout (~0.366).
        let chapel = tes4_interior_ambient([70, 70, 70], [20, 20, 20]);
        assert!(chapel[0] > 0.20 && chapel[0] < 0.25, "chapel={chapel:?}");

        // Lit ambient-only interior (50,50,50): strictly below prior 0.325 blowout.
        let shop = tes4_interior_ambient([50, 50, 50], [0, 0, 0]);
        assert!(shop[0] > 0.16 && shop[0] < 0.19, "shop={shop:?}");

        // Cool dark shrine (18,19,22): avoids amplifying blue-green cast (prior was ~0.188).
        let shrine = tes4_interior_ambient([18, 19, 22], [0, 0, 0]);
        assert!(shrine[2] < 0.11, "shrine blue must stay restrained: {shrine:?}");
        assert!(shrine[2] - shrine[0] < 0.015, "shrine must not amplify cool cast: {shrine:?}");

        // Zero-ambient interior (0,0,0): gets subtle warm-neutral bounce (R >= G >= B > 0).
        let dark = tes4_interior_ambient([0, 0, 0], [0, 0, 0]);
        assert!(dark[0] > 0.02 && dark[0] < 0.04);
        assert!(dark[0] >= dark[1] && dark[1] >= dark[2]);

        // Warm vs cool XCLL overrides reflect immediately.
        let warm = tes4_interior_ambient([90, 50, 20], [0, 0, 0]);
        let cool = tes4_interior_ambient([20, 50, 90], [0, 0, 0]);
        assert!(warm[0] > warm[2]);
        assert!(cool[2] > cool[0]);

        // Upper clamp stays finite and bounded.
        assert_eq!(tes4_interior_ambient([255, 255, 255], [0, 0, 0]), [TES4_INTERIOR_AMBIENT_MAX; 3]);
    }

    #[test]
    fn tes4_light_params_calibrate_intensity_and_clamp_negatives() {
        let (fade, steady_r) = tes4_light_params(1.0, 300.0, false);
        assert!((fade - TES4_LIGHT_FADE_SCALE).abs() < 1e-5);
        assert!((steady_r - 300.0 * TES4_LIGHT_RADIUS_SCALE).abs() < 1e-4);
        let (_, flicker_r) = tes4_light_params(1.0, 200.0, true);
        assert!((flicker_r - 200.0 * TES4_FLAME_RADIUS_SCALE).abs() < 1e-4);
        assert_eq!(tes4_light_params(-1.0, -50.0, false), (0.0, 0.0));
    }

    #[test]
    fn dialogue_portrait_fill_lifts_dim_interiors_and_tapers_in_bright_exteriors() {
        let dim = compute_dialogue_portrait_fill([0.0, 0.0, 120.0], [0.0, 72.0, 120.0], true, 0.04)
            .expect("fill in dim interior");
        let bright = compute_dialogue_portrait_fill([0.0, 0.0, 120.0], [0.0, 72.0, 120.0], false, 0.60)
            .expect("fill in bright exterior");
        assert!(dim.strength > bright.strength * 3.0, "dim={dim:?} bright={bright:?}");
        // Positioned between speaker and camera, slightly above eye line.
        assert!(dim.pos_game[1] > 0.0 && dim.pos_game[1] < 72.0);
        assert!(dim.pos_game[2] > 120.0);
        // Coincident positions degrade cleanly to None.
        assert!(compute_dialogue_portrait_fill([0.0; 3], [0.0; 3], true, 0.05).is_none());

        // Lumen intensity matches `lights::lumens` (`4 * PI^2 * strength * light_unit()`)
        // and stays restrained well below close-range face clipping.
        let unit = nvf_assets::reflection_cube::light_unit();
        let expected_dim = 4.0 * std::f32::consts::PI * std::f32::consts::PI * dim.strength * unit;
        let dim_lumens = dialogue_portrait_fill_lumens(dim.strength);
        let bright_lumens = dialogue_portrait_fill_lumens(bright.strength);
        assert!((dim_lumens - expected_dim).abs() < 1e-2, "dim_lumens={dim_lumens} expected={expected_dim}");
        assert!(
            dim_lumens > 4_000.0 && dim_lumens < 12_000.0,
            "dim interior portrait fill must stay soft and non-clipping, got {dim_lumens} lm"
        );
        assert!(
            bright_lumens > 200.0 && bright_lumens < 3_000.0,
            "bright exterior portrait fill must stay subtle, got {bright_lumens} lm"
        );
        assert_eq!(dialogue_portrait_fill_lumens(f32::NAN), 0.0);
        assert_eq!(dialogue_portrait_fill_lumens(-1.0), 0.0);
    }
}
