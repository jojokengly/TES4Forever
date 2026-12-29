use crate::support::Compiler;
#[test]
fn t102_planar_land_for_all_terrain_footprints() {
    for physical in [false, true] {
        let mut compiler = if physical {
            Compiler::with_physical_pbr()
        } else {
            Compiler::with_ambient_occlusion_hook()
        };
        for planar in [false, true] {
            let mut separate = vec![
                "TERRAIN_ANTI_TILING",
                "TERRAIN_SEPARATE",
                "TERRAIN_LAYER",
                "BLEND_ALPHA",
            ];
            if planar {
                separate.push("TERRAIN_PLANAR_LAND");
            }
            if physical {
                separate.push("NVF_PHYSICAL_PBR");
            }
            let shader = compiler.compile("nvf_assets/nif_material.wesl", &separate);
            assert_eq!(has_slope(&shader), !planar, "{separate:?}");
            for mask in 0..8 {
                let mut defs = vec!["DISTANCE_FOG"];
                if physical {
                    defs.push("NVF_PHYSICAL_PBR");
                }
                if planar {
                    defs.push("TERRAIN_PLANAR_LAND");
                }
                for (i, name) in [
                    "TERRAIN_HEIGHT_BLEND",
                    "TERRAIN_ANTI_TILING",
                    "TERRAIN_PARALLAX",
                ]
                .iter()
                .enumerate()
                {
                    if mask & (1 << i) != 0 {
                        defs.push(*name);
                    }
                }
                let shader = compiler.compile("nvforever/terrain.wesl", &defs);
                assert_eq!(has_slope(&shader), !planar, "{defs:?}");
            }
        }
    }
}

fn has_slope(shader: &crate::support::Compiled) -> bool {
    shader.module.functions.iter().any(|(_, f)| {
        f.name
            .as_deref()
            .is_some_and(|n| n.contains("terrain_steep_uv_offset"))
    })
}
