use super::{cstr, refr_rec, sub, tes4_grup, tes4_header, tes4_plugin, tes4_rec};
use crate::oblivion_menu::{
    live_submenus,
    submenus::{OblivionDialogServiceButton, OblivionServiceKind},
    OblivionMenuCache,
};
use crate::{
    oblivion_menu::live_submenus::{OblivionSubmenuOverlay, SubmenuAction},
    pilot::{drive_menu, menu_input, MenuProgress},
};
use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use fnv_game::{oblivion_rpg::OblivionSkill, Game};
use fnv_game::{oblivion_systems::PersuasionAction, runner::Action};
use fnv_sim::FormId;
use nvf_play::{
    script::{with_world, ScriptState},
    sim::SimState,
};

// Windowless pointer targets for the installed native service and submenu
// observers. Only the render layout is synthetic. The message reader, wheel,
// payment, Dialogue and XP mutations are the ones used during live play.
fn scene(mut state: ScriptState, actor: FormId) -> App {
    let g = &mut state.rt.as_mut().unwrap().game;
    let forms = g.world.forms;
    let refs = g.world.placed;
    let sim = SimState {
        forms,
        refs,
        world: std::mem::replace(
            &mut g.world,
            fnv_sim::World::new(forms, refs, Default::default()),
        ),
    };
    let mut app = App::new();
    live_submenus::install(&mut app);
    app.init_resource::<UiScale>()
        .init_resource::<nvf_play::dialogue_menu::DialogueMenu>()
        .init_resource::<OblivionMenuCache>()
        .add_message::<nvf_play::ui_sounds::PlayOblivionUiSfx>()
        .insert_resource(state)
        .insert_resource(sim)
        .insert_resource(State::new(nvf_play::PlayState::Dialogue));
    let w = app.world_mut();
    let camera = w
        .spawn(bevy::camera::RenderTarget::None {
            size: UVec2::splat(64),
        })
        .id();
    let mut buttons = vec![w
        .spawn((
            Node::default(),
            OblivionDialogServiceButton {
                kind: OblivionServiceKind::Persuade,
                actor,
                enabled: true,
            },
            UiTargetCamera(camera),
            InheritedVisibility::VISIBLE,
        ))
        .id()];
    for action in [
        SubmenuAction::GuardArrestChoice(fnv_game::oblivion_systems::ArrestChoice::PayGold),
        SubmenuAction::GuardArrestChoice(fnv_game::oblivion_systems::ArrestChoice::GoToJail),
        SubmenuAction::GuardArrestChoice(fnv_game::oblivion_systems::ArrestChoice::ResistArrest),
        SubmenuAction::BarterTab(false),
        SubmenuAction::BarterTab(true),
        SubmenuAction::BarterTransact,
        SubmenuAction::PersuadeStart,
        SubmenuAction::PersuadeBribe,
        SubmenuAction::Close,
    ]
    .into_iter()
    .chain((0..40).map(SubmenuAction::BarterSelect))
    .chain(PersuasionAction::ALL.map(SubmenuAction::PersuadeWedge))
    {
        buttons.push(
            w.spawn((
                Node::default(),
                action,
                UiTargetCamera(camera),
                InheritedVisibility::VISIBLE,
            ))
            .id(),
        );
    }
    w.run_system_once(bevy::ui::update::propagate_ui_target_cameras)
        .unwrap();
    for id in buttons {
        let target = w
            .get::<bevy::app::Propagate<ComputedUiTargetCamera>>(id)
            .unwrap()
            .0;
        w.entity_mut(id).insert(target);
        w.get_mut::<ComputedNode>(id).unwrap().size = Vec2::splat(20.);
    }
    app
}

fn play(w: &mut World, target: Option<i32>, rounds: u32, bribe: bool) -> Result<(), String> {
    let action = Action::Persuade {
        target_disposition: target,
        max_rounds: Some(rounds),
        allow_bribe: bribe,
    };
    assert!(menu_input(&action));
    let mut p = MenuProgress::default();
    for _ in 0..150 {
        if let Some(x) = drive_menu(w, &action, &mut p) {
            assert!(w.resource::<OblivionSubmenuOverlay>().active.is_none());
            return x;
        }
        w.run_system_cached(live_submenus::open_submenus).unwrap();
    }
    panic!("input stalled")
}

