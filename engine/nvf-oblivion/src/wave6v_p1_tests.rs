//! Generic unit & ECS tests for TES4 interior lighting/fill calibration,
//! dialogue camera wall-collision avoidance, `.tri` `HairMorph` differential
//! geometry scaling, per-instance live `NiFlipController` sequence playback,
//! real `1280×720` paginated Spell Purchase layout + transactions, unified
//! line-window rolled Scroll Reader + Take/Close, proportional Chargen
//! illustrations, and compact Stats vitals bars.

use std::sync::Arc;
use std::time::Duration;

use bevy::app::HierarchyPropagatePlugin;
use bevy::app::PropagateSet;
use bevy::camera::{ComputedCameraValues, RenderTargetInfo};
use bevy::prelude::*;
use bevy::text::{FontCx, RemSize, ScaleCx, TextPipeline};
use bevy::ui::ui_surface::UiSurface;
use bevy::ui::update::propagate_ui_target_cameras;
use bevy::ui::{
    sync_font_size_to_em_size, ui_layout_system, ComputedNode, ComputedUiRenderTargetInfo,
    ComputedUiTargetCamera, UiGlobalTransform, UiScale, UiTargetCamera,
};
use fnv_actor::oblivion_facegen::apply_hair_length_morph;
use fnv_actor::tri::{Tri, TriMorph};
use fnv_game::game::{menus, OpenBook};
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_nif::flip::FlipController;
use fnv_nif::scene::Decoded;
use fnv_sim::FormId;
use nvf_assets::anim_play::{Clip, Playing};
use nvf_assets::nif_material::NifMaterial;
use nvf_assets::nif_spawn::oblivion_nif::OblivionFlipAnim;
use nvf_play::book_menu::{BookButton, BookCommand, BookView};
use nvf_play::script::ScriptState;
use nvf_play::ui_pointer::PointerState;

use crate::lighting::{
    sync_dialogue_portrait_fill_with_state, tes4_interior_ambient, tes4_light_params,
    OblivionDialoguePortraitFill,
};
use crate::oblivion_draw_hooks::book_hook;
use crate::oblivion_flip_anim::{
    advance_oblivion_flip_instances, OblivionFlipInstance, OblivionFlipSequenceEvent,
};
use crate::oblivion_menu::assets::OblivionBsaAssets;
use crate::oblivion_menu::live_submenus::{
    execute_spell_purchase, service_status_color, spawn_simple_parchment_card,
    spawn_spell_purchase_card, spell_purchase_visible_slice, ServiceCardBodyClip, ServiceStatus,
    ServiceStatusTone, SubmenuAction, SERVICE_CARD_OUTER_BORDER_PX, SPELL_PURCHASE_VISIBLE_ROWS,
};
use crate::oblivion_menu::stats::{STATS_VITALS_BAR_MAX_WIDTH_PX, STATS_VITALS_BAR_WIDTH_PX};
use crate::oblivion_menu::style::{OblivionUiKit, SerifLabel, CRIMSON, FATIGUE_GREEN};
use crate::oblivion_menu::submenus::{
    chargen_draft_illustration_path, chargen_illustration_node, loading_screen_illu_node,
    paginate_scroll_pages, scroll_layout_metrics, scroll_reader_sheet_padding,
    scroll_wrapped_lines, spawn_book_reader_bsa, spawn_loading_screen_bsa, BookReaderView,
    ChargenCardView, LoadingScreenView, ScrollViewport, SCROLL_SCRIPT_FONT_SIZE,
    SCROLL_SHEET_PADDING_BOTTOM_PX, SCROLL_SHEET_PADDING_TOP_PX,
};

// =============================================================================
// Slice 1: Interior Ambient & Point-Light Calibration
// =============================================================================

#[test]
fn interior_ambient_respects_directional_scale_and_avoids_cool_washout() {
    let dir_lit = tes4_interior_ambient([70, 70, 70], [20, 20, 20]);
    let nodir_lit = tes4_interior_ambient([70, 70, 70], [0, 0, 0]);
    assert!(
        dir_lit[0] < nodir_lit[0],
        "directional interior must scale slightly lower than ambient-only: dir={dir_lit:?} nodir={nodir_lit:?}"
    );
    let dim_cool = tes4_interior_ambient([18, 19, 22], [0, 0, 0]);
    assert!(
        dim_cool[2] < 0.11 && (dim_cool[2] - dim_cool[0]) < 0.015,
        "cool dark interior must not amplify blue-green cast: {dim_cool:?}"
    );
    let (fade, rad) = tes4_light_params(1.0, 256.0, false);
    assert!(fade > 0.8 && fade < 1.0, "calibrated TES4 fade={fade}");
    assert!(rad > 256.0 && rad < 280.0, "calibrated TES4 radius={rad}");
}

// =============================================================================
// Slice 2: Dialogue Camera, Portrait Fill ECS, HairMorph & Per-Instance Flips
// =============================================================================

#[test]
fn dialogue_camera_pulls_forward_in_front_of_blocking_wall_and_works_in_narrow_corridor() {
    let face = [0.0, 0.0, 110.0];
    let player_eye = [0.0, 80.0, 110.0];

    let (narrow, _) = nvf_play::dialogue_zoom::resolve_dialogue_camera_clear(
        face,
        player_eye,
        0.0,
        |o, dir, max_d| {
            if dir[1].abs() > 1e-4 {
                let t = (42.0 - o[1]) / dir[1];
                if t > 0.0 && t <= max_d {
                    return Some(t);
                }
            }
            None
        },
    )
    .expect("narrow corridor (< 56u) must still produce an unobstructed camera");
    assert!(
        narrow[1] > 20.0 && narrow[1] < 38.0,
        "camera must sit safely in front of y=42 wall: {narrow:?}"
    );
    assert!((narrow[2] - 110.0).abs() < 1e-3);

    let clear = nvf_play::dialogue_zoom::resolve_dialogue_camera_clear(
        face,
        player_eye,
        0.0,
        |_, _, _| None,
    );
    assert!(clear.is_none());
}

#[test]
fn dialogue_camera_lateral_near_plane_hit_triggers_pullback() {
    let face = [0.0, 0.0, 100.0];
    let player_eye = [0.0, 90.0, 100.0];

    let resolved = nvf_play::dialogue_zoom::resolve_dialogue_camera_clear(
        face,
        player_eye,
        0.0,
        |o, dir, max_d| {
            if dir[1].abs() < 1e-4 {
                return None;
            }
            let t1 = (55.0 - o[1]) / dir[1];
            let t2 = (65.0 - o[1]) / dir[1];
            let t = t1.min(t2);
            if t > 0.0 && t <= max_d {
                let hx = o[0] + dir[0] * t;
                if (3.5..=8.5).contains(&hx) {
                    return Some(t);
                }
            }
            None
        },
    );
    let (pos, _) = resolved.expect("lateral near-plane obstacle must pull/reposition camera");
    assert!(
        pos[1] < 55.0 || pos[0].abs() > 10.0,
        "repositioned camera must clear lateral pillar: {pos:?}"
    );
}

#[derive(Resource, Default)]
struct PortraitFillDriver {
    active_face: Option<[f32; 3]>,
    cam_eye: Option<[f32; 3]>,
    in_interior: bool,
    ambient_lum: f32,
    is_oblivion: bool,
}

