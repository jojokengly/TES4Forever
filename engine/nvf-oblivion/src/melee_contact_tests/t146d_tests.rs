use super::*;
use crate::oblivion_combat::{base_resist_normal_weapons_pct, detect_melee_target};
use crate::oblivion_combat::{PilotMeleeIntent, PilotStrike};
use nvf_play::control::{PlayerControl, Pov};

fn scene(plugins: Vec<fnv_esm::Plugin>, target: FormId) -> App {
    let files = Box::leak(plugins.into_boxed_slice());
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"))
            .unwrap(),
    ));
    let index = Box::leak(Box::<fnv_world::WorldIndex>::default());
    let mut sc = ScriptState::over_plugins(files);
    let g = &mut sc.rt.as_mut().unwrap().game;
    let cell = g.cell_of(target).unwrap();
    g.set_loaded([cell].into_iter().collect());
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);
    let (forms, refs) = (g.world.forms, g.world.placed);
    let world = std::mem::replace(&mut g.world, fnv_sim::World::new(forms, refs, Default::default()));
    let mut app = melee_app(true, true, false, target);
    app.insert_resource(nvf_play::PlayWorld(nvf_play::PlayData {
        lo,
        schema,
        index,
        world: 0,
        interior: Some(cell.0),
        eye: [0.; 3],
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    }))
    .insert_resource(SimState { forms, refs, world })
    .insert_resource(sc)
    .init_resource::<CombatStats>()
    .init_resource::<HitFeedback>();
    app.world_mut().resource_mut::<Player>().body_eye = Some([0., 0., 64.]);
    app
}

fn place(app: &mut App, id: FormId, y: f32) {
    let feet = [0., y, 0.];
    let mut sim = app.world_mut().resource_mut::<SimState>();
    sim.world.set_enabled(id, true).unwrap();
    sim.world.get(id).unwrap().pos = feet;
    app.world_mut().resource_mut::<HitVolumes>().living = vec![(id.0, feet)];
    let mut ph = app.world_mut().resource_mut::<PhysState>();
    ph.world.set_standalone_hit_volumes(true);
    ph.world.set_actor_volume(id.0, fnv_phys::HitVolume { feet, radius: 18., height: 128., dead: false });
    ph.world.update_queries();
}

fn equip(app: &mut App, weapon: FormId) {
    let lo = app.world().resource::<nvf_play::PlayWorld>().lo;
    let (kind, _, reach, damage, max, material, enchanted) = decode_tes4_weapon(lo, weapon).unwrap();
    let mut state = app.world_mut().resource_mut::<OblivionCombatState>();
    state.weapon_reach_mult = reach;
    state.attack_cooldown_secs = 0.;
    let w = state.weapon.as_mut().unwrap();
    w.form_id = weapon;
    w.kind = kind;
    w.base_damage = damage;
    w.material = material;
    w.enchanted = enchanted;
    w.max_health = max;
    w.condition = 1.;
}

fn hp(app: &mut App, target: FormId) -> f64 {
    let mut sc = app.world_mut().remove_resource::<ScriptState>().unwrap();
    let mut sim = app.world_mut().resource_mut::<SimState>();
    let h = with_world(sc.rt.as_mut().unwrap(), &mut sim, |rt| rt.game.health_now_and_full(target).0);
    app.insert_resource(sc);
    h
}

fn attempt(app: &mut App, target: FormId, side: f32, legacy: bool) -> f64 {
    let eye = app.world().resource::<Player>().eye();
    let at = app.world().resource::<PhysState>().world.actor_aim_point(target.0).unwrap();
    let cross = Crosshair { camera: eye, pivot: eye, dir: [0., 1., 0.], shoulder: [side, -10.] };
    let mut c = app.world_mut().resource_mut::<PlayerControl>();
    c.pov = if side == 0. { Pov::First } else { Pov::Third };
    c.crosshair = (side != 0.).then_some(cross);
    c.trigger = true;
    let old = Crosshair::aim_at(c.crosshair.as_ref(), eye, at);
    let (heading, pitch) = if legacy {
        old
    } else {
        let PilotStrike::Aim { heading, pitch, .. } = probe(app, target) else {
            panic!("no clear contact for {target}")
        };
        app.init_resource::<PilotMeleeIntent>();
        app.world_mut().resource_mut::<PilotMeleeIntent>().current = Some(target);
        (heading, pitch)
    };
    let mut player = app.world_mut().resource_mut::<Player>();
    player.heading = heading;
    player.pitch = pitch;
    let dir = player.look_dir();
    let reach = app.world().resource::<OblivionCombatState>().melee_reach();
    let mut ph = app.world_mut().remove_resource::<PhysState>().unwrap();
    let winner = detect_melee_target(
        eye,
        dir,
        reach,
        Some(&mut ph),
        Some(app.world().resource::<HitVolumes>()),
        None,
        None,
    );
    app.insert_resource(ph);
    let before = hp(app, target);
    swing(app);
    let after = hp(app, target);
    eprintln!("target={target:?} side={side} legacy={legacy} eye={eye:?} at={at:?} yaw={} pitch={} winner={winner:?} reach={reach} HP={before}->{after}",heading.to_degrees(),pitch.to_degrees());
    before - after
}

