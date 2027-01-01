//! Use the installed references named by the local fixture catalog as aim
//! inputs. The crosshair result is read independently by the observer.
use super::*;
use crate::oblivion_hud::{ActivatorPromptIcon, BreathMeterFill, BreathMeterRoot};
use nvf_play::{
    lockpick::{LockpickInput, LockpickScreen, TumblerPhase},
    player::Player,
    script::ScriptState,
    sim::SimState,
};

#[derive(Default)]
pub(super) struct Actions {
    book: Option<(FormId, i32)>,
    page: Option<usize>,
    pub(super) text: Option<usize>,
    grip: Option<Vec3>,
    held_seen: bool,
    held_ticks: u16,
    released: bool,
    moved: f32,
    lock: Option<FormId>,
    pinned: usize,
    set: bool,
    bed: bool,
    pub(super) slept: bool,
    bound: Option<FormId>,
    wheel_drawn: bool,
    tome_error: Option<String>,
}

fn aim(world: &mut World, id: FormId) {
    let Some(at) = world
        .get_resource::<SimState>()
        .and_then(|s| s.refs.get(id))
        .map(|r| Vec3::from(r.pos))
    else {
        return;
    };
    if let Some(mut player) = world.get_resource_mut::<Player>() {
        let diff = at - Vec3::from(player.eye());
        player.heading = diff.x.atan2(diff.y);
        player.pitch = diff.z.atan2(diff.truncate().length());
    }
}

// [design] Try several viewpoints around the installed reference. Only the
// normal targeting system can confirm that the resulting ray hit it.
pub(super) fn stage_view(world: &mut World, at: Vec3, height: f32, elapsed: u16) {
    if elapsed.is_multiple_of(6) {
        let angle = f32::from(elapsed / 6) * 2.4;
        let start = at + Vec3::new(angle.sin() * 74., angle.cos() * 74., 0.);
        if let Some(mut phys) = world.get_resource_mut::<nvf_play::phys::PhysState>() {
            phys.place_player(start.into(), 64., 150.);
            let feet = phys.prev_feet;
            if let Some(mut p) = world.get_resource_mut::<Player>() {
                p.feet = feet;
            }
        }
    }
    if let Some(mut p) = world.get_resource_mut::<Player>() {
        let (yaw, pitch) = nvf_play::dialogue_look::aim(p.eye(), (at + Vec3::Z * height).into());
        p.heading = yaw;
        p.pitch = pitch;
    }
}

fn fixture(world: &World, bed: bool) -> Option<FormId> {
    let sim = world.get_resource::<SimState>()?;
    let g = &world.get_resource::<ScriptState>()?.rt.as_ref()?.game;
    let pos = Vec3::from(world.get_resource::<Player>()?.feet);
    g.loaded_cells
        .iter()
        .flat_map(|cell| sim.refs.by_cell.get(cell).into_iter().flatten())
        .filter_map(|&key| {
            let r = sim.refs.get(key)?;
            if !g.present(key) {
                return None;
            }
            let ok = if bed {
                sim.forms.sig(r.base) == Some(*b"FURN")
                    && matches!(
                        nvf_play::activate::classify_oblivion_target(
                            sim,
                            Some(g),
                            key.0,
                            &nvf_play::activate::Action::Activate
                        ),
                        Some(nvf_play::activate::OblivionActivateKind::Bed)
                    )
            } else {
                r.lock.as_ref().is_some_and(|l| l.level < 255)
                    && matches!(sim.forms.sig(r.base),Some(sig) if sig==*b"DOOR" || sig==*b"CONT")
            };
            ok.then(|| (pos.distance_squared(r.pos.into()), key))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, key)| key)
}

