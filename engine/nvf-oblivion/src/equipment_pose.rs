//! View and bow frames in the actor's native game coordinates.
use bevy::{math::Affine3A, prelude::*};
use nvf_assets::{actor::PreparedSkeleton, anim_blend::Animator};

/// Only a combat snapshot for the equipped model may supply its stance.
/// The shared actor reader maps staffs to two-handed melee. TES4 has
/// distinct staff clips, including in first person.
pub fn weapon_stance(
    equipped: Option<fnv_sim::FormId>,
    snapshot: Option<(fnv_sim::FormId, fnv_combat::oblivion::OblivionWeaponKind)>,
    fallback: &'static str,
) -> &'static str {
    use fnv_combat::oblivion::OblivionWeaponKind as Kind;
    match snapshot
        .filter(|(id, _)| Some(*id) == equipped)
        .map(|(_, kind)| kind)
    {
        Some(Kind::Blade1H | Kind::Blunt1H) => "1hm",
        Some(Kind::Blade2H | Kind::Blunt2H) => "2hm",
        Some(Kind::Staff) => "staff",
        Some(Kind::Bow) => "2hr",
        Some(Kind::HandToHand) => fnv_actor::player_clips::UNARMED,
        None => fallback,
    }
}

/// Inventory observes the same hand state as the part visibility pass.
/// Freeze transitions at the requested endpoint when the menu pauses time.
pub fn resolved_hands(
    hands: fnv_actor::player_clips::WeaponHands,
    requested: bool,
    changed_or_portrait: bool,
) -> fnv_actor::player_clips::WeaponHands {
    use fnv_actor::player_clips::{WeaponHands, WeaponPhase};
    if !changed_or_portrait {
        return hands;
    }
    WeaponHands {
        in_hand: requested,
        phase: if requested {
            WeaponPhase::Drawn
        } else {
            WeaponPhase::Holstered
        },
        ..default()
    }
}

/// Immediately retire the previous weapon's layers, including a paused draw
/// and its directional variants. Weapon-specific move, turn and jump
/// clips also key both arms. The current pose reselects locomotion this
/// tick. Preserve unrelated script, furniture and mount layers.
pub fn reset_weapon_pose(animator: &mut Animator, aim: u32, attack: u32, extras: &[u32]) {
    animator.layers.retain(|l| {
        // Player body layer roles (move, turn, jump, land).
        !matches!(l.tag, 10..=13 | 20 | 30 | 31)
            && !(aim..aim + 3).contains(&l.tag)
            && !(attack..attack + 3).contains(&l.tag)
            && !extras.contains(&l.tag)
    });
    if let Some(&node) = animator.skel.by_name.get("Weapon") {
        animator.set_rest(node, None);
    }
}

/// TES4 Camera01 is a sibling of the arms under NonAccum. Turn the entire
/// posed first-person rig about the eye when no dedicated Looking bone exists.
pub fn pitched_arms(
    mut root: Transform,
    camera: Vec3,
    pitch: f32,
    oblivion: bool,
    has_looking: bool,
) -> Transform {
    if !oblivion || has_looking {
        return root;
    }
    let eye = root.transform_point(camera);
    root.rotation *= Quat::from_rotation_x(pitch);
    root.translation += eye - root.transform_point(camera);
    root
}

/// Cached per model and skeleton. The holder replaces the NIF root, so
/// resolve the authored arrow socket relative to that same root.
#[derive(Component)]
pub struct BowMount {
    grip_inverse: Affine3A,
    back: Affine3A,
}
impl BowMount {
    pub fn from_nodes(
        skel: &PreparedSkeleton,
        back: Option<usize>,
        nodes: &[nvf_assets::model::ModelNode],
    ) -> Self {
        let arrow = nvf_assets::model::node_path(nodes, &["ArrowBone"])
            .map(|path| nvf_assets::model::node_from_root(nodes, path.last().copied()));
        // ArrowBone's +Y is shaft forward, its -X runs along the limbs.
        let grip_inverse = arrow
            .and_then(|m| {
                let (_, rot, pos) = m.to_scale_rotation_translation();
                (pos.is_finite() && rot.is_finite()).then(|| {
                    Affine3A::from_rotation_translation(
                        rot.normalize() * Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
                        pos,
                    )
                    .inverse()
                })
            })
            .unwrap_or(Affine3A::IDENTITY);
        let back = back
            .and_then(|idx| back_frame(skel, idx, 0.75))
            .unwrap_or(Affine3A::IDENTITY);
        Self { grip_inverse, back }
    }

    pub fn pose(&self, a: &Animator, drawn: bool, aim: Option<Vec3>) -> Transform {
        let mount = if drawn {
            hand_frame(a, aim).unwrap_or_else(|| {
                Affine3A::from_rotation_translation(
                    crate::combat_render::oblivion_3p_bow_rotation(),
                    crate::combat_render::oblivion_bow_grip_translation(&a.skel),
                )
            })
        } else {
            self.back
        };
        Transform::from_matrix(Mat4::from(mount * self.grip_inverse))
    }
}