fn game<R>(w: &mut World, f: impl FnOnce(&mut Game<'static>) -> R) -> R {
    w.resource_scope(|w, mut s: Mut<ScriptState>| {
        with_world(
            s.rt.as_mut().unwrap(),
            &mut w.resource_mut::<SimState>(),
            |rt| f(&mut rt.game),
        )
    })
}

fn finish(g: &mut Game<'_>) {
    while g.menu == Some(fnv_game::game::menus::MESSAGE) || g.skip_response() {
        if g.menu == Some(fnv_game::game::menus::MESSAGE) {
            g.press_button(0).unwrap();
        }
    }
}

fn select(g: &mut Game<'_>, name: &str) {
    let idx = g
        .visible_dialogue_choices()
        .find(|(_, c)| c.topic == g.data.edids[name])
        .unwrap_or_else(|| {
            panic!(
                "missing {name} among {:?}",
                g.dialogue_choices()
                    .iter()
                    .map(|c| g.data.edid_of.get(&c.topic))
                    .collect::<Vec<_>>()
            )
        })
        .0;
    g.choose(idx).unwrap();
    finish(g)
}

#[test]
fn t39_installed_persuasion_changes_the_same_conversation() {
    installed_persuasion(60, false);
}

#[test]
fn t55_installed_bribe_after_wheel_cap() {
    installed_persuasion(5, true);
}

fn installed_persuasion(skill: u8, bribe: bool) {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut state = nvf_play::script::ScriptState::over_plugins(&plugins);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.new_game();
    let data = g.data;
    let actor = g.world.placed.by_edid("VolanaroRef").unwrap();
    let giver = g.world.placed.by_edid("JeanneFrasoricRef").unwrap();
    let q = data.edids["mg06bruma"];
    let player = FormId::PLAYER_REF;
    let topic = data.edids["jskartopic"];
    g.extra
        .entry(player)
        .or_default()
        .factions
        .insert(data.edids["magesguild"], 0);
    let cell = g.cell_of(giver).unwrap();
    g.world.get(player).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    g.start_quest(q);

    g.player.topics.insert(data.edids["recommendation"]);
    g.player.oblivion.as_mut().unwrap().skills[OblivionSkill::Speechcraft.index()] = skill;
    g.start_dialogue(giver, None).unwrap();
    finish(g);
    select(g, "recommendation");
    select(g, "jskartopic");
    assert_eq!(g.quest_state(q).stage(), 10);
    g.end_dialogue();
    g.start_dialogue(actor, None).unwrap();
    finish(g);
    assert!(g
        .visible_dialogue_choices()
        .any(|(_, c)| c.topic == topic && c.goodbye));
    assert!(effective_disposition(g, actor, player) < 70.);
    let mut gmsts = crate::oblivion_gmsts::OblivionGmsts::default();
    if bribe {
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        assert!(gmsts.ensure_loaded_from_load_order(&lo));
        let have = gold(g);
        assert!(have <= 46);
        if have < 46 {
            g.world.add_item(player, GOLD_001, 46 - have).unwrap();
        }
    }
    let mut app = scene(state, actor);
    if bribe {
        app.insert_resource(gmsts);
        play(app.world_mut(), Some(72), 4, true).unwrap();
        let after = game(app.world_mut(), |g| stats(g, actor));
        assert_eq!((after.0, after.2), (75, 19));
    } else {
        play(app.world_mut(), Some(70), 4, false).unwrap();
    }
    game(app.world_mut(), |g| {
        assert!(fnv_game::oblivion_scripts::effective_disposition(g, actor, player) >= 70.);
        select(g, "jskartopic");
        select(g, "mg06choice1a");
        // Accepting opens the follow-up. Its own result advances the quest.
        assert_eq!(g.quest_state(q).stage(), 10);
        select(g, "prank");
        assert_eq!(g.quest_state(q).stage(), 20);
    });
}

use fnv_game::oblivion_scripts::{effective_disposition, GOLD_001};
fn fixture(id: u32, name: &str, patch: bool) -> (App, FormId) {
    fixture_threshold(id, name, patch, 55.)
}

fn visit_plugins(id: u32, name: &str, patch: bool, threshold: f32) -> Vec<fnv_esm::Plugin> {
    let scale = |factor: f32| {
        tes4_rec(
            b"GMST",
            id + 40,
            &[
                sub(b"EDID", &cstr("fBribeScale")),
                sub(b"DATA", &factor.to_le_bytes()),
            ]
            .concat(),
        )
    };
    let cell = id + 1;
    let q = id + 2;
    let npc = |base, label: &str| {
        tes4_rec(
            b"NPC_",
            base,
            &[sub(b"EDID", &cstr(label)), sub(b"FULL", &cstr(label))].concat(),
        )
    };
    let refs = [
        refr_rec(b"ACHR", id, "Resident", id + 3, [1.; 3]),
        refr_rec(b"ACHR", id + 50, "Passerby", id + 3, [250.; 3]),
        refr_rec(
            b"ACHR",
            FormId::PLAYER_REF.0,
            "PlayerRef",
            FormId::PLAYER_BASE.0,
            [0.; 3],
        ),
    ]
    .concat();
    let jail = id + 30;
    let marker = refr_rec(b"REFR", id + 31, "Landing", 4, [23., 41., 7.]);
    let location = [
        tes4_rec(
            b"CELL",
            cell,
            &[sub(b"EDID", b"Room\0"), sub(b"DATA", &[1])].concat(),
        ),
        tes4_grup(
            cell.to_le_bytes(),
            6,
            &tes4_grup(cell.to_le_bytes(), 8, &refs),
        ),
        tes4_rec(
            b"CELL",
            jail,
            &[sub(b"EDID", b"Annex\0"), sub(b"DATA", &[1])].concat(),
        ),
        tes4_grup(
            jail.to_le_bytes(),
            6,
            &tes4_grup(jail.to_le_bytes(), 8, &marker),
        ),
    ]
    .concat();
    let topics = |threshold: f32| {
        let mut records = vec![];
        for (topic, label) in [(id + 4, "GREETING"), (id + 5, "Common"), (id + 6, "Secret")] {
            let mut trdt = [0; 16];
            trdt[12] = 1;
            let mut info = [
                sub(b"DATA", &[0; 3]),
                sub(b"QSTI", &q.to_le_bytes()),
                sub(b"TRDT", &trdt),
                sub(b"NAM1", b"Hello.\0"),
            ]
            .concat();
            if topic == id + 6 {
                let mut condition = [0; 24];
                condition[0] = 0x60;
                condition[4..8].copy_from_slice(&threshold.to_le_bytes());
                condition[8] = 76;
                condition[12..16].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
                info.extend(sub(b"CTDA", &condition));
            }
            records.extend(tes4_rec(
                b"DIAL",
                topic,
                &[
                    sub(b"EDID", &cstr(label)),
                    sub(b"FULL", &cstr(label)),
                    sub(b"DATA", &[0]),
                ]
                .concat(),
            ));
            records.extend(tes4_grup(
                topic.to_le_bytes(),
                7,
                &tes4_rec(b"INFO", topic + 10, &info),
            ));
        }
        records
    };
    let mut plugins = vec![tes4_plugin(
        "Visit.esm",
        &[
            (
                b"NPC_",
                [npc(id + 3, name), npc(FormId::PLAYER_BASE.0, "Player")].concat(),
            ),
            (
                b"MISC",
                [
                    tes4_rec(b"MISC", GOLD_001.0, &sub(b"EDID", b"Coin\0")),
                    tes4_rec(b"MISC", id + 32, &sub(b"EDID", b"Bundle\0")),
                ]
                .concat(),
            ),
            (b"CELL", location),
            (
                b"QUST",
                tes4_rec(
                    b"QUST",
                    q,
                    &[sub(b"EDID", b"Visit\0"), sub(b"DATA", &[0, 10])].concat(),
                ),
            ),
            (b"DIAL", topics(threshold)),
            (b"GMST", scale(1.)),
        ],
    )];
    if patch {
        let mut header = tes4_header()[20..].to_vec();
        header.extend(sub(b"MAST", b"Visit.esm\0"));
        header.extend(sub(b"DATA", &[0; 8]));
        plugins.push(
            fnv_esm::Plugin::parse(
                &[
                    tes4_rec(b"TES4", 0, &header),
                    tes4_grup(*b"DIAL", 0, &topics(99.)),
                    tes4_grup(*b"GMST", 0, &scale(2.)),
                ]
                .concat(),
                "Change.esp".into(),
            )
            .unwrap(),
        );
    }
    plugins
}

fn fixture_threshold(id: u32, name: &str, patch: bool, threshold: f32) -> (App, FormId) {
    let plugins = visit_plugins(id, name, patch, threshold);
    let actor = FormId(id);
    let cell = id + 1;
    let q = id + 2;
    let mut state = ScriptState::over_plugins(&plugins);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.new_game();
    g.set_loaded([FormId(cell)].into_iter().collect());
    g.start_quest(FormId(q));
    g.player.topics.extend([FormId(id + 5), FormId(id + 6)]);
    g.player.oblivion.as_mut().unwrap().skills[OblivionSkill::Speechcraft.index()] = 60;
    g.start_dialogue(actor, None).unwrap();
    finish(g);
    let mut gmsts = crate::oblivion_gmsts::OblivionGmsts::default();
    gmsts.ensure_loaded_from_load_order(&fnv_esm::LoadOrder::new(&plugins).unwrap());
    let mut app = scene(state, actor);
    app.insert_resource(gmsts);
    (app, actor)
}

fn gold(g: &mut Game<'_>) -> i32 {
    g.world
        .item_count(FormId::PLAYER_REF, GOLD_001)
        .unwrap_or_default()
}

fn stats(g: &mut Game<'_>, actor: FormId) -> (i32, f32, i32) {
    (
        effective_disposition(g, actor, FormId::PLAYER_REF) as i32,
        g.player.oblivion.as_ref().unwrap().skill_xp[OblivionSkill::Speechcraft.index()],
        gold(g),
    )
}

#[test]
fn t39_wheel_refreshes_live_choices_and_persists() {
    for (id, name, patch) in [
        (2001, "Visitor", false),
        (3800, "Voyageur", false),
        (3800, "Voyageur", true),
    ] {
        let (mut app, actor) = fixture(id, name, patch);
        let w = app.world_mut();
        let visible = |g: &mut Game<'_>| {
            g.visible_dialogue_choices()
                .any(|(_, c)| c.topic == FormId(id + 6))
        };
        assert!(!game(w, visible));
        let before = game(w, |g| {
            g.world.add_item(FormId::PLAYER_REF, GOLD_001, 500).unwrap();
            stats(g, actor)
        });
        play(w, Some(56), 4, false).unwrap();
        game(w, |g| {
            let after = stats(g, actor);
            assert!(after.0 >= 56 && after.0 > before.0 && after.1 > before.1);
            assert_eq!(after.2, before.2);
            assert_eq!(visible(g), !patch);
            let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &g.world.snapshot())
                .unwrap();
            let mut cold = Game::restore(g.data, world, Default::default(), &g.snapshot()).unwrap();
            assert_eq!(stats(&mut cold, actor), after);
        });
    }
}

