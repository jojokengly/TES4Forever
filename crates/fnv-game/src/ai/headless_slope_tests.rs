use super::*;
use crate::game::GameConfig;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use fnv_world::pathgrid::PathGridPoint;
use std::path::Path;
use std::sync::Arc;

struct SlopeNav {
    grid: PathGrid,
    cell: FormId,
    allow_slope: bool,
    allow_walk: bool,
    speed: f32,
}

impl Navigation for SlopeNav {
    fn supports_smooth_slopes(&self) -> bool {
        self.allow_slope
    }
    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        (cell == self.cell).then_some(&self.grid)
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        self.speed
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, _: Pos, _: Pos) -> bool {
        self.allow_walk
    }
    fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
        self.allow_walk
    }
}

fn minimal_grid(cell: u32, pts: Vec<Pos>, edges: Vec<(usize, usize)>) -> PathGrid {
    let mut adjacency = vec![Vec::new(); pts.len()];
    for (u, v) in edges {
        adjacency[u].push(v as u16);
    }
    PathGrid {
        form_id: cell + 100,
        cell,
        points: pts
            .into_iter()
            .map(|pos| PathGridPoint {
                pos,
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            })
            .collect(),
        adjacency,
        inter_cell: vec![],
        ref_links: vec![],
    }
}

