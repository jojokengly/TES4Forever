use super::{cstr, glob_rec, scpt_rec, sub, tes4_grup, tes4_plugin, tes4_rec, SynthCompileEnv};
use crate::{
    oblivion_magic::OblivionMagicRuntime,
    pilot::{drive_menu, menu_input, MenuProgress},
};
use bevy::{ecs::system::RunSystemOnce, prelude::*};
use fnv_game::{runner::Action, trace::EventKind, Game};
use fnv_sim::FormId;
use nvf_play::{
    control::ControlLocks,
    script::{with_world, ScriptState},
    sim::SimState,
    PlayState,
};
const PLAYER: FormId = FormId::PLAYER_REF;
fn scene(mut state: ScriptState, runtime: OblivionMagicRuntime) -> World {
    let g = &mut state.rt.as_mut().unwrap().game;
    g.player.oblivion.get_or_insert_default();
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
    w.insert_resource(State::new(PlayState::Playing));
    w.init_resource::<ControlLocks>();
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

fn equip(w: &mut World, key: &str) -> Result<(), String> {
    let op: Action =
        serde_json::from_value(serde_json::json!({"op":"equip_item","item":key})).unwrap();
    assert!(menu_input(&op));
    drive_menu(w, &op, &mut MenuProgress::default()).unwrap()
}
fn worn(w: &mut World, id: FormId) -> bool {
    game(w, |g| {
        fnv_game::runner::call_value(g, &format!("player.GetEquipped 0x{:08X}", id.0)).unwrap()
            == 1.
    })
}
fn events(w: &World, id: FormId) -> usize {
    w.resource::<ScriptState>()
        .rt
        .as_ref()
        .unwrap()
        .game
        .events
        .iter()
        .filter(
            |e| matches!(e.kind,EventKind::ItemEquipped{actor,item} if actor==PLAYER && item==id),
        )
        .count()
}
#[test]
fn t38_installed_inventory_opens_dialogue_gate() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(
        &std::path::Path::new(&root).join("Data/Oblivion.esm"),
    )
    .unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let mut state = ScriptState::over_plugins(plugins);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.new_game();
    let actor = g.world.placed.by_edid("OwynICArenaRef").unwrap();
    let armor = FormId(0x29920);
    g.world.advance_to_hour(11.8).unwrap();
    let cell = g.cell_of(actor).unwrap();
    let pos = g.world.get(actor).unwrap().pos;
    let player = g.world.get(PLAYER).unwrap();
    player.cell = Some(cell);
    player.pos = pos;
    player.pos[0] += 40.;
    g.set_loaded([cell].into_iter().collect());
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
            .unwrap_or_else(|| {
                panic!(
                    "missing {topic}, choices {:?}",
                    g.visible_dialogue_choices()
                        .map(|(_, c)| g.data.edid_of.get(&c.topic))
                        .collect::<Vec<_>>()
                )
            })
            .0;
        let reply = g.choose(index).unwrap();
        finish(g);
        reply
    }

    g.start_dialogue(actor, None).unwrap();
    choose(g, "arenachoice1a");
    choose(g, "arenachoice2b");
    g.end_dialogue();
    assert_eq!(g.world.item_count(PLAYER, armor).unwrap(), 1);
    g.start_dialogue(actor, None).unwrap();
    let refusal = choose(g, "readyforamatch");
    g.end_dialogue();
    assert_eq!(refusal, FormId(0xc1e6));
    let mut magic = OblivionMagicRuntime::default();
    magic.ensure_loaded(lo);
    let mut w = scene(state, magic);
    w.insert_resource(nvf_play::PlayWorld(nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 0,
        interior: Some(cell.0),
        eye: pos,
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    }));
    w.init_resource::<crate::oblivion_combat::OblivionCombatState>();
    assert!(!worn(&mut w, armor));
    equip(&mut w, "0x00029920").unwrap();
    assert!(worn(&mut w, armor));
    assert_eq!(events(&w, armor), 1);
    w.run_system_once(crate::oblivion_magic::sync_oblivion_magic_equipment)
        .unwrap();
    w.run_system_once(crate::oblivion_combat::sync_oblivion_combat_from_world)
        .unwrap();
    let combat = w.resource::<crate::oblivion_combat::OblivionCombatState>();
    assert!(combat.armor_form_ids.contains(&armor));
    assert!(combat.current_armor_rating() > 0.);
    let magic = w.resource::<OblivionMagicRuntime>();
    assert!(magic.equipped_apparel_enchants.contains_key(&armor));
    game(&mut w, |g| {
        g.start_dialogue(actor, None).unwrap();
        let from = g.events.len();
        let next = choose(g, "readyforamatch");
        assert_eq!(next, FormId(0xc0d0));
        // The winning response's own result script admits the player.
        let owner = format!("quest:{}", g.data.edids["arena"]);
        assert!(g.events[from..].iter().any(|e| matches!(&e.kind,
            EventKind::VarSet { owner: actual, name: Some(name), value, .. }
            if *actual == owner && name == "ReadyMatch" && value.num() == 1.0
        )));
    });
}

