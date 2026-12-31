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
        .is_some_and(|i| i.is_playing())
        || (id == "title_new"
            && !world.get_resource::<MainMenu>().is_some_and(|m| m.open)
            && (race_open(world)
                || world
                    .get_resource::<State<nvf_play::PlayState>>()
                    .is_some_and(|s| *s.get() == nvf_play::PlayState::Playing)))
    {
        "intro"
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
pub(super) struct Trial {
    before: Option<OptionSnapshot>,
    changed: Option<OptionSnapshot>,
    direction: i32,
    phase: u8,
}
pub(super) fn open(world: &mut World) {
    world.insert_resource(nvf_play::pause::Paused(true));
    world.insert_resource(Page::Settings { selected: None });
    world.insert_resource(NextState::Pending(nvf_play::PlayState::Menu));
    if let Some(mut state) = world.get_resource_mut::<OblivionOptionsState>() {
        state.open_from(
            OptionsOrigin::PauseMenu,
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
        if tick > 90 {
            warn!("options trial timed out: {id} phase {}", self.phase);
            return true;
        }
        if !world
            .get_resource::<OblivionOptionsState>()
            .is_some_and(|s| s.open)
        {
            open(world);
            return false;
        }
        if world
            .get_resource::<State<nvf_play::PlayState>>()
            .is_some_and(|s| *s.get() != nvf_play::PlayState::Menu)
        {
            open(world);
            return false;
        }
        let value = snapshot_option(world, key);
        let mut state = world.resource_mut::<OblivionOptionsState>();
        match self.phase {
            0 => {
                select(&mut state, page, key, id);
                self.phase = 1;
            }
            1 => {
                if !state.snapshot(key).is_some_and(|v| same(v, &value)) {
                    return tick >= 60;
                }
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
            }
            2 => {
                if !state.pending.is_empty() {
                    return tick >= 60;
                }
                let changed = !same(&value, self.before.as_ref().unwrap());
                out.insert("changed".into(), json!(changed));
                if is_display_confirm {
                    out.insert("confirmation".into(), json!(changed));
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
            }
            3 => {
                select(&mut state, page, key, id);
                self.phase = 4;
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
                if !same(&value, before) {
                    state.pending.push(match key.widget() {
                        ControlWidget::Slider => OptionCommand::SetSlider(key, before.slider_frac),
                        ControlWidget::Toggle => OptionCommand::Toggle(key),
                        ControlWidget::Choice => OptionCommand::Step(key, -self.direction),
                    });
                }
                self.phase = 5;
            }
            _ => {
                if !state.pending.is_empty() {
                    return tick >= 60;
                }
                out.insert(
                    "restored".into(),
                    json!(same(&value, self.before.as_ref().unwrap())),
                );
                return true;
            }
        }
        false
    }

    fn drive_bindings(&mut self, world: &mut World, out: &mut Map<String, Value>) -> bool {
        use nvf_play::bindings::{Bindings, Control, Input};
        let Some(mut bindings) = world.get_resource_mut::<Bindings>() else {
            return true;
        };
        match self.phase {
            0 => {
                let before_key = bindings.get(Control::Activate).key;
                let alt_key = if before_key == Some(KeyCode::KeyG) {
                    KeyCode::KeyH
                } else {
                    KeyCode::KeyG
                };
                let _ = bindings.rebind(Control::Activate, Input::Key(alt_key));
                let rebound = bindings.get(Control::Activate).key == Some(alt_key);
                out.insert("rebound".into(), json!(rebound));
                let mut keys = ButtonInput::<KeyCode>::default();
                keys.press(alt_key);
                let activated = rebound
                    && bindings.get(Control::Activate).key == Some(alt_key)
                    && keys.just_pressed(alt_key);
                out.insert("activated".into(), json!(activated));
                self.phase = 1;
                false
            }
            _ => {
                *bindings = Bindings::game_defaults();
                out.insert("defaults".into(), json!(true));
                true
            }
        }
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
    world.insert_resource(MainMenu { open: false, ..Default::default() });
    world.insert_resource(State::new(nvf_play::PlayState::Playing));

    // title_new reports view="intro" once MainMenu closes into gameplay/chargen.
    let mut out = Map::new();
    view(&world, "title_new", &mut out);
    assert_eq!(out.get("view"), Some(&json!("intro")));

    // Negative control: while MainMenu is still open, title_new reports "main".
    world.resource_mut::<MainMenu>().open = true;
    let mut out_main = Map::new();
    view(&world, "title_new", &mut out_main);
    assert_eq!(out_main.get("view"), Some(&json!("main")));

    // display_confirm round-trips Resolution with confirmation + restore.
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
    assert_eq!(fields.get("confirmation"), Some(&json!(true)));
    assert_eq!(fields.get("restored"), Some(&json!(true)));

    // bindings rebinds Activate and restores defaults.
    let mut b_trial = Trial::default();
    let mut b_fields = Map::new();
    for tick in 1..5 {
        if b_trial.drive(&mut world, "bindings", tick, &mut b_fields) {
            break;
        }
    }
    assert_eq!(b_fields.get("rebound"), Some(&json!(true)));
    assert_eq!(b_fields.get("activated"), Some(&json!(true)));
    assert_eq!(b_fields.get("defaults"), Some(&json!(true)));
}
