//! Synthetic winning records that exercise the package, item and menu consumers.
use super::{
    cstr, glob_rec, refr_rec, scpt_rec, sub, tes4_grup, tes4_plugin, tes4_rec, SynthCompileEnv,
};
use fnv_sim::FormId;
use nvf_play::script::ScriptState;

const ACTOR: FormId = FormId(101);
const TARGET: FormId = FormId(102);
const PACKAGE: FormId = FormId(103);
const SPELL: FormId = FormId(104);
const DAMAGE: FormId = FormId(105);
const STARTS: FormId = FormId(106);
const HITS: FormId = FormId(107);
const BOOK: FormId = FormId(108);

fn fixture(listener: bool) -> ScriptState {
    let table = fnv_script::FunctionTable::builtin().unwrap();
    let env = SynthCompileEnv(vec![
        ("Starts".into(), STARTS.0, *b"GLOB"),
        ("Hits".into(), HITS.0, *b"GLOB"),
        ("BeforeSpell".into(), DAMAGE.0, *b"SPEL"),
        ("AfterSpell".into(), SPELL.0, *b"SPEL"),
        ("Player".into(), FormId::PLAYER_REF.0, *b"ACHR"),
    ]);
    let mut scripts = Vec::new();
    for (id, name, block) in [
        (
            110,
            "FirstSlot",
            "ScriptEffectStart\nset Starts to Starts + 1",
        ),
        (
            111,
            "LaterSlot",
            "ScriptEffectStart\nset Starts to Starts + 3",
        ),
        (112, "Listener", "OnMagicEffectHit\nset Hits to Hits + 1"),
        (
            113,
            "Learn",
            "OnEquip\nPlayer.RemoveSpell BeforeSpell\nPlayer.AddSpell AfterSpell",
        ),
    ] {
        scripts.extend(scpt_rec(
            id,
            name,
            &format!("scn {name}\nBegin {block}\nEnd\n"),
            &table,
            &env,
        ));
    }
    let mut mixed = sub(b"EDID", b"AfterSpell\0");
    let mut damage = sub(b"EDID", b"BeforeSpell\0");
    for (slot, script) in [None, Some(110u32), None, Some(111)]
        .into_iter()
        .enumerate()
    {
        let code = if script.is_some() { b"SEFF" } else { b"DGHE" };
        let mut efit = [0; 24];
        efit[..4].copy_from_slice(code);
        efit[4] = 5;
        efit[12] = 12;
        let item = [sub(b"EFID", code), sub(b"EFIT", &efit)].concat();
        mixed.extend(&item);
        if let Some(id) = script {
            let mut scit = [0; 16];
            scit[..4].copy_from_slice(&id.to_le_bytes());
            mixed.extend(sub(b"SCIT", &scit));
        } else if slot == 0 {
            damage.extend(item);
        }
    }
    let mut target = sub(b"EDID", b"Receiver\0");
    if listener {
        target.extend(sub(b"SCRI", &112u32.to_le_bytes()));
    }
    let mut ptdt = [0; 12];
    ptdt[4..8].copy_from_slice(&TARGET.0.to_le_bytes());
    ptdt[8] = 1;
    let placed = [
        refr_rec(b"ACHR", ACTOR.0, "SenderRef", 120, [0.; 3]),
        refr_rec(b"ACHR", TARGET.0, "ReceiverRef", 121, [12.; 3]),
        refr_rec(
            b"ACHR",
            FormId::PLAYER_REF.0,
            "Player",
            FormId::PLAYER_BASE.0,
            [20.; 3],
        ),
    ]
    .concat();
    let quests = [21, 35]
        .into_iter()
        .flat_map(|id| {
            tes4_rec(
                b"QUST",
                id,
                &[
                    sub(b"EDID", &cstr(&format!("Task{id}"))),
                    sub(b"FULL", &cstr(&format!("Label{id}"))),
                ]
                .concat(),
            )
        })
        .collect();
    let plugin = tes4_plugin(
        "Interactions.esm",
        &[
            (
                b"GLOB",
                [glob_rec(STARTS.0, "Starts"), glob_rec(HITS.0, "Hits")].concat(),
            ),
            (b"SCPT", scripts),
            (
                b"MGEF",
                [
                    tes4_rec(b"MGEF", 130, &sub(b"EDID", b"DGHE\0")),
                    tes4_rec(b"MGEF", 131, &sub(b"EDID", b"SEFF\0")),
                ]
                .concat(),
            ),
            (
                b"SPEL",
                [
                    tes4_rec(b"SPEL", SPELL.0, &mixed),
                    tes4_rec(b"SPEL", DAMAGE.0, &damage),
                ]
                .concat(),
            ),
            (
                b"BOOK",
                tes4_rec(
                    b"BOOK",
                    BOOK.0,
                    &[
                        sub(b"EDID", b"Manual\0"),
                        sub(b"SCRI", &113u32.to_le_bytes()),
                    ]
                    .concat(),
                ),
            ),
            (b"QUST", quests),
            (
                b"PACK",
                tes4_rec(
                    b"PACK",
                    PACKAGE.0,
                    &[
                        sub(b"EDID", b"Cast\0"),
                        sub(b"PKDT", &[4, 0, 0, 0, 11, 0, 0, 0]),
                        sub(b"PTDT", &ptdt),
                    ]
                    .concat(),
                ),
            ),
            (
                b"NPC_",
                [
                    tes4_rec(b"NPC_", 120, &sub(b"EDID", b"Sender\0")),
                    tes4_rec(b"NPC_", 121, &target),
                    tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Hero\0")),
                ]
                .concat(),
            ),
            (
                b"CELL",
                [
                    tes4_rec(b"CELL", 122, &sub(b"EDID", b"Studio\0")),
                    tes4_grup(
                        122u32.to_le_bytes(),
                        6,
                        &tes4_grup(122u32.to_le_bytes(), 8, &placed),
                    ),
                ]
                .concat(),
            ),
        ],
    );
    let mut state = ScriptState::over_plugins(&[plugin]);
    state
        .rt
        .as_mut()
        .unwrap()
        .game
        .player_entered(Some(FormId(122)));
    state
}

