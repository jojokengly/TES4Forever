use super::{cstr, refr_rec, sub, tes4_grup, tes4_plugin, tes4_rec};
use crate::oblivion_combat::{
    decode_tes4_weapon,
    tests::{melee_app, swing},
    OblivionCombatState,
};
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_play::{
    combat::{CombatStats, HitFeedback},
    control::Crosshair,
    hitvol::HitVolumes,
    phys::PhysState,
    player::Player,
    script::{with_world, ScriptState},
    sim::SimState,
};

fn records(b: u32, label: &str, short: bool) -> Vec<fnv_esm::Plugin> {
    let weapon = |reach: f32| {
        let mut data = [0; 30];
        data[4..8].copy_from_slice(&1f32.to_le_bytes());
        data[8..12].copy_from_slice(&reach.to_le_bytes());
        data[20] = 100;
        data[28] = 12;
        tes4_rec(
            b"WEAP",
            b,
            &[sub(b"FULL", &cstr(label)), sub(b"DATA", &data)].concat(),
        )
    };
    let mut plugins = vec![tes4_plugin(
        "Contest.esm",
        &[
            (b"WEAP", weapon(1.)),
            (
                b"NPC_",
                [
                    tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", b"Hero\0")),
                    tes4_rec(b"NPC_", b + 1, &sub(b"FULL", &cstr(label))),
                ]
                .concat(),
            ),
            (
                b"CELL",
                [
                    tes4_rec(b"CELL", b + 2, &sub(b"DATA", &[1])),
                    tes4_grup(
                        (b + 2).to_le_bytes(),
                        6,
                        &tes4_grup(
                            (b + 2).to_le_bytes(),
                            8,
                            &[
                                refr_rec(b"ACHR", b + 3, "Rival", b + 1, [0., 44., 0.]),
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
    if short {
        let mut bytes = tes4_rec(
            b"TES4",
            0,
            &[
                sub(b"HEDR", &[0; 12]),
                sub(b"MAST", b"Contest.esm\0"),
                sub(b"DATA", &[0; 8]),
            ]
            .concat(),
        );
        bytes.extend(tes4_grup(*b"WEAP", 0, &weapon(0.6)));
        plugins.push(fnv_esm::Plugin::parse(&bytes, "Change.esp".into()).unwrap());
    }
    plugins
}

fn damages(
    plugins: &[fnv_esm::Plugin],
    weapon: FormId,
    target: FormId,
    y: f32,
    shoulder: f32,
    body: bool,
    wall: bool,
) -> bool {
    contact(plugins, weapon, target, y, shoulder, body, wall, None)
}

#[allow(clippy::too_many_arguments)]
fn contact(
    plugins: &[fnv_esm::Plugin],
    weapon: FormId,
    target: FormId,
    y: f32,
    shoulder: f32,
    body: bool,
    wall: bool,
    fallen: Option<FormId>,
) -> bool {
    let lo = fnv_esm::LoadOrder::new(plugins).unwrap();
    let (kind, _, reach, damage, _, material, _) = decode_tes4_weapon(&lo, weapon).unwrap();
    let mut script = ScriptState::over_plugins(plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    let cell = g.cell_of(target).unwrap();
    g.set_loaded([cell].into_iter().collect());
    let feet = [0., y, 0.];
    g.world.get(target).unwrap().pos = feet;
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    g.world.set_enabled(target, true).unwrap();
    let before = g.health_now_and_full(target).0;
    assert!(before > 0.);
    let forms = g.world.forms;
    let refs = g.world.placed;
    let world = std::mem::replace(
        &mut g.world,
        fnv_sim::World::new(forms, refs, Default::default()),
    );
    let mut app = melee_app(true, true, false, target);
    app.insert_resource(SimState { forms, refs, world })
        .insert_resource(script)
        .init_resource::<CombatStats>()
        .init_resource::<HitFeedback>();
    let mut state = app.world_mut().resource_mut::<OblivionCombatState>();
    state.weapon_reach_mult = reach;
    let w = state.weapon.as_mut().unwrap();
    w.form_id = weapon;
    w.kind = kind;
    w.base_damage = damage;
    w.material = material;
    app.world_mut().resource_mut::<HitVolumes>().living = vec![(target.0, feet)];
    let mut phys = app.world_mut().resource_mut::<PhysState>();
    phys.world.set_standalone_hit_volumes(true);
    if body {
        phys.world
            .add_character(target.0, nvf_play::phys::npc_params(Some(128.)), feet);
    }
    phys.actor_heights.insert(target.0, 128.);
    phys.world.set_actor_volume(
        target.0,
        fnv_phys::HitVolume {
            feet,
            radius: 18.,
            height: 128.,
            dead: false,
        },
    );
    if let Some(other) = fallen {
        phys.world.set_actor_volume(other.0, fnv_phys::HitVolume {
            feet: [0., y * 0.4, 0.], radius: 24., height: 128., dead: true,
        });
    }
    if wall {
        assert!(phys
            .world
            .add_static_box(99, [0., y * 0.5, 80.], [60., 1., 80.]));
    }
    phys.world.update_queries();
    let at = phys.world.actor_aim_point(target.0).unwrap();
    let mut player = app.world_mut().resource_mut::<Player>();
    let eye = player.eye();
    let cross = Crosshair {
        camera: eye,
        pivot: eye,
        dir: [0., 1., 0.],
        shoulder: [shoulder, -10.],
    };
    let (heading, pitch) = Crosshair::aim_at((shoulder != 0.).then_some(&cross), eye, at);
    player.heading = if y < 0. { 0. } else { heading };
    player.pitch = pitch;
    swing(&mut app);
    let mut script = app.world_mut().remove_resource::<ScriptState>().unwrap();
    let mut sim = app.world_mut().resource_mut::<SimState>();
    let after = with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
        rt.game.health_now_and_full(target).0
    });
    after < before
}

#[test]
fn t64_touching_swing_damages() {
    for (b, label) in [(6400, "Contestant"), (9400, "Duelista")] {
        let plugins = records(b, label, true);
        assert!(damages(
            &plugins,
            FormId(b),
            FormId(b + 3),
            44.,
            40.,
            false,
            false
        ));
        assert!(damages(
            &plugins,
            FormId(b),
            FormId(b + 3),
            44.,
            0.,
            true,
            false
        ));
    }
}

#[test]
fn t64_installed_short_weapon() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    assert!(damages(
        &plugins,
        FormId(0x22ba8),
        FormId(0x2df7b),
        44.,
        40.,
        false,
        false
    ));
}

#[test]
fn t64_obstruction_facing_and_reach() {
    let b = 8200;
    let hit = |y, short, wall| {
        damages(
            &records(b, "Épée", short),
            FormId(b),
            FormId(b + 3),
            y,
            40.,
            true,
            wall,
        )
    };
    assert!(hit(0., true, false));
    assert!(hit(10., true, false));
    assert!(!hit(-10., true, false));
    // Even when the origin is inside the damage volume, a partition
    // between eye and body must stop the contact.
    assert!(!hit(10., true, true));
    assert!(!hit(44., true, true));
    assert!(!hit(-44., true, false));
    assert!(!hit(160., false, false));
    assert!(!hit(90., true, false));
    assert!(hit(90., false, false));
}

#[test]
fn t64_only_the_matching_proxy_is_transparent() {
    use crate::oblivion_combat::detect_melee_target;
    let mut physics = PhysState::default();
    physics.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    let id = 7210;
    let mut alive = HitVolumes::default();
    let feet = [0., 44., 0.];
    alive.living.push((id, feet));
    let eye = [0., 0., 64.];
    let aim = [0., 1., 0.];
    let find = |physics: &mut PhysState| {
        detect_melee_target(eye, aim, 36., Some(physics), Some(&alive), None, None)
    };
    // No reach extension without a measured collision.
    assert!(find(&mut physics).is_none());
    let volume = fnv_phys::HitVolume {
        feet,
        radius: 18.,
        height: 128.,
        dead: false,
    };
    physics.world.set_actor_volume(id, volume);
    physics.world.add_character(id, Default::default(), feet);
    physics.world.update_queries();
    let (target, point) = find(&mut physics).unwrap();
    assert_eq!(target, FormId(id));
    assert!((point[1] - 26.).abs() < 0.1);
    physics
        .world
        .add_character(id + 1, Default::default(), [0., 24., 0.]);
    physics.world.update_queries();
    assert!(find(&mut physics).is_none());
}

#[test]
fn t64_eye_at_volume_center() {
    use crate::oblivion_combat::detect_melee_target;
    let mut app = melee_app(false, true, false, FormId(7300));
    let mut phys = app.world_mut().resource_mut::<PhysState>();
    let mut alive = HitVolumes::default();
    alive.living.push((7300, [0.; 3]));
    phys.world.set_actor_volume(
        7300,
        fnv_phys::HitVolume {
            feet: [0.; 3],
            radius: 18.,
            height: 128.,
            dead: false,
        },
    );
    phys.world.add_character(7300, Default::default(), [0.; 3]);
    phys.world.update_queries();
    let eye = [0., 0., 64.];
    let hit = detect_melee_target(
        eye,
        [0., 1., 0.],
        66.,
        Some(&mut phys),
        Some(&alive),
        None,
        None,
    );
    assert_eq!(hit, Some((FormId(7300), eye)));
}

#[test]
fn t129_corpse_does_not_shield_or_extend_reach() {
    for (id, name) in [(3500, "Rival"), (9250, "Combattant")] {
        let hit = |y, short, wall| {
            contact(
                &records(id, name, short),
                FormId(id),
                FormId(id + 3),
                y,
                0.,
                false,
                wall,
                Some(FormId(id + 4)),
            )
        };
        assert!(hit(90., false, false));
        assert!(!hit(90., true, false));
        assert!(!hit(90., false, true));
        assert!(!hit(165., false, false));
    }
}

#[test]
fn t129_installed_silver() {
    use crate::oblivion_combat::{apply_normal_weapon_defense, base_resist_normal_weapons_pct};
    use fnv_combat::oblivion::OblivionWeaponMaterial;
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let weapon = FormId(0x2521f);
    let (kind, _, _, _, _, material, _) = decode_tes4_weapon(&lo, weapon).unwrap();
    assert_eq!(material, OblivionWeaponMaterial::Silver);
    let resistance = base_resist_normal_weapons_pct(&lo, FormId(0x855a2));
    assert!(resistance >= 100.);
    assert!(
        apply_normal_weapon_defense(
            10.,
            false,
            resistance,
            OblivionWeaponMaterial::Normal,
            kind,
            0
        )
        .1
    );
    assert!(!apply_normal_weapon_defense(10., false, resistance, material, kind, 0).1);
    for (id, range) in [(0x1d41b, 64.), (0x1d41c, 104.)] {
        assert!(contact(
            &plugins,
            weapon,
            FormId(id),
            range,
            0.,
            false,
            false,
            Some(FormId(0x1d41a))
        ));
    }
}

#[test]
fn t133_mounted_melee_skips_mount_and_corpse_hit_proxy() {
    use crate::oblivion_combat::detect_melee_target;
    nvf_assets::data::set_oblivion_game(true);
    let (mount, corpse, enemy) = (8801u32, 8802u32, 8803u32);
    let mut script = ScriptState::over_plugins(&[]);
    let eye = [0., 0., 64.];
    let aim = [0., 1., 0.];
    let mk_phys = || {
        let mut p = PhysState::default();
        p.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        p.world.set_standalone_hit_volumes(true);
        p
    };

    // 1. 3-ray arc path: mount (Actor + Character) and fallen corpse (DEAD_BIP) in front of live enemy.
    let mut arc_phys = mk_phys();
    arc_phys.world.set_actor_volume(
        mount,
        fnv_phys::HitVolume { feet: [0., 22., 0.], radius: 18., height: 128., dead: false },
    );
    arc_phys.world.add_character(mount, Default::default(), [0., 22., 0.]);
    arc_phys.world.set_actor_volume(
        corpse,
        fnv_phys::HitVolume { feet: [0., 50., 0.], radius: 22., height: 128., dead: true },
    );
    arc_phys.world.set_actor_volume(
        enemy,
        fnv_phys::HitVolume { feet: [0., 92., 0.], radius: 18., height: 128., dead: false },
    );
    arc_phys.world.update_queries();
    let mut arc_alive = HitVolumes::default();
    arc_alive.living.push((mount, [0., 22., 0.]));
    arc_alive.living.push((enemy, [0., 92., 0.]));

    {
        let g = &mut script.rt.as_mut().unwrap().game;
        g.oblivion_scripts.riding_horse = true;
        g.other.drivables.horses.mounted = Some(FormId(mount));
    }
    let game = &script.rt.as_ref().unwrap().game;
    let arc_only = detect_melee_target(eye, aim, 110., Some(&mut arc_phys), None, None, Some(game));
    assert_eq!(arc_only.map(|(id, _)| id), Some(FormId(enemy)));
    let hit = detect_melee_target(
        eye,
        aim,
        110.,
        Some(&mut arc_phys),
        Some(&arc_alive),
        None,
        Some(game),
    );
    assert_eq!(hit.map(|(id, _)| id), Some(FormId(enemy)));

    // 2. Fallback cone path: off-axis live enemy outside +-14 deg rays, behind both mount and corpse.
    let mut cone_phys = mk_phys();
    cone_phys.world.set_actor_volume(
        mount,
        fnv_phys::HitVolume { feet: [0., 18., 0.], radius: 18., height: 128., dead: false },
    );
    cone_phys.world.add_character(mount, Default::default(), [0., 18., 0.]);
    cone_phys.world.set_actor_volume(
        corpse,
        fnv_phys::HitVolume { feet: [24., 42., 0.], radius: 18., height: 128., dead: true },
    );
    cone_phys.world.set_actor_volume(
        enemy,
        fnv_phys::HitVolume { feet: [48., 84., 0.], radius: 18., height: 128., dead: false },
    );
    cone_phys.world.update_queries();
    let mut alive = HitVolumes::default();
    alive.living.push((mount, [0., 18., 0.]));
    alive.living.push((enemy, [48., 84., 0.]));
    let cone_hit = detect_melee_target(
        eye,
        aim,
        110.,
        Some(&mut cone_phys),
        Some(&alive),
        None,
        Some(game),
    );
    assert_eq!(cone_hit.map(|(id, _)| id), Some(FormId(enemy)));

    // 3. Negative controls: another mount ID or dismounted must still hit `mount`, not skip it.
    {
        let g = &mut script.rt.as_mut().unwrap().game;
        g.other.drivables.horses.mounted = Some(FormId(mount + 100));
    }
    let other_hit = detect_melee_target(
        eye,
        aim,
        110.,
        Some(&mut arc_phys),
        Some(&arc_alive),
        None,
        Some(&script.rt.as_ref().unwrap().game),
    );
    assert_eq!(other_hit.map(|(id, _)| id), Some(FormId(mount)));

    {
        let g = &mut script.rt.as_mut().unwrap().game;
        g.oblivion_scripts.riding_horse = false;
        g.other.drivables.horses.mounted = None;
    }
    let foot_hit = detect_melee_target(
        eye,
        aim,
        110.,
        Some(&mut arc_phys),
        Some(&arc_alive),
        None,
        Some(&script.rt.as_ref().unwrap().game),
    );
    assert_eq!(foot_hit.map(|(id, _)| id), Some(FormId(mount)));

    // 4. Negative control: solid wall behind the corpse still blocks a mounted strike.
    {
        let g = &mut script.rt.as_mut().unwrap().game;
        g.oblivion_scripts.riding_horse = true;
        g.other.drivables.horses.mounted = Some(FormId(mount));
    }
    assert!(arc_phys.world.add_static_box(99, [0., 70., 64.], [60., 1., 80.]));
    arc_phys.world.update_queries();
    let blocked = detect_melee_target(
        eye,
        aim,
        110.,
        Some(&mut arc_phys),
        Some(&arc_alive),
        None,
        Some(&script.rt.as_ref().unwrap().game),
    );
    assert!(blocked.is_none());
}

#[path = "melee_contact_tests/t146d_tests.rs"]
mod t146d_tests;
