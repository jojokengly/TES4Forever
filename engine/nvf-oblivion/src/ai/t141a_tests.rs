use super::*;
use fnv_game::oblivion_systems::OblivionPackageType as P;
use nvf_play::script::ScriptState;

#[test]
fn t141a_installed_escort_handoff() {
    use fnv_game::game::InstKey;
    use fnv_script::vm::Value;
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut script = ScriptState::over_plugins(&plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    let (actor, quest, cell) = (FormId(0x2f07f), FormId(0x2ca50), FormId(182833));
    let key = InstKey::Quest { quest };
    let sc = g.data.quests[&quest].script;
    let variable = |name: &str| {
        (1..100)
            .find(|&i| {
                g.var_name(sc, i)
                    .is_some_and(|s| s.eq_ignore_ascii_case(name))
            })
            .unwrap()
    };
    let escort = variable("EscortPlayer");
    let talk = variable("MoreTalking");
    // Seed only the pre-arrival state. The installed actor script owns the handoff.
    g.start_quest(quest);
    assert!(g.set_stage(quest, 25));
    g.instances
        .get_mut(&key)
        .unwrap()
        .vars
        .insert(escort, Value::Num(1.));
    assert_eq!(g.var(key, talk).num(), 0.);
    let pos = [5., -250., 6.];
    g.set_actor_place(actor, Some(cell), pos, 0.).unwrap();
    g.set_actor_place(FormId::PLAYER_REF, Some(cell), [90., -220., 6.], 0.)
        .unwrap();
    g.set_loaded([cell].into_iter().collect());
    let pkg = g.evaluate_package(actor).unwrap();
    assert_eq!(pkg, FormId(0x2d053));
    let def = g.package_def(&pkg).unwrap();
    let loc = def.location.unwrap();
    let fnv_game::package::LocationKind::NearReference(Some(marker)) = loc.kind else {
        panic!()
    };
    assert_eq!(marker, FormId(0x14c465));
    assert_eq!(loc.radius, 0);
    let goal = g.world.placed.get(marker).unwrap().pos;
    let space = Some(fnv_nav::Space::Interior(cell.0));
    let mut npc = OblivionNpcAiState {
        form_id: actor,
        cell_id: cell.0,
        space,
        pos,
        move_speed: 100.,
        ..default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(pkg),
        Some(P::Escort),
        g.package_target(actor, def),
        Some(cell.0),
        Some(goal),
        None,
    );
    let mut state = OblivionAiSystemState {
        player_cell_id: cell.0,
        player_space: space,
        player_pos: [90., -220., 6.],
        ..default()
    };
    state.npcs.insert(actor, npc);
    for _ in 0..60 {
        derive_npc_package_state(g, &mut state);
        step_scripted_ai(&mut state, 0.05, |_| (false, false));
        let here = state.npcs[&actor].pos;
        g.set_actor_place(actor, Some(cell), here, 0.).unwrap();
        g.tick();
        if g.var(key, talk).num() == 1. {
            assert!(bevy::prelude::Vec3::from(here).distance(goal.into()) <= 100.);
            assert_eq!(g.var(key, escort).num(), 2.);
            return;
        }
    }
    panic!("missing script handoff at {:?}", state.npcs[&actor].pos);
}
