use super::*;
use fnv_sim::world::TemporarySceneBase;

fn notify(app: &mut App, id: FormId) {
    app.world_mut().write_message(RefChanged::new(id.0));
    app.update();
}

fn scene(d: PlayData, sim: SimState, p: PhysState) -> App {
    let mut app = App::new();
    app.insert_resource(PlayWorld(d))
        .insert_resource(sim)
        .insert_resource(p)
        .init_resource::<Time>()
        .init_resource::<StagedPhys>()
        .add_message::<RefChanged>()
        .add_message::<crate::RefRepose>()
        .add_systems(Update, ref_changed);
    app
}

#[test]
fn t145e_installed_created_npc_does_not_pin_player() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").is_file() {
        dir.push("Data");
    }
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap()));
    let index = Box::leak(Box::new(WorldIndex::build(lo, schema)));
    let assets = nvf_assets::GameData::open_for_plugins(&dir, &["Oblivion.esm"], &schemas.join("nif")).unwrap();
    let mut sim = SimState::new_with_mod_roots(lo, schema, index, &[]);
    let cell = 0x22282;
    let d = PlayData { lo, schema, index, interior: Some(cell), ..play_data() };
    let base = sim.refs.get(FormId(0x32a17)).unwrap().base;
    let ids = [[3078.6, 9150.8, -1439.3], [3072.4, 9111.2, -1439.3]]
        .map(|at| sim.world.place(base, Some(FormId(cell)), at, [0.; 3], 1).unwrap());
    let mut p = PhysState::default();
    p.reset(Space::Interior(cell));
    p.load(&LoadCtx { d: &d, sim: &sim, data: Some(&assets) }, PhysCell::Interior(cell));
    assert!(ids.iter().all(|id| !p.has_collision(id.0)));
    p.place_player([3035., 9088., -1439.], 16., 48.).unwrap();
    let same_mesh = dropped::created_model_path(&d, &sim.world, base, 0).unwrap();
    let item = sim
        .world
        .place_temporary_scene_base(
            FormId(0xff00aa00),
            TemporarySceneBase {
                original: sim.refs.get(FormId(0x3f21f)).unwrap().base,
                model_override: Some(same_mesh),
            },
            Some(FormId(cell)),
            [3300., 9045., -1440.],
            [0.; 3],
            1,
        )
        .unwrap();
    let mut app = scene(d, sim, p);
    app.insert_resource(assets);
    for id in ids {
        notify(&mut app, id);
        notify(&mut app, id);
    }
    notify(&mut app, item);
    assert!(app.world().resource::<PhysState>().has_collision(item.0));
    app.world_mut().resource_mut::<SimState>().world.set_enabled(item, false).unwrap();
    notify(&mut app, item);
    assert!(!app.world().resource::<PhysState>().has_collision(item.0));
    app.world_mut().resource_mut::<SimState>().world.set_enabled(item, true).unwrap();
    notify(&mut app, item);
    assert!(app.world().resource::<PhysState>().has_collision(item.0));
    // Model a restored reference changing owner type with old dropped bodies still tracked.
    app.world_mut().resource_mut::<SimState>().world.get(item).unwrap().base = base;
    notify(&mut app, item);
    assert!(!app.world().resource::<PhysState>().has_collision(item.0));
    assert!(!app.world().resource::<PhysState>().ref_cell.contains_key(&item.0));
    let mut p = app.world_mut().resource_mut::<PhysState>();
    let p = &mut *p;
    let bodies = ids.map(|id| p.world.ref_bodies(id.0).len());
    let ch = p.player.as_mut().unwrap();
    for _ in 0..30 {
        p.world.move_character(ch, CharacterInput { velocity: [330.45, 83.28], ..Default::default() });
        p.world.step();
    }
    assert_eq!(bodies, [0, 0], "end feet {:?}", ch.feet);
    assert!(ch.feet[0] > 3120. && (ch.feet[2] + 1440.).abs() < 12., "{:?}", ch.feet);
    p.place_player([3035., 9088., -1439.], 16., 48.).unwrap();
    box_at(p, 0x81002, [3130., 9088., -1385.], LEVEL, object(50., Motion::Static));
    let ch = p.player.as_mut().unwrap();
    for _ in 0..30 {
        p.world.move_character(ch, CharacterInput { velocity: [330., 0.], ..Default::default() });
        p.world.step();
    }
    assert!(ch.feet[0] < 3081.);
    let mut p = app.world_mut().remove_resource::<PhysState>().unwrap();
    let ctx = LoadCtx {
        d: app.world().resource::<PlayWorld>(),
        sim: app.world().resource::<SimState>(),
        data: Some(app.world().resource::<GameData>()),
    };
    p.rebuild_moved(&ctx, ids[0].0, 100.);
    assert!(!p.has_collision(ids[0].0));
    assert!(!p.add_created(&ctx, ids[1].0));
    p.unload(PhysCell::Interior(cell));
    p.load(&ctx, PhysCell::Interior(cell));
    assert!(ids.iter().all(|id| !p.has_collision(id.0)));
}

