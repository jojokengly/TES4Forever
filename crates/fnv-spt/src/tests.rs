use super::*;
use crate::generate::springs_from_stub;

/// Builds a file entry by entry (layouts as in speedtree.md §2).
#[derive(Default)]
struct File(Vec<u8>);

impl File {
    fn tag(&mut self, t: u32) -> &mut Self {
        self.0.extend(t.to_le_bytes());
        self
    }
    fn str(&mut self, t: u32, s: &str) -> &mut Self {
        self.tag(t);
        self.0.extend((s.len() as u32).to_le_bytes());
        self.0.extend(s.bytes());
        self
    }
    fn u32(&mut self, t: u32, v: u32) -> &mut Self {
        self.tag(t);
        self.0.extend(v.to_le_bytes());
        self
    }
    fn f32(&mut self, t: u32, v: f32) -> &mut Self {
        self.tag(t);
        self.0.extend(v.to_le_bytes());
        self
    }
    fn u8(&mut self, t: u32, v: u8) -> &mut Self {
        self.tag(t);
        self.0.push(v);
        self
    }
    fn floats(&mut self, t: u32, v: &[f32]) -> &mut Self {
        self.tag(t);
        for f in v {
            self.0.extend(f.to_le_bytes());
        }
        self
    }
    fn level(&mut self, length: [f32; 2], radius: f32, angle: [f32; 2], frequency: f32) -> &mut Self {
        self.tag(1016);
        for t in 6000..=6007 {
            let (lo, hi) = match t {
                6004 => (length[0], length[1]),
                6005 => (radius, radius),
                6007 => (angle[0], angle[1]),
                _ => (0.0, 1.0),
            };
            // A straight rising line for every curve except the taper (falling).
            let pts = if t == 6006 { "0 1 0.707 -0.707 0.1\n\t1 0 0.707 -0.707 0.1" } else { "0 0 0.707 0.707 0.1\n\t1 1 0.707 0.707 0.1" };
            self.str(t, &format!("BezierSpline {lo}\t{hi}\t0\n{{\n\n\t2\n\t{pts}\n\n}}\n"));
        }
        self.u32(6008, 3).u32(6009, 6).f32(6010, 0.2).f32(6011, 1.0).f32(6012, frequency);
        self.f32(6013, 2.0).f32(6014, 5.0).u8(6015, 1).u8(6016, 0);
        self.str(6017, "BezierSpline 0\t1\t0\n{\n\n\t2\n\t0 0 1 0 0.1\n\t1 1 1 0 0.1\n\n}\n");
        self.tag(1017)
    }
}

fn sample() -> Vec<u8> {
    let mut f = File::default();
    f.str(1000, "__IdvSpt_02_").tag(1002).str(2000, "C:\\x\\\\TestBark.tga").f32(2001, 1100.0).u8(2002, 0);
    f.u32(2005, 1234).u32(1014, 3).level([0.1, 0.1], 0.01, [-90.0, -90.0], 30.0);
    f.level([0.05, 0.1], 0.005, [30.0, 60.0], 40.0).level([0.0, 0.0], 0.001, [90.0, 90.0], 0.0);
    f.tag(1015).u32(1006, 1).tag(1007).u8(4000, 0).floats(4001, &[1.0; 3]).f32(4002, 0.1);
    f.str(4003, "C:\\x\\\\Leaf.dds").floats(4004, &[0.5, 0.25, 0.0]).floats(4005, &[0.1, 0.1, 0.0]);
    f.floats(4006, &[5.0, 5.0, 0.0]).f32(4007, 1.0).tag(1008);
    f.tag(10000).tag(10002);
    f.0.extend(1u32.to_le_bytes());
    for v in [1.0f32, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0] {
        f.0.extend(v.to_le_bytes());
    }
    f.tag(10001).u8(22000, 1);
    f.0
}

#[test]
fn parses_every_entry_to_the_end() {
    let data = sample();
    let e = parse_entries(&data).unwrap();
    assert_eq!(e[0].payload.str(), Some("__IdvSpt_02_"));
    assert_eq!(e.last().unwrap().tag, 22000);
    let uv = e.iter().find(|e| e.tag == 10002).unwrap();
    assert_eq!(uv.payload, Payload::UvList(vec![[1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]]));
}

#[test]
fn rejects_unknown_tags_and_truncation() {
    let mut data = sample();
    data.extend(99u32.to_le_bytes());
    assert!(matches!(parse_entries(&data), Err(SptError::UnknownTag { tag: 99, .. })));
    let data = sample();
    assert!(matches!(parse_entries(&data[..data.len() - 1]), Err(SptError::Truncated { tag: 22000, .. })));
}

#[test]
fn trailing_extension_tolerance_positive_and_strict_parity() {
    let base = sample();
    let expected_offset = base.len();
    let mut tailed = base.clone();
    tailed.extend(25_000u32.to_le_bytes());
    tailed.extend([0x01, 0x02, 0x03, 0x04, 0xDE, 0xAD, 0xBE, 0xEF, 0x42]);

    // Strict APIs remain fail-closed on tag 25000.
    assert_eq!(
        parse_entries(&tailed),
        Err(SptError::UnknownTag { tag: 25_000, offset: expected_offset })
    );
    assert_eq!(
        Tree::parse(&tailed),
        Err(SptError::UnknownTag { tag: 25_000, offset: expected_offset })
    );

    // Tolerant API reports None on an untailed file.
    let (base_entries, base_ext) = parse_entries_with_trailing_extensions(&base).unwrap();
    assert_eq!(base_ext, None);
    let base_tree = Tree::parse(&base).unwrap();

    // Tolerant API stops cleanly at tag 25000 and preserves exact entries, Tree, and 3D geometry.
    let (tailed_entries, tailed_ext) = parse_entries_with_trailing_extensions(&tailed).unwrap();
    assert_eq!(tailed_ext, Some(TrailingExtension { tag: 25_000, offset: expected_offset }));
    assert_eq!(tailed_entries, base_entries);

    let (tailed_tree, tree_ext) = Tree::parse_with_trailing_extensions(&tailed).unwrap();
    assert_eq!(tree_ext, Some(TrailingExtension { tag: 25_000, offset: expected_offset }));
    assert_eq!(tailed_tree, base_tree);

    let (base_wood, base_fronds) = generate::generate_tes4_with_fronds(&base_tree);
    let (wood, fronds) = generate::generate_tes4_with_fronds(&tailed_tree);
    assert_eq!((&wood, &fronds), (&base_wood, &base_fronds));
    assert!(!wood.positions.is_empty());
    assert!(!wood.indices.is_empty());
    assert!(!wood.leaves.is_empty());
    assert!(wood.positions.iter().flatten().all(|v| v.is_finite()));
    assert!(wood.normals.iter().flatten().all(|v| v.is_finite()));
    assert!(wood.uvs.iter().flatten().all(|v| v.is_finite()));
    assert!(wood.leaves.iter().all(|l| {
        l.position.iter().all(|v| v.is_finite())
            && l.normal.iter().all(|v| v.is_finite())
            && l.size.iter().all(|v| v.is_finite())
            && l.pivot.iter().all(|v| v.is_finite())
            && l.wind_weight.is_finite()
    }));
    assert!(fronds.positions.iter().flatten().all(|v| v.is_finite()));
    assert!(fronds.normals.iter().flatten().all(|v| v.is_finite()));
}

#[test]
fn trailing_extension_tolerance_rejects_negative_controls() {
    // Unknown non-section tags and float garbage at the tail must still fail closed.
    for bad_tag in [99u32, 22_001, 25_001, 1.0f32.to_bits()] {
        let mut data = sample();
        let offset = data.len();
        data.extend(bad_tag.to_le_bytes());
        assert_eq!(
            parse_entries_with_trailing_extensions(&data),
            Err(SptError::UnknownTag { tag: bad_tag, offset }),
            "expected fail-closed for tail tag {bad_tag}"
        );
    }

    // Tag 25000 before the UV section closes (10001) must fail closed.
    let mut pre_uv = File::default();
    pre_uv
        .str(1000, "__IdvSpt_02_")
        .level([0.1, 0.1], 0.01, [-90.0, -90.0], 30.0)
        .tag(1007)
        .str(4003, "C:\\x\\\\Leaf.dds")
        .tag(1008);
    let pre_uv_offset = pre_uv.0.len();
    pre_uv.tag(25_000);
    assert_eq!(
        parse_entries_with_trailing_extensions(&pre_uv.0),
        Err(SptError::UnknownTag { tag: 25_000, offset: pre_uv_offset })
    );

    // Tag 25000 inside an unclosed post-UV block (18000..18001) must fail closed.
    let mut in_18000 = sample();
    in_18000.extend(18_000u32.to_le_bytes());
    let in_18000_offset = in_18000.len();
    in_18000.extend(25_000u32.to_le_bytes());
    in_18000.extend(18_001u32.to_le_bytes());
    assert_eq!(
        parse_entries_with_trailing_extensions(&in_18000),
        Err(SptError::UnknownTag { tag: 25_000, offset: in_18000_offset })
    );

    // Tag 25000 inside an unclosed branch level block (1016..1017) must fail closed.
    let mut in_level = sample();
    in_level.extend(1016u32.to_le_bytes());
    let in_level_offset = in_level.len();
    in_level.extend(25_000u32.to_le_bytes());
    in_level.extend(1017u32.to_le_bytes());
    assert_eq!(
        parse_entries_with_trailing_extensions(&in_level),
        Err(SptError::UnknownTag { tag: 25_000, offset: in_level_offset })
    );

    // Mismatched closing tag (1016 closed by 10001) or stray unmatched 10001 must fail closed.
    let mut mismatched = File::default();
    mismatched
        .str(1000, "__IdvSpt_02_")
        .level([0.1, 0.1], 0.01, [-90.0, -90.0], 30.0)
        .tag(1016)
        .tag(10001);
    let mismatched_offset = mismatched.0.len();
    mismatched.tag(25_000);
    assert_eq!(
        parse_entries_with_trailing_extensions(&mismatched.0),
        Err(SptError::UnknownTag { tag: 25_000, offset: mismatched_offset })
    );

    let mut stray_end = sample();
    stray_end.extend(10001u32.to_le_bytes());
    let stray_offset = stray_end.len();
    stray_end.extend(25_000u32.to_le_bytes());
    assert_eq!(
        parse_entries_with_trailing_extensions(&stray_end),
        Err(SptError::UnknownTag { tag: 25_000, offset: stray_offset })
    );
}

#[test]
fn parses_oblivion_tags_10003_and_20002() {
    let mut f = File::default();
    f.tag(10003);
    f.0.extend(1u32.to_le_bytes());
    for v in [1.0f32, 0.75, 0.0, 0.75, 0.0, 0.0, 1.0, 0.0] {
        f.0.extend(v.to_le_bytes());
    }
    f.str(20002, "TreeSugarMapleLeaves");
    let entries = parse_entries(&f.0).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].tag, 10003);
    assert_eq!(entries[0].payload, Payload::UvList(vec![[1.0, 0.75, 0.0, 0.75, 0.0, 0.0, 1.0, 0.0]]));
    assert_eq!(entries[1].tag, 20002);
    assert_eq!(entries[1].payload.str(), Some("TreeSugarMapleLeaves"));
}

