//! SpeedTree 4.x TES4 (Oblivion) procedural tree generator (docs/spec-notes/speedtree.md).
//!
//! Keeps Fallout New Vegas's [`crate::generate::generate`] completely untouched while
//! generating Oblivion wood, root flares, branch volume LOD, and leaf-collision crowns
//! directly from `.spt` parameters.

use std::collections::HashMap;

use crate::{FlareLevel, FrondInfo, Geometry, Level, Tree};
use crate::generate::{Leaf, MAX_BRANCHES, MAX_CHILDREN, MAX_LEAVES, MAX_LEVELS, MAX_VERTICES};

type V = [f32; 3];

const GOLDEN: f32 = 2.399_963;

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: V, s: f32) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn norm(a: V) -> V {
    let l = dot(a, a).sqrt();
    if l > 1e-9 {
        scale(a, 1.0 / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}
fn perpendicular(d: V) -> V {
    let other = if d[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    norm(cross(d, other))
}
fn rotate(v: V, axis: V, angle: f32) -> V {
    let (s, c) = angle.sin_cos();
    add(add(scale(v, c), scale(cross(axis, v), s)), scale(axis, dot(axis, v) * (1.0 - c)))
}

/// Deterministic SplitMix64 stream.
struct Rng(u64);

impl Rng {
    fn new(seed: u32) -> Self {
        Self(seed as u64 ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn f(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }
    fn signed(&mut self) -> f32 {
        2.0 * self.f() - 1.0
    }
}

/// Smooth non-clamping SpeedTree 4.x gravity step (tags `6001` scalar + `6017` profile;
/// docs/spec-notes/speedtree.md).
/// Pulls proportional to `sin(theta)` and caps each step to 72% of the remaining polar
/// angle (`[design]` non-clamping step) so high-gravity limbs curve smoothly without
/// snapping to `0.0°` and drooping profiles arch wide. Trunks (`is_trunk`) resist downward
/// gravity more firmly than lateral limbs (`[design]` stiffness weights).
fn apply_gravity(d: V, grav: f32, prof_val: f32, prof_has_neg: bool, is_trunk: bool) -> V {
    if grav.abs() < 1e-6 {
        return d;
    }
    let u_g = if prof_has_neg { prof_val } else { 2.0 * prof_val - 1.0 };
    if u_g.abs() < 1e-6 {
        return d;
    }
    let theta = d[2].clamp(-1.0, 1.0).acos();
    let pi = std::f32::consts::PI;
    if theta < 1e-5 || theta > pi - 1e-5 {
        return d;
    }
    let h = d[0].hypot(d[1]);
    if h < 1e-6 {
        return d;
    }
    let (hx, hy) = (d[0] / h, d[1] / h);
    let w = grav * u_g;
    let s_th = theta.sin();
    let new_theta = if w > 0.0 {
        let ku = if is_trunk { 1.35 } else { 1.15 };
        let step = (ku * w * s_th).min(0.72 * theta);
        theta - step
    } else {
        let rem = pi - theta;
        let kd = if is_trunk { 0.80 } else { 1.45 };
        let step = (kd * (-w) * s_th).min(0.72 * rem);
        theta + step
    };
    let (sn, cs) = new_theta.sin_cos();
    [sn * hx, sn * hy, cs]
}

/// Per-segment disturbance step (tag `6000` variance scaled by curve `y(s)`).
fn apply_disturbance(d: V, dist_deg: f32, rng: &mut Rng, mult: f32) -> V {
    if dist_deg <= 1e-4 {
        return d;
    }
    let p1 = perpendicular(d);
    let p2 = cross(d, p1);
    let a1 = (dist_deg * mult * rng.signed()).to_radians();
    let a2 = (dist_deg * mult * rng.signed()).to_radians();
    norm(rotate(rotate(d, p1, a1), p2, a2))
}

struct BuiltBranch {
    level: usize,
    parent: Option<usize>,
    pts: Vec<V>,
    dirs: Vec<V>,
    s_vals: Vec<f32>,
    rads: Vec<f32>,
    wind_ws: Vec<f32>,
    length: f32,
    r0: f32,
    /// Lateral surface area proxy used by tag 9012/9008 LOD pruning.
    surface_area: f32,
    v_offset: f32,
    flare_seed: u32,
}

struct CandidateLeaf {
    position: V,
    twig_pos: V,
    map: usize,
    size: [f32; 2],
    pivot: [f32; 2],
    bough_id: usize,
    is_blossom: bool,
    wind_weight: f32,
}

fn sample_centerline(
    pts: &[V],
    dirs: &[V],
    s_vals: &[f32],
    rads: &[f32],
    wind_ws: &[f32],
    t: f32,
) -> (V, V, f32, f32) {
    let segs = pts.len().saturating_sub(1);
    if segs == 0 {
        return (pts[0], dirs[0], rads[0], wind_ws[0]);
    }
    let t = t.clamp(0.0, 1.0);
    for k in 0..segs {
        if s_vals[k + 1] >= t || k == segs - 1 {
            let span = (s_vals[k + 1] - s_vals[k]).max(1e-6);
            let a = ((t - s_vals[k]) / span).clamp(0.0, 1.0);
            let p = [
                pts[k][0] + (pts[k + 1][0] - pts[k][0]) * a,
                pts[k][1] + (pts[k + 1][1] - pts[k][1]) * a,
                pts[k][2] + (pts[k + 1][2] - pts[k][2]) * a,
            ];
            let d = norm([
                dirs[k][0] + (dirs[k + 1][0] - dirs[k][0]) * a,
                dirs[k][1] + (dirs[k + 1][1] - dirs[k][1]) * a,
                dirs[k][2] + (dirs[k + 1][2] - dirs[k][2]) * a,
            ]);
            let r = rads[k] + (rads[k + 1] - rads[k]) * a;
            let ww = wind_ws[k] + (wind_ws[k + 1] - wind_ws[k]) * a;
            return (p, d, r, ww);
        }
    }
    (
        *pts.last().unwrap(),
        *dirs.last().unwrap(),
        0.0,
        *wind_ws.last().unwrap_or(&0.0),
    )
}

struct GrowCtx<'a> {
    tree: &'a Tree,
    n_wood: usize,
    size_ratio: f32,
    /// Dedicated geometry RNG stream (wood branches & curvature).
    rng: Rng,
    /// Independent leaf placement RNG stream so foliage toggles never perturb wood.
    leaf_rng: Rng,
    /// Independent blossom/map choice RNG stream so blossom tuning never shifts positions.
    blossom_rng: Rng,
    branches: Vec<BuiltBranch>,
    leaves: Vec<CandidateLeaf>,
    remaining_branches: usize,
}

/// Reference flexibility divisor and upper clamp shared with `tree.wesl` so trunk
/// rings normalize *before* centerline interpolation and child limbs, fronds, and leaves
/// never detach across the saturation boundary.
pub const TES4_WIND_FLEX_REF: f32 = 0.25;
pub const TES4_WIND_WEIGHT_MAX: f32 = 2.5;

/// Normalizes a raw SpeedTree wind weight (`flex * s * flex_profile(s)`) into shader
/// rock units `[0.0, TES4_WIND_WEIGHT_MAX]`.
pub fn normalize_tes4_wind_weight(raw: f32) -> f32 {
    if raw.is_finite() {
        (raw / TES4_WIND_FLEX_REF).clamp(0.0, TES4_WIND_WEIGHT_MAX)
    } else {
        0.0
    }
}

impl<'a> GrowCtx<'a> {
    #[allow(clippy::too_many_arguments)]
    fn grow_branch(
        &mut self,
        li: usize,
        parent_branch: Option<usize>,
        base: V,
        init_dir: V,
        length: f32,
        r0: f32,
        parent_u: f32,
        parent_wind_w: f32,
        parent_bough_id: usize,
    ) {
        if self.remaining_branches == 0 || li >= self.n_wood {
            return;
        }
        self.remaining_branches -= 1;

        let lv = &self.tree.levels[li];
        // Tag 6009 = axial length segments (`segments_around` in legacy FNV struct naming).
        let segs_len = lv.segments_around.clamp(1, 64) as usize;
        let pack = if lv.flare.pack_exp.is_finite() && lv.flare.pack_exp > 0.05 {
            lv.flare.pack_exp.clamp(0.1, 8.0)
        } else {
            1.0
        };
        let grav = {
            let v = lv.curves[1].sample(parent_u, self.rng.f());
            if v.is_finite() { v } else { 0.0 }
        };
        let gp = &lv.gravity_profile;
        let gp_has_neg = gp.min < 0.0;

        // Wind flexibility weights from `.spt` tags `6002` (Flexibility) and `6003`
        // (FlexibilityProfile), normalized into shader rock units `[0, 2.5]` BEFORE
        // centerline interpolation so child branches, fronds, and leaves match the
        // supporting trunk segment identically even when a ring saturates the clamp.
        let flex_base = {
            let v = lv.curves[2].at(0.0);
            if v.is_finite() { v.clamp(0.0, 1.0e3) } else { 0.0 }
        };
        let ring_wind = |s: f32| -> f32 {
            if li == 0 {
                let prof = lv.curves[3].at(s);
                let prof = if prof.is_finite() { prof.clamp(0.0, 2.0) } else { 0.0 };
                normalize_tes4_wind_weight(flex_base * s * prof)
            } else if parent_wind_w.is_finite() {
                parent_wind_w.clamp(0.0, TES4_WIND_WEIGHT_MAX)
            } else {
                0.0
            }
        };

        let mut pts = Vec::with_capacity(segs_len + 1);
        let mut dirs = Vec::with_capacity(segs_len + 1);
        let mut s_vals = Vec::with_capacity(segs_len + 1);
        let mut rads = Vec::with_capacity(segs_len + 1);
        let mut wind_ws = Vec::with_capacity(segs_len + 1);

        pts.push(base);
        dirs.push(init_dir);
        s_vals.push(0.0);
        rads.push(r0 * lv.taper().y(0.0).max(0.0));
        wind_ws.push(ring_wind(0.0));

        let mut cur_p = base;
        let mut cur_d = init_dir;
        let mut surface_area = 0.0f32;

        for i in 1..=segs_len {
            let t_lin = (i - 1) as f32 / segs_len as f32;
            let s_prev = t_lin.powf(pack);
            let s_curr = (i as f32 / segs_len as f32).powf(pack);
            let seg_len = length * (s_curr - s_prev);

            // Sample disturbance (6000) & gravity profile (6017) at packed segment position
            // `s_prev` (docs/spec-notes/speedtree.md). Apply smooth gravity before disturbance
            // (`[design]`) so high-gravity limbs keep natural curvature.
            let is_trunk = li == 0;
            let prof_val = gp.at(s_prev);
            cur_d = apply_gravity(cur_d, grav, prof_val, gp_has_neg, is_trunk);
            let dist_cap = if is_trunk { 22.0 } else { 36.0 };
            let dist_var = if lv.curves[0].variance.is_finite() {
                lv.curves[0].variance.abs()
            } else {
                0.0
            };
            let dist_deg = (dist_var * lv.curves[0].y(s_prev).abs().min(2.0)).min(dist_cap);
            let dist_mult = if i == 1 {
                0.55
            } else if is_trunk {
                0.72
            } else {
                0.90
            };
            cur_d = apply_disturbance(cur_d, dist_deg, &mut self.rng, dist_mult);

            cur_p = add(cur_p, scale(cur_d, seg_len));
            if !cur_p.iter().all(|v| v.is_finite()) {
                break;
            }
            let r_curr = if i == segs_len {
                0.0
            } else {
                (r0 * lv.taper().y(s_curr).clamp(0.0, 100.0)).clamp(0.0, 1.0e3)
            };
            let delta_sa = (rads[i - 1] + r_curr) * seg_len;
            if delta_sa.is_finite() {
                surface_area += delta_sa;
            }

            pts.push(cur_p);
            dirs.push(cur_d);
            s_vals.push(s_curr);
            rads.push(r_curr);
            wind_ws.push(ring_wind(s_curr));
        }

        let branch_id = self.branches.len();
        let bough_id = if li == 1 { branch_id } else { parent_bough_id };
        // Separate deterministic UV stream so toggling `15002` (`tex_rand_v`) never perturbs wood.
        let v_offset = if lv.tex_rand_v {
            Rng::new(self.tree.seed ^ 0x7E4B_A913 ^ (branch_id as u32).wrapping_mul(0x9E37_79B1)).f()
        } else {
            0.0
        };
        let flare_seed = self.tree.flare_seed.wrapping_add((branch_id as u32).wrapping_mul(2654435761));
        let this_branch = if r0 > 0.0 {
            self.branches.push(BuiltBranch {
                level: li,
                parent: parent_branch,
                pts: pts.clone(),
                dirs: dirs.clone(),
                s_vals: s_vals.clone(),
                rads: rads.clone(),
                wind_ws: wind_ws.clone(),
                length,
                r0,
                surface_area,
                v_offset,
                flare_seed,
            });
            Some(branch_id)
        } else {
            parent_branch
        };

        // Spawn children (wood or terminal leaves) BEFORE 9012 branch LOD pruning, because
        // SpeedTree preserves leaves emitted by pruned twigs!
        let freq = if lv.frequency.is_finite() { lv.frequency.max(0.0) } else { 0.0 };
        if freq <= 0.0 {
            return;
        }
        let first = if lv.first.is_finite() { lv.first.clamp(0.0, 1.0) } else { 0.0 };
        let last = if lv.last.is_finite() { lv.last.clamp(first, 1.0) } else { 1.0 };
        let len_norm = length / self.size_ratio.max(1e-4);
        let n_child = (len_norm * freq).round().min(MAX_CHILDREN) as usize;
        if n_child == 0 {
            return;
        }

        if li + 1 < self.n_wood {
            let clv = &self.tree.levels[li + 1];
            let mut az = self.rng.f() * std::f32::consts::TAU;
            for k in 0..n_child {
                if self.remaining_branches == 0 {
                    break;
                }
                let u = ((k as f32 + self.rng.f()) / n_child as f32).clamp(0.0, 1.0);
                let t = first + (last - first) * u;
                let (p, pd, pr, p_wind) = sample_centerline(&pts, &dirs, &s_vals, &rads, &wind_ws, t);
                let c_len_s = clv.length().sample(u, self.rng.f());
                let c_len = (if c_len_s.is_finite() { c_len_s } else { 1e-4 }).clamp(1e-4, 1.0e4) * self.size_ratio;
                let c_rad_s = clv.radius().sample(u, self.rng.f());
                let c_rad_raw = (if c_rad_s.is_finite() { c_rad_s } else { 0.0 }).clamp(0.0, 1.0e3) * self.size_ratio;
                let c_rad = if pr > 0.0 {
                    c_rad_raw.min(0.85 * pr)
                } else {
                    c_rad_raw
                };
                let ang_s = clv.angle().sample(u, self.rng.f());
                let ang_deg = if ang_s.is_finite() { ang_s } else { 45.0 };
                az += GOLDEN + 0.6 * self.rng.signed();
                let ax1 = perpendicular(pd);
                let ax2 = cross(pd, ax1);
                let (sa, ca) = az.sin_cos();
                let rad_dir = add(scale(ax1, ca), scale(ax2, sa));
                let (sar, car) = ang_deg.to_radians().sin_cos();
                let c_dir = norm(add(scale(pd, car), scale(rad_dir, sar)));
                self.grow_branch(li + 1, this_branch, p, c_dir, c_len, c_rad, u, p_wind, bough_id);
            }
        } else if !self.tree.leaf_maps.is_empty() && self.leaves.len() < MAX_LEAVES * 8 {
            let leaf_lv = self.tree.levels.last().unwrap();
            let n_maps = self.tree.leaf_maps.len();
            let has_blossom = self.tree.leaf_maps.iter().any(|m| m.is_blossom);
            let (regular_maps, blossom_maps): (Vec<usize>, Vec<usize>) = if has_blossom {
                (
                    self.tree.leaf_maps.iter().enumerate().filter(|(_, m)| !m.is_blossom).map(|(i, _)| i).collect(),
                    self.tree.leaf_maps.iter().enumerate().filter(|(_, m)| m.is_blossom).map(|(i, _)| i).collect(),
                )
            } else {
                (Vec::new(), Vec::new())
            };
            // Tag 3000 (`blossom_dist`) is the branch fraction where outer-tip blossoms begin
            // (`u >= blossom_dist`, docs/spec-notes/speedtree.md).
            let blossom_start = if self.tree.blossom_dist.is_finite() {
                self.tree.blossom_dist.clamp(0.0, 1.0)
            } else {
                1.0
            };
            let blossom_wt = if self.tree.blossom_weight.is_finite() {
                self.tree.blossom_weight.clamp(0.0, 1.0)
            } else {
                0.0
            };
            for k in 0..n_child {
                if self.leaves.len() >= MAX_LEAVES * 8 {
                    break;
                }
                let u = ((k as f32 + self.leaf_rng.f()) / n_child as f32).clamp(0.0, 1.0);
                let t = first + (last - first) * u;
                let (p, _pd, _pr, p_wind) = sample_centerline(&pts, &dirs, &s_vals, &rads, &wind_ws, t);
                let dist_s = leaf_lv.length().sample(u, self.leaf_rng.f());
                let dist_off = (if dist_s.is_finite() { dist_s } else { 0.0 }).clamp(0.0, 1.0e3) * self.size_ratio;
                let phi = self.leaf_rng.f() * std::f32::consts::TAU;
                let cos_t = self.leaf_rng.signed();
                let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
                let lp = [
                    p[0] + dist_off * sin_t * phi.cos(),
                    p[1] + dist_off * sin_t * phi.sin(),
                    p[2] + dist_off * cos_t,
                ];
                let map = if has_blossom && !regular_maps.is_empty() && !blossom_maps.is_empty() {
                    let use_blossom = u >= blossom_start && self.blossom_rng.f() < blossom_wt;
                    let pool = if use_blossom { &blossom_maps } else { &regular_maps };
                    pool[((self.blossom_rng.f() * pool.len() as f32) as usize).min(pool.len() - 1)]
                } else {
                    ((self.blossom_rng.f() * n_maps as f32) as usize).min(n_maps - 1)
                };
                let m = &self.tree.leaf_maps[map];
                let w = if m.size[0].is_finite() { m.size[0].abs().min(1.0e3) } else { 0.0 };
                let h = if m.size[1].is_finite() { m.size[1].abs().min(1.0e3) } else { 0.0 };
                let pivot = [
                    if m.pivot[0].is_finite() { m.pivot[0].clamp(-10.0, 10.0) } else { 0.5 },
                    if m.pivot[1].is_finite() { m.pivot[1].clamp(-10.0, 10.0) } else { 0.0 },
                ];
                if w > 0.0 && h > 0.0 && lp.iter().all(|v| v.is_finite()) {
                    self.leaves.push(CandidateLeaf {
                        position: lp,
                        twig_pos: p,
                        map,
                        size: [w, h],
                        pivot,
                        bough_id,
                        is_blossom: m.is_blossom,
                        wind_weight: if p_wind.is_finite() { p_wind.clamp(0.0, TES4_WIND_WEIGHT_MAX) } else { 0.0 },
                    });
                }
            }
        }
    }
}

struct FlareLobe {
    angle: f32,
    rad_infl: f32,
    rad_dist: f32,
    len_dist: f32,
}

fn build_flare_lobes(fl: &FlareLevel, seed: u32) -> Vec<FlareLobe> {
    let n = fl.count.min(32) as usize;
    let rad_dist_base = if fl.rad_dist.is_finite() { fl.rad_dist } else { 0.0 };
    let len_dist_base = if fl.len_dist.is_finite() { fl.len_dist } else { 0.0 };
    let rad_infl_base = if fl.rad_infl_deg.is_finite() { fl.rad_infl_deg } else { 0.0 };
    if n == 0 || rad_dist_base <= 0.0 || len_dist_base <= 0.0 || rad_infl_base <= 0.0 {
        return Vec::new();
    }
    let balance = if fl.balance.is_finite() { fl.balance.clamp(0.0, 1.0) } else { 1.0 };
    let rad_infl_var = if fl.rad_infl_var.is_finite() { fl.rad_infl_var } else { 0.0 };
    let rad_dist_var = if fl.rad_dist_var.is_finite() { fl.rad_dist_var } else { 0.0 };
    let len_dist_var = if fl.len_dist_var.is_finite() { fl.len_dist_var } else { 0.0 };
    let mut rng = Rng::new(seed);
    let step = std::f32::consts::TAU / n as f32;
    let base_ang = rng.f() * std::f32::consts::TAU;
    let jitter = (1.0 - balance) * 0.5 * step;
    let mut lobes = Vec::with_capacity(n);
    for k in 0..n {
        let angle = (base_ang + k as f32 * step + jitter * rng.signed()).rem_euclid(std::f32::consts::TAU);
        let rad_infl = (rad_infl_base + rad_infl_var * rng.signed()).max(1.0).to_radians();
        let rad_dist = (rad_dist_base + rad_dist_var * rng.signed()).max(0.0);
        let len_dist = (len_dist_base + len_dist_var * rng.signed()).clamp(0.001, 10.0);
        lobes.push(FlareLobe { angle, rad_infl, rad_dist, len_dist });
    }
    lobes
}

fn angle_diff(a: f32, b: f32) -> f32 {
    let mut d = (a - b) % std::f32::consts::TAU;
    if d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    } else if d < -std::f32::consts::PI {
        d += std::f32::consts::TAU;
    }
    d.abs()
}

fn emit_branch_tube(
    lv: &Level,
    b: &BuiltBranch,
    tree_size: f32,
    size_ratio: f32,
    max_verts: usize,
    g: &mut Geometry,
) -> bool {
    // Tag 6008 = cross-section sides (`segments_along` in legacy FNV struct naming).
    let sides = lv.segments_along.clamp(3, 64) as usize;
    let segs = b.pts.len().saturating_sub(1);
    let verts_needed = (sides + 1) * (segs + 1);
    if segs == 0 || g.positions.len() + verts_needed > max_verts {
        return false;
    }

    let first = g.positions.len();
    let idx_first = g.indices.len();
    let row = sides + 1;
    let lobes = build_flare_lobes(&lv.flare, b.flare_seed);
    let rad_exp = if lv.flare.rad_exp.is_finite() { lv.flare.rad_exp.clamp(0.05, 32.0) } else { 1.0 };
    let len_exp = if lv.flare.len_exp.is_finite() { lv.flare.len_exp.clamp(0.05, 32.0) } else { 1.0 };

    let u_rep_raw = if lv.texture_repeat[0].is_finite() && lv.texture_repeat[0] > 0.0 {
        lv.texture_repeat[0].min(1.0e5)
    } else {
        1.0
    };
    let v_rep_raw = if lv.texture_repeat[1].is_finite() && lv.texture_repeat[1] > 0.0 {
        lv.texture_repeat[1].min(1.0e5)
    } else {
        1.0
    };
    let u_rep = if lv.tex_u_abs {
        u_rep_raw
    } else {
        // Non-absolute U tiles by circumference in game units (`10.0 * 2006`), matching
        // `landscape.rs` for any positive authored size including fractional sizes `< 1.0`.
        let safe_size = if tree_size.is_finite() && tree_size > 0.0 { tree_size } else { 1.0 };
        let world_r = b.r0 * safe_size * 10.0 / size_ratio.max(1e-4);
        let val = u_rep_raw * std::f32::consts::TAU * world_r;
        if val.is_finite() && val > 1e-4 { val.min(1.0e5) } else { 1.0 }
    };
    let v_rep = if lv.tex_v_abs {
        v_rep_raw
    } else {
        let val = v_rep_raw * (b.length / size_ratio.max(1e-4));
        if val.is_finite() { val.clamp(-1.0e5, 1.0e5) } else { v_rep_raw }
    };
    let twist = if lv.tex_twist.is_finite() { lv.tex_twist.clamp(-1.0e5, 1.0e5) } else { 0.0 };

    let mut u_axis = perpendicular(b.dirs[0]);
    for i in 0..=segs {
        let p = b.pts[i];
        let d = b.dirs[i];
        u_axis = norm(sub(u_axis, scale(d, dot(u_axis, d))));
        let v_axis = cross(d, u_axis);
        let s = b.s_vals[i];
        let r_core = b.rads[i];

        for k in 0..=sides {
            let frac = k as f32 / sides as f32;
            let a = frac * std::f32::consts::TAU;
            let mut r = r_core;
            if !lobes.is_empty() && r_core > 0.0 {
                let mut boost = 0.0f32;
                for lobe in &lobes {
                    if s < lobe.len_dist {
                        let da = angle_diff(a, lobe.angle);
                        if da < lobe.rad_infl {
                            let lf = (1.0 - s / lobe.len_dist).powf(len_exp);
                            let rf = (1.0 - da / lobe.rad_infl).powf(rad_exp);
                            boost += lobe.rad_dist * lf * rf;
                        }
                    }
                }
                r = r_core * (1.0 + boost);
            }
            let radial = add(scale(u_axis, a.cos()), scale(v_axis, a.sin()));
            g.positions.push(add(p, scale(radial, r)));
            g.normals.push(radial);
            g.uvs.push([u_rep * frac - twist * s, b.v_offset - v_rep * s]);
            g.wind_weights.push(b.wind_ws[i]);
        }
    }

    // Recompute smooth normals for flared rings so root buttresses light cleanly.
    if !lobes.is_empty() {
        for i in 0..=segs {
            let s = b.s_vals[i];
            if lobes.iter().all(|l| s >= l.len_dist) {
                break;
            }
            let i_prev = i.saturating_sub(1);
            let i_next = (i + 1).min(segs);
            for k in 0..=sides {
                let idx = first + i * row + k;
                let k_prev = if k == 0 { sides - 1 } else { k - 1 };
                let k_next = if k == sides { 1 } else { k + 1 };
                let t_circ = sub(g.positions[first + i * row + k_next], g.positions[first + i * row + k_prev]);
                let t_len = sub(g.positions[first + i_next * row + k], g.positions[first + i_prev * row + k]);
                let n = cross(t_circ, t_len);
                if dot(n, n) > 1e-12 {
                    g.normals[idx] = norm(n);
                }
            }
        }
    }

    // Roll back this tube cleanly if any arithmetic overflowed into non-finite attributes.
    let finite_ok = g.positions[first..].iter().flatten().all(|v| v.is_finite())
        && g.normals[first..].iter().flatten().all(|v| v.is_finite())
        && g.uvs[first..].iter().flatten().all(|v| v.is_finite())
        && g.wind_weights[first..].iter().all(|v| v.is_finite());
    if !finite_ok {
        g.positions.truncate(first);
        g.normals.truncate(first);
        g.uvs.truncate(first);
        g.wind_weights.truncate(first);
        g.indices.truncate(idx_first);
        return false;
    }

    let first_u = first as u32;
    let row_u = row as u32;
    for i in 0..segs as u32 {
        for k in 0..sides as u32 {
            let a = first_u + i * row_u + k;
            let (b_v, c, d) = (a + 1, a + row_u + 1, a + row_u);
            g.indices.extend([a, b_v, c, a, c, d]);
        }
    }
    true
}

fn emit_frond_strips(fr: &FrondInfo, b: &BuiltBranch, branch_idx: usize, out: &mut Geometry) {
    if !fr.enabled || fr.uvs.is_empty() || b.length <= 1e-5 {
        return;
    }
    // Only blade (`0`) and extruded (`1`, `[hypothesis]`) frond styles are supported;
    // unknown `13003` values fail closed instead of silently falling back to blades.
    if fr.frond_type != 0 && fr.frond_type != 1 {
        return;
    }
    let desc_dims = |slot: usize| -> (f32, f32) {
        if let Some(d) = fr.descriptors.get(slot % fr.descriptors.len().max(1)) {
            let w = if d.width.is_finite() && d.width > 0.0 { d.width } else { fr.width };
            let l = if d.length.is_finite() && d.length > 0.0 { d.length } else { fr.length };
            (w, l)
        } else {
            (fr.width, fr.length)
        }
    };
    let steps = fr.length_segments.clamp(1, 32);
    if fr.frond_type == 1 {
        let (fw, fl) = desc_dims(branch_idx);
        if !fw.is_finite() || !fl.is_finite() || fw <= 0.0 || fl <= 0.0 {
            return;
        }
        let span = b.length * fl.clamp(0.05, 1.5);
        // Extrusion frond (`13003 == 1`, `[hypothesis]`): tapered 4-sided 3D profile ribbon.
        const SIDES: usize = 4;
        if out.positions.len() + (SIDES + 1) * (steps as usize + 1) > MAX_VERTICES {
            return;
        }
        let Some(uv) = fr.valid_uv(branch_idx) else {
            return;
        };
        let first_len = out.positions.len();
        let idx_first = out.indices.len();
        let first = first_len as u32;
        let row = (SIDES + 1) as u32;
        let mut u_axis = perpendicular(b.dirs[0]);
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let (p, d, _, w) = sample_centerline(&b.pts, &b.dirs, &b.s_vals, &b.rads, &b.wind_ws, t);
            u_axis = norm(sub(u_axis, scale(d, dot(u_axis, d))));
            let v_axis = cross(d, u_axis);
            let center = add(b.pts[0], scale(sub(p, b.pts[0]), span / b.length));
            let rad = span * fw.min(2.0) * 0.16 * (1.0 - 0.85 * t * t).max(0.02);
            for k in 0..=SIDES {
                let u = k as f32 / SIDES as f32;
                let a = u * std::f32::consts::TAU;
                let radial = add(scale(u_axis, a.cos()), scale(v_axis, a.sin()));
                out.positions.push(add(center, scale(radial, rad)));
                out.normals.push(radial);
                out.uvs.push([0, 1].map(|idx| {
                    let bottom = uv[2 + idx] * (1.0 - u) + uv[idx] * u;
                    let top = uv[4 + idx] * (1.0 - u) + uv[6 + idx] * u;
                    bottom * (1.0 - t) + top * t
                }));
                out.wind_weights.push(w);
            }
        }
        for i in 0..steps {
            for k in 0..SIDES as u32 {
                let a = first + i * row + k;
                out.indices.extend([a, a + 1, a + row + 1, a, a + row + 1, a + row]);
            }
        }
        if !(out.positions[first_len..].iter().flatten().all(|v| v.is_finite())
            && out.normals[first_len..].iter().flatten().all(|v| v.is_finite())
            && out.uvs[first_len..].iter().flatten().all(|v| v.is_finite())
            && out.wind_weights[first_len..].iter().all(|v| v.is_finite()))
        {
            out.positions.truncate(first_len);
            out.normals.truncate(first_len);
            out.uvs.truncate(first_len);
            out.wind_weights.truncate(first_len);
            out.indices.truncate(idx_first);
        }
        return;
    }
    let count = fr.num_blades.clamp(1, 8);
    for blade in 0..count {
        let slot = branch_idx * count as usize + blade as usize;
        let (fw, fl) = desc_dims(slot);
        if !fw.is_finite() || !fl.is_finite() || fw <= 0.0 || fl <= 0.0 {
            continue;
        }
        if out.positions.len() + 3 * (steps as usize + 1) > MAX_VERTICES {
            return;
        }
        let span = b.length * fl.clamp(0.05, 1.5);
        let Some(uv) = fr.valid_uv(slot) else {
            continue;
        };
        let first_len = out.positions.len();
        let idx_first = out.indices.len();
        let angle = std::f32::consts::PI * blade as f32 / count as f32;
        let mut side = rotate(perpendicular(b.dirs[0]), b.dirs[0], angle);
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let (p, d, _, w) = sample_centerline(&b.pts, &b.dirs, &b.s_vals, &b.rads, &b.wind_ws, t);
            side = norm(sub(side, scale(d, dot(side, d))));
            let normal = cross(side, d);
            let center = add(b.pts[0], scale(sub(p, b.pts[0]), span / b.length));
            let width = span * fw.min(2.0) * 0.25 * (1.0 - 0.85 * t * t);
            let row = out.positions.len() as u32;
            for column in 0..3 {
                let u = column as f32 * 0.5;
                let ridge = if column == 1 { 0.15 * width } else { 0.0 };
                out.positions.push(add(
                    add(center, scale(side, width * (2.0 * u - 1.0))),
                    scale(normal, ridge),
                ));
                out.normals.push(normal);
                out.uvs.push([0, 1].map(|idx| {
                    let bottom = uv[2 + idx] * (1.0 - u) + uv[idx] * u;
                    let top = uv[4 + idx] * (1.0 - u) + uv[6 + idx] * u;
                    bottom * (1.0 - t) + top * t
                }));
                out.wind_weights.push(w);
                if step > 0 && column < 2 {
                    let a = row + column - 3;
                    out.indices.extend([a, a + 1, a + 4, a, a + 4, a + 3]);
                }
            }
        }
        if !(out.positions[first_len..].iter().flatten().all(|v| v.is_finite())
            && out.normals[first_len..].iter().flatten().all(|v| v.is_finite())
            && out.uvs[first_len..].iter().flatten().all(|v| v.is_finite())
            && out.wind_weights[first_len..].iter().all(|v| v.is_finite()))
        {
            out.positions.truncate(first_len);
            out.normals.truncate(first_len);
            out.uvs.truncate(first_len);
            out.wind_weights.truncate(first_len);
            out.indices.truncate(idx_first);
        }
    }
}

fn prune_leaf_group(
    candidates: &[&CandidateLeaf],
    mode: u32,
    tol: f32,
    limit: usize,
) -> (Vec<Leaf>, Vec<(usize, V)>) {
    if candidates.is_empty() || limit == 0 {
        return (Vec::new(), Vec::new());
    }
    if mode == 0 || !tol.is_finite() || tol <= 0.0 {
        let mut kept = Vec::with_capacity(candidates.len().min(limit));
        let mut meta = Vec::with_capacity(candidates.len().min(limit));
        for c in candidates {
            if kept.len() >= limit {
                break;
            }
            if !c.position.iter().all(|v| v.is_finite()) || !c.size.iter().all(|v| v.is_finite()) {
                continue;
            }
            kept.push(Leaf {
                position: c.position,
                map: c.map,
                size: c.size,
                pivot: c.pivot,
                normal: [0.0, 0.0, 1.0],
                wind_weight: c.wind_weight,
            });
            meta.push((c.bough_id, c.twig_pos));
        }
        return (kept, meta);
    }

    let max_di = candidates
        .iter()
        .filter(|c| c.size[0].is_finite() && c.size[1].is_finite())
        .map(|c| c.size[0].max(c.size[1]) * tol)
        .filter(|v| v.is_finite())
        .fold(0.0f32, f32::max);
    let cell = max_di.max(1e-4);
    let inv_cell = 1.0 / cell;

    type CellBucket = Vec<(V, usize)>;
    let mut grid: HashMap<(i64, i64, i64), CellBucket> = HashMap::new();
    let mut kept = Vec::with_capacity(candidates.len().min(limit));
    let mut meta = Vec::with_capacity(candidates.len().min(limit));

    let grid_coord = |v: f32| -> i64 {
        let scaled = v * inv_cell;
        if scaled.is_finite() {
            scaled.floor().clamp(-1.0e15, 1.0e15) as i64
        } else {
            0
        }
    };

    for c in candidates {
        if kept.len() >= limit {
            break;
        }
        if !c.position.iter().all(|v| v.is_finite()) || !c.size.iter().all(|v| v.is_finite()) {
            continue;
        }
        let di = c.size[0].max(c.size[1]) * tol;
        if !di.is_finite() {
            continue;
        }
        let gx = grid_coord(c.position[0]);
        let gy = grid_coord(c.position[1]);
        let gz = grid_coord(c.position[2]);
        let mut hit = false;
        'search: for dx in -1i64..=1 {
            for dy in -1i64..=1 {
                for dz in -1i64..=1 {
                    let (Some(nx), Some(ny), Some(nz)) =
                        (gx.checked_add(dx), gy.checked_add(dy), gz.checked_add(dz))
                    else {
                        continue;
                    };
                    if let Some(bucket) = grid.get(&(nx, ny, nz)) {
                        for &(op, ob) in bucket {
                            // Tag 3008 == 1 (`Branch` collision) tests against the primary bough
                            // (`bough_id`) so dense L2 twigs on the same stem don't double-pack.
                            if mode == 1 && ob != c.bough_id {
                                continue;
                            }
                            if (c.position[0] - op[0]).abs() < di
                                && (c.position[1] - op[1]).abs() < di
                                && (c.position[2] - op[2]).abs() < di
                            {
                                hit = true;
                                break 'search;
                            }
                        }
                    }
                }
            }
        }
        if !hit {
            kept.push(Leaf {
                position: c.position,
                map: c.map,
                size: c.size,
                pivot: c.pivot,
                normal: [0.0, 0.0, 1.0],
                wind_weight: c.wind_weight,
            });
            meta.push((c.bough_id, c.twig_pos));
            grid.entry((gx, gy, gz))
                .or_default()
                .push((c.position, c.bough_id));
        }
    }
    (kept, meta)
}