// Real 20-byte TES4 headers and a later plugin replacing the first NPC's model.
fn plugins(tes4: bool, first: u32) -> PlayData {
    use crate::script_draw::tests::{play_over, record, sub, top};
    let group = |sig: &[u8; 4], id: u32, model: &str| {
        let mut r = record(
            sig,
            0,
            id,
            &[sub(b"EDID", format!("Voyageur{id}\0").into_bytes()), sub(b"MODL", format!("{model}\0").into_bytes())],
        );
        if !tes4 {
            return top(sig, &r);
        }
        r.drain(20..24);
        [&b"GRUP"[..], &((20 + r.len()) as u32).to_le_bytes(), sig, &[0; 8], &r].concat()
    };
    let groups = [b"NPC_", b"CREA", b"LVLN", b"LVLC", b"STAT"]
        .into_iter()
        .enumerate()
        .map(|(n, sig)| group(sig, first + n as u32, if n == 0 { "props/old.nif" } else { "props/shared.nif" }))
        .collect::<Vec<_>>();
    if !tes4 {
        return play_over(&groups).0;
    }
    let make = |name: &str, master: bool, data: Vec<u8>| {
        let mut fields = vec![sub(b"HEDR", [1f32.to_le_bytes(), 1u32.to_le_bytes(), 0x800u32.to_le_bytes()].concat())];
        if !master {
            fields.extend([sub(b"MAST", b"Routes.esm\0".to_vec()), sub(b"DATA", vec![0; 8])]);
        }
        let mut bytes = record(b"TES4", u32::from(master), 0, &fields);
        bytes.truncate(20);
        bytes.extend(fnv_esm::raw::write_subrecords(&fields));
        bytes.extend(data);
        fnv_esm::Plugin::parse(&bytes, name.into()).unwrap()
    };
    let files = Box::leak(Box::new([
        make("Routes.esm", true, groups.concat()),
        make("Patch.esp", false, group(b"NPC_", first, "props/shared.nif")),
    ]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/oblivion")).unwrap(),
    ));
    PlayData { lo, schema, ..play_data() }
}

#[test]
fn t145e_changed_actor_kinds_and_item_lifecycle() {
    let cell = fnv_codemod::phase3b::CODEMOD_INTERIOR_CELL_FORM_BASE;
    for (tes4, first) in [(true, 0xb10), (true, 0x19ab), (false, 0xb10)] {
        let d = plugins(tes4, first);
        let mut sim = SimState::new_with_mod_roots(d.lo, d.schema, d.index, &[]);
        assert_eq!(sim.forms.is_tes4, tes4);
        if tes4 {
            assert_eq!(d.lo.index[&first].len(), 2);
            assert_eq!(dropped::model_path(&d, FormId(first), 0), dropped::model_path(&d, FormId(first + 4), 0));
        }
        let mut p = PhysState::default();
        p.reset(Space::Interior(cell));
        p.load(&LoadCtx { d: &d, sim: &sim, data: None }, PhysCell::Interior(cell));
        let ids = [0, 1, 2, 3, 4]
            .map(|id| sim.world.place(FormId(first + id), Some(FormId(cell)), [34., 71., 0.], [0.; 3], 1).unwrap());
        let alias = |original| TemporarySceneBase {
            original: FormId(original),
            model_override: Some("props/shared.nif".into()),
        };
        assert!(sim
            .world
            .place_temporary_scene_base(FormId(0xff00ab01), alias(first), None, [0.; 3], [0.; 3], 1)
            .is_err());
        let item = sim
            .world
            .place_temporary_scene_base(FormId(0xff00ab02), alias(first + 4), Some(FormId(cell)), [0.; 3], [0.; 3], 1)
            .unwrap();
        let mut app = scene(d, sim, p);
        for id in ids.into_iter().chain([item]) {
            notify(&mut app, id);
            let actor = ids[..4].contains(&id);
            assert_eq!(app.world().resource::<PhysState>().ref_cell.contains_key(&id.0), !tes4 || !actor, "{id:?}");
        }
        app.world_mut().resource_mut::<SimState>().world.set_enabled(item, false).unwrap();
        notify(&mut app, item);
        assert!(!app.world().resource::<PhysState>().ref_cell.contains_key(&item.0));
        app.world_mut().resource_mut::<SimState>().world.set_deleted(ids[4], true).unwrap();
        notify(&mut app, ids[4]);
        assert!(!app.world().resource::<PhysState>().ref_cell.contains_key(&ids[4].0));
    }
}

