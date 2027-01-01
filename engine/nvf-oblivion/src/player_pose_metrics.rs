//! Pure Oblivion player weapon-pose & RaceMenu skull geometry telemetry helpers.
//!
//! Kept inside `nvf-oblivion` so `engine/nvforever/src/player_body.rs` holds only thin
//! Oblivion-gated delegation calls and all unit tests execute directly under
//! `cargo test -p nvf-oblivion`.

use bevy::math::{Affine3A, Mat4, Quat, Vec3, Vec4};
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

/// Skinning buffers & rig-relative joint matrices (`rig_inv * joint_global * inv_bindpose`)
/// for evaluating a `SkinnedMesh`'s posed vertices in the same common rig frame as rigid
/// bone-parented parts (`D02_RACEMENU_KHAJIIT_HAIR_CLEARANCE`).
#[derive(Clone, Copy, Debug)]
pub struct SkinFrameData<'a> {
    pub joint_indices: &'a [[u16; 4]],
    pub joint_weights: &'a [[f32; 4]],
    pub skin_mats: &'a [Mat4],
}

/// Candidate `HeadPartKind::Skull` mesh for RaceMenu head geometry telemetry.
#[derive(Clone, Copy, Debug)]
pub struct SkullMeshCandidate<'a> {
    pub label: &'a str,
    pub local_verts: &'a [[f32; 3]],
    pub rel: Option<Affine3A>,
    pub skin: Option<SkinFrameData<'a>>,
}

/// Convert a weapon holder's Bevy-space `world_rot` back into native game space
/// (`+Z` up, `+Y` forward) and compute `(aim_axis, upright_dot, forward_dot)`.
///
/// - For bows (`is_bow == true`), local `+X` is the aim axis and local `+Y` is the limb
///   span (`upright_dot = limbs_up.dot(Vec3::Z)`, `forward_dot = aim.dot(look)`).
/// - For melee weapons (`is_bow == false`), local `+Y` is the blade/haft tip axis
///   (`upright_dot = tip.dot(Vec3::Z)`, `forward_dot = tip.dot(look)`): an upright ready
///   1H sword/dagger has `upright_dot ≈ +0.97`, whereas an upside-down grip has `< 0.0`.
pub fn compute_weapon_pose_axes(world_rot: Quat, look_dir: Vec3, is_bow: bool) -> (Vec3, f32, f32) {
    // `WorldRoot` applies `game_to_bevy()` (`Rx(-90 deg)`), so rotate back
    // into native game space (`+Z` up) before measuring bow or melee weapon axes.
    let game_rot = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2) * world_rot;
    let look = look_dir.normalize_or(Vec3::Y);
    if is_bow {
        let aim = (game_rot * Vec3::X).normalize_or(Vec3::Y);
        let limbs_up = (game_rot * Vec3::Y).normalize_or(Vec3::Z);
        (aim, limbs_up.dot(Vec3::Z), aim.dot(look))
    } else {
        let tip = (game_rot * Vec3::Y).normalize_or(Vec3::Y);
        (tip, tip.dot(Vec3::Z), tip.dot(look))
    }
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

/// Transforms mesh vertices into the common actor-rig coordinate frame, evaluating exact
/// linear-blend skinning when `skin` is provided (for `SkinnedMesh` head/hair parts whose
/// entity sits at `Bip01` with `Transform::IDENTITY`), or applying `rigid_rel` for rigid
/// bone-parented parts (`D02_RACEMENU_KHAJIIT_HAIR_CLEARANCE`).
pub fn align_mesh_positions_to_common_frame(
    pts: &[[f32; 3]],
    rigid_rel: Option<Affine3A>,
    skin: Option<&SkinFrameData<'_>>,
) -> Vec<[f32; 3]> {
    if let Some(s) = skin {
        if s.joint_indices.len() == pts.len()
            && s.joint_weights.len() == pts.len()
            && !s.skin_mats.is_empty()
        {
            return pts
                .iter()
                .enumerate()
                .map(|(i, &p)| {
                    let v = Vec4::new(p[0], p[1], p[2], 1.0);
                    let idxs = s.joint_indices[i];
                    let wts = s.joint_weights[i];
                    let mut acc = Vec3::ZERO;
                    let mut wsum = 0.0_f32;
                    for k in 0..4 {
                        let w = wts[k];
                        if w > 0.0 {
                            if let Some(m) = s.skin_mats.get(usize::from(idxs[k])) {
                                let tp = *m * v;
                                acc += Vec3::new(tp.x, tp.y, tp.z) * w;
                                wsum += w;
                            }
                        }
                    }
                    if wsum > 1e-6 {
                        (acc / wsum).to_array()
                    } else if let Some(aff) = rigid_rel {
                        aff.transform_point3(Vec3::from_array(p)).to_array()
                    } else {
                        p
                    }
                })
                .collect();
        }
    }
    transform_mesh_positions(pts, rigid_rel)
}