fn fixture(base: u32, translated: bool, patch: bool) -> (World, FormId, FormId) {
    let title = if translated { "Veste" } else { "Vest" };
    let scratch = glob_rec(base + 6, "WornCount");
    let env = SynthCompileEnv(vec![("WornCount".into(), base + 6, *b"GLOB")]);
    let script = scpt_rec(
        base + 7,
        "WearScript",
        "scn WearScript\nBegin OnEquip\nset WornCount to WornCount + 1\nEnd\nBegin OnDrop\nset WornCount to WornCount + 1\nEnd\n",
        &fnv_script::FunctionTable::builtin().unwrap(),
        &env,
    );
    let item = |tag: &[u8; 4], n: u32, edid: &str| {
        let mut body = sub(b"EDID", &cstr(edid));
        body.extend(sub(b"FULL", &cstr(title)));
        if tag == b"CLOT" || tag == b"ARMO" {
            body.extend(sub(b"BMDT", &4u32.to_le_bytes()));
        }
        if tag == b"ARMO" {
            body.extend(sub(b"SCRI", &(base + 7).to_le_bytes()));
        }
        tes4_rec(tag, base + n, &body)
    };
    let player = tes4_rec(
        b"NPC_",
        FormId::PLAYER_BASE.0,
        &sub(b"EDID", b"PlayerBase\0"),
    );
    let mut plugins = vec![];
    if translated {
        plugins.push(tes4_plugin("Other.esm", &[(b"NPC_", player.clone())]));
    }
    plugins.push(tes4_plugin(
        "Wardrobe.esm",
        &[
            (b"NPC_", player),
            (b"GLOB", scratch),
            (b"SCPT", script),
            (b"ARMO", item(b"ARMO", 0, "PracticeVest")),
            (b"CLOT", item(b"CLOT", 1, "PracticeCoat")),
            (b"WEAP", item(b"WEAP", 2, "PracticeBlade")),
            (b"MISC", item(b"MISC", 3, "Token")),
            (b"BOOK", item(b"BOOK", 4, "Leaf")),
            (b"KEYM", item(b"KEYM", 5, "SmallKey")),
        ],
    ));
    if patch {
        let mut header = sub(
            b"HEDR",
            &[
                1f32.to_le_bytes(),
                1u32.to_le_bytes(),
                4096u32.to_le_bytes(),
            ]
            .concat(),
        );
        header.extend(sub(b"MAST", b"Wardrobe.esm\0"));
        header.extend(sub(b"DATA", &[0; 8]));
        let mut bytes = tes4_rec(b"TES4", 0, &header);
        bytes.extend(tes4_grup(*b"MISC", 0, &item(b"MISC", 0, "PracticeVest")));
        plugins.push(fnv_esm::Plugin::parse(&bytes, "Override.esp".into()).unwrap());
    }
    let shift = if translated { 1 << 24 } else { 0 };
    let mut state = ScriptState::over_plugins(&plugins);
    let g = &mut state.rt.as_mut().unwrap().game;
    for n in 0..6 {
        g.world
            .add_item(PLAYER, FormId(shift | (base + n)), 1)
            .unwrap();
    }
    (
        scene(state, Default::default()),
        FormId(shift | base),
        FormId(shift | (base + 6)),
    )
}

fn refused(w: &mut World, key: &str) {
    let before = game(w, |g| {
        (
            fnv_game::snapshot_serde::snapshot_to_value(&g.snapshot()).unwrap(),
            g.events.len(),
        )
    });
    assert!(equip(w, key).is_err(), "accepted {key}");
    let after = game(w, |g| {
        (
            fnv_game::snapshot_serde::snapshot_to_value(&g.snapshot()).unwrap(),
            g.events.len(),
        )
    });
    assert_eq!(before, after, "refusal changed state for {key}");
}