// The animated left-palm helper carries the hand's cant, even in bowidle.
// Fit the grip between the curled index and little fingers where available.
fn hand_frame(a: &Animator, aim: Option<Vec3>) -> Option<Affine3A> {
    let bone = |name: &str| a.skel.by_name.get(name).map(|&i| a.model_space(i));
    let hand = bone("Bip01 L Hand")?;
    let socket = bone("Torch")?;
    let (_, mut rotation, mut center) = socket.to_scale_rotation_translation();
    let fingers = [
        "Bip01 L Finger1",
        "Bip01 L Finger12",
        "Bip01 L Finger4",
        "Bip01 L Finger42",
    ];
    if let Some(sum) = fingers.iter().try_fold(Vec3::ZERO, |sum, n| {
        Some(sum + Vec3::from(bone(n)?.translation))
    }) {
        center = sum * 0.25;
    }
    if let Some(forward) = aim.and_then(Vec3::try_normalize) {
        // Align +X along the aim direction and keep +Y (bow limbs) upright along +Z
        // in actor model space, matching 1P `oblivion_bow_drawn_rotation` (`B14`/`B15`).
        let right = forward.cross(Vec3::Z).normalize_or(Vec3::X);
        let up = right.cross(forward).normalize_or(Vec3::Z);
        rotation = Quat::from_mat3(&Mat3::from_cols(forward, up, right));
    }
    let local = hand.inverse();
    let hand_rotation = hand.to_scale_rotation_translation().1;
    Some(Affine3A::from_rotation_translation(
        hand_rotation.inverse() * rotation,
        local.transform_point3(center),
    ))
}

// BackWeapon marks the shoulder end of a long weapon. A bow has two
// limbs around its grip. Keep the socket depth and shoulder diagonal,
// centering the grip between upper spine and pelvis in the back plane.
fn back_frame(skel: &PreparedSkeleton, idx: usize, spine_share: f32) -> Option<Affine3A> {
    let socket = *skel.bind_world.get(idx)?;
    let at = |name: &str| {
        skel.by_name
            .get(name)
            .map(|&i| Vec3::from(skel.bind_world[i].translation))
    };
    let spine = at("Bip01 Spine2")?;
    let pelvis = at("Bip01 Pelvis")?;
    let shoulder = Vec3::from(socket.translation);
    // Preserve the staff midpoint; seat a symmetric bow higher along
    // the same torso span without adding an absolute world-space lift.
    let mut center = (spine + pelvis) * 0.5 + (spine - pelvis) * (spine_share - 0.5);
    center.y = shoulder.y;
    let limb = (center - shoulder).try_normalize()?;
    let rotation = Quat::from_mat3(&Mat3::from_cols(limb.cross(Vec3::Y), limb, Vec3::Y));
    let (_, rot, _) = socket.to_scale_rotation_translation();
    Some(Affine3A::from_rotation_translation(
        rot.inverse() * rotation,
        socket.inverse().transform_point3(center),
    ))
}

/// [observed] Original TES4 staffs extend from the grip toward the head
/// along +Y. The long-weapon socket points down the back. Reverse that
/// direction and centre the shaft's *bounds*, not its off-centre grip.
#[derive(Component)]
pub struct StaffMount {
    pub drawn: Transform,
    pub back: Transform,
}

impl StaffMount {
    pub fn new(
        skel: &PreparedSkeleton,
        socket: usize,
        root: Affine3A,
        bounds: (Vec3, Vec3),
    ) -> Option<Self> {
        let frame = back_frame(skel, socket, 0.5)?;
        let back = Self::fit(frame, root, bounds)?;
        Some(Self { drawn: Transform::from_matrix(Mat4::from(root)), back })
    }

    fn fit(frame: Affine3A, root: Affine3A, (lo, hi): (Vec3, Vec3)) -> Option<Transform> {
        if !lo.is_finite() || !hi.is_finite() || !lo.cmple(hi).all() || hi.y <= lo.y {
            return None;
        }
        let centre = Vec3::Y * ((lo.y + hi.y) * 0.5);
        let at = frame * Affine3A::from_rotation_z(std::f32::consts::PI)
            * Affine3A::from_translation(-centre) * root;
        at.is_finite().then(|| Transform::from_matrix(Mat4::from(at)))
    }
}

#[test]
fn t106_staff_keeps_author_scale_and_centres_the_shaft() {
    let frame = Affine3A::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    let root = Affine3A::from_scale(Vec3::splat(2.0));
    let pose = StaffMount::fit(frame, root, (Vec3::Y * -80., Vec3::Y * 40.)).unwrap();
    let head = pose.transform_point(Vec3::Y * 20.);
    let tail = pose.transform_point(Vec3::Y * -40.);
    assert!(head.z > 59. && tail.z < -59. && (head + tail).length() < 0.001);
    assert!(StaffMount::fit(frame, root, (Vec3::ZERO, Vec3::ZERO)).is_none());
}

#[cfg(test)]
mod w4_bow_tests {
    use super::*;

