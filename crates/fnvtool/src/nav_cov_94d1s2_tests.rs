//! #94D1 Slice S2 (`levels[0]` SpeedTree core-trunk collision) controls.
use super::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_phys::Owner;
use std::path::Path;

fn sub(k: &[u8; 4], v: &[u8]) -> Vec<u8> {
    [k.as_slice(), &(v.len() as u16).to_le_bytes(), v].concat()
}

fn rec(k: &[u8; 4], id: u32, flags: u32, v: &[u8]) -> Vec<u8> {
    [
        k.as_slice(),
        &(v.len() as u32).to_le_bytes(),
        &flags.to_le_bytes(),
        &id.to_le_bytes(),
        &[0; 4],
        v,
    ]
    .concat()
}

fn grp(k: &[u8; 4], kind: u32, v: &[u8]) -> Vec<u8> {
    [
        b"GRUP".as_slice(),
        &((v.len() + 20) as u32).to_le_bytes(),
        k,
        &kind.to_le_bytes(),
        &[0; 4],
        v,
    ]
    .concat()
}

fn tes4_hdr(masters: &[&str]) -> Vec<u8> {
    let mut body = sub(
        b"HEDR",
        &[1f32.to_le_bytes(), 8u32.to_le_bytes(), 0x9000u32.to_le_bytes()].concat(),
    );
    for m in masters {
        body.extend(sub(b"MAST", format!("{m}\0").as_bytes()));
        body.extend(sub(b"DATA", &[0; 8]));
    }
    rec(b"TES4", 0, 0, &body)
}

#[derive(Default)]
struct SptBuf(Vec<u8>);

impl SptBuf {
    fn tag(&mut self, t: u32) -> &mut Self {
        self.0.extend(t.to_le_bytes());
        self
    }
    fn u32(&mut self, t: u32, v: u32) -> &mut Self {
        self.tag(t).0.extend(v.to_le_bytes());
        self
    }
    fn f32(&mut self, t: u32, v: f32) -> &mut Self {
        self.tag(t).0.extend(v.to_le_bytes());
        self
    }
    fn str(&mut self, t: u32, s: &str) -> &mut Self {
        self.tag(t).0.extend((s.len() as u32).to_le_bytes());
        self.0.extend(s.as_bytes());
        self
    }
    fn floats(&mut self, t: u32, vs: &[f32]) -> &mut Self {
        self.tag(t);
        for v in vs {
            self.0.extend(v.to_le_bytes());
        }
        self
    }
    fn curve(&mut self, t: u32, min: f32, max: f32, var: f32, y0: f32, y1: f32) -> &mut Self {
        self.str(
            t,
            &format!("BezierSpline {min}\t{max}\t{var}\n{{\n\n\t2\n\t0 {y0} 1 0 0.1\n\t1 {y1} 1 0 0.1\n\n}}\n"),
        )
    }
    fn level(
        &mut self,
        len: f32,
        rad: f32,
        taper0: f32,
        taper1: f32,
        angle: f32,
        sides: u32,
        segs: u32,
    ) -> &mut Self {
        self.tag(1016)
            .curve(6000, 0.0, 1.0, 0.0, 0.0, 1.0)
            .curve(6001, 0.0, 0.0, 0.0, 1.0, 1.0)
            .curve(6002, 0.0, 0.0, 0.0, 1.0, 1.0)
            .curve(6003, 0.0, 1.0, 0.0, 0.0, 1.0)
            .curve(6004, len, len, 0.0, 1.0, 1.0)
            .curve(6005, rad, rad, 0.0, 1.0, 1.0)
            .curve(6006, 0.0, 1.0, 0.0, taper0, taper1)
            .curve(6007, angle, angle, 0.0, 1.0, 1.0)
            .u32(6008, sides)
            .u32(6009, segs)
            .f32(6010, 0.0)
            .f32(6011, 1.0)
            .f32(6012, 0.0)
            .f32(6013, 1.0)
            .f32(6014, 1.0)
            .tag(1017)
    }
}

