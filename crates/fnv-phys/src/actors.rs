//! Actor hit volumes (docs/design/combat.md §5.2, steps C3 and C8): a kinematic body per
//! placed actor with either one vertical capsule ([`PhysWorld::set_actor_volume`]) or one
//! capsule per body part ([`PhysWorld::set_actor_parts`], posed from the skeleton by the
//! caller each frame), so shots and melee rays hit NPCs and creatures, and say which part.
//!
//! - The colliders are on the Havok BIPED layer while the actor lives and DEAD_BIP once
//!   it is dead (`crate::layers`; the layer names are documented, using them for actors
//!   is our choice). Queries can skip either with `Filter::exclude_layers`.
//! - They take part in no contacts: dynamic clutter is not pushed and the character
//!   controller ignores them [design: combat volumes are for shots, not for walking].
//!
//! Sizes and bone positions come from the caller; this module keeps the shapes where it
//! is told.
//!
//! **Cost of a write** [design: rapier3d 0.36.0 `geometry/broad_phase_bvh/update.rs:79-94,272`,
//! `geometry/collider.rs:439-444`]: placing a capsule attached to the actor's body
//! (`Collider::set_position_wrt_parent`) flags it `PARENT`, which rapier's broad phase treats
//! as a re-parent: at the next refresh the leaf is taken out of the tree and inserted again
//! as a brand-new one, and the whole tree is refitted. So
//! - a call whose volume and parts are bit-identical to the last one writes nothing and does
//!   not dirty the world (counted in `RefreshStats::hitvol_skipped`);
//! - by default ([`PhysWorld::set_standalone_hit_volumes`], on unless switched off), new
//!   actors' capsules are colliders of no body, placed at the pose rapier would give them on
//!   the body (`body pose * local pose`, worked out at the next refresh or step, where rapier
//!   works it out for an attached collider), which flags only `POSITION`: no forced
//!   re-parent. A leaf inside its margin is left alone; one that leaves it is handled as any
//!   moved collider (updated in place, re-inserted by SAH in a small batch, or covered by a
//!   full refit; rapier `update.rs:139,288`). The body is kept (same bodies, same digest).
//!   Switched off, the capsules are attached to the body as before.
//!
//! Exact ties (docs/spec-notes/physics.md §5.1): a first-hit `ray`/`sweep` whose two
//! candidates have the same time of impact (coincident or mirrored capsules) used to return
//! the first in tree-traversal order, so the two representations could pick different
//! winners [observed: `cargo test -p fnv-phys --test synthetic hitvol`, 2026-11-03]. Since
//! #1459 ties are broken by owner (form id, layer, part), then segment (the capsule's index
//! in the parts list, stored with `Owner::encode_segment`), then the hit's geometry, so
//! both representations, and any tree history, give the same answer [design, #1459].

use crate::world::{Owner, PhysWorld};
use crate::{layers, BodyState};
use rapier3d::math::{Pose, Rotation};
use rapier3d::prelude::*;

/// A capsule standing on `feet`: `height` from the bottom of the lower cap to the top of
/// the upper cap, game units. With parts, the actor's overall extent.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct HitVolume {
    pub feet: [f32; 3],
    pub radius: f32,
    pub height: f32,
    pub dead: bool,
}

impl HitVolume {
    fn layer(&self) -> u8 {
        if self.dead {
            layers::DEAD_BIP
        } else {
            layers::BIPED
        }
    }

    /// Whether every size and position is finite (a broken skeleton or record can give
    /// NaN, which must not reach rapier).
    pub fn is_finite(&self) -> bool {
        self.feet.iter().all(|v| v.is_finite()) && self.radius.is_finite() && self.height.is_finite()
    }

    /// Centre of the capsule, game units.
    pub fn center(&self) -> [f32; 3] {
        let h = self.height.max(2.0 * self.radius);
        [self.feet[0], self.feet[1], self.feet[2] + h / 2.0]
    }
}

/// One body part's capsule: the segment `a`–`b` (game space) swept by `radius`. `part`
/// is the index of the part in its body part data (BPTD).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct PartCapsule {
    pub part: u8,
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub radius: f32,
}

impl PartCapsule {
    /// Whether its segment and radius are finite.
    pub fn is_finite(&self) -> bool {
        self.a.iter().chain(&self.b).all(|v| v.is_finite()) && self.radius.is_finite()
    }

    /// Centre of the part capsule segment, game units.
    pub fn center(&self) -> [f32; 3] {
        [(self.a[0] + self.b[0]) * 0.5, (self.a[1] + self.b[1]) * 0.5, (self.a[2] + self.b[2]) * 0.5]
    }
}