#[test]
fn t39_bribe_requires_consent_funds_and_dialogue() {
    let (mut app, actor) = fixture(3000, "Trader", false);
    let w = app.world_mut();
    let read = |g: &mut Game<'_>| stats(g, actor);
    use fnv_oblivion::gmst::{GmstValue, OblivionGmstTable};
    let gmsts =
        crate::oblivion_gmsts::OblivionGmsts::from_table(OblivionGmstTable::from_esm_overrides([
            ("fBribeScale".into(), GmstValue::Float(2.5)),
        ]));
    let price = live_submenus::uesp_bribe_cost_with_gmst(1, 60, gmsts.persuasion_bribe());
    assert_ne!(price, live_submenus::uesp_bribe_cost(1, 60));
    w.insert_resource(gmsts);
    let initial = game(w, read);
    let target = Some(initial.0 + 1);
    assert!(play(w, target, 0, true).is_err());
    assert_eq!(game(w, read), initial);
    game(w, |g| {
        g.world.add_item(FormId::PLAYER_REF, GOLD_001, 500).unwrap()
    });
    let funded = game(w, read);
    play(w, Some(initial.0), 4, true).unwrap();
    assert!(play(w, target, 0, false).is_err());
    assert_eq!(game(w, read), funded);
    play(w, target, 0, true).unwrap();
    let paid = game(w, read);
    assert_eq!(funded.2 - paid.2, price);
    assert!(paid.0 > initial.0);
    game(w, |g| g.end_dialogue());
    assert!(play(w, Some(99), 4, true).is_err());
    assert_eq!(game(w, read), paid);
}