#[test]
fn t38_equipment_is_idempotent_observed_and_persistent() {
    for (base, translated) in [(4600, false), (8100, true)] {
        let (mut w, armor, count) = fixture(base, translated, false);
        let coat = FormId(armor.0 + 1);
        let blade = FormId(armor.0 + 2);
        equip(&mut w, "PracticeCoat").unwrap();
        assert!(worn(&mut w, coat));
        equip(&mut w, "PracticeVest").unwrap();
        assert!(worn(&mut w, armor));
        assert!(!worn(&mut w, coat));
        equip(&mut w, &format!("0x{:08X}", armor.0)).unwrap();
        equip(&mut w, "PracticeBlade").unwrap();
        assert!(worn(&mut w, blade));
        assert!(worn(&mut w, armor));
        assert_eq!(events(&w, armor), 1);
        assert_eq!(events(&w, blade), 1);
        game(&mut w, |g| {
            assert_eq!(g.world.global(count).unwrap(), 1.);
            let bytes = fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
            let save = fnv_game::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
            let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &save.sim).unwrap();
            *g = Game::restore(g.data, world, g.cfg, &save).unwrap();
        });
        assert!(worn(&mut w, armor) && worn(&mut w, blade));
        equip(&mut w, "PracticeVest").unwrap();
        game(&mut w, |g| {
            assert_eq!(g.world.global(count).unwrap(), 1.);
            assert_eq!(g.world.item_count(PLAYER, armor).unwrap(), 1);
        });
    }
}

#[test]
fn t38_native_click_still_toggles_and_observes_one_event() {
    let (mut w, armor, count) = fixture(6200, false, false);
    for expected in [true, false] {
        let mut sim = w.resource_mut::<SimState>();
        assert!(crate::oblivion_menu::equip_inventory_item(&mut sim, armor, true).unwrap());
        w.resource_scope(|w, mut script: Mut<ScriptState>| {
            with_world(
                script.rt.as_mut().unwrap(),
                &mut w.resource_mut::<SimState>(),
                |rt| rt.player_action(|_| ()),
            );
        });
        assert_eq!(worn(&mut w, armor), expected);
        assert_eq!(events(&w, armor), 1);
        assert_eq!(game(&mut w, |g| g.world.global(count).unwrap()), 1.);
    }
}

#[test]
fn t38_refusals_preserve_inventory_scripts_and_locks() {
    use fnv_sim::world::EquipLock;
    let (mut w, armor, _) = fixture(4300, false, false);
    let coat = FormId(armor.0 + 1);
    // A BOOK is still not wearable. The live use action now opens a
    // carried book (T134), but must reject it when it is no longer carried.
    let book = FormId(armor.0 + 4);
    assert!(crate::oblivion_menu::equip_inventory_item(
        &mut w.resource_mut::<SimState>(), book, true,
    ).is_err());
    assert!(!worn(&mut w, book));
    equip(&mut w, "Leaf").unwrap();
    game(&mut w, |g| {
        assert_eq!(g.menu, Some(fnv_game::game::menus::BOOK));
        assert_eq!(g.open_book.as_ref().unwrap().book, book);
        assert_eq!(g.world.item_count(PLAYER, book).unwrap(), 1);
        g.close_menu();
        g.world.remove_item(PLAYER, book, 1).unwrap();
    });
    for key in ["Token", "Leaf", "SmallKey", "Missing"] {
        refused(&mut w, key);
    }
    game(&mut w, |g| {
        g.world.remove_item(PLAYER, FormId(armor.0 + 2), 1).unwrap()
    });
    refused(&mut w, "PracticeBlade");
    game(&mut w, |g| {
        g.world
            .lock_equip(PLAYER, armor, Some(EquipLock::NoEquip))
            .unwrap()
    });
    refused(&mut w, "PracticeVest");
    game(&mut w, |g| g.world.lock_equip(PLAYER, armor, None).unwrap());
    equip(&mut w, "PracticeCoat").unwrap();
    game(&mut w, |g| {
        g.world
            .lock_equip(PLAYER, coat, Some(EquipLock::NoUnequip))
            .unwrap()
    });
    refused(&mut w, "PracticeVest");
    assert!(worn(&mut w, coat));
    w.insert_resource(ControlLocks::ALL);
    refused(&mut w, "PracticeCoat");
    w.insert_resource(ControlLocks::default());
    w.insert_resource(State::new(PlayState::Menu));
    refused(&mut w, "PracticeCoat");
    w.insert_resource(State::new(PlayState::Playing));
    game(&mut w, |g| g.player.controls_disabled[1] = true);
    refused(&mut w, "PracticeCoat");
    game(&mut w, |g| {
        g.player.controls_disabled[1] = false;
        g.player.oblivion.as_mut().unwrap().health = 0.;
    });
    refused(&mut w, "PracticeCoat");
    game(&mut w, |g| {
        g.player.oblivion.as_mut().unwrap().health = 50.;
        g.extra.entry(PLAYER).or_default().dead = true;
    });
    refused(&mut w, "PracticeCoat");
    let (mut patched, changed, _) = fixture(6100, true, true);
    assert_eq!(
        patched.resource::<SimState>().forms.sig(changed),
        Some(*b"MISC")
    );
    refused(&mut patched, "PracticeVest");
}

#[path = "death_drop_tests.rs"]
mod death_drop_tests;
