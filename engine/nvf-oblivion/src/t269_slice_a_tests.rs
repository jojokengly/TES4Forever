use bevy::{ecs::system::RunSystemOnce, prelude::*};
use nvf_assets::{actor, anim_play, data, model};
use nvf_play::{pause, voice};

#[test]
fn voice_levels_and_live_pan_follow_listener_mode() {
    assert_eq!(voice::effective_voice_volume(0.75, false), 0.75);
    assert_eq!(voice::effective_voice_volume(-1.0, false), 0.0);
    assert_eq!(voice::effective_voice_volume(1.0, true), 0.776);
    for d in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 2000., 7000.] {
        assert_eq!(voice::oblivion_voice_distance_gain(d), 0.);
    }
    assert_eq!(voice::oblivion_voice_distance_gain(250.), 1.);
    let gain = voice::oblivion_voice_distance_gain(550.);
    assert!((gain - 0.56).abs() < 0.01);
    assert!(voice::oblivion_voice_distance_gain(1000.) < gain);
    let spatial = || voice::oblivion_voice_pan_gains([1., 0.], gain);
    assert_eq!(
        voice::playback_pan(true, false, false, spatial),
        [gain * 0.75, gain * 0.25]
    );
    assert_eq!(voice::playback_pan(true, false, true, spatial), [1., 1.]);
    assert_eq!(voice::playback_pan(true, true, true, spatial), [0., 0.]);
    assert_eq!(
        voice::playback_pan(false, true, true, || [0.3, 0.7]),
        [0.3, 0.7]
    );
}

