use fnv_sim::FormId;
use nvf_play::{
    menu::model::{Command, MenuModel},
    script::ScriptState,
};
#[test]
fn t58_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut script = ScriptState::over_plugins(&plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    let q = g.data.edids["sq06"];
    let item = FormId(0x18ae3f);
    let k = fnv_game::InstKey::Quest { quest: q };
    g.cfg.answer_ok_boxes = true;
    g.start_quest(q);
    assert!(g.set_stage(q, 10));
    let rt = script.rt.as_mut().unwrap();
    for (n, id) in [0x18ba03, 0x18ba05, 0x18ba06, 0x18ba07, 0x18ba08, 0x18ba09]
        .into_iter()
        .enumerate()
    {
        let r = FormId(id);
        rt.game.kill(r, Some(FormId::PLAYER_REF));
        let mut m = MenuModel::open_container(&mut rt.game.world, r).unwrap();
        let out = m.apply(&mut rt.game.world, Command::TakeAll);
        assert_eq!(out.taken, [(item, 1)]);
        rt.container_transferred(r, &out);
        rt.player_action(|g| {
            g.frames(350);
        });
        assert_eq!(rt.game.var(k, 1), Value::Num((n + 1) as f64));
        assert_eq!(
            rt.game.world.item_count(FormId::PLAYER_REF, item).unwrap(),
            n as i32 + 1
        );
        if n == 2 {
            reload(&mut rt.game);
        }
    }
    assert_eq!(rt.game.quest_state(q).stage(), 50);
}
use crate::ai::*;
use fnv_game::Game;
fn start(g: &mut Game<'_>, actor: FormId, pkg: FormId) {
    fnv_game::runner::call_value(
        g,
        &format!("0x{:08X}.AddScriptPackage 0x{:08X}", actor.0, pkg.0),
    )
    .unwrap();
}
fn arrive(g: &mut Game<'_>, actor: FormId, pkg: FormId, marker: FormId, at: [f32; 3]) -> bool {
    let def = g.package_def(&pkg).unwrap();
    let dest = g.world.placed.get(marker).unwrap();
    let cell = dest.cell.unwrap();
    let r = g.world.get(actor).unwrap();
    r.cell = Some(cell);
    r.pos = at;
    g.set_loaded([cell].into_iter().collect());
    assert_eq!(g.extra[&actor].current_package, Some(pkg));
    assert_eq!(def.location.unwrap().radius, 0);
    assert_eq!(
        def.location.unwrap().kind,
        fnv_game::package::LocationKind::NearReference(Some(marker))
    );
    let mut npc = OblivionNpcAiState {
        form_id: actor,
        cell_id: cell.0,
        pos: at,
        move_speed: 140.,
        ..Default::default()
    };
    let target = g.package_target(actor, def);
    let (chosen, goal, _) = classify_package_refs(def.ty, follow_radius(def), target, Some(marker));
    assert_eq!(goal, Some(marker));
    apply_authoritative_game_sync(
        &mut npc,
        Some(pkg),
        map_package_type(def.ty),
        chosen,
        Some(cell.0),
        Some(dest.pos),
        None,
    );
    let mut state = OblivionAiSystemState {
        player_cell_id: cell.0,
        ..Default::default()
    };
    state.npcs.insert(actor, npc);
    sync_actor_packages(g, &mut state);
    step_oblivion_ai_state(&mut state, 0.1);
    // Both the zero-radius walk to the marker and the subsequent cargo
    // delivery must take the final steps before their callbacks fire.
    let npc = &state.npcs[&actor];
    if let Some(radius) = npc.delivery_radius.or(npc.travel_radius) {
        assert!(state.pending_completed_packages.is_empty());
        for _ in 0..3 {
            step_oblivion_ai_state(&mut state, 0.1);
            if !state.pending_completed_packages.is_empty() {
                let feet = state.npcs[&actor].pos;
                assert!((feet[0] - dest.pos[0]).hypot(feet[1] - dest.pos[1]) <= radius);
                if state.npcs[&actor].travel_radius.is_some() {
                    assert!((feet[2] - dest.pos[2]).abs() <= radius);
                }
                g.set_actor_place(actor, Some(cell), feet, 0.).unwrap();
                break;
            }
        }
    }
    let out = consume_pending_ai_outputs(&mut state);
    let done = out.completed_packages == [(actor, pkg)];
    commit_tes4_package_activations_typed(
        g,
        &mut state,
        out.package_activations,
        out.completed_packages,
    );
    done
}
#[test]
fn t58_installed_package() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins =
        [fnv_esm::Plugin::open(&std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap()];
    let mut script = ScriptState::over_plugins(&plugins);
    let g = &mut script.rt.as_mut().unwrap().game;

    let actor = FormId(0xbc69);
    let q = g.data.edids["fgc01rats"];
    g.cfg.package_interval = Some(1.0);
    g.cfg.answer_ok_boxes = true;
    g.start_quest(q);
    assert!(g.set_stage(q, 70));
    // Resume at the observed active schedule entry. The actor script must
    // select the next package itself, without a persistent script override.
    g.extra.entry(actor).or_default().current_package = Some(FormId(0x36638));
    // The isolated plugin has no initial cargo. Supply the delivery
    // precondition here, matching the installed delivery regression.
    let cargo = FormId(0x2229b);
    g.world.add_item(actor, cargo, 1).unwrap();
    let pos = [-192852.8, -28251.5, 385.9];
    for id in [0x36638, 0x4ed9f] {
        let pkg = FormId(id);
        let marker = FormId(0x36639);
        let cell = g.world.placed.get(marker).unwrap().cell;
        let player = g.world.get(FormId::PLAYER_REF).unwrap();
        player.pos = pos;
        player.pos[1] -= 120.;
        player.cell = cell;
        // The result checks the player's view as well as distance and stage.
        use fnv_game::detection::{Settings, Situation};
        let settings = Settings::read(g);
        g.detect(
            &settings,
            FormId::PLAYER_REF,
            actor,
            &Situation {
                distance: 120.,
                in_view: true,
                line_of_sight: true,
                ..Default::default()
            },
        );
        let done = arrive(g, actor, pkg, marker, pos);
        assert!(done);
    }
    assert_eq!(g.world.item_count(actor, cargo).unwrap(), 0);
    assert_eq!(g.quest_state(q).stage(), 80);
}

