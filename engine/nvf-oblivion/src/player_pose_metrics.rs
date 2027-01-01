//! Pure Oblivion player weapon-pose & RaceMenu skull geometry telemetry helpers.
//!
//! Kept inside `nvf-oblivion` so `engine/nvforever/src/player_body.rs` holds only thin
//! Oblivion-gated delegation calls and all unit tests execute directly under
//! `cargo test -p nvf-oblivion`.

use bevy::math::{Affine3A, Vec3};
use bevy::prelude::Entity;

/// Candidate weapon mesh child for live 1P/3P weapon pose orientation measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeaponPoseCandidate {
    pub entity: Entity,
    pub on_bone: bool,
    pub scabbard: bool,
    pub never: bool,
    pub shown: Option<bool>,
}

/// Candidate `HeadPartKind::Skull` mesh for RaceMenu head geometry telemetry.
#[derive(Clone, Copy, Debug)]
pub struct SkullMeshCandidate<'a> {
    pub label: &'a str,
    pub local_verts: &'a [[f32; 3]],
    pub rel: Option<Affine3A>,
}

/// Selects the primary **visible** weapon mesh child entity (first non-scabbard,
/// non-bone-attached, non-`never` shape with `shown != Some(false)`) for live pose
/// orientation measurement, falling back cleanly to `holder` when no visible weapon
/// mesh child is present.
pub fn select_primary_weapon_pose_entity(
    holder: Entity,
    candidates: &[WeaponPoseCandidate],
) -> Entity {
    candidates
        .iter()
        .find(|p| !p.on_bone && !p.scabbard && !p.never && p.shown != Some(false))
        .map_or(holder, |p| p.entity)
}

/// Transforms local mesh vertex positions into a common rig-space frame when a relative
/// affine transform is available (aligning rigidly attached hair/head parts with skinned parts).
pub fn transform_mesh_positions(pts: &[[f32; 3]], rel: Option<Affine3A>) -> Vec<[f32; 3]> {
    match rel {
        Some(aff) => pts
            .iter()
            .map(|&p| aff.transform_point3(Vec3::from_array(p)).to_array())
            .collect(),
        None => pts.to_vec(),
    }
}

