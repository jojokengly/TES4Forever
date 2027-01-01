//! Synthetic NIF files (no game data) decoded with the repository schemas.

use fnv_nif::scene::{mesh_data, scene_objects, shape_summary, Decoded};
use fnv_nif::{NifFile, Schema};
use std::path::Path;

fn schema() -> Schema {
    Schema::load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif")).unwrap()
}

#[derive(Default)]
struct W(Vec<u8>);
impl W {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn i32(&mut self, v: i32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn f(&mut self, v: &[f32]) -> &mut Self {
        for x in v {
            self.0.extend_from_slice(&x.to_le_bytes());
        }
        self
    }
    fn sized(&mut self, s: &str) -> &mut Self {
        self.u32(s.len() as u32);
        self.0.extend_from_slice(s.as_bytes());
        self
    }
    fn export(&mut self, s: &str) -> &mut Self {
        self.u8(s.len() as u8 + 1);
        self.0.extend_from_slice(s.as_bytes());
        self.u8(0)
    }
}

const IDENTITY: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];

/// Named-object + scene-object fields for 20.2.0.7 / bs 34.
fn av_object(w: &mut W, name_idx: u32, translation: [f32; 3]) {
    w.u32(name_idx).u32(0).i32(-1); // name, no extra data, no controller
    w.u32(14).f(&translation).f(&IDENTITY).f(&[1.0]); // flags (u32 since bs > 26), transform
    w.u32(0).i32(-1); // no properties, no collision object
}

fn node(child: i32) -> Vec<u8> {
    let mut w = W::default();
    av_object(&mut w, 0, [0.0, 0.0, 0.0]);
    w.u32(1).i32(child).u32(0);
    w.0
}

fn tri_strips(data: i32) -> Vec<u8> {
    let mut w = W::default();
    av_object(&mut w, 1, [1.0, 2.0, 3.0]);
    w.i32(data).i32(-1); // data, no skin
    w.u32(0).i32(-1).u8(0); // material data: none, active -1, needs update false
    w.0
}

fn strips_data() -> Vec<u8> {
    let mut w = W::default();
    w.i32(0).u16(4).u8(0).u8(0).u8(1);
    w.f(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, -2.0]);
    w.u16(1); // bs data flags: one UV set, no tangents
    w.u8(0); // no normals
    w.f(&[0.5, 0.5, 0.0, 1.0]); // bounding sphere
    w.u8(0); // no vertex colours
    w.f(&[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0]); // one UV set
    w.u16(0).i32(-1); // consistency, no additional data
    w.u16(2); // triangles
    w.u16(1).u16(4).u8(1).u16(0).u16(1).u16(2).u16(3); // one strip of four points
    w.0
}

fn build(blocks: &[(&str, Vec<u8>)], strings: &[&str], roots: &[i32]) -> Vec<u8> {
    build_sized(blocks, strings, roots, &[])
}

/// [`build`] with some blocks' entries in the size table replaced: `(block, size)`.
fn build_sized(blocks: &[(&str, Vec<u8>)], strings: &[&str], roots: &[i32], wrong: &[(usize, u32)]) -> Vec<u8> {
    let mut types: Vec<&str> = Vec::new();
    for (t, _) in blocks {
        if !types.contains(t) {
            types.push(t);
        }
    }
    let mut w = W::default();
    w.0.extend_from_slice(b"Gamebryo File Format, Version 20.2.0.7\n");
    w.u32(0x1402_0007).u8(1).u32(11).u32(blocks.len() as u32);
    w.u32(34).export("tester").export("Do Nothing").export(" PE Static Art");
    w.u16(types.len() as u16);
    for t in &types {
        w.sized(t);
    }
    for (t, _) in blocks {
        w.u16(types.iter().position(|x| x == t).unwrap() as u16);
    }
    for (i, (_, b)) in blocks.iter().enumerate() {
        w.u32(wrong.iter().find(|(k, _)| *k == i).map_or(b.len() as u32, |(_, n)| *n));
    }
    w.u32(strings.len() as u32).u32(strings.iter().map(|s| s.len()).max().unwrap_or(0) as u32);
    for s in strings {
        w.sized(s);
    }
    w.u32(0);
    for (_, b) in blocks {
        w.0.extend_from_slice(b);
    }
    w.u32(roots.len() as u32);
    for r in roots {
        w.i32(*r);
    }
    w.0
}

