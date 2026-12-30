use crate::oblivion_menu::submenus::OblivionDialogServices;
use fnv_sim::FormId;
use nvf_play::script::ScriptState;

#[test]
fn t149b_raw_service_bits() {
    for bit in 0..18 {
        let s = OblivionDialogServices::from_mask(FormId(55), 1 << bit, true);
        assert_eq!(s.offers_spells, bit == 11);
        assert_eq!(s.offers_barter, matches!(bit, 0..=4 | 7 | 8 | 10 | 12 | 13));
    }
}

#[test]
fn t149b_installed_vendors() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").exists() {
        dir.push("Data");
    }
    nvf_assets::data::set_oblivion_game(true);
    let files = [fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()];
    let mut sc = ScriptState::over_plugins(&files);
    let g = &mut sc.rt.as_mut().unwrap().game;
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let magic = OblivionMagicData::load_from_load_order(&lo).unwrap();
    let id = FormId(0xaa062);
    let mut actors = vec![];
    for (base, mask) in [(0x34eb1, 0x800), (0x234ba, 0x4800), (0x34ead, 0)] {
        let actor = *g
            .world
            .placed
            .refs
            .iter()
            .find(|(_, v)| v.base == FormId(base))
            .unwrap()
            .0;
        assert_eq!(g.services(actor), mask);
        assert!(g.data.actors[&FormId(base)].spells.contains(&id));
        let svc = OblivionDialogServices::from_mask(actor, g.services(actor), true);
        assert_eq!((svc.offers_spells, svc.offers_barter), (mask != 0, false));
        actors.push(actor);
    }
    let [a, b, c] = actors[..] else {
        unreachable!()
    };
    // Independent human click from the other seller's fresh game.
    let mut human = scene(ScriptState::over_plugins(&files), magic.clone(), b);
    let w = human.world_mut();
    let list = rows(w, b);
    let index = list.iter().position(|row| row.0 == id).unwrap();
    let mut root = human_open(w, b);
    for _ in 0..index / SPELL_PURCHASE_VISIBLE_ROWS {
        assert!(button::<SubmenuAction>(
            w,
            |a| matches!(a,SubmenuAction::ScrollList{delta,..} if *delta==SPELL_PURCHASE_VISIBLE_ROWS as i32)
        ));
        w.despawn(root);
        root = draw(w, b);
    }
    let start = gold(w);
    human_click(w, id);
    human_click(w, id);
    assert_eq!((gold(w), known(w, id)), (start - list[index].2, 1));
    drop(human);
    let mut app = scene(sc, magic, a);
    let w = app.world_mut();
    dialogue(w, c);
    assert!(rows(w, c).is_empty());
    assert!(pilot(w, c, r#"{"op":"buy_spell","spell":"0x000AA062"}"#).is_err());
    dialogue(w, b);
    assert!(rows(w, b).iter().any(|s| s.0 == id));
    dialogue(w, a);
    let price = rows(w, a).into_iter().find(|s| s.0 == id).unwrap().2;
    let before = gold(w);
    let op = r#"{"op":"buy_spell","spell":"0x000AA062"}"#;
    pilot(w, a, op).unwrap();
    assert_eq!((gold(w), known(w, id)), (before - price, 1));
    assert!(pilot(w, a, op).is_err());
    assert_eq!((gold(w), known(w, id)), (before - price, 1));
    cold(w, id);
    let mut character = game(w).player.oblivion.clone().unwrap();
    character.skills.fill(100);
    character.magicka_bonus = 3000.;
    character.magicka = 3000.;
    let mut runtime = crate::oblivion_magic::OblivionMagicRuntime::default();
    let magic = std::sync::Arc::new(w.resource::<OblivionMenuCache>().magic.clone());
    runtime.data = Some(magic.clone());
    runtime.actor.form_id = PC;
    runtime.sync_actor_from_character(&character);
    let spell = &magic.spells[&id];
    assert_eq!(spell.effects[0].effect_sig, *b"ZWRA");
    let (_, events) = crate::oblivion_magic::cast_oblivion_spell(
        &mut runtime,
        &mut character,
        spell,
        fnv_combat::oblivion::AnimPerspective::FirstPerson,
        [0.; 3],
        [0., 1., 0.],
        1.,
        None,
        None,
        1.,
        1.,
    )
    .unwrap();
    assert_eq!(events.summon_spawns.len(), 1);
}

use crate::oblivion_functional_probe::button;
use crate::oblivion_menu::{
    live_submenus::*,
    submenus::{OblivionDialogServiceButton, OblivionServiceKind},
    OblivionMenuCache,
};
use crate::pilot::{drive_menu, MenuProgress};
use bevy::{ecs::system::RunSystemOnce, prelude::*};
use fnv_game::{oblivion_magic::OblivionMagicData, oblivion_scripts::GOLD_001, runner::Action};
use nvf_play::sim::SimState;

const PC: FormId = FormId::PLAYER_REF;
fn dialogue(w: &mut World, actor: FormId) {
    let mut sc = w.resource_mut::<ScriptState>();
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.dialogue_serial += 1;
    g.dialogue = Some(fnv_game::dialogue::Conversation {
        actor,
        through: None,
        line: None,
        choices: vec![],
        topic_list: true,
        lines: 1,
        then: None,
        ending: false,
    });
}

fn scene(mut sc: ScriptState, magic: OblivionMagicData, actor: FormId) -> App {
    let g = &mut sc.rt.as_mut().unwrap().game;
    let forms = g.world.forms;
    let refs = g.world.placed;
    let mut sim = SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, default()),
    };
    sim.world.add_item(PC, GOLD_001, 10000).unwrap();
    g.player.oblivion.get_or_insert_with(Default::default);
    let mut app = App::new();
    install(&mut app);
    app.insert_resource(sc)
        .insert_resource(sim)
        .init_resource::<UiScale>()
        .init_resource::<Assets<Image>>()
        .init_resource::<nvf_play::dialogue_menu::DialogueMenu>()
        .init_resource::<OblivionMenuCache>()
        .add_message::<nvf_play::ui_sounds::PlayOblivionUiSfx>();
    let w = app.world_mut();
    w.resource_mut::<OblivionMenuCache>().magic = magic;
    dialogue(w, actor);
    let camera = w
        .spawn(bevy::camera::RenderTarget::None {
            size: UVec2::splat(720),
        })
        .id();
    w.spawn((Node::default(), UiTargetCamera(camera)));
    let services = OblivionDialogServices::from_mask(actor, game(w).services(actor), true);
    let view = nvf_play::dialogue_menu::MenuView {
        speaker: "Marchand".into(),
        line: None,
        choices: vec![],
        goodbye: true,
    };
    crate::oblivion_menu::submenus::spawn_dialogue_parchment_services_bsa(
        &mut w.commands(),
        &default(),
        None,
        &view,
        0,
        None,
        50,
        services,
    );
    layout(w);
    app
}
fn layout(w: &mut World) {
    w.flush();
    w.run_system_once(bevy::ui::update::propagate_ui_target_cameras)
        .unwrap();
    let cam = w
        .query_filtered::<&bevy::app::Propagate<ComputedUiTargetCamera>, With<UiTargetCamera>>()
        .iter(w)
        .next()
        .unwrap()
        .0;
    assert!(cam.get().is_some());
    let ids = w
        .query_filtered::<Entity, Or<(With<SubmenuAction>, With<OblivionDialogServiceButton>)>>()
        .iter(w)
        .collect::<Vec<_>>();
    for id in ids {
        w.entity_mut(id).insert((cam, InheritedVisibility::VISIBLE));
        w.get_mut::<ComputedNode>(id).unwrap().size = Vec2::splat(20.);
    }
}
fn game(w: &World) -> &fnv_game::Game<'static> {
    &w.resource::<ScriptState>().rt.as_ref().unwrap().game
}
fn rows(w: &World, actor: FormId) -> Vec<(FormId, String, i32)> {
    actor_spell_list_for_sale(
        Some(game(w)),
        Some(w.resource::<SimState>()),
        actor,
        &w.resource::<OblivionMenuCache>().magic,
    )
}
fn draw(w: &mut World, actor: FormId) -> Entity {
    let Some(ActiveOblivionSubmenu::SpellPurchase(sp)) =
        &w.resource::<OblivionSubmenuOverlay>().active
    else {
        panic!("no spell card")
    };
    let offset = sp.scroll_offset;
    let spells = rows(w, actor);
    let serial = game(w).dialogue_serial;
    let root = w
        .commands()
        .spawn(Node::default())
        .with_children(|r| {
            spawn_spell_purchase_card(
                r,
                &default(),
                &default(),
                actor,
                serial,
                "Marchand",
                10000,
                &spells,
                offset,
                None,
            )
        })
        .id();
    layout(w);
    root
}
fn open(w: &mut World) {
    w.run_system_once(open_submenus).unwrap();
    w.resource_mut::<Messages<OpenOblivionSubmenu>>().clear();
}
fn pilot(w: &mut World, actor: FormId, op: &str) -> Result<(), String> {
    let op: Action = serde_json::from_str(op).unwrap();
    assert!(crate::pilot::menu_input_for_game(&op, true));
    assert!(!crate::pilot::menu_input_for_game(&op, false));
    let mut progress = MenuProgress::default();
    let mut card = None;
    for _ in 0..12 {
        let result = drive_menu(w, &op, &mut progress);
        if let Some(root) = card.take() {
            w.despawn(root);
        }
        if let Some(out) = result {
            assert!(w.resource::<OblivionSubmenuOverlay>().active.is_none());
            return out;
        }
        open(w);
        card = Some(draw(w, actor));
    }
    panic!("unsettled purchase")
}
fn gold(w: &World) -> i32 {
    player_gold_peek(Some(w.resource::<SimState>()))
}
fn known(w: &World, id: FormId) -> usize {
    game(w)
        .player
        .oblivion
        .as_ref()
        .unwrap()
        .known_spells
        .iter()
        .filter(|s| **s == id)
        .count()
}
fn human_open(w: &mut World, actor: FormId) -> Entity {
    assert!(button::<OblivionDialogServiceButton>(w, |b| b.actor
        == actor
        && b.kind == OblivionServiceKind::SpellMerchant));
    open(w);
    draw(w, actor)
}
fn human_click(w: &mut World, id: FormId) {
    assert!(button::<SubmenuAction>(
        w,
        |a| matches!(a,SubmenuAction::SpellBuy(q) if q.spell==id)
    ));
}
fn cold(w: &mut World, id: FormId) {
    let before = gold(w);
    let mut sc = w.remove_resource::<ScriptState>().unwrap();
    let rt = sc.rt.as_mut().unwrap();
    let sim = &mut *w.resource_mut::<SimState>();
    let snap = nvf_play::script::with_world(rt, sim, |rt| rt.game.snapshot());
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let saved = snapshot_from_slice(&snapshot_to_vec(&snap).unwrap()).unwrap();
    let live = fnv_sim::World::restore(sim.forms, sim.refs, &saved.sim).unwrap();
    let mut restored = fnv_game::Game::restore(rt.game.data, live, default(), &saved).unwrap();
    assert_eq!(restored.world.item_count(PC, GOLD_001).unwrap(), before);
    assert_eq!(
        restored
            .player
            .oblivion
            .unwrap()
            .known_spells
            .iter()
            .filter(|s| **s == id)
            .count(),
        1
    );
    w.insert_resource(sc);
}

