pub const BREEZE: f32 = 0.30;
pub const SECUNDA: &str = "sky\\secunda";
/// Exterior sun-to-ambient contrast calibration for Oblivion (no FNV `IMGS` worldspace
/// image space: slightly crisper sun punch and deeper shadow fill for Tamriel & IC).
pub const EXTERIOR_SUN_GAIN: f32 = 1.15;
pub const EXTERIOR_AMBIENT_GAIN: f32 = 0.84;
/// Minimum exterior sun shadow distance in Oblivion when shadows are enabled.
pub const EXTERIOR_SHADOW_MIN_DISTANCE: f32 = 12_000.0;
/// Oblivion exterior grass lighting `(ambient, sun)` and fade range for crisp sunlit meadows.
pub const GRASS_LIGHT: (f32, f32) = (1.0, 0.65);
pub const GRASS_FADE_RANGE_MIN: f32 = 2_000.0;

pub fn moon_enabled(flags: u8, secunda: bool) -> bool {
    flags & if secunda { 0x40 } else { 0x80 } != 0
}

pub fn tree_limit(far: f32) -> f32 {
    if far > 0.0 {
        far
    } else {
        125_000.0
    }
}

pub fn far_mesh(path: &str) -> Option<String> {
    // By `get`, not slicing: a path ending in a character of several bytes has no `.nif`
    // and is not cut inside that character (TES4Forever #14).
    fn tail(s: &str) -> Option<&str> {
        s.get(s.len().checked_sub(4)?..)
    }
    if !tail(path).is_some_and(|t| t.eq_ignore_ascii_case(".nif")) {
        return None;
    }
    let stem = &path[..path.len() - 4];
    let already_far = tail(stem).is_some_and(|t| t.eq_ignore_ascii_case("_far"));
    (!already_far).then(|| format!("{stem}_far.nif"))
}

/// Grid step radius (Chebyshev distance from camera cell) for Oblivion's extended
/// render-only distant static architecture/ruins/bridges/rocks (`5` = 11×11 cells).
pub const DISTANT_STATIC_RADIUS: i32 = 5;

/// Minimum scaled `OBND` bounding radius (game units) required to draw an unflagged
/// `STAT` structure in Oblivion's extended distant ring at Chebyshev cell distance
/// `cell_dist` (`3..=DISTANT_STATIC_RADIUS`), keeping hills rich with buildings,
/// Ayleid ruins, bridges, walls, and boulders while skipping tiny clutter/props.
pub fn distant_static_admits(cell_dist: i32, bound_radius: f32, scale: f32) -> bool {
    if cell_dist <= 0 || cell_dist > DISTANT_STATIC_RADIUS {
        return false;
    }
    if !bound_radius.is_finite() || !scale.is_finite() || bound_radius <= 0.0 || scale <= 0.0 {
        return false;
    }
    let scaled = bound_radius * scale;
    let min_radius = match cell_dist {
        1..=3 => 150.0,
        4 => 210.0,
        _ => 280.0,
    };
    scaled >= min_radius
}

/// Oblivion `LAND` top-down remaining-alpha partition weights for a single vertex/texel.
///
/// Oblivion's CS landscape painter writes normalized additive brush weights across `ATXT`
/// layers (e.g. `0.5 GrassA + 0.5 GrassB` over `BTXT = TerrainMud01.dds`), so naive
/// sequential Porter-Duff `over` blending leaks `25%` of dark-brown `BTXT` along every
/// 50/50 transition contour ring. Walking layers from top (`highest layer`) to bottom
/// while clamping each layer against remaining opacity `rem` gives `(base_weight, layer_weights)`
/// where `base_weight + sum(layer_weights) == 1.0`, eliminating dark brown contour rings
/// while preserving stacked opaque roads/overrides.
pub fn oblivion_land_weights(alphas: &[f32]) -> (f32, Vec<f32>) {
    let mut weights = vec![0.0f32; alphas.len()];
    let mut rem = 1.0f32;
    for (i, &a) in alphas.iter().enumerate().rev() {
        let clamped = if a.is_finite() { a.clamp(0.0, 1.0) } else { 0.0 };
        let w = clamped.min(rem);
        weights[i] = w;
        rem = (rem - w).max(0.0);
    }
    (rem, weights)
}

/// Converts Oblivion top-down `LAND` layer opacities (`alphas[layer][vertex]`) in-place
/// into mathematically equivalent bottom-to-top Porter-Duff `over` opacities so the
/// standard folded terrain shader reproduces exact Oblivion weights with zero `BTXT`
/// contour-ring bleed and zero shader changes.
pub fn normalize_oblivion_layer_alphas(alphas: &mut [Vec<f32>]) {
    let n_layers = alphas.len();
    if n_layers < 2 {
        return;
    }
    let n_verts = alphas[0].len();
    let mut raw = vec![0.0f32; n_layers];
    for v in 0..n_verts {
        for (l, grid) in alphas.iter().enumerate() {
            raw[l] = grid.get(v).copied().unwrap_or(0.0);
        }
        let (base_w, weights) = oblivion_land_weights(&raw);
        let mut acc = base_w;
        for (l, &w) in weights.iter().enumerate() {
            acc += w;
            if let Some(slot) = alphas[l].get_mut(v) {
                *slot = if acc > 1e-6 { (w / acc).clamp(0.0, 1.0) } else { 0.0 };
            }
        }
    }
}

/// Deterministic two-tap rotated UV offset for Oblivion L4 LOD diffuse bakes so large
/// mid-distance grass/dirt hillsides break up 256-unit tiling patterns cleanly.
pub fn lod_anti_tile_taps(u: f32, v: f32) -> ([f32; 2], [f32; 2], f32) {
    let cell_x = (u * 0.25).floor();
    let cell_y = (v * 0.25).floor();
    let fx = (u * 0.25 - cell_x).clamp(0.0, 1.0);
    let fy = (v * 0.25 - cell_y).clamp(0.0, 1.0);
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let blend = (0.5 - (sx - 0.5).abs().max((sy - 0.5).abs())).clamp(0.0, 0.5);
    let h = ((cell_x as i32).wrapping_mul(374_761_393)
        ^ (cell_y as i32).wrapping_mul(668_265_263)) as u32;
    let angle = ((h & 3) as f32) * std::f32::consts::FRAC_PI_2 + 0.37;
    let (sn, cs) = angle.sin_cos();
    let ox = ((h >> 8) & 255) as f32 / 255.0;
    let oy = ((h >> 16) & 255) as f32 / 255.0;
    let u2 = u * cs - v * sn + ox;
    let v2 = u * sn + v * cs + oy;
    ([u, v], [u2, v2], blend)
}

/// [design] PBR crown leaf brightness factor (`[0.24, 1.0]`) for Oblivion trees:
/// combines vertical crown-height shading with radial core-to-rim interior occlusion
/// so inner foliage crevices keep shading depth under Bevy AgX while preserving sunlit
/// outer tips. The transfer curve and floor are engine design choices, not shader rules.
pub fn oblivion_crown_leaf_brightness(
    dimming: f32,
    dimming_on: bool,
    height_frac: f32,
    radial_norm: f32,
) -> f32 {
    let d = if dimming.is_finite() { dimming.clamp(0.0, 1.0) } else { 0.0 };
    if d <= 0.0 {
        return 1.0;
    }
    let d_eff = d.max(0.45);
    let h = height_frac.clamp(0.0, 1.0);
    let r = radial_norm.clamp(0.0, 1.0);
    let vert = (1.0 - 0.62 * d_eff) + 0.62 * d_eff * h.powf(0.45);
    let rad_strength = if dimming_on { 0.58 } else { 0.42 };
    let radial = (1.0 - rad_strength * d_eff) + rad_strength * d_eff * r.powf(0.80);
    (vert * radial).clamp(0.24, 1.0)
}

