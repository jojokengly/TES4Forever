//! Carryable TES4 lights use the rig's animated left palm, in game space.
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_assets::{anim_blend::Animator, anim_play::Clip};

#[derive(Debug, Clone, PartialEq)]
pub struct HeldLight {
    pub id: FormId,
    pub path: String,
    pub radius: f32,
    pub rgb: [u8; 3],
    pub flags: u32,
}
pub fn equipped(world: &fnv_sim::World<'_>) -> Option<FormId> {
    let inv = world.peek(FormId::PLAYER_REF)?.inventory.as_ref()?;
    inv.equipped_iter().find(|&id| {
        inv.count(id) > 0
            && world
                .resolve_item(id)
                .is_some_and(|item| item.kind == fnv_sim::forms::ItemKind::Light)
    })
}

pub fn resolve(lo: &fnv_esm::LoadOrder, schema: &fnv_esm::Schema, id: FormId) -> Option<HeldLight> {
    let light = fnv_world::lighting::light_data(lo, schema, id.0)?;
    // LIGH DATA Can Carry
    if light.flags & 2 == 0 {
        return None;
    }
    let model = fnv_world::placed::base_object(lo, schema, id.0)?.model?;
    Some(HeldLight {
        id,
        path: model,
        radius: light.radius,
        rgb: light.color,
        flags: light.flags,
    })
}

pub fn free_hand(
    drawn: bool,
    combat: Option<&crate::oblivion_combat::OblivionCombatState>,
) -> bool {
    use fnv_combat::oblivion::OblivionWeaponKind::*;
    !combat.is_some_and(|c| {
        c.shield_is_active_for_combat()
            || (drawn && matches!(c.active_weapon_kind(), Bow | Blade2H | Blunt2H | Staff))
    })
}

pub fn clip_path(first: bool, one_hand: bool) -> &'static str {
    match (first, one_hand) {
        (true, true) => r"meshes\characters\_1stperson\onehandtorchidle.kf",
        (false, true) => r"meshes\characters\_male\onehandtorchidle.kf",
        (true, false) => r"meshes\characters\_1stperson\torchidle.kf",
        (false, false) => r"meshes\characters\_male\torchidle.kf",
    }
}

/// Default 4:3 horizontal FOV (degrees) of Oblivion's first-person arms camera
/// (`Oblivion_default.ini` `[Display] fDefault1stPersonFOV=55`, matching
/// `player_body::FIRST_PERSON_FOV`).
pub const TORCH_1P_FRUSTUM_FOV_H_4_3_DEG: f32 = 55.0;

/// Converts a 4:3 horizontal FOV (degrees) into vertical FOV (degrees),
/// matching `nvf_play::free_cam::vertical_fov`.
pub fn vertical_fov_from_4_3_horizontal_deg(hfov_4_3_deg: f32) -> f32 {
    2.0 * ((hfov_4_3_deg.to_radians() * 0.5).tan() * 0.75)
        .atan()
        .to_degrees()
}

/// Real vertical FOV (degrees) of the first-person Oblivion arms camera
/// (`2 * atan(tan(55° / 2) * 3/4) ≈ 42.6539°`, `tan(21.327°) ≈ 0.3904`).
pub const TORCH_1P_FRUSTUM_FOV_Y_DEG: f32 = 42.653862;

/// Standard 16:9 viewport aspect ratio for 1P torch framing checks.
pub const TORCH_1P_ASPECT: f32 = 16.0 / 9.0;

/// Returns `true` when a camera-relative game-space point (`+X` right, `+Y` forward,
/// `+Z` up) projects cleanly inside the lower-left quadrant of a perspective frustum
/// with vertical FOV `fov_y_deg` and width/height ratio `aspect`.
pub fn is_in_1p_lower_left_frustum(cam_rel: Vec3, fov_y_deg: f32, aspect: f32) -> bool {
    if cam_rel.y < 12.0 {
        return false;
    }
    let tan_half_y = (fov_y_deg.to_radians() * 0.5).tan();
    let tan_half_x = tan_half_y * aspect.max(0.5);
    let nx = cam_rel.x / cam_rel.y;
    let nz = cam_rel.z / cam_rel.y;
    nx < 0.0 && nx > -tan_half_x && nz < 0.0 && nz > -tan_half_y
}