#[test]
fn cast_magic_applies_slots_independently_of_hit_observers() {
    for (spell, listener, expected) in
        [(SPELL, true, 4), (DAMAGE, false, 1), (FormId(999), true, 0)]
    {
        let mut state = fixture(listener);
        let g = &mut state.rt.as_mut().unwrap().game;
        let actor = g.extra.entry(ACTOR).or_default();
        actor.current_package = Some(PACKAGE);
        actor.spells.push(spell);
        crate::ai::finish_tes4_package(g, ACTOR, PACKAGE);
        assert_eq!(g.effects.len(), expected, "{spell:?}");
        assert_eq!(g.extra[&ACTOR].package_goal_met, expected != 0);
        assert!(g
            .effects
            .iter()
            .all(|e| e.source == spell && e.target == TARGET && e.caster == Some(ACTOR)));
        if spell == SPELL {
            assert_eq!(
                g.effects
                    .iter()
                    .filter(|e| e.script.is_some())
                    .map(|e| e.index)
                    .collect::<Vec<_>>(),
                [1, 3]
            );
            assert_eq!(g.world.global(STARTS).unwrap(), 4.);
            assert_eq!(g.world.global(HITS).unwrap(), 4.);
        }
    }
}

#[test]
fn equip_book_tracks_new_spell_and_equal_length_replacement() {
    for replace in [false, true] {
        let mut state = fixture(false);
        let g = &mut state.rt.as_mut().unwrap().game;
        if replace {
            g.extra
                .entry(FormId::PLAYER_REF)
                .or_default()
                .spells
                .push(DAMAGE);
        }
        let before = g.player_spell_set();
        g.equip_events(FormId::PLAYER_REF, BOOK, false);
        let after = g.player_spell_set();
        assert!(after.contains(&SPELL));
        assert_eq!(after.len(), before.len() + usize::from(!replace));
        assert!(g.oblivion_world.dlc.spell_tomes.used_tomes.remove(&BOOK));
        g.item_event(
            FormId::PLAYER_REF,
            BOOK,
            fnv_game::game::event::ON_EQUIP,
            None,
        );
        assert!(!g.oblivion_world.dlc.spell_tomes.used_tomes.contains(&BOOK));
    }
}