#[test]
fn t39_limits_and_refusals() {
    let (mut app, actor) = fixture(4444, "Harbour", false);
    let w = app.world_mut();
    let read = |g: &mut Game<'_>| stats(g, actor);
    let before = game(w, read);
    game(w, |g| g.player.controls_disabled[0] = true);
    assert!(play(w, Some(70), 4, false).is_err());
    game(w, |g| {
        g.player.controls_disabled[0] = false;
        g.extra.entry(actor).or_default().dead = true;
    });
    assert!(play(w, Some(70), 4, false).is_err());
    game(w, |g| {
        g.extra.entry(actor).or_default().dead = false;
        g.player.oblivion.as_mut().unwrap().skills[OblivionSkill::Speechcraft.index()] = 5;
    });
    assert_eq!(game(w, read), before);
    play(w, None, 1, false).unwrap();
    assert!(game(w, read).1 > before.1);
    assert!(play(w, Some(100), u32::MAX, false).is_err());
    assert!(game(w, read).0 < 70);
}

#[test]
fn t55_bribe_offer_crosses_wheel_cap_and_survives_restore() {
    use crate::oblivion_gmsts::OblivionGmsts;
    for (id, name, patch) in [(6400, "Visitor", false), (8500, "Voyageur", true)] {
        let (mut app, actor) = fixture_threshold(id, name, patch, 70.);
        let w = app.world_mut();
        let settings = w.resource::<OblivionGmsts>().persuasion_bribe();
        assert_eq!(settings.bribe_scale, if patch { 2. } else { 1. });
        let cost = live_submenus::uesp_bribe_cost_with_gmst(1, 5, settings);
        let player = FormId::PLAYER_REF;
        game(w, |g| {
            let pc = g.player.oblivion.as_mut().unwrap();
            pc.skills[OblivionSkill::Speechcraft.index()] = 5;
            pc.attributes[fnv_game::oblivion_rpg::OblivionAttribute::Personality.index()] = 40;
            g.extra
                .entry(actor)
                .or_default()
                .dispositions
                .insert(player, 68.);
            g.world.add_item(player, GOLD_001, cost - 1).unwrap();
        });
        let read = |g: &mut Game<'_>| stats(g, actor);
        let before = game(w, read);
        assert_eq!((before.0, before.2), (68, cost - 1));
        assert!(play(w, Some(72), 4, true).is_err());
        assert_eq!(game(w, read), before);
        game(w, |g| {
            g.world.add_item(player, GOLD_001, 46 - (cost - 1)).unwrap()
        });
        let funded = game(w, read);
        assert!(play(w, Some(72), 4, false).is_err());
        assert_eq!(game(w, read), funded);
        play(w, Some(72), 4, true).unwrap();
        game(w, |g| {
            let after = stats(g, actor);
            assert_eq!(after.2, 46 - cost);
            assert!(after.0 >= 72);
            assert_eq!(
                g.visible_dialogue_choices()
                    .any(|(_, c)| c.topic == FormId(id + 6)),
                !patch
            );
            let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &g.world.snapshot())
                .unwrap();
            let mut cold = Game::restore(g.data, world, Default::default(), &g.snapshot()).unwrap();
            assert_eq!(stats(&mut cold, actor), after);
            g.extra
                .entry(actor)
                .or_default()
                .dispositions
                .insert(player, 100.);
        });
        let capped = game(w, read);
        play(w, Some(100), 4, true).unwrap();
        assert_eq!(game(w, read), capped);
        // A manual press on the real button at the paid cap cannot spend.
        w.write_message(live_submenus::OpenOblivionSubmenu::Persuasion {
            actor,
            name: name.into(),
        });
        w.run_system_cached(live_submenus::open_submenus).unwrap();
        assert!(crate::oblivion_functional_probe::button::<SubmenuAction>(
            w,
            |a| matches!(a, SubmenuAction::PersuadeBribe)
        ));
        assert_eq!(game(w, read), capped);
    }
}

