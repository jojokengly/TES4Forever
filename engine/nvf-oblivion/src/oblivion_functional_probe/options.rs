//! Drive normal title hit testing and sample the live options command consumer.
use super::*;
use crate::oblivion_options::*;
use nvf_play::{
    main_menu::{Entry, EntryNode, MainMenu},
    pause::Page,
    ui_pointer::PointerState,
};

fn title(r: &ProbeRunner) -> Option<Entry> {
    if r.stage != StepStage::Drive || r.request.phase != "story" {
        return None;
    }
    match r.request.steps.get(r.cursor)?.id.as_str() {
        "title_load" => Some(Entry::Load),
        "title_options" => Some(Entry::Settings),
        "title_new" => Some(Entry::New),
        "title_quit" => Some(Entry::Quit),
        _ => None,
    }
}

pub(super) fn pointer(
    r: Option<Res<ProbeRunner>>,
    menu: Option<Res<MainMenu>>,
    nodes: Query<(
        &EntryNode,
        &UiGlobalTransform,
        &ComputedNode,
        &InheritedVisibility,
    )>,
    mut windows: Query<&mut Window, With<bevy::window::PrimaryWindow>>,
    mut buttons: ResMut<ButtonInput<MouseButton>>,
) {
    let Some(r) = r else { return };
    let Some(entry) = title(&r) else { return };
    if r.ticks == 2 {
        buttons.release(MouseButton::Left);
        return;
    }
    if r.ticks > 1 || !menu.is_some_and(|m| m.open && entry.enabled(m.saves, m.coop)) {
        return;
    }
    let Some((_, t, _, _)) = nodes.iter().find(|(e, _, node, visible)| {
        Entry::ALL.get(e.0) == Some(&entry) && visible.get() && node.size().min_element() > 0.
    }) else {
        return;
    };
    if let Ok(mut w) = windows.single_mut() {
        w.set_physical_cursor_position(Some(t.translation.into()));
        // Quit immediately exits in this version. Never consume the run.
        if r.ticks == 1 && entry != Entry::Quit {
            buttons.press(MouseButton::Left);
        }
    }
}

pub(super) fn picked(
    r: Option<ResMut<ProbeRunner>>,
    nodes: Query<(&EntryNode, &PointerState), Changed<PointerState>>,
) {
    let Some(mut r) = r else { return };
    let Some(entry) = title(&r) else { return };
    for (node, state) in &nodes {
        if Entry::ALL.get(node.0) != Some(&entry) {
            continue;
        }
        let key = match state {
            PointerState::Hovered => "hover",
            PointerState::Pressed => "click",
            PointerState::None => continue,
        };
        let label = crate::oblivion_title::title_entry_label(entry).to_ascii_lowercase();
        r.step_fields.insert(key.into(), json!(label));
    }
}

pub(super) fn view(world: &World, id: &str, out: &mut Map<String, Value>) {
    if !id.starts_with("title_") {
        return;
    }
    let value = if world
        .get_resource::<nvf_play::intro::Intro>()
        .is_some_and(|i| {
            i.is_playing()
                || (id == "title_new"
                    && (i.presented_frames() > 0 || i.was_skipped() == Some(true)))
        })
    {
        "intro"
    } else if id == "title_new"
        && !world.get_resource::<MainMenu>().is_some_and(|m| m.open)
        && race_open(world)
    {
        "race"
    } else if world
        .get_resource::<OblivionOptionsState>()
        .is_some_and(|m| m.open)
    {
        "options"
    } else if matches!(world.get_resource::<Page>(), Some(Page::Load { .. })) {
        "saves"
    } else if world.get_resource::<MainMenu>().is_some_and(|m| m.open) {
        "main"
    } else {
        return;
    };
    out.insert("view".into(), json!(value));
}