#[test]
fn forced_quest_replaces_stale_click_for_pins_and_highlight() {
    let mut state = fixture(false);
    let g = &mut state.rt.as_mut().unwrap().game;
    let mut ds = nvf_play::pipboy::data::DataState::default();
    for id in [21, 35] {
        let q = g.quests.entry(FormId(id)).or_default();
        q.running = true;
        q.stages_done.insert(1);
    }
    ds.set_active_quest(Some(21));
    g.ui.active_quest = Some(FormId(21));
    assert_eq!(ds.active_quest(Some(g)), Some(21));
    let before = g.ui.active_quest_count;
    g.run_query(
        "Begin Function { }\nForceActiveQuest Task35\nEnd\n",
        fnv_game::game::RunCtx::default(),
    )
    .unwrap();
    assert_eq!(g.ui.active_quest_count, before + 1);
    assert_eq!(g.ui.active_quest, Some(FormId(35)));
    assert_eq!(ds.active_quest(Some(g)), Some(35));
    let view = crate::oblivion_menu::journal_map::read_snapshot(
        Some(&state),
        None,
        None,
        None,
        None,
        Some(&ds),
        Some(FormId(21)),
    );
    assert_eq!(
        view.quests
            .iter()
            .filter(|q| q.is_active)
            .map(|q| q.id)
            .collect::<Vec<_>>(),
        [FormId(35)]
    );
}

