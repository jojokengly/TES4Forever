//! Native Oblivion 3D combat render types, arrow/spark physics & cap helpers,
//! standalone Bevy systems, and unit tests decoupled from `nvforever`.

use std::collections::VecDeque;

use bevy::prelude::*;
use fnv_combat::oblivion::{step_arrow_ballistics, ARROW_GRAVITY};
use fnv_sim::FormId;
use nvf_assets::GameData;
use crate::oblivion_combat::{OblivionAnimRequest, OblivionCombatSfxRequest};
use nvf_play::sfx::PlaySoundPath;

/// Maximum number of stuck arrows kept alive in the world simultaneously.
pub const MAX_STUCK_ARROWS: usize = 32;

/// Maximum lifetime (seconds) of a stuck arrow before despawning.
pub const STUCK_ARROW_LIFETIME_SECS: f32 = 45.0;

/// Base duration (seconds) of a shield-block spark light flash.
pub const SPARK_FLASH_DURATION_SECS: f32 = 0.10;

/// Extended duration (seconds) for heavy shield bash spark flashes.
pub const SPARK_BASH_DURATION_SECS: f32 = 0.13;

/// Hard upper bound on shield-block spark light brightness so blocking never causes
/// a blinding white screen flash (`B22`; 2006 golden: 0 white flashes across 32 samples).
pub const MAX_SHIELD_SPARK_BRIGHTNESS: f32 = 0.25;

/// Left-hand bow grip translation (`Torch` bone local offset in `_1stperson` & `_male`
/// Oblivion skeletons, relative to `Bip01 L Hand`).
pub const OBLIVION_BOW_GRIP_OFFSET: Vec3 = Vec3::new(6.505, 1.369, -2.411);

/// First-person Oblivion shield rest local transform (`B45`): positions the shield cleanly
/// along the distal forearm (`+X`) so it covers the wrist/forearm on the left side of the
/// viewport without exposing a bare fist in front of it, while shifting away from the near
/// camera plane (`-Y`) and slightly down (`-Z`) so it never clips the camera.
pub fn oblivion_1p_shield_rest_transform(base: Transform) -> Transform {
    let tilt = Quat::from_euler(EulerRot::XYZ, 0.08, -0.12, -0.06);
    Transform {
        translation: base.translation + Vec3::new(1.5, -2.4, -1.2),
        rotation: base.rotation * tilt,
        scale: base.scale * 0.86,
    }
}

/// First-person Oblivion shield rest vs. raised-block local transform (`B45`): raises the
/// 1P shield forward over the left hand/forearm (`+X`, `+Z`) into a clear left-side guard
/// posture matching 2006 Oblivion while staying clear of the near plane (`-Y`) and center
/// crosshair sight line.
///
/// Provenance: iterative first-person view-model framing adjustment in `onehandblockidle.kf`
/// bone space, empirically verified against 1280×720 1P block captures (`[design]`; not
/// copied from any game binary or third-party table).
pub fn oblivion_1p_shield_transform(rest: Transform, blocking: bool) -> Transform {
    if !blocking {
        return rest;
    }
    // Angle the shield face slightly forward/inward across the left ~30-35% guard plane
    // alongside `onehandblockidle.kf`, keeping the center crosshair and right-hand 1H
    // weapon unobstructed.
    let guard_rot = Quat::from_euler(EulerRot::XYZ, -0.06, 0.20, 0.10);
    Transform {
        translation: rest.translation + Vec3::new(2.2, -1.0, 1.1),
        rotation: rest.rotation * guard_rot,
        scale: rest.scale,
    }
}

/// Maximum queued `.kf` animation requests retained when no rig consumer drains them.
pub const MAX_PENDING_ANIMS: usize = 64;

/// Marker component for the player's equipped left-hand shield hold so
/// [`OblivionCombatState::blocking`] only raises/lowers the player's shield and
/// never touches NPC shields (`C5`).
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PlayerShield;

/// In-flight real `AMMO.MODL` arrow entity tracked in game space under [`WorldRoot`].
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveArrowEntity {
    pub entity: Entity,
    pub ammo_id: FormId,
    pub nif_path: String,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub age_secs: f32,
}

/// Stuck real `AMMO.MODL` arrow entity resting in the world after impact.
#[derive(Debug, Clone, PartialEq)]
pub struct StuckArrowEntity {
    pub entity: Entity,
    pub ammo_id: FormId,
    pub nif_path: String,
    pub position: [f32; 3],
    pub age_secs: f32,
}

