use super::*;
use crate::menu::model::{Command, MenuModel};

fn corpse(script: &mut ScriptState, sim: &mut SimState, id: FormId) -> MenuModel {
    assert!(matches!(activate_by_hand(Some(script),sim,id.0).unwrap(),
        ByHand::Default(Activation{outcome:Outcome::OpenedContainer{container},..}) if container==id));
    MenuModel::open_container(&mut sim.world, id).unwrap()
}

fn setup(plugins: &[fnv_esm::Plugin]) -> (ScriptState, SimState) {
    let mut script = ScriptState::over_plugins(plugins);
    let g = &script.rt.as_ref().unwrap().game;
    let (data, forms, refs) = (g.data, g.world.forms, g.world.placed);
    let mut sim = SimState {
        forms,
        refs,
        world: World::new(forms, refs, Default::default()),
    };
    script.rt = Some(Runtime::new(data, &mut sim, false, true, None));
    (script, sim)
}

#[test]
fn t34_installed_corpse() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let (mut script, mut sim) = setup(&plugins);
    let id = FormId(0xa0d1);
    let scales = FormId(0x185fe2);
    let player = FormId::PLAYER_REF;
    let placed = sim.refs.get(id).unwrap();
    assert_eq!(placed.sig, *b"REFR");
    assert_eq!(sim.forms.sig(placed.base), Some(*b"LVLC"));
    // Isolate the enabled encounter without running a quest or awarding loot.
    sim.world.set_enabled(id, true).unwrap();
    let before = sim.world.item_count(player, scales).unwrap();
    with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
        assert_eq!(rt.game.death_item(id), None);
        assert_eq!(rt.game.world.item_count(id, scales).unwrap(), 1);
        assert!(rt.game.kill(id, Some(player)));
    });
    let mut menu = corpse(&mut script, &mut sim, id);
    assert!(menu.apply(&mut sim.world, Command::TakeAll).changed);
    assert_eq!(sim.world.item_count(player, scales).unwrap(), before + 1);
    assert_eq!(sim.world.item_count(id, scales).unwrap(), 0);
}

fn sub(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    [tag.as_slice(), &(data.len() as u16).to_le_bytes(), data].concat()
}
fn rec(tag: &[u8; 4], id: u32, data: &[u8]) -> Vec<u8> {
    [
        tag.as_slice(),
        &(data.len() as u32).to_le_bytes(),
        &[0; 4],
        &id.to_le_bytes(),
        &[0; 4],
        data,
    ]
    .concat()
}
fn group(label: [u8; 4], kind: u32, data: &[u8]) -> Vec<u8> {
    [
        b"GRUP".as_slice(),
        &((20 + data.len()) as u32).to_le_bytes(),
        &label,
        &kind.to_le_bytes(),
        &[0; 4],
        data,
    ]
    .concat()
}

fn plugin(b: u32, title: &str, patch: bool, carried: i32, death: Option<u32>) -> fnv_esm::Plugin {
    actor_plugin(b, title, patch, carried, death, b"CREA", b"LVLC")
}

mod t146c_tests;