fn synth_spt(size: f32, len: f32, rad: f32, taper0: f32, segs: u32, flare: bool, tags_12k: bool) -> Vec<u8> {
    let mut b = SptBuf::default();
    b.str(1000, "__IdvSpt_02_")
        .f32(2006, size)
        .f32(2007, 0.0)
        .u32(2005, 12345)
        .level(len, rad, taper0, 0.0, -90.0, 8, segs)
        .level(0.0, 0.001, 1.0, 0.0, 90.0, 4, 1);
    if tags_12k {
        b.tag(12000)
            .floats(12002, &[0.0, 0.0, 34.5695, 27.8405])
            .floats(12003, &[0.0, 0.0, 0.0, 2.2987, 14.0379])
            .tag(12001);
    }
    if flare {
        b.tag(16000)
            .f32(16002, 1.0)
            .u32(16003, 4)
            .f32(16004, 1.0)
            .f32(16005, 30.0)
            .f32(16006, 0.0)
            .f32(16007, 0.15)
            .f32(16008, 0.85)
            .f32(16009, 0.0)
            .f32(16010, 0.5)
            .f32(16011, 0.0)
            .f32(16012, 1.0)
            .tag(16001);
    }
    b.0
}

fn build_tree_plugin(
    cell_id: u32,
    cell_name: &str,
    trees: &[(u32, &str, &str, &str)], // (id, edid, full, model)
    refs: &[(u32, u32, [f32; 3], f32)], // (ref_id, tree_id, pos, xscl)
    masters: &[&str],
) -> Vec<u8> {
    let mut out = tes4_hdr(masters);
    if !trees.is_empty() {
        let mut tgrp = Vec::new();
        for &(id, edid, full, model) in trees {
            tgrp.extend(rec(
                b"TREE",
                id,
                0,
                &[
                    sub(b"EDID", format!("{edid}\0").as_bytes()),
                    sub(b"FULL", format!("{full}\0").as_bytes()),
                    sub(b"MODL", format!("{model}\0").as_bytes()),
                ]
                .concat(),
            ));
        }
        out.extend(grp(b"TREE", 0, &tgrp));
    }
    let mut rgrp = Vec::new();
    for &(rid, tid, pos, xscl) in refs {
        let mut body = sub(b"NAME", &tid.to_le_bytes());
        if xscl != 1.0 {
            body.extend(sub(b"XSCL", &xscl.to_le_bytes()));
        }
        body.extend(sub(
            b"DATA",
            &[pos[0], pos[1], pos[2], 0.0, 0.0, 0.0]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>(),
        ));
        rgrp.extend(rec(b"REFR", rid, 0, &body));
    }
    let cell = rec(
        b"CELL",
        cell_id,
        0,
        &[
            sub(b"EDID", format!("{cell_name}\0").as_bytes()),
            sub(b"FULL", format!("{cell_name}\0").as_bytes()),
            sub(b"DATA", &[1]),
        ]
        .concat(),
    );
    let cid = cell_id.to_le_bytes();
    let children = grp(&cid, 6, &grp(&cid, 8, &rgrp));
    let inner = grp(&[(cell_id & 0xFF) as u8, 0, 0, 0], 3, &[cell, children].concat());
    let blk = grp(&[0, 0, 0, 0], 2, &inner);
    out.extend(grp(b"CELL", 0, &blk));
    out
}

fn build_world_for_cell(assets: &Assets, cell: FormId, scale_overrides: &[(FormId, f32)]) -> PhysWorld {
    let data = &assets.cells[&cell];
    let stamp: Vec<Stamp> = data
        .entries
        .iter()
        .map(|e| {
            let scale = scale_overrides
                .iter()
                .find(|(id, _)| *id == e.id)
                .map_or(e.pose.scale, |(_, s)| *s);
            Stamp {
                dropped: None,
                id: e.id,
                pos: e.pose.position,
                rot: [0.0; 3],
                scale,
                open: false,
            }
        })
        .collect();
    data.build(&stamp).expect("cell build")
}