/// An oriented hit box in game units, centered at `center` with strictly positive
/// `half_extents` and unit-length quaternion `rotation` in `[x, y, z, w]` order
/// (matching `glam` / `rapier3d`). Used for creature `BSBound` spell volumes without
/// altering vertical capsule `HitVolume` callers.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct HitBox {
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
    /// Rotation quaternion in `[x, y, z, w]` order.
    pub rotation: [f32; 4],
    pub dead: bool,
}

impl HitBox {
    fn layer(&self) -> u8 {
        if self.dead {
            layers::DEAD_BIP
        } else {
            layers::BIPED
        }
    }

    /// Normalize the `[x, y, z, w]` quaternion if all components are finite and non-zero.
    pub fn normalized_rotation(&self) -> Option<[f32; 4]> {
        if !self.rotation.iter().all(|v| v.is_finite()) {
            return None;
        }
        let q = self.rotation;
        let norm_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
        if !norm_sq.is_finite() || norm_sq <= 1e-12 {
            return None;
        }
        let inv = norm_sq.sqrt().recip();
        Some([q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv])
    }

    /// Whether center, half-extents (strictly positive), and `[x, y, z, w]` rotation are valid.
    pub fn is_finite(&self) -> bool {
        self.center.iter().all(|v| v.is_finite())
            && self.half_extents.iter().all(|v| v.is_finite() && *v > 0.0)
            && self.normalized_rotation().is_some()
    }
}

/// Whether two hit boxes are the same to the bit.
fn same_box(a: &HitBox, b: &HitBox) -> bool {
    a.center.map(f32::to_bits) == b.center.map(f32::to_bits)
        && a.half_extents.map(f32::to_bits) == b.half_extents.map(f32::to_bits)
        && a.rotation.map(f32::to_bits) == b.rotation.map(f32::to_bits)
        && a.dead == b.dead
}

/// The part index of a whole-actor capsule.
pub const WHOLE: u8 = u8::MAX;

/// An actor's body and its colliders.
#[derive(Debug, Clone)]
pub(crate) struct ActorBody {
    body: RigidBodyHandle,
    volume: HitVolume,
    /// Present only for oriented box actors set via [`PhysWorld::set_actor_box`].
    /// When `Some`, [`PhysWorld::actor_volume`] returns `None`.
    box_volume: Option<HitBox>,
    /// (collider, part, half segment length, radius); one with [`WHOLE`] for the single
    /// capsule or box.
    colliders: Vec<(ColliderHandle, u8, f32, f32)>,
    /// The part capsules of the last [`PhysWorld::set_actor_parts`] that wrote them (empty
    /// after [`PhysWorld::set_actor_volume`] or [`PhysWorld::set_actor_box`]): a call with
    /// bit-identical ones writes nothing.
    parts: Vec<PartCapsule>,
    /// Its colliders belong to no body ([`PhysWorld::set_standalone_hit_volumes`] when the
    /// actor's body was made).
    standalone: bool,
}

/// Whether two volumes are the same to the bit (`PartialEq` would take -0.0 for 0.0).
fn same_volume(a: &HitVolume, b: &HitVolume) -> bool {
    a.feet.map(f32::to_bits) == b.feet.map(f32::to_bits) && a.radius.to_bits() == b.radius.to_bits() && a.height.to_bits() == b.height.to_bits() && a.dead == b.dead
}

/// Whether two lists of part capsules are the same to the bit.
fn same_parts(a: &[PartCapsule], b: &[PartCapsule]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| x.part == y.part && x.a.map(f32::to_bits) == y.a.map(f32::to_bits) && x.b.map(f32::to_bits) == y.b.map(f32::to_bits) && x.radius.to_bits() == y.radius.to_bits())
}

/// In no group and colliding with none: queries (whose filter has no groups) still see it.
pub(crate) const NO_CONTACTS: InteractionGroups = InteractionGroups::new(Group::NONE, Group::NONE, InteractionTestMode::And);

/// Shapes are rebuilt only when their size changes by more than this, game units.
const RESIZE: f32 = 0.5;

impl PhysWorld {
    fn actor_body(&mut self, form_id: u32, v: HitVolume) -> RigidBodyHandle {
        let k = self.k;
        let f = Vector::new(v.feet[0], v.feet[1], v.feet[2]) * k;
        if let Some(a) = self.actors.get(&form_id) {
            let b = a.body;
            if let Some(body) = self.w.bodies.get_mut(b) {
                body.set_translation(f, true);
            }
            return b;
        }
        let owner = Owner::Actor { form_id, layer: v.layer(), part: WHOLE };
        let body = self.insert_body(RigidBodyBuilder::kinematic_position_based().translation(f).user_data(owner.encode()));
        let standalone = self.standalone_hit_volumes;
        self.actors.insert(form_id, ActorBody { body, volume: v, box_volume: None, colliders: Vec::new(), parts: Vec::new(), standalone });
        body
    }

