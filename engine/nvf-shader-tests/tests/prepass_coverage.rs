//! The main pass of an alpha-tested shape whose depth prepass writes its soft edge as a
//! sample mask (nvf-assets nif_material.rs `prepass_coverage`, shader def
//! `PREPASS_COVERAGE`; #5823): the NIF material composed through Bevy's shader cache and
//! validated by Naga for each multisample count. No render device is created and no
//! fragment is run: why the main pass drops a fragment the prepass covered no sample of,
//! and why it tests the alpha before the view-angle falloff (as nif_prepass.wesl does), is
//! argued in nif_material.wesl.

use crate::support;
use support::{Compiled, Compiler};

/// The `discard` statements (Naga's `Kill`) in functions whose names contain `name_part`,
/// at any depth of their bodies.
fn kills(compiled: &Compiled, name_part: &str) -> usize {
    fn walk(block: &naga::Block) -> usize {
        block
            .iter()
            .map(|stmt| match stmt {
                naga::Statement::Kill => 1,
                naga::Statement::Block(b) => walk(b),
                naga::Statement::If { accept, reject, .. } => walk(accept) + walk(reject),
                naga::Statement::Switch { cases, .. } => cases.iter().map(|c| walk(&c.body)).sum(),
                naga::Statement::Loop { body, continuing, .. } => walk(body) + walk(continuing),
                _ => 0,
            })
            .sum()
    }
    compiled
        .module
        .functions
        .iter()
        .filter(|(_, f)| f.name.as_deref().is_some_and(|n| n.contains(name_part)))
        .map(|(_, f)| walk(&f.body))
        .sum()
}

/// What every 3D view's main pass has (blended_discard.rs `VIEW`).
const VIEW: [&str; 1] = ["VIEW_TRANSMISSION_TEXTURE"];

#[test]
fn the_main_pass_drop_compiles_for_each_sample_count() {
    let mut compiler = Compiler::with_ambient_occlusion_hook();
    for samples in ["COVERAGE_SAMPLES_2", "COVERAGE_SAMPLES_4", "COVERAGE_SAMPLES_8"] {
        let mut defs: Vec<&'static str> = VIEW.to_vec();
        defs.extend(["MAY_DISCARD", "MULTISAMPLED", "DEPTH_PREPASS"]);
        let off = compiler.compile("nvf_assets/nif_material.wesl", &defs);
        defs.extend(["PREPASS_COVERAGE", samples]);
        let on = compiler.compile("nvf_assets/nif_material.wesl", &defs);
        assert!(on.module.entry_points.iter().any(|e| e.stage == naga::ShaderStage::Fragment), "{defs:?}: a fragment entry point");
        // PREPASS_COVERAGE adds the drop of a fragment with no sample, and the alpha test
        // it replaces (`alpha_discard`, a Bevy function outside nif_fragment) goes.
        assert_eq!(kills(&on, "nif_fragment"), kills(&off, "nif_fragment") + 1, "{defs:?}: the one drop PREPASS_COVERAGE adds");
    }
}

#[test]
fn fade_prepass_and_tree_permutations_validate_with_oblivion_coverage_and_optional_attrs() {
    let mut compiler = Compiler::with_ambient_occlusion_hook();
    let edge_share_literal = |compiled: &Compiled, target: f32| {
        compiled.module.functions.iter().any(|(_, f)| {
            f.name.as_deref().is_some_and(|n| n.contains("edge_share"))
                && f.expressions.iter().any(|(_, expr)| {
                    matches!(expr, naga::Expression::Literal(naga::Literal::F32(v)) if (*v - target).abs() < 1e-6)
                })
        })
    };
    // Depth-only MSAA prepass coverage compiles for both FNV (+1.0) and OBLIVION_FOLIAGE (+0.5).
    for samples in ["COVERAGE_SAMPLES_2", "COVERAGE_SAMPLES_4", "COVERAGE_SAMPLES_8"] {
        let fnv = compiler.compile("nvf_assets/fade_prepass.wesl", &["PREPASS_PIPELINE", "COVERAGE_MASK", samples]);
        let obl = compiler.compile("nvf_assets/fade_prepass.wesl", &["PREPASS_PIPELINE", "COVERAGE_MASK", samples, "OBLIVION_FOLIAGE"]);
        assert!(edge_share_literal(&fnv, 1.0) && !edge_share_literal(&fnv, 0.5));
        assert!(edge_share_literal(&obl, 0.5) && !edge_share_literal(&obl, 1.0));
    }
    // Bark without UV_1 (FNV bark) and leaves without VERTEX_COLORS validate in main + prepass.
    for omit in [&["VERTEX_UVS_B"][..], &["VERTEX_COLORS"][..], &["VERTEX_UVS_B", "VERTEX_COLORS"][..]] {
        for defs in [
            &["TREE_BARK"][..],
            &["TREE_BARK", "PREPASS_PIPELINE"][..],
            &["TREE_BARK", "PREPASS_PIPELINE", "MOTION_VECTOR_PREPASS"][..],
            &["TREE_LEAVES"][..],
            &["TREE_LEAVES", "PREPASS_PIPELINE"][..],
            &["TREE_LEAVES", "PREPASS_PIPELINE", "MOTION_VECTOR_PREPASS"][..],
        ] {
            let compiled = compiler.compile_without("nvforever/tree.wesl", defs, omit);
            assert!(compiled.module.entry_points.iter().any(|e| e.stage == naga::ShaderStage::Vertex));
        }
    }
}
