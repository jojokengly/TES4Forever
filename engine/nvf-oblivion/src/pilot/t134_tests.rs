use super::*;
use crate::oblivion_menu::barter_model::{live_rows, stock_sources, BarterPricingContext};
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

fn tes4_rec_flags(sig: &[u8; 4], flags: u32, id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn tes4_plugin_with_masters(
    name: &str,
    masters: &[&str],
    groups: &[(&[u8; 4], Vec<u8>)],
) -> fnv_esm::Plugin {
    let mut header_body = tes4_header()[20..].to_vec();
    for m in masters {
        header_body.extend_from_slice(&sub(b"MAST", &cstr(m)));
        header_body.extend_from_slice(&sub(b"DATA", &[0; 8]));
    }
    let mut bytes = tes4_rec_flags(b"TES4", 1, 0, &header_body);
    for (sig, body) in groups {
        bytes.extend_from_slice(&tes4_grup(**sig, 0, body));
    }
    fnv_esm::Plugin::parse(&bytes, name.into()).unwrap()
}

fn open_barter(w: &mut World, actor: FormId) {
    w.write_message(live_submenus::OpenOblivionSubmenu::Barter {
        actor,
        name: "Vendor".into(),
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

fn play_inventory_app(mut state: ScriptState) -> App {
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
    app.init_resource::<nvf_play::control::ControlLocks>()
        .init_resource::<nvf_play::menu::ActiveMenu>()
        .init_resource::<nvf_play::wait::WaitMenu>()
        .add_message::<nvf_play::RefChanged>()
        .insert_resource(state)
        .insert_resource(sim)
        .insert_resource(State::new(nvf_play::PlayState::Playing));
    app
}

fn run_live_action(w: &mut World, action: &Action) -> Result<(), String> {
    assert!(
        menu_input(action),
        "action {action:?} must be handled live without headless fallback"
    );
    let mut progress = MenuProgress::default();
    drive_menu(w, action, &mut progress).expect("immediate live inventory action")
}

fn prefix_master() -> fnv_esm::Plugin {
    tes4_plugin(
        "Prefix.esm",
        &[
            (
                b"NPC_",
                tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Player\0")),
            ),
            (
                b"MISC",
                tes4_rec(
                    b"MISC",
                    GOLD_001.0,
                    &[sub(b"EDID", b"Gold001\0"), sub(b"FULL", b"Gold\0")].concat(),
                ),
            ),
        ],
    )
}

// =============================================================================
// B290: Cross-Cell Merchant Vendor Container Enumeration in Barter
// =============================================================================

#[test]
fn t134_b290_cross_cell_xmrc_synthetic_and_controls() {
    // Prefix master holds engine-builtin PLAYER_BASE/GOLD_001 at 0x00 and remaps
    // all synthetic plugin FormIDs into mod index 0x01.
    let make_prefix = prefix_master;
    let remap = |local: u32| FormId((1 << 24) | local);

    const MERCHANT_BASE: u32 = 0x1100;
    const OTHER_NPC_BASE: u32 = 0x1101;
    const SHARED_MERCHANT_BASE: u32 = 0x1102;
    const BAD_LINK_MERCHANT_BASE: u32 = 0x1103;
    const UNLINKED_MERCHANT_BASE: u32 = 0x1104;
    const MERCHANT_REF: u32 = 0x1110;
    const SHARED_MERCHANT_REF: u32 = 0x1111;
    const BAD_LINK_MERCHANT_REF: u32 = 0x1112;
    const UNLINKED_MERCHANT_REF: u32 = 0x1113;
    const CONT_BASE: u32 = 0x1200;
    const STAT_BASE: u32 = 0x1201;
    const CONT_RESPAWN_BASE: u32 = 0x1202;
    const XMRC_CHEST: u32 = 0x1210;
    const COMPANION_CHEST: u32 = 0x1211;
    const UNOWNED_CHEST: u32 = 0x1212;
    const OTHER_NPC_CHEST: u32 = 0x1213;
    const THIRD_CELL_PERSONAL: u32 = 0x1214;
    const ALT_XMRC_CHEST: u32 = 0x1215;
    const BAD_LINK_MARKER: u32 = 0x1216;
    const BAD_LINK_PERSONAL: u32 = 0x1217;
    const UNLINKED_SHOP_CHEST: u32 = 0x1218;
    const UNLINKED_HOME_PERSONAL: u32 = 0x1219;
    const UNLINKED_BEDROOM_PERSONAL: u32 = 0x121A;
    const UNLINKED_BEDROOM_RESPAWN: u32 = 0x121B;
    const SHOP_CELL: u32 = 0x1300;
    const LOBBY_CELL: u32 = 0x1301;
    const UPSTAIRS_CELL: u32 = 0x1302;
    const INGR_ITEM: u32 = 0x1400;
    const COMPANION_ALCH: u32 = 0x1401;
    const FORBIDDEN_WEAP: u32 = 0x1402;
    const PERSONAL_INGR: u32 = 0x1403;
    const OTHER_INGR: u32 = 0x1404;
    const UNOWNED_INGR: u32 = 0x1405;
    const ALT_INGR: u32 = 0x1406;

    // AIDT.services = INGR (1<<4) | ALCH (1<<13), deliberately EXCLUDING WEAP (1<<0).
    let services: u32 = (1 << 4) | (1 << 13);
    let aidt = [[5, 50, 50, 100], services.to_le_bytes(), [0; 4]].concat();

    let ingr = |id: u32, edid: &str, full: &str, value: i32| {
        tes4_rec(
            b"INGR",
            id,
            &[
                sub(b"EDID", &cstr(edid)),
                sub(b"FULL", &cstr(full)),
                sub(b"DATA", &0.1f32.to_le_bytes()),
                sub(b"ENIT", &[value.to_le_bytes(), 0u32.to_le_bytes()].concat()),
            ]
            .concat(),
        )
    };
    let alch = |id: u32, edid: &str, full: &str, value: i32| {
        tes4_rec(
            b"ALCH",
            id,
            &[
                sub(b"EDID", &cstr(edid)),
                sub(b"FULL", &cstr(full)),
                sub(b"DATA", &0.5f32.to_le_bytes()),
                sub(b"ENIT", &[value.to_le_bytes(), 0u32.to_le_bytes()].concat()),
            ]
            .concat(),
        )
    };
    let weap = |id: u32, edid: &str, full: &str| {
        // TES4 WEAP DATA: type(u32), speed(f32), reach(f32), flags(u32), value(i32), health(i32), weight(f32), damage(u16)
        let mut data = Vec::new();
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&1.0f32.to_le_bytes());
        data.extend_from_slice(&1.0f32.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(&50i32.to_le_bytes());
        data.extend_from_slice(&100i32.to_le_bytes());
        data.extend_from_slice(&5.0f32.to_le_bytes());
        data.extend_from_slice(&10u16.to_le_bytes());
        tes4_rec(
            b"WEAP",
            id,
            &[
                sub(b"EDID", &cstr(edid)),
                sub(b"FULL", &cstr(full)),
                sub(b"DATA", &data),
            ]
            .concat(),
        )
    };
    let cont_ref = |id: u32, edid: Option<&str>, owner: Option<u32>| {
        let mut body = Vec::new();
        if let Some(e) = edid {
            body.extend_from_slice(&sub(b"EDID", &cstr(e)));
        }
        body.extend_from_slice(&sub(b"NAME", &CONT_BASE.to_le_bytes()));
        if let Some(o) = owner {
            body.extend_from_slice(&sub(b"XOWN", &o.to_le_bytes()));
        }
        body.extend_from_slice(&sub(b"DATA", &[0; 24]));
        tes4_rec(b"REFR", id, &body)
    };
    let stat_ref = |id: u32| {
        let mut body = sub(b"NAME", &STAT_BASE.to_le_bytes());
        body.extend_from_slice(&sub(b"DATA", &[0; 24]));
        tes4_rec(b"REFR", id, &body)
    };
    let cell = |id: u32, edid: &str, children: Vec<u8>| {
        [
            tes4_rec(
                b"CELL",
                id,
                &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
            ),
            tes4_grup(id.to_le_bytes(), 6, &tes4_grup(id.to_le_bytes(), 8, &children)),
        ]
        .concat()
    };

    // Merchant placed in SHOP_CELL with XMRC pointing to XMRC_CHEST (no XOWN on XMRC_CHEST
    // to verify XMRC works even when XOWN is omitted or owned by another actor).
    let merchant_achr = tes4_rec(
        b"ACHR",
        MERCHANT_REF,
        &[
            sub(b"EDID", b"SynthAlchemistRef\0"),
            sub(b"NAME", &MERCHANT_BASE.to_le_bytes()),
            sub(b"XMRC", &XMRC_CHEST.to_le_bytes()),
            sub(b"DATA", &[0; 24]),
        ]
        .concat(),
    );
    // Legitimately shared explicit XMRC link: SHARED_MERCHANT_REF links to OTHER_NPC_CHEST
    // whose XOWN belongs to OTHER_NPC_BASE.
    let shared_merchant_achr = tes4_rec(
        b"ACHR",
        SHARED_MERCHANT_REF,
        &[
            sub(b"EDID", b"SynthSharedVendorRef\0"),
            sub(b"NAME", &SHARED_MERCHANT_BASE.to_le_bytes()),
            sub(b"XMRC", &OTHER_NPC_CHEST.to_le_bytes()),
            sub(b"DATA", &[0; 24]),
        ]
        .concat(),
    );
    // Invalid non-CONT XMRC link pointing into UPSTAIRS_CELL where BAD_LINK_PERSONAL lives.
    let bad_link_merchant_achr = tes4_rec(
        b"ACHR",
        BAD_LINK_MERCHANT_REF,
        &[
            sub(b"EDID", b"SynthBadLinkVendorRef\0"),
            sub(b"NAME", &BAD_LINK_MERCHANT_BASE.to_le_bytes()),
            sub(b"XMRC", &BAD_LINK_MARKER.to_le_bytes()),
            sub(b"DATA", &[0; 24]),
        ]
        .concat(),
    );

    let shop_children = [
        merchant_achr,
        shared_merchant_achr,
        bad_link_merchant_achr,
        cont_ref(XMRC_CHEST, Some("SynthPrimaryChestRef"), None),
        cont_ref(COMPANION_CHEST, Some("SynthCompanionChestRef"), Some(MERCHANT_BASE)),
        cont_ref(UNOWNED_CHEST, None, None),
        cont_ref(OTHER_NPC_CHEST, Some("SynthOtherChestRef"), Some(OTHER_NPC_BASE)),
        // Unlinked (no XMRC) local shop merchant placed in SHOP_CELL with BOTH a respawning
        // shop chest (CONT_RESPAWN_BASE) AND a non-respawning unlocked personal chest.
        tes4_rec(
            b"ACHR",
            UNLINKED_MERCHANT_REF,
            &[
                sub(b"EDID", b"SynthUnlinkedVendorRef\0"),
                sub(b"NAME", &UNLINKED_MERCHANT_BASE.to_le_bytes()),
                sub(b"DATA", &[0; 24]),
            ]
            .concat(),
        ),
        tes4_rec(
            b"REFR",
            UNLINKED_SHOP_CHEST,
            &[
                sub(b"NAME", &CONT_RESPAWN_BASE.to_le_bytes()),
                sub(b"XOWN", &UNLINKED_MERCHANT_BASE.to_le_bytes()),
                sub(b"DATA", &[0; 24]),
            ]
            .concat(),
        ),
        cont_ref(UNLINKED_HOME_PERSONAL, None, Some(UNLINKED_MERCHANT_BASE)),
    ]
    .concat();
    let lobby_children = cont_ref(ALT_XMRC_CHEST, Some("SynthAltChestRef"), None);
    let upstairs_children = [
        cont_ref(THIRD_CELL_PERSONAL, Some("SynthBedroomChestRef"), Some(MERCHANT_BASE)),
        stat_ref(BAD_LINK_MARKER),
        cont_ref(BAD_LINK_PERSONAL, None, Some(BAD_LINK_MERCHANT_BASE)),
        cont_ref(UNLINKED_BEDROOM_PERSONAL, None, Some(UNLINKED_MERCHANT_BASE)),
        tes4_rec(
            b"REFR",
            UNLINKED_BEDROOM_RESPAWN,
            &[
                sub(b"NAME", &CONT_RESPAWN_BASE.to_le_bytes()),
                sub(b"XOWN", &UNLINKED_MERCHANT_BASE.to_le_bytes()),
                sub(b"DATA", &[0; 24]),
            ]
            .concat(),
        ),
    ]
    .concat();

    let base_plugin = tes4_plugin(
        "SynthBarter.esm",
        &[
            (
                b"NPC_",
                [
                    tes4_rec(
                        b"NPC_",
                        MERCHANT_BASE,
                        &[sub(b"EDID", b"SynthAlchemist\0"), sub(b"AIDT", &aidt)].concat(),
                    ),
                    tes4_rec(
                        b"NPC_",
                        OTHER_NPC_BASE,
                        &sub(b"EDID", b"NeighborNpc\0"),
                    ),
                    tes4_rec(
                        b"NPC_",
                        SHARED_MERCHANT_BASE,
                        &[sub(b"EDID", b"SynthSharedVendor\0"), sub(b"AIDT", &aidt)].concat(),
                    ),
                    tes4_rec(
                        b"NPC_",
                        BAD_LINK_MERCHANT_BASE,
                        &[sub(b"EDID", b"SynthBadLinkVendor\0"), sub(b"AIDT", &aidt)].concat(),
                    ),
                    tes4_rec(
                        b"NPC_",
                        UNLINKED_MERCHANT_BASE,
                        &[sub(b"EDID", b"SynthUnlinkedVendor\0"), sub(b"AIDT", &aidt)].concat(),
                    ),
                ]
                .concat(),
            ),
            (
                b"STAT",
                tes4_rec(b"STAT", STAT_BASE, &sub(b"EDID", b"SynthMarkerStat\0")),
            ),
            (
                b"CONT",
                [
                    tes4_rec(
                        b"CONT",
                        CONT_BASE,
                        &[sub(b"EDID", b"SynthChest\0"), sub(b"FULL", b"Chest\0")].concat(),
                    ),
                    tes4_rec(
                        b"CONT",
                        CONT_RESPAWN_BASE,
                        &[
                            sub(b"EDID", b"SynthShopChest\0"),
                            sub(b"FULL", b"Shop Chest\0"),
                            sub(b"DATA", &[2, 0, 0, 0, 0]), // Respawns = 0x02
                        ]
                        .concat(),
                    ),
                ]
                .concat(),
            ),
            (
                b"INGR",
                [
                    ingr(INGR_ITEM, "SynthCrystalSalt", "Crystal Salt", 40),
                    ingr(PERSONAL_INGR, "SynthBedroomSalt", "Bedroom Salt", 40),
                    ingr(OTHER_INGR, "SynthNeighborSalt", "Neighbor Salt", 40),
                    ingr(UNOWNED_INGR, "SynthUnownedSalt", "Unowned Salt", 40),
                    ingr(ALT_INGR, "SynthAltSalt", "Alternate Salt", 40),
                ]
                .concat(),
            ),
            (
                b"ALCH",
                alch(COMPANION_ALCH, "SynthElixir", "Shop Elixir", 30),
            ),
            (b"WEAP", weap(FORBIDDEN_WEAP, "SynthBlade", "Shop Blade")),
            (
                b"CELL",
                [
                    cell(SHOP_CELL, "SynthShopCell", shop_children),
                    cell(LOBBY_CELL, "SynthLobbyCell", lobby_children),
                    cell(UPSTAIRS_CELL, "SynthUpstairsCell", upstairs_children),
                ]
                .concat(),
            ),
        ],
    );

    // Winning translation patch renames SynthCrystalSalt without changing behavior.
    let patch_plugin = tes4_plugin_with_masters(
        "SynthBarterLocale.esp",
        &["Prefix.esm", "SynthBarter.esm"],
        &[(
            b"INGR",
            ingr((1 << 24) | INGR_ITEM, "SynthCrystalSalt", "Sels de Cristal", 45),
        )],
    );

    let mut state = ScriptState::over_plugins(&[make_prefix(), base_plugin, patch_plugin]);
    state.rt.as_mut().unwrap().game.new_game();

    let merchant = remap(MERCHANT_REF);
    let shared_merchant = remap(SHARED_MERCHANT_REF);
    let bad_link_merchant = remap(BAD_LINK_MERCHANT_REF);
    let xmrc = remap(XMRC_CHEST);
    let companion = remap(COMPANION_CHEST);
    let unowned = remap(UNOWNED_CHEST);
    let other_npc = remap(OTHER_NPC_CHEST);
    let personal = remap(THIRD_CELL_PERSONAL);
    let alt_xmrc = remap(ALT_XMRC_CHEST);
    let bad_link_personal = remap(BAD_LINK_PERSONAL);
    let ingr_id = remap(INGR_ITEM);
    let alch_id = remap(COMPANION_ALCH);
    let weap_id = remap(FORBIDDEN_WEAP);
    let personal_ingr_id = remap(PERSONAL_INGR);
    let other_ingr_id = remap(OTHER_INGR);
    let unowned_ingr_id = remap(UNOWNED_INGR);
    let alt_ingr_id = remap(ALT_INGR);

    let mut app = scene(state, merchant);
    let w = app.world_mut();
    game(w, |g| {
        // Move merchant to LOBBY_CELL (simulating an OffersServices=1 package in another cell).
        g.world.get(merchant).unwrap().cell = Some(remap(LOBBY_CELL));
        g.world.add_item(xmrc, ingr_id, 5).unwrap();
        g.world.add_item(xmrc, weap_id, 2).unwrap(); // ineligible service type
        g.world.add_item(companion, alch_id, 3).unwrap();
        g.world.add_item(unowned, unowned_ingr_id, 4).unwrap();
        g.world.add_item(other_npc, other_ingr_id, 4).unwrap();
        g.world.add_item(personal, personal_ingr_id, 4).unwrap();
        g.world.add_item(alt_xmrc, alt_ingr_id, 2).unwrap();
        g.world.add_item(FormId::PLAYER_REF, GOLD_001, 5000).unwrap();
    });

    // Verify exact stock_sources & live_rows while merchant is in LOBBY_CELL.
    w.resource_scope(|w, s: Mut<ScriptState>| {
        let g = &s.rt.as_ref().unwrap().game;
        let sim = w.resource::<SimState>();
        let sources = stock_sources(sim, merchant, g);
        assert!(sources.contains(&xmrc), "cross-cell XMRC chest must be included");
        assert!(
            sources.contains(&companion),
            "shop-cell owned chest in XMRC cell must be included"
        );
        assert!(!sources.contains(&unowned), "unowned chest must be excluded");
        assert!(!sources.contains(&other_npc), "other NPC chest must be excluded");
        assert!(
            !sources.contains(&personal),
            "third-cell personal/bedroom chest must NEVER leak into barter"
        );

        let gmst = fnv_game::oblivion_gmst::OblivionGmstTable::canonical_defaults();
        let ctx = BarterPricingContext {
            player_mercantile: 50,
            merchant_mercantile: 50,
            merchant_luck: 50,
            disposition: 80,
            haggle_slider: 0,
            merchant_gold_cap: 800,
        };
        let rows = live_rows(sim, true, merchant, ctx, &gmst, Some(g));
        let ids: Vec<FormId> = rows.iter().map(|r| r.key.base_id).collect();
        assert!(ids.contains(&ingr_id));
        assert!(ids.contains(&alch_id));
        assert!(!ids.contains(&weap_id), "WEAP must respect AIDT.services filter");
        assert!(!ids.contains(&personal_ingr_id));
        assert!(!ids.contains(&other_ingr_id));
        assert!(!ids.contains(&unowned_ingr_id));
        let salt_row = rows.iter().find(|r| r.key.base_id == ingr_id).unwrap();
        assert_eq!(salt_row.key.owner, xmrc);
        assert_eq!(
            salt_row.item.name, "Sels de Cristal",
            "winning translation override must drive display name"
        );
    });

    // Live barter purchase via drive_menu + BarterTransact across cells, then cold reload!
    open_barter(w, merchant);
    trade(w, r#"{"op":"buy_item","item":"SynthCrystalSalt"}"#).unwrap();
    trade(w, r#"{"op":"buy_item","name":"Sels de Cristal"}"#).unwrap();
    game(w, |g| {
        assert_eq!(g.world.item_count(FormId::PLAYER_REF, ingr_id).unwrap(), 2);
        assert_eq!(g.world.item_count(xmrc, ingr_id).unwrap(), 3);
        let mut cold = reload(g);
        assert_eq!(cold.world.item_count(FormId::PLAYER_REF, ingr_id).unwrap(), 2);
        assert_eq!(cold.world.item_count(xmrc, ingr_id).unwrap(), 3);
    });

    // H4 controls:
    // 1. Standing RIGHT INSIDE the personal bedroom cell MUST NEVER expose personal chest!
    game(w, |g| {
        g.world.get(merchant).unwrap().cell = Some(remap(UPSTAIRS_CELL));
    });
    w.resource_scope(|w, s: Mut<ScriptState>| {
        let g = &s.rt.as_ref().unwrap().game;
        let sim = w.resource::<SimState>();
        let sources = stock_sources(sim, merchant, g);
        assert!(sources.contains(&xmrc));
        assert!(sources.contains(&companion));
        assert!(
            !sources.contains(&personal),
            "personal bedroom chest MUST NOT appear even when merchant stands right inside bedroom cell"
        );
    });

    // 2. Legitimately shared explicit XMRC link (owned by OTHER_NPC_BASE) is preserved!
    w.resource_scope(|w, s: Mut<ScriptState>| {
        let g = &s.rt.as_ref().unwrap().game;
        let sim = w.resource::<SimState>();
        let shared_sources = stock_sources(sim, shared_merchant, g);
        assert!(
            shared_sources.contains(&other_npc),
            "legitimately shared explicit XMRC chest must be preserved even when XOWN belongs to another NPC"
        );
        assert!(!shared_sources.contains(&xmrc));
    });

    // 3. Invalid non-CONT XMRC link MUST NOT expand into remote cell to pull owned chests!
    w.resource_scope(|w, s: Mut<ScriptState>| {
        let g = &s.rt.as_ref().unwrap().game;
        let sim = w.resource::<SimState>();
        let bad_sources = stock_sources(sim, bad_link_merchant, g);
        assert!(
            bad_sources.is_empty() && !bad_sources.contains(&bad_link_personal),
            "non-CONT XMRC link must never expand into remote cell: {bad_sources:?}"
        );
    });

    // 4. Disabled XMRC link MUST NOT expand into its shop cell to expose other owned chests!
    game(w, |g| {
        g.world.set_enabled(xmrc, false).unwrap();
    });
    w.resource_scope(|w, s: Mut<ScriptState>| {
        let g = &s.rt.as_ref().unwrap().game;
        let sim = w.resource::<SimState>();
        let sources = stock_sources(sim, merchant, g);
        assert!(
            sources.is_empty(),
            "disabled XMRC container must return no shop-cell fallback stock: {sources:?}"
        );
    });

    // 5. Same-cell RemoveMerchantContainer & SetMerchantContainer via ACTUAL runtime OBScript!
    // Move merchant RIGHT BACK into SHOP_CELL (same cell as xmrc & companion!) first.
    game(w, |g| {
        g.world.set_enabled(xmrc, true).unwrap();
        g.world.get(merchant).unwrap().cell = Some(remap(SHOP_CELL));
        g.run_query(
            "Begin Function { }\nRemoveMerchantContainer SynthAlchemistRef\nEnd\n",
            Default::default(),
        )
        .unwrap();
    });
    w.resource_scope(|w, s: Mut<ScriptState>| {
        let g = &s.rt.as_ref().unwrap().game;
        let sim = w.resource::<SimState>();
        let sources = stock_sources(sim, merchant, g);
        assert!(
            sources.is_empty(),
            "same-cell RemoveMerchantContainer must NOT resurrect xmrc or companion: {sources:?}"
        );
    });
    game(w, |g| {
        g.run_query(
            "Begin Function { }\nSynthAlchemistRef.SetMerchantContainer SynthAltChestRef\nEnd\n",
            Default::default(),
        )
        .unwrap();
    });
    w.resource_scope(|w, s: Mut<ScriptState>| {
        let g = &s.rt.as_ref().unwrap().game;
        let sim = w.resource::<SimState>();
        let sources = stock_sources(sim, merchant, g);
        assert_eq!(
            sources,
            vec![alt_xmrc],
            "same-cell SetMerchantContainer must replace stock strictly with alt_xmrc without resurrecting old shop chests"
        );
    });

    // 6. H4 Cycle-3: Unlinked (no XMRC) local shop vs visiting unlinked merchant in bedroom cell!
    let unlinked_merchant = remap(UNLINKED_MERCHANT_REF);
    let unlinked_shop = remap(UNLINKED_SHOP_CHEST);
    let unlinked_home_personal = remap(UNLINKED_HOME_PERSONAL);
    let unlinked_bedroom_personal = remap(UNLINKED_BEDROOM_PERSONAL);
    let unlinked_bedroom_respawn = remap(UNLINKED_BEDROOM_RESPAWN);
    game(w, |g| {
        g.world.add_item(unlinked_shop, ingr_id, 2).unwrap();
        g.world.add_item(unlinked_home_personal, personal_ingr_id, 2).unwrap();
        g.world.add_item(unlinked_bedroom_personal, personal_ingr_id, 2).unwrap();
        g.world.add_item(unlinked_bedroom_respawn, personal_ingr_id, 2).unwrap();
    });
    // Standing in their authored home/shop cell: ONLY the affirmative shop chest appears,
    // NOT the non-respawning unlocked personal chest in the same cell nor bedroom chests!
    w.resource_scope(|w, s: Mut<ScriptState>| {
        let g = &s.rt.as_ref().unwrap().game;
        let sim = w.resource::<SimState>();
        let sources = stock_sources(sim, unlinked_merchant, g);
        assert_eq!(
            sources,
            vec![unlinked_shop],
            "valid unlinked local shop must include only affirmative shop chest, never personal chests"
        );
    });
    // Visiting the upstairs bedroom cell: ZERO chests leak (neither personal nor respawning bedroom clutter)!
    game(w, |g| {
        g.world.get(unlinked_merchant).unwrap().cell = Some(remap(UPSTAIRS_CELL));
    });
    w.resource_scope(|w, s: Mut<ScriptState>| {
        let g = &s.rt.as_ref().unwrap().game;
        let sim = w.resource::<SimState>();
        let sources = stock_sources(sim, unlinked_merchant, g);
        assert!(
            sources.is_empty(),
            "visiting unlinked merchant in bedroom cell must never expose bedroom chests: {sources:?}"
        );
        let gmst = fnv_game::oblivion_gmst::OblivionGmstTable::canonical_defaults();
        let ctx = BarterPricingContext {
            player_mercantile: 50,
            merchant_mercantile: 50,
            merchant_luck: 50,
            disposition: 80,
            haggle_slider: 0,
            merchant_gold_cap: 800,
        };
        let rows = live_rows(sim, true, unlinked_merchant, ctx, &gmst, Some(g));
        assert!(
            !rows.iter().any(|r| r.key.base_id == personal_ingr_id),
            "bedroom personal merchandise must never enter live_rows for a visiting unlinked merchant"
        );
    });
}

#[test]
fn t134_b290_unlinked_authored_xloc_vs_runtime_lock_and_override_controls() {
    // H4 Cycle 4: Lock-based shop evidence for unlinked merchants MUST inspect the winning
    // placed REFR's immutable authored XLOC (level >= 100, key == None), NEVER mutable runtime
    // World::lock_of state!
    let make_prefix = prefix_master;
    let remap = |local: u32| FormId((1 << 24) | local);

    const MERCHANT_BASE: u32 = 0x1500;
    const MERCHANT_REF: u32 = 0x1510;
    const CONT_PRIVATE_BASE: u32 = 0x1520; // DATA=[0;5] -> respawns == false
    const CHEST_NO_XLOC: u32 = 0x1521;
    const CHEST_LOW_XLOC: u32 = 0x1522;
    const CHEST_VENDOR_XLOC: u32 = 0x1523;
    const SHOP_CELL: u32 = 0x1530;
    const ITEM_NO_XLOC: u32 = 0x1540;
    const ITEM_LOW_XLOC: u32 = 0x1541;
    const ITEM_VENDOR_XLOC: u32 = 0x1542;

    let services: u32 = 1 << 4; // AIDT.services = INGR (1<<4)
    let aidt = [[5, 50, 50, 100], services.to_le_bytes(), [0; 4]].concat();
    let ingr = |id: u32, edid: &str, full: &str, value: i32| {
        let mut enit = [0u8; 8];
        enit[0..4].copy_from_slice(&value.to_le_bytes());
        tes4_rec(
            b"INGR",
            id,
            &[
                sub(b"EDID", &cstr(edid)),
                sub(b"FULL", &cstr(full)),
                sub(b"DATA", &1.0f32.to_le_bytes()),
                sub(b"ENIT", &enit),
            ]
            .concat(),
        )
    };
    let xloc = |level: u8, key: u32| {
        let mut d = [0u8; 12];
        d[0] = level;
        d[4..8].copy_from_slice(&key.to_le_bytes());
        sub(b"XLOC", &d)
    };
    let make_chest = |id: u32, edid: &str, base: u32, owner: u32, lock: Option<(u8, u32)>| {
        let mut body = [
            sub(b"EDID", &cstr(edid)),
            sub(b"NAME", &base.to_le_bytes()),
            sub(b"XOWN", &owner.to_le_bytes()),
            sub(b"DATA", &[0; 24]),
        ]
        .concat();
        if let Some((lvl, key)) = lock {
            body.extend_from_slice(&xloc(lvl, key));
        }
        tes4_rec(b"REFR", id, &body)
    };
    let cell = |id: u32, edid: &str, children: Vec<u8>| {
        let block = tes4_grup(0u32.to_le_bytes(), 2, &tes4_grup(0u32.to_le_bytes(), 3, &[
            tes4_rec(b"CELL", id, &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat()),
            tes4_grup(id.to_le_bytes(), 6, &tes4_grup(id.to_le_bytes(), 8, &children)),
        ].concat()));
        block
    };
    let make_base_plugin = || {
        let children = [
            tes4_rec(
                b"ACHR",
                MERCHANT_REF,
                &[
                    sub(b"EDID", b"SynthUnlinkedXlocVendor\0"),
                    sub(b"NAME", &MERCHANT_BASE.to_le_bytes()),
                    sub(b"DATA", &[0; 24]),
                ]
                .concat(),
            ),
            make_chest(CHEST_NO_XLOC, "ChestNoXlocRef", CONT_PRIVATE_BASE, MERCHANT_BASE, None),
            make_chest(
                CHEST_LOW_XLOC,
                "ChestLowXlocRef",
                CONT_PRIVATE_BASE,
                MERCHANT_BASE,
                Some((25, 0)),
            ),
            make_chest(
                CHEST_VENDOR_XLOC,
                "ChestVendorXlocRef",
                CONT_PRIVATE_BASE,
                MERCHANT_BASE,
                Some((100, 0)),
            ),
        ]
        .concat();
        tes4_plugin(
            "SynthUnlinkedXloc.esm",
            &[
                (
                    b"NPC_",
                    tes4_rec(
                        b"NPC_",
                        MERCHANT_BASE,
                        &[sub(b"EDID", b"SynthUnlinkedXlocNpc\0"), sub(b"AIDT", &aidt)].concat(),
                    ),
                ),
                (
                    b"CONT",
                    tes4_rec(
                        b"CONT",
                        CONT_PRIVATE_BASE,
                        &[sub(b"EDID", b"SynthNonRespawnChest\0"), sub(b"DATA", &[0; 5])].concat(),
                    ),
                ),
                (
                    b"INGR",
                    [
                        ingr(ITEM_NO_XLOC, "NoXlocHerb", "No-XLOC Herb", 30),
                        ingr(ITEM_LOW_XLOC, "LowXlocHerb", "Low-XLOC Herb", 35),
                        ingr(ITEM_VENDOR_XLOC, "VendorXlocHerb", "Vendor-XLOC Herb", 40),
                    ]
                    .concat(),
                ),
                (b"CELL", cell(SHOP_CELL, "SynthUnlinkedShopCell", children)),
            ],
        )
    };

    let merchant = remap(MERCHANT_REF);
    let chest_no_xloc = remap(CHEST_NO_XLOC);
    let chest_low_xloc = remap(CHEST_LOW_XLOC);
    let chest_vendor_xloc = remap(CHEST_VENDOR_XLOC);
    let item_no_xloc = remap(ITEM_NO_XLOC);
    let item_low_xloc = remap(ITEM_LOW_XLOC);
    let item_vendor_xloc = remap(ITEM_VENDOR_XLOC);
    let gmst = fnv_game::oblivion_gmst::OblivionGmstTable::canonical_defaults();
    let ctx = BarterPricingContext {
        player_mercantile: 50,
        merchant_mercantile: 50,
        merchant_luck: 50,
        disposition: 80,
        haggle_slider: 0,
        merchant_gold_cap: 800,
    };

    let assert_stock_and_refusals =
        |w: &mut World, expect_vendor: bool, expect_vendor_count: i32, phase: &str| {
            w.resource_scope(|w, s: Mut<ScriptState>| {
                let g = &s.rt.as_ref().unwrap().game;
                let sim = w.resource::<SimState>();
                let sources = stock_sources(sim, merchant, g);
                let expected = if expect_vendor {
                    vec![chest_vendor_xloc]
                } else {
                    Vec::new()
                };
                assert_eq!(sources, expected, "{phase}: stock_sources mismatch");
                let rows = live_rows(sim, true, merchant, ctx, &gmst, Some(g));
                assert!(
                    !rows.iter().any(|r| r.key.base_id == item_no_xloc),
                    "{phase}: no-XLOC chest item must never enter live_rows"
                );
                assert!(
                    !rows.iter().any(|r| r.key.base_id == item_low_xloc),
                    "{phase}: low-XLOC chest item must never enter live_rows"
                );
                let vendor_row = rows.iter().find(|r| r.key.base_id == item_vendor_xloc);
                if expect_vendor && expect_vendor_count > 0 {
                    assert_eq!(
                        vendor_row.map(|r| r.count),
                        Some(expect_vendor_count),
                        "{phase}: authored unkeyed XLOC=100 chest must appear in live_rows"
                    );
                } else {
                    assert!(
                        vendor_row.is_none(),
                        "{phase}: overridden/empty vendor chest must not appear in live_rows"
                    );
                }
            });
            // Exercise the real live barter UI purchase path (`open_barter` -> `trade` -> `transfer_exact`):
            // Re-open barter before each refusal check and verify the refusal came from missing stock
            // in the open BarterMenu (not from a closed menu)!
            for (item, label) in [
                ("NoXlocHerb", "no-XLOC personal chest item"),
                ("LowXlocHerb", "low-XLOC personal chest item"),
            ] {
                open_barter(w, merchant);
                let err = trade(w, &format!(r#"{{"op":"buy_item","item":"{item}"}}"#))
                    .expect_err(&format!("{phase}: live purchase of {label} must be refused"));
                assert!(
                    !err.contains("requires an open BarterMenu"),
                    "{phase}: {label} must be refused by stock check with BarterMenu open, got: {err}"
                );
            }
            if !expect_vendor {
                open_barter(w, merchant);
                let err = trade(w, r#"{"op":"buy_item","item":"VendorXlocHerb"}"#)
                    .expect_err(&format!("{phase}: live purchase of XLOC-stripped chest item must be refused"));
                assert!(
                    !err.contains("requires an open BarterMenu"),
                    "{phase}: XLOC-stripped chest must be refused by stock check with BarterMenu open, got: {err}"
                );
            }
            game(w, |g| {
                assert_eq!(g.world.item_count(FormId::PLAYER_REF, item_no_xloc).unwrap(), 0);
                assert_eq!(g.world.item_count(chest_no_xloc, item_no_xloc).unwrap(), 2);
                assert_eq!(g.world.item_count(FormId::PLAYER_REF, item_low_xloc).unwrap(), 0);
                assert_eq!(g.world.item_count(chest_low_xloc, item_low_xloc).unwrap(), 2);
            });
        };

    // Base plugin: test Negative A (no XLOC), Negative B (XLOC=25), Positive (non-respawning XLOC=100).
    let mut state = ScriptState::over_plugins(&[make_prefix(), make_base_plugin()]);
    state.rt.as_mut().unwrap().game.new_game();
    let mut app = scene(state, merchant);
    let w = app.world_mut();
    game(w, |g| {
        g.world.add_item(FormId::PLAYER_REF, GOLD_001, 5000).unwrap();
        g.world.add_item(chest_no_xloc, item_no_xloc, 2).unwrap();
        g.world.add_item(chest_low_xloc, item_low_xloc, 2).unwrap();
        g.world.add_item(chest_vendor_xloc, item_vendor_xloc, 2).unwrap();
        // Confirm CONT base is strictly non-respawning so ONLY authored XLOC admits chest_vendor_xloc.
        let cont_base = g.world.forms.get(remap(CONT_PRIVATE_BASE)).unwrap();
        assert!(matches!(&cont_base.data, fnv_sim::forms::BaseData::Container(c) if !c.respawns));
        assert_eq!(g.world.placed.get(chest_no_xloc).unwrap().lock, None);
        assert_eq!(
            g.world.placed.get(chest_low_xloc).unwrap().lock.map(|l| (l.level, l.key)),
            Some((25, None))
        );
        assert_eq!(
            g.world.placed.get(chest_vendor_xloc).unwrap().lock.map(|l| (l.level, l.key)),
            Some((100, None))
        );
    });

    // 1. Before any runtime Lock 100: Negative A & B excluded, Positive included & purchasable.
    assert_stock_and_refusals(w, true, 2, "before runtime Lock 100");
    open_barter(w, merchant);
    trade(w, r#"{"op":"buy_item","item":"VendorXlocHerb"}"#).unwrap();
    game(w, |g| {
        assert_eq!(g.world.item_count(FormId::PLAYER_REF, item_vendor_xloc).unwrap(), 1);
        assert_eq!(g.world.item_count(chest_vendor_xloc, item_vendor_xloc).unwrap(), 1);
    });

    // 2. Execute runtime OBScript `Lock 100` on BOTH no-XLOC and low-XLOC private chests AND
    //    `Unlock` on the authored vendor-lock chest!
    game(w, |g| {
        g.run_query(
            "Begin Function { }\nChestNoXlocRef.Lock 100\nChestLowXlocRef.Lock 100\nChestVendorXlocRef.Unlock\nEnd\n",
            Default::default(),
        )
        .unwrap();
        let no_lock = g.world.lock_of(chest_no_xloc).expect("runtime Lock 100 must set live lock");
        assert!(no_lock.locked && no_lock.level == 100 && no_lock.key.is_none());
        let low_lock = g.world.lock_of(chest_low_xloc).expect("runtime Lock 100 must raise live lock");
        assert!(low_lock.locked && low_lock.level == 100 && low_lock.key.is_none());
        let vendor_lock = g.world.lock_of(chest_vendor_xloc).expect("vendor chest still tracks lock record");
        assert!(!vendor_lock.locked, "runtime Unlock must unlock live state");
    });

    // After runtime Lock 100 / Unlock: Negative A & B STILL excluded, Positive STILL included & purchasable!
    assert_stock_and_refusals(w, true, 1, "after runtime Lock 100 and Unlock");
    open_barter(w, merchant);
    trade(w, r#"{"op":"buy_item","item":"VendorXlocHerb"}"#).unwrap();
    game(w, |g| {
        assert_eq!(g.world.item_count(FormId::PLAYER_REF, item_vendor_xloc).unwrap(), 2);
        assert_eq!(g.world.item_count(chest_vendor_xloc, item_vendor_xloc).unwrap(), 0);
    });

    // 3. Cold save/reload: runtime Lock 100 persists on both private chests, yet BOTH remain
    //    strictly excluded from stock_sources, live_rows, and live barter purchases!
    game(w, |g| {
        *g = reload(g);
        let no_lock = g.world.lock_of(chest_no_xloc).expect("Lock 100 must survive cold reload");
        assert!(no_lock.locked && no_lock.level == 100 && no_lock.key.is_none());
        let low_lock = g.world.lock_of(chest_low_xloc).expect("Lock 100 must survive cold reload");
        assert!(low_lock.locked && low_lock.level == 100 && low_lock.key.is_none());
    });
    assert_stock_and_refusals(w, true, 0, "after cold save/reload");

    // 4. Winning override plugin removing XLOC from CHEST_VENDOR_XLOC excludes it without recompiling,
    //    both before AND after a runtime script `Lock 100`!
    let override_cell = cell(
        (1 << 24) | SHOP_CELL,
        "SynthUnlinkedShopCell",
        make_chest(
            (1 << 24) | CHEST_VENDOR_XLOC,
            "ChestVendorXlocRef",
            (1 << 24) | CONT_PRIVATE_BASE,
            (1 << 24) | MERCHANT_BASE,
            None,
        ),
    );
    let override_plugin = tes4_plugin_with_masters(
        "SynthUnlinkedXlocStrip.esp",
        &["Prefix.esm", "SynthUnlinkedXloc.esm"],
        &[(b"CELL", override_cell)],
    );
    let mut patched = ScriptState::over_plugins(&[make_prefix(), make_base_plugin(), override_plugin]);
    patched.rt.as_mut().unwrap().game.new_game();
    let mut patched_app = scene(patched, merchant);
    let pw = patched_app.world_mut();
    game(pw, |g| {
        g.world.add_item(FormId::PLAYER_REF, GOLD_001, 5000).unwrap();
        g.world.add_item(chest_no_xloc, item_no_xloc, 2).unwrap();
        g.world.add_item(chest_low_xloc, item_low_xloc, 2).unwrap();
        g.world.add_item(chest_vendor_xloc, item_vendor_xloc, 2).unwrap();
        assert_eq!(
            g.world.placed.get(chest_vendor_xloc).unwrap().lock,
            None,
            "winning override must strip authored XLOC"
        );
    });
    assert_stock_and_refusals(pw, false, 0, "winning override removing XLOC");
    game(pw, |g| {
        g.run_query(
            "Begin Function { }\nChestVendorXlocRef.Lock 100\nEnd\n",
            Default::default(),
        )
        .unwrap();
        let locked = g.world.lock_of(chest_vendor_xloc).unwrap();
        assert!(locked.locked && locked.level == 100 && locked.key.is_none());
    });
    assert_stock_and_refusals(pw, false, 0, "winning override removing XLOC + runtime Lock 100");
    game(pw, |g| {
        assert_eq!(g.world.item_count(FormId::PLAYER_REF, item_vendor_xloc).unwrap(), 0);
        assert_eq!(g.world.item_count(chest_vendor_xloc, item_vendor_xloc).unwrap(), 2);
    });
}

#[test]
fn t134_b290_installed_julienne_fanis_and_rohssan_controls() {
    installed(|state| {
        let julienne = FormId(0x0002_4AC2); // JulienneFanisRef
        let julienne_chest = FormId(0x0006_9404); // JulienneFanisVendorChest (in Lustratorium 0x2C179)
        let lobby = FormId(0x0004_9CF9); // ICArcaneUniversityArchMagesTowerLobby
        let rohssan = FormId(0x0001_D15A); // RohssanRef (real ACHR in Oblivion.esm)
        let rohssan_shop_chest = FormId(0x0003_7CD2); // FightingChanceRohssanChest (downstairs)
        let rohssan_personal = FormId(0x0004_9D23); // TG01RohssansChestRef (upstairs bedroom)
        let etira = FormId(0x0002_80E6); // EtiraMoslinRef (unlinked XMRC==None local shop merchant)
        let etira_shop_chest = FormId(0x0009_3692); // ChestVendorPawnbrokerLow02 (respawns=true, XLOC=(100,0))

        let mut app = scene(state, julienne);
        let w = app.world_mut();
        let frost_salts = game(w, |g| {
            let frost_salts = g
                .data
                .by_edid("MS37FrostSalts")
                .expect("Oblivion.esm must define MS37FrostSalts");
            // Replicate MS37: Julienne moved to Arch-Mage's Tower Lobby while her XMRC chest
            // remains in Alchemy Headquarters holding 5x MS37FrostSalts.
            g.world.get(julienne).unwrap().cell = Some(lobby);
            g.world.add_item(julienne_chest, frost_salts, 5).unwrap();
            g.world.add_item(FormId::PLAYER_REF, GOLD_001, 5000).unwrap();
            // Move Rohssan RIGHT INTO her upstairs bedroom cell alongside TG01RohssansChestRef!
            let bedroom_cell = g
                .world
                .placed
                .get(rohssan_personal)
                .and_then(|p| p.cell)
                .expect("TG01RohssansChestRef must have an upstairs bedroom cell");
            g.world.get(rohssan).unwrap().cell = Some(bedroom_cell);
            frost_salts
        });
        open_barter(w, julienne);
        trade(w, r#"{"op":"buy_item","item":"MS37FrostSalts"}"#).unwrap();
        game(w, |g| {
            assert_eq!(g.world.item_count(FormId::PLAYER_REF, frost_salts).unwrap(), 1);
            assert_eq!(g.world.item_count(julienne_chest, frost_salts).unwrap(), 4);
            let mut cold = reload(g);
            assert_eq!(cold.world.item_count(julienne_chest, frost_salts).unwrap(), 4);
        });
        // Negative control on installed ESM: even with Rohssan standing inside her upstairs
        // bedroom cell, TG01RohssansChestRef MUST NOT appear in barter stock while her shop chest stays live!
        w.resource_scope(|w, s: Mut<ScriptState>| {
            let g = &s.rt.as_ref().unwrap().game;
            let sim = w.resource::<SimState>();
            let sources = stock_sources(sim, rohssan, g);
            assert!(
                sources.contains(&rohssan_shop_chest),
                "Rohssan's XMRC shop chest must stay available while upstairs"
            );
            assert!(
                !sources.contains(&rohssan_personal),
                "Rohssan's upstairs personal quest chest must never appear even when standing beside it"
            );
            // Valid unlinked local shop merchant in Oblivion.esm (EtiraMoslinRef in HackdirtMoslinsDryGoods):
            let etira_sources = stock_sources(sim, etira, g);
            assert!(
                etira_sources.contains(&etira_shop_chest),
                "unlinked local shop merchant EtiraMoslinRef must keep her affirmative shop chest"
            );
        });
        // Visiting another cell strips unlinked local-shop fallback:
        game(w, |g| {
            g.world.get(etira).unwrap().cell = Some(lobby);
        });
        w.resource_scope(|w, s: Mut<ScriptState>| {
            let g = &s.rt.as_ref().unwrap().game;
            let sim = w.resource::<SimState>();
            assert!(stock_sources(sim, etira, g).is_empty());
        });
    });
}

// =============================================================================
// B291: Faction-Authorized Unkeyed XLOC=(level=100, key=0) Doors
// =============================================================================

#[test]
fn t134_b291_faction_door_synthetic_and_controls() {
    use fnv_game::lockpick::{opening, Opening, Refusal};
    use nvf_play::activate::{describe_with_game, Action as PromptAction};

    let make_prefix = prefix_master;
    let remap = |local: u32| FormId((1 << 24) | local);

    const GUILD_FACT: u32 = 0x2100;
    const OTHER_NPC: u32 = 0x2101;
    const KEY_FORM: u32 = 0x2102;
    const DOOR_BASE: u32 = 0x2103;
    const CELL_OUT: u32 = 0x2200;
    const CELL_IN: u32 = 0x2201;
    const D_DIRECT: u32 = 0x2300;
    const D_DIRECT_IN: u32 = 0x2301;
    const D_PARTNER_LOCK: u32 = 0x2302;
    const D_PARTNER_OWN: u32 = 0x2303;
    const D_KEYED: u32 = 0x2304;
    const D_KEYED_IN: u32 = 0x2305;
    const D_CELL_ONLY: u32 = 0x2306;
    const D_CELL_ONLY_IN: u32 = 0x2307;
    const D_NPC_OWNED: u32 = 0x2308;
    const D_NPC_OWNED_IN: u32 = 0x2309;
    const NPC_MEMBER_BASE: u32 = 0x2104;
    const NPC_MEMBER_REF: u32 = 0x2310;
    const NPC_OUTSIDER_BASE: u32 = 0x2105;
    const NPC_OUTSIDER_REF: u32 = 0x2311;

    let xloc = |level: u8, key: u32| {
        let mut d = [0u8; 12];
        d[0] = level;
        d[4..8].copy_from_slice(&key.to_le_bytes());
        sub(b"XLOC", &d)
    };
    let xtel = |dest: u32| {
        let mut d = [0u8; 28];
        d[0..4].copy_from_slice(&dest.to_le_bytes());
        sub(b"XTEL", &d)
    };
    let door_ref = |id: u32,
                    door_base: u32,
                    edid: Option<&str>,
                    partner: u32,
                    lock: Option<(u8, u32)>,
                    owner: Option<(u32, Option<i32>)>| {
        let mut body = Vec::new();
        if let Some(e) = edid {
            body.extend_from_slice(&sub(b"EDID", &cstr(e)));
        }
        body.extend_from_slice(&sub(b"NAME", &door_base.to_le_bytes()));
        body.extend_from_slice(&xtel(partner));
        if let Some((lvl, key)) = lock {
            body.extend_from_slice(&xloc(lvl, key));
        }
        if let Some((own, rnk)) = owner {
            body.extend_from_slice(&sub(b"XOWN", &own.to_le_bytes()));
            if let Some(r) = rnk {
                body.extend_from_slice(&sub(b"XRNK", &r.to_le_bytes()));
            }
        }
        body.extend_from_slice(&sub(b"DATA", &[0; 24]));
        tes4_rec(b"REFR", id, &body)
    };
    let cell = |id: u32, edid: &str, full: &str, cell_owner: Option<u32>, children: Vec<u8>| {
        let mut cbody = [
            sub(b"EDID", &cstr(edid)),
            sub(b"FULL", &cstr(full)),
            sub(b"DATA", &[1]),
        ]
        .concat();
        if let Some(o) = cell_owner {
            cbody.extend_from_slice(&sub(b"XOWN", &o.to_le_bytes()));
        }
        [
            tes4_rec(b"CELL", id, &cbody),
            tes4_grup(id.to_le_bytes(), 6, &tes4_grup(id.to_le_bytes(), 8, &children)),
        ]
        .concat()
    };

    let mut snam = [0u8; 8];
    snam[0..4].copy_from_slice(&GUILD_FACT.to_le_bytes());
    snam[4] = 1; // rank 1

    let out_children = [
        door_ref(D_DIRECT, DOOR_BASE, Some("SynthDirectDoor"), D_DIRECT_IN, Some((100, 0)), Some((GUILD_FACT, Some(1)))),
        door_ref(D_PARTNER_LOCK, DOOR_BASE, Some("SynthPartnerDoor"), D_PARTNER_OWN, Some((100, 0)), None),
        door_ref(D_KEYED, DOOR_BASE, Some("SynthKeyedDoor"), D_KEYED_IN, Some((100, KEY_FORM)), Some((GUILD_FACT, Some(0)))),
        door_ref(D_CELL_ONLY, DOOR_BASE, Some("SynthCellOnlyDoor"), D_CELL_ONLY_IN, Some((100, 0)), None),
        door_ref(D_NPC_OWNED, DOOR_BASE, Some("SynthNpcOwnedDoor"), D_NPC_OWNED_IN, Some((100, 0)), Some((OTHER_NPC, None))),
        tes4_rec(b"ACHR", NPC_MEMBER_REF, &[sub(b"NAME", &NPC_MEMBER_BASE.to_le_bytes()), sub(b"DATA", &[0; 24])].concat()),
        tes4_rec(b"ACHR", NPC_OUTSIDER_REF, &[sub(b"NAME", &NPC_OUTSIDER_BASE.to_le_bytes()), sub(b"DATA", &[0; 24])].concat()),
    ]
    .concat();
    let in_children = [
        door_ref(D_DIRECT_IN, DOOR_BASE, None, D_DIRECT, None, None),
        door_ref(D_PARTNER_OWN, DOOR_BASE, None, D_PARTNER_LOCK, None, Some((GUILD_FACT, Some(1)))),
        door_ref(D_KEYED_IN, DOOR_BASE, None, D_KEYED, None, None),
        door_ref(D_CELL_ONLY_IN, DOOR_BASE, None, D_CELL_ONLY, None, None),
        door_ref(D_NPC_OWNED_IN, DOOR_BASE, None, D_NPC_OWNED, None, None),
    ]
    .concat();

    let make_base_plugin = || {
        tes4_plugin(
            "SynthGuildDoors.esm",
            &[
                (
                    b"FACT",
                    tes4_rec(
                        b"FACT",
                        GUILD_FACT,
                        &[sub(b"EDID", b"SynthScholars\0"), sub(b"FULL", b"Cercle des Erudits\0")].concat(),
                    ),
                ),
                (
                    b"NPC_",
                    [
                        tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Player\0")),
                        tes4_rec(b"NPC_", OTHER_NPC, &sub(b"EDID", b"SynthPrivateNpc\0")),
                        tes4_rec(
                            b"NPC_",
                            NPC_MEMBER_BASE,
                            &[sub(b"EDID", b"SynthScholarNpc\0"), sub(b"SNAM", &snam)].concat(),
                        ),
                        tes4_rec(b"NPC_", NPC_OUTSIDER_BASE, &sub(b"EDID", b"SynthOutsiderNpc\0")),
                    ]
                    .concat(),
                ),
                (
                    b"KEYM",
                    tes4_rec(
                        b"KEYM",
                        KEY_FORM,
                        &[sub(b"EDID", b"SynthRealKey\0"), sub(b"FULL", b"Clef de Fer\0")].concat(),
                    ),
                ),
                (
                    b"DOOR",
                    tes4_rec(
                        b"DOOR",
                        DOOR_BASE,
                        &[sub(b"EDID", b"SynthPortalDoor\0"), sub(b"FULL", b"Porte\0")].concat(),
                    ),
                ),
                (
                    b"CELL",
                    [
                        // CELL_OUT itself has XOWN=GUILD_FACT so D_CELL_ONLY and D_NPC_OWNED test
                        // that inherited cell ownership NEVER authorizes unkeyed level=100 doors.
                        cell(CELL_OUT, "SynthCourtyard", "Cour", Some(GUILD_FACT), out_children.clone()),
                        cell(CELL_IN, "SynthSanctum", "Sanctuaire", None, in_children.clone()),
                    ]
                    .concat(),
                ),
            ],
        )
    };

    let mut state = ScriptState::over_plugins(&[make_prefix(), make_base_plugin()]);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.new_game();

    let player = FormId::PLAYER_REF;
    let guild = remap(GUILD_FACT);
    let key = remap(KEY_FORM);
    let direct = remap(D_DIRECT);
    let direct_in = remap(D_DIRECT_IN);
    let partner_lock = remap(D_PARTNER_LOCK);
    let partner_own = remap(D_PARTNER_OWN);
    let keyed = remap(D_KEYED);
    let cell_only = remap(D_CELL_ONLY);
    let npc_owned = remap(D_NPC_OWNED);
    let npc_member = remap(NPC_MEMBER_REF);
    let npc_outsider = remap(NPC_OUTSIDER_REF);

    // Build a WorldIndex for crosshair prompt verification.
    let mut world_ix = fnv_world::WorldIndex::default();
    for (c, name) in [(remap(CELL_OUT).0, "Cour"), (remap(CELL_IN).0, "Sanctuaire")] {
        world_ix.cells.insert(
            c,
            fnv_world::Cell {
                form_id: c,
                name: Some(name.into()),
                ..Default::default()
            },
        );
    }
    let prompt_of = |g: &Game<'static>, door: FormId| {
        let sim = SimState {
            forms: g.world.forms,
            refs: g.world.placed,
            world: fnv_sim::World::restore(g.world.forms, g.world.placed, &g.world.snapshot())
                .unwrap(),
        };
        describe_with_game(&sim, &world_ix, Some(g), door.0)
    };

    // 1. Non-member (rank -1): ALL doors blocked across activation, lockpick, prompt, nav, AI!
    for d in [direct, direct_in, partner_lock, partner_own, keyed, cell_only, npc_owned] {
        assert!(g.door_locked_against(player, d), "{d} must block non-member");
        assert!(crate::pilot::requires_missing_key(g, d.0));
        assert!(crate::pilot::paired_lock(g, d.0).is_some());
        assert_eq!(opening(g, d, 100.0), Opening::Refused(Refusal::RequiresKey));
        assert!(matches!(
            prompt_of(g, d),
            Some((_, PromptAction::Locked { level: 100 }))
        ));
    }
    // AI consumer check: rank-1 NPC passes direct & partner doors; outsider NPC is blocked.
    assert!(!crate::ai::portal_locked(g, npc_member, direct));
    assert!(!crate::ai::portal_locked(g, npc_member, partner_lock));
    assert!(crate::ai::portal_locked(g, npc_outsider, direct));
    assert!(crate::ai::portal_locked(g, npc_outsider, partner_lock));

    // 2. Lower-rank member (rank 0 < XRNK 1): STILL blocked!
    g.run_query(
        "Begin Function { }\nplayer.SetFactionRank SynthScholars 0\nEnd\n",
        Default::default(),
    )
    .unwrap();
    for d in [direct, partner_lock] {
        assert!(g.door_locked_against(player, d), "rank 0 must remain blocked when XRNK=1");
        assert!(crate::pilot::requires_missing_key(g, d.0));
    }

    // 3. Qualified unexpelled member (rank 1 >= XRNK 1): direct & paired-partner doors open!
    g.run_query(
        "Begin Function { }\nplayer.SetFactionRank SynthScholars 1\nEnd\n",
        Default::default(),
    )
    .unwrap();
    for d in [direct, direct_in, partner_lock, partner_own] {
        assert!(!g.door_locked_against(player, d), "rank 1 must pass {d}");
        assert!(!crate::pilot::requires_missing_key(g, d.0));
        assert!(crate::pilot::paired_lock(g, d.0).is_none());
        assert_eq!(opening(g, d, 0.0), Opening::NotLocked);
        assert!(
            matches!(prompt_of(g, d), Some((_, PromptAction::Travel { .. }))),
            "authorized door {d} must show Travel prompt, not Locked"
        );
    }
    // Real player activation teleports cleanly WITHOUT permanently unlocking the door!
    let act = g.activate(player, direct, fnv_game::game::ActMode::Default).unwrap();
    assert_eq!(act["result"], serde_json::json!("teleported"));
    assert_eq!(g.cell_of(player), Some(remap(CELL_IN)));
    assert!(
        g.world.lock_of(direct).unwrap().locked,
        "faction passage must NOT destroy the lock for non-members/expelled actors"
    );
    let act_p = g.activate(player, partner_lock, fnv_game::game::ActMode::Default).unwrap();
    assert_eq!(act_p["result"], serde_json::json!("teleported"));
    assert_eq!(g.cell_of(player), Some(remap(CELL_IN)));

    // Negative controls while player is qualified (rank 1, unexpelled):
    assert!(g.door_locked_against(player, keyed), "key != 0 door MUST still require physical key");
    assert!(g.door_locked_against(player, cell_only), "CELL-only XOWN MUST NOT authorize level=100 door");
    assert!(g.door_locked_against(player, npc_owned), "NPC_ ref XOWN MUST NOT fall through to CELL faction");
    // Adding the real physical key unlocks D_KEYED cleanly:
    g.world.add_item(player, key, 1).unwrap();
    assert!(!g.door_locked_against(player, keyed));

    // 4. Expelled member via OBScript SetPCExpelled (0x10C2): syncs with GetPCExpelled (0x10C1)
    // and IMMEDIATELY blocks direct & partner doors again!
    g.run_query(
        "Begin Function { }\nSetPCExpelled SynthScholars 1\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(g.is_pc_expelled(guild));
    assert!(g.player.expelled_from.contains(&guild));
    assert!(g.oblivion_scripts.expelled_factions.contains(&guild));
    let expelled_val = g
        .run_query(
            "Begin Function { }\nSetFunctionValue (GetPCExpelled SynthScholars)\nEnd\n",
            Default::default(),
        )
        .unwrap();
    assert_eq!(expelled_val, fnv_script::vm::XVal::Num(1.0));
    for d in [direct, partner_lock] {
        assert!(g.door_locked_against(player, d), "expelled member MUST be blocked on {d}");
        assert!(crate::pilot::requires_missing_key(g, d.0));
        let denied = g.activate(player, d, fnv_game::game::ActMode::Default).unwrap();
        assert_eq!(denied["result"], serde_json::json!("locked"));
        assert_eq!(denied["level"], serde_json::json!(100));
    }
    // Reinstatement restores access:
    g.run_query(
        "Begin Function { }\nSetPCExpelled SynthScholars 0\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(!g.is_pc_expelled(guild));
    assert!(!g.door_locked_against(player, direct));

    // 5. Explicit runtime script Lock 100 MUST block even an unexpelled rank-1 member across
    // cold save/reload until explicit Unlock!
    g.run_query(
        "Begin Function { }\nSynthDirectDoor.Lock 100\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(g.door_locked_against(player, direct), "runtime Lock 100 must block faction door");
    assert!(crate::pilot::requires_missing_key(g, direct.0));
    let mut cold = reload(g);
    assert!(
        cold.door_locked_against(player, direct),
        "runtime script lock must persist across cold save/reload"
    );
    cold.run_query(
        "Begin Function { }\nSynthDirectDoor.Unlock\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(!cold.door_locked_against(player, direct));

    // 6. Winning override plugin raising XRNK from 1 -> 2 blocks rank-1 member without recompile!
    let override_door = door_ref(
        (1 << 24) | D_DIRECT,
        (1 << 24) | DOOR_BASE,
        Some("SynthDirectDoor"),
        (1 << 24) | D_DIRECT_IN,
        Some((100, 0)),
        Some(((1 << 24) | GUILD_FACT, Some(2))),
    );
    let override_cell = cell(
        (1 << 24) | CELL_OUT,
        "SynthCourtyard",
        "Cour",
        Some((1 << 24) | GUILD_FACT),
        override_door,
    );
    let rank_patch = tes4_plugin_with_masters(
        "RankOverride.esp",
        &["Prefix.esm", "SynthGuildDoors.esm"],
        &[(b"CELL", override_cell)],
    );
    let mut patched = ScriptState::over_plugins(&[make_prefix(), make_base_plugin(), rank_patch]);
    let pg = &mut patched.rt.as_mut().unwrap().game;
    pg.new_game();
    pg.run_query(
        "Begin Function { }\nplayer.SetFactionRank SynthScholars 1\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(
        pg.door_locked_against(player, direct),
        "winning override XRNK=2 must block rank-1 player"
    );
    pg.run_query(
        "Begin Function { }\nplayer.SetFactionRank SynthScholars 2\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(!pg.door_locked_against(player, direct));
}

#[test]
fn t134_b291_installed_arcane_university_and_wellspring_doors() {
    installed(|mut state| {
        let g = &mut state.rt.as_mut().unwrap().game;
        let player = FormId::PLAYER_REF;
        let au_door_01 = FormId(0x0007_1C1A); // AUDoor01 (XOWN=MagesGuild, XRNK=1)
        let au_door_02 = FormId(0x0007_1C19); // AUDoor02 (XOWN=MagesGuild, XRNK=1)
        let au_hall = FormId(0x0002_C40C); // Unnamed AU courtyard door (XOWN=MagesGuild, XRNK=1)
        let au_enchant = FormId(0x0002_C40B); // ICArcaneUEnchantersDoor (partner 0x2C1CE XOWN=MagesGuild, XRNK=1)
        let se09_sanctum = FormId(0x0004_405F); // SE09SanctumOuterDoorREF (XOWN=SERelmynaSanctumFaction)
        let wellspring_exit = FormId(0x0005_3FB5); // WellspringCaveExit02 (XLOC=(100, key=0x0006B396))
        let wellspring_key = FormId(0x0006_B396);

        // Non-member & rank-0 Mages Guild: all AU doors blocked.
        for d in [au_door_01, au_door_02, au_hall, au_enchant, se09_sanctum, wellspring_exit] {
            assert!(crate::pilot::requires_missing_key(g, d.0), "{d} must be locked for non-member");
        }
        g.run_query("Begin Function { }\nplayer.SetFactionRank MagesGuild 0\nEnd\n", Default::default()).unwrap();
        for d in [au_door_01, au_door_02, au_hall, au_enchant] {
            assert!(crate::pilot::requires_missing_key(g, d.0), "{d} requires MagesGuild rank >= 1");
        }

        // Rank-1 Mages Guild (Associate): AU doors open; Wellspring & SE09 remain locked!
        g.run_query("Begin Function { }\nplayer.SetFactionRank MagesGuild 1\nEnd\n", Default::default()).unwrap();
        for d in [au_door_01, au_door_02, au_hall, au_enchant] {
            assert!(!crate::pilot::requires_missing_key(g, d.0), "{d} must open at MagesGuild rank 1");
            assert!(!g.door_locked_against(player, d));
        }
        let act = g.activate(player, au_door_01, fnv_game::game::ActMode::Default).unwrap();
        assert_eq!(act["result"], serde_json::json!("teleported"));
        assert!(crate::pilot::requires_missing_key(g, se09_sanctum.0));
        assert!(crate::pilot::requires_missing_key(g, wellspring_exit.0));

        // Expelled from Mages Guild -> AU doors blocked again!
        g.run_query("Begin Function { }\nSetPCExpelled MagesGuild 1\nEnd\n", Default::default()).unwrap();
        for d in [au_door_01, au_door_02, au_hall, au_enchant] {
            assert!(crate::pilot::requires_missing_key(g, d.0), "expelled player must be blocked on {d}");
        }
        g.run_query("Begin Function { }\nSetPCExpelled MagesGuild 0\nEnd\n", Default::default()).unwrap();
        assert!(!crate::pilot::requires_missing_key(g, au_door_01.0));

        // Runtime script Lock 100 on AUDoor01 -> stays locked until Unlock!
        g.run_query("Begin Function { }\nAUDoor01.Lock 100\nEnd\n", Default::default()).unwrap();
        assert!(crate::pilot::requires_missing_key(g, au_door_01.0));
        g.run_query("Begin Function { }\nAUDoor01.Unlock\nEnd\n", Default::default()).unwrap();
        assert!(!crate::pilot::requires_missing_key(g, au_door_01.0));

        // WellspringCaveExit02 has real key != 0 -> only opens when carrying Wellspring key.
        assert!(crate::pilot::requires_missing_key(g, wellspring_exit.0));
        g.world.add_item(player, wellspring_key, 1).unwrap();
        assert!(!crate::pilot::requires_missing_key(g, wellspring_exit.0));
    });
}

#[test]
fn t134_b291_unified_npc_routing_script_lock_and_hinge_policy() {
    use crate::ai::{actor_can_attempt_local_door, dispatch_local_doors, portal_locked};
    use crate::navmesh::bridge::hinge_route;
    use crate::pilot::{add_hinge_stop_with_game, exclude_unusable_oblivion_doors};
    use fnv_nav::{graph::DoorLock, pathgrid::PathGrids, DoorStop, Leg, NavGraph, Path, PathParams, Place, Space};
    use fnv_phys::{PhysParams, PhysWorld};
    use nvf_play::phys::{deferred::DeferredWorld, PhysState, PosedDoor};

    let make_prefix = prefix_master;
    let remap = |local: u32| FormId((1 << 24) | local);
    let local_id = |local: u32| (1 << 24) | local;

    const GUILD_FACT: u32 = 0x2600;
    const KEY_FORM: u32 = 0x2601;
    const DOOR_BASE: u32 = 0x2602;
    const ACTI_BASE: u32 = 0x2603;
    const NPC_MEMBER_BASE: u32 = 0x2604;
    const NPC_OUTSIDER_BASE: u32 = 0x2605;
    const PACK_TRAVEL_B: u32 = 0x2606;
    const CELL_A: u32 = 0x2610;
    const CELL_B: u32 = 0x2611;
    const NPC_MEMBER_REF: u32 = 0x2620;
    const NPC_OUTSIDER_REF: u32 = 0x2621;
    const D_FACT_A: u32 = 0x2630;
    const D_FACT_B: u32 = 0x2631;
    const D_KEY_A: u32 = 0x2632;
    const D_KEY_B: u32 = 0x2633;
    const D_CELL_A: u32 = 0x2634;
    const D_CELL_B: u32 = 0x2635;
    const D_HINGE: u32 = 0x2636;
    const TARGET_ACTI: u32 = 0x2637;
    const MARKER_B: u32 = 0x2638;

    let make_door = |id: u32,
                     edid: &str,
                     pos: [f32; 3],
                     lock: Option<(u8, u32)>,
                     owner: Option<(u32, Option<i32>)>,
                     dest: Option<(u32, [f32; 3])>| {
        let mut body = sub(b"EDID", &cstr(edid));
        body.extend_from_slice(&sub(b"NAME", &local_id(DOOR_BASE).to_le_bytes()));
        if let Some((lvl, key)) = lock {
            let mut xloc = [0u8; 12];
            xloc[0] = lvl;
            if key != 0 {
                xloc[4..8].copy_from_slice(&local_id(key).to_le_bytes());
            }
            body.extend_from_slice(&sub(b"XLOC", &xloc));
        }
        if let Some((own, rnk)) = owner {
            body.extend_from_slice(&sub(b"XOWN", &local_id(own).to_le_bytes()));
            if let Some(r) = rnk {
                body.extend_from_slice(&sub(b"XRNK", &r.to_le_bytes()));
            }
        }
        if let Some((partner, p)) = dest {
            let mut xtel = Vec::with_capacity(28);
            xtel.extend_from_slice(&local_id(partner).to_le_bytes());
            for v in p {
                xtel.extend_from_slice(&v.to_le_bytes());
            }
            for _ in 0..3 {
                xtel.extend_from_slice(&0f32.to_le_bytes());
            }
            body.extend_from_slice(&sub(b"XTEL", &xtel));
        }
        let mut data = Vec::with_capacity(24);
        for v in pos {
            data.extend_from_slice(&v.to_le_bytes());
        }
        for _ in 0..3 {
            data.extend_from_slice(&0f32.to_le_bytes());
        }
        body.extend_from_slice(&sub(b"DATA", &data));
        tes4_rec(b"REFR", local_id(id), &body)
    };

    let mut snam = local_id(GUILD_FACT).to_le_bytes().to_vec();
    snam.extend_from_slice(&[1u8, 0, 0, 0]);
    let pkdt = {
        let mut raw = [0u8; 8];
        raw[4] = fnv_game::package::PackageType::Travel.code();
        raw
    };
    let pldt = {
        let mut raw = [0u8; 12];
        // PLDT type 0 = NearReference (MARKER_B in CELL_B)
        raw[4..8].copy_from_slice(&local_id(MARKER_B).to_le_bytes());
        raw[8..12].copy_from_slice(&64i32.to_le_bytes());
        raw
    };
    let psdt = [255u8, 255u8, 0, 0, 24u8, 0, 0, 0];
    let pack = tes4_rec(
        b"PACK",
        local_id(PACK_TRAVEL_B),
        &[
            sub(b"EDID", b"SynthTravelToB\0"),
            sub(b"PKDT", &pkdt),
            sub(b"PLDT", &pldt),
            sub(b"PSDT", &psdt),
        ]
        .concat(),
    );

    let acti_ref = |id: u32, pos: [f32; 3]| {
        let mut data = Vec::with_capacity(24);
        for v in pos {
            data.extend_from_slice(&v.to_le_bytes());
        }
        for _ in 0..3 {
            data.extend_from_slice(&0f32.to_le_bytes());
        }
        tes4_rec(
            b"REFR",
            local_id(id),
            &[
                sub(b"NAME", &local_id(ACTI_BASE).to_le_bytes()),
                sub(b"DATA", &data),
            ]
            .concat(),
        )
    };
    let achr_ref = |id: u32, base: u32| {
        tes4_rec(
            b"ACHR",
            local_id(id),
            &[
                sub(b"NAME", &local_id(base).to_le_bytes()),
                sub(b"DATA", &[0; 24]),
            ]
            .concat(),
        )
    };

    let cell_a_children = [
        achr_ref(NPC_MEMBER_REF, NPC_MEMBER_BASE),
        achr_ref(NPC_OUTSIDER_REF, NPC_OUTSIDER_BASE),
        make_door(
            D_FACT_A,
            "SynthFactDoorA",
            [100., 0., 0.],
            Some((100, 0)),
            Some((GUILD_FACT, Some(1))),
            Some((D_FACT_B, [0., 0., 0.])),
        ),
        make_door(
            D_KEY_A,
            "SynthKeyDoorA",
            [200., 0., 0.],
            Some((100, KEY_FORM)),
            Some((GUILD_FACT, Some(1))),
            Some((D_KEY_B, [0., 0., 0.])),
        ),
        make_door(
            D_CELL_A,
            "SynthCellDoorA",
            [300., 0., 0.],
            Some((100, 0)),
            None, // inherits CELL_A XOWN = GUILD_FACT only!
            Some((D_CELL_B, [0., 0., 0.])),
        ),
        make_door(
            D_HINGE,
            "SynthGuildHinge",
            [128., 0., 0.],
            Some((100, 0)),
            Some((GUILD_FACT, Some(1))),
            None,
        ),
        acti_ref(TARGET_ACTI, [256., 0., 0.]),
    ]
    .concat();
    let cell_b_children = [
        make_door(
            D_FACT_B,
            "SynthFactDoorB",
            [0., 0., 0.],
            None,
            None,
            Some((D_FACT_A, [100., 0., 0.])),
        ),
        make_door(
            D_KEY_B,
            "SynthKeyDoorB",
            [50., 0., 0.],
            None,
            None,
            Some((D_KEY_A, [200., 0., 0.])),
        ),
        make_door(
            D_CELL_B,
            "SynthCellDoorB",
            [100., 0., 0.],
            None,
            None,
            Some((D_CELL_A, [300., 0., 0.])),
        ),
        acti_ref(MARKER_B, [0., 128., 0.]),
    ]
    .concat();

    let wrap_cell = |id: u32, edid: &str, own: Option<u32>, children: Vec<u8>| {
        let mut body = [sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat();
        if let Some(o) = own {
            body.extend_from_slice(&sub(b"XOWN", &local_id(o).to_le_bytes()));
        }
        [
            tes4_rec(b"CELL", local_id(id), &body),
            tes4_grup(
                local_id(id).to_le_bytes(),
                6,
                &tes4_grup(local_id(id).to_le_bytes(), 8, &children),
            ),
        ]
        .concat()
    };

    let glob = |id: u32, edid: &str, v: f32| {
        tes4_rec(
            b"GLOB",
            local_id(id),
            &[
                sub(b"EDID", &cstr(edid)),
                sub(b"FNAM", b"f"),
                sub(b"FLTV", &v.to_le_bytes()),
            ]
            .concat(),
        )
    };
    let plugin = tes4_plugin_with_masters(
        "SynthUnifiedDoors.esm",
        &["Prefix.esm"],
        &[
            (
                b"GLOB",
                [
                    glob(0x2650, "GameYear", 3.),
                    glob(0x2651, "GameMonth", 8.),
                    glob(0x2652, "GameDay", 27.),
                    glob(0x2653, "GameDaysPassed", 1.),
                    glob(0x2654, "GameHour", 12.),
                ]
                .concat(),
            ),
            (
                b"FACT",
                tes4_rec(b"FACT", local_id(GUILD_FACT), &sub(b"EDID", b"SynthOrder\0")),
            ),
            (
                b"KEYM",
                tes4_rec(b"KEYM", local_id(KEY_FORM), &sub(b"EDID", b"SynthKey\0")),
            ),
            (
                b"DOOR",
                tes4_rec(b"DOOR", local_id(DOOR_BASE), &sub(b"EDID", b"SynthDoor\0")),
            ),
            (
                b"ACTI",
                tes4_rec(b"ACTI", local_id(ACTI_BASE), &sub(b"EDID", b"SynthLever\0")),
            ),
            (
                b"NPC_",
                [
                    tes4_rec(
                        b"NPC_",
                        local_id(NPC_MEMBER_BASE),
                        &[
                            sub(b"EDID", b"SynthMemberNpc\0"),
                            sub(b"SNAM", &snam),
                            sub(b"PKID", &local_id(PACK_TRAVEL_B).to_le_bytes()),
                        ]
                        .concat(),
                    ),
                    tes4_rec(
                        b"NPC_",
                        local_id(NPC_OUTSIDER_BASE),
                        &sub(b"EDID", b"SynthOutsiderNpc\0"),
                    ),
                ]
                .concat(),
            ),
            (b"PACK", pack),
            (
                b"CELL",
                [
                    wrap_cell(CELL_A, "SynthHallA", Some(GUILD_FACT), cell_a_children),
                    wrap_cell(CELL_B, "SynthHallB", None, cell_b_children),
                ]
                .concat(),
            ),
        ],
    );

    let mut state = ScriptState::over_plugins(&[make_prefix(), plugin]);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.new_game();
    g.cfg.package_interval = Some(1.0);

    let member = remap(NPC_MEMBER_REF);
    let outsider = remap(NPC_OUTSIDER_REF);
    let d_fact_a = remap(D_FACT_A);
    let d_fact_b = remap(D_FACT_B);
    let d_key_a = remap(D_KEY_A);
    let d_key_b = remap(D_KEY_B);
    let d_cell_a = remap(D_CELL_A);
    let d_cell_b = remap(D_CELL_B);
    let d_hinge = remap(D_HINGE);
    let cell_a = remap(CELL_A);
    let cell_b = remap(CELL_B);

    // --- Part A: H2 unified NPC policy across loaded AI, activation, and unloaded low_travel ---
    // 1. Direct faction unkeyed (100, 0): member passes from BOTH sides; lock stays preserved!
    assert!(!portal_locked(g, member, d_fact_a));
    assert!(!portal_locked(g, member, d_fact_b));
    assert!(portal_locked(g, outsider, d_fact_a) && portal_locked(g, outsider, d_fact_b));
    assert!(actor_can_attempt_local_door(g, member, d_hinge));
    assert!(!actor_can_attempt_local_door(g, outsider, d_hinge));

    // Loaded local door dispatch opens hinge for member while preserving its lock!
    assert_eq!(dispatch_local_doors(g, [(member, d_hinge)]), 1);
    assert!(g.world.peek(d_hinge).is_some_and(|s| s.open));
    assert!(
        g.world.lock_of(d_hinge).is_some_and(|l| l.locked),
        "NPC local-door passage must preserve lock state"
    );
    g.world.get(d_hinge).unwrap().open = false;

    // Activation from both sides preserves lock and keeps outsider blocked:
    let a_act = g.activate(member, d_fact_a, fnv_game::game::ActMode::Default).unwrap();
    assert_eq!(a_act["result"], serde_json::json!("teleported"));
    assert!(g.world.lock_of(d_fact_a).is_some_and(|l| l.locked));
    let b_act = g.activate(member, d_fact_b, fnv_game::game::ActMode::Default).unwrap();
    assert_eq!(b_act["result"], serde_json::json!("teleported"));
    assert!(g.world.lock_of(d_fact_a).is_some_and(|l| l.locked));
    let out_act = g.activate(outsider, d_fact_a, fnv_game::game::ActMode::Default).unwrap();
    assert_eq!(out_act["result"], serde_json::json!("locked"));

    // 2. Keyed RequiresKey (100, KEY) and inherited CELL ownership block even owning faction NPC!
    assert!(portal_locked(g, member, d_key_a) && portal_locked(g, member, d_key_b));
    assert!(portal_locked(g, member, d_cell_a) && portal_locked(g, member, d_cell_b));
    assert_eq!(
        g.activate(member, d_key_a, fnv_game::game::ActMode::Default).unwrap()["result"],
        serde_json::json!("locked")
    );
    assert_eq!(
        g.activate(member, d_cell_a, fnv_game::game::ActMode::Default).unwrap()["result"],
        serde_json::json!("locked")
    );

    // 3. Runtime OBScript Lock 100 blocks EVEN the owning faction NPC across ALL paths!
    g.run_query(
        "Begin Function { }\nSynthFactDoorA.Lock 100\nSynthGuildHinge.Lock 100\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(portal_locked(g, member, d_fact_a) && portal_locked(g, member, d_fact_b));
    assert!(!actor_can_attempt_local_door(g, member, d_hinge));
    assert_eq!(
        g.activate(member, d_fact_a, fnv_game::game::ActMode::Default).unwrap()["result"],
        serde_json::json!("locked")
    );
    assert!(g.world.lock_of(d_fact_a).is_some_and(|l| l.locked));
    assert_eq!(dispatch_local_doors(g, [(member, d_hinge)]), 0);

    // Unloaded low_travel MUST respect script Lock 100 (and keyed/cell-owned portals):
    g.world.get(member).unwrap().cell = Some(cell_a);
    g.world.get(member).unwrap().pos = [0., 0., 0.];
    g.extra.entry(member).or_default().current_package = None;
    g.extra.entry(member).or_default().package_goal_met = false;
    g.extra.entry(member).or_default().package_due = None;
    g.loaded_cells.clear();
    g.world.advance_hours(1.0).unwrap();
    g.time += 2.0;
    g.tick();
    g.world.advance_hours(1.0).unwrap();
    g.time += 2.0;
    g.tick();
    assert_eq!(
        g.cell_of(member),
        Some(cell_a),
        "unloaded low_travel must NOT cross script-locked, keyed, or cell-owned doors"
    );

    // Clearing the script lock via Unlock + re-locking to authored non-scripted state lets
    // unloaded low_travel traverse D_FACT_A into CELL_B!
    g.run_query(
        "Begin Function { }\nSynthFactDoorA.Unlock\nSynthGuildHinge.Unlock\nEnd\n",
        Default::default(),
    )
    .unwrap();
    g.world.lock(d_fact_a, Some(100)).unwrap();
    g.world.lock(d_hinge, Some(100)).unwrap();
    g.extra.entry(member).or_default().package_due = None;
    assert!(!g.script_locked(d_fact_a));
    assert!(!g.npc_door_locked_against(member, d_fact_a));
    g.world.advance_hours(1.0).unwrap();
    g.time += 2.0;
    g.tick();
    g.world.advance_hours(1.0).unwrap();
    g.time += 2.0;
    g.tick();
    assert_eq!(
        g.cell_of(member),
        Some(cell_b),
        "unloaded low_travel must traverse authorized unkeyed faction door"
    );
    assert!(
        g.world.lock_of(d_fact_a).is_some_and(|l| l.locked),
        "unloaded low_travel must preserve door lock"
    );

    // Giving KEY to member unlocks keyed portal D_KEY_A:
    g.world.add_item(member, remap(KEY_FORM), 1).unwrap();
    assert!(!portal_locked(g, member, d_key_a) && !portal_locked(g, member, d_key_b));

    // --- Part B: M1 Pilot Hinge Policy (filter_player_portals + hinge_route + partition_approach + add_hinge_stop_with_game) ---
    let mut phys = PhysState::default();
    phys.space = nvf_play::phys::cells::Space::Interior(cell_a.0);
    phys.world = DeferredWorld::new(PhysWorld::new(PhysParams::default()));
    phys.player = Some(phys.world.add_character(0, Default::default(), [0., 0., 3.]));
    phys.player.as_mut().unwrap().grounded = true;
    // Floor across both rooms, partition walls at x=128 leaving doorway at y=-40..40 closed by D_HINGE,
    // and TARGET_ACTI beyond the doorway at x=256.
    assert!(phys.world.add_static_box(1, [128., 0., -8.], [260., 220., 8.]));
    assert!(phys.world.add_static_box(2, [128., 130., 64.], [8., 90., 64.]));
    assert!(phys.world.add_static_box(3, [128., -130., 64.], [8., 90., 64.]));
    assert!(phys.world.add_static_box(d_hinge.0, [128., 0., 64.], [6., 42., 64.]));
    assert!(phys.world.add_static_box(remap(TARGET_ACTI).0, [256., 0., 40.], [20., 20., 40.]));
    phys.world.update_queries();
    phys.doors.insert(
        d_hinge.0,
        PosedDoor {
            pose: fnv_phys::world::RefPose {
                form_id: d_hinge.0,
                position: [128., 0., 64.],
                rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
                scale: 1.0,
            },
            bodies: nvf_play::phys::prepare::DoorBodies {
                anim: Default::default(),
                objects: vec![],
            },
            open_by_default: false,
            shown: None,
            solid: None,
        },
    );

    let grid = PathGrids::default();
    let mut nav = NavGraph::default();
    nav.door_locks.insert(
        d_hinge.0,
        DoorLock {
            level: 100,
            key: None,
        },
    );
    let space = Space::Interior(cell_a.0);
    let from = Place {
        space,
        pos: [0., 0., 3.],
    };
    let goal = Place {
        space,
        pos: [256., 0., 0.],
    };
    let ext_path = |door: u32| Path {
        legs: vec![Leg {
            space: Space::World(0x3C),
            points: vec![[0., 0., 3.], [64., 0., 3.]],
            door: None,
            door_stops: vec![DoorStop { door, point: 0 }],
            hops: vec![],
            corridor: vec![],
        }],
        length: 64.,
        expanded: 0,
        start_snap: 0.,
        goal_snap: 0.,
    };
    let int_partition_path = || Path {
        legs: vec![Leg {
            space,
            points: vec![[0., 0., 3.], [128., 0., 3.], [256., 0., 0.]],
            door: None,
            door_stops: vec![],
            hops: vec![],
            corridor: vec![],
        }],
        length: 256.,
        expanded: 0,
        start_snap: 0.,
        goal_snap: 0.,
    };

    let hinge_goal = [200., 0., 3.];
    // 1. Unauthorized player: hinge refused in filter_player_portals, add_hinge_stop_with_game, partition_approach & hinge_route!
    let mut params = PathParams {
        opens_doors: true,
        ..Default::default()
    };
    exclude_unusable_oblivion_doors(&grid, &nav, g, from, goal, &[], &mut params);
    assert!(params.refused_doors.contains(&d_hinge.0));
    assert!(!params.owned_doors.contains(&d_hinge.0));
    assert!(!add_hinge_stop_with_game(
        &mut ext_path(d_hinge.0),
        &g.world,
        Some(g),
        &mut phys,
        &params.refused_doors,
    ));
    assert!(!add_hinge_stop_with_game(
        &mut int_partition_path(),
        &g.world,
        Some(g),
        &mut phys,
        &params.refused_doors,
    ));
    assert!(hinge_route(&mut phys, &grid, &nav, from, hinge_goal, &params).is_none());

    // 2. Authorized faction member: physically locked hinge admitted in ALL 4 pilot hinge paths!
    g.run_query(
        "Begin Function { }\nplayer.SetFactionRank SynthOrder 1\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(g.world.lock_of(d_hinge).is_some_and(|l| l.locked));
    let mut auth_params = PathParams {
        opens_doors: true,
        ..Default::default()
    };
    exclude_unusable_oblivion_doors(&grid, &nav, g, from, goal, &[], &mut auth_params);
    assert!(auth_params.owned_doors.contains(&d_hinge.0));
    assert!(!auth_params.refused_doors.contains(&d_hinge.0));
    assert!(add_hinge_stop_with_game(
        &mut ext_path(d_hinge.0),
        &g.world,
        Some(g),
        &mut phys,
        &auth_params.refused_doors,
    ));
    let mut part_path = int_partition_path();
    assert!(add_hinge_stop_with_game(
        &mut part_path,
        &g.world,
        Some(g),
        &mut phys,
        &auth_params.refused_doors,
    ));
    assert_eq!(
        part_path.legs[0].door_stops.first().map(|s| s.door),
        Some(d_hinge.0),
        "partition_approach must admit faction-authorized physically-locked hinge"
    );
    let hinge_routed = hinge_route(&mut phys, &grid, &nav, from, hinge_goal, &auth_params)
        .expect("hinge_route must admit faction-authorized hinge indexed in nav.door_locks");
    assert_eq!(
        hinge_routed.legs[0].door_stops.first().map(|s| s.door),
        Some(d_hinge.0)
    );

    // 3. Runtime script Lock 100 OR expulsion rejects hinge again across ALL 4 pilot hinge paths!
    for mode in ["script_lock", "expelled"] {
        if mode == "script_lock" {
            g.run_query(
                "Begin Function { }\nSynthGuildHinge.Lock 100\nEnd\n",
                Default::default(),
            )
            .unwrap();
        } else {
            g.run_query(
                "Begin Function { }\nSynthGuildHinge.Unlock\nSetPCExpelled SynthOrder 1\nEnd\n",
                Default::default(),
            )
            .unwrap();
            g.world.lock(d_hinge, Some(100)).unwrap();
        }
        let mut denied_params = PathParams {
            opens_doors: true,
            ..Default::default()
        };
        exclude_unusable_oblivion_doors(&grid, &nav, g, from, goal, &[], &mut denied_params);
        assert!(denied_params.refused_doors.contains(&d_hinge.0), "{mode}");
        assert!(!denied_params.owned_doors.contains(&d_hinge.0), "{mode}");
        assert!(
            !add_hinge_stop_with_game(
                &mut ext_path(d_hinge.0),
                &g.world,
                Some(g),
                &mut phys,
                &[],
            ),
            "exterior DoorStop must reject locked hinge even without refused_doors ({mode})"
        );
        assert!(
            hinge_route(&mut phys, &grid, &nav, from, hinge_goal, &denied_params).is_none(),
            "hinge_route must reject denied hinge ({mode})"
        );
    }
}

// =============================================================================
// B292: Live Non-Headless Carried BOOK Reading
// =============================================================================

#[test]
fn t134_b292_live_carried_book_equip_use_skill_and_controls() {
    use fnv_game::game::menus;

    let make_prefix = prefix_master;
    let remap = |local: u32| FormId((1 << 24) | local);

    const READ_COUNT_GLOB: u32 = 0x3100;
    const QUEST_BOOK_SCPT: u32 = 0x3101;
    const QUEST_BOOK: u32 = 0x3102;
    const SKILL_BOOK: u32 = 0x3103;
    const ENCH_FORM: u32 = 0x3104;
    const ENCH_SCROLL: u32 = 0x3105;
    const OTHER_NPC_BASE: u32 = 0x3106;
    const OTHER_NPC_REF: u32 = 0x3107;
    const BOOK_CELL: u32 = 0x3108;

    let table = fnv_script::FunctionTable::oblivion_builtin().unwrap();
    let local_id = |id: u32| (1 << 24) | id;
    let env = super::super::SynthCompileEnv(vec![
        ("SynthReadCount".into(), local_id(READ_COUNT_GLOB), *b"GLOB"),
        ("player".into(), FormId::PLAYER_REF.0, *b"ACHR"),
    ]);
    let book_script = super::super::scpt_rec(
        local_id(QUEST_BOOK_SCPT),
        "SynthQuestBookScript",
        "scn SynthQuestBookScript\nBegin OnEquip player\n  set SynthReadCount to SynthReadCount + 1\nEnd\n",
        &table,
        &env,
    );

    // TES4 BOOK DATA: flags(u8), teaches(i8), value(i32), weight(f32) = 10 bytes.
    let book_data = |flags: u8, teaches: i8| {
        let mut d = Vec::with_capacity(10);
        d.push(flags);
        d.push(teaches as u8);
        d.extend_from_slice(&25i32.to_le_bytes());
        d.extend_from_slice(&1.0f32.to_le_bytes());
        sub(b"DATA", &d)
    };
    let quest_book_rec = tes4_rec_flags(
        b"BOOK",
        0x0000_0400, // Quest Item flag
        local_id(QUEST_BOOK),
        &[
            sub(b"EDID", b"SynthSealedOrders\0"),
            sub(b"FULL", b"Ordres Scelles\0"),
            sub(b"DESC", b"Read carefully.\0"),
            sub(b"SCRI", &local_id(QUEST_BOOK_SCPT).to_le_bytes()),
            book_data(1, -1), // scroll, teaches none
        ]
        .concat(),
    );
    let skill_book_rec = tes4_rec(
        b"BOOK",
        local_id(SKILL_BOOK),
        &[
            sub(b"EDID", b"SynthBladeTome\0"),
            sub(b"FULL", b"Traite de Lame\0"),
            sub(b"DESC", b"Lessons of steel.\0"),
            book_data(0, 2), // teaches TES4 skill index 2 = Blade (AV 14)
        ]
        .concat(),
    );
    let ench_scroll_rec = tes4_rec(
        b"BOOK",
        local_id(ENCH_SCROLL),
        &[
            sub(b"EDID", b"SynthFireScroll\0"),
            sub(b"FULL", b"Parchemin de Feu\0"),
            sub(b"ENAM", &local_id(ENCH_FORM).to_le_bytes()),
            book_data(1, -1),
        ]
        .concat(),
    );

    let plugin = tes4_plugin_with_masters(
        "SynthBooks.esm",
        &["Prefix.esm"],
        &[
            (
                b"GLOB",
                super::super::glob_rec(local_id(READ_COUNT_GLOB), "SynthReadCount"),
            ),
            (b"SCPT", book_script),
            (
                b"ENCH",
                tes4_rec(
                    b"ENCH",
                    local_id(ENCH_FORM),
                    &sub(b"EDID", b"SynthScrollEnch\0"),
                ),
            ),
            (
                b"NPC_",
                tes4_rec(
                    b"NPC_",
                    local_id(OTHER_NPC_BASE),
                    &sub(b"EDID", b"SynthOtherNpc\0"),
                ),
            ),
            (
                b"CELL",
                [
                    tes4_rec(
                        b"CELL",
                        local_id(BOOK_CELL),
                        &[sub(b"EDID", b"SynthBookCell\0"), sub(b"DATA", &[1])].concat(),
                    ),
                    tes4_grup(
                        local_id(BOOK_CELL).to_le_bytes(),
                        6,
                        &tes4_grup(
                            local_id(BOOK_CELL).to_le_bytes(),
                            8,
                            &tes4_rec(
                                b"ACHR",
                                local_id(OTHER_NPC_REF),
                                &[
                                    sub(b"EDID", b"SynthOtherNpcRef\0"),
                                    sub(b"NAME", &local_id(OTHER_NPC_BASE).to_le_bytes()),
                                    sub(b"DATA", &[0; 24]),
                                ]
                                .concat(),
                            ),
                        ),
                    ),
                ]
                .concat(),
            ),
            (b"BOOK", [quest_book_rec, skill_book_rec, ench_scroll_rec].concat()),
        ],
    );

    let mut state = ScriptState::over_plugins(&[make_prefix(), plugin]);
    state.rt.as_mut().unwrap().game.new_game();
    let mut app = play_inventory_app(state);
    let w = app.world_mut();

    let player = FormId::PLAYER_REF;
    let quest_book = remap(QUEST_BOOK);
    let skill_book = remap(SKILL_BOOK);
    let ench_scroll = remap(ENCH_SCROLL);

    let equip_quest: Action =
        serde_json::from_str(r#"{"op":"equip_item","item":"SynthSealedOrders"}"#).unwrap();
    let use_quest: Action =
        serde_json::from_str(r#"{"op":"use_item","item":"SynthSealedOrders","read":true}"#)
            .unwrap();
    let equip_skill: Action =
        serde_json::from_str(r#"{"op":"equip_item","item":"SynthBladeTome"}"#).unwrap();
    let use_skill: Action =
        serde_json::from_str(r#"{"op":"use_item","item":"SynthBladeTome","read":true}"#).unwrap();
    let equip_scroll: Action =
        serde_json::from_str(r#"{"op":"equip_item","item":"SynthFireScroll"}"#).unwrap();
    let use_scroll: Action =
        serde_json::from_str(r#"{"op":"use_item","item":"SynthFireScroll","read":true}"#).unwrap();

    let read_count = |g: &mut Game<'static>| {
        g.run_query(
            "Begin Function { }\nSetFunctionValue SynthReadCount\nEnd\n",
            Default::default(),
        )
        .unwrap()
    };

    // Negative control 1: uncarried book MUST fail cleanly without opening BookMenu or firing OnEquip.
    assert!(run_live_action(w, &equip_quest).is_err());
    assert!(run_live_action(w, &use_quest).is_err());
    game(w, |g| {
        assert_eq!(g.menu, None);
        assert!(g.open_book.is_none());
        assert_eq!(read_count(g), fnv_script::vm::XVal::Num(0.0));
    });

    // Give player all three books and test live non-headless equip_item & use_item {"read": true}.
    game(w, |g| {
        g.world.add_item(player, quest_book, 1).unwrap();
        g.world.add_item(player, skill_book, 2).unwrap();
        g.world.add_item(player, ench_scroll, 1).unwrap();
    });

    // 1. Live equip_item on Quest Item BOOK: opens BookMenu, runs OnEquip, keeps count == 1.
    run_live_action(w, &equip_quest).unwrap();
    game(w, |g| {
        assert_eq!(g.menu, Some(menus::BOOK));
        let open = g.open_book.as_ref().expect("BookMenu must be open");
        assert_eq!(open.book, quest_book);
        assert_eq!(open.title, "Ordres Scelles");
        assert!(!open.can_take);
        assert_eq!(g.world.item_count(player, quest_book).unwrap(), 1);
        assert_eq!(read_count(g), fnv_script::vm::XVal::Num(1.0));
        assert_eq!(g.close_menu(), Some(menus::BOOK));
        assert!(g.open_book.is_none());
    });

    // 2. Live use_item {"read": true} on Quest Item BOOK: zero headless, opens BookMenu + OnEquip!
    run_live_action(w, &use_quest).unwrap();
    game(w, |g| {
        assert_eq!(g.menu, Some(menus::BOOK));
        assert_eq!(read_count(g), fnv_script::vm::XVal::Num(2.0));
        assert_eq!(g.world.item_count(player, quest_book).unwrap(), 1);
        assert_eq!(g.close_menu(), Some(menus::BOOK));
    });

    // 3. Skill book: first read grants Blade +1 and keeps book; re-read + cold save/reload is idempotent!
    let blade_before = game(w, |g| {
        g.player
            .oblivion
            .as_ref()
            .unwrap()
            .skill(OblivionSkill::Blade)
    });
    run_live_action(w, &equip_skill).unwrap();
    game(w, |g| {
        assert_eq!(g.menu, Some(menus::BOOK));
        assert_eq!(
            g.player.oblivion.as_ref().unwrap().skill(OblivionSkill::Blade),
            blade_before + 1
        );
        assert_eq!(g.world.item_count(player, skill_book).unwrap(), 2);
        assert_eq!(g.close_menu(), Some(menus::BOOK));
    });
    // Re-read the same skill book (even with 2 copies carried) -> NO second skill gain!
    run_live_action(w, &use_skill).unwrap();
    game(w, |g| {
        assert_eq!(g.menu, Some(menus::BOOK));
        assert_eq!(
            g.player.oblivion.as_ref().unwrap().skill(OblivionSkill::Blade),
            blade_before + 1,
            "skill book must grant +1 only once"
        );
        assert_eq!(g.close_menu(), Some(menus::BOOK));
        // Cold save/reload preserves read_skill_books idempotency:
        let mut cold = reload(g);
        cold.read_inventory_book(skill_book).unwrap();
        assert_eq!(
            cold.player.oblivion.as_ref().unwrap().skill(OblivionSkill::Blade),
            blade_before + 1,
            "skill book idempotency must persist across save/reload"
        );
    });

    // 4. Negative control: enchanted scroll MUST be rejected from read (belongs to cast_scroll).
    assert!(run_live_action(w, &equip_scroll).is_err());
    assert!(run_live_action(w, &use_scroll).is_err());
    game(w, |g| assert_eq!(g.menu, None));

    // 5. H3 + M2: Full player-alias classification & live admission checks (0 headless!).
    for alias in [
        r#"{"op":"use_item","actor":"playerref","item":"SynthSealedOrders","read":true}"#,
        r#"{"op":"use_item","actor":"0x14","item":"SynthSealedOrders","read":true}"#,
        r#"{"op":"use_item","actor":"0x00000014","item":"SynthSealedOrders","read":true}"#,
    ] {
        let act: Action = serde_json::from_str(alias).unwrap();
        assert!(crate::pilot::is_tes4_book_read(&act));
        assert!(crate::pilot::menu_input_for_game(&act, true));
        assert!(
            !crate::pilot::menu_input_for_game(&act, false),
            "M2: non-TES4 game must not intercept UseItem book read: {alias}"
        );
        let before = game(w, read_count);
        run_live_action(w, &act).unwrap();
        game(w, |g| {
            assert_eq!(g.menu, Some(menus::BOOK));
            assert_ne!(read_count(g), before, "alias {alias} must fire OnEquip live");
            assert_eq!(g.close_menu(), Some(menus::BOOK));
        });
    }

    // Non-player actor MUST be classified into the TES4 live boundary and cleanly rejected
    // (never falling through to headless runner::apply_now!).
    let npc_book: Action = serde_json::from_str(
        r#"{"op":"use_item","actor":"SynthOtherNpcRef","item":"SynthSealedOrders","read":true}"#,
    )
    .unwrap();
    assert!(crate::pilot::is_tes4_book_read(&npc_book));
    assert!(crate::pilot::menu_input_for_game(&npc_book, true));
    assert!(!crate::pilot::menu_input_for_game(&npc_book, false));
    game(w, |g| {
        g.world.add_item(remap(OTHER_NPC_REF), quest_book, 1).unwrap();
    });
    let count_before_refusals = game(w, read_count);
    assert!(run_live_action(w, &npc_book).is_err());

    // Live admission refusals: disabled controls, incapacitated/dead player, hidden quest item.
    let alias_playerref: Action = serde_json::from_str(
        r#"{"op":"use_item","actor":"playerref","item":"SynthSealedOrders","read":true}"#,
    )
    .unwrap();
    w.resource_mut::<nvf_play::control::ControlLocks>().movement = true;
    assert!(run_live_action(w, &alias_playerref).is_err());
    w.resource_mut::<nvf_play::control::ControlLocks>().movement = false;

    game(w, |g| g.player.controls_disabled[0] = true);
    assert!(run_live_action(w, &alias_playerref).is_err());
    game(w, |g| g.player.controls_disabled[0] = false);

    game(w, |g| g.extra.entry(player).or_default().unconscious = true);
    assert!(run_live_action(w, &alias_playerref).is_err());
    game(w, |g| g.extra.entry(player).or_default().unconscious = false);

    game(w, |g| g.player.show_quest_items = Some(false));
    assert!(run_live_action(w, &alias_playerref).is_err());
    game(w, |g| {
        g.player.show_quest_items = Some(true);
        assert_eq!(g.menu, None);
        assert_eq!(read_count(g), count_before_refusals);
    });
}

#[test]
fn t134_b292_installed_dark09_and_ms37_live_books() {
    use fnv_game::game::menus;

    installed(|state| {
        let mut app = play_inventory_app(state);
        let w = app.world_mut();
        let player = FormId::PLAYER_REF;
        let dark_orders = FormId(0x0003_5E03); // DarkLachanceOrdersSealed
        let dark_quest = FormId(0x0003_5E01); // Dark09RetirementFIN
        let knightfall = FormId(0x0002_2E65); // MS37Knightfall
        let ms37_quest = FormId(0x0002_2E5A); // MS37

        game(w, |g| {
            g.cfg.answer_ok_boxes = true;
            g.start_quest(dark_quest);
            g.world.add_item(player, dark_orders, 1).unwrap();
            g.start_quest(ms37_quest);
            g.set_stage(ms37_quest, 40);
            g.world.add_item(player, knightfall, 1).unwrap();
        });

        // 1. DarkLachanceOrdersSealed via live equip_item (zero headless):
        let equip_orders: Action =
            serde_json::from_str(r#"{"op":"equip_item","item":"0x00035E03"}"#).unwrap();
        run_live_action(w, &equip_orders).unwrap();
        game(w, |g| {
            assert_eq!(g.menu, Some(menus::BOOK));
            assert_eq!(g.open_book.as_ref().unwrap().book, dark_orders);
            assert_eq!(g.world.item_count(player, dark_orders).unwrap(), 1);
            let orders_var = g
                .run_query(
                    "Begin Function { }\nSetFunctionValue Dark09RetirementFIN.orders\nEnd\n",
                    Default::default(),
                )
                .unwrap();
            assert_eq!(orders_var, fnv_script::vm::XVal::Num(1.0));
            assert_eq!(g.close_menu(), Some(menus::BOOK));
        });

        // 2. MS37Knightfall via live use_item {"read": true} (zero headless):
        let read_knightfall: Action =
            serde_json::from_str(r#"{"op":"use_item","item":"0x00022E65","read":true}"#)
                .unwrap();
        run_live_action(w, &read_knightfall).unwrap();
        game(w, |g| {
            assert_eq!(g.menu, Some(menus::BOOK));
            assert_eq!(g.open_book.as_ref().unwrap().book, knightfall);
            assert_eq!(g.quest_state(ms37_quest).stage(), 50);
            assert_eq!(g.world.item_count(player, knightfall).unwrap(), 1);
            assert_eq!(g.close_menu(), Some(menus::BOOK));
        });
    });
}

// =============================================================================
// B293B: confirm_sleep advances requested hours & completes cleanly on WakeUpPC
// =============================================================================

#[test]
fn t134_b293_confirm_sleep_accepts_hours_and_handles_wakeup_cancel() {
    use nvf_play::wait::{
        apply, close, model as rest, script_requests, OpenWait, RestEnded, WaitInput, WaitMenu,
    };
    use nvf_play::PlayState;

    // 1. Full normal 10-hour completion path.
    let mut app = App::new();
    app.insert_resource(WaitMenu(Some(rest::Model::open(true))))
        .add_message::<WaitInput>();
    let w = app.world_mut();
    let op: Action = serde_json::from_str(r#"{"op":"confirm_sleep","hours":10}"#).unwrap();
    assert!(menu_input(&op));
    let mut progress = MenuProgress::default();

    assert!(drive_menu(w, &op, &mut progress).is_none());
    let cmds: Vec<_> = w
        .resource_mut::<Messages<WaitInput>>()
        .drain()
        .map(|m| m.0)
        .collect();
    assert_eq!(cmds, vec![rest::Command::Hours(10), rest::Command::Accept]);

    {
        let mut wait = w.resource_mut::<WaitMenu>();
        let m = wait.0.as_mut().unwrap();
        assert!(!m.apply(rest::Command::Hours(10)));
        assert!(!m.apply(rest::Command::Accept));
        assert_eq!(m.passing.map(|p| (p.asked, p.left)), Some((10, 10)));
    }
    assert!(drive_menu(w, &op, &mut progress).is_none());
    {
        let mut wait = w.resource_mut::<WaitMenu>();
        let m = wait.0.as_mut().unwrap();
        let mut passed = 0;
        while m.tick(1.0, 1.0) {
            passed += 1;
        }
        assert_eq!(passed, 10);
    }

    // 2. Genuine zero-hour WakeUpPC 1 cancellation through real script_requests + apply
    // (reproduces Dark Brotherhood Lucien Lachance induction without ticking any hours!).
    let glob = |id: u32, edid: &str, v: f32| {
        tes4_rec(
            b"GLOB",
            (1 << 24) | id,
            &[
                sub(b"EDID", &cstr(edid)),
                sub(b"FNAM", b"f"),
                sub(b"FLTV", &v.to_le_bytes()),
            ]
            .concat(),
        )
    };
    let sleep_plugin = tes4_plugin_with_masters(
        "SynthSleep.esm",
        &["Prefix.esm"],
        &[(
            b"GLOB",
            [
                glob(0x4100, "GameYear", 3.),
                glob(0x4101, "GameMonth", 8.),
                glob(0x4102, "GameDay", 27.),
                glob(0x4103, "GameDaysPassed", 1.),
                glob(0x4104, "GameHour", 15.5),
            ]
            .concat(),
        )],
    );
    let game_hour_id = FormId((1 << 24) | 0x4104);
    let mut script_state = ScriptState::over_plugins(&[prefix_master(), sleep_plugin]);
    script_state.rt.as_mut().unwrap().game.new_game();
    let hour_before = script_state
        .rt
        .as_mut()
        .unwrap()
        .game
        .world
        .global(game_hour_id)
        .unwrap();

    let mut wake_app = App::new();
    wake_app
        .insert_resource(script_state)
        .insert_resource(WaitMenu(Some(rest::Model::open(true))))
        .insert_resource(State::new(PlayState::Menu))
        .insert_resource(NextState::<PlayState>::Unchanged)
        .add_message::<OpenWait>()
        .add_message::<WaitInput>()
        .add_message::<RestEnded>();
    let ww = wake_app.world_mut();
    let mut wake_progress = MenuProgress::default();
    // confirm_sleep(10) submits Hours(10) + Accept; real wait::apply begins rest at 0 elapsed hours.
    assert!(drive_menu(ww, &op, &mut wake_progress).is_none());
    ww.run_system_cached(apply).unwrap();
    assert_eq!(
        ww.resource::<WaitMenu>()
            .0
            .as_ref()
            .and_then(|m| m.passing)
            .map(|p| (p.asked, p.left)),
        Some((10, 10))
    );
    // Execute OBScript WakeUpPC 1 immediately at 0 elapsed hours!
    ww.resource_mut::<ScriptState>()
        .rt
        .as_mut()
        .unwrap()
        .game
        .run_query("Begin Function { }\nWakeUpPC 1\nEnd\n", Default::default())
        .unwrap();
    // Real script_requests -> WaitInput(Command::Cancel) -> real wait::apply transitions to Playing
    // -> OnExit(PlayState::Menu) wait::close clears WaitMenu & ends rest at 0 elapsed hours!
    ww.run_system_cached(script_requests).unwrap();
    ww.run_system_cached(apply).unwrap();
    assert!(matches!(
        *ww.resource::<NextState<PlayState>>(),
        NextState::Pending(PlayState::Playing)
    ));
    ww.insert_resource(State::new(PlayState::Playing));
    ww.run_system_cached(close).unwrap();
    assert!(
        ww.resource::<WaitMenu>().0.is_none(),
        "WakeUpPC 1 must close WaitMenu cleanly via script_requests/apply/close"
    );
    assert!(
        ww.resource_mut::<Messages<RestEnded>>().drain().next().is_none(),
        "zero-hour WakeUpPC cancel must not emit RestEnded with elapsed hours"
    );
    let hour_after = ww
        .resource_mut::<ScriptState>()
        .rt
        .as_mut()
        .unwrap()
        .game
        .world
        .global(game_hour_id)
        .unwrap();
    assert!(
        (hour_after - hour_before).abs() < 1e-6,
        "zero-hour WakeUpPC must leave GameHour unchanged ({hour_before} -> {hour_after})"
    );
    assert_eq!(
        drive_menu(ww, &op, &mut wake_progress),
        Some(Ok(())),
        "confirm_sleep must complete cleanly with no hang after zero-hour WakeUpPC"
    );
}

// =============================================================================
// B293A: Mid-Walk Modal MessageBox Policy, Two-Timer Scheduler & Negative Controls
// =============================================================================

#[test]
fn phase3a_v7_lock_notice_delivers_only_the_front_journal_button() {
    let mut script = ScriptState::over_plugins(&[prefix_master()]);
    let g = &mut script.rt.as_mut().unwrap().game;
    g.new_game();
    g.cfg.modal_message_boxes = true;
    g.open_menu(fnv_game::game::menus::LOCKPICK);
    g.run_query(
        "Begin Function { }\nMessageBoxEx \"A|Weiter\"\nMessageBoxEx \"B|Yes|No\"\nEnd\n",
        Default::default(),
    ).unwrap();
    assert_eq!(g.queued.len(), 2);
    assert!(!crate::pilot::supervised::journal_notice(g));
    assert!(!g.acknowledge_lockpick_notice(), "script prompt");
    let journal = fnv_game::oblivion_scripts::OblivionQuestUpdate {
        quest: FormId(17), stage: 1, title: String::new(), log: String::new(),
    };
    g.queued[0].quest_update = Some(journal.clone());
    let second = g.queued[1].serial;
    assert!(crate::pilot::supervised::journal_notice(g));
    assert!(g.acknowledge_lockpick_notice());
    assert_eq!(g.menu, Some(fnv_game::game::menus::LOCKPICK));
    assert_eq!(g.front_box().unwrap().serial, second);
    g.queued[0].quest_update = Some(journal);
    assert!(!crate::pilot::supervised::journal_notice(g));
    assert!(!g.acknowledge_lockpick_notice(), "multi-button prompt");
    assert!(g.front_box_state().unwrap().waiting());
}

#[test]
fn t134_b293_mid_walk_single_button_ok_and_negative_controls() {
    use crate::pilot::{
        box_auto_dismissible, is_world_walk_step, menu_input_for_game, single_actionable_notice,
        step_unattended_menu_timers, tes4_close_menus_message,
        unattended_non_message_menu_protected, ModalBoxState, Tes4CloseMenusMessage,
        UnattendedMenuAction,
    };
    use fnv_game::game::{menus, MessageBox};

    const BOX_SECS: f64 = 1.5;
    const MENU_SECS: f64 = 20.0;

    // 1. single_actionable_notice & tes4_close_menus_message strictness:
    let implicit_ok = MessageBox {
        message: FormId(1),
        buttons: 0,
        pressed: None,
        owner: None,
        hidden: vec![],
    };
    let single_ok = MessageBox {
        message: FormId(2),
        buttons: 1,
        pressed: None,
        owner: None,
        hidden: vec![],
    };
    let hidden_sole = MessageBox {
        message: FormId(3),
        buttons: 1,
        pressed: None,
        owner: None,
        hidden: vec![0],
    };
    let hidden_leaves_one = MessageBox {
        message: FormId(4),
        buttons: 3,
        pressed: None,
        owner: None,
        hidden: vec![0, 2],
    };
    let hidden_leaves_two = MessageBox {
        message: FormId(5),
        buttons: 3,
        pressed: None,
        owner: None,
        hidden: vec![1],
    };
    let two_choice_acti = MessageBox {
        message: FormId(6),
        buttons: 2,
        pressed: None,
        owner: Some("SynthActi".into()),
        hidden: vec![],
    };
    let two_choice_door = MessageBox {
        message: FormId(7),
        buttons: 2,
        pressed: None,
        owner: Some("SynthDoor".into()),
        hidden: vec![],
    };
    let already_pressed = MessageBox {
        message: FormId(8),
        buttons: 1,
        pressed: Some(0),
        owner: None,
        hidden: vec![],
    };
    assert_eq!(single_actionable_notice(&implicit_ok), Some(None));
    assert_eq!(single_actionable_notice(&single_ok), Some(None));
    assert_eq!(single_actionable_notice(&hidden_sole), None);
    assert_eq!(single_actionable_notice(&hidden_leaves_one), Some(Some(1)));
    assert_eq!(single_actionable_notice(&hidden_leaves_two), None);
    assert_eq!(single_actionable_notice(&two_choice_acti), None);
    assert_eq!(single_actionable_notice(&two_choice_door), None);
    assert_eq!(single_actionable_notice(&already_pressed), None);

    // CloseMenus on TES4: answers single notice, waits if pressed, NEVER picks a queued 2-choice box!
    assert_eq!(
        tes4_close_menus_message(Some(&single_ok)),
        Tes4CloseMenusMessage::AnswerNotice(None)
    );
    assert_eq!(
        tes4_close_menus_message(Some(&hidden_leaves_one)),
        Tes4CloseMenusMessage::AnswerNotice(Some(1))
    );
    assert_eq!(
        tes4_close_menus_message(Some(&already_pressed)),
        Tes4CloseMenusMessage::WaitPressed
    );
    assert_eq!(
        tes4_close_menus_message(Some(&two_choice_acti)),
        Tes4CloseMenusMessage::LeaveChoiceOpen
    );
    assert_eq!(
        tes4_close_menus_message(Some(&hidden_leaves_two)),
        Tes4CloseMenusMessage::LeaveChoiceOpen
    );

    let move_with_close = [
        Action::MovePlayer { to: "dest".into() },
        Action::AdvanceSeconds { seconds: 1.0 },
        Action::CloseMenus {},
    ];
    let move_only = [Action::MovePlayer { to: "dest".into() }];
    let talk_step = [
        serde_json::from_str::<Action>(r#"{"op":"talk","actor":"npc"}"#).unwrap(),
        Action::CloseMenus {},
    ];
    let activate_step = [
        serde_json::from_str::<Action>(r#"{"op":"player_activate","target":"obj"}"#).unwrap(),
        Action::CloseMenus {},
    ];
    let wait_only = [Action::AdvanceSeconds { seconds: 2.0 }, Action::CloseMenus {}];
    assert!(is_world_walk_step(&move_only[0]));
    assert!(!is_world_walk_step(&wait_only[0]));

    // 2. Single-button waiting OK notice during real Phase::Walk (MovePlayer, Talk, PlayerActivate)
    // dismisses even with downstream CloseMenus; outside walk, awaits_box=true preserves it!
    for actions in [&move_with_close[..], &talk_step[..], &activate_step[..]] {
        let ok_walk = ModalBoxState {
            message_open: true,
            box_waiting: true,
            single_notice: true,
            dialogue_open: false,
            overlay_active: false,
            is_oblivion: true,
            in_walk_phase: true,
            supervised_journal: false,
        };
        assert!(box_auto_dismissible(actions, ok_walk, true));
        assert!(box_auto_dismissible(actions, ok_walk, false));
    }
    let ok_idle = ModalBoxState {
        message_open: true,
        box_waiting: true,
        single_notice: true,
        dialogue_open: false,
        overlay_active: false,
        is_oblivion: true,
        in_walk_phase: false,
        supervised_journal: false,
    };
    assert!(!box_auto_dismissible(&wait_only, ok_idle, true));
    assert!(box_auto_dismissible(&wait_only, ok_idle, false));

    // 3. CRITICAL H1 NEGATIVE CONTROLS: 2-button ACTI/DOOR choice, hidden-leaving-2 choice,
    // not-waiting box, GuardArrest/Barter overlay, and Dialogue MUST NEVER auto-dismiss
    // across BOTH timers (BOX_SECS and MENU_SECS)!
    let forbidden_modals = [
        // Multi-choice (2 visible buttons, ACTI or DOOR or hidden-leaving-2) during walk or idle:
        ModalBoxState {
            message_open: true,
            box_waiting: true,
            single_notice: false,
            dialogue_open: false,
            overlay_active: false,
            is_oblivion: true,
            in_walk_phase: true,
            supervised_journal: false,
        },
        ModalBoxState {
            message_open: true,
            box_waiting: true,
            single_notice: false,
            dialogue_open: false,
            overlay_active: false,
            is_oblivion: true,
            in_walk_phase: false,
            supervised_journal: false,
        },
        // Not waiting (already pressed):
        ModalBoxState {
            message_open: true,
            box_waiting: false,
            single_notice: true,
            dialogue_open: false,
            overlay_active: false,
            is_oblivion: true,
            in_walk_phase: true,
            supervised_journal: false,
        },
        // GuardArrest or Barter overlay active:
        ModalBoxState {
            message_open: true,
            box_waiting: true,
            single_notice: true,
            dialogue_open: false,
            overlay_active: true,
            is_oblivion: true,
            in_walk_phase: true,
            supervised_journal: false,
        },
        // Active Dialogue conversation:
        ModalBoxState {
            message_open: true,
            box_waiting: true,
            single_notice: true,
            dialogue_open: true,
            overlay_active: false,
            is_oblivion: true,
            in_walk_phase: true,
            supervised_journal: false,
        },
    ];
    for modal in forbidden_modals {
        for actions in [&move_only[..], &move_with_close[..], &talk_step[..]] {
            for awaits in [false, true] {
                let (mut box_since, mut box_picked, mut menu_since) = (None, false, None);
                for now in [0.0, BOX_SECS + 0.1, MENU_SECS + 60.0] {
                    assert_eq!(
                        step_unattended_menu_timers(
                            actions,
                            modal,
                            awaits,
                            Some(menus::MESSAGE),
                            false,
                            false,
                            now,
                            BOX_SECS,
                            MENU_SECS,
                            &mut box_since,
                            &mut box_picked,
                            &mut menu_since,
                        ),
                        UnattendedMenuAction::None,
                        "forbidden modal {modal:?} must survive both timers at t={now}"
                    );
                }
            }
        }
    }

    // 4. H1 + M2: MENU_LOCKPICK protection strictly gated on is_oblivion!
    assert!(unattended_non_message_menu_protected(
        nvf_play::lockpick::MENU_LOCKPICK,
        true
    ));
    assert!(!unattended_non_message_menu_protected(
        nvf_play::lockpick::MENU_LOCKPICK,
        false
    ));
    let (mut box_since, mut box_picked, mut menu_since) = (None, false, None);
    let tes4_no_box = ModalBoxState {
        is_oblivion: true,
        ..Default::default()
    };
    for now in [0.0, BOX_SECS + 1.0, MENU_SECS + 1.0, MENU_SECS + 60.0] {
        assert_eq!(
            step_unattended_menu_timers(
                &move_only,
                tes4_no_box,
                false,
                Some(nvf_play::lockpick::MENU_LOCKPICK),
                false,
                false,
                now,
                BOX_SECS,
                MENU_SECS,
                &mut box_since,
                &mut box_picked,
                &mut menu_since,
            ),
            UnattendedMenuAction::None,
            "TES4 MENU_LOCKPICK must NEVER be forcibly closed by unattended menu timeout"
        );
    }
    // M2: Fallout/TTW (is_oblivion=false) MUST restore the original 20s timeout on MENU_LOCKPICK (1014)!
    let (mut fnv_box_since, mut fnv_box_picked, mut fnv_menu_since) = (None, false, None);
    let fnv_no_box = ModalBoxState {
        is_oblivion: false,
        ..Default::default()
    };
    assert_eq!(
        step_unattended_menu_timers(
            &move_only,
            fnv_no_box,
            false,
            Some(nvf_play::lockpick::MENU_LOCKPICK),
            false,
            false,
            0.0,
            BOX_SECS,
            MENU_SECS,
            &mut fnv_box_since,
            &mut fnv_box_picked,
            &mut fnv_menu_since,
        ),
        UnattendedMenuAction::None
    );
    assert_eq!(
        step_unattended_menu_timers(
            &move_only,
            fnv_no_box,
            false,
            Some(nvf_play::lockpick::MENU_LOCKPICK),
            false,
            false,
            21.0,
            BOX_SECS,
            MENU_SECS,
            &mut fnv_box_since,
            &mut fnv_box_picked,
            &mut fnv_menu_since,
        ),
        UnattendedMenuAction::CloseMenu(nvf_play::lockpick::MENU_LOCKPICK),
        "M2: Fallout/TTW unreserved MENU_LOCKPICK must still close after 20s"
    );

    // 5. M2 Non-TES4 (Fallout/TTW) isolation controls:
    // A Fallout walk followed by WaitMenu(MESSAGE) (awaits_box=true) MUST preserve its message box!
    let fnv_walk_wait = [
        Action::MovePlayer { to: "dest".into() },
        Action::WaitMenu {
            menu: menus::MESSAGE,
            max_frames: 60,
            label: String::new(),
            stopwatch: false,
        },
    ];
    let fnv_modal = ModalBoxState {
        message_open: true,
        box_waiting: true,
        single_notice: true,
        dialogue_open: false,
        overlay_active: false,
        is_oblivion: false,
        in_walk_phase: true,
        supervised_journal: false,
    };
    assert!(!box_auto_dismissible(&fnv_walk_wait, fnv_modal, true));
    let (mut box_since, mut box_picked, mut menu_since) = (None, false, None);
    for now in [0.0, BOX_SECS + 1.0, MENU_SECS + 60.0] {
        assert_eq!(
            step_unattended_menu_timers(
                &fnv_walk_wait,
                fnv_modal,
                true,
                Some(menus::MESSAGE),
                false,
                true,
                now,
                BOX_SECS,
                MENU_SECS,
                &mut box_since,
                &mut box_picked,
                &mut menu_since,
            ),
            UnattendedMenuAction::None,
            "M2: Fallout/TTW walk followed by WaitMenu must retain original box reservation"
        );
    }
    let fnv_use_book: Action =
        serde_json::from_str(r#"{"op":"use_item","item":"SomeBook","read":true}"#).unwrap();
    assert!(!menu_input_for_game(&fnv_use_book, false));
    assert!(menu_input_for_game(&fnv_use_book, true));
}

#[test]
fn t134_b293_tes4_close_menus_limits_and_book_timeout_preserve_choices() {
    use crate::pilot::{
        close_top_tes4_menu_preserving_choices, step_tes4_close_menus,
        step_unattended_menu_timers, ModalBoxState, Tes4CloseMenusStep, UnattendedMenuAction,
    };
    use fnv_game::game::menus;

    const BOX_SECS: f64 = 1.5;
    const MENU_SECS: f64 = 20.0;
    const BOOK_ID: u32 = 0x5100;

    let mut book_data = Vec::with_capacity(10);
    book_data.push(0u8);
    book_data.push(-1i8 as u8);
    book_data.extend_from_slice(&10i32.to_le_bytes());
    book_data.extend_from_slice(&1.0f32.to_le_bytes());
    let make_plugin = || {
        tes4_plugin_with_masters(
            "SynthModalChoice.esm",
            &["Prefix.esm"],
            &[(
                b"BOOK",
                tes4_rec(
                    b"BOOK",
                    (1 << 24) | BOOK_ID,
                    &[
                        sub(b"EDID", b"SynthTome\0"),
                        sub(b"FULL", b"Tome\0"),
                        sub(b"DESC", b"Text.\0"),
                        sub(b"DATA", &book_data),
                    ]
                    .concat(),
                ),
            )],
        )
    };
    let book_form = FormId((1 << 24) | BOOK_ID);

    let make_state = || {
        let mut script = ScriptState::over_plugins(&[prefix_master(), make_plugin()]);
        {
            let g = &mut script.rt.as_mut().unwrap().game;
            g.new_game();
            g.cfg.modal_message_boxes = true;
            g.world.add_item(FormId::PLAYER_REF, book_form, 1).unwrap();
        }
        let (forms, refs) = {
            let g = &script.rt.as_ref().unwrap().game;
            (g.world.forms, g.world.placed)
        };
        let sim = SimState {
            forms,
            refs,
            world: fnv_sim::World::new(forms, refs, Default::default()),
        };
        (script, sim)
    };

    // Case (a): 8 single-button notices followed by a 2-button 9th choice!
    // CloseMenus MUST dismiss the 8 notices and REFUSE (without discarding box #9) on pass 9!
    {
        let (mut script, mut sim) = make_state();
        let mut body = String::from("Begin Function { }\n");
        for i in 1..=8 {
            body.push_str(&format!("MessageBoxEx \"Notice {i}|OK\"\n"));
        }
        body.push_str("MessageBoxEx \"Choice 9?|Accept|Decline\"\nEnd\n");
        script
            .rt
            .as_mut()
            .unwrap()
            .game
            .run_query(&body, Default::default())
            .unwrap();
        assert_eq!(script.rt.as_ref().unwrap().game.queued.len(), 9);
        let mut part = 0u8;
        for pass in 1..=8 {
            assert_eq!(
                step_tes4_close_menus(&mut script, &mut sim, 0, 0.25, &mut part),
                Tes4CloseMenusStep::Pending
            );
            assert_eq!(part, pass);
            script.rt.as_mut().unwrap().finish_answer();
        }
        // Now at pass limit (part == 8) with 2-button choice #9 at front:
        assert!(matches!(
            step_tes4_close_menus(&mut script, &mut sim, 0, 0.5, &mut part),
            Tes4CloseMenusStep::Fail(_)
        ));
        let g = &script.rt.as_ref().unwrap().game;
        assert_eq!(g.menu, Some(menus::MESSAGE));
        assert_eq!(g.queued.len(), 1, "choice #9 must NOT be discarded at 8-pass limit");
        let st = g.front_box_state().expect("choice #9 must remain front");
        assert_eq!(st.buttons, 2);
        assert_eq!(st.pressed, None);
    }

    // Case (b): Expired 5 s timer on a 2-button TES4 choice (both direct & post-Done).
    {
        let (mut script, mut sim) = make_state();
        script
            .rt
            .as_mut()
            .unwrap()
            .game
            .run_query(
                "Begin Function { }\nMessageBoxEx \"Proceed?|Yes|No\"\nEnd\n",
                Default::default(),
            )
            .unwrap();
        let mut part = 0u8;
        assert!(matches!(
            step_tes4_close_menus(&mut script, &mut sim, 0, 6.0, &mut part),
            Tes4CloseMenusStep::Fail(_)
        ));
        let g = &script.rt.as_ref().unwrap().game;
        assert_eq!(g.menu, Some(menus::MESSAGE));
        assert_eq!(g.queued.len(), 1, "choice must survive expired 5 s CloseMenus timer");
        assert_eq!(g.front_box_state().unwrap().pressed, None);

        // If revealed while WAITING_DONE (part == 100) even past 5 s, complete while keeping menu open!
        let mut part_done = 100u8;
        assert_eq!(
            step_tes4_close_menus(&mut script, &mut sim, 0, 6.0, &mut part_done),
            Tes4CloseMenusStep::Done {
                leave_menu_state: false
            }
        );
        let g = &script.rt.as_ref().unwrap().game;
        assert_eq!(g.menu, Some(menus::MESSAGE));
        assert_eq!(g.queued.len(), 1);
    }

    // Case (c): Timed-out unattended BOOK (MENU_SECS = 20 s) with a queued 2-button MESSAGE behind it!
    {
        let (mut script, mut sim) = make_state();
        {
            let g = &mut script.rt.as_mut().unwrap().game;
            g.read_inventory_book(book_form).unwrap();
            assert_eq!(g.menu, Some(menus::BOOK));
            g.run_query(
                "Begin Function { }\nMessageBoxEx \"After book?|Keep|Burn\"\nEnd\n",
                Default::default(),
            )
            .unwrap();
            assert_eq!(g.menu, Some(menus::BOOK));
            assert_eq!(g.queued.len(), 1);
        }
        let move_only = [Action::MovePlayer { to: "dest".into() }];
        let (mut box_since, mut box_picked, mut menu_since) = (None, false, None);
        let book_modal = ModalBoxState {
            is_oblivion: true,
            in_walk_phase: true,
            ..Default::default()
        };
        assert_eq!(
            step_unattended_menu_timers(
                &move_only,
                book_modal,
                false,
                Some(menus::BOOK),
                false,
                false,
                0.0,
                BOX_SECS,
                MENU_SECS,
                &mut box_since,
                &mut box_picked,
                &mut menu_since,
            ),
            UnattendedMenuAction::None
        );
        assert_eq!(
            step_unattended_menu_timers(
                &move_only,
                book_modal,
                false,
                Some(menus::BOOK),
                false,
                false,
                21.0,
                BOX_SECS,
                MENU_SECS,
                &mut box_since,
                &mut box_picked,
                &mut menu_since,
            ),
            UnattendedMenuAction::CloseMenu(menus::BOOK)
        );
        // Teardown closes ONLY BOOK, preserving the queued 2-button MESSAGE untouched!
        let clear = close_top_tes4_menu_preserving_choices(&mut script, &mut sim);
        assert!(
            !clear,
            "PlayState::Menu must remain active when closing BOOK reveals a queued choice"
        );
        {
            let g = &script.rt.as_ref().unwrap().game;
            assert!(g.open_book.is_none(), "timed-out BOOK must close");
            assert_eq!(g.menu, Some(menus::MESSAGE));
            assert_eq!(g.queued.len(), 1, "queued 2-button choice behind BOOK must survive");
            let st = g.front_box_state().unwrap();
            assert_eq!(st.buttons, 2);
            assert_eq!(st.pressed, None);
        }
        // Subsequent scheduler ticks past BOTH BOX_SECS and MENU_SECS leave the choice untouched!
        let choice_modal = ModalBoxState {
            message_open: true,
            box_waiting: true,
            single_notice: false,
            is_oblivion: true,
            in_walk_phase: true,
            ..Default::default()
        };
        for now in [21.0, 25.0, 60.0] {
            assert_eq!(
                step_unattended_menu_timers(
                    &move_only,
                    choice_modal,
                    false,
                    Some(menus::MESSAGE),
                    false,
                    false,
                    now,
                    BOX_SECS,
                    MENU_SECS,
                    &mut box_since,
                    &mut box_picked,
                    &mut menu_since,
                ),
                UnattendedMenuAction::None
            );
        }
    }

    // Case (d): CloseMenus hitting the 5 s timeout while BOOK covers a queued 2-button MESSAGE
    // MUST close ONLY BOOK and preserve the queued choice untouched (never calls close_all_menus)!
    {
        let (mut script, mut sim) = make_state();
        {
            let g = &mut script.rt.as_mut().unwrap().game;
            g.read_inventory_book(book_form).unwrap();
            g.run_query(
                "Begin Function { }\nMessageBoxEx \"After timed close?|Stay|Go\"\nEnd\n",
                Default::default(),
            )
            .unwrap();
            assert_eq!(g.menu, Some(menus::BOOK));
            assert_eq!(g.queued.len(), 1);
        }
        let mut part = 0u8;
        assert!(matches!(
            step_tes4_close_menus(&mut script, &mut sim, 0, 6.0, &mut part),
            Tes4CloseMenusStep::Fail(_)
        ));
        let g = &script.rt.as_ref().unwrap().game;
        assert!(g.open_book.is_none());
        assert_eq!(g.menu, Some(menus::MESSAGE));
        assert_eq!(g.queued.len(), 1, "queued choice behind BOOK must survive CloseMenus timeout");
        assert_eq!(g.front_box_state().unwrap().buttons, 2);
        assert_eq!(g.front_box_state().unwrap().pressed, None);
    }
}

#[path = "t151c_tests.rs"]
mod t151c_tests;

#[path = "t151f_tests.rs"]
mod t151f_tests;

#[path = "t153c_tests.rs"]
mod t153c_tests;
