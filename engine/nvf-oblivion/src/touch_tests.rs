use crate::oblivion_magic::{
    hydrate_oblivion_magic_actor_effects, snapshot_oblivion_magic_state_with_actors,
    sync_charm_disposition,
};
use crate::{
    oblivion_magic::{OblivionMagicActorEffects, OblivionMagicRuntime},
    scroll::{cast_inventory_scroll, cast_touch_scroll},
};
use bevy::prelude::*;
use fnv_game::{oblivion_magic::CastDelivery, Game};
use fnv_sim::FormId;
use nvf_play::{
    combat::{ActorHit, CombatStats, HitFeedback},
    script::{with_world, ScriptState},
    sim::SimState,
};
fn scene(mut state: ScriptState, runtime: OblivionMagicRuntime) -> World {
    let g = &mut state.rt.as_mut().unwrap().game;
    let forms = g.world.forms;
    let refs = g.world.placed;
    let world = std::mem::replace(
        &mut g.world,
        fnv_sim::World::new(forms, refs, Default::default()),
    );
    let mut w = World::new();
    w.insert_resource(SimState { forms, refs, world });
    w.insert_resource(state);
    w.insert_resource(runtime);
    w.init_resource::<OblivionMagicActorEffects>();
    w.init_resource::<CombatStats>();
    w.init_resource::<HitFeedback>();
    w.init_resource::<Messages<ActorHit>>();
    w
}
fn game<R>(w: &mut World, f: impl FnOnce(&mut Game<'static>) -> R) -> R {
    w.resource_scope(|w, mut script: Mut<ScriptState>| {
        with_world(
            script.rt.as_mut().unwrap(),
            &mut w.resource_mut::<SimState>(),
            |rt| f(&mut rt.game),
        )
    })
}
fn disposition(w: &mut World, actor: FormId) -> f64 {
    game(w, |g| {
        fnv_game::runner::call_value(g, &format!("0x{:08X}.GetDisposition player", actor.0))
            .unwrap()
    })
}
fn advance(w: &mut World, dt: f32) {
    w.resource_scope(|w, mut ae: Mut<OblivionMagicActorEffects>| {
        ae.tick(dt);
        game(w, |g| sync_charm_disposition(&ae, g))
    });
}

#[test]
fn t32_installed_charm() {
    installed_charm(false);
}

#[test]
fn t35_installed_projectile_charm() {
    installed_charm(true);
}

fn installed_charm(projectile: bool) {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let mut state = nvf_play::script::ScriptState::over_plugins(&plugins);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.new_game();
    let data = g.data;
    let mut runtime = crate::oblivion_magic::OblivionMagicRuntime::default();
    runtime.ensure_loaded(&lo);
    let actor = g.world.placed.by_edid("VaronVamoriRef").unwrap();
    let q = data.edids["mg03illusion"];
    let book = data.edids["mg03beguilescroll"];
    let source = data.book_enchantments[&book];
    let player = FormId::PLAYER_REF;

    g.extra
        .entry(player)
        .or_default()
        .factions
        .insert(data.edids["magesguild"], 0);
    g.start_quest(q);
    let giver = g.world.placed.by_edid("KudEiRef").unwrap();
    let visit = |g: &mut fnv_game::Game<'_>, who| {
        let cell = g.cell_of(who).unwrap();
        let pos = g.world.get(who).unwrap().pos;
        let pc = g.world.get(player).unwrap();
        pc.cell = Some(cell);
        pc.pos = pos;
        pc.pos[0] += 40.;
        g.set_loaded([cell].into_iter().collect());
    };
    fn finish(g: &mut Game<'_>) {
        while g.menu == Some(fnv_game::game::menus::MESSAGE) || g.skip_response() {
            if g.menu == Some(fnv_game::game::menus::MESSAGE) {
                g.press_button(0).unwrap();
            }
        }
    }
    fn choose(g: &mut Game<'_>, topic: &str) -> FormId {
        finish(g);
        let tid = g.data.edids[topic];
        let index = g
            .visible_dialogue_choices()
            .find(|(_, c)| c.topic == tid)
            .expect("topic offered")
            .0;
        let reply = g.choose(index).unwrap();
        finish(g);
        reply
    }
    visit(g, giver);
    g.start_dialogue(giver, None).unwrap();
    for name in ["mg03choice1a", "varonvamoritopic", "magesstaff"] {
        choose(g, name);
    }
    g.end_dialogue();
    assert_eq!(g.quest_state(q).stage(), 10);
    // Reproduce the live guild visit, not the actor's original home placement.
    let room = g.cell_of(giver);
    g.world.get(actor).unwrap().cell = room;
    visit(g, actor);
    g.start_dialogue(actor, None).unwrap();
    let low = choose(g, "ardalinetopic");
    assert_eq!(g.quest_state(q).stage(), 10);
    g.end_dialogue();
    g.player.oblivion.get_or_insert_default().health = 50.;
    let touch = data.edids["scrollstandardcharmtouch2apprentice"];
    let count = g.world.item_count(player, book).unwrap();
    assert!(count > 0);
    assert_eq!(
        runtime.data.as_ref().unwrap().enchantments[&source].effects[0].delivery,
        CastDelivery::OnTarget
    );
    if !projectile {
        g.world.add_item(player, touch, 1).unwrap();
    }
    let mut w = scene(state, runtime);
    let base = disposition(&mut w, actor);
    assert!(base < 65.);
    assert!(cast_touch_scroll(&mut w, book, actor).is_err());
    assert_eq!(
        game(&mut w, |g| g.world.item_count(player, book).unwrap()),
        count
    );
    if projectile {
        aim_scene(&mut w, actor);
        let before = magicka(&mut w);
        assert!(crate::scroll::start_targeted_scroll(&mut w, book, actor).unwrap());
        assert_eq!(
            game(&mut w, |g| g.world.item_count(player, book).unwrap()),
            count - 1
        );
        assert_eq!(disposition(&mut w, actor), base);
        fly(&mut w).unwrap();
        assert_eq!(magicka(&mut w), before);
        assert_eq!(disposition(&mut w, actor), base + 30.);
    } else {
        cast_touch_scroll(&mut w, touch, actor).unwrap();
        assert_eq!(disposition(&mut w, actor), base + 24.);
    }
    game(&mut w, |g| {
        g.start_dialogue(actor, None).unwrap();
        assert_ne!(choose(g, "ardalinetopic"), low);
        choose(g, "magesstaff");
        assert_eq!(g.quest_state(q).stage(), 20);
        g.end_dialogue();
    });
    advance(&mut w, if projectile { 20. } else { 30. });
    assert_eq!(disposition(&mut w, actor), base);
}