fn sample() -> Vec<u8> {
    build(
        &[("BSFadeNode", node(1)), ("NiTriStrips", tri_strips(2)), ("NiTriStripsData", strips_data())],
        &["Root", "Shape"],
        &[0],
    )
}

#[test]
fn container_round_trip_and_exact_decode() {
    let s = schema();
    let data = sample();
    let f = NifFile::parse(&data, Some(&s)).unwrap();
    assert_eq!(f.header.bs.as_ref().unwrap().author_text(), "tester");
    assert_eq!(f.blocks.len(), 3);
    assert_eq!(f.rewrite(&data), data);
    for i in 0..3 {
        assert!(f.decode_block(&s, &data, i).is_ok(), "block {i}");
        assert_eq!(f.reencode_block(&s, &data, i), Ok(true), "block {i}");
    }
}

#[test]
fn scene_graph_and_geometry() {
    let s = schema();
    let data = sample();
    let f = NifFile::parse(&data, Some(&s)).unwrap();
    let dec = Decoded::new(&f, &data, &s);
    let objs = scene_objects(&f, &dec);
    assert_eq!(objs.len(), 2);
    assert_eq!(objs[0].name.as_deref(), Some("Root"));
    assert_eq!(objs[0].parent, None);
    assert_eq!(objs[1].parent, Some(0));
    assert_eq!(objs[1].transform.translation, [1.0, 2.0, 3.0]);
    let data_block = dec.blocks[2].as_ref().unwrap();
    let sm = shape_summary(2, "NiTriStripsData", data_block);
    assert_eq!((sm.vertices, sm.triangles, sm.uv_sets, sm.has_normals), (4, 2, 1, false));
    assert_eq!(sm.aabb, Some(([0.0, 0.0, -2.0], [1.0, 1.0, 0.0])));
    let mesh = mesh_data(data_block);
    // Strip 0,1,2,3 → (0,1,2) then (1,3,2) with the winding flipped.
    assert_eq!(mesh.triangles, [[0, 1, 2], [1, 3, 2]]);
    assert_eq!(mesh.uv_sets[0][3], [1.0, 1.0]);
}

#[test]
fn unknown_and_short_blocks_are_reported_not_fatal() {
    let s = schema();
    let mut padded = strips_data();
    padded.extend_from_slice(&[0, 0]);
    let data = build(
        &[("BSFadeNode", node(1)), ("NiMadeUpBlock", vec![1, 2, 3]), ("NiTriStripsData", padded)],
        &["Root"],
        &[0],
    );
    let f = NifFile::parse(&data, Some(&s)).unwrap();
    assert_eq!(f.rewrite(&data), data);
    assert!(f.decode_block(&s, &data, 0).is_ok());
    assert_eq!(f.decode_block(&s, &data, 1).unwrap_err().code(), "unknown");
    assert_eq!(f.decode_block(&s, &data, 2).unwrap_err().code(), "short");
}

#[test]
fn truncation_is_an_error() {
    let s = schema();
    let data = sample();
    for cut in [10, 60, data.len() - 5] {
        assert!(NifFile::parse(&data[..cut], Some(&s)).is_err(), "cut at {cut}");
    }
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(300))]
    #[test]
    fn corrupted_files_never_panic(pos in 0usize..400, byte in proptest::prelude::any::<u8>()) {
        let s = schema();
        let mut data = sample();
        let p = pos % data.len();
        data[p] = byte;
        if let Ok(f) = NifFile::parse(&data, Some(&s)) {
            let dec = Decoded::new(&f, &data, &s);
            let _ = scene_objects(&f, &dec);
            for b in dec.blocks.iter().flatten() {
                let _ = mesh_data(b);
            }
        }
    }
}