/// Softens SpeedTree frond brightness on Oblivion so shaded frond undersides keep
/// natural foliage readability while preserving crown shading depth.
pub fn oblivion_leaf_brightness(raw_dim: f32, height_frac: f32) -> f32 {
    let base = raw_dim.clamp(0.22, 1.0);
    let h = height_frac.clamp(0.0, 1.0);
    (base * (0.88 + 0.12 * h)).clamp(0.22, 1.0)
}

/// Alpha-test cutoff (128/255) for Oblivion two-sided SpeedTree frond meshes.
pub const TES4_FROND_ALPHA_CUTOFF: f32 = 128.0 / 255.0;

/// Generates Oblivion SpeedTree wood/leaf-card geometry and segmented atlas frond strips
/// from a parsed `.spt` recipe (after `align_tes4_leaf_rows()`).
pub fn generate_tes4_tree_geometry(spt: &fnv_spt::Tree) -> (fnv_spt::Geometry, fnv_spt::Geometry) {
    fnv_spt::generate::generate_tes4_with_fronds(spt)
}

/// Builds a Bevy `Mesh` for Oblivion segmented SpeedTree frond strips using raw `UV_0`
/// coordinates directly (tag 10003 composite atlas UVs, no V-flip or leaf-row remap).
/// Returns `None` when the recipe emits no frond triangles.
pub fn build_tes4_frond_mesh(
    fronds: &fnv_spt::Geometry,
    wood: &fnv_spt::Geometry,
    leaf_dimming: Option<f32>,
) -> Option<bevy::mesh::Mesh> {
    if fronds.indices.is_empty() || fronds.positions.is_empty() {
        return None;
    }
    let mut mesh = bevy::mesh::Mesh::new(
        bevy::mesh::PrimitiveTopology::TriangleList,
        bevy::asset::RenderAssetUsages::RENDER_WORLD,
    );
    mesh.insert_attribute(bevy::mesh::Mesh::ATTRIBUTE_POSITION, fronds.positions.clone());
    mesh.insert_attribute(bevy::mesh::Mesh::ATTRIBUTE_NORMAL, fronds.normals.clone());
    mesh.insert_attribute(bevy::mesh::Mesh::ATTRIBUTE_UV_0, fronds.uvs.clone());
    if fronds.wind_weights.len() == fronds.positions.len() {
        let w: Vec<[f32; 2]> = fronds.wind_weights.iter().map(|&v| [v, 1.0]).collect();
        mesh.insert_attribute(bevy::mesh::Mesh::ATTRIBUTE_UV_1, w);
    }
    if let Some(d) = leaf_dimming {
        let top = wood.top().max(1.0);
        let colours: Vec<[f32; 4]> = fronds
            .positions
            .iter()
            .map(|p| {
                let b = oblivion_leaf_brightness(
                    wood.brightness(d, p[2]),
                    (p[2] / top).clamp(0.0, 1.0),
                );
                let l = b.clamp(0.0, 1.0).powf(2.2);
                [l, l, l, 1.0]
            })
            .collect();
        mesh.insert_attribute(bevy::mesh::Mesh::ATTRIBUTE_COLOR, colours);
    }
    mesh.insert_indices(bevy::mesh::Indices::U32(fronds.indices.clone()));
    Some(mesh)
}

/// Two-sided alpha-masked PBR material base for Oblivion SpeedTree frond meshes
/// bound to `rec.leaf_texture` (composite atlas) and animated with branch rock wind.
pub fn tes4_frond_standard_material(
    image: bevy::prelude::Handle<bevy::prelude::Image>,
) -> bevy::pbr::StandardMaterial {
    bevy::pbr::StandardMaterial {
        base_color: bevy::prelude::Color::WHITE,
        base_color_texture: Some(image),
        alpha_mode: bevy::prelude::AlphaMode::Mask(TES4_FROND_ALPHA_CUTOFF),
        cull_mode: None,
        double_sided: true,
        perceptual_roughness: 1.0,
        reflectance: 0.1,
        ..Default::default()
    }
}

/// Preserve authored SpeedTree `4005 * 10 * Size` card dimensions and aspect ratio
/// (docs/spec-notes/speedtree.md), applying only a generous safety cap (`[design]`)
/// for malformed recipes.
pub fn oblivion_leaf_card_size(_model_path: &str, tree_size: f32, raw_size: [f32; 2], tree_scale: f32) -> [f32; 2] {
    if !tree_scale.is_finite() || tree_scale <= 0.0 || !tree_size.is_finite() || tree_size <= 0.0 {
        return [0.0; 2];
    }
    const MAX_WORLD_CARD: f32 = 2000.0;
    fnv_spt::fit_card(raw_size, MAX_WORLD_CARD / tree_scale)
}

use bevy::camera::primitives::Aabb;
use bevy::prelude::{Assets, Handle, Image, Mat4, Mesh, StandardMaterial, Transform, Vec3};
use std::collections::HashMap;

/// CPU input shared by the near-tree renderer and cold-load regression tests.
pub struct TreeGeometry {
    pub record: fnv_world::placed::TreeRecord,
    pub recipe: fnv_spt::Tree,
    pub wood: fnv_spt::Geometry,
    pub strips: fnv_spt::Geometry,
    pub scale: f32,
    pub tes4: bool,
}

pub struct CardMesh {
    pub mesh: Mesh,
    pub cards: Vec<(u32, Vec3)>,
    pub bounds: Aabb,
    pub reach: f32,
    pub whole_area: f32,
    pub kept_area: f32,
    pub image: Handle<Image>,
}

pub struct FrondMesh {
    pub mesh: Mesh,
    pub material: StandardMaterial,
    pub bounds: Aabb,
}

#[derive(Default)]
pub struct Foliage {
    pub cards: Option<CardMesh>,
    pub fronds: Option<FrondMesh>,
}

// [design] Stable across cache rebuilds within a launch. This neither consumes
// generator draws nor associates a species, file path or FormID with a variant.
fn variant_seed(embedded: u32, seeds: &[u32]) -> u32 {
    use std::hash::{BuildHasher, RandomState};
    use std::sync::LazyLock;
    static SESSION: LazyLock<RandomState> = LazyLock::new(RandomState::new);
    match seeds {
        [] => embedded,
        [seed] => *seed,
        list => list[(SESSION.hash_one((embedded, list)) % list.len() as u64) as usize],
    }
}

// Deterministic per-card hash indexed BEFORE alpha trimming so an empty atlas cell never
// shifts mirroring or color-variance draws on subsequent cards.
fn card_hash(seed: u32, index: usize, salt: u64) -> u64 {
    use std::hash::BuildHasher;
    std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default().hash_one((seed, index as u64, salt))
}

/// Horizontal mirroring flag (~50% true) matching SpeedTree 4.x's mirrored card slots.
fn card_mirrored(seed: u32, index: usize) -> bool {
    (card_hash(seed, index, 0xA5A5_5A5A) & 1) != 0
}

