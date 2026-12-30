use super::*;
use crate::oblivion_magic::{
    OblivionMagicPlugin, OblivionMagicRuntime, OblivionPotionDrinkRequest,
};
use fnv_game::runner;

fn drink(id: FormId, actor: Option<&str>, label: &str) -> Action {
    Action::Consume {
        item: format!("0x{:08X}", id.0),
        actor: actor.map(str::to_owned),
        label: Some(label.into()),
    }
}

#[test]
fn t151c_two_live_steps_never_enter_immediate_lane() {
    let mut headless = std::collections::BTreeMap::new();
    for label in ["drink1", "drink2"] {
        let action = drink(FormId(123), None, label);
        assert!(runner::applies_now(&action));
        assert!(!crate::pilot::menu_input_for_game(&action, false));
        if !crate::pilot::menu_input_for_game(&action, true) {
            *headless.entry("consume").or_insert(0) += 1;
        }
    }
    assert!(headless.is_empty(), "headless={headless:?}");
}

fn app_with(files: &[fnv_esm::Plugin], item: FormId) -> App {
    let lo = fnv_esm::LoadOrder::new(files).unwrap();
    let mut state = ScriptState::over_plugins(files);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.new_game();
    g.world.add_item(FormId::PLAYER_REF, item, 2).unwrap();
    let mut base = play_inventory_app(state);
    let mut app = App::new();
    app.insert_resource(base.world_mut().remove_resource::<ScriptState>().unwrap())
        .insert_resource(base.world_mut().remove_resource::<SimState>().unwrap())
        .init_resource::<nvf_play::control::ControlLocks>()
        .init_resource::<nvf_play::menu::ActiveMenu>()
        .init_resource::<nvf_play::wait::WaitMenu>()
        .insert_resource(State::new(nvf_play::PlayState::Playing));
    app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin));
    app.add_message::<nvf_play::combat::ActorHit>();
    app.add_plugins(OblivionMagicPlugin);
    app.init_resource::<crate::oblivion_menu::OblivionMenuState>()
        .init_resource::<crate::oblivion_menu::OblivionMenuCache>()
        .init_resource::<ButtonInput<KeyCode>>()
        .add_message::<nvf_play::menu::MenuInput>()
        .add_message::<nvf_play::ui_sounds::PlayOblivionUiSfx>()
        .add_message::<live_submenus::OpenOblivionSubmenu>()
        .add_observer(crate::oblivion_menu::on_inv_row_click);
    nvf_assets::data::set_oblivion_game(true);
    app.world_mut()
        .resource_mut::<OblivionMagicRuntime>()
        .ensure_loaded(&lo);
    app
}

fn removals(w: &mut World, id: FormId) -> usize {
    game(w, |g| {
        g.events.iter().filter(|e|matches!(e.kind,fnv_game::trace::EventKind::ItemRemoved{item,count:1,..} if item==id)).count()
    })
}

#[test]
fn t151c_installed_human_debit_emits_once() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let files =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let id = FormId(0x37f7f);
    let mut a = app_with(&files, id);
    let initial = personality(a.world_mut());
    let before = removals(a.world_mut(), id);
    a.world_mut()
        .write_message(OblivionPotionDrinkRequest { potion_id: id });
    a.update();
    assert_eq!(
        game(a.world_mut(), |g| g
            .world
            .item_count(FormId::PLAYER_REF, id)
            .unwrap()),
        1
    );
    let now = personality(a.world_mut());
    eprintln!(
        "personality {initial} -> {now}, removals {}",
        removals(a.world_mut(), id)
    );
    assert_eq!(removals(a.world_mut(), id), before + 1);
    assert!(now < initial);
}

fn personality(w: &mut World) -> f64 {
    game(w, |g| {
        let q = Action::GetAv {
            of: None,
            name: "Personality".into(),
            label: Some("av".into()),
        };
        runner::apply_now(g, &mut Default::default(), &q)
            .unwrap()
            .unwrap()
            .1["value"]
            .as_f64()
            .unwrap()
    })
}

fn submit(a: &mut App, action: &Action) -> Result<usize, String> {
    let mut step = MenuProgress::Ready;
    if let Some(result) = drive_menu(a.world_mut(), action, &mut step) {
        return result.map(|_| panic!("unconfirmed success"));
    }
    assert!(drive_menu(a.world_mut(), action, &mut step).is_none());
    a.update();
    drive_menu(a.world_mut(), action, &mut step).expect("receipt")?;
    step.drink_result().unwrap()
}

fn cold(w: &mut World) {
    use crate::oblivion_magic::*;
    game(w, |g| *g = reload(g));
    let mut rt = w.resource_mut::<OblivionMagicRuntime>();
    let bytes = magic_snapshot_to_vec(&snapshot_oblivion_magic_state(&rt)).unwrap();
    let data = rt.data.clone();
    *rt = OblivionMagicRuntime::default();
    rt.data = data;
    hydrate_oblivion_magic_state(&mut rt, &magic_snapshot_from_slice(&bytes).unwrap());
}