impl Actions {
    pub(super) fn grab_done(&self) -> bool {
        self.held_seen && self.released
    }
    pub(super) fn unlocked(&self, world: &World) -> bool {
        self.lock
            .and_then(|k| {
                world
                    .get_resource::<SimState>()?
                    .world
                    .peek(k)?
                    .lock
                    .as_ref()
            })
            .is_some_and(|l| !l.locked)
    }
    pub(super) fn tick(
        &mut self,
        world: &mut World,
        id: &str,
        tick: u16,
        interventions: &mut Vec<String>,
        prepared_book: Option<(FormId, Option<FormId>, i32)>,
    ) {
        if id.starts_with("hotkey") && tick == 4 {
            use crate::oblivion_menu::hotkey_wheel::{
                HotkeyEntry, HotkeySlotButton, HotkeyWheelState,
            };
            let slot = world.get_resource::<HotkeyWheelState>().and_then(|w| {
                if let Some(HotkeyEntry::Spell { id, .. }) = w.selected_entry() {
                    self.bound = Some(*id);
                }
                w.open.then_some(w.selected_slot)
            });
            self.wheel_drawn = world
                .query::<(&HotkeySlotButton, &ComputedNode, &InheritedVisibility)>()
                .iter(world)
                .any(|(b, n, v)| Some(b.0) == slot && v.get() && n.size().min_element() > 0.);
            world.write_message(nvf_play::menu::MenuInput(
                nvf_play::menu::model::Command::Close,
            ));
            if let Some(mut menu) =
                world.get_resource_mut::<crate::oblivion_menu::OblivionMenuState>()
            {
                menu.active_spell = None;
            }
        }
        if matches!(id, "book" | "scroll") {
            if tick == 1 {
                if let Some((book_id, world_ref, before)) = prepared_book {
                    if let Some(ref_id) = world_ref {
                        // World book was placed during `Prepare`: aim and activate it
                        // through the real production activation consumer (`ActivateNext`).
                        aim(world, ref_id);
                        if let Some(mut act) =
                            world.get_resource_mut::<nvf_play::activate::ActivateNext>()
                        {
                            act.0 = Some(ref_id.0);
                        }
                        self.book = Some((book_id, before));
                    } else {
                        // Owned scroll was provisioned during `Prepare`: read it through
                        // the real production inventory book consumer (`read_inventory_book`).
                        let opened = interactions::live(world, |g| g.read_inventory_book(book_id));
                        if matches!(opened, Some(Ok(()))) {
                            self.book = Some((book_id, before));
                        }
                    }
                }
            }
            if let Some(open) = world
                .get_resource::<ScriptState>()
                .and_then(|s| s.rt.as_ref())
                .and_then(|r| r.game.open_book.as_ref())
                .filter(|o| Some(o.book) == self.book.map(|b| b.0))
            {
                self.text = Some(
                    nvf_play::book_menu::parse_book_text(&open.text)
                        .chars()
                        .count(),
                );
                if let Some(view) = world
                    .get_resource::<nvf_play::book_menu::BookView>()
                    .filter(|v| v.active_serial == Some(open.serial))
                {
                    self.page = Some(self.page.unwrap_or(0).max(view.page));
                }
            }
            // Book navigation/take/close keys are injected in PreUpdate (`book_keys`) so
            // `BookMenu` in `PlaySet::Ui` receives `just_pressed` on the same frame.
        }
        if id == "grab" {
            let holding = world
                .get_resource::<nvf_play::grab::GrabState>()
                .and_then(|g| g.held.as_ref())
                .is_some_and(|h| matches!(h.on, fnv_phys::GripOn::Ref(0x1fc19)));
            if holding {
                self.held_seen = true;
                self.held_ticks = self.held_ticks.saturating_add(1);
                if let Some(at) = world
                    .get_resource::<nvf_play::phys::PhysState>()
                    .and_then(|s| {
                        s.world
                            .ref_bodies(0x1fc19)
                            .first()
                            .map(|b| Vec3::from(b.translation))
                    })
                {
                    self.moved = self.moved.max(self.grip.get_or_insert(at).distance(at));
                }
                world.resource_mut::<Player>().heading += 0.02;
            } else if self.held_seen {
                self.released = true;
            }
        }
        if id == "detected" && tick == 1 {
            if let Some((npc_id, npc_pos)) = find_living_npc_in_loaded_cells(world) {
                let heading = world
                    .get_resource::<crate::ai::OblivionAiSystemState>()
                    .and_then(|ai| ai.npcs.get(&npc_id))
                    .map(|n| n.heading)
                    .or_else(|| {
                        world
                            .get_resource::<SimState>()
                            .and_then(|s| s.refs.get(npc_id))
                            .map(|r| r.rot[2])
                    })
                    .unwrap_or(0.0);
                let mut placed = false;
                if let Some(mut phys) = world.get_resource_mut::<nvf_play::phys::PhysState>() {
                    for off in [0.0_f32, 0.35, -0.35, 0.7, -0.7, 1.2, -1.2] {
                        let a = heading + off;
                        let cand = npc_pos + Vec3::new(a.sin() * 64.0, a.cos() * 64.0, 0.0);
                        let delta = cand - npc_pos;
                        let dist = delta.length();
                        if dist > 4.0
                            && phys
                                .ray(
                                    (npc_pos + Vec3::Z * 54.0).into(),
                                    (delta / dist).into(),
                                    dist - 8.0,
                                    fnv_phys::Filter {
                                        no_actors: true,
                                        ..default()
                                    },
                                )
                                .is_none()
                        {
                            phys.place_player(cand.into(), 64.0, 150.0);
                            let feet = phys.prev_feet;
                            if let Some(mut p) = world.get_resource_mut::<Player>() {
                                p.feet = feet;
                                let (yaw, pitch) = nvf_play::dialogue_look::aim(
                                    p.eye(),
                                    (npc_pos + Vec3::Z * 54.0).into(),
                                );
                                p.heading = yaw;
                                p.pitch = pitch;
                            }
                            placed = true;
                            break;
                        }
                    }
                }
                if !placed {
                    stage_view(world, npc_pos, 54.0, 0);
                }
            }
        }
        if id == "level" {
            use fnv_game::oblivion_rpg::OblivionAttribute;
            use nvf_play::levelup::{OblivionLevelUpBtn, OblivionLevelUpState};
            let open = world
                .get_resource::<nvf_play::levelup::LevelUpMenu>()
                .is_some_and(|m| m.open.is_some());
            if open && tick >= 2 && tick % 2 == 0 {
                let chosen = world
                    .get_resource::<OblivionLevelUpState>()
                    .map(|s| s.chosen.clone())
                    .unwrap_or_default();
                if chosen.len() < 3 {
                    let order = [
                        OblivionAttribute::Strength,
                        OblivionAttribute::Endurance,
                        OblivionAttribute::Intelligence,
                        OblivionAttribute::Agility,
                        OblivionAttribute::Willpower,
                        OblivionAttribute::Speed,
                        OblivionAttribute::Personality,
                        OblivionAttribute::Luck,
                    ];
                    if let Some(&next_attr) = order.iter().find(|a| !chosen.contains(a)) {
                        super::services::button::<OblivionLevelUpBtn>(world, |b| {
                            matches!(b, OblivionLevelUpBtn::Toggle(a) if *a == next_attr)
                        });
                    }
                } else {
                    super::services::button::<OblivionLevelUpBtn>(world, |b| {
                        matches!(b, OblivionLevelUpBtn::Confirm)
                    });
                }
            }
        }
        if id == "dlc_DLCSpellTomes" && tick == 1 {
            use fnv_game::oblivion_dlc::{dlc_mod_index, PLUGIN_SPELL_TOMES};
            let tome_id = world
                .get_resource::<ScriptState>()
                .and_then(|s| s.rt.as_ref())
                .and_then(|rt| dlc_mod_index(rt.game.data, PLUGIN_SPELL_TOMES))
                .and_then(|idx| {
                    let sim = world.get_resource::<SimState>()?;
                    let inv = sim.world.peek(FormId::PLAYER_REF)?.inventory.as_ref()?;
                    inv.groups()
                        .filter(|&(k, _, c)| {
                            c > 0 && (k.0 >> 24) as u8 == idx && sim.forms.sig(k) == Some(*b"BOOK")
                        })
                        .map(|(k, _, _)| k)
                        .min()
                });
            if let Some(book) = tome_id {
                let res = interactions::live(world, |g| g.read_inventory_book(book));
                if let Some(Err(err)) = res {
                    self.tome_error = Some(err);
                }
            }
        }
        if matches!(id, "greeting" | "portrait") && (4..=24).contains(&tick) {
            let talking = world
                .get_resource::<ScriptState>()
                .and_then(|s| s.rt.as_ref())
                .is_some_and(|rt| rt.game.dialogue.is_some());
            if !talking {
                let prefer_service = id == "portrait";
                if let Some((npc_id, npc_pos)) =
                    find_living_npc_in_loaded_cells_filtered(world, prefer_service)
                {
                    stage_view(world, npc_pos, 54.0, tick - 4);
                    if tick == 12 || tick == 18 {
                        world.resource_mut::<nvf_play::activate::ActivateNext>().0 =
                            Some(npc_id.0);
                    }
                }
            }
        }
        let menu_blocking_grab = id == "grab"
            && (world
                .get_resource::<nvf_play::pause::Paused>()
                .is_some_and(|p| p.0)
                || world
                    .get_resource::<nvf_play::menu::ActiveMenu>()
                    .is_some_and(|m| m.0.is_some())
                || world
                    .get_resource::<State<nvf_play::PlayState>>()
                    .is_some_and(|s| *s.get() != nvf_play::PlayState::Playing));
        if ((6..=30).contains(&tick) && id != "grab")
            || (id == "grab" && (6..=80).contains(&tick) && !self.held_seen && !menu_blocking_grab)
        {
            let target = match id {
                "aim_BOOK" => Some(0xa6a28),
                "aim_MISC" | "grab" => Some(0x1fc19),
                "aim_CONT" | "sack" => Some(0x159824),
                "aim_DOOR" => Some(0x1fc44),
                "aim_NPC_" => Some(0x1fc43),
                "aim_FLOR" => Some(0xc796c),
                _ => None,
            };
            if let Some(k) = target {
                let focused = if id == "grab" {
                    world
                        .get_resource::<nvf_play::grab::GrabState>()
                        .and_then(|g| g.candidate.as_ref())
                        .is_some_and(|c| matches!(c.on, fnv_phys::GripOn::Ref(rid) if rid == k))
                } else {
                    world
                        .get_resource::<nvf_play::activate::Target>()
                        .and_then(|t| t.0.as_ref())
                        .is_some_and(|t| t.form_id == k && t.prompted())
                };
                if let Some(at) = world
                    .get_resource::<SimState>()
                    .filter(|_| !focused)
                    .and_then(|s| {
                        let r = s.refs.get(FormId(k))?;
                        Some(Vec3::from(s.world.peek(FormId(k)).map_or(r.pos, |v| v.pos)))
                    })
                {
                    let height = match id {
                        "aim_NPC_" => 54.,
                        "aim_DOOR" => 48.,
                        "aim_CONT" | "sack" => 12.,
                        _ => 3.,
                    };
                    stage_view(world, at, height, tick - 6);
                }
            }
        }
        if id == "sack" && tick == 31 {
            if let Some(key) = world
                .get_resource::<nvf_play::activate::Target>()
                .and_then(|t| t.0.as_ref())
                .map(|t| t.form_id)
                .filter(|k| *k == 0x159824)
            {
                world.resource_mut::<nvf_play::activate::ActivateNext>().0 = Some(key);
            }
        }
        if id == "sleep" && tick == 1 {
            maybe_diagnostic_mutate(
                world,
                interventions,
                id,
                "grant_sleep_levelup_progress",
                |world| {
                    interactions::live(world, |g| {
                        if let Some(o) = g.player.oblivion.as_mut() {
                            if o.major_skill_ups_since_level < 10 {
                                o.major_skill_ups_since_level = 10;
                            }
                        }
                    });
                },
            );
            if let Some(key) = fixture(world, true) {
                aim(world, key);
                world.resource_mut::<nvf_play::activate::ActivateNext>().0 = Some(key.0);
            }
        }
        if id == "sleep"
            && !self.bed
            && world
                .get_resource::<nvf_play::wait::WaitMenu>()
                .and_then(|m| m.0.as_ref())
                .is_some_and(|m| m.sleep)
        {
            self.bed = true;
            world.write_message(nvf_play::wait::WaitInput(
                nvf_play::wait::model::Command::Accept,
            ));
        }
        if id != "lock" {
            return;
        }
        if tick == 1 {
            self.lock = fixture(world, false);
            if let Some(key) = self.lock {
                world.write_message(nvf_play::lockpick::OpenLockpick { reference: key.0 });
            }
        }
        let Some(s) = world
            .get_resource::<LockpickScreen>()
            .and_then(|l| l.0.as_ref())
            .filter(|s| Some(s.reference) == self.lock && !s.practice)
        else {
            return;
        };
        let Some(t) = &s.oblivion else { return };
        self.pinned = self
            .pinned
            .max(t.session.tumblers_set.iter().filter(|p| **p).count());
        let Some(i) = t
            .session
            .tumblers_set
            .iter()
            .take(t.active_count())
            .position(|p| !*p)
        else {
            return;
        };
        if matches!(
            t.pins[i].phase,
            TumblerPhase::Resting | TumblerPhase::Dwelling
        ) {
            for cmd in crate::oblivion_lockpick_input::reduce_pin_press(t, i, false) {
                self.set |= matches!(cmd, LockpickInput::OblivionSet);
                world.write_message(cmd);
            }
        }
    }
    pub(super) fn report(&self, world: &mut World, id: &str, out: &mut Map<String, Value>) {
        if id.starts_with("hotkey") {
            let selected = world
                .get_resource::<crate::oblivion_menu::OblivionMenuState>()
                .and_then(|m| m.active_spell);
            out.insert(
                "matched".into(),
                json!(self.bound.is_some() && self.bound == selected),
            );
            out.insert("wheel_drawn".into(), json!(self.wheel_drawn));
        }
        if id == "grab" && self.held_seen {
            out.insert("held".into(), json!(true));
            if self.moved > 0.0 {
                out.insert("distance".into(), json!(self.moved));
            }
            out.insert("released".into(), json!(self.released));
        }
        if let Some((book, before)) = self.book {
            if id == "book" {
                if let Some(page) = self.page {
                    out.insert("page_delta".into(), json!(page));
                }
                if let Some(Some(n)) =
                    interactions::live(world, |g| g.world.item_count(FormId::PLAYER_REF, book).ok())
                {
                    out.insert("taken".into(), json!(n > before));
                }
            } else if let Some(chars) = self.text {
                out.insert("text_chars".into(), json!(chars));
                if let Some(closed) = interactions::live(world, |g| g.open_book.is_none()) {
                    out.insert("closed".into(), json!(closed));
                }
            }
        }
        if self.grip.is_some() {
            out.insert("held".into(), json!(true));
            out.insert("distance".into(), json!(self.moved));
            out.insert(
                "released".into(),
                json!(world
                    .get_resource::<nvf_play::grab::GrabState>()
                    .is_some_and(|g| g.held.is_none())),
            );
        }
        if id == "lock" && self.lock.is_some() {
            out.insert("unlocked".into(), json!(self.unlocked(world)));
            out.insert("pinned".into(), json!(self.pinned));
            if self.set {
                out.insert("click".into(), json!("set"));
                out.insert("practice".into(), json!(false));
            }
        }
        if id == "dlc_DLCSpellTomes" {
            if let Some(err) = &self.tome_error {
                out.insert("tome_error".into(), json!(err));
            }
        }
        if id == "sleep" {
            out.insert("bed".into(), json!(self.bed));
            out.insert("slept".into(), json!(self.slept));
            if world
                .get_resource::<nvf_play::levelup::LevelUpMenu>()
                .is_some_and(|m| m.open.is_some())
            {
                out.insert("screen".into(), json!("levelup"));
            }
        }
        if id.starts_with("aim_") {
            let mut q = world.query_filtered::<(
                &ImageNode,
                &UiGlobalTransform,
                &ComputedNode,
                &InheritedVisibility,
            ), With<ActivatorPromptIcon>>();
            if let Some((image, t, n, _)) = q
                .iter(world)
                .find(|(_, _, n, v)| v.get() && n.size().min_element() > 0.)
            {
                let loaded = world
                    .get_resource::<Assets<Image>>()
                    .is_some_and(|i| i.contains(image.image.id()));
                out.insert("icon_loaded".into(), json!(loaded));
                let (center, size) = (t.translation, n.size());
                if let Some(w) = world
                    .query_filtered::<&Window, With<bevy::window::PrimaryWindow>>()
                    .iter(world)
                    .next()
                {
                    let view = w.physical_size().as_vec2();
                    out.insert(
                        "centered".into(),
                        json!(
                            (center.x - view.x * 0.5).abs() <= size.x * 0.5
                                && (center - size * 0.5).min_element() >= 0.
                                && (center + size * 0.5).cmple(view).all()
                        ),
                    );
                }
            }
        }
        if id == "breath" {
            let root = rect::<BreathMeterRoot>(world);
            let fill = rect::<BreathMeterFill>(world);
            out.insert("meter_visible".into(), json!(root.is_some()));
            if let Some((a, b)) = root.zip(fill) {
                out.insert("aligned".into(), json!(a.contains(b.center())));
            }
        }
    }
}
fn rect<T: Component>(world: &mut World) -> Option<Rect> {
    world
        .query_filtered::<(&UiGlobalTransform, &ComputedNode, &InheritedVisibility), With<T>>()
        .iter(world)
        .find(|(_, n, v)| v.get() && n.size().min_element() > 0.)
        .map(|(t, n, _)| Rect::from_center_size(t.translation, n.size()))
}
pub(super) fn rested(
    mut events: MessageReader<nvf_play::wait::RestEnded>,
    r: Option<ResMut<ProbeRunner>>,
) {
    let sleep = events.read().any(|e| e.sleep && e.hours > 0);
    if let Some(mut r) =
        r.filter(|r| r.stage == StepStage::Drive && r.request.steps[r.cursor].id == "sleep")
    {
        r.play.slept |= sleep;
    }
}