/// The repository schemas plus a test block with arrays of structures: one that takes no
/// bytes in this version, one of a byte, and rows of a given width.
fn schema_with_arrays() -> Schema {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif");
    let mut docs: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap()))
        .collect();
    docs.push((
        "zz_test.json".into(),
        r#"{"format": "fnv.nif.schema/1",
            "structs": {
              "TestNothing": {"fields": [{"name": "x", "type": "u8", "until": "4.0.0.0"}]},
              "TestByte": {"fields": [{"name": "x", "type": "u8"}]}
            },
            "blocks": {
              "TestEmptyArray": {"fields": [{"name": "n", "type": "u32"}, {"name": "items", "type": "TestNothing", "length": "n"}]},
              "TestByteArray": {"fields": [{"name": "n", "type": "u32"}, {"name": "items", "type": "TestByte", "length": "n"}]},
              "TestRows": {"fields": [{"name": "n", "type": "u32"}, {"name": "rows", "type": "TestByte", "length": "n", "width": "0"}]}
            }}"#
            .into(),
    ));
    Schema::from_strs(docs.iter().map(|(n, t)| (n.as_str(), t.as_str()))).unwrap()
}

/// A broken count of elements that take no bytes (or of empty rows) is refused rather
/// than built from a few bytes; a plausible one still reads.
#[test]
fn huge_counts_of_empty_elements_are_refused() {
    let s = schema_with_arrays();
    let decode = |block: &str, n: u32, tail: &[u8]| {
        let mut b = n.to_le_bytes().to_vec();
        b.extend_from_slice(tail);
        let data = build(&[(block, b)], &[], &[0]);
        let f = NifFile::parse(&data, Some(&s)).unwrap();
        f.decode_block(&s, &data, 0)
    };
    assert!(decode("TestEmptyArray", 100, &[]).is_ok());
    assert!(decode("TestEmptyArray", 1 << 25, &[]).is_err());
    assert!(decode("TestByteArray", 3, &[1, 2, 3]).is_ok());
    assert!(decode("TestByteArray", 1 << 25, &[1, 2, 3]).is_err());
    assert!(decode("TestRows", 5, &[]).is_ok());
    assert!(decode("TestRows", 1 << 25, &[]).is_err());
}

/// Nodes listing each other (or themselves) as children: the loop's closing link is left
/// out, so the parents form a tree.
#[test]
fn parent_loops_are_broken() {
    let s = schema();
    let data = build(&[("BSFadeNode", node(1)), ("BSFadeNode", node(0)), ("BSFadeNode", node(2))], &["Root"], &[0]);
    let f = NifFile::parse(&data, Some(&s)).unwrap();
    let dec = Decoded::new(&f, &data, &s);
    let objs = scene_objects(&f, &dec);
    assert_eq!(objs.iter().map(|o| o.parent).collect::<Vec<_>>(), [None, Some(0), None]);
}

/// A chain of nodes each listing the next, closed into a loop by its last: every link but
/// the closing one is kept. The loop check takes about one step per link (a walk to the
/// root per link took minutes on a long chain).
#[test]
fn deep_chains_link_and_their_loop_is_broken() {
    let s = schema();
    const N: usize = 50_000;
    let blocks: Vec<(&str, Vec<u8>)> = (0..N).map(|k| ("NiNode", node(((k + 1) % N) as i32))).collect();
    let data = build(&blocks, &["Root"], &[0]);
    let f = NifFile::parse(&data, Some(&s)).unwrap();
    let dec = Decoded::new(&f, &data, &s);
    let objs = scene_objects(&f, &dec);
    assert_eq!(objs.len(), N);
    assert_eq!(objs[0].parent, None);
    assert!(objs.iter().skip(1).all(|o| o.parent == Some(o.block - 1)));
    assert_eq!(fnv_nif::scene::geometry_order(&objs).len(), 0);
}

/// NiGeomMorpherController (Active, no interpolators) on block 2, with its NiMorphData.
fn morpher(data: i32) -> Vec<u8> {
    let mut w = W::default();
    w.i32(-1).u16(8).f(&[1.0, 0.0, 0.0, 1.0]).i32(1); // next, flags, frequency, phase, start, stop, target
    w.u16(0).i32(data).u8(0).u32(0); // morpher flags, data, always update, no interpolators
    w.0
}