fn fixture(id: u32, label: &str, patch: Option<(u8, u8)>) -> (World, FormId, FormId) {
    use super::{cstr, refr_rec, sub, tes4_grup, tes4_plugin, tes4_rec};
    let ench = |magnitude: u8, delivery: u8| {
        let mut effect = [0u8; 24];
        effect[..4].copy_from_slice(b"CHRM");
        effect[4] = magnitude;
        effect[12] = 8;
        effect[16] = delivery;
        tes4_rec(
            b"ENCH",
            id + 1,
            &[
                sub(b"EDID", b"Welcome\0"),
                sub(b"ENIT", &[0; 16]),
                sub(b"EFID", b"CHRM"),
                sub(b"EFIT", &effect),
            ]
            .concat(),
        )
    };
    let mut flags = [0; 10];
    flags[0] = 1;
    let cell = FormId(id + 2);
    let actor = FormId(id + 3);
    let book = FormId(id);
    let mut test = [0; 24];
    test[0] = 0x60;
    test[4..8].copy_from_slice(&65f32.to_le_bytes());
    test[8] = 76;
    test[12..16].copy_from_slice(&FormId::PLAYER_REF.0.to_le_bytes());
    let mut plugins = vec![tes4_plugin(
        "Visit.esm",
        &[
            (
                b"DIAL",
                [
                    tes4_rec(
                        b"DIAL",
                        id + 6,
                        &[sub(b"FULL", &cstr(label)), sub(b"DATA", &[0])].concat(),
                    ),
                    tes4_grup(
                        (id + 6).to_le_bytes(),
                        7,
                        &tes4_rec(
                            b"INFO",
                            id + 7,
                            &[sub(b"DATA", &[0; 3]), sub(b"CTDA", &test)].concat(),
                        ),
                    ),
                ]
                .concat(),
            ),
            (
                b"MGEF",
                tes4_rec(
                    b"MGEF",
                    id + 4,
                    &[sub(b"EDID", b"CHRM\0"), sub(b"DATA", &[0; 64])].concat(),
                ),
            ),
            (b"ENCH", ench(30, 1)),
            (
                b"BOOK",
                tes4_rec(
                    b"BOOK",
                    id,
                    &[
                        sub(b"EDID", b"Leaf\0"),
                        sub(b"FULL", &cstr(label)),
                        sub(b"DATA", &flags),
                        sub(b"ENAM", &(id + 1).to_le_bytes()),
                    ]
                    .concat(),
                ),
            ),
            (
                b"NPC_",
                [
                    tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Hero\0")),
                    tes4_rec(b"NPC_", id + 5, &sub(b"EDID", b"Host\0")),
                ]
                .concat(),
            ),
            (
                b"CELL",
                [
                    tes4_rec(b"CELL", cell.0, &sub(b"EDID", b"Hall\0")),
                    tes4_grup(
                        cell.0.to_le_bytes(),
                        6,
                        &tes4_grup(
                            cell.0.to_le_bytes(),
                            8,
                            &[
                                refr_rec(b"ACHR", actor.0, "HostRef", id + 5, [800., 0., 0.]),
                                refr_rec(
                                    b"ACHR",
                                    FormId::PLAYER_REF.0,
                                    "Player",
                                    FormId::PLAYER_BASE.0,
                                    [0.; 3],
                                ),
                            ]
                            .concat(),
                        ),
                    ),
                ]
                .concat(),
            ),
        ],
    )];
    if let Some((mag, delivery)) = patch {
        let mut bytes = tes4_rec(
            b"TES4",
            0,
            &[
                sub(b"HEDR", &[0; 12]),
                sub(b"MAST", b"Visit.esm\0"),
                sub(b"DATA", &[0; 8]),
            ]
            .concat(),
        );
        bytes.extend(tes4_grup(*b"ENCH", 0, &ench(mag, delivery)));
        plugins.push(fnv_esm::Plugin::parse(&bytes, "Revision.esp".into()).unwrap());
    }
    let mut state = ScriptState::over_plugins(&plugins);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.player.oblivion.get_or_insert_default().health = 50.;
    g.player_entered(Some(cell));
    g.world.get(actor).unwrap().pos = [80., 0., 0.];
    g.world.add_item(FormId::PLAYER_REF, book, 2).unwrap();
    g.extra
        .entry(actor)
        .or_default()
        .dispositions
        .insert(FormId::PLAYER_REF, 50.);
    let mut runtime = OblivionMagicRuntime::default();
    runtime.ensure_loaded(&fnv_esm::LoadOrder::new(&plugins).unwrap());
    (scene(state, runtime), book, actor)
}

