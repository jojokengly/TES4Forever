#[test]
fn oblivion_nif_properties_and_frames() {
    use fnv_nif::Value as V;
    let block = |fields: Vec<(&str, V)>| Struct {
        fields: fields.into_iter().map(|(k, v)| (k.into(), v)).collect(),
    };
    let source = |name: &str| {
        block(vec![(
            "file_name",
            V::Str {
                index: None,
                text: Some(name.into()),
            },
        )])
    };
    let mut d = Decoded {
        lineage: [
            "NiTriShape",
            "NiVertexColorProperty",
            "NiMaterialProperty",
            "NiTexturingProperty",
            "NiSourceTexture",
            "NiFlipController",
            "NiSourceTexture",
            "NiSourceTexture",
        ]
        .map(|s| vec![s.to_owned()])
        .to_vec(),
        blocks: vec![
            Ok(block(vec![("properties", V::RefList(vec![1, 2, 3]))])),
            Ok(block(vec![
                ("vertex_mode", V::Int(2)),
                ("lighting_mode", V::Int(0)),
            ])),
            Ok(block(vec![(
                "diffuse_color",
                V::Floats(vec![0.3, 0.5, 0.7]),
            )])),
            Ok(block(vec![
                (
                    "glow_texture",
                    V::Struct(block(vec![("source", V::Ref(4))])),
                ),
                ("controller", V::Ref(5)),
            ])),
            Ok(source("flame_g.dds")),
            Ok(block(vec![
                ("texture_slot", V::Int(0)),
                ("sources", V::RefList(vec![6, 7])),
                ("stop_time", V::Float(1.)),
            ])),
            Ok(source("a.dds")),
            Ok(source("b.dds")),
        ],
    };
    let mut glow = d.blocks[5].clone().unwrap();
    glow.fields.push(("texture_slot".into(), V::Int(4)));
    d.blocks.push(Ok(glow));
    d.lineage.push(vec!["NiFlipController".into()]);
    d.blocks[5]
        .as_mut()
        .unwrap()
        .fields
        .push(("next_controller".into(), V::Ref(8)));
    let mut p = Props {
        material_alpha: Some(0.4),
        ..default()
    };
    oblivion_nif::apply(&mut p, &d, &[0]);
    assert!(p.unlit && p.vertex_alpha);
    assert_eq!(clean_vertex_color([0.2; 4], p.vertex_alpha)[3], 0.2);
    assert_eq!(p.glow.as_deref(), Some("flame_g.dds"));
    let mut source = RecordTextures::default();
    let (m, _) = shape_material_with(&p, &mut triangle(), &mut source, Tangents::Generate);
    assert_eq!(m.base.base_color, Color::linear_rgba(0.3, 0.5, 0.7, 0.4));
    assert!(m.base.emissive_texture.is_some());
    assert_eq!(m.base.emissive, LinearRgba::WHITE);
    let anim = m.extension.oblivion_flip.unwrap();
    assert!(anim.changes(&m.base, 0.49).iter().all(Option::is_none));
    assert!(anim.changes(&m.base, 0.5).iter().all(Option::is_some));
    assert!(anim.changes(&m.base, 1.).iter().all(Option::is_none));
    d.blocks[1].as_mut().unwrap().fields[0].1 = V::Int(0);
    let mut alpha = Props {
        alpha: Some((1, 0)),
        ..default()
    };
    oblivion_nif::apply(&mut alpha, &d, &[0]);
    assert!(alpha.vertex_alpha);
    let mut shader = Props {
        shader: true,
        alpha: Some((1, 0)),
        ..default()
    };
    oblivion_nif::apply(&mut shader, &d, &[0]);
    assert!(!shader.vertex_alpha && !shader.unlit && shader.tes4.is_none());
}

#[test]
fn tes4_root_rotation_bakes_icwalldoor_and_skips_fnv_or_lod() {
    use fnv_nif::header::V20_0_0_5;
    // ICWallDoor01.NIF (v10.2.0.0) stores a 90° Z rotation on root NiNode[0].
    let v10_2 = 0x0A02_0000;
    let v20_2 = 0x1402_0007;
    let rot90 = Affine3A::from_rotation_z(std::f32::consts::FRAC_PI_2);
    let baked = oblivion_nif::root_rotation_for_shapes(v10_2, true, false, rot90);
    assert!(baked.is_some(), "TES4 non-identity root rotation must bake into shapes");
    let v = baked.unwrap().transform_point3(Vec3::new(64.0, 0.0, 0.0));
    assert!(v.x.abs() < 1e-4 && (v.y - 64.0).abs() < 1e-4);
    assert!(oblivion_nif::root_rotation_for_shapes(V20_0_0_5, true, false, rot90).is_some());

    // Identity root, FNV NIF (v20.2.0.7), non-Oblivion game, and LOD NIFs stay untouched.
    assert!(oblivion_nif::root_rotation_for_shapes(v10_2, true, false, Affine3A::IDENTITY).is_none());
    assert!(oblivion_nif::root_rotation_for_shapes(v20_2, true, false, rot90).is_none());
    assert!(oblivion_nif::root_rotation_for_shapes(v10_2, false, false, rot90).is_none());
    assert!(oblivion_nif::root_rotation_for_shapes(v10_2, true, true, rot90).is_none());
}