    /// Replace an actor's colliders when their number, parts, or capsule/box kind differ.
    fn ensure_colliders(&mut self, form_id: u32, want: &[(u8, f32, f32)]) {
        let Some(a) = self.actors.get(&form_id) else { return };
        let same = a.box_volume.is_none()
            && a.colliders.len() == want.len()
            && a.colliders.iter().zip(want).all(|(c, w)| c.1 == w.0);
        if same {
            return;
        }
        let (body, standalone) = (a.body, a.standalone);
        let old: Vec<ColliderHandle> = a.colliders.iter().map(|c| c.0).collect();
        for c in old {
            self.w.remove_collider(c);
        }
        let k = self.k;
        // A standalone collider starts where an attached one would: rapier places a new
        // attached collider at `body pose * local pose`, the local pose being the identity
        // here [design: rapier3d 0.36.0 `dynamics/rigid_body_components.rs:1242`].
        let start = self.w.bodies.get(body).map(|b| *b.position() * Pose::IDENTITY);
        let mut cols = Vec::new();
        for &(part, half, radius) in want {
            let co = ColliderBuilder::capsule_z(half * k, radius.max(1.0) * k).collision_groups(NO_CONTACTS).solver_groups(NO_CONTACTS);
            let h = match (standalone, start) {
                (true, Some(pose)) => self.w.insert_collider(co.position(pose), None),
                _ => self.w.insert_collider(co, Some(body)),
            };
            cols.push((h, part, half, radius));
        }
        if let Some(a) = self.actors.get_mut(&form_id) {
            a.colliders = cols;
        }
        // New or replaced hit-volume colliders must go through a full broad-phase
        // registration pass on the next cast/step without altering `DirtyBy::HitVolume`
        // skip semantics for character controllers and no-hitvol queries [design].
        self.hitvol_colliders_changed = true;
    }

    /// Add the single hit capsule of actor reference `form_id`, or move and resize it
    /// (nothing changes when `v` is what it already is). Clears any prior oriented box.
    pub fn set_actor_volume(&mut self, form_id: u32, v: HitVolume) {
        // A non-finite volume is ignored: the actor keeps the one it had (or none).
        if !v.is_finite() {
            return;
        }
        if self.actors.get(&form_id).is_some_and(|a| a.box_volume.is_none() && a.parts.is_empty() && same_volume(&a.volume, &v) && a.colliders.len() == 1 && a.colliders[0].1 == WHOLE) {
            self.count_hitvol_writes(0, 1);
            return;
        }
        let k = self.k;
        let radius = v.radius.max(1.0);
        let half = (v.height.max(2.0 * radius) / 2.0 - radius).max(0.0);
        let body_handle = self.actor_body(form_id, v);
        if let Some(body) = self.w.bodies.get_mut(body_handle) {
            body.set_rotation(Rotation::IDENTITY, true);
        }
        self.ensure_colliders(form_id, &[(WHOLE, half, radius)]);
        let owner = Owner::Actor { form_id, layer: v.layer(), part: WHOLE }.encode();
        let c = v.center();
        let local = Pose::from_translation((Vector::new(c[0], c[1], c[2]) - Vector::new(v.feet[0], v.feet[1], v.feet[2])) * k);
        let a = self.actors.get_mut(&form_id).expect("added");
        a.volume = v;
        a.box_volume = None;
        a.parts.clear();
        let (body, standalone) = (a.body, a.standalone);
        let (h, _, old_half, old_r) = a.colliders[0];
        a.colliders[0].2 = half;
        a.colliders[0].3 = radius;
        if let Some(co) = self.w.colliders.get_mut(h) {
            co.user_data = owner;
            self.hitvol_pending.push((h, body, local));
            if !standalone {
                co.set_position_wrt_parent(local);
            }
            if (old_half - half).abs() > RESIZE || (old_r - radius).abs() > RESIZE {
                co.set_shape(SharedShape::capsule_z(half * k, radius * k));
            }
        }
        self.count_hitvol_colliders(1);
        self.count_hitvol_writes(1, 0);
        self.mark_dirty(crate::world::DirtyBy::HitVolume);
    }