fn arrest(w: &mut World, choice: &str) -> Result<(), String> {
    let action = fnv_game::runner::parse_action_value(
        &serde_json::json!({"op":"arrest_choice","choice":choice}),
    )
    .unwrap();
    assert!(menu_input(&action));
    let mut progress = MenuProgress::Ready;
    (0..=120)
        .find_map(|_| drive_menu(w, &action, &mut progress))
        .expect("bounded menu wait")
}

#[test]
fn t55_guard_menu_clicks_resolve_once() {
    use crate::ai::*;
    let player = FormId::PLAYER_REF;
    for (id, name, choice) in [
        (5100, "Officer", "pay_fine"),
        (6800, "Garde", "go_to_jail"),
        (8900, "Wache", "resist"),
    ] {
        let (mut app, guard) = fixture(id, name, id != 5100);
        let w = app.world_mut();
        let item = FormId(id + 32);
        game(w, |g| {
            g.end_dialogue();
            g.oblivion_scripts.crime_gold = 1;
            g.world.add_item(player, item, 1).unwrap();
            g.oblivion_scripts.stolen_items.insert(item, 1);
        });
        w.insert_resource(State::new(nvf_play::PlayState::Playing));
        assert!(arrest(w, choice).is_err());
        w.write_message(live_submenus::OpenOblivionSubmenu::GuardArrest {
            guard,
            guard_name: name.into(),
            bounty: 1,
        });
        w.run_system_cached(live_submenus::open_submenus).unwrap();
        w.insert_resource(State::new(nvf_play::PlayState::Menu));
        assert!(arrest(w, "unknown").is_err());
        assert!(arrest(w, "pay_fine").is_err());
        assert!(w.resource::<OblivionSubmenuOverlay>().active.is_some());
        let skills = |g: &Game<'_>| {
            g.player
                .oblivion
                .as_ref()
                .unwrap()
                .skills
                .iter()
                .map(|&v| u32::from(v))
                .sum::<u32>()
        };
        let before = game(w, |g| {
            assert_eq!(g.oblivion_scripts.crime_gold, 1);
            assert_eq!(g.world.item_count(player, item).unwrap(), 1);
            g.world.add_item(player, GOLD_001, 6).unwrap();
            skills(g)
        });
        arrest(w, choice).unwrap();
        assert!(w.resource::<OblivionSubmenuOverlay>().active.is_none());
        assert!(arrest(w, choice).is_err());
        game(w, |g| {
            assert_eq!(gold(g), if choice == "pay_fine" { 5 } else { 6 });
            let resist = choice == "resist";
            assert_eq!(g.oblivion_scripts.crime_gold, i32::from(resist));
            assert_eq!(g.world.item_count(player, item).unwrap(), i32::from(resist));
            if choice == "go_to_jail" {
                assert_eq!(g.oblivion_scripts.pending_jail_days, 1);
                assert_eq!(g.cell_of(player), Some(FormId(id + 30)));
                assert_eq!(skills(g) + 1, before);
            }
            if resist {
                assert_eq!(g.combat_target_of(guard), Some(player));
                let mut state = OblivionAiSystemState {
                    player_cell_id: id + 1,
                    player_bounty: 1,
                    ..default()
                };
                state.npcs.insert(
                    guard,
                    OblivionNpcAiState {
                        form_id: guard,
                        cell_id: id + 1,
                        is_guard: true,
                        hp_ratio: 1.,
                        pos: [1.; 3],
                        ..default()
                    },
                );
                sync_actor_packages(g, &mut state);
                step_oblivion_ai_state(&mut state, 0.1);
                assert!(state.npcs[&guard].combat_target_player);
                assert!(state.pending_guard_arrests.is_empty());
                g.stop_combat(guard);
                sync_actor_packages(g, &mut state);
                assert!(!state.resisting_guards.contains(&guard));
            }
        });
    }
}

