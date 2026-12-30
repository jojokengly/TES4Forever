use crate::landscape::*;
use std::path::PathBuf;

fn data_dir() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("NVF_OBLIVION_DATA")?);
    Some(if root.join("Data").is_dir() {
        root.join("Data")
    } else {
        root
    })
}

pub(super) fn recipe_reader() -> Option<impl Fn(&str) -> Vec<u8>> {
    let loose = std::env::var_os("NVF_TEST_SPT_DIR").map(PathBuf::from);
    let vfs = if loose.is_none() {
        Some(archive(&data_dir()?))
    } else {
        None
    };
    Some(move |name: &str| match &loose {
        Some(dir) => fs::read(dir.join(name)).unwrap(),
        None => vfs.as_ref().unwrap().read(&format!("trees\\{name}")).unwrap().unwrap(),
    })
}

fn archive(root: &std::path::Path) -> fnv_vfs::Vfs {
    fnv_vfs::Vfs::open(
        root,
        &[
            "Oblivion - Meshes.bsa".into(),
            "Oblivion - Textures - Compressed.bsa".into(),
            "DLCShiveringIsles - Meshes.bsa".into(),
            "DLCShiveringIsles - Textures.bsa".into(),
        ],
    )
    .unwrap()
}

const ALIASES: [&str; 5] = ["neutral.spt", "shrub_x.spt", "pine_x.spt", "oak_x.spt", "arbre_ete.spt"];

#[test]
fn leaf_card_rename() {
    let Some(dir) = data_dir() else { return };
    let files = archive(&dir);
    let bytes = files.read(r"trees\treeginkgo.spt").unwrap().unwrap();
    let dds = files
        .read(r"textures\trees\leaves\treeginkgoleaves.dds")
        .unwrap()
        .unwrap();
    let alpha = nvf_assets::texture::alpha_map(&dds).unwrap();
    let mut tree = fnv_spt::Tree::parse(&bytes).unwrap();
    tree.align_tes4_leaf_rows();
    let (wood, _) = generate_tes4_tree_geometry(&tree);
    let scale = 2500. / wood.width().max(wood.top());
    let leaf = &wood.leaves[0];
    let uv = tree.leaf_uvs[leaf.map];
    let kept = alpha
        .kept_part([uv[2], uv[3]], [uv[0], uv[1]], [uv[4], uv[5]], 8, 2.)
        .unwrap();
    let widths =
        ALIASES.map(|name| oblivion_leaf_card_size(name, 2500., leaf.size, scale)[0] * scale * (kept[1] - kept[0]));
    eprintln!("trimmed widths {widths:?}");
    assert!(widths.windows(2).all(|w| w[0] == w[1]), "trimmed widths {widths:?}");
}

#[test]
fn leaf_card_continuity() {
    let size = |s| oblivion_leaf_card_size("neutral.spt", s, [0.08, 0.04], s)[0] * s;
    let (a, b) = (size(350.), size(351.));
    eprintln!("350: {a}, 351: {b}");
    assert!((a - b).abs() < 0.2, "350: {a}, 351: {b}");
    for s in [349.99, 350., 350.01, 351., 2500., 6000.] {
        let raw = [0.28, 0.14];
        let [w, h] = oblivion_leaf_card_size("neutral", s, raw, s);
        assert!(w * s <= 2000. + 0.001 && w > 0.);
        assert!((w - 2. * h).abs() < 1e-5);
        let tiny = [0.012, 0.024];
        assert_eq!(oblivion_leaf_card_size("neutral", s, tiny, s), tiny);
    }
}

use bevy::{
    camera::primitives::Aabb,
    mesh::{Indices, VertexAttributeValues},
    prelude::*,
};
use fnv_esm::{LoadOrder, Plugin, Schema};
use nvf_assets::{data::GameData, TextureCache};
use std::{fs, path::Path, sync::Arc};

fn schemas() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas")
}

/// Minimal valid 4×4 DXT5 `.dds` image (opaque green) for self-contained synthetic tests.
fn synthetic_dxt5_dds() -> Vec<u8> {
    let mut out = vec![0u8; 128 + 16];
    out[0..4].copy_from_slice(b"DDS ");
    out[4..8].copy_from_slice(&124u32.to_le_bytes()); // dwSize
    out[8..12].copy_from_slice(&0x0008_1007u32.to_le_bytes()); // CAPS|HEIGHT|WIDTH|PIXELFORMAT|LINEARSIZE
    out[12..16].copy_from_slice(&4u32.to_le_bytes()); // height
    out[16..20].copy_from_slice(&4u32.to_le_bytes()); // width
    out[20..24].copy_from_slice(&16u32.to_le_bytes()); // pitchOrLinearSize
    out[28..32].copy_from_slice(&1u32.to_le_bytes()); // mipMapCount
    out[76..80].copy_from_slice(&32u32.to_le_bytes()); // ddspf.dwSize
    out[80..84].copy_from_slice(&0x4u32.to_le_bytes()); // DDPF_FOURCC
    out[84..88].copy_from_slice(b"DXT5");
    out[108..112].copy_from_slice(&0x1000u32.to_le_bytes()); // DDSCAPS_TEXTURE
    // 16-byte DXT5 block: alpha0=255, alpha1=255, RGB565 green (0x07E0).
    out[128] = 0xFF;
    out[129] = 0xFF;
    out[136..138].copy_from_slice(&0x07E0u16.to_le_bytes());
    out[138..140].copy_from_slice(&0x07E0u16.to_le_bytes());
    out
}

fn assets(files: fnv_vfs::Vfs) -> GameData {
    GameData::new(
        Arc::new(files),
        Arc::new(fnv_nif::Schema::load_dir(&schemas().join("nif")).unwrap()),
    )
}

// Runtime-only loose aliases, never stored in the source tree. Start a fresh
// texture cache and build directly from the winning record for every alias.
struct Loose(PathBuf);
impl Loose {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "tree-cold-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("trees")).unwrap();
        Self(path)
    }
}
impl Drop for Loose {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn field(sig: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
    [sig.as_slice(), &(bytes.len() as u16).to_le_bytes(), bytes].concat()
}

fn plugin(id: u32, model: &str, image: &str, size: f32, patch: bool) -> Plugin {
    with_fields(id, model, image, size, patch, &[])
}

fn with_fields(id: u32, model: &str, image: &str, size: f32, patch: bool, extra: &[u8]) -> Plugin {
    with_dimensions(id, model, image, Some([size; 2]), patch, extra)
}

fn with_dimensions(id: u32, model: &str, image: &str, dims: Option<[f32; 2]>, patch: bool, extra: &[u8]) -> Plugin {
    with_optional_icon(id, model, Some(image), dims, patch, extra)
}

fn with_optional_icon(
    id: u32,
    model: &str,
    image: Option<&str>,
    dims: Option<[f32; 2]>,
    patch: bool,
    extra: &[u8],
) -> Plugin {
    let record = |sig: &[u8; 4], id: u32, payload: Vec<u8>| {
        [
            sig.as_slice(),
            &(payload.len() as u32).to_le_bytes(),
            &[0; 4],
            &id.to_le_bytes(),
            &[0; 4],
            &payload,
        ]
        .concat()
    };
    let mut data = field(
        b"HEDR",
        &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 0x800u32.to_le_bytes()].concat(),
    );
    if patch {
        data.extend(field(b"MAST", b"Canopy.esm\0"));
        data.extend(field(b"DATA", &[0; 8]));
    }
    let mut raw = record(b"TES4", 0, data);
    let mut fields = field(b"MODL", format!("{model}\0").as_bytes());
    if let Some(img) = image {
        fields.extend(field(b"ICON", format!("{img}\0").as_bytes()));
    }
    if let Some([w, h]) = dims {
        fields.extend(field(b"BNAM", &[w.to_le_bytes(), h.to_le_bytes()].concat()));
    }
    fields.extend_from_slice(extra);
    let tree = record(b"TREE", id, fields);
    raw.extend(b"GRUP");
    raw.extend((tree.len() as u32 + 20).to_le_bytes());
    raw.extend(b"TREE");
    raw.extend([0; 8]);
    raw.extend(tree);
    Plugin::parse(&raw, if patch { "Patch.esp" } else { "Canopy.esm" }.into()).unwrap()
}

