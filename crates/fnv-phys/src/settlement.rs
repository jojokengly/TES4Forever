//! Bounded isolated integration of one released convex inventory body.
//! The caller owns the snapshot. No transform is published while stepping.
use super::{
    arr3,
    strict_toi::{RigidSweep, StrictToi},
    BodyState, CollisionObject, Filter, Iso, Motion, Owner, PhysWorld, RefPose, Shape,
};
use crate::{convert::ROTATION_TOLERANCE, CharacterParams};
use fnv_world::transform::{max_diff, ref_angles, ref_rotation};
use rapier3d::math::Matrix;
use rapier3d::prelude::RigidBodyType;
use std::collections::BTreeSet;

const STEPS: usize = 240;
const REST: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Refusal {
    InvalidBody,
    Coverage,
    Obstruction,
    Motion,
    NoSupport,
    NotAtRest,
}

use Refusal::*;

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

/// One rigid leaf, with no independently animated children.
pub fn supported_body(o: &CollisionObject) -> bool {
    matches!(o.shape.as_ref(),Shape::ConvexHull{points} if (4..=256).contains(&points.len()) && points.iter().flatten().all(|x|x.is_finite()))
        && o.motion == Motion::Dynamic
        && !o.wind
        && matches!(
            o.layer,
            crate::layers::CLUTTER | crate::layers::WEAPON | crate::layers::PROPS
        )
        && o.mass.is_finite()
        && o.mass > 0.
        && [o.shell, o.friction, o.restitution]
            .into_iter()
            .all(|x| x.is_finite() && x >= 0.)
        && [o.node_transform, o.body_transform].iter().all(|t| {
            t.translation.iter().all(|x| x.is_finite())
                && crate::convert::rotation(&t.rotation).is_ok()
        })
}

pub fn body_offset(o: &CollisionObject, scale: f32) -> Iso {
    let mut l = o.node_transform.compose(&o.body_transform);
    l.translation = l.translation.map(|x| x * scale);
    l
}

/// The final reference pivot is not necessarily the rigid body's center.
fn reconstruct(b: BodyState, local: Iso, error: f32) -> Result<Iso, Refusal> {
    let body = Iso {
        translation: b.translation,
        rotation: b.rotation,
    };
    let mut r = body.compose(&local.inverse());
    r.rotation = ref_rotation(ref_angles(&r.rotation));
    let rebuilt = r.compose(&local);
    if !rebuilt
        .translation
        .iter()
        .chain(&rebuilt.rotation)
        .all(|x| x.is_finite())
        || distance(rebuilt.translation, b.translation) > error
        || max_diff(&rebuilt.rotation, &b.rotation) > ROTATION_TOLERANCE
    {
        return Err(InvalidBody);
    }
    Ok(r)
}

impl PhysWorld {
    /// Test an existing body's support against the obstacle-only scene.
    /// Require the bare hull to clear geometry and a matching physical
    /// rest surface within the solver's own contact prediction band.
    pub fn drop_support(&mut self, sh: &Shape, at: Iso, allowed: &BTreeSet<u32>) -> Option<Owner> {
        let band = self.w.integration_parameters.allowed_linear_error() / self.k;
        let q = self.queries();
        if !q.overlap(sh, &at, &Filter::default()).ok()?.is_empty() {
            return None;
        }
        let length = CharacterParams::default().step_height;
        let h = q
            .sweep(sh, &at, [0., 0., -length], &Filter::default())
            .ok()??;
        let skin = match h.owner {
            Owner::Terrain { .. } => super::TERRAIN_SHELL,
            Owner::Ref { form_id, .. } if allowed.contains(&form_id) => 0.,
            _ => return None,
        };
        let z = h.normal[2];
        let gap = h.fraction * length * z;
        (z >= CharacterParams::default().max_slope_deg.to_radians().cos()
            && gap.is_finite()
            && (gap - skin).abs() <= band)
            .then_some(h.owner)
    }