// Use a separate stream so enabling CNAM angle variation cannot move a single branch.
// Index before alpha trimming: an empty atlas cell must not shift subsequent draws.
fn card_rotation(seed: u32, index: usize, min: f32, max: f32) -> (f32, f32) {
    use std::hash::BuildHasher;
    let hash = std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default().hash_one((seed, index as u64));
    let u = (hash >> 40) as f32 / 16_777_216.0;
    (min + (max - min) * u).to_radians().sin_cos()
}

/// Applies Oblivion foliage pipeline defs (`OBLIVION_FOLIAGE` on fragment pass for both
/// main pass and depth prepass, plus SSAO opt-out so baked SpeedTree interior crown AO is
/// not double-darkened). No-op on Fallout New Vegas.
pub fn specialize_oblivion_foliage_pipeline(
    descriptor: &mut bevy::render::render_resource::RenderPipelineDescriptor,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    nvf_assets::ambient_occlusion_opt_out(descriptor);
    if let Some(fragment) = descriptor.fragment.as_mut() {
        fragment.shader_defs.push("OBLIVION_FOLIAGE".into());
    }
}

/// Standard PBR material base for leaf cards (`0.42` double-sided mask on Oblivion to
/// preserve fine foliage edges; `0.5` single-sided mask unchanged on FNV/TTW).
pub fn leaf_standard_material(image: Handle<Image>, oblivion: bool) -> StandardMaterial {
    StandardMaterial {
        base_color_texture: Some(image),
        alpha_mode: bevy::prelude::AlphaMode::Mask(if oblivion { 0.42 } else { 0.5 }),
        cull_mode: None,
        double_sided: oblivion,
        perceptual_roughness: 1.0,
        reflectance: 0.1,
        ..Default::default()
    }
}

/// Spawns a bark part (rigid wood mesh, with optional discrete `BarkLod` switching).
#[allow(clippy::too_many_arguments)]
pub fn spawn_bark_tree_part<M: bevy::pbr::Material>(
    commands: &mut bevy::prelude::Commands,
    parent: bevy::prelude::Entity,
    mesh: Handle<Mesh>,
    material: Handle<M>,
    transform: Transform,
    bounds: Aabb,
    bark_lod1: Option<(Handle<Mesh>, f32)>,
    extra: impl bevy::prelude::Bundle,
) {
    if let Some((lod1, dist)) = bark_lod1 {
        let lod = BarkLod::new(mesh.clone(), lod1, dist);
        spawn_rigid_tree_part(commands, parent, mesh, material, transform, bounds, (extra, lod));
    } else {
        spawn_rigid_tree_part(commands, parent, mesh, material, transform, bounds, extra);
    }
}

/// Returns `true` iff every emitted vertex attribute, crown bound, and leaf field is finite.
fn geometry_is_finite(g: &fnv_spt::Geometry) -> bool {
    g.positions.iter().flatten().all(|v| v.is_finite())
        && g.normals.iter().flatten().all(|v| v.is_finite())
        && g.uvs.iter().flatten().all(|v| v.is_finite())
        && g.wind_weights.iter().all(|v| v.is_finite())
        && g.crown.iter().all(|v| v.is_finite())
        && g.leaves.iter().all(|l| {
            l.position.iter().all(|v| v.is_finite())
                && l.normal.iter().all(|v| v.is_finite())
                && l.size.iter().all(|v| v.is_finite())
                && l.pivot.iter().all(|v| v.is_finite())
                && l.wind_weight.is_finite()
        })
}

/// Moderately soften branch dimming on Oblivion because trunks also receive real-time
/// canopy shadow maps; FNV/TTW keeps the authored brightness unchanged.
pub fn bark_brightness(raw: f32, oblivion: bool) -> f32 {
    if oblivion { 0.40 + 0.60 * raw } else { raw }
}

/// Discrete branch-volume LOD (`9012` MaxVol <-> `9008` MinVol) with hysteresis.
#[derive(bevy::prelude::Component)]
pub struct BarkLod {
    pub lod0: Handle<Mesh>,
    pub lod1: Handle<Mesh>,
    pub dist_sq: f32,
    pub coarse: bool,
}

impl BarkLod {
    pub fn new(lod0: Handle<Mesh>, lod1: Handle<Mesh>, dist: f32) -> Self {
        Self { lod0, lod1, dist_sq: dist * dist, coarse: false }
    }
}

/// Switches Oblivion bark meshes between LOD 0 (`9012`) and LOD 1 (`9008`) by camera distance.
pub fn update_bark_lod(
    camera: bevy::prelude::Query<&bevy::prelude::GlobalTransform, bevy::prelude::With<nvf_play::PlayerCamera>>,
    mut bark: bevy::prelude::Query<(&bevy::prelude::GlobalTransform, &mut BarkLod, &mut bevy::prelude::Mesh3d)>,
) {
    let Ok(eye) = camera.single().map(|c| c.translation()) else { return };
    for (local, mut lod, mut mesh) in &mut bark {
        let d2 = local.translation().distance_squared(eye);
        let want_coarse = if lod.coarse {
            d2 >= lod.dist_sq * 0.85
        } else {
            d2 > lod.dist_sq * 1.15
        };
        if want_coarse != lod.coarse {
            lod.coarse = want_coarse;
            mesh.0 = if want_coarse { lod.lod1.clone() } else { lod.lod0.clone() };
        }
    }
}

/// Two deterministic `[-1, 1]` draws for `.spt` tag `4002` per-card color variance.
fn card_color_jitter(seed: u32, index: usize) -> (f32, f32) {
    let h = card_hash(seed, index, 0x9E37_79B9);
    let a = ((h >> 40) as f32 / 16_777_216.0) * 2.0 - 1.0;
    let b = (((h >> 16) & 0xFF_FFFF) as f32 / 16_777_216.0) * 2.0 - 1.0;
    (a, b)
}

/// Billboard geometry for the distant batch and the single-tree fallback.
/// [observed] Non-square TES4 test markers project as height-sized squares.
/// Keep raw BNAM available to record readers and preserve Fallout's aspect.
pub fn tree_billboard(
    lo: &fnv_esm::LoadOrder,
    schema: &fnv_esm::Schema,
    tree: u32,
) -> Option<([f32; 2], String)> {
    let (mut size, texture) = fnv_world::placed::tree_billboard(lo, schema, tree)?;
    if lo.plugins.first()?.format == fnv_esm::HeaderFormat::Tes4 {
        let height = size[1];
        if !height.is_finite() || height <= 0.0 {
            return None;
        }
        size = [height; 2];
    }
    Some((size, texture))
}

// [hypothesis] Normalized stem length times ten game units per size unit.
// Use nominal size until the seed-dependent coefficient on 2007 is known.
// An independent random draw increased per-seed height error in replay.
fn recipe_scale(entries: &[fnv_spt::Entry]) -> Option<f32> {
    let base = entries.iter().rev().find(|e| e.tag == 2006)?.payload.f32()?;
    let scale = 10.0 * base;
    (scale.is_finite() && scale > 0.0).then_some(scale)
}

impl TreeGeometry {
    /// TES4 increases attenuation with branch dimming. The crown gradient
    /// remains an approximation. Fallout specifies the brightness floor.
    pub fn branch_brightness(&self, dimming: f32, z: f32) -> f32 {
        if self.tes4 && !dimming.is_finite() {
            return 1.0;
        }
        let floor = if self.tes4 { 1.0 - dimming } else { dimming };
        self.wood.brightness(floor, z)
    }