/// Ensures that on first-person rigs (those carrying a `Camera1st` or `Camera01` bone),
/// the posed `Torch` socket projects cleanly inside the lower-left real 42.6° vertical
/// 1P arms frustum (`fDefault1stPersonFOV = 55°` at 4:3, `148-ref_39`). Adjusts
/// `a.locals[shoulder].translation` in its parent's frame so the entire left arm, hand,
/// and attached torch move together as a single connected limb.
///
/// Third-person rigs lack `Camera1st`/`Camera01` and are left untouched.
pub fn frame_1p_torch_socket_in_frustum(
    a: &mut Animator,
    shoulder: usize,
    socket: usize,
) -> bool {
    let Some(&cam_idx) = a
        .skel
        .by_name
        .get("Camera1st")
        .or_else(|| a.skel.by_name.get("Camera01"))
    else {
        return false;
    };
    let cam_pos = Vec3::from(a.model_space(cam_idx).translation);
    let torch_pos = Vec3::from(a.model_space(socket).translation);
    let rel = torch_pos - cam_pos;

    // Comfortable lower-left 1P hold window well inside the real 42.6° vertical (16:9)
    // arms frustum (`tan_half_y ≈ 0.390`, `tan_half_x ≈ 0.693`) so both the torch grip
    // and its rising flame billboard are clearly visible without encroaching on the
    // center crosshair or near clip plane.
    let target_y = rel.y.clamp(22.0, 32.0);
    let target_x = rel.x.clamp(-0.42 * target_y, -0.22 * target_y);
    let target_z = rel.z.clamp(-0.28 * target_y, -0.10 * target_y);
    let desired = Vec3::new(target_x, target_y, target_z);
    let delta_model = desired - rel;
    if delta_model.length_squared() <= 1e-6 {
        return false;
    }

    let delta_local = match a.skel.parents[shoulder] {
        Some(parent) => a.model_space(parent).inverse().transform_vector3(delta_model),
        None => delta_model,
    };
    a.locals[shoulder].translation += delta_local;
    true
}