fn control(id: &str) -> Option<(OptionsPage, OptionId, &'static str)> {
    let key = id.strip_prefix("opt_")?;
    // Left and right assignments are complementary on the live swap row.
    if key == "controls_right_stick" {
        return Some((
            OptionsPage::Controls,
            OptionId::SwapStickControls,
            "controls_right_stick",
        ));
    }
    let rows:[(OptionsPage,&[OptionId],&str);5]=[
        (OptionsPage::Controls,&[OptionId::StickVertical, OptionId::StickHorizontal, OptionId::InvertY, OptionId::ControllerRumble],"xcontrols_vertsens xcontrols_horizsens xcontrols_invert_y xcontrols_rumble"),
        (OptionsPage::Video,&VIDEO_OPTIONS,"video_resolution video_gamma video_texsize video_tree_lod video_actor_lod video_item_lod video_object_lod video_grass video_viewdist video_LOD video_distbuild video_disttrees video_intshad video_extshad video_self_shadows video_grass_shadows video_canopy video_shadow_filter video_speclight video_hdr video_bloom video_water_detail video_water_reflections video_water_displacement video_window_reflections video_blood video_antialias"),
        (OptionsPage::Audio,&AUDIO_OPTIONS,"audio_master audio_voice audio_effect audio_foot audio_music"),
        (OptionsPage::Controls,&CONTROLS_OPTIONS,"controls_sensitivity controls_invert_y controls_left_stick"),
        (OptionsPage::Gameplay,&GAMEPLAY_OPTIONS,"gameplay_difficulty gameplay_general_subtitles gameplay_dialogue_subtitles gameplay_crosshair gameplay_rest_save gameplay_wait_save gameplay_travel_save")
    ];
    for (page, ids, names) in rows {
        if let Some((name, option)) = names
            .split_whitespace()
            .zip(ids)
            .find(|(name, _)| *name == key)
        {
            return Some((page, *option, name));
        }
    }
    None
}

fn same(a: &OptionSnapshot, b: &OptionSnapshot) -> bool {
    a.id == b.id
        && a.value_text == b.value_text
        && a.bool_val == b.bool_val
        && (a.slider_frac - b.slider_frac).abs() < 0.00001
}
#[derive(Default)]
enum OrigIni {
    #[default]
    None,
    Missing,
    Present(Vec<u8>),
    ReadError,
}

#[derive(Default)]
pub(super) struct Trial {
    before: Option<OptionSnapshot>,
    changed: Option<OptionSnapshot>,
    direction: i32,
    phase: u8,
    bindings_orig: Option<nvf_play::bindings::Bindings>,
    bindings_ini_path: Option<std::path::PathBuf>,
    bindings_orig_ini: OrigIni,
    bindings_target: Option<u32>,
    bindings_target_wait: u8,
    bindings_activate_cursor:
        Option<bevy::ecs::message::MessageCursor<nvf_play::activate::OblivionActivateEvent>>,
    bindings_container_cursor:
        Option<bevy::ecs::message::MessageCursor<nvf_play::OpenContainer>>,
    bindings_before_grab_tap: bool,
}
pub(super) fn open(world: &mut World) {
    let from_main = world.get_resource::<MainMenu>().is_some_and(|m| m.open);
    world.insert_resource(nvf_play::pause::Paused(true));
    world.insert_resource(nvf_play::pause::PageRequest(None));
    world.insert_resource(Page::Settings { selected: None });
    world.insert_resource(NextState::Pending(nvf_play::PlayState::Menu));
    if let Some(mut state) = world.get_resource_mut::<OblivionOptionsState>() {
        state.open_from(
            if from_main {
                OptionsOrigin::MainMenu
            } else {
                OptionsOrigin::PauseMenu
            },
            crate::oblivion_menu::assets::current_ui_layout(),
        );
    }
}

fn select(state: &mut OblivionOptionsState, page: OptionsPage, key: OptionId, id: &str) {
    let layout = crate::oblivion_menu::assets::current_ui_layout();
    state.set_page(page);
    if id.starts_with("opt_xcontrols_") || key == OptionId::SwapStickControls {
        state.set_remastered_tab(RemasteredTab::Controller);
    }
    state.selected = if layout == crate::oblivion_menu::assets::OblivionUiLayout::Remastered {
        remastered_rows(state.remastered_tab)
            .iter()
            .position(|r| *r == RemasteredRow::Setting(key))
    } else {
        [
            VIDEO_OPTIONS.as_slice(),
            &GAMEPLAY_OPTIONS,
            &AUDIO_OPTIONS,
            &CONTROLS_OPTIONS,
        ]
        .iter()
        .find_map(|rows| rows.iter().position(|r| *r == key))
    }
    .unwrap_or_default();
    state.clamp_scroll(layout);
}