fn expire(w: &mut World) {
    w.resource_scope(|w, mut m: Mut<OblivionMagicRuntime>| {
        game(w, |g| {
            crate::oblivion_magic::advance_magic_timers_no_regen(
                &mut m,
                g.player.oblivion.as_mut(),
                3600.,
                3600.,
            );
            g.player.oblivion_magic = Some(m.state.clone());
        })
    });
}

#[test]
fn t151c_installed_paired_drinks_and_expiry() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let files =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let id = FormId(0x37f7f);
    let mut series = vec![];
    for pilot in [false, true] {
        let mut a = app_with(&files, id);
        let initial = personality(a.world_mut());
        let mut av = vec![initial];
        for (i, who) in [None, Some("playerref")].into_iter().enumerate() {
            if pilot {
                let action = drink(id, who, &format!("drink{i}"));
                assert_eq!(submit(&mut a, &action).unwrap(), 4);
            } else {
                human(a.world_mut(), id);
                a.update();
            }
            assert_eq!(removals(a.world_mut(), id), i + 1);
            av.push(personality(a.world_mut()));
        }
        assert!(av[1] < initial);
        assert_eq!(av[2], initial - 2. * (initial - av[1]));
        assert!(submit(&mut a, &drink(id, None, "empty")).is_err());
        cold(a.world_mut());
        assert_eq!(personality(a.world_mut()), av[2]);
        expire(a.world_mut());
        assert_eq!(personality(a.world_mut()), initial);
        cold(a.world_mut());
        assert_eq!(personality(a.world_mut()), initial);
        assert_eq!(
            game(a.world_mut(), |g| g
                .world
                .item_count(FormId::PLAYER_REF, id)
                .unwrap()),
            0
        );
        series.push(av);
    }
    assert_eq!(series[0], series[1]);
}

fn bottle(id: u32, label: &str, code: Option<&[u8; 4]>, mag: u32, food: bool) -> Vec<u8> {
    let mut enit = [0; 8];
    enit[4] = if food { 2 } else { 0 };
    let mut rec = [
        sub(b"FULL", &cstr(label)),
        sub(b"DATA", &1f32.to_le_bytes()),
        sub(b"ENIT", &enit),
    ]
    .concat();
    if let Some(code) = code {
        let mut effect = [0; 24];
        effect[..4].copy_from_slice(code);
        effect[4..8].copy_from_slice(&mag.to_le_bytes());
        effect[12..16].copy_from_slice(&8u32.to_le_bytes());
        rec.extend(sub(b"EFID", code));
        rec.extend(sub(b"EFIT", &effect));
    }
    tes4_rec_flags(b"ALCH", 0, id, &rec)
}

fn bottles(
    id: u32,
    label: &str,
    reverse: bool,
    patch: Option<(&[u8; 4], bool)>,
) -> Vec<fnv_esm::Plugin> {
    let mut forms = vec![
        bottle(id, label, Some(b"REHE"), 5, false),
        bottle(id + 1, "Other", Some(b"REHE"), 11, false),
        bottle(id + 2, "Empty", None, 0, false),
    ];
    if reverse {
        forms.reverse()
    }
    let mut effects = Vec::new();
    for (n, sig, harmful) in [(1, b"REHE", false), (2, b"DGHE", true)] {
        let mut data = [0; 64];
        data[0] = u8::from(harmful);
        effects.extend(tes4_rec_flags(
            b"MGEF",
            0,
            id + 10 + n,
            &[
                sub(b"EDID", sig),
                sub(b"FULL", &cstr(label)),
                sub(b"DATA", &data),
            ]
            .concat(),
        ));
    }
    let mut files = vec![
        prefix_master(),
        tes4_plugin_with_masters(
            "Mix.esm",
            &["Prefix.esm"],
            &[
                (b"MGEF", effects),
                (b"ALCH", forms.concat()),
                (
                    b"INGR",
                    tes4_rec_flags(b"INGR", 0, id + 3, &sub(b"FULL", &cstr("Herb"))),
                ),
                (
                    b"MISC",
                    tes4_rec_flags(b"MISC", 0, id + 4, &sub(b"FULL", &cstr("Stone"))),
                ),
            ],
        ),
    ];
    if let Some((sig, food)) = patch {
        files.push(tes4_plugin_with_masters(
            "Change.esp",
            &["Prefix.esm", "Mix.esm"],
            &[(b"ALCH", bottle(id, label, Some(sig), 17, food))],
        ));
    }
    files
}

fn stock(w: &mut World, id: FormId) -> i32 {
    game(w, |g| g.world.item_count(FormId::PLAYER_REF, id).unwrap())
}