fn plugin(base: u32, patch: Option<(u32, bool, u32)>, label: &str) -> fnv_esm::Plugin {
    use crate::same_cell_door_drop_tests::{sub, tes4_grup, tes4_plugin, tes4_rec};
    let (mask, stock, price) = patch.unwrap_or((0x800, true, 12));
    let mut aidt = [0; 12];
    aidt[4..8].copy_from_slice(&mask.to_le_bytes());
    let mut npc = sub(b"EDID", b"Alchemist\0");
    npc.extend(sub(b"AIDT", &aidt));
    let mut spells = vec![];
    for idx in 0..15u32 {
        let id = base + 10 + idx;
        if stock {
            npc.extend(sub(b"SPLO", &id.to_le_bytes()));
        }
        let mut spit = [0; 16];
        spit[0] = idx.saturating_sub(9) as u8;
        spit[4..8].copy_from_slice(&price.to_le_bytes());
        let mut body = sub(b"EDID", format!("Glimmer{idx}\0").as_bytes());
        body.extend(sub(b"SPIT", &spit));
        body.extend(sub(
            b"FULL",
            if idx == 9 {
                format!("{label}\0")
            } else {
                format!("Art{}\0", idx / 2)
            }
            .as_bytes(),
        ));
        let mut eff = [0; 24];
        eff[..4].copy_from_slice(b"REHE");
        body.extend(sub(b"EFID", b"REHE"));
        body.extend(sub(b"EFIT", &eff));
        spells.extend(tes4_rec(b"SPEL", 0, id, &body));
    }
    if stock {
        npc.extend(sub(b"SPLO", &(base + 19).to_le_bytes()));
    }
    let vendor = tes4_rec(b"NPC_", 0, base + 1, &npc);
    if patch.is_some() {
        return tes4_plugin(
            "Alter.esp",
            &["Scene.esm"],
            &[(b"NPC_", vendor), (b"SPEL", spells)],
        );
    }
    let actor = tes4_rec(
        b"ACHR",
        0,
        base + 2,
        &[
            sub(b"NAME", &(base + 1).to_le_bytes()),
            sub(b"DATA", &[0; 24]),
        ]
        .concat(),
    );
    let cell = base.to_le_bytes();
    tes4_plugin(
        "Scene.esm",
        &[],
        &[
            (
                b"NPC_",
                [
                    vendor,
                    tes4_rec(b"NPC_", 0, FormId::PLAYER_BASE.0, &sub(b"EDID", b"Hero\0")),
                ]
                .concat(),
            ),
            (
                b"MISC",
                tes4_rec(b"MISC", 0, GOLD_001.0, &sub(b"EDID", b"Tokens\0")),
            ),
            (b"SPEL", spells),
            (
                b"CELL",
                [
                    tes4_rec(b"CELL", 0, base, &sub(b"EDID", b"Shop\0")),
                    tes4_grup(cell, 6, &tes4_grup(cell, 8, &actor)),
                ]
                .concat(),
            ),
        ],
    )
}
pub(super) fn shop(base: u32, patch: Option<(u32, bool, u32)>, label: &str) -> App {
    let mut plugins = vec![plugin(base, None, label)];
    if patch.is_some() {
        plugins.push(plugin(base, patch, label));
    }
    let magic =
        OblivionMagicData::load_from_load_order(&fnv_esm::LoadOrder::new(&plugins).unwrap())
            .unwrap();
    scene(ScriptState::over_plugins(&plugins), magic, FormId(base + 2))
}
#[test]
fn t149b_remap_page_and_winning_records() {
    for (base, label, op) in [
        (4100, "Vague", r#"{"op":"buy_spell","name":"Vague"}"#),
        (
            9300,
            "Welle",
            r#"{"op":"buy_spell","editor_id":"glimmer9"}"#,
        ),
    ] {
        let actor = FormId(base + 2);
        let id = FormId(base + 19);
        let mut app = shop(base, Some((0x800, true, 99)), label);
        let w = app.world_mut();
        let list = rows(w, actor);
        assert_eq!(list.len(), 10, "unique ordinary spells only");
        assert_eq!(list[9], (id, label.to_string(), 297));
        for bad in [
            r#"{"op":"buy_spell","name":"Art0"}"#,
            r#"{"op":"buy_spell","spell":"Glimmer14"}"#,
            r#"{"op":"buy_spell","spell":"Missing"}"#,
            r#"{"op":"buy_spell","spell":"Glimmer0","name":"Art0"}"#,
        ] {
            assert!(pilot(w, actor, bad).is_err());
        }
        let before = gold(w);
        pilot(w, actor, op).unwrap();
        assert_eq!((gold(w), known(w, id)), (before - 297, 1));
        assert!(pilot(w, actor, op).is_err());
        assert_eq!(gold(w), before - 297);
        cold(w, id);
    }
    for patch in [(0, true, 12), (0x800, false, 12), (0x8000, true, 12)] {
        let mut app = shop(4200, Some(patch), "Onde");
        assert!(rows(app.world_mut(), FormId(4202)).is_empty());
    }
}

#[test]
fn t149b_human_stale_and_double_click() {
    let actor = FormId(7102);
    let id = FormId(7110);
    for case in 0..12 {
        let mut app = shop(7100, None, "Welle");
        let w = app.world_mut();
        human_open(w, actor);
        match case {
            0 => {
                w.resource_mut::<OblivionMenuCache>()
                    .magic
                    .spells
                    .get_mut(&id)
                    .unwrap()
                    .cost += 1
            }
            1 => dialogue(w, FormId(7199)),
            2 => {
                w.resource_mut::<SimState>()
                    .world
                    .set_enabled(actor, false)
                    .unwrap();
            }
            3 => {
                w.resource_mut::<OblivionMenuCache>()
                    .magic
                    .spells
                    .remove(&id);
            }
            4 => {
                w.resource_mut::<ScriptState>()
                    .rt
                    .as_mut()
                    .unwrap()
                    .game
                    .other
                    .lutana
                    .services
                    .insert(FormId(7101), 0);
            }
            5 | 6 => {
                let take = gold(w) - if case == 5 { 35 } else { 0 };
                w.resource_mut::<SimState>()
                    .world
                    .remove_item(PC, GOLD_001, take)
                    .unwrap();
            }
            7 => {
                w.resource_mut::<ScriptState>()
                    .rt
                    .as_mut()
                    .unwrap()
                    .game
                    .extra
                    .entry(actor)
                    .or_default()
                    .dead = true
            }
            9 => dialogue(w, actor), // same actor, new conversation
            10 => {
                w.resource_mut::<OblivionMenuCache>().magic.spells.get_mut(&id).unwrap().cost = u32::MAX;
            }
            11 => {
                w.resource_mut::<SimState>().world.inventory_mut(PC).unwrap().set_live_count(GOLD_001, 9999);
            }
            _ => {}
        }
        let before = gold(w);
        human_click(w, id);
        human_click(w, id);
        assert_eq!(
            (gold(w), known(w, id)),
            if case == 8 {
                (before - 36, 1)
            } else {
                (before, 0)
            },
            "case {case}"
        );
    }
}

#[test]
fn t149b_pilot_lost_quote_or_speaker_releases_only_owned_overlay() {
    let actor = FormId(8502);
    let id = FormId(8510);
    for change in 0..4 {
        let mut app = shop(8500, None, "Froid");
        let w = app.world_mut();
        let op: Action = serde_json::from_str(r#"{"op":"buy_spell","spell":"Glimmer0"}"#).unwrap();
        let before = gold(w);
        let mut progress = MenuProgress::default();
        assert!(drive_menu(w, &op, &mut progress).is_none());
        open(w);
        assert!(w.resource::<OblivionSubmenuOverlay>().active.is_some());
        if change == 3 {
            MenuProgress::close_spell_service(w, FormId(actor.0 + 1));
            assert!(w.resource::<OblivionSubmenuOverlay>().active.is_some());
            MenuProgress::close_spell_service(w, actor);
        } else {
            draw(w, actor);
            match change {
                0 => {
                    w.resource_mut::<OblivionMenuCache>()
                        .magic
                        .spells
                        .get_mut(&id)
                        .unwrap()
                        .cost += 1
                }
                1 => dialogue(w, actor),
                _ => dialogue(w, FormId(actor.0 + 1)),
            }
            assert!(matches!(drive_menu(w, &op, &mut progress), Some(Err(_))));
        }
        assert!(w.resource::<OblivionSubmenuOverlay>().active.is_none());
        assert_eq!((gold(w), known(w, id)), (before, 0));
    }
}
