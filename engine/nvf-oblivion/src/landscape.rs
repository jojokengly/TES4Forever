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

/// Softens SpeedTree leaf card brightness on Oblivion so shaded crown undersides keep
/// natural foliage readability instead of collapsing to pitch black under canopy shadows.
pub fn oblivion_leaf_brightness(raw_dim: f32, height_frac: f32) -> f32 {
    let base = 0.78 + 0.22 * raw_dim.clamp(0.0, 1.0);
    let h = height_frac.clamp(0.0, 1.0);
    (base * (0.90 + 0.10 * h)).clamp(0.0, 1.0)
}

/// Scales and clamps Oblivion SpeedTree leaf/flower card sizes so flowering shrubs
/// (`shrubazaleapinksu.spt`, `shrubrhododendronsu.spt`, `shrubhydrangeabluesu.spt`, etc.)
/// render with realistic delicate flower clusters and tall conifers (`treewhitepine*`,
/// `treeredwood*`, `treeeasthemlock*`, `treeswampcypress*`) never render giant paddle fronds.
pub fn oblivion_leaf_card_size(
    model_path: &str,
    tree_size: f32,
    raw_size: [f32; 2],
    tree_scale: f32,
) -> [f32; 2] {
    if !tree_scale.is_finite() || tree_scale <= 1e-6 {
        return raw_size;
    }
    let lower = model_path.to_ascii_lowercase();
    let is_shrub = lower.contains("shrub") || lower.contains("bush") || tree_size <= 350.0;
    if is_shrub {
        // Oblivion shrub `.spt` leaf maps author oversized billboard ratios (up to 0.24 of
        // normalized extent -> ~75 game units wide). Scale them down and clamp world card size
        // to ~24 game units so flowering bushes stay properly proportioned.
        let max_local = 24.0 / tree_scale;
        return [
            (raw_size[0] * 0.48).min(max_local),
            (raw_size[1] * 0.48).min(max_local),
        ];
    }
    let is_conifer = lower.contains("pine")
        || lower.contains("hemlock")
        || lower.contains("redwood")
        || lower.contains("cypress")
        || lower.contains("juniper")
        || lower.contains("yew")
        || lower.contains("spruce")
        || lower.contains("cedar")
        || lower.contains("deodar");
    if is_conifer {
        // B28: Scale conifer card cap proportionally with `tree_size` instead of a fixed
        // 38u cap that crushed 3480u Swamp Cypress / Redwood crowns to bare twigs, while
        // still preventing oversized paddle cards.
        let max_world = (tree_size * 0.085).clamp(48.0, 220.0);
        let scaled = [raw_size[0] * 0.95, raw_size[1] * 0.95];
        return fnv_spt::fit_card(scaled, max_world / tree_scale);
    }
    // B28: Broadleaf species preserve aspect ratio with a `tree_size`-proportional crown
    // card cap so tall Ginkgo/Oak/Cottonwood canopies keep full lush coverage without
    // spawning 400u billboard slabs.
    let max_world = (tree_size * 0.095).clamp(64.0, 240.0);
    fnv_spt::fit_card(raw_size, max_world / tree_scale)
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

/// Returns `true` if the VFS contains any level-32 Oblivion landscape LOD quad for
/// `world_id` (`world_form_id & 0x00FF_FFFF`), probing standard 32-cell quad origins.
pub fn world_has_lod_tiles(world_id: u32, exists: impl Fn(&str) -> bool) -> bool {
    for x in (-96..=64).step_by(32) {
        for y in (-96..=64).step_by(32) {
            if exists(&lod_tile_mesh(world_id, x, y)) {
                return true;
            }
        }
    }
    false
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
}


#[cfg(test)]
#[test]
fn installed_tamriel_leaf_cards() {
    let Some(root) = std::env::var_os("NVF_TEST_SPT_DIR") else { return };
    let root = std::path::PathBuf::from(root);
    // Oblivion.esm TREE BNAM maximum dimension for each installed model.
    for (name, size) in [
        ("treesugarmapleforestfa.spt", 1600.0),
        ("treeenglishoakfreesu.spt", 1300.0),
        ("treewillowoakforest01su.spt", 1475.0),
        ("treesilverbirchforest01su.spt", 1560.0),
    ] {
        let tree = fnv_spt::Tree::parse(&std::fs::read(root.join(name)).unwrap()).unwrap();
        let geometry = fnv_spt::generate(&tree);
        let scale = size / geometry.width().max(geometry.top()).max(1e-6);
        let mut max = 0.0f32;
        let cap = (size * 0.095).clamp(64.0, 240.0) + 0.01;
        for leaf in &geometry.leaves {
            let card = oblivion_leaf_card_size(name, size, leaf.size, scale);
            max = max.max(leaf.size[0].max(leaf.size[1])*scale);
            assert!(card[0].max(card[1])*scale <= cap, "{name}");
        }
        assert!(max > 175.0, "{name} should reproduce oversized cards");
        assert!(tree.fronds.uvs.is_empty());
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
    let Some(root) = std::env::var_os("NVF_TEST_SPT_DIR") else { return };
    let root = std::path::PathBuf::from(root);
    let largest_face = |g: &fnv_spt::Geometry| {
        g.indices.as_chunks::<3>().0.iter().map(|face| {
            let v = |i: usize| bevy::math::Vec3::from(g.positions[face[i] as usize]);
            (v(1) - v(0)).cross(v(2) - v(0)).length() * 0.5
        }).fold(0.0f32, f32::max)
    };
    for name in ["shrubmugopine", "shrubmugopinefa", "treeeasthemlock", "treejuniper01", "treeyewforest"] {
        let bytes = std::fs::read(root.join(format!("{name}.spt"))).unwrap();
        let tree = fnv_spt::Tree::parse(&bytes).unwrap();
        assert!(!tree.fronds.uvs.is_empty());
        let old = fnv_spt::generate::generate_tes4_without_sprays(&tree);
        let new = fnv_spt::generate::generate_tes4(&tree);
        assert_eq!(old.leaves.len(), new.leaves.len());
        assert!(old.leaves.iter().zip(&new.leaves).any(|(a,b)| a.position != b.position), "{name}");
        if name == "treeyewforest" {
            // Tamriel (2, 4), REFR 0017145D. Compare each card to its
            // unmodified attachment point along the same seeded bough.
            use bevy::math::Vec3;
            let lateral = old.leaves.windows(2).zip(&new.leaves).filter(|(pair, leaf)| {
                let anchor = Vec3::from(pair[0].position);
                let tangent = (Vec3::from(pair[1].position) - anchor).normalize_or_zero();
                (Vec3::from(leaf.position) - anchor).cross(tangent).length() > 0.01
            }).count();
            assert!(lateral > new.leaves.len() / 2, "collapsed yew sprays: {lateral}");
        }
        if name.starts_with("shrubmugo") {
            assert!(largest_face(&new) < largest_face(&old), "{name}");
        }
    }
}