    /// Trunk wind flexibility (`6002` at base) for Oblivion trees; `-1.0` for FNV so
    /// Fallout's existing `h * h` sway shader stays unchanged. Preserves explicit `0.0`
    /// flexibility so rigid trunks keep stationary bark, fronds, trunk-sway leaf anchors,
    /// and crown shadow (independent per-card leaf rustle remains driven by `rustle_speed`).
    pub fn trunk_flexibility(&self) -> f32 {
        if !self.tes4 {
            return -1.0;
        }
        self.recipe
            .levels
            .first()
            .map(|l| l.curves[2].at(0.0))
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(0.25)
            .clamp(0.0, 1.5)
    }

    /// Conservative crown shadow sphere `(centre.xyz, radius)` in mesh units holding every
    /// leaf card across its reach plus any worst-case differential wind displacement between
    /// the crown center's height-based rock weight (`tree.wesl` `tes4_rock_weight`) and each
    /// card's inherited trunk attachment weight (`l.wind_weight`).
    pub fn crown_sphere(
        &self,
        places: impl Iterator<Item = Vec3> + Clone,
        reach: f32,
    ) -> bevy::math::Vec4 {
        let (lo, hi) = places
            .clone()
            .fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), p| (lo.min(p), hi.max(p)));
        if lo.x > hi.x {
            return bevy::math::Vec4::ZERO;
        }
        let centre = (lo + hi) * 0.5;
        let far = places.map(|p| p.distance(centre)).fold(0.0f32, f32::max);
        let wind_diff = if self.tes4 {
            let height = self.wood.top().max(1e-4);
            let flex = self.trunk_flexibility().max(0.0);
            let h_c = (centre.z / height).clamp(0.0, 1.5);
            let crown_w = ((flex / fnv_spt::tes4::TES4_WIND_FLEX_REF) * h_c * h_c)
                .clamp(0.0, fnv_spt::tes4::TES4_WIND_WEIGHT_MAX);
            let max_dw = self
                .wood
                .leaves
                .iter()
                .map(|l| (l.wind_weight.clamp(0.0, fnv_spt::tes4::TES4_WIND_WEIGHT_MAX) - crown_w).abs())
                .fold(0.0f32, f32::max);
            // Matches `ROCK = 0.25` in `tree.wesl` at full wind strength (`1.0`).
            max_dw * 0.25 * height
        } else {
            0.0
        };
        centre.extend(far + reach + wind_diff)
    }

    /// Conservative mesh-space AABB sway padding covering peak TES4 rock displacement.
    pub fn sway_pad(&self) -> f32 {
        let top = self.wood.top();
        let base = 0.3 * top;
        if !self.tes4 {
            return base;
        }
        let peak_w = self
            .wood
            .wind_weights
            .iter()
            .copied()
            .chain(self.wood.leaves.iter().map(|l| l.wind_weight))
            .filter(|w| w.is_finite())
            .fold(0.0f32, |a, w| a.max(w.clamp(0.0, fnv_spt::tes4::TES4_WIND_WEIGHT_MAX)));
        base.max(peak_w * 0.25 * top)
    }

    /// Builds a Bevy `Mesh` for one bark LOD level (`wood`), embedding TES4 per-vertex
    /// wind flexibility weights in `UV_1` and softened branch dimming when configured.
    pub fn bark_mesh(&self, wood: &fnv_spt::Geometry) -> Mesh {
        let mut mesh = Mesh::new(
            bevy::mesh::PrimitiveTopology::TriangleList,
            bevy::asset::RenderAssetUsages::RENDER_WORLD,
        );
        if let Some(d) = self.record.branch_dimming {
            let c: Vec<[f32; 4]> = wood
                .positions
                .iter()
                .map(|p| tree_dim_colour(bark_brightness(self.branch_brightness(d, p[2]), self.tes4)))
                .collect();
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, c);
        }
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, wood.positions.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, wood.normals.clone());
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, wood.uvs.clone());
        if self.tes4 && wood.wind_weights.len() == wood.positions.len() {
            let w: Vec<[f32; 2]> = wood.wind_weights.iter().map(|&v| [v, 1.0]).collect();
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, w);
        }
        mesh.insert_indices(bevy::mesh::Indices::U32(wood.indices.clone()));
        mesh
    }

    /// Optional discrete LOD 1 bark geometry (`9008` MinVol vs `9012` MaxVol) and
    /// world-unit camera switch distance derived from tags `2003`/`2001`.
    /// Returns `None` when tag `9008` is omitted so missing metadata never triggers
    /// implicit trunk-only pruning; an explicitly authored `9008 = 0.0` requests
    /// trunk-only LOD 1, emitted only when `max_v > 0.05`, `lod1_vol < max_v - 0.05`,
    /// and the coarse mesh cuts index count by at least 10%.
    pub fn bark_lod1(&self) -> Option<(fnv_spt::Geometry, f32)> {
        if !self.tes4 || self.wood.indices.is_empty() {
            return None;
        }
        let max_v = if self.recipe.lod_max_volume.is_finite() {
            self.recipe.lod_max_volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let min_v = self.recipe.lod_min_volume?.clamp(0.0, 1.0);
        // Respect authored `9008` directly (with trunk continuity guaranteed in `generate_tes4_lod`).
        let lod1_vol = min_v.min(max_v);
        if max_v <= 0.05 || lod1_vol >= max_v - 0.05 {
            return None;
        }
        let coarse = fnv_spt::tes4::generate_tes4_lod(&self.recipe, lod1_vol, None);
        if coarse.indices.is_empty() || coarse.indices.len() * 10 > self.wood.indices.len() * 9 {
            return None;
        }
        let near = if self.recipe.lod_near_dist.is_finite() {
            self.recipe.lod_near_dist.max(0.0)
        } else {
            100.0
        };
        let far = if self.recipe.lod_far_dist.is_finite() {
            self.recipe.lod_far_dist.max(near + 10.0)
        } else {
            1100.0
        };
        let switch_dist = ((near + 0.50 * (far - near)) * 10.0).clamp(2800.0, 9000.0);
        Some((coarse, switch_dist))
    }

    /// Smooth leaf LOD transition distances `(near, far)` in world units derived from
    /// tags `2003`/`2001`; `Vec2::ZERO` for FNV so Fallout leaves never scale with distance.
    pub fn leaf_lod_range(&self) -> bevy::math::Vec2 {
        if !self.tes4 {
            return bevy::math::Vec2::ZERO;
        }
        let near = if self.recipe.lod_near_dist.is_finite() {
            (self.recipe.lod_near_dist * 10.0).clamp(2400.0, 6000.0)
        } else {
            2800.0
        };
        let far = if self.recipe.lod_far_dist.is_finite() {
            (self.recipe.lod_far_dist * 10.0).clamp(near + 1200.0, 14000.0)
        } else {
            (near + 4000.0).min(14000.0)
        };
        bevy::math::Vec2::new(near, far)
    }

    /// CNAM shader inputs: curvature gain and canopy radius in mesh units.
    /// Negative sentinels preserve the old pipeline for missing values and Fallout.
    pub fn leaf_shape(&self) -> bevy::math::Vec2 {
        if !self.tes4 {
            return bevy::math::Vec2::splat(-1.0);
        }
        let curvature = self.record.leaf_curvature.filter(|v| v.is_finite() && *v >= 0.0);
        let radius = self.record.shadow_radius.filter(|v| *v >= 0).map(|r| r as f32 / self.scale);
        bevy::math::Vec2::new(curvature.unwrap_or(-1.0), radius.filter(|r| r.is_finite()).unwrap_or(-1.0))
    }

    pub fn load(
        lo: &fnv_esm::LoadOrder,
        schema: &fnv_esm::Schema,
        tree: u32,
        data: &nvf_assets::data::GameData,
    ) -> Option<Self> {
        Self::load_with_game(lo, schema, tree, data, nvf_assets::data::oblivion_game())
    }

    /// Loads tree geometry with an explicit `oblivion_game` mode so parallel tests never
    /// need to mutate process-global game-mode state.
    pub fn load_with_game(
        lo: &fnv_esm::LoadOrder,
        schema: &fnv_esm::Schema,
        tree: u32,
        data: &nvf_assets::data::GameData,
        oblivion_game: bool,
    ) -> Option<Self> {
        let rec = fnv_world::placed::tree_record(lo, schema, tree)?;
        let tes4 = oblivion_game && lo.plugins.first()?.format == fnv_esm::HeaderFormat::Tes4;
        let bytes = data.read(&rec.model)?;
        // A broken file (an error or a panic) draws the billboard instead.
        let (spt, g, fronds, native_scale) = match nvf_assets::guard::guarded(|| {
            let (entries, trailing_ext) = if tes4 {
                fnv_spt::parse_entries_with_trailing_extensions(&bytes).map_err(|e| e.to_string())?
            } else {
                (fnv_spt::parse_entries(&bytes).map_err(|e| e.to_string())?, None)
            };
            if let Some(ext) = trailing_ext {
                bevy::log::info!(
                    "{}: ignoring unsupported trailing SpeedTree extension tag {} at offset {:#x}; building 3D tree from decoded core sections",
                    rec.model,
                    ext.tag,
                    ext.offset
                );
            }
            let mut spt = fnv_spt::Tree::from_entries(&entries).map_err(|e| e.to_string())?;
            if tes4 {
                spt.seed = variant_seed(spt.seed, &rec.seeds);
                spt.align_tes4_leaf_rows();
            }
            let native_scale = if tes4 { recipe_scale(&entries) } else { None };
            drop(entries);
            let (mut g, fronds) = if tes4 {
                generate_tes4_tree_geometry(&spt)
            } else {
                (fnv_spt::generate(&spt), fnv_spt::Geometry::default())
            };
            // FNV Physical lighting uses dome canopy normals; TES4 already computes
            // `.spt` tag 3001 per-bough (0) vs whole-tree dome (1) 3D leaf normals.
            if !tes4 && nvf_assets::authored::physical_pbr() {
                fnv_spt::canopy_normals(&mut g.leaves);
            }
            if !geometry_is_finite(&g) || !geometry_is_finite(&fronds) {
                return Err("non-finite generated tree geometry".into());
            }
            Ok((spt, g, fronds, native_scale))
        }) {
            Ok(v) => v,
            Err(e) => {
                bevy::log::warn!("{}: {e}", rec.model);
                return None;
            }
        };
        let scale = match native_scale {
            Some(scale) => scale,
            None => rec.size? / g.width().max(g.top()).max(1e-6),
        };
        if tes4 && (!scale.is_finite() || scale <= 0.0) {
            return None;
        }
        Some(Self {
            record: rec,
            recipe: spt,
            wood: g,
            strips: fronds,
            scale,
            tes4,
        })
    }

    /// Both leaf cards and enabled frond strips sample the winning `TREE.ICON` composite
    /// atlas (`10002`/`10003` UVs; per-descriptor `14002` filenames are parsed metadata only).
    /// Missing required leaf-card foliage keeps the billboard fallback; a strip-only image is optional.
    pub fn foliage(
        &self,
        data: &nvf_assets::data::GameData,
        textures: &mut nvf_assets::TextureCache,
        images: &mut Assets<Image>,
        formats: Option<&bevy::image::CompressedImageFormatSupport>,
        trim: bool,
    ) -> Option<Foliage> {
        let cards = !self.wood.leaves.is_empty();
        let strips = self.tes4
            && self.recipe.fronds.enabled
            && self.recipe.fronds.has_valid_uvs()
            && !self.strips.indices.is_empty();
        if !cards && !strips {
            return Some(Foliage::default());
        }
        let texture = self.record.leaf_texture.as_deref();
        let image = texture.and_then(|t| textures.get(t, true, data, images, formats));
        let Some(image) = image else {
            return (!cards).then(Foliage::default);
        };
        let fronds = if strips {
            build_tes4_frond_mesh(&self.strips, &self.wood, self.record.leaf_dimming).map(|mesh| FrondMesh {
                mesh,
                material: tes4_frond_standard_material(image.clone()),
                bounds: tree_bounds(self.strips.positions.iter().copied(), self.sway_pad()),
            })
        } else {
            None
        };
        let cards = if cards {
            let texture = texture?;
            let alpha = trim
                .then(|| {
                    let path = nvf_assets::texture::resolved_path(texture, |p| data.vfs.exists(p));
                    data.read(&path).and_then(|b| nvf_assets::texture::alpha_map(&b))
                })
                .flatten();
            Some(self.card_mesh(image, alpha.as_ref()))
        } else {
            None
        };
        Some(Foliage { cards, fronds })
    }

    fn card_mesh(&self, image: Handle<Image>, alpha: Option<&nvf_assets::texture::AlphaMap>) -> CardMesh {
        let (rec, spt, g, scale, oblivion) = (&self.record, &self.recipe, &self.wood, self.scale, self.tes4);
        let sway = self.sway_pad();
        let mut kept_parts: HashMap<usize, Option<[f32; 4]>> = HashMap::new();
        let (mut whole_area, mut kept_area) = (0.0f32, 0.0f32);
        let n = g.leaves.len();
        let (mut pos, mut nor, mut uv, mut corner) = (
            Vec::with_capacity(4 * n),
            Vec::with_capacity(4 * n),
            Vec::with_capacity(4 * n),
            Vec::with_capacity(4 * n),
        );
        let mut colour = Vec::with_capacity(4 * n);
        let mut reach = 0.0f32;
        // Canopy shading (Physical lighting): cards near the crown's core darker, out to
        // their full colour at its rim, the core a third of the way up the crown [design,
        // tuned by eye on #3828's branch].
        let canopy_depth = oblivion || nvf_assets::authored::physical_pbr();
        let (crown_core, crown_max_dist) = if canopy_depth {
            let (mut c_min, mut c_max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for l in &g.leaves {
                let p = Vec3::from_array(l.position);
                c_min = c_min.min(p);
                c_max = c_max.max(p);
            }
            let core = Vec3::new(
                (c_min.x + c_max.x) * 0.5,
                (c_min.y + c_max.y) * 0.5,
                c_min.z + 0.35 * (c_max.z - c_min.z),
            );
            let max_d = g
                .leaves
                .iter()
                .map(|l| Vec3::from_array(l.position).distance(core))
                .fold(0.0f32, f32::max)
                .max(1e-4);
            (core, max_d)
        } else {
            (Vec3::ZERO, 1.0)
        };
        // Each card's first vertex and its place, for the draw orders (`LeafOrder`).
        let mut cards: Vec<(u32, Vec3)> = Vec::with_capacity(n);
        // The near leaf limit follows this recipe, never a distant quad.
        let tree_size = if oblivion { scale * g.width().max(g.top()) } else { 0.0 };
        let angles = rec
            .min_leaf_angle
            .zip(rec.max_leaf_angle)
            .filter(|&(lo, hi)| oblivion && lo.is_finite() && hi.is_finite() && lo >= 0.0 && hi >= lo);
        for (index, l) in g.leaves.iter().enumerate() {
            let [w, h] = if oblivion {
                oblivion_leaf_card_size(&rec.model, tree_size, l.size, scale)
            } else {
                l.size
            };
            let [px, py] = l.pivot;
            let (x0, x1, y0, y1) = (-px * w, (1.0 - px) * w, -py * h, (1.0 - py) * h);
            if ![w, h, x0, x1, y0, y1].iter().all(|v| v.is_finite()) {
                continue;
            }
            let mirrored = oblivion && card_mirrored(spt.seed, index);
            let rotation = angles.map(|(lo, hi)| card_rotation(spt.seed, index, lo, hi));
            let dx = x0.abs().max(x1.abs());
            let dy = y0.abs().max(y1.abs());
            // Account for worst-case rotated reach, plus TES4 max 1.16× LOD scale + 0.08 flutter.
            let card_reach = if rotation.is_some() || oblivion {
                dx.hypot(dy) * if oblivion { 1.25 } else { 1.0 }
            } else {
                dx.max(dy)
            };
            reach = reach.max(card_reach);
            // Leaf-map cell corners as stored: bottom right, bottom left, top left, top
            // right (speedtree.md §3, tag 10002); bounded via `atlas_uv_quad_valid` so
            // extreme finite UVs never stall `AlphaMap::kept_part` or overflow `uv_at`.
            let c = spt
                .leaf_uvs
                .get(l.map)
                .copied()
                .filter(fnv_spt::atlas_uv_quad_valid)
                .unwrap_or([1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]);
            // Corner k's texture coordinate.
            let at = |k: usize| [c[2 * k], c[2 * k + 1]];
            let (bl, br, tl) = (at(1), at(0), at(2));
            let u_span = bl[0].max(br[0]).max(tl[0]) - bl[0].min(br[0]).min(tl[0]);
            let v_span = bl[1].max(br[1]).max(tl[1]) - bl[1].min(br[1]).min(tl[1]);
            let trim_allowed = u_span <= 1.05
                && v_span <= 1.05
                && bl[0].abs() <= 1024.0
                && bl[1].abs() <= 1024.0;
            // The card is cut down to its cell's visible part, the texture coordinates with
            // it, so the same texels land on the same places and the clear rest is never
            // rasterised (only single-tile cells are trimmed so `kept_part` stays bounded
            // while finite multi-tile UVs remain preserved verbatim).
            let [s0, s1, t0, t1] = match alpha {
                Some(a) if trim_allowed => match *kept_parts
                    .entry(l.map)
                    .or_insert_with(|| a.kept_part(bl, br, tl, LEAF_CLEAR, LEAF_PAD))
                {
                    Some(k) => k,
                    None => continue,
                },
                _ => [0.0, 1.0, 0.0, 1.0],
            };
            whole_area += w * h;
            kept_area += w * h * (s1 - s0) * (t1 - t0);
            let uv_at = |s: f32, t: f32| {
                [
                    bl[0] + s * (br[0] - bl[0]) + t * (tl[0] - bl[0]),
                    bl[1] + s * (br[1] - bl[1]) + t * (tl[1] - bl[1]),
                ]
            };
            let (x0, x1, y0, y1) = (
                x0 + s0 * (x1 - x0),
                x0 + s1 * (x1 - x0),
                y0 + t0 * (y1 - y0),
                y0 + t1 * (y1 - y0),
            );
            let tint = if oblivion {
                let d = rec
                    .leaf_dimming
                    .or_else(|| spt.leaf_dimming_on.then_some(spt.leaf_dimming_pct))
                    .unwrap_or(0.0);
                let [lo, hi] = g.crown;
                let height_frac = if hi > lo {
                    ((l.position[2] - lo) / (hi - lo)).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let r_norm = (Vec3::from_array(l.position).distance(crown_core) / crown_max_dist).clamp(0.0, 1.0);
                let light = oblivion_crown_leaf_brightness(d, spt.leaf_dimming_on, height_frac, r_norm);
                let (base_rgb, col_var) = spt
                    .leaf_maps
                    .get(l.map)
                    .map(|m| {
                        let rgb = m.color.map(|c| if c.is_finite() { c.clamp(0.2, 1.0) } else { 1.0 });
                        let v = if m.color_variance.is_finite() { m.color_variance.clamp(0.0, 0.5) } else { 0.0 };
                        (rgb, v)
                    })
                    .unwrap_or(([1.0; 3], 0.0));
                let (jv, jh) = card_color_jitter(spt.seed, index);
                let v_mul = (1.0 + jv * col_var * 0.85).clamp(0.62, 1.22);
                let warm = jh * col_var * 0.18;
                // [design] Linear conversion (1.95) preserves bright sunlit outer tips (~1.0)
                // while keeping interior crown shading depth under Bevy AgX. Alpha packs the
                // inherited trunk wind flexibility weight (unpacked in tree.wesl vertex pass
                // and reset to 1.0 before fragment shading).
                let wind_a = if l.wind_weight.is_finite() { l.wind_weight.max(0.0) } else { 0.0 };
                [
                    (base_rgb[0] * light * v_mul * (1.0 + warm)).clamp(0.0, 1.0).powf(1.95),
                    (base_rgb[1] * light * v_mul * (1.0 + 0.35 * warm)).clamp(0.0, 1.0).powf(1.95),
                    (base_rgb[2] * light * v_mul * (1.0 - warm)).clamp(0.0, 1.0).powf(1.95),
                    wind_a,
                ]
            } else {
                let raw_light = rec.leaf_dimming.map_or(1.0, |d| g.brightness(d, l.position[2]));
                let mut t = tree_dim_colour(raw_light);
                if canopy_depth {
                    let r_norm = (Vec3::from_array(l.position).distance(crown_core) / crown_max_dist).clamp(0.0, 1.0);
                    let depth = 0.60 + 0.40 * r_norm.powf(0.75);
                    t[0] *= depth;
                    t[1] *= depth;
                    t[2] *= depth;
                }
                t
            };
            // Bottom left, bottom right, top right, top left: counter-clockwise on screen.
            // Mirrored cards flip horizontally around the twig attachment origin (x = 0)
            // and reverse U; winning CNAM leaf angles then rotate around `(0, 0)`.
            let corners = if mirrored {
                [(-x1, y0, s1, t0), (-x0, y0, s0, t0), (-x0, y1, s0, t1), (-x1, y1, s1, t1)]
            } else {
                [(x0, y0, s0, t0), (x1, y0, s1, t0), (x1, y1, s1, t1), (x0, y1, s0, t1)]
            };
            let mut quad_uvs = [[0.0f32; 2]; 4];
            let mut quad_corners = [[0.0f32; 2]; 4];
            let mut quad_ok = true;
            for (slot, (cx, cy, s, t)) in corners.into_iter().enumerate() {
                let (rx, ry) = match rotation {
                    Some((sin_a, cos_a)) => (cx * cos_a - cy * sin_a, cx * sin_a + cy * cos_a),
                    None => (cx, cy),
                };
                let cuv = uv_at(s, t);
                if !(rx.is_finite() && ry.is_finite() && cuv[0].is_finite() && cuv[1].is_finite()) {
                    quad_ok = false;
                    break;
                }
                quad_uvs[slot] = cuv;
                quad_corners[slot] = [rx, ry];
            }
            if !quad_ok {
                continue;
            }
            let first = pos.len() as u32;
            cards.push((first, Vec3::from_array(l.position)));
            for slot in 0..4 {
                pos.push(l.position);
                nor.push(l.normal);
                uv.push(quad_uvs[slot]);
                corner.push(quad_corners[slot]);
                colour.push(tint);
            }
        }
        let aabb = tree_bounds(pos.iter().copied(), reach + sway);
        let mut mesh = Mesh::new(
            bevy::mesh::PrimitiveTopology::TriangleList,
            bevy::asset::RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nor);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, corner);
        if rec.leaf_dimming.is_some() || canopy_depth {
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colour);
        }
        CardMesh {
            mesh,
            cards,
            bounds: aabb,
            reach,
            whole_area,
            kept_area,
            image,
        }
    }
}

