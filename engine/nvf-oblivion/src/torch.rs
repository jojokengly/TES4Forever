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
    a.nodes.get(socket).copied()
}
