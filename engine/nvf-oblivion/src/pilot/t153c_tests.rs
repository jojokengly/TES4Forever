use super::*;
use crate::oblivion_magic::{self as magic, OblivionMagicRuntime};
use fnv_combat::oblivion::AnimPerspective;
use fnv_game::{
    combat::HEALTH,
    functions::{actor, actor_health},
    oblivion_magic::{CastDelivery, SpellDef},
};
const PC: FormId = FormId::PLAYER_REF;

fn cast(g: &mut Game<'_>, rt: &mut OblivionMagicRuntime, spell: &SpellDef, scale: f32) -> bool {
    let result = magic::cast_with_owner(
        rt,
        magic::SpellCaster::Player(g),
        spell,
        AnimPerspective::FirstPerson,
        [0.; 3],
        [0., 1., 0.],
        scale,
        None,
        None,
        1.,
        1.,
        false,
    );
    if result.is_ok() {
        magic::publish_magic_state(rt, g);
    }
    result.is_ok()
}

fn check(g: &mut Game<'_>, hp: f64, damage: f64) {
    let query = Action::GetAv {
        of: None,
        name: "Health".into(),
        label: Some("read".into()),
    };
    let read = fnv_game::runner::apply_now(g, &mut default(), &query)
        .unwrap()
        .unwrap()
        .1["value"]
        .as_f64()
        .unwrap();
    let raw = f64::from(g.player.oblivion.as_ref().unwrap().health);
    assert_eq!(
        (
            raw,
            read,
            actor_health(g, PC).unwrap(),
            actor::damage(g, PC, HEALTH)
        ),
        (hp, hp, hp, damage)
    );
}

#[test]
fn t153c_installed_restore() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = crate::test_fixtures::data_dir(&root);
    let file = std::env::var_os("NVF_RESTORE_FIXTURE")
        .map(|p| fnv_save::read(std::path::Path::new(&p)).unwrap());
    let files = if let Some(f) = &file {
        f.header
            .plugins
            .iter()
            .map(|p| fnv_esm::Plugin::open(&dir.join(&p.name)).unwrap())
            .collect::<Vec<_>>()
    } else {
        vec![fnv_esm::Plugin::open(&dir.join("Oblivion.esm")).unwrap()]
    };
    let mut sc = ScriptState::over_plugins(&files);
    let g = &mut sc.rt.as_mut().unwrap().game;
    let mut rt = OblivionMagicRuntime::default();
    rt.ensure_loaded(&fnv_esm::LoadOrder::new(&files).unwrap());
    if let Some(f) = file {
        let snap = fnv_game::snapshot_serde::save_body_from_slice(&f.body)
            .unwrap()
            .game;
        let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
        *g = Game::restore(g.data, world, g.cfg.clone(), &snap).unwrap();
    } else {
        g.new_game();
        let ch = g.player.oblivion.get_or_insert_default();
        ch.max_health = 80.;
        ch.health = 80.;
        ch.magicka = 80.;
        actor::add_damage(g, PC, HEALTH, 14.);
    }
    check(g, 66., 14.);
    let spell = rt.data.as_ref().unwrap().spells[&FormId(0x136)].clone();
    assert!(cast(g, &mut rt, &spell, 1.));
    check(g, 74., 6.);
    assert_eq!(rt.actor.health, 74.);
    assert_eq!(g.max_health(PC), 80.);
    assert_eq!(actor_health(g, PC).unwrap() / g.max_health(PC), 74. / 80.);
    if std::env::var_os("NVF_RESTORE_FIXTURE").is_some() {
        assert_eq!(rt.actor.magicka, 61.);
    }
    for _ in 0..150 {
        magic::advance_magic_timers(
            &mut rt,
            g.player.oblivion.as_mut(),
            1. / 60.,
            1. / 60.,
            false,
        );
    }
    check(g, 74., 6.);
    for _ in 0..2 {
        *g = reload(g);
        check(g, 74., 6.);
    }
    // God mode guards the live hit boundary, before Game::hit.
    use nvf_play::combat::{apply_hit, set_god_mode, ActorHit};
    fn hit(
        In(amount): In<f32>,
        mut sc: ResMut<ScriptState>,
        mut sim: ResMut<SimState>,
        mut events: MessageWriter<ActorHit>,
    ) {
        apply_hit(
            Some(&mut sc),
            &mut sim,
            PC,
            amount,
            default(),
            &mut default(),
            &mut default(),
            None,
            &mut events,
            &[],
            false,
            None,
        )
        .unwrap();
    }
    let mut app = play_inventory_app(sc);
    app.add_message::<ActorHit>();
    let w = app.world_mut();
    set_god_mode(false);
    w.run_system_cached_with(hit, 0.).unwrap();
    game(w, |g| check(g, 74., 6.));
    w.run_system_cached_with(hit, 66.).unwrap();
    game(w, |g| {
        check(g, 8., 72.);
        assert!(!g.is_dead(PC));
    });
    set_god_mode(true);
    let protected = w.run_system_cached_with(hit, 8.);
    set_god_mode(false);
    protected.unwrap();
    game(w, |g| check(g, 8., 72.));
    w.run_system_cached_with(hit, 8.).unwrap();
    game(w, |g| assert!(g.is_dead(PC)));
}

