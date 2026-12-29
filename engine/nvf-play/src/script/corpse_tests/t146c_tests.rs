use super::*;
use crate::activate::{aim, describe_with_game, tests::scene, Action as Prompt, Target};
use bevy::prelude::{App, ButtonInput, KeyCode, Messages};

use fnv_phys::{Filter, HitVolume, Owner, PartCapsule};

fn ray(app: &mut App, point: [f32; 3]) -> Option<Owner> {
    let eye = app.world().resource::<Player>().eye();
    let dir = (Vec3::from(point) - Vec3::from(eye)).normalize();
    app.world_mut().resource_mut::<PhysState>().ray(eye, dir.into(), 150., Filter::default()).map(|h| h.owner)
}
fn point_at(app: &mut App, point: [f32; 3]) {
    let mut player = app.world_mut().resource_mut::<Player>();
    (player.heading, player.pitch) = crate::control::Crosshair::aim_at(None, player.eye(), point);
    app.update();
}
fn press(app: &mut App, id: FormId) {
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyE);
    app.update();
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.release(KeyCode::KeyE);
    keys.clear();
    let selected = app.world().resource::<Target>().0.as_ref();
    let opens = app.world().resource::<Messages<OpenContainer>>();
    let opened = opens.get_cursor().read(opens).map(|m| m.container).collect::<Vec<_>>();
    eprintln!("selected={:?}, opened={opened:?}", selected.map(|t| (t.form_id, &t.action, t.distance)));
    assert_eq!(opened, [id.0]);
    assert!(
        selected.is_some_and(|t| t.form_id == id.0 && matches!(t.action, Prompt::Search) && t.distance <= 150.)
    );
}
fn placed_body(ph: &mut PhysState, id: u32, point: [f32; 3]) {
    use fnv_collide::{
        ragdoll::{Ragdoll, RagdollBody},
        CollisionObject, Iso, Motion, Shape,
    };
    let object = CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Dynamic,
        layer: fnv_phys::layers::BIPED,
        mass: 2.,
        friction: 0.5,
        restitution: 0.,
        shape: Shape::Sphere { radius: 2. }.into(),
        shell: 0.,
        material: None,
        wind: false,
    };
    let part = RagdollBody {
        object,
        linear_damping: 0.1,
        angular_damping: 0.05,
        stored: Iso::IDENTITY,
        unit: 7.,
        inertia: None,
    };
    let rag = std::sync::Arc::new(Ragdoll { bodies: vec![part], joints: vec![], problems: vec![] });
    ph.world.add_ragdoll(&fnv_phys::RagdollStart {
        form_id: id,
        ragdoll: &rag,
        scale: 1.,
        nodes: &[Iso { translation: point, ..Iso::IDENTITY }],
        velocity: [0.; 3],
        parts: &[1],
        asleep: true,
    });
    ph.world.update_queries();
}
fn corpse_app(mut sc: ScriptState, mut sim: SimState, id: FormId) -> App {
    nvf_assets::data::set_oblivion_game(true);
    assert!(sim.is_actor(id.0));
    sim.world.set_enabled(id, true).unwrap();
    with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| {
        assert!(rt.game.kill(id, Some(FormId::PLAYER_REF)));
    });
    let mut app = scene(&[]);
    app.insert_resource(sc).insert_resource(sim);
    app
}
fn picker(app: &mut App, id: FormId, point: [f32; 3]) {
    let hit = ray(app, point);
    assert!(matches!(hit,Some(Owner::Actor{form_id,..}) if form_id==id.0), "{hit:?}");
    let sim = app.world().resource::<SimState>();
    let game = &app.world().resource::<ScriptState>().rt.as_ref().unwrap().game;
    let desc = describe_with_game(sim, app.world().resource::<PlayWorld>().index, Some(game), id.0);
    let base = sim.base_of(id.0).unwrap();
    eprintln!("id={id} base={base} sig={:?} hit={hit:?} descriptor={desc:?}", sim.forms.sig(base));
    let seed = game.pick_seed(id);
    let snapshot = sim.world.peek(id).unwrap().inventory.clone();
    point_at(app, point);
    let player = app.world().resource::<Player>();
    let eye = player.eye();
    let look = player.look_dir();
    if let Some(target) = app.world().resource::<Target>().0.clone() {
        assert!(aim::reachable_pick(&mut app.world_mut().resource_mut::<PhysState>(), &target, eye, look, None));
    }
    let game = &app.world().resource::<ScriptState>().rt.as_ref().unwrap().game;
    assert_eq!(seed, game.pick_seed(id));
    assert_eq!(snapshot, app.world().resource::<SimState>().world.peek(id).unwrap().inventory);
    press(app, id);
}