    #[test]
    fn w4_bow_mount_3p_upright_and_1p_3p_aim_parity() {
        // Synthetic skeleton whose `Torch` socket is intentionally inverted upside-down
        // (negative-control for the Wave 4 B14/B15 bug where raw Torch roll gave -0.7739).
        let mut skel = PreparedSkeleton::default();
        for (name, parent, pos, rot) in [
            ("Root", None, Vec3::ZERO, Quat::IDENTITY),
            (
                "Bip01 L Hand",
                Some(0),
                Vec3::new(-18.0, 6.0, 100.0),
                Quat::from_euler(EulerRot::XYZ, 0.35, -0.4, 0.2),
            ),
            (
                "Torch",
                Some(1),
                Vec3::new(6.5, 1.4, -2.4),
                Quat::from_rotation_x(-std::f32::consts::PI * 0.65),
            ),
        ] {
            let i = skel.names.len();
            skel.by_name.insert(name.into(), i);
            skel.names.push(Some(name.into()));
            skel.parents.push(parent);
            skel.locals.push(Transform::from_translation(pos).with_rotation(rot));
            skel.bind_world
                .push(Affine3A::from_rotation_translation(rot, pos));
        }
        let a = Animator::new(std::sync::Arc::new(skel), vec![Entity::PLACEHOLDER; 3], None);
        let bow = BowMount::from_nodes(&a.skel, None, &[]);
        let hand_idx = a.skel.by_name["Bip01 L Hand"];
        let hand_world = a.model_space(hand_idx);
        let hand_rot = hand_world.to_scale_rotation_translation().1;

        // Negative control: without aim alignment, the inverted Torch socket points limbs downward.
        let unaligned = hand_world * bow.pose(&a, true, None).compute_affine();
        let unaligned_up = unaligned.transform_vector3(Vec3::Y).normalize();
        assert!(
            unaligned_up.dot(Vec3::Z) < 0.0,
            "negative control requires inverted Torch bone: dot={}",
            unaligned_up.dot(Vec3::Z)
        );

        // With aim alignment, 3P limbs stand upright (>= 0.85) and match 1P aim axis (>= 0.85)
        // across arbitrary yaw/pitch directions.
        for aim_world in [
            Vec3::Y,
            Vec3::X,
            Vec3::new(-0.7, 0.7, 0.15).normalize(),
            Vec3::new(0.4, -0.85, -0.2).normalize(),
        ] {
            let posed_3p = hand_world * bow.pose(&a, true, Some(aim_world)).compute_affine();
            let limbs_up_3p = posed_3p.transform_vector3(Vec3::Y).normalize();
            let aim_3p = posed_3p.transform_vector3(Vec3::X).normalize();

            let rot_1p = hand_rot * crate::combat_render::oblivion_bow_drawn_rotation(hand_rot, aim_world);
            let aim_1p = (rot_1p * Vec3::X).normalize();
            let limbs_up_1p = (rot_1p * Vec3::Y).normalize();

            let upright_3p = limbs_up_3p.dot(Vec3::Z);
            let aim_parity = aim_1p.dot(aim_3p);
            assert!(
                upright_3p >= 0.85,
                "3P bow must stand upright for aim {aim_world:?}: dot={upright_3p}"
            );
            assert!(
                aim_parity >= 0.85,
                "1P/3P bow aim axes must align for aim {aim_world:?}: dot={aim_parity}"
            );
            assert!(
                limbs_up_1p.dot(limbs_up_3p) >= 0.85,
                "1P/3P bow limbs-up axes must align for aim {aim_world:?}"
            );
        }
    }
}

/// A resident's rigid part already includes the model root. Carry the
/// socket correction on its dedicated holder, never on the actor bone.
#[derive(Component)]
pub struct ActorBow {
    pub hand: usize,
    pub drawn: Transform,
    pub back: Option<(usize, Transform)>,
}

impl ActorBow {
    pub fn new(
        skel: &PreparedSkeleton,
        nodes: &[nvf_assets::model::ModelNode],
        root: Affine3A,
    ) -> Option<Self> {
        let hand = *skel.by_name.get("Bip01 L Hand")?;
        let back = skel.by_name.get("BackWeapon").copied();
        let bow = BowMount::from_nodes(skel, back, nodes);
        let palm = skel
            .by_name
            .get("Torch")
            .and_then(|&i| skel.bind_world.get(i))
            .map(|socket| skel.bind_world[hand].inverse() * *socket)
            .unwrap_or_else(|| {
                Affine3A::from_rotation_translation(
                    crate::combat_render::oblivion_3p_bow_rotation(),
                    crate::combat_render::oblivion_bow_grip_translation(skel),
                )
            });
        let local = |at: Affine3A| {
            Transform::from_matrix(Mat4::from(at * bow.grip_inverse * root.inverse()))
        };
        let drawn = local(palm);
        if !drawn.compute_affine().is_finite() {
            return None;
        }
        Some(Self {
            hand,
            drawn,
            back: back.map(|bone| (bone, local(bow.back))),
        })
    }
}