impl Trial {
    pub(super) fn drive(
        &mut self,
        world: &mut World,
        id: &str,
        tick: u16,
        out: &mut Map<String, Value>,
    ) -> bool {
        if id == "bindings" {
            return self.drive_bindings(world, out);
        }
        let is_display_confirm = id == "display_confirm";
        let Some((page, key, name)) = (if is_display_confirm {
            Some((OptionsPage::Video, OptionId::Resolution, "video_resolution"))
        } else {
            control(id)
        }) else {
            return true;
        };
        if tick > 150 {
            warn!("options trial timed out: {id} phase {}", self.phase);
            return true;
        }
        if !world
            .get_resource::<OblivionOptionsState>()
            .is_some_and(|s| s.open)
        {
            // If `display_confirm` runs right after `title_options` while `MainMenu` is
            // still open and `NewGame`/startup scripts are closing the title overlay,
            // release `MainMenu` on retry so `OptionsOrigin::PauseMenu` opens cleanly
            // (matching `opt_video_resolution`).
            if tick >= 4 {
                if let Some(mut main) = world.get_resource_mut::<MainMenu>() {
                    main.open = false;
                }
            }
            open(world);
            return false;
        }
        let main_menu_open = world
            .get_resource::<MainMenu>()
            .is_some_and(|m| m.open);
        if !main_menu_open
            && world
                .get_resource::<State<nvf_play::PlayState>>()
                .is_some_and(|s| *s.get() != nvf_play::PlayState::Menu)
        {
            open(world);
            return false;
        }
        let value = snapshot_option(world, key);
        let pending_keep = world.contains_resource::<nvf_play::settings::PendingKeep>();
        let mut revert_pending_keep = false;
        let mut state = world.resource_mut::<OblivionOptionsState>();
        let done = match self.phase {
            0 => {
                select(&mut state, page, key, id);
                self.phase = 1;
                false
            }
            1 => {
                if !state.snapshot(key).is_some_and(|v| same(v, &value)) {
                    tick >= 60
                } else {
                    out.insert("control".into(), json!(name));
                    self.direction = if value.slider_frac > 0.5 { -1 } else { 1 };
                    let command = match key.widget() {
                        ControlWidget::Slider => {
                            OptionCommand::SetSlider(key, if self.direction > 0 { 1.0 } else { 0.0 })
                        }
                        ControlWidget::Toggle => OptionCommand::Toggle(key),
                        ControlWidget::Choice => OptionCommand::Step(key, self.direction),
                    };
                    state.pending.push(command);
                    self.before = Some(value);
                    self.phase = 2;
                    false
                }
            }
            2 => {
                if !state.pending.is_empty() {
                    tick >= 60
                } else {
                    let changed = !same(&value, self.before.as_ref().unwrap());
                    out.insert("changed".into(), json!(changed));
                    if is_display_confirm {
                        out.insert("confirmation".into(), json!(pending_keep));
                    }
                    out.insert(
                        "applied".into(),
                        json!(
                            changed
                                && state.pending.is_empty()
                                && state.snapshot(key).is_some_and(|v| same(v, &value))
                        ),
                    );
                    self.changed = Some(value);
                    state.close();
                    self.phase = 3;
                    false
                }
            }
            3 => {
                select(&mut state, page, key, id);
                self.phase = 4;
                false
            }
            4 => {
                let before = self.before.as_ref().unwrap();
                out.insert(
                    "reopened".into(),
                    json!(
                        state.open
                            && state.page == page
                            && state
                                .snapshot(key)
                                .is_some_and(|v| same(v, self.changed.as_ref().unwrap()))
                    ),
                );
                if is_display_confirm && pending_keep {
                    revert_pending_keep = true;
                } else if !same(&value, before) {
                    state.pending.push(match key.widget() {
                        ControlWidget::Slider => OptionCommand::SetSlider(key, before.slider_frac),
                        ControlWidget::Toggle => OptionCommand::Toggle(key),
                        ControlWidget::Choice => OptionCommand::Step(key, -self.direction),
                    });
                }
                self.phase = 5;
                false
            }
            _ => {
                if !state.pending.is_empty() {
                    tick >= 60
                } else {
                    out.insert(
                        "restored".into(),
                        json!(same(&value, self.before.as_ref().unwrap())),
                    );
                    true
                }
            }
        };
        if revert_pending_keep {
            nvf_play::settings::revert(world);
        }
        done
    }