#[test]
fn tes4_normal_alpha_specular_override_activates_only_with_normal_map() {
    let mut p = Props {
        oblivion_texturing: true,
        specular: true,
        ..default()
    };
    let with_mask = oblivion_nif::specular_override(&p, true, false, 32.0);
    assert!(with_mask.is_some());
    let (refl, bind_spec, rough) = with_mask.unwrap();
    assert!(bind_spec && refl > 1.0 && rough < 0.85, "masked specular should bind alpha mask: refl={refl} rough={rough}");

    let unmasked = oblivion_nif::specular_override(&p, true, true, 32.0).unwrap();
    assert!(!unmasked.1 && unmasked.0 > 0.0 && unmasked.0 < 1.0);

    // Without normal map or with FNV shader property, returns None.
    assert!(oblivion_nif::specular_override(&p, false, false, 32.0).is_none());
    p.shader = true;
    assert!(oblivion_nif::specular_override(&p, true, false, 32.0).is_none());
}

#[test]
fn tes4_additive_flip_and_glow_emissive_preserve_generic_nif_semantics() {
    use fnv_nif::Value as V;
    let block = |fields: Vec<(&str, V)>| Struct {
        fields: fields.into_iter().map(|(k, v)| (k.into(), v)).collect(),
    };
    let tex_src = |name: &str| {
        block(vec![(
            "file_name",
            V::Str {
                index: None,
                text: Some(name.into()),
            },
        )])
    };

    // 1. Generic additive TES4 effect shape (NiAlphaProperty SrcAlpha/One = 0x000D,
    //    NO NiVertexColorProperty) with NiFlipController must become AlphaMode::Add + unlit + emissive.
    let d = Decoded {
        lineage: vec![
            vec!["NiTriStrips".into()],         // 0
            vec!["NiTexturingProperty".into()], // 1
            vec!["NiFlipController".into()],    // 2
            vec!["NiSourceTexture".into()],     // 3
            vec!["NiSourceTexture".into()],     // 4
        ],
        blocks: vec![
            Ok(block(vec![("properties", V::RefList(vec![1]))])),
            Ok(block(vec![("controller", V::Ref(2))])),
            Ok(block(vec![
                ("texture_slot", V::Int(0)),
                ("sources", V::RefList(vec![3, 4])),
                ("stop_time", V::Float(2.0)),
            ])),
            Ok(tex_src("synth_vortex_0.dds")),
            Ok(tex_src("synth_vortex_1.dds")),
        ],
    };
    let mut additive_props = Props {
        oblivion_texturing: true,
        // Bit 0 blend=1, src=SrcAlpha (6 << 1 = 12), dst=One (0 << 5 = 0) => 13 (0x000D).
        alpha: Some((0x000D, 0)),
        ..default()
    };
    oblivion_nif::apply(&mut additive_props, &d, &[0]);
    let mut rec_tex = RecordTextures::default();
    let (mat_add, _) = shape_material_with(&additive_props, &mut triangle(), &mut rec_tex, Tangents::Generate);
    assert_eq!(mat_add.base.alpha_mode, AlphaMode::Add);
    assert!(mat_add.base.unlit, "additive TES4 flipbook shape must stay unlit regardless of sun angle");
    assert_ne!(mat_add.base.emissive, LinearRgba::BLACK);
    let anim = mat_add.extension.oblivion_flip.expect("flip animation attached");
    assert!(anim.changes(&mat_add.base, 1.1)[0].is_some(), "flipbook advances on second frame");

    // 2. Generic lit TES4 shape with authored NiMaterialProperty.emissive_color and glow map
    //    applies TES4_GLOW_EMISSIVE_GAIN while leaving FNV shader shapes untouched.
    let d_glow = Decoded {
        lineage: vec![
            vec!["NiTriStrips".into()],         // 0
            vec!["NiTexturingProperty".into()], // 1
            vec!["NiSourceTexture".into()],     // 2
        ],
        blocks: vec![
            Ok(block(vec![("properties", V::RefList(vec![1]))])),
            Ok(block(vec![("glow_texture", V::Struct(block(vec![("source", V::Ref(2))])))])),
            Ok(tex_src("synth_flora_g.dds")),
        ],
    };
    let mut lit_glow = Props {
        oblivion_texturing: true,
        emissive: Some([0.5, 0.7, 0.6]),
        ..default()
    };
    oblivion_nif::apply(&mut lit_glow, &d_glow, &[0]);
    let (mat_glow, _) = shape_material_with(&lit_glow, &mut triangle(), &mut rec_tex, Tangents::Generate);
    assert!(mat_glow.base.emissive_texture.is_some());
    assert!(!mat_glow.base.unlit);
    assert!(
        (mat_glow.base.emissive.green - 0.7 * oblivion_nif::TES4_GLOW_EMISSIVE_GAIN).abs() < 1e-4,
        "lit TES4 glow-mapped emissive should receive TES4_GLOW_EMISSIVE_GAIN: {:?}",
        mat_glow.base.emissive
    );

    // FNV shader shape with same emissive & glow stays strictly unboosted.
    let fnv_glow = Props {
        shader: true,
        oblivion_texturing: false,
        emissive: Some([0.5, 0.7, 0.6]),
        glow: Some("synth_flora_g.dds".into()),
        ..default()
    };
    let (mat_fnv, _) = shape_material_with(&fnv_glow, &mut triangle(), &mut rec_tex, Tangents::Generate);
    assert!(
        (mat_fnv.base.emissive.green - 0.7).abs() < 1e-4,
        "FNV shader emissive must remain unchanged: {:?}",
        mat_fnv.base.emissive
    );
}