#[test]
fn t146c_installed_leveled_corpses() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").exists() {
        dir.push("Data");
    }
    let plugins = [fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()];
    let (mut sc, mut sim) = setup(&plugins);
    for id in [0x37f53, 0x37f52, 0x37f50, 0x37f51, 0x18ba03, 0x18ba09, 0x18ba07].map(FormId) {
        let mut app = corpse_app(sc, sim, id);
        let at = [75., 0., 32.];
        placed_body(&mut app.world_mut().resource_mut::<PhysState>(), id.0, at);
        picker(&mut app, id, at);
        sc = app.world_mut().remove_resource::<ScriptState>().unwrap();
        sim = app.world_mut().remove_resource::<SimState>().unwrap();
    }
}

#[test]
fn t146c_leveled_search() {
    for (b, actor, list) in [(5800, b"CREA", b"LVLC"), (8900, b"NPC_", b"LVLN")] {
        let mut files = vec![];
        if list == b"LVLN" {
            let mut prefix = plugin(2100, "Earlier", false, 0, None);
            prefix.name = "Other.esm".into();
            files.push(prefix);
        }
        let shift = (files.len() as u32) << 24;
        files.extend([
            actor_plugin(b, "Campo", false, 1, None, actor, list),
            actor_plugin(b, "Prairie", true, 3, None, actor, list),
        ]);
        let (sc, sim) = setup(&files);
        let id = FormId(shift | (b + 12));
        let mut app = corpse_app(sc, sim, id);
        let volume = HitVolume { feet: [82., 0., 0.], height: 40., radius: 13., dead: true };
        app.world_mut().resource_mut::<PhysState>().world.set_actor_volume(id.0, volume);
        picker(&mut app, id, volume.center());
        let mut sim = app.world_mut().remove_resource::<SimState>().unwrap();
        let mut sc = app.world_mut().remove_resource::<ScriptState>().unwrap();
        let b = shift | b;
        let mut menu = MenuModel::open_container(&mut sim.world, id).unwrap();
        assert!(menu.apply(&mut sim.world, Command::TakeAll).changed);
        reload(&files, &mut sc, &mut sim);
        assert_eq!(sim.world.item_count(id, FormId(b + 3)).unwrap(), 0);
        assert_eq!(sim.world.item_count(FormId::PLAYER_REF, FormId(b + 3)).unwrap(), 3);
    }
}

#[test]
fn t146c_displaced() {
    let files = [plugin(4100, "Loup", false, 2, None)];
    let (sc, sim) = setup(&files);
    let id = FormId(4110);
    let mut app = corpse_app(sc, sim, id);
    let at = [82., 46., 23.];
    placed_body(&mut app.world_mut().resource_mut::<PhysState>(), id.0, at);
    for z in [80., 40., 110., 8.] {
        assert!(!matches!(ray(&mut app, [0., 0., z]), Some(Owner::Actor { .. })));
    }
    let eye = app.world().resource::<Player>().eye();
    let hints = aim::samples(&mut app.world_mut().resource_mut::<PhysState>(), None, id.0, eye, None);
    eprintln!("first={:?} hints={hints:?}", ray(&mut app, at));
    picker(&mut app, id, *hints.first().expect("a visible settled body sample"));
}

#[test]
fn t146c_seated() {
    let mut app = scene(&[]);
    let id = 7206;
    let mut ph = app.world_mut().resource_mut::<PhysState>();
    ph.world.set_actor_parts(
        id,
        HitVolume { feet: [84., 0., 0.], height: 100., radius: 15., dead: false },
        &[
            PartCapsule { part: 1, a: [84., 0., 40.], b: [84., 0., 65.], radius: 12. },
            PartCapsule { part: 2, a: [85., 24., 107.], b: [85., 24., 116.], radius: 9. },
        ],
    );
    ph.world.add_static_box(2659, [41., 0., 48.], [3., 40., 48.]);
    ph.world.update_queries();
    let eye = [0., 0., 100.];
    let hints = aim::samples(&mut ph, None, id, eye, None);
    assert!(hints.iter().any(|p| p[2] > 100.), "{hints:?}");
    assert!(aim::samples(&mut ph, None, id, [-140., 0., 100.], None).is_empty());
    ph.world.add_static_box(2660, [20., 0., 130.], [5., 80., 60.]);
    ph.world.update_queries();
    assert!(aim::samples(&mut ph, None, id, eye, None).is_empty());
}

