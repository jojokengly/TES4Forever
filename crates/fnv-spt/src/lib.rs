//! SpeedTree `.spt` files, the models of TREE records (docs/spec-notes/speedtree.md).
//!
//! An `.spt` file is a parameter set, not a mesh: a flat run of tagged entries whose
//! payload type depends on the tag (§2-§3). [`parse_entries`] reads that run, [`Tree`]
//! picks out what the generator uses, and [`generate`] builds NVForever's own branch
//! mesh and leaf cards from it (§5).

pub mod curve;
pub mod generate;
pub mod probe;
pub mod tes4;

pub use curve::Curve;
pub use generate::{canopy_normals, generate, Geometry, Leaf};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SptError {
    #[error("unknown tag {tag} at offset {offset:#x}")]
    UnknownTag { tag: u32, offset: usize },
    #[error("entry with tag {tag} at offset {offset:#x} runs past the end of the file")]
    Truncated { tag: u32, offset: usize },
    #[error("not a SpeedTree file (first entry is not the 1000 magic string)")]
    BadMagic,
    #[error("tag {tag}: {msg}")]
    Bad { tag: u32, msg: String },
}

/// Payload of one entry (§2).
#[derive(Debug, Clone, PartialEq)]
pub enum Payload {
    None,
    U8(u8),
    /// A 4-byte value: an integer or a float depending on the tag (§3).
    Four([u8; 4]),
    Str(String),
    Floats(Vec<f32>),
    /// u32 count, then count × 8 floats (tag 10002).
    UvList(Vec<[f32; 8]>),
}