    /// One capsule per body part (step C8): `v` is the actor's overall extent (its body
    /// stands at `v.feet`); each part's capsule is placed on its segment.
    /// Parts whose segment or radius is not finite are left out.
    pub fn set_actor_parts(&mut self, form_id: u32, v: HitVolume, parts: &[PartCapsule]) {
        let finite: Vec<PartCapsule>;
        let parts = if parts.iter().all(PartCapsule::is_finite) {
            parts
        } else {
            finite = parts.iter().filter(|p| p.is_finite()).copied().collect();
            &finite[..]
        };
        if parts.is_empty() || !v.is_finite() {
            return self.set_actor_volume(form_id, v);
        }
        // Counted as before the skip below existed: every capsule handed in.
        self.count_hitvol_colliders(parts.len());
        // Bit-identical to the last write: nothing to write, nothing dirtied.
        if self.actors.get(&form_id).is_some_and(|a| same_volume(&a.volume, &v) && same_parts(&a.parts, parts) && a.colliders.len() == parts.len()) {
            self.count_hitvol_writes(0, parts.len() as u64);
            return;
        }
        let k = self.k;
        let feet = Vector::new(v.feet[0], v.feet[1], v.feet[2]);
        let want: Vec<(u8, f32, f32)> = parts
            .iter()
            .map(|p| {
                let len = (Vector::from(p.b) - Vector::from(p.a)).length();
                (p.part, (len / 2.0).max(0.0), p.radius)
            })
            .collect();
        let body_handle = self.actor_body(form_id, v);
        if let Some(body) = self.w.bodies.get_mut(body_handle) {
            body.set_rotation(Rotation::IDENTITY, true);
        }
        self.ensure_colliders(form_id, &want);
        let layer = v.layer();
        let a = self.actors.get_mut(&form_id).expect("added");
        a.volume = v;
        a.box_volume = None;
        a.parts.clear();
        a.parts.extend_from_slice(parts);
        let (body, standalone) = (a.body, a.standalone);
        for (i, p) in parts.iter().enumerate() {
            let (h, _, old_half, old_r) = a.colliders[i];
            let (pa, pb) = (Vector::from(p.a), Vector::from(p.b));
            let mid = (pa + pb) * 0.5;
            let dir = (pb - pa).try_normalize().unwrap_or(Vector::Z);
            let local = Pose::from_parts((mid - feet) * k, Rotation::from_rotation_arc(Vector::Z, dir));
            let half = want[i].1;
            a.colliders[i].2 = half;
            a.colliders[i].3 = p.radius;
            if let Some(co) = self.w.colliders.get_mut(h) {
                co.user_data = Owner::Actor { form_id, layer, part: p.part }.encode_segment(i as u16);
                self.hitvol_pending.push((h, body, local));
                if !standalone {
                    co.set_position_wrt_parent(local);
                }
                if (old_half - half).abs() > RESIZE || (old_r - p.radius).abs() > RESIZE {
                    co.set_shape(SharedShape::capsule_z(half * k, p.radius.max(1.0) * k));
                }
            }
        }
        self.count_hitvol_writes(parts.len() as u64, 0);
        self.mark_dirty(crate::world::DirtyBy::HitVolume);
    }

    /// Add an oriented hit box for actor reference `form_id`, or move/resize it.
    /// Returns `false` (and leaves existing state untouched) when `b` is invalid.
    /// Clears any prior capsule/part state; [`PhysWorld::actor_volume`] returns `None`
    /// while a box is installed.
    pub fn set_actor_box(&mut self, form_id: u32, b: HitBox) -> bool {
        let Some(q) = b.normalized_rotation() else {
            return false;
        };
        if !b.center.iter().all(|v| v.is_finite()) || !b.half_extents.iter().all(|v| v.is_finite() && *v > 0.0) {
            return false;
        }
        let norm = HitBox { rotation: q, ..b };
        if self.actors.get(&form_id).is_some_and(|a| {
            a.box_volume.is_some_and(|cur| same_box(&cur, &norm)) && a.colliders.len() == 1 && a.colliders[0].1 == WHOLE
        }) {
            self.count_hitvol_writes(0, 1);
            return true;
        }
        let k = self.k;
        let center_w = Vector::new(norm.center[0], norm.center[1], norm.center[2]) * k;
        let rot = Rotation::from_xyzw(q[0], q[1], q[2], q[3]);
        let body_pose = Pose::from_parts(center_w, rot);
        let owner = Owner::Actor { form_id, layer: norm.layer(), part: WHOLE }.encode();
        let (body, standalone, need_rebuild) = if let Some(a) = self.actors.get(&form_id) {
            let need_rebuild = a.box_volume.is_none() || a.colliders.len() != 1 || a.colliders[0].1 != WHOLE;
            (a.body, a.standalone, need_rebuild)
        } else {
            let body = self.insert_body(
                RigidBodyBuilder::kinematic_position_based()
                    .pose(body_pose)
                    .user_data(owner),
            );
            let standalone = self.standalone_hit_volumes;
            let dummy = HitVolume { feet: [0.0; 3], radius: 0.0, height: 0.0, dead: norm.dead };
            self.actors.insert(
                form_id,
                ActorBody { body, volume: dummy, box_volume: Some(norm), colliders: Vec::new(), parts: Vec::new(), standalone },
            );
            (body, standalone, true)
        };
        if let Some(rb) = self.w.bodies.get_mut(body) {
            rb.set_position(body_pose, true);
        }
        let [hx, hy, hz] = norm.half_extents;
        if need_rebuild {
            let old: Vec<ColliderHandle> = self.actors[&form_id].colliders.iter().map(|c| c.0).collect();
            for c in old {
                self.w.remove_collider(c);
            }
            let co = ColliderBuilder::cuboid(hx * k, hy * k, hz * k)
                .user_data(owner)
                .collision_groups(NO_CONTACTS)
                .solver_groups(NO_CONTACTS);
            let h = if standalone {
                self.w.insert_collider(co.position(body_pose), None)
            } else {
                self.w.insert_collider(co, Some(body))
            };
            if let Some(a) = self.actors.get_mut(&form_id) {
                a.colliders = vec![(h, WHOLE, hx, hy)];
            }
            self.hitvol_colliders_changed = true;
        } else if let Some(a) = self.actors.get_mut(&form_id) {
            let (h, _, old_hx, old_hy) = a.colliders[0];
            let old_hz = a.box_volume.map_or(0.0, |old| old.half_extents[2]);
            a.colliders[0].2 = hx;
            a.colliders[0].3 = hy;
            if let Some(co) = self.w.colliders.get_mut(h) {
                co.user_data = owner;
                if (old_hx - hx).abs() > RESIZE || (old_hy - hy).abs() > RESIZE || (old_hz - hz).abs() > RESIZE {
                    co.set_shape(SharedShape::cuboid(hx * k, hy * k, hz * k));
                }
            }
        }
        let h = self.actors[&form_id].colliders[0].0;
        if let Some(a) = self.actors.get_mut(&form_id) {
            a.box_volume = Some(norm);
            a.parts.clear();
        }
        if !standalone {
            if let Some(co) = self.w.colliders.get_mut(h) {
                co.set_position_wrt_parent(Pose::IDENTITY);
            }
        }
        self.hitvol_pending.push((h, body, Pose::IDENTITY));
        self.count_hitvol_colliders(1);
        self.count_hitvol_writes(1, 0);
        self.mark_dirty(crate::world::DirtyBy::HitVolume);
        true
    }

