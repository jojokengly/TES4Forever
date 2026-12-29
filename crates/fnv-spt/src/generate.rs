//! NVForever's tree generator (docs/spec-notes/speedtree.md §5). This is not the
//! original library's algorithm (undocumented); it builds a tree of the same shape from
//! the parameters: tube branches level by level and leaf cards on the last wood level.
//! Space: Z up, tree size 1, trunk base at the origin.

use crate::{Level, Tree};

/// A leaf card: drawn as a camera-facing quad of `size` attached at `pivot`.
#[derive(Debug, Clone, PartialEq)]
pub struct Leaf {
    pub position: [f32; 3],
    /// Index into `Tree::leaf_maps` / `Tree::leaf_uvs`.
    pub map: usize,
    /// Width, height.
    pub size: [f32; 2],
    /// Attachment point as a fraction of width and height from the bottom left.
    pub pivot: [f32; 2],
    /// Lighting normal: horizontally away from the middle of the crown, tilted up 45°
    /// (a rule chosen by eye; speedtree.md §6).
    pub normal: [f32; 3],
    /// Inherited trunk wind flexibility weight (`6002`/`6003`; `0.0` for FNV).
    pub wind_weight: f32,
}

/// Branch triangles (Z up) and leaf cards.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Geometry {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// u around the branch, v along it, in bark texture repeats.
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    pub leaves: Vec<Leaf>,
    /// Lowest and highest leaf attachment point (z): the crown, for dimming.
    pub crown: [f32; 2],
    /// Per-vertex SpeedTree 4.x wind flexibility weight (`6002`/`6003`; empty for FNV).
    pub wind_weights: Vec<f32>,
}

impl Geometry {
    /// Highest point of the tree: branch vertices and the tops of the leaf cards.
    pub fn top(&self) -> f32 {
        let wood = self.positions.iter().map(|p| p[2]);
        let leaves = self.leaves.iter().map(|l| l.position[2] + l.size[1] * (1.0 - l.pivot[1]));
        wood.chain(leaves).fold(0.0, f32::max)
    }

    /// Width of the tree seen from the side: the larger of its x and y extents, leaf
    /// cards counted at their full width.
    pub fn width(&self) -> f32 {
        let mut lo = [f32::MAX; 2];
        let mut hi = [f32::MIN; 2];
        let mut grow = |p: [f32; 3], r: f32| {
            for k in 0..2 {
                lo[k] = lo[k].min(p[k] - r);
                hi[k] = hi[k].max(p[k] + r);
            }
        };
        for &p in &self.positions {
            grow(p, 0.0);
        }
        for l in &self.leaves {
            grow(l.position, l.size[0] * l.pivot[0].max(1.0 - l.pivot[0]));
        }
        if lo[0] > hi[0] {
            return 0.0;
        }
        (hi[0] - lo[0]).max(hi[1] - lo[1])
    }

