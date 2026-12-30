use fnv_nif::scene::{mesh_data, Decoded, MeshData};

// The pool holds repeated instances. Decode one valid prototype, bounding
// traversal even if a mod introduces a cycle.
pub(super) fn template(dec: &Decoded, root: i32) -> Option<MeshData> {
    let mut pending = vec![root];
    let mut seen = std::collections::HashSet::new();
    while let Some(i) = pending.pop() {
        if !seen.insert(i) {
            continue;
        }
        let Some(node) = dec.get(i) else { continue };
        if let Some(data) = node.block_ref("data").and_then(|r| dec.get(r)) {
            let mesh = mesh_data(data);
            if !mesh.triangles.is_empty()
                && mesh
                    .uv_sets
                    .first()
                    .is_some_and(|uv| uv.len() == mesh.positions.len())
                && mesh
                    .triangles
                    .iter()
                    .flatten()
                    .all(|&v| (v as usize) < mesh.positions.len())
            {
                return Some(mesh);
            }
        }
        pending.extend(
            node.refs("children")
                .unwrap_or_default()
                .iter()
                .rev()
                .copied(),
        );
    }
    None
}