fn empty_game(b: u32) -> (crate::data::GameData, FormStore, RefTable, FormId, FormId) {
    let cell = FormId(b + 1);
    let actor_base = b + 9;
    let actor = FormId(b + 2);
    let marker_base = b + 4;
    let marker = FormId(b + 3);
    let sub = |k: &[u8; 4], v: &[u8]| [k.as_slice(), &(v.len() as u16).to_le_bytes(), v].concat();
    let rec = |k: &[u8; 4], id: u32, flags: u32, v: &[u8]| {
        [
            k.as_slice(),
            &(v.len() as u32).to_le_bytes(),
            &flags.to_le_bytes(),
            &id.to_le_bytes(),
            &[0; 4],
            v,
        ]
        .concat()
    };
    let grp = |k: &[u8; 4], kind: u32, v: &[u8]| {
        [
            b"GRUP".as_slice(),
            &((v.len() + 20) as u32).to_le_bytes(),
            k,
            &kind.to_le_bytes(),
            &[0; 4],
            v,
        ]
        .concat()
    };
    let mut raw = rec(
        b"TES4",
        0,
        1,
        &sub(
            b"HEDR",
            &[
                1f32.to_le_bytes(),
                6u32.to_le_bytes(),
                0x9000u32.to_le_bytes(),
            ]
            .concat(),
        ),
    );
    raw.extend(grp(
        b"STAT",
        0,
        &rec(b"STAT", marker_base, 0, &sub(b"EDID", b"Goal\0")),
    ));
    raw.extend(grp(
        b"NPC_",
        0,
        &[
            rec(b"NPC_", 7, 0, &sub(b"EDID", b"Player\0")),
            rec(
                b"NPC_",
                actor_base,
                0,
                &[sub(b"EDID", b"Walker\0"), sub(b"DATA", &[20; 33])].concat(),
            ),
        ]
        .concat(),
    ));
    let placed = |id: u32, base: u32, tag: &[u8; 4]| {
        rec(
            tag,
            id,
            0,
            &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
        )
    };
    let mut refs_bytes = placed(20, 7, b"ACHR");
    refs_bytes.extend(placed(actor.0, actor_base, b"ACHR"));
    refs_bytes.extend(placed(marker.0, marker_base, b"REFR"));
    let mut cell_rec = rec(b"CELL", cell.0, 0, &sub(b"DATA", &[1u8]));
    cell_rec.extend(grp(b"CELL", 6, &grp(b"CELL", 8, &refs_bytes)));
    raw.extend(grp(b"CELL", 0, &cell_rec));
    let plugins = [Plugin::parse(&raw, "SlopeSynthetic.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema =
        Schema::load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"))
            .unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = crate::data::GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    (data, forms, refs, cell, actor)
}

#[test]
fn smooth_slope_grade_and_endpoint_bounds() {
    // 2 MS14 geometry: xy=280.42, dz=+42.0, grade=0.1498 <= 0.25.
    assert!(is_smooth_slope([591.7554, 4010.5706, 378.0], [773.6253, 3797.1292, 420.0]));
    assert!(is_smooth_slope([773.6253, 3797.1292, 420.0], [591.7554, 4010.5706, 378.0]));
    // Ordinary <= 30u is NOT classified as exceptional smooth slope.
    assert!(!is_smooth_slope([0., 0., 0.], [280., 0., 30.]));
    // Exact upper bounds pass.
    assert!(is_smooth_slope([0., 0., 0.], [240., 0., 60.]));
    assert!(is_smooth_slope([0., 0., 0.], [160., 0., 40.]));
    // Over 60u vertical, over 0.25 grade, vertical, or nonfinite are rejected.
    assert!(!is_smooth_slope([0., 0., 0.], [300., 0., 60.1]));
    assert!(!is_smooth_slope([0., 0., 0.], [159., 0., 40.]));
    assert!(!is_smooth_slope([0., 0., 0.], [0., 0., 40.]));
    assert!(!is_smooth_slope([0., 0., f32::NAN], [200., 0., 40.]));
    assert!(!is_smooth_slope([0., 0., 0.], [f32::INFINITY, 0., 40.]));
}

#[test]
fn smooth_slope_provenance_midpoint_ambiguity_and_default_off() {
    let (mut data, forms, refs, cell, actor) = empty_game(0x7100);
    let u = [0., 0., 0.];
    let v = [280., 0., 42.];
    let grid = minimal_grid(cell.0, vec![u, v], vec![(0, 1)]);

    // Default-off provider NEVER emits SmoothSlope (exact parent behavior).
    let off_nav = Arc::new(SlopeNav {
        grid: grid.clone(),
        cell,
        allow_slope: false,
        allow_walk: true,
        speed: 140.,
    });
    data.headless_navigation = Some(off_nav.clone());
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    g.set_loaded([cell].into_iter().collect());
    g.set_actor_place(actor, Some(cell), u, 0.).unwrap();
    let start = Pose { cell, pos: u, heading: 0. };
    assert_eq!(walk_point(&g, off_nav.as_ref(), actor, &grid, start, v), Some(WalkProposal::Ordinary(v)));
    // Midpoint gap rejected when default-off.
    let mid = [140., 0., 21.];
    assert_eq!(
        walk_point(&g, off_nav.as_ref(), actor, &grid, Pose { cell, pos: mid, heading: 0. }, v),
        None
    );

    // Opt-in provider classifies exact first directed hop u->v as SmoothSlope.
    let on_nav = SlopeNav {
        grid: grid.clone(),
        cell,
        allow_slope: true,
        allow_walk: true,
        speed: 140.,
    };
    assert_eq!(walk_point(&g, &on_nav, actor, &grid, start, v), Some(WalkProposal::SmoothSlope(v)));
    // Midpoint gap recovers as SmoothSlope(v) across #124 gap.
    assert_eq!(
        walk_point(&g, &on_nav, actor, &grid, Pose { cell, pos: mid, heading: 0. }, v),
        Some(WalkProposal::SmoothSlope(v))
    );
    // Directed-only edge never reverses from v to u.
    assert_eq!(
        walk_point(&g, &on_nav, actor, &grid, Pose { cell, pos: v, heading: 0. }, u),
        None
    );
    // Terminal node-to-goal connector (path.len() == 1) is never upgraded to SmoothSlope:
    // out-of-band goal returns None, and in-band goal returns Ordinary.
    let high_goal = [280., 0., 84.];
    assert_eq!(
        walk_point(&g, &on_nav, actor, &grid, Pose { cell, pos: v, heading: 0. }, high_goal),
        None
    );
    let mod_goal = [280., 0., 62.];
    assert_eq!(
        walk_point(&g, &on_nav, actor, &grid, Pose { cell, pos: v, heading: 0. }, mod_goal),
        Some(WalkProposal::Ordinary(mod_goal))
    );
    // Join to u from off-edge interior is Ordinary, never SmoothSlope.
    let off_edge = [0., 10., 0.];
    assert_eq!(
        walk_point(&g, &on_nav, actor, &grid, Pose { cell, pos: off_edge, heading: 0. }, v),
        Some(WalkProposal::Ordinary(u))
    );
    // Ambiguous crossing edge at interior midpoint refuses SmoothSlope.
    let cross_grid = minimal_grid(
        cell.0,
        vec![u, v, [140., -50., 21.], [140., 50., 21.]],
        vec![(0, 1), (2, 3)],
    );
    assert_eq!(
        walk_point(&g, &on_nav, actor, &cross_grid, Pose { cell, pos: mid, heading: 0. }, v),
        None
    );
    // Default Navigation trait method returns false.
    struct DefaultNav;
    impl Navigation for DefaultNav {
        fn grid(&self, _: FormId) -> Option<&PathGrid> { None }
        fn speed(&self, _: &Game<'_>, _: FormId) -> f32 { 0. }
        fn walkable(&self, _: &Game<'_>, _: FormId, _: Pos, _: Pos) -> bool { false }
        fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool { false }
    }
    assert!(!DefaultNav.supports_smooth_slopes());
}

#[test]
fn smooth_slope_disabled_link_and_cold_restore_parity() {
    let (data, forms, refs, cell, actor) = empty_game(0x7200);
    let u = [0., 0., 0.];
    let v = [280., 0., 42.];
    let mut grid = minimal_grid(cell.0, vec![u, v], vec![(0, 1), (1, 0)]);
    let link_ref = FormId(0x7200 + 3);
    grid.ref_links.push(fnv_world::pathgrid::PathGridRefLink {
        reference: link_ref.0,
        points: vec![1],
    });
    let nav = SlopeNav {
        grid: grid.clone(),
        cell,
        allow_slope: true,
        allow_walk: true,
        speed: 140.,
    };
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    g.set_loaded([cell].into_iter().collect());
    let mid = [140., 0., 21.];
    g.set_actor_place(actor, Some(cell), mid, 0.).unwrap();
    let pose = Pose { cell, pos: mid, heading: 0. };
    assert_eq!(walk_point(&g, &nav, actor, &grid, pose, v), Some(WalkProposal::SmoothSlope(v)));

    // Cold snapshot/restore at the midpoint retains identical recovery decision.
    let bytes = crate::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
    let snap = crate::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
    let world = World::restore(&forms, &refs, &snap.sim).unwrap();
    let mut restored = Game::restore(&data, world, GameConfig::default(), &snap).unwrap();
    assert_eq!(
        walk_point(&restored, &nav, actor, &grid, pose, v),
        Some(WalkProposal::SmoothSlope(v))
    );

    // Winning linked-point disable immediately denies stale slope motion.
    restored
        .oblivion_scripts
        .linked_pathpoints_enabled
        .insert(link_ref, false);
    assert_eq!(walk_point(&restored, &nav, actor, &grid, pose, v), None);
}