#[test]
fn tree_fields() {
    let t = Tree::parse(&sample()).unwrap();
    assert_eq!(t.seed, 1234);
    assert_eq!(t.bark_texture, "C:\\x\\\\TestBark.tga");
    assert_eq!(t.levels.len(), 3);
    assert_eq!((t.levels[1].segments_along, t.levels[1].segments_around), (3, 6));
    assert_eq!((t.levels[1].frequency, t.levels[1].texture_repeat), (40.0, [2.0, 5.0]));
    assert_eq!(t.leaf_maps[0].pivot, [0.5, 0.25]);
    assert_eq!(t.leaf_maps[0].size, [0.1, 0.1]);
    assert_eq!(t.leaf_uvs.len(), 1);
}

#[test]
fn curves() {
    let c = Curve::parse("BezierSpline 10\t20\t2\n{\n\n\t2\n\t0 0 0.707 0.707 0.1\n\t1 1 0.707 0.707 0.1\n\n}\n").unwrap();
    assert!((c.y(0.0)).abs() < 1e-4 && (c.y(1.0) - 1.0).abs() < 1e-4);
    assert!((c.y(0.5) - 0.5).abs() < 1e-3, "{}", c.y(0.5));
    assert!((c.at(0.5) - 15.0).abs() < 0.02);
    assert_eq!((c.sample(0.0, 0.0), c.sample(1.0, 1.0)), (8.0, 22.0));
    assert!(Curve::parse("BezierSpline 0 1 0 { 2 0 0 }").is_err());
}

#[test]
fn generated_tree() {
    let t = Tree::parse(&sample()).unwrap();
    let g = generate(&t);
    assert_eq!(g, generate(&t), "deterministic");
    // Trunk 0.1 long at 30 per unit: 3 branches; each 0.05-0.1 long at 40 per unit:
    // 2-4 leaf cards.
    assert!((6..=12).contains(&g.leaves.len()), "{} leaves", g.leaves.len());
    assert_eq!(g.positions.len(), g.normals.len());
    assert_eq!(g.indices.len() % 3, 0);
    assert!(g.indices.iter().all(|&i| (i as usize) < g.positions.len()));
    // The trunk grows straight up from the origin to 0.1; branches reach higher.
    assert!(g.top() > 0.1 && g.top() < 0.4, "top {}", g.top());
    assert!(g.leaves.iter().all(|l| l.map == 0 && (l.normal[2] > 0.0)));
    // Dimming: the floor at and below the bottom of the crown, 1 at its top.
    let [lo, hi] = g.crown;
    assert!(lo < hi);
    assert_eq!((g.brightness(0.2, lo - 1.0), g.brightness(0.2, lo), g.brightness(0.2, hi)), (0.2, 0.2, 1.0));
    let mid = g.brightness(0.2, lo + 0.25 * (hi - lo));
    assert!((mid - (0.2 + 0.8 * 0.25f32.cbrt())).abs() < 1e-5, "{mid}");
}

/// A broken file's frequencies and level count cannot grow a tree without end.
#[test]
fn runaway_tree_stays_within_limits() {
    let mut t = Tree::parse(&sample()).unwrap();
    let wood = t.levels[1].clone();
    t.levels.splice(1..1, std::iter::repeat_n(wood, 10));
    for lv in &mut t.levels {
        lv.frequency = f32::INFINITY;
    }
    let g = generate(&t);
    assert!(g.positions.len() <= crate::generate::MAX_VERTICES + 33 * 33, "{} vertices", g.positions.len());
    assert!(g.leaves.len() <= crate::generate::MAX_LEAVES);
    assert!(Curve::parse(&format!("BezierSpline 0 1 0 {{ {} 0 }}", usize::MAX)).is_err());
}

/// A made-up bush for the shape probe (speedtree.md §7, #3126): a 0.3 trunk carrying
/// stems 0.3-0.4 long at 0-10° from the plane across it (near level), each with cards.
fn flat_bush() -> Tree {
    let mut f = File::default();
    f.str(1000, "__IdvSpt_02_").tag(1002).str(2000, "Bush.tga").f32(2001, 600.0).u8(2002, 0);
    f.u32(2005, 77).u32(1014, 3).level([0.3, 0.3], 0.02, [-90.0, -90.0], 30.0);
    f.level([0.3, 0.4], 0.01, [0.0, 10.0], 20.0).level([0.0, 0.0], 0.001, [90.0, 90.0], 0.0);
    f.tag(1015).u32(1006, 1).tag(1007).u8(4000, 0).floats(4001, &[1.0; 3]).f32(4002, 0.1);
    f.str(4003, "Leaf.dds").floats(4004, &[0.5, 0.3, 0.0]).floats(4005, &[0.2, 0.15, 0.0]);
    f.floats(4006, &[10.0, 7.5, 0.0]).f32(4007, 1.0).tag(1008);
    Tree::parse(&f.0).unwrap()
}

#[test]
fn probe_extents_follow_the_renderers_rule() {
    use crate::probe::{extents, Cards};
    let g = generate(&flat_bush());
    let full = extents(&g, Cards::Full);
    // Full cards measure exactly what the renderer scales by.
    assert_eq!((full.width(), full.top), (g.width(), g.top()));
    let pivots = extents(&g, Cards::Pivots);
    let wood = extents(&g, Cards::None);
    assert!(pivots.width() < full.width() && pivots.top < full.top, "{pivots:?} {full:?}");
    assert!(wood.top <= full.top && wood.width() > 0.0);
    // Level stems on a 0.3 trunk: wider than tall.
    assert!(full.aspect() > 1.5, "{full:?}");
}

#[test]
fn probe_readings() {
    use crate::generate::angle_from_axis;
    use crate::probe::{angle_readings, apply, build, readings, shapes, Reading};
    let t = flat_bush();
    assert_eq!(apply(&t, Reading::AsIs), t);
    // Three levels: one wood level grows from another (level 1).
    assert_eq!(
        readings(&t),
        [
            Reading::AsIs,
            Reading::AngleFromAxis(1),
            Reading::AngleFromAxisAllWood,
            Reading::AngleFromPlaneEverywhere,
            Reading::NoLengthSpread,
            Reading::NoBend,
            Reading::FrequencyOverSpan
        ]
    );
    // The angle readings change no parameter, only which levels read from the axis.
    assert_eq!(apply(&t, Reading::AngleFromAxis(1)), t);
    assert_eq!(angle_readings(&t, Reading::AsIs), [false, false, false]);
    assert_eq!(angle_readings(&t, Reading::AngleFromAxis(1)), [false, true, false]);
    assert_eq!(angle_readings(&t, Reading::AngleFromAxisAllWood), [false, true, false]);
    let span = apply(&t, Reading::FrequencyOverSpan);
    assert!((span.levels[1].frequency - 20.0 * 0.8).abs() < 1e-5);
    let s = shapes(&t);
    assert_eq!(s, shapes(&t), "deterministic");
    assert_eq!(s[0].full.width(), generate(&t).width());
    assert_eq!(build(&t, Reading::AsIs), generate(&t));
    // Stems 0-10° off the axis instead of off the plane: a column, not a plate.
    assert!(s[1].full.aspect() < 0.7 * s[0].full.aspect(), "{:?} vs {:?}", s[1].full, s[0].full);
    // Fewer children over the 0.2-1.0 span.
    assert!(s[6].leaves < s[0].leaves, "{} vs {}", s[6].leaves, s[0].leaves);
    // The 0.3 trunk is no shorter than its 0.3-0.4 stems: no stub, the plane reading.
    assert!(!springs_from_stub(&t, 1));
    assert_eq!(build(&t, Reading::AngleFromPlaneEverywhere), generate(&t));
    // On a stub the generator reads from the axis already.
    let stub = stub_bush();
    assert_eq!(build(&stub, Reading::AngleFromAxis(1)), generate(&stub));
    assert_ne!(build(&stub, Reading::AngleFromPlaneEverywhere), generate(&stub));

    // Stems at least 0.19 (0.25 ± 0.06) on a 0.1 trunk: under twice the trunk, no stub;
    // without the spread 2.5 times it. The probe's no-spread reading keeps the tree's
    // own angle choice, so it shows the spread's effect alone.
    let mut near = flat_bush();
    let c = &mut near.levels[0].curves[4];
    (c.min, c.max) = (0.1, 0.1);
    let c = &mut near.levels[1].curves[4];
    (c.min, c.max, c.variance) = (0.25, 0.3, 0.06);
    assert!(!springs_from_stub(&near, 1));
    assert!(springs_from_stub(&apply(&near, Reading::NoLengthSpread), 1));
    assert_eq!(angle_readings(&near, Reading::NoLengthSpread), angle_from_axis(&near));
    assert_eq!(angle_readings(&near, Reading::NoLengthSpread), [false, false, false]);
}

/// The made-up bush on a 0.01 stub instead of its 0.3 trunk (#3126: EuonymusBush01's
/// stems spring from a trunk a tenth of their length).
/// TES4Forever #14: Oblivion's conifer reading (level-1 angles 0-120° from the axis) and
/// leaf-density cut are its own; New Vegas's generator keeps the plane reading for the
/// same tree, so its trees are unchanged.
#[test]
fn conifer_reading_is_oblivions_only() {
    use crate::generate::{angle_from_axis, angle_from_axis_tes4, generate_tes4, generate_with};
    let mut f = File::default();
    f.str(1000, "__IdvSpt_02_").tag(1002).str(2000, "Pine.tga").f32(2001, 600.0).u8(2002, 0);
    f.u32(2005, 77).u32(1014, 3).level([0.3, 0.3], 0.02, [-90.0, -90.0], 30.0);
    f.level([0.3, 0.4], 0.01, [0.0, 120.0], 20.0).level([0.0, 0.0], 0.001, [90.0, 90.0], 0.0);
    f.tag(1015).u32(1006, 1).tag(1007).u8(4000, 0).floats(4001, &[1.0; 3]).f32(4002, 0.1);
    f.str(4003, "Leaf.dds").floats(4004, &[0.5, 0.3, 0.0]).floats(4005, &[0.2, 0.15, 0.0]);
    f.floats(4006, &[10.0, 7.5, 0.0]).f32(4007, 1.0).tag(1008);
    let t = Tree::parse(&f.0).unwrap();
    assert_eq!(angle_from_axis(&t), [false, false, false]);
    assert_eq!(angle_from_axis_tes4(&t), [false, true, false]);
    assert_eq!(generate(&t), generate_with(&t, &[false, false, false]));
    assert_ne!(generate(&t), generate_tes4(&t));
}

fn stub_bush() -> Tree {
    let mut t = flat_bush();
    let c = &mut t.levels[0].curves[4];
    (c.min, c.max) = (0.01, 0.01);
    t.levels[0].frequency = 800.0;
    t
}