pub fn tree_transform(rt: Mat4, scale: f32) -> Transform {
    Transform::from_matrix(rt * Mat4::from_scale(Vec3::splat(scale)))
}

/// Leaf cards keep the part of their cell above this alpha (of 255), [`LEAF_PAD`] texels
/// wider: well under the cutoff (0.5), so the soft edge a multisampled view draws from the
/// alpha just under the cutoff (nvf_assets coverage.wesl) is kept, and a coarser mip,
/// which spreads the visible texels, loses at most a sliver at the card's edge.
const LEAF_CLEAR: u8 = 8;
const LEAF_PAD: f32 = 2.0;

/// Vertex colour for a dimming brightness. The brightness is a display-space factor (the
/// original shades in display space [hypothesis]); this renderer lights in linear space,
/// where the same darkening is the factor to the power 2.2.
pub fn tree_dim_colour(brightness: f32) -> [f32; 4] {
    let l = brightness.clamp(0.0, 1.0).powf(2.2);
    [l, l, l, 1.0]
}

pub fn tree_bounds(points: impl Iterator<Item = [f32; 3]>, pad: f32) -> Aabb {
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for p in points {
        lo = lo.min(Vec3::from_array(p));
        hi = hi.max(Vec3::from_array(p));
    }
    if lo.x > hi.x {
        (lo, hi) = (Vec3::ZERO, Vec3::ZERO);
    }
    Aabb::from_min_max(lo - pad, hi + pad)
}

