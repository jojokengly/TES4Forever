use fnv_sim::FormId;
use nvf_play::script::ScriptState;
#[test]
fn t81_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let magic = fnv_oblivion::magic::OblivionMagicData::load_from_load_order(&lo).unwrap();
    let mut sc = ScriptState::over_plugins(&plugins);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    let data = g.data;
    let player = FormId::PLAYER_REF;
    let actor = FormId(0x14a30);
    let cell = g.cell_of(actor).unwrap();
    g.world.get(player).unwrap().cell = Some(cell);
    g.set_loaded([cell].into_iter().collect());
    g.world.set_enabled(actor, true).unwrap();
    g.world.outfit(actor).unwrap();
    let spells = &data.actors[&g.world.placed.get(actor).unwrap().base].spells;
    let mut sim = nvf_play::sim::SimState {
        forms: g.world.forms,
        refs: g.world.placed,
        world: fnv_sim::World::new(g.world.forms, g.world.placed, Default::default()),
    };
    std::mem::swap(&mut sim.world, &mut g.world);
    let bound = crate::ai::arm_bound_gear(g, actor, spells, &[], &magic, &mut sim);
    std::mem::swap(&mut sim.world, &mut g.world);

    let summoned = g.extra[&actor].conjured_bound_items.clone();
    let hit = g.hit(actor, 10000., Default::default());
    let corpse = g.world.equipment(actor).unwrap();

    assert!(hit.died);
    assert!(bound > 0);
    for item in summoned {
        assert_eq!(g.world.item_count(actor, item).unwrap(), 0);
    }
    let q = data.edids["charactergen"];
    g.cfg.answer_ok_boxes = true;
    g.start_quest(q);
    g.set_stage(q, 43);
    for _ in 0..400 {
        g.frames(1);
        if g.menu == Some(1037) {
            break;
        }
    }
    assert_eq!(g.quest_state(q).stage(), 44);
    assert_eq!(g.menu, Some(1037));
    let emp = FormId(0x32a18);
    let baurus = FormId(0x32a17);
    let guard = FormId(0x32a16);
    let gate = g.world.placed.by_edid("CGDungeon02Exit").unwrap();
    let torch = FormId(0x2cf9f);
    for id in [emp, baurus, guard] {
        g.world.set_enabled(id, true).unwrap();
    }
    let pending = g.evaluate_package(emp).unwrap();
    crate::ai::finish_tes4_package(g, emp, pending);
    assert!(g.dialogue_actor().is_none());
    let mut menu = nvf_play::chargen::OblivionChargenMenu::open(
        fnv_game::oblivion_chargen::OblivionMenuKind::BirthsignMenu,
        g,
    );
    assert_eq!(menu.commit(g), Ok(true));
    assert_eq!(g.menu, None);
    let pkg = g.evaluate_package(emp).unwrap();
    crate::ai::finish_tes4_package(g, emp, pkg);
    assert_eq!(g.dialogue_actor(), Some(emp));
    while g.skip_response() {}
    if !g.dialogue_choices().is_empty() {
        g.choose(0).unwrap();
        while g.skip_response() {}
    }
    g.end_dialogue();
    for _ in 0..400 {
        g.frames(1);
        if g.quest_state(q).stage() >= 50 {
            break;
        }
    }
    assert_eq!(g.quest_state(q).stage(), 50);
    assert!(g.world.lock_of(gate).unwrap().locked);
    let find = g.evaluate_package(baurus).unwrap();
    crate::ai::finish_tes4_package(g, baurus, find);
    assert_eq!(g.dialogue_actor(), Some(baurus));
    while g.skip_response() {}
    g.end_dialogue();
    let entry = data.quests[&FormId(0x1e723)]
        .stages
        .values()
        .flatten()
        .filter_map(|e| e.log.as_deref())
        .find(|s| s.contains("&sUActnMenumode;"))
        .unwrap();
    assert!(
        !nvf_play::lockpick::help::expand_oblivion_text(entry, None, Some(&g.world))
            .contains("&sUActn")
    );
    assert!(corpse.contains(&FormId(0x24de2)));
    let schema = fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    let actors = fnv_actor::ActorForms::build(&lo, &schema);
    let resolver = fnv_actor::Resolver {
        actors: &actors,
        forms: g.world.forms,
    };
    let look = resolver
        .resolve_wearing(
            g.world.placed.get(actor).unwrap().base,
            actor,
            Some(&corpse),
        )
        .unwrap();
    for id in [FormId(0x24de2), FormId(0x8d755)] {
        assert!(look.parts.iter().any(|p| p.form == id));
    }
    g.cfg.package_interval = Some(1.);
    let escort = g.evaluate_package(guard).unwrap();
    // Model arrival at the authored package location, then let the quest
    // script evaluate the distance to the player and perform the unlock.
    let fnv_game::package::LocationKind::NearReference(Some(marker)) =
        g.package_def(&escort).unwrap().location.unwrap().kind
    else {
        panic!("expected escort location")
    };
    let pos = g.world.placed.get(marker).unwrap().pos;
    for id in [guard, emp, player] {
        g.world.get(id).unwrap().pos = pos;
    }
    crate::ai::finish_tes4_package(g, guard, escort);
    assert_eq!(g.quest_state(q).stage(), 52);
    for _ in 0..400 {
        g.frames(1);
        if g.quest_state(q).stage() >= 54 {
            break;
        }
    }
    assert_eq!(g.quest_state(q).stage(), 54);
    assert!(!g.world.lock_of(gate).unwrap().locked);
    assert_eq!(g.world.item_count(player, torch).unwrap(), 1);
}
use super::{
    cstr, glob_rec, refr_rec, scpt_rec, sub, tes4_grup, tes4_plugin, tes4_rec, SynthCompileEnv,
};
use nvf_play::lockpick::help::expand_oblivion_text;