/// Branches springing from a stub take their 6007 angle from the stub's axis, so stems
/// at 0-10° stand up instead of lying flat (speedtree.md §7, #3126).
#[test]
fn stems_on_a_stub_stand_up() {
    use crate::generate::{length_ratio, STUB_RATIO};
    use crate::probe::{build, extents, Cards, Reading};
    let stub = stub_bush();
    assert!(springs_from_stub(&stub, 1) && !springs_from_stub(&stub, 2) && !springs_from_stub(&stub, 0));
    assert!((length_ratio(&stub, 1).unwrap() - 30.0).abs() < 1e-3);
    let now = extents(&generate(&stub), Cards::Full);
    // The reading before #3126: the same stems 0-10° off the plane, a flat plate.
    let before = extents(&build(&stub, Reading::AngleFromPlaneEverywhere), Cards::Full);
    assert!(before.aspect() > 2.0, "{before:?}");
    assert!(now.aspect() < 1.0, "{now:?}");
    // Every branch springs straight up within 10° of the stub's axis.
    let g = generate(&stub);
    assert!(g.leaves.iter().all(|l| l.position[2] > 0.0));
    // A trunk barely shorter than its stems is no stub: the margin.
    let mut long = stub.clone();
    let c = &mut long.levels[0].curves[4];
    (c.min, c.max) = (0.29, 0.29);
    assert!(length_ratio(&long, 1).unwrap() < STUB_RATIO && !springs_from_stub(&long, 1));
}

/// On a stub level with a spread, the axis reading builds the same branches as the
/// curve mirrored about 90° under the plane reading (the spread taken as 1 − r), which is
/// what the measured rows of speedtree.md §7 were made with; equal up to rounding (the
/// angle is worked out in another order).
#[test]
fn stub_reading_with_a_spread_matches_the_mirrored_curve() {
    use crate::generate::generate_with;
    let mut stub = stub_bush();
    stub.levels[1].curves[7].variance = 12.0;
    let mut mirrored = stub.clone();
    let c = &mut mirrored.levels[1].curves[7];
    (c.min, c.max) = (90.0 - c.min, 90.0 - c.max);
    let g = generate(&stub);
    let same = |a: &Geometry, b: &Geometry| {
        a.leaves.len() == b.leaves.len()
            && a.positions.len() == b.positions.len()
            && a.leaves.iter().zip(&b.leaves).all(|(x, y)| (0..3).all(|k| (x.position[k] - y.position[k]).abs() < 1e-4))
            && a.positions.iter().zip(&b.positions).all(|(x, y)| (0..3).all(|k| (x[k] - y[k]).abs() < 1e-4))
    };
    assert!(same(&g, &generate_with(&mirrored, &[false, false, false])));
    // The spread is in use: without it the branches differ.
    let mut still = stub.clone();
    still.levels[1].curves[7].variance = 0.0;
    assert!(!same(&g, &generate(&still)));
}

#[test]
fn fnv_geometry_fingerprint() {
    let g = generate(&Tree::parse(&sample()).unwrap());
    let mut hash = 0xcbf29ce484222325u64;
    let mut word = |v: u32| {
        for b in v.to_le_bytes() {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x100000001b3);
        }
    };
    for v in g
        .positions
        .iter()
        .chain(&g.normals)
        .flatten()
        .chain(g.uvs.iter().flatten())
        .chain(&g.crown)
    {
        word(v.to_bits());
    }
    for i in g.indices {
        word(i);
    }
    for l in g.leaves {
        word(l.map as u32);
        for v in l
            .position
            .into_iter()
            .chain(l.size)
            .chain(l.pivot)
            .chain(l.normal)
        {
            word(v.to_bits());
        }
    }
    assert_eq!(hash, 12421683067865844864);
}

#[test]
fn fnv_child_attachment_fraction_matches_base_bits() {
    // Regression for `R3-03`: computing `frac = (k + rng.f()) / n` before scaling by
    // `(last - first)` differs by 1 ULP in f32 from multiplying first. At seed 1 with a
    // straight 1-segment parent (length 1.0, freq 3.0, first 0.2, last 1.0), the base
    // implementation places child 0 at exact bit pattern 0x3ED6FEC2 (not 0x3ED6FEC3).
    let tree = Tree {
        seed: 1,
        levels: vec![
            Level {
                curves: std::array::from_fn(|k| match k {
                    4 => Curve::constant(1.0),
                    5 => Curve::constant(0.05),
                    6 => Curve::constant(1.0),
                    _ => Curve::constant(0.0),
                }),
                segments_along: 1,
                segments_around: 3,
                first: 0.2,
                last: 1.0,
                frequency: 3.0,
                ..Level::default()
            },
            Level {
                segments_along: 1,
                segments_around: 3,
                ..Level::default()
            },
        ],
        leaf_maps: vec![LeafMap {
            texture: "leaf.dds".into(),
            pivot: [0.5, 0.0],
            size: [0.1, 0.1],
            is_blossom: false,
            color: [1.0; 3],
            color_variance: 0.0,
        }],
        ..Tree::default()
    };
    let g = generate(&tree);
    assert_eq!(g.leaves.len(), 3);
    assert_eq!(
        g.leaves[0].position[2].to_bits(),
        0x3ED6_FEC2,
        "FNV child attachment Z drifted from base f32 bits: got 0x{:08X}",
        g.leaves[0].position[2].to_bits(),
    );
}

#[test]
fn mesh_is_independent_of_asset_names() {
    let bytes = sample();
    let files = std::collections::HashMap::from([("alpha.spt", &bytes), ("beta.spt", &bytes)]);
    let load = |name: &str| Tree::parse(files[name]).unwrap();
    let a = load("alpha.spt");
    let mut b = load("beta.spt");
    assert_eq!(generate::generate_tes4(&a), generate::generate_tes4(&b));
    assert_eq!(generate(&a), generate(&b));
    b.fronds.texture = "fronds.dds".into();
    b.bark_texture = "TreeDogwoodBark.tga".into();
    for m in &mut b.leaf_maps {
        m.texture = "other.dds".into();
    }
    assert_eq!(generate(&a), generate(&b));
    assert!(generate::generate_tes4_with_fronds(&a) == generate::generate_tes4_with_fronds(&b));
}

#[test]
fn truncated_recipes_are_safe() {
    let mut minimal = flat_bush();
    minimal.levels.clear();
    minimal.leaf_maps.clear();
    assert!(generate(&minimal).positions.is_empty());
    assert!(generate::generate_tes4(&minimal).positions.is_empty());
    let data = sample();
    for n in 0..data.len() {
        if let Ok(t) = Tree::parse(&data[..n]) {
            generate(&t);
            generate::generate_tes4_with_fronds(&t);
        }
    }
}

#[test]
fn installed_tes4_canopies() {
    let Some(data) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut models = std::collections::BTreeSet::new();
    let mut records = 0;
    let mut checked = 0;
    for archive in ["Oblivion - Meshes.bsa", "DLCShiveringIsles - Meshes.bsa"] {
        let mut bsa = fnv_bsa::Archive::open(std::path::Path::new(&data).join(archive)).unwrap();
        let files: Vec<_> = bsa
            .entries()
            .filter(|e| e.path().ends_with(".spt"))
            .map(|e| (e.path().to_ascii_lowercase(), e.record.clone()))
            .collect();
        for (path, record) in files {
            let name = path.rsplit(['/', '\\']).next().unwrap();
            assert!(models.insert(name.to_owned()));
            records += match name {
                "shrubvinemaplesu.spt"
                | "treesilverbirchforestsu.spt"
                | "treesugarmapleforestsu.spt" => 2,
                _ => 1,
            };
            let mut tree = Tree::parse(&bsa.extract(&record).unwrap()).unwrap();
            tree.align_tes4_leaf_rows();
            assert!(!tree.fronds.enabled, "{name}: all vanilla/SI .spt files have 13007=0");
            let (g, strips) = generate::generate_tes4_with_fronds(&tree);
            assert!(strips.indices.is_empty(), "{name}: disabled fronds must emit no strips");
            assert_eq!(g, generate::generate_tes4(&tree));
            assert_eq!(g.positions.len(), g.normals.len());
            assert_eq!(g.positions.len(), g.uvs.len());
            assert!(g.positions.iter().flatten().all(|v| v.is_finite()));
            assert!(g.normals.iter().flatten().all(|v| v.is_finite()));
            assert!(g.uvs.iter().flatten().all(|v| v.is_finite()));
            assert!(g.indices.iter().all(|&i| (i as usize) < g.positions.len()));
            assert!(g.width().is_finite() && g.top().is_finite() && g.top() > 0.0, "{name}");

            let world_scale = 10.0 * tree.size;
            let frame = Geometry { positions: g.positions.clone(), ..Default::default() };
            let wood_h = frame.top() * world_scale;
            let wood_w = frame.width() * world_scale;
            match name {
                "treedeodar.spt" => {
                    assert!((1200.0..=1600.0).contains(&wood_h), "{name} wood_h={wood_h}");
                    assert!((700.0..=1000.0).contains(&wood_w), "{name} wood_w={wood_w}");
                    assert!((100..=260).contains(&g.leaves.len()), "{name} leaves={}", g.leaves.len());
                    checked += 1;
                }
                "treeredwoodlarge.spt" => {
                    assert!((2000.0..=3200.0).contains(&wood_h), "{name} wood_h={wood_h}");
                    assert!((550.0..=950.0).contains(&wood_w), "{name} wood_w={wood_w}");
                    assert!((220..=550).contains(&g.leaves.len()), "{name} leaves={}", g.leaves.len());
                    checked += 1;
                }
                "treeenglishoakfreesu.spt" => {
                    assert!((850.0..=1350.0).contains(&wood_h), "{name} wood_h={wood_h}");
                    assert!((900.0..=1500.0).contains(&wood_w), "{name} wood_w={wood_w}");
                    assert!((1400..=2700).contains(&g.leaves.len()), "{name} leaves={}", g.leaves.len());
                    checked += 1;
                }
                "treesugarmapleforestsu.spt" => {
                    assert!((1100.0..=1700.0).contains(&wood_h), "{name} wood_h={wood_h}");
                    assert!((350.0..=750.0).contains(&wood_w), "{name} wood_w={wood_w}");
                    assert!((350..=800).contains(&g.leaves.len()), "{name} leaves={}", g.leaves.len());
                    checked += 1;
                }
                "treekvatchburnt.spt" => {
                    assert!((1100.0..=1600.0).contains(&wood_h), "{name} wood_h={wood_h}");
                    assert!(g.leaves.is_empty(), "{name} bare tree");
                    checked += 1;
                }
                "shrubboxwood.spt" => {
                    assert!((35.0..=95.0).contains(&wood_h), "{name} wood_h={wood_h}");
                    assert!((60..=220).contains(&g.leaves.len()), "{name} leaves={}", g.leaves.len());
                    checked += 1;
                }
                "dtree01.spt" => {
                    assert!((900.0..=1650.0).contains(&wood_h), "{name} wood_h={wood_h}");
                    assert!(g.leaves.is_empty(), "{name} bare SI tree");
                    checked += 1;
                }
                "maniatree01.spt" => {
                    assert!((1150.0..=1850.0).contains(&wood_h), "{name} wood_h={wood_h}");
                    assert!((150..=450).contains(&g.leaves.len()), "{name} leaves={}", g.leaves.len());
                    checked += 1;
                }
                _ => {}
            }
        }
    }
    assert_eq!((models.len(), records, checked), (139, 142, 8));
    eprintln!("canopies {:?}", (models.len(), records, checked));
}

