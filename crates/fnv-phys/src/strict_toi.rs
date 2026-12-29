//! Opt-in continuous query for a prescribed rigid motion against a snapshot.
//! No solver trajectory, moving-obstacle motion or contact skin is inferred.
use super::{probe, Filter, Owner, Queries};
use crate::convert::{arr3, vec3};
use fnv_collide::{Iso, Shape};
use rapier3d::{
    math::{Pose, Vector},
    parry::{
        bounding_volume::Aabb,
        query::{self, ClosestPoints, NonlinearRigidMotion, ShapeCastStatus},
        shape::Shape as Geometry,
    },
    prelude::QueryFilter,
};
use StrictQueryError::*;
#[path = "strict_toi/certificate.rs"]
mod certificate;
use certificate::Bound;

const MAX_VERTICES: usize = 256;
const MAX_COLLIDERS: usize = 256;
const MAX_LEAVES: usize = 4096;
const MAX_CHECKS: usize = 8192;
const WIDTH: f32 = 1. / 65536.;

/// Starting reference pose, local pivot, world pivot displacement (game
/// units) and world-axis angular displacement (scaled axis in radians).
#[derive(Debug, Clone)]
pub struct RigidSweep {
    pub start: Iso,
    pub pivot: [f32; 3],
    pub displacement: [f32; 3],
    pub angular: [f32; 3],
}