#[path = "topic_tests.rs"]
mod topic_tests;

#[path = "trade_tests.rs"]
mod trade_tests;

#[path = "t134_tests.rs"]
mod t134_tests;

#[test]
fn t110_arrest_preempts_only_an_immediate_consumer() {
    use crate::pilot::arrest_preempts;
    use live_submenus::{ActiveOblivionSubmenu, GuardArrestLive};
    let (mut app, guard) = fixture(8100, "Sentinel", false);
    let w = app.world_mut();
    game(w, |g| {
        g.end_dialogue();
        g.oblivion_scripts.crime_gold = 8;
    });
    let g = &w.resource::<ScriptState>().rt.as_ref().unwrap().game;
    let mut overlay = OblivionSubmenuOverlay::default();
    let actions = [
        Action::MovePlayer {
            to: "destination".into(),
        },
        Action::ArrestChoice {
            choice: "resist".into(),
        },
    ];
    assert!(!arrest_preempts(g, Some(&overlay), &actions));
    overlay.active = Some(ActiveOblivionSubmenu::GuardArrest(GuardArrestLive {
        guard,
        guard_name: "Sentinel".into(),
        bounty: 8,
        resolved: false,
        status: None,
    }));
    assert!(arrest_preempts(g, Some(&overlay), &actions));
    assert!(!arrest_preempts(g, Some(&overlay), &actions[..1]));
    assert!(!arrest_preempts(
        g,
        Some(&overlay),
        &[
            actions[0].clone(),
            Action::CloseMenus {},
            actions[1].clone()
        ]
    ));
    assert!(!arrest_preempts(
        g,
        Some(&overlay),
        &[Action::CloseMenus {}, actions[1].clone()]
    ));
    for active in [
        Action::Talk {
            actor: "speaker".into(),
            topic: None,
            label: None,
        },
        Action::PlayerActivate {
            target: "target".into(),
            actor: None,
            label: None,
        },
    ] {
        assert!(arrest_preempts(
            g,
            Some(&overlay),
            &[active, actions[1].clone()]
        ));
    }
    let mut other = ScriptState::over_plugins(&[]);
    let fallout = &mut other.rt.as_mut().unwrap().game;
    fallout.oblivion_scripts.crime_gold = 8;
    assert!(!fallout.is_oblivion());
    assert!(!arrest_preempts(fallout, Some(&overlay), &actions));
    game(w, |g| {
        let wait = |menu| Action::WaitMenu {
            menu,
            max_frames: 60,
            label: String::new(),
            stopwatch: false,
        };
        g.menu = Some(42);
        assert!(!arrest_preempts(g, Some(&overlay), &actions));
        assert!(!arrest_preempts(
            g,
            Some(&overlay),
            &[actions[0].clone(), wait(41)]
        ));
        assert!(arrest_preempts(
            g,
            Some(&overlay),
            &[actions[0].clone(), wait(42)]
        ));
        g.menu = None;
        g.oblivion_scripts.crime_gold = 0;
        assert!(!arrest_preempts(g, Some(&overlay), &actions));
        g.oblivion_scripts.crime_gold = 8;
    });
    let g = &w.resource::<ScriptState>().rt.as_ref().unwrap().game;
    if let Some(ActiveOblivionSubmenu::GuardArrest(a)) = &mut overlay.active {
        a.resolved = true;
    }
    assert!(!arrest_preempts(g, Some(&overlay), &actions));
}

