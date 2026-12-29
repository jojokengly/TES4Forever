use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::{
    data::GameData,
    game::{Game, GameConfig},
    trace::EventKind,
};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

#[test]
fn installed_headless_nav() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = Path::new(&root).join("Data");
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let mut plugins = Vec::from(
        ["Oblivion.esm", "Knights.esp", "DLCShiveringIsles.esp"]
            .map(|n| Plugin::open(dir.join(n)).unwrap()),
    );
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(schemas.join("oblivion")).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    assert!(data.headless_navigation.is_none());
    let vfs = fnv_vfs::Vfs::open_for_plugins(
        &dir,
        &["Oblivion.esm", "Knights.esp", "DLCShiveringIsles.esp"],
    )
    .unwrap();
    let nif = fnv_nif::Schema::load_dir(&schemas.join("nif")).unwrap();
    let assets = crate::headless_nav::Assets::open(
        &lo,
        &schema,
        &dir,
        &schemas.join("nif"),
        [0x173ad, 0x19a52, 0x01001c58].map(FormId),
    )
    .unwrap();
    assert!(assets.unknown.is_empty(), "{:?}", assets.unknown);
    // Loaded human walker profile used by the engine's NPC tests.
    fn walker(g: &Game<'_>, a: FormId) -> Option<crate::headless_nav::Body> {
        let p = g.world.placed.get(a)?;
        (g.world.forms.sig(p.base) == Some(*b"NPC_")).then(|| {
            crate::headless_nav::Body::walker(
                140.,
                g.world
                    .peek(a)
                    .and_then(|s| s.scale)
                    .or(p.scale)
                    .unwrap_or(1.),
            )
        })
    }
    let nav = assets.new_case(walker);
    data.headless_navigation = Some(nav.clone());
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig {
            headless_packages: true,
            package_interval: Some(1.),
            ..Default::default()
        },
    );
    let actor = FormId(0x26d9c);
    let cell = FormId(0x173ad);
    g.world.advance_to_hour(10.).unwrap();
    g.set_actor_place(actor, Some(cell), [-320., 470., -267.], 0.)
        .unwrap();
    g.set_loaded([cell].into_iter().collect());
    assert!(g.set_stage(FormId(0x35ca8), 90));
    g.evaluate_package(actor);
    g.tick();
    let hello = g
        .events
        .iter()
        .filter(|e| {
            matches!(e.kind, EventKind::ActorConversationStarted { speaker, target, .. }
            if speaker == actor && target == FormId(0x26d9e))
        })
        .count();
    let target = FormId(0x26d9e);
    assert!(nav.contact(&g, actor, target));
    assert!(!assets.new_case(|_, _| None).contact(&g, actor, target));
    assert!(nav.grid(FormId(u32::MAX)).is_none());
    let disabled = assets.new_case(walker);
    let mut other = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    other
        .set_actor_place(actor, Some(cell), [-320., 470., -267.], 0.)
        .unwrap();
    other.set_loaded([cell].into_iter().collect());
    other.world.set_enabled(target, false).unwrap();
    assert!(!disabled.contact(&other, actor, target));
    other.world.set_enabled(target, true).unwrap();
    assert!(disabled.contact(&other, actor, target));

    let door = FormId(0x173ff);
    let state = other.world.get(door).unwrap();
    state.pos = [-340., 472., -267.];
    state.rot = [0., 0., 0.];
    other.world.lock(door, Some(100)).unwrap();
    assert!(
        !disabled.contact(&other, actor, target),
        "locked leaf must obstruct"
    );
    assert!(nav.contact(&g, actor, target));
    std::thread::scope(|scope| {
        let first = scope.spawn(|| nav.contact(&g, actor, target));
        let second = scope.spawn(|| disabled.contact(&other, actor, target));
        assert!(first.join().unwrap());
        assert!(!second.join().unwrap());
    });
    other.world.set_enabled(door, false).unwrap();
    assert!(disabled.contact(&other, actor, target));
    let fresh = || {
        Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            GameConfig {
                headless_packages: true,
                package_interval: Some(1.),
                modal_message_boxes: false,
                ..Default::default()
            },
        )
    };
    // Installed ordinary XTEL. Geometry only, no stage or package injection.
    {
        let mut probe = fresh();
        let origin = FormId(0x10356);
        let actor = FormId(0x131af);
        let door = refs.get(FormId(0x811cc)).unwrap().teleport.unwrap();
        let peer = refs.teleport_cell(&door).unwrap();
        assert_eq!(peer, FormId(0x80eed));
        probe.set_loaded([origin].into_iter().collect());
        let scene = crate::headless_nav::Assets::load(&lo, &schema, &vfs, &nif, [peer]);
        let remote = scene.new_case(walker);
        let allowed = remote.remote_landing_clear(&probe, actor, peer, door.pos);
        eprintln!("remote_129a installed peer clearance {allowed}, unknown {:?}", scene.unknown);
        assert_eq!(probe.loaded_cells, [origin].into_iter().collect());
        assert!(!remote.landing_clear(&probe, actor, peer, door.pos));
        probe.set_loaded([origin, peer].into_iter().collect());
        assert!(!remote.remote_landing_clear(&probe, actor, peer, door.pos));
        assert!(allowed && remote.landing_clear(&probe, actor, peer, door.pos));
    }
    let mut se = fresh();
    let a = FormId(0x133d4);
    se.set_loaded([FormId(0x19a52)].into_iter().collect());
    assert!(se.set_stage(FormId(0x133bf), 20));
    se.start_dialogue(a, Some(FormId(0x133ad))).unwrap();
    se.end_dialogue();
    se.evaluate_package(a);
    se.frames(10);
    let mid = se.snapshot();
    let mut se = Game::restore(
        &data,
        World::restore(&forms, &refs, &mid.sim).unwrap(),
        GameConfig {
            headless_packages: true,
            package_interval: Some(1.),
            modal_message_boxes: false,
            ..Default::default()
        },
        &mid,
    )
    .unwrap();
    se.set_loaded([FormId(0x19a52)].into_iter().collect());
    se.frames(180);
    let h = se.world.get(a).unwrap().pos;
    se.cfg.frame_seconds = 0.25;
    se.frames(150);
    let mut nd = fresh();
    let knight = FormId(0x01001c79);
    let room = FormId(0x01001c58);
    nd.set_loaded([room].into_iter().collect());
    let quest = FormId(0x01002d3f);
    assert!(nd.set_stage(quest, 20));
    assert!(nd.set_stage(quest, 25));
    nd.frames(150);
    let start = nd.world.get(knight).unwrap().pos;
    let mut trial = fresh();
    trial.set_loaded([room].into_iter().collect());
    assert!(trial.set_stage(quest, 20));
    let finale = FormId(0x01002d37);
    assert!(trial.set_stage(finale, 90));
    trial.evaluate_package(knight);
    let buried = trial.world.get(knight).unwrap().pos;
    trial.frames(10);
    assert_eq!(trial.world.get(knight).unwrap().pos, buried);
    // Restore the pose actually produced by the earlier battle controller
    // into a separate later-package fixture. Never seed a grid node.
    trial
        .set_actor_place(knight, Some(room), start, 0.)
        .unwrap();
    trial.frames(260);
    let end = trial.world.get(knight).unwrap().pos;
    eprintln!(
        "hello={hello} h={h:?} start={start:?} end={end:?} stage={}",
        trial.quest_state(finale).stage()
    );
    assert_eq!(hello, 1);
    assert_eq!(se.quest_state(FormId(0x133bf)).stage(), 201);
    assert_eq!(se.events.iter().filter(|e|matches!(&e.kind,EventKind::BlockRun{on:Some(x),block,..} if *x==a && block=="OnPackageDone")).count(),1);
    assert_eq!(start, refs.get(FormId(0x01001c83)).unwrap().pos);
    let goal = refs.get(FormId(0x5ddda)).unwrap().pos;
    assert!((h[0] - goal[0]).hypot(h[1] - goal[1]).hypot(h[2] - goal[2]) <= 8.);
    assert_ne!(start, buried);
    assert_eq!(trial.quest_state(finale).stage(), 200);
    assert_eq!(trial.events.iter().filter(|e|matches!(&e.kind,EventKind::BlockRun{on:Some(x),block,..} if *x==knight && block=="OnPackageDone")).count(),1);
    // A changed load order must build a fresh catalog. Keep the same
    // actor poses and check the winning asset actually invalidates contact.
    plugins.push(missing_patch(0x4986b));
    let patched = LoadOrder::new(&plugins).unwrap();
    // A persistent world container without its own LAND square is not ground.
    let no_land = FormId(0x12093);
    let broken = crate::headless_nav::Assets::load(&patched, &schema, &vfs, &nif, [cell, no_land]);
    assert!(broken.unknown.contains_key(&no_land));
    assert!(broken.new_case(walker).grid(no_land).is_none());
    assert!(broken.unknown[&cell].contains(&FormId(0x51221)));
    assert!(!broken.new_case(walker).contact(&g, actor, target));
}
// A synthetic winning model override, no copied mesh data.
fn missing_patch(id: u32) -> Plugin {
    let header = record(
        b"TES4",
        0,
        &[
            field(
                b"HEDR",
                &[
                    1f32.to_le_bytes(),
                    1u32.to_le_bytes(),
                    0x800u32.to_le_bytes(),
                ]
                .concat(),
            ),
            field(b"MAST", b"Oblivion.esm\0"),
            field(b"DATA", &[0; 8]),
        ]
        .concat(),
    );
    let base = record(
        b"STAT",
        id,
        &[
            field(b"EDID", b"Galerie\0"),
            field(b"MODL", b"fixture\\absent.nif\0"),
        ]
        .concat(),
    );
    let group = [
        b"GRUP".as_slice(),
        &((base.len() + 20) as u32).to_le_bytes(),
        b"STAT",
        &[0; 8],
        &base,
    ]
    .concat();
    Plugin::parse(&[header, group].concat(), "Translated.esp".into()).unwrap()
}