/// Extracts primary skull geometry from `HeadPartKind::Skull` mesh candidates:
/// - `local_verts`: deterministic, animation-invariant local `cpu_mesh` vertices of the
///   single largest-vertex-count skull mesh (used for AABB ratios, `head_vertex_hash`,
///   and FaceGen `slider_vertex_rms_delta` so unaligned secondary skull parts never
///   inflate `dz/dx` and live idle rig animation never perturbs preview-vs-commit hashes).
/// - `aligned_verts`: that same primary skull transformed into the common rig frame
///   (applying exact skinning when skinned, or `rel` when rigid) for spatial hair-to-skull
///   clearance comparison.
pub fn select_primary_skull_metrics<'a>(
    candidates: &[SkullMeshCandidate<'a>],
) -> (&'a str, Vec<[f32; 3]>, Vec<[f32; 3]>) {
    let Some(primary) = candidates.iter().max_by_key(|c| c.local_verts.len()) else {
        return ("", Vec::new(), Vec::new());
    };
    let local_verts = primary.local_verts.to_vec();
    let aligned_verts = align_mesh_positions_to_common_frame(
        primary.local_verts,
        primary.rel,
        primary.skin.as_ref(),
    );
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
                skin: None,
            },
            SkullMeshCandidate {
                label: "HeadPrimary",
                local_verts: &primary_skull,
                rel: Some(idle_frame_a),
                skin: None,
            },
        ]);
        let (label_b, local_b, aligned_b) = select_primary_skull_metrics(&[
            SkullMeshCandidate {
                label: "EyeLeft",
                local_verts: &secondary_eye,
                rel: Some(Affine3A::IDENTITY),
                skin: None,
            },
            SkullMeshCandidate {
                label: "HeadPrimary",
                local_verts: &primary_skull,
                rel: Some(idle_frame_b),
                skin: None,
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
            skin: None,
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

    #[test]
    fn w9_hair_to_skull_common_frame_alignment_positive_and_negative_controls() {
        // Skinned skull authored around local origin, spawned under Bip01 with Transform::IDENTITY,
        // whose Bip01 Head skinning matrix places it at z = 118 in common rig space.
        let skull_local = vec![
            [-5.0_f32, -6.0, -7.0],
            [5.0, 6.0, 7.0],
            [0.0, 6.0, 0.0],
            [0.0, -6.0, 0.0],
            [-5.0, 0.0, 0.0],
            [5.0, 0.0, 0.0],
        ];
        let joint_indices = vec![[0_u16, 0, 0, 0]; skull_local.len()];
        let joint_weights = vec![[1.0_f32, 0.0, 0.0, 0.0]; skull_local.len()];
        let head_bone_rig_mat = Mat4::from_translation(Vec3::new(0.0, 0.0, 118.0));
        let skin_mats = [head_bone_rig_mat];

        // Rigid hair mesh attached to Bip01 Head (z = 118) sitting cleanly on the outer scalp.
        let hair_local = vec![
            [-5.8_f32, -6.6, 1.0],
            [5.8, 6.6, 8.2],
            [0.0, -6.8, 4.0],
            [0.0, 0.0, 8.5],
        ];
        let hair_rigid_rel = Some(Affine3A::from_translation(Vec3::new(0.0, 0.0, 118.0)));
        let hair_aligned = align_mesh_positions_to_common_frame(&hair_local, hair_rigid_rel, None);

        // Regression check: without skinning alignment (using entity rigid_rel = IDENTITY),
        // skull stays at z = 0 while hair is at z = 118 -> hair_attach_offset_valid == false.
        let (_, _, unaligned_skull) = select_primary_skull_metrics(&[SkullMeshCandidate {
            label: "HeadSkinned",
            local_verts: &skull_local,
            rel: Some(Affine3A::IDENTITY),
            skin: None,
        }]);
        let (_, unaligned_valid) =
            crate::oblivion_telemetry::compute_hair_skull_penetration(&unaligned_skull, &hair_aligned);
        assert!(!unaligned_valid, "unaligned skinned skull vs rigid hair must fail offset check");

        // Positive control: with common-frame skinning alignment, both skull and hair live at z = 118.
        let (_, _, aligned_skull) = select_primary_skull_metrics(&[SkullMeshCandidate {
            label: "HeadSkinned",
            local_verts: &skull_local,
            rel: Some(Affine3A::IDENTITY),
            skin: Some(SkinFrameData {
                joint_indices: &joint_indices,
                joint_weights: &joint_weights,
                skin_mats: &skin_mats,
            }),
        }]);
        let (pen, valid) =
            crate::oblivion_telemetry::compute_hair_skull_penetration(&aligned_skull, &hair_aligned);
        assert!(valid, "common-frame attached hair must report hair_attach_offset_valid == true");
        assert!(pen <= 0.05, "properly attached outer hair must have low penetration, got {pen}");

        // Negative control: detached/far-away hair in the same common frame must fail validity.
        let detached_rel = Some(Affine3A::from_translation(Vec3::new(0.0, 0.0, 260.0)));
        let detached_hair = align_mesh_positions_to_common_frame(&hair_local, detached_rel, None);
        let (_, detached_valid) =
            crate::oblivion_telemetry::compute_hair_skull_penetration(&aligned_skull, &detached_hair);
        assert!(
            !detached_valid,
            "detached/far-away hair must still report hair_attach_offset_valid == false"
        );
    }

    #[test]
    fn w9_melee_weapon_pose_axes_upright_positive_and_upside_down_negative_control() {
        let look_dir = Vec3::Y;

        // Positive control: upright 1H sword/dagger (blade +Y tilted +77 deg up toward +Z,
        // so upright_dot = sin(77 deg) ~= +0.974 >= 0.85 and forward_dot = cos(77 deg) ~= +0.225).
        let upright_game_rot = Quat::from_rotation_x(77.0_f32.to_radians());
        let upright_world_rot =
            Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2) * upright_game_rot;
        let (tip_up, upright_dot, forward_dot) =
            compute_weapon_pose_axes(upright_world_rot, look_dir, false);
        assert!(
            upright_dot >= 0.95,
            "upright ready blade must report upright_dot ~+0.97, got {upright_dot} (tip={tip_up:?})"
        );
        assert!(
            (forward_dot - 77.0_f32.to_radians().cos()).abs() < 1e-4,
            "forward_dot must equal honest cosine against horizontal look_dir, got {forward_dot}"
        );

        // Negative control: upside-down B19 grip bug (blade +Y pointing downward along -Z).
        let inverted_game_rot = Quat::from_rotation_x(-80.0_f32.to_radians());
        let inverted_world_rot =
            Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2) * inverted_game_rot;
        let (_, inverted_upright_dot, _) =
            compute_weapon_pose_axes(inverted_world_rot, look_dir, false);
        assert!(
            inverted_upright_dot < -0.85,
            "upside-down blade must fail upright check (< 0), got {inverted_upright_dot}"
        );

        // Bow positive control: limbs upright (+Z) and aim axis forward (+Y).
        let bow_game_rot = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2)
            * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
        let bow_world_rot = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2) * bow_game_rot;
        let (_, bow_upright, bow_fwd) = compute_weapon_pose_axes(bow_world_rot, look_dir, true);
        assert!((bow_upright - 1.0).abs() < 1e-4, "bow limbs upright expected 1.0, got {bow_upright}");
        assert!((bow_fwd - 1.0).abs() < 1e-4, "bow aim forward expected 1.0, got {bow_fwd}");
    }
}