#[test]
fn t119_guard_observations_do_not_skip_or_answer() {
    use live_submenus::{ActiveOblivionSubmenu, GuardArrestLive};
    let (mut app, guard) = fixture(8200, "Garde", false);
    let w = app.world_mut();
    game(w, |g| {
        g.end_dialogue();
        g.oblivion_scripts.crime_gold = 5;
        g.world.add_item(FormId::PLAYER_REF, GOLD_001, 17).unwrap();
    });
    let g = &w.resource::<ScriptState>().rt.as_ref().unwrap().game;
    let mut overlay = OblivionSubmenuOverlay::default();
    overlay.active = Some(ActiveOblivionSubmenu::GuardArrest(GuardArrestLive {
        guard,
        guard_name: "Garde".into(),
        bounty: 5,
        resolved: false,
        status: None,
    }));
    let read = Action::GetItemCount {
        of: "player".into(),
        item: "coin".into(),
        label: Some("before".into()),
    };
    let can_read = |a: &Action| crate::pilot::arrest_observation(g, Some(&overlay), a);
    assert!(can_read(&read));
    assert!(can_read(&Action::WaitFrames { frames: 1 }));
    assert!(!can_read(&Action::CloseMenus {}));
    assert!(!can_read(&Action::PlayerActivate {
        target: "door".into(),
        actor: None,
        label: None
    }));
    assert!(!can_read(&Action::ArrestChoice {
        choice: "resist".into()
    }));
    assert!(!crate::pilot::arrest_observation(g, None, &read));
    assert!(!crate::pilot::arrest_preempts(
        g,
        Some(&overlay),
        &[
            read.clone(),
            Action::ArrestChoice {
                choice: "pay_fine".into()
            }
        ]
    ));
    game(w, |g| {
        let before = gold(g);
        let (label, observed) = fnv_game::runner::apply_now(g, &mut Default::default(), &read)
            .unwrap()
            .unwrap();
        assert_eq!(label, "before");
        assert_eq!(observed["count"], before);
        assert_eq!(g.oblivion_scripts.crime_gold, 5);
        assert_eq!(gold(g), before);
        g.oblivion_scripts.crime_gold = 0;
        assert!(!crate::pilot::arrest_observation(g, Some(&overlay), &read));
    });
}