impl Payload {
    pub fn u32(&self) -> Option<u32> {
        match self {
            Payload::Four(b) => Some(u32::from_le_bytes(*b)),
            _ => None,
        }
    }
    pub fn f32(&self) -> Option<f32> {
        match self {
            Payload::Four(b) => Some(f32::from_le_bytes(*b)),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<&str> {
        match self {
            Payload::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn floats(&self) -> Option<&[f32]> {
        match self {
            Payload::Floats(v) => Some(v),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub tag: u32,
    /// Byte offset of the tag.
    pub offset: usize,
    pub payload: Payload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    None,
    U8,
    Four,
    Str,
    Floats(usize),
    UvList,
}

/// Payload type of each tag, as observed in all ten files (§3).
fn kind(tag: u32) -> Option<Kind> {
    use Kind::*;
    Some(match tag {
        1000 | 2000 | 4003 | 13005 | 14002 | 18005 | 20002 | 6000..=6007 | 6017 => Str,
        1006 | 1014 => Four,
        1001..=1017 => None,
        2002 => U8,
        2001 | 2003..=2007 => Four,
        3003 | 3006 | 3009 => U8,
        3000..=3010 => Four,
        4000 => U8,
        4001 | 4004..=4006 => Floats(3),
        4002 | 4007 => Four,
        5000..=5004 => Floats(3),
        5005 => Four,
        5006 => U8,
        6015 | 6016 => U8,
        6008..=6014 => Four,
        8000 | 8001 => None,
        8003 | 8005 | 8009 => Floats(13),
        8002 | 8004 | 8006..=8008 => Four,
        9000 | 9001 | 9005 | 9006 => None,
        9002..=9014 => Four,
        10000 | 10001 => None,
        10002 | 10003 => UvList,
        10004 => Four,
        11000 | 11001 => None,
        11002 => Four,
        12000 | 12001 => None,
        12002 => Floats(4),
        12003 => Floats(5),
        13000 | 13001 => None,
        13007 => U8,
        13002..=13013 => Four,
        14000 | 14001 => None,
        14003..=14008 => Four,
        15000 | 15001 => None,
        15002 => U8,
        15003 => Four,
        16000 | 16001 => None,
        16002..=16014 => Four,
        18000 | 18001 => None,
        18002..=18004 => Floats(3),
        19000 | 19001 => None,
        19002 => Four,
        20000 | 20001 => None,
        20003 | 20004 => U8,
        20005 => Floats(8),
        21000 | 21001 => Four,
        22000 => U8,
        _ => return Option::None,
    })
}

/// An unsupported trailing section tag ignored by [`parse_entries_with_trailing_extensions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrailingExtension {
    pub tag: u32,
    pub offset: usize,
}

fn is_plausible_trailing_extension_tag(tag: u32) -> bool {
    (23_000..=99_999).contains(&tag) && tag.is_multiple_of(1_000)
}

fn block_end_for_begin(tag: u32) -> Option<u32> {
    Some(match tag {
        1016 => 1017,
        1007 => 1008,
        8000 => 8001,
        9000 => 9001,
        10000 => 10001,
        11000 => 11001,
        12000 => 12001,
        13000 => 13001,
        14000 => 14001,
        15000 => 15001,
        16000 => 16001,
        18000 => 18001,
        19000 => 19001,
        20000 => 20001,
        _ => return None,
    })
}

fn is_block_end_tag(tag: u32) -> bool {
    matches!(
        tag,
        1017 | 1008
            | 8001
            | 9001
            | 10001
            | 11001
            | 12001
            | 13001
            | 14001
            | 15001
            | 16001
            | 18001
            | 19001
            | 20001
    )
}

fn parse_entries_inner(
    data: &[u8],
    allow_trailing_extensions: bool,
) -> Result<(Vec<Entry>, Option<TrailingExtension>), SptError> {
    let mut out = Vec::new();
    let mut o = 0;
    let mut saw_magic = false;
    let mut closed_levels: usize = 0;
    let mut saw_uv_end = false;
    let mut open_blocks: Vec<u32> = Vec::new();
    let mut unbalanced_blocks = false;
    let u32_at = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    while o < data.len() {
        let offset = o;
        let tag = u32_at(o).ok_or(SptError::Truncated { tag: 0, offset })?;
        o += 4;
        let Some(k) = kind(tag) else {
            if allow_trailing_extensions
                && is_plausible_trailing_extension_tag(tag)
                && saw_magic
                && closed_levels >= 1
                && saw_uv_end
                && open_blocks.is_empty()
                && !unbalanced_blocks
            {
                return Ok((out, Some(TrailingExtension { tag, offset })));
            }
            return Err(SptError::UnknownTag { tag, offset });
        };
        let short = SptError::Truncated { tag, offset };
        let take = |o: usize, n: usize| data.get(o..o + n).ok_or(short.clone());
        let payload = match k {
            Kind::None => Payload::None,
            Kind::U8 => {
                let b = take(o, 1)?[0];
                o += 1;
                Payload::U8(b)
            }
            Kind::Four => {
                let b = take(o, 4)?.try_into().unwrap();
                o += 4;
                Payload::Four(b)
            }
            Kind::Str => {
                let n = u32_at(o).ok_or(short.clone())? as usize;
                let s = take(o + 4, n)?;
                o += 4 + n;
                Payload::Str(s.iter().map(|&c| c as char).collect())
            }
            Kind::Floats(n) => {
                let b = take(o, 4 * n)?;
                o += 4 * n;
                Payload::Floats(b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect())
            }
            Kind::UvList => {
                let n = u32_at(o).ok_or(short.clone())? as usize;
                let b = take(o + 4, n.checked_mul(32).ok_or(short.clone())?)?;
                o += 4 + 32 * n;
                let f: Vec<f32> = b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
                Payload::UvList(f.as_chunks::<8>().0.to_vec())
            }
        };
        if out.is_empty() && tag == 1000 && payload.str() == Some("__IdvSpt_02_") {
            saw_magic = true;
        }
        if let Some(expected_end) = block_end_for_begin(tag) {
            open_blocks.push(expected_end);
        } else if is_block_end_tag(tag) {
            if open_blocks.last() == Some(&tag) {
                open_blocks.pop();
                if tag == 1017 {
                    closed_levels = closed_levels.saturating_add(1);
                } else if tag == 10001 {
                    saw_uv_end = true;
                }
            } else {
                unbalanced_blocks = true;
            }
        }
        out.push(Entry { tag, offset, payload });
    }
    Ok((out, None))
}

/// Every entry of a file, in order. Fails on a tag outside the table or a payload that
/// runs past the end.
pub fn parse_entries(data: &[u8]) -> Result<Vec<Entry>, SptError> {
    parse_entries_inner(data, false).map(|(entries, _)| entries)
}

/// Parses a SpeedTree `.spt` entry stream like [`parse_entries`], but stops cleanly
/// when an unsupported trailing section tag (`23000..=99999`, multiple of `1000`)
/// appears after the magic header, at least one closed branch level (`1017`), and a
/// closed UV section (`10001`) with zero open blocks.
///
/// Any unknown tag appearing mid-block, before core sections close, or outside the
/// trailing section range still fails closed with [`SptError::UnknownTag`].
pub fn parse_entries_with_trailing_extensions(
    data: &[u8],
) -> Result<(Vec<Entry>, Option<TrailingExtension>), SptError> {
    parse_entries_inner(data, true)
}

/// Per-level segment packing and root flare parameters (tags `16002..=16012`).
#[derive(Debug, Clone, PartialEq)]
pub struct FlareLevel {
    /// Segment length packing exponent (`16002`, `s(i) = (i / segs)^pack_exp`).
    pub pack_exp: f32,
    /// Number of radial flare lobes (`16003`).
    pub count: u32,
    /// Angular spacing regularity in `[0, 1]` (`16004`).
    pub balance: f32,
    /// Angular influence half-width in degrees (`16005`).
    pub rad_infl_deg: f32,
    /// Angular influence variance in degrees (`16006`).
    pub rad_infl_var: f32,
    /// Radial falloff exponent (`16007`).
    pub rad_exp: f32,
    /// Radial flare amplitude fraction (`16008`).
    pub rad_dist: f32,
    /// Radial flare amplitude variance (`16009`).
    pub rad_dist_var: f32,
    /// Axial flare extent as fraction of branch length (`16010`).
    pub len_dist: f32,
    /// Axial flare extent variance (`16011`).
    pub len_dist_var: f32,
    /// Axial falloff exponent (`16012`).
    pub len_exp: f32,
}

impl Default for FlareLevel {
    fn default() -> Self {
        Self {
            pack_exp: 1.0,
            count: 0,
            balance: 1.0,
            rad_infl_deg: 30.0,
            rad_infl_var: 0.0,
            rad_exp: 1.0,
            rad_dist: 0.0,
            rad_dist_var: 0.0,
            len_dist: 0.0,
            len_dist_var: 0.0,
            len_exp: 1.0,
        }
    }
}

/// One branch level (§4). `curves[i]` is tag 6000 + i.
#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    pub curves: [Curve; 8],
    /// Tag 6008 (cross-section sides in SpeedTree 4.x; kept as `segments_along` for FNV compat).
    pub segments_along: u32,
    /// Tag 6009 (axial length segments in SpeedTree 4.x; kept as `segments_around` for FNV compat).
    pub segments_around: u32,
    /// Children are spread between these positions along the branch, 0-1 (6010, 6011).
    pub first: f32,
    pub last: f32,
    /// Children per unit of branch length (6012).
    pub frequency: f32,
    /// Bark texture repeats around and along the branch (6013, 6014).
    pub texture_repeat: [f32; 2],
    /// Bark UV U/V absolute tiling flags (6015, 6016).
    pub tex_u_abs: bool,
    pub tex_v_abs: bool,
    /// Gravity profile along the branch (6017).
    pub gravity_profile: Curve,
    /// Bark random V offset flag (15002) and UV twist (15003).
    pub tex_rand_v: bool,
    pub tex_twist: f32,
    /// Per-level segment packing and root flare settings (16002..=16012).
    pub flare: FlareLevel,
}

impl Default for Level {
    fn default() -> Self {
        Self {
            curves: std::array::from_fn(|_| Curve::constant(0.0)),
            segments_along: 6,
            segments_around: 6,
            first: 0.0,
            last: 1.0,
            frequency: 0.0,
            texture_repeat: [1.0, 1.0],
            tex_u_abs: true,
            tex_v_abs: true,
            gravity_profile: Curve::constant(1.0),
            tex_rand_v: false,
            tex_twist: 0.0,
            flare: FlareLevel::default(),
        }
    }
}

impl Level {
    pub fn length(&self) -> &Curve {
        &self.curves[4]
    }
    pub fn radius(&self) -> &Curve {
        &self.curves[5]
    }
    pub fn taper(&self) -> &Curve {
        &self.curves[6]
    }
    pub fn angle(&self) -> &Curve {
        &self.curves[7]
    }
    pub fn bend(&self) -> &Curve {
        &self.curves[0]
    }
}

/// One leaf map (1007 … 1008).
#[derive(Debug, Clone, PartialEq)]
pub struct LeafMap {
    /// Texture path as authored (4003); the game reads one combined texture instead (§6).
    pub texture: String,
    /// Attachment point as a fraction of the card's width and height from the bottom left (4004).
    pub pivot: [f32; 2],
    /// Card width and height as a fraction of the tree size (4005).
    pub size: [f32; 2],
    /// Whether this leaf map is a blossom card placed near twig tips (`4000 != 0`).
    pub is_blossom: bool,
    /// Authored leaf tint color (`4001`, `[1, 1, 1]` on standard maps).
    pub color: [f32; 3],
    /// Per-card random color/brightness variance (`4002`, typically `0.05..0.35`).
    pub color_variance: f32,
}

/// One frond texture descriptor (`14000` .. `14001`).
///
/// Note: Oblivion's runtime renders fronds using the winning `TREE.ICON` composite leaf
/// atlas (`10003` UVs); `texture` (`14002`) is preserved as parsed metadata only and is
/// not bound as an independent per-descriptor material.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrondDescriptor {
    /// Authored frond texture filename (`14002`; parsed metadata only).
    pub texture: String,
    /// Frond width/length ratios (`14003`, `14004`).
    pub width: f32,
    pub length: f32,
}

/// Maximum finite magnitude permitted for an authored leaf (`10002`) or frond
/// (`10003`) atlas UV coordinate (`[design]`: preserves finite multi-tile FNV/TTW
/// and TES4 UV ranges such as `[0, 3]` while rejecting overflow-prone values
/// like `1e20` well below `f32::MAX`).
pub const MAX_SAFE_ATLAS_UV_ABS: f32 = 1.0e6;

/// Returns `true` iff every coordinate in an 8-float atlas UV quad is finite
/// and within `[-MAX_SAFE_ATLAS_UV_ABS, MAX_SAFE_ATLAS_UV_ABS]`.
pub fn atlas_uv_quad_valid(q: &[f32; 8]) -> bool {
    q.iter().all(|v| v.is_finite() && v.abs() <= MAX_SAFE_ATLAS_UV_ABS)
}

/// Frond parameters parsed from tags `10003` and `13002..14008` (docs/spec-notes/speedtree.md).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrondInfo {
    /// Whether frond generation is enabled (`13007 != 0`; `0` on all vanilla Oblivion/SI `.spt`s).
    pub enabled: bool,
    /// Frond style (`13003`: 0 = blades, 1 = extrusion).
    pub frond_type: u32,
    /// Number of frond blades per branch (`13004`).
    pub num_blades: u32,
    /// Branch level on which fronds attach (`13002`, fallback `14007`).
    pub start_level: u32,
    /// Frond length segments (`13006`).
    pub length_segments: u32,
    /// First frond descriptor width/length ratios (`14003`, `14004`).
    pub width: f32,
    pub length: f32,
    /// First authored frond texture filename (`14002`).
    pub texture: String,
    /// All authored frond texture descriptors (`14000` .. `14001`).
    pub descriptors: Vec<FrondDescriptor>,
    /// Per-frond UV quads (`10003`). Invalid quads remain in place as zeroed
    /// placeholders with `uv_valid[slot] == false` so descriptor-to-UV slot
    /// alignment never shifts.
    pub uvs: Vec<[f32; 8]>,
    /// Per-slot validity flags aligned 1:1 with `uvs` (when empty, entries in
    /// `uvs` are validated directly via [`atlas_uv_quad_valid`]).
    pub uv_valid: Vec<bool>,
}

impl FrondInfo {
    /// Returns the validated UV quad for `slot % self.uvs.len()`, or `None` if
    /// that authored slot was malformed (skipping only that slot without shifting
    /// later descriptor relationships).
    pub fn valid_uv(&self, slot: usize) -> Option<[f32; 8]> {
        if self.uvs.is_empty() {
            return None;
        }
        let idx = slot % self.uvs.len();
        if !self.uv_valid.is_empty() && !self.uv_valid.get(idx).copied().unwrap_or(false) {
            return None;
        }
        let uv = self.uvs[idx];
        atlas_uv_quad_valid(&uv).then_some(uv)
    }

    /// Returns `true` iff at least one `10003` UV slot is valid.
    pub fn has_valid_uvs(&self) -> bool {
        #[cfg(test)]
        FROND_HAS_VALID_UVS_CALLS.with(|c| c.set(c.get() + 1));
        (0..self.uvs.len()).any(|i| self.valid_uv(i).is_some())
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static FROND_HAS_VALID_UVS_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The parameters the generator uses.
#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    /// Bark texture path as authored (2000).
    pub bark_texture: String,
    /// Random seed (2005; the TREE record's SNAM).
    pub seed: u32,
    /// Nominal tree size (2006) and per-instance variance (2007).
    pub size: f32,
    pub size_variance: f32,
    /// Blossom tip fraction (`3000`), leaf normal lighting style (`3001`: 0 = per-bough,
    /// 1 = whole-tree dome), and blossom selection weight (`3002`).
    pub blossom_dist: f32,
    pub leaf_lighting_style: u32,
    pub blossom_weight: f32,
    /// Leaf placement collision tolerance (3007) and mode (3008: 0=None, 1=Branch, 2=Tree).
    pub leaf_tolerance: f32,
    pub leaf_collision: u32,
    /// Leaf dimming toggle (3009) and strength (3010).
    pub leaf_dimming_on: bool,
    pub leaf_dimming_pct: f32,
    /// LOD 0 (max) and optional LOD 1 (min) branch volume retention fractions (9012, 9008),
    /// plus leaf LOD transition parameters (9009, 9010). `None` on `lod_min_volume`
    /// distinguishes an omitted `9008` tag from an explicitly authored `0.0` (trunk-only).
    pub lod_max_volume: f32,
    pub lod_min_volume: Option<f32>,
    pub lod_leaf_scale: f32,
    pub lod_leaf_fade: f32,
    /// Distance (in SpeedTree units) where branch/leaf LOD begins / finishes (2003, 2001).
    pub lod_near_dist: f32,
    pub lod_far_dist: f32,
    /// Explicit `.spt` collision spheres (`12002`: `[x, y, z, r]`) and capsules
    /// (`12003`: `[x, y, z, r, h]`) in SpeedTree feet units.
    pub collision_spheres: Vec<[f32; 4]>,
    pub collision_capsules: Vec<[f32; 5]>,
    /// Flare random seed (16013).
    pub flare_seed: u32,
    /// Branch levels, trunk first; the last level describes the leaves.
    pub levels: Vec<Level>,
    pub leaf_maps: Vec<LeafMap>,
    /// Per leaf map: the (u, v) corners of its cell in the combined leaf texture (10002).
    pub leaf_uvs: Vec<[f32; 8]>,
    /// Frond metadata parsed from tags `10003` and `13002..14008` (Oblivion/SI trees).
    pub fronds: FrondInfo,
}

impl Default for Tree {
    fn default() -> Self {
        Self {
            bark_texture: String::new(),
            seed: 0,
            size: 0.0,
            size_variance: 0.0,
            blossom_dist: 0.0,
            leaf_lighting_style: 0,
            blossom_weight: 0.0,
            leaf_tolerance: 0.0,
            leaf_collision: 0,
            leaf_dimming_on: false,
            leaf_dimming_pct: 0.0,
            lod_max_volume: 1.0,
            lod_min_volume: None,
            lod_leaf_scale: 0.0,
            lod_leaf_fade: 0.0,
            lod_near_dist: 100.0,
            lod_far_dist: 1100.0,
            collision_spheres: Vec::new(),
            collision_capsules: Vec::new(),
            flare_seed: 0,
            levels: Vec::new(),
            leaf_maps: Vec::new(),
            leaf_uvs: Vec::new(),
            fronds: FrondInfo::default(),
        }
    }
}

impl Tree {
    pub fn parse(data: &[u8]) -> Result<Tree, SptError> {
        Tree::from_entries(&parse_entries(data)?)
    }

    pub fn parse_with_trailing_extensions(
        data: &[u8],
    ) -> Result<(Tree, Option<TrailingExtension>), SptError> {
        let (entries, trailing) = parse_entries_with_trailing_extensions(data)?;
        Ok((Tree::from_entries(&entries)?, trailing))
    }

    pub fn from_entries(entries: &[Entry]) -> Result<Tree, SptError> {
        if entries.first().and_then(|e| (e.tag == 1000).then(|| e.payload.str()).flatten()) != Some("__IdvSpt_02_") {
            return Err(SptError::BadMagic);
        }
        let bad = |tag: u32, msg: &str| SptError::Bad { tag, msg: msg.into() };
        let mut tree = Tree::default();
        let mut level: Option<LevelBuild> = None;
        let mut leaf: Option<LeafMap> = None;
        let mut frond_desc: Option<FrondDescriptor> = None;
        let mut in_tex_extra = false;
        let mut tex_extra_idx: usize = 0;
        let mut in_flares = false;
        let mut flare_idx: Option<usize> = None;
        let mut flare_levels: Vec<FlareLevel> = Vec::new();
        let mut tex_extras: Vec<(bool, f32)> = Vec::new();
        let finite_or = |v: Option<f32>, fallback: f32| v.filter(|x| x.is_finite()).unwrap_or(fallback);
        for e in entries {
            let p = &e.payload;
            match e.tag {
                2000 => tree.bark_texture = p.str().unwrap_or_default().to_string(),
                2001 => tree.lod_far_dist = finite_or(p.f32(), 1100.0),
                2003 => tree.lod_near_dist = finite_or(p.f32(), 100.0),
                2005 => tree.seed = p.u32().unwrap_or(0),
                2006 => tree.size = finite_or(p.f32(), 0.0),
                2007 => tree.size_variance = finite_or(p.f32(), 0.0),
                3000 => tree.blossom_dist = finite_or(p.f32(), 0.0),
                3001 => tree.leaf_lighting_style = p.u32().unwrap_or(0),
                3002 => tree.blossom_weight = finite_or(p.f32(), 0.0),
                3007 => tree.leaf_tolerance = finite_or(p.f32(), 0.0),
                3008 => tree.leaf_collision = p.u32().unwrap_or(0),
                3009 => {
                    if let Payload::U8(b) = p {
                        tree.leaf_dimming_on = *b != 0;
                    }
                }
                3010 => tree.leaf_dimming_pct = finite_or(p.f32(), 0.0),
                9008 => tree.lod_min_volume = p.f32().filter(|v| v.is_finite()),
                9009 => tree.lod_leaf_scale = finite_or(p.f32(), 0.0),
                9010 => tree.lod_leaf_fade = finite_or(p.f32(), 0.0),
                9012 => tree.lod_max_volume = finite_or(p.f32(), 1.0),
                12002 => {
                    if let Payload::Floats(f) = p {
                        if f.len() == 4 && f.iter().all(|v| v.is_finite()) {
                            tree.collision_spheres.push([f[0], f[1], f[2], f[3]]);
                        }
                    }
                }
                12003 => {
                    if let Payload::Floats(f) = p {
                        if f.len() == 5 && f.iter().all(|v| v.is_finite()) {
                            tree.collision_capsules.push([f[0], f[1], f[2], f[3], f[4]]);
                        }
                    }
                }
                1016 => level = Some(LevelBuild::default()),
                1017 => {
                    let l = level.take().ok_or(bad(1017, "level end without a start"))?;
                    tree.levels.push(l.finish()?);
                }
                1007 => {
                    leaf = Some(LeafMap {
                        texture: String::new(),
                        pivot: [0.5, 0.0],
                        size: [0.0; 2],
                        is_blossom: false,
                        color: [1.0; 3],
                        color_variance: 0.0,
                    });
                }
                1008 => tree.leaf_maps.push(leaf.take().ok_or(bad(1008, "leaf map end without a start"))?),
                10002 => {
                    if let Payload::UvList(v) = p {
                        tree.leaf_uvs = v
                            .iter()
                            .map(|q| {
                                if atlas_uv_quad_valid(q) {
                                    *q
                                } else {
                                    [1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]
                                }
                            })
                            .collect();
                    }
                }
                10003 => {
                    if let Payload::UvList(v) = p {
                        tree.fronds.uvs.clear();
                        tree.fronds.uv_valid.clear();
                        for q in v {
                            if atlas_uv_quad_valid(q) {
                                tree.fronds.uvs.push(*q);
                                tree.fronds.uv_valid.push(true);
                            } else {
                                tree.fronds.uvs.push([0.0; 8]);
                                tree.fronds.uv_valid.push(false);
                            }
                        }
                    }
                }
                13002 => tree.fronds.start_level = p.u32().unwrap_or(0),
                13003 => tree.fronds.frond_type = p.u32().unwrap_or(0),
                13004 => tree.fronds.num_blades = p.u32().unwrap_or(0),
                13006 => tree.fronds.length_segments = p.u32().unwrap_or(0),
                13007 => {
                    if let Payload::U8(b) = p {
                        tree.fronds.enabled = *b != 0;
                    }
                }
                14000 => frond_desc = Some(FrondDescriptor::default()),
                14001 => {
                    if let Some(desc) = frond_desc.take() {
                        if tree.fronds.texture.is_empty() && !desc.texture.is_empty() {
                            tree.fronds.texture = desc.texture.clone();
                        }
                        if tree.fronds.width == 0.0 && desc.width > 0.0 {
                            tree.fronds.width = desc.width;
                        }
                        if tree.fronds.length == 0.0 && desc.length > 0.0 {
                            tree.fronds.length = desc.length;
                        }
                        tree.fronds.descriptors.push(desc);
                    }
                }
                14002 => {
                    let s = p.str().unwrap_or_default().to_string();
                    if let Some(d) = frond_desc.as_mut() {
                        d.texture = s.clone();
                    }
                    if tree.fronds.texture.is_empty() {
                        tree.fronds.texture = s;
                    }
                }
                14003 => {
                    let w = finite_or(p.f32(), 0.0).max(0.0);
                    if let Some(d) = frond_desc.as_mut() {
                        d.width = w;
                    }
                    if tree.fronds.width == 0.0 {
                        tree.fronds.width = w;
                    }
                }
                14004 => {
                    let l = finite_or(p.f32(), 0.0).max(0.0);
                    if let Some(d) = frond_desc.as_mut() {
                        d.length = l;
                    }
                    if tree.fronds.length == 0.0 {
                        tree.fronds.length = l;
                    }
                }
                14007 if tree.fronds.start_level == 0 => {
                    tree.fronds.start_level = p.u32().unwrap_or(0);
                }
                15000 => {
                    in_tex_extra = true;
                    tex_extra_idx = 0;
                }
                15001 => in_tex_extra = false,
                15002 if in_tex_extra => {
                    if let Payload::U8(b) = p {
                        if tex_extra_idx >= tex_extras.len() {
                            tex_extras.resize(tex_extra_idx + 1, (false, 0.0));
                        }
                        tex_extras[tex_extra_idx].0 = *b != 0;
                    }
                }
                15003 if in_tex_extra => {
                    if tex_extra_idx >= tex_extras.len() {
                        tex_extras.resize(tex_extra_idx + 1, (false, 0.0));
                    }
                    tex_extras[tex_extra_idx].1 = finite_or(p.f32(), 0.0);
                    tex_extra_idx += 1;
                }
                16000 => {
                    in_flares = true;
                    flare_idx = None;
                }
                16001 => {
                    in_flares = false;
                    flare_idx = None;
                }
                16002 if in_flares => {
                    flare_levels.push(FlareLevel {
                        pack_exp: finite_or(p.f32(), 1.0),
                        ..FlareLevel::default()
                    });
                    flare_idx = Some(flare_levels.len() - 1);
                }
                t @ 16003..=16012 if in_flares => {
                    if let Some(fi) = flare_idx {
                        let fl = &mut flare_levels[fi];
                        match t {
                            16003 => fl.count = p.u32().unwrap_or(0),
                            16004 => fl.balance = finite_or(p.f32(), 1.0),
                            16005 => fl.rad_infl_deg = finite_or(p.f32(), 30.0),
                            16006 => fl.rad_infl_var = finite_or(p.f32(), 0.0),
                            16007 => fl.rad_exp = finite_or(p.f32(), 1.0),
                            16008 => fl.rad_dist = finite_or(p.f32(), 0.0),
                            16009 => fl.rad_dist_var = finite_or(p.f32(), 0.0),
                            16010 => fl.len_dist = finite_or(p.f32(), 0.0),
                            16011 => fl.len_dist_var = finite_or(p.f32(), 0.0),
                            16012 => fl.len_exp = finite_or(p.f32(), 1.0),
                            _ => {}
                        }
                    }
                }
                16013 => tree.flare_seed = p.u32().unwrap_or(0),
                t @ 6000..=6017 => {
                    if let Some(l) = level.as_mut() {
                        l.set(t, p)?;
                    }
                }
                4000 => {
                    if let (Some(m), Payload::U8(b)) = (leaf.as_mut(), p) {
                        m.is_blossom = *b != 0;
                    }
                }
                t @ 4001..=4005 => {
                    if let Some(m) = leaf.as_mut() {
                        match (t, p) {
                            (4001, Payload::Floats(f)) if f.len() >= 3 => {
                                m.color = [
                                    if f[0].is_finite() { f[0] } else { 1.0 },
                                    if f[1].is_finite() { f[1] } else { 1.0 },
                                    if f[2].is_finite() { f[2] } else { 1.0 },
                                ];
                            }
                            (4002, _) => {
                                m.color_variance = finite_or(p.f32(), 0.0);
                            }
                            (4003, Payload::Str(s)) => m.texture = s.clone(),
                            (4004, Payload::Floats(f)) if f.len() >= 2 => {
                                m.pivot = [
                                    if f[0].is_finite() { f[0] } else { 0.5 },
                                    if f[1].is_finite() { f[1] } else { 0.0 },
                                ];
                            }
                            (4005, Payload::Floats(f)) if f.len() >= 2 => {
                                m.size = [
                                    if f[0].is_finite() { f[0] } else { 0.0 },
                                    if f[1].is_finite() { f[1] } else { 0.0 },
                                ];
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(desc) = frond_desc.take() {
            tree.fronds.descriptors.push(desc);
        }
        if tree.levels.len() < 2 {
            return Err(bad(1014, "fewer than two branch levels"));
        }
        for (i, fl) in flare_levels.into_iter().enumerate() {
            if let Some(lv) = tree.levels.get_mut(i) {
                lv.flare = fl;
            }
        }
        for (i, (rand_v, twist)) in tex_extras.into_iter().enumerate() {
            if let Some(lv) = tree.levels.get_mut(i) {
                lv.tex_rand_v = rand_v;
                lv.tex_twist = twist;
            }
        }
        Ok(tree)
    }
}

#[derive(Default)]
struct LevelBuild {
    curves: [Option<Curve>; 8],
    four: [Option<[u8; 4]>; 7],
    tex_u_abs: Option<bool>,
    tex_v_abs: Option<bool>,
    gravity_profile: Option<Curve>,
}

impl LevelBuild {
    fn set(&mut self, tag: u32, p: &Payload) -> Result<(), SptError> {
        match (tag, p) {
            (6000..=6007, Payload::Str(s)) => {
                let c = Curve::parse(s).map_err(|msg| SptError::Bad { tag, msg })?;
                self.curves[(tag - 6000) as usize] = Some(c);
            }
            (6008..=6014, Payload::Four(b)) => self.four[(tag - 6008) as usize] = Some(*b),
            (6015, Payload::U8(b)) => self.tex_u_abs = Some(*b != 0),
            (6016, Payload::U8(b)) => self.tex_v_abs = Some(*b != 0),
            (6017, Payload::Str(s)) => {
                // Optional TES4 gravity profile: ignore malformed strings so legacy FNV/TTW
                // recipes that never used 6017 remain accepted without regression.
                if let Ok(c) = Curve::parse(s) {
                    self.gravity_profile = Some(c);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn finish(self) -> Result<Level, SptError> {
        let missing = |tag: u32| SptError::Bad { tag, msg: "missing in a branch level".into() };
        let mut curves = Vec::with_capacity(8);
        for (i, c) in self.curves.into_iter().enumerate() {
            curves.push(c.ok_or(missing(6000 + i as u32))?);
        }
        let four = |i: usize| self.four[i].ok_or(missing(6008 + i as u32));
        let u = |i: usize| four(i).map(u32::from_le_bytes);
        let f = |i: usize| four(i).map(f32::from_le_bytes);
        Ok(Level {
            curves: curves.try_into().unwrap(),
            segments_along: u(0)?,
            segments_around: u(1)?,
            first: f(2)?,
            last: f(3)?,
            frequency: f(4)?,
            texture_repeat: [f(5)?, f(6)?],
            tex_u_abs: self.tex_u_abs.unwrap_or(true),
            tex_v_abs: self.tex_v_abs.unwrap_or(true),
            gravity_profile: self.gravity_profile.unwrap_or_else(|| Curve::constant(1.0)),
            tex_rand_v: false,
            tex_twist: 0.0,
            flare: FlareLevel::default(),
        })
    }
}

#[cfg(test)]
mod tests;


impl Tree {
    /// TES4 leaf atlas rows are indexed from the bottom. Translate the stored
    /// rectangle into DDS rows without mirroring the image inside the card.
    pub fn align_tes4_leaf_rows(&mut self) {
        for quad in &mut self.leaf_uvs {
            if !quad.iter().all(|x| x.is_finite()) {
                *quad = [1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0];
                continue;
            }
            let rows = [quad[1], quad[3], quad[5], quad[7]];
            let low = rows.into_iter().fold(f32::INFINITY, f32::min);
            let high = rows.into_iter().fold(f32::NEG_INFINITY, f32::max);
            for v in quad.iter_mut().skip(1).step_by(2) {
                *v = (1.0 - high + (*v - low)).clamp(0.0, 1.0);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn tes4_pine_cards_keep_the_large_spray_separate_from_the_two_small_sprays() {
    let split = 300.0 / 512.0;
    let mut tree = Tree {
        leaf_uvs: vec![
            [1., split, 0., split, 0., 0., 1., 0.],
            [0.5, 1., 0., 1., 0., split, 0.5, split],
        ],
        ..Tree::default()
    };
    tree.align_tes4_leaf_rows();
    assert_eq!(tree.leaf_uvs[0], [1., 1., 0., 1., 0., 1. - split, 1., 1. - split]);
    assert_eq!(tree.leaf_uvs[1], [0.5, 1. - split, 0., 1. - split, 0., 0., 0.5, 0.]);
}


/// Scale a card as a unit so its atlas aspect and branch anchor survive a
/// world-space size limit. The caller chooses the species' size policy.
pub fn fit_card(size: [f32; 2], max_side: f32) -> [f32; 2] {
    let peak = size[0].max(size[1]);
    if peak > max_side && max_side > 0.0 {
        size.map(|v| v * (max_side / peak))
    } else {
        size
    }
}