fn drive_portrait_fill(
    mut commands: Commands,
    driver: Res<PortraitFillDriver>,
    mut existing: Query<(Entity, &mut Transform, &mut PointLight), With<OblivionDialoguePortraitFill>>,
) {
    sync_dialogue_portrait_fill_with_state(
        &mut commands,
        driver.active_face,
        driver.cam_eye,
        driver.in_interior,
        driver.ambient_lum,
        driver.is_oblivion,
        &mut existing,
    );
}

#[test]
fn dialogue_portrait_fill_ecs_spawns_moves_and_cleans_up_when_dialogue_ends() {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    app.insert_resource(PortraitFillDriver {
        active_face: None,
        cam_eye: Some([10.0, 92.0, 120.0]),
        in_interior: true,
        ambient_lum: 0.05,
        is_oblivion: true,
    });
    app.add_systems(Update, drive_portrait_fill);

    app.update();
    assert_eq!(
        app.world_mut()
            .query::<&OblivionDialoguePortraitFill>()
            .iter(app.world())
            .count(),
        0
    );

    app.world_mut().resource_mut::<PortraitFillDriver>().active_face = Some([10.0, 20.0, 120.0]);
    app.update();
    let spawned: Vec<(Vec3, f32)> = app
        .world_mut()
        .query_filtered::<(&Transform, &PointLight), With<OblivionDialoguePortraitFill>>()
        .iter(app.world())
        .map(|(t, l)| (t.translation, l.intensity))
        .collect();
    assert_eq!(spawned.len(), 1);
    let (pos_a, inten_a) = spawned[0];
    assert!(
        inten_a > 4_000.0 && inten_a < 12_000.0,
        "portrait fill intensity must align with lights::lumens without close-range blowout, got {inten_a}"
    );

    app.world_mut().resource_mut::<PortraitFillDriver>().active_face = Some([50.0, 20.0, 120.0]);
    app.update();
    let moved: Vec<Vec3> = app
        .world_mut()
        .query_filtered::<&Transform, With<OblivionDialoguePortraitFill>>()
        .iter(app.world())
        .map(|t| t.translation)
        .collect();
    assert_eq!(moved.len(), 1);
    assert!((moved[0] - pos_a).length() > 10.0);

    app.world_mut().resource_mut::<PortraitFillDriver>().active_face = None;
    app.update();
    assert_eq!(
        app.world_mut()
            .query::<&OblivionDialoguePortraitFill>()
            .iter(app.world())
            .count(),
        0
    );

    {
        let mut drv = app.world_mut().resource_mut::<PortraitFillDriver>();
        drv.active_face = Some([10.0, 20.0, 120.0]);
        drv.is_oblivion = false;
    }
    app.update();
    assert_eq!(
        app.world_mut()
            .query::<&OblivionDialoguePortraitFill>()
            .iter(app.world())
            .count(),
        0
    );
}

#[test]
fn generic_hair_length_morph_scales_tall_crown_and_rejects_unrelated_singleton_morph() {
    let tri = Tri {
        vertices: 3,
        triangles: vec![[0, 1, 2]],
        quads: 0,
        positions: vec![[0.0, 0.0, 1.0], [1.0, 0.0, 10.0], [0.0, 0.0, 17.8]],
        morphs: vec![TriMorph {
            label: "HairMorph".to_string(),
            scale: 0.001,
            deltas: vec![[0, 0, 0], [0, 0, 1200], [0, 0, 5230]],
        }],
        modifiers: Vec::new(),
        residue: 0,
    };

    let mut tall = tri.positions.clone();
    assert!(apply_hair_length_morph(&mut tall, &tri, 1.0));
    assert!((tall[0][2] - 1.0).abs() < 1e-4);
    assert!((tall[1][2] - 11.2).abs() < 1e-4);
    assert!((tall[2][2] - 23.03).abs() < 1e-4);

    let unrelated = Tri {
        morphs: vec![TriMorph {
            label: "UnrelatedShapeKey".to_string(),
            scale: 0.001,
            deltas: vec![[0, 0, 500], [0, 0, 1200], [0, 0, 5230]],
        }],
        ..tri.clone()
    };
    let mut untouched = unrelated.positions.clone();
    assert!(!apply_hair_length_morph(&mut untouched, &unrelated, 1.0));
    assert_eq!(untouched, unrelated.positions);

    let mut base = tri.positions.clone();
    assert!(!apply_hair_length_morph(&mut base, &tri, 0.0));
    assert_eq!(base, tri.positions);
    let mut mismatched = vec![[0.0, 0.0, 1.0]];
    assert!(!apply_hair_length_morph(&mut mismatched, &tri, 1.0));
    assert!(!apply_hair_length_morph(&mut base, &tri, f32::NAN));
}