    fn drive_bindings(&mut self, world: &mut World, out: &mut Map<String, Value>) -> bool {
        use nvf_play::bindings::{Bindings, Control, Input};
        if !world.contains_resource::<Bindings>() {
            return true;
        }
        match self.phase {
            0 => {
                // Snapshot full in-memory Bindings and on-disk SettingsFile state before rebinding.
                self.bindings_orig = Some(world.resource::<Bindings>().clone());
                self.bindings_ini_path = world
                    .get_resource::<nvf_play::settings::SettingsFile>()
                    .and_then(|f| f.0.clone());
                self.bindings_orig_ini = match self.bindings_ini_path.as_deref() {
                    None => OrigIni::None,
                    Some(path) => match std::fs::read(path) {
                        Ok(bytes) => OrigIni::Present(bytes),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => OrigIni::Missing,
                        Err(_) => OrigIni::ReadError,
                    },
                };

                // Aim at a real world interactable when in gameplay; Phase 1 waits for the
                // production targeting system (`PlaySet::Activation`) to resolve `Target`
                // before snapshotting cursors and injecting the rebound key.
                if !world
                    .get_resource::<nvf_play::pause::Paused>()
                    .is_some_and(|p| p.0)
                {
                    receipts::aim_nearest_activatable(world, 0);
                }
                self.bindings_target = None;
                self.bindings_target_wait = 0;
                self.bindings_activate_cursor = None;
                self.bindings_container_cursor = None;
                self.bindings_before_grab_tap = false;

                let before_key = world.resource::<Bindings>().get(Control::Activate).key;
                let alt_key = if before_key == Some(KeyCode::KeyG) {
                    KeyCode::KeyH
                } else {
                    KeyCode::KeyG
                };
                nvf_play::bindings::rebind(world, Control::Activate, Input::Key(alt_key));
                let rebound = world.resource::<Bindings>().get(Control::Activate).key == Some(alt_key);
                out.insert("rebound".into(), json!(rebound));
                self.phase = 1;
                false
            }
            1 => {
                // Wait for the production targeting system to resolve an aimed reference
                // before snapshotting event cursors and allowing `bindings_keys` to fire.
                let resolved = world
                    .get_resource::<nvf_play::activate::Target>()
                    .and_then(|t| t.0.as_ref())
                    .map(|t| t.form_id);
                if let Some(target_ref) = resolved {
                    self.bindings_target = Some(target_ref);
                    self.bindings_activate_cursor = world
                        .get_resource::<Messages<nvf_play::activate::OblivionActivateEvent>>()
                        .map(Messages::get_cursor_current);
                    self.bindings_container_cursor = world
                        .get_resource::<Messages<nvf_play::OpenContainer>>()
                        .map(Messages::get_cursor_current);
                    self.bindings_before_grab_tap = world
                        .get_resource::<nvf_play::grab::GrabState>()
                        .is_some_and(|g| g.tap.is_some());
                    self.phase = 2;
                    false
                } else if self.bindings_target_wait < 20 {
                    self.bindings_target_wait = self.bindings_target_wait.saturating_add(1);
                    if !world
                        .get_resource::<nvf_play::pause::Paused>()
                        .is_some_and(|p| p.0)
                    {
                        receipts::aim_nearest_activatable(world, u16::from(self.bindings_target_wait));
                    }
                    false
                } else {
                    // Missing target must fail closed (`activated = false`) without injecting input.
                    out.insert("activated".into(), json!(false));
                    self.bindings_target = None;
                    self.phase = 3;
                    false
                }
            }
            2 => {
                // Require a resolved target AND a NEW reference-specific production consumer
                // outcome produced after Phase 1's cursor snapshot (no untargeted UI fallback).
                let activated = if let Some(target) = self.bindings_target {
                    let activate_fired = self
                        .bindings_activate_cursor
                        .as_mut()
                        .zip(world.get_resource::<Messages<nvf_play::activate::OblivionActivateEvent>>())
                        .is_some_and(|(cur, msgs)| cur.read(msgs).any(|ev| ev.reference == target));
                    let container_fired = self
                        .bindings_container_cursor
                        .as_mut()
                        .zip(world.get_resource::<Messages<nvf_play::OpenContainer>>())
                        .is_some_and(|(cur, msgs)| cur.read(msgs).any(|ev| ev.container == target));
                    let grab_tapped = !self.bindings_before_grab_tap
                        && world
                            .get_resource::<nvf_play::grab::GrabState>()
                            .and_then(|g| g.tap.as_ref())
                            .is_some_and(|tap| {
                                tap.target.as_ref().is_some_and(|x| x.form_id == target)
                            });
                    activate_fired || container_fired || grab_tapped
                } else {
                    false
                };
                out.insert("activated".into(), json!(activated));
                self.phase = 3;
                false
            }
            _ => {
                // Exercise the real production defaults + INI persistence path (`restore_rows`
                // calls `store(world)` to persist defaults to `SettingsFile` on disk).
                let all_rows = nvf_play::settings_view::ControlRow::all();
                nvf_play::bindings::restore_rows(world, &all_rows);
                let d = Bindings::game_defaults();
                let cur = world.resource::<Bindings>();
                let mem_ok = cur.get(Control::Activate) == d.get(Control::Activate)
                    && (cur.mouse_sensitivity - d.mouse_sensitivity).abs() < 1e-4
                    && cur.invert_y == d.invert_y
                    && cur.always_run_by_default == d.always_run_by_default;
                let disk_ok = self.bindings_ini_path.as_deref().is_some_and(|path| {
                    std::fs::read_to_string(path).is_ok_and(|text| {
                        fnv_install::ini_get(&text, "Controls", "Activate").as_deref() == Some("E")
                    })
                });

                // Restore any pre-existing user INI bytes (or remove a newly created file) and
                // verify restoration succeeded; never silently ignore I/O errors.
                let orig_ini = std::mem::replace(&mut self.bindings_orig_ini, OrigIni::None);
                let restore_disk_ok = match (self.bindings_ini_path.take(), orig_ini) {
                    (Some(path), OrigIni::Present(bytes)) => std::fs::write(&path, bytes).is_ok(),
                    (Some(path), OrigIni::Missing) => match std::fs::remove_file(&path) {
                        Ok(()) => true,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
                        Err(_) => false,
                    },
                    (Some(_), OrigIni::ReadError) => false,
                    _ => true,
                };
                // Unconditionally restore the complete pre-step Bindings snapshot (including
                // custom non-Activate bindings such as Jump or sensitivity).
                if let Some(orig) = self.bindings_orig.take() {
                    *world.resource_mut::<Bindings>() = orig;
                }
                out.insert("defaults".into(), json!(mem_ok && disk_ok && restore_disk_ok));
                true
            }
        }
    }
}