/// Asymmetric 3D AABB (`L_inf`) leaf collision pruning (tags `3008` & `3007`;
/// docs/spec-notes/speedtree.md).
///
/// Each candidate tests its own collision radius `di = max(w, h) * tol` against every
/// already-placed leaf (`|p_cand - p_kept| < di`). When both regular leaves and blossoms
/// (`4000 != 0`) are present, regular leaves and blossoms prune independently (`[design]`)
/// so smaller blossom cards do not starve larger regular leaf cards.
fn prune_leaves(candidates: &[CandidateLeaf], mode: u32, tol: f32) -> (Vec<Leaf>, Vec<(usize, V)>) {
    if candidates.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let has_reg = candidates.iter().any(|c| !c.is_blossom);
    let has_bls = candidates.iter().any(|c| c.is_blossom);
    if has_reg && has_bls {
        let reg: Vec<&CandidateLeaf> = candidates.iter().filter(|c| !c.is_blossom).collect();
        let bls: Vec<&CandidateLeaf> = candidates.iter().filter(|c| c.is_blossom).collect();
        let (mut kept, mut meta) = prune_leaf_group(&reg, mode, tol, MAX_LEAVES);
        let rem = MAX_LEAVES.saturating_sub(kept.len());
        let (b_kept, b_meta) = prune_leaf_group(&bls, mode, tol, rem);
        kept.extend(b_kept);
        meta.extend(b_meta);
        (kept, meta)
    } else {
        let all: Vec<&CandidateLeaf> = candidates.iter().collect();
        prune_leaf_group(&all, mode, tol, MAX_LEAVES)
    }
}