fn count(w: &mut World, book: FormId) -> i32 {
    w.resource_mut::<SimState>()
        .world
        .item_count(FormId::PLAYER_REF, book)
        .unwrap()
}
#[test]
fn t32_touch_validates_live_pose_and_winning_delivery_before_payment() {
    for (id, label, patch) in [
        (800, "Leaf", None),
        (2100, "Feuille", Some((5, 1))),
        (3500, "Blatt", Some((30, 2))),
        (3700, "Carta", Some((30, 0))),
    ] {
        let (mut w, book, actor) = fixture(id, label, patch);
        let cell = FormId(id + 2);
        let eligible = |w: &mut World| {
            game(w, |g| {
                let gate = &g.data.infos[&FormId(id + 7)].conditions;
                assert_eq!(gate.len(), 1);
                g.conditions_pass(gate, Some(actor), Some(FormId::PLAYER_REF), "INFO")
            })
        };
        assert!(!eligible(&mut w));
        let reject = |w: &mut World, who: FormId| {
            assert!(cast_touch_scroll(w, book, who).is_err());
            assert_eq!(count(w, book), 2);
        };
        reject(&mut w, FormId(9999));
        reject(&mut w, FormId::PLAYER_REF);
        game(&mut w, |g| g.world.get(actor).unwrap().pos = [0., 0., 129.]);
        reject(&mut w, actor);
        game(&mut w, |g| {
            let a = g.world.get(actor).unwrap();
            a.pos = [128., 0., 0.];
            a.cell = Some(FormId(id + 50));
        });
        reject(&mut w, actor);
        game(&mut w, |g| {
            g.world.get(actor).unwrap().cell = Some(cell);
            g.loaded_cells.clear();
        });
        reject(&mut w, actor);
        game(&mut w, |g| {
            g.loaded_cells.insert(cell);
            g.extra.entry(actor).or_default().dead = true;
        });
        reject(&mut w, actor);
        game(&mut w, |g| g.extra.entry(actor).or_default().dead = false);
        if patch.is_some_and(|(_, delivery)| delivery == 0) {
            reject(&mut w, actor);
            continue;
        }
        w.resource_scope(|w, mut runtime: Mut<OblivionMagicRuntime>| {
            assert!(game(w, |g| cast_inventory_scroll(g, &mut runtime, book)).is_err());
        });
        assert_eq!(count(&mut w, book), 2);
        if patch.is_some_and(|(_, delivery)| delivery == 2) {
            reject(&mut w, actor);
            continue;
        }
        cast_touch_scroll(&mut w, book, actor).unwrap();
        assert_eq!(count(&mut w, book), 1);
        assert_eq!(eligible(&mut w), patch.is_none());
        let expected = if patch.is_some() { 55. } else { 80. };
        for _ in 0..4 {
            advance(&mut w, 1.);
            assert_eq!(disposition(&mut w, actor), expected);
        }
        let snap = snapshot_oblivion_magic_state_with_actors(w.resource(), Some(w.resource()));
        let mut ae = OblivionMagicActorEffects::default();
        hydrate_oblivion_magic_actor_effects(&mut ae, &snap);
        game(&mut w, |g| {
            let restored_world =
                fnv_sim::World::restore(g.world.forms, g.world.placed, &g.world.snapshot())
                    .unwrap();
            let mut cold =
                Game::restore(g.data, restored_world, Default::default(), &g.snapshot()).unwrap();
            let read = |g: &Game<'_>| {
                fnv_game::oblivion_scripts::effective_disposition(g, actor, FormId::PLAYER_REF)
            };
            assert_eq!(read(&cold), 50.);
            sync_charm_disposition(&ae, &mut cold);
            assert_eq!(read(&cold), expected);
            assert_eq!(
                g.events
                    .iter()
                    .filter(|e| matches!(e.kind,
                fnv_game::trace::EventKind::ItemRemoved { item, count: 1, .. } if item == book))
                    .count(),
                1
            );
        });
        w.insert_resource(ae);
        advance(&mut w, 3.);
        assert_eq!(disposition(&mut w, actor), expected);
        advance(&mut w, 1.);
        assert!(!eligible(&mut w));
        assert_eq!(disposition(&mut w, actor), 50.);
        cast_touch_scroll(&mut w, book, actor).unwrap();
        assert_eq!(count(&mut w, book), 0);
        assert!(cast_touch_scroll(&mut w, book, actor).is_err());
    }
}
#[test]
fn t32_spell_slot_replaces_and_dispels_charm_without_touching_base() {
    use fnv_game::oblivion_magic::{EffectExecOutcome, MagicAiEvent};
    fn apply(
        In((target, caster, outcome)): In<(FormId, FormId, EffectExecOutcome)>,
        mut state: ResMut<ScriptState>,
        mut effects: ResMut<OblivionMagicActorEffects>,
        mut hits: MessageWriter<ActorHit>,
    ) {
        crate::oblivion_magic::apply_magic_outcome_to_target_with_gmst(
            target,
            caster,
            FormId(200),
            [0.; 3],
            &outcome,
            1.,
            &mut effects,
            Some(&mut state),
            None,
            None,
            None,
            None,
            &mut hits,
        );
    }
    let (mut w, book, actor) = fixture(950, "Page", None);
    let player = FormId::PLAYER_REF;
    cast_touch_scroll(&mut w, book, actor).unwrap();
    assert_eq!(disposition(&mut w, actor), 80.);
    let charm = |bonus| EffectExecOutcome {
        duration_secs: 4.,
        ai_event: Some(MagicAiEvent::Charm {
            disposition_bonus: bonus,
            duration_secs: 4.,
        }),
        ..default()
    };
    w.run_system_cached_with(apply, (actor, player, charm(12.)))
        .unwrap();
    assert_eq!(disposition(&mut w, actor), 62.);
    w.run_system_cached_with(
        apply,
        (
            actor,
            player,
            EffectExecOutcome {
                dispel_power: Some(100.),
                ..default()
            },
        ),
    )
    .unwrap();
    assert_eq!(disposition(&mut w, actor), 50.);
    advance(&mut w, 0.5);
    assert_eq!(disposition(&mut w, actor), 50.);
    w.run_system_cached_with(apply, (actor, FormId(700), charm(70.)))
        .unwrap();
    assert_eq!(disposition(&mut w, actor), 50.);
    game(&mut w, |g| {
        assert_eq!(g.extra[&actor].dispositions[&player], 50.)
    });
}