#[test]
fn tes4_blades_follow_atlas_and_leave_wood_unchanged() {
    let mut tree = flat_bush();
    let uv = [0.75, 1.0, 0.25, 1.0, 0.25, 0.5, 0.75, 0.5];
    tree.fronds = FrondInfo {
        enabled: true,
        frond_type: 0,
        num_blades: 2,
        start_level: 1,
        length_segments: 6,
        width: 0.5,
        length: 1.0,
        uvs: vec![uv],
        ..Default::default()
    };
    let (wood, mesh) = generate::generate_tes4_with_fronds(&tree);
    assert_eq!(wood, generate::generate_tes4(&tree));
    assert_eq!(mesh.positions.len(), 2 * 7 * 3);
    assert_eq!(mesh.indices.len(), 2 * 6 * 2 * 6);
    assert_eq!(mesh.uvs[0], [0.25, 1.0]);
    assert_eq!(mesh.uvs[20], [0.75, 0.5]);
    assert_ne!(mesh.positions[0], mesh.positions[21]);
    tree.fronds.enabled = false;
    assert!(generate::generate_tes4_with_fronds(&tree).1.indices.is_empty());
}

#[test]
fn branch_curves_change_tes4_but_not_fallout() {
    let mut tree = flat_bush();

    let original = generate(&tree);
    let before = generate::generate_tes4(&tree);
    tree.levels[1].curves[1] = Curve::parse("BezierSpline 0.37 0.37 0 { 2 0 1 1 0 0 1 1 1 0 0 }").unwrap();
    assert_ne!(before.positions, generate::generate_tes4(&tree).positions);
    assert_eq!(original, generate(&tree));
}

#[test]
fn tes4_fitting_preserves_attachment_and_fallout_geometry() {
    let mut tree = flat_bush();
    tree.fronds = FrondInfo {
        enabled: true,
        frond_type: 0,
        start_level: 1,
        num_blades: 1,
        width: 0.5,
        length: 1.0,
        length_segments: 3,
        uvs: vec![[1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]],
        ..Default::default()
    };
    let fallout = generate(&tree);
    let (wood, strips) = generate::generate_tes4_with_fronds(&tree);
    assert!(!strips.indices.is_empty() && !wood.leaves.is_empty());
    // Arrange a common non-axis attachment on a wood vertex, the
    // middle column of a blade row and a leaf pivot before fitting.
    let mut wood = wood;
    let mut strips = strips;
    let anchor = [0.4, -0.25, 0.2];
    wood.positions[0] = anchor;
    strips.positions[1] = anchor;
    wood.leaves[0].position = anchor;
    let mut fitted = wood.clone();
    let mut blades = strips.clone();
    generate::fit_tes4_crown(&mut fitted, Some(&mut blades), &tree);
    let spread = fitted.positions[0][0] / anchor[0];
    assert!(spread > 0.0 && (spread - 1.0).abs() > 1e-3);
    let check = |[x, y, z]: [f32; 3], p: [f32; 3]| {
        assert!((x * spread - p[0]).abs() < 1e-6 && (y * spread - p[1]).abs() < 1e-6);
        assert_eq!(z, p[2]);
    };
    for (before, after) in [(&wood, &fitted), (&strips, &blades)] {
        assert_eq!(before.indices, after.indices);
        assert_eq!(before.uvs, after.uvs);
        assert_eq!(before.positions.len(), after.positions.len());
        for (&a, &b) in before.positions.iter().zip(&after.positions) {
            check(a, b);
        }
    }
    assert_eq!(fitted.positions[0], blades.positions[1]);
    assert_eq!(fitted.positions[0], fitted.leaves[0].position);
    assert_eq!(wood.leaves.len(), fitted.leaves.len());
    for (a, b) in wood.leaves.iter().zip(&fitted.leaves) {
        check(a.position, b.position);
        assert_eq!(a.pivot, b.pivot);
        assert_eq!(a.map, b.map);
        assert!(a.size[0] >= b.size[0] && a.size[1] >= b.size[1]);
    }
    assert_eq!(fallout, generate(&tree));
}

#[test]
fn crown_fit_uses_both_axes_and_primary_reach() {
    let mut tree = flat_bush();
    tree.leaf_uvs.push([0.0; 8]);
    let mut frame = generate(&tree);
    // Keep one wide axis fixed and vary the narrow one in isolation.
    frame.positions = vec![[0.0; 3], [0.6, 0.4, 0.8]];
    frame.normals = vec![[0.0, 0.0, 1.0]; 2];
    let fit = |tree: &Tree, mut geometry: Geometry| {
        generate::fit_tes4_crown(&mut geometry, None, tree);
        geometry.positions[1]
    };
    let original = fit(&tree, frame.clone());
    let mut narrower = frame.clone();
    narrower.positions[1][1] *= 0.5;
    assert_ne!(fit(&tree, narrower)[0], original[0]);
    let mut transposed = frame.clone();
    for p in &mut transposed.positions {
        p.swap(0, 1);
    }
    for leaf in &mut transposed.leaves {
        leaf.position.swap(0, 1);
    }
    let [x, y, z] = fit(&tree, transposed);
    assert_eq!([y, x, z], original);
    tree.levels[1].curves[4].max += 0.1;
    assert_ne!(fit(&tree, frame)[0], original[0]);
}

#[test]
fn tes4_flares_inflate_base_and_fade_above_len_dist_without_changing_fallout() {
    let mut tree = flat_bush();
    tree.levels[0].segments_along = 24;  // 6008 cross-section sides
    tree.levels[0].segments_around = 10; // 6009 axial length segments
    tree.levels[0].frequency = 0.0;
    tree.levels[0].curves[0] = Curve::constant(0.0);
    tree.levels[0].curves[1] = Curve::constant(0.0);
    tree.levels[0].curves[5] = Curve::constant(0.05);
    let fallout = generate(&tree);
    let plain = generate::generate_tes4(&tree);
    tree.levels[0].flare = FlareLevel {
        pack_exp: 1.0,
        count: 4,
        balance: 1.0,
        rad_infl_deg: 30.0,
        rad_infl_var: 0.0,
        rad_exp: 1.0,
        rad_dist: 0.8,
        rad_dist_var: 0.0,
        len_dist: 0.4,
        len_dist_var: 0.0,
        len_exp: 2.0,
    };
    let flared = generate::generate_tes4(&tree);
    let row = 25usize;
    let ring_max_r = |g: &Geometry, ring: usize| {
        g.positions[ring * row..(ring + 1) * row]
            .iter()
            .map(|p| p[0].hypot(p[1]))
            .fold(0.0f32, f32::max)
    };
    assert!(ring_max_r(&flared, 0) > ring_max_r(&plain, 0) * 1.5);
    assert!(ring_max_r(&flared, 2) > ring_max_r(&plain, 2) * 1.1);
    assert!((ring_max_r(&flared, 5) - ring_max_r(&plain, 5)).abs() < 1e-5);
    assert_eq!(fallout, generate(&tree));
}

#[test]
fn negative_secondary_reach_is_treated_as_zero() {
    let mut tree = flat_bush();
    tree.leaf_uvs.push([0.0; 8]);
    let frame = generate(&tree);
    assert!(!frame.leaves.is_empty());
    tree.levels.push(tree.levels[2].clone());
    tree.levels[0].curves[4].max = 0.05;
    tree.levels[0].last = 0.04;
    tree.levels[1].curves[7].variance = 15.0;
    let mut fit = |reach| {
        tree.levels[2].curves[4].max = reach;
        let mut g = frame.clone();
        generate::fit_tes4_crown(&mut g, None, &tree);
        assert!(g.positions.iter().flatten().all(|v| v.is_finite()));
        assert!(g.leaves.iter().flat_map(|l| l.position).all(f32::is_finite));
        g
    };
    assert_eq!(fit(-1.0), fit(0.0));
}

#[test]
fn zero_radius_forks_keep_positive_cards_after_taper() {
    let mut tree = flat_bush();
    // Three levels, short stem and fixed primary pitch select a nonzero taper.
    tree.levels[0].curves[4].min = 0.15;
    tree.levels[0].curves[4].max = 0.15;
    for level in &mut tree.levels {
        level.curves[5].min = 0.0;
        level.curves[5].max = 0.0;
        level.curves[5].variance = 0.0;
    }
    let g = generate::generate_tes4(&tree);
    assert!(g.positions.is_empty());
    assert!(!g.leaves.is_empty());
    for side in g.leaves.iter().flat_map(|leaf| leaf.size) {
        assert!(side.is_finite() && side > 0.0);
    }
}

#[test]
fn tes4_wind_weights_and_lod_budget_work_without_changing_fallout() {
    let mut tree = flat_bush();
    tree.levels[0].segments_along = 6;
    tree.levels[0].segments_around = 10;
    tree.levels[0].first = 0.3;
    tree.levels[0].last = 1.0;
    tree.levels[0].frequency = 20.0;
    tree.levels[0].curves[2] = Curve::constant(0.5);
    tree.levels[0].curves[3] = Curve::parse("BezierSpline 0 1 0 { 2 0 0 1 1 0.1 1 1 1 1 0.1 }").unwrap();
    tree.lod_max_volume = 1.0;
    tree.lod_min_volume = Some(0.35);

    let fnv = generate(&tree);
    assert!(fnv.wind_weights.is_empty());

    let lod0 = tes4::generate_tes4_tree(&tree, None);
    assert_eq!(lod0.wind_weights.len(), lod0.positions.len());
    // Trunk base (s = 0) stays anchored (`0.0`); trunk tip (ring 10) normalizes 0.5 / 0.25 = 2.0.
    let row = 7usize;
    assert_eq!(lod0.wind_weights[0], 0.0);
    let expected_tip = tes4::normalize_tes4_wind_weight(0.5);
    assert!(
        (lod0.wind_weights[10 * row] - expected_tip).abs() < 0.05,
        "tip wind={} expected {expected_tip}",
        lod0.wind_weights[10 * row]
    );

    let lod1 = tes4::generate_tes4_lod(&tree, tree.lod_min_volume.unwrap(), None);
    assert!(!lod1.indices.is_empty());
    assert!(lod1.indices.len() < lod0.indices.len(), "lod1={} lod0={}", lod1.indices.len(), lod0.indices.len());
    assert_eq!(lod1.positions[0], lod0.positions[0]);
}