/// The hold clips are full-body idles. Only copy tracks descending
/// from the left clavicle, preserving locomotion, aim and the main hand.
pub fn pose(a: &mut Animator, clip: &Clip, seconds: f32) -> Option<Entity> {
    let bones = &a.skel.by_name;
    let shoulder = *bones.get("Bip01 L Clavicle")?;
    let hand = *bones.get("Bip01 L Hand")?;
    let socket = *bones.get("Torch")?;
    let below = |mut i: usize, parent: usize| {
        for _ in 0..a.skel.parents.len() {
            if i == parent {
                return true;
            }
            let Some(next) = a.skel.parents[i] else { break };
            i = next;
        }
        false
    };
    if !below(socket, hand) || !below(hand, shoulder) {
        return None;
    }
    let time = clip.start + seconds.rem_euclid(clip.length().max(0.001));
    for (name, track) in &clip.tracks {
        let Some(&i) = bones.get(name) else { continue };
        if !below(i, shoulder) {
            continue;
        }
        if let Some([w, x, y, z]) = track.rotation_at(time) {
            a.locals[i].rotation = Quat::from_xyzw(x, y, z, w);
        }
        if let Some(pos) = track.translation.sample(time) {
            a.locals[i].translation = pos.into();
        }
    }
    let _ = frame_1p_torch_socket_in_frustum(a, shoulder, socket);
    a.nodes.get(socket).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;

    fn make_torch_clip(shoulder_pos: [f32; 3], hand_pos: [f32; 3]) -> Clip {
        let mk = |p: [f32; 3]| {
            Arc::new(fnv_nif::anim::TransformTrack {
                translation: fnv_nif::anim::Channel::Static(Some(p)),
                rotation: fnv_nif::anim::Channel::Static(None),
                scale: fnv_nif::anim::Channel::Static(None),
                euler: None,
                per_cycle: None,
            })
        };
        Clip {
            name: "TorchIdle".to_string(),
            start: 0.0,
            stop: 1.0,
            frequency: 1.0,
            cycle_type: 0,
            tracks: vec![
                ("Bip01 L Clavicle".to_string(), mk(shoulder_pos)),
                ("Bip01 L Hand".to_string(), mk(hand_pos)),
            ],
            priorities: vec![0, 0],
            skipped: 0,
            accum_root: None,
            text_keys: Vec::new(),
            visibility: Vec::new(),
            emitters: Vec::new(),
            materials: Vec::new(),
            free: Vec::new(),
            free_visibility: Vec::new(),
            lights: Vec::new(),
            head_track: None,
        }
    }

    #[test]
    fn w9_1p_torch_pose_projects_socket_inside_75deg_frustum() {
        // Synthetic 1P skeleton where Spine2 + torchidle.kf clavicle tracks push the Torch
        // socket far outside the left edge of the 75 deg 1P frustum (x = -42, y = 14 -> x/y = -3.0).
        let names = vec![
            Some("Bip01 Spine2".to_string()),
            Some("Camera1st".to_string()),
            Some("Bip01 L Clavicle".to_string()),
            Some("Bip01 L Hand".to_string()),
            Some("Torch".to_string()),
        ];
        let by_name: HashMap<String, usize> = names
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n.clone().map(|s| (s, i)))
            .collect();
        let skel = Arc::new(nvf_assets::actor::PreparedSkeleton {
            names,
            parents: vec![None, Some(0), Some(0), Some(2), Some(3)],
            locals: vec![
                Transform::from_translation(Vec3::new(0.0, 0.0, 100.0)),
                Transform::from_translation(Vec3::new(0.0, 0.0, 18.0)),
                Transform::from_translation(Vec3::new(-10.0, 0.0, 0.0)),
                Transform::from_translation(Vec3::new(-10.0, 10.0, -5.0)),
                Transform::from_translation(Vec3::new(0.0, 4.0, 0.0)),
            ],
            by_name,
            bind_world: Vec::new(),
            bbx_half_width: None,
        });
        let nodes = vec![
            Entity::from_bits(10),
            Entity::from_bits(11),
            Entity::from_bits(12),
            Entity::from_bits(13),
            Entity::from_bits(14),
        ];
        let clip = make_torch_clip([-28.0, 4.0, -10.0], [-14.0, 6.0, -18.0]);
        let mut anim = Animator::new(skel, nodes, None);

        let socket = pose(&mut anim, &clip, 0.2).expect("1P torch socket entity");
        assert_eq!(socket, Entity::from_bits(14));

        let cam_pos = Vec3::from(anim.model_space(1).translation);
        let torch_pos = Vec3::from(anim.model_space(4).translation);
        let cam_rel = torch_pos - cam_pos;
        assert!(
            is_in_1p_lower_left_frustum(cam_rel, TORCH_1P_FRUSTUM_FOV_Y_DEG, TORCH_1P_ASPECT),
            "1P Torch socket must project inside 75 deg lower-left frustum, got cam_rel={cam_rel:?}"
        );
    }

    #[test]
    fn w9_3p_torch_pose_leaves_non_1p_skeleton_unclamped() {
        let names = vec![
            Some("Bip01 Spine2".to_string()),
            Some("Bip01 L Clavicle".to_string()),
            Some("Bip01 L Hand".to_string()),
            Some("Torch".to_string()),
        ];
        let by_name: HashMap<String, usize> = names
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n.clone().map(|s| (s, i)))
            .collect();
        let skel = Arc::new(nvf_assets::actor::PreparedSkeleton {
            names,
            parents: vec![None, Some(0), Some(1), Some(2)],
            locals: vec![
                Transform::IDENTITY,
                Transform::IDENTITY,
                Transform::IDENTITY,
                Transform::from_translation(Vec3::new(0.0, 4.0, 0.0)),
            ],
            by_name,
            bind_world: Vec::new(),
            bbx_half_width: None,
        });
        let nodes = vec![
            Entity::from_bits(20),
            Entity::from_bits(21),
            Entity::from_bits(22),
            Entity::from_bits(23),
        ];
        let clip = make_torch_clip([-28.0, 4.0, -10.0], [-14.0, 6.0, -18.0]);
        let mut anim = Animator::new(skel, nodes, None);

        let socket = pose(&mut anim, &clip, 0.2).expect("3P torch socket entity");
        assert_eq!(socket, Entity::from_bits(23));
        assert_eq!(anim.locals[1].translation, Vec3::new(-28.0, 4.0, -10.0));
    }

    #[test]
    fn w10_1p_torch_frustum_uses_real_55deg_4_3_vertical_fov() {
        let computed_vfov = vertical_fov_from_4_3_horizontal_deg(TORCH_1P_FRUSTUM_FOV_H_4_3_DEG);
        assert!(
            (TORCH_1P_FRUSTUM_FOV_Y_DEG - computed_vfov).abs() < 0.01,
            "TORCH_1P_FRUSTUM_FOV_Y_DEG ({TORCH_1P_FRUSTUM_FOV_Y_DEG}) must match 55 deg 4:3 vertical FOV ({computed_vfov})"
        );

        // Negative control: Wave 9 clamped rel.z / rel.y to -0.46, which lies strictly below
        // the real 42.6 deg 1P arms frustum (tan(21.3 deg) ≈ 0.390) and MUST be rejected.
        let wave9_offscreen = Vec3::new(-12.4, 20.0, -9.2);
        assert!(
            !is_in_1p_lower_left_frustum(
                wave9_offscreen,
                TORCH_1P_FRUSTUM_FOV_Y_DEG,
                TORCH_1P_ASPECT,
            ),
            "Wave 9 nz = -0.46 socket must be rejected as off-screen under real 42.6 deg vFOV"
        );

        // Positive control: posed 1P skeleton lands comfortably inside the real 42.6 deg
        // lower-left frustum with nx in [-0.42, -0.22] and nz in [-0.28, -0.10].
        let names = vec![
            Some("Bip01 Spine2".to_string()),
            Some("Camera1st".to_string()),
            Some("Bip01 L Clavicle".to_string()),
            Some("Bip01 L Hand".to_string()),
            Some("Torch".to_string()),
        ];
        let by_name: HashMap<String, usize> = names
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n.clone().map(|s| (s, i)))
            .collect();
        let skel_1p = Arc::new(nvf_assets::actor::PreparedSkeleton {
            names,
            parents: vec![None, Some(0), Some(0), Some(2), Some(3)],
            locals: vec![
                Transform::from_translation(Vec3::new(0.0, 0.0, 100.0)),
                Transform::from_translation(Vec3::new(0.0, 0.0, 18.0)),
                Transform::from_translation(Vec3::new(-10.0, 0.0, 0.0)),
                Transform::from_translation(Vec3::new(-10.0, 10.0, -5.0)),
                Transform::from_translation(Vec3::new(0.0, 4.0, 0.0)),
            ],
            by_name,
            bind_world: Vec::new(),
            bbx_half_width: None,
        });
        let nodes_1p = vec![
            Entity::from_bits(30),
            Entity::from_bits(31),
            Entity::from_bits(32),
            Entity::from_bits(33),
            Entity::from_bits(34),
        ];
        let clip = make_torch_clip([-28.0, 4.0, -10.0], [-14.0, 6.0, -18.0]);
        let mut anim_1p = Animator::new(skel_1p, nodes_1p, None);
        assert_eq!(pose(&mut anim_1p, &clip, 0.2), Some(Entity::from_bits(34)));

        let cam_pos = Vec3::from(anim_1p.model_space(1).translation);
        let torch_pos = Vec3::from(anim_1p.model_space(4).translation);
        let cam_rel = torch_pos - cam_pos;
        let nx = cam_rel.x / cam_rel.y;
        let nz = cam_rel.z / cam_rel.y;
        assert!(
            is_in_1p_lower_left_frustum(cam_rel, computed_vfov, TORCH_1P_ASPECT),
            "posed 1P Torch socket must project inside real 42.6 deg lower-left frustum, got cam_rel={cam_rel:?}"
        );
        assert!((-0.421..=-0.219).contains(&nx), "expected nx in [-0.42, -0.22], got {nx}");
        assert!((-0.281..=-0.099).contains(&nz), "expected nz in [-0.28, -0.10], got {nz}");

        // 3P skeleton (no Camera1st/Camera01) remains untouched.
        let names_3p = vec![
            Some("Bip01 Spine2".to_string()),
            Some("Bip01 L Clavicle".to_string()),
            Some("Bip01 L Hand".to_string()),
            Some("Torch".to_string()),
        ];
        let by_name_3p: HashMap<String, usize> = names_3p
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n.clone().map(|s| (s, i)))
            .collect();
        let skel_3p = Arc::new(nvf_assets::actor::PreparedSkeleton {
            names: names_3p,
            parents: vec![None, Some(0), Some(1), Some(2)],
            locals: vec![
                Transform::IDENTITY,
                Transform::IDENTITY,
                Transform::IDENTITY,
                Transform::from_translation(Vec3::new(0.0, 4.0, 0.0)),
            ],
            by_name: by_name_3p,
            bind_world: Vec::new(),
            bbx_half_width: None,
        });
        let nodes_3p = vec![
            Entity::from_bits(40),
            Entity::from_bits(41),
            Entity::from_bits(42),
            Entity::from_bits(43),
        ];
        let mut anim_3p = Animator::new(skel_3p, nodes_3p, None);
        assert_eq!(pose(&mut anim_3p, &clip, 0.2), Some(Entity::from_bits(43)));
        assert_eq!(anim_3p.locals[1].translation, Vec3::new(-28.0, 4.0, -10.0));
    }
}