// The live pilot used to call samples only for items and containers.
fn pilot_samples(app: &mut App, id: u32, eye: [f32; 3]) -> Vec<[f32; 3]> {
    if !aim::assisted_target(app.world().resource::<SimState>(), id) {
        return vec![];
    }
    aim::samples(&mut app.world_mut().resource_mut::<PhysState>(), None, id, eye, None)
}

#[test]
fn t146c_panel() {
    let files = [plugin(6200, "Panneau", false, 0, None)];
    let (sc, sim) = setup(&files);
    let mut app = scene(&[]);
    let id = 6213;
    app.insert_resource(sim).insert_resource(sc);
    let eye = app.world().resource::<Player>().eye();
    {
        let mut ph = app.world_mut().resource_mut::<PhysState>();
        ph.world.add_static_box(id, [92., 0., 100.], [6., 44., 20.]);
        ph.world.add_static_box(8121, [52., 0., 100.], [4., 9., 42.]);
        ph.world.update_queries();
    }
    assert!(matches!(ray(&mut app, [92., 0., 100.]), Some(Owner::Ref { form_id: 8121, .. })));
    let visible = pilot_samples(&mut app, id, eye);
    eprintln!("panel visible={visible:?}");
    assert!(!visible.is_empty());
    point_at(&mut app, visible[0]);
    assert_eq!(app.world().resource::<Target>().0.as_ref().unwrap().form_id, id);
    {
        let mut ph = app.world_mut().resource_mut::<PhysState>();
        ph.world.add_static_box(9124, [35., 0., 100.], [3., 180., 120.]);
        ph.world.update_queries();
    }
    assert!(pilot_samples(&mut app, id, eye).is_empty());
}