    /// Whether this ray (in Rapier world units) can intersect any current query-only actor
    /// hit volume, evaluated directly from the latest submitted actor bounds even before
    /// pending hit-volume poses are flushed into the Rapier query tree [design].
    pub(crate) fn ray_may_hit_volume(&self, ray: &Ray, reach: f32, filter: &crate::Filter) -> bool {
        let k = self.k;
        self.actors.iter().any(|(&id, a)| {
            if let Some(b) = a.box_volume {
                if filter.exclude_layers.contains(b.layer())
                    || filter.exclude.contains(&Owner::Actor { form_id: id, layer: b.layer(), part: WHOLE }.key())
                {
                    return false;
                }
                let q = b.rotation;
                let rot = Rotation::from_xyzw(q[0], q[1], q[2], q[3]);
                let m = Matrix::from_quat(rot);
                let he = Vector::new(b.half_extents[0], b.half_extents[1], b.half_extents[2]) * k;
                let ext = Vector::new(
                    m.x_axis.x.abs() * he.x + m.y_axis.x.abs() * he.y + m.z_axis.x.abs() * he.z,
                    m.x_axis.y.abs() * he.x + m.y_axis.y.abs() * he.y + m.z_axis.y.abs() * he.z,
                    m.x_axis.z.abs() * he.x + m.y_axis.z.abs() * he.y + m.z_axis.z.abs() * he.z,
                );
                let c = Vector::new(b.center[0], b.center[1], b.center[2]) * k;
                let mins = c - ext;
                let maxs = c + ext;
                let margin = mins.abs().max(maxs.abs()) * (8.0 * f32::EPSILON) + Vector::splat(0.001);
                return Aabb::new(mins - margin, maxs + margin).intersects_local_ray(ray, reach);
            }
            if filter.exclude_layers.contains(a.volume.layer())
                || filter.exclude.contains(&Owner::Actor { form_id: id, layer: a.volume.layer(), part: WHOLE }.key())
            {
                return false;
            }
            let f = a.volume.feet;
            let r = a.volume.radius.max(1.0);
            let h = a.volume.height.max(2.0 * r);
            let mut mins = Vector::new(f[0] - r, f[1] - r, f[2]) * k;
            let mut maxs = Vector::new(f[0] + r, f[1] + r, f[2] + h) * k;
            for p in &a.parts {
                let pr = p.radius.max(1.0);
                let pa = Vector::new(p.a[0], p.a[1], p.a[2]);
                let pb = Vector::new(p.b[0], p.b[1], p.b[2]);
                let lo = (pa.min(pb) - Vector::splat(pr)) * k;
                let hi = (pa.max(pb) + Vector::splat(pr)) * k;
                mins = mins.min(lo);
                maxs = maxs.max(hi);
            }
            let margin = mins.abs().max(maxs.abs()) * (8.0 * f32::EPSILON) + Vector::splat(0.001);
            Aabb::new(mins - margin, maxs + margin).intersects_local_ray(ray, reach)
        })
    }

