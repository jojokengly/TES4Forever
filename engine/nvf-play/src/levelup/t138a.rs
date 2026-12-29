use super::*;
use crate::wait::RestEnded;
use fnv_game::crime::{Kind, Note};
use fnv_game::oblivion_rpg::{OblivionAttribute as A, OblivionSkill as S};
use fnv_game::oblivion_systems::report_crime_note;
use fnv_sim::FormId;

fn installed() -> Option<ScriptState> {
    let root = std::env::var_os("NVF_OBLIVION_DATA")?;
    let plugin =
        fnv_esm::Plugin::open(&std::path::PathBuf::from(root).join("Data/Oblivion.esm")).unwrap();
    let mut script = ScriptState::over_plugins(&[plugin]);
    script.rt.as_mut().unwrap().game.new_game();
    Some(script)
}

fn reload(g: &Game<'static>) -> Game<'static> {
    use fnv_game::snapshot_serde::{save_body_from_slice, save_body_to_vec};
    let mut body = fnv_save::SaveBody::new(g.snapshot(), Default::default());
    body.game_kind = fnv_save::SaveGameKind::Oblivion;
    let saved = save_body_from_slice(&save_body_to_vec(&body).unwrap()).unwrap();
    let world =
        fnv_sim::World::restore(g.world.forms, g.world.placed, &g.world.snapshot()).unwrap();
    Game::restore(g.data, world, Default::default(), &saved.game).unwrap()
}

fn earn(g: &mut Game, skill: S, count: u32) {
    let ch = g.player.oblivion.as_mut().unwrap();
    for _ in 0..count {
        assert_eq!(ch.add_skill_xp(skill, ch.xp_for_next_skill_level(skill)), 1);
    }
}

fn rest(app: &mut App, sleep: bool, hours: u32) -> bool {
    app.world_mut().write_message(RestEnded { sleep, hours });
    app.update();
    let s = app.world().resource::<ScriptState>();
    s.rt.as_ref().unwrap().game.menu == Some(menus::LEVEL_UP)
}

fn app(s: ScriptState) -> App {
    let mut app = App::new();
    app.insert_resource(s)
        .add_message::<RestEnded>()
        .add_message::<UiSound>()
        .add_systems(Update, crate::oblivion_session::after_sleep);
    app
}

fn confirm(
    mut script: ResMut<ScriptState>,
    mut sim: Option<ResMut<SimState>>,
    mut sounds: MessageWriter<UiSound>,
) {
    let mut pick = OblivionLevelUpState {
        chosen: A::ALL[..3].to_vec(),
        ..default()
    };
    assert!(commit_oblivion_levelup(
        &mut pick,
        &mut LevelUpMenu::default(),
        Some(&mut script),
        sim.as_deref_mut(),
        None,
        &mut sounds
    ));
}

#[test]
fn t138a_installed_sleep_level_and_carry() {
    let Some(mut s) = installed() else { return };
    let g = &mut s.rt.as_mut().unwrap().game;
    assert!(g.world.placed.get(FormId(0x4fa3f)).is_some());
    assert!(g
        .player
        .oblivion
        .as_ref()
        .unwrap()
        .is_major_skill(S::Athletics));
    earn(g, S::LightArmor, 12);
    earn(g, S::Blade, 9);
    let mut a = app(s);
    assert!(!rest(&mut a, true, 1));
    let mut s = a.world_mut().remove_resource::<ScriptState>().unwrap();
    let g = &mut s.rt.as_mut().unwrap().game;
    earn(g, S::Blade, 11);
    *g = reload(g);
    a.insert_resource(s);
    assert!(!rest(&mut a, false, 1));
    assert!(!rest(&mut a, true, 0));
    use crate::wait::{
        self,
        model::{Command, Model},
        WaitInput, WaitMenu,
    };
    let world = &a
        .world()
        .resource::<ScriptState>()
        .rt
        .as_ref()
        .unwrap()
        .game
        .world;
    let sim = SimState {
        forms: world.forms,
        refs: world.placed,
        world: fnv_sim::World::restore(world.forms, world.placed, &world.snapshot()).unwrap(),
    };
    a.insert_resource(sim)
        .insert_resource(State::new(crate::PlayState::Menu))
        .insert_resource(NextState::<crate::PlayState>::Unchanged)
        .add_message::<WaitInput>();
    for level in [2, 3] {
        a.insert_resource(WaitMenu(Some(Model::open(true))));
        let w = a.world_mut();
        w.resource_mut::<ScriptState>()
            .rt
            .as_mut()
            .unwrap()
            .game
            .open_menu(crate::script::MENU_SLEEP_WAIT);
        w.write_message(WaitInput(Command::Hours(1)));
        w.write_message(WaitInput(Command::Accept));
        w.run_system_cached(wait::apply).unwrap();
        wait::run_test_hour(&mut a);
        a.world_mut().run_system_cached(wait::close).unwrap();
        a.update();
        assert_eq!(
            a.world()
                .resource::<ScriptState>()
                .rt
                .as_ref()
                .unwrap()
                .game
                .menu,
            Some(menus::LEVEL_UP)
        );
        a.world_mut().run_system_cached(confirm).unwrap();
        let mut s = a.world_mut().resource_mut::<ScriptState>();
        let g = &mut s.rt.as_mut().unwrap().game;
        assert_eq!(g.player_level(), level as f64);
        assert_eq!(
            g.player
                .oblivion
                .as_ref()
                .unwrap()
                .major_skill_ups_since_level,
            (3 - level) * 10
        );
        *g = reload(g);
        assert_eq!(g.player_level(), level as f64);
        let reported = g
            .run_query(
                "Begin Function {}
SetFunctionValue (player.GetLevel)
End
",
                Default::default(),
            )
            .unwrap();
        assert_eq!(reported, fnv_script::vm::XVal::Num(level as f64));
    }
    assert!(!rest(&mut a, true, 1));
}

fn incident(g: &mut Game, kind: Kind, victim: FormId, seen_by: Vec<FormId>) {
    report_crime_note(
        g,
        &Note::Crime {
            kind,
            victim: Some(victim),
            seen_by,
            hostile: vec![],
            theft_value: 50,
        },
    );
}

#[test]
fn t138a_installed_faction_scripts() {
    let Some(mut s) = installed() else { return };
    let original = &mut s.rt.as_mut().unwrap().game;
    for (victim, faction, quest, kind, stage) in [
        (0x477ef, 0x24164, 0x1e868, Kind::Murder, 30),
        (0x477ef, 0x24164, 0x1e868, Kind::Assault, 20),
        (0x477ef, 0x24164, 0x1e868, Kind::Theft, 10),
        (0x2350f, 0x2228f, 0x25e27, Kind::Murder, 0),
        (0x2350f, 0x2228f, 0x25e27, Kind::Theft, 0),
    ] {
        let mut g = reload(original);
        let (v, f, q) = (FormId(victim), FormId(faction), FormId(quest));
        g.extra
            .entry(FormId::PLAYER_REF)
            .or_default()
            .factions
            .insert(f, 0);
        g.start_quest(q);
        use fnv_game::detection::{Band, Detection};
        for witness in [FormId(0x1c460), FormId(0x477e6)] {
            g.detection.record(
                witness,
                FormId::PLAYER_REF,
                Detection {
                    band: Band::Detected,
                    value: 99.,
                    ..Default::default()
                },
                g.time,
            );
        }
        match kind {
            Kind::Assault => g.player_assaulted(v),
            Kind::Murder => g.player_kills(v),
            Kind::Theft => {
                let owner = g.world.placed.get(v).unwrap().base;
                g.world.get(v).unwrap().extra.owner = Some(owner);
                assert!(g.player_stole(None, Some(v), fnv_game::oblivion_scripts::GOLD_001, 1));
            }
            _ => unreachable!(),
        }
        for n in g.crimes.take_notes() {
            report_crime_note(&mut g, &n);
        }
        let state = &g.oblivion_scripts;
        let flags = match kind {
            Kind::Murder => &state.faction_murder,
            Kind::Assault => &state.faction_attack,
            _ => &state.faction_steal,
        };
        assert_eq!(flags.get(&f), Some(&1), "{kind:?} {v:?}");
        let mut g = reload(&g);
        // A real frame must advance since_run, not just the absolute clock.
        g.cfg.frame_seconds = 6.;
        g.tick();
        assert!(
            g.is_pc_expelled(f),
            "{kind:?} {f:?} stage {}",
            g.quest_state(q).stage()
        );
        if stage != 0 {
            assert_eq!(g.quest_state(q).stage(), stage);
        }
    }
}

fn fixture(offset: u32, threshold: i32, patch: bool) -> fnv_esm::Plugin {
    fn field(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [tag.as_slice(), &(data.len() as u16).to_le_bytes(), data].concat()
    }
    fn rec(tag: &[u8; 4], id: u32, body: Vec<u8>) -> Vec<u8> {
        [
            tag.as_slice(),
            &(body.len() as u32).to_le_bytes(),
            &[0; 4],
            &id.to_le_bytes(),
            &[0; 4],
            &body,
        ]
        .concat()
    }
    let mut h = field(
        b"HEDR",
        &[
            1f32.to_le_bytes(),
            6u32.to_le_bytes(),
            4096u32.to_le_bytes(),
        ]
        .concat(),
    );
    if patch {
        h.extend(field(b"MAST", b"Origen.esm\0"));
        h.extend(field(b"DATA", &[0; 8]));
    }
    let mut raw = rec(b"TES4", 0, h);
    raw[8] = 1;
    let mut group = |tag: &[u8; 4], id: u32, data: Vec<u8>| {
        let r = rec(tag, id, data);
        raw.extend(
            [
                b"GRUP".as_slice(),
                &(20 + r.len() as u32).to_le_bytes(),
                tag,
                &[0; 8],
                &r,
            ]
            .concat(),
        );
    };
    group(
        b"GMST",
        offset,
        [
            field(b"EDID", b"iLevelUpSkillCount\0"),
            field(b"DATA", &threshold.to_le_bytes()),
        ]
        .concat(),
    );
    // An NPC-only class still defines the player's starting majors.
    let seventh = if patch { S::Sneak } else { S::LightArmor };
    let class_data: Vec<u8> = [
        1u32,
        4,
        2,
        S::Blade as u32,
        S::Armorer as u32,
        S::Block as u32,
        S::Blunt as u32,
        S::Athletics as u32,
        S::Security as u32,
        seventh as u32,
        0,
        0,
        0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    group(
        b"CLAS",
        offset + 4,
        [
            field(b"EDID", b"ClaseInicial\0"),
            field(b"FULL", b"Viajero\0"),
            field(b"DATA", &class_data),
        ]
        .concat(),
    );
    if !patch {
        group(
            b"NPC_",
            FormId::PLAYER_BASE.0,
            [
                field(b"EDID", b"Player\0"),
                field(b"CNAM", &(offset + 4).to_le_bytes()),
            ]
            .concat(),
        );
        group(
            b"FACT",
            offset + 1,
            [field(b"EDID", b"Sociedad\0"), field(b"DATA", &[0])].concat(),
        );
        group(
            b"NPC_",
            offset + 2,
            [
                field(b"EDID", b"Miembro\0"),
                field(b"SNAM", &[(offset + 1).to_le_bytes(), [0; 4]].concat()),
            ]
            .concat(),
        );
    }
    fnv_esm::Plugin::parse(&raw, if patch { "Cambio.esp" } else { "Origen.esm" }.into()).unwrap()
}

#[test]
fn t138a_override_and_fallout_control() {
    let mut fallback = ScriptState::over_plugins(&[]);
    let g = &mut fallback.rt.as_mut().unwrap().game;
    assert_eq!(fnv_game::levelup::advance(g), 2);
    assert!(g.player.oblivion.is_none());
    incident(g, Kind::Theft, FormId(300), vec![FormId(301)]);
    assert_eq!(g.oblivion_scripts.crime_gold, 0);
    assert!(g.oblivion_scripts.faction_steal.is_empty());
    let mut default_game = ScriptState::over_plugins(&[fixture(0x5220, 10, false)]);
    let g = &mut default_game.rt.as_mut().unwrap().game;
    assert!(g
        .player
        .oblivion
        .as_ref()
        .unwrap()
        .is_major_skill(S::LightArmor));
    assert!(g.data.chargen_records.classes.is_empty());
    earn(g, S::LightArmor, 10);
    let mut ready = app(default_game);
    assert!(rest(&mut ready, true, 1));
    {
        let mut script = ready.world_mut().resource_mut::<ScriptState>();
        let g = &mut script.rt.as_mut().unwrap().game;
        assert!(!fnv_game::oblivion_systems::commit_sleep_level(
            g,
            [A::Strength; 3]
        ));
        assert_eq!(g.menu, Some(menus::LEVEL_UP));
        assert_eq!(g.player_level(), 1.);
    }
    ready.world_mut().run_system_cached(confirm).unwrap();
    assert!(!rest(&mut ready, true, 1));
    for (threshold, expected) in [(3, true), (6, false), (0, false)] {
        let mut s = ScriptState::over_plugins(&[
            fixture(0x4350, 8, false),
            fixture(0x4350, threshold, true),
        ]);
        let g = &mut s.rt.as_mut().unwrap().game;
        assert!(g.player.oblivion.as_ref().unwrap().is_major_skill(S::Sneak));
        earn(g, S::LightArmor, 10);
        assert_eq!(
            g.player
                .oblivion
                .as_ref()
                .unwrap()
                .major_skill_ups_since_level,
            0
        );
        earn(g, S::Sneak, 4);
        let mut a = app(s);
        assert_eq!(rest(&mut a, true, 1), expected);
        if expected {
            a.world_mut().run_system_cached(confirm).unwrap();
            let g = &a
                .world()
                .resource::<ScriptState>()
                .rt
                .as_ref()
                .unwrap()
                .game;
            assert_eq!(g.player_level(), 2.);
            assert_eq!(
                g.player
                    .oblivion
                    .as_ref()
                    .unwrap()
                    .major_skill_ups_since_level,
                1
            );
        }
    }
}

#[test]
fn t138a_incidents_are_shared_witnessed_flags() {
    use fnv_game::cond::{Cmp, Condition, Operand, RunOn};
    use fnv_script::vm::{ArgValue, Value};
    for id in [0x4500, 0x9120] {
        let mut s = ScriptState::over_plugins(&[fixture(id, 10, false)]);
        let g = &mut s.rt.as_mut().unwrap().game;
        let (pc, f, v, w) = (
            FormId::PLAYER_REF,
            FormId(id + 1),
            FormId(id + 2),
            FormId(id + 3),
        );
        incident(g, Kind::Theft, f, vec![w]);
        assert!(g.oblivion_scripts.faction_steal.is_empty());
        g.extra.entry(pc).or_default().factions.insert(f, 0);
        incident(g, Kind::Theft, v, vec![]);
        g.extra.entry(w).or_default().ignore_crime = true;
        incident(g, Kind::Theft, f, vec![w]);
        g.extra.entry(w).or_default().ignore_crime = false;
        incident(g, Kind::Lock, f, vec![w]);
        incident(g, Kind::Theft, w, vec![w]);
        assert!(g.oblivion_scripts.faction_steal.is_empty());
        incident(g, Kind::Theft, f, vec![w]);
        assert_eq!(g.oblivion_scripts.faction_steal.remove(&f), Some(1));
        for (k, code, cmd) in [
            (Kind::Theft, 197, "Steal"),
            (Kind::Assault, 199, "Attack"),
            (Kind::Murder, 195, "Murder"),
        ] {
            let victim = if k == Kind::Theft { v } else { f };
            let cond = Condition {
                cmp: Cmp::Eq,
                or: false,
                run_on: RunOn::Subject,
                function: code,
                params: vec![ArgValue::Value(Value::Ref(f.0))],
                rhs: Operand::Value(1.),
            };
            for _ in 0..2 {
                incident(g, k, victim, vec![w]);
            }
            assert!(
                g.conditions_pass(std::slice::from_ref(&cond), Some(pc), None, cmd),
                "{cmd}"
            );
            g.run_query(
                &format!("Begin Function {{}}\nSetPCFaction{cmd} Sociedad 0\nEnd\n"),
                Default::default(),
            )
            .unwrap();
            assert!(!g.conditions_pass(&[cond], Some(pc), None, cmd));
        }
    }
}