#[test]
fn flip_anim_two_entities_share_source_and_switch_sequences_independently_on_local_time() {
    use fnv_nif::{Struct, Value as V};
    let key = |t: f32, v: f32| {
        V::Struct(Struct {
            fields: vec![("time".into(), V::Float(t)), ("value".into(), V::Float(v))],
        })
    };
    let tex = |name: &str| {
        Struct {
            fields: vec![(
                "file_name".into(),
                V::Str {
                    index: None,
                    text: Some(name.into()),
                },
            )],
        }
    };
    let str_val = |s: &str| V::Str {
        index: None,
        text: Some(s.into()),
    };

    // Ambiguous multi-sequence manager: "Closed" (static frame 0) and "Open" (2.0x frequency,
    // CYCLE_CLAMP over 0..2s => frames 0 -> 1 -> 2 in 1.0s local time, held at frame 2).
    let decoded = Decoded {
        lineage: vec![
            vec!["NiFlipController".into()],         // 0
            vec!["NiBlendFloatInterpolator".into()], // 1
            vec!["NiSourceTexture".into()],          // 2
            vec!["NiSourceTexture".into()],          // 3
            vec!["NiSourceTexture".into()],          // 4
            vec!["NiControllerSequence".into()],     // 5 Closed
            vec!["NiFloatInterpolator".into()],      // 6 static 0
            vec!["NiControllerSequence".into()],     // 7 Open
            vec!["NiFloatInterpolator".into()],      // 8 0->2 over 2s
            vec!["NiFloatData".into()],              // 9
            vec!["NiControllerManager".into()],      // 10
        ],
        blocks: vec![
            Ok(Struct {
                fields: vec![
                    ("flags".into(), V::Int(0x28)),
                    ("sources".into(), V::RefList(vec![2, 3, 4])),
                    ("texture_slot".into(), V::Int(0)),
                    ("interpolator".into(), V::Ref(1)),
                    ("start_time".into(), V::Float(0.)),
                    ("stop_time".into(), V::Float(0.)),
                ],
            }),
            Ok(Struct { fields: vec![] }),
            Ok(tex("f0.dds")),
            Ok(tex("f1.dds")),
            Ok(tex("f2.dds")),
            Ok(Struct {
                fields: vec![
                    ("name".into(), str_val("Closed")),
                    ("cycle_type".into(), V::Int(2)),
                    ("start_time".into(), V::Float(0.)),
                    ("stop_time".into(), V::Float(1.)),
                    ("frequency".into(), V::Float(1.)),
                    (
                        "controlled_blocks".into(),
                        V::List(vec![V::Struct(Struct {
                            fields: vec![("controller".into(), V::Ref(0)), ("interpolator".into(), V::Ref(6))],
                        })]),
                    ),
                ],
            }),
            Ok(Struct {
                fields: vec![("value".into(), V::Float(0.))],
            }),
            Ok(Struct {
                fields: vec![
                    ("name".into(), str_val("Open")),
                    ("cycle_type".into(), V::Int(2)),
                    ("start_time".into(), V::Float(0.)),
                    ("stop_time".into(), V::Float(2.)),
                    ("frequency".into(), V::Float(2.)),
                    (
                        "controlled_blocks".into(),
                        V::List(vec![V::Struct(Struct {
                            fields: vec![("controller".into(), V::Ref(0)), ("interpolator".into(), V::Ref(8))],
                        })]),
                    ),
                ],
            }),
            Ok(Struct {
                fields: vec![("data".into(), V::Ref(9))],
            }),
            Ok(Struct {
                fields: vec![(
                    "data".into(),
                    V::Struct(Struct {
                        fields: vec![
                            ("interpolation".into(), V::Int(1)),
                            ("keys".into(), V::List(vec![key(0.0, 0.0), key(1.0, 1.0), key(2.0, 2.0)])),
                        ],
                    }),
                )],
            }),
            Ok(Struct {
                fields: vec![("controller_sequences".into(), V::RefList(vec![5, 7]))],
            }),
        ],
    };

    let ctrl = FlipController::read(&decoded, 0).expect("multi-sequence controller");
    assert!(!ctrl.has_unambiguous_default(), "ambiguous multi-sequence must abstain by default");

    let mut app = App::new();
    app.add_plugins(TaskPoolPlugin::default());
    app.init_resource::<Time>();
    app.init_resource::<Assets<Image>>();
    app.init_resource::<Assets<NifMaterial>>();
    app.add_message::<OblivionFlipSequenceEvent>();
    app.add_systems(Update, advance_oblivion_flip_instances);

    let (f0, f1, f2) = {
        let mut imgs = app.world_mut().resource_mut::<Assets<Image>>();
        (
            imgs.add(Image::default()),
            imgs.add(Image::default()),
            imgs.add(Image::default()),
        )
    };
    let anim = OblivionFlipAnim::from_tracks(vec![(
        ctrl,
        vec![Some(f0.clone()), Some(f1.clone()), Some(f2.clone())],
    )]);
    let shared_mat = {
        let mut mats = app.world_mut().resource_mut::<Assets<NifMaterial>>();
        let mut mat = NifMaterial::default();
        mat.extension.oblivion_flip = Some(Arc::new(anim));
        mats.add(mat)
    };

    // Spawn two independent entities sharing the single source NifMaterial handle.
    let ent_a = app.world_mut().spawn(MeshMaterial3d(shared_mat.clone())).id();
    let ent_b = app.world_mut().spawn(MeshMaterial3d(shared_mat.clone())).id();

    let step = |app: &mut App, dt_secs: f32| {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(dt_secs));
        app.update();
    };
    let tex_of = |app: &App, e: Entity| -> Option<Handle<Image>> {
        let h = &app.world().get::<MeshMaterial3d<NifMaterial>>(e).unwrap().0;
        app.world()
            .resource::<Assets<NifMaterial>>()
            .get(h)
            .and_then(|m| m.base.base_color_texture.clone())
    };

    // Advance global uptime to 5.0s before any sequence event: both abstain cleanly.
    step(&mut app, 0.0);
    step(&mut app, 5.0);
    assert_eq!(tex_of(&app, ent_a), None);
    assert_eq!(tex_of(&app, ent_b), None);

    // Trigger "Open" ONLY on entity A at uptime = 5.0s: starts at local t=0 (f0), NOT clamped f2!
    app.world_mut().write_message(OblivionFlipSequenceEvent {
        entity: ent_a,
        sequence: "Open".to_string(),
    });
    step(&mut app, 0.1);
    assert_eq!(tex_of(&app, ent_a), Some(f0.clone()), "late CYCLE_CLAMP must start at frame 0");
    assert_eq!(tex_of(&app, ent_b), None, "entity B must remain untouched when A switches");
    assert!(app.world().get::<OblivionFlipInstance>(ent_a).unwrap().isolated);

    // Advance 0.5s: at 2.0x sequence frequency -> 1.0s sample -> frame 1 (f1).
    step(&mut app, 0.5);
    assert_eq!(tex_of(&app, ent_a), Some(f1.clone()));
    assert_eq!(tex_of(&app, ent_b), None);

    // Advance 0.5s (2.0s sample -> f2) and another 2.0s (CYCLE_CLAMP holds f2).
    step(&mut app, 0.5);
    assert_eq!(tex_of(&app, ent_a), Some(f2.clone()));
    step(&mut app, 2.0);
    assert_eq!(tex_of(&app, ent_a), Some(f2.clone()), "CYCLE_CLAMP must hold final frame f2");

    // Now switch entity B to "Open" at global uptime ~8.1s: starts at f0 while A holds f2!
    app.world_mut().write_message(OblivionFlipSequenceEvent {
        entity: ent_b,
        sequence: "Open".to_string(),
    });
    step(&mut app, 0.1);
    assert_eq!(tex_of(&app, ent_a), Some(f2.clone()));
    assert_eq!(tex_of(&app, ent_b), Some(f0.clone()));
    assert_ne!(
        app.world().get::<MeshMaterial3d<NifMaterial>>(ent_a).unwrap().0.id(),
        app.world().get::<MeshMaterial3d<NifMaterial>>(ent_b).unwrap().0.id(),
        "divergent entities must own distinct isolated material handles"
    );

    // Advance 0.5s: entity B reaches f1 at 2.0x frequency while A stays held on f2.
    step(&mut app, 0.5);
    assert_eq!(tex_of(&app, ent_a), Some(f2));
    assert_eq!(tex_of(&app, ent_b), Some(f1));
}