use super::{group, grup_top, header, rec, sub};
use fnv_script::vm::Value;
fn fixture(b: u32, name: &str, suppress: bool) -> ScriptState {
    let mut bytes = header(true, &[]);
    bytes.extend(grup_top(
        b"NPC_",
        &rec(
            b"NPC_",
            FormId::PLAYER_BASE.0,
            &sub(b"EDID", b"Walker\0"),
            true,
        ),
        true,
    ));
    let mut script = sub(b"EDID", b"Counter\0");
    struct Env;
    impl fnv_script::compile::Env for Env {
        fn form(&self, _: &str) -> Option<fnv_script::compile::FormInfo> {
            None
        }
        fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> {
            None
        }
        fn editor_id(&self, _: u32) -> Option<String> {
            None
        }
        fn local_form(&self, _: u32) -> Option<u32> {
            None
        }
        fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> {
            None
        }
    }
    let table = fnv_script::FunctionTable::load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/script/functions.json"),
    )
    .unwrap();
    let c = fnv_script::compile::compile(
        "scn Counter\nshort receipts\nbegin OnAdd\nset receipts to receipts + 1\nend\n",
        &table,
        &Env,
        None,
    );
    assert!(c.errors().next().is_none(), "{:?}", c.diags);
    let mut schr = [0u8; 20];
    schr[8..12].copy_from_slice(&(c.bytes.len() as u32).to_le_bytes());
    schr[12] = 1;
    script.extend(sub(b"SCHR", &schr));
    script.extend(sub(b"SCDA", &c.bytes));
    let mut var = [0; 24];
    var[0] = 1;
    var[16] = 1;
    script.extend(sub(b"SLSD", &var));
    script.extend(sub(b"SCVR", b"receipts\0"));
    bytes.extend(grup_top(b"SCPT", &rec(b"SCPT", b, &script, true), true));
    let mut item = sub(b"FULL", format!("{name}\0").as_bytes());
    item.extend(sub(b"DATA", &[0; 8]));
    let bare = rec(b"MISC", b + 1, &item, true);
    item.extend(sub(b"SCRI", &b.to_le_bytes()));
    bytes.extend(grup_top(b"MISC", &rec(b"MISC", b + 1, &item, true), true));
    bytes.extend(grup_top(
        b"CONT",
        &rec(b"CONT", b + 2, &sub(b"FULL", b"Storage\0"), true),
        true,
    ));
    let chest = rec(
        b"REFR",
        b + 3,
        &[sub(b"NAME", &(b + 2).to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
        true,
    );
    bytes.extend(grup_top(
        b"NPC_",
        &rec(
            b"NPC_",
            b + 5,
            &sub(b"FULL", format!("{name}\0").as_bytes()),
            true,
        ),
        true,
    ));
    let mut packs = vec![];
    for (offset, ty) in [(7, 6), (8, 2), (9, 2)] {
        let mut data = sub(b"PKDT", &[0, 0, 0, 0, ty, 0, 0, 0]);
        data.extend(sub(
            b"PLDT",
            &[[0; 4], (b + 3).to_le_bytes(), [0; 4]].concat(),
        ));
        if ty == 2 {
            let target = if offset == 8 { b + 1 } else { b + 100 };
            data.extend(sub(
                b"PTDT",
                &[1u32.to_le_bytes(), target.to_le_bytes(), 1u32.to_le_bytes()].concat(),
            ));
        }
        packs.extend(rec(b"PACK", b + offset, &data, true));
    }
    bytes.extend(grup_top(b"PACK", &packs, true));
    let actor = rec(
        b"ACHR",
        b + 6,
        &[sub(b"NAME", &(b + 5).to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
        true,
    );
    let room = [
        rec(b"CELL", b + 4, &sub(b"DATA", &[1]), true),
        group(
            b + 4,
            6,
            &group(b + 4, 9, &[chest, actor].concat(), true),
            true,
        ),
    ]
    .concat();
    bytes.extend(grup_top(b"CELL", &room, true));
    let mut plugins = vec![fnv_esm::Plugin::parse(&bytes, "Objects.esm".into()).unwrap()];
    if suppress {
        let mut patch = header(true, &["Objects.esm"]);
        patch.extend(grup_top(b"MISC", &bare, true));
        plugins.push(fnv_esm::Plugin::parse(&patch, "Edit.esp".into()).unwrap());
    }
    ScriptState::over_plugins(&plugins)
}

fn reload(g: &mut Game<'static>) {
    use fnv_game::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
    let world = fnv_sim::World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap();
    *g = Game::restore(g.data, world, Default::default(), &snap).unwrap();
}
#[test]
fn t58_stack_and_single_transfer_round_trip() {
    use nvf_play::menu::model::Side;
    for (base, name, suppress) in [
        (7200, "Medalla", false),
        (9300, "Badge", false),
        (9300, "Badge", true),
    ] {
        let mut script = fixture(base, name, suppress);
        let rt = script.rt.as_mut().unwrap();
        let (item, chest) = (FormId(base + 1), FormId(base + 3));
        let held = fnv_game::InstKey::Item {
            holder: FormId::PLAYER_REF,
            item,
        };
        let stored = fnv_game::InstKey::Item {
            holder: chest,
            item,
        };
        assert_eq!(rt.game.data.script_of_base(item).is_none(), suppress);
        rt.game.world.add_item(chest, item, 3).unwrap();
        let transfer = |rt: &mut nvf_play::script::Runtime, side, cmd| {
            let mut m = MenuModel::open_container(&mut rt.game.world, chest).unwrap();
            m.apply(&mut rt.game.world, Command::Focus(side));
            let a = m.apply(&mut rt.game.world, cmd);
            rt.container_transferred(chest, &a);
            rt.player_action(|_| {});
            a
        };
        assert_eq!(
            transfer(rt, Side::Container, Command::TakeAll).taken,
            [(item, 3)]
        );
        assert!(!transfer(rt, Side::Container, Command::TakeAll).changed);
        if suppress {
            assert!(!rt.game.instances.contains_key(&held));
            continue;
        }
        reload(&mut rt.game);
        let i = &rt.game.instances[&held];
        assert_eq!(i.vars[&1], Value::Num(1.));
        assert_eq!(i.item_locals.len(), 2);
        assert!(i
            .item_locals
            .values()
            .all(|vars| vars[&1] == Value::Num(1.)));
        assert_eq!(
            transfer(rt, Side::Player, Command::OneSingle).given,
            [(item, 1)]
        );
        assert_eq!(rt.game.var(stored, 1), Value::Num(2.));
        assert_eq!(
            transfer(rt, Side::Container, Command::OneSingle).taken,
            [(item, 1)]
        );
        assert_eq!(rt.game.instances[&held].item_locals[&2][&1], Value::Num(3.));
        assert_eq!(
            transfer(rt, Side::Player, Command::StoreAll).given,
            [(item, 3)]
        );
        assert_eq!(rt.game.world.item_count(chest, item).unwrap(), 3);
        assert_eq!(rt.game.var(stored, 1), Value::Num(4.));
    }
}
#[test]
fn t58_object_escort_arrival_requires_a_valid_goal() {
    for (b, name) in [(7600, "Courier"), (8600, "Mensajero")] {
        let mut script = fixture(b, name, false);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.cfg.package_interval = Some(1.);
        let actor = FormId(b + 6);
        let marker = FormId(b + 3);
        let cargo = FormId(b + 1);
        g.world.add_item(actor, cargo, 1).unwrap();
        for (offset, valid) in [(7, true), (8, true), (9, false)] {
            let pkg = FormId(b + offset);
            start(g, actor, pkg);
            assert!(!arrive(g, actor, pkg, marker, [400., 0., 0.]));
            assert!(!g.extra[&actor].package_goal_met);
            assert_eq!(arrive(g, actor, pkg, marker, [41.3, 0., 0.]), valid);
            assert_eq!(g.extra[&actor].package_goal_met, valid);
            assert_eq!(g.world.item_count(marker, cargo).unwrap(), i32::from(offset >= 8));
        }
    }
}