/// Live tracking resource for flying and stuck Oblivion arrow NIF entities.
#[derive(Resource, Debug, Default, Clone)]
pub struct ActiveArrowEntities {
    pub in_flight: Vec<ActiveArrowEntity>,
    pub stuck: Vec<StuckArrowEntity>,
}

/// Transient golden-white metallic spark [`PointLight`] spawned on shield block/bash.
#[derive(Component, Debug, Clone, Copy)]
pub struct ShieldSparkLight {
    pub full_intensity: f32,
    pub age_secs: f32,
    pub life_secs: f32,
}

/// Queue of pending Oblivion combat & spellcast `.kf` animation requests consumed
/// live by `player_body.rs` onto 1P/3P player rigs (`C5` + `M6`).
#[derive(Resource, Debug, Default, Clone)]
pub struct PendingOblivionCombatAnims {
    pub queue: VecDeque<OblivionAnimRequest>,
}

impl PendingOblivionCombatAnims {
    /// Pushes a clip request, evicting the oldest entry if the queue is at capacity.
    pub fn push(&mut self, req: OblivionAnimRequest) {
        while self.queue.len() >= MAX_PENDING_ANIMS {
            self.queue.pop_front();
        }
        self.queue.push_back(req);
    }

    /// Pops the oldest pending combat/spell `.kf` clip request.
    pub fn pop(&mut self) -> Option<OblivionAnimRequest> {
        self.queue.pop_front()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

/// Live consumer helper for `player_body.rs` to drain the next queued combat/cast `.kf` clip.
pub fn take_pending_anim(anims: &mut PendingOblivionCombatAnims) -> Option<OblivionAnimRequest> {
    anims.pop()
}



/// Filters a skinned Oblivion `UpperBody` mesh (`s.partitions.is_empty()`) down to ONLY
/// triangles weighted to arm/hand bones (`is_arm_bone`) so first-person sleeves/arms stay
/// drawn while torso/chest/pelvis geometry is stripped when `Show first-person body` is OFF (`B16`).
pub fn oblivion_arm_only_mesh(
    cpu: &Mesh,
    bones: &[String],
    is_arm_bone: impl Fn(&str) -> bool,
) -> Option<Mesh> {
    let (
        Some(bevy::mesh::VertexAttributeValues::Uint16x4(joints)),
        Some(bevy::mesh::VertexAttributeValues::Float32x4(weights)),
    ) = (
        cpu.attribute(Mesh::ATTRIBUTE_JOINT_INDEX),
        cpu.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT),
    )
    else {
        return None;
    };
    let is_arm_vert = |v: u32| -> bool {
        let Some(j) = joints.get(v as usize) else {
            return false;
        };
        let Some(w) = weights.get(v as usize) else {
            return false;
        };
        let Some(k) = (0..4).max_by(|&a, &b| w[a].total_cmp(&w[b])) else {
            return false;
        };
        bones
            .get(usize::from(j[k]))
            .is_some_and(|b| is_arm_bone(b))
    };
    let raw_indices: Vec<u32> = match cpu.indices() {
        Some(bevy::mesh::Indices::U32(v)) => v.clone(),
        Some(bevy::mesh::Indices::U16(v)) => v.iter().map(|&i| u32::from(i)).collect(),
        None => return None,
    };
    let mut kept = Vec::with_capacity(raw_indices.len());
    for tri in raw_indices.as_chunks::<3>().0 {
        let arm_count = usize::from(is_arm_vert(tri[0]))
            + usize::from(is_arm_vert(tri[1]))
            + usize::from(is_arm_vert(tri[2]));
        if arm_count >= 2 {
            kept.extend_from_slice(tri);
        }
    }
    if kept.is_empty() || kept.len() == raw_indices.len() {
        return (!kept.is_empty()).then(|| cpu.clone());
    }
    let mut filtered = cpu.clone();
    filtered.insert_indices(bevy::mesh::Indices::U32(kept));
    Some(filtered)
}

/// Returns the vertex count of `mesh` only when its vertex buffers are still readable
/// in `MAIN_WORLD` (preventing Bevy's `ExtractedToRenderWorld` panic on GPU-only meshes).
pub fn mesh_vertex_count_if_readable(mesh: &Mesh) -> Option<usize> {
    if !mesh
        .asset_usage
        .contains(bevy::asset::RenderAssetUsages::MAIN_WORLD)
    {
        return None;
    }
    Some(mesh.count_vertices())
}

/// Returns `true` when `mesh` retains `MAIN_WORLD` vertex buffers and can safely accept
/// CPU-side attribute updates (e.g. first-person bowstring draw morphing).
pub fn mesh_can_mutate_vertices(mesh: &Mesh) -> bool {
    mesh.asset_usage
        .contains(bevy::asset::RenderAssetUsages::MAIN_WORLD)
}

/// Converts a game-space coordinate (`+Z` up) to Bevy world space (`+Y` up).
#[cfg_attr(not(test), allow(dead_code))]
pub fn game_to_bevy_pos(pos: [f32; 3]) -> Vec3 {
    Transform::from_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)).transform_point(Vec3::from_array(pos))
}