    /// Brightness at height z for a dimming value (TREE CNAM leaf or branch dimming):
    /// `dimming` at the bottom of the crown and below, rising to 1 at its top along the
    /// cube root of the height in the crown (speedtree.md §6) [hypothesis: the curve is
    /// fitted to the top-to-bottom brightness of two billboards]. A display-space factor.
    pub fn brightness(&self, dimming: f32, z: f32) -> f32 {
        let [lo, hi] = self.crown;
        let h = if hi > lo { ((z - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 1.0 };
        let d = dimming.clamp(0.0, 1.0);
        d + (1.0 - d) * h.cbrt()
    }
}

/// Generate the tree. Deterministic: the same parameters give the same geometry.
pub fn generate(tree: &Tree) -> Geometry {
    generate_with(tree, &angle_from_axis(tree))
}

/// Per level: whether its 6007 angle is measured from the parent's axis
/// ([`springs_from_stub`]) rather than from the plane across the parent.
pub fn angle_from_axis(tree: &Tree) -> Vec<bool> {
    (0..tree.levels.len()).map(|i| springs_from_stub(tree, i)).collect()
}

/// [`angle_from_axis`] historical Oblivion heuristic kept under `cfg(test)` for
/// regression diagnostics; live TES4 generation uses [`crate::tes4`].
#[cfg(test)]
pub fn angle_from_axis_tes4(tree: &Tree) -> Vec<bool> {
    // [hypothesis] Fixed primary pitches open from the stem axis. Require
    // a woody primary, and keep this independent of the conifer reading
    // below so it cannot change the convention for secondary twigs.
    let fixed_primary = tree.levels.len() >= 3 && {
        let pitch = tree.levels[1].angle();
        pitch.min == pitch.max && pitch.variance == 0.0 && (0.0..=90.0).contains(&pitch.min)
    };
    let lv1_conifer = tree.levels.len() >= 3 && {
        let a = tree.levels[1].angle();
        let len_ratio_max = {
            let p = tree.levels[0].length();
            let c = tree.levels[1].length();
            let p_hi = p.min.max(p.max) + p.variance.abs();
            let c_hi = c.min.max(c.max) + c.variance.abs();
            if p_hi > 1e-4 { c_hi / p_hi } else { 0.0 }
        };
        // Some primary bough levels author 6007 directly
        // from the vertical trunk axis (`0°..90..120°`, or long-bough `0..60°` where
        // boughs exceed 2× trunk length). Exclude tiny low-trunk shrubs (`len <= 0.15`).
        let trunk_len = tree.levels[0].length().max;
        (trunk_len >= 0.16 && a.min >= -0.01 && a.max >= 85.0 && a.max <= 150.0)
            || (len_ratio_max >= STUB_RATIO && a.min >= -0.01 && a.max <= 85.0 && a.at(0.0) > a.at(1.0) + 1.0)
    };
    (0..tree.levels.len())
        .map(|i| {
            if springs_from_stub(tree, i) {
                return true;
            }
            if i == 1 && (lv1_conifer || fixed_primary) {
                return true;
            }
            // Conifer Level 2 needle-bearing twigs (`0°..15°` on WhitePine/ScotchPine):
            // author 6007 along the parent bough axis rather than 85°..90° perpendicular,
            // preventing flat radial bristle paddles.
            if i == 2 && lv1_conifer && i + 1 < tree.levels.len() {
                let a = tree.levels[i].angle();
                if a.min >= -0.01 && a.max <= 15.0 {
                    return true;
                }
            }
            false
        })
        .collect()
}

/// [`generate`] with the angle reading of each level given (`from_axis[i]`; missing
/// entries read from the plane): for the measuring aids of `crate::probe`, which hold the
/// readings fixed while they edit other parameters.
pub fn generate_with(tree: &Tree, from_axis: &[bool]) -> Geometry {
    grow_tree(tree, from_axis)
}

/// TES4 Oblivion SpeedTree 4.x generator (docs/spec-notes/speedtree.md).
///
/// Keeps FNV (`generate` / `generate_with`) 100% untouched on the original path, while
/// delegating Oblivion trees to [`crate::tes4::generate_tes4_tree`].
pub fn generate_tes4(tree: &Tree) -> Geometry {
    crate::tes4::generate_tes4_tree(tree, None)
}

/// Return wood/leaf cards plus optional separate frond atlas triangles when enabled (`13007 != 0`).
pub fn generate_tes4_with_fronds(tree: &Tree) -> (Geometry, Geometry) {
    let mut blades = Geometry::default();
    let wood = crate::tes4::generate_tes4_tree(tree, Some(&mut blades));
    (wood, blades)
}

#[cfg(test)]
fn strong_bend(tree: &Tree, crooked: bool) -> bool {
    crooked
        || tree.levels.get(1).is_some_and(|l| {
            (l.curves[1].min >= 0.8
                && l.curves[3].at(1.0) - l.curves[3].at(0.0) > 0.75
                && l.curves[2].max < 0.4)
                || (l.angle().variance.abs() >= 0.2 * l.angle().max.abs().max(45.0) && l.curves[1].min > 0.0)
        })
}

/// [design] Historical calibration helper kept under `cfg(test)` for regression diagnostics.
#[cfg(test)]
fn crown_response(tree: &Tree, g: &Geometry, width: f32, top: f32) -> f32 {
    let [stem, primary, ..] = tree.levels.as_slice() else {
        return 1.0;
    };
    if width <= 1e-5 || top <= 1e-5 || g.leaves.is_empty() {
        return 1.0;
    }
    let count = g.leaves.len() as f32;
    let centre = scale(
        g.leaves.iter().fold([0.0; 3], |p, l| add(p, l.position)),
        count.recip(),
    );
    let high = g.leaves.iter().map(|l| l.position[2]).fold(1e-5, f32::max);
    let skew = centre[0].hypot(centre[1]) / width;
    let height = stem.length().max;
    // A displaced crown needs more room around the supporting axis.
    // Use only relative heights and lengths in normalized recipe units.
    let profile = 0.30 * (top / width).ln() + skew - 0.60 * centre[2] / high;
    let support = 3.0 * stem.radius().max - height * (0.28 + 0.52 * stem.first)
        + 0.28 * stem.last
        + 0.25 * primary.first;
    let reach = 0.25 * primary.length().max - 0.82 * primary.length().variance.abs()
        + 0.1 * primary.angle().min.to_radians().sin()
        + 0.20 * (primary.curves[1].min - 0.5).clamp(0.0, 1.0);
    let density = 0.06 * (0.25 + count / 2000.0).ln();
    let secondary = tree.levels.get(2).map_or(0.0, |l| l.length().max.max(0.0));
    // Near-horizontal boughs carry a second tier beyond the main fork.
    let expansion = if primary.angle().max >= 85.0 {
        ((secondary - 0.05) * 3.5).clamp(0.0, 0.25)
    } else {
        0.0
    };
    // For stems much shorter than their forks, use the measured
    // envelope instead of extrapolating the main-stem relationship.
    let correction = if height < 0.1 && primary.angle().variance.abs() >= 10.0 && tree.levels.len() > 3 {
        let target = if stem.last < 0.08 {
            1.06 + 2.4 * secondary
        } else {
            1.0
        };
        (top / width / target).ln()
    } else {
        profile + support + reach + density + expansion - 0.065
    };
    let tiers = if height < 0.2 && !tree.fronds.uvs.is_empty() && tree.levels.len() >= 4 {
        0.25
    } else {
        0.0
    };
    let pitch = -0.30
        * ((height - 0.5) * 4.0).clamp(0.0, 1.0)
        * ((45.0 - primary.angle().max) / 20.0).clamp(0.0, 1.0)
        * ((0.45 - primary.length().max) * 5.0).clamp(0.0, 1.0);
    let damping = if tree.levels.len() > 4 {
        0.15
    } else if height < 0.2 && primary.angle().variance.abs() < 10.0 {
        0.55
    } else {
        1.0
    };
    ((correction + tiers + pitch) * damping).exp().clamp(0.7, 1.85)
}

#[cfg(test)]
fn frame_dimensions(g: &Geometry) -> (f32, f32, f32) {
    let mut lo = [f32::MAX; 2];
    let mut hi = [f32::MIN; 2];
    let mut top = 0.0_f32;
    for p in &g.positions {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
        top = top.max(p[2]);
    }
    let width = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    (width, 0.5 * ((hi[0] - lo[0]) + (hi[1] - lo[1])), top)
}

#[cfg(test)]
fn card_limit(leaves: &[Leaf], extent: f32) -> f32 {
    let mut area = 0.0;
    let mut largest = f32::EPSILON;
    for leaf in leaves {
        let [w, h] = leaf.size;
        area += w * h;
        largest = largest.max(w).max(h);
    }
    let side = 0.35 * extent / largest;
    if area > 0.0 {
        side.min((320.0 * extent * extent / area).sqrt())
    } else {
        side
    }
}

/// [design] Estimate overlap from total raw card area divided by a
/// side rectangle of the scaffold. Convert area to linear scale once.
#[cfg(test)]
fn coverage_scale(tree: &Tree, coverage: f32) -> f32 {
    let [stem, primary, ..] = tree.levels.as_slice() else {
        return 1.0;
    };
    let depth = tree.levels.len();
    let height = stem.length().max;
    let reach = primary.length().max;
    let angle = primary.angle().max;
    let dispersed = primary.angle().variance.abs();
    let adjust = |target: f32, low: f32, high: f32| (target / coverage.max(1e-5)).sqrt().clamp(low, high);
    if depth == 3 && height < 0.2 {
        return if dispersed > 0.0 {
            0.8
        } else if stem.first <= 0.0 {
            0.9
        } else {
            1.0
        };
    }
    if strong_bend(tree, false) {
        // Crowded rising shoots have a smaller lateral envelope.
        if stem.last > 0.5 {
            return 1.0;
        }
        let max_scale = if height < 0.1 && stem.last < 0.08 {
            1.32
        } else {
            1.1
        };
        return adjust(12.0, 0.55, max_scale);
    }
    if depth < 4 {
        return 1.0;
    }
    if height < 0.2 {
        if tree.levels[2].length().max >= reach && reach > 2.0 * height {
            return adjust(28.0, 1.0, 1.8);
        }
        return if angle < 85.0 && reach >= 2.0 * height {
            adjust(22.0, 0.65, 1.55)
        } else {
            adjust(20.0, 1.0, 1.55)
        };
    }
    if angle >= 85.0 || stem.last <= 0.5 {
        return 1.0;
    }
    if angle <= 20.0 && stem.first < 0.3 {
        return adjust(46.0, 1.0, 1.45);
    }
    if stem.first >= 0.3 && reach <= 0.32 && angle <= 80.0 {
        return adjust(6.0, 0.45, 1.0);
    }
    if stem.first < 0.3 {
        return adjust(18.0, 0.65, 1.0);
    }
    1.0
}

/// [design] Fit the radial spread of the branch frame before the engine
/// computes world scale. Measure both horizontal axes to avoid tuning to
/// one camera. Keep wood, strip seams and billboard pivots coincident.
#[cfg(test)]
pub(super) fn fit_tes4_crown(g: &mut Geometry, blades: Option<&mut Geometry>, tree: &Tree) {
    let (width, mean_width, top) = frame_dimensions(g);
    if width <= 1e-5 || top <= 1e-5 {
        return;
    }
    let aspect = top / width;
    // [design] Dampen extreme aspect ratios and compensate sparse coverage.
    let [stem, primary, ..] = tree.levels.as_slice() else {
        return;
    };
    let unmapped = tree.leaf_uvs.is_empty() && !g.leaves.is_empty() && tree.fronds.uvs.is_empty();
    let axial = primary.angle().max <= 20.0 && primary.length().max > stem.length().max * 0.5;
    let stub = stem.length().max < 0.08 && primary.length().max > 2.0 * stem.length().max;
    let density = g.leaves.len().max(1) as f32;
    let spread = if strong_bend(tree, false) && !g.leaves.is_empty() {
        (aspect / 1.35).clamp(0.45, 1.1)
    } else if axial && !stub {
        (aspect / 2.4).clamp(0.30, 0.85)
    } else if g.leaves.is_empty() {
        (aspect / 1.6).powf(0.35).clamp(1.0, 1.45)
    } else if stem.length().max < 0.2 {
        (aspect / 0.95).powf(0.55).clamp(0.45, 1.4)
    } else {
        (aspect / aspect.clamp(1.15, 2.25)).clamp(0.4, 1.55)
    };
    let long = stem.length().max > 0.35
        && primary.length().max > stem.length().max * 0.55
        && stem.first < 0.25
        && primary.angle().max < 60.0;
    let extra_spread = if stem.last > 0.5 && ((stem.length().max < 0.2 && tree.levels.len() == 3) || long) {
        1.2
    } else {
        1.0
    };
    let radial = if density < 900.0 {
        1.0
    } else if density < 3500.0 {
        0.9
    } else if axial || primary.angle().max >= 85.0 {
        1.0
    } else {
        0.95
    };
    let spread = spread * extra_spread * radial;
    // [design] Limit the final correction to ten percent. Wide crowns
    // tend toward a rounded envelope, upright ones toward a taller spire.
    let fitted = aspect / spread;
    let spread = if g.leaves.is_empty() {
        spread
    } else if stub && !strong_bend(tree, false) {
        spread * (fitted / 0.8).clamp(0.9, 1.5)
    } else {
        let target = if fitted < 1.8 { 1.0 } else { 2.6 };
        spread * (fitted / target).clamp(0.9, 1.1)
    };
    // [design] A very short stem supports a fan of primary stems.
    // Allow extra reach when they dominate the vertical scaffold.
    let fan = stem.length().max < 0.15
        && !strong_bend(tree, false)
        && (tree.levels.len() == 3
            || (primary.length().max > 10.0 * stem.length().max && primary.length().max < 0.4));
    let exposed = g.leaves.is_empty() && strong_bend(tree, false);
    let compact = !fan && stem.length().max < 0.08 && !strong_bend(tree, false);
    let spread = if fan || exposed {
        spread * 1.25
    } else if compact {
        spread * 0.8
    } else {
        spread
    };

    let spread = if unmapped && primary.angle().max <= 90.0 {
        1.0
    } else if strong_bend(tree, false) && stem.length().max > 0.2 && stem.last <= 0.5 {
        spread * (top / (1.95 * mean_width * spread)).clamp(0.75, 1.22)
    } else {
        spread * crown_response(tree, g, mean_width * spread, top)
    };
    // [design] Size cards once. Extra branch reach must not compound
    // with overlap or inflate the extents used to scale the entire model.
    let mut card: f32 = if primary.angle().max >= 85.0 && density > 3500.0 {
        0.48
    } else if tree.levels.len() > 3 {
        0.65
    } else {
        1.0
    };
    // Reduce overlap along long, shallow primary forks.
    let crowding = ((stem.length().max - 0.55) * 5.0).clamp(0.0, 1.0)
        * ((45.0 - primary.angle().max) / 20.0).clamp(0.0, 1.0);
    card *= 1.0 - 0.52 * crowding;
    // A compact leaf row on an open tier may use the full authored span.
    if primary.angle().max > 90.0 && tree.levels.get(2).is_some_and(|l| l.length().max > 0.07) {
        card = card.max(0.8);
    }
    let short_fork = stem.length().max < 0.1 && primary.angle().variance.abs() >= 10.0;
    let basal = tree.levels.len() == 3
        && stem.length().max < 0.2
        && primary.angle().variance == 0.0
        && stem.first <= 0.0;
    let long = primary.length().max > 2.0 * stem.length().max;
    // [design] Compensate for the narrower upper section on low fans.
    let spread = if basal || (short_fork && stem.last >= 0.3 && long) {
        spread * 1.13
    } else {
        spread
    };
    let spread = if short_fork {
        if stem.last < 0.08 || !long {
            spread * 0.8
        } else if stem.last <= 0.5 && tree.levels.len() >= 4 {
            spread * (1.55 - 1.4 * stem.last).clamp(0.90, 1.4)
        } else {
            spread
        }
    } else if strong_bend(tree, false) && !g.leaves.is_empty() && stem.last <= 0.5 {
        spread * 1.06
    } else {
        spread
    };
    let extent = top.max(width * spread);
    let area = g.leaves.iter().map(|l| l.size[0] * l.size[1]).sum::<f32>();
    let coverage = area * card * card / (top * width * spread).max(1e-6);
    card = (card * coverage_scale(tree, coverage)).min(card_limit(&g.leaves, extent));
    for leaf in &mut g.leaves {
        leaf.position[0] *= spread;
        leaf.position[1] *= spread;
        leaf.size = leaf.size.map(|s| s * card);
    }
    for mesh in std::iter::once(g).chain(blades) {
        for (p, n) in mesh.positions.iter_mut().zip(&mut mesh.normals) {
            p[0] *= spread;
            p[1] *= spread;
            *n = norm([n[0], n[1], n[2] * spread]);
        }
    }
}

/// [design] Use fuller sprays in the core and smaller cards near
/// exposed tips. Transform normals by the inverse transpose of the
/// height-dependent radial scale so bark and blade lighting follow it.
#[cfg(test)]
fn taper_crown(g: &mut Geometry, blades: Option<&mut Geometry>, taper: f32, gain: f32, upturn: f32) {
    shape_crown(g, blades, taper, 0.0, Some(gain), upturn);
}

#[cfg(test)]
fn shape_crown(
    g: &mut Geometry,
    blades: Option<&mut Geometry>,
    taper: f32,
    shoulder: f32,
    gain: Option<f32>,
    upturn: f32,
) {
    let [lo, hi] = g.crown;
    let height = (hi - lo).max(1e-5);
    let width = |z: f32| {
        let t = ((z - lo) / height).clamp(0.0, 1.0);
        1.0 + taper * (t - 0.5) + shoulder * (4.0 * t * (1.0 - t) - 0.5)
    };
    let radius = |p: V| p[0].hypot(p[1]);
    let reach = if gain.is_some() {
        g.leaves.iter().map(|l| radius(l.position)).fold(1e-5, f32::max)
    } else {
        1.0
    };
    let lift = |p: V| upturn * radius(p) * (1.0 - ((p[2] - lo) / height).clamp(0.0, 1.0)).powi(2);
    for leaf in &mut g.leaves {
        if let Some(gain) = gain {
            let r = radius(leaf.position) / reach;
            let size = gain * (1.0 - 1.65 * (r - 0.4)).clamp(0.25, 2.0);
            leaf.size = leaf.size.map(|s| s * size);
        }
        let w = width(leaf.position[2]);
        leaf.position[2] += lift(leaf.position);
        leaf.position[0] *= w;
        leaf.position[1] *= w;
    }
    for mesh in std::iter::once(g).chain(blades) {
        for (p, n) in mesh.positions.iter_mut().zip(&mut mesh.normals) {
            let w = width(p[2]);
            let slope = if p[2] > lo && p[2] < hi {
                (taper + 4.0 * shoulder * (1.0 - 2.0 * (p[2] - lo) / height)) / height
            } else {
                0.0
            };
            let falloff = 1.0 - ((p[2] - lo) / height).clamp(0.0, 1.0);
            let radial = upturn * falloff.powi(2) / radius(*p).max(1e-6);
            let dz = if p[2] > lo && p[2] < hi {
                -2.0 * upturn * radius(*p) * falloff / height
            } else {
                0.0
            };
            let det = w * (1.0 + dz) - slope * radial * (p[0] * p[0] + p[1] * p[1]);
            let nz = w * n[2] - slope * (p[0] * n[0] + p[1] * n[1]);
            *n = norm([
                (det * n[0] - radial * p[0] * nz) / w,
                (det * n[1] - radial * p[1] * nz) / w,
                nz,
            ]);
            p[2] += lift(*p);
            p[0] *= w;
            p[1] *= w;
        }
    }
}

/// New Vegas tree generator: preserves exact FNV seed stream and geometry.
fn grow_tree(tree: &Tree, from_axis: &[bool]) -> Geometry {
    let mut g = Geometry::default();
    let mut rng = Rng::new(tree.seed);
    let Some(trunk) = tree.levels.first() else {
        return g;
    };
    let length = trunk.length().sample(0.0, rng.f()).max(1e-4);
    let radius = trunk.radius().sample(0.0, rng.f()).max(0.0);
    let mut budget = Budget { branches: MAX_BRANCHES };
    let at = Branch {
        li: 0,
        base: [0.0, 0.0, 0.0],
        dir: [0.0, 0.0, 1.0],
        length,
        radius,
    };
    grow(tree, from_axis, at, &mut rng, &mut g, &mut budget);
    light_leaves(&mut g.leaves);
    let zs = || g.leaves.iter().map(|l| l.position[2]);
    g.crown = if g.leaves.is_empty() {
        [0.0, g.top()]
    } else {
        [zs().fold(f32::MAX, f32::min), zs().fold(f32::MIN, f32::max)]
    };
    g
}

/// Guard against runaway counts from odd parameters.
pub(crate) const MAX_CHILDREN: f32 = 4096.0;

/// Limits on the whole tree, so a broken file's frequencies (4096 children a level,
/// level after level) cannot grow it without end: past them the tree stops growing
/// [observed: the base game's trees (`Fallout - Meshes.bsa`, 10 files) have at most 5
/// levels, 7284 branch vertices and 6095 leaves; 3-5 levels, speedtree.md §3].
pub const MAX_LEVELS: usize = 8;
pub const MAX_VERTICES: usize = 200_000;
pub const MAX_LEAVES: usize = 20_000;
/// Branches grown (with or without wood: a branch of radius 0 adds no vertices).
pub const MAX_BRANCHES: usize = 50_000;

/// What is left of the whole tree's limits besides the geometry's own counts.
struct Budget {
    branches: usize,
}

/// Golden angle: successive children turn this far around their parent.
const GOLDEN: f32 = 2.399_963;

/// One branch to grow: its level, base point, direction, length and base radius.
struct Branch {
    li: usize,
    base: V,
    dir: V,
    length: f32,
    radius: f32,
}

fn grow(tree: &Tree, from_axis: &[bool], b: Branch, rng: &mut Rng, g: &mut Geometry, budget: &mut Budget) {
    let Branch { li, base, dir, length, radius } = b;
    if budget.branches == 0 || g.positions.len() >= MAX_VERTICES {
        return;
    }
    budget.branches -= 1;
    let lv = &tree.levels[li];
    let segs = lv.segments_along.clamp(1, 32) as usize;
    // Centre line: equal steps, each turned a little from the last by the 6000 spread.
    let bend = lv.bend().variance.to_radians() / segs as f32;
    let mut pts = vec![base];
    let mut dirs = vec![dir];
    let mut d = dir;
    for s in 0..segs {
        if s > 0 && bend > 0.0 {
            let axis = rotate(perpendicular(d), d, rng.f() * std::f32::consts::TAU);
            d = norm(rotate(d, axis, (2.0 * rng.f() - 1.0) * bend));
        }
        pts.push(add(pts[s], scale(d, length / segs as f32)));
        dirs.push(d);
    }
    if radius > 0.0 {
        tube(lv, &pts, &dirs, radius, g);
    }

    let child = li + 1;
    let levels = tree.levels.len().min(MAX_LEVELS);
    if child >= levels {
        return;
    }
    let cl = &tree.levels[child];
    let leafy = child == levels - 1;
    let axis_reading = from_axis.get(child).copied().unwrap_or(false);
    // Children per unit of length (6012), rounded up or down at random.
    let n = (lv.frequency.max(0.0) * length + rng.f()).floor().min(MAX_CHILDREN) as usize;
    let mut azimuth = rng.f() * std::f32::consts::TAU;
    for k in 0..n {
        let frac = (k as f32 + rng.f()) / n as f32;
        let t = lv.first + (lv.last - lv.first) * frac;
        let (at, along) = point_at(&pts, &dirs, t);
        if leafy {
            if tree.leaf_maps.is_empty() || g.leaves.len() >= MAX_LEAVES {
                return;
            }
            let map = ((rng.f() * tree.leaf_maps.len() as f32) as usize).min(tree.leaf_maps.len() - 1);
            let m = &tree.leaf_maps[map];
            let s = 0.85 + 0.3 * rng.f();
            g.leaves.push(Leaf {
                position: at,
                map,
                size: [m.size[0] * s, m.size[1] * s],
                pivot: m.pivot,
                normal: [0.0, 0.0, 1.0],
                wind_weight: 0.0,
            });
            continue;
        }
        let clen = cl.length().sample(t, rng.f()).max(1e-4);
        let parent_r = radius * lv.taper().y(t).max(0.0);
        let crad = cl.radius().sample(t, rng.f()).clamp(0.0, parent_r.max(0.0));
        // Measured from the plane across the parent, positive towards its tip
        // [hypothesis: WhiteOak01's level-1 range −10° to 60° only makes sense so]; from
        // the parent's axis for branches springing from a stub (`springs_from_stub`).
        let angle = if axis_reading {
            cl.angle().sample(t, 1.0 - rng.f()).to_radians()
        } else {
            std::f32::consts::FRAC_PI_2 - cl.angle().sample(t, rng.f()).to_radians()
        };
        azimuth += GOLDEN + 0.3 * (2.0 * rng.f() - 1.0);
        let axis = rotate(perpendicular(along), along, azimuth);
        let cdir = norm(rotate(along, axis, angle));
        grow(tree, from_axis, Branch { li: child, base: at, dir: cdir, length: clen, radius: crad }, rng, g, budget);
    }
}

/// Rings of `segments_around` (at least 3) vertices at each centre-line point, radius
/// tapered by the 6006 curve; quads between rings, wound counter-clockwise from outside.
/// The bark texture repeats `texture_repeat` times around and along.
fn tube(lv: &Level, pts: &[V], dirs: &[V], radius: f32, g: &mut Geometry) {
    let sides = lv.segments_around.clamp(3, 32) as usize;
    let first = g.positions.len() as u32;
    let [around, along] = lv.texture_repeat.map(|r| if r > 0.0 { r } else { 1.0 });
    let mut u = perpendicular(dirs[0]);
    let segs = pts.len() - 1;
    for (i, (&p, &d)) in pts.iter().zip(dirs).enumerate() {
        // Carry the frame along so the rings do not twist.
        u = norm(sub(u, scale(d, dot(u, d))));
        let v = cross(d, u);
        let s = i as f32 / segs as f32;
        let r = radius * lv.taper().y(s).max(0.0);
        for k in 0..=sides {
            let a = k as f32 / sides as f32 * std::f32::consts::TAU;
            let n = add(scale(u, a.cos()), scale(v, a.sin()));
            g.positions.push(add(p, scale(n, r)));
            g.normals.push(n);
            g.uvs.push([around * k as f32 / sides as f32, along * s]);
        }
    }
    let row = sides as u32 + 1;
    for i in 0..segs as u32 {
        for k in 0..sides as u32 {
            let a = first + i * row + k;
            let (b, c, d) = (a + 1, a + row + 1, a + row);
            g.indices.extend([a, b, c, a, c, d]);
        }
    }
}

/// How many times its parent's length level i's shortest branch must be at least for the
/// parent to count as a stub [design: a clear margin; EuonymusBush01's stems are 10 times
/// its trunk, WastelandShrub01's stems half its trunk, WhiteOak01's branches under a
/// tenth of its trunk (speedtree.md §7)].
pub const STUB_RATIO: f32 = 2.0;

/// Level i's shortest branch over its parent's longest (6004 ranges and spreads; infinite
/// under a parent of no length), or None for the trunk or a missing level.
pub fn length_ratio(tree: &Tree, i: usize) -> Option<f32> {
    let parent = tree.levels.get(i.checked_sub(1)?)?;
    let (p, c) = (parent.length(), tree.levels.get(i)?.length());
    let longest_parent = p.min.max(p.max) + p.variance.abs();
    let shortest = c.min.min(c.max) - c.variance.abs();
    Some(if longest_parent > 0.0 { shortest / longest_parent } else if shortest > 0.0 { f32::INFINITY } else { 0.0 })
}

/// Whether level `i`'s branches spring from a stub: its shortest branch is at least
/// [`STUB_RATIO`] times its parent's longest. Their 6007 angle is then measured from the
/// parent's axis, not from the plane across it (speedtree.md §4, §7) [hypothesis: fitted
/// to the three base-game trees' billboards; EuonymusBush01's stems (10-40°) on a 0.01
/// trunk stand up only so, while WhiteOak01's branches on its 0.5 trunk fit the plane
/// reading].
pub fn springs_from_stub(tree: &Tree, i: usize) -> bool {
    length_ratio(tree, i).is_some_and(|r| r >= STUB_RATIO)
}

/// Point and direction at fraction t of a centre line.
fn point_at(pts: &[V], dirs: &[V], t: f32) -> (V, V) {
    let segs = pts.len() - 1;
    let x = t.clamp(0.0, 1.0) * segs as f32;
    let i = (x.floor() as usize).min(segs - 1);
    let f = x - i as f32;
    (add(pts[i], scale(sub(pts[i + 1], pts[i]), f)), dirs[i + 1])
}

/// The lighting normals of NVForever's Physical lighting (#3827, part 3b) in place of
/// [`light_leaves`]'s: a dome around the crown's core (the leaves' box centre, lowered to 35 %
/// of its height): out from that core, with an upward part of three quarters of the leaf's
/// height above it plus a quarter of the crown's reach, so a crown
/// shades as a dense volume and its underside still sees the sky [design, chosen by eye on
/// #3828's branch; speedtree.md §6]. The CNAM dimming still darkens the crown towards its
/// bottom; this rule's upward normals keep the two from compounding into a black underside.
pub fn canopy_normals(leaves: &mut [Leaf]) {
    if leaves.is_empty() {
        return;
    }
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for l in leaves.iter() {
        for axis in 0..3 {
            lo[axis] = lo[axis].min(l.position[axis]);
            hi[axis] = hi[axis].max(l.position[axis]);
        }
    }
    let core = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2] + 0.35 * (hi[2] - lo[2])];
    let max_r = leaves
        .iter()
        .map(|l| {
            let d = sub(l.position, core);
            dot(d, d).sqrt()
        })
        .fold(0.0f32, f32::max)
        .max(1e-4);
    for l in leaves.iter_mut() {
        let d = sub(l.position, core);
        let nz = d[2].max(0.0) * 0.75 + 0.25 * max_r;
        l.normal = norm([d[0], d[1], nz]);
    }
}