#[test]
fn t145e_actor_owned_controller_and_ragdoll_survive_resync() {
    use fnv_collide::ragdoll::{Ragdoll, RagdollBody};
    let cell = fnv_codemod::phase3b::CODEMOD_INTERIOR_CELL_FORM_BASE;
    let d = plugins(true, 0x1720);
    let mut sim = SimState::new_with_mod_roots(d.lo, d.schema, d.index, &[]);
    let id = sim.world.place(FormId(0x1720), Some(FormId(cell)), [0.; 3], [0.; 3], 1).unwrap();
    let mut p = PhysState::default();
    p.reset(Space::Interior(cell));
    p.load(&LoadCtx { d: &d, sim: &sim, data: None }, PhysCell::Interior(cell));
    assert!(p.add_npc_in_air(id.0, [0.; 3]));
    let key = p.npcs[&id.0].ch.key();
    let mut app = scene(d, sim, p);
    notify(&mut app, id);
    {
        let mut p = app.world_mut().resource_mut::<PhysState>();
        assert_eq!(p.npcs[&id.0].ch.key(), key);
        p.remove_npc(id.0);
        let mut part = object(5., Motion::Keyframed);
        part.layer = fnv_phys::layers::BIPED;
        let body = RagdollBody {
            object: part,
            linear_damping: 0.1,
            angular_damping: 0.05,
            stored: Iso::IDENTITY,
            unit: 7.,
            inertia: None,
        };
        let ragdoll = std::sync::Arc::new(Ragdoll { bodies: vec![body], joints: vec![], problems: vec![] });
        p.world.add_ragdoll(&fnv_phys::RagdollStart {
            form_id: id.0,
            ragdoll: &ragdoll,
            scale: 1.,
            nodes: &[Iso::IDENTITY],
            velocity: [0.; 3],
            parts: &[],
            asleep: true,
        });
    }
    notify(&mut app, id);
    let p = app.world().resource::<PhysState>();
    assert!(p.world.ragdoll_nodes(id.0).is_some());
    assert!(!p.ref_cell.contains_key(&id.0));
}

#[test]
fn t147b_deleted_dynamic_actor_retires_controller() {
    let cell = fnv_codemod::phase3b::CODEMOD_INTERIOR_CELL_FORM_BASE;
    let d = plugins(true, 0x1730);
    let mut sim = SimState::new_with_mod_roots(d.lo, d.schema, d.index, &[]);
    let source = sim.world.place(FormId(0x1730), Some(FormId(cell)), [0.; 3], [0.; 3], 1).unwrap();
    let id = sim.world.place_actor_copy(source, FormId(0x1730)).unwrap();
    let mut p = PhysState::default();
    p.reset(Space::Interior(cell));
    p.load(&LoadCtx { d: &d, sim: &sim, data: None }, PhysCell::Interior(cell));
    assert!(p.add_npc_in_air(id.0, [0.; 3]));
    assert!(p.add_npc_in_air(source.0, [300., 0., 0.]));
    let mut app = scene(d, sim, p);
    notify(&mut app, id);
    assert!(app.world().resource::<PhysState>().npcs.contains_key(&id.0));
    app.world_mut().resource_mut::<SimState>().world.set_deleted(id, true).unwrap();
    notify(&mut app, id);
    notify(&mut app, id);
    let p = app.world().resource::<PhysState>();
    assert!(!p.npcs.contains_key(&id.0));
    assert!(!p.created.contains_key(&id.0));
    assert!(p.npcs.contains_key(&source.0));
}