#[test]
fn playing_ancestor_and_event_bound_flip_instances_match_frequency_and_direct_tracks_survive_unrelated_playing() {
    use fnv_nif::{Struct, Value as V};
    let key = |t: f32, v: f32| {
        V::Struct(Struct {
            fields: vec![("time".into(), V::Float(t)), ("value".into(), V::Float(v))],
        })
    };
    let tex = |name: &str| Struct {
        fields: vec![(
            "file_name".into(),
            V::Str {
                index: None,
                text: Some(name.into()),
            },
        )],
    };
    let str_val = |s: &str| V::Str {
        index: None,
        text: Some(s.into()),
    };

    // Multi-sequence NIF: Closed (static 0) and Open (start=0, stop=2, freq=2, CLAMP).
    let seq_decoded = Decoded {
        lineage: vec![
            vec!["NiFlipController".into()],         // 0
            vec!["NiBlendFloatInterpolator".into()], // 1
            vec!["NiSourceTexture".into()],          // 2
            vec!["NiSourceTexture".into()],          // 3
            vec!["NiSourceTexture".into()],          // 4
            vec!["NiControllerSequence".into()],     // 5 Closed
            vec!["NiFloatInterpolator".into()],      // 6
            vec!["NiControllerSequence".into()],     // 7 Open
            vec!["NiFloatInterpolator".into()],      // 8
            vec!["NiFloatData".into()],              // 9
            vec!["NiControllerManager".into()],      // 10
        ],
        blocks: vec![
            Ok(Struct {
                fields: vec![
                    ("flags".into(), V::Int(0x28)),
                    ("sources".into(), V::RefList(vec![2, 3, 4])),
                    ("texture_slot".into(), V::Int(0)),
                    ("interpolator".into(), V::Ref(1)),
                    ("start_time".into(), V::Float(0.)),
                    ("stop_time".into(), V::Float(0.)),
                ],
            }),
            Ok(Struct { fields: vec![] }),
            Ok(tex("f0.dds")),
            Ok(tex("f1.dds")),
            Ok(tex("f2.dds")),
            Ok(Struct {
                fields: vec![
                    ("name".into(), str_val("Closed")),
                    ("cycle_type".into(), V::Int(2)),
                    ("start_time".into(), V::Float(0.)),
                    ("stop_time".into(), V::Float(1.)),
                    ("frequency".into(), V::Float(1.)),
                    (
                        "controlled_blocks".into(),
                        V::List(vec![V::Struct(Struct {
                            fields: vec![("controller".into(), V::Ref(0)), ("interpolator".into(), V::Ref(6))],
                        })]),
                    ),
                ],
            }),
            Ok(Struct {
                fields: vec![("value".into(), V::Float(0.))],
            }),
            Ok(Struct {
                fields: vec![
                    ("name".into(), str_val("Open")),
                    ("cycle_type".into(), V::Int(2)),
                    ("start_time".into(), V::Float(0.)),
                    ("stop_time".into(), V::Float(2.)),
                    ("frequency".into(), V::Float(2.)),
                    (
                        "controlled_blocks".into(),
                        V::List(vec![V::Struct(Struct {
                            fields: vec![("controller".into(), V::Ref(0)), ("interpolator".into(), V::Ref(8))],
                        })]),
                    ),
                ],
            }),
            Ok(Struct {
                fields: vec![("data".into(), V::Ref(9))],
            }),
            Ok(Struct {
                fields: vec![(
                    "data".into(),
                    V::Struct(Struct {
                        fields: vec![
                            ("interpolation".into(), V::Int(1)),
                            ("keys".into(), V::List(vec![key(0.0, 0.0), key(1.0, 1.0), key(2.0, 2.0)])),
                        ],
                    }),
                )],
            }),
            Ok(Struct {
                fields: vec![("controller_sequences".into(), V::RefList(vec![5, 7]))],
            }),
        ],
    };

    // Direct non-sequenced delta flipbook (`delta = 0.5s`, `CYCLE_CLAMP` = 0x4).
    let direct_decoded = Decoded {
        lineage: vec![
            vec!["NiFlipController".into()],
            vec!["NiSourceTexture".into()],
            vec!["NiSourceTexture".into()],
            vec!["NiSourceTexture".into()],
        ],
        blocks: vec![
            Ok(Struct {
                fields: vec![
                    ("flags".into(), V::Int(0x4)),
                    ("sources".into(), V::RefList(vec![1, 2, 3])),
                    ("texture_slot".into(), V::Int(0)),
                    ("start_time".into(), V::Float(0.)),
                    ("stop_time".into(), V::Float(1.5)),
                    ("delta".into(), V::Float(0.5)),
                ],
            }),
            Ok(tex("d0.dds")),
            Ok(tex("d1.dds")),
            Ok(tex("d2.dds")),
        ],
    };

    let seq_ctrl = FlipController::read(&seq_decoded, 0).unwrap();
    let direct_ctrl = FlipController::read(&direct_decoded, 0).unwrap();

    fn step_playing(
        time: Res<Time>,
        mut playing: Query<&mut Playing>,
        mut transforms: Query<&mut Transform>,
    ) {
        let dt = time.delta_secs();
        for mut p in &mut playing {
            p.step(dt, false, &mut transforms);
        }
    }

    let mut app = App::new();
    app.add_plugins(TaskPoolPlugin::default());
    app.init_resource::<Time>();
    app.init_resource::<Assets<Image>>();
    app.init_resource::<Assets<NifMaterial>>();
    app.add_message::<OblivionFlipSequenceEvent>();
    app.add_systems(
        Update,
        (step_playing, advance_oblivion_flip_instances).chain(),
    );

    let (f0, f1, f2) = {
        let mut imgs = app.world_mut().resource_mut::<Assets<Image>>();
        (
            imgs.add(Image::default()),
            imgs.add(Image::default()),
            imgs.add(Image::default()),
        )
    };
    let seq_mat = {
        let mut mats = app.world_mut().resource_mut::<Assets<NifMaterial>>();
        let mut mat = NifMaterial::default();
        mat.extension.oblivion_flip = Some(Arc::new(OblivionFlipAnim::from_tracks(vec![(
            seq_ctrl,
            vec![Some(f0.clone()), Some(f1.clone()), Some(f2.clone())],
        )])));
        mats.add(mat)
    };
    let direct_mat = {
        let mut mats = app.world_mut().resource_mut::<Assets<NifMaterial>>();
        let mut mat = NifMaterial::default();
        mat.extension.oblivion_flip = Some(Arc::new(OblivionFlipAnim::from_tracks(vec![(
            direct_ctrl,
            vec![Some(f0.clone()), Some(f1.clone()), Some(f2.clone())],
        )])));
        mats.add(mat)
    };

    let empty_clip = |name: &str, stop: f32, frequency: f32| Clip {
        name: name.to_string(),
        start: 0.0,
        stop,
        frequency,
        cycle_type: 2,
        tracks: Vec::new(),
        priorities: Vec::new(),
        skipped: 0,
        accum_root: None,
        text_keys: Vec::new(),
        visibility: Vec::new(),
        emitters: Vec::new(),
        materials: Vec::new(),
        free: Vec::new(),
        free_visibility: Vec::new(),
        lights: Vec::new(),
        head_track: None,
    };

    // Entity A: child of parent carrying `Playing::new("Open", start=0, stop=2, freq=2, CLAMP)`.
    let open_clip = empty_clip("Open", 2.0, 2.0);
    let parent_a = app
        .world_mut()
        .spawn(Playing::new("synth.nif", &open_clip, |_| None))
        .id();
    let ent_a = app
        .world_mut()
        .spawn((MeshMaterial3d(seq_mat.clone()), ChildOf(parent_a)))
        .id();

    // Entity B: same source material, bound by `OblivionFlipSequenceEvent("Open")`.
    let ent_b = app.world_mut().spawn(MeshMaterial3d(seq_mat)).id();

    // Entity C: direct non-sequenced flipbook under an unrelated `Playing` ancestor.
    let idle_clip = empty_clip("UnrelatedIdle", 1.0, 1.0);
    let parent_c = app
        .world_mut()
        .spawn(Playing::new("synth.nif", &idle_clip, |_| None))
        .id();
    let ent_c = app
        .world_mut()
        .spawn((MeshMaterial3d(direct_mat), ChildOf(parent_c)))
        .id();

    let step = |app: &mut App, dt_secs: f32| {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(dt_secs));
        app.update();
    };
    let tex_of = |app: &App, e: Entity| -> Option<Handle<Image>> {
        let h = &app.world().get::<MeshMaterial3d<NifMaterial>>(e).unwrap().0;
        app.world()
            .resource::<Assets<NifMaterial>>()
            .get(h)
            .and_then(|m| m.base.base_color_texture.clone())
    };

    // Bind B at t = 0.00s so A (Playing) and B (Event) start together on frame 0.
    app.world_mut().write_message(OblivionFlipSequenceEvent {
        entity: ent_b,
        sequence: "Open".to_string(),
    });
    step(&mut app, 0.0);
    assert_eq!(tex_of(&app, ent_a), Some(f0.clone()), "t=0.00s Playing A -> f0");
    assert_eq!(tex_of(&app, ent_b), Some(f0.clone()), "t=0.00s Event B -> f0");
    assert_eq!(tex_of(&app, ent_c), Some(f0.clone()), "t=0.00s direct C -> f0");

    // At t = 0.25s: 0.25 * 2.0 = 0.50s -> BOTH A and B stay on f0 (no double frequency!).
    step(&mut app, 0.25);
    assert_eq!(tex_of(&app, ent_a), Some(f0.clone()), "t=0.25s Playing A must stay f0");
    assert_eq!(tex_of(&app, ent_b), Some(f0.clone()), "t=0.25s Event B must stay f0");
    assert_eq!(tex_of(&app, ent_c), Some(f0.clone()), "t=0.25s direct C -> f0");

    // At t = 0.50s: 0.50 * 2.0 = 1.00s -> BOTH A and B hit f1 (not f2!); direct C hits f1.
    step(&mut app, 0.25);
    assert_eq!(tex_of(&app, ent_a), Some(f1.clone()), "t=0.50s Playing A -> f1");
    assert_eq!(tex_of(&app, ent_b), Some(f1.clone()), "t=0.50s Event B -> f1");
    assert_eq!(tex_of(&app, ent_c), Some(f1.clone()), "t=0.50s direct C must advance under unrelated Playing");

    // At t = 1.00s: 1.00 * 2.0 = 2.00s -> BOTH A and B hit f2 and hold it; direct C hits f2.
    step(&mut app, 0.50);
    assert_eq!(tex_of(&app, ent_a), Some(f2.clone()), "t=1.00s Playing A -> f2");
    assert_eq!(tex_of(&app, ent_b), Some(f2.clone()), "t=1.00s Event B -> f2");
    assert_eq!(tex_of(&app, ent_c), Some(f2.clone()), "t=1.00s direct C -> f2");

    // At t = 2.00s: CLAMP holds f2 on both A and B.
    step(&mut app, 1.00);
    assert_eq!(tex_of(&app, ent_a), Some(f2.clone()));
    assert_eq!(tex_of(&app, ent_b), Some(f2));
}