#[test]
fn t146d_close_eye_contact() {
    for (b, label, side) in [(8100, "Guard", 40.), (9100, "Gardien", -40.), (11100, "Sentinel", 0.)] {
        let id = FormId(b + 3);
        let mut app = scene(records(b, label, false), id);
        place(&mut app, id, 48.);
        equip(&mut app, FormId(b));
        if side != 0. {
            assert_eq!(attempt(&mut app, id, side, true), 0.);
            equip(&mut app, FormId(b));
        }
        assert!(attempt(&mut app, id, side, false) > 0.);
    }
}

#[test]
fn t146d_installed_melee() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
    let mut path = std::path::PathBuf::from(root);
    if !path.join("Oblivion.esm").exists() {
        path.push("Data");
    }
    let first = FormId(0x148c8);
    let mut app = scene(vec![fnv_esm::Plugin::open(&path.join("Oblivion.esm")).unwrap()], first);
    let silver = FormId(0x2521f);
    let sim = app.world().resource::<SimState>();
    let iron = sim.forms.by_edid("WeapIronLongsword").unwrap();
    let lo = app.world().resource::<nvf_play::PlayWorld>().lo;
    assert!(base_resist_normal_weapons_pct(lo, sim.base_of(first.0).unwrap()) >= 100.);
    for id in [first, FormId(0x148cb)] {
        place(&mut app, id, 48.);
        equip(&mut app, iron);
        assert_eq!(attempt(&mut app, id, 0., true), 0.);
        equip(&mut app, iron);
        assert_eq!(attempt(&mut app, id, 40., false), 0.);
        equip(&mut app, silver);
        app.world_mut()
            .resource_mut::<ScriptState>()
            .rt
            .as_mut()
            .unwrap()
            .game
            .extra
            .entry(id)
            .or_default()
            .ghost = true;
        assert_eq!(attempt(&mut app, id, 40., false), 0.);
        app.world_mut()
            .resource_mut::<ScriptState>()
            .rt
            .as_mut()
            .unwrap()
            .game
            .extra
            .entry(id)
            .or_default()
            .ghost = false;
        equip(&mut app, silver);
        assert_eq!(attempt(&mut app, id, 40., true), 0.);
        equip(&mut app, silver);
        assert!(attempt(&mut app, id, 40., false) > 0.);
        app.world_mut().resource_mut::<PhysState>().world.remove_actor_volume(id.0);
    }
}

fn probe(app: &mut App, target: FormId) -> PilotStrike {
    let mut phys = app.world_mut().remove_resource::<PhysState>().unwrap();
    let w = app.world();
    let aim = w.resource::<OblivionCombatState>().pilot_strike(
        target,
        w.resource::<Player>().eye(),
        &mut phys,
        Some(w.resource::<HitVolumes>()),
        w.resource::<SimState>(),
        w.resource::<ScriptState>(),
    );
    app.insert_resource(phys);
    aim
}

#[test]
fn t146d_range_and_occlusion() {
    for (short, expected) in [(false, true), (true, false)] {
        let mut app = scene(records(8300, "Duelliste", short), FormId(8303));
        let id = FormId(8303);
        place(&mut app, id, 94.);
        equip(&mut app, FormId(8300));
        assert_eq!(matches!(probe(&mut app, id), PilotStrike::Aim { .. }), expected);
        assert!(matches!(probe(&mut app, FormId(9999)), PilotStrike::Approach));
        // The previous rectangular range test admitted this small elevated
        // volume, but no point on it is reachable by either weapon.
        let mut ph = app.world_mut().resource_mut::<PhysState>();
        ph.world.set_actor_volume(
            id.0,
            fnv_phys::HitVolume { feet: [0., 96., 154.], height: 20., radius: 8., dead: false },
        );
        ph.world.update_queries();
        assert!(matches!(probe(&mut app, id), PilotStrike::Approach));
        place(&mut app, id, 170.);
        assert!(matches!(probe(&mut app, id), PilotStrike::Approach));
        place(&mut app, id, 48.);
        let mut sim = app.world_mut().resource_mut::<SimState>();
        sim.world.set_enabled(id, false).unwrap();
        assert!(matches!(probe(&mut app, id), PilotStrike::Approach));
        app.world_mut().resource_mut::<SimState>().world.set_enabled(id, true).unwrap();
        let mut ph = app.world_mut().resource_mut::<PhysState>();
        assert!(ph.world.add_static_box(34, [0., 23., 65.], [55., 1., 80.]));
        ph.world.update_queries();
        assert!(matches!(probe(&mut app, id), PilotStrike::Approach));
    }
}