#[test]
fn slice_s2_synthetic_controls_all_seven() {
    let dir = tempfile::tempdir().unwrap();
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let esm_schema = Schema::load_dir(schemas.join("oblivion")).unwrap();
    let nif_schema = schemas.join("nif");

    let trees_dir = dir.path().join("trees");
    std::fs::create_dir_all(&trees_dir).unwrap();
    // Synthetic tall zero-tag trunk with root flare (`10*200 = 2000`, `L=1000u`, `R_core=60u`, `R_flare=111u`).
    let tall_bytes = synth_spt(200.0, 0.5, 0.03, 1.0, 6, true, false);
    // Synthetic short shrub with copy-pasted 12002/12003 (`10*75 = 750`, `1x: L=37.5u, R=5.44u`, `2x: L=75u, R=10.88u`).
    let shrub_bytes = synth_spt(75.0, 0.05, 0.0145, 0.5, 2, false, true);
    // Unknown tag 12004 (must fail closed).
    let mut bad_tag = synth_spt(200.0, 0.5, 0.03, 1.0, 2, false, false);
    bad_tag.extend(12004u32.to_le_bytes());
    // < 2 levels (must fail closed).
    let mut one_level = SptBuf::default();
    one_level
        .str(1000, "__IdvSpt_02_")
        .f32(2006, 100.0)
        .level(0.5, 0.03, 1.0, 0.0, -90.0, 8, 2);
    // Non-positive 2006 / 6004 / 6005 (must fail closed).
    let bad_size = synth_spt(0.0, 0.5, 0.03, 1.0, 2, false, false);
    let bad_len = synth_spt(100.0, 0.0, 0.03, 1.0, 2, false, false);
    let bad_rad = synth_spt(100.0, 0.5, 0.0, 1.0, 2, false, false);

    std::fs::write(trees_dir.join("tall.spt"), &tall_bytes).unwrap();
    std::fs::write(trees_dir.join("tall_copy.spt"), &tall_bytes).unwrap();
    std::fs::write(trees_dir.join("shrub.spt"), &shrub_bytes).unwrap();
    std::fs::write(trees_dir.join("bad_tag.spt"), &bad_tag).unwrap();
    std::fs::write(trees_dir.join("one_level.spt"), &one_level.0).unwrap();
    std::fs::write(trees_dir.join("bad_size.spt"), &bad_size).unwrap();
    std::fs::write(trees_dir.join("bad_len.spt"), &bad_len).unwrap();
    std::fs::write(trees_dir.join("bad_rad.spt"), &bad_rad).unwrap();
    std::fs::write(trees_dir.join("trunc.spt"), &tall_bytes[..12]).unwrap();

    let cell = FormId(0x0000_2001);
    let bad_cell = FormId(0x0000_2002);
    let plugin_bytes = build_tree_plugin(
        cell.0,
        "SynthTreeCell",
        &[
            (0x1001, "TallA", "Original Tall", "\\tall.spt"),
            (0x1002, "TallB", "Übersetzter Baum", "\\tall_copy.spt"),
            (0x1003, "ShrubA", "Shrub", "\\shrub.spt"),
        ],
        &[
            (0x3001, 0x1001, [0.0, 0.0, 0.0], 1.0),
            (0x3002, 0x1002, [500.0, 0.0, 0.0], 1.0),
            (0x3003, 0x1003, [1000.0, 0.0, 0.0], 1.0),
            (0x3004, 0x1003, [1500.0, 0.0, 0.0], 2.0),
            (0x3005, 0x1003, [2000.0, 0.0, 0.0], 3.0),
        ],
        &[],
    );
    let p_path = dir.path().join("Base.esp");
    std::fs::write(&p_path, plugin_bytes).unwrap();
    let plugins = [Plugin::open(&p_path).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let assets = Assets::open(&lo, &esm_schema, dir.path(), &nif_schema, [cell]).unwrap();
    assert!(
        assets.unknown.get(&cell).is_none_or(Vec::is_empty),
        "valid synthetic trees must clear coverage: {:?}",
        assets.diagnostics
    );

    let mut world = build_world_for_cell(&assets, cell, &[]);
    let f = Filter::default();
    let q = world.queries();
    // Control 6: zero-tag tall trunk blocks center (r=0), ignores root flare at +90u (R_core=60, R_flare=111).
    let hit_tall = q.ray([0.0, 0.0, 200.0], [0.0, 0.0, -1.0], 250.0, &f);
    assert!(hit_tall.is_some(), "zero-tag tall trunk must block center");
    assert!(q.ray([90.0, 0.0, 200.0], [0.0, 0.0, -1.0], 250.0, &f).is_none(), "root flare must NOT block at +90u");
    assert!(q.ray([-100.0, 0.0, 100.0], [1.0, 0.0, 0.0], 200.0, &f).is_some_and(|h| h.owner == Owner::Ref { form_id: 0x3001, object: 0, layer: fnv_phys::layers::TREES }));
    // Control 2 & 3: translated display data & copied path yield identical trunk geometry.
    assert!(q.ray([400.0, 0.0, 100.0], [1.0, 0.0, 0.0], 200.0, &f).is_some());
    assert!(q.ray([590.0, 0.0, 200.0], [0.0, 0.0, -1.0], 250.0, &f).is_none());
    // Shrub 1.0x (L=37.5 < 64.0) emits zero collider; 12002 canopy sphere ignored at r=40u.
    assert!(q.ray([1000.0, 0.0, 100.0], [0.0, 0.0, -1.0], 120.0, &f).is_none());
    // Shrub 2.0x (L=75.0 >= 64.0) hits near ~75u (NOT double-scaled to 150u!) and misses at r=40u.
    let h2 = q.ray([1500.0, 0.0, 200.0], [0.0, 0.0, -1.0], 220.0, &f).expect("2x shrub must block center");
    assert!((h2.point[2] - 75.0).abs() < 2.0, "2x shrub top expected ~75u, got {}", h2.point[2]);
    assert!(q.ray([1540.0, 0.0, 200.0], [0.0, 0.0, -1.0], 220.0, &f).is_none(), "12002 sphere must NOT block r=40u");
    // Shrub 3.0x clamps to 2.0x (~75u, NOT 112.5u and NOT 225u!).
    let h3 = q.ray([2000.0, 0.0, 200.0], [0.0, 0.0, -1.0], 220.0, &f).expect("3x shrub must block center");
    assert!((h3.point[2] - h2.point[2]).abs() < 0.05, "3x ({}) must match 2x ({})", h3.point[2], h2.point[2]);

    // Control 4: dynamic XSCL scale change 1.0 -> 2.0 / 2.0 -> 1.0 / 2.0 -> 1.5 takes effect immediately.
    let mut world_ovr = build_world_for_cell(
        &assets,
        cell,
        &[(FormId(0x3003), 2.0), (FormId(0x3004), 1.5)],
    );
    let qo = world_ovr.queries();
    assert!(qo.ray([1000.0, 0.0, 200.0], [0.0, 0.0, -1.0], 220.0, &f).is_some(), "scaled 1x->2x shrub must now block");
    assert!(qo.ray([1500.0, 0.0, 200.0], [0.0, 0.0, -1.0], 220.0, &f).is_none(), "scaled 2x->1.5x shrub (L=56.25<64) must clear");

    // Control 7: repeated build produces identical collider count and ray hits (no duplicates).
    let mut world2 = build_world_for_cell(&assets, cell, &[]);
    assert_eq!(world.stats().colliders, world2.stats().colliders);
    assert_eq!(
        world.queries().ray([1500.0, 0.0, 200.0], [0.0, 0.0, -1.0], 220.0, &f).unwrap().point,
        world2.queries().ray([1500.0, 0.0, 200.0], [0.0, 0.0, -1.0], 220.0, &f).unwrap().point,
    );

    // Control 5: fail-closed on missing, truncated, unknown 12004, <2 levels, non-positive 2006/6004/6005.
    for (idx, bad_model) in [
        "\\missing.spt",
        "\\trunc.spt",
        "\\bad_tag.spt",
        "\\one_level.spt",
        "\\bad_size.spt",
        "\\bad_len.spt",
        "\\bad_rad.spt",
    ]
    .into_iter()
    .enumerate()
    {
        let bp = build_tree_plugin(
            bad_cell.0,
            "BadCell",
            &[(0x1100 + idx as u32, "BadT", "Bad", bad_model)],
            &[(0x3100 + idx as u32, 0x1100 + idx as u32, [0.0, 0.0, 0.0], 1.0)],
            &[],
        );
        let path = dir.path().join(format!("Bad{idx}.esp"));
        std::fs::write(&path, bp).unwrap();
        let bplugins = [Plugin::open(&path).unwrap()];
        let blo = LoadOrder::new(&bplugins).unwrap();
        let ba = Assets::open(&blo, &esm_schema, dir.path(), &nif_schema, [bad_cell]).unwrap();
        assert!(
            ba.diagnostics[&bad_cell]
                .iter()
                .any(|d| d.reason == CoverageReason::SpeedTreeUnsupported),
            "{bad_model} must fail closed as SpeedTreeUnsupported: {:?}",
            ba.diagnostics
        );
    }
}

#[test]
fn slice_s2_installed_oblivion_trees_and_grove_cells() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let data_dir = Path::new(&root).join("Data");
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let esm_schema = Schema::load_dir(schemas.join("oblivion")).unwrap();
    let plugins: Vec<_> = ["Oblivion.esm", "Knights.esp", "DLCShiveringIsles.esp"]
        .into_iter()
        .map(|n| Plugin::open(data_dir.join(n)).unwrap())
        .collect();
    let lo = LoadOrder::new(&plugins).unwrap();
    let cells = [0x0454B, 0x05F4C, 0x05E31, 0x00922, 0x0F30C, 0x0686B, 0x04508, 0x07BFF, 0x07C20].map(FormId);
    let assets = Assets::open(&lo, &esm_schema, &data_dir, &schemas.join("nif"), cells).unwrap();
    for cell in cells {
        let spt_diags: Vec<_> = assets
            .diagnostics
            .get(&cell)
            .into_iter()
            .flatten()
            .filter(|d| d.reason == CoverageReason::SpeedTreeUnsupported)
            .collect();
        assert!(
            spt_diags.is_empty(),
            "cell {cell:?} must have zero SpeedTreeUnsupported after #94D1-S2: {spt_diags:?}"
        );
    }
    for grove in [FormId(0x07BFF), FormId(0x07C20)] {
        assert!(
            assets.unknown.get(&grove).is_none_or(Vec::is_empty),
            "127 ND03 Grove cell {grove:?} must have 0 unknown coverage: {:?}",
            assets.diagnostics.get(&grove)
        );
    }

    // Verify P7v11-P7v13 installed .spt geometry directly against live Physics rays.
    let vfs = Vfs::open(&data_dir, &["Oblivion - Meshes.bsa".to_owned()]).unwrap();
    let check_tree = |model: &str, xscl: f32| -> Option<PhysWorld> {
        let bytes = vfs.read(model)?.ok()?;
        let spt = fnv_spt::Tree::parse(&bytes).ok()?;
        let trunk = fnv_spt::tes4::tes4_trunk_collision(&spt, xscl).ok()?;
        let mut w = PhysWorld::new(Default::default());
        if let Some(t) = trunk {
            let obj = speedtree_trunk_object(&t)?;
            let rep = w.add_ref(&RefPose { form_id: 1, position: [0.0; 3], rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], scale: 1.0 }, &[obj]);
            assert!(rep.errors.is_empty() && rep.colliders > 0);
        }
        w.update_queries();
        Some(w)
    };
    let f = Filter::default();
    // ShrubDaphneSU 1x and ShrubVineMapleSU 1x/1.5x emit zero colliders.
    assert!(check_tree("trees\\shrubdaphnesu.spt", 1.0).unwrap().queries().ray([0.0, 0.0, 100.0], [0.0, 0.0, -1.0], 120.0, &f).is_none());
    assert!(check_tree("trees\\shrubvinemaplesu.spt", 1.0).unwrap().queries().ray([0.0, 0.0, 100.0], [0.0, 0.0, -1.0], 120.0, &f).is_none());
    assert!(check_tree("trees\\shrubvinemaplesu.spt", 1.5).unwrap().queries().ray([0.0, 0.0, 100.0], [0.0, 0.0, -1.0], 120.0, &f).is_none());
    // ShrubVineMapleSU 2x hits ~75u at center, misses r=40u; 3x clamps identically to 2x.
    let mut vm2 = check_tree("trees\\shrubvinemaplesu.spt", 2.0).unwrap();
    let mut vm3 = check_tree("trees\\shrubvinemaplesu.spt", 3.0).unwrap();
    let z2 = vm2.queries().ray([0.0, 0.0, 200.0], [0.0, 0.0, -1.0], 220.0, &f).expect("vm2 center").point[2];
    let z3 = vm3.queries().ray([0.0, 0.0, 200.0], [0.0, 0.0, -1.0], 220.0, &f).expect("vm3 center").point[2];
    assert!((z2 - 75.0).abs() < 2.0, "vm2 z={z2}");
    assert!((z3 - z2).abs() < 0.05, "vm3 ({z3}) != vm2 ({z2})");
    assert!(vm2.queries().ray([40.0, 0.0, 200.0], [0.0, 0.0, -1.0], 220.0, &f).is_none());
    // TreeBlackLocust 1x (zero 12002/12003 tags): blocks center, misses +100u (no flare).
    let mut bl = check_tree("trees\\treeblacklocust.spt", 1.0).unwrap();
    assert!(bl.queries().ray([-100.0, 0.0, 100.0], [1.0, 0.0, 0.0], 200.0, &f).is_some());
    assert!(bl.queries().ray([100.0, 0.0, 200.0], [0.0, 0.0, -1.0], 220.0, &f).is_none());
    // TreeDogwoodSU 1x: 6000 disturbance=40° curves the trunk; verify the upper
    // segment (z > 150u, far above 12003x10=50.5u) blocks a horizontal ray cleanly.
    let dw_bytes = vfs.read("trees\\treedogwoodsu.spt").unwrap().unwrap();
    let dw_spt = fnv_spt::Tree::parse(&dw_bytes).unwrap();
    let dw_trunk = fnv_spt::tes4::tes4_trunk_collision(&dw_spt, 1.0).unwrap().expect("dogwood trunk");
    assert!(dw_trunk.length > 300.0, "dogwood trunk length {}", dw_trunk.length);
    let upper = dw_trunk.segments.iter().find(|s| (s.a[2] + s.b[2]) * 0.5 > 180.0).expect("upper dogwood segment");
    let mid = [(upper.a[0] + upper.b[0]) * 0.5, (upper.a[1] + upper.b[1]) * 0.5, (upper.a[2] + upper.b[2]) * 0.5];
    let mut dw = check_tree("trees\\treedogwoodsu.spt", 1.0).unwrap();
    assert!(dw.queries().ray([mid[0] - 40.0, mid[1], mid[2]], [1.0, 0.0, 0.0], 80.0, &f).is_some(), "dogwood upper trunk must block at z={}", mid[2]);
    assert!(dw.queries().ray([mid[0], mid[1], 420.0], [0.0, 0.0, -1.0], 60.0, &f).is_none());
}