/// Computes 3D leaf normals controlled by tag `3001` (`leaf_lighting_style`;
/// docs/spec-notes/speedtree.md):
/// - `0`: per-bough outward normals with sunlit upper faces and downward-facing undersides.
/// - `1`: whole-tree radial dome normals radiating upward/outward from a lowered crown core.
///
/// Blend weights (`0.32/0.48/0.18/0.28` and `0.84/0.08/0.10`) are `[design]` approximations.
fn compute_tes4_leaf_normals(
    leaves: &mut [Leaf],
    meta: &[(usize, V)],
    lighting_style: u32,
    seed: u32,
) {
    if leaves.is_empty() {
        return;
    }
    let (mut c_min, mut c_max) = ([f32::MAX; 3], [f32::MIN; 3]);
    let mut bough_acc: HashMap<usize, ([f32; 3], u32)> = HashMap::new();
    for (l, &(bough_id, _)) in leaves.iter().zip(meta) {
        for k in 0..3 {
            c_min[k] = c_min[k].min(l.position[k]);
            c_max[k] = c_max[k].max(l.position[k]);
        }
        let e = bough_acc.entry(bough_id).or_insert(([0.0; 3], 0));
        e.0[0] += l.position[0];
        e.0[1] += l.position[1];
        e.0[2] += l.position[2];
        e.1 += 1;
    }
    let span_z = (c_max[2] - c_min[2]).max(1e-4);
    // Tag 3001 == 1 radiates outward from near the crown base (`~0.05 * span_z`), giving
    // upward dome normals; tag 3001 == 0 centers near mid-crown (`0.35`) and blends with
    // each primary bough's local centroid.
    let core_z_frac = if lighting_style != 0 { 0.05 } else { 0.35 };
    let crown_ctr = [
        0.5 * (c_min[0] + c_max[0]),
        0.5 * (c_min[1] + c_max[1]),
        c_min[2] + core_z_frac * span_z,
    ];
    let mut nrng = Rng::new(seed ^ 0x51A7_E31D);

    for (l, &(bough_id, twig_pos)) in leaves.iter_mut().zip(meta) {
        let crown_out = norm(sub(l.position, crown_ctr));
        let bough_ctr = match bough_acc.get(&bough_id) {
            Some(&(sum, cnt)) if cnt >= 4 => scale(sum, 1.0 / cnt as f32),
            _ => twig_pos,
        };
        let bough_delta = sub(l.position, bough_ctr);
        let bough_out = if dot(bough_delta, bough_delta) > 1e-8 {
            norm(bough_delta)
        } else {
            crown_out
        };
        let twig_delta = sub(l.position, twig_pos);
        let twig_out = if dot(twig_delta, twig_delta) > 1e-8 {
            norm(twig_delta)
        } else {
            bough_out
        };
        let phi = nrng.f() * std::f32::consts::TAU;
        let cz = nrng.signed();
        let sz = (1.0 - cz * cz).max(0.0).sqrt();
        let jitter = [sz * phi.cos(), sz * phi.sin(), cz];

        let mut raw = if lighting_style == 0 {
            add(
                add(scale(crown_out, 0.32), scale(bough_out, 0.48)),
                add(scale(twig_out, 0.18), scale(jitter, 0.28)),
            )
        } else {
            add(
                add(scale(crown_out, 0.84), scale(bough_out, 0.08)),
                scale(jitter, 0.10),
            )
        };
        if lighting_style != 0 {
            raw[2] = raw[2].max(0.05);
        }
        l.normal = norm(raw);
    }
}