pub(super) fn book_keys(
    r: Option<Res<ProbeRunner>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut last: Local<Option<KeyCode>>,
) {
    if let Some(k) = last.take() {
        keys.release(k);
    }
    let Some(r) = r.filter(|r| r.stage == StepStage::Drive && r.play.text.is_some()) else {
        return;
    };
    let id = r
        .request
        .steps
        .get(r.cursor)
        .map(|s| s.id.as_str())
        .unwrap_or("");
    if !matches!(id, "book" | "scroll") {
        return;
    }
    let key = match (id, r.ticks) {
        ("book", 6 | 8) if r.play.page.unwrap_or(0) == 0 => Some(KeyCode::ArrowRight),
        ("book", 14) => Some(KeyCode::KeyE),
        ("scroll", 10) => Some(KeyCode::Escape),
        _ => None,
    };
    if let Some(k) = key {
        keys.press(k);
        *last = Some(k);
    }
}

fn should_toggle_sneak(id: &str, stage: StepStage, ticks: u16, sneaking: bool) -> bool {
    let want_sneak = matches!(id, "hidden" | "detected") && stage == StepStage::Drive;
    // Toggle strictly on spaced non-zero ticks (1, 9, 17, ...) — NEVER on consecutive
    // ticks 0 and 1 (note `0 % 8 == 0` would collide with `ticks == 1` and immediately
    // toggle sneak back off!).
    (want_sneak && !sneaking && ticks > 0 && ticks % 8 == 1)
        || (!matches!(id, "hidden" | "detected")
            && sneaking
            && stage == StepStage::Prepare
            && ticks == 0)
}

