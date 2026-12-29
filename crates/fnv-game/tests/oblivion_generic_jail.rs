use fnv_game::oblivion_systems::{resolve_jail_destination, resolve_prison_exterior_destination};
use fnv_sim::{refs::PlacedRef, FormId};
fn placed(id: u32, base: u32, cell: u32) -> PlacedRef {
    PlacedRef {
        id: FormId(id),
        sig: *b"REFR",
        edid: None,
        base: FormId(base),
        cell: Some(FormId(cell)),
        stored_in: Some(FormId(cell)),
        plugin: 0,
        flags: 0,
        in_persistent_group: false,
        pos: [0.0; 3],
        rot: [0.0; 3],
        scale: None,
        count: None,
        ammo: None,
        health: None,
        owner: None,
        lock: None,
        teleport: None,
        enable_parent: None,
        linked: None,
        patrol_idle: None,
        patrol_topic: None,
        merchant_container: None,
        marker_reputation: None,
        open_by_default: false,
        primitive: None,
        activate_parents: Vec::new(),
        parent_activate_only: false,
        ignored_by_sandbox: false,
        prompt: None,
        radiation: None,
        radius: None,
        encounter_zone: None,
        level_modifier: None,
        map_marker: None,
        radio: None,
    }
}
fn fixture(run: impl FnOnce(&mut fnv_game::Game<'_>)) {
    configured(|_, _| {}, run);
}

fn configured(
    configure: impl FnOnce(&mut fnv_sim::FormStore, &mut fnv_sim::RefTable),
    run: impl FnOnce(&mut fnv_game::Game<'_>),
) {
    let lo = fnv_esm::LoadOrder::new(&[]).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = fnv_esm::schema::Schema::load_dir(root.join("oblivion")).unwrap();
    let functions = root.join("script/functions.json");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();

    let mut forms = fnv_sim::FormStore::default();
    let mut refs = fnv_sim::RefTable::default();

    for (id, cell) in [(200, 91), (201, 92), (202, 93)] {
        let mut r = placed(id, 4, cell);
        r.pos = [id as f32, 3., 4.];
        r.rot[2] = 1.;
        refs.refs.insert(r.id, r);
    }
    let temple = placed(203, 6, 95);
    refs.refs.insert(temple.id, temple);
    let mut other = placed(204, 4, 94);
    other.pos = [550., 0., 0.];
    refs.refs.insert(other.id, other);
    refs.cell_world.insert(FormId(94), FormId(100));
    refs.refs.get_mut(&FormId(201)).unwrap().teleport = Some(fnv_sim::refs::Teleport {
        door: FormId(204),
        pos: [333., 44., 5.],
        rot: [0., 0., 1.2],
        no_alarm: false,
    });
    let mut player = placed(FormId::PLAYER_REF.0, 7, 90);
    player.sig = *b"ACHR";
    refs.refs.insert(player.id, player);
    refs.cell_world.insert(FormId(93), FormId(100));
    configure(&mut forms, &mut refs);
    let mut data = fnv_game::data::GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::load(&functions).unwrap(),
        &json,
        &refs,
    );
    data.header_format = fnv_esm::raw::HeaderFormat::Tes4;
    let world = fnv_sim::World::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    run(&mut game);
}

#[test]
fn custom_intake() {
    fixture(|g| {
        g.oblivion_scripts.jail_cell_override = Some(FormId(92));
        assert_eq!(
            resolve_jail_destination(g),
            Some((FormId(92), [201., 3., 4.], 1.))
        );
    });
}
#[test]
fn temple_marker_is_not_a_jail() {
    fixture(|g| {
        g.oblivion_scripts.jail_cell_override = Some(FormId(95));
        assert_eq!(resolve_jail_destination(g), None);
    });
}
#[test]
fn release() {
    fixture(|g| {
        assert_eq!(
            resolve_prison_exterior_destination(g),
            Some((FormId(93), [202., 3., 4.], 1.))
        );
    });
}

#[test]
fn faction_cell_precedes_distance_and_live_marker_wins() {
    fixture(|g| {
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(90));
        g.forms.cell_owners.insert(FormId(90), FormId(300));
        g.forms.cell_owners.insert(FormId(92), FormId(300));
        g.world.get(FormId(201)).unwrap().pos = [512., 6., 8.];
        assert_eq!(
            resolve_jail_destination(g),
            Some((FormId(92), [512., 6., 8.], 1.))
        );
    });
}