fn load(data: &GameData, schema: &Schema, id: u32, name: &str, icon: &str, size: f32) -> Option<TreeGeometry> {
    load_override(data, schema, id, name, icon, size, &[])
}

fn load_override(
    data: &GameData,
    schema: &Schema,
    id: u32,
    name: &str,
    icon: &str,
    size: f32,
    extra: &[u8],
) -> Option<TreeGeometry> {
    // A distinct, missing model in the master catches accidental first-wins resolution.
    let plugins = [
        plugin(id, "unavailable.spt", icon, 123., false),
        with_fields(id, name, icon, size, true, extra),
    ];
    let lo = LoadOrder::new(&plugins).unwrap();
    let tree = TreeGeometry::load_with_game(&lo, schema, id, data, true)?;
    assert!(tree.tes4);
    assert_eq!(tree.record.size, (size > 0.).then_some(size));
    assert_eq!(tree.record.model, fnv_world::placed::archive_path(name).unwrap());
    Some(tree)
}

fn uv(mesh: &Mesh, attr: bevy::mesh::MeshVertexAttribute) -> &[[f32; 2]] {
    let Some(VertexAttributeValues::Float32x2(values)) = mesh.attribute(attr) else {
        panic!("missing UV stream")
    };
    values
}
fn positions(mesh: &Mesh) -> &[[f32; 3]] {
    let Some(VertexAttributeValues::Float32x3(values)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION) else {
        panic!("missing positions")
    };
    values
}

fn stream<const N: usize>(values: &[[f32; N]]) -> Vec<u32> {
    values
        .iter()
        .flatten()
        .map(|v| {
            assert!(v.is_finite());
            v.to_bits()
        })
        .collect()
}

fn bounds_bits(a: Aabb) -> [u32; 6] {
    let [x, y, z] = a.center.to_array();
    let [w, h, d] = a.half_extents.to_array();
    [x, y, z, w, h, d].map(f32::to_bits)
}

fn corners(cards: &CardMesh, transform: Transform) -> Vec<[f32; 3]> {
    // Static camera right and up, zero wind, as in the vertex shader.
    let scale = transform.to_matrix().x_axis.truncate().length();
    positions(&cards.mesh)
        .iter()
        .zip(uv(&cards.mesh, Mesh::ATTRIBUTE_UV_1))
        .map(|(&position, &[x, y])| {
            (transform.transform_point(Vec3::from(position)) + Vec3::new(x, 0., y) * scale).to_array()
        })
        .collect()
}

type StripCapture = (Vec<u32>, Vec<u32>, Vec<u32>, [u32; 6]);

#[derive(PartialEq)]
struct Capture {
    positions: Vec<u32>,
    coordinates: Vec<u32>,
    offsets: Vec<u32>,
    world: Vec<u32>,
    bounds: [u32; 6],
    texture: String,
    pixels: Vec<u8>,
    strip: Option<StripCapture>,
}

fn capture(tree: &TreeGeometry, data: &GameData, trim: bool) -> Capture {
    let mut images = Assets::default();
    let mut cache = TextureCache::default();
    let draw = tree.foliage(data, &mut cache, &mut images, None, trim).unwrap();
    let cards = draw.cards.unwrap();
    let texture = tree.record.leaf_texture.as_deref().unwrap();
    let path = nvf_assets::texture::resolved_path(texture, |p| data.vfs.exists(p));
    assert_eq!(
        Some(cards.image.clone()),
        cache.get(texture, true, data, &mut images, None)
    );
    let pixels = images.get(&cards.image).unwrap().data.clone().unwrap();
    assert!(!pixels.is_empty());
    let transform = tree_transform(
        Mat4::from_scale_rotation_translation(Vec3::splat(1.75), Quat::from_rotation_z(0.63), Vec3::new(21., -13., 8.)),
        tree.scale,
    );
    let points = corners(&cards, transform);
    assert!(!points.is_empty());
    let mut world = World::new();
    let parent = world.spawn_empty().id();
    let mut meshes = Assets::<Mesh>::default();
    let mut materials = Assets::<StandardMaterial>::default();
    let strip = draw.fronds.map(|part| {
        assert_eq!(part.material.base_color_texture, Some(cards.image.clone()));
        assert_eq!(part.material.alpha_mode, AlphaMode::Mask(TES4_FROND_ALPHA_CUTOFF));
        assert!(part.material.double_sided && part.material.cull_mode.is_none());
        if tree.strips.wind_weights.len() == tree.strips.positions.len() {
            assert_eq!(uv(&part.mesh, Mesh::ATTRIBUTE_UV_1).len(), tree.strips.wind_weights.len());
        } else {
            assert!(part.mesh.attribute(Mesh::ATTRIBUTE_UV_1).is_none());
        }
        let mesh = meshes.add(part.mesh);
        let mat = materials.add(part.material);
        spawn_rigid_tree_part(
            &mut world.commands(),
            parent,
            mesh.clone(),
            mat.clone(),
            transform,
            part.bounds,
            (),
        );
        world.flush();
        let (m, material, placement, bounds) = world
            .query::<(&Mesh3d, &MeshMaterial3d<StandardMaterial>, &Transform, &Aabb)>()
            .single(&world)
            .unwrap();
        assert_eq!(m.0, mesh);
        assert_eq!(material.0, mat);
        assert_eq!(*placement, transform);
        let submitted = meshes.get(&m.0).unwrap();
        let Some(Indices::U32(indices)) = submitted.indices() else {
            panic!("strip indices")
        };
        let (_, export) = fnv_spt::generate::generate_tes4_with_fronds(&tree.recipe);
        assert!(positions(submitted) == export.positions);
        assert!(uv(submitted, Mesh::ATTRIBUTE_UV_0) == export.uvs);
        assert_eq!(indices, &export.indices);
        (
            stream(positions(submitted)),
            stream(uv(submitted, Mesh::ATTRIBUTE_UV_0)),
            indices.clone(),
            bounds_bits(*bounds),
        )
    });
    assert_eq!(
        world.query::<&Mesh3d>().iter(&world).count(),
        usize::from(!tree.strips.indices.is_empty())
    );
    Capture {
        positions: stream(positions(&cards.mesh)),
        coordinates: stream(uv(&cards.mesh, Mesh::ATTRIBUTE_UV_0)),
        offsets: stream(uv(&cards.mesh, Mesh::ATTRIBUTE_UV_1)),
        world: stream(&points),
        bounds: bounds_bits(cards.bounds),
        texture: path,
        pixels,
        strip,
    }
}