fn aim_scene(w: &mut World, actor: FormId) {
    use crate::oblivion_magic::*;
    use nvf_play::{phys::PhysState, player::Player};
    let (feet, at) = game(w, |g| {
        (
            g.world.get(FormId::PLAYER_REF).unwrap().pos,
            g.world.get(actor).unwrap().pos,
        )
    });
    w.insert_resource(Player {
        feet,
        heading: 0.,
        pitch: 0.,
        eye_height: 96.,
        body_eye: None,
        body_view: None,
        placed: None,
    });
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.world.set_actor_volume(
        actor.0,
        fnv_phys::HitVolume {
            feet: at,
            radius: 16.,
            height: 120.,
            dead: false,
        },
    );
    phys.world.update_queries();
    w.insert_resource(phys);
    w.init_resource::<Time>();
    w.init_resource::<Messages<OblivionMagicProjectileSpawn>>();
    w.init_resource::<Messages<OblivionMagicImpactEvent>>();
    w.init_resource::<Messages<OblivionMagicSfxRequest>>();
    w.init_resource::<Messages<OblivionEfshVisualRequest>>();
}

fn magicka(w: &mut World) -> f32 {
    game(w, |g| g.player.oblivion.as_ref().unwrap().magicka)
}

fn flight_tick(w: &mut World) {
    w.resource_mut::<Time>()
        .advance_by(std::time::Duration::from_millis(10));
    w.run_system_cached(crate::oblivion_magic::step_oblivion_projectiles)
        .unwrap();
}

