use super::*;
use fnv_game::game::ActMode;

#[test]
fn installed_dawn_and_midnight() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").is_file() {
        dir.push("Data");
    }
    let plugin = Plugin::open(dir.join("Oblivion.esm")).unwrap();
    let (data, forms, refs) = build_env_from_plugins(true, vec![plugin]);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
    let actor = FormId(0x1731);
    let inside = FormId(0x3057f);
    let outside = FormId(0x33e2f);
    let basement = FormId(0x3db44);
    let cell = FormId(0x30530);
    assert_eq!(g.cell_of(actor), Some(cell));
    assert!(refs.by_cell[&cell].contains(&inside));
    assert_eq!(refs.get(inside).unwrap().teleport.unwrap().door, outside);
    assert_eq!(refs.get(outside).unwrap().teleport.unwrap().door, inside);
    assert_eq!(g.world.lock_source(outside), inside);
    assert_eq!(g.world.lock_of(inside).unwrap().level, 100);
    assert!(g.world.lock_of(inside).unwrap().key.is_none());
    assert!(g.faction_door_authorized(actor, inside));
    assert!(g.present(actor) && !g.is_dead(actor) && !g.ai_off(actor));
    for id in [inside, outside] {
        assert!(g.present(id) && !g.activation_refused(id) && !g.parent_activate_only(id));
        assert!(!g.door_has_activate_block(id) && !g.script_locked(id));
    }
    g.world.advance_to_hour(5.).unwrap();
    g.set_loaded([cell].into_iter().collect());
    g.choose_packages_now();
    assert_eq!(g.extra[&actor].current_package, Some(FormId(0x6e61a)));
    assert!(g.world.lock_of(outside).unwrap().locked);
    advance(&mut g, 1.);
    assert_eq!(g.extra[&actor].current_package, Some(FormId(0x6e61b)));
    assert!(!g.world.lock_of(outside).unwrap().locked, "eligible start did not open shared entrance");
    assert!(g.world.lock_of(basement).unwrap().locked);
    assert_eq!(g.package_door_notes.iter().filter(|n| n.0 == actor).count(), 1);
    // A real hand activation, not the schedule, moves the player.
    let street = refs.get(outside).unwrap();
    g.set_actor_place(FormId::PLAYER_REF, street.cell, street.pos, 0.).unwrap();
    assert_eq!(g.activate(FormId::PLAYER_REF, outside, ActMode::Hand).unwrap()["result"], "teleported");
    assert_eq!(g.cell_of(FormId::PLAYER_REF), Some(cell));
    advance(&mut g, 19.);
    assert_eq!(g.package_held(actor), Some("continue if PC near"));
    assert!(!g.world.lock_of(outside).unwrap().locked);
    assert_eq!(g.activate(FormId::PLAYER_REF, inside, ActMode::Hand).unwrap()["result"], "teleported");
    g.sync_resident_package(actor);
    assert_eq!(g.extra[&actor].current_package, Some(FormId(0x6e61a)));
    assert!(g.world.lock_of(outside).unwrap().locked);
    assert_eq!(g.package_door_notes.iter().filter(|n| n.0 == actor).count(), 2);
    assert_eq!(g.activate(FormId::PLAYER_REF, outside, ActMode::Hand).unwrap()["result"], "locked");
}

