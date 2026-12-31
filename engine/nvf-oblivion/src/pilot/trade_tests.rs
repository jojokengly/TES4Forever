use super::*;
use fnv_game::oblivion_scripts::GOLD_001;

fn reload(g: &Game<'static>) -> Game<'static> {
    use fnv_game::snapshot_serde::{save_body_from_slice, save_body_to_vec};
    let mut body = fnv_save::SaveBody::new(g.snapshot(), Default::default());
    body.game_kind = fnv_save::SaveGameKind::Oblivion;
    let saved = save_body_from_slice(&save_body_to_vec(&body).unwrap()).unwrap();
    let world =
        fnv_sim::World::restore(g.world.forms, g.world.placed, &g.world.snapshot()).unwrap();
    Game::restore(g.data, world, Default::default(), &saved.game).unwrap()
}

fn installed(check: impl FnOnce(ScriptState)) {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugin =
        fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap();
    let mut state = ScriptState::over_plugins(&[plugin]);
    state.rt.as_mut().unwrap().game.new_game();
    check(state);
}

fn open(w: &mut World, actor: FormId) {
    w.write_message(live_submenus::OpenOblivionSubmenu::Barter {
        actor,
        name: "Marché".into(),
    });
    w.run_system_cached(live_submenus::open_submenus).unwrap();
}

fn trade(w: &mut World, json: &str) -> Result<(), String> {
    let action: Action = serde_json::from_str(json).unwrap();
    assert!(menu_input(&action));
    assert!(!fnv_game::runner::applies_now(&action));
    let mut progress = MenuProgress::default();
    (0..64)
        .find_map(|_| drive_menu(w, &action, &mut progress))
        .expect("stuck trade")
}

#[test]
fn t104_installed_stock() {
    installed(|state| {
        let vendor = FormId(0xc45b8);
        let mut app = scene(state, vendor);
        let w = app.world_mut();
        game(w, |g| {
            g.world
                .add_item(FormId::PLAYER_REF, GOLD_001, 100000)
                .unwrap();
        });
        open(w, vendor);
        trade(w, r#"{"op":"buy_item","item":"Lockpick"}"#).unwrap();
        game(w, |g| {
            assert_eq!(g.world.item_count(FormId(0xc45b7), FormId(10)).unwrap(), 29);
            g.run_query("Begin Function { }\nHouseICAddonsRef.SetOwnership SergiusVerusRef\nHouseICAddonsRef.Enable\nEnd\n",Default::default()).unwrap();
            assert!(g.present(FormId(0x92065)));
            assert!(g.counts_as_owner(FormId(0x1d209), &g.ownership(FormId(0x92065)).unwrap()));
        });
        game(w, |g| {
            g.start_dialogue(FormId(0x1d209), None).unwrap();
            assert_eq!(g.dialogue_actor(), Some(FormId(0x1d209)));
        });
        open(w, FormId(0x1d209));
        for receipt in [
            "StorageArea",
            "Paintings",
            "KitchenArea",
            "FireplaceArea",
            "DiningArea",
        ] {
            trade(
                w,
                &format!(r#"{{"op":"buy_item","item":"HouseIC{receipt}Receipt"}}"#),
            )
            .unwrap_or_else(|e| panic!("{receipt} {e}"));
        }
        barter_exit(w, true);
        game(w, |g| {
            let mut cold = reload(g).world;
            assert_eq!(
                cold.item_count(FormId(0x92065), FormId(0x92023)).unwrap(),
                0
            );
            assert_eq!(
                cold.item_count(FormId::PLAYER_REF, FormId(0x92023))
                    .unwrap(),
                1
            );
        });
    });
}

#[test]
fn t104_installed_door() {
    installed(|mut state| {
        let g = &mut state.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.);
        let actor = FormId(0x359c0);
        let door = FormId(0x30629);
        let twin = FormId(0x33e27);
        g.world.advance_to_hour(12.2).unwrap();
        let pkg = FormId(0x294ae);
        assert_eq!(g.select_package(actor), Some(pkg));
        g.set_loaded([g.cell_of(twin).unwrap()].into_iter().collect());
        g.choose_packages_now();
        assert_eq!(g.extra[&actor].current_package, Some(pkg));
        assert!(g.door_has_activate_block(door));
        assert_eq!(g.world.lock_source(twin), door);
        for id in [door, twin] {
            assert!(!g.world.lock_of(id).unwrap().locked);
        }
        g.world.lock(door, None).unwrap();
        assert_eq!(g.sync_resident_package(actor), Some(pkg));
        let cold = reload(g).world;
        assert!(!cold.lock_of(twin).unwrap().locked);
    });
}

#[test]
fn t104_installed_trespass() {
    installed(|mut state| {
        let g = &mut state.rt.as_mut().unwrap().game;
        let cell = FormId(0x280b0);
        let actor = FormId(0x280fa);
        let player = FormId::PLAYER_REF;
        g.world.get(actor).unwrap().cell = Some(cell);
        g.world.get(player).unwrap().cell = Some(cell);
        g.crimes.locked_entry_cell = Some(cell);
        assert!(g.trespass_cell().is_some());
        let info = FormId(0x29206);
        let c = &g.data.infos[&info].conditions;
        assert_eq!(c[0].function, 145);
        assert!(!g.can_say(actor, Some(player), info));
        assert!(g.conditions_pass(&c[..1], Some(actor), Some(player), "ordinary condition"));
        g.forms.cell_owners.insert(cell, FormId(0x280c9));
        assert!(g.can_say(actor, Some(player), info));
    });
}

#[test]
fn t104_installed_sell() {
    installed(|state| {
        let fence = FormId(0x36285);
        let mut app = scene(state, fence);
        let w = app.world_mut();
        let player = FormId::PLAYER_REF;
        let item = FormId(10);
        let before = game(w, |g| {
            g.world.add_item(player, item, 2).unwrap();
            assert!(g.player_transferred_theft(None, Some(FormId(0xc45b7)), item, 2));
            g.world.item_count(player, GOLD_001).unwrap()
        });
        open(w, FormId(0xc45b8));
        let op = r#"{"op":"sell_item","item":"Lockpick","count":2}"#;
        assert!(trade(w, op).is_err());
        assert!(w.resource::<OblivionSubmenuOverlay>().active.is_none());
        game(w, |g| {
            g.start_dialogue(fence, None).unwrap();
            assert_eq!(g.dialogue_actor(), Some(fence));
        });
        open(w, fence);
        trade(w, op).unwrap();
        barter_exit(w, true);
        game(w, |g| {
            let paid = g.world.item_count(player, GOLD_001).unwrap() - before;
            assert!(paid > 0);
            assert_eq!(g.oblivion_scripts.amount_sold_stolen, paid);
            assert!(!g.oblivion_scripts.stolen_items.contains_key(&item));
            let mut cold = reload(g);
            use fnv_game::cond::{Cmp, Condition, Operand, RunOn};
            let gate = Condition {
                cmp: Cmp::Eq,
                or: false,
                run_on: RunOn::Subject,
                function: fnv_script::oblivion::CTDA_GET_AMOUNT_SOLD_STOLEN,
                params: vec![],
                rhs: Operand::Value(f64::from(paid)),
            };
            assert!(cold.conditions_pass(&[gate], Some(player), None, "sale"));
            assert_eq!(cold.oblivion_scripts.amount_sold_stolen, paid);
        });
    });
}

fn store(id: u32, title: &str, override_mask: Option<u32>, flags: u32) -> App {
    let f = |n: u32| (id + n).to_le_bytes();
    let actor = |mask: u32| {
        tes4_rec(
            b"NPC_",
            id,
            &[
                sub(b"EDID", &cstr(title)),
                sub(
                    b"AIDT",
                    &[[5, 50, 50, 100], mask.to_le_bytes(), [0; 4]].concat(),
                ),
                sub(b"PKID", &f(8)),
            ]
            .concat(),
        )
    };
    let door = |n: u32, other: u32| {
        tes4_rec(
            b"REFR",
            id + n,
            &[
                sub(b"NAME", &f(5)),
                sub(b"XOWN", &f(0)),
                sub(b"XTEL", &[f(other).as_slice(), &[0; 24]].concat()),
                sub(b"XLOC", &[20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
                sub(b"DATA", &[0; 24]),
            ]
            .concat(),
        )
    };
    let cell = |n: u32, refs: Vec<u8>| {
        [
            tes4_rec(
                b"CELL",
                id + n,
                &[sub(b"DATA", &[1]), sub(b"XOWN", &f(0))].concat(),
            ),
            tes4_grup(f(n), 6, &tes4_grup(f(n), 8, &refs)),
        ]
        .concat()
    };
    let stock = tes4_rec(
        b"REFR",
        id + 4,
        &[
            sub(b"NAME", &f(3)),
            sub(b"XOWN", &f(0)),
            sub(b"DATA", &[0; 24]),
        ]
        .concat(),
    );
    let mut condition = [0; 24];
    condition[0] = 2;
    condition[4..8].copy_from_slice(&1f32.to_le_bytes());
    condition[8] = 145;
    let mut plugins = vec![tes4_plugin(
        "Store.esm",
        &[
            (
                b"NPC_",
                [
                    actor(1024),
                    tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Visitor\0")),
                ]
                .concat(),
            ),
            (
                b"MISC",
                [
                    tes4_rec(b"MISC", id + 2, &sub(b"EDID", b"Token\0")),
                    tes4_rec(b"MISC", GOLD_001.0, &sub(b"EDID", b"Currency\0")),
                ]
                .concat(),
            ),
            (
                b"QUST",
                tes4_rec(
                    b"QUST",
                    id + 11,
                    &[sub(b"EDID", b"Conversation\0"), sub(b"DATA", &[1, 10])].concat(),
                ),
            ),
            (
                b"DIAL",
                [
                    tes4_rec(
                        b"DIAL",
                        id + 12,
                        &[sub(b"EDID", b"Notice\0"), sub(b"DATA", &[0])].concat(),
                    ),
                    tes4_grup(
                        f(12),
                        7,
                        &tes4_rec(
                            b"INFO",
                            id + 13,
                            &[
                                sub(b"DATA", &[0; 3]),
                                sub(b"QSTI", &f(11)),
                                sub(b"TRDT", &[0; 16]),
                                sub(b"NAM1", b"Prive\0"),
                                sub(b"CTDA", &condition),
                            ]
                            .concat(),
                        ),
                    ),
                ]
                .concat(),
            ),
            (
                b"CONT",
                tes4_rec(
                    b"CONT",
                    id + 3,
                    &[
                        sub(b"DATA", &[2, 0, 0, 0, 0]),
                        sub(b"CNTO", &[f(2), 2u32.to_le_bytes()].concat()),
                    ]
                    .concat(),
                ),
            ),
            (b"DOOR", tes4_rec(b"DOOR", id + 5, &sub(b"EDID", b"Gate\0"))),
            (
                b"PACK",
                tes4_rec(
                    b"PACK",
                    id + 8,
                    &[
                        sub(b"PKDT", &[flags.to_le_bytes(), [5, 0, 0, 0]].concat()),
                        sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]),
                    ]
                    .concat(),
                ),
            ),
            (
                b"CELL",
                [
                    cell(
                        9,
                        [
                            stock,
                            door(6, 7),
                            refr_rec(b"ACHR", id + 1, title, id, [0.; 3]),
                            refr_rec(
                                b"ACHR",
                                FormId::PLAYER_REF.0,
                                "PlayerRef",
                                FormId::PLAYER_BASE.0,
                                [0.; 3],
                            ),
                        ]
                        .concat(),
                    ),
                    cell(10, door(7, 6)),
                ]
                .concat(),
            ),
        ],
    )];
    if let Some(mask) = override_mask {
        let mut header = tes4_header()[20..].to_vec();
        header.extend(sub(b"MAST", b"Store.esm\0"));
        header.extend(sub(b"DATA", &[0; 8]));
        plugins.push(
            fnv_esm::Plugin::parse(
                &[
                    tes4_rec(b"TES4", 0, &header),
                    tes4_grup(*b"NPC_", 0, &actor(mask)),
                ]
                .concat(),
                "Patch.esp".into(),
            )
            .unwrap(),
        );
    }
    let mut state = ScriptState::over_plugins(&plugins);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.cfg.package_interval = Some(1.);
    g.world.add_item(FormId::PLAYER_REF, GOLD_001, 500).unwrap();
    scene(state, FormId(id + 1))
}

#[test]
fn t104_owned_stock_controls() {
    for (id, title, mask) in [
        (5000, "Tienda", None),
        (8000, "Bazaar", Some(1024)),
        (9110, "Vendeur", Some(8)),
    ] {
        let mut app = store(id, title, mask, 0);
        let w = app.world_mut();
        let actor = FormId(id + 1);
        let stock = FormId(id + 4);
        let buy = r#"{"op":"buy_item","item":"Token"}"#;
        open(w, actor);
        assert_eq!(trade(w, buy).is_ok(), mask != Some(8));
        game(w, |g| {
            assert_eq!(
                g.world.item_count(stock, FormId(id + 2)).unwrap(),
                if mask == Some(8) { 2 } else { 1 }
            );
            g.world.set_enabled(stock, false).unwrap();
        });
        open(w, actor);
        assert!(trade(w, buy).is_err());
        assert!(w.resource::<OblivionSubmenuOverlay>().active.is_none());
        game(w, |g| {
            g.world.set_enabled(stock, true).unwrap();
            g.world.get(stock).unwrap().extra.owner = Some(FormId::PLAYER_BASE);
        });
        open(w, actor);
        assert!(trade(w, buy).is_err());
    }
}

#[test]
fn t104_twin_controls() {
    for flags in [0, 256, 64] {
        let id = 7100 + flags;
        let mut app = store(id, "Residente", None, flags);
        game(app.world_mut(), |g| {
            assert_eq!(
                g.sync_resident_package(FormId(id + 1)),
                Some(FormId(id + 8))
            );
            for leaf in [6, 7] {
                assert_eq!(
                    g.world.lock_of(FormId(id + leaf)).unwrap().locked,
                    flags == 0,
                    "flags {flags} leaf {leaf}"
                );
            }
        });
    }
}

#[test]
fn t104_speaker_controls() {
    for id in [4900, 6700] {
        let mut app = store(id, "Vendedor", None, 0);
        game(app.world_mut(), |g| {
            let cell = FormId(id + 9);
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
            g.forms.public_cells.insert(cell, false);
            g.start_quest(FormId(id + 11));
            let check = |g: &mut Game<'_>| {
                g.can_say(FormId(id + 1), Some(FormId::PLAYER_REF), FormId(id + 13))
            };
            assert!(check(g));
            g.forms.cell_owners.insert(cell, FormId(id + 90));
            assert!(!check(g));
            assert!(g.trespass_cell().is_some());
        });
    }
}

#[test]
fn t104_ordinary_sales_and_quantity_refusals() {
    let mut app = store(8100, "Mercado", None, 0);
    let w = app.world_mut();
    let actor = FormId(8101);
    let token = FormId(8102);
    let player = FormId::PLAYER_REF;
    game(w, |g| {
        g.world.add_item(player, token, 2).unwrap();
    });
    for n in [0, 3] {
        open(w, actor);
        assert!(trade(
            w,
            &format!(r#"{{"op":"sell_item","item":"Token","count":{n}}}"#)
        )
        .is_err());
        assert!(w.resource::<OblivionSubmenuOverlay>().active.is_none());
    }
    open(w, actor);
    trade(w, r#"{"op":"sell_item","editor_id":"Token"}"#).unwrap();
    game(w, |g| {
        assert_eq!(g.world.item_count(player, token).unwrap(), 1);
        assert_eq!(g.world.item_count(actor, token).unwrap(), 1);
        assert_eq!(g.oblivion_scripts.amount_sold_stolen, 0);
        assert!(g.world.item_count(player, GOLD_001).unwrap() > 500);
    });
    barter_exit(w, false);
}

fn barter_exit(w: &mut World, click: bool) {
    use nvf_play::{ExternalModalOverlay, PlayState};
    let action = Action::CloseMenus {};
    w.insert_resource(NextState::<PlayState>::Unchanged);
    w.run_system_cached(live_submenus::sync_submenu_play_state)
        .unwrap();
    assert!(w.resource::<ExternalModalOverlay>().0);
    assert!(crate::pilot::close_barter_input(&action, w.get_resource()));
    if click {
        assert_eq!(
            drive_menu(w, &action, &mut MenuProgress::default()),
            Some(Ok(()))
        );
        assert!(w.resource::<OblivionSubmenuOverlay>().active.is_none());
    }
    // Simulate the parent state transition after Goodbye with and without
    // a preceding Exit click. Neither may reacquire Menu on the next tick.
    game(w, |g| {
        g.end_dialogue();
        assert!(g.dialogue.is_none());
    });
    w.insert_resource(State::new(PlayState::Playing));
    for _ in 0..2 {
        w.run_system_cached(live_submenus::sync_submenu_play_state)
            .unwrap();
        assert!(!w.resource::<ExternalModalOverlay>().0);
        assert!(w.resource::<OblivionSubmenuOverlay>().active.is_none());
        assert!(!matches!(
            *w.resource::<NextState<PlayState>>(),
            NextState::Pending(PlayState::Menu)
        ));
    }
}

#[test]
fn t112_standalone_barter_keeps_its_modal() {
    use nvf_play::{ExternalModalOverlay, PlayState};
    let mut app = store(6800, "Comptoir", None, 0);
    let w = app.world_mut();
    w.insert_resource(State::new(PlayState::Playing));
    w.insert_resource(NextState::<PlayState>::Unchanged);
    open(w, FormId(6801));
    w.run_system_cached(live_submenus::sync_submenu_play_state)
        .unwrap();
    assert!(w.resource::<ExternalModalOverlay>().0);
    assert!(!crate::pilot::close_barter_input(
        &Action::CloseMenus {},
        w.get_resource()
    ));
    assert!(matches!(
        *w.resource::<NextState<PlayState>>(),
        NextState::Pending(PlayState::Menu)
    ));
}

#[test]
fn t111_dispatch() {
    installed(|mut state| {
        let g = &mut state.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.);
        let a = FormId(0x26d9c);
        let q = FormId(0x35ca8);
        g.start_quest(q);
        g.world.advance_to_hour(9.25).unwrap();
        let cell = FormId(0x1bcf6);
        g.set_actor_place(a, Some(cell), [27826., 68830., 3608.], 0.)
            .unwrap();
        g.set_loaded([cell].into_iter().collect());
        let orig = g.evaluate_package(a);
        assert_eq!(orig, Some(FormId(0x26dc5)));
        assert_eq!(g.package_held(a), Some("must reach location"));
        g.extra.entry(a).or_default().package_due = Some(g.time + 100.);
        g.world.advance_to_hour(12.94).unwrap();
        assert!(g.set_stage(q, 90));
        assert_eq!(g.extra[&a].package_due, Some(g.time));
        g.tick();
        assert_eq!(g.extra[&a].current_package, Some(FormId(0x363d4)));
        assert_eq!(g.update_package(a), Some(FormId(0x363d4)));
    });
}
#[test]
fn t111_pick() {
    installed(|mut state| {
        let g = &mut state.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.);
        let actor = FormId(0xbc87);
        let door = FormId(0x308d8);
        let twin = FormId(0x3094b);
        let inside = g.cell_of(twin).unwrap();
        let outside = g.cell_of(door).unwrap();
        g.world.advance_to_hour(0.5).unwrap();
        g.set_loaded([inside].into_iter().collect());
        g.choose_packages_now();
        g.world.advance_to_hour(18.8).unwrap();
        g.sync_resident_package(actor);
        assert_eq!(g.extra[&actor].current_package, Some(FormId(0xa2f9)));
        assert_eq!(g.world.lock_source(door), twin);
        assert!(g.world.lock_of(door).unwrap().locked);
        g.package_goal_met(actor);
        fnv_game::lockpick::opened(g, door, fnv_game::lockpick::Level::Average, true);
        assert!(!g.world.lock_of(twin).unwrap().locked);
        g.set_loaded([outside].into_iter().collect());
        g.choose_packages_now();
        g.set_loaded([inside].into_iter().collect());
        g.sync_resident_package(actor);
        assert!(!g.world.lock_of(door).unwrap().locked);
        let mut cold = reload(g);
        cold.cfg.package_interval = Some(1.);
        cold.set_loaded([inside].into_iter().collect());
        cold.sync_resident_package(actor);
        cold.package_goal_met(actor);
        assert!(!cold.world.lock_of(door).unwrap().locked);
        // A genuinely new sleep shift must retain its lock action.
        cold.evaluate_package(actor);
        cold.world.advance_to_hour(0.5).unwrap();
        assert_eq!(cold.evaluate_package(actor), Some(FormId(0xa2f9)));
        assert!(cold.world.lock_of(door).unwrap().locked);
    });
}

#[test]
fn t111_priority_controls() {
    for (base, name, override_stage, hold) in [
        (8000u32, "Guide", 10u16, 2u32),
        (19000, "Gardien", 20, 2),
        (31000, "Guia", 10, 6),
    ] {
        let id = |n| FormId(base + n);
        let actor = id(1);
        let quest = id(2);
        let patrol = id(3);
        let dispatch = id(4);
        let room = id(5);
        let mut npc = sub(b"FULL", &cstr(name));
        for pkg in [dispatch, patrol] {
            npc.extend(sub(b"PKID", &pkg.0.to_le_bytes()));
        }
        let pack = |required: u16| {
            let mut data = sub(b"PKDT", &[4, 0, 0, 0, 0, 0, 0, 0]);
            data.extend(sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]));
            data.extend(sub(
                b"PTDT",
                &[
                    [0; 4],
                    FormId::PLAYER_REF.0.to_le_bytes(),
                    160u32.to_le_bytes(),
                ]
                .concat(),
            ));
            data.extend(sub(
                b"CTDA",
                &[
                    [0; 4],
                    (required as f32).to_le_bytes(),
                    58u32.to_le_bytes(),
                    quest.0.to_le_bytes(),
                    [0; 4],
                    [0; 4],
                ]
                .concat(),
            ));
            tes4_rec(b"PACK", dispatch.0, &data)
        };
        let mut cells = tes4_rec(b"CELL", room.0, &sub(b"DATA", &[1]));
        cells.extend(tes4_grup(
            room.0.to_le_bytes(),
            6,
            &tes4_grup(
                room.0.to_le_bytes(),
                9,
                &refr_rec(b"ACHR", actor.0, name, base, [0.; 3]),
            ),
        ));
        let quest_rec = tes4_rec(
            b"QUST",
            quest.0,
            &[
                sub(b"EDID", b"Visit\0"),
                sub(b"DATA", &[0, 10]),
                sub(b"INDX", &10u16.to_le_bytes()),
                sub(b"QSDT", &[0]),
            ]
            .concat(),
        );
        let wander = tes4_rec(
            b"PACK",
            patrol.0,
            &[
                sub(b"PKDT", &[hold.to_le_bytes(), [5, 0, 0, 0]].concat()),
                sub(b"PSDT", &[255, 255, 0, 255, 0, 0, 0, 0]),
            ]
            .concat(),
        );
        let mut header = tes4_header()[20..].to_vec();
        header.extend(sub(b"MAST", b"Schedule.esm\0"));
        header.extend(sub(b"DATA", &[0; 8]));
        let plugins = [
            tes4_plugin(
                "Schedule.esm",
                &[
                    (b"NPC_", tes4_rec(b"NPC_", base, &npc)),
                    (b"PACK", [pack(10), wander].concat()),
                    (b"QUST", quest_rec),
                    (b"CELL", cells),
                ],
            ),
            fnv_esm::Plugin::parse(
                &[
                    tes4_rec(b"TES4", 0, &header),
                    tes4_grup(*b"PACK", 0, &pack(override_stage)),
                ]
                .concat(),
                "Override.esp".into(),
            )
            .unwrap(),
        ];
        let mut state = ScriptState::over_plugins(&plugins);
        let g = &mut state.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(10.);
        g.set_loaded([room].into_iter().collect());
        assert_eq!(g.evaluate_package(actor), Some(patrol));
        g.extra.entry(actor).or_default().package_due = Some(g.time + 100.);
        assert!(g.set_stage(quest, 10));
        assert_eq!(g.extra[&actor].package_due, Some(g.time));
        g.tick();
        let expected = if override_stage == 10 && hold == 2 {
            dispatch
        } else {
            patrol
        };
        assert_eq!(g.extra[&actor].current_package, Some(expected));
        assert_eq!(reload(g).extra[&actor].current_package, Some(expected));
    }
}