fn fly(w: &mut World) -> Result<(), String> {
    assert!(crate::scroll::poll_scroll(w, 0.).is_none());
    for step in 1..=1201 {
        flight_tick(w);
        if let Some(result) = crate::scroll::poll_scroll(w, step as f64 * 0.01) {
            return result;
        }
    }
    panic!("unbounded flight");
}

#[test]
fn t35_projectile_requires_a_real_hit_before_the_dialogue_gate_changes() {
    use crate::oblivion_magic::OblivionMagicProjectileSpawn;
    use crate::scroll::start_targeted_scroll;
    for (id, label, magnitude) in [(700, "Page", 30), (1700, "Feuille", 5)] {
        let (mut w, book, actor) = fixture(id, label, Some((magnitude, 2)));
        game(&mut w, |g| g.world.get(actor).unwrap().pos = [300., 0., 0.]);
        aim_scene(&mut w, actor);
        let gate = |w: &mut World| {
            game(w, |g| {
                g.conditions_pass(
                    &g.data.infos[&FormId(id + 7)].conditions,
                    Some(actor),
                    Some(FormId::PLAYER_REF),
                    "INFO",
                )
            })
        };
        assert!(!gate(&mut w));
        let before = magicka(&mut w);
        assert!(start_targeted_scroll(&mut w, book, actor).unwrap());
        assert_eq!(count(&mut w, book), 1);
        assert_eq!(
            w.resource::<Messages<OblivionMagicProjectileSpawn>>().len(),
            1
        );
        let proj = &w.resource::<OblivionMagicRuntime>().projectiles[0];
        assert_eq!(
            proj.source_kind,
            fnv_game::oblivion_magic::ActiveEffectSourceKind::Scroll
        );
        assert_eq!(proj.magicka_cost, 0.);
        let origin = proj.pos;
        flight_tick(&mut w);
        assert_ne!(
            w.resource::<OblivionMagicRuntime>().projectiles[0].pos,
            origin
        );
        assert_eq!(disposition(&mut w, actor), 50.);
        fly(&mut w).unwrap();
        assert_eq!(magicka(&mut w), before);
        assert_eq!(disposition(&mut w, actor), 50. + f64::from(magnitude));
        assert_eq!(gate(&mut w), magnitude >= 15);
        advance(&mut w, 8.);
        assert!(!gate(&mut w));
        assert_eq!(disposition(&mut w, actor), 50.);
    }
}