/// Stable within the authored collider geometry, independent of insertion order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Primitive {
    pub owner: Owner,
    pub segment: u16,
    pub triangle: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ContactTime {
    /// Already intersecting at fraction zero. No contact geometry inferred.
    InitialOverlap,
    /// Clear through lo; intersection witnessed at hi. Point and outward normal
    /// are the obstacle-side cast estimate, not a solver contact manifold.
    Impact {
        lo: f32,
        hi: f32,
        point: [f32; 3],
        normal: [f32; 3],
    },
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StrictToi {
    Clear,
    Hit {
        primitive: Primitive,
        time: ContactTime,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrictQueryError {
    NonFinite,
    InvalidInput,
    Conversion,
    Unsupported,
    Indeterminate,
    BudgetExceeded,
    IncompleteScene,
}

struct Path<'a> {
    motion: NonlinearRigidMotion,
    shape: &'a dyn Geometry,
    bound: Bound,
}
struct Budget {
    leaves: usize,
    checks: usize,
}
fn spend(remaining: &mut usize) -> Result<(), StrictQueryError> {
    *remaining = remaining.checked_sub(1).ok_or(BudgetExceeded)?;
    Ok(())
}

impl Path<'_> {
    fn intersects(
        &self,
        pose: &Pose,
        obstacle: &dyn Geometry,
        t: f32,
    ) -> Result<bool, StrictQueryError> {
        let at = self.motion.position_at_time(t);
        if !at.translation.is_finite() || !at.rotation.is_finite() {
            return Err(NonFinite);
        }
        query::intersection_test(pose, obstacle, &at, self.shape)
            .map(|x| x.intersecting)
            .map_err(|_| Unsupported)
    }

    // Each accepted interval is separated along an independently checked
    // direction. A bad direction can only cost more work, never prove a miss.
    fn certify(
        &self,
        pose: &Pose,
        obstacle: &dyn Geometry,
        stationary: &Bound,
        until: f32,
        budget: &mut Budget,
    ) -> Result<(), StrictQueryError> {
        let mut stack = vec![(0f64, f64::from(until))];
        while let Some((a, b)) = stack.pop() {
            spend(&mut budget.checks)?;
            let mid = (a + b) * 0.5;
            let at = self.motion.position_at_time(mid as f32);
            if !at.translation.is_finite() || !at.rotation.is_finite() {
                return Err(NonFinite);
            }
            // Face axes avoid subtracting nearly coincident witnesses at contact.
            if [Vector::X, Vector::Y, Vector::Z].into_iter().any(|axis| {
                let n = at.rotation * axis;
                stationary.separated(&self.bound, n, a, b)
                    || stationary.separated(&self.bound, -n, a, b)
            }) {
                continue;
            }
            let dir = match query::closest_points(pose, obstacle, &at, self.shape, f32::MAX)
                .map_err(|_| Unsupported)?
            {
                ClosestPoints::WithinMargin(p, q) => q - p,
                _ => return Err(Indeterminate),
            };
            if !dir.is_finite() {
                return Err(NonFinite);
            }
            if stationary.separated(&self.bound, dir, a, b) {
                continue;
            }
            if mid <= a || mid >= b || (a as f32) == (b as f32) {
                return Err(Indeterminate);
            }
            stack.push((mid, b));
            stack.push((a, mid));
        }
        Ok(())
    }

    fn leaf(
        &self,
        pose: Pose,
        obstacle: &dyn Geometry,
        budget: &mut Budget,
        k: f32,
    ) -> Result<Option<ContactTime>, StrictQueryError> {
        spend(&mut budget.leaves)?;
        if !pose.translation.is_finite() || !pose.rotation.is_finite() {
            return Err(NonFinite);
        }
        if !pose.rotation.is_normalized() {
            return Err(InvalidInput);
        }
        let fixed = NonlinearRigidMotion::constant_position(pose);
        let stationary = Bound::new(obstacle, &fixed)?;
        let full = self.bound.envelope()?;
        let other = stationary.envelope()?;
        if (0..3).any(|i| full.maxs[i] < other.mins[i] || other.maxs[i] < full.mins[i]) {
            return Ok(None);
        }
        spend(&mut budget.checks)?;
        if self.intersects(&pose, obstacle, 0.)? {
            return Ok(Some(ContactTime::InitialOverlap));
        }
        spend(&mut budget.checks)?;
        let hit =
            query::cast_shapes_nonlinear(&fixed, obstacle, &self.motion, self.shape, 0., 1., true)
                .map_err(|_| Unsupported)?;
        let Some(hit) = hit else {
            self.certify(&pose, obstacle, &stationary, 1., budget)?;
            return Ok(None);
        };
        let t = hit.time_of_impact;
        if !t.is_finite()
            || !hit.witness1.is_finite()
            || !hit.witness2.is_finite()
            || !hit.normal1.is_finite()
            || !hit.normal2.is_finite()
        {
            return Err(NonFinite);
        }
        if hit.status != ShapeCastStatus::Converged || !(0.0..=1.).contains(&t) {
            return Err(Indeterminate);
        }
        spend(&mut budget.checks)?;
        let lo = (t - WIDTH / 2.).max(0.);
        let hi = (t + WIDTH / 2.).min(1.);
        if f64::from(hi) - f64::from(lo) > f64::from(WIDTH)
            || !self.intersects(&pose, obstacle, hi)?
        {
            return Err(Indeterminate);
        }
        self.certify(&pose, obstacle, &stationary, lo, budget)?;
        let point = (pose * hit.witness1) / k;
        let normal = pose.rotation * hit.normal1;
        if !point.is_finite() || !normal.is_finite() {
            return Err(NonFinite);
        }
        let normal = normal.try_normalize().ok_or(Indeterminate)?;
        Ok(Some(ContactTime::Impact {
            lo,
            hi,
            point: arr3(point),
            normal: arr3(normal),
        }))
    }
}

fn choose(mut hits: Vec<(Primitive, ContactTime)>) -> Result<StrictToi, StrictQueryError> {
    use ContactTime::*;
    let low = |c: ContactTime| match c {
        InitialOverlap => 0.,
        Impact { lo, .. } => lo,
    };
    hits.sort_by(|(ka, a), (kb, b)| {
        low(*a)
            .total_cmp(&low(*b))
            .then_with(|| matches!(a, Impact { .. }).cmp(&matches!(b, Impact { .. })))
            .then(ka.cmp(kb))
    });
    let Some(&(primitive, time)) = hits.first() else {
        return Ok(StrictToi::Clear);
    };
    // Only coincident initial overlaps use identity to break a tie.
    // Never pick a winner from overlapping numerical estimates.
    for pair in hits.windows(2) {
        if let Impact { hi, .. } = pair[0].1 {
            if low(pair[1].1) <= hi {
                return Err(Indeterminate);
            }
        }
    }
    Ok(StrictToi::Hit { primitive, time })
}

impl Queries<'_> {
    /// Earliest certified contact in [0,1] for a single convex probe. All
    /// included obstacles remain fixed at their current poses. Use queries(),
    /// not a ray-specific or actor-skipping view. Unsupported or inconclusive
    /// candidates refuse the entire result even if a later hit is known.
    /// Mesh triangles are checked individually. Limits per query are 256
    /// colliders, 4096 leaves, 8192 interval/pair checks, and 256 vertices
    /// per convex hull. No body advances and no contact skin is included.
    /// A clear result covers only this motion, filter and snapshot.
    pub fn strict_rigid_toi(
        &self,
        shape: &Shape,
        m: &RigidSweep,
        filter: &Filter,
    ) -> Result<StrictToi, StrictQueryError> {
        if self.skip_hit_volumes {
            return Err(IncompleteScene);
        }
        let k = self.world.k;
        if !k.is_finite()
            || !m
                .start
                .translation
                .iter()
                .chain(&m.start.rotation)
                .chain(&m.pivot)
                .chain(&m.displacement)
                .chain(&m.angular)
                .all(|x| x.is_finite())
        {
            return Err(NonFinite);
        }
        if k <= 0. {
            return Err(InvalidInput);
        }
        match shape {
            Shape::Compound { .. } | Shape::TriMesh { .. } => return Err(Unsupported),
            Shape::ConvexHull { points } if points.len() < 4 => return Err(InvalidInput),
            Shape::ConvexHull { points } if points.len() > MAX_VERTICES => {
                return Err(BudgetExceeded)
            }
            _ => {}
        }
        let mut finite = true;
        shape.bound_points(&Iso::IDENTITY, &mut |p| finite &= vec3(p).is_finite());
        if !finite {
            return Err(NonFinite);
        }
        let (start, moving) = probe(shape, &m.start, k).map_err(|_| Conversion)?;
        let motion = NonlinearRigidMotion::new(
            start,
            vec3(m.pivot) * k,
            vec3(m.displacement) * k,
            vec3(m.angular),
        );
        if !motion.local_center.is_finite()
            || !motion.linvel.is_finite()
            || !motion.angvel.length().is_finite()
        {
            return Err(NonFinite);
        }
        // The moving shape came from probe(), never a procedural tapered
        // cylinder. A wrapped convex hull retains its original polyhedron.
        let geometry: &dyn Geometry = match moving.as_shape::<crate::hull::Hull>() {
            Some(h) => h.polyhedron(),
            None => moving.as_ref(),
        };
        if !motion.position_at_time(1.).translation.is_finite()
            || !motion.position_at_time(1.).rotation.is_finite()
        {
            return Err(NonFinite);
        }
        let bound = Bound::new(geometry, &motion)?;
        let envelope = bound.envelope()?;
        let path = Path {
            shape: geometry,
            motion,
            bound,
        };
        let world = &self.world.w;
        let qp = world.query_pipeline_with_filter(QueryFilter::default().exclude_sensors());
        // Do not traverse a composite via cast_shape_nonlinear: that API
        // cannot distinguish an unsupported child from a miss. Keep handles
        // out of both the ordering and the result.
        let mut candidates = Vec::new();
        for (_, c) in qp.intersect_aabb_conservative(envelope) {
            let owner = Owner::decode(c.user_data).ok_or(IncompleteScene)?;
            if !filter.accepts(c, &world.bodies) {
                continue;
            }
            if candidates.len() == MAX_COLLIDERS {
                return Err(BudgetExceeded);
            }
            candidates.push((
                Primitive {
                    owner,
                    segment: Owner::segment(c.user_data),
                    triangle: None,
                },
                c,
            ));
        }
        candidates.sort_by_key(|e| e.0);
        if candidates.windows(2).any(|w| w[0].0 == w[1].0) {
            return Err(Indeterminate);
        }
        let mut budget = Budget {
            leaves: MAX_LEAVES,
            checks: MAX_CHECKS,
        };
        let mut hits = Vec::new();
        for (mut key, c) in candidates {
            let pose = *c.position();
            if let Some(mesh) = c.shape().as_trimesh() {
                if mesh.num_triangles() == 0 {
                    return Err(InvalidInput);
                }
                if mesh.num_triangles() > budget.leaves {
                    return Err(BudgetExceeded);
                }
                for (i, triangle) in mesh.triangles().enumerate() {
                    key.triangle = Some(i as u32);
                    if let Some(t) = path.leaf(pose, &triangle, &mut budget, k)? {
                        hits.push((key, t));
                    }
                }
            } else if let Some(t) = path.leaf(pose, c.shape(), &mut budget, k)? {
                hits.push((key, t));
            }
        }
        choose(hits)
    }
}

#[cfg(test)]
#[path = "world_query_strict_tests.rs"]
mod tests;