fn field(tag: &[u8], bytes: &[u8]) -> Vec<u8> {
    [tag, &(bytes.len() as u16).to_le_bytes(), bytes].concat()
}
fn record(tag: &[u8], id: u32, body: &[u8]) -> Vec<u8> {
    [
        tag,
        &(body.len() as u32).to_le_bytes(),
        &[0; 4],
        &id.to_le_bytes(),
        &[0; 4],
        body,
    ]
    .concat()
}

#[test]
fn installed_pgrr_deleted_slots_leave_the_live_exit() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = Path::new(&root).join("Data");
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let plugins = [Plugin::open(dir.join("Oblivion.esm")).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(schemas.join("oblivion")).unwrap();
    let cell = FormId(0x1bb41);
    let assets =
        crate::headless_nav::Assets::open(&lo, &schema, &dir, &schemas.join("nif"), [cell])
            .unwrap();
    assert!(assets.unknown.is_empty());
    let nav = assets.new_case(|_, _| None);
    let grid = nav
        .grid(cell)
        .expect("legal PGRR sentinels must not invalidate the cell");
    assert_eq!(grid.points[0].connection_count, 3);
    assert_eq!(grid.adjacency[0], [1]);
    assert_eq!(grid.shortest_path_indices(0, 1).unwrap(), [0, 1]);
    // A fresh case after a restore shares only the immutable catalog.
    assert_eq!(assets.new_case(|_, _| None).grid(cell), Some(grid));
}

