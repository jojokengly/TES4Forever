use super::*;
use crate::scroll::start_targeted_scroll;
use nvf_play::phys::PhysState;
fn reload(g: &Game<'static>) -> Game<'static> {
    use fnv_game::snapshot_serde::{save_body_from_slice, save_body_to_vec};
    let mut body = fnv_save::SaveBody::new(g.snapshot(), Default::default());
    body.game_kind = fnv_save::SaveGameKind::Oblivion;
    let saved = save_body_from_slice(&save_body_to_vec(&body).unwrap()).unwrap();
    let world =
        fnv_sim::World::restore(g.world.forms, g.world.placed, &g.world.snapshot()).unwrap();
    Game::restore(g.data, world, Default::default(), &saved.game).unwrap()
}

fn installed(f: impl FnOnce(&mut World, &fnv_esm::LoadOrder<'_>, &std::path::Path)) {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = std::path::Path::new(&root).join("Data");
    let plugins = [fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let mut state = ScriptState::over_plugins(&plugins);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.new_game();
    let mut runtime = OblivionMagicRuntime::default();
    runtime.ensure_loaded(&lo);
    f(&mut scene(state, runtime), &lo, &dir);
}

#[test]
fn t141b_installed_take_all_and_reload() {
    use nvf_play::menu::model::{Command, MenuModel};
    installed(|w, _, _| {
        game(w, |g| {
            let chest = FormId(0x70253);
            let item = FormId(0x8874);
            let player = FormId::PLAYER_REF;
            let stock = g.world.forms.entries(FormId(0x70247)).unwrap().to_vec();
            assert_eq!(stock.len(), 10);
            let before: Vec<_> = stock
                .iter()
                .map(|e| {
                    assert_eq!(e.count, 1);
                    assert_eq!(g.world.item_count(chest, e.item).unwrap(), e.count);
                    g.world.item_count(player, e.item).unwrap()
                })
                .collect();
            assert_eq!(g.world.item_count(chest, item).unwrap(), 1);
            let mut m = MenuModel::open_container(&mut g.world, chest).unwrap();
            assert!(m.apply(&mut g.world, Command::TakeAll).changed);
            let mut saved = reload(g);
            assert_eq!(saved.world.item_count(chest, item).unwrap(), 0);
            for (e, n) in stock.iter().zip(before) {
                assert_eq!(saved.world.item_count(chest, e.item).unwrap(), 0);
                assert_eq!(saved.world.item_count(player, e.item).unwrap(), n + 1);
            }
        })
    });
}

#[test]
fn t141b_installed_column_sequence() {
    use nvf_play::phys::{cells::PhysCell, LoadCtx};
    installed(|w, _, dir| {
        let target = FormId(0x4cde9);
        let q = FormId(0x35f28);
        let pc = FormId::PLAYER_REF;
        let cell = game(w, |g| {
            let c = g.cell_of(target).unwrap();
            g.world.get(pc).unwrap().cell = Some(c);
            g.set_loaded([c].into_iter().collect());
            g.start_quest(q);
            g.set_stage(q, 37);
            c
        });
        aim_scene(w, target);
        let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        nvf_assets::data::set_oblivion_game(true);
        let names = ["Oblivion.esm"];
        let plugins = Box::leak(Box::new([
            fnv_esm::Plugin::open(&dir.join(names[0])).unwrap()
        ]));
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
        let schema = Box::leak(Box::new(
            fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
        ));
        let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        let assets =
            nvf_assets::GameData::open_for_plugins(dir, &names, &schemas.join("nif")).unwrap();
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world: 60,
            interior: Some(cell.0),
            eye: [0.; 3],
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        let ctx = LoadCtx {
            d: &play,
            sim: w.resource::<SimState>(),
            data: Some(&assets),
        };
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.reset(nvf_play::phys::cells::Space::Interior(cell.0));
        phys.load(&ctx, PhysCell::Interior(cell.0));
        phys.world.update_queries();
        let (lo, hi) = phys.world.ref_collision_box(target.0).unwrap();
        let feet = [
            lo[0] - 64.,
            (lo[1] + hi[1]) * 0.5,
            (lo[2] + hi[2]) * 0.5 - 96.,
        ];
        w.insert_resource(phys);
        {
            // The other installed object is a *different* script, which returns immediately at stage >= 40.
            let other = FormId(0x35f25);
            let (lo, hi) = w
                .resource::<PhysState>()
                .world
                .ref_collision_box(other.0)
                .unwrap();
            let feet = [
                lo[0] - 48.,
                (lo[1] + hi[1]) * 0.5,
                (lo[2] + hi[2]) * 0.5 - 96.,
            ];
            let view = w.resource_mut::<nvf_play::player::Player>().into_inner();
            view.feet = feet;
            view.heading = std::f32::consts::FRAC_PI_2;
            view.pitch = 0.;
            let fire = FormId(0x888be);
            game(w, |g| {
                g.world.get(pc).unwrap().pos = feet;
                g.world.add_item(pc, fire, 1).unwrap();
            });
            assert!(crate::scroll::start_scroll(w, fire, None).unwrap());
            fly(w).unwrap();
            assert_eq!(
                game(w, |g| g
                    .var(fnv_game::InstKey::Ref { reference: other }, 1)
                    .num()),
                1.
            );
        }
        w.resource_mut::<nvf_play::player::Player>().feet = feet;
        game(w, |g| g.world.get(pc).unwrap().pos = feet);
        for (i, id) in [0x888be, 0x888eb, 0x88883, 0x8874].into_iter().enumerate() {
            let book = FormId(id);
            game(w, |g| g.world.add_item(pc, book, 1).unwrap());
            if start_targeted_scroll(w, book, target).unwrap() {
                fly(w).unwrap();
            }
            game(w, |g| {
                if i == 1 {
                    *g = reload(g);
                }
                assert_eq!(
                    g.var(fnv_game::InstKey::Ref { reference: target }, 1).num(),
                    (i + 1) as f64
                );
                assert_eq!(
                    g.var(fnv_game::InstKey::Ref { reference: target }, 3).num(),
                    0.
                );
            });
        }
        assert_eq!(game(w, |g| g.quest_state(q).stage()), 40);
    });
}

fn synthetic(id: u32, patch: bool, scripted: bool) -> (World, FormId, FormId) {
    use super::super::{
        cstr, glob_rec, refr_rec, scpt_rec, sub, tes4_grup, tes4_plugin, tes4_rec, SynthCompileEnv,
    };
    let table = fnv_script::FunctionTable::load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/script/functions.json"),
    )
    .unwrap();
    let env = SynthCompileEnv(vec![
        ("CHRM".into(), id + 4, *b"MGEF"),
        ("Marks".into(), id + 8, *b"GLOB"),
    ]);
    let scpt=scpt_rec(id+7,"Echo","scn Echo\nbegin OnMagicEffectHit CHRM\nset Marks to Marks + 1\nreturn\nend\nbegin OnMagicEffectHit\nset Marks to Marks + 10\nend\n",&table,&env);
    let ench = |sig: &[u8; 4]| {
        let mut e = [0; 24];
        e[..4].copy_from_slice(sig);
        e[4] = 3;
        e[16] = 2;
        tes4_rec(
            b"ENCH",
            id + 1,
            &[sub(b"ENIT", &[0; 16]), sub(b"EFID", sig), sub(b"EFIT", &e)].concat(),
        )
    };
    let cont = |counts: &[i32]| {
        let mut b = sub(b"EDID", b"Stores\0");
        for (i, c) in counts.iter().enumerate() {
            b.extend(sub(
                b"CNTO",
                &[(id + 20 + i as u32).to_le_bytes(), c.to_le_bytes()].concat(),
            ));
        }
        tes4_rec(b"CONT", id + 10, &b)
    };
    let mut base = sub(b"FULL", &cstr(if patch { "Autel" } else { "Spiegel" }));
    if scripted {
        base.extend(sub(b"SCRI", &(id + 7).to_le_bytes()));
    }
    let mut flags = [0; 10];
    flags[0] = 1;
    let cell = id + 2;
    let mut plugins = vec![tes4_plugin(
        "Test.esm",
        &[
            (b"SCPT", scpt),
            (b"GLOB", glob_rec(id + 8, "Marks")),
            (b"ACTI", tes4_rec(b"ACTI", id + 5, &base)),
            (
                b"MGEF",
                ["CHRM", "FIDG"]
                    .iter()
                    .enumerate()
                    .flat_map(|(i, s)| {
                        tes4_rec(
                            b"MGEF",
                            id + 4 + i as u32 * 2,
                            &[sub(b"EDID", &cstr(s)), sub(b"DATA", &[0; 64])].concat(),
                        )
                    })
                    .collect(),
            ),
            (b"ENCH", ench(b"CHRM")),
            (b"SPEL", {
                let mut e = [0; 24];
                e[..4].copy_from_slice(b"CHRM");
                e[4] = 3;
                e[8] = 5;
                e[16] = 2;
                tes4_rec(
                    b"SPEL",
                    id + 9,
                    &[
                        sub(b"EDID", b"EchoPulse\0"),
                        sub(b"SPIT", &[0; 16]),
                        sub(b"EFID", b"CHRM"),
                        sub(b"EFIT", &e),
                    ]
                    .concat(),
                )
            }),
            (b"CONT", cont(&[-1, -3, 0, 2, i32::MIN])),
            (
                b"MISC",
                (20..25)
                    .flat_map(|i| {
                        tes4_rec(
                            b"MISC",
                            id + i,
                            &[
                                sub(b"EDID", &cstr(&format!("Token{i}"))),
                                sub(b"DATA", &[0; 8]),
                            ]
                            .concat(),
                        )
                    })
                    .collect(),
            ),
            (
                b"BOOK",
                tes4_rec(
                    b"BOOK",
                    id,
                    &[
                        sub(b"EDID", b"Leaf\0"),
                        sub(b"DATA", &flags),
                        sub(b"ENAM", &(id + 1).to_le_bytes()),
                    ]
                    .concat(),
                ),
            ),
            (
                b"NPC_",
                tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Hero\0")),
            ),
            (
                b"CELL",
                [
                    tes4_rec(b"CELL", cell, &sub(b"EDID", b"Room\0")),
                    tes4_grup(
                        cell.to_le_bytes(),
                        6,
                        &tes4_grup(
                            cell.to_le_bytes(),
                            8,
                            &[
                                refr_rec(b"REFR", id + 3, "Stone", id + 5, [80., 0., 0.]),
                                refr_rec(b"REFR", id + 11, "StoresRef", id + 10, [0., 80., 0.]),
                                refr_rec(
                                    b"ACHR",
                                    FormId::PLAYER_REF.0,
                                    "Player",
                                    FormId::PLAYER_BASE.0,
                                    [0.; 3],
                                ),
                            ]
                            .concat(),
                        ),
                    ),
                ]
                .concat(),
            ),
        ],
    )];
    if patch {
        let mut bytes = tes4_rec(
            b"TES4",
            0,
            &[
                sub(b"HEDR", &[0; 12]),
                sub(b"MAST", b"Test.esm\0"),
                sub(b"DATA", &[0; 8]),
            ]
            .concat(),
        );
        bytes.extend(tes4_grup(*b"ENCH", 0, &ench(b"FIDG")));
        bytes.extend(tes4_grup(*b"CONT", 0, &cont(&[5])));
        plugins.push(fnv_esm::Plugin::parse(&bytes, "Revision.esp".into()).unwrap());
    }
    let mut state = ScriptState::over_plugins(&plugins);
    let g = &mut state.rt.as_mut().unwrap().game;
    g.player.oblivion.get_or_insert_default().health = 50.;
    g.player_entered(Some(FormId(cell)));
    g.world.add_item(FormId::PLAYER_REF, FormId(id), 2).unwrap();
    let mut runtime = OblivionMagicRuntime::default();
    runtime.ensure_loaded(&fnv_esm::LoadOrder::new(&plugins).unwrap());
    let mut w = scene(state, runtime);
    aim_scene(&mut w, FormId(id + 3));
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    assert!(phys.world.add_static_box(id + 3, [80., 0., 96.], [10.; 3]));
    phys.world.update_queries();
    w.insert_resource(phys);
    (w, FormId(id), FormId(id + 3))
}

#[test]
fn t141b_remapped_cnto() {
    for (id, patch, expected) in [
        (0x3030, false, [1, 3, 0, 2, 0]),
        (0x5050, true, [5, 0, 0, 0, 0]),
    ] {
        let (mut w, _, _) = synthetic(id, patch, true);
        game(&mut w, |g| {
            for (i, n) in expected.into_iter().enumerate() {
                assert_eq!(
                    g.world
                        .item_count(FormId(id + 11), FormId(id + 20 + i as u32))
                        .unwrap(),
                    n
                );
            }
        });
    }
}
#[test]
fn t141b_remapped_world_effect_and_barrier() {
    for (id, patch, scripted, expected) in [
        (0x3130, false, true, 1.),
        (0x5130, true, true, 10.),
        (0x6140, false, false, 0.),
    ] {
        let (mut w, book, target) = synthetic(id, patch, scripted);
        assert!(start_targeted_scroll(&mut w, book, target).unwrap());
        fly(&mut w).unwrap();
        assert_eq!(
            game(&mut w, |g| g.world.global(FormId(id + 8)).unwrap()),
            expected
        );
        assert!(start_targeted_scroll(&mut w, book, target).unwrap());
        barrier(&mut w);
        assert!(fly(&mut w).is_err());
        assert_eq!(
            game(&mut w, |g| g.world.global(FormId(id + 8)).unwrap()),
            expected
        );
    }
}

#[test]
fn t141b_area_spell_on_scenery_dispatches_once() {
    use crate::oblivion_magic::{cast_oblivion_spell, OblivionMagicProjectileSpawn};
    let id = 0x4300;
    let (mut w, _, _) = synthetic(id, false, true);
    w.resource_scope(|w, mut rt: Mut<OblivionMagicRuntime>| {
        let spell = rt.data.as_ref().unwrap().spells[&FormId(id + 9)].clone();
        let mut ch = crate::oblivion_magic::tests::make_runtime().1;
        let (_, events) = cast_oblivion_spell(
            &mut rt,
            &mut ch,
            &spell,
            fnv_combat::oblivion::AnimPerspective::FirstPerson,
            [0., 0., 96.],
            [1., 0., 0.],
            1.,
            None,
            None,
            0.,
            1.,
        )
        .unwrap();
        let spawn: &OblivionMagicProjectileSpawn = &events.projectile_spawns[0];
        assert!(spawn.area_radius > 0.);
        assert_eq!(game(w, |g| g.world.global(FormId(id + 8)).unwrap()), 0.);
    });
    for _ in 0..15 {
        flight_tick(&mut w);
    }
    assert_eq!(
        game(&mut w, |g| g.world.global(FormId(id + 8)).unwrap()),
        1.
    );
}

#[test]
fn t141b_missing_range_and_obstructed_aim_spend_nothing() {
    let (mut w, book, target) = synthetic(0x4100, false, true);
    assert!(start_targeted_scroll(&mut w, book, FormId(0x4900)).is_err());
    w.resource_mut::<nvf_play::player::Player>().feet = [-50000., 0., 0.];
    assert!(start_targeted_scroll(&mut w, book, target).is_err());
    w.resource_mut::<nvf_play::player::Player>().feet = [0.; 3];
    barrier(&mut w);
    assert!(start_targeted_scroll(&mut w, book, target).is_err());
    assert_eq!(count(&mut w, book), 2);
}

#[test]
fn t141b_touch_requires_live_surface_within_reach() {
    let id = 0x6300;
    let (mut w, book, target) = synthetic(id, false, true);
    let mut magic = w.resource_mut::<OblivionMagicRuntime>();
    magic
        .data_mut()
        .unwrap()
        .enchantments
        .get_mut(&FormId(id + 1))
        .unwrap()
        .effects[0]
        .delivery = CastDelivery::OnTouch;
    w.resource_mut::<nvf_play::player::Player>().feet = [-300., 0., 0.];
    assert!(cast_touch_scroll(&mut w, book, target).is_err());
    let view = w.resource_mut::<nvf_play::player::Player>().into_inner();
    view.feet = [0.; 3];
    view.heading = std::f32::consts::FRAC_PI_2;
    assert!(!crate::scroll::start_scroll(&mut w, book, None).unwrap());
    assert_eq!(
        game(&mut w, |g| g.world.global(FormId(id + 8)).unwrap()),
        1.
    );
    barrier(&mut w);
    assert!(cast_touch_scroll(&mut w, book, target).is_err());
    assert_eq!(count(&mut w, book), 1);
    assert_eq!(
        game(&mut w, |g| g.world.global(FormId(id + 8)).unwrap()),
        1.
    );
}