#[test]
fn absent_cell_has_no_destination() {
    fixture(|g| {
        g.oblivion_scripts.jail_cell_override = Some(FormId(96));
        assert_eq!(resolve_jail_destination(g), None);
    });
}
#[test]
fn partner_beats_nearer_unrelated_exterior() {
    fixture(|g| {
        g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(92));
        assert_eq!(
            resolve_prison_exterior_destination(g),
            Some((FormId(94), [333., 44., 5.], 1.2))
        );
    });
}
#[test]
#[ignore = "requires the original TES4 installation"]
fn installed_prison_marker_and_xtel() {
    use fnv_esm::{LoadOrder, Plugin, Schema};
    use fnv_sim::{FormStore, RefTable, World};
    use std::path::Path;
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };

    let esm = Path::new(&root).join("Data").join("Oblivion.esm");
    let plugins = [Plugin::open(&esm).expect("open Oblivion.esm")];
    let lo = LoadOrder::new(&plugins).expect("load order builds");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = Schema::load_dir(&schema_dir).expect("oblivion schema loads");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = fnv_script::FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
    assert!(data.is_oblivion());

    assert_eq!(forms.sig(FormId(4)), Some(*b"DOOR"));
    assert_eq!(forms.sig(FormId(6)), Some(*b"STAT"));
    let world = World::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    let mut checked = 0;
    for r in refs.refs.values().filter(|r| r.base == FormId(4)) {
        let Some(tp) = r.teleport else { continue };
        let Some(cell) = r.cell else { continue };
        let partner = refs.get(tp.door).unwrap();
        let Some(dest) = partner.cell else { continue };
        if refs.cell_world.contains_key(&cell) || !refs.cell_world.contains_key(&dest) {
            continue;
        }
        assert_eq!(partner.base, FormId(4));
        game.oblivion_scripts.jail_cell_override = Some(cell);
        if !game.present(r.id) || !game.present(partner.id) {
            continue;
        }
        let intake = resolve_jail_destination(&game)
            .unwrap_or_else(|| panic!("no intake for {:?} in {:?}", r.id, cell));
        assert_eq!(intake.0, cell);
        if intake.1 != r.pos {
            continue;
        }
        let player = game.world.get(FormId::PLAYER_REF).unwrap();
        player.cell = Some(cell);
        player.pos = r.pos;
        assert_eq!(
            resolve_prison_exterior_destination(&game),
            Some((dest, tp.pos, tp.rot[2]))
        );
        checked += 1;
    }
    assert!(checked >= 2, "only {checked} linked jail cells");
}

#[test]
fn t119_house_exit_selects_paired_prison_in_map_family() {
    use fnv_sim::refs::Teleport;
    for (offset, title) in [(600u32, "Maison"), (0x0300_0100, "Hogar")] {
        let id = |n| FormId(offset + n);
        configured(
            |forms, refs| {
                let base = id(1);
                forms.sigs.insert(base, *b"DOOR");
                let mut link = |from, a, b, at| {
                    let mut door = placed(offset + a, base.0, from);
                    door.edid = Some(title.into());
                    door.teleport = Some(Teleport {
                        door: id(b),
                        pos: at,
                        rot: [0.; 3],
                        no_alarm: false,
                    });
                    refs.by_cell.entry(FormId(from)).or_default().push(door.id);
                    refs.refs.insert(door.id, door);
                };
                link(90, 2, 3, [10., 5., 0.]);
                link(offset + 6, 4, 5, [60000., 10000., 20.]);
                for (i, room) in [(3, 6), (5, 7)] {
                    let d = placed(offset + i, base.0, offset + room);
                    refs.refs.insert(d.id, d);
                }
                refs.cell_world.insert(id(7), id(8));
                refs.cell_world.insert(id(9), id(10));
                refs.world_parents.insert(id(10), id(8));
                let mut intake = placed(offset + 11, 4, offset + 12);
                let exit = placed(offset + 13, 4, offset + 9);
                intake.teleport = Some(Teleport {
                    door: exit.id,
                    pos: [61000., 10000., 120.],
                    rot: [0., 0., 1.],
                    no_alarm: false,
                });
                refs.refs.insert(intake.id, intake);
                refs.refs.insert(exit.id, exit);
            },
            |g| {
                g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(90));
                assert_eq!(resolve_jail_destination(g).unwrap().0, id(12));
                assert_eq!(
                    resolve_prison_exterior_destination(g),
                    Some((id(9), [61000., 10000., 120.], 1.))
                );
                g.world.set_enabled(id(13), false).unwrap();
                assert_eq!(resolve_prison_exterior_destination(g), None);
                assert_eq!(resolve_jail_destination(g), None);
                g.world.set_enabled(id(13), true).unwrap();
                g.world.set_enabled(id(4), false).unwrap();
                assert_eq!(resolve_prison_exterior_destination(g), None);
            },
        );
    }
}
