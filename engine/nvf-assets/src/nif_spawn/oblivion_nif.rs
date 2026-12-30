use super::{Decoded, NifMaterial, Props, TextureSource};
use bevy::math::Affine3A;
use bevy::prelude::*;
pub use fnv_nif::flip::FlipClock;
use fnv_nif::flip::FlipController;

#[derive(Default, Clone, Debug)]
pub(super) struct Surface {
    diffuse: Option<[f32; 3]>,
    specular_color: Option<[f32; 3]>,
    flips: Vec<FlipController>,
    explicit_glow: bool,
}

/// Returns the root `NiNode` rotation to bake into TES4 Oblivion static shapes when a
/// pre-20.0.0.5 NIF stores a non-identity rotation on its root node (e.g.
/// `ICWallDoor01.NIF`, `BenirusDoor01.NIF`, `AnvilDoorFrame01.NIF`, `ICDomeStairs01.NIF`),
/// leaving FNV/TTW models and landscape LOD chunks untouched.
pub(crate) fn root_rotation_for_shapes(
    version: fnv_nif::header::Version,
    is_oblivion: bool,
    is_lod: bool,
    root: Affine3A,
) -> Option<Affine3A> {
    if !is_oblivion || version > fnv_nif::header::V20_0_0_5 || is_lod {
        return None;
    }
    let m = Mat3::from(root.matrix3);
    // Extract orthonormal rotation (strip any uniform scale if present).
    let (scale, rot, _) = root.to_scale_rotation_translation();
    if !scale.is_finite() || !rot.is_finite() {
        return None;
    }
    // Identity check: angle > ~0.05 degrees.
    let diff = (m - Mat3::IDENTITY).abs();
    let max_err = diff.x_axis.max_element().max(diff.y_axis.max_element()).max(diff.z_axis.max_element());
    if max_err <= 1e-3 {
        return None;
    }
    Some(Affine3A::from_quat(rot.normalize()))
}

/// Oblivion PBR specular/roughness override for shapes using `NiTexturingProperty` + sibling
/// `_n.dds` normal maps. Oblivion meshes store specular intensity in the `_n.dds` alpha
/// channel and rarely attach `NiSpecularProperty`, so ignoring `_n.dds` alpha leaves
/// cobblestones, stone walls, doors, and armor dead-flat matte.
pub(super) fn specular_override(
    props: &Props,
    has_normal_map: bool,
    unmasked: bool,
    gloss: f32,
) -> Option<(f32, bool, f32)> {
    if props.shader || !props.oblivion_texturing || !has_normal_map || props.hair || props.eye || props.unlit || props.skin {
        return None;
    }
    let spec_col = props
        .tes4
        .as_deref()
        .and_then(|s| s.specular_color)
        .unwrap_or([0.0; 3]);
    let spec_peak = spec_col[0].max(spec_col[1]).max(spec_col[2]).clamp(0.0, 1.0);
    let has_authored_spec = props.specular || spec_peak > 0.05;
    if unmasked {
        let refl = if has_authored_spec { super::UNMASKED_SPECULAR } else { 0.28 };
        let rough = super::gloss_roughness(gloss).clamp(0.55, 0.90);
        return Some((refl, false, rough));
    }
    // Masked `_n.dds` (DXT5/DXT3 alpha carries per-texel specular intensity):
    // bind `specular_texture` so `_n.dds` alpha modulates reflectance across bricks, wood,
    // metal studs, and cobblestones without plastic glare.
    let refl: f32 = if has_authored_spec {
        (1.25f32 + 0.75 * spec_peak).min(2.0)
    } else {
        1.15
    };
    let rough = if has_authored_spec {
        super::gloss_roughness(gloss).clamp(0.32, 0.82)
    } else {
        super::gloss_roughness(gloss).clamp(0.48, 0.84)
    };
    Some((refl, true, rough))
}

#[derive(Component, Clone, Debug)]
pub struct OblivionFlipAnim(Vec<Track>);

#[derive(Clone, Debug)]
struct Track {
    controller: FlipController,
    images: Vec<Option<Handle<Image>>>,
}