fn light_leaves(leaves: &mut [Leaf]) {
    if leaves.is_empty() {
        return;
    }
    let mut c = [0.0; 3];
    for l in leaves.iter() {
        c = add(c, l.position);
    }
    c = scale(c, 1.0 / leaves.len() as f32);
    // Outward around the crown only (no vertical part): the top-to-bottom darkening is
    // left to the CNAM dimming (Geometry::brightness), which would otherwise be counted
    // twice by down-facing normals under the crown.
    for l in leaves.iter_mut() {
        let out = sub(l.position, c);
        let out = [out[0], out[1], 0.0];
        let n = if dot(out, out) > 1e-12 { norm(out) } else { [0.0, 0.0, 0.0] };
        l.normal = norm(add(n, [0.0, 0.0, 1.0]));
    }
}

type V = [f32; 3];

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
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: V) -> V {
    let l = dot(a, a).sqrt();
    if l > 0.0 {
        scale(a, 1.0 / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}
/// A unit vector perpendicular to `d`.
fn perpendicular(d: V) -> V {
    let other = if d[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    norm(cross(d, other))
}
/// `v` turned by `angle` radians about the unit `axis` (Rodrigues).
fn rotate(v: V, axis: V, angle: f32) -> V {
    let (s, c) = angle.sin_cos();
    add(add(scale(v, c), scale(cross(axis, v), s)), scale(axis, dot(axis, v) * (1.0 - c)))
}

/// SplitMix64: small, fast and fully determined by the seed.
struct Rng(u64);

impl Rng {
    fn new(seed: u32) -> Rng {
        Rng(seed as u64 ^ 0x9E37_79B9_7F4A_7C15)
    }
    /// Uniform in [0, 1).
    fn f(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taper_keeps_blades_attached_and_concentrates_area_near_the_axis() {
        let mut tree = Geometry {
            positions: vec![[0.0, 0.0, 0.25], [0.3, 0.0, 0.25], [0.3, 0.0, 0.75]],
            normals: vec![[1.0, 0.0, 0.0]; 3],
            crown: [0.0, 1.0],
            ..Geometry::default()
        };
        let mut blades = tree.clone();
        tree.leaves = tree.positions.iter().map(|&position| Leaf {
            position, map: 0, size: [0.1, 0.05], pivot: [0.5, 0.5], normal: [0.0, 0.0, 1.0], wind_weight: 0.0,
        }).collect();
        taper_crown(&mut tree, Some(&mut blades), -0.8, 1.5, 0.4);
        assert_eq!(tree.positions, blades.positions);
        assert_eq!(tree.normals, blades.normals);
        for (i, leaf) in tree.leaves.iter().enumerate() {
            assert_eq!(leaf.position, tree.positions[i]);
            assert!((dot(tree.normals[i], tree.normals[i]) - 1.0).abs() < 1e-5);
            assert_eq!(leaf.size[0], 2.0 * leaf.size[1]);
        }
        assert!(tree.leaves[0].size[0] > tree.leaves[1].size[0]);
        assert!(tree.positions[1][0] > tree.positions[2][0]);
        assert!(tree.positions[1][2] > 0.25);
    }

    #[test]
    fn shoulder_keeps_blade_seams_and_leaf_origins_on_the_frame() {
        let mut wood = Geometry {
            positions: vec![[0.3, 0.0, 0.25], [0.3, 0.0, 0.5], [0.3, 0.0, 0.75]],
            normals: vec![[1.0, 0.0, 0.0]; 3],
            crown: [0.0, 1.0],
            ..Geometry::default()
        };
        let mut blades = wood.clone();
        for &position in &wood.positions {
            wood.leaves.push(Leaf {
                position, map: 0, size: [0.1, 0.08], pivot: [0.5, 0.5], normal: [0.0, 0.0, 1.0], wind_weight: 0.0,
            });
        }
        shape_crown(&mut wood, Some(&mut blades), 0.0, 0.3, None, 0.0);
        assert_eq!(wood.positions, blades.positions);
        assert_eq!(wood.normals, blades.normals);
        for (i, leaf) in wood.leaves.iter().enumerate() {
            assert_eq!(leaf.position, wood.positions[i]);
            assert_eq!(leaf.size, [0.1, 0.08]);
        }
        assert!(wood.positions[1][0] > wood.positions[0][0]);
        assert!(wood.normals[0][2] < 0.0 && wood.normals[2][2] > 0.0);
    }

    #[test]
    fn canopy_normals_point_up_and_out_from_the_lowered_core() {
        let leaf = |p: [f32; 3]| Leaf {
            position: p, map: 0, size: [1.0, 1.0], pivot: [0.5, 0.5], normal: [0.0; 3], wind_weight: 0.0,
        };
        let mut leaves = vec![leaf([-10.0, 0.0, 0.0]), leaf([10.0, 0.0, 0.0]), leaf([0.0, 0.0, 20.0]), leaf([0.0, 0.0, 0.0])];
        canopy_normals(&mut leaves);
        for l in &leaves {
            let n = l.normal;
            assert!(((n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() - 1.0).abs() < 1e-4, "unit: {n:?}");
            assert!(n[2] > 0.0, "always up: {n:?}");
        }
        assert!(leaves[0].normal[0] < 0.0 && leaves[1].normal[0] > 0.0, "out from the core");
        assert!(leaves[2].normal[2] > leaves[0].normal[2], "the top faces up more than the sides");
    }
}