/// Rigid branches and strips share a draw path. Cards use a distinct
/// camera-facing material and must never be submitted here.
pub fn spawn_rigid_tree_part<M: bevy::pbr::Material>(
    commands: &mut bevy::prelude::Commands,
    parent: bevy::prelude::Entity,
    mesh: Handle<Mesh>,
    material: Handle<M>,
    transform: Transform,
    bounds: Aabb,
    extra: impl bevy::prelude::Bundle,
) {
    use bevy::prelude::*;
    commands.entity(parent).with_child((
        Mesh3d(mesh),
        MeshMaterial3d(material),
        transform,
        bounds,
        bevy::camera::visibility::NoAutoAabb,
        extra,
    ));
}


/// Resolve an Oblivion terrain normal map when the exact `<stem>_n.dds` is absent:
/// handles `*_dark_n.dds` -> `*_n.dds` (e.g. `terrainwetsand02_dark_n.dds`) and
/// numbered variant twins like `terrainanvilstreet02_n.dds` -> `terrainanvilstreet_n.dds`.
pub fn terrain_normal_fallback(path: &str, exists: impl Fn(&str) -> bool) -> Option<String> {
    if exists(path) {
        return None;
    }
    let dark_suffix = "_dark_n.dds";
    if path.len() > dark_suffix.len()
        && path[path.len() - dark_suffix.len()..].eq_ignore_ascii_case(dark_suffix)
    {
        let base = format!("{}_n.dds", &path[..path.len() - dark_suffix.len()]);
        if exists(&base) {
            return Some(base);
        }
    }
    let norm_suffix = "_n.dds";
    if path.len() > norm_suffix.len()
        && path[path.len() - norm_suffix.len()..].eq_ignore_ascii_case(norm_suffix)
    {
        let stem = &path[..path.len() - norm_suffix.len()];
        let trimmed = stem.trim_end_matches(|c: char| c.is_ascii_digit());
        if !trimmed.is_empty() && trimmed.len() < stem.len() {
            let base = format!("{trimmed}_n.dds");
            if exists(&base) {
                return Some(base);
            }
        }
    }
    None
}