// Synthetic guild, unrelated hours and one shared lock. Patch overrides only PACK.
fn shop(variant: &str, check: impl FnOnce(&mut Game<'_>, &dyn Fn(u32) -> FormId)) {
    let shift = variant == "remap";
    let mut plugins = vec![];
    if shift {
        plugins.push(Plugin::parse(&tes4_header(true, &[]), "Prefix.esm".into()).unwrap());
    }
    let raw = |n: u32| n + if shift { 0xd000 } else { 0x8000 };
    let id = |n| FormId(raw(n) | (u32::from(shift) << 24));
    let f = |n| raw(n).to_le_bytes();
    let title =
        |n| sub(b"FULL", format!("{} {n}\0", if variant == "translated" { "Bleu" } else { "Amber" }).as_bytes());
    let record = |tag: &[u8; 4], n, body: Vec<u8>| rec(tag, raw(n), 0, &body, true);
    let mut src = tes4_header(true, &[]);
    let mut globals = vec![];
    for (i, (name, val)) in
        [("GameYear", 1f32), ("GameMonth", 3.), ("GameDay", 4.), ("GameDaysPassed", 10.), ("GameHour", 8.)]
            .into_iter()
            .enumerate()
    {
        globals.extend(record(
            b"GLOB",
            100 + i as u32,
            [sub(b"EDID", format!("{name}\0").as_bytes()), sub(b"FNAM", b"f"), sub(b"FLTV", &val.to_le_bytes())]
                .concat(),
        ));
    }
    src.extend(grup_top(b"GLOB", &globals, true));
    if variant != "missing" {
        src.extend(grup_top(b"FACT", &record(b"FACT", 1, title(1)), true));
    }
    src.extend(grup_top(b"KEYM", &record(b"KEYM", 2, title(2)), true));
    let script = build_blocks_scda(&[(fnv_game::game::event::ON_ACTIVATE, vec![])]);
    src.extend(grup_top(b"SCPT", &scpt_rec(raw(3), "Listen", &script, &[], true), true));
    src.extend(grup_top(
        b"DOOR",
        &[record(b"DOOR", 4, title(4)), record(b"DOOR", 5, [title(5), sub(b"SCRI", &f(3))].concat())].concat(),
        true,
    ));
    let pack = |n, flags: u32, h, duration| {
        record(
            b"PACK",
            n,
            [
                sub(b"EDID", format!("Routine{n}\0").as_bytes()),
                sub(b"PKDT", &[flags.to_le_bytes(), [5, 0, 0, 0]].concat()),
                sub(b"PLDT", &[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
                sub(b"PSDT", &[255, 255, 0, h, duration, 0, 0, 0]),
            ]
            .concat(),
        )
    };
    src.extend(grup_top(b"PACK", &[pack(6, 8, 17, 16), pack(7, 64, 9, 8)].concat(), true));
    let mut npc = [title(8), sub(b"ACBS", &[0; 16]), sub(b"PKID", &f(6)), sub(b"PKID", &f(7))].concat();
    if variant != "outsider" {
        npc.extend(sub(b"SNAM", &[f(1), [1, 0, 0, 0]].concat()));
    }
    src.extend(grup_top(b"NPC_", &record(b"NPC_", 8, npc), true));
    let mut rooms = vec![];
    for (cell, door, partner) in [(10, 11, 13), (12, 13, 11)] {
        let inside = cell == 10;
        let mut body = [title(cell), sub(b"DATA", &[inside as u8])].concat();
        if variant == "cell" {
            body.extend(sub(b"XOWN", &f(1)));
        }
        let model = if !inside && variant == "script" { 5 } else { 4 };
        let mut leaf = [sub(b"NAME", &f(model)), sub(b"DATA", &[0; 24])].concat();
        if inside || variant != "broken" {
            leaf.extend(sub(b"XTEL", &[f(partner).to_vec(), vec![0; 24]].concat()));
        }
        if inside || variant == "independent" {
            let mut loc = [0; 12];
            loc[0] = match variant {
                "hard" => 101,
                "max" => 255,
                "authored" => 80,
                _ => 100,
            };
            if variant == "key" {
                loc[4..8].copy_from_slice(&f(2));
            }
            leaf.extend(sub(b"XLOC", &loc));
        }
        if (inside && !matches!(variant, "cell" | "borrow")) || (!inside && variant == "borrow") {
            leaf.extend(sub(b"XOWN", &f(if variant == "private" { 8 } else { 1 })));
            leaf.extend(sub(b"XRNK", &(if variant == "rank" { 2i32 } else { 1 }).to_le_bytes()));
        }
        let mut kids = record(b"REFR", door, leaf);
        if inside {
            kids.extend(record(b"ACHR", 9, [sub(b"NAME", &f(8)), sub(b"DATA", &[0; 24])].concat()));
        }
        rooms.extend(record(b"CELL", cell, body));
        rooms.extend(grup_children(raw(cell), 6, &grup_children(raw(cell), 8, &kids, true), true));
    }
    src.extend(grup_top(b"CELL", &rooms, true));
    plugins.push(Plugin::parse(&src, "Shop.esm".into()).unwrap());
    if let Some(bits) = match variant {
        "override" => Some(1),
        "ambiguous" => Some(72),
        "location" => Some(256),
        _ => None,
    } {
        let patch = [tes4_header(true, &["Shop.esm"]), grup_top(b"PACK", &pack(7, bits, 9, 8), true)].concat();
        plugins.push(Plugin::parse(&patch, "Patch.esp".into()).unwrap());
    }
    let (data, forms, mut refs) = build_env_from_plugins(true, plugins);
    if variant != "interior" {
        refs.cell_world.insert(id(12), id(20));
    }
    if variant == "parent" {
        refs.refs.get_mut(&id(13)).unwrap().parent_activate_only = true;
    }
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), config());
    g.set_loaded([id(10)].into_iter().collect());
    assert_eq!(g.sync_resident_package(id(9)), Some(id(6)));
    check(&mut g, &id)
}

#[test]
fn resident_sync_once_cold_and_remapped() {
    for variant in ["plain", "translated", "remap"] {
        shop(variant, |g, id| {
            let actor = id(9);
            assert!(g.faction_door_authorized(actor, id(11)));
            t160c_cold(g);
            g.world.advance_hours(1.1).unwrap();
            let before = g.world.lock_serial();
            assert_eq!(g.sync_resident_package(actor), Some(id(7)));
            assert!(!g.world.lock_of(id(13)).unwrap().locked, "{variant}");
            assert_eq!(g.world.lock_serial(), before + 1);
            assert_eq!(g.package_door_notes, vec![(actor, id(7), false, 1)]);
            assert!(!g.faction_door_authorized(actor, id(11)));
            t160c_cold(g);
            let before = g.world.lock_serial();
            g.sync_resident_package(actor);
            assert_eq!(g.world.lock_serial(), before);
            g.world.advance_hours(8.).unwrap();
            assert_eq!(g.sync_resident_package(actor), Some(id(6)));
            assert_eq!(g.world.lock_serial(), before + 1);
            assert_eq!(g.package_door_notes, vec![(actor, id(6), true, 1)]);
            t160c_cold(g);
            g.sync_resident_package(actor);
            let lock = g.world.lock_of(id(13)).unwrap();
            assert!(lock.locked && lock.level == 100 && lock.key.is_none());
            assert!(g.package_door_notes.is_empty());
        });
    }
}

#[test]
fn start_is_not_replayed_and_relock_respects_a_new_veto() {
    shop("plain", |g, id| {
        let actor = id(9);
        g.world.advance_hours(1.1).unwrap();
        g.sync_resident_package(actor);
        assert!(!g.world.lock_of(id(11)).unwrap().locked);
        g.world.lock(id(11), None).unwrap();
        let serial = g.world.lock_serial();
        g.sync_resident_package(actor);
        assert_eq!(g.world.lock_serial(), serial);
        assert!(g.world.lock_of(id(13)).unwrap().locked);
        g.world.unlock(id(13)).unwrap();
        g.world.set_enabled(id(13), false).unwrap();
        g.world.advance_hours(8.).unwrap();
        assert_eq!(g.sync_resident_package(actor), Some(id(6)));
        assert!(!g.world.lock_of(id(11)).unwrap().locked);
    });
}

#[test]
fn no_borrowed_authority_or_script_override() {
    for v in [
        "override",
        "ambiguous",
        "location",
        "key",
        "hard",
        "max",
        "rank",
        "missing",
        "outsider",
        "cell",
        "private",
        "borrow",
        "broken",
        "independent",
        "interior",
        "script",
        "parent",
        "authored",
        "effective",
        "live_key",
        "runtime_pair",
        "disabled",
        "deleted",
        "refusal",
        "runtime",
        "runtime_other",
        "restrained",
        "dead",
    ] {
        shop(v, |g, id| {
            match v {
                "authored" => g.world.lock(id(11), Some(100)).unwrap(),
                "effective" => g.world.lock(id(11), Some(101)).unwrap(),
                "live_key" => g.world.get(id(11)).unwrap().lock.as_mut().unwrap().key = Some(id(2)),
                "runtime_pair" => g.world.lock(id(13), Some(100)).unwrap(),
                "key" => {
                    g.world.add_item(id(9), id(2), 1).unwrap();
                }
                "script" => assert!(g.door_has_activate_block(id(13))),
                "parent" => assert!(g.parent_activate_only(id(13))),
                "disabled" => g.world.set_enabled(id(13), false).unwrap(),
                "deleted" => g.world.set_deleted(id(11), true).unwrap(),
                "refusal" => {
                    g.oblivion_scripts.closed_gates.insert(id(13));
                }
                "runtime" | "runtime_other" => {
                    g.oblivion_scripts.script_locked_refs.insert(id(if v == "runtime" { 11 } else { 13 }));
                }
                "restrained" => g.extra.entry(id(9)).or_default().restrained = true,
                "dead" => g.extra.entry(id(9)).or_default().dead = true,
                _ => {}
            }
            let before = g.world.lock_serial();
            g.world.advance_hours(1.1).unwrap();
            g.sync_resident_package(id(9));
            assert_eq!(g.world.lock_serial(), before, "{v}");
            assert!(g.package_door_notes.is_empty(), "{v}");
            assert!(g.world.lock_of(id(11)).unwrap().locked, "{v}");
        });
    }
}