/// Injects the newly rebound `Control::Activate` key into the live world `ButtonInput<KeyCode>`
/// during phase 2 of the `bindings` step (only after `Target` has resolved).
pub(super) fn bindings_keys(
    r: Option<Res<ProbeRunner>>,
    bindings: Option<Res<nvf_play::bindings::Bindings>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut pressed: Local<Option<KeyCode>>,
) {
    if let Some(code) = pressed.take() {
        keys.release(code);
    }
    let Some(r) = r else {
        return;
    };
    let is_bindings = r
        .request
        .steps
        .get(r.cursor)
        .is_some_and(|s| s.id == "bindings");
    if !is_bindings
        || r.stage != StepStage::Drive
        || r.option.phase != 2
        || r.option.bindings_target.is_none()
    {
        return;
    }
    if let Some(code) = bindings
        .as_deref()
        .and_then(|b| b.get(nvf_play::bindings::Control::Activate).key)
    {
        keys.press(code);
        *pressed = Some(code);
    }
}

#[test]
fn distinct_input_devices_and_video_rows() {
    assert_eq!(control("opt_video_LOD").unwrap().1, OptionId::DistantLand);
    assert_eq!(control("opt_audio_voice").unwrap().1, OptionId::VoiceVolume);
    assert_eq!(
        control("opt_xcontrols_invert_y").unwrap().1,
        OptionId::InvertY
    );
}