#[test]
fn t146d_intervening_actor_cancels_release() {
    let id = FormId(8503);
    let mut app = scene(records(8500, "Viajero", false), id);
    place(&mut app, id, 90.);
    equip(&mut app, FormId(8500));
    let friend = app
        .world_mut()
        .resource_mut::<SimState>()
        .world
        .place(FormId(8501), Some(FormId(8502)), [0., 35., 0.], [0.; 3], 1)
        .unwrap();
    let before = hp(&mut app, friend);
    let foe_hp = hp(&mut app, id);
    let mut phys = app.world_mut().resource_mut::<PhysState>();
    phys.world.set_actor_volume(
        friend.0,
        fnv_phys::HitVolume { feet: [0., 35., 0.], radius: 18., height: 128., dead: false },
    );
    phys.world.update_queries();
    assert!(matches!(probe(&mut app,id),PilotStrike::Intercepted(other) if other==friend));
    // A bystander moves away, then back into the swing after the press.
    let mut phys = app.world_mut().resource_mut::<PhysState>();
    phys.world.remove_actor_volume(friend.0);
    phys.world.update_queries();
    app.world_mut().resource_mut::<SimState>().world.get(friend).unwrap().pos = [100., 35., 0.];
    let PilotStrike::Aim { heading, pitch, .. } = probe(&mut app, id) else { panic!("clear lane") };
    let mut player = app.world_mut().resource_mut::<Player>();
    player.heading = heading;
    player.pitch = pitch;
    app.init_resource::<PilotMeleeIntent>();
    app.world_mut().resource_mut::<PilotMeleeIntent>().current = Some(id);
    app.update();
    app.world_mut().resource_mut::<SimState>().world.get(friend).unwrap().pos = [0., 35., 0.];
    let mut phys = app.world_mut().resource_mut::<PhysState>();
    phys.world.set_actor_volume(
        friend.0,
        fnv_phys::HitVolume { feet: [0., 35., 0.], radius: 18., height: 128., dead: false },
    );
    phys.world.update_queries();
    app.world_mut().resource_mut::<PlayerControl>().trigger = false;
    app.update();
    assert_eq!(hp(&mut app, friend), before);
    assert_eq!(hp(&mut app, id), foe_hp);
    assert!(app.world().resource::<OblivionCombatState>().attack_cooldown_secs > 0.);
}

#[test]
fn t146d_protection_survives_cold_load() {
    let id = FormId(8703);
    let mut app = scene(records(8700, "Custode", false), id);
    place(&mut app, id, 48.);
    equip(&mut app, FormId(8700));
    let mut script = app.world_mut().remove_resource::<ScriptState>().unwrap();
    let mut sim = app.world_mut().resource_mut::<SimState>();
    with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
        let g = &mut rt.game;
        g.extra.entry(id).or_default().ghost = true;
        let bytes = fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
        let snap = fnv_game::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
        *g = fnv_game::Game::restore(
            g.data,
            fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap(),
            g.cfg.clone(),
            &snap,
        )
        .unwrap();
        assert!(g.is_ghost(id));
    });
    app.insert_resource(script);
    assert_eq!(attempt(&mut app, id, 40., false), 0.);
    app.world_mut().resource_mut::<ScriptState>().rt.as_mut().unwrap().game.extra.entry(id).or_default().ghost =
        false;
    equip(&mut app, FormId(8700));
    assert!(attempt(&mut app, id, 40., false) > 0.);
}

#[test]
fn t146d_body_eye_and_ranged_isolation() {
    use fnv_combat::oblivion::OblivionWeaponKind;
    let id = FormId(9703);
    let mut app = scene(records(9700, "Veilleur", false), id);
    place(&mut app, id, 48.);
    equip(&mut app, FormId(9700));
    let eye = [14., -12., 97.];
    app.world_mut().resource_mut::<Player>().body_eye = Some(eye);
    let PilotStrike::Aim { point, heading, pitch } = probe(&mut app, id) else { panic!("off-axis target") };
    let d = (Vec3::from(point) - Vec3::from(eye)).normalize();
    assert!(d.dot(Vec3::from(nvf_play::space::look_dir(heading, pitch))) > 0.99999);
    for kind in [OblivionWeaponKind::Staff, OblivionWeaponKind::Bow] {
        app.world_mut().resource_mut::<OblivionCombatState>().weapon.as_mut().unwrap().kind = kind;
        assert!(matches!(probe(&mut app, id), PilotStrike::Approach));
    }
    app.world_mut().resource_mut::<OblivionCombatState>().weapon = None;
    assert!(matches!(probe(&mut app, id), PilotStrike::Aim { .. }));
    // Same placement, capsule, and eye with a non-TES4 FormStore.
    let refs = app.world().resource::<SimState>().refs;
    let forms = Box::leak(Box::<fnv_sim::FormStore>::default());
    assert!(!forms.is_tes4);
    let world = fnv_sim::World::new(forms, refs, Default::default());
    app.insert_resource(SimState { forms, refs, world });
    assert!(app.world().resource::<SimState>().is_actor(id.0));
    assert!(matches!(probe(&mut app, id), PilotStrike::Approach));
}