pub(super) fn sneak_keys(
    r: Option<Res<ProbeRunner>>,
    player_control: Option<Res<nvf_play::control::PlayerControl>>,
    controls: Option<Res<nvf_play::player::Controls>>,
    bindings: Option<Res<nvf_play::bindings::Bindings>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut pressed: Local<Option<KeyCode>>,
) {
    if let Some(prev) = pressed.take() {
        keys.release(prev);
    }
    let Some(r) = r else {
        return;
    };
    let id = r
        .request
        .steps
        .get(r.cursor)
        .map(|s| s.id.as_str())
        .unwrap_or("");
    let sneaking = player_control
        .as_deref()
        .map(|c| c.sneak)
        .unwrap_or_else(|| controls.is_some_and(|c| c.sneaking));
    if should_toggle_sneak(id, r.stage, r.ticks, sneaking) {
        let sneak_key = bindings
            .as_deref()
            .and_then(|b| b.get(nvf_play::bindings::Control::CrouchSneak).key)
            .unwrap_or(KeyCode::ControlLeft);
        keys.press(sneak_key);
        *pressed = Some(sneak_key);
    }
}

/// Injects `KeyCode::KeyZ` in `PreUpdate` (before `PlaySet::Input`) for the `grab` step
/// so the live grab controller receives `just_pressed` / `released` cleanly, deferring
/// while a transient tutorial `MessageMenu` or pause overlay blocks gameplay input.
pub(super) fn grab_keys(
    r: Option<Res<ProbeRunner>>,
    grab: Option<Res<nvf_play::grab::GrabState>>,
    paused: Option<Res<nvf_play::pause::Paused>>,
    active_menu: Option<Res<nvf_play::menu::ActiveMenu>>,
    play_state: Option<Res<State<nvf_play::PlayState>>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut holding: Local<bool>,
) {
    let Some(r) = r else {
        if std::mem::take(&mut *holding) {
            keys.release(KeyCode::KeyZ);
        }
        return;
    };
    let id = r
        .request
        .steps
        .get(r.cursor)
        .map(|s| s.id.as_str())
        .unwrap_or("");
    if id != "grab" || r.stage != StepStage::Drive {
        if std::mem::take(&mut *holding) {
            keys.release(KeyCode::KeyZ);
        }
        return;
    }
    let menu_blocking = paused.as_deref().is_some_and(|p| p.0)
        || active_menu.as_deref().is_some_and(|m| m.0.is_some())
        || play_state
            .as_deref()
            .is_some_and(|s| *s.get() != nvf_play::PlayState::Playing);
    if menu_blocking {
        return;
    }
    if !*holding
        && !r.play.held_seen
        && (8..=90).contains(&r.ticks)
        && grab
            .as_deref()
            .and_then(|g| g.candidate.as_ref())
            .is_some_and(|c| matches!(c.on, fnv_phys::GripOn::Ref(0x1fc19)))
    {
        keys.press(KeyCode::KeyZ);
        *holding = true;
    } else if *holding && (r.play.held_ticks >= 12 || r.ticks >= 100) {
        keys.release(KeyCode::KeyZ);
        *holding = false;
    }
}