#[test]
fn pause_controls_round_trip_through_the_live_command_consumer() {
    let mut world = World::new();
    world.init_resource::<OblivionOptionsState>();
    world.init_resource::<OblivionExtraSettings>();
    world.init_resource::<nvf_play::bindings::Bindings>();
    for id in [
        "opt_video_resolution",
        "opt_video_gamma",
        "opt_video_texsize",
        "opt_video_tree_lod",
        "opt_video_actor_lod",
        "opt_video_item_lod",
        "opt_video_object_lod",
        "opt_video_grass",
        "opt_video_viewdist",
        "opt_video_LOD",
        "opt_video_distbuild",
        "opt_video_disttrees",
        "opt_video_intshad",
        "opt_video_extshad",
        "opt_video_self_shadows",
        "opt_video_grass_shadows",
        "opt_video_canopy",
        "opt_video_shadow_filter",
        "opt_video_speclight",
        "opt_video_hdr",
        "opt_video_bloom",
        "opt_video_water_detail",
        "opt_video_water_reflections",
        "opt_video_water_displacement",
        "opt_video_window_reflections",
        "opt_video_blood",
        "opt_video_antialias",
        "opt_audio_master",
        "opt_audio_voice",
        "opt_audio_effect",
        "opt_audio_foot",
        "opt_audio_music",
        "opt_xcontrols_vertsens",
        "opt_xcontrols_horizsens",
        "opt_xcontrols_invert_y",
        "opt_xcontrols_rumble",
        "opt_controls_sensitivity",
        "opt_controls_invert_y",
        "opt_controls_left_stick",
        "opt_controls_right_stick",
        "opt_gameplay_difficulty",
        "opt_gameplay_general_subtitles",
        "opt_gameplay_dialogue_subtitles",
        "opt_gameplay_crosshair",
        "opt_gameplay_rest_save",
        "opt_gameplay_wait_save",
        "opt_gameplay_travel_save",
    ] {
        let mut trial = Trial::default();
        let mut fields = Map::new();
        open(&mut world);
        for tick in 1..20 {
            sync_live_options_world(&mut world);
            if trial.drive(&mut world, id, tick, &mut fields) {
                break;
            }
        }
        assert_eq!(
            fields.get("control"),
            Some(&json!(&id[4..])),
            "{id}: {fields:?}"
        );
        for field in ["changed", "applied", "reopened", "restored"] {
            assert_eq!(fields[field], true, "{id}: {fields:?}");
        }
    }
}