fn morph_data(num_vertices: u32) -> Vec<u8> {
    let mut w = W::default();
    w.u32(0).u32(num_vertices).u8(1); // no morphs, vertices, relative targets
    w.0
}

/// A morph data block claiming four billion vertices and holding no morphs: the
/// morpher's vertex count is cut to what its morphs hold, so sampling it allocates
/// nothing.
#[test]
fn huge_morph_vertex_counts_are_cut() {
    let s = schema();
    let data = build(
        &[("BSFadeNode", node(1)), ("NiTriStrips", tri_strips(2)), ("NiGeomMorpherController", morpher(3)), ("NiMorphData", morph_data(u32::MAX))],
        &["Root", "Shape"],
        &[0],
    );
    let f = NifFile::parse(&data, Some(&s)).unwrap();
    assert!(f.decode_block(&s, &data, 2).is_ok() && f.decode_block(&s, &data, 3).is_ok());
    let dec = Decoded::new(&f, &data, &s);
    let g = fnv_nif::anim::geom_morphers(&f, &dec);
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].num_vertices, 0);
    let mut out = Vec::new();
    g[0].positions_at(0.5, &mut out);
    assert!(out.is_empty());
}

/// Everything that reads a decoded file, run over it (a broken file must give results,
/// not panics, hangs or huge allocations).
fn read_everything(data: &[u8], s: &Schema) {
    let Ok(f) = NifFile::parse(data, Some(s)) else { return };
    let dec = Decoded::new(&f, data, s);
    let objs = scene_objects(&f, &dec);
    let _ = fnv_nif::scene::geometry_order(&objs);
    for (i, b) in dec.blocks.iter().enumerate() {
        let Ok(b) = b else { continue };
        let m = mesh_data(b);
        let _ = shape_summary(i, &f.blocks[i].type_name, b);
        let _ = fnv_nif::scene::segment_triangles(b, m.triangles.len());
        let _ = fnv_nif::anim::transform_track(&dec, i as i32, &f.blocks[i].type_name);
        let _ = fnv_nif::anim::value_track(&dec, i as i32, &f.blocks[i].type_name);
        let _ = fnv_nif::anim::bool_track(&dec, i as i32);
    }
    for seq in fnv_nif::anim::sequences(&f, &dec) {
        for t in &seq.tracks {
            if let fnv_nif::anim::TrackData::Transform(tr) = &t.data {
                let _ = (tr.translation.sample(0.5), tr.rotation_at(0.5), tr.scale.sample(f32::NAN));
            }
        }
    }
    let mut out = Vec::new();
    for g in fnv_nif::anim::geom_morphers(&f, &dec) {
        assert!(g.num_vertices <= data.len(), "morph vertex count {} from a {}-byte file", g.num_vertices, data.len());
        g.positions_at(0.5, &mut out);
        let _ = g.moves();
    }
}

fn morph_sample() -> Vec<u8> {
    build(
        &[("BSFadeNode", node(1)), ("NiTriStrips", tri_strips(2)), ("NiTriStripsData", strips_data()), ("NiGeomMorpherController", morpher(4)), ("NiMorphData", morph_data(4))],
        &["Root", "Shape"],
        &[0],
    )
}

/// Every truncation of the samples reads without a panic.
#[test]
fn every_truncation_reads() {
    let s = schema();
    for data in [sample(), morph_sample()] {
        for cut in 0..data.len() {
            read_everything(&data[..cut], &s);
        }
    }
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(400))]
    /// Several bytes or whole words overwritten, with the values broken counts and
    /// indices tend to take (0, -1, the sign bit, the largest), then perhaps truncated.
    #[test]
    fn mutated_files_read_without_panics(
        edits in proptest::collection::vec((0usize..1000, 0u8..6, proptest::prelude::any::<u32>()), 1..8),
        cut in proptest::option::of(0usize..1000),
        morphs in proptest::prelude::any::<bool>(),
    ) {
        let s = schema();
        let mut data = if morphs { morph_sample() } else { sample() };
        for (pos, kind, x) in edits {
            let p = pos % data.len();
            let word: u32 = match kind {
                0 => 0,
                1 => u32::MAX,
                2 => 0x8000_0000,
                3 => 0x7FFF_FFFF,
                4 => x,
                _ => {
                    data[p] = x as u8;
                    continue;
                }
            };
            for (k, b) in word.to_le_bytes().into_iter().enumerate() {
                if let Some(d) = data.get_mut(p + k) {
                    *d = b;
                }
            }
        }
        if let Some(c) = cut {
            data.truncate(c % (data.len() + 1));
        }
        read_everything(&data, &s);
    }
}