#[test]
fn shaderless_glow_sampling_is_linear_only_for_tes4_and_srgb_for_fnv_fo3() {
    // Identical shaderless NiTexturingProperty + NiMaterialProperty emissive/glow props
    // evaluated under TES4 (`is_oblivion = true`) vs FNV/FO3 (`is_oblivion = false`).
    let shared_props = Props {
        shader: false,
        oblivion_texturing: true,
        textures: vec!["synth_panel.dds".into()],
        glow: Some("synth_panel_g.dds".into()),
        emissive: Some([0.6, 0.4, 0.2]),
        ..default()
    };
    let aids = crate::env_map::EnvAids::default();

    let mut tes4_tex = RecordTextures::default();
    let _ = shape_material_for_game(
        &shared_props,
        &mut triangle(),
        &mut tes4_tex,
        Tangents::Generate,
        &aids,
        true,
    );
    let tes4_glow_srgb = tes4_tex
        .asked
        .iter()
        .find(|(p, _)| p == "synth_panel_g.dds")
        .map(|(_, srgb)| *srgb);
    assert_eq!(
        tes4_glow_srgb,
        Some(false),
        "TES4 shaderless glow map must sample linear: {:?}",
        tes4_tex.asked
    );

    let mut fnv_fo3_tex = RecordTextures::default();
    let _ = shape_material_for_game(
        &shared_props,
        &mut triangle(),
        &mut fnv_fo3_tex,
        Tangents::Generate,
        &aids,
        false,
    );
    let fnv_glow_srgb = fnv_fo3_tex
        .asked
        .iter()
        .find(|(p, _)| p == "synth_panel_g.dds")
        .map(|(_, srgb)| *srgb);
    assert_eq!(
        fnv_glow_srgb,
        Some(true),
        "FNV/FO3 shaderless glow map must remain sRGB unchanged: {:?}",
        fnv_fo3_tex.asked
    );
}

#[test]
fn black_emissive_tes4_shape_without_glow_slot_does_not_probe_sibling_glow_map() {
    struct WithSiblingGlow(RecordTextures);
    impl TextureSource for WithSiblingGlow {
        fn texture(&mut self, raw_path: &str, srgb: bool) -> Option<Handle<Image>> {
            self.0.texture(raw_path, srgb)
        }
        fn lacks_alpha(&self, h: &Handle<Image>) -> bool {
            self.0.lacks_alpha(h)
        }
        fn alpha_is_mask(&self, raw_path: &str) -> bool {
            self.0.alpha_is_mask(raw_path)
        }
        fn alpha_is_opaque(&self, raw_path: &str) -> bool {
            self.0.alpha_is_opaque(raw_path)
        }
        fn exists(&self, raw_path: &str) -> bool {
            raw_path.eq_ignore_ascii_case("synth_gem.dds")
                || raw_path.eq_ignore_ascii_case("synth_gem_g.dds")
        }
        fn resolve(&self, raw_path: &str) -> String {
            self.0.resolve(raw_path)
        }
        fn pbr_set(&mut self, resolved_diffuse: &str) -> Option<crate::authored::PbrSet> {
            self.0.pbr_set(resolved_diffuse)
        }
        fn authored_on(&self) -> bool {
            self.0.authored_on()
        }
    }

    // Generic shaderless TES4 shape (e.g. a gem or clutter mesh) with black emissive
    // and NO `NiTexturingProperty.glow_texture` slot, even when a sibling `_g.dds` exists
    // in the archive (`B125`).
    let mut props = Props {
        shader: false,
        oblivion_texturing: true,
        textures: vec!["synth_gem.dds".into()],
        glow: None,
        emissive: None,
        ..default()
    };
    props.tes4 = Some(Box::default());
    let mut rec_tex = WithSiblingGlow(RecordTextures::default());
    let aids = crate::env_map::EnvAids::default();
    let (mat, _) = shape_material_for_game(
        &props,
        &mut triangle(),
        &mut rec_tex,
        Tangents::Generate,
        &aids,
        true,
    );
    assert!(
        mat.base.emissive_texture.is_none(),
        "black-emissive TES4 shape without glow_texture slot must not bind sibling _g.dds"
    );
    assert_eq!(
        mat.base.emissive,
        LinearRgba::BLACK,
        "black-emissive TES4 shape must stay non-emissive"
    );
}