#[test]
fn paired_normals_use_the_vfs_without_aliasing_materials() {
    let root = std::env::temp_dir().join(format!(
        "paired-normal-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let textures = root.join("textures");
    std::fs::create_dir(&textures).unwrap();
    for name in ["clay_n.dds", "grain.dds"] {
        std::fs::write(textures.join(name), [0u8]).unwrap();
    }
    let vfs = fnv_vfs::Vfs::open(&root, &[]).unwrap();
    let normal = |n| actor::paired_normal_map(&vfs, true, "clay.dds", n);
    assert_eq!(normal(Some("grain.dds")).as_deref(), Some("grain.dds"));
    assert_eq!(normal(Some("absent.dds")).as_deref(), Some("clay_n.dds"));
    assert_eq!(normal(None), normal(Some("")));
    assert_eq!(
        actor::paired_normal_map(&vfs, false, "clay.dds", None),
        None
    );
    let key = |n| actor::skin_texture_key("Clay.dds", n);
    assert_eq!(key(None), fnv_vfs::normalize("Clay.dds"));
    assert_eq!(key(None), key(Some("")));
    assert_eq!(key(Some("GRAIN.dds")), key(Some("grain.dds")));
    assert_ne!(key(None), key(Some("grain.dds")));
    assert_ne!(key(Some("absent.dds")), key(Some("grain.dds")));
    drop(vfs);
    for name in ["clay_n.dds", "grain.dds"] {
        std::fs::remove_file(textures.join(name)).unwrap();
    }
    std::fs::remove_dir(textures).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn weapon_mounts_and_scabbard_follow_clip_and_draw_state() {
    use fnv_combat::oblivion::{sheathe_plan, OblivionWeaponKind};
    for name in ["Scb", "scB:02"] {
        assert!(actor::scabbard_node(name));
    }
    for name in ["ScbExtra", "MeshScb", "Blade"] {
        assert!(!actor::scabbard_node(name));
    }
    for drawn in [false, true, false] {
        assert_eq!(actor::weapon_part_visible(false, true, drawn, true), !drawn);
        assert!(actor::weapon_part_visible(false, false, drawn, true));
        assert!(!actor::weapon_part_visible(true, false, drawn, true));
        assert!(!actor::weapon_part_visible(false, false, drawn, false));
    }
    for (kind, expected) in [
        (OblivionWeaponKind::Blade1H, "SideWeapon"),
        (OblivionWeaponKind::Blade2H, "BackWeapon"),
    ] {
        let plan = sheathe_plan(kind);
        let resolve = || {
            Some((
                plan.primary_holster.bone_name(),
                plan.primary_holster.fallback_bone_name(),
                plan.drawn_bone.bone_name(),
            ))
        };
        let has = |name: &str| matches!(name, "SideWeapon" | "BackWeapon" | "Weapon");
        let same = ("Hand".to_string(), "Hand".to_string());
        let authored = ("Rack".to_string(), "Grip".to_string());
        assert_eq!(
            actor::weapon_mount_pair(true, same.clone(), has, resolve),
            (expected.into(), "Weapon".into())
        );
        assert_eq!(
            actor::weapon_mount_pair(false, same.clone(), has, resolve),
            same
        );
        assert_eq!(
            actor::weapon_mount_pair(true, authored.clone(), has, resolve),
            authored
        );
        assert_eq!(
            actor::weapon_mount_pair(true, same.clone(), |_| false, resolve),
            same
        );
    }
}

fn check_idle(oblivion: bool) {
    use fnv_nif::anim::{Channel, TransformTrack};
    let mut clip = anim_play::Clip::from_controllers(vec![], vec![], vec![]);
    clip.accum_root = Some("RootProp".into());
    let mut nodes = vec![];
    for (block, name) in ["RootProp", "ChildPart"].into_iter().enumerate() {
        nodes.push(model::RigNode {
            name: Some(name.into()),
            parent: (block == 1).then_some(0),
            block,
            local: Transform::IDENTITY,
            hidden: false,
            billboard: None,
        });
        clip.tracks.push((
            name.into(),
            std::sync::Arc::new(TransformTrack {
                translation: Channel::Static(Some([7., 8., 9.])),
                rotation: Channel::Static(None),
                euler: None,
                scale: Channel::Static(None),
                per_cycle: None,
            }),
        ));
    }
    let rig = model::Rig {
        nodes,
        shapes: vec![],
        idle: Some(clip),
        door: None,
        groups: vec![],
        effect: None,
    };
    let mut world = World::new();
    world.init_resource::<Time>();
    let parent = world.spawn_empty().id();
    let placement = Transform::from_xyz(31., 41., 51.);
    let (root, _, names, _) = rig.spawn_indexed(
        &mut world.commands(),
        parent,
        placement,
        "TestProp",
        0.,
        rig.idle.as_ref(),
    );
    world.flush();
    world
        .run_system_once(anim_play::advance_instances::<()>)
        .unwrap();
    let posed = Vec3::new(7., 8., 9.);
    assert_eq!(
        world.get::<Transform>(root).unwrap().translation,
        if oblivion {
            placement.translation
        } else {
            posed
        }
    );
    assert_eq!(
        world
            .get::<Transform>(names["ChildPart"])
            .unwrap()
            .translation,
        posed
    );
}

#[test]
fn idle_tracks_and_load_page_respect_game_mode() {
    use crate::oblivion_pause::{self as ui, OblivionPausePage, OblivionPauseState};
    use pause::{Page, PageRequest};
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            data::set_oblivion_game(self.0);
        }
    }
    let _restore = Restore(data::oblivion_game());
    let load = Page::Load { selected: 0 };
    for oblivion in [false, true] {
        data::set_oblivion_game(oblivion);
        check_idle(oblivion);
        assert_eq!(pause::oblivion_owns_page(load), oblivion);
        let mut world = World::new();
        world.insert_resource(Page::Main);
        world.insert_resource(PageRequest(Some(load)));
        assert_eq!(
            world.run_system_once(pause::oblivion_shared_page).unwrap(),
            !oblivion
        );
        if oblivion {
            let mut main = nvf_play::main_menu::MainMenu::default();
            main.open = true;
            world.insert_resource(main);
            world.insert_resource(nvf_play::save::SaveConfig::none());
            world.init_resource::<OblivionPauseState>();
            world.run_system_once(ui::sync_title_load_page).unwrap();
            let state = world.resource::<OblivionPauseState>();
            assert!(state.from_main_menu);
            assert_eq!(state.page, OblivionPausePage::Load);
            assert_eq!(*world.resource::<Page>(), load);
            assert!(world.resource::<PageRequest>().0.is_none());
            assert!(ui::oblivion_parchment_active(load, true, false));
            assert!(!ui::oblivion_parchment_active(Page::Main, true, false));
            assert!(!ui::oblivion_parchment_active(load, true, true));
        }
    }
}

#[test]
fn load_deletion_needs_an_explicit_single_confirmation() {
    use crate::oblivion_pause::{delete_transition, DeleteAction::*, LOAD_DELETE_BUTTON_LABEL};
    assert_eq!(LOAD_DELETE_BUTTON_LABEL, "Delete (Del)");
    let mut pending = None;
    assert_eq!(delete_transition(&mut pending, Confirm), None);
    assert_eq!(delete_transition(&mut pending, Arm(2)), None);
    assert_eq!(pending, Some(2));
    assert_eq!(delete_transition(&mut pending, Cancel), None);
    assert_eq!(delete_transition(&mut pending, Confirm), None);
    assert_eq!(delete_transition(&mut pending, Arm(4)), None);
    assert_eq!(delete_transition(&mut pending, Confirm), Some(4));
    assert_eq!(delete_transition(&mut pending, Confirm), None);
}