#[test]
fn cold_winning_tree_mesh_aliases_and_overrides() {
    let Some(dir) = data_dir() else { return };
    let schema = Schema::load_dir(schemas().join("oblivion")).unwrap();
    for (model, icon, has_strips) in [
        ("treeginkgo", "treeginkgoleaves.dds", false),
        ("shrubboxwood", "shrubboxwoodleaves.dds", false),
    ] {
        let mut files = archive(&dir);
        let bytes = files.read(&format!("trees\\{model}.spt")).unwrap().unwrap();
        let loose = Loose::new();
        for name in ALIASES {
            fs::write(loose.0.join("trees").join(name), &bytes).unwrap();
        }
        fs::write(loose.0.join("trees/invalid.spt"), b"bad").unwrap();
        files.add_loose_root(&loose.0);
        let data = assets(files);
        let build = |id, name, size| load(&data, &schema, id, name, icon, size);
        let base = build(0x9120, ALIASES[0], 2500.).unwrap();
        assert_eq!(!base.strips.indices.is_empty(), has_strips);
        let expected = capture(&base, &data, true);
        let whole = capture(&base, &data, false);
        assert!(expected.offsets != whole.offsets);
        for (i, name) in ALIASES.into_iter().enumerate().skip(1) {
            let tree = build(0x9120 + i as u32, name, 2500.).unwrap();
            assert!(data.read(&tree.record.model).unwrap() == bytes);
            assert!(capture(&tree, &data, true) == expected, "cold trimmed alias {name}");
            assert!(capture(&tree, &data, false) == whole, "cold whole alias {name}");
        }
        let small = build(0x9120, ALIASES[0], 1250.).unwrap();
        assert_eq!(small.scale, base.scale);
        assert!(capture(&small, &data, true) == expected);
        let mut cache = TextureCache::default();
        let mut images = Assets::default();
        let cards = base
            .foliage(&data, &mut cache, &mut images, None, true)
            .unwrap()
            .cards
            .unwrap();
        let a = corners(&cards, tree_transform(Mat4::IDENTITY, base.scale));
        let b = corners(&cards, tree_transform(Mat4::from_scale(Vec3::splat(2.)), base.scale));
        assert!(a.iter().zip(b).all(|(p, q)| p.map(|x| x * 2.) == q));
        let empty = LoadOrder::new(&[]).unwrap();
        assert!(TreeGeometry::load_with_game(&empty, &schema, 0x9120, &data, true).is_none());
        assert!(build(0x9120, "missing.spt", 2500.).is_none());
        assert!(build(0x9120, "invalid.spt", 2500.).is_none());
        assert_eq!(build(0x9120, ALIASES[0], 0.).unwrap().scale, base.scale);
        let no_image = load(&data, &schema, 0x9120, ALIASES[0], "absent.dds", 2500.).unwrap();
        assert!(no_image
            .foliage(&data, &mut TextureCache::default(), &mut Assets::default(), None, true)
            .is_none());
    }
}

fn controlled_tree(data: &GameData, schema: &Schema, master: &[u8], winning: &[u8]) -> TreeGeometry {
    let model = "treeginkgo.spt";
    let leaf = "treeginkgoleaves.dds";
    let plugins = [
        with_fields(0x9130, model, leaf, 2200., false, master),
        with_fields(0x9130, model, leaf, 2200., true, winning),
    ];
    let lo = LoadOrder::new(&plugins).unwrap();
    TreeGeometry::load_with_game(&lo, schema, 0x9130, data, true).unwrap()
}

fn controls(curvature: f32, min: f32, max: f32, radius: i32) -> Vec<u8> {
    let mut bytes = [curvature, min, max, 0.35, 0.65]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    bytes.extend(radius.to_le_bytes());
    bytes.extend(0.8f32.to_le_bytes());
    bytes.extend(1.2f32.to_le_bytes());
    field(b"CNAM", &bytes)
}