impl OblivionFlipAnim {
    /// Builds a flip animation directly from decoded `(FlipController, frame_handles)` tracks.
    pub fn from_tracks(tracks: Vec<(FlipController, Vec<Option<Handle<Image>>>)>) -> Self {
        Self(
            tracks
                .into_iter()
                .map(|(controller, images)| Track { controller, images })
                .collect(),
        )
    }

    /// Selects a named `NiControllerSequence` on all tracks carrying it.
    pub fn set_sequence(&mut self, name: &str) -> bool {
        let mut switched = false;
        for track in &mut self.0 {
            if track.controller.set_sequence(name) {
                switched = true;
            }
        }
        switched
    }

    /// Returns `true` when at least one track has an unambiguous default animation without
    /// requiring an external live sequence binding.
    pub fn has_unambiguous_default(&self) -> bool {
        self.0
            .iter()
            .any(|track| track.controller.has_unambiguous_default())
    }

    /// Evaluates texture changes using an explicit [`fnv_nif::flip::FlipClock`] for
    /// sequence-driven tracks and `wall_seconds` for direct non-sequenced controllers
    /// (ensuring direct tracks keep advancing even under an unrelated `Playing` ancestor,
    /// while `Playing`-driven sequences never apply `frequency` twice).
    pub fn changes_with_clock(
        &self,
        base: &StandardMaterial,
        sequence: Option<&str>,
        clock: fnv_nif::flip::FlipClock,
        wall_seconds: f32,
    ) -> [Option<Handle<Image>>; 2] {
        let mut changes = [None, None];
        for track in &self.0 {
            let glow = track.controller.slot == 4;
            let current = if glow {
                &base.emissive_texture
            } else {
                &base.base_color_texture
            };
            let frame_idx = if track.controller.has_sequences() {
                track.controller.frame_with_clock(sequence, clock)
            } else {
                track
                    .controller
                    .frame_with_clock(None, fnv_nif::flip::FlipClock::WallSeconds(wall_seconds))
            };
            let Some(frame_idx) = frame_idx else {
                continue;
            };
            let Some(Some(image)) = track.images.get(frame_idx) else {
                continue;
            };
            if current.as_ref() != Some(image) {
                changes[usize::from(glow)] = Some(image.clone());
            }
        }
        changes
    }

    /// Evaluates texture changes for a specific live `sequence` name (or unambiguous default
    /// when `None`) at wall-clock `seconds`. Abstains cleanly (`None`) on ambiguous
    /// multi-sequence tracks without a sequence binding.
    pub fn changes_for(
        &self,
        base: &StandardMaterial,
        sequence: Option<&str>,
        seconds: f32,
    ) -> [Option<Handle<Image>>; 2] {
        self.changes_with_clock(
            base,
            sequence,
            fnv_nif::flip::FlipClock::WallSeconds(seconds),
            seconds,
        )
    }

    pub fn changes(&self, base: &StandardMaterial, seconds: f32) -> [Option<Handle<Image>>; 2] {
        self.changes_for(base, None, seconds)
    }
}