fn actor_plugin(
    b: u32, title: &str, patch: bool, carried: i32, death: Option<u32>,
    actor_sig: &[u8; 4], list_sig: &[u8; 4],
) -> fnv_esm::Plugin {
    let mut header = sub(
        b"HEDR",
        &[
            1f32.to_le_bytes(),
            1u32.to_le_bytes(),
            4096u32.to_le_bytes(),
        ]
        .concat(),
    );
    if patch {
        header.extend(sub(b"MAST", b"Animals.esm\0"));
        header.extend(sub(b"DATA", &[0; 8]));
    }
    let mut bytes = rec(b"TES4", 0, &header);
    let top = |tag: &[u8; 4], id, body: &[u8]| group(*tag, 0, &rec(tag, id, body));
    let name = sub(b"FULL", format!("{title}\0").as_bytes());
    let mut creature = name.clone();
    if carried > 0 {
        creature.extend(sub(
            b"CNTO",
            &[(b + 3).to_le_bytes(), carried.to_le_bytes()].concat(),
        ));
    }
    if let Some(drop) = death {
        creature.extend(sub(b"INAM", &drop.to_le_bytes()));
    }
    let mut actor = rec(actor_sig, b + 1, &creature);
    if carried < 0 {
        actor[8] = 0x20;
    }
    bytes.extend(group(*actor_sig, 0, &actor));
    if !patch {
        bytes[8] = 1;
        bytes.extend(top(b"NPC_", FormId::PLAYER_BASE.0, &name));
        let mut items = vec![];
        for i in [3, 4] {
            let mut body = sub(b"FULL", format!("{title}{i}\0").as_bytes());
            body.extend(sub(b"DATA", &[0; 8]));
            items.extend(rec(b"MISC", b + i, &body));
        }
        bytes.extend(group(*b"MISC", 0, &items));
        let entry = |id: u32, count: u32| {
            sub(
                b"LVLO",
                &[1u32.to_le_bytes(), id.to_le_bytes(), count.to_le_bytes()].concat(),
            )
        };
        let row = entry(b + 1, 1);
        bytes.extend(top(list_sig, b + 2, if title.is_empty() { &[] } else { &row }));
        bytes.extend(top(b"LVLI", b + 5, &entry(b + 4, 2)));
        bytes.extend(top(b"ACTI", b + 6, &name));
        let mut refs = vec![];
        for (i, sig, base) in [
            (10, b"ACRE", 1),
            (11, b"ACRE", 2),
            (12, b"REFR", 2),
            (13, b"REFR", 6),
        ] {
            let mut body = sub(b"NAME", &(b + base).to_le_bytes());
            body.extend(sub(b"DATA", &[0; 24]));
            refs.extend(rec(sig, b + i, &body));
        }
        let cell = b + 7;
        let mut cells = rec(b"CELL", cell, &sub(b"DATA", &[1]));
        cells.extend(group(
            cell.to_le_bytes(),
            6,
            &group(cell.to_le_bytes(), 9, &refs),
        ));
        bytes.extend(group(*b"CELL", 0, &cells));
    }
    fnv_esm::Plugin::parse(
        &bytes,
        if patch { "Patch.esp" } else { "Animals.esm" }.into(),
    )
    .unwrap()
}

fn reload(plugins: &[fnv_esm::Plugin], script: &mut ScriptState, sim: &mut SimState) {
    let snapshot = with_world(script.rt.as_mut().unwrap(), sim, |rt| rt.game.snapshot());
    let bytes = fnv_game::snapshot_serde::snapshot_to_vec(&snapshot).unwrap();
    let restored = fnv_game::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
    (*script, *sim) = setup(plugins);
    script
        .rt
        .as_mut()
        .unwrap()
        .restore_save(sim, restored)
        .unwrap();
}

#[test]
fn t34_creature_corpse_pick_and_death_items_survive_cold_reload_once() {
    for (b, title, shift) in [
        (4600, "Field animal", 0),
        (8300, "Animal del campo", 1u32 << 24),
    ] {
        let mut plugins = Vec::new();
        if shift != 0 {
            let mut prefix = plugin(2100, "Unrelated", false, 0, None);
            prefix.name = "Other.esm".into();
            plugins.push(prefix);
        }
        plugins.push(plugin(b, title, false, 1, Some(b + 4)));
        plugins.push(plugin(b, title, true, 3, Some(b + 5)));
        let (mut script, mut sim) = setup(&plugins);
        let id = |i| FormId(shift | (b + i));
        let player = FormId::PLAYER_REF;
        for i in [10, 11, 12] {
            let actor = id(i);
            let before = sim.world.item_count(player, id(4)).unwrap();
            let carried = sim.world.item_count(player, id(3)).unwrap();
            assert_eq!(sim.world.item_count(actor, id(3)).unwrap(), 3);
            assert_eq!(sim.world.item_count(actor, id(4)).unwrap(), 0);
            assert!(!matches!(
                activate_by_hand(Some(&mut script), &mut sim, actor.0),
                Ok(ByHand::Default(Activation {
                    outcome: Outcome::OpenedContainer { .. },
                    ..
                }))
            ));
            with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
                assert_eq!(rt.game.death_item(actor), Some(id(5)));
                assert!(rt.game.kill(actor, Some(player)));
                assert!(!rt.game.kill(actor, Some(player)));
            });
            reload(&plugins, &mut script, &mut sim);
            assert_eq!(sim.world.item_count(actor, id(4)).unwrap(), 2);
            let mut menu = corpse(&mut script, &mut sim, actor);
            assert!(menu.apply(&mut sim.world, Command::TakeAll).changed);
            reload(&plugins, &mut script, &mut sim);
            let mut empty = corpse(&mut script, &mut sim, actor);
            assert!(!empty.apply(&mut sim.world, Command::TakeAll).changed);
            assert_eq!(sim.world.item_count(player, id(4)).unwrap(), before + 2);
            assert_eq!(sim.world.item_count(player, id(3)).unwrap(), carried + 3);
        }
    }
}