/// #3198: a file whose block-size table is wrong for one block (its strips data listed
/// 40 bytes short, as a mod's meshes are) is split by decoding its blocks in order when a
/// schema is given: the blocks and the real footer come out, and the file says the table
/// was ignored. Without a schema the table is all there is, and the footer it points at
/// is refused as before. A correct table is used as it is.
#[test]
fn a_wrong_size_table_is_ignored_when_the_blocks_decode() {
    let s = schema();
    let blocks = [("BSFadeNode", node(1)), ("NiTriStrips", tri_strips(2)), ("NiTriStripsData", strips_data())];
    let good = NifFile::parse(&sample(), Some(&s)).unwrap();
    assert!(!good.size_table_ignored);
    let short = blocks[2].1.len() as u32 - 40;
    let data = build_sized(&blocks, &["Root", "Shape"], &[0], &[(2, short)]);
    let f = NifFile::parse(&data, Some(&s)).expect("split by decoding");
    assert!(f.size_table_ignored);
    assert_eq!(f.blocks.len(), 3);
    assert_eq!(f.footer.roots, vec![0]);
    assert_eq!(f.blocks[2].range.len(), blocks[2].1.len());
    for i in 0..3 {
        assert!(f.decode_block(&s, &data, i).is_ok(), "block {i}");
    }
    assert_eq!(f.rewrite(&data), data, "the file is written back as it was");
    // Without a schema only the table can cut it: the footer is read 40 bytes early.
    if let Ok(t) = NifFile::parse(&data, None) {
        assert!(!t.size_table_ignored && t.trailing > 0, "{} trailing", t.trailing);
    }
}

/// #3282: `Lighting30ShaderProperty` inherits `BSShaderPPLightingProperty` with no extra
/// fields (54 bytes at bs_version 34), round-trips byte-for-byte, and satisfies `is_a`
/// checks for both `BSShaderPPLightingProperty` and `BSShaderProperty`.
#[test]
fn lighting30_shader_property_decodes_round_trips_and_inherits_pplt() {
    let s = schema();
    let mut shader = W::default();
    shader.u32(u32::MAX).u32(0).i32(-1); // NiObjectNET: no name, no extra data, no controller
    shader.u16(1); // NiShadeProperty: SHADING_SMOOTH
    shader.u32(29).u32(0x8200_0081).u32(1).f(&[1.0]); // BSShaderProperty: SHADER_LIGHTING30
    shader.u32(3); // BSShaderLightingProperty: WRAP_S_WRAP_T
    shader.i32(4).f(&[0.0]).i32(0).f(&[4.0, 1.0]); // BSShaderPPLightingProperty fields
    assert_eq!(shader.0.len(), 54);
    let mut tex = W::default();
    tex.u32(6);
    for p in ["textures\\a.dds", "textures\\a_n.dds", "", "", "textures\\effects\\shinybright_e.dds", "textures\\a_m.dds"] {
        tex.sized(p);
    }
    let data = build(
        &[
            ("BSFadeNode", node(1)),
            ("NiTriStrips", tri_strips(2)),
            ("NiTriStripsData", strips_data()),
            ("Lighting30ShaderProperty", shader.0),
            ("BSShaderTextureSet", tex.0),
        ],
        &["Root", "Shape"],
        &[0],
    );
    let f = NifFile::parse(&data, Some(&s)).unwrap();
    assert_eq!(f.reencode_block(&s, &data, 3), Ok(true));
    let dec = Decoded::new(&f, &data, &s);
    assert!(dec.is_a(3, "Lighting30ShaderProperty"));
    assert!(dec.is_a(3, "BSShaderPPLightingProperty"));
    assert!(dec.is_a(3, "BSShaderProperty"));
    let blk = dec.get(3).expect("Lighting30ShaderProperty decoded");
    assert_eq!(blk.int("shader_type"), Some(29));
    assert_eq!(blk.int("shader_flags"), Some(0x8200_0081));
    assert_eq!(blk.block_ref("texture_set"), Some(4));
    assert_eq!(blk.float("environment_map_scale"), Some(1.0));
}

