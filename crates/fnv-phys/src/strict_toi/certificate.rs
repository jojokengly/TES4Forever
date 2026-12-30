//! One-sided separation tests. The dispatcher's closest points can suggest
//! a direction, but only outward-rounded support bounds prove separation.
use super::*;
use std::ops::{Add, Mul, Neg, Sub};

// f32 inputs are exact in f64. Widen each operation by one adjacent
// representable value, never by a guessed world-space distance.
#[derive(Clone, Copy)]
struct Interval(f64, f64);
type Bounds3 = [Interval; 3];
fn exact(x: f64) -> Interval {
    Interval(x, x)
}
fn vec(v: Vector) -> Bounds3 {
    v.to_array().map(|x| exact(f64::from(x)))
}
impl Add for Interval {
    type Output = Self;
    fn add(self, r: Self) -> Self {
        Interval((self.0 + r.0).next_down(), (self.1 + r.1).next_up())
    }
}
impl Neg for Interval {
    type Output = Self;
    fn neg(self) -> Self {
        Interval(-self.1, -self.0)
    }
}
impl Sub for Interval {
    type Output = Self;
    fn sub(self, r: Self) -> Self {
        Interval((self.0 - r.1).next_down(), (self.1 - r.0).next_up())
    }
}
impl Mul for Interval {
    type Output = Self;
    fn mul(self, r: Self) -> Self {
        let a = [self.0 * r.0, self.1 * r.0, self.0 * r.1, self.1 * r.1];
        if !a.iter().all(|x| x.is_finite()) {
            return Interval(f64::NEG_INFINITY, f64::INFINITY);
        }
        Interval(
            a.into_iter().fold(f64::INFINITY, f64::min).next_down(),
            a.into_iter().fold(f64::NEG_INFINITY, f64::max).next_up(),
        )
    }
}
fn dot(a: Bounds3, b: Bounds3) -> Interval {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn plus(a: Bounds3, b: Bounds3) -> Bounds3 {
    std::array::from_fn(|i| a[i] + b[i])
}
fn minus(a: Bounds3, b: Bounds3) -> Bounds3 {
    std::array::from_fn(|i| a[i] - b[i])
}
fn times(a: Bounds3, b: Interval) -> Bounds3 {
    a.map(|x| x * b)
}
fn norm(a: Bounds3) -> Interval {
    Interval(0., dot(a, a).1.sqrt().next_up())
}
fn cross(a: Bounds3, b: Bounds3) -> Bounds3 {
    std::array::from_fn(|i| {
        let j = (i + 1) % 3;
        let k = (i + 2) % 3;
        a[j] * b[k] - a[k] * b[j]
    })
}
// Treat the stored quaternion as a rotation, accounting for its norm.
fn rotate(p: &Pose, v: Bounds3) -> Bounds3 {
    let [x, y, z, w] = p.rotation.to_array().map(|x| exact(f64::from(x)));
    let u = [x, y, z];
    let len = dot(u, u) + w * w;
    let factor = Interval((2. / len.1).next_down(), (2. / len.0).next_up());
    plus(v, times(cross(u, plus(times(v, w), cross(u, v))), factor))
}

// exp(-t [omega]x) applied to the separating direction. For a skew
// generator the exponential is orthogonal. Taylor's integral remainder
// in norm is at most |axis| |omega*t|^N/N!, even for long arcs.
fn inverse_turn(axis: Bounds3, omega: Vector, t: f64) -> Bounds3 {
    if omega == Vector::ZERO {
        return axis;
    }
    let a = times(vec(omega), exact(-t));
    let mut term = axis;
    let mut sum = axis;
    let mut error = norm(axis);
    let mag = norm(a);
    for k in 1..=40 {
        let recip = 1. / f64::from(k);
        let div = Interval(recip.next_down(), recip.next_up());
        error = error * mag * div;
        if k < 40 {
            term = times(cross(a, term), div);
            sum = plus(sum, term);
        }
    }
    sum.map(|s| s + Interval(-error.1, error.1))
}

pub(super) struct Bound {
    points: Vec<Bounds3>,
    radius: Interval,
    center: Bounds3,
    travel: Bounds3,
    omega: Vector,
    extent: Interval,
}

impl Bound {
    pub(super) fn new(
        shape: &dyn Geometry,
        m: &NonlinearRigidMotion,
    ) -> Result<Self, StrictQueryError> {
        use rapier3d::parry::shape::TypedShape;
        let mut r = 0.;
        let vertices = |v: &[Vector]| {
            if v.len() > MAX_VERTICES {
                Err(BudgetExceeded)
            } else {
                Ok(v.to_vec())
            }
        };
        let pts = match shape.as_typed_shape() {
            TypedShape::Ball(s) => {
                r = s.radius;
                vec![Vector::ZERO]
            }
            TypedShape::Capsule(s) => {
                r = s.radius;
                vec![s.segment.a, s.segment.b]
            }
            TypedShape::Cuboid(s) => (0..8)
                .map(|i| {
                    Vector::from_array(std::array::from_fn(|j| {
                        if i & (1 << j) == 0 {
                            s.half_extents[j]
                        } else {
                            -s.half_extents[j]
                        }
                    }))
                })
                .collect(),
            TypedShape::Triangle(s) => {
                let normal = (s.b - s.a).cross(s.c - s.a);
                if !normal.is_finite() {
                    return Err(NonFinite);
                }
                if normal == Vector::ZERO {
                    return Err(InvalidInput);
                }
                vec![s.a, s.b, s.c]
            }
            TypedShape::ConvexPolyhedron(s) => vertices(s.points())?,
            _ => return Err(Unsupported),
        };
        if !r.is_finite() || pts.iter().any(|p| !p.is_finite()) {
            return Err(NonFinite);
        }
        if pts.is_empty() || r < 0. {
            return Err(InvalidInput);
        }
        let radius = exact(f64::from(r));
        let local = vec(m.local_center);
        let center = plus(vec(m.start.translation), rotate(&m.start, local));
        let points: Vec<_> = pts
            .into_iter()
            .map(|p| rotate(&m.start, minus(vec(p), local)))
            .collect();
        let extent = exact(points.iter().map(|p| norm(*p).1).fold(0., f64::max)) + radius;
        Ok(Self {
            points,
            radius,
            center,
            travel: vec(m.linvel),
            omega: m.angvel,
            extent,
        })
    }
    pub(super) fn envelope(&self) -> Result<Aabb, StrictQueryError> {
        let axes = if self.omega == Vector::ZERO {
            // A terrain triangle may be very far from its local origin.
            // Bound the actual vertices, not a sphere around the cell corner.
            let origin = plus(self.center, times(self.travel, Interval(0., 1.)));
            std::array::from_fn(|i| {
                let lo = self
                    .points
                    .iter()
                    .map(|v| v[i].0)
                    .fold(f64::INFINITY, f64::min);
                let hi = self
                    .points
                    .iter()
                    .map(|v| v[i].1)
                    .fold(f64::NEG_INFINITY, f64::max);
                origin[i] + Interval(lo, hi) + Interval(-self.radius.1, self.radius.1)
            })
        } else {
            plus(self.center, times(self.travel, Interval(0., 1.)))
                .map(|x| x + Interval(-self.extent.1, self.extent.1))
        };
        let lo = Vector::from_array(axes.map(|x| (x.0 as f32).next_down()));
        let hi = Vector::from_array(axes.map(|x| (x.1 as f32).next_up()));
        if !lo.is_finite() || !hi.is_finite() {
            return Err(NonFinite);
        }
        Ok(Aabb::new(lo, hi))
    }
    // Upper support over an entire interval, including rotation between samples.
    fn max(&self, axis: Bounds3, lo: f64, hi: f64) -> f64 {
        let mid = (lo + hi) * 0.5;
        let back = inverse_turn(axis, self.omega, mid);
        let max = self
            .points
            .iter()
            .map(|&p| dot(back, p).1)
            .fold(f64::NEG_INFINITY, f64::max);
        let dt = (exact(mid) - exact(lo)).1.max((exact(hi) - exact(mid)).1);
        let arc = norm(vec(self.omega)) * exact(dt) * self.extent;
        let origin = plus(self.center, times(self.travel, Interval(lo, hi)));
        (dot(axis, origin) + exact(max) + norm(axis) * (self.radius + arc)).1
    }
    pub(super) fn separated(&self, other: &Self, axis: Vector, lo: f64, hi: f64) -> bool {
        let a = vec(axis);
        let gap = exact(self.max(a, lo, hi)) + exact(other.max(a.map(Neg::neg), lo, hi));
        gap.1.is_finite() && gap.1 < 0.
    }
}