#[test]
fn t151c_winners_actor_aliases_and_adjacent_stacks() {
    for (i, (name, actor, patch)) in [
        ("Poison label", Some("player"), None),
        ("Boisson", Some("PLAYERREF"), Some((b"REHE", false))),
        ("Getr\u{e4}nk", Some("0x00000014"), Some((b"REHE", true))),
        ("Trank", None, Some((b"DGHE", false))),
    ]
    .into_iter()
    .enumerate()
    {
        let id = FormId(0x0100_2100 + i as u32 * 120);
        let files = bottles(id.0, name, i % 2 == 1, patch);
        let mut a = app_with(&files, id);
        let other = FormId(id.0 + 1);
        game(a.world_mut(), |g| {
            g.world.add_item(FormId::PLAYER_REF, other, 3).unwrap();
            let ch = g.player.oblivion.as_mut().unwrap();
            ch.max_health = 100.;
            ch.health = 20.;
        });
        let result = submit(&mut a, &drink(id, actor, name));
        assert_eq!(stock(a.world_mut(), other), 3);
        if i == 3 {
            assert!(result.is_err());
            assert_eq!(stock(a.world_mut(), id), 2);
            assert_eq!(removals(a.world_mut(), id), 0);
        } else {
            assert_eq!(result.unwrap(), 1);
            assert_eq!(stock(a.world_mut(), id), 1);
            let rt = a.world().resource::<OblivionMagicRuntime>();
            let pot = &rt.state.active_potions[0];
            assert_eq!(
                pot.effects[0].magnitude,
                if patch.is_some() { 17 } else { 5 }
            );
            assert_eq!(pot.potion_id, id);
            assert!(
                game(a.world_mut(), |g| g
                    .player
                    .oblivion
                    .as_ref()
                    .unwrap()
                    .health)
                    > 20.
            );
        }
    }
}

#[test]
fn t151c_refusal_no_debit_and_cancellation() {
    let id = FormId(0x0100_6400);
    let mut a = app_with(&bottles(id.0, "A", false, None), id);
    let action = drink(id, None, "first");
    for offset in [2, 3, 4] {
        let target = FormId(id.0 + offset);
        game(a.world_mut(), |g| {
            g.world.add_item(FormId::PLAYER_REF, target, 1).unwrap()
        });
        assert!(submit(&mut a, &drink(target, None, "unsupported")).is_err());
        assert_eq!(stock(a.world_mut(), target), 1);
    }
    for invalid in [
        drink(id, Some("0x4400"), "npc"),
        drink(FormId(id.0 + 1), None, "zero"),
        drink(FormId(0xfefd), None, "missing"),
    ] {
        assert!(submit(&mut a, &invalid).is_err());
    }
    a.world_mut()
        .insert_resource(State::new(nvf_play::PlayState::Menu));
    assert!(submit(&mut a, &action).is_err());
    a.world_mut()
        .insert_resource(State::new(nvf_play::PlayState::Playing));
    let mut cancelled = MenuProgress::Ready;
    assert!(drive_menu(a.world_mut(), &action, &mut cancelled).is_none());
    drop(cancelled);
    a.update();
    let mut step = MenuProgress::Ready;
    assert!(drive_menu(a.world_mut(), &action, &mut step).is_none());
    a.world_mut()
        .insert_resource(nvf_play::control::ControlLocks::ALL);
    a.update();
    assert!(drive_menu(a.world_mut(), &action, &mut step)
        .unwrap()
        .is_err());
    assert_eq!(stock(a.world_mut(), id), 2);
    assert_eq!(removals(a.world_mut(), id), 0);
    assert_eq!(
        a.world()
            .resource::<OblivionMagicRuntime>()
            .active_potion_count(),
        0
    );
}

#[test]
fn t151c_last_copy_and_live_cap_compete_with_human() {
    let id = FormId(0x0100_6600);
    for cap in [true, false] {
        let mut a = app_with(&bottles(id.0, "Mix", false, None), id);
        let step = drink(id, None, "delayed");
        let mut progress = MenuProgress::Ready;
        assert!(drive_menu(a.world_mut(), &step, &mut progress).is_none());
        if cap {
            a.world_mut()
                .resource_mut::<OblivionMagicRuntime>()
                .max_active_potions = 1;
        } else {
            game(a.world_mut(), |g| {
                g.world.remove_item(FormId::PLAYER_REF, id, 1).unwrap()
            });
        }
        a.world_mut()
            .write_message(OblivionPotionDrinkRequest { potion_id: id });
        a.update();
        assert!(drive_menu(a.world_mut(), &step, &mut progress)
            .unwrap()
            .is_err());
        assert_eq!(stock(a.world_mut(), id), i32::from(cap));
        assert_eq!(
            a.world()
                .resource::<OblivionMagicRuntime>()
                .active_potion_count(),
            1
        );
        assert_eq!(removals(a.world_mut(), id), 1);
    }
}