#[test]
fn oblivion_10_0_1_0_directional_light_omits_affected_nodes_and_10_1_0_106_interp_ctlr_has_manager_controlled() {
    let s = schema();

    // 10.0.1.0 NiDirectionalLight: no switch_state and no num_affected_nodes/affected_nodes.
    let mut light = W::default();
    light.u32(0); // NiObject.legacy_group
    light.sized("Sun").u32(0).i32(-1); // NiObjectNET
    light.u16(0x10).f(&[0.0, 0.0, 0.0]).f(&IDENTITY).f(&[1.0]).u32(0).i32(-1); // NiAVObject (bs_version == 0)
    light.f(&[1.0]).f(&[0.0, 0.0, 0.0]).f(&[1.0, 1.0, 1.0]).f(&[1.0, 1.0, 1.0]); // NiLight
    let mut f100 = W::default();
    f100.0.extend_from_slice(b"Gamebryo File Format, Version 10.0.1.0\n");
    f100.u32(0x0A00_0100).u32(1); // version, num_blocks (no endian/user_version in 10.0.1.0)
    f100.u16(1).sized("NiDirectionalLight").u16(0).u32(0); // types, block_type_index, num_groups
    f100.0.extend_from_slice(&light.0);
    f100.u32(1).i32(0); // roots
    let parsed_light = NifFile::parse(&f100.0, Some(&s)).expect("parse 10.0.1.0 NiDirectionalLight");
    assert_eq!(parsed_light.reencode_block(&s, &f100.0, 0), Ok(true));

    // 10.1.0.106 NiTransformController: includes 1-byte NiInterpController.manager_controlled.
    let mut ctlr = W::default();
    ctlr.u32(0); // NiObject.legacy_group
    ctlr.i32(-1).u16(0x000C).f(&[1.0, 0.0, 0.0, 1.0]).i32(-1); // NiTimeController
    ctlr.u8(0); // NiInterpController.manager_controlled (10.1.0.104..=10.1.0.108)
    ctlr.i32(-1); // NiSingleInterpController.interpolator
    let mut f106 = W::default();
    f106.0.extend_from_slice(b"Gamebryo File Format, Version 10.1.0.106\n");
    f106.u32(0x0A01_006A).u32(10).u32(1); // version, user_version, num_blocks
    f106.u32(5).export("t").export("p").export("e"); // BSHeader (bs_version == 5)
    f106.u16(1).sized("NiTransformController").u16(0).u32(0); // types, block_type_index, num_groups
    f106.0.extend_from_slice(&ctlr.0);
    f106.u32(1).i32(0); // roots
    let parsed_ctlr = NifFile::parse(&f106.0, Some(&s)).expect("parse 10.1.0.106 NiTransformController");
    assert_eq!(parsed_ctlr.reencode_block(&s, &f106.0, 0), Ok(true));
}

#[test]
fn oblivion_10_0_1_0_bhk_list_shape_reads_legacy_unused_word() {
    let s = schema();
    let mut blk = W::default();
    blk.u32(2).i32(-1).i32(-1); // num_sub_shapes, sub_shapes (no NiObject.legacy_group on bhk*)
    blk.u32(0); // material
    blk.u32(0); // legacy_unused (10.0.1.0 only)
    blk.u32(0).u32(0).u32(0x8000_0000); // child_shape_property
    blk.u32(0).u32(0).u32(0x8000_0000); // child_filter_property
    blk.u32(2).u32(4).u32(4); // num_filters, filters
    let mut f = W::default();
    f.0.extend_from_slice(b"NetImmerse File Format, Version 10.0.1.0\n");
    f.u32(0x0A00_0100).u32(1);
    f.u16(1).sized("bhkListShape").u16(0).u32(0);
    f.0.extend_from_slice(&blk.0);
    f.u32(1).i32(0);
    let parsed = NifFile::parse(&f.0, Some(&s)).expect("parse 10.0.1.0 bhkListShape");
    assert_eq!(parsed.reencode_block(&s, &f.0, 0), Ok(true));
}