#[test]
fn tes4_extruded_fronds_explicit_collision_parse_and_blossoms() {
    let mut tree = flat_bush();
    tree.size = 160.0;
    tree.levels[0].curves[4] = Curve::constant(0.6);
    tree.levels[0].curves[5] = Curve::constant(0.04);

    // Explicit 12002 sphere + 12003 capsule parse cleanly into Tree fields.
    let mut f = File::default();
    f.str(1000, "__IdvSpt_02_")
        .level([0.6, 0.6], 0.04, [-90.0, -90.0], 0.0)
        .level([0.0, 0.0], 0.001, [90.0, 90.0], 0.0)
        .tag(12000)
        .floats(12002, &[0.0, 0.0, 34.5, 27.8])
        .floats(12003, &[0.0, 0.0, 0.0, 2.3, 14.0])
        .floats(12002, &[f32::NAN, 0.0, 1.0, 2.0])
        .tag(12001);
    let parsed_col = Tree::parse(&f.0).unwrap();
    assert_eq!(parsed_col.collision_spheres, vec![[0.0, 0.0, 34.5, 27.8]]);
    assert_eq!(parsed_col.collision_capsules, vec![[0.0, 0.0, 0.0, 2.3, 14.0]]);

    // Extruded frond (13003 == 1) emits a 4-sided tube with wind weights.
    tree.fronds = FrondInfo {
        enabled: true,
        frond_type: 1,
        num_blades: 1,
        start_level: 1,
        length_segments: 4,
        width: 0.4,
        length: 0.8,
        uvs: vec![[1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]],
        ..Default::default()
    };
    let (_, extruded) = generate::generate_tes4_with_fronds(&tree);
    assert_eq!(extruded.positions.len(), 5 * 5);
    assert_eq!(extruded.wind_weights.len(), extruded.positions.len());
    assert_eq!(extruded.indices.len(), 4 * 4 * 6);

    // Blossom distribution (4000 / 3000 / 3002): `3000` (`BlossomDist`) is the branch
    // fraction where outer-tip blossoms start (`u >= blossom_dist`).
    tree.leaf_maps.push(LeafMap {
        texture: "blossom.tga".into(),
        pivot: [0.5, 0.5],
        size: [0.06, 0.06],
        is_blossom: true,
        color: [1.0; 3],
        color_variance: 0.1,
    });
    tree.blossom_dist = 1.0;
    tree.blossom_weight = 1.0;
    let g_none = tes4::generate_tes4_tree(&tree, None);
    assert!(g_none.leaves.iter().all(|l| l.map == 0));
    tree.blossom_dist = 0.0;
    tree.blossom_weight = 1.0;
    let g_all = tes4::generate_tes4_tree(&tree, None);
    assert!(g_all.leaves.iter().all(|l| l.map == 1));
    // Outer-tip blossoms (`0.9`, `0.5`) with small 0.06 blossom cards must NOT starve larger
    // regular foliage cards during asymmetric collision pruning!
    tree.leaf_collision = 2;
    tree.leaf_tolerance = 0.30;
    tree.blossom_dist = 0.90;
    tree.blossom_weight = 0.50;
    let g_mixed = tes4::generate_tes4_tree(&tree, None);
    let reg_area: f32 = g_mixed.leaves.iter().filter(|l| l.map == 0).map(|l| l.size[0] * l.size[1]).sum();
    let bls_area: f32 = g_mixed.leaves.iter().filter(|l| l.map == 1).map(|l| l.size[0] * l.size[1]).sum();
    assert!(reg_area > bls_area * 2.0, "regular leaves must dominate outer-tip blossom shrub: reg={reg_area} bls={bls_area}");
}

#[test]
fn tes4_smooth_gravity_preserves_organic_upper_curve_without_vertical_clamping() {
    // High-gravity 22-segment candelabra limb (`grav = 1.0, gp = [0.43..1.0], dist = 30 deg`):
    // smooth gravity before disturbance must keep natural upper-tip bends instead of snapping
    // straight to exact 0.0 deg vertical arrows.
    let mut tree = flat_bush();
    tree.levels[0].segments_around = 20;
    tree.levels[0].frequency = 10.0;
    tree.levels[1].segments_around = 22;
    tree.levels[1].frequency = 0.0;
    tree.levels[1].curves[0] = Curve {
        min: 0.0,
        max: 1.0,
        variance: 30.0,
        points: vec![[0.0, 0.0, 1.0, 0.0, 0.1], [1.0, 1.0, 1.0, 0.0, 0.1]],
    };
    tree.levels[1].curves[1] = Curve::constant(1.0);
    tree.levels[1].gravity_profile = Curve {
        min: 0.43,
        max: 1.0,
        variance: 0.0,
        points: vec![[0.0, 0.0, 1.0, 0.0, 0.1], [1.0, 1.0, 1.0, 0.0, 0.1]],
    };
    let g = tes4::generate_tes4_tree(&tree, None);
    let l0_verts = ((tree.levels[0].segments_along + 1) * (tree.levels[0].segments_around + 1)) as usize;
    let sides1 = tree.levels[1].segments_along as usize;
    let row1 = sides1 + 1;
    let segs1 = tree.levels[1].segments_around as usize;
    let mut max_tip_tilt_deg = 0.0f32;
    let mut off = l0_verts;
    while off + (segs1 + 1) * row1 <= g.positions.len() {
        let ring_ctr = |seg: usize| -> [f32; 3] {
            let mut sum = [0.0f32; 3];
            for k in 0..sides1 {
                let p = g.positions[off + seg * row1 + k];
                sum[0] += p[0];
                sum[1] += p[1];
                sum[2] += p[2];
            }
            [sum[0] / sides1 as f32, sum[1] / sides1 as f32, sum[2] / sides1 as f32]
        };
        let a = ring_ctr(segs1 - 1);
        let b = ring_ctr(segs1);
        let d = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if len > 1e-6 {
            let th = (d[2] / len).clamp(-1.0, 1.0).acos().to_degrees();
            max_tip_tilt_deg = max_tip_tilt_deg.max(th);
        }
        off += (segs1 + 1) * row1;
    }
    assert!(
        max_tip_tilt_deg > 5.0 && max_tip_tilt_deg < 70.0,
        "expected organic curved upper tips (5..70 deg), got max_tip_tilt_deg={max_tip_tilt_deg:.2}"
    );
}

#[test]
fn tes4_asymmetric_collision_and_per_bough_normals_and_color_variance() {
    let mut tree = flat_bush();
    tree.levels[0].frequency = 30.0;
    tree.levels[1].frequency = 80.0;
    tree.leaf_collision = 2;
    tree.leaf_tolerance = 0.30;
    tree.leaf_maps = vec![
        LeafMap {
            texture: "big.tga".into(),
            pivot: [0.5, 0.5],
            size: [0.24, 0.14],
            is_blossom: false,
            color: [1.0; 3],
            color_variance: 0.15,
        },
        LeafMap {
            texture: "small.tga".into(),
            pivot: [0.5, 0.5],
            size: [0.08, 0.06],
            is_blossom: false,
            color: [1.0; 3],
            color_variance: 0.20,
        },
    ];
    // Asymmetric candidate collision (`|p_cand - p_kept| < di`) naturally keeps mostly
    // fine outer sprays (map 1) instead of letting huge filler cards dominate.
    tree.leaf_lighting_style = 0;
    let g_bough = tes4::generate_tes4_tree(&tree, None);
    let n_big = g_bough.leaves.iter().filter(|l| l.map == 0).count();
    let n_small = g_bough.leaves.iter().filter(|l| l.map == 1).count();
    assert!(n_small > n_big * 3, "expected fine sprays to outnumber huge cards: small={n_small} big={n_big}");
    // Per-bough normals (3001 == 0) include genuine downward-facing underside leaves (nz < 0)
    // as well as sunlit top leaves (nz > 0.5).
    assert!(g_bough.leaves.iter().any(|l| l.normal[2] < -0.1));
    assert!(g_bough.leaves.iter().any(|l| l.normal[2] > 0.5));
    // Whole-tree dome (3001 == 1) differs from per-bough normals while preserving positions.
    tree.leaf_lighting_style = 1;
    let g_dome = tes4::generate_tes4_tree(&tree, None);
    assert_eq!(g_dome.leaves.len(), g_bough.leaves.len());
    assert!(g_dome.leaves.iter().zip(&g_bough.leaves).any(|(a, b)| (a.normal[2] - b.normal[2]).abs() > 0.2));
}

#[test]
fn dormant_leaf_maps_do_not_change_a_bare_skeleton() {
    let mut tree = flat_bush();
    tree.levels[1].frequency = 0.0;
    tree.levels[0].curves[0].variance = 25.0;
    let mapped = generate::generate_tes4(&tree);
    assert!(mapped.leaves.is_empty() && !mapped.positions.is_empty());
    tree.leaf_maps.clear();
    let bare = generate::generate_tes4(&tree);
    assert!(bare == mapped);
}