/// Orients an arrow NIF's forward axis (`+Y` in Gamebryo weapon/projectile meshes)
/// along the supplied game-space velocity vector.
pub fn arrow_flight_rotation(vel: Vec3) -> Quat {
    let dir = vel.normalize_or(Vec3::Y);
    Quat::from_rotation_arc(Vec3::Y, dir)
}

/// Returns the local orientation fix applied to drawn 3P Oblivion bow NIFs when
/// mounted without live aim-frame tracking (`M-05`).
///
/// Oblivion bow meshes (`Weapons\*\Bow.NIF`) span limbs along local `±Y` with forward
/// curve along `X` and thickness along `Z`; rotating `+90°` about `X` stands the limbs
/// upright (`±Z`) while keeping the aim/curve axis (`X`) unchanged.
pub fn oblivion_3p_bow_rotation() -> Quat {
    Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)
}

/// Returns the left-hand bow grip offset relative to `Bip01 L Hand` (`Torch` node local
/// translation when present on `skel`, otherwise [`OBLIVION_BOW_GRIP_OFFSET`]).
pub fn oblivion_bow_grip_translation(skel: &nvf_assets::actor::PreparedSkeleton) -> Vec3 {
    skel.by_name
        .get("Torch")
        .and_then(|&i| skel.locals.get(i))
        .map_or(OBLIVION_BOW_GRIP_OFFSET, |t| t.translation)
}

/// Computes the local rotation for a drawn Oblivion bow mounted on `Bip01 L Hand`
/// so its riser (`+X`) faces `aim_forward`, limbs (`±Y`) stand upright along world `+Z`,
/// and thickness (`+Z`) aligns right — identical for BOTH 1P and 3P (`B14`, `B15`).
pub fn oblivion_bow_drawn_rotation(hand_world_rot: Quat, aim_forward: Vec3) -> Quat {
    let forward = aim_forward.normalize_or(Vec3::Y);
    let right = forward.cross(Vec3::Z).normalize_or(Vec3::X);
    let up = right.cross(forward).normalize_or(Vec3::Z);
    (hand_world_rot.inverse() * Quat::from_mat3(&Mat3::from_cols(forward, up, right))).normalize()
}

/// Returns the canonical Oblivion skeleton attachment bone name for `kind` in either
/// 1P or 3P and drawn vs. sheathed state (`B14`, `B15`, `B19`, `B20`).
pub const fn oblivion_weapon_mount_bone(
    kind: fnv_combat::oblivion::OblivionWeaponKind,
    drawn: bool,
    is_first_person: bool,
) -> &'static str {
    let plan = fnv_combat::oblivion::sheathe_plan(kind);
    if drawn || is_first_person {
        plan.drawn_bone.bone_name()
    } else {
        plan.primary_holster.bone_name()
    }
}

/// Returns `true` when a posed Oblivion melee blade's `+Y` tip axis points forward/upward
/// away from the wrist rather than inverted downward (`B19`, `B20`).
pub fn oblivion_melee_weapon_is_upright(blade_tip_world: Vec3) -> bool {
    let dir = blade_tip_world.normalize_or(Vec3::ZERO);
    dir.length_squared() > 0.5 && dir.z > 0.25
}

/// Returns the armor-invariant 1P weapon holder transform for an Oblivion weapon (`B21`).
/// Equipping or swapping armor MUST NOT alter this local mount transform.
pub fn oblivion_1p_weapon_mount_transform(
    kind: fnv_combat::oblivion::OblivionWeaponKind,
    skel: &nvf_assets::actor::PreparedSkeleton,
) -> Transform {
    if kind == fnv_combat::oblivion::OblivionWeaponKind::Bow {
        Transform::from_translation(oblivion_bow_grip_translation(skel))
    } else {
        Transform::IDENTITY
    }
}