fn human(w: &mut World, id: FormId) {
    use bevy::picking::{
        backend::HitData,
        events::Pointer,
        pointer::{Location, PointerButton, PointerId},
    };
    let entity = w
        .spawn(crate::oblivion_menu::inventory::InvRowButton(0, id))
        .id();
    w.trigger(PointerClick {
        entity,
        pointer: Pointer::new(
            PointerId::Mouse,
            Location {
                target: bevy::camera::NormalizedRenderTarget::None {
                    width: 1280,
                    height: 720,
                },
                position: Vec2::ZERO,
            },
        ),
        button: PointerButton::Primary,
        hit: HitData::new(entity, 0., None, None),
        duration: std::time::Duration::ZERO,
        count: 2,
    });
}

#[test]
fn t151c_pending_rechecks_winner_and_timeout_cancels() {
    let id = FormId(0x0100_7400);
    let mut a = app_with(&bottles(id.0, "Boisson", false, None), id);
    let action = drink(id, None, "late");
    let mut p = MenuProgress::Ready;
    assert!(drive_menu(a.world_mut(), &action, &mut p).is_none());
    for _ in 0..119 {
        assert!(drive_menu(a.world_mut(), &action, &mut p).is_none())
    }
    assert!(drive_menu(a.world_mut(), &action, &mut p).unwrap().is_err());
    a.update();
    assert_eq!(stock(a.world_mut(), id), 2);
    let mut p = MenuProgress::Ready;
    assert!(drive_menu(a.world_mut(), &action, &mut p).is_none());
    let files = bottles(id.0, "Autre", true, Some((b"DGHE", false)));
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let data = fnv_game::oblivion_magic::OblivionMagicData::load_from_load_order(&lo).unwrap();
    a.world_mut().resource_mut::<OblivionMagicRuntime>().data = Some(std::sync::Arc::new(data));
    a.update();
    assert!(drive_menu(a.world_mut(), &action, &mut p).unwrap().is_err());
    assert_eq!(stock(a.world_mut(), id), 2);
    assert_eq!(removals(a.world_mut(), id), 0);
    assert!(a
        .world()
        .resource::<OblivionMagicRuntime>()
        .state
        .active_effects
        .is_empty());
}

#[test]
fn t151c_scripted_copy_locals_and_standalone_runner() {
    let id = FormId(0x0100_7a00);
    let script = id.0 + 6;
    let table = fnv_script::FunctionTable::oblivion_builtin().unwrap();
    let scpt = super::super::super::scpt_rec(
        script,
        "LocalDrink",
        "scn LocalDrink\nshort seen\nbegin OnAdd\nset seen to seen + 1\nend\n",
        &table,
        &super::super::super::SynthCompileEnv(vec![]),
    );
    let mut files = bottles(id.0, "Boisson", false, None);
    let alch = bottle(id.0, "Modified", Some(b"REHE"), 7, false);
    let patched = tes4_rec_flags(
        b"ALCH",
        0,
        id.0,
        &[alch[20..].to_vec(), sub(b"SCRI", &script.to_le_bytes())].concat(),
    );
    files.push(tes4_plugin_with_masters(
        "Delta.esp",
        &["Prefix.esm", "Mix.esm"],
        &[(b"SCPT", scpt), (b"ALCH", patched)],
    ));
    let mut app = app_with(&files, id);
    let key = fnv_game::InstKey::Item {
        holder: FormId::PLAYER_REF,
        item: id,
    };
    game(app.world_mut(), |g| {
        g.added_item_events(FormId::PLAYER_REF, id, 2);
        assert_eq!(g.instances[&key].item_locals.len(), 1);
    });
    assert_eq!(submit(&mut app, &drink(id, None, "one")).unwrap(), 1);
    game(app.world_mut(), |g| {
        assert!(g.instances[&key].item_locals.is_empty());
        assert!(!g.instances[&key].vars.is_empty());
    });
    human(app.world_mut(), id);
    app.update();
    assert_eq!(stock(app.world_mut(), id), 0);
    assert!(!game(app.world_mut(), |g| g.instances.contains_key(&key)));
    let mut separate = app_with(&files, id);
    game(separate.world_mut(), |g| {
        let (name, fields) =
            runner::apply_now(g, &mut Default::default(), &drink(id, None, "standalone"))
                .unwrap()
                .unwrap();
        assert_eq!(name, "standalone");
        assert!(fields.contains_key("effects"));
        assert_eq!(g.world.item_count(FormId::PLAYER_REF, id).unwrap(), 1);
    });
}

#[path = "t159a_tests.rs"]
mod t159a_tests;