fn barrier(w: &mut World) {
    let mut phys = w.resource_mut::<nvf_play::phys::PhysState>();
    assert!(phys
        .world
        .add_static_box(990, [40., 0., 70.], [2., 100., 100.]));
    phys.world.update_queries();
}

#[test]
fn t35_aim_must_reach_the_live_actor_before_spending() {
    use crate::scroll::start_targeted_scroll;
    let (mut w, book, actor) = fixture(950, "Page", Some((30, 2)));
    aim_scene(&mut w, actor);
    let reject = |w: &mut World, book_id, who| {
        assert!(start_targeted_scroll(w, book_id, who).is_err());
        assert_eq!(count(w, book), 2);
        assert!(w.resource::<OblivionMagicRuntime>().projectiles.is_empty());
        assert_eq!(disposition(w, actor), 50.);
    };
    reject(&mut w, FormId(9999), actor);
    reject(&mut w, book, FormId(9999));
    game(&mut w, |g| g.extra.entry(actor).or_default().dead = true);
    reject(&mut w, book, actor);
    let cell = game(&mut w, |g| {
        g.extra.entry(actor).or_default().dead = false;
        g.world
            .get(actor)
            .unwrap()
            .cell
            .replace(FormId(777))
            .unwrap()
    });
    reject(&mut w, book, actor);
    game(&mut w, |g| {
        g.world.get(actor).unwrap().cell = Some(cell);
        g.loaded_cells.clear();
    });
    reject(&mut w, book, actor);
    game(&mut w, |g| {
        g.loaded_cells.insert(cell);
    });
    barrier(&mut w);
    reject(&mut w, book, actor);
}

#[test]
fn t35_wall_after_launch_and_timeout_do_not_claim_hits() {
    use crate::scroll::{poll_scroll, start_targeted_scroll};
    let (mut w, book, actor) = fixture(850, "Leaf", Some((30, 2)));
    aim_scene(&mut w, actor);
    assert!(start_targeted_scroll(&mut w, book, actor).unwrap());
    barrier(&mut w);
    assert!(fly(&mut w).is_err());
    assert_eq!(count(&mut w, book), 1);
    assert_eq!(disposition(&mut w, actor), 50.);
    aim_scene(&mut w, actor);
    assert!(start_targeted_scroll(&mut w, book, actor).unwrap());
    assert!(poll_scroll(&mut w, 13.).unwrap().is_err());
    assert_eq!(count(&mut w, book), 0);
    assert_eq!(disposition(&mut w, actor), 50.);
}