/// Advances one arrow state by `dt` seconds under Oblivion gravity and returns its
/// updated `(position, velocity, rotation)`.
pub fn step_arrow_state(pos: [f32; 3], vel: [f32; 3], dt: f32) -> ([f32; 3], [f32; 3], Quat) {
    let (next_pos, next_vel) = step_arrow_ballistics(pos, vel, ARROW_GRAVITY, dt);
    let rot = arrow_flight_rotation(Vec3::from_array(next_vel));
    (next_pos, next_vel, rot)
}

/// Returns `(brightness, range, life_secs)` for a subtle localized metallic shield spark
/// flash, clamped strictly below [`MAX_SHIELD_SPARK_BRIGHTNESS`] so 1P shield blocks
/// never produce a blinding white screen flash (`B22`).
pub const fn spark_spec(heavy: bool, bash: bool) -> (f32, f32, f32) {
    match (heavy, bash) {
        (true, true) => (0.22, 64.0, SPARK_BASH_DURATION_SECS),
        (false, true) => (0.18, 56.0, SPARK_BASH_DURATION_SECS),
        (true, false) => (0.16, 48.0, SPARK_FLASH_DURATION_SECS),
        (false, false) => (0.12, 40.0, SPARK_FLASH_DURATION_SECS),
    }
}

/// Computes the smoothly decaying intensity of a shield spark light at `age_secs`.
pub fn spark_intensity_at(full_intensity: f32, age_secs: f32, life_secs: f32) -> f32 {
    if !full_intensity.is_finite() || !life_secs.is_finite() || life_secs <= 0.0 {
        return 0.0;
    }
    let t = (age_secs / life_secs).clamp(0.0, 1.0);
    let rem = 1.0 - t;
    full_intensity.max(0.0) * rem * rem
}

/// Enforces `max_stuck`, removing the oldest entries first and returning their
/// entities so the caller can despawn them.
pub fn enforce_stuck_arrow_cap(stuck: &mut Vec<StuckArrowEntity>, max_stuck: usize) -> Vec<Entity> {
    let mut evicted = Vec::new();
    while stuck.len() > max_stuck {
        evicted.push(stuck.remove(0).entity);
    }
    evicted
}

/// Ages every stuck arrow by `dt` seconds and removes those reaching `max_life_secs`,
/// returning evicted entity IDs for despawning.
pub fn expire_stuck_arrows(
    stuck: &mut Vec<StuckArrowEntity>,
    dt: f32,
    max_life_secs: f32,
) -> Vec<Entity> {
    let step = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    let mut evicted = Vec::new();
    let mut keep = Vec::with_capacity(stuck.len());
    for mut arrow in stuck.drain(..) {
        arrow.age_secs += step;
        if arrow.age_secs >= max_life_secs {
            evicted.push(arrow.entity);
        } else {
            keep.push(arrow);
        }
    }
    *stuck = keep;
    evicted
}

/// Returns `true` when `clip_path` references a `.kf` clip under one of the
/// supported Oblivion combat or spellcasting animation families.
pub fn is_valid_oblivion_combat_clip(clip_path: &str) -> bool {
    let lower = clip_path.replace('/', "\\").to_ascii_lowercase();
    let Some(file) = lower.rsplit('\\').next() else {
        return false;
    };
    if !file.ends_with(".kf") {
        return false;
    }
    let bare = file.strip_prefix("sneak").unwrap_or(file);
    bare.starts_with("onehand")
        || bare.starts_with("twohand")
        || bare.starts_with("handtohand")
        || bare.starts_with("block")
        || bare.starts_with("bow")
        || bare.starts_with("cast")
        || bare.starts_with("staff")
}

pub fn normalize_arrow_nif(path: &str) -> String {
    path.replace('/', "\\").to_ascii_lowercase()
}

pub fn distance_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}


pub fn age_stuck_arrows(
    mut commands: Commands,
    time: Res<Time>,
    mut active: ResMut<ActiveArrowEntities>,
) {
    for expired in expire_stuck_arrows(&mut active.stuck, time.delta_secs(), STUCK_ARROW_LIFETIME_SECS) {
        commands.entity(expired).try_despawn();
    }
}


pub fn age_shield_sparks(
    mut commands: Commands,
    time: Res<Time>,
    mut lights: Query<(Entity, &mut PointLight, &mut ShieldSparkLight)>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() {
        return;
    }
    for (entity, mut point, mut spark) in &mut lights {
        spark.age_secs += dt;
        if spark.age_secs >= spark.life_secs {
            commands.entity(entity).try_despawn();
        } else {
            point.intensity = spark_intensity_at(spark.full_intensity, spark.age_secs, spark.life_secs);
        }
    }
}