// =============================================================================
// Slice 3: 720p Spell Purchase Layout & Transactions, Unified Scroll Reader, Chargen & Stats
// =============================================================================

#[test]
fn loading_screen_uses_full_bleed_without_4_3_pillarbox_seam() {
    let illu = loading_screen_illu_node();
    assert_eq!(illu.width, Val::Percent(100.0));
    assert_eq!(illu.height, Val::Percent(100.0));
    assert!(illu.aspect_ratio.is_none());

    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    app.init_resource::<Assets<Image>>();
    let kit = OblivionUiKit::default();
    let bsa = OblivionBsaAssets::default();
    let view = LoadingScreenView {
        art_path: None,
        tip_text: "Watch your footing in ancient ruins.".to_string(),
        progress: 0.65,
    };
    app.world_mut()
        .commands()
        .spawn(Node::default())
        .with_children(|p| {
            spawn_loading_screen_bsa(p, &kit, &bsa, &view);
        });
    app.update();
}

#[test]
fn real_scroll_reader_unified_line_windows_reach_final_line_and_handle_take_and_close() {
    let pad = scroll_reader_sheet_padding();
    assert_eq!(pad.top, Val::Px(SCROLL_SHEET_PADDING_TOP_PX));
    assert_eq!(pad.bottom, Val::Px(SCROLL_SHEET_PADDING_BOTTOM_PX));
    assert!(SCROLL_SHEET_PADDING_BOTTOM_PX >= 44.0);
    assert!(SCROLL_SCRIPT_FONT_SIZE >= 22.0);

    // 1. Single-chunk overflow counterexample: 160 repetitions of a 4-letter word + space (~800 bytes)
    //    plus a unique closing token. Previously collapsed into 1 chunk with can_next == false.
    let single_chunk_overflow = format!("{}FINAL_TOKEN_800", "word ".repeat(160));
    let (max_chars, vis_lines) = scroll_layout_metrics(1280.0, 720.0, SCROLL_SCRIPT_FONT_SIZE);
    let pages_800 = paginate_scroll_pages(&single_chunk_overflow, vis_lines, max_chars);
    assert!(
        pages_800.len() > 1,
        "800-byte scroll exceeding {vis_lines} lines must paginate into >1 windows"
    );
    assert!(
        pages_800.last().unwrap().contains("FINAL_TOKEN_800"),
        "last page must contain final token"
    );

    // 2. Multi-page scroll: zero lines skipped between consecutive windows.
    let multi_scroll = (1..=45)
        .map(|i| format!("Line {i:02}: chronicle entry on rolled parchment."))
        .collect::<Vec<_>>()
        .join("\n");
    let all_wrapped = scroll_wrapped_lines(&multi_scroll, max_chars);
    let multi_pages = paginate_scroll_pages(&multi_scroll, vis_lines, max_chars);
    let rejoined: Vec<String> = multi_pages
        .iter()
        .flat_map(|p| p.lines().map(str::to_string))
        .collect();
    assert_eq!(rejoined, all_wrapped, "unified pagination must not skip or duplicate any line");

    // 3. Multibyte UTF-8 text & unbroken long word wrap cleanly with zero dropped chars.
    let multibyte = format!("{}ENDE_UTF8", "Äöüß日本語テスト ".repeat(80));
    let utf8_pages = paginate_scroll_pages(&multibyte, vis_lines, max_chars);
    assert!(utf8_pages.len() > 1);
    assert!(utf8_pages.last().unwrap().contains("ENDE_UTF8"));

    let unbroken = format!("{} TAIL_UNBROKEN", "X".repeat(140));
    let unbroken_pages = paginate_scroll_pages(&unbroken, vis_lines, max_chars);
    let total_xs: usize = unbroken_pages
        .iter()
        .flat_map(|p| p.chars())
        .filter(|&c| c == 'X')
        .count();
    assert_eq!(total_xs, 140);
    assert!(unbroken_pages.last().unwrap().contains("TAIL_UNBROKEN"));

    // 4. Real production `book_hook::draw_oblivion` + `nvf_play::book_menu::keys` end-to-end:
    //    navigate single-chunk overflow to final page, verify Text shows FINAL_TOKEN_800,
    //    click BookButton::Take -> 1 inventory transfer, and BookButton::Close -> 0 transfer.
    let run_scroll_session = |text: String, take_at_end: bool| -> (usize, bool, i32, bool) {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.init_resource::<Assets<Image>>();
        app.init_resource::<ButtonInput<KeyCode>>();
        app.add_message::<bevy::input::mouse::MouseWheel>();
        app.init_resource::<BookView>();

        let book_base = FormId(0x000AA084);
        let mut forms_val = fnv_sim::FormStore::default();
        forms_val.sigs.insert(FormId::PLAYER_BASE, *b"NPC_");
        forms_val.sigs.insert(book_base, *b"BOOK");
        forms_val.bases.insert(
            FormId::PLAYER_BASE,
            crate::test_fixtures::base(
                FormId::PLAYER_BASE.0,
                Some("Player"),
                fnv_sim::forms::BaseData::Actor(fnv_sim::forms::ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            ),
        );
        forms_val.bases.insert(
            book_base,
            crate::test_fixtures::base(
                book_base.0,
                Some("Test Scroll"),
                crate::test_fixtures::item(fnv_sim::forms::ItemKind::Book),
            ),
        );
        let forms: &'static fnv_sim::FormStore = Box::leak(Box::new(forms_val));
        let refs: &'static fnv_sim::RefTable = Box::leak(Box::new(fnv_sim::RefTable::default()));
        let mut sim = nvf_play::sim::SimState {
            forms,
            refs,
            world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
        };
        let book_ref = sim
            .world
            .place(book_base, None, [0.0; 3], [0.0; 3], 1)
            .expect("place world scroll reference");
        let mut script = ScriptState::over_plugins(&[]);
        {
            let game = &mut script.rt.as_mut().unwrap().game;
            game.menu = Some(menus::BOOK);
            game.open_book = Some(Arc::new(OpenBook {
                serial: 1,
                book: book_base,
                reference: Some(book_ref),
                can_take: true,
                is_scroll: true,
                title: "Test Scroll".into(),
                text,
            }));
        }
        app.insert_resource(script);
        app.insert_resource(sim);
        app.add_systems(
            Update,
            (nvf_play::book_menu::keys, book_hook::draw_oblivion).chain(),
        );

        // Initial draw computes total_pages from unified line windows.
        app.update();
        let total_pages = app.world().resource::<BookView>().total_pages;
        assert!(total_pages > 1, "production draw_oblivion must enable paging on 800-byte scroll");

        // Navigate page by page via real BookCommand::Next until final page.
        while app.world().resource::<BookView>().can_next() {
            app.world_mut()
                .resource_mut::<BookView>()
                .apply(BookCommand::Next);
            app.update();
        }
        let saw_final_token = app
            .world_mut()
            .query::<&SerifLabel>()
            .iter(app.world())
            .any(|l| l.text.contains("FINAL_TOKEN_800"))
            || app
                .world_mut()
                .query::<&Text>()
                .iter(app.world())
                .any(|t| t.0.contains("FINAL_TOKEN_800"));

        // Click real BookButton::Take or BookButton::Close spawned on the scroll reader.
        let target_btn = if take_at_end {
            BookButton::Take
        } else {
            BookButton::Close
        };
        let btn_entity = app
            .world_mut()
            .query::<(Entity, &BookButton)>()
            .iter(app.world())
            .find(|(_, b)| **b == target_btn)
            .map(|(e, _)| e)
            .expect("production scroll reader must spawn live BookButton");
        app.world_mut()
            .entity_mut(btn_entity)
            .insert(PointerState::Pressed);
        app.update();

        let count = app
            .world_mut()
            .resource_mut::<nvf_play::sim::SimState>()
            .world
            .item_count(FormId::PLAYER_REF, book_base)
            .unwrap_or(0);
        let closed = app
            .world()
            .resource::<ScriptState>()
            .rt
            .as_ref()
            .is_some_and(|rt| rt.game.menu.is_none())
            || !app
                .world_mut()
                .resource_mut::<ScriptState>()
                .answer(None, "check");
        (total_pages, saw_final_token, count, closed)
    };

    let (pages_t, saw_final_t, taken_count, closed_t) =
        run_scroll_session(single_chunk_overflow.clone(), true);
    assert!(pages_t > 1 && saw_final_t, "final token must render on final scroll page");
    assert_eq!(taken_count, 1, "BookButton::Take must transfer exactly 1 scroll to inventory");
    assert!(closed_t, "BookButton::Take must close BookMenu");

    let (_, saw_final_c, close_count, closed_c) = run_scroll_session(single_chunk_overflow, false);
    assert!(saw_final_c);
    assert_eq!(close_count, 0, "BookButton::Close must not transfer scroll to inventory");
    assert!(closed_c, "BookButton::Close must close BookMenu");

    // 5. Verify submenu wrapper emits distinct ScrollTake vs Close actions.
    let mut sub_app = App::new();
    sub_app.add_plugins(MinimalPlugins);
    sub_app.init_resource::<Assets<Image>>();
    let kit = OblivionUiKit::default();
    let bsa = OblivionBsaAssets::default();
    let view = BookReaderView {
        title: "Submenu Scroll".into(),
        is_scroll: true,
        pages: pages_800,
        current_page: 0,
        scroll_line: 0,
        can_take: true,
    };
    sub_app
        .world_mut()
        .commands()
        .spawn(Node::default())
        .with_children(|p| {
            spawn_book_reader_bsa(p, &kit, &bsa, &view);
        });
    sub_app.update();
    let mut takes = 0usize;
    let mut closes = 0usize;
    for act in sub_app.world_mut().query::<&SubmenuAction>().iter(sub_app.world()) {
        match act {
            SubmenuAction::ScrollTake => takes += 1,
            SubmenuAction::Close => closes += 1,
            _ => {}
        }
    }
    assert_eq!(takes, 1, "Take button must emit distinct SubmenuAction::ScrollTake");
    assert_eq!(closes, 1, "Exit button must emit SubmenuAction::Close");
}

#[test]
fn scroll_reader_preserves_12_13_14_line_boundary_at_720p_and_redraws_on_resize() {
    use bevy::window::{PrimaryWindow, WindowResolution};

    let (max_chars_720, vis_lines_720) =
        scroll_layout_metrics(1280.0, 720.0, SCROLL_SCRIPT_FONT_SIZE);
    assert_eq!(vis_lines_720, 13, "expected 13 visible scroll lines at 1280x720");

    let run_boundary = |line_count: usize| -> (usize, Vec<String>) {
        let body = (1..=line_count)
            .map(|i| format!("row{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.init_resource::<Assets<Image>>();
        app.init_resource::<BookView>();
        app.world_mut().spawn((
            PrimaryWindow,
            Window {
                resolution: WindowResolution::new(1280, 720),
                ..default()
            },
        ));
        let mut script = ScriptState::over_plugins(&[]);
        {
            let game = &mut script.rt.as_mut().unwrap().game;
            game.menu = Some(menus::BOOK);
            game.open_book = Some(Arc::new(OpenBook {
                serial: line_count as u64,
                book: FormId(0x000AA090 + line_count as u32),
                reference: None,
                can_take: false,
                is_scroll: true,
                title: "Boundary Scroll".into(),
                text: body,
            }));
        }
        app.insert_resource(script);
        app.add_systems(Update, book_hook::draw_oblivion);

        app.update();
        let total_pages = app.world().resource::<BookView>().total_pages;
        let mut rendered_pages = Vec::new();
        loop {
            let page_text: String = app
                .world_mut()
                .query::<&SerifLabel>()
                .iter(app.world())
                .map(|l| l.text.clone())
                .filter(|t| t.contains("row"))
                .collect::<Vec<_>>()
                .join("\n");
            rendered_pages.push(page_text);
            if !app.world().resource::<BookView>().can_next() {
                break;
            }
            app.world_mut()
                .resource_mut::<BookView>()
                .apply(BookCommand::Next);
            app.update();
        }
        (total_pages, rendered_pages)
    };

    // 12 lines: 1 page, all 12 rows present.
    let (pages_12, texts_12) = run_boundary(12);
    assert_eq!(pages_12, 1);
    assert!(texts_12[0].contains("row1") && texts_12[0].contains("row12"));

    // 13 lines: 1 page at 1280x720, ALL 13 rows present (row13 must NEVER be dropped!).
    let (pages_13, texts_13) = run_boundary(13);
    assert_eq!(pages_13, 1);
    assert!(
        texts_13[0].contains("row12") && texts_13[0].contains("row13"),
        "13-line single-page scroll must render row13 verbatim: {:?}",
        texts_13[0]
    );

    // 14 lines: 2 pages at 1280x720, row13 on page 0 and row14 on page 1.
    let (pages_14, texts_14) = run_boundary(14);
    assert_eq!(pages_14, 2);
    assert!(texts_14[0].contains("row13") && !texts_14[0].contains("row14"));
    assert!(texts_14[1].contains("row14"));

    // Resize invalidation when page count remains 1 but line wrapping changes (1280 -> 760 width).
    let (max_chars_narrow, _) = scroll_layout_metrics(760.0, 720.0, SCROLL_SCRIPT_FONT_SIZE);
    assert!(max_chars_narrow < max_chars_720);
    let paragraph = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu";
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    app.init_resource::<Assets<Image>>();
    app.init_resource::<BookView>();
    let win_e = app
        .world_mut()
        .spawn((
            PrimaryWindow,
            Window {
                resolution: WindowResolution::new(1280, 720),
                ..default()
            },
        ))
        .id();
    let mut script = ScriptState::over_plugins(&[]);
    {
        let game = &mut script.rt.as_mut().unwrap().game;
        game.menu = Some(menus::BOOK);
        game.open_book = Some(Arc::new(OpenBook {
            serial: 99,
            book: FormId(0x000AA0FF),
            reference: None,
            can_take: false,
            is_scroll: true,
            title: "Resize Scroll".into(),
            text: paragraph.into(),
        }));
    }
    app.insert_resource(script);
    app.add_systems(Update, book_hook::draw_oblivion);
    app.update();
    let wide_lines: usize = app
        .world_mut()
        .query::<&SerifLabel>()
        .iter(app.world())
        .find(|l| l.text.contains("alpha"))
        .map(|l| l.text.lines().count())
        .unwrap_or(0);
    assert_eq!(app.world().resource::<BookView>().total_pages, 1);

    app.world_mut()
        .get_mut::<Window>(win_e)
        .unwrap()
        .resolution = WindowResolution::new(760, 720);
    app.update();
    let narrow_lines: usize = app
        .world_mut()
        .query::<&SerifLabel>()
        .iter(app.world())
        .find(|l| l.text.contains("alpha"))
        .map(|l| l.text.lines().count())
        .unwrap_or(0);
    assert_eq!(app.world().resource::<BookView>().total_pages, 1);
    assert!(
        narrow_lines > wide_lines,
        "viewport resize must invalidate and re-wrap even when page count stays 1: wide={wide_lines} narrow={narrow_lines}"
    );
}

#[test]
fn spell_purchase_720p_layout_bounds_last_row_and_executes_live_transactions() {
    // 24 long multiline translated spell names + long translated status banner.
    let spells: Vec<(FormId, String, i32)> = (0..24u32)
        .map(|i| {
            (
                FormId(0x4100 + i),
                format!(
                    "Beschwoerung der unendlichen\nFlammenwelle Nummer {i:02} mit langem Namen"
                ),
                45 + (i as i32) * 10,
            )
        })
        .collect();
    let (last_id, last_name, _) = spells.last().unwrap().clone();

    // Advance to the final page using the production paging helper.
    let mut scroll_offset = 0usize;
    for _ in 0..4 {
        ScrollViewport::scroll_by(
            &mut scroll_offset,
            SPELL_PURCHASE_VISIBLE_ROWS as i32,
            spells.len(),
            SPELL_PURCHASE_VISIBLE_ROWS,
        );
    }
    let (r_end, vis_end) = spell_purchase_visible_slice(&spells, scroll_offset);
    assert_eq!(r_end.end, spells.len());
    assert_eq!(vis_end.last().unwrap().0, last_id);

    // Run REAL Bevy Taffy `ui_layout_system` at 1280×720 to verify computed pixel bounds!
    let mut app = App::new();
    app.add_plugins(TaskPoolPlugin::default());
    app.add_plugins(HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate));
    app.add_plugins(HierarchyPropagatePlugin::<ComputedUiRenderTargetInfo>::new(PostUpdate));
    app.init_resource::<UiScale>();
    app.init_resource::<UiSurface>();
    app.init_resource::<TextPipeline>();
    app.init_resource::<FontCx>();
    app.init_resource::<RemSize>();
    app.init_resource::<ScaleCx>();
    app.init_resource::<Assets<Image>>();
    app.add_systems(
        PostUpdate,
        (
            ApplyDeferred,
            propagate_ui_target_cameras,
            sync_font_size_to_em_size,
            ui_layout_system,
        )
            .chain(),
    );
    app.configure_sets(
        PostUpdate,
        PropagateSet::<ComputedUiTargetCamera>::default()
            .after(propagate_ui_target_cameras)
            .before(ui_layout_system),
    );
    app.configure_sets(
        PostUpdate,
        PropagateSet::<ComputedUiRenderTargetInfo>::default()
            .after(propagate_ui_target_cameras)
            .before(ui_layout_system),
    );

    let target = RenderTargetInfo {
        physical_size: UVec2::new(1280, 720),
        scale_factor: 1.0,
    };
    let cam = app
        .world_mut()
        .spawn((
            Camera2d,
            Camera {
                computed: ComputedCameraValues {
                    target_info: Some(target),
                    ..default()
                },
                ..default()
            },
        ))
        .id();
    let kit = OblivionUiKit::default();
    let bsa = OblivionBsaAssets::default();
    let long_status = ServiceStatus::error(
        "Nicht genug Gold fuer diesen sehr langen\nuebersetzten Zauberspruch vorhanden (0 Strafe)",
    );
    app.world_mut()
        .commands()
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
            UiTargetCamera(cam),
        ))
        .with_children(|root| {
            spawn_spell_purchase_card(
                root,
                &kit,
                &bsa,
                FormId(55),
                1,
                "Magiergilde Haendler",
                500,
                &spells,
                scroll_offset,
                Some(&long_status),
            );
        });
    app.update();
    app.update();

    let (body_top, body_bottom) = {
        let mut q = app
            .world_mut()
            .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<ServiceCardBodyClip>>();
        let (node, tf) = q.iter(app.world()).next().expect("body clip node");
        let cy = tf.translation.y;
        let half_h = node.size().y * 0.5;
        assert!(node.size().y > 200.0, "body clip height={}", node.size().y);
        (cy - half_h, cy + half_h)
    };

    let last_row_rect = app
        .world_mut()
        .query::<(&SubmenuAction, &ComputedNode, &UiGlobalTransform)>()
        .iter(app.world())
        .find_map(|(act, node, tf)| match act {
            SubmenuAction::SpellBuy(q) if q.spell == last_id => {
                let half_h = node.size().y * 0.5;
                Some((tf.translation.y - half_h, tf.translation.y + half_h, node.size().y))
            }
            _ => None,
        })
        .expect("last spell row must be spawned on final page");
    let (row_top, row_bottom, row_h) = last_row_rect;
    assert!(row_h > 0.0, "last row must have positive computed height");
    assert!(
        row_top >= body_top - 0.5 && row_bottom <= body_bottom + 0.5,
        "last row [{row_top:.1}..{row_bottom:.1}] must sit strictly inside 720p body clip [{body_top:.1}..{body_bottom:.1}]"
    );

    // Execute live purchase transaction on last_id, then verify already-known & insufficient-funds controls.
    use fnv_game::oblivion_magic::purchase::Quote;
    let base = last_id.0 - 19;
    let mut shop = crate::t149b_tests::shop(base, None, &last_name);
    let w = shop.world_mut();
    let mut script = w.remove_resource::<ScriptState>().unwrap();
    let mut sim = w.remove_resource::<nvf_play::sim::SimState>().unwrap();
    let cache = w.remove_resource::<crate::oblivion_menu::OblivionMenuCache>().unwrap();
    let game = &mut script.rt.as_mut().unwrap().game;
    let seller = game.dialogue_actor().unwrap();
    let rows = fnv_game::oblivion_magic::purchase::offers(game, &sim.world, seller, &cache.magic);
    let quote = |spell| Quote {
        seller,
        serial: game.dialogue_serial,
        spell,
        cost: rows.iter().find(|r| r.0 == spell).unwrap().2,
    };
    let last = quote(last_id);
    let pricey = quote(FormId(base + 10));
    let last_cost = last.cost;
    let start_gold = last_cost + 1;
    let have = sim.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap();
    sim.world.remove_item(FormId::PLAYER_REF, GOLD_001, have - start_gold).unwrap();
    let buy_ok = execute_spell_purchase(Some(game), Some(&mut sim), &cache.magic, last);
    assert_eq!(buy_ok.tone, ServiceStatusTone::Ok);
    assert_eq!(
        sim.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0),
        start_gold - last_cost,
        "must debit gold exactly once"
    );
    assert!(
        script
            .rt
            .as_ref()
            .unwrap()
            .game
            .player
            .oblivion
            .as_ref()
            .unwrap()
            .known_spells
            .contains(&last_id),
        "must learn purchased spell"
    );

    // Already-known control: 0 gold debited, Error tone.
    let gold_after_buy = sim.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0);
    let buy_dup = execute_spell_purchase(
        Some(&mut script.rt.as_mut().unwrap().game),
        Some(&mut sim),
        &cache.magic,
        last,
    );
    assert_eq!(buy_dup.tone, ServiceStatusTone::Error);
    assert_eq!(
        sim.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0),
        gold_after_buy
    );

    // Insufficient-funds control: 0 gold debited, spell not learned, Error tone.
    let pricey_id = pricey.spell;
    let buy_poor = execute_spell_purchase(
        Some(&mut script.rt.as_mut().unwrap().game),
        Some(&mut sim),
        &cache.magic,
        pricey,
    );
    assert_eq!(buy_poor.tone, ServiceStatusTone::Error);
    assert_eq!(
        sim.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0),
        gold_after_buy
    );
    assert!(
        !script
            .rt
            .as_ref()
            .unwrap()
            .game
            .player
            .oblivion
            .as_ref()
            .unwrap()
            .known_spells
            .contains(&pricey_id)
    );

    // Missing-Game defensive guard: never debit SimState when Game is absent.
    let buy_no_game = execute_spell_purchase(None, Some(&mut sim), &cache.magic, pricey);
    assert_eq!(buy_no_game.tone, ServiceStatusTone::Error);
    assert_eq!(
        sim.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap_or(0),
        gold_after_buy,
        "missing Game must reject purchase before debiting SimState"
    );

    assert_eq!(service_status_color(ServiceStatusTone::Error), CRIMSON);
    assert_eq!(service_status_color(ServiceStatusTone::Ok), FATIGUE_GREEN);
}