fn find_living_npc_in_loaded_cells(world: &World) -> Option<(FormId, Vec3)> {
    find_living_npc_in_loaded_cells_filtered(world, false)
}

fn find_living_npc_in_loaded_cells_filtered(
    world: &World,
    prefer_service: bool,
) -> Option<(FormId, Vec3)> {
    let sim = world.get_resource::<SimState>()?;
    let g = &world.get_resource::<ScriptState>()?.rt.as_ref()?.game;
    let ai = world.get_resource::<crate::ai::OblivionAiSystemState>();
    let player_pos = Vec3::from(world.get_resource::<Player>()?.feet);
    g.loaded_cells
        .iter()
        .flat_map(|cell| sim.refs.by_cell.get(cell).into_iter().flatten())
        .filter_map(|&key| {
            if key == FormId::PLAYER_REF || g.is_dead(key) || !g.present(key) {
                return None;
            }
            let r = sim.refs.get(key)?;
            if r.sig != *b"ACHR" {
                return None;
            }
            let awake = ai.is_none_or(|a| {
                a.npcs
                    .get(&key)
                    .is_none_or(|n| !n.is_dead && n.unconscious_timer <= 0.0)
            });
            let has_service = prefer_service && g.services(key) != 0;
            let pos = Vec3::from(sim.world.peek(key).map_or(r.pos, |v| v.pos));
            Some((
                (!awake, !has_service, player_pos.distance_squared(pos) as u32),
                key,
                pos,
            ))
        })
        .min_by_key(|a| a.0)
        .map(|(_, key, pos)| (key, pos))
}