pub fn queue_oblivion_anims(
    mut anims: MessageReader<OblivionAnimRequest>,
    mut pending: ResMut<PendingOblivionCombatAnims>,
) {
    for req in anims.read() {
        if !is_valid_oblivion_combat_clip(req.clip_path) {
            debug!("oblivion combat render: skipping unrecognized clip path {}", req.clip_path);
            if req.weapon_kind == Some(fnv_combat::oblivion::OblivionWeaponKind::Bow) {
                crate::oblivion_telemetry::ack_bow_draw_anim_played(false);
            }
            continue;
        }
        info!(
            "oblivion combat render: queued anim clip {} (perspective={:?}, looping={})",
            req.clip_path, req.perspective, req.looping
        );
        pending.push(req.clone());
    }
}

pub fn forward_oblivion_combat_sfx(
    mut sfx: MessageReader<OblivionCombatSfxRequest>,
    data: Option<Res<GameData>>,
    mut play_paths: MessageWriter<PlaySoundPath>,
) {
    let Some(data) = data else {
        sfx.clear();
        return;
    };
    for req in sfx.read() {
        if !data.vfs.exists(req.path) {
            debug!("oblivion combat render: SFX path not found in VFS ({}): {}", req.tag, req.path);
            continue;
        }
        play_paths.write(PlaySoundPath {
            path: req.path.to_string(),
            at: req.at,
        });
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use fnv_combat::oblivion::{AnimPerspective, DEFAULT_ARROW_NIF};

    #[test]
    fn arrow_gravity_and_orientation_pitch_downward() {
        let pos0 = [0.0, 0.0, 120.0];
        let vel0 = [0.0, 1000.0, 100.0];
        let (pos1, vel1, rot1) = step_arrow_state(pos0, vel0, 0.25);

        assert!(pos1[1] > pos0[1], "arrow must travel forward along +Y");
        assert!(vel1[2] < vel0[2], "gravity must decrease vertical velocity");
        let forward = rot1 * Vec3::Y;
        let expected = Vec3::from_array(vel1).normalize();
        assert!(
            forward.distance(expected) < 1e-4,
            "arrow +Y axis must align with velocity vector"
        );

        let bevy_pos = game_to_bevy_pos([10.0, 20.0, 30.0]);
        assert!((bevy_pos.x - 10.0).abs() < 1e-4);
        assert!((bevy_pos.y - 30.0).abs() < 1e-4);
        assert!((bevy_pos.z + 20.0).abs() < 1e-4);
    }

    #[test]
    fn stuck_arrow_cap_and_lifetime_expiry() {
        let mut stuck = Vec::new();
        for i in 0..35u32 {
            stuck.push(StuckArrowEntity {
                entity: Entity::from_raw_u32(i + 1).expect("nonzero raw entity"),
                ammo_id: FormId(0x100 + i),
                nif_path: DEFAULT_ARROW_NIF.to_string(),
                position: [0.0, i as f32, 0.0],
                age_secs: 0.0,
            });
        }
        let evicted = enforce_stuck_arrow_cap(&mut stuck, MAX_STUCK_ARROWS);
        assert_eq!(evicted.len(), 3);
        assert_eq!(stuck.len(), MAX_STUCK_ARROWS);
        assert_eq!(stuck[0].ammo_id, FormId(0x103), "oldest arrows must be evicted first");

        stuck[0].age_secs = STUCK_ARROW_LIFETIME_SECS - 0.5;
        let expired = expire_stuck_arrows(&mut stuck, 1.0, STUCK_ARROW_LIFETIME_SECS);
        assert_eq!(expired.len(), 1);
        assert_eq!(stuck.len(), MAX_STUCK_ARROWS - 1);
    }

    #[test]
    fn shield_spark_flash_intensity_and_decay() {
        let (light_b, light_r, light_t) = spark_spec(false, false);
        let (heavy_b, heavy_r, heavy_t) = spark_spec(true, false);
        let (bash_b, bash_r, bash_t) = spark_spec(true, true);

        assert!(heavy_b > light_b && heavy_r > light_r);
        assert!(bash_b > heavy_b && bash_r > heavy_r && bash_t >= heavy_t);
        assert!((light_t - SPARK_FLASH_DURATION_SECS).abs() < 1e-6);

        let full = 100.0;
        assert!((spark_intensity_at(full, 0.0, light_t) - full).abs() < 1e-4);
        let mid = spark_intensity_at(full, light_t * 0.5, light_t);
        assert!(mid > 0.0 && mid < full);
        assert_eq!(spark_intensity_at(full, light_t, light_t), 0.0);
        assert_eq!(spark_intensity_at(full, light_t * 2.0, light_t), 0.0);
        assert_eq!(spark_intensity_at(full, 0.05, 0.0), 0.0);
    }

    #[test]
    fn pending_anim_queue_push_pop_and_clip_validation() {
        let mut queue = PendingOblivionCombatAnims::default();
        assert!(queue.is_empty());

        let r1 = OblivionAnimRequest {
            weapon_kind: None,
            perspective: AnimPerspective::FirstPerson,
            clip_path: r"meshes\characters\_1stperson\onehandattackright.kf",
            looping: false,
        };
        let r2 = OblivionAnimRequest {
            weapon_kind: None,
            perspective: AnimPerspective::ThirdPerson,
            clip_path: r"meshes\characters\_male\blockidle.kf",
            looping: true,
        };
        assert!(is_valid_oblivion_combat_clip(r1.clip_path));
        assert!(is_valid_oblivion_combat_clip(r2.clip_path));
        assert!(is_valid_oblivion_combat_clip(r"meshes\characters\_1stperson\sneakbowattack.kf"));
        assert!(is_valid_oblivion_combat_clip(r"meshes\characters\_1stperson\casttarget.kf"));
        assert!(!is_valid_oblivion_combat_clip(r"meshes\characters\_1stperson\unknown.txt"));

        queue.push(r1.clone());
        queue.push(r2.clone());
        assert_eq!(queue.len(), 2);
        assert_eq!(take_pending_anim(&mut queue), Some(r1));
        assert_eq!(queue.pop(), Some(r2));
        assert!(queue.is_empty());

        for i in 0..(MAX_PENDING_ANIMS + 5) {
            queue.push(OblivionAnimRequest {
                weapon_kind: None,
                perspective: AnimPerspective::FirstPerson,
                clip_path: if i == 0 {
                    r"meshes\characters\_1stperson\onehandidle.kf"
                } else {
                    r"meshes\characters\_1stperson\twohandattackright.kf"
                },
                looping: false,
            });
        }
        assert_eq!(queue.len(), MAX_PENDING_ANIMS);
        let popped = queue.pop().expect("queue is full");
        assert_eq!(popped.clip_path, r"meshes\characters\_1stperson\twohandattackright.kf");
    }

    #[test]
    fn oblivion_3p_bow_rotation_stands_limbs_upright() {
        let q = oblivion_3p_bow_rotation();
        let limbs = q * Vec3::Y;
        let curve = q * Vec3::X;
        assert!(limbs.distance(Vec3::Z) < 1e-5, "bow limbs (+Y) must stand upright (+Z): {limbs:?}");
        assert!(curve.distance(Vec3::X) < 1e-5, "bow curve/aim axis (+X) must stay unchanged: {curve:?}");
    }

    #[test]
    fn extracted_to_render_world_bow_mesh_never_panics() {
        use bevy::asset::RenderAssetUsages;
        use bevy::mesh::PrimitiveTopology;

        let mut extracted = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
        // Put the mesh into the exact `ExtractedToRenderWorld` state that crashed `bind_bow`.
        let _ = extracted.take_gpu_data();
        assert_eq!(mesh_vertex_count_if_readable(&extracted), None);
        assert!(!mesh_can_mutate_vertices(&extracted));

        let mut readable = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::all());
        readable.insert_attribute(
            Mesh::ATTRIBUTE_POSITION,
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        );
        assert_eq!(mesh_vertex_count_if_readable(&readable), Some(3));
        assert!(mesh_can_mutate_vertices(&readable));
    }

    #[test]
    fn oblivion_1p_shield_transform_keeps_rest_and_raises_cleanly_when_blocking() {
        let rest = oblivion_1p_shield_rest_transform(Transform::IDENTITY);
        assert_eq!(oblivion_1p_shield_transform(rest, false), rest);
        let raised = oblivion_1p_shield_transform(rest, true);
        assert!(raised.translation.x > rest.translation.x);
        assert!(raised.translation.y < rest.translation.y);
        assert!(raised.translation.z > rest.translation.z);
        assert_eq!(raised.scale, rest.scale);
    }
}

#[cfg(test)]
#[path = "equipment_tests.rs"]
mod equipment_tests;
