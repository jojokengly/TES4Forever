use super::*;

#[test]
fn t147b_installed_trigger_actors() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let mut dir = std::path::PathBuf::from(root);
    if !dir.join("Oblivion.esm").exists() {
        dir.push("Data");
    }
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let names = ["Oblivion.esm", "DLCShiveringIsles.esp"];
    let files = Box::leak(Box::new(names.map(|n| fnv_esm::Plugin::open(&dir.join(n)).unwrap())));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
    let schema = Box::leak(Box::new(fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap()));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets = nvf_assets::GameData::open_for_plugins(&dir, &names, &schemas.join("nif")).unwrap();
    let mut sc = crate::script::ScriptState::over_plugins(files);
    let rt = sc.rt.as_mut().unwrap();
    assert!(rt.game.is_oblivion());
    let phys = PhysState::default();
    let far = Capsule { feet: [1e6; 3], radius: 16., height: 110. };
    for id in [0x8ef4e, 0x79125, 0x4fb4e] {
        let r = FormId(id);
        let c = rt.game.cell_of(r).unwrap();
        rt.game.set_loaded([c].into_iter().collect());
        rt.game.world.set_enabled(r, true).unwrap();
        let play = PlayWorld(crate::PlayData {
            lo,
            schema,
            index,
            world: 60,
            interior: Some(c.0),
            eye: far.feet,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        });
        update(rt, &play, &phys, Some(&assets), Some(far), false);
        let at = rt.triggers.shapes_of(r).expect("model trigger")[0].pos;
        let base = if id == 0x79125 { FormId(0x1e649) } else { FormId::PLAYER_BASE };
        let a = rt.game.world.place(base, Some(c), at, [0.; 3], 1).unwrap();
        let prop = rt.game.world.place(FormId(0x8ef4d), Some(c), at, [0.; 3], 1).unwrap();
        assert!(!actors(rt, &phys, far).iter().any(|x| x.0 == prop));
        assert!(actors(rt, &phys, far).iter().any(|x| x.0 == a), "created actor {a} absent for {r}");
        update(rt, &play, &phys, Some(&assets), Some(far), false);
        assert!(rt.triggers.inside.contains(&(r, a)));
        let key = fnv_game::game::InstKey::Ref { reference: r };
        let unit = rt.game.data.script(rt.game.ref_script(r).unwrap()).unwrap();
        if id == 0x8ef4e {
            assert_eq!(rt.game.var(key, unit.var_index("myTrigger").unwrap()).as_form(), Some(a.0));
        }
        if id == 0x79125 {
            assert_eq!(rt.game.var(key, unit.var_index("GrummitesSmash").unwrap()).num(), 1.);
        }
        let saved = inside_to_save(&rt.triggers.inside);
        assert_eq!(inside_from_save(&saved), rt.triggers.inside);
        let here = Capsule { feet: at, ..far };
        update(rt, &play, &phys, Some(&assets), Some(here), false);
        assert!(rt.triggers.inside.contains(&(r, FormId::PLAYER_REF)));
        rt.game.extra.entry(a).or_default().dead = true;
        update(rt, &play, &phys, Some(&assets), Some(far), false);
        assert!(!rt.triggers.inside.contains(&(r, a)));
        rt.game.extra.entry(a).or_default().dead = false;
        update(rt, &play, &phys, Some(&assets), Some(far), false);
        assert!(rt.triggers.inside.contains(&(r, a)));
        rt.game.world.set_enabled(a, false).unwrap();
        update(rt, &play, &phys, Some(&assets), Some(far), false);
        assert!(!rt.triggers.inside.contains(&(r, a)));
    }
}