#[test]
fn oblivion_10_0_1_0_bhk_rigid_body_t_round_trips_and_rejects_bad_count() {
    let s = schema();
    let build = |layer: u32, num_constraints: u32| {
        let mut rb = W::default();
        rb.i32(-1); // shape
        rb.u32(0); // bhkWorldObject.legacy_unused (10.0.1.0 only)
        rb.u32(layer); // havok_filter (layer at +0x008)
        rb.u32(0).u32(0).u32(0); // property
        rb.u32(0).u32(0x8000_0000); // legacy_pad_1
        rb.u8(1).u8(0).u16(0xFFFF); // collision_response, unused_03, delay
        rb.u32(0); // unused_04
        rb.f(&[0.0, 0.0, 0.0, 0.0]); // translation
        rb.f(&[0.0, 0.0, 0.0, 1.0]); // rotation
        rb.f(&[0.0; 4]); // linear_velocity
        rb.f(&[0.0; 4]); // angular_velocity
        rb.f(&[0.0; 12]); // inertia_tensor
        rb.f(&[0.0; 4]); // center
        rb.f(&[2.0, 0.1, 0.05, 0.3, 0.3]); // mass, linear_damping, angular_damping, friction, restitution
        rb.u8(4).u8(2).u8(0).u8(0); // motion_system, deactivator_type, solver_deactivation, quality_type
        rb.u32(0).u32(0).u32(0); // unused_05 (12 bytes)
        rb.u32(num_constraints);
        rb.u32(0); // body_flags
        assert_eq!(rb.0.len(), 212);

        let mut co = W::default();
        co.i32(-1).u16(1).i32(0); // target, flags, body (10 bytes; no legacy_group)
        assert_eq!(co.0.len(), 10);

        let mut f = W::default();
        f.0.extend_from_slice(b"NetImmerse File Format, Version 10.0.1.0\n");
        f.u32(0x0A00_0100).u32(2);
        f.u16(2).sized("bhkRigidBodyT").sized("bhkCollisionObject");
        f.u16(0).u16(1).u32(0);
        f.0.extend_from_slice(&rb.0);
        f.0.extend_from_slice(&co.0);
        f.u32(1).i32(0);
        f.0
    };

    for (layer, mass) in [(4u32, 2.0f32), (1u32, 2.0f32)] {
        let bytes = build(layer, 0);
        let parsed = NifFile::parse(&bytes, Some(&s)).expect("parse 10.0.1.0 bhkRigidBodyT");
        assert_eq!(parsed.reencode_block(&s, &bytes, 0), Ok(true));
        assert_eq!(parsed.reencode_block(&s, &bytes, 1), Ok(true));
        let decoded = parsed.decode_block(&s, &bytes, 0).expect("decode bhkRigidBodyT");
        assert_eq!(
            decoded.strukt("havok_filter").and_then(|hf| hf.int("layer")),
            Some(i64::from(layer)),
            "10.0.1.0 havok_filter.layer must read +0x008"
        );
        let info = decoded.strukt("rigid_body_info").expect("rigid_body_info");
        assert_eq!(info.float("mass"), Some(mass));
        assert_eq!(info.int("motion_system"), Some(4));
    }

    let bad = build(4, 0x3F70_0204);
    let err = NifFile::parse(&bad, Some(&s)).expect_err("reject implausible constraint count").to_string();
    assert!(err.contains("implausible element count"), "unexpected error: {err}");
}