#[test]
fn t122_installed_peaceful_speaker() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut state = ScriptState::over_plugins(&plugins);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.new_game();
    let actor = FormId(0x8596a);
    let q = FormId(0x8596c);
    let cell = g.cell_of(actor).unwrap();
    g.set_loaded([cell].into_iter().collect());
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    g.cfg.answer_ok_boxes = true;
    g.start_quest(q);
    assert!(g.set_stage(q, 70));
    g.player.oblivion.as_mut().unwrap().skills[OblivionSkill::Speechcraft.index()] = 75;
    g.start_dialogue(actor, None).unwrap();
    finish(g);
    assert!(g
        .visible_dialogue_choices()
        .any(|(_, c)| c.topic == g.data.edids["angrymazoga"]));
    let mut app = scene(state, actor);
    let w = app.world_mut();
    game(w, |g| {
        eprintln!(
            "controls {:?} actor {:?} combat {}",
            g.player.controls_disabled,
            g.awareness.state(actor),
            g.player_in_combat()
        );
        g.awareness.actors.entry(actor).or_default().state = fnv_game::awareness::State::Alert;
    });
    play(w, Some(70), 8, false).unwrap();
    game(w, |g| {
        assert!(effective_disposition(g, actor, FormId::PLAYER_REF) >= 70.);
        select(g, "angrymazoga");
        select(g, "angrymazoga01");
        assert_eq!(g.quest_state(q).stage(), 75);
    });
}

#[test]
fn t122_speaker_combat_and_incapacity() {
    for (base, title, patch) in [(7000, "Amiga", false), (8300, "Visiteur", true)] {
        let (mut app, actor) = fixture(base, title, patch);
        let w = app.world_mut();
        game(w, |g| g.extra.entry(actor).or_default().unconscious = true);
        assert!(play(w, Some(0), 1, false).is_err());
        game(w, |g| {
            g.extra.entry(actor).or_default().unconscious = false;
            assert!(g.start_combat(actor, FormId::PLAYER_REF));
        });
        assert!(play(w, Some(0), 1, false).is_err());
    }
}

#[test]
fn t122_speaker_residual_awareness_keeps_wheel_and_override() {
    use fnv_game::awareness::State as AwarenessState;
    for (id, title, patch) in [(5500, "Ami", false), (9100, "Visitante", true)] {
        let (mut app, actor) = fixture(id, title, patch);
        let w = app.world_mut();
        game(w, |g| {
            let other = FormId(id + 50);
            assert!(g.start_combat(other, FormId::PLAYER_REF));
            assert!(g.player_in_combat());
            g.awareness.actors.entry(actor).or_default().state = AwarenessState::Lost;
        });
        let before = game(w, |g| stats(g, actor));
        play(w, Some(56), 4, false).unwrap();
        game(w, |g| {
            let after = stats(g, actor);
            assert!(after.1 > before.1 && after.0 >= 56);
            assert_eq!(before.2, after.2);
            assert_eq!(
                g.visible_dialogue_choices()
                    .any(|(_, c)| c.topic == FormId(id + 6)),
                !patch
            );
        });
        w.insert_resource(nvf_play::control::ControlLocks::ALL);
        assert!(play(w, Some(0), 1, false).is_err());
    }
}