#[test]
fn t81_translated_settings_and_bindings() {
    use bevy::prelude::KeyCode;
    use nvf_play::bindings::{Bindings, Control, Input};
    let setting = |v: &str| {
        tes4_rec(
            b"GMST",
            4000,
            &[sub(b"EDID", b"sMyCustomKey\0"), sub(b"DATA", &cstr(v))].concat(),
        )
    };
    let base = tes4_plugin("Keys.esm", &[(b"GMST", setting("Initial"))]);
    let header = [
        sub(b"HEDR", &[0; 12]),
        sub(b"MAST", b"Keys.esm\0"),
        sub(b"DATA", &[0; 8]),
    ]
    .concat();
    let patch = [
        tes4_rec(b"TES4", 0, &header),
        tes4_grup(*b"GMST", 0, &setting("Journal local")),
    ]
    .concat();
    let plugins = [
        base,
        fnv_esm::Plugin::parse(&patch, "Local.esp".into()).unwrap(),
    ];
    let script = ScriptState::over_plugins(&plugins);
    let g = &script.rt.as_ref().unwrap().game;
    let mut bindings = Bindings::game_defaults();
    bindings.rebind(Control::MenuMode, Input::Key(KeyCode::KeyP));
    bindings.cast_label = Some("V".to_owned());
    let label = expand_oblivion_text(
        "A & B &sMyCustomKey; &-sMyCustomKey; &sUActnMenumode; &-sUActnMenumode; &sUActnCast; &unknown;",
        Some(&bindings), Some(&g.world),
    );
    assert_eq!(label, "A & B Journal local Journal local P P V &unknown;");
}