#[test]
fn oblivion_10_0_1_2_bhk_mopp_and_rigid_body_round_trip_and_reject_bad_count() {
    let s = schema();
    let build = |layer: u32, num_constraints: u32| {
        let mut mopp = W::default();
        mopp.i32(-1); // shape ref
        mopp.u32(0); // bhkMoppBvTreeShape.legacy_unused (<= 10.0.1.2)
        mopp.u32(0).u32(0).u32(0); // unused_01 (12 bytes)
        mopp.u32(20); // hkpMoppCode1001.data_size (16-byte origin+scale + 4 MOPP bytes)
        mopp.f(&[-1.5, -2.5, -3.5]); // origin
        mopp.f(&[128.0]); // scale
        mopp.u8(0x11).u8(0x22).u8(0x33).u8(0x44); // mopp_data

        let mut rb = W::default();
        rb.i32(0); // shape -> block 0 (bhkMoppBvTreeShape)
        rb.u32(0); // bhkWorldObject.legacy_unused (<= 10.0.1.2)
        rb.u32(layer); // havok_filter
        rb.u32(0).u32(0).u32(0); // property
        rb.u32(0).u32(0x8000_0000); // legacy_pad_1
        rb.u8(1).u8(0).u16(0xFFFF); // collision_response, unused_03, delay
        rb.u32(0); // unused_04
        rb.f(&[0.0, 0.0, 0.0, 0.0]); // translation
        rb.f(&[0.0, 0.0, 0.0, 1.0]); // rotation
        rb.f(&[0.0; 4]); // linear_velocity
        rb.f(&[0.0; 4]); // angular_velocity
        rb.f(&[0.0; 12]); // inertia_tensor
        rb.f(&[0.0; 4]); // center
        rb.f(&[0.0, 0.1, 0.05, 0.3, 0.3]); // mass=0 (static), damping, friction, restitution
        rb.u8(7).u8(1).u8(1).u8(1); // motion_system=fixed, deactivator, solver, quality
        rb.u32(0).u32(0).u32(0); // unused_05 (12 bytes)
        rb.u32(num_constraints);
        rb.u32(0); // body_flags
        assert_eq!(rb.0.len(), 212);

        let mut co = W::default();
        co.i32(-1).u16(1).i32(1); // target, flags, body -> block 1
        assert_eq!(co.0.len(), 10);

        let mut f = W::default();
        f.0.extend_from_slice(b"NetImmerse File Format, Version 10.0.1.2\n");
        f.u32(0x0A00_0102).u32(3); // version, num_blocks=3 (no user_version in 10.0.1.2)
        f.u32(3).export("tester").export("e1").export("e2"); // BSHeader (bs_version=3)
        f.u16(3)
            .sized("bhkMoppBvTreeShape")
            .sized("bhkRigidBody")
            .sized("bhkCollisionObject");
        f.u16(0).u16(1).u16(2).u32(0); // block_type_indices, num_groups=0
        f.0.extend_from_slice(&mopp.0);
        f.0.extend_from_slice(&rb.0);
        f.0.extend_from_slice(&co.0);
        f.u32(1).i32(2); // roots
        f.0
    };

    let bytes = build(1, 0);
    let parsed = NifFile::parse(&bytes, Some(&s)).expect("parse 10.0.1.2 Havok NIF");
    for i in 0..3 {
        assert_eq!(parsed.reencode_block(&s, &bytes, i), Ok(true), "block {i}");
    }
    let mopp = parsed.decode_block(&s, &bytes, 0).expect("decode bhkMoppBvTreeShape");
    let code = mopp.strukt("mopp_code").expect("mopp_code");
    assert_eq!(code.int("data_size"), Some(20));
    let rb = parsed.decode_block(&s, &bytes, 1).expect("decode bhkRigidBody");
    assert_eq!(rb.strukt("havok_filter").and_then(|hf| hf.int("layer")), Some(1));
    assert_eq!(rb.strukt("rigid_body_info").and_then(|ri| ri.int("motion_system")), Some(7));

    let bad = build(1, 0x6567_6E61);
    let err = NifFile::parse(&bad, Some(&s)).expect_err("reject implausible 10.0.1.2 constraint count").to_string();
    assert!(err.contains("implausible element count"), "unexpected error: {err}");
}