#[test]
fn t153c_synthetic_restore() {
    let mut sc = ScriptState::over_plugins(&[prefix_master()]);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    let (mut rt, mut ch) = magic::tests::make_runtime();
    ch.health = 80.;
    ch.max_health = 80.;
    g.player.oblivion = Some(ch);
    actor::add_damage(g, PC, HEALTH, 14.);
    check(g, 66., 14.);
    let spell = magic::tests::make_spell(3613, *b"REHE", CastDelivery::OnSelf, 8, 0, 0);
    assert!(cast(g, &mut rt, &spell, 1.));
    check(g, 74., 6.);
}

#[test]
fn t153c_winning_spell_and_delivery() {
    for (i, (label, patch, expected)) in [
        ("Spring", None, 8.),
        ("Quelle", None, 8.),
        ("Source", Some((b"REHE", 3, 0)), 3.),
        ("Brise", Some((b"REHE", 8, 1)), 0.),
        ("Ruisseau", Some((b"REFA", 4, 0)), 0.),
    ]
    .into_iter()
    .enumerate()
    {
        let id = FormId(0x0100_0800 + 27 * i as u32);
        let record = |(sig, mag, delivery): (&[u8; 4], u8, u8)| {
            let mut e = [0; 24];
            e[..4].copy_from_slice(sig);
            e[4] = mag;
            e[16] = delivery;
            let mut sp = [0; 16];
            sp[4] = 5;
            tes4_rec_flags(
                b"SPEL",
                0,
                id.0,
                &[
                    sub(b"FULL", &cstr(label)),
                    sub(b"SPIT", &sp),
                    sub(b"EFID", sig),
                    sub(b"EFIT", &e),
                ]
                .concat(),
            )
        };
        let mut files = vec![
            prefix_master(),
            tes4_plugin_with_masters(
                "Spring.esm",
                &["Prefix.esm"],
                &[(b"SPEL", record((b"REHE", 8, 0)))],
            ),
        ];
        if let Some(change) = patch {
            files.push(tes4_plugin_with_masters(
                "Patch.esp",
                &["Prefix.esm", "Spring.esm"],
                &[(b"SPEL", record(change))],
            ));
        }
        let mut sc = ScriptState::over_plugins(&files);
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.new_game();
        let mut rt = OblivionMagicRuntime::default();
        rt.ensure_loaded(&fnv_esm::LoadOrder::new(&files).unwrap());
        let data = rt.data.clone().unwrap();
        let ch = g.player.oblivion.get_or_insert_default();
        ch.health = 80.;
        ch.max_health = 80.;
        ch.magicka = 80.;
        actor::add_damage(g, PC, HEALTH, 14.);
        let absent = FormId(id.0 + 1);
        assert!(
            crate::magic_render::select_live_spell(&data, Some(absent), &[absent], false).is_none()
        );
        check(g, 66., 14.);
        let selected =
            crate::magic_render::select_live_spell(&data, Some(id), &[id], false).unwrap();
        assert_eq!(selected.name, label);
        assert!(cast(g, &mut rt, selected, 1.));
        check(g, 66. + expected, 14. - expected);
    }
}

#[test]
fn t153c_order_caps_and_rejections() {
    let mut sc = ScriptState::over_plugins(&[prefix_master()]);
    let g = &mut sc.rt.as_mut().unwrap().game;
    g.new_game();
    let (mut rt, mut ch) = magic::tests::make_runtime();
    ch.health = 80.;
    ch.max_health = 80.;
    ch.magicka = 0.;
    g.player.oblivion = Some(ch);
    actor::add_damage(g, PC, HEALTH, 14.);
    g.extra.get_mut(&PC).unwrap().damage = Some(22.);
    let spell = magic::tests::make_spell(8421, *b"REHE", CastDelivery::OnSelf, 8, 0, 0);
    assert!(!cast(g, &mut rt, &spell, 1.));
    check(g, 66., 14.);
    g.player.oblivion.as_mut().unwrap().magicka = 500.;
    rt.state.silenced = true;
    assert!(!cast(g, &mut rt, &spell, 1.));
    rt.state.silenced = false;
    assert!(cast(g, &mut rt, &spell, 0.875));
    check(g, 73., 7.);
    let mut mixed = magic::tests::make_spell(8422, *b"FOHE", CastDelivery::OnSelf, 7, 2, 0);
    mixed.effects.extend(spell.effects.clone());
    mixed.effects[1].magnitude = 4;
    assert!(cast(g, &mut rt, &mixed, 1.));
    check(g, 84., 3.);
    magic::advance_magic_timers_no_regen(&mut rt, g.player.oblivion.as_mut(), 3., 3.);
    check(g, 77., 3.);
    for _ in 0..2 {
        assert!(cast(g, &mut rt, &spell, 1.));
        check(g, 80., 0.);
        assert!(!g.extra[&PC].av_damage.contains_key(&HEALTH));
    }
    assert_eq!(g.extra[&PC].damage, Some(22.));
    // At full health, healing before damage must not compensate that later wound.
    let mut ordered = spell.clone();
    ordered
        .effects
        .extend(magic::tests::make_spell(8423, *b"DGHE", CastDelivery::OnSelf, 5, 0, 0).effects);
    assert!(cast(g, &mut rt, &ordered, 1.));
    check(g, 75., 0.);
    assert!(cast(g, &mut rt, &spell, 1.));
    check(g, 80., 0.);
}
