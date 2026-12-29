//! TES4 world contact is an effect event, not a hit on an actor's attributes.
use bevy::prelude::*;
use fnv_game::oblivion_magic::{resolve_delivery, EffectItemDef, OblivionMagicData};
use fnv_phys::Owner;
use fnv_sim::FormId;
use nvf_play::{
    phys::PhysState,
    script::{with_world, ScriptState},
    sim::SimState,
};

/// Aim at actual collision, keeping the ray level on tall surfaces. Bounds
/// only propose directions. Only a first hit on the requested body counts.
pub fn aim(
    phys: &mut PhysState,
    eye: [f32; 3],
    target: FormId,
    reach: f32,
) -> Result<[f32; 3], String> {
    let actor = phys.world.actor_aim_point(target.0);
    let centre = actor
        .or_else(|| phys.world.ref_collision_middle(target.0))
        .ok_or("no live target volume")?;
    let mut near = centre;
    let mut level = centre;
    if actor.is_none() {
        let (lo, hi) = phys
            .world
            .ref_collision_box(target.0)
            .ok_or("missing bounds")?;
        for i in 0..3 {
            near[i] = eye[i].clamp(lo[i], hi[i]);
        }
        level[2] = near[2];
    }
    for point in [level, centre, near] {
        let Some(dir) = (Vec3::from(point) - Vec3::from(eye)).try_normalize() else {
            continue;
        };
        if let Some(hit) = phys.ray(eye, dir.to_array(), reach, Default::default()) {
            if matches!(hit.owner, Owner::Actor { form_id, .. } | Owner::Ref { form_id, .. } if form_id == target.0)
            {
                return Ok(dir.to_array());
            }
        }
    }
    Err("target obstructed or out of range".into())
}

#[derive(Clone, Copy)]
pub struct Contact {
    pub direct: Option<FormId>,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

impl Contact {
    pub fn from_hit(hit: &fnv_phys::RayHit) -> Self {
        let direct = match hit.owner {
            Owner::Ref { form_id, .. } => Some(FormId(form_id)),
            _ => None,
        };
        Self {
            direct,
            point: hit.point,
            normal: hit.normal,
        }
    }

    /// Resolve the actual slot, not every effect on the spell. An unscripted
    /// surface can still receive a physical hit. Recheck presence at impact.
    #[allow(clippy::too_many_arguments)]
    pub fn deliver(
        self,
        phys: &mut PhysState,
        script: &mut ScriptState,
        sim: &mut SimState,
        source: FormId,
        caster: FormId,
        index: usize,
        effect: &EffectItemDef,
        data: &OblivionMagicData,
    ) -> bool {
        let Some(rt) = script.rt.as_mut() else {
            return false;
        };
        let mut refs = Vec::new();
        if let Some(id) = self.direct {
            refs.push(id)
        }
        let radius =
            resolve_delivery(effect, data.effect_by_sig(effect.effect_sig), false).area_radius;
        if radius > 0. && radius.is_finite() {
            let shape = fnv_collide::Shape::Sphere { radius };
            let pose = fnv_collide::Iso {
                translation: self.point,
                ..fnv_collide::Iso::IDENTITY
            };
            let owners = phys
                .world
                .queries()
                .overlap(&shape, &pose, &Default::default())
                .unwrap_or_default();
            // Start just outside the struck surface so it still occludes the far side.
            let eye = (Vec3::from(self.point) + Vec3::from(self.normal) * 0.25).to_array();
            let mut ids = owners
                .into_iter()
                .filter_map(|o| match o {
                    Owner::Ref { form_id, .. } => Some(FormId(form_id)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            ids.sort_unstable();
            ids.dedup();
            refs.extend(
                ids.into_iter()
                    .filter(|&id| Some(id) != self.direct && aim(phys, eye, id, radius).is_ok()),
            );
        }
        refs.retain(|id| !sim.is_actor(id.0));
        if refs.is_empty() {
            return false;
        }
        with_world(rt, sim, |rt| {
            let g = &mut rt.game;
            if !g.is_oblivion() {
                return false;
            }
            let Some(slot) = g
                .data
                .effect_items
                .get(&g.unclone(source))
                .and_then(|v| v.get(index))
            else {
                return false;
            };
            let effect_id = slot.effect;
            let mut landed = false;
            for id in refs {
                if !g.present(id) || !g.cell_of(id).is_some_and(|c| g.loaded_cells.contains(&c)) {
                    continue;
                }
                if effect.effect_sig == *b"SEFF" {
                    crate::oblivion_magic::dispatch_tes4_script_effect(
                        g,
                        source,
                        index,
                        Some(caster),
                        id,
                    );
                } else {
                    g.on_magic_effect_hit_code(id, effect_id, Some(caster));
                }
                landed |= Some(id) == self.direct;
            }
            landed
        })
    }
}