#[test]
fn reflected_script_effects_reach_player_once_at_original_slots() {
    use crate::oblivion_magic::{
        cast_oblivion_spell, dispatch_or_queue_script_effect,
        tests::{make_runtime, make_spell},
        OblivionMagicActorEffects,
    };
    use fnv_game::oblivion_magic::{
        CastDelivery, EffectActorSnapshot, ResistProfile, MGEF_FLAG_HOSTILE,
    };
    let mut state = fixture(false);
    let (mut rt, mut ch) = make_runtime();
    let data = rt.data_mut().unwrap();
    let id = data.magic_effects_by_sig[b"SEFF"];
    data.magic_effects.get_mut(&id).unwrap().flags |= MGEF_FLAG_HOSTILE;
    let mut spell = make_spell(SPELL.0, *b"DGHE", CastDelivery::OnTouch, 5, 12, 0);
    let script = make_spell(SPELL.0, *b"SEFF", CastDelivery::OnTouch, 5, 12, 0);
    spell.effects.push(script.effects[0]);
    spell.effects.extend_from_within(..);
    let reflector = EffectActorSnapshot {
        form_id: TARGET,
        resists: ResistProfile {
            spell_reflect: 100.,
            ..Default::default()
        },
        ..Default::default()
    };
    let (_, events) = cast_oblivion_spell(
        &mut rt,
        &mut ch,
        &spell,
        fnv_combat::oblivion::AnimPerspective::FirstPerson,
        [0.; 3],
        [0., 1., 0.],
        1.,
        Some(&reflector),
        None,
        0.,
        1.,
    )
    .unwrap();
    let mut ae = OblivionMagicActorEffects::default();
    let mut slots = vec![];
    for ev in &events.impacts {
        if ev.outcome.script_effect_pending {
            assert_eq!((ev.caster, ev.target), (TARGET, FormId::PLAYER_REF));
            slots.push(ev.outcome.script_effect_index);
        }
        dispatch_or_queue_script_effect(
            &mut ae,
            Some(&mut state),
            ev.spell_id,
            ev.caster,
            ev.target,
            &ev.outcome,
        );
    }
    assert_eq!(slots, [Some(1), Some(3)]);
    let g = &state.rt.as_ref().unwrap().game;
    assert_eq!(g.world.global(STARTS).unwrap(), 4.);
    assert_eq!(
        g.effects
            .iter()
            .map(|e| (e.index, e.target, e.caster))
            .collect::<Vec<_>>(),
        [
            (1, FormId::PLAYER_REF, Some(TARGET)),
            (3, FormId::PLAYER_REF, Some(TARGET))
        ]
    );
    assert!(ae.pending_script_effects.is_empty());

    use crate::oblivion_magic::{
        apply_reflected_player_projectile, resolve_hostile_magic_hit, HostileHitResolution,
    };
    for e in &mut spell.effects {
        e.delivery = CastDelivery::OnTarget;
    }
    let mut state = fixture(false);
    cast_oblivion_spell(
        &mut rt,
        &mut ch,
        &spell,
        fnv_combat::oblivion::AnimPerspective::FirstPerson,
        [0.; 3],
        [0., 1., 0.],
        1.,
        None,
        None,
        0.,
        1.,
    )
    .unwrap();
    for proj in std::mem::take(&mut rt.projectiles) {
        let HostileHitResolution::Reflected {
            outcome,
            caster_absorbed: false,
            ..
        } = resolve_hostile_magic_hit(
            proj.effect_index,
            &proj.effect,
            rt.data.as_ref().unwrap(),
            &rt.actor,
            &reflector,
            proj.effectiveness,
            proj.magicka_cost,
            false,
            0.,
            1.,
        )
        else {
            panic!("expected reflection")
        };
        apply_reflected_player_projectile(
            &mut rt,
            &mut ae,
            Some(&mut state),
            &proj,
            TARGET,
            &outcome,
        );
        // A separate unloaded runtime defers the same impact without guessing a slot.
        apply_reflected_player_projectile(&mut rt, &mut ae, None, &proj, TARGET, &outcome);
    }
    let g = &state.rt.as_ref().unwrap().game;
    assert_eq!(g.world.global(STARTS).unwrap(), 4.);
    assert_eq!(
        g.effects.iter().map(|e| e.index).collect::<Vec<_>>(),
        [1, 3]
    );
    assert_eq!(
        ae.pending_script_effects,
        [
            (SPELL, 1, Some(TARGET), FormId::PLAYER_REF),
            (SPELL, 3, Some(TARGET), FormId::PLAYER_REF)
        ]
    );
}

#[test]
fn hidden_rumor_is_unreachable_by_digit_or_enter() {
    use bevy::prelude::{ButtonInput, KeyCode};
    use fnv_game::dialogue::{Choice, Conversation};
    use nvf_play::dialogue::choice_from_input;
    let mut records = vec![];
    let mut choices = vec![];
    for (id, label, flags) in [(301u32, "A", 0x40), (302, "B", 0), (303, "C", 0)] {
        let info = id + 10;
        records.extend(tes4_rec(b"DIAL", id, &sub(b"FULL", &cstr(label))));
        records.extend(tes4_grup(
            id.to_le_bytes(),
            7,
            &tes4_rec(b"INFO", info, &sub(b"DATA", &[0, 0, flags])),
        ));
        choices.push(Choice {
            topic: FormId(id),
            info: FormId(info),
            chars: 1,
            prompt: false,
            goodbye: false,
            darkened: false,
            challenge: None,
            dumb: false,
        });
    }
    let mut state = ScriptState::over_plugins(&[tes4_plugin("Topics.esm", &[(b"DIAL", records)])]);
    let game = &mut state.rt.as_mut().unwrap().game;
    game.dialogue = Some(Conversation {
        actor: ACTOR,
        through: None,
        line: None,
        choices,
        topic_list: true,
        lines: 1,
        then: None,
        ending: false,
    });
    let mut keys = ButtonInput::default();
    keys.press(KeyCode::Digit1);
    let all = game
        .visible_dialogue_choices()
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    assert_eq!(
        choice_from_input(&keys, &all, 1, false, None, false),
        Some((0, "number key"))
    );
    game.oblivion_scripts.no_rumors_actors.insert(ACTOR);
    let rows = game
        .visible_dialogue_choices()
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    assert_eq!(rows, [1, 2]);
    let (source, _) = choice_from_input(&keys, &rows, 1, false, None, false).unwrap();
    assert_eq!(source, 1);
    assert_eq!(game.choose(source).unwrap(), FormId(312));
    keys.reset_all();
    assert_eq!(
        choice_from_input(&keys, &rows, 0, true, None, false),
        Some((1, "Enter"))
    );
    assert_eq!(choice_from_input(&keys, &rows, 2, true, None, false), None);
    assert_eq!(choice_from_input(&keys, &[], 0, true, None, false), None);
}