/// Extracts primary skull geometry from `HeadPartKind::Skull` mesh candidates:
/// - `local_verts`: deterministic, animation-invariant local `cpu_mesh` vertices of the
///   single largest-vertex-count skull mesh (used for AABB ratios, `head_vertex_hash`,
///   and FaceGen `slider_vertex_rms_delta` so unaligned secondary skull parts never
///   inflate `dz/dx` and live idle rig animation never perturbs preview-vs-commit hashes).
/// - `aligned_verts`: that same primary skull transformed by its rig-relative affine
///   (used strictly for spatial hair-to-skull clearance in common rig space).
pub fn select_primary_skull_metrics<'a>(
    candidates: &[SkullMeshCandidate<'a>],
) -> (&'a str, Vec<[f32; 3]>, Vec<[f32; 3]>) {
    let Some(primary) = candidates.iter().max_by_key(|c| c.local_verts.len()) else {
        return ("", Vec::new(), Vec::new());
    };
    let local_verts = primary.local_verts.to_vec();
    let aligned_verts = transform_mesh_positions(primary.local_verts, primary.rel);
    (primary.label, local_verts, aligned_verts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::math::Quat;

    #[test]
    fn w8_racemenu_primary_skull_avoids_mixed_frame_aabb_inflation_and_is_animation_invariant() {
        // Primary skull mesh in local head space (~10x12x14 -> hw = 1.4, dw = 1.2).
        let primary_skull = vec![
            [-5.0_f32, -6.0, 0.0],
            [5.0, 6.0, 14.0],
            [0.0, 6.0, 7.0],
            [0.0, -6.0, 7.0],
            [-5.0, 0.0, 7.0],
            [5.0, 0.0, 7.0],
        ];
        // Secondary skull part (e.g. eye/mouth mesh) sitting in rig bind-pose space (z ~= 118).
        let secondary_eye = vec![[-1.5_f32, 4.0, 118.0], [1.5, 5.0, 120.0]];

        // Frame A (preview) vs Frame B (commit): idle breathing/head-sway changes rig-relative transform.
        let idle_frame_a = Affine3A::from_rotation_translation(
            Quat::from_rotation_x(0.03),
            Vec3::new(0.0, 0.1, 114.0),
        );
        let idle_frame_b = Affine3A::from_rotation_translation(
            Quat::from_rotation_x(-0.04) * Quat::from_rotation_z(0.02),
            Vec3::new(0.05, -0.08, 114.4),
        );

        let (label_a, local_a, aligned_a) = select_primary_skull_metrics(&[
            SkullMeshCandidate {
                label: "EyeLeft",
                local_verts: &secondary_eye,
                rel: Some(Affine3A::IDENTITY),
            },
            SkullMeshCandidate {
                label: "HeadPrimary",
                local_verts: &primary_skull,
                rel: Some(idle_frame_a),
            },
        ]);
        let (label_b, local_b, aligned_b) = select_primary_skull_metrics(&[
            SkullMeshCandidate {
                label: "EyeLeft",
                local_verts: &secondary_eye,
                rel: Some(Affine3A::IDENTITY),
            },
            SkullMeshCandidate {
                label: "HeadPrimary",
                local_verts: &primary_skull,
                rel: Some(idle_frame_b),
            },
        ]);
        assert_eq!(label_a, "HeadPrimary");
        assert_eq!(label_b, "HeadPrimary");

        // (a) Mixed-frame skull meshes must NOT inflate height/width ratio (14/10 = 1.4, not ~12.0!).
        let (hw, dw) = crate::oblivion_telemetry::compute_head_aabb_ratios(&local_a);
        assert!((hw - 1.4).abs() < 1e-4, "expected primary skull hw=1.4, got {hw}");
        assert!((dw - 1.2).abs() < 1e-4, "expected primary skull dw=1.2, got {dw}");

        // (b) Animation transform changes between preview and commit keep head_vertex_hash identical
        //     and slider_vertex_rms_delta == 0.0, while aligned_verts still tracks the live rig pose.
        let hash_a = crate::oblivion_telemetry::hash_vertices_fnv1a(&local_a);
        let hash_b = crate::oblivion_telemetry::hash_vertices_fnv1a(&local_b);
        assert_eq!(hash_a, hash_b, "animation-only transform delta must not change head_vertex_hash");
        assert_eq!(
            crate::oblivion_telemetry::compute_vertex_rms_delta(&local_a, &local_b),
            0.0
        );
        assert_ne!(
            aligned_a, aligned_b,
            "rig-aligned skull vertices should still reflect live pose for hair clearance"
        );

        // Actual FaceGen deformation MUST change head_vertex_hash and produce positive RMS delta.
        let mut deformed_skull = primary_skull.clone();
        deformed_skull[2][1] += 1.5;
        let (_, local_deformed, _) = select_primary_skull_metrics(&[SkullMeshCandidate {
            label: "HeadPrimary",
            local_verts: &deformed_skull,
            rel: Some(idle_frame_b),
        }]);
        let hash_deformed = crate::oblivion_telemetry::hash_vertices_fnv1a(&local_deformed);
        assert_ne!(hash_a, hash_deformed, "FaceGen vertex deformation must change head_vertex_hash");
        assert!(
            crate::oblivion_telemetry::compute_vertex_rms_delta(&local_a, &local_deformed) > 0.1
        );
    }

    #[test]
    fn w8_weapon_pose_selects_primary_visible_weapon_child_over_scabbard_and_holder() {
        let holder = Entity::from_bits(1);
        let scabbard = Entity::from_bits(2);
        let backpack = Entity::from_bits(3);
        let hidden_blade = Entity::from_bits(4);
        let blade = Entity::from_bits(5);
        let parts = [
            WeaponPoseCandidate {
                entity: scabbard,
                on_bone: false,
                scabbard: true,
                never: false,
                shown: Some(true),
            },
            WeaponPoseCandidate {
                entity: backpack,
                on_bone: true,
                scabbard: false,
                never: false,
                shown: Some(true),
            },
            WeaponPoseCandidate {
                entity: hidden_blade,
                on_bone: false,
                scabbard: false,
                never: false,
                shown: Some(false),
            },
            WeaponPoseCandidate {
                entity: blade,
                on_bone: false,
                scabbard: false,
                never: false,
                shown: Some(true),
            },
        ];
        assert_eq!(select_primary_weapon_pose_entity(holder, &parts), blade);
        assert_eq!(select_primary_weapon_pose_entity(holder, &[]), holder);
    }

    #[test]
    fn w8_weapon_pose_all_hidden_falls_back_to_holder() {
        let holder = Entity::from_bits(10);
        let hidden_a = Entity::from_bits(11);
        let scabbard = Entity::from_bits(12);
        let on_bone = Entity::from_bits(13);
        let never_shown = Entity::from_bits(14);
        let parts = [
            WeaponPoseCandidate {
                entity: hidden_a,
                on_bone: false,
                scabbard: false,
                never: false,
                shown: Some(false),
            },
            WeaponPoseCandidate {
                entity: scabbard,
                on_bone: false,
                scabbard: true,
                never: false,
                shown: Some(true),
            },
            WeaponPoseCandidate {
                entity: on_bone,
                on_bone: true,
                scabbard: false,
                never: false,
                shown: Some(true),
            },
            WeaponPoseCandidate {
                entity: never_shown,
                on_bone: false,
                scabbard: false,
                never: true,
                shown: Some(true),
            },
        ];
        assert_eq!(
            select_primary_weapon_pose_entity(holder, &parts),
            holder,
            "when all weapon mesh children are hidden/scabbard/on_bone/never, must fall back to holder"
        );
    }
}