    /// Remove an actor's hit volume (it left the loaded area or was disabled).
    pub fn remove_actor_volume(&mut self, form_id: u32) -> bool {
        let Some(a) = self.actors.remove(&form_id) else { return false };
        // Standalone colliders go with it (attached ones go with the body).
        if a.standalone {
            for c in &a.colliders {
                self.w.remove_collider(c.0);
            }
        }
        self.remove_body(a.body);
        true
    }

    /// Whether actors whose hit volume is made from now on get colliders of no body (on, the
    /// default; see the module notes) or colliders attached to the actor's body (off, the
    /// representation before 2026-11-03). Actors that already have one keep theirs.
    pub fn set_standalone_hit_volumes(&mut self, on: bool) {
        self.standalone_hit_volumes = on;
    }

    /// Whether new actors' hit volumes get colliders of no body
    /// ([`PhysWorld::set_standalone_hit_volumes`]).
    pub fn standalone_hit_volumes(&self) -> bool {
        self.standalone_hit_volumes
    }

    /// Place the standalone capsules written since the last refresh or step where rapier
    /// would place them attached: `body pose * local pose`, with the body's pose now, the
    /// product rapier forms for an attached collider at that point
    /// [design: rapier3d 0.36.0 `pipeline/user_changes.rs:24`,
    /// `dynamics/rigid_body_components.rs:1274`].
    pub(crate) fn flush_hit_volumes(&mut self) {
        if self.hitvol_pending.is_empty() {
            return;
        }
        let _span = tracing::info_span!("phys::hitvol_flush").entered();
        let mut pending = std::mem::take(&mut self.hitvol_pending);
        for (c, b, local) in pending.drain(..) {
            let Some(body) = self.w.bodies.get(b) else { continue };
            let pose = *body.position() * local;
            if let Some(co) = self.w.colliders.get_mut(c) {
                // Attached colliders are positioned by rapier's `handle_user_changes_to_colliders`
                // from their `PARENT` flag; only standalone ones need an explicit `set_position`.
                if co.parent().is_none() {
                    co.set_position(pose);
                }
            }
        }
        self.hitvol_pending = pending;
    }

    /// Fast O(k log N) broad-phase-only refresh for `NO_CONTACTS` actor hit volumes (both
    /// standalone and attached): updates each pending collider's world pose and propagates
    /// its AABB directly in `broad_phase` via `BroadPhaseBvh::set_aabb`, avoiding a full
    /// zero-dt narrow-phase and island pass when only existing hit volumes moved [design].
    /// Applying the same path to both representations also avoids a zero-dt `detect()`
    /// narrow-phase pass refreshing `contact_recycling` state for dynamic bodies on only
    /// one side. Returns `false` if colliders were added/replaced, the BVH is not built
    /// yet, or a non-finite AABB requires the normal `detect()` / quarantine path.
    pub(crate) fn flush_hit_volumes_fast(&mut self) -> bool {
        if self.hitvol_colliders_changed
            || self.hitvol_pending.is_empty()
            || self.w.query_pipeline_with_filter(QueryFilter::default()).bvh.is_empty()
        {
            return false;
        }
        let _span = tracing::info_span!("phys::hitvol_flush_fast").entered();
        let mut pending = std::mem::take(&mut self.hitvol_pending);
        let mut ok = true;
        for &(c, b, local) in &pending {
            let Some(body) = self.w.bodies.get(b) else { continue };
            let pose = *body.position() * local;
            if let Some(co) = self.w.colliders.get_mut(c) {
                co.set_position(pose);
                let aabb = co.compute_broad_phase_aabb(&self.w.integration_parameters, &self.w.bodies);
                if !(aabb.mins.is_finite() && aabb.maxs.is_finite()) {
                    ok = false;
                    break;
                }
                self.w.broad_phase.set_aabb(&self.w.integration_parameters, c, aabb);
            }
        }
        if ok {
            pending.clear();
            self.hitvol_pending = pending;
            true
        } else {
            self.hitvol_pending = pending;
            false
        }
    }