#[test]
fn service_parchment_card_has_ornate_outer_border_and_non_overlapping_footer() {
    assert!(SERVICE_CARD_OUTER_BORDER_PX >= 6.0);

    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    app.init_resource::<Assets<Image>>();
    let kit = OblivionUiKit::default();
    let bsa = OblivionBsaAssets::default();
    let ok_status = ServiceStatus::ok("Bereit zum Training.");
    app.world_mut()
        .commands()
        .spawn(Node::default())
        .with_children(|p| {
            spawn_simple_parchment_card(
                p,
                &kit,
                &bsa,
                "Trainer — Skill Training",
                Some(&ok_status),
                |body| {
                    body.spawn(Text::new("Skill: Blade (Current: 25 / Trainer Max: 70)"));
                },
                &[
                    ("Train (+1)", SubmenuAction::TrainNow),
                    ("Exit", SubmenuAction::Close),
                ],
            );
        });
    app.update();

    let buttons = app
        .world_mut()
        .query::<&SubmenuAction>()
        .iter(app.world())
        .count();
    assert_eq!(buttons, 2);
}

#[test]
fn chargen_interactive_draft_tracks_cursor_and_uses_proportional_illustration_rects() {
    let view = ChargenCardView {
        specialization_icons: [
            Some("textures/menus/class/spec_combat.dds".into()),
            Some("textures/menus/class/spec_magic.dds".into()),
            Some("textures/menus/class/spec_stealth.dds".into()),
        ],
        ..Default::default()
    };

    let mut draft = nvf_play::chargen::ClassDraft::default();
    draft.page = 0;
    draft.cursor = 2;
    assert_eq!(
        chargen_draft_illustration_path(&view, &draft).as_deref(),
        Some("textures/menus/class/spec_stealth.dds")
    );
    draft.page = 1;
    draft.cursor = 4;
    let attr_art = chargen_draft_illustration_path(&view, &draft).unwrap();
    draft.cursor = 0;
    let attr_art_0 = chargen_draft_illustration_path(&view, &draft).unwrap();
    assert_ne!(attr_art, attr_art_0);

    draft.page = 2;
    draft.cursor = 10;
    let skill_art = chargen_draft_illustration_path(&view, &draft).unwrap();
    draft.cursor = 0;
    let skill_art_0 = chargen_draft_illustration_path(&view, &draft).unwrap();
    assert_ne!(skill_art, skill_art_0);

    let bs_node = chargen_illustration_node(true);
    assert!(matches!(bs_node.width, Val::Percent(_)));
    let bs_ratio = bs_node.aspect_ratio.expect("birthsign illustration aspect ratio");
    assert!((bs_ratio - 480.0 / 324.0).abs() < 1e-4);

    let cls_node = chargen_illustration_node(false);
    assert!(matches!(cls_node.width, Val::Percent(_)));
    let cls_ratio = cls_node.aspect_ratio.expect("class illustration aspect ratio");
    assert!((cls_ratio - 260.0 / 310.0).abs() < 1e-4);
}

#[test]
fn stats_vitals_bars_stay_compact_instead_of_double_wide() {
    assert!(
        STATS_VITALS_BAR_WIDTH_PX <= 156.0 && STATS_VITALS_BAR_MAX_WIDTH_PX <= 160.0,
        "Stats H/M/F ribbon meters must stay compact"
    );
}