#[test]
fn pgrr_slots_validate_raw_counts_and_winning_overrides() {
    fn group(label: [u8; 4], kind: u32, body: &[u8]) -> Vec<u8> {
        [
            b"GRUP".as_slice(),
            &((20 + body.len()) as u32).to_le_bytes(),
            &label,
            &kind.to_le_bytes(),
            &[0; 4],
            body,
        ]
        .concat()
    }
    fn fixture(id: u32, raw: &[u8], master: bool) -> Plugin {
        with_link(id, raw, master, &[])
    }
    fn with_link(id: u32, raw: &[u8], master: bool, link: &[u8]) -> Plugin {
        let mut header = field(
            b"HEDR",
            &[
                1f32.to_le_bytes(),
                2u32.to_le_bytes(),
                0x800u32.to_le_bytes(),
            ]
            .concat(),
        );
        if !master {
            header.extend(field(b"MAST", b"Depot.esm\0"));
            header.extend(field(b"DATA", &[0; 8]));
        }
        let mut points = [0; 32];
        points[12] = 2;
        points[16..20].copy_from_slice(&72f32.to_le_bytes());
        let path = if raw.is_empty() {
            Vec::new()
        } else {
            record(
                b"PGRD",
                id + 1,
                &[
                    field(b"DATA", &2u16.to_le_bytes()),
                    field(b"PGRP", &points),
                    field(b"PGRR", raw),
                    if link.is_empty() { vec![] } else { field(b"PGRI", link) },
                ]
                .concat(),
            )
        };
        let room = record(
            b"CELL",
            id,
            &[
                field(b"EDID", if master { b"Depot\0" } else { b"Entrepot\0" }),
                field(b"DATA", &[1]),
            ]
            .concat(),
        );
        let cells = group(
            *b"CELL",
            0,
            &[
                room,
                group(id.to_le_bytes(), 6, &group(id.to_le_bytes(), 9, &path)),
            ]
            .concat(),
        );
        Plugin::parse(
            &[record(b"TES4", 0, &header), cells].concat(),
            if master {
                "Depot.esm".into()
            } else {
                "Revision.esp".into()
            },
        )
        .unwrap()
    }
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(schemas.join("oblivion")).unwrap();
    let nif = fnv_nif::Schema::load_dir(&schemas.join("nif")).unwrap();
    let vfs = fnv_vfs::Vfs::open(&schemas, &[]).unwrap();
    let check = |plugins: &[Plugin], id| {
        let lo = LoadOrder::new(plugins).unwrap();
        let assets = crate::headless_nav::Assets::load(&lo, &schema, &vfs, &nif, [FormId(id)]);
        let nav = assets.new_case(|_, _| None);
        nav.grid(FormId(id)).map(|g| g.adjacency.clone())
    };
    let id = 0x891;
    assert_eq!(check(&[fixture(id, &[], true)], id), None);
    let base = || fixture(id, &[1, 0, 1, 0], true);
    let mut invalid = [0; 16];
    invalid[0] = 2;
    let mut nonfinite = [0; 16];
    nonfinite[4..8].copy_from_slice(&f32::NAN.to_le_bytes());
    for link in [&invalid[..], &nonfinite, &[0; 15]] {
        assert_eq!(check(&[base(), with_link(id, &[1, 0, 1, 0], false, link)], id), None);
    }
    assert!(check(&[base(), with_link(id, &[1, 0, 1, 0], false, &[0; 16])], id).is_some());
    assert_eq!(check(&[base()], id), Some(vec![vec![1, 1], vec![]]));
    for invalid in [
        &[1, 0][..],
        &[1, 0, 255],
        &[1, 0, 2, 0],
        &[255, 255, 2, 0],
        &[255, 255, 1, 0, 1, 0],
    ] {
        assert_eq!(
            check(&[base(), fixture(id, invalid, false)], id),
            None,
            "{invalid:?}"
        );
    }
    assert_eq!(
        check(&[base(), fixture(id, &[255, 255, 1, 0], false)], id),
        Some(vec![vec![1], vec![]])
    );
    assert_eq!(
        check(&[fixture(0x942, &[1, 0, 255, 255], true)], 0x942),
        Some(vec![vec![1], vec![]])
    );
    assert_eq!(
        check(&[fixture(id, &[255; 4], true)], id),
        Some(vec![vec![], vec![]])
    );
}