/// Oblivion LOD tile texture paths `(diffuse, normal)` for worldspace FormID `world_id`
/// and level-32 tile origin `(x, y)` (e.g. `60.-32.00.32.dds` and `60.-32.00.32_fn.dds`).
pub fn lod_tile_textures(world_id: u32, x: i32, y: i32) -> (String, String) {
    (
        format!(r"textures\landscapelod\generated\{world_id}.{x:02}.{y:02}.32.dds"),
        format!(r"textures\landscapelod\generated\{world_id}.{x:02}.{y:02}.32_fn.dds"),
    )
}

/// Oblivion LOD tile mesh path for worldspace FormID `world_id` and level-32 tile `(x, y)`.
pub fn lod_tile_mesh(world_id: u32, x: i32, y: i32) -> String {
    format!(r"meshes\landscape\lod\{world_id}.{x:02}.{y:02}.32.nif")
}

/// One placed distant object decoded from an Oblivion `distantlod\<world>_<x>_<y>.lod` file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DistantLodInstance {
    pub base_form_id: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
}

/// Parses an Oblivion binary `distantlod\<world>_<x>_<y>.lod` placement file
/// (`u32 num_forms`, then `num_forms × (u32 base_form_id, u32 count, count × 28B)`).
pub fn parse_distant_lod_file(bytes: &[u8]) -> Option<Vec<DistantLodInstance>> {
    if bytes.len() < 4 {
        return None;
    }
    let num_forms = u32::from_le_bytes(bytes[0..4].try_into().ok()?) as usize;
    let mut o = 4usize;
    let mut out = Vec::new();
    for _ in 0..num_forms {
        if o + 8 > bytes.len() {
            return None;
        }
        let base_form_id = u32::from_le_bytes(bytes[o..o + 4].try_into().ok()?);
        let count = u32::from_le_bytes(bytes[o + 4..o + 8].try_into().ok()?) as usize;
        o += 8;
        let need = count.checked_mul(28)?;
        if o.checked_add(need)? > bytes.len() {
            return None;
        }
        for _ in 0..count {
            let f = |off: usize| f32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
            let inst = DistantLodInstance {
                base_form_id,
                pos: [f(o), f(o + 4), f(o + 8)],
                rot: [f(o + 12), f(o + 16), f(o + 20)],
                scale: f(o + 24),
            };
            o += 28;
            if inst.pos.iter().all(|v| v.is_finite()) && inst.scale.is_finite() && inst.scale > 0.0 {
                out.push(inst);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cyrodiil_defaults() {
        assert!(moon_enabled(195, true) && moon_enabled(195, false));
        assert!(!moon_enabled(3, true));
        assert!(!moon_enabled(131, true));
        assert!((0.25..=0.35).contains(&BREEZE));
        assert!(tree_limit(0.0) > 0.0);
        assert_eq!(format!("{SECUNDA}_full.dds"), r"sky\secunda_full.dds");
        assert_eq!(
            far_mesh("kvatchcastletower01.nif").as_deref(),
            Some("kvatchcastletower01_far.nif")
        );
        assert_eq!(far_mesh("tree.spt"), None);
        assert_eq!(
            terrain_normal_fallback(r"textures\landscape\terrainanvilstreet02_n.dds", |p| {
                p == r"textures\landscape\terrainanvilstreet_n.dds"
            })
            .as_deref(),
            Some(r"textures\landscape\terrainanvilstreet_n.dds")
        );
        assert_eq!(
            lod_tile_textures(60, 0, -32),
            (
                r"textures\landscapelod\generated\60.00.-32.32.dds".to_string(),
                r"textures\landscapelod\generated\60.00.-32.32_fn.dds".to_string(),
            )
        );
    }

    #[test]
    fn tes4_frond_mesh_and_material_preserve_raw_uvs_and_skip_empty() {
        let wood = fnv_spt::Geometry {
            positions: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 10.0]],
            crown: [2.0, 10.0],
            ..Default::default()
        };
        assert!(build_tes4_frond_mesh(&fnv_spt::Geometry::default(), &wood, Some(0.5)).is_none());

        let fronds = fnv_spt::Geometry {
            positions: vec![[0.0, 0.0, 4.0], [1.0, 0.0, 4.0], [0.5, 0.0, 6.0]],
            normals: vec![[0.0, 1.0, 0.0]; 3],
            uvs: vec![[0.75, 0.5], [0.25, 0.5], [0.5, 0.0]],
            indices: vec![0, 1, 2],
            ..Default::default()
        };
        let mesh = build_tes4_frond_mesh(&fronds, &wood, Some(0.5)).expect("non-empty frond mesh");
        assert_eq!(mesh.count_vertices(), 3);
        let Some(bevy::mesh::VertexAttributeValues::Float32x2(uvs)) =
            mesh.attribute(bevy::mesh::Mesh::ATTRIBUTE_UV_0)
        else {
            panic!("UV_0 preserved directly");
        };
        assert_eq!(uvs.as_slice(), &[[0.75, 0.5], [0.25, 0.5], [0.5, 0.0]]);
        assert!(mesh.attribute(bevy::mesh::Mesh::ATTRIBUTE_COLOR).is_some());

        let mat = tes4_frond_standard_material(bevy::prelude::Handle::default());
        assert!(mat.double_sided);
        assert!(mat.cull_mode.is_none());
        assert_eq!(
            mat.alpha_mode,
            bevy::prelude::AlphaMode::Mask(TES4_FROND_ALPHA_CUTOFF)
        );
    }

    #[test]
    fn oblivion_crown_leaf_brightness_scales_with_dimming_and_toggle() {
        // d = 0 disables dimming completely.
        assert_eq!(oblivion_crown_leaf_brightness(0.0, true, 0.0, 0.0), 1.0);
        // Even with 3009 OFF, CNAM dimming deepens the inner/lower crown while keeping
        // sunlit outer tips at 1.0.
        let inner_off = oblivion_crown_leaf_brightness(0.5, false, 0.0, 0.0);
        assert!(inner_off > 0.50 && inner_off < 0.60, "inner_off={inner_off}");
        assert!((oblivion_crown_leaf_brightness(0.5, false, 1.0, 1.0) - 1.0).abs() < 1e-5);
        // 3009 ON deepens radial core occlusion further while keeping outer rim at 1.0.
        let inner_on = oblivion_crown_leaf_brightness(0.5, true, 0.0, 0.0);
        assert!(inner_on < inner_off && inner_on > 0.45, "inner_on={inner_on} inner_off={inner_off}");
        assert!((oblivion_crown_leaf_brightness(0.5, true, 1.0, 1.0) - 1.0).abs() < 1e-5);
        // Extreme dimming respects the [design] lower-crown floor (0.24).
        assert_eq!(oblivion_crown_leaf_brightness(0.95, true, 0.0, 0.0), 0.24);
    }

    #[test]
    fn oblivion_bark_dimming_is_softened_without_changing_fnv() {
        assert!((bark_brightness(0.2, false) - 0.2).abs() < 1e-6);
        assert!((bark_brightness(0.5, false) - 0.5).abs() < 1e-6);
        assert!((bark_brightness(1.0, false) - 1.0).abs() < 1e-6);
        let obl_low = tree_dim_colour(bark_brightness(0.2, true))[0];
        let fnv_low = tree_dim_colour(bark_brightness(0.2, false))[0];
        assert!(obl_low > 0.20 && obl_low < 0.45 && fnv_low < 0.05, "obl={obl_low} fnv={fnv_low}");
        assert!((bark_brightness(1.0, true) - 1.0).abs() < 1e-6);
    }
}


#[cfg(test)]
#[test]
fn installed_tamriel_leaf_cards() {
    let Some(read) = crate::speedtree_live_parity_tests::recipe_reader() else { return };
    for name in [
        "treesugarmapleforestfa.spt",
        "treeenglishoakfreesu.spt",
        "treewillowoakforest01su.spt",
        "treesilverbirchforest01su.spt",
    ] {
        let tree = fnv_spt::Tree::parse(&read(name)).unwrap();
        let geometry = fnv_spt::generate::generate_tes4(&tree);
        let scale = 10.0 * tree.size;
        assert!(scale > 0.0 && !geometry.leaves.is_empty(), "{name}");
        for leaf in &geometry.leaves {
            let card = oblivion_leaf_card_size(name, scale, leaf.size, scale);
            assert_eq!(card, leaf.size, "{name}: authored cards pass through unmodified");
            assert!(card[0].max(card[1]) * scale <= 2000.0, "{name}");
        }
        assert!(!tree.fronds.enabled);
    }
}


#[test]
fn far_mesh_names_and_odd_paths() {
    assert_eq!(far_mesh("Architecture\\Bridge.NIF").as_deref(), Some("Architecture\\Bridge_far.nif"));
    assert_eq!(far_mesh("rocks\\cliff_far.nif"), None);
    assert_eq!(far_mesh("rocks\\cliff.dds"), None);
    // Multi-byte last characters: no panic, no far model.
    for odd in ["é", "éabc", "aéé", "nif\u{1F600}"] {
        assert_eq!(far_mesh(odd), None, "{odd}");
    }
}

#[test]
fn installed_frond_supports_and_sprays() {
    let Some(read) = crate::speedtree_live_parity_tests::recipe_reader() else { return };
    for name in ["shrubmugopine", "shrubmugopinefa", "treeeasthemlock", "treejuniper01", "treeyewforest"] {
        let bytes = read(&format!("{name}.spt"));
        let tree = fnv_spt::Tree::parse(&bytes).unwrap();
        assert!(!tree.fronds.enabled, "{name}: vanilla .spt has 13007=0");
        let new = fnv_spt::generate::generate_tes4(&tree);
        let (live, strips) = generate_tes4_tree_geometry(&tree);
        assert_eq!(new, live, "{name}: requesting strips changed primary geometry");
        assert!(strips.indices.is_empty(), "{name}: disabled fronds must emit no strip surface");
        assert!(!new.leaves.is_empty(), "{name}: missing leaf cards");
    }
}

#[cfg(test)]
mod t102_tests;

mod terrain_coverage;
pub use terrain_coverage::*;