#[test]
fn t14_attack_follows_unloaded_actors_without_admitting_invalid_targets() {
    use crate::pilot::{attack_admitted, retry_melee_approach};
    let mut state = fixture(false);
    let g = &mut state.rt.as_mut().unwrap().game;
    assert!(attack_admitted(g, ACTOR, true));
    assert!(!attack_admitted(g, FormId::PLAYER_REF, false));
    assert!(!attack_admitted(g, BOOK, false));
    assert!(!attack_admitted(g, FormId(8999), false));
    g.world.set_enabled(TARGET, false).unwrap();
    assert!(!g.present(TARGET));
    assert!(attack_admitted(g, TARGET, false));
    assert!(!attack_admitted(g, TARGET, true));
    g.extra.entry(TARGET).or_default().dead = true;
    assert!(!attack_admitted(g, TARGET, false));
    let mut radius = 200.;
    for _ in 0..40 {
        radius = retry_melee_approach(radius, 96.);
        assert!((32.0..96.0).contains(&radius));
    }
}

#[test]
fn t14_barter_op_clicks_only_the_current_enabled_service_once() {
    use crate::oblivion_menu::{
        live_submenus::{self, OpenOblivionSubmenu},
        submenus::{OblivionDialogServiceButton, OblivionServiceKind},
    };
    use crate::pilot::{drive_menu, MenuProgress};
    use bevy::ecs::system::RunSystemOnce;
    use bevy::prelude::*;
    let mut state = fixture(false);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.dialogue = Some(fnv_game::dialogue::Conversation {
        actor: TARGET,
        through: None,
        line: None,
        choices: vec![],
        topic_list: true,
        lines: 1,
        then: None,
        ending: false,
    });
    let mut app = App::new();
    live_submenus::install(&mut app);
    app.insert_resource(state)
        .init_resource::<UiScale>()
        .init_resource::<crate::oblivion_menu::OblivionMenuCache>()
        .add_message::<nvf_play::ui_sounds::PlayOblivionUiSfx>()
        .init_resource::<nvf_play::dialogue_menu::DialogueMenu>();
    let w = app.world_mut();
    let op = serde_json::from_str(r#"{"op":"buy_item","index":0}"#).unwrap();
    let mut progress = MenuProgress::default();
    assert!(matches!(drive_menu(w, &op, &mut progress), Some(Err(_))));
    w.resource_mut::<ScriptState>()
        .rt
        .as_mut()
        .unwrap()
        .game
        .other
        .lutana
        .services
        .insert(FormId(121), fnv_game::services::BOOKS);
    let camera = w
        .spawn(bevy::camera::RenderTarget::None {
            size: UVec2::splat(64),
        })
        .id();
    let buttons = [(ACTOR, true), (TARGET, false), (TARGET, true)].map(|(actor, enabled)| {
        w.spawn((
            Node::default(),
            OblivionDialogServiceButton {
                actor,
                enabled,
                kind: OblivionServiceKind::Barter,
            },
            UiTargetCamera(camera),
            InheritedVisibility::VISIBLE,
        ))
        .id()
    });
    w.run_system_once(bevy::ui::update::propagate_ui_target_cameras)
        .unwrap();
    for id in buttons {
        let camera = w
            .get::<bevy::app::Propagate<ComputedUiTargetCamera>>(id)
            .unwrap()
            .0;
        w.entity_mut(id).insert(camera);
        w.get_mut::<ComputedNode>(id).unwrap().size = Vec2::splat(30.);
    }
    for _ in 0..3 {
        assert!(drive_menu(w, &op, &mut progress).is_none());
    }
    let messages = w.resource::<Messages<OpenOblivionSubmenu>>();
    let mut cursor = messages.get_cursor();
    let mut sent = cursor.read(messages);
    assert!(matches!(
        sent.next(),
        Some(OpenOblivionSubmenu::Barter { actor: TARGET, .. })
    ));
    assert!(sent.next().is_none());
}

#[test]
fn t14_chatter_profiles_use_placement_and_base_not_display_text() {
    use crate::ai::{sync_loaded_actor_profile, OblivionNpcAiState};
    for (start, label) in [(700u32, "Vendor"), (1700, "Marchand")] {
        for (sig, kind, creature) in [
            (b"ACRE", b"CREA", true),
            (b"ACRE", b"LVLC", true),
            (b"ACHR", b"CREA", true),
            (b"ACHR", b"LVLC", true),
            (b"ACHR", b"NPC_", false),
        ] {
            let base = tes4_rec(
                kind,
                start,
                &[sub(b"EDID", b"Synthetic\0"), sub(b"FULL", &cstr(label))].concat(),
            );
            let id = FormId(start + 1);
            let placed = refr_rec(sig, id.0, "ActorRef", start, [0.; 3]);
            let cell = start + 2;
            let cell_group = [
                tes4_rec(b"CELL", cell, &sub(b"EDID", b"Room\0")),
                tes4_grup(
                    cell.to_le_bytes(),
                    6,
                    &tes4_grup(cell.to_le_bytes(), 8, &placed),
                ),
            ]
            .concat();
            let state = ScriptState::over_plugins(&[tes4_plugin(
                "Kinds.esm",
                &[(kind, base), (b"CELL", cell_group)],
            )]);
            let g = &state.rt.as_ref().unwrap().game;
            let mut npc = OblivionNpcAiState {
                form_id: id,
                cell_id: cell,
                ..Default::default()
            };
            sync_loaded_actor_profile(g, &mut npc, FormId(start), false);
            assert_eq!(npc.is_creature, creature, "{sig:?} {kind:?}");
        }
    }
}

#[test]
fn t14_save_game_round_trips_through_player_writer() {
    use crate::pilot::{drive_menu, MenuProgress};
    use bevy::prelude::*;
    use nvf_play::{
        save::{SaveConfig, SavePlugin},
        sim::SimState,
        PlayData, PlayState, PlayWorld,
    };
    let plugins = Box::leak(Box::new([tes4_plugin(
        "Checkpoint.esm",
        &[(
            b"NPC_",
            tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Traveler\0")),
        )],
    )]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let dir = std::env::temp_dir().join(format!(
        "checkpoint-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .insert_resource(State::new(PlayState::Playing))
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<nvf_play::bindings::Bindings>()
        .init_resource::<nvf_play::loading::Loading>()
        .insert_resource(PlayWorld(PlayData {
            lo,
            schema,
            index,
            world: 0,
            interior: None,
            eye: [0.; 3],
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        }))
        .insert_resource(SimState::new_with_mod_roots(lo, schema, index, &[]))
        .insert_resource(ScriptState::over_plugins(plugins))
        .insert_resource(SaveConfig::with_dir(Some(dir.clone())))
        .add_plugins(SavePlugin);
    let op = serde_json::from_str(r#"{"op":"save_game","name":"Pilot test"}"#).unwrap();
    let mut progress = MenuProgress::default();
    let mut result = drive_menu(app.world_mut(), &op, &mut progress);
    let start = std::time::Instant::now();
    while result.is_none() && start.elapsed().as_secs() < 20 {
        app.update();
        result = drive_menu(app.world_mut(), &op, &mut progress);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(result, Some(Ok(())));
    let path = dir.join("Pilot test.nvfsave");
    let (header, _, body) = fnv_save::read_body::<nvf_play::save::SaveBody>(&path).unwrap();
    assert_eq!(header.kind, fnv_save::SaveKind::Manual);
    assert_eq!(header.game_kind, fnv_save::SaveGameKind::Oblivion);
    assert_eq!(body.game.time, header.play_seconds);
    drop(app);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn t14_winning_reference_changes_chatter_eligibility() {
    use crate::ai::{select_npc_chatter_pairs, sync_loaded_actor_profile, OblivionNpcAiState};
    use std::collections::BTreeMap;
    let cell = |base, label| {
        let refs = refr_rec(b"ACHR", 801, label, base, [0.; 3]);
        [
            tes4_rec(b"CELL", 802, &sub(b"EDID", b"Zone\0")),
            tes4_grup(
                802u32.to_le_bytes(),
                6,
                &tes4_grup(802u32.to_le_bytes(), 8, &refs),
            ),
        ]
        .concat()
    };
    let master = tes4_plugin(
        "Profiles.esm",
        &[
            (b"NPC_", tes4_rec(b"NPC_", 803, &sub(b"EDID", b"First\0"))),
            (b"CREA", tes4_rec(b"CREA", 804, &sub(b"EDID", b"Other\0"))),
            (b"CELL", cell(803, "FirstActor")),
        ],
    );
    let mut plugins = vec![master];
    for overridden in [false, true] {
        if overridden {
            let mut header = super::tes4_header()[20..].to_vec();
            header.extend(sub(b"MAST", b"Profiles.esm\0"));
            header.extend(sub(b"DATA", &0u64.to_le_bytes()));
            let bytes = [
                tes4_rec(b"TES4", 0, &header),
                tes4_grup(*b"CELL", 0, &cell(804, "AutreActeur")),
            ]
            .concat();
            plugins.push(fnv_esm::Plugin::parse(&bytes, "Change.esp".into()).unwrap());
        }
        let state = ScriptState::over_plugins(&plugins);
        let game = &state.rt.as_ref().unwrap().game;
        let actor = FormId(801);
        let base = game.world.placed.get(actor).unwrap().base;
        assert_eq!(base, FormId(if overridden { 804 } else { 803 }));
        let mut actors = BTreeMap::new();
        for id in [actor, FormId(805)] {
            actors.insert(
                id,
                OblivionNpcAiState {
                    form_id: id,
                    cell_id: 802,
                    ..Default::default()
                },
            );
        }
        sync_loaded_actor_profile(game, actors.get_mut(&actor).unwrap(), base, false);
        assert_eq!(
            select_npc_chatter_pairs(&mut actors, 0.1).is_empty(),
            overridden
        );
    }
}

#[test]
fn t18_scroll_uses_winning_book_and_runs_script_once_per_owned_copy() {
    for (id, name, override_scroll) in [
        (810u32, "Leaf", None),
        (2049, "Feuillet", Some(true)),
        (2050, "Blatt", Some(false)),
    ] {
        let book = FormId(id);
        let table = fnv_script::FunctionTable::builtin().unwrap();
        let env = SynthCompileEnv(vec![("Starts".into(), STARTS.0, *b"GLOB")]);
        let mut efit = [0; 24];
        efit[..4].copy_from_slice(b"SEFF");
        let mut scit = [0; 16];
        scit[..4].copy_from_slice(&110u32.to_le_bytes());
        let placed = refr_rec(
            b"ACHR",
            FormId::PLAYER_REF.0,
            "Player",
            FormId::PLAYER_BASE.0,
            [0.; 3],
        );
        let make_book = |scroll: bool| {
            let mut flags = [0; 10];
            flags[0] = u8::from(scroll);
            tes4_rec(
                b"BOOK",
                id,
                &[
                    sub(b"EDID", &cstr(name)),
                    sub(b"FULL", &cstr(name)),
                    sub(b"DATA", &flags),
                    sub(b"ENAM", &(id + 1).to_le_bytes()),
                ]
                .concat(),
            )
        };
        let base = tes4_plugin(
            "Leaf.esm",
            &[
                (b"GLOB", glob_rec(STARTS.0, "Starts")),
                (
                    b"SCPT",
                    scpt_rec(
                        110,
                        "CountCast",
                        "scn CountCast\nBegin ScriptEffectStart\nset Starts to Starts + 1\nEnd\n",
                        &table,
                        &env,
                    ),
                ),
                (
                    b"MGEF",
                    tes4_rec(
                        b"MGEF",
                        131,
                        &[sub(b"EDID", b"SEFF\0"), sub(b"DATA", &[0; 64])].concat(),
                    ),
                ),
                (
                    b"ENCH",
                    tes4_rec(
                        b"ENCH",
                        id + 1,
                        &[
                            sub(b"EDID", b"Glyph\0"),
                            sub(b"ENIT", &[0; 16]),
                            sub(b"EFID", b"SEFF"),
                            sub(b"EFIT", &efit),
                            sub(b"SCIT", &scit),
                        ]
                        .concat(),
                    ),
                ),
                (b"BOOK", make_book(override_scroll != Some(true))),
                (
                    b"NPC_",
                    tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Hero\0")),
                ),
                (
                    b"CELL",
                    [
                        tes4_rec(b"CELL", 122, &sub(b"EDID", b"Studio\0")),
                        tes4_grup(
                            122u32.to_le_bytes(),
                            6,
                            &tes4_grup(122u32.to_le_bytes(), 8, &placed),
                        ),
                    ]
                    .concat(),
                ),
            ],
        );
        let mut plugins = vec![base];
        if let Some(scroll) = override_scroll {
            let mut bytes = tes4_rec(
                b"TES4",
                0,
                &[
                    sub(b"HEDR", &[0; 12]),
                    sub(b"MAST", b"Leaf.esm\0"),
                    sub(b"DATA", &[0; 8]),
                ]
                .concat(),
            );
            bytes.extend(tes4_grup(*b"BOOK", 0, &make_book(scroll)));
            plugins.push(fnv_esm::Plugin::parse(&bytes, "Revision.esp".into()).unwrap());
        }
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let mut runtime = crate::oblivion_magic::OblivionMagicRuntime::default();
        runtime.ensure_loaded(&lo);
        let mut state = ScriptState::over_plugins(&plugins);
        let g = &mut state.rt.as_mut().unwrap().game;
        g.player_entered(Some(FormId(122)));
        let player = FormId::PLAYER_REF;
        use crate::scroll::cast_inventory_scroll;
        assert!(cast_inventory_scroll(g, &mut runtime, book).is_err());
        g.world.add_item(player, book, 2).unwrap();
        g.player.oblivion.get_or_insert_default().health = 0.0;
        assert!(cast_inventory_scroll(g, &mut runtime, book).is_err());
        g.player.oblivion.as_mut().unwrap().health = 50.0;
        runtime.state.paralyzed = true;
        assert!(cast_inventory_scroll(g, &mut runtime, book).is_err());
        runtime.state.paralyzed = false;
        for i in 1..=2 {
            let result = cast_inventory_scroll(g, &mut runtime, book);
            let expected = if override_scroll == Some(false) { 0 } else { i };
            assert_eq!(result.is_ok(), expected != 0, "{name}: {result:?}");
            assert_eq!(g.world.global(STARTS).unwrap(), expected as f32);
            assert_eq!(g.world.item_count(player, book).unwrap(), 2 - expected);
        }
        assert!(cast_inventory_scroll(g, &mut runtime, FormId(id + 2)).is_err());
    }
}