#[test]
fn lateral_forks_share_the_supporting_radius() {
    let mut tree = flat_bush();
    tree.levels[0].segments_along = 8; // 6008 cross-section sides (even for antipodal check)
    tree.levels[0].segments_around = 6; // 6009 length segments
    tree.levels[0].first = 0.2;
    tree.levels[0].last = 0.2;
    tree.levels[0].frequency = 40.0;
    tree.levels[0].curves[5].min = 0.01;
    tree.levels[0].curves[5].max = 0.01;
    tree.levels[1].segments_along = 8; // 6008 cross-section sides
    tree.levels[1].curves[5] = Curve::constant(0.20); // oversized request clamped by parent radius
    let first = ((tree.levels[0].segments_along + 1) * (tree.levels[0].segments_around + 1)) as usize;
    let sides = tree.levels[1].segments_along as usize;
    let wood = generate::generate_tes4(&tree);
    let a = wood.positions[first];
    let b = wood.positions[first + sides / 2];
    let radius = (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt() / 2.0;
    let parent_local_r = 0.01 * tree.levels[0].taper().y(0.2);
    // Replaces the earlier pre-probe `12 * r^2 <= R^2` sibling-area split heuristic with
    // the SpeedTree 4.x per-child cap (`<= 0.85 * parent_local_r`, speedtree.md).
    assert!(radius > 0.001, "expected non-degenerate child radius, got {radius}");
    assert!(
        radius <= 0.85 * parent_local_r + 1e-5,
        "child radius {radius} exceeded 0.85 * parent_local_r ({})",
        0.85 * parent_local_r
    );
}

#[test]
fn tes4_bark_uvs_absolute_relative_fractional_size_and_serialized_twist() {
    let build_uv_spt = |size: Option<f32>, u_abs: u8, v_abs: u8, u_rep: f32, v_rep: f32, twist: f32| -> Tree {
        let mut f = File::default();
        f.str(1000, "__IdvSpt_02_").u32(2005, 42);
        if let Some(sz) = size {
            f.f32(2006, sz);
        }
        // Trunk level serialized with exact 6008/6009/6013-6016 tags.
        f.tag(1016);
        for t in 6000..=6007 {
            let s = match t {
                6004 => "BezierSpline 1 1 0 { 1 0 1 1 0 0 }",
                6005 => "BezierSpline 0.05 0.05 0 { 1 0 1 1 0 0 }",
                6006 => "BezierSpline 1 1 0 { 1 0 1 1 0 0 }",
                6007 => "BezierSpline -90 -90 0 { 1 0 1 1 0 0 }",
                _ => "BezierSpline 0 0 0 { 1 0 1 1 0 0 }",
            };
            f.str(t, s);
        }
        f.u32(6008, 8).u32(6009, 10).f32(6010, 0.0).f32(6011, 1.0).f32(6012, 0.0);
        f.f32(6013, u_rep).f32(6014, v_rep).u8(6015, u_abs).u8(6016, v_abs);
        f.tag(1017);
        f.level([0.0, 0.0], 0.001, [90.0, 90.0], 0.0);
        // Serialized 15000..15001 texture extra block carrying 15002 (rand_v) and 15003 (twist).
        f.tag(15000).u8(15002, 0).f32(15003, twist).tag(15001);
        Tree::parse(&f.0).unwrap()
    };

    // 1. Nominal size = 100.0, relative U (`6015 = 0`) -> `2*pi*(0.05*100*10) = 314.159` (no 64 cap).
    let rel_nom = tes4::generate_tes4_tree(&build_uv_spt(Some(100.0), 0, 0, 1.0, 2.0, 0.0), None);
    let expected_nom = std::f32::consts::TAU * 50.0;
    assert!((rel_nom.uvs[8][0] - rel_nom.uvs[0][0] - expected_nom).abs() < 0.05);
    assert!((rel_nom.uvs[10 * 9][1] - rel_nom.uvs[0][1] + 2.0).abs() < 1e-4);

    // 2. Fractional positive size = 0.5 (`R2-12`): NOT clamped up to 1.0 -> `2*pi*(0.05*0.5*10) = 1.5708`.
    let rel_frac = tes4::generate_tes4_tree(&build_uv_spt(Some(0.5), 0, 0, 1.0, 2.0, 0.0), None);
    let expected_frac = std::f32::consts::TAU * 0.25;
    assert!(
        (rel_frac.uvs[8][0] - rel_frac.uvs[0][0] - expected_frac).abs() < 1e-3,
        "fractional size U span={}, expected {expected_frac}",
        rel_frac.uvs[8][0] - rel_frac.uvs[0][0]
    );

    // 3. Missing 2006 (`size = 0.0`) falls back cleanly to safe_size = 1.0 -> `2*pi*0.5 = 3.1416`.
    let rel_missing = tes4::generate_tes4_tree(&build_uv_spt(None, 0, 0, 1.0, 2.0, 0.0), None);
    let expected_missing = std::f32::consts::TAU * 0.5;
    assert!((rel_missing.uvs[8][0] - rel_missing.uvs[0][0] - expected_missing).abs() < 1e-3);

    // 4. Serialized absolute U (`6015 = 1`) + `15003 = 2.0` -> exact U span 3.0 and -2.0 axial twist.
    let abs = tes4::generate_tes4_tree(&build_uv_spt(Some(100.0), 1, 1, 3.0, 5.0, 2.0), None);
    assert!((abs.uvs[8][0] - abs.uvs[0][0] - 3.0).abs() < 1e-4);
    assert!((abs.uvs[10 * 9][0] - abs.uvs[0][0] + 2.0).abs() < 1e-4);
    assert!((abs.uvs[10 * 9][1] - abs.uvs[0][1] + 5.0).abs() < 1e-4);
}

#[test]
fn tes4_wind_weights_match_trunk_across_saturation_boundary_and_respect_zero() {
    // R2-06 saturation-crossing counterexample: 1-segment trunk with ring 0 raw weight 0.0
    // and ring 1 raw weight 1.0 (normalized to 2.5 clamp). A child/frond/leaf attached at
    // midpoint t = 0.5 MUST inherit 0.5 * (0.0 + 2.5) = 1.25 — identical to GPU-interpolated
    // trunk midpoint displacement (not pre-clamp 0.5 -> 2.0!).
    let mut sat = flat_bush();
    sat.levels[0].segments_along = 4;
    sat.levels[0].segments_around = 1; // single trunk segment -> rings at s=0 and s=1
    sat.levels[0].first = 0.5;
    sat.levels[0].last = 0.5;
    sat.levels[0].frequency = 10.0;
    sat.levels[0].curves[2] = Curve::constant(1.0); // raw tip weight 1.0 -> saturates 2.5 clamp
    sat.levels[0].curves[3] = Curve::constant(1.0);
    sat.levels[1].segments_along = 4;
    sat.levels[1].segments_around = 2;
    sat.levels[1].frequency = 10.0;
    sat.fronds = FrondInfo {
        enabled: true,
        frond_type: 0,
        num_blades: 1,
        start_level: 2,
        length_segments: 2,
        width: 0.4,
        length: 0.8,
        uvs: vec![[1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]],
        ..Default::default()
    };
    let (sat_wood, sat_fronds) = generate::generate_tes4_with_fronds(&sat);
    let trunk_ring0_w = sat_wood.wind_weights[0];
    let trunk_ring1_w = sat_wood.wind_weights[5];
    assert!((trunk_ring0_w - 0.0).abs() < 1e-5);
    assert!((trunk_ring1_w - tes4::TES4_WIND_WEIGHT_MAX).abs() < 1e-5);
    let expected_mid = 0.5 * (trunk_ring0_w + trunk_ring1_w);
    // Child vertices start after the 10 trunk vertices ((4+1)*(1+1)).
    assert!(sat_wood.wind_weights.len() > 10);
    assert!(
        sat_wood.wind_weights[10..].iter().all(|&w| (w - expected_mid).abs() < 1e-5),
        "child branch weights must equal interpolated saturated trunk weight {expected_mid}"
    );
    assert!(
        !sat_fronds.wind_weights.is_empty()
            && sat_fronds.wind_weights.iter().all(|&w| (w - expected_mid).abs() < 1e-5),
        "frond weights must equal interpolated saturated trunk weight {expected_mid}"
    );
    assert!(
        !sat_wood.leaves.is_empty()
            && sat_wood.leaves.iter().all(|l| (l.wind_weight - expected_mid).abs() < 1e-5),
        "leaf weights must equal interpolated saturated trunk weight {expected_mid}"
    );

    // Explicit 0.0 trunk flexibility keeps bark, fronds, AND leaves at exact 0.0.
    sat.levels[0].curves[2] = Curve::constant(0.0);
    let (rigid_wood, rigid_fronds) = generate::generate_tes4_with_fronds(&sat);
    assert!(rigid_wood.wind_weights.iter().all(|&w| w == 0.0));
    assert!(rigid_fronds.wind_weights.iter().all(|&w| w == 0.0));
    assert!(rigid_wood.leaves.iter().all(|l| l.wind_weight == 0.0));
}

#[test]
fn parses_zero_one_and_multiple_frond_descriptors_and_cycles_extrusion_uvs() {
    let build_with_descs = |descs: &[(&str, f32, f32)]| -> Vec<u8> {
        let mut f = File::default();
        f.str(1000, "__IdvSpt_02_")
            .u32(2005, 77)
            .level([0.5, 0.5], 0.02, [-90.0, -90.0], 10.0)
            .level([0.3, 0.3], 0.01, [45.0, 45.0], 0.0)
            .level([0.0, 0.0], 0.001, [90.0, 90.0], 0.0)
            .tag(10000)
            .tag(10003);
        f.0.extend(2u32.to_le_bytes());
        for v in [0.5f32, 1.0, 0.0, 1.0, 0.0, 0.0, 0.5, 0.0, 1.0, 1.0, 0.5, 1.0, 0.5, 0.0, 1.0, 0.0] {
            f.0.extend(v.to_le_bytes());
        }
        f.tag(10001)
            .tag(13000)
            .u32(13002, 2)
            .u32(13003, 1) // extrusion
            .u32(13004, 1)
            .u32(13006, 5) // 5 steps -> (4+1)*(5+1)=30 verts/branch (divisible by 2!)
            .u8(13007, 1);
        for &(tex, w, l) in descs {
            f.tag(14000).str(14002, tex).f32(14003, w).f32(14004, l).tag(14001);
        }
        f.tag(13001);
        f.0
    };

    // 0 descriptors parses cleanly without rejecting 13001.
    let t0 = Tree::parse(&build_with_descs(&[])).unwrap();
    assert!(t0.fronds.enabled && t0.fronds.descriptors.is_empty());

    // 1 descriptor parses cleanly.
    let t1 = Tree::parse(&build_with_descs(&[("a.dds", 0.4, 0.8)])).unwrap();
    assert_eq!(t1.fronds.descriptors.len(), 1);
    assert_eq!(t1.fronds.texture, "a.dds");

    // 2 descriptors parse cleanly AND extrusion fronds cycle across BOTH UV cells even when
    // per-branch vertex count (30) is divisible by uvs.len() (2).
    let t2 = Tree::parse(&build_with_descs(&[("a.dds", 0.4, 0.8), ("b.dds", 0.6, 0.9)])).unwrap();
    assert_eq!(t2.fronds.descriptors.len(), 2);
    assert_eq!(t2.fronds.descriptors[1].texture, "b.dds");
    let (_, ext) = generate::generate_tes4_with_fronds(&t2);
    assert!(ext.positions.len() >= 60, "expected >= 2 extruded frond branches");
    let has_left_half = ext.uvs.iter().any(|uv| uv[0] < 0.25);
    let has_right_half = ext.uvs.iter().any(|uv| uv[0] > 0.75);
    assert!(has_left_half && has_right_half, "extrusion fronds must cycle across distinct atlas cells");

    // Unknown frond style (`13003 = 2`) fails closed and emits zero geometry (`R2-15`).
    let mut unk = t2.clone();
    unk.fronds.frond_type = 2;
    let (_, unk_fronds) = generate::generate_tes4_with_fronds(&unk);
    assert!(unk_fronds.positions.is_empty() && unk_fronds.indices.is_empty());
}

#[test]
fn malformed_6017_still_parses_for_legacy_fallout_compatibility() {
    let mut f = File::default();
    f.str(1000, "__IdvSpt_02_").u32(2005, 99);
    for len in [[0.4, 0.4], [0.2, 0.2]] {
        f.tag(1016);
        for t in 6000..=6007 {
            let (lo, hi) = if t == 6004 { (len[0], len[1]) } else { (0.0, 1.0) };
            f.str(t, &format!("BezierSpline {lo} {hi} 0 {{ 1 0 1 1 0 0 }}"));
        }
        f.u32(6008, 4).u32(6009, 4).f32(6010, 0.0).f32(6011, 1.0).f32(6012, 5.0);
        f.f32(6013, 1.0).f32(6014, 1.0).u8(6015, 1).u8(6016, 1);
        f.str(6017, "corrupt-or-empty-legacy-6017");
        f.tag(1017);
    }
    let tree = Tree::parse(&f.0).expect("legacy recipes with malformed 6017 must still parse");
    assert_eq!(tree.levels[0].gravity_profile, Curve::constant(1.0));
    let fnv = generate(&tree);
    assert!(!fnv.positions.is_empty());
}

#[test]
fn tes4_lod_pruning_preserves_trunk_and_parent_ancestry() {
    let mut f = File::default();
    f.str(1000, "__IdvSpt_02_").u32(2005, 17).f32(2006, 100.0);
    // Tiny trunk, tiny L1 limb, huge L2 limb (larger area than both trunk and L1!).
    f.level([0.1, 0.1], 0.01, [-90.0, -90.0], 10.0)
        .level([0.1, 0.1], 0.008, [45.0, 45.0], 10.0)
        .level([0.9, 0.9], 0.007, [45.0, 45.0], 0.0)
        .level([0.0, 0.0], 0.001, [90.0, 90.0], 0.0);
    let mut tree = Tree::parse(&f.0).unwrap();
    for lv in &mut tree.levels {
        lv.segments_along = 4;
        lv.segments_around = 2;
        lv.first = 0.5;
        lv.last = 0.5;
        lv.curves[0] = Curve::constant(0.0);
        lv.curves[1] = Curve::constant(0.0);
        lv.curves[6] = Curve::constant(1.0);
    }
    let trunk_verts = 5 * 3;
    let full = tes4::generate_tes4_lod(&tree, 1.0, None);
    assert_eq!(full.positions.len(), 3 * trunk_verts, "fixture has trunk + L1 + L2");

    // Even at vol_budget = 0.0, the trunk (starting at origin) is preserved.
    let trunk_only = tes4::generate_tes4_lod(&tree, 0.0, None);
    assert_eq!(trunk_only.positions.len(), trunk_verts);
    assert!(trunk_only.positions[0][2].abs() < 1e-4);

    // At vol_budget = 0.50, trunk (~13% area) < 50%, so the huge L2 limb (~77% area) is
    // selected and MUST also retain its tiny L1 parent (~10% area) rather than orphaning L2.
    let mid = tes4::generate_tes4_lod(&tree, 0.50, None);
    assert_eq!(mid.positions.len(), 3 * trunk_verts, "kept L2 limb must retain L1 parent and trunk");

    // R2-13 vertex-budget emission ancestry check: give L1 high segment count (25*5 = 125 verts)
    // and L2 tiny segment count (4*2 = 8 verts), with vertex cap = trunk(15) + 40 = 55.
    // L1 exceeds the cap and is skipped -> L2 MUST also be skipped (no orphaned child or frond!).
    let mut capped = tree.clone();
    capped.levels[1].segments_along = 24;
    capped.levels[1].segments_around = 4; // 25 * 5 = 125 verts (exceeds cap!)
    capped.levels[2].segments_along = 3;
    capped.levels[2].segments_around = 1; // 4 * 2 = 8 verts (would fit if orphaned!)
    capped.fronds = FrondInfo {
        enabled: true,
        frond_type: 0,
        num_blades: 1,
        start_level: 2,
        length_segments: 2,
        width: 0.4,
        length: 0.8,
        uvs: vec![[1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]],
        ..Default::default()
    };
    let mut fronds_out = Geometry::default();
    let g_cap = tes4::generate_tes4_lod_with_vertex_cap(&capped, 1.0, trunk_verts + 40, Some(&mut fronds_out));
    assert_eq!(g_cap.positions.len(), trunk_verts, "skipped L1 parent must not orphan L2 child");
    assert!(fronds_out.positions.is_empty(), "skipped L1 parent must not emit fronds");
}

#[test]
fn tes4_malformed_inputs_nonfinite_uvs_and_overflow_never_emit_nonfinite_geometry() {
    assert!(Curve::parse("BezierSpline NaN 1 0 { 1 0 1 1 0 0 }").is_err());
    assert!(Curve::parse("BezierSpline 0 inf 0 { 1 0 1 1 0 0 }").is_err());

    // Serialized NaN/Inf AND extreme finite UVs in 10002 leaf UVs and 10003 frond UVs
    // are sanitized with the same bounded `atlas_uv_quad_valid` policy (`R2-07`, `R3-04`, `R3-10`).
    let mut raw = File::default();
    raw.str(1000, "__IdvSpt_02_")
        .u32(2005, 5)
        .level([0.5, 0.5], 0.02, [-90.0, -90.0], 5.0)
        .level([0.0, 0.0], 0.001, [90.0, 90.0], 0.0)
        .tag(10000)
        .tag(10002);
    raw.0.extend(2u32.to_le_bytes());
    for v in [f32::NAN, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0] {
        raw.0.extend(v.to_le_bytes());
    }
    for v in [1.0e20f32, -1.0e20, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0] {
        raw.0.extend(v.to_le_bytes());
    }
    raw.tag(10003);
    raw.0.extend(2u32.to_le_bytes());
    for v in [f32::INFINITY, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0] {
        raw.0.extend(v.to_le_bytes());
    }
    for v in [1.0e20f32, -1.0e20, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0] {
        raw.0.extend(v.to_le_bytes());
    }
    raw.tag(10001);
    let mut parsed_uv = Tree::parse(&raw.0).unwrap();
    assert_eq!(parsed_uv.leaf_uvs.len(), 2);
    assert!(parsed_uv.leaf_uvs.iter().all(atlas_uv_quad_valid));
    assert_eq!(parsed_uv.fronds.uvs.len(), 2);
    assert!(!parsed_uv.fronds.has_valid_uvs());
    assert!(parsed_uv.fronds.valid_uv(0).is_none() && parsed_uv.fronds.valid_uv(1).is_none());
    parsed_uv.align_tes4_leaf_rows();
    assert!(parsed_uv.leaf_uvs.iter().all(atlas_uv_quad_valid));

    // Three frond descriptors with a deliberately invalid MIDDLE 10003 UV quad (`R3-10`):
    // slot 0 uses desc 0 + uv 0, slot 1 is skipped cleanly, and slot 2 keeps desc 2 + uv 2
    // with zero descriptor-to-UV alignment shift!
    let mut fraw = File::default();
    fraw.str(1000, "__IdvSpt_02_")
        .u32(2005, 11)
        .f32(2006, 20.0)
        .level([1.0, 1.0], 0.05, [-90.0, -90.0], 0.0)
        .level([0.0, 0.0], 0.001, [90.0, 90.0], 0.0)
        .tag(10000)
        .tag(10003);
    fraw.0.extend(3u32.to_le_bytes());
    let uv0 = [0.25f32, 1.0, 0.0, 1.0, 0.0, 0.0, 0.25, 0.0];
    let uv1_bad = [1.0e20f32, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0];
    let uv2 = [1.0f32, 1.0, 0.75, 1.0, 0.75, 0.0, 1.0, 0.0];
    for q in [uv0, uv1_bad, uv2] {
        for v in q {
            fraw.0.extend(v.to_le_bytes());
        }
    }
    fraw.tag(10001)
        .tag(13000)
        .u32(13002, 1)
        .u32(13003, 0)
        .u32(13004, 3)
        .u32(13006, 2);
    fraw.tag(13007);
    fraw.0.push(1);
    for (tex, w, l) in [("d0.dds", 0.2f32, 0.4f32), ("d1_bad.dds", 0.6, 0.8), ("d2.dds", 1.0, 1.2)] {
        fraw.tag(14000).str(14002, tex).f32(14003, w).f32(14004, l).tag(14001);
    }
    fraw.tag(13001);
    let ftree = Tree::parse(&fraw.0).unwrap();
    assert_eq!(ftree.fronds.descriptors.len(), 3);
    assert_eq!(ftree.fronds.uvs.len(), 3);
    assert_eq!(ftree.fronds.uv_valid, vec![true, false, true]);
    let mut fstrips = Geometry::default();
    let _ = tes4::generate_tes4_tree(&ftree, Some(&mut fstrips));
    // 2 valid blades × 3 columns × (2 + 1) steps = 18 vertices (middle blade skipped cleanly).
    assert_eq!(fstrips.positions.len(), 18);
    let blade0_uvs = &fstrips.uvs[0..9];
    let blade2_uvs = &fstrips.uvs[9..18];
    assert!(blade0_uvs.iter().all(|uv| uv[0] >= -1e-4 && uv[0] <= 0.25 + 1e-4));
    assert!(blade2_uvs.iter().all(|uv| uv[0] >= 0.75 - 1e-4 && uv[0] <= 1.0 + 1e-4));
    // Verify blade 2 used descriptor 2's length (1.2) rather than descriptor 1's (0.8) or 0's (0.4):
    let z_max = |pts: &[[f32; 3]]| pts.iter().map(|p| p[2]).fold(0.0f32, f32::max);
    assert!(z_max(&fstrips.positions[9..18]) > z_max(&fstrips.positions[0..9]) * 2.5);

    // R4-05: Finite multi-tile leaf UVs (e.g. 0..3 for repeated mapping) remain preserved verbatim!
    let mut mt = File::default();
    mt.str(1000, "__IdvSpt_02_")
        .u32(2005, 7)
        .level([0.5, 0.5], 0.02, [-90.0, -90.0], 5.0)
        .level([0.0, 0.0], 0.001, [90.0, 90.0], 0.0)
        .tag(10000)
        .tag(10002);
    mt.0.extend(1u32.to_le_bytes());
    let multi_tile_quad = [3.0f32, 2.0, 0.0, 2.0, 0.0, 0.0, 3.0, 0.0];
    for v in multi_tile_quad {
        mt.0.extend(v.to_le_bytes());
    }
    mt.tag(10001);
    let parsed_mt = Tree::parse(&mt.0).unwrap();
    assert_eq!(parsed_mt.leaf_uvs, vec![multi_tile_quad]);

    // R4-06 + R5-02: Large invalid 10003 prefix (4096 invalid entries + 1 valid tail) on a
    // multi-branch tree evaluates atlas-wide `has_valid_uvs()` EXACTLY ONCE outside the branch
    // loop (not per branch or per emitted frond), while skipping invalid slots cleanly.
    let mut big_fr = flat_bush();
    big_fr.fronds = ftree.fronds.clone();
    big_fr.fronds.start_level = 2; // attach on all level-1 child branches
    big_fr.fronds.uvs = vec![[0.0; 8]; 4096];
    big_fr.fronds.uv_valid = vec![false; 4096];
    big_fr.fronds.uvs.push(uv0);
    big_fr.fronds.uv_valid.push(true);
    big_fr.fronds.num_blades = 1;
    assert!(big_fr.fronds.has_valid_uvs());
    assert!(big_fr.fronds.valid_uv(0).is_none());
    assert_eq!(big_fr.fronds.valid_uv(4096), Some(uv0));
    FROND_HAS_VALID_UVS_CALLS.with(|c| c.set(0));
    let mut big_strips = Geometry::default();
    let g_big = tes4::generate_tes4_tree(&big_fr, Some(&mut big_strips));
    assert!(g_big.positions.len() > 200, "multi-branch fixture must emit multiple branches");
    assert_eq!(
        FROND_HAS_VALID_UVS_CALLS.with(|c| c.get()),
        1,
        "has_valid_uvs() must run once per generation, never per branch",
    );
    assert!(big_strips.positions.is_empty());

    // Finite arithmetic overflow cases (extreme flex, twist, repeat, length, pivots).
    let mut tree = flat_bush();
    tree.size = f32::NAN;
    tree.levels[0].first = f32::NAN;
    tree.levels[0].last = f32::NAN;
    tree.levels[0].frequency = 50.0;
    tree.levels[0].curves[2] = Curve::constant(1.0e38);
    tree.levels[0].texture_repeat = [1.0e38, 1.0e38];
    tree.levels[0].tex_twist = -1.0e38;
    tree.levels[1].first = f32::INFINITY;
    tree.levels[1].last = f32::NEG_INFINITY;
    tree.levels[1].curves[4] = Curve::constant(1.0e38);
    tree.leaf_collision = 2;
    tree.leaf_tolerance = 0.3;
    tree.leaf_maps[0].pivot = [1.0e38, -1.0e38];
    tree.leaf_maps[0].size = [1.0e38, 0.2];
    let g = tes4::generate_tes4_tree(&tree, None);
    assert!(g.positions.iter().flatten().all(|v| v.is_finite()));
    assert!(g.normals.iter().flatten().all(|v| v.is_finite()));
    assert!(g.uvs.iter().flatten().all(|v| v.is_finite()));
    assert!(g.wind_weights.iter().all(|v| v.is_finite()));
    assert!(g.crown.iter().all(|v| v.is_finite()));
    assert!(g.leaves.iter().all(|l| {
        l.position.iter().all(|v| v.is_finite())
            && l.normal.iter().all(|v| v.is_finite())
            && l.size.iter().all(|v| v.is_finite())
            && l.pivot.iter().all(|v| v.is_finite())
            && l.wind_weight.is_finite()
    }));
}

#[test]
fn tes4_tex_rand_v_and_blossom_toggles_keep_wood_bit_identical() {
    let mut tree = flat_bush();
    tree.leaf_maps.push(LeafMap {
        texture: "flower.dds".into(),
        pivot: [0.5, 0.5],
        size: [0.08, 0.08],
        is_blossom: true,
        color: [1.0; 3],
        color_variance: 0.1,
    });
    let base = tes4::generate_tes4_tree(&tree, None);

    let mut rand_v = tree.clone();
    rand_v.levels[0].tex_rand_v = true;
    rand_v.levels[1].tex_rand_v = true;
    let g_rand = tes4::generate_tes4_tree(&rand_v, None);
    assert_eq!(base.positions, g_rand.positions);
    assert_eq!(base.normals, g_rand.normals);
    assert_eq!(base.indices, g_rand.indices);
    assert_eq!(base.wind_weights, g_rand.wind_weights);
    assert_eq!(base.leaves, g_rand.leaves);
    assert_ne!(base.uvs, g_rand.uvs);

    let mut bloss = tree.clone();
    bloss.blossom_dist = 0.25;
    bloss.blossom_weight = 0.85;
    let g_bloss = tes4::generate_tes4_tree(&bloss, None);
    assert_eq!(base.positions, g_bloss.positions);
    assert_eq!(base.normals, g_bloss.normals);
    assert_eq!(base.uvs, g_bloss.uvs);
    assert_eq!(base.indices, g_bloss.indices);
    assert_eq!(base.wind_weights, g_bloss.wind_weights);
}

#[test]
fn tes4_branch_lod_and_leaf_collision_match_speedtree_laws() {
    let mut tree = flat_bush();
    tree.levels[0].segments_along = 8;   // 6008 cross-section
    tree.levels[0].segments_around = 10; // 6009 length
    tree.levels[0].curves[0] = Curve::constant(0.0);
    tree.levels[0].curves[1] = Curve::constant(0.0);
    tree.levels[0].frequency = 50.0; // 0.3 * 50 = 15 L1 branches
    tree.levels[1].segments_along = 6;
    tree.levels[1].segments_around = 4;
    tree.levels[1].curves[0] = Curve::constant(0.0);
    tree.levels[1].curves[1] = Curve::constant(0.0);
    tree.levels[1].frequency = 40.0;

    // 9012 MaxVol prunes smaller wood branches while preserving ALL leaves!
    tree.lod_max_volume = 1.0;
    tree.leaf_collision = 0;
    let full = generate::generate_tes4(&tree);
    tree.lod_max_volume = 0.4;
    let pruned = generate::generate_tes4(&tree);
    assert!(pruned.positions.len() < full.positions.len());
    assert_eq!(pruned.leaves.len(), full.leaves.len(), "9012 preserves leaves from pruned twigs");

    // 3008=2 + 3007 L_inf box collision enforces minimum Chebyshev spacing!
    tree.leaf_collision = 2;
    tree.leaf_tolerance = 0.45;
    let col = generate::generate_tes4(&tree);
    assert!(col.leaves.len() < full.leaves.len());
    let thr = 0.2 * 0.45 - 1e-4;
    for i in 0..col.leaves.len() {
        for j in (i + 1)..col.leaves.len() {
            let a = col.leaves[i].position;
            let b = col.leaves[j].position;
            let linf = (a[0] - b[0]).abs().max((a[1] - b[1]).abs()).max((a[2] - b[2]).abs());
            assert!(linf >= thr, "L_inf violation {linf} < {thr}");
        }
    }
}

/// Straight stem with zero gravity, exactly one primary and no terminal cards.
fn primary_stem(pitch: f32) -> Tree {
    let mut f = File::default();
    f.str(1000, "__IdvSpt_02_").u32(2005, 47);
    f.level([0.5; 2], 0.03, [-90.; 2], 2.)
        .level([0.26; 2], 0.01, [pitch; 2], 0.)
        .level([0.; 2], 0.001, [90.; 2], 0.);
    let mut tree = Tree::parse(&f.0).unwrap();
    for lv in &mut tree.levels {
        lv.curves[0] = Curve::constant(0.0);
        lv.curves[1] = Curve::constant(0.0);
    }
    tree
}

#[test]
fn tes4_fixed_primary_pitch_opens_away_from_the_axis() {
    let reach = |angle| {
        let tree = primary_stem(angle);
        let (g, _) = generate::generate_tes4_with_fronds(&tree);
        g.positions.iter().map(|p| p[0].hypot(p[1])).fold(0., f32::max)
    };
    let (low, high) = (reach(39.), reach(68.));
    assert!(high > low, "low {low}, high {high}");
    assert!(reach(0.) < low);
}

#[test]
fn tes4_fixed_pitch_does_not_reclassify_twigs_or_fallout() {
    use crate::generate::{angle_from_axis, angle_from_axis_tes4};
    let mut tree = primary_stem(58.);
    let mut twig = tree.levels[1].clone();
    twig.curves[7].min = 4.;
    twig.curves[7].max = 12.;
    tree.levels.insert(2, twig);
    assert_eq!(angle_from_axis_tes4(&tree), [false, true, false, false]);
    assert_eq!(angle_from_axis(&tree), [false; 4]);
    tree.levels[1].curves[7].variance = 6.;
    assert!(!angle_from_axis_tes4(&tree)[1]);
    tree.levels[1].curves[7].variance = 0.;
    tree.levels[1].curves[7].min = 20.;
    assert!(!angle_from_axis_tes4(&tree)[1]);
    assert!(!angle_from_axis_tes4(&primary_stem(-25.))[1]);
    let mut cards_only = primary_stem(58.);
    cards_only.levels.truncate(2);
    assert!(!angle_from_axis_tes4(&cards_only)[1]);
}

#[test]
fn tes4_trunk_collision_calibration_and_fail_closed() {
    use crate::tes4::{tes4_trunk_collision, TES4_TRUNK_MAX_XSCL, TES4_TRUNK_MIN_LENGTH};
    let mut shrub = flat_bush();
    shrub.size = 75.0;
    shrub.levels[0].curves[4] = Curve::constant(0.05);
    shrub.levels[0].curves[5] = Curve::constant(0.0145);
    shrub.levels[0].curves[6] = Curve {
        min: 0.0,
        max: 1.0,
        variance: 0.0,
        points: vec![[0.0, 0.5, 1.0, 0.0, 0.1], [1.0, 0.0, 1.0, 0.0, 0.1]],
    };
    shrub.levels[0].curves[7] = Curve::constant(-90.0);
    shrub.levels[0].segments_around = 2;
    shrub.collision_spheres.push([0.0, 0.0, 34.5695, 27.8405]);
    shrub.collision_capsules.push([0.0, 0.0, 0.0, 2.2987, 14.0379]);

    // 1.0x (L=37.5) and 1.5x (L=56.25) are below L_min=64.0 -> Ok(None).
    assert_eq!(TES4_TRUNK_MIN_LENGTH, 64.0);
    assert_eq!(TES4_TRUNK_MAX_XSCL, 2.0);
    assert_eq!(tes4_trunk_collision(&shrub, 1.0).unwrap(), None);
    assert_eq!(tes4_trunk_collision(&shrub, 1.5).unwrap(), None);

    // 2.0x -> L=75.0u, R_base=10.875u (12002/12003 ignored).
    let t2 = tes4_trunk_collision(&shrub, 2.0).unwrap().expect("2x shrub must emit trunk");
    assert!((t2.length - 75.0).abs() < 1e-3);
    assert!((t2.base_radius - 10.875).abs() < 1e-3);
    assert_eq!(t2.segments.len(), 2);
    assert!((t2.segments[1].b[2] - 75.0).abs() < 1e-3);
    assert_eq!(t2.segments[1].r_b, 0.0);

    // 3.0x clamps strictly to 2.0x.
    let t3 = tes4_trunk_collision(&shrub, 3.0).unwrap().expect("3x shrub must emit trunk");
    assert_eq!(t3, t2);

    // Root flare (16003..=16012) must not inflate base radius.
    let mut flared = shrub.clone();
    flared.levels[0].flare = FlareLevel {
        count: 4,
        rad_dist: 0.85,
        len_dist: 0.5,
        rad_infl_deg: 30.0,
        ..FlareLevel::default()
    };
    assert_eq!(tes4_trunk_collision(&flared, 2.0).unwrap().unwrap(), t2);

    // Fail-closed on < 2 levels and non-finite / <= 0.0 XSCL, 2006, 6004, 6005.
    let mut one = shrub.clone();
    one.levels.truncate(1);
    assert!(tes4_trunk_collision(&one, 2.0).is_err());
    for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert!(tes4_trunk_collision(&shrub, bad).is_err(), "xscl={bad}");
        let mut s = shrub.clone();
        s.size = bad;
        assert!(tes4_trunk_collision(&s, 2.0).is_err(), "size={bad}");
        let mut l = shrub.clone();
        l.levels[0].curves[4] = Curve::constant(bad);
        assert!(tes4_trunk_collision(&l, 2.0).is_err(), "len={bad}");
        let mut r = shrub.clone();
        r.levels[0].curves[5] = Curve::constant(bad);
        assert!(tes4_trunk_collision(&r, 2.0).is_err(), "rad={bad}");
    }
}