#[test]
fn t146c_installed_seat_and_controls() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").exists() {
        dir.push("Data");
    }
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let names = ["Oblivion.esm", "DLCOrrery.esp"];
    let files = Box::leak(Box::new(names.map(|n| fnv_esm::Plugin::open(&dir.join(n)).unwrap())));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap()));
    let index = Box::leak(Box::new(WorldIndex::build(lo, schema)));
    let assets = nvf_assets::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
    let mut counts = vec![];
    for (cell, id, blocker, feet) in [
        (0x1c646, 0x35333, 0x4d3be, [-2392., -643., -252.]),
        (0x2c173, 0x1121792, 0x1121791, [289., -611., -594.]),
    ] {
        let (mut sc, mut sim) = setup(files);
        let mut app = scene(&[]);
        let d = PlayData {
            lo,
            schema,
            index,
            world: 60,
            interior: Some(cell),
            eye: feet,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        let mut ph = PhysState::default();
        ph.reset(crate::phys::cells::Space::Interior(cell));
        ph.load(
            &crate::phys::LoadCtx { d: &d, sim: &sim, data: Some(&assets) },
            crate::phys::cells::PhysCell::Interior(cell),
        );
        let pivot = sim.refs.get(FormId(blocker)).unwrap().pos;
        if sim.is_actor(id) {
            with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| {
                rt.game.set_actor_place(FormId(id), Some(FormId(cell)), pivot, 0.)
            })
            .unwrap();
            // Authored seat and room, controlled seated part pose (not a captured animation).
            let [x, y, z] = pivot;
            ph.world.set_actor_parts(
                id,
                HitVolume { feet: pivot, height: 108., radius: 18., dead: false },
                &[
                    PartCapsule { part: 1, a: [x + 15., y, z + 42.], b: [x + 15., y, z + 76.], radius: 11. },
                    PartCapsule { part: 2, a: [x + 14., y, z + 89.], b: [x + 14., y, z + 100.], radius: 9. },
                ],
            );
        } else {
            assert_eq!(sim.refs.get(FormId(id)).unwrap().pos, pivot);
        }
        ph.world.update_queries();
        let eye = [feet[0], feet[1], feet[2] + 112.];
        eprintln!(
            "id={id:x} bounds={:?} blocker={:?}",
            ph.world.ref_collision_box(id),
            ph.world.ref_collision_box(blocker)
        );
        app.insert_resource(sim).insert_resource(sc).insert_resource(ph).insert_resource(PlayWorld(d));
        app.world_mut().resource_mut::<Player>().feet = feet;
        app.world_mut().resource_mut::<Player>().eye_height = 112.;
        let actor = app.world().resource::<SimState>().is_actor(id);
        let mut hints = pilot_samples(&mut app, id, eye);
        let requested = if actor {
            id
        } else {
            // Independent explicit target, never substitute a neighboring
            // reference in the pilot. The original button must fail closed.
            assert!(hints.is_empty());
            point_at(&mut app, pivot);
            let hit = app.world().resource::<Target>().0.as_ref().unwrap();
            assert_eq!(hit.form_id, blocker);
            hints = pilot_samples(&mut app, blocker, eye);
            hints.push(pivot);
            blocker
        };
        let mut picked = false;
        for point in &hints {
            point_at(&mut app, *point);
            let selected = app.world().resource::<Target>().0.clone();
            let look = app.world().resource::<Player>().look_dir();
            if selected.as_ref().is_some_and(|t| {
                t.form_id == requested
                    && aim::reachable_pick(&mut app.world_mut().resource_mut::<PhysState>(), t, eye, look, None)
            }) {
                eprintln!("confirmed target={requested:x} pick={selected:?}");
                picked = true;
                break;
            }
        }
        assert!(picked);
        if actor {
            assert!(matches!(app.world().resource::<Target>().0.as_ref().unwrap().action, Prompt::Talk));
        } else {
            // Recreate the recorded prerequisite only. The next stage must
            // be produced by the installed OnActivate block via E.
            let mut sc = app.world_mut().resource_mut::<ScriptState>();
            let game = &mut sc.rt.as_mut().unwrap().game;
            let quest = game.data.edids["dlcorrery"];
            game.start_quest(quest);
            game.set_stage(quest, 100);
            game.close_menu();
            assert_eq!(game.quest_state(quest).stage(), 100);
        }
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyE);
        app.update();
        let game = &app.world().resource::<ScriptState>().rt.as_ref().unwrap().game;
        if actor {
            assert_eq!(game.dialogue.as_ref().map(|c| c.actor), Some(FormId(id)));
        } else {
            assert_eq!(game.quest_state(game.data.edids["dlcorrery"]).stage(), 110);
        }
        counts.push(picked);
    }
    assert_eq!(counts, [true, true]);
}

#[test]
fn t146c_list_must_resolve() {
    for (name, deleted) in [("", false), ("Missing", true)] {
        let mut files = vec![plugin(5300, name, false, 1, None)];
        if deleted {
            files.push(plugin(5300, "Removed", true, -1, None));
        }
        let (sc, sim) = setup(&files);
        let d = scene(&[]);
        assert!(describe_with_game(
            &sim,
            d.world().resource::<PlayWorld>().index,
            Some(&sc.rt.as_ref().unwrap().game),
            5312
        )
        .is_none());
    }
}

#[test]
fn t146c_nearer_body_and_refusal() {
    let files = [plugin(5400, "Garde", false, 2, None)];
    let (sc, sim) = setup(&files);
    let id = FormId(5412);
    let mut app = corpse_app(sc, sim, id);
    let eye = app.world().resource::<Player>().eye();
    let at = [100., 0., 100.];
    {
        let mut ph = app.world_mut().resource_mut::<PhysState>();
        placed_body(&mut ph, id.0, at);
        placed_body(&mut ph, 5411, [55., 0., 100.]);
        assert!(aim::samples(&mut ph, None, id.0, eye, None).is_empty());
        ph.world.remove_ragdoll(5411);
        ph.world.update_queries();
    }
    app.world_mut().resource_mut::<ScriptState>().rt.as_mut().unwrap().game.gaps.interaction_disabled.insert(id);
    point_at(&mut app, at);
    assert!(app.world().resource::<Target>().0.is_none());
    app.world_mut().resource_mut::<ScriptState>().rt.as_mut().unwrap().game.gaps.interaction_disabled.remove(&id);
    app.world_mut().resource_mut::<SimState>().world.set_enabled(id, false).unwrap();
    point_at(&mut app, at);
    assert!(app.world().resource::<Target>().0.is_none());
    let legacy = scene(&[]);
    assert!(!aim::assisted_target(legacy.world().resource::<SimState>(), 0x30c));
}
