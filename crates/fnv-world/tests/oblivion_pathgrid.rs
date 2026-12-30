//! Real-install TES4 `PGRD` pathgrid integration test.
//!
//! Run with:
//! `NVF_OBLIVION_DATA="<oblivion-dir>" cargo test -p fnv-world --test oblivion_pathgrid -- --ignored --nocapture`

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_world::pathgrid::PathGrid;
use fnv_world::WorldIndex;
use std::path::PathBuf;

fn oblivion_data_dir() -> Option<PathBuf> {
    let raw = std::env::var_os("NVF_OBLIVION_DATA")?;
    let p = PathBuf::from(raw);
    if p.join("Data").join("Oblivion.esm").is_file() {
        Some(p.join("Data"))
    } else if p.join("Oblivion.esm").is_file() {
        Some(p)
    } else {
        None
    }
}

#[test]
#[ignore = "requires NVF_OBLIVION_DATA pointing at an Oblivion install"]
fn oblivion_esm_pgrd_decode_and_astar() {
    let data_dir = match oblivion_data_dir() {
        Some(d) => d,
        None => panic!("NVF_OBLIVION_DATA must point to an Oblivion directory containing Oblivion.esm"),
    };
    let schema_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("schemas")
        .join("oblivion");
    let schema = match Schema::load_dir(&schema_path) {
        Ok(s) => s,
        Err(e) => panic!("failed to load oblivion schema: {e}"),
    };
    let esm_path = data_dir.join("Oblivion.esm");
    let raw = match std::fs::read(&esm_path) {
        Ok(b) => b,
        Err(e) => panic!("failed to read {}: {e}", esm_path.display()),
    };
    let plugin = match Plugin::parse(&raw, "Oblivion.esm".to_string()) {
        Ok(p) => p,
        Err(e) => panic!("failed to parse Oblivion.esm: {e}"),
    };
    let plugins = [plugin];
    let lo = match LoadOrder::new(&plugins) {
        Ok(l) => l,
        Err(e) => panic!("failed to build load order for Oblivion.esm: {e}"),
    };

    let index = WorldIndex::build(&lo, &schema);
    let grids = PathGrid::from_load_order(&lo);

    let total_points: usize = grids.values().map(PathGrid::len).sum();
    let total_edges: usize = grids.values().map(PathGrid::edge_count).sum();
    let total_inter_cell: usize = grids.values().map(|g| g.inter_cell.len()).sum();
    let total_ref_links: usize = grids.values().map(|g| g.ref_links.len()).sum();
    println!(
        "Oblivion.esm PGRD: cells={} points={} directed_edges={} inter_cell={} ref_links={}",
        grids.len(),
        total_points,
        total_edges,
        total_inter_cell,
        total_ref_links
    );

    assert!(grids.len() >= 8000, "expected >= 8000 pathgrid cells, got {}", grids.len());

    for target_edid in ["ImperialDungeon01", "ICMarketDistrict01"] {
        let cell = index
            .cells
            .values()
            .find(|c| c.edid.as_deref() == Some(target_edid));
        let cell = match cell {
            Some(c) => c,
            None => panic!("missing cell {target_edid}"),
        };
        let grid = match grids.get(&cell.form_id) {
            Some(g) => g,
            None => panic!("missing PGRD for cell {target_edid} ({:#x})", cell.form_id),
        };
        let goal = grid.len() - 1;
        let path = grid.shortest_path_indices(0, goal);
        println!(
            "  {target_edid} (cell {:#x}, pgrd {:#x}): points={} edges={} inter_cell={} ref_links={} path_len={:?}",
            cell.form_id,
            grid.form_id,
            grid.len(),
            grid.edge_count(),
            grid.inter_cell.len(),
            grid.ref_links.len(),
            path.as_ref().map(Vec::len)
        );
        // Verify A* finds a real multi-hop path from node 0 to a distant reachable node.
        let mut reachable_far: Option<(usize, Vec<usize>)> = None;
        for candidate in (0..grid.len()).rev() {
            if candidate == 0 {
                continue;
            }
            if let Some(p) = grid.shortest_path_indices(0, candidate) {
                if p.len() >= 3 {
                    reachable_far = Some((candidate, p));
                    break;
                }
            }
        }
        let Some((far_idx, far_path)) = reachable_far else {
            panic!("expected a multi-hop A* path in {target_edid}");
        };
        assert_eq!(far_path.first(), Some(&0));
        assert_eq!(far_path.last(), Some(&far_idx));
        for pair in far_path.windows(2) {
            assert!(grid.is_connected(pair[0], pair[1]));
        }
        let world_pts = grid.find_path(grid.points[0].pos, grid.points[far_idx].pos);
        assert!(world_pts.is_some());
    }
}