    /// Settle in an isolated copy. The source must not contain the probe.
    /// The predicate checks the complete path of a sphere about the mass
    /// center, including the body's shell, against the host's coverage.
    pub fn settle_drop(
        &mut self,
        pose: RefPose,
        o: &CollisionObject,
        allowed: &BTreeSet<u32>,
        covered: impl Fn([f32; 3], [f32; 3], f32) -> bool,
    ) -> Result<Iso, Refusal> {
        if !supported_body(o)
            || !pose.scale.is_finite()
            || pose.scale <= 0.
            || self.refs.contains_key(&pose.form_id)
        {
            return Err(InvalidBody);
        }
        let mut sim = self.snapshot();
        let mut dynamic = 0;
        for (_, b) in sim.w.bodies.iter_mut() {
            if b.is_dynamic() {
                dynamic += 1;
                if dynamic > 32 {
                    return Err(Coverage);
                }
                b.set_body_type(RigidBodyType::Fixed, false);
            }
        }
        let id = pose.form_id;
        let added = sim.add_ref(&pose, std::slice::from_ref(o));
        if !added.errors.is_empty() || added.colliders != 1 {
            return Err(InvalidBody);
        }
        let &[body] = sim.refs.get(&id).ok_or(InvalidBody)?.as_slice() else {
            return Err(InvalidBody);
        };
        let rb = &sim.w.bodies[body];
        if !rb.is_dynamic() || rb.is_sleeping() {
            return Err(InvalidBody);
        }
        let com = rb.local_center_of_mass();
        let pivot = arr3(com / self.k);
        let local = body_offset(o, pose.scale);
        let shape = o.shape.scaled(pose.scale);
        let mut radius = 0f32;
        shape.bound_points(&Iso::IDENTITY, &mut |p| {
            radius = radius.max(distance(p, pivot))
        });
        radius = (radius + o.shell * pose.scale).next_up();
        let initial = sim.ref_center(id).ok_or(InvalidBody)?;
        let band = self.w.integration_parameters.allowed_linear_error() / self.k;
        let start = sim.ref_bodies(id)[0];
        let origin = Iso {
            translation: start.translation,
            rotation: start.rotation,
        };
        if !covered(initial, initial, radius) {
            return Err(Coverage);
        }
        if !self
            .queries()
            .overlap(&shape, &origin, &Filter::default())
            .map_err(|_| Motion)?
            .is_empty()
        {
            return Err(Obstruction);
        }
        let mut resting = None;
        let mut streak = 0;
        for _ in 0..STEPS {
            let before = sim.ref_bodies(id)[0];
            sim.w.bodies.observe_integrations(body);
            sim.step();
            let steps = sim.w.bodies.take_integrations().ok_or(Motion)?;
            let after = sim.ref_bodies(id)[0];
            let mut last = Iso {
                translation: before.translation,
                rotation: before.rotation,
            };
            for step in steps {
                let start = step.start.prepend_translation(-com);
                let end = step.end.prepend_translation(-com);
                let rotation = |r| Matrix::from_quat(r).transpose().to_cols_array();
                let at = Iso {
                    translation: arr3(start.translation / self.k),
                    rotation: rotation(start.rotation),
                };
                if at != last {
                    return Err(Motion);
                }
                if !covered(
                    arr3(step.start.translation / self.k),
                    arr3(step.end.translation / self.k),
                    radius,
                ) {
                    return Err(Coverage);
                }
                let m = RigidSweep {
                    start: at,
                    pivot,
                    displacement: arr3((step.end.translation - step.start.translation) / self.k),
                    angular: arr3(step.angular),
                };
                match self
                    .queries()
                    .strict_rigid_toi(&shape, &m, &Filter::default())
                {
                    Ok(StrictToi::Clear) => {}
                    Ok(StrictToi::Hit { .. }) => return Err(Obstruction),
                    Err(_) => return Err(Motion),
                }
                last = Iso {
                    translation: arr3(end.translation / self.k),
                    rotation: rotation(end.rotation),
                };
            }
            if last.translation != after.translation || last.rotation != after.rotation {
                return Err(Motion);
            }
            let mut owner = None;
            for (_, other, gap) in sim.ref_contacts(id) {
                let other = other.ok_or(Obstruction)?;
                if !gap.is_finite()
                    || !matches!(other, Owner::Terrain { .. })
                        && !matches!(other,Owner::Ref{form_id,..} if allowed.contains(&form_id))
                {
                    return Err(Obstruction);
                }
                if owner.replace(other).is_some_and(|p| p != other) {
                    return Err(NoSupport);
                }
            }
            if !after.sleeping
                || after.linvel != [0.; 3]
                || sim.ref_spins(id).as_slice() != [Some([0.; 3])]
                || owner.is_none()
            {
                resting = None;
                streak = 0;
                continue;
            }
            let surface = self.drop_support(&shape, last, allowed).ok_or(NoSupport)?;
            if owner != Some(surface) {
                return Err(NoSupport);
            }
            if resting == Some((last, surface)) {
                streak += 1
            } else {
                resting = Some((last, surface));
                streak = 1
            }
            if streak == REST {
                let result = reconstruct(after, local, band)?;
                let at = result.compose(&local);
                if self.drop_support(&shape, at, allowed) != Some(surface) {
                    return Err(NoSupport);
                }
                return Ok(result);
            }
        }
        Err(NotAtRest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> (RefPose, CollisionObject) {
        let o = CollisionObject {
            node: None,
            node_block: 0,
            node_transform: Iso::IDENTITY,
            body_transform: Iso::IDENTITY,
            motion: Motion::Dynamic,
            layer: crate::layers::CLUTTER,
            mass: 3.,
            friction: 0.3,
            restitution: 0.,
            shape: Shape::ConvexHull {
                points: (0..8)
                    .map(|i| std::array::from_fn(|j| if i & (1 << j) == 0 { 4. } else { -4. }))
                    .collect(),
            }
            .into(),
            shell: 0.,
            material: None,
            wind: false,
        };
        (
            RefPose {
                form_id: 123,
                position: [500., 550., 85.],
                rotation: Iso::IDENTITY.rotation,
                scale: 1.,
            },
            o,
        )
    }
    #[test]
    fn observation_preserves_body_states() {
        let (p, o) = sample();
        let mut p2 = p;
        p2.form_id = 456;
        p2.position[0] += 40.;
        let mut a = PhysWorld::new(Default::default());
        a.add_terrain((0, 0), &vec![0.; 33 * 33]);
        a.add_ref(&p, std::slice::from_ref(&o));
        a.add_ref(&p2, &[o]);
        // Default unobserved world carries no recorder and yields None.
        assert!(a.w.bodies.take_integrations().is_none());
        let mut b = a.snapshot();
        let h = b.refs[&p.form_id][0];
        let mut observed = 0;
        for _ in 0..120 {
            a.step();
            b.w.bodies.observe_integrations(h);
            b.step();
            observed += b.w.bodies.take_integrations().unwrap().len();
            assert!(b.w.bodies.take_integrations().is_none());
            for id in [p.form_id, p2.form_id] {
                let sa = a.ref_bodies(id);
                let sb = b.ref_bodies(id);
                assert_eq!(sa.len(), sb.len());
                for (xa, xb) in sa.iter().zip(&sb) {
                    assert_eq!(xa.sleeping, xb.sleeping);
                    for i in 0..3 {
                        assert_eq!(xa.translation[i].to_bits(), xb.translation[i].to_bits());
                        assert_eq!(xa.linvel[i].to_bits(), xb.linvel[i].to_bits());
                    }
                    for i in 0..9 {
                        assert_eq!(xa.rotation[i].to_bits(), xb.rotation[i].to_bits());
                    }
                }
                let wa = a.ref_spins(id);
                let wb = b.ref_spins(id);
                assert_eq!(wa.len(), wb.len());
                for (ga, gb) in wa.iter().zip(&wb) {
                    match (ga, gb) {
                        (Some(va), Some(vb)) => {
                            for i in 0..3 {
                                assert_eq!(va[i].to_bits(), vb[i].to_bits());
                            }
                        }
                        _ => assert_eq!(ga, gb),
                    }
                }
            }
        }
        assert!(observed > 0);
    }
    #[test]
    fn isolated_drop() {
        let (p, o) = sample();
        let mut world = PhysWorld::new(Default::default());
        world.add_terrain((0, 0), &vec![0.; 33 * 33]);
        // A fast tumbling box can graze the ground between updates.
        // A strict refusal must retain the original, untouched scene.
        assert_eq!(
            world.settle_drop(p, &o, &BTreeSet::new(), |_, _, _| true),
            Err(Refusal::Motion)
        );
        let mut low = p;
        low.position[2] = 12.;
        let at = world
            .settle_drop(low, &o, &BTreeSet::new(), |_, _, _| true)
            .unwrap();
        assert!(at.translation[2] > 4. && at.translation[2] < 9.);
        assert!(world.ref_bodies(p.form_id).is_empty());

        // Determinism across an independent fresh world.
        let mut world2 = PhysWorld::new(Default::default());
        world2.add_terrain((0, 0), &vec![0.; 33 * 33]);
        let at2 = world2
            .settle_drop(low, &o, &BTreeSet::new(), |_, _, _| true)
            .unwrap();
        for i in 0..3 {
            assert_eq!(at.translation[i].to_bits(), at2.translation[i].to_bits());
        }
        for i in 0..9 {
            assert_eq!(at.rotation[i].to_bits(), at2.rotation[i].to_bits());
        }
    }
    #[test]
    fn offset_scaled_and_near_gimbal_round_trip() {
        let (_, mut o) = sample();
        o.node_transform = Iso {
            translation: [2.5, -1.5, 3.0],
            rotation: ref_rotation([0.2, -0.3, 0.5]),
        };
        o.body_transform = Iso {
            translation: [-1.0, 2.0, -0.5],
            rotation: ref_rotation([0.0, 0.25, -0.1]),
        };
        let scale = 1.25;
        let local = body_offset(&o, scale);
        for angles in [
            [0.3, 0.4, -0.7],
            [0.15, std::f32::consts::FRAC_PI_2 - 0.002, 0.4],
            [-0.2, -std::f32::consts::FRAC_PI_2 + 0.002, -0.6],
        ] {
            let ref_iso = Iso {
                translation: [120., -45., 18.],
                rotation: ref_rotation(angles),
            };
            let body_iso = ref_iso.compose(&local);
            let bs = BodyState {
                translation: body_iso.translation,
                rotation: body_iso.rotation,
                linvel: [0.; 3],
                sleeping: true,
            };
            let recovered = reconstruct(bs, local, 0.01).unwrap();
            let rebuilt = recovered.compose(&local);
            assert!(distance(rebuilt.translation, bs.translation) <= 0.01);
            assert!(max_diff(&rebuilt.rotation, &bs.rotation) <= ROTATION_TOLERANCE);
        }
    }
    #[test]
    fn settlement_refusal_controls() {
        let (p, o) = sample();
        let mut world = PhysWorld::new(Default::default());
        world.add_terrain((0, 0), &vec![0.; 33 * 33]);
        // Invalid body metadata and non-positive scale.
        let mut bad = o.clone();
        bad.mass = 0.;
        assert_eq!(
            world.settle_drop(p, &bad, &BTreeSet::new(), |_, _, _| true),
            Err(Refusal::InvalidBody)
        );
        let mut bad = o.clone();
        bad.wind = true;
        assert_eq!(
            world.settle_drop(p, &bad, &BTreeSet::new(), |_, _, _| true),
            Err(Refusal::InvalidBody)
        );
        let mut bad = o.clone();
        bad.layer = crate::layers::STATIC;
        assert_eq!(
            world.settle_drop(p, &bad, &BTreeSet::new(), |_, _, _| true),
            Err(Refusal::InvalidBody)
        );
        let mut bad = o.clone();
        bad.shape = Shape::ConvexHull {
            points: vec![[0.; 3]; 257],
        }
        .into();
        assert_eq!(
            world.settle_drop(p, &bad, &BTreeSet::new(), |_, _, _| true),
            Err(Refusal::InvalidBody)
        );
        let mut bad_pose = p;
        bad_pose.scale = 0.;
        assert_eq!(
            world.settle_drop(bad_pose, &o, &BTreeSet::new(), |_, _, _| true),
            Err(Refusal::InvalidBody)
        );
        // Coverage rejection.
        let mut low = p;
        low.position[2] = 12.;
        assert_eq!(
            world.settle_drop(low, &o, &BTreeSet::new(), |_, _, _| false),
            Err(Refusal::Coverage)
        );
        // Initial overlap with terrain.
        let mut buried = p;
        buried.position[2] = 0.;
        assert_eq!(
            world.settle_drop(buried, &o, &BTreeSet::new(), |_, _, _| true),
            Err(Refusal::Obstruction)
        );
        // Dynamic obstacle contact is refused (never treated as permitted static support).
        let mut blocker_pose = low;
        blocker_pose.form_id = 777;
        blocker_pose.position[2] = 4.;
        world.add_ref(&blocker_pose, std::slice::from_ref(&o));
        let mut above = low;
        above.position[2] = 14.;
        assert_eq!(
            world.settle_drop(above, &o, &BTreeSet::new(), |_, _, _| true),
            Err(Refusal::Obstruction)
        );
        // Steep slope cannot act as static support.
        let mut steep_world = PhysWorld::new(Default::default());
        let steep_heights: Vec<f32> = (0..33 * 33)
            .map(|i| (i % 33) as f32 * 256.)
            .collect();
        steep_world.add_terrain((0, 0), &steep_heights);
        let mut steep_pose = p;
        steep_pose.position = [500., 500., 16. * 256.];
        assert!(steep_world
            .settle_drop(steep_pose, &o, &BTreeSet::new(), |_, _, _| true)
            .is_err());
    }
}
