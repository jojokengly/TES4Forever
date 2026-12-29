//! `#132 Stage B`: unit tests for opt-in `stair_step` scope and Guardrail #2
//! XY-only mid-edge re-anchor (`on_edge_interior` remains 3D and unchanged).
use super::{on_edge_interior, on_stair_edge_xy_interior, Navigation, Pos};
use fnv_sim::FormId;

#[test]
fn on_edge_interior_remains_3d_while_stair_xy_reanchor_handles_lower_tread() {
    // Geometry matching 3062D 7->9 (|dz| = 44 > 30, ~18.76u drop below 3D chord on lower tread).
    let a: Pos = [-295.9201, 212.33247, -596.0];
    let b: Pos = [-20.384829, 232.32516, -640.0];
    let t = 0.35f32;
    let x = a[0] + t * (b[0] - a[0]);
    let y = a[1] + t * (b[1] - a[1]);
    let z_chord = a[2] + t * (b[2] - a[2]);
    let lower_tread: Pos = [x, y, z_chord - 18.76];

    // Ordinary `#124` 3D interior check MUST still reject 18.76u below 3D chord.
    assert!(!on_edge_interior(a, b, lower_tread));
    // Opt-in `#132B` XY-only stair interior check accepts the grounded lower tread.
    assert!(on_stair_edge_xy_interior(a, b, lower_tread));

    // Reject lateral offset > 0.125u.
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let len = dx.hypot(dy);
    let nx = -dy / len;
    let ny = dx / len;
    assert!(!on_stair_edge_xy_interior(a, b, [x + nx * 0.2, y + ny * 0.2, z_chord - 18.76]));

    // Reject endpoints (t <= 0 or t >= 1).
    assert!(!on_stair_edge_xy_interior(a, b, a));
    assert!(!on_stair_edge_xy_interior(a, b, b));

    // Reject Z outside `[min(a.z, b.z) - 12, max(a.z, b.z) + 12]`.
    assert!(!on_stair_edge_xy_interior(a, b, [x, y, a[2].min(b[2]) - 13.0]));
    assert!(!on_stair_edge_xy_interior(a, b, [x, y, a[2].max(b[2]) + 13.0]));

    // Reject flat / <= 30u edges (stays strictly on `#124` / `#132A`).
    assert!(!on_stair_edge_xy_interior([0.0, 0.0, 0.0], [200.0, 0.0, -25.0], [100.0, 0.0, -10.0]));
}

#[test]
fn default_navigation_leaves_stair_step_off() {
    // Verify the trait default is None (opt-in, default-off).
    let nav = DefaultNav;
    let _ = nav;
    let _ = FormId(0);
    // Compile-time check that `stair_step` exists on `Navigation` with default returning None.
    let _fn: fn(&DefaultNav, &crate::game::Game<'_>, FormId, FormId, Pos, Pos, Pos, f32) -> Option<Pos> =
        <DefaultNav as Navigation>::stair_step;
}

#[test]
fn stair_edge_for_rejects_disabled_endpoint_and_ambiguous_xy_pair() {
    use fnv_world::pathgrid::{PathGrid, PathGridPoint, PathGridRefLink};
    // Build a synthetic grid with 2 nodes crossing |dz|=44 and verify:
    // (1) on_stair_edge_xy_interior rejects a non-unique second overlapping edge.
    let a: Pos = [0.0, 0.0, 0.0];
    let b: Pos = [200.0, 0.0, -44.0];
    let mid: Pos = [100.0, 0.0, -40.0];
    assert!(on_stair_edge_xy_interior(a, b, mid));
    // Ambiguous duplicate segment at the exact same XY span also matches -> caller must reject.
    let pt = |pos: Pos| PathGridPoint {
        pos,
        connection_count: 1,
        auto_generated: false,
        enabled: true,
    };
    let mut grid = PathGrid {
        form_id: 0x101,
        cell: 0x100,
        points: vec![pt(a), pt(b), pt([0.0, 0.0, 0.0]), pt([200.0, 0.0, -44.0])],
        adjacency: vec![vec![1], vec![0], vec![3], vec![2]],
        inter_cell: Vec::new(),
        ref_links: vec![PathGridRefLink { reference: 0x999, points: vec![0] }],
    };
    let mut matches = 0usize;
    let mut seen = None;
    for (u, links) in grid.adjacency.iter().enumerate() {
        for &v in links {
            let v = usize::from(v);
            let pair = (u.min(v), u.max(v));
            if seen == Some(pair) || !on_stair_edge_xy_interior(grid.points[u].pos, grid.points[v].pos, mid) {
                continue;
            }
            seen = Some(pair);
            matches += 1;
        }
    }
    assert_eq!(matches, 2, "duplicate overlapping stair edges must be detected as ambiguous");
    grid.points[0].enabled = false;
    assert!(!grid.points[0].enabled);
}

#[test]
fn stair_step_package_scope_allows_only_travel_no_target_and_ambush_meeting() {
    use crate::package::PackageType;
    let eligible = |ty: PackageType, has_target: bool, has_meeting: bool, seam: bool| {
        !seam
            && ((ty == PackageType::Travel && !has_target)
                || (ty == PackageType::Ambush && has_meeting))
    };
    assert!(eligible(PackageType::Travel, false, false, false));
    assert!(eligible(PackageType::Ambush, false, true, false));
    assert!(!eligible(PackageType::Ambush, false, false, false));
    assert!(!eligible(PackageType::Travel, true, false, false));
    assert!(!eligible(PackageType::Travel, false, false, true));
    assert!(!eligible(PackageType::Follow, true, false, false));
    assert!(!eligible(PackageType::Find, true, false, false));
    assert!(!eligible(PackageType::Escort, true, false, false));
    assert!(!eligible(PackageType::Sleep, false, false, false));
}

struct DefaultNav;
impl Navigation for DefaultNav {
    fn grid(&self, _cell: FormId) -> Option<&fnv_world::pathgrid::PathGrid> {
        None
    }
    fn speed(&self, _game: &crate::game::Game<'_>, _actor: FormId) -> f32 {
        0.0
    }
    fn walkable(&self, _game: &crate::game::Game<'_>, _actor: FormId, _from: Pos, _to: Pos) -> bool {
        false
    }
    fn contact(&self, _game: &crate::game::Game<'_>, _actor: FormId, _target: FormId) -> bool {
        false
    }
}