/// Generates Oblivion wood/leaf-card geometry and optional frond strip geometry at
/// full LOD 0 (`lod_max_volume`, tag `9012`; docs/spec-notes/speedtree.md).
pub fn generate_tes4_tree(tree: &Tree, blades: Option<&mut Geometry>) -> Geometry {
    generate_tes4_lod(tree, tree.lod_max_volume, blades)
}

/// Generates Oblivion wood/leaf-card geometry at an explicit branch-volume LOD budget
/// (`vol_budget` in `[0, 1]`, e.g., `tree.lod_max_volume` for LOD 0 or `tree.lod_min_volume`
/// for discrete LOD 1) while preserving identical RNG, trunk continuity, and parent-child
/// ancestry (`vol_budget <= 0.0` retains the primary trunk only).
pub fn generate_tes4_lod(
    tree: &Tree,
    vol_budget: f32,
    blades: Option<&mut Geometry>,
) -> Geometry {
    generate_tes4_lod_with_vertex_cap(tree, vol_budget, MAX_VERTICES, blades)
}

pub(crate) fn generate_tes4_lod_with_vertex_cap(
    tree: &Tree,
    vol_budget: f32,
    max_verts: usize,
    mut blades: Option<&mut Geometry>,
) -> Geometry {
    let mut g = Geometry::default();
    if tree.levels.len() < 2 {
        return g;
    }

    let mut rng = Rng::new(tree.seed);
    // Keep nominal `2006` size (`size_ratio = 1.0`): applying an uncalibrated independent
    // random `2007` draw inflated shrub & pine height/width errors by +15%..+58%.
    let size_ratio = 1.0f32;

    let levels_used = tree.levels.len().min(MAX_LEVELS);
    let n_wood = levels_used.saturating_sub(1).max(1);

    let l0 = &tree.levels[0];
    let t_len_s = l0.length().sample(0.0, rng.f());
    let t_len = (if t_len_s.is_finite() { t_len_s } else { 1e-4 }).clamp(1e-4, 1.0e4) * size_ratio;
    let t_rad_s = l0.radius().sample(0.0, rng.f());
    let t_rad = (if t_rad_s.is_finite() { t_rad_s } else { 0.0 }).clamp(0.0, 1.0e3) * size_ratio;
    let t_ang_s = l0.angle().sample(0.0, rng.f());
    let t_ang_deg = 90.0 + if t_ang_s.is_finite() { t_ang_s } else { -90.0 };
    let t_az = rng.f() * std::f32::consts::TAU;
    let (sar, car) = t_ang_deg.to_radians().sin_cos();
    let t_dir = norm([sar * t_az.cos(), sar * t_az.sin(), car]);

    let mut ctx = GrowCtx {
        tree,
        n_wood,
        size_ratio,
        rng,
        leaf_rng: Rng::new(tree.seed ^ 0x4C65_6166),
        blossom_rng: Rng::new(tree.seed ^ 0x426C_6F73),
        branches: Vec::new(),
        leaves: Vec::new(),
        remaining_branches: MAX_BRANCHES,
    };
    ctx.grow_branch(0, None, [0.0, 0.0, 0.0], t_dir, t_len, t_rad, 0.0, 0.0, 0);

    // Branch LOD pruning (tags 9012/9008) by frustum lateral surface area, always preserving
    // trunk continuity (index 0) and full parent-child ancestry closure.
    let max_vol = if vol_budget.is_finite() {
        vol_budget.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let mut order: Vec<usize> = (0..ctx.branches.len()).collect();
    if max_vol < 0.9999 && order.len() > 1 {
        let total_sa: f32 = ctx.branches.iter().map(|b| b.surface_area).sum();
        let mut kept = vec![false; ctx.branches.len()];
        let mut acc = 0.0f32;
        kept[0] = true;
        acc += ctx.branches[0].surface_area;
        let mut ranked: Vec<usize> = (1..ctx.branches.len()).collect();
        ranked.sort_by(|&a, &b| ctx.branches[b].surface_area.total_cmp(&ctx.branches[a].surface_area));
        let target = max_vol * total_sa;
        for idx in ranked {
            if acc >= target - 1e-6 {
                break;
            }
            if kept[idx] {
                continue;
            }
            let mut cur = Some(idx);
            while let Some(c) = cur {
                if kept[c] {
                    break;
                }
                kept[c] = true;
                acc += ctx.branches[c].surface_area;
                cur = ctx.branches[c].parent;
            }
        }
        order = (0..ctx.branches.len()).filter(|&i| kept[i]).collect();
    }

    let emit_fronds = blades.is_some() && tree.fronds.enabled && tree.fronds.has_valid_uvs();
    let frond_lv = (tree.fronds.start_level as usize)
        .saturating_sub(1)
        .min(n_wood.saturating_sub(1));
    let mut frond_branch_idx = 0usize;
    let mut emitted = vec![false; ctx.branches.len()];

    for idx in order {
        let b = &ctx.branches[idx];
        // Parents always precede descendants in `ctx.branches`; if a parent was skipped
        // for the vertex budget, skip all of its descendants and attached fronds too.
        if b.parent.is_some_and(|p| !emitted[p]) {
            continue;
        }
        let lv = &tree.levels[b.level];
        if !emit_branch_tube(lv, b, tree.size, size_ratio, max_verts, &mut g) {
            continue;
        }
        emitted[idx] = true;
        if emit_fronds && b.level == frond_lv {
            if let Some(out) = blades.as_deref_mut() {
                emit_frond_strips(&tree.fronds, b, frond_branch_idx, out);
                frond_branch_idx += 1;
            }
        }
    }

    let (mut leaves, leaf_meta) = prune_leaves(&ctx.leaves, tree.leaf_collision, tree.leaf_tolerance);
    compute_tes4_leaf_normals(&mut leaves, &leaf_meta, tree.leaf_lighting_style, tree.seed);
    g.leaves = leaves;
    let crown = if g.leaves.is_empty() {
        [0.0, g.top()]
    } else {
        g.leaves.iter().fold([f32::MAX, f32::MIN], |[lo, hi], l| {
            [lo.min(l.position[2]), hi.max(l.position[2])]
        })
    };
    g.crown = if crown[0].is_finite() && crown[1].is_finite() { crown } else { [0.0, 0.0] };
    g
}

/// Scale factor converting SpeedTree feet units into TES4 Oblivion game units
/// (`engine/nvf-oblivion/src/landscape.rs:447-451`, `d3d9_geom/2` `synth_scale.spt`)
/// `[observed, P7v11-P7v13]`.
pub const TES4_UNITS_PER_FOOT: f32 = 10.0;

/// Maximum effective `REFR` `XSCL` scale applied to TES4 SpeedTree trunk collision:
/// `ShrubVineMapleSU` at `XSCL=3.0` (`+77.66u`) matched `XSCL=2.0` (`+77.19u`) within
/// `0.47u` rather than scaling `1.5x` to `~116.8u` `[observed, P7v11-P7v13]`.
pub const TES4_TRUNK_MAX_XSCL: f32 = 2.0;

/// Minimum scaled `levels[0]` core-trunk length (game units) required to emit solid
/// trunk collision `[design: midpoint of observed (56.25, 75.0] bracket]`:
/// - `ShrubDaphneSU 1.0x` (`L=15.0u, R=11.25u`) -> `0.00u` (`P7v13 a0`)
/// - `ShrubVineMapleSU 1.0x` (`L=37.5u, R=5.44u`) -> `0.00u` (`P7v12 a0`)
/// - `ShrubVineMapleSU 1.5x` (`L=56.25u, R=8.16u`) -> `0.00u` (`P7v13 a1 == empty a5`)
/// - `ShrubVineMapleSU 2.0x` (`L=75.0u, R=10.88u`) -> `+77.85u` solid (`P7v12 a1`)
/// - `TreeDogwoodSU 1.0x` (`L=320.0u, R=12.83u`) -> `+363.98u` solid (`P7v13 a4`)
pub const TES4_TRUNK_MIN_LENGTH: f32 = 64.0;

/// One tapered axial segment of a TES4 SpeedTree `levels[0]` core trunk in
/// already-scaled game units (with `ref_scale.min(TES4_TRUNK_MAX_XSCL)` applied
/// **exactly once**). Excludes `16003..=16012` root flare `[observed, P7v11-P7v13]`
/// and ignores `12002` canopy spheres and `12003` capsules `[observed, P7v11-P7v13]`.
#[derive(Debug, Clone, PartialEq)]
pub struct TrunkSegment {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub r_a: f32,
    pub r_b: f32,
}

/// Core trunk collision geometry built purely from `levels[0]` of a TES4 `.spt`
/// recipe (`6000/6001/6004/6005/6006/6007/6017`) `[observed, P7v11-P7v13]`.
#[derive(Debug, Clone, PartialEq)]
pub struct TrunkCollision {
    pub length: f32,
    pub base_radius: f32,
    pub segments: Vec<TrunkSegment>,
}

/// Builds TES4 SpeedTree `levels[0]` core-trunk collision in already-scaled game
/// units (`TES4_UNITS_PER_FOOT * tree.size * ref_scale.min(TES4_TRUNK_MAX_XSCL)`).
///
/// - **Single-application scale:** Callers MUST insert returned geometry with
///   `RefPose::scale = 1.0` so `ref_scale.min(TES4_TRUNK_MAX_XSCL)` is applied
///   exactly once.
/// - **Provenance:** `levels[0]` core trunk, no `16003..=16012` root flare, ignored
///   `12002`/`12003`, and `TES4_TRUNK_MAX_XSCL = 2.0` are `[observed, P7v11-P7v13]`;
///   `TES4_TRUNK_MIN_LENGTH = 64.0` is `[design: midpoint of observed (56.25, 75.0] bracket]`.
/// - **Fail-closed:** Returns `Err` on `< 2` levels or non-finite / `<= 0.0`
///   `ref_scale`, `2006` (`tree.size`), `6004` length, `6005` radius, or negative taper.
///   Returns `Ok(None)` when the valid trunk is shorter than `TES4_TRUNK_MIN_LENGTH`.
pub fn tes4_trunk_collision(tree: &Tree, ref_scale: f32) -> Result<Option<TrunkCollision>, crate::SptError> {
    let bad = |tag: u32, msg: &str| crate::SptError::Bad { tag, msg: msg.into() };
    if tree.levels.len() < 2 {
        return Err(bad(1014, "fewer than two branch levels"));
    }
    if !ref_scale.is_finite() || ref_scale <= 0.0 {
        return Err(bad(0, "non-finite or non-positive reference XSCL"));
    }
    if !tree.size.is_finite() || tree.size <= 0.0 {
        return Err(bad(2006, "non-finite or non-positive tree size"));
    }
    let eff_xscl = ref_scale.min(TES4_TRUNK_MAX_XSCL);
    let eff_scale = TES4_UNITS_PER_FOOT * tree.size * eff_xscl;
    if !eff_scale.is_finite() || eff_scale <= 0.0 {
        return Err(bad(2006, "non-finite or non-positive effective trunk scale"));
    }

    let l0 = &tree.levels[0];
    let mut rng = Rng::new(tree.seed);
    let len_norm = l0.length().sample(0.0, rng.f());
    if !len_norm.is_finite() || len_norm <= 0.0 {
        return Err(bad(6004, "non-finite or non-positive trunk length"));
    }
    let rad_norm = l0.radius().sample(0.0, rng.f());
    if !rad_norm.is_finite() || rad_norm <= 0.0 {
        return Err(bad(6005, "non-finite or non-positive trunk radius"));
    }
    let taper0 = l0.taper().y(0.0);
    if !taper0.is_finite() || taper0 < 0.0 {
        return Err(bad(6006, "non-finite or negative trunk taper"));
    }
    let ang_s = l0.angle().sample(0.0, rng.f());
    if !ang_s.is_finite() {
        return Err(bad(6007, "non-finite trunk launch angle"));
    }
    let t_az = rng.f() * std::f32::consts::TAU;
    let grav = l0.curves[1].sample(0.0, rng.f());
    if !grav.is_finite() {
        return Err(bad(6001, "non-finite trunk gravity"));
    }
    if !l0.curves[0].variance.is_finite() {
        return Err(bad(6000, "non-finite trunk disturbance variance"));
    }
    if !l0.flare.pack_exp.is_finite() {
        return Err(bad(16002, "non-finite trunk segment packing exponent"));
    }

    let trunk_len = len_norm * eff_scale;
    if !trunk_len.is_finite() || trunk_len <= 0.0 {
        return Err(bad(6004, "non-finite scaled trunk length"));
    }
    if trunk_len < TES4_TRUNK_MIN_LENGTH {
        return Ok(None);
    }

    let segs_len = l0.segments_around.clamp(1, 16) as usize;
    let pack = if l0.flare.pack_exp > 0.05 {
        l0.flare.pack_exp.clamp(0.1, 8.0)
    } else {
        1.0
    };
    let r0 = rad_norm * eff_scale;
    if !r0.is_finite() || r0 <= 0.0 {
        return Err(bad(6005, "non-finite scaled trunk radius"));
    }
    let gp = &l0.gravity_profile;
    let gp_has_neg = gp.min < 0.0;
    let dist_var = l0.curves[0].variance.abs();

    let (sar, car) = (90.0 + ang_s).to_radians().sin_cos();
    let mut cur_d = norm([sar * t_az.cos(), sar * t_az.sin(), car]);
    let mut cur_p = [0.0f32; 3];
    let mut r_prev = r0 * taper0;
    let base_radius = r_prev;
    let mut segments = Vec::with_capacity(segs_len);

    for i in 1..=segs_len {
        let s_prev = ((i - 1) as f32 / segs_len as f32).powf(pack);
        let s_curr = (i as f32 / segs_len as f32).powf(pack);
        let seg_len = trunk_len * (s_curr - s_prev);

        cur_d = apply_gravity(cur_d, grav, gp.at(s_prev), gp_has_neg, true);
        let dist_deg = (dist_var * l0.curves[0].y(s_prev).abs().min(2.0)).min(22.0);
        let dist_mult = if i == 1 { 0.55 } else { 0.72 };
        cur_d = apply_disturbance(cur_d, dist_deg, &mut rng, dist_mult);

        let next_p = add(cur_p, scale(cur_d, seg_len));
        if !next_p.iter().all(|v| v.is_finite()) {
            return Err(bad(6004, "non-finite trunk segment endpoint"));
        }
        let r_curr = if i == segs_len {
            0.0
        } else {
            let t = l0.taper().y(s_curr);
            if !t.is_finite() || t < 0.0 {
                return Err(bad(6006, "non-finite or negative trunk taper"));
            }
            r0 * t
        };
        if seg_len > 1e-3 && r_prev.max(r_curr) > 1e-3 {
            segments.push(TrunkSegment {
                a: cur_p,
                b: next_p,
                r_a: r_prev,
                r_b: r_curr,
            });
        }
        cur_p = next_p;
        r_prev = r_curr;
    }

    if segments.is_empty() {
        return Ok(None);
    }
    Ok(Some(TrunkCollision {
        length: trunk_len,
        base_radius,
        segments,
    }))
}