    /// The actors that have a hit volume, by FormID.
    pub fn actor_volumes(&self) -> impl Iterator<Item = u32> + '_ {
        self.actors.keys().copied()
    }

    /// An actor's capsule hit volume (its overall extent) as last set.
    /// Returns `None` when the actor uses an oriented box ([`PhysWorld::actor_box`]).
    pub fn actor_volume(&self, form_id: u32) -> Option<HitVolume> {
        self.actors
            .get(&form_id)
            .filter(|a| a.box_volume.is_none())
            .map(|a| a.volume)
    }

    /// An actor's oriented hit box as last set via [`PhysWorld::set_actor_box`].
    pub fn actor_box(&self, form_id: u32) -> Option<HitBox> {
        self.actors.get(&form_id).and_then(|a| a.box_volume)
    }

    /// How many part capsules an actor has (0 with the single capsule or box).
    pub fn actor_part_count(&self, form_id: u32) -> usize {
        self.actors.get(&form_id).map_or(0, |a| a.colliders.iter().filter(|c| c.1 != WHOLE).count())
    }

    /// A point to aim at on an actor: the center of its oriented box when present,
    /// else the centre of its widest part capsule (the torso of a person), else the
    /// middle of its capsule. Game units.
    ///
    /// Reads directly from the submitted `box_volume`/`parts` rather than Rapier collider
    /// positions so standalone hit volumes stay accurate before the next `flush_hit_volumes()` pass.
    pub fn actor_aim_point(&self, form_id: u32) -> Option<[f32; 3]> {
        let a = self.actors.get(&form_id)?;
        if let Some(b) = a.box_volume {
            return Some(b.center);
        }
        let widest = a.parts.iter().filter(|p| p.part != WHOLE).reduce(|best, p| if p.radius > best.radius { p } else { best });
        Some(widest.map_or_else(|| a.volume.center(), PartCapsule::center))
    }

    /// The centres of an actor's body part capsules, widest first (none without parts),
    /// game units.
    pub fn actor_part_centers(&self, form_id: u32) -> Vec<[f32; 3]> {
        let Some(a) = self.actors.get(&form_id) else { return Vec::new() };
        let mut caps: Vec<(f32, [f32; 3])> = a.parts.iter().filter(|p| p.part != WHOLE).map(|p| (p.radius, p.center())).collect();
        caps.sort_by(|x, y| y.0.total_cmp(&x.0));
        caps.into_iter().map(|c| c.1).collect()
    }

    /// The centre of an actor's first capsule for body part `part`, game units.
    pub fn actor_part_center(&self, form_id: u32, part: u8) -> Option<[f32; 3]> {
        let p = self.actors.get(&form_id)?.parts.iter().find(|p| p.part == part && part != WHOLE)?;
        Some(p.center())
    }

    /// The body state of an actor's hit volume.
    pub fn actor_volume_state(&self, form_id: u32) -> Option<BodyState> {
        let a = self.actors.get(&form_id)?;
        Some(crate::world::body_state(&self.w.bodies[a.body], self.k))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PhysParams;

    #[test]
    fn hit_box_rotation_isolation_and_validation() {
        use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};
        for standalone in [true, false] {
            let mut w = PhysWorld::new(PhysParams::default());
            w.set_standalone_hit_volumes(standalone);
            let id = 0x100;
            let invalid_cases = [
                HitBox { center: [0.0; 3], half_extents: [0.0, 20.0, 20.0], rotation: [0.0, 0.0, 0.0, 1.0], dead: false },
                HitBox { center: [0.0; 3], half_extents: [20.0, -1.0, 20.0], rotation: [0.0, 0.0, 0.0, 1.0], dead: false },
                HitBox { center: [f32::NAN, 0.0, 0.0], half_extents: [20.0; 3], rotation: [0.0, 0.0, 0.0, 1.0], dead: false },
                HitBox { center: [0.0; 3], half_extents: [20.0; 3], rotation: [0.0; 4], dead: false },
            ];
            for bad in invalid_cases {
                assert!(!w.set_actor_box(id, bad));
                assert!(w.actor_box(id).is_none());
            }

            // Low/wide Baliwog-like box: half [28.8, 76.2, 24.0], center z=24.0 (top=48.0, no capsule inflation!).
            for yaw in [FRAC_PI_2, FRAC_PI_4] {
                let (s, c) = (yaw * 0.5).sin_cos();
                let q = [0.0, 0.0, s, c]; // explicit [x, y, z, w]
                let hb = HitBox { center: [0.0, 0.0, 24.0], half_extents: [28.8, 76.2, 24.0], rotation: q, dead: false };
                assert!(w.set_actor_box(id, hb));
                assert!(w.actor_volume(id).is_none(), "actor_volume must return None for box actors");
                let got = w.actor_box(id).unwrap();
                assert_eq!(got.center, hb.center);
                assert_eq!(got.half_extents, hb.half_extents);
                assert_eq!(got.dead, hb.dead);
                assert!(got.rotation.iter().zip(hb.rotation).all(|(a, b)| (a - b).abs() < 1e-6));
                assert_eq!(w.actor_aim_point(id), Some([0.0, 0.0, 24.0]));
                w.update_queries();
                let q_pipe = w.queries();
                // Along rotated local Y axis (long half-extent 76.2): ray from 120u toward origin hits near 76.2.
                let (sy, cy) = yaw.sin_cos();
                let long_dir = [-sy, cy, 0.0];
                let long_from = [sy * 120.0, -cy * 120.0, 24.0];
                let hit_long = q_pipe.ray(long_from, long_dir, 200.0, &crate::Filter::default());
                assert!(hit_long.is_some(), "standalone={standalone} yaw={yaw} should hit long axis");
                assert!((hit_long.unwrap().distance - (120.0 - 76.2)).abs() < 1.0);
                // Parallel ray shifted beyond rotated narrow half-extent (28.8 -> 40.0) misses completely.
                let side_x = cy * 40.0;
                let side_y = sy * 40.0;
                let miss_side = q_pipe.ray([long_from[0] + side_x, long_from[1] + side_y, 24.0], long_dir, 200.0, &crate::Filter::default());
                assert!(miss_side.is_none(), "standalone={standalone} yaw={yaw} should miss narrow side");
                // Ray above z=48.0 (e.g. z=52.0, inside an inflated 57.6 capsule!) misses completely.
                let miss_above = q_pipe.ray([long_from[0], long_from[1], 52.0], long_dir, 200.0, &crate::Filter::default());
                assert!(miss_above.is_none(), "standalone={standalone} yaw={yaw} must not inflate above z=48");
            }

            // Dead box switches to DEAD_BIP layer.
            let dead_hb = HitBox { center: [0.0, 0.0, 24.0], half_extents: [28.8, 76.2, 24.0], rotation: [0.0, 0.0, 0.0, 1.0], dead: true };
            assert!(w.set_actor_box(id, dead_hb));
            w.update_queries();
            let hit = w.queries().ray([0.0, -120.0, 24.0], [0.0, 1.0, 0.0], 200.0, &crate::Filter::default()).unwrap();
            assert!(matches!(hit.owner, Owner::Actor { form_id: 0x100, layer, part: WHOLE } if layer == layers::DEAD_BIP));

            // Switching box -> capsule clears box_volume cleanly and replaces collider shape.
            let cap = HitVolume { feet: [0.0; 3], radius: 16.0, height: 100.0, dead: false };
            w.set_actor_volume(id, cap);
            assert!(w.actor_box(id).is_none());
            assert_eq!(w.actor_volume(id), Some(cap));
            w.update_queries();
            let hit_high = w.queries().ray([0.0, -120.0, 80.0], [0.0, 1.0, 0.0], 200.0, &crate::Filter::default());
            assert!(hit_high.is_some(), "capsule should hit z=80");
        }
    }

    #[test]
    fn part_centers_reflect_submitted_parts_before_flush() {
        for standalone in [true, false] {
            let mut w = PhysWorld::new(PhysParams::default());
            w.set_standalone_hit_volumes(standalone);
            let vol = HitVolume { feet: [150.0, 0.0, 30.0], radius: 30.0, height: 160.0, dead: false };
            let head = PartCapsule { part: 0, a: [148.0, 4.0, 117.0], b: [148.0, 4.0, 123.0], radius: 6.0 };
            let torso = PartCapsule { part: 1, a: [150.0, -2.0, 95.0], b: [150.0, -2.0, 105.0], radius: 10.0 };
            let arm = PartCapsule { part: 2, a: [150.0, 12.0, 97.0], b: [150.0, 12.0, 103.0], radius: 10.0 };

            // Without calling `update_queries()` or `step()`, part queries must already return
            // the submitted capsule midpoints rather than the unflushed `feet` origin.
            w.set_actor_parts(0x10, vol, &[head, torso, arm]);
            assert_eq!(w.actor_aim_point(0x10), Some([150.0, -2.0, 100.0]), "standalone={standalone}: widest (tie -> first)");
            assert_eq!(
                w.actor_part_centers(0x10),
                vec![[150.0, -2.0, 100.0], [150.0, 12.0, 100.0], [148.0, 4.0, 120.0]],
                "standalone={standalone}: widest first, stable on ties"
            );
            assert_eq!(w.actor_part_center(0x10, 0), Some([148.0, 4.0, 120.0]));
            assert_eq!(w.actor_part_center(0x10, 1), Some([150.0, -2.0, 100.0]));
            assert_eq!(w.actor_part_center(0x10, WHOLE), None);

            // Moving parts in place updates queries immediately without flushing.
            let moved_head = PartCapsule { part: 0, a: [160.0, 0.0, 127.0], b: [160.0, 0.0, 133.0], radius: 12.0 };
            w.set_actor_parts(0x10, vol, &[moved_head, torso]);
            assert_eq!(w.actor_aim_point(0x10), Some([160.0, 0.0, 130.0]), "standalone={standalone}: moved widest part");
            assert_eq!(w.actor_part_center(0x10, 0), Some([160.0, 0.0, 130.0]));

            // Reverting to a whole-actor volume clears parts and falls back to volume center.
            w.set_actor_volume(0x10, vol);
            assert_eq!(w.actor_aim_point(0x10), Some(vol.center()));
            assert!(w.actor_part_centers(0x10).is_empty());
            assert_eq!(w.actor_part_center(0x10, 0), None);
        }
    }
}