// Resolve inherited properties only after the shader and alpha flags are final.
pub(super) fn apply(p: &mut Props, dec: &Decoded, chain: &[usize]) {
    if p.shader {
        return;
    }
    let mut surface = Surface::default();
    for &i in chain.iter().rev() {
        let Some(refs) = dec.get(i as i32).and_then(|s| s.refs("properties")) else {
            continue;
        };
        for &r in refs {
            let Some(s) = dec.get(r) else { continue };
            match dec
                .lineage
                .get(r as usize)
                .and_then(|l| l.first())
                .map(String::as_str)
            {
                Some("NiVertexColorProperty") => {
                    p.vertex_alpha =
                        p.alpha.is_some() || matches!(s.int("vertex_mode"), Some(1 | 2));
                    p.unlit = s.int("lighting_mode") == Some(0);
                }
                Some("NiMaterialProperty") => {
                    if s.text("name").is_some_and(|n| n.eq_ignore_ascii_case("skin")) {
                        p.skin = true;
                    }
                    surface.diffuse = s.floats("diffuse_color").and_then(|v| v.try_into().ok());
                    surface.specular_color = s.floats("specular_color").and_then(|v| v.try_into().ok());
                }
                Some("NiTexturingProperty") => {
                    p.glow = s
                        .strukt("glow_texture")
                        .and_then(|g| g.block_ref("source"))
                        .and_then(|id| dec.get(id))
                        .and_then(|src| src.text("file_name"))
                        .filter(|v| !v.is_empty())
                        .map(str::to_owned);
                    surface.explicit_glow = p.glow.is_some();
                    surface.flips.clear();
                    let mut next = s.block_ref("controller");
                    for _ in 0..64 {
                        let Some(c) = next.filter(|&v| v >= 0) else {
                            break;
                        };
                        if let Some(flip) =
                            FlipController::read(dec, c).filter(|f| matches!(f.slot, 0 | 4))
                        {
                            if surface.flips.iter().any(|f| f.slot == flip.slot) {
                                break;
                            }
                            surface.flips.push(flip);
                        }
                        next = dec.get(c).and_then(|b| b.block_ref("next_controller"));
                    }
                }
                _ => {}
            }
        }
    }
    // Oblivion plant/fern cut-out foliage NIFs (`landscapefern*.nif`, `plants\*fern*.nif`,
    // flora fronds): enable two-sided lighting & ambient fill so underside/curved fronds
    // never turn pitch black in shade.
    let is_foliage = p.alpha.is_some()
        && p.textures.first().is_some_and(|t| {
            let low = t.to_ascii_lowercase();
            low.contains("fern")
                || low.contains("\\plants\\")
                || low.contains("/plants/")
                || low.contains("flora")
                || low.contains("foliage")
        });
    if is_foliage {
        p.double_sided = true;
        if let Some(d) = surface.diffuse.as_mut() {
            for c in d.iter_mut() {
                *c = c.max(0.88);
            }
        }
    }
    p.tes4 = Some(Box::new(surface));
}

/// [design] Emissive bloom gain for lit TES4 `NiTexturingProperty` shapes carrying both an
/// authored non-black `NiMaterialProperty.emissive_color` and a bound `_g.dds` glow map,
/// restoring Gamebryo display-space self-illumination strength under linear HDR shading.
pub const TES4_GLOW_EMISSIVE_GAIN: f32 = 2.5;

impl Surface {
    pub(super) fn bind(&self, m: &mut NifMaterial, textures: &mut impl TextureSource) {
        let base = &mut m.base;
        if let Some([r, g, b]) = self.diffuse {
            base.base_color = Color::linear_rgba(r, g, b, base.base_color.alpha());
        }
        if !self.flips.is_empty() {
            let tracks = self
                .flips
                .iter()
                .map(|controller| {
                    let srgb = controller.slot != 4;
                    let images = controller
                        .sources
                        .iter()
                        .map(|path| textures.texture(path.as_deref()?, srgb))
                        .collect();
                    Track {
                        controller: controller.clone(),
                        images,
                    }
                })
                .collect();
            let anim = OblivionFlipAnim(tracks);
            let [color, glow] = anim.changes(base, 0.);
            if color.is_some() {
                base.base_color_texture = color;
            }
            if glow.is_some() {
                base.emissive_texture = glow;
            }
            m.extension.oblivion_flip = Some(anim.into());
        }
        // Additive TES4 effect shapes (`NiAlphaProperty` dst=One, e.g. portal vortices,
        // flame layers, tendrils) radiate light independently of scene sun incidence even
        // when the NIF omits a `NiVertexColorProperty` with `lighting_mode == 0`.
        if matches!(base.alpha_mode, AlphaMode::Add)
            && (base.emissive != LinearRgba::BLACK || !self.flips.is_empty())
        {
            base.unlit = true;
            if base.emissive == LinearRgba::BLACK {
                base.emissive = LinearRgba::WHITE;
            }
        }
        if base.emissive_texture.is_some() {
            if base.emissive == LinearRgba::BLACK {
                // Only promote black emissive to white when the NIF explicitly declares
                // a `NiTexturingProperty.glow_texture` slot — never from an implicit
                // sibling `_g.dds` probe (`B125`).
                if self.explicit_glow {
                    base.emissive = LinearRgba::WHITE;
                }
            } else if !base.unlit {
                base.emissive = LinearRgba::rgb(
                    base.emissive.red * TES4_GLOW_EMISSIVE_GAIN,
                    base.emissive.green * TES4_GLOW_EMISSIVE_GAIN,
                    base.emissive.blue * TES4_GLOW_EMISSIVE_GAIN,
                );
            }
        }
    }
}