#[test]
fn t35_inventory_view_ray_and_touch_override_use_distinct_delivery() {
    use crate::scroll::{fire_scroll, start_targeted_scroll};
    let (mut w, book, actor) = fixture(1100, "Folio", Some((30, 2)));
    aim_scene(&mut w, actor);
    assert!(fire_scroll(&mut w, book, None).is_err());
    assert_eq!(count(&mut w, book), 2);
    let pose = w.resource_mut::<nvf_play::player::Player>().into_inner();
    pose.heading = std::f32::consts::FRAC_PI_2;
    let eye = pose.eye();
    fire_scroll(&mut w, book, None).unwrap();
    let shot = &w.resource::<OblivionMagicRuntime>().projectiles[0];
    assert_eq!(shot.pos, eye);
    assert!(shot.vel[0] > 0. && shot.vel[2].abs() < 0.01);
    for _ in 0..12 {
        flight_tick(&mut w);
    }
    assert_eq!(count(&mut w, book), 1);
    assert_eq!(disposition(&mut w, actor), 80.);
    let (mut w, book, actor) = fixture(1100, "Folio", Some((20, 1)));
    assert!(!start_targeted_scroll(&mut w, book, actor).unwrap());
    assert_eq!(disposition(&mut w, actor), 70.);
    assert!(w.resource::<OblivionMagicRuntime>().projectiles.is_empty());
}

#[path = "t141b_tests.rs"]
mod t141b_tests;

#[test]
fn t153c_touch_heals_actor_not_object_damage() {
    use fnv_game::{functions::actor, combat::HEALTH, oblivion_magic::{EffectExecOutcome,MgefKind}};
    fn apply(
        In((target, caster, outcome)): In<(FormId, FormId, EffectExecOutcome)>,
        mut state: ResMut<ScriptState>,
        mut sim: ResMut<SimState>,
        mut effects: ResMut<OblivionMagicActorEffects>,
        mut hits: MessageWriter<ActorHit>,
    ) {
        crate::oblivion_magic::apply_magic_outcome_to_target_with_gmst(
            target,
            caster,
            FormId(200),
            [0.; 3],
            &outcome,
            1.,
            &mut effects,
            Some(&mut state),
            Some(&mut sim),
            None,
            None,
            None,
            &mut hits,
        );
    }

    let (mut w, _, target) = fixture(1690,"Guest",None);
    game(&mut w, |g| {
        actor::add_damage(g,target,HEALTH,14.);
        g.extra.entry(target).or_default().damage = Some(25.);
    });
    let heal = EffectExecOutcome { kind: Some(MgefKind::RestoreHealth), target_health_delta: 8., ..default() };
    w.run_system_cached_with(apply,(target,FormId::PLAYER_REF,heal)).unwrap();
    game(&mut w, |g| assert_eq!((actor::damage(g,target,HEALTH),g.extra[&target].damage),(6.,Some(25.))));

    // Instant fatigue restoration must not leave a second timed offset
    // for the same actor, or accumulate above a full pool.
    let fatigue = fnv_game::oblivion_rpg::OblivionAv::Fatigue.to_game_av_code();
    game(&mut w, |g| {
        actor::add_damage(g, target, fatigue, 7.);
        assert_eq!(actor::damage(g, target, fatigue), 7.);
    });
    for (amount, remaining) in [(3., 4.), (10., 0.), (10., 0.)] {
        let outcome = EffectExecOutcome {
            kind: Some(MgefKind::RestoreFatigue),
            target_fatigue_delta: amount,
            ..default()
        };
        w.run_system_cached_with(apply, (target, FormId::PLAYER_REF, outcome)).unwrap();
        game(&mut w, |g| assert_eq!(actor::damage(g, target, fatigue), remaining));
        let effects = w.resource::<OblivionMagicActorEffects>();
        assert!(!effects.target_fatigue_delta.contains_key(&target));
        assert!(!effects.target_resource_timers.contains_key(&target));
    }
}