#[test]
fn t81_synthetic_menu_and_death_script() {
    let table = fnv_script::FunctionTable::oblivion_builtin().unwrap();
    for (b, name, override_robe) in [(4300u32, "Mantle", false), (8500, "Manteau", true)] {
        let env = SynthCompileEnv(vec![
            ("Progress".into(), b + 1, *b"GLOB"),
            ("Parade".into(), b + 4, *b"CLOT"),
        ]);
        let menu=scpt_rec(b+10,"Course","scn Course\nBegin GameMode\nif Progress == 0\nset Progress to 1\nShowBirthsignMenu\nelseif Progress == 1\nset Progress to 2\nendif\nEnd\n",&table,&env);
        let death = scpt_rec(
            b + 11,
            "Farewell",
            "scn Farewell\nBegin OnDeath\nAddItem Parade 1\nEquipItem Parade\nEnd\n",
            &table,
            &env,
        );
        let armor = |sig: &[u8; 4], id, edid: &str| {
            tes4_rec(
                sig,
                id,
                &[
                    sub(b"EDID", &cstr(edid)),
                    sub(b"FULL", &cstr(name)),
                    sub(b"BMDT", &4u32.to_le_bytes()),
                    sub(b"DATA", &[0; 12]),
                ]
                .concat(),
            )
        };
        let mut fx = [0; 64];
        fx[8..12].copy_from_slice(&(b + 5).to_le_bytes());
        let mut effect = [0; 24];
        effect[..4].copy_from_slice(b"ZZZZ");
        let mut body = [
            sub(b"EDID", b"Visitor\0"),
            sub(b"FULL", &cstr(name)),
            sub(
                b"CNTO",
                &[(b + 3).to_le_bytes(), 1u32.to_le_bytes()].concat(),
            ),
            sub(b"SPLO", &(b + 7).to_le_bytes()),
        ]
        .concat();
        if override_robe {
            body.extend(sub(b"SCRI", &(b + 11).to_le_bytes()));
        }
        let cell = [
            tes4_rec(b"CELL", b + 8, &sub(b"DATA", &[1])),
            tes4_grup(
                (b + 8).to_le_bytes(),
                6,
                &tes4_grup(
                    (b + 8).to_le_bytes(),
                    8,
                    &refr_rec(b"ACHR", b + 9, "Guest", b + 2, [0.; 3]),
                ),
            ),
        ]
        .concat();
        let plugin = tes4_plugin(
            "Wardrobe.esm",
            &[
                (b"GLOB", glob_rec(b + 1, "Progress")),
                (b"SCPT", [menu, death].concat()),
                (
                    b"QUST",
                    tes4_rec(
                        b"QUST",
                        b,
                        &[
                            sub(b"EDID", b"CourseQuest\0"),
                            sub(b"DATA", &[0, 10]),
                            sub(b"SCRI", &(b + 10).to_le_bytes()),
                        ]
                        .concat(),
                    ),
                ),
                (
                    b"BSGN",
                    tes4_rec(
                        b"BSGN",
                        b + 12,
                        &[sub(b"EDID", b"North\0"), sub(b"FULL", &cstr(name))].concat(),
                    ),
                ),
                (
                    b"CLOT",
                    [
                        armor(b"CLOT", b + 3, "Coat"),
                        armor(b"CLOT", b + 4, "Parade"),
                    ]
                    .concat(),
                ),
                (b"ARMO", armor(b"ARMO", b + 5, "Temporary")),
                (
                    b"MGEF",
                    tes4_rec(
                        b"MGEF",
                        b + 6,
                        &[sub(b"EDID", b"ZZZZ\0"), sub(b"DATA", &fx)].concat(),
                    ),
                ),
                (
                    b"SPEL",
                    tes4_rec(
                        b"SPEL",
                        b + 7,
                        &[
                            sub(b"EDID", b"Ward\0"),
                            sub(b"SPIT", &[0; 16]),
                            sub(b"EFID", b"ZZZZ"),
                            sub(b"EFIT", &effect),
                        ]
                        .concat(),
                    ),
                ),
                (b"NPC_", tes4_rec(b"NPC_", b + 2, &body)),
                (b"CELL", cell),
            ],
        );
        let mut plugins = vec![];
        if override_robe {
            plugins.push(tes4_plugin("First.esm", &[]));
        }
        plugins.push(plugin);
        let id = |n: u32| FormId((u32::from(override_robe) << 24) | (b + n));
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let magic = fnv_oblivion::magic::OblivionMagicData::load_from_load_order(&lo).unwrap();
        let mut sc = ScriptState::over_plugins(&plugins);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.new_game();
        g.set_loaded([id(8)].into_iter().collect());
        g.start_quest(id(0));
        for _ in 0..400 {
            g.frames(1);
            if g.menu.is_some() {
                break;
            }
        }
        assert_eq!(g.menu, Some(fnv_game::game::menus::OBL_BIRTHSIGN));
        g.frames(8);
        assert_eq!(g.world.global(id(1)).unwrap(), 1.);
        let mut menu = nvf_play::chargen::OblivionChargenMenu::open(
            fnv_game::oblivion_chargen::OblivionMenuKind::BirthsignMenu,
            g,
        );
        assert_eq!(menu.commit(g), Ok(true));
        g.frames(400);
        assert_eq!(g.world.global(id(1)).unwrap(), 2.);
        let actor = id(9);
        g.world.outfit(actor).unwrap();
        assert!(g.world.equipment(actor).unwrap().contains(&id(3)));
        let mut sim = nvf_play::sim::SimState {
            forms: g.world.forms,
            refs: g.world.placed,
            world: fnv_sim::World::new(g.world.forms, g.world.placed, Default::default()),
        };
        std::mem::swap(&mut sim.world, &mut g.world);
        let added = crate::ai::arm_bound_gear(g, actor, &[id(7)], &[], &magic, &mut sim);
        std::mem::swap(&mut sim.world, &mut g.world);
        assert_eq!(added, 1);
        assert!(g.world.equipment(actor).unwrap().contains(&id(5)));
        assert!(g.kill(actor, None));
        g.run_held_deaths();
        g.frames(3);
        assert_eq!(g.world.item_count(actor, id(5)).unwrap(), 0);
        assert!(g
            .world
            .equipment(actor)
            .unwrap()
            .contains(&id(if override_robe { 4 } else { 3 })));
    }
}