#[test]
fn t34_direct_drop_removal_and_refused_interaction() {
    let b = 5200;
    let actor = FormId(b + 12);
    let player = FormId::PLAYER_REF;
    for (patch, expected) in [(None, 1), (Some(None), 0), (Some(Some(b + 99)), 0)] {
        let mut plugins = vec![plugin(b, "Forest", false, 1, Some(b + 4))];
        if let Some(death) = patch {
            plugins.push(plugin(b, "Updated", true, 0, death));
        }
        let (mut script, mut sim) = setup(&plugins);
        assert!(MenuModel::open_container(&mut sim.world, FormId(b + 13)).is_err());
        with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            assert!(rt.game.kill(actor, Some(player)));
            rt.game.gaps.interaction_disabled.insert(actor);
        });
        assert!(matches!(
            activate_by_hand(Some(&mut script), &mut sim, actor.0),
            Ok(ByHand::Refused)
        ));
        script
            .rt
            .as_mut()
            .unwrap()
            .game
            .gaps
            .interaction_disabled
            .remove(&actor);
        let mut menu = corpse(&mut script, &mut sim, actor);
        assert_eq!(
            menu.apply(&mut sim.world, Command::TakeAll).changed,
            expected > 0
        );
        for id in [b + 3, b + 4] {
            assert_eq!(sim.world.item_count(player, FormId(id)).unwrap(), expected);
        }
    }
}

#[test]
fn t34_deleted_creature_supplies_no_inventory() {
    let b = 9300;
    let plugins = [
        plugin(b, "Original", false, 1, Some(b + 4)),
        plugin(b, "Removed", true, -1, None),
    ];
    let (script, mut sim) = setup(&plugins);
    let actor = FormId(b + 12);
    assert!(sim.forms.get(FormId(b + 1)).is_none());
    assert_eq!(script.rt.as_ref().unwrap().game.death_item(actor), None);
    assert!(MenuModel::open_container(&mut sim.world, actor).is_err());
    assert_eq!(
        sim.world
            .item_count(FormId::PLAYER_REF, FormId(b + 4))
            .unwrap(),
        0
    );
}

#[test]
fn t34_early_and_legacy_references_seed_only_missing_inventory() {
    let b = 6700;
    let plugins = [plugin(b, "Meadow", false, 2, Some(b + 4))];
    let id = FormId(b + 12);
    let (mut script, mut sim) = setup(&plugins);
    let data = script.rt.as_ref().unwrap().game.data;
    assert_eq!(
        data.inventory_sources(sim.refs).get(&id),
        Some(&FormId(b + 1))
    );
    // The simulation can see an enabled actor before scripts bind template picks.
    sim.world = World::new(sim.forms, sim.refs, Default::default());
    assert!(sim.world.get(id).unwrap().inventory.is_none());
    script.rt = Some(Runtime::new(data, &mut sim, false, true, None));
    assert_eq!(sim.world.item_count(id, FormId(b + 3)).unwrap(), 2);
    // Reproduce a pre-fix save with a materialized LVLC and no source map.
    sim.world = World::new(sim.forms, sim.refs, Default::default());
    assert!(sim.world.get(id).unwrap().inventory.is_none());
    reload(&plugins, &mut script, &mut sim);
    assert_eq!(sim.world.item_count(id, FormId(b + 3)).unwrap(), 2);
    assert_eq!(sim.world.item_count(id, FormId(b + 4)).unwrap(), 0);
    with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
        assert!(rt.game.kill(id, None))
    });
    let mut menu = corpse(&mut script, &mut sim, id);
    assert!(menu.apply(&mut sim.world, Command::TakeAll).changed);
    reload(&plugins, &mut script, &mut sim);
    assert_eq!(sim.world.item_count(id, FormId(b + 3)).unwrap(), 0);
    assert_eq!(
        sim.world
            .item_count(FormId::PLAYER_REF, FormId(b + 4))
            .unwrap(),
        1
    );
}