#[test]
fn t111_pick_visit_and_return() {
    use fnv_game::ai::AiPhase;
    for (id, title) in [(5700, "Habitant"), (14000, "Vecino")] {
        let mut app = store(id, title, None, 0x20);
        game(app.world_mut(), |g| {
            let a = FormId(id + 1);
            let door = FormId(id + 6);
            let other = FormId(id + 7);
            g.sync_resident_package(a);
            g.package_goal_met(a);
            fnv_game::lockpick::opened(g, door, fnv_game::lockpick::Level::Easy, true);
            let mut cold = reload(g);
            cold.cfg.package_interval = Some(1.);
            cold.sync_resident_package(a);
            cold.package_goal_met(a);
            assert!(!cold.world.lock_of(door).unwrap().locked);
            assert!(cold.world.lock_of(other).unwrap().locked);
            cold.set_ai_phase(a, Some(AiPhase::Travelling));
            cold.set_ai_phase(a, Some(AiPhase::There));
            assert!(cold.world.lock_of(door).unwrap().locked);
        });
    }
}

#[test]
fn t114_installed_merchant() {
    installed(|state| {
        let fence = FormId(0x36285);
        let mut app = scene(state, fence);
        let w = app.world_mut();
        let player = FormId::PLAYER_REF;
        let item = FormId(0xd7f);
        game(w, |g| {
            g.world.add_item(player, item, 2).unwrap();
            assert!(g.player_transferred_theft(None, Some(FormId(0xc45b7)), item, 2));
            g.start_dialogue(fence, None).unwrap();
        });
        open(w, fence);
        trade(w, r#"{"op":"sell_item","editor_id":"WeapIronBattleAxe"}"#).unwrap();
        trade(w, r#"{"op":"sell_item","name":"Iron Battleaxe"}"#).unwrap();
        game(w, |g| {
            assert!(g.oblivion_scripts.amount_sold_stolen > 0);
            assert_eq!(g.world.item_count(player, item).unwrap(), 0);
        });
        let missing = trade(w, r#"{"op":"sell_item","editor_id":"WeapIronBattleAxe"}"#);
        assert!(missing.unwrap_err().contains("carried 0"));
    });
}

#[test]
fn t114_remapped_sale_respects_service_override() {
    for (id, title, mask) in [
        (5100, "Tienda", None),
        (8190, "Mercado", Some(1024)),
        (9200, "Vendeur", Some(8)),
    ] {
        let mut app = store(id, title, mask, 0);
        let w = app.world_mut();
        let item = FormId(id + 2);
        game(w, |g| {
            g.world.add_item(FormId::PLAYER_REF, item, 1).unwrap();
        });
        open(w, FormId(id + 1));
        let allowed = mask != Some(8);
        let result = trade(w, r#"{"op":"sell_item","editor_id":"Token"}"#);
        assert_eq!(result.is_ok(), allowed, "{result:?}");
        game(w, |g| {
            assert_eq!(
                g.world.item_count(FormId::PLAYER_REF, item).unwrap(),
                i32::from(!allowed)
            );
        });
    }
}

#[test]
fn t117_installed_book() {
    installed(|state| {
        let vendor = FormId(0x1d158);
        let mut app = scene(state, vendor);
        let w = app.world_mut();
        game(w, |g| {
            g.start_quest(FormId(0x22e5a));
            g.set_stage(FormId(0x22e5a), 30);
            g.world
                .add_item(FormId::PLAYER_REF, GOLD_001, 100000)
                .unwrap();
        });
        open(w, vendor);
        // A one-row viewport cannot advance by reselecting its last row.
        use bevy::input::mouse::MouseWheel;
        w.init_resource::<Messages<MouseWheel>>();
        w.spawn(bevy::window::PrimaryWindow);
        let action: Action =
            serde_json::from_str(r#"{"op":"buy_item","item":"0x00022E65"}"#).unwrap();
        let mut progress = MenuProgress::default();
        let mut controls = w.query::<(&SubmenuAction, &mut ComputedNode)>();
        for (action, mut node) in controls.iter_mut(w) {
            if matches!(action,SubmenuAction::BarterSelect(i) if *i>0) {
                node.size = Vec2::ZERO;
            }
        }
        assert!(drive_menu(w, &action, &mut progress).is_none());
        assert_eq!(w.resource::<Messages<MouseWheel>>().len(), 1);
        for (action, mut node) in controls.iter_mut(w) {
            if matches!(action, SubmenuAction::BarterSelect(_)) {
                node.size = Vec2::splat(20.);
            }
        }
        trade(w, r#"{"op":"buy_item","item":"0x00022E65"}"#).unwrap();
        game(w, |g| {
            assert_eq!(
                g.world
                    .item_count(FormId::PLAYER_REF, FormId(0x22e65))
                    .unwrap(),
                1
            );
            assert_eq!(
                g.world
                    .item_count(FormId(0x37cd6), FormId(0x22e65))
                    .unwrap(),
                0
            );
            assert!(g.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap() < 100000);
        });
    });
}

#[test]
fn t117_hex_preserves_authority_and_funds() {
    for (id, mask, funds, expected) in [
        (7200, Some(1024), true, true),
        (7550, Some(8), true, false),
        (8410, None, false, false),
    ] {
        let mut app = store(id, "Échoppe", mask, 0);
        let w = app.world_mut();
        let stock = FormId(id + 4);
        let item = FormId(id + 2);
        game(w, |g| {
            if !funds {
                g.world
                    .remove_item(FormId::PLAYER_REF, GOLD_001, 500)
                    .unwrap();
            }
        });
        open(w, FormId(id + 1));
        let action = format!(r#"{{"op":"buy_item","item":"0x{:08X}"}}"#, item.0);
        assert_eq!(trade(w, &action).is_ok(), expected);
        game(w, |g| {
            assert_eq!(
                g.world.item_count(stock, item).unwrap(),
                if expected { 1 } else { 2 }
            );
            assert_eq!(
                g.world.item_count(FormId::PLAYER_REF, item).unwrap(),
                i32::from(expected)
            );
        });
    }
}

#[test]
fn t119_installed_arrest() {
    use crate::ai::*;
    use fnv_game::oblivion_systems::*;
    installed(|mut script| {
        let g = &mut script.rt.as_mut().unwrap().game;
        let player = FormId::PLAYER_REF;
        let home = FormId(0x35295);
        let at = [2306.03, 1888.88, 7003.82];
        let p = g.world.get(player).unwrap();
        p.cell = Some(home);
        p.pos = at;
        g.set_loaded([home].into_iter().collect());
        // Exercise the common TES4 header on the winning inventory records.
        for sig in [
            *b"BOOK", *b"KEYM", *b"MISC", *b"ARMO", *b"WEAP", *b"AMMO", *b"CLOT", *b"INGR",
            *b"SLGM", *b"ALCH",
        ] {
            assert!(
                g.world
                    .forms
                    .sigs
                    .iter()
                    .any(|(&id, &ty)| ty == sig && g.world.forms.is_quest_item(id)),
                "{sig:?}"
            );
        }
        let item = FormId(0x34875);
        let ordinary = FormId(10);
        assert!(g.world.is_quest_item(item));
        for (base, count) in [(item, 1), (ordinary, 3)] {
            g.world.add_item(player, base, count).unwrap();
            record_stolen_item(g, base, count);
        }
        let before = g.world.item_count(player, ordinary).unwrap();
        g.world.add_item(player, GOLD_001, 10).unwrap();
        g.oblivion_scripts.crime_gold = 5;
        let far = FormId(0x2d9a);
        let mut state = OblivionAiSystemState {
            player_cell_id: home.0,
            player_pos: at,
            ..default()
        };
        state.npcs.insert(
            far,
            OblivionNpcAiState {
                form_id: far,
                is_guard: true,
                cell_id: 0x2db99,
                ..default()
            },
        );
        let guard = commit_interior_crime_alarm_guard(g, &mut state, home.0, [2292., 1798., 7085.])
            .unwrap();
        let jail = resolve_jail_destination(g).unwrap();
        let exit = resolve_prison_exterior_destination(g).unwrap();
        let result = resolve_arrest(g, guard, ArrestChoice::PayGold, 50, &[], 1);
        let kept = g.world.item_count(player, item).unwrap();
        eprintln!("guard {guard:?} jail {jail:?} exit {exit:?} kept {kept} {result:?}");
        assert_eq!(guard, FormId(0x9c5b));
        assert_ne!(guard, far);
        assert_eq!(g.cell_of(far), Some(FormId(0x2db99)));
        assert_eq!(jail.0, FormId(0x2c17c));
        let tp = g
            .world
            .placed
            .get(FormId(0x9316e))
            .unwrap()
            .teleport
            .unwrap();
        assert_eq!(exit.1, tp.pos);
        assert_eq!(g.world.placed.world_of(exit.0), Some(FormId(0x2c10e)));
        assert_eq!(kept, 1);
        assert_eq!(g.world.item_count(player, ordinary).unwrap(), before - 3);
        assert_eq!(g.oblivion_world.evidence_chest.count(item), 0);
        assert_eq!(g.oblivion_world.evidence_chest.count(ordinary), 3);
        assert!(matches!(
            result,
            ArrestOutcome::PaidFine {
                gold_paid: 5,
                stolen_confiscated: 1,
                ..
            }
        ));
        let mut cold = reload(g);
        assert_eq!(cold.world.item_count(player, item).unwrap(), 1);
        assert_eq!(cold.oblivion_world.stolen_inventory.count(item), 1);
        assert_eq!(cold.oblivion_scripts.stolen_items[&item], 1);
        assert_eq!(confiscate_stolen_to_evidence(&mut cold), 0);
        cold.world.set_quest_object(item, false);
        assert_eq!(confiscate_stolen_to_evidence(&mut cold), 1);
    });
}

#[test]
fn t119_jail_respects_record_and_runtime_protection() {
    use fnv_game::oblivion_systems::*;
    for (base, name, flag) in [(7100u32, "Livre", true), (21200, "Kleid", false)] {
        let mut header = tes4_header()[20..].to_vec();
        header.extend(sub(b"MAST", b"Clothes.esm\0"));
        header.extend(sub(b"DATA", &[0; 8]));
        let record = |protect: bool| {
            let mut r = tes4_rec(b"CLOT", base, &sub(b"FULL", &cstr(name)));
            if protect {
                r[8..12].copy_from_slice(&0x400u32.to_le_bytes());
            }
            r
        };
        let mut light_data = [0; 32];
        light_data[12] = 2; // portable
        let mut light = tes4_rec(b"LIGH", base + 2, &sub(b"DATA", &light_data));
        light[8..12].copy_from_slice(&0x400u32.to_le_bytes());
        let plugins = [
            tes4_plugin(
                "Clothes.esm",
                &[
                    (
                        b"NPC_",
                        tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"FULL", b"Traveler\0")),
                    ),
                    (b"CLOT", record(!flag)),
                    (b"LIGH", light),
                    (
                        b"CELL",
                        [
                            tes4_rec(b"CELL", base + 1, &sub(b"DATA", &[1])),
                            tes4_grup(
                                (base + 1).to_le_bytes(),
                                6,
                                &tes4_grup(
                                    (base + 1).to_le_bytes(),
                                    8,
                                    &refr_rec(
                                        b"ACHR",
                                        FormId::PLAYER_REF.0,
                                        "TravelerRef",
                                        FormId::PLAYER_BASE.0,
                                        [0.; 3],
                                    ),
                                ),
                            ),
                        ]
                        .concat(),
                    ),
                ],
            ),
            fnv_esm::Plugin::parse(
                &[
                    tes4_rec(b"TES4", 0, &header),
                    tes4_grup(*b"CLOT", 0, &record(flag)),
                ]
                .concat(),
                "Patch.esp".into(),
            )
            .unwrap(),
        ];
        let mut script = ScriptState::over_plugins(&plugins);
        let g = &mut script.rt.as_mut().unwrap().game;
        let id = FormId(base);
        assert_eq!(g.world.is_quest_item(id), flag);
        assert!(g.world.is_quest_item(FormId(base + 2)));
        let p = FormId::PLAYER_REF;
        g.world.add_item(p, id, 2).unwrap();
        record_stolen_item(g, id, 1);
        g.world.set_quest_object(id, true);
        g.oblivion_scripts.crime_gold = 5;
        send_player_to_jail(g, 1);
        assert_eq!(g.world.item_count(p, id).unwrap(), 2);
        assert_eq!(g.oblivion_world.evidence_chest.count(id), 0);
        g.world.set_quest_object(id, false);
        assert_eq!(confiscate_stolen_to_evidence(g), 1);
        assert_eq!(g.world.item_count(p, id).unwrap(), 1);
        assert_eq!(g.oblivion_world.evidence_chest.count(id), 1);
    }
}

#[test]
fn t124_installed_book() {
    use fnv_game::runner;
    let spec = serde_json::json!({"format":"fnv.script.actions/1","actions":[{"op":"use_item","item":"0x00022E65","read":true}]});
    let chain = runner::parse_input_value(&spec).unwrap();
    installed(|mut script| {
        let g = &mut script.rt.as_mut().unwrap().game;
        let player = FormId::PLAYER_REF;
        let book = FormId(0x22e65);
        let quest = FormId(0x22e5a);
        g.cfg.answer_ok_boxes = true;
        g.start_quest(quest);
        g.set_stage(quest, 40);
        g.world.add_item(player, book, 1).unwrap();
        runner::apply_now(g, &mut Default::default(), &chain.actions[0]).unwrap();
        assert_eq!(g.quest_state(quest).stage(), 50);
        assert_eq!(g.world.item_count(player, book).unwrap(), 1);
        assert_eq!(g.open_book.as_ref().unwrap().book, book);
    });
}

#[test]
fn t124_inventory_book_winning_record() {
    for (id, title) in [(0x7100u32, "Guide"), (0x8900, "Manuel")] {
        let book = |name: &str| {
            tes4_rec(
                b"BOOK",
                id,
                &[
                    sub(b"EDID", b"Manual\0"),
                    sub(b"FULL", &cstr(name)),
                    sub(b"DESC", b"abc\0"),
                ]
                .concat(),
            )
        };
        let p = FormId::PLAYER_REF;
        let cell = (id + 1).to_le_bytes();
        let base = tes4_plugin(
            "Library.esm",
            &[
                (b"BOOK", book("Original")),
                (
                    b"NPC_",
                    tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Visitor\0")),
                ),
                (
                    b"CELL",
                    [
                        tes4_rec(b"CELL", id + 1, &sub(b"DATA", &[1])),
                        tes4_grup(
                            cell,
                            6,
                            &tes4_grup(
                                cell,
                                8,
                                &refr_rec(
                                    b"ACHR",
                                    p.0,
                                    "PlayerRef",
                                    FormId::PLAYER_BASE.0,
                                    [0.; 3],
                                ),
                            ),
                        ),
                    ]
                    .concat(),
                ),
            ],
        );
        let mut header = tes4_header()[20..].to_vec();
        header.extend(sub(b"MAST", b"Library.esm\0"));
        header.extend(sub(b"DATA", &[0; 8]));
        let patch = fnv_esm::Plugin::parse(
            &[
                tes4_rec(b"TES4", 0, &header),
                tes4_grup(*b"BOOK", 0, &book(title)),
            ]
            .concat(),
            "Locale.esp".into(),
        )
        .unwrap();
        let mut script = ScriptState::over_plugins(&[base, patch]);
        let g = &mut script.rt.as_mut().unwrap().game;
        let book = FormId(id);
        assert!(g.read_inventory_book(book).is_err());
        assert!(g.read_inventory_book(FormId(id + 2)).is_err());
        g.world.add_item(p, book, 1).unwrap();
        g.read_inventory_book(book).unwrap();
        assert!(g.read_inventory_book(book).is_err());
        let reader = g.open_book.as_ref().unwrap();
        assert_eq!(reader.title, title);
        assert!(!reader.can_take);
        assert_eq!(g.world.item_count(p, book).unwrap(), 1);
    }
}

mod merchant_a1 {
    use super::*;
    use crate::oblivion_menu::live_submenus::{ActiveOblivionSubmenu, BarterLive};
    use crate::same_cell_door_drop_tests::tes4_plugin as plugin;

    fn stats(skill: u8, health: u16, luck: u8) -> Vec<u8> {
        let mut data = vec![0; 33];
        data[17] = skill;
        data[21..23].copy_from_slice(&health.to_le_bytes());
        data[32] = luck;
        data
    }

    fn vendor(id: u32, label: &str, data: &[u8], stock: bool) -> Vec<u8> {
        let mut acbs = [0; 16];
        acbs[8..10].copy_from_slice(&2000u16.to_le_bytes());
        acbs[10..12].copy_from_slice(&5u16.to_le_bytes());
        let mut body = [
            sub(b"EDID", b"Shopkeeper\0"),
            sub(b"FULL", &cstr(label)),
            sub(b"ACBS", &acbs),
            sub(
                b"AIDT",
                &[[5, 50, 50, 100], 1024u32.to_le_bytes(), [0; 4]].concat(),
            ),
        ]
        .concat();
        if stock {
            body.extend(sub(
                b"CNTO",
                &[(id + 2).to_le_bytes(), 2u32.to_le_bytes()].concat(),
            ));
        }
        if !data.is_empty() {
            body.extend(sub(b"DATA", data));
        }
        tes4_rec(b"NPC_", id, &body)
    }

    fn shop(id: u32, label: &str, data: &[u8], patches: &[(&str, &[u8], bool)]) -> App {
        let cell = id + 3;
        let refs = [
            refr_rec(b"ACHR", id + 1, "SellerRef", id, [0.; 3]),
            refr_rec(
                b"ACHR",
                FormId::PLAYER_REF.0,
                "PlayerRef",
                FormId::PLAYER_BASE.0,
                [0.; 3],
            ),
        ]
        .concat();
        let item = [
            sub(b"EDID", b"Parcel\0"),
            sub(b"FULL", &cstr(label)),
            sub(b"DATA", &[200u32.to_le_bytes(), 1f32.to_le_bytes()].concat()),
        ]
        .concat();
        let mut plugins = vec![plugin(
            "Village.esm",
            &[],
            &[
                (
                    b"NPC_",
                    [
                        vendor(id, label, data, true),
                        tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Guest\0")),
                    ]
                    .concat(),
                ),
                (
                    b"MISC",
                    [
                        tes4_rec(b"MISC", id + 2, &item),
                        tes4_rec(b"MISC", GOLD_001.0, &sub(b"EDID", b"Currency\0")),
                    ]
                    .concat(),
                ),
                (
                    b"CELL",
                    [
                        tes4_rec(b"CELL", cell, &sub(b"DATA", &[1])),
                        tes4_grup(cell.to_le_bytes(), 6, &tes4_grup(cell.to_le_bytes(), 8, &refs)),
                    ]
                    .concat(),
                ),
            ],
        )];
        for &(name, replacement, stock) in patches {
            plugins.push(plugin(
                name,
                &["Village.esm"],
                &[(b"NPC_", vendor(id, label, replacement, stock))],
            ));
        }
        // Supply the same winning load order to the game and the live service.
        let plugins = plugins.leak();
        let state = ScriptState::over_plugins(plugins);
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
        let schema = Box::leak(Box::new(
            fnv_esm::Schema::load_dir(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
            )
            .unwrap(),
        ));
        let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        let actor = FormId(id + 1);
        let mut app = scene(state, actor);
        app.insert_resource(nvf_play::PlayWorld(nvf_play::PlayData {
            lo,
            schema,
            index,
            world: 0,
            interior: Some(cell),
            eye: [0.; 3],
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        }));
        open(app.world_mut(), actor);
        app
    }

    fn menu(app: &App) -> &BarterLive {
        let Some(ActiveOblivionSubmenu::Barter(b)) =
            app.world().resource::<OblivionSubmenuOverlay>().active.as_ref()
        else {
            panic!("barter did not open")
        };
        b
    }

    #[test]
    fn health_invariance() {
        let prices = [20, 80].map(|health| {
            let app = shop(6400, "Bazar", &stats(40, health, 61), &[]);
            let b = menu(&app);
            assert_eq!(b.merchant_gold_cap, 2000);
            assert_eq!(b.merchant_luck, 61);
            assert_eq!(
                b.merchant_mercantile, 40,
                "health {health} must not set merchant skill"
            );
            round_trip(app, 6400)
        });
        assert_eq!(prices[0], prices[1]);
    }

    const BUY: &str = r#"{"op":"buy_item","item":"Parcel"}"#;
    const SELL: &str = r#"{"op":"sell_item","item":"Parcel"}"#;

    fn balances(g: &mut Game<'_>, id: u32) -> (i32, i32, i32) {
        let item = FormId(id + 2);
        (
            g.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap(),
            g.world.item_count(FormId::PLAYER_REF, item).unwrap(),
            g.world.item_count(FormId(id + 1), item).unwrap(),
        )
    }

    fn quote(app: &App, buy: bool) -> i32 {
        use crate::oblivion_menu::barter_model::{BarterPricingContext, live_rows};
        let b = menu(app);
        let w = app.world();
        let g = &w.resource::<ScriptState>().rt.as_ref().unwrap().game;
        let skill = g
            .player
            .oblivion
            .as_ref()
            .map_or(25, |p| p.skill(OblivionSkill::Mercantile));
        let ctx = BarterPricingContext {
            player_mercantile: skill,
            merchant_mercantile: b.merchant_mercantile,
            merchant_luck: b.merchant_luck,
            disposition: b.disposition,
            haggle_slider: b.haggle_slider,
            merchant_gold_cap: b.merchant_gold_cap,
        };
        let gmst = crate::oblivion_gmsts::canonical_default_table();
        let rows = live_rows(w.resource::<SimState>(), buy, b.actor, ctx, gmst, Some(g));
        assert_eq!(rows.len(), 1);
        let base = g.world.placed.get(b.actor).unwrap().base;
        let typed = g.data.actors[&base].tes4_stats.as_ref().unwrap();
        let (purchase, sale) = fnv_game::oblivion_economy_social::oblivion_barter_price_multipliers(
            skill,
            typed.skills[17],
            f32::from(typed.attributes[7]),
            b.disposition,
            0.,
            1.,
            gmst,
        );
        let expected = if buy {
            (200. * purchase).ceil()
        } else {
            (200. * sale).round()
        } as i32;
        assert_eq!(rows[0].quote, expected);
        expected
    }

    fn round_trip(mut app: App, id: u32) -> (i32, i32) {
        game(app.world_mut(), |g| {
            g.world.add_item(FormId::PLAYER_REF, GOLD_001, 5000).unwrap();
        });
        let buy = quote(&app, true);
        trade(app.world_mut(), BUY).unwrap();
        assert_eq!(game(app.world_mut(), |g| balances(g, id)), (5000 - buy, 1, 1));
        let sell = quote(&app, false);
        trade(app.world_mut(), SELL).unwrap();
        assert_eq!(
            game(app.world_mut(), |g| balances(g, id)),
            (5000 - buy + sell, 0, 2)
        );
        (buy, sell)
    }

    #[test]
    fn winning_skill_and_health_overrides_drive_both_sides() {
        let low = stats(20, 80, 55);
        let high = stats(80, 80, 55);
        let other_health = stats(20, 20, 55);
        let base = stats(40, 80, 55);
        let a = ("A.esp", low.as_slice(), true);
        let b = ("B.esp", high.as_slice(), true);
        let c = ("C.esp", other_health.as_slice(), true);
        let cheap = round_trip(shop(6500, "Depot", &base, &[b, a]), 6500);
        let dear = round_trip(shop(6500, "Depot", &base, &[a, b]), 6500);
        assert!(cheap.0 < dear.0 && cheap.1 > dear.1);
        assert_eq!(round_trip(shop(6500, "Depot", &base, &[a, c]), 6500), cheap);
        assert_eq!(round_trip(shop(8700, "Entrepôt", &low, &[]), 8700), cheap);
        let changed = shop(6500, "Depot", &base, &[("Luck.esp", &stats(40, 80, 77), true)]);
        assert_eq!(menu(&changed).merchant_luck, 77);
    }

    #[test]
    fn unavailable_stats_keep_cap_and_do_not_inherit_losing_data() {
        let mut long = stats(72, 18, 83);
        long.push(0);
        for missing in [&[][..], &long[..32], &long[..], &stats(0, 80, 0)] {
            let app = shop(
                7100,
                "Kiosk",
                &stats(88, 30, 90),
                &[("Missing.esp", missing, true)],
            );
            let b = menu(&app);
            assert_eq!(
                (b.merchant_gold_cap, b.merchant_mercantile, b.merchant_luck),
                (2000, 30, 50)
            );
        }
    }

    #[test]
    fn stock_override_refusal_cancel_repeat_and_restore() {
        let data = stats(40, 80, 50);
        let id = 9200;
        let mut empty = shop(id, "Kiosk", &data, &[("Empty.esp", &data, false)]);
        game(empty.world_mut(), |g| {
            g.world.add_item(FormId::PLAYER_REF, GOLD_001, 5000).unwrap();
        });
        assert!(trade(empty.world_mut(), BUY).is_err());
        assert_eq!(game(empty.world_mut(), |g| balances(g, id)), (5000, 0, 0));

        let mut app = shop(id, "Kiosk", &data, &[]);
        let w = app.world_mut();
        assert!(trade(w, BUY).is_err());
        assert_eq!(game(w, |g| balances(g, id)), (0, 0, 2));
        game(w, |g| {
            g.world.add_item(FormId::PLAYER_REF, GOLD_001, 5000).unwrap();
        });
        open(w, FormId(id + 1));
        barter_exit(w, true);
        assert_eq!(game(w, |g| balances(g, id)), (5000, 0, 2));
        open(w, FormId(id + 1));
        let mut gold = 5000;
        for n in 1..=2 {
            gold -= quote(&app, true);
            trade(app.world_mut(), BUY).unwrap();
            assert_eq!(game(app.world_mut(), |g| balances(g, id)), (gold, n, 2 - n));
        }
        game(app.world_mut(), |g| {
            assert_eq!(balances(&mut reload(g), id), (gold, 2, 0))
        });
    }

    #[test]
    fn independent_owned_container_vendor_without_stats() {
        // Separate Store.esm fixture, actor-owned chest rather than NPC inventory.
        let mut app = store(11700, "Atelier", None, 0);
        open(app.world_mut(), FormId(11701));
        let b = menu(&app);
        assert_eq!((b.merchant_mercantile, b.merchant_luck), (18, 50));
        trade(app.world_mut(), r#"{"op":"buy_item","item":"Token"}"#).unwrap();
        game(app.world_mut(), |g| {
            assert_eq!(g.world.item_count(FormId(11704), FormId(11702)).unwrap(), 1);
            assert_eq!(g.world.item_count(FormId::PLAYER_REF, FormId(11702)).unwrap(), 1);
        });
    }
}