#[test]
fn title_new_and_display_confirm_and_bindings_report_live_state() {
    let mut world = World::new();
    world.init_resource::<OblivionOptionsState>();
    world.init_resource::<OblivionExtraSettings>();
    world.init_resource::<nvf_play::bindings::Bindings>();
    world.init_resource::<ButtonInput<KeyCode>>();
    let mut menu = MainMenu::default();
    menu.open = false;
    world.insert_resource(menu);
    world.insert_resource(State::new(nvf_play::PlayState::Playing));

    // Negative control: without an Intro resource that played, title_new must NOT fabricate "intro".
    let mut out_no_intro = Map::new();
    view(&world, "title_new", &mut out_no_intro);
    assert_ne!(out_no_intro.get("view"), Some(&json!("intro")));

    // Negative control: while MainMenu is still open, title_new reports "main".
    world.resource_mut::<MainMenu>().open = true;
    let mut out_main = Map::new();
    view(&world, "title_new", &mut out_main);
    assert_eq!(out_main.get("view"), Some(&json!("main")));

    // display_confirm reports confirmation=false when PendingKeep is absent (negative control).
    world.insert_resource(State::new(nvf_play::PlayState::Menu));
    let mut trial = Trial::default();
    let mut fields = Map::new();
    open(&mut world);
    for tick in 1..20 {
        sync_live_options_world(&mut world);
        if trial.drive(&mut world, "display_confirm", tick, &mut fields) {
            break;
        }
    }
    assert_eq!(fields.get("changed"), Some(&json!(true)));
    assert_eq!(fields.get("confirmation"), Some(&json!(false)));
    assert_eq!(fields.get("restored"), Some(&json!(true)));

    // bindings negative control 1: missing Target must fail closed (activated=false) even if
    // an OblivionActivateEvent is written.
    let ini_dir = std::env::temp_dir().join(format!("tes4_bindings_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&ini_dir);
    std::fs::create_dir_all(&ini_dir).unwrap();
    let ini_path = ini_dir.join("NVForever.ini");
    let orig_ini = "[Controls]\nActivate=E\nJump=B\n";
    std::fs::write(&ini_path, orig_ini).unwrap();
    world.insert_resource(nvf_play::settings::SettingsFile(Some(ini_path.clone())));
    world.init_resource::<Messages<nvf_play::activate::OblivionActivateEvent>>();
    world.insert_resource(nvf_play::activate::Target(None));
    let _ = world
        .resource_mut::<nvf_play::bindings::Bindings>()
        .rebind(nvf_play::bindings::Control::Jump, nvf_play::bindings::Input::Key(KeyCode::KeyB));
    let mut b_no_target = Trial::default();
    let mut b_no_target_fields = Map::new();
    for tick in 1..=30 {
        if tick == 5 {
            world
                .resource_mut::<Messages<nvf_play::activate::OblivionActivateEvent>>()
                .write(nvf_play::activate::OblivionActivateEvent {
                    reference: 0x00FE_0201,
                    base: 0x00FE_0202,
                    kind: nvf_play::activate::OblivionActivateKind::Bed,
                    name: "Untargeted Bed".into(),
                });
        }
        if b_no_target.drive(&mut world, "bindings", tick, &mut b_no_target_fields) {
            break;
        }
    }
    assert_eq!(b_no_target_fields.get("rebound"), Some(&json!(true)));
    assert_eq!(b_no_target_fields.get("activated"), Some(&json!(false)));
    assert_eq!(b_no_target_fields.get("defaults"), Some(&json!(true)));

    // bindings negative control 2: resolved Target + stale pre-existing event for that target +
    // new wrong-ref event + unrelated newly opened ActiveMenu must all yield activated=false,
    // while preserving custom Jump=KeyB in memory and byte-for-byte original INI on disk.
    let target_id = 0x00FE_0201u32;
    world.insert_resource(nvf_play::activate::Target(Some(nvf_play::activate::Targeted {
        form_id: target_id,
        name: "Synthetic Bed".into(),
        action: nvf_play::activate::Action::Open,
        distance: 64.0,
        source: nvf_play::activate::pick::Source::Collision,
        crime: false,
        empty: false,
        through: None,
    })));
    world
        .resource_mut::<Messages<nvf_play::activate::OblivionActivateEvent>>()
        .write(nvf_play::activate::OblivionActivateEvent {
            reference: target_id,
            base: 0x00FE_0202,
            kind: nvf_play::activate::OblivionActivateKind::Bed,
            name: "Stale Bed".into(),
        });

    let mut b_neg = Trial::default();
    let mut b_neg_fields = Map::new();
    // Phase 0: snapshot + rebind.
    assert!(!b_neg.drive(&mut world, "bindings", 1, &mut b_neg_fields));
    // Phase 1: resolves Target and snapshots cursors past the stale event.
    assert!(!b_neg.drive(&mut world, "bindings", 2, &mut b_neg_fields));
    // Inject a NEW wrong-ref event AND unrelated newly opened ActiveMenu before Phase 2.
    let rebound_key = world
        .resource::<nvf_play::bindings::Bindings>()
        .get(nvf_play::bindings::Control::Activate)
        .key
        .expect("rebound key");
    world.resource_mut::<ButtonInput<KeyCode>>().press(rebound_key);
    world
        .resource_mut::<Messages<nvf_play::activate::OblivionActivateEvent>>()
        .write(nvf_play::activate::OblivionActivateEvent {
            reference: target_id + 1,
            base: 0x00FE_0202,
            kind: nvf_play::activate::OblivionActivateKind::Bed,
            name: "Wrong Ref Bed".into(),
        });
    world.init_resource::<Messages<nvf_play::OpenContainer>>();
    world
        .resource_mut::<Messages<nvf_play::OpenContainer>>()
        .write(nvf_play::OpenContainer { container: target_id + 2 });
    world.insert_resource(nvf_play::pause::Paused(true));
    // Phase 2: must reject both stale and wrong-ref / unrelated UI outcomes.
    assert!(!b_neg.drive(&mut world, "bindings", 3, &mut b_neg_fields));
    // Phase 3: restore defaults + original bindings & INI.
    assert!(b_neg.drive(&mut world, "bindings", 4, &mut b_neg_fields));
    assert_eq!(b_neg_fields.get("rebound"), Some(&json!(true)));
    assert_eq!(b_neg_fields.get("activated"), Some(&json!(false)));
    assert_eq!(b_neg_fields.get("defaults"), Some(&json!(true)));
    assert_eq!(
        world
            .resource::<nvf_play::bindings::Bindings>()
            .get(nvf_play::bindings::Control::Activate)
            .key,
        Some(KeyCode::KeyE),
        "in-memory Activate binding must be restored to E"
    );
    assert_eq!(
        world
            .resource::<nvf_play::bindings::Bindings>()
            .get(nvf_play::bindings::Control::Jump)
            .key,
        Some(KeyCode::KeyB),
        "custom non-Activate Jump binding must be preserved even when Activate was already default"
    );
    assert_eq!(
        std::fs::read_to_string(&ini_path).unwrap(),
        orig_ini,
        "pre-existing on-disk INI must be restored byte-for-byte"
    );

    // bindings positive control: resolved Target in Phase 1 + NEW matching OblivionActivateEvent
    // in Phase 2 with fresh temp INI verifies activated=true, defaults=true, and cleanup.
    let fresh_ini = ini_dir.join("NVForever_fresh.ini");
    world.insert_resource(nvf_play::settings::SettingsFile(Some(fresh_ini.clone())));
    let mut b_pos = Trial::default();
    let mut b_pos_fields = Map::new();
    // Phase 0: rebind.
    assert!(!b_pos.drive(&mut world, "bindings", 1, &mut b_pos_fields));
    // Phase 1: Target resolves + cursor snapshot.
    assert!(!b_pos.drive(&mut world, "bindings", 2, &mut b_pos_fields));
    // Matching target activation event produced after Phase 1 cursor.
    world
        .resource_mut::<Messages<nvf_play::activate::OblivionActivateEvent>>()
        .write(nvf_play::activate::OblivionActivateEvent {
            reference: target_id,
            base: 0x00FE_0202,
            kind: nvf_play::activate::OblivionActivateKind::Bed,
            name: "Synthetic Bed".into(),
        });
    // Phase 2: observes matching new event.
    assert!(!b_pos.drive(&mut world, "bindings", 3, &mut b_pos_fields));
    // Phase 3: restores defaults + cleans up created fresh INI.
    assert!(b_pos.drive(&mut world, "bindings", 4, &mut b_pos_fields));
    assert_eq!(b_pos_fields.get("rebound"), Some(&json!(true)));
    assert_eq!(b_pos_fields.get("activated"), Some(&json!(true)));
    assert_eq!(b_pos_fields.get("defaults"), Some(&json!(true)));
    assert!(!fresh_ini.exists(), "missing pre-existing INI must be cleaned up after verification");
    let _ = std::fs::remove_dir_all(&ini_dir);
}