pub(super) fn hotkeys(
    r: Option<Res<ProbeRunner>>,
    mut keys: ResMut<ButtonInput<KeyCode>>,
    mut last: Local<Option<KeyCode>>,
) {
    let Some(r) = r else {
        if let Some(k) = last.take() {
            keys.release(k);
        }
        return;
    };
    let current_id = r
        .request
        .steps
        .get(r.cursor)
        .map(|s| s.id.as_str())
        .unwrap_or("");
    // Keep the field Hotkey Wheel visibly open through Observe/AwaitScreenshot so
    // `hotkey1..8.png` capture the open brass wheel (`oblivion_menu` keeps
    // `wheel.open = keys.any_pressed(DIGITS)` while outside Inventory).
    let hold_wheel = current_id.starts_with("hotkey")
        && ((r.stage == StepStage::Drive && r.ticks >= 8)
            || matches!(r.stage, StepStage::Observe | StepStage::AwaitScreenshot));
    if !hold_wheel {
        if let Some(k) = last.take() {
            keys.release(k);
        }
    }
    if r.stage != StepStage::Drive || !matches!(r.ticks, 0 | 8) {
        return;
    }
    let Some(slot) = current_id
        .strip_prefix("hotkey")
        .and_then(|s| s.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
    else {
        return;
    };
    if let Some(&k) = [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
        KeyCode::Digit7,
        KeyCode::Digit8,
    ]
    .get(slot)
    {
        keys.press(k);
        *last = Some(k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn w6_sneak_toggle_never_fires_on_consecutive_ticks_0_and_1() {
        assert!(!should_toggle_sneak("hidden", StepStage::Drive, 0, false));
        assert!(should_toggle_sneak("hidden", StepStage::Drive, 1, false));
        assert!(!should_toggle_sneak("hidden", StepStage::Drive, 2, false));
        assert!(!should_toggle_sneak("hidden", StepStage::Drive, 8, false));
        assert!(should_toggle_sneak("hidden", StepStage::Drive, 9, false));
        assert!(!should_toggle_sneak("hidden", StepStage::Drive, 1, true));
        assert!(should_toggle_sneak("detected", StepStage::Drive, 1, false));
        assert!(should_toggle_sneak("walk", StepStage::Prepare, 0, true));
        assert!(!should_toggle_sneak("walk", StepStage::Prepare, 0, false));
    }

    #[test]
    fn w9_r2_spell_tome_uses_inventory_book_consumer_and_rejects_unowned_or_invalid_book() {
        use crate::test_fixtures::{base, item};
        use fnv_sim::forms::{ActorBase, BaseData, ItemKind};

        let mut forms = fnv_sim::forms::FormStore::default();
        forms.bases.insert(
            FormId::PLAYER_BASE,
            base(
                FormId::PLAYER_BASE.0,
                Some("Hero"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            ),
        );
        let fake_tome = FormId(0x0099_4401);
        forms.bases.insert(
            fake_tome,
            base(fake_tome.0, Some("Synth Tome"), item(ItemKind::Book)),
        );
        let forms: &'static fnv_sim::forms::FormStore = Box::leak(Box::new(forms));
        let refs: &'static fnv_sim::refs::RefTable =
            Box::leak(Box::new(fnv_sim::refs::RefTable::default()));

        let mut world = World::new();
        world.insert_resource(SimState {
            forms,
            refs,
            world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
        });
        let ss = crate::oblivion_functional_probe::minimal_tes4_script_state();
        world.insert_resource(ss);

        // Negative control: unowned book must be rejected by real `read_inventory_book` consumer
        // without recording `used_tomes` or teaching any spell.
        let (result, used) = interactions::live(&mut world, |g| {
            let r = g.read_inventory_book(fake_tome);
            let used = g
                .oblivion_world
                .dlc
                .spell_tomes
                .used_tomes
                .contains(&fake_tome);
            (r, used)
        })
        .expect("live TES4 runtime for spell tome consumer test");
        assert!(
            result.is_err(),
            "unowned/invalid book must be rejected by read_inventory_book"
        );
        assert!(
            !used,
            "rejected read_inventory_book must never record used_tomes"
        );
    }
}