// Independently authored normalized stem. Only the parser's required fields.
fn stem(size: Option<f32>, spread: f32) -> Vec<u8> {
    fn text(bytes: &mut Vec<u8>, tag: u32, s: &str) {
        bytes.extend(tag.to_le_bytes());
        bytes.extend((s.len() as u32).to_le_bytes());
        bytes.extend(s.as_bytes());
    }
    let mut bytes = Vec::new();
    text(&mut bytes, 1000, "__IdvSpt_02_");
    if let Some(base) = size {
        bytes.extend(2006u32.to_le_bytes());
        bytes.extend(base.to_le_bytes());
        bytes.extend(2007u32.to_le_bytes());
        bytes.extend(spread.to_le_bytes());
    }
    for _ in 0..2 {
        bytes.extend(1016u32.to_le_bytes());
        for (tag, v) in (6000..).zip([0., 0., 0., 0., 0.5, 0.02, 1., -90.]) {
            text(&mut bytes, tag, &format!("BezierSpline {v} {v} 0 {{ 1 0 1 1 0 0 }}"));
        }
        for (tag, v) in (6008u32..).zip([8, 10, 0, 1f32.to_bits(), 0, 0, 0]) {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend(1017u32.to_le_bytes());
    }
    bytes
}

fn load_stem(size: Option<f32>, spread: f32, seed: u32, dims: Option<[f32; 2]>, dim: f32) -> Option<TreeGeometry> {
    let loose = Loose::new();
    fs::write(loose.0.join("trees").join(ALIASES[0]), stem(size, spread)).unwrap();
    let files = fnv_vfs::Vfs::open(&loose.0, &[]).unwrap();
    let data = assets(files);
    let schema = Schema::load_dir(schemas().join("oblivion")).unwrap();
    let mut fields = field(b"SNAM", &seed.to_le_bytes());
    let cnam = [0., 0., 0., dim, 0.4, 0., 0., 0.]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    fields.extend(field(b"CNAM", &cnam));
    let plugins = [
        plugin(0x9600, "missing.spt", "", 79., false),
        with_dimensions(0x9600, ALIASES[0], "", dims, true, &fields),
    ];
    TreeGeometry::load_with_game(&LoadOrder::new(&plugins).unwrap(), &schema, 0x9600, &data, true)
}

#[test]
fn tree_size_follows_recipe_independently_of_billboard() {
    let dims = Some([580., 315.]);
    let a = load_stem(Some(27.), 0., 41, dims, 0.).unwrap();
    let b = load_stem(Some(33.), 0., 41, dims, 0.).unwrap();
    assert_eq!([a.scale, b.scale], [270., 330.]);
    assert!(a.wood == b.wood);
    let tip = |t: &TreeGeometry| {
        tree_transform(Mat4::IDENTITY, t.scale)
            .transform_point(Vec3::Z * t.wood.top())
            .z
    };
    assert!((tip(&b) - tip(&a) - 30.).abs() < 0.001);
    assert_eq!(load_stem(Some(27.), 0., 41, None, 0.).unwrap().scale, a.scale);
    for bad in [None, Some(f32::NAN), Some(-3.), Some(f32::MAX)] {
        let fallback = load_stem(bad, 0., 41, dims, 0.).unwrap();
        assert_eq!(fallback.scale, 580. / fallback.wood.width().max(fallback.wood.top()));
    }
    assert!(load_stem(None, 0., 41, None, 0.).is_none());
}

#[test]
fn tree_size_delta_survives_fixed_variation_and_winning_seed() {
    let tip = |t: &TreeGeometry| {
        tree_transform(Mat4::IDENTITY, t.scale)
            .transform_point(Vec3::Z * t.wood.top())
            .z
    };
    for seed in [41, 42] {
        let sample = |base| load_stem(Some(base), 6., seed, Some([120.; 2]), 0.).unwrap();
        let a = sample(27.);
        let b = sample(33.);
        assert_eq!(a.recipe.seed, seed);
        assert_eq!(a.scale, sample(27.).scale);
        assert!((b.scale - a.scale - 60.).abs() < 0.001);
        assert!((tip(&b) - tip(&a) - 30.).abs() < 0.01, "tip_a={} tip_b={}", tip(&a), tip(&b));
    }
}

#[test]
fn tree_bark_dimming_darkens_lower_wood() {
    let tree = |d| load_stem(Some(27.), 0., 41, Some([120.; 2]), d).unwrap();
    let light = |t: &TreeGeometry, z| t.branch_brightness(t.record.branch_dimming.unwrap(), z);
    let (a, b, c) = (tree(0.), tree(0.5), tree(1.));
    assert!(light(&a, 0.) > light(&b, 0.) && light(&b, 0.) > light(&c, 0.));
    assert_eq!(light(&a, a.wood.top()), light(&c, c.wood.top()));
    assert_eq!(a.record.leaf_dimming, c.record.leaf_dimming);
    assert_eq!(a.branch_brightness(f32::NAN, 0.), 1.);
}

#[test]
fn tree_billboard_uses_winning_height_on_both_axes() {
    let schema = Schema::load_dir(schemas().join("oblivion")).unwrap();
    for dims in [[325., 180.], [96., 180.], [180., 325.]] {
        let plugins = [
            plugin(0x9600, "missing.spt", "", 79., false),
            with_dimensions(0x9600, "sample.spt", "", Some(dims), true, &[]),
        ];
        let lo = LoadOrder::new(&plugins).unwrap();
        let (raw, _) = fnv_world::placed::tree_billboard(&lo, &schema, 0x9600).unwrap();
        assert_eq!(raw, dims);
        let (size, _) = tree_billboard(&lo, &schema, 0x9600).unwrap();
        assert_eq!(size, [dims[1]; 2]);
    }
    for dims in [None, Some([82., 0.]), Some([82., -1.])] {
        let plugins = [with_dimensions(0x9600, "sample.spt", "", dims, false, &[])];
        let lo = LoadOrder::new(&plugins).unwrap();
        assert!(tree_billboard(&lo, &schema, 0x9600).is_none());
    }
}

#[test]
fn winning_tree_seed_reaches_generation() {
    let Some(dir) = data_dir() else { return };
    let data = assets(archive(&dir));
    let schema = Schema::load_dir(schemas().join("oblivion")).unwrap();
    let pin = field(b"SNAM", &37429u32.to_le_bytes());
    let other = field(b"SNAM", &61591u32.to_le_bytes());
    let a = controlled_tree(&data, &schema, &other, &pin);
    let b = controlled_tree(&data, &schema, &pin, &other);
    assert_eq!(a.recipe.seed, 37429);
    assert_eq!(b.recipe.seed, 61591);
    let choices = [37429u32, 61591, 0, u32::MAX, 61591];
    let list = field(
        b"SNAM",
        &choices.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>(),
    );
    let first = controlled_tree(&data, &schema, &other, &list);
    let second = controlled_tree(&data, &schema, &pin, &list);
    assert_eq!(first.record.seeds, choices);
    assert!(choices.contains(&first.recipe.seed));
    assert_eq!(first.recipe.seed, second.recipe.seed);
    assert!(first.wood == second.wood);
    let zero = field(b"SNAM", &0u32.to_le_bytes());
    assert_eq!(controlled_tree(&data, &schema, &pin, &zero).recipe.seed, 0);
    assert!(a.wood.positions != b.wood.positions);
    let original = controlled_tree(&data, &schema, &pin, &[]);
    assert_eq!(
        original.recipe.seed,
        fnv_spt::Tree::parse(&data.read(&original.record.model).unwrap())
            .unwrap()
            .seed
    );
}

#[test]
fn winning_tree_fields_decode_without_installed_assets() {
    let schema = Schema::load_dir(schemas().join("oblivion")).unwrap();
    let master = controls(2., 10., 40., 75);
    let mut extra = controls(0., 0., 70., 0);
    extra.extend(field(
        b"SNAM",
        &[0u32, 31, u32::MAX, 31]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>(),
    ));
    let plugins = [
        with_fields(0x9130, "master.spt", "old.dds", 220., false, &master),
        with_fields(0x9130, "sample.spt", "new.dds", 310., true, &extra),
    ];
    let lo = LoadOrder::new(&plugins).unwrap();
    let rec = fnv_world::placed::tree_record(&lo, &schema, 0x9130).unwrap();
    assert_eq!(rec.seeds, [0, 31, u32::MAX, 31]);
    assert_eq!(rec.leaf_curvature, Some(0.));
    assert_eq!(rec.min_leaf_angle, Some(0.));
    assert_eq!(rec.max_leaf_angle, Some(70.));
    assert_eq!(rec.shadow_radius, Some(0));
    assert_eq!(rec.size, Some(310.));
    let (size, _) = fnv_world::placed::tree_billboard(&lo, &schema, 0x9130).unwrap();
    assert_eq!(size, [310., 310.]);
}

#[test]
fn winning_curvature_and_canopy_radius_reach_material_inputs() {
    let Some(dir) = data_dir() else { return };
    let data = assets(archive(&dir));
    let schema = Schema::load_dir(schemas().join("oblivion")).unwrap();
    let original = controls(0.3, 4., 20., 123);
    let build = |winning: &[u8]| controlled_tree(&data, &schema, &original, winning);
    let tree = build(&controls(1.75, 7., 55., 380));
    assert_eq!(tree.record.min_leaf_angle, Some(7.));
    assert_eq!(tree.record.max_leaf_angle, Some(55.));
    assert_eq!(tree.record.branch_dimming, Some(0.35));
    assert_eq!(tree.record.leaf_dimming, Some(0.65));
    assert_eq!(tree.record.rock_speed, Some(0.8));
    assert_eq!(tree.record.rustle_speed, Some(1.2));
    let shape = tree.leaf_shape();
    assert_eq!(shape.x, 1.75);
    assert!((shape.y * tree.scale - 380.).abs() < 0.001);
    assert_eq!(build(&controls(0., 0., 0., 0)).leaf_shape(), Vec2::ZERO);
    assert_eq!(build(&controls(-1., 0., 0., -1)).leaf_shape(), Vec2::splat(-1.));
    assert_eq!(build(&[]).leaf_shape(), Vec2::splat(-1.));
    assert_eq!(build(&field(b"CNAM", &[0; 3])).leaf_shape(), Vec2::splat(-1.));
}

#[test]
fn winning_leaf_angles_rotate_corners_around_attachment() {
    let Some(dir) = data_dir() else { return };
    let data = assets(archive(&dir));
    let schema = Schema::load_dir(schemas().join("oblivion")).unwrap();
    let straight = controls(0., 0., 0., 0);
    let turned = controls(0., 90., 90., 0);
    let a = controlled_tree(&data, &schema, &turned, &straight);
    let b = controlled_tree(&data, &schema, &straight, &turned);
    let card = |tree: &TreeGeometry| {
        tree.foliage(&data, &mut TextureCache::default(), &mut Assets::default(), None, true)
            .unwrap()
            .cards
            .unwrap()
    };
    let (a_cards, b_cards) = (card(&a), card(&b));
    assert!(!positions(&a_cards.mesh).is_empty());
    assert!(positions(&a_cards.mesh) == positions(&b_cards.mesh));
    assert!(uv(&a_cards.mesh, Mesh::ATTRIBUTE_UV_0) == uv(&b_cards.mesh, Mesh::ATTRIBUTE_UV_0));
    let offsets = |c: &CardMesh| uv(&c.mesh, Mesh::ATTRIBUTE_UV_1).to_vec();

    // Fixed 90 deg winning override rotates every corner (x, y) -> (-y, x) around attachment.
    for ([x, y], [u, v]) in offsets(&a_cards).into_iter().zip(offsets(&b_cards)) {
        assert!((x - v).abs() < 1e-4 && (y + u).abs() < 1e-4, "90 deg mismatch: ({x},{y}) vs ({u},{v})");
    }

    // Variable winning range [15 deg, 65 deg] rotates deterministically inside the bounds.
    let varied = controlled_tree(&data, &schema, &turned, &controls(0., 15., 65., 0));
    let varied_cards = card(&varied);
    let varied_offsets = offsets(&varied_cards);
    assert_eq!(varied_offsets, offsets(&card(&varied)));
    let mut angles = Vec::new();
    for (&[x, y], &[u, v]) in offsets(&a_cards).iter().zip(&varied_offsets) {
        if x.hypot(y) > 1e-6 {
            let angle = (x * v - y * u).atan2(x * u + y * v).to_degrees();
            assert!((14.999..=65.001).contains(&angle), "angle {angle} outside [15, 65]");
            angles.push(angle);
        }
    }
    assert!(angles.windows(2).any(|pair| (pair[0] - pair[1]).abs() > 1.0));

    // Invalid (min > max, negative) or absent CNAM angle fields fall back to 0 deg.
    for fields in [controls(1., 65., 15., 22), controls(1., -10., 15., 22), Vec::new()] {
        let invalid = controlled_tree(&data, &schema, &turned, &fields);
        assert_eq!(offsets(&a_cards), offsets(&card(&invalid)));
    }

    // Horizontal UV mirroring (~50%) preserves CCW screen-space winding on every card.
    let uvs = uv(&varied_cards.mesh, Mesh::ATTRIBUTE_UV_0);
    let mut mirrored = 0usize;
    let mut unmirrored = 0usize;
    for (q_off, q_uv) in varied_offsets.as_chunks::<4>().0.iter().zip(uvs.as_chunks::<4>().0) {
        let ex = q_off[1][0] - q_off[0][0];
        let ey = q_off[1][1] - q_off[0][1];
        let fx = q_off[3][0] - q_off[0][0];
        let fy = q_off[3][1] - q_off[0][1];
        assert!(ex * fy - ey * fx > 0.0, "card winding must stay CCW");
        if q_uv[1][0] < q_uv[0][0] {
            mirrored += 1;
        } else {
            unmirrored += 1;
        }
    }
    assert!(mirrored > 0 && unmirrored > 0, "expected both mirrored ({mirrored}) and unmirrored ({unmirrored}) cards");

    // Differential test for tag 4002 color_variance across distinct cards (0.0 vs 0.25).
    let mut zero_var = controlled_tree(&data, &schema, &straight, &straight);
    for m in &mut zero_var.recipe.leaf_maps {
        m.color = [1.0; 3];
        m.color_variance = 0.0;
    }
    let mut high_var = zero_var.clone_for_color_test(0.25);
    let colors_of = |t: &TreeGeometry| {
        let c = card(t);
        let Some(VertexAttributeValues::Float32x4(v)) = c.mesh.attribute(Mesh::ATTRIBUTE_COLOR) else {
            panic!("missing leaf vertex colors");
        };
        v.clone()
    };
    let c0 = colors_of(&zero_var);
    let c25 = colors_of(&high_var);
    // With color_variance == 0 and white base color, every card has neutral R == G == B.
    assert!(c0.iter().all(|c| (c[0] - c[1]).abs() < 1e-5 && (c[1] - c[2]).abs() < 1e-5));
    // With color_variance == 0.25, distinct cards receive different brightness/warmth shifts.
    assert!(c25.chunks_exact(4).zip(c0.chunks_exact(4)).any(|(a, b)| (a[0][0] - b[0][0]).abs() > 0.02));
    assert!(c25.chunks_exact(4).any(|q| (q[0][0] - q[0][2]).abs() > 1e-3));
    high_var.recipe.levels[0].curves[2] = fnv_spt::Curve::constant(0.0);
    assert_eq!(high_var.trunk_flexibility(), 0.0, "explicit 0.0 flexibility must be preserved");
}

trait TreeTestClone {
    fn clone_for_color_test(&self, color_var: f32) -> TreeGeometry;
}

impl TreeTestClone for TreeGeometry {
    fn clone_for_color_test(&self, color_var: f32) -> TreeGeometry {
        let mut recipe = self.recipe.clone();
        for m in &mut recipe.leaf_maps {
            m.color_variance = color_var;
        }
        TreeGeometry {
            record: self.record.clone(),
            recipe,
            wood: self.wood.clone(),
            strips: self.strips.clone(),
            scale: self.scale,
            tes4: self.tes4,
        }
    }
}

#[test]
fn installed_frond_catalog_matches_generated_strips() {
    let Some(root) = data_dir() else { return };
    let data = assets(archive(&root));
    let schema = Schema::load_dir(schemas().join("oblivion")).unwrap();
    let plugins = [Plugin::open(root.join("Oblivion.esm")).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let mut seen = std::collections::HashSet::new();
    for (&id, defs) in &lo.index {
        if &lo.records[0][defs.last().unwrap().ordinal as usize].header.sig != b"TREE" {
            continue;
        }
        let record = fnv_world::placed::tree_record(&lo, &schema, id).unwrap();
        if !seen.insert(record.model) {
            continue;
        }
        let tree = TreeGeometry::load_with_game(&lo, &schema, id, &data, true).expect("installed TREE");
        assert!(!tree.recipe.fronds.enabled, "{}: vanilla .spt has 13007=0", tree.record.model);
        assert!(tree.strips.indices.is_empty(), "{}: disabled fronds must emit no strips", tree.record.model);
        let mut images = Assets::default();
        let mut cache = TextureCache::default();
        let result = tree.foliage(&data, &mut cache, &mut images, None, true);
        let part = result.as_ref().and_then(|f| f.fronds.as_ref());
        assert!(part.is_none(), "{}: disabled fronds must not emit strips", tree.record.model);
    }
    assert_eq!(seen.len(), 139);
    // Count this archive alone. A normal VFS mount also indexes loose
    // trees from mods or a concurrent isolated capture.
    let empty = Loose::new();
    let archive = "DLCShiveringIsles - Meshes.bsa";
    let si = fnv_vfs::Vfs::open_files(&empty.0, &[(archive.into(), root.join(archive))]).unwrap();
    assert!(si.broken_archives().is_empty());
    let paths = si.paths(|p| p.ends_with(".spt"));
    assert_eq!(paths.len(), 26);
    for path in paths {
        let mut recipe = fnv_spt::Tree::parse(&si.read(&path).unwrap().unwrap()).unwrap();
        recipe.align_tes4_leaf_rows();
        assert!(recipe.fronds.uvs.is_empty());
        let (wood, strips) = generate_tes4_tree_geometry(&recipe);
        assert!(strips.positions.is_empty() && strips.indices.is_empty());
        assert!(build_tes4_frond_mesh(&strips, &wood, None).is_none());
    }
}

/// Self-contained synthetic test (runs without installed game data): exercises enabled
/// blade (`13003=0`) & extruded (`13003=1`) fronds, omitted vs missing-file vs winning
/// override `ICON` (including strip-only models), absent vs explicit-zero `9008`, non-finite
/// UV/overflow sanitization through `TreeGeometry::load_with_game()` + `foliage()`,
/// non-quadratic flexibility `crown_sphere` / AABB bounds, and explicit `0.0` flexibility.
#[test]
fn enabled_synthetic_fronds_wind_lod_icon_and_bounds_controls() {
    fn write_text(bytes: &mut Vec<u8>, tag: u32, s: &str) {
        bytes.extend(tag.to_le_bytes());
        bytes.extend((s.len() as u32).to_le_bytes());
        bytes.extend(s.as_bytes());
    }
    let build_spt = |frond_type: u32, flex: f32, flex_prof: &str, min_vol: Option<f32>, with_leaves: bool, uv_quad: [f32; 8]| -> Vec<u8> {
        let mut b = Vec::new();
        write_text(&mut b, 1000, "__IdvSpt_02_");
        b.extend(2005u32.to_le_bytes());
        b.extend(77u32.to_le_bytes());
        b.extend(2006u32.to_le_bytes());
        b.extend(50.0f32.to_le_bytes());
        if let Some(mv) = min_vol {
            b.extend(9008u32.to_le_bytes());
            b.extend(mv.to_le_bytes());
        }
        b.extend(9012u32.to_le_bytes());
        b.extend(1.0f32.to_le_bytes());
        for (li, (len, rad, ang, freq)) in [
            (0.6f32, 0.03f32, -90.0f32, 12.0f32),
            (0.3, 0.015, 45.0, if with_leaves { 20.0 } else { 0.0 }),
            (0.0, 0.001, 90.0, 0.0),
        ]
        .into_iter()
        .enumerate()
        {
            b.extend(1016u32.to_le_bytes());
            for tag in 6000u32..=6007 {
                let s = match tag {
                    6002 => format!("BezierSpline {} {} 0 {{ 1 0 1 1 0 0 }}", if li == 0 { flex } else { 0.0 }, if li == 0 { flex } else { 0.0 }),
                    6003 => flex_prof.to_string(),
                    6004 => format!("BezierSpline {len} {len} 0 {{ 1 0 1 1 0 0 }}"),
                    6005 => format!("BezierSpline {rad} {rad} 0 {{ 1 0 1 1 0 0 }}"),
                    6006 => "BezierSpline 0 1 0 { 2 0 1 1 0 0.1 1 0 1 0 0.1 }".to_string(),
                    6007 => format!("BezierSpline {ang} {ang} 0 {{ 1 0 1 1 0 0 }}"),
                    _ => "BezierSpline 0 0 0 { 1 0 1 1 0 0 }".to_string(),
                };
                write_text(&mut b, tag, &s);
            }
            for (tag, v) in (6008u32..).zip([6u32, 6, 0.2f32.to_bits(), 1.0f32.to_bits(), freq.to_bits(), 1.0f32.to_bits(), 1.0f32.to_bits()]) {
                b.extend(tag.to_le_bytes());
                b.extend(v.to_le_bytes());
            }
            b.extend(1017u32.to_le_bytes());
        }
        if with_leaves {
            b.extend(1007u32.to_le_bytes());
            b.extend(4000u32.to_le_bytes());
            b.push(0);
            b.extend(4001u32.to_le_bytes());
            for c in [1.0f32; 3] { b.extend(c.to_le_bytes()); }
            b.extend(4002u32.to_le_bytes());
            b.extend(0.2f32.to_le_bytes());
            b.extend(4004u32.to_le_bytes());
            for v in [0.5f32, 0.5, 0.0] { b.extend(v.to_le_bytes()); }
            b.extend(4005u32.to_le_bytes());
            for v in [0.2f32, 0.1, 0.0] { b.extend(v.to_le_bytes()); }
            b.extend(1008u32.to_le_bytes());
        }
        b.extend(10000u32.to_le_bytes());
        for tag in [10002u32, 10003u32] {
            b.extend(tag.to_le_bytes());
            b.extend(1u32.to_le_bytes());
            for v in uv_quad { b.extend(v.to_le_bytes()); }
        }
        b.extend(10001u32.to_le_bytes());
        b.extend(13000u32.to_le_bytes());
        for (tag, v) in [(13002u32, 2u32), (13003, frond_type), (13004, 2), (13006, 4)] {
            b.extend(tag.to_le_bytes());
            b.extend(v.to_le_bytes());
        }
        b.extend(13007u32.to_le_bytes());
        b.push(1);
        b.extend(14000u32.to_le_bytes());
        write_text(&mut b, 14002, "synthfrond.dds");
        b.extend(14003u32.to_le_bytes());
        b.extend(0.4f32.to_le_bytes());
        b.extend(14004u32.to_le_bytes());
        b.extend(0.8f32.to_le_bytes());
        b.extend(14001u32.to_le_bytes());
        b.extend(13001u32.to_le_bytes());
        b
    };

    let lin_prof = "BezierSpline 0 1 0 { 2 0 0 1 1 0.1 1 1 1 1 0.1 }";
    let steep_prof = "BezierSpline 0 2 0 { 1 0 1 1 0 0 }"; // non-quadratic 2.0 everywhere (`R2-16`)

    let unit_uv = [1.0f32, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0];
    let nan_uv = [f32::NAN, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0];
    let extreme_uv = [1.0e20f32, -1.0e20, -1.0e20, 1.0e20, 0.0, 0.0, 1.0, 0.0];

    let loose = Loose::new();
    let dds = synthetic_dxt5_dds();
    assert!(nvf_assets::texture::alpha_map(&dds).is_some(), "synthetic DXT5 must decode AlphaMap for trim=true");
    fs::create_dir_all(loose.0.join("textures/trees/leaves")).unwrap();
    fs::write(loose.0.join("textures/trees/leaves/synthleaf_a.dds"), &dds).unwrap();
    fs::write(loose.0.join("textures/trees/leaves/synthleaf_b.dds"), &dds).unwrap();
    fs::write(loose.0.join("trees/blades.spt"), build_spt(0, 0.5, lin_prof, Some(0.15), true, unit_uv)).unwrap();
    fs::write(loose.0.join("trees/no_lod_min.spt"), build_spt(0, 0.5, lin_prof, None, true, unit_uv)).unwrap();
    fs::write(loose.0.join("trees/zero_lod_min.spt"), build_spt(0, 0.5, lin_prof, Some(0.0), true, unit_uv)).unwrap();
    fs::write(loose.0.join("trees/strip_only.spt"), build_spt(0, 0.5, lin_prof, None, false, unit_uv)).unwrap();
    fs::write(loose.0.join("trees/extrude.spt"), build_spt(1, 0.0, lin_prof, Some(0.15), true, unit_uv)).unwrap();
    fs::write(loose.0.join("trees/steep_wind.spt"), build_spt(0, 0.4, steep_prof, None, true, unit_uv)).unwrap();
    fs::write(loose.0.join("trees/nan_uv.spt"), build_spt(0, 0.5, lin_prof, None, true, nan_uv)).unwrap();
    fs::write(loose.0.join("trees/extreme_uv.spt"), build_spt(0, 0.5, lin_prof, None, true, extreme_uv)).unwrap();

    let files = fnv_vfs::Vfs::open(&loose.0, &[]).unwrap();
    let data = assets(files);
    let schema = Schema::load_dir(schemas().join("oblivion")).unwrap();

    // 1. Omitted ICON subrecord (`R2-17`): card+frond tree -> None; strip-only tree -> Some(empty)!
    let omitted_card_plugins = [with_optional_icon(0x9710, "blades.spt", None, Some([500.0; 2]), false, &[])];
    let omitted_card_lo = LoadOrder::new(&omitted_card_plugins).unwrap();
    let omitted_card = TreeGeometry::load_with_game(&omitted_card_lo, &schema, 0x9710, &data, true).unwrap();
    assert!(omitted_card.record.leaf_texture.is_none());
    assert!(omitted_card.foliage(&data, &mut TextureCache::default(), &mut Assets::default(), None, false).is_none());

    let omitted_strip_plugins = [with_optional_icon(0x9711, "strip_only.spt", None, Some([500.0; 2]), false, &[])];
    let omitted_strip_lo = LoadOrder::new(&omitted_strip_plugins).unwrap();
    let omitted_strip = TreeGeometry::load_with_game(&omitted_strip_lo, &schema, 0x9711, &data, true).unwrap();
    assert!(omitted_strip.wood.leaves.is_empty() && !omitted_strip.strips.indices.is_empty());
    let strip_fol = omitted_strip.foliage(&data, &mut TextureCache::default(), &mut Assets::default(), None, false).unwrap();
    assert!(strip_fol.cards.is_none() && strip_fol.fronds.is_none());

    // 2. Missing-file ICON vs winning master->patch ICON override (`R2-17`):
    // Master supplies missing "absent.dds"; patch overrides with valid "synthleaf_b.dds".
    let missing_file_plugins = [with_optional_icon(0x9712, "blades.spt", Some("absent.dds"), Some([500.0; 2]), false, &[])];
    let missing_file_lo = LoadOrder::new(&missing_file_plugins).unwrap();
    let missing_file = TreeGeometry::load_with_game(&missing_file_lo, &schema, 0x9712, &data, true).unwrap();
    assert!(missing_file.foliage(&data, &mut TextureCache::default(), &mut Assets::default(), None, false).is_none());

    let override_plugins = [
        with_optional_icon(0x9712, "blades.spt", Some("synthleaf_a.dds"), Some([500.0; 2]), false, &[]),
        with_optional_icon(0x9712, "blades.spt", Some("synthleaf_b.dds"), Some([500.0; 2]), true, &[]),
    ];
    let override_lo = LoadOrder::new(&override_plugins).unwrap();
    let overridden = TreeGeometry::load_with_game(&override_lo, &schema, 0x9712, &data, true).unwrap();
    assert_eq!(overridden.record.leaf_texture.as_deref(), Some("textures\\trees\\leaves\\synthleaf_b.dds"));
    let mut cache = TextureCache::default();
    let mut images = Assets::default();
    let h_a = cache.get("textures\\trees\\leaves\\synthleaf_a.dds", true, &data, &mut images, None).unwrap();
    let h_b = cache.get("textures\\trees\\leaves\\synthleaf_b.dds", true, &data, &mut images, None).unwrap();
    let ov_fol = overridden.foliage(&data, &mut cache, &mut images, None, false).unwrap();
    assert_ne!(ov_fol.cards.as_ref().unwrap().image, h_a, "winning patch ICON must replace master texture");
    assert_eq!(ov_fol.cards.as_ref().unwrap().image, h_b, "cards must bind winning patch ICON handle");
    assert_eq!(
        ov_fol.fronds.as_ref().unwrap().material.base_color_texture.as_ref(),
        Some(&h_b),
        "fronds must bind winning patch ICON handle",
    );

    // 3. Absent 9008 vs explicit 9008 = 0.0 (`R2-14`):
    let absent_lod = load(&data, &schema, 0x9713, "no_lod_min.spt", "synthleaf_a.dds", 500.0).unwrap();
    assert!(absent_lod.recipe.lod_min_volume.is_none());
    assert!(absent_lod.bark_lod1().is_none(), "omitted 9008 must NOT invent trunk-only LOD");

    let explicit_zero_lod = load(&data, &schema, 0x9714, "zero_lod_min.spt", "synthleaf_a.dds", 500.0).unwrap();
    assert_eq!(explicit_zero_lod.recipe.lod_min_volume, Some(0.0));
    let (z_lod1, _) = explicit_zero_lod.bark_lod1().expect("explicit 9008 = 0.0 retains trunk-only LOD 1");
    assert!(z_lod1.indices.len() < explicit_zero_lod.wood.indices.len());

    // 4. Authored 9008 = 0.15, UV_1 wind weights, leaf color.a wind weights, and 1.25× reach:
    let supplied = load(&data, &schema, 0x9700, "blades.spt", "synthleaf_a.dds", 500.0).unwrap();
    assert!((supplied.trunk_flexibility() - 0.5).abs() < 1e-5);
    let (lod1, _) = supplied.bark_lod1().expect("distinct LOD 1 at 9008=0.15");
    let direct = fnv_spt::tes4::generate_tes4_lod(&supplied.recipe, 0.15, None);
    assert_eq!(lod1.indices.len(), direct.indices.len());
    let bark = supplied.bark_mesh(&supplied.wood);
    assert_eq!(uv(&bark, Mesh::ATTRIBUTE_UV_1).len(), supplied.wood.positions.len());

    let fol = supplied
        .foliage(&data, &mut TextureCache::default(), &mut Assets::default(), None, false)
        .unwrap();
    let fronds = fol.fronds.expect("enabled blades frond mesh");
    let frond_uv1 = uv(&fronds.mesh, Mesh::ATTRIBUTE_UV_1);
    assert_eq!(frond_uv1.len(), supplied.strips.positions.len());
    assert!(frond_uv1.iter().all(|w| w[0] > 0.0));
    let cards = fol.cards.expect("leaf cards");
    let Some(VertexAttributeValues::Float32x4(leaf_colors)) = cards.mesh.attribute(Mesh::ATTRIBUTE_COLOR) else {
        panic!("missing leaf colors");
    };
    assert!(leaf_colors.iter().all(|c| c[3] > 0.0));
    let raw_hypot = 0.1f32.hypot(0.05);
    assert!(cards.reach >= raw_hypot * 1.24, "reach={} raw_hypot={raw_hypot}", cards.reach);

    // 5. Non-quadratic flexibility profile crown_sphere differential wind bound (`R2-16`):
    let steep = load(&data, &schema, 0x9715, "steep_wind.spt", "synthleaf_a.dds", 500.0).unwrap();
    let sfol = steep.foliage(&data, &mut TextureCache::default(), &mut Assets::default(), None, false).unwrap();
    let scards = sfol.cards.unwrap();
    let sphere = steep.crown_sphere(scards.cards.iter().map(|c| c.1), scards.reach);
    let static_far = scards.cards.iter().map(|c| c.1.distance(sphere.truncate())).fold(0.0f32, f32::max);
    assert!(sphere.w > static_far + scards.reach + 0.05, "crown_sphere must include differential wind margin");

    // 6. Malformed NaN AND extreme finite UVs (1e20) through load_with_game() + foliage()
    // with BOTH trim=true (real AlphaMap::kept_part consumer!) AND trim=false (`R2-07`, `R3-04`):
    for (id, file) in [(0x9716u32, "nan_uv.spt"), (0x9717u32, "extreme_uv.spt")] {
        let bad_tree = load(&data, &schema, id, file, "synthleaf_a.dds", 500.0).unwrap();
        assert!(!bad_tree.recipe.fronds.has_valid_uvs(), "{file}: malformed 10003 frond UV must be rejected");
        assert!(bad_tree.strips.indices.is_empty(), "{file}: malformed 10003 must emit no frond strips");
        for trim in [true, false] {
            let fol = bad_tree
                .foliage(&data, &mut TextureCache::default(), &mut Assets::default(), None, trim)
                .unwrap();
            assert!(fol.fronds.is_none());
            let cards = fol.cards.unwrap();
            assert!(!cards.cards.is_empty());
            assert!(uv(&cards.mesh, Mesh::ATTRIBUTE_UV_0).iter().flatten().all(|v| v.is_finite()));
            assert!(positions(&cards.mesh).iter().flatten().all(|v| v.is_finite()));
        }
    }
    // Also prove card_mesh itself guards AlphaMap::kept_part + uv_at even when in-memory
    // recipe.leaf_uvs is mutated to extreme opposite-sign finite values directly:
    let mut mutated_uv = load(&data, &schema, 0x9718, "blades.spt", "synthleaf_a.dds", 500.0).unwrap();
    mutated_uv.recipe.leaf_uvs = vec![extreme_uv];
    for trim in [true, false] {
        let fol = mutated_uv
            .foliage(&data, &mut TextureCache::default(), &mut Assets::default(), None, trim)
            .unwrap();
        let cards = fol.cards.unwrap();
        assert!(!cards.cards.is_empty());
        assert!(uv(&cards.mesh, Mesh::ATTRIBUTE_UV_0).iter().flatten().all(|v| v.is_finite()));
        assert!(positions(&cards.mesh).iter().flatten().all(|v| v.is_finite()));
    }

    // 6b. R4-05 Fallout/TTW multi-tile finite UV preservation (`oblivion_game = false`, `tes4 = false`):
    // Valid multi-tile UVs such as [0..3] x [0..2] MUST be preserved verbatim under BOTH
    // trim=false and trim=true (bounding kept_part independently without clamping UVs to 0..1).
    let multi_tile_uv = [3.0f32, 2.0, 0.0, 2.0, 0.0, 0.0, 3.0, 0.0];
    fs::write(
        loose.0.join("trees/fnv_multi_tile.spt"),
        build_spt(0, 0.5, lin_prof, None, true, multi_tile_uv),
    )
    .unwrap();
    let fnv_files = fnv_vfs::Vfs::open(&loose.0, &[]).unwrap();
    let fnv_data = assets(fnv_files);
    let fnv_plugins = [plugin(0x9719, "fnv_multi_tile.spt", "synthleaf_a.dds", 500.0, false)];
    let fnv_lo = LoadOrder::new(&fnv_plugins).unwrap();
    let fnv_tree = TreeGeometry::load_with_game(&fnv_lo, &schema, 0x9719, &fnv_data, false).unwrap();
    assert!(!fnv_tree.tes4, "Fallout mode must use non-TES4 path");
    assert_eq!(fnv_tree.recipe.leaf_uvs, vec![multi_tile_uv]);
    for trim in [false, true] {
        let fol = fnv_tree
            .foliage(&fnv_data, &mut TextureCache::default(), &mut Assets::default(), None, trim)
            .unwrap();
        let cards = fol.cards.unwrap();
        let uvs = uv(&cards.mesh, Mesh::ATTRIBUTE_UV_0);
        assert!(uvs.len() >= 4);
        assert_eq!(
            &uvs[0..4],
            &[[0.0, 2.0], [3.0, 2.0], [3.0, 0.0], [0.0, 0.0]],
            "Fallout multi-tile UVs must match base corners verbatim (trim={trim})",
        );
    }

    // 7. Extruded frond with explicit flex = 0.0 preserves 0.0 flexibility, frond UV_1 == 0, leaf color.a == 0:
    let rigid = load(&data, &schema, 0x9701, "extrude.spt", "synthleaf_a.dds", 500.0).unwrap();
    assert_eq!(rigid.trunk_flexibility(), 0.0);
    let rfol = rigid
        .foliage(&data, &mut TextureCache::default(), &mut Assets::default(), None, false)
        .unwrap();
    let rfronds = rfol.fronds.expect("enabled extruded frond mesh");
    assert!(uv(&rfronds.mesh, Mesh::ATTRIBUTE_UV_1).iter().all(|w| w[0] == 0.0));
    let rcards = rfol.cards.unwrap();
    let Some(VertexAttributeValues::Float32x4(rcolors)) = rcards.mesh.attribute(Mesh::ATTRIBUTE_COLOR) else {
        panic!("missing rigid leaf colors");
    };
    assert!(rcolors.iter().all(|c| c[3] == 0.0));
}

#[test]
fn synthetic_frond_style_without_atlas_has_no_triangles() {
    let level = |angle: f32| fnv_spt::Level {
        curves: std::array::from_fn(|k| {
            let v = match k {
                4 => 0.45,
                5 => 0.02,
                7 => angle,
                _ => 1.,
            };
            fnv_spt::Curve {
                min: v,
                max: v,
                variance: 0.,
                points: vec![[0., 0., 1., 0., 0.1], [1., 1., 1., 0., 0.1]],
            }
        }),
        segments_along: 4,
        segments_around: 5,
        first: 0.25,
        last: 1.,
        frequency: 18.,
        texture_repeat: [1., 1.],
        ..Default::default()
    };
    let recipe = fnv_spt::Tree {
        bark_texture: String::new(),
        seed: 123,
        levels: vec![level(-90.), level(30.), level(90.)],
        leaf_maps: vec![fnv_spt::LeafMap {
            texture: String::new(),
            pivot: [0.4, 0.6],
            size: [0.13, 0.09],
            is_blossom: false,
            color: [1.0; 3],
            color_variance: 0.0,
        }],
        leaf_uvs: vec![],
        fronds: fnv_spt::FrondInfo {
            enabled: true,
            num_blades: 3,
            frond_type: 1,
            width: 0.4,
            length: 0.6,
            length_segments: 4,
            start_level: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    let (wood, strip) = generate_tes4_tree_geometry(&recipe);
    assert!(!wood.positions.is_empty());
    assert!(strip.positions.is_empty() && strip.indices.is_empty());
    assert!(build_tes4_frond_mesh(&strip, &wood, None).is_none());
}

#[test]
fn fallout_tree_preserves_raw_cards_and_legacy_generator() {
    let Some(root) = std::env::var_os("NVF_FNV_DATA").map(PathBuf::from) else {
        return;
    };
    let plugins = [Plugin::open(root.join("FalloutNV.esm")).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(schemas().join("fnv")).unwrap();
    let data = assets(
        fnv_vfs::Vfs::open(
            &root,
            &[
                "Fallout - Meshes.bsa".into(),
                "Fallout - Textures.bsa".into(),
                "Fallout - Textures2.bsa".into(),
            ],
        )
        .unwrap(),
    );
    let mut checked = 0;
    for (&id, defs) in &lo.index {
        if &lo.records[0][defs.last().unwrap().ordinal as usize].header.sig != b"TREE" {
            continue;
        }
        let Some(tree) = TreeGeometry::load_with_game(&lo, &schema, id, &data, false) else {
            continue;
        };
        assert!(!tree.tes4);
        assert_eq!(tree.trunk_flexibility(), -1.0);
        assert_eq!(tree_billboard(&lo, &schema, id), fnv_world::placed::tree_billboard(&lo, &schema, id));
        assert_eq!(tree.scale, tree.record.size.unwrap() / tree.wood.width().max(tree.wood.top()).max(1e-6));
        assert_eq!(tree.branch_brightness(0.25, 0.), tree.wood.brightness(0.25, 0.));
        assert_eq!(tree.leaf_shape(), Vec2::splat(-1.));
        let original = fnv_spt::Tree::parse(&data.read(&tree.record.model).unwrap()).unwrap();
        assert!(original == tree.recipe);
        let mut legacy = fnv_spt::generate(&original);
        if nvf_assets::authored::physical_pbr() {
            fnv_spt::canopy_normals(&mut legacy.leaves);
        }
        assert!(tree.wood == legacy);
        assert!(tree.strips.indices.is_empty());
        if legacy.leaves.is_empty() {
            continue;
        }
        let Some(parts) = tree.foliage(&data, &mut TextureCache::default(), &mut Assets::default(), None, false) else {
            continue;
        };
        assert!(parts.fronds.is_none());
        let cards = parts.cards.unwrap();
        let offsets = uv(&cards.mesh, Mesh::ATTRIBUTE_UV_1);
        assert_eq!(cards.cards.len(), legacy.leaves.len());
        for (quad, leaf) in offsets.as_chunks::<4>().0.iter().zip(&legacy.leaves) {
            let [w, h] = leaf.size;
            let [x, y] = leaf.pivot;
            assert_eq!(quad[0], [-x * w, -y * h]);
            let right = -x * w + ((1. - x) * w - (-x * w));
            let top = -y * h + ((1. - y) * h - (-y * h));
            assert_eq!(quad[2], [right, top]);
        }
        checked += 1;
    }
    assert!(checked > 0);
}
