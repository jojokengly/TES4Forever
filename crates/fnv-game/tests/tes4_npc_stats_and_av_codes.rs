use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable};
use std::path::Path;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec(sig: &[u8; 4], id: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_top(label: &[u8; 4], body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr_len = if tes4 { 20 } else { 24 };
    let mut out = Vec::new();
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    body.extend_from_slice(&sub(b"HEDR", &hedr));
    for m in masters {
        let mut s = m.as_bytes().to_vec();
        s.push(0);
        body.extend_from_slice(&sub(b"MAST", &s));
        body.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
    }
    let flags = u32::from(masters.is_empty());
    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&body);
    out
}

fn build(tes4: bool, plugins: Vec<Plugin>) -> (GameData, FormStore, RefTable) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema =
        Schema::load_dir(root.join(if tes4 { "schemas/oblivion" } else { "schemas/fnv" })).expect("schema");
    let table = FunctionTable::builtin().expect("fn table");
    let fns: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("fns");
    let lo = LoadOrder::new(&plugins).expect("load order");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &fns, &refs);
    (data, forms, refs)
}

use fnv_game::{
    functions::{inspect_actor_value, inspect_actor_value_base},
    game::RunCtx,
    oblivion_rpg::{OblivionAttribute, OblivionAv, OblivionSkill},
    Game,
};
use fnv_script::compile::{Env, FormInfo};
use fnv_sim::{SimConfig, World};
struct NoNames;
impl Env for NoNames {
    fn form(&self, _: &str) -> Option<FormInfo> {
        None
    }
    fn info(&self, _: u32) -> Option<FormInfo> {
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

fn group(id: u32, kind: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let mut bytes = grup_top(&id.to_le_bytes(), body, tes4);
    bytes[12..16].copy_from_slice(&kind.to_le_bytes());
    bytes
}
fn actor_plugin(name: &str, master: &[&str], label: &str, speed: Option<u8>) -> Plugin {
    actor_with_tail(name, master, label, speed, &[])
}
fn actor_with_tail(name: &str, master: &[&str], label: &str, speed: Option<u8>, tail: &[u8]) -> Plugin {
    let mut bytes = header(true, master);
    let mut body = sub(b"EDID", format!("{label}\0").as_bytes());
    let mut acbs = [0; 16];
    acbs[6..8].copy_from_slice(&219u16.to_le_bytes());
    body.extend(sub(b"ACBS", &acbs));
    body.extend(sub(b"AIDT", &[51, 52, 53, 54, 0, 0, 0, 0, 0, 0, 0, 0]));
    if let Some(speed) = speed {
        let mut stats: Vec<u8> = (11..32).collect();
        stats.extend(173u16.to_le_bytes());
        stats.extend([0, 0]);
        stats.extend([31, 32, 33, 34, speed, 36, 37, 38]);
        stats.extend_from_slice(tail);
        body.extend(sub(b"DATA", &stats));
    }
    bytes.extend(grup_top(b"NPC_", &rec(b"NPC_", 2400, &body, true), true));
    if master.is_empty() {
        let placed = rec(b"ACHR", 2401, &sub(b"NAME", &2400u32.to_le_bytes()), true);
        let cell = [
            rec(b"CELL", 2402, &sub(b"EDID", b"Hall\0"), true),
            group(2402, 6, &group(2402, 8, &placed, true), true),
        ]
        .concat();
        bytes.extend(grup_top(b"CELL", &cell, true));
    }
    Plugin::parse(&bytes, name.into()).unwrap()
}
fn av(game: &mut Game<'_>, actor: FormId, code: u16, base: bool) -> f64 {
    let ctx = fnv_game::functions::Ctx {
        unit: "Probe".into(),
        opcode: if base { 0x1115 } else { 0x100e },
        on: Some(actor),
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    };
    game.call_function(&ctx, &[fnv_script::vm::ArgValue::Enum(code)]).num()
}
#[test]
fn winning_npc_stats_and_cold_layers() {
    for (prefix, patch, speed) in [(false, false, 35), (true, false, 35), (true, true, 79)] {
        let mut plugins = vec![];
        if prefix {
            plugins.push(Plugin::parse(&header(true, &[]), "Earlier.esm".into()).unwrap());
        }
        plugins.push(actor_plugin(
            "Cloud.esm",
            &[],
            if prefix { "Nuage" } else { "Cloud" },
            Some(35),
        ));
        if patch {
            plugins.push(actor_plugin("Change.esp", &["Cloud.esm"], "Brume", Some(speed)));
        }
        let (data, forms, refs) = build(true, plugins);
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            Default::default(),
        );
        let id = FormId(if prefix { 0x01000961 } else { 2401 });
        assert!(refs.get(id).is_some());
        let attrs = OblivionAttribute::ALL
            .into_iter()
            .map(OblivionAv::Attribute)
            .zip([31, 32, 33, 34, speed, 36, 37, 38]);
        let skills = OblivionSkill::ALL.into_iter().map(OblivionAv::Skill).zip(11..32);
        for (key, val) in attrs
            .chain(skills)
            .chain([(OblivionAv::Health, 173), (OblivionAv::Fatigue, 219)])
        {
            let code = key.to_game_av_code();
            for base in [true, false] {
                assert_eq!(av(&mut game, id, code, base), f64::from(val), "{key:?}");
            }
            assert_eq!(inspect_actor_value_base(&game, id, code).unwrap(), f64::from(val));
            assert_eq!(inspect_actor_value(&game, id, code).unwrap(), f64::from(val));
        }
        assert_eq!(game.max_health(id), 173.);
        let code = OblivionAv::Attribute(OblivionAttribute::Speed).to_game_av_code();
        let extra = game.extra.entry(id).or_default();
        extra.actor_values.insert(code, 62.);
        extra.av_permanent.insert(code, 4.);
        extra.av_temporary.insert(code, 3.);
        extra.av_damage.insert(code, 2.);
        assert_eq!(av(&mut game, id, code, true), 62.);
        assert_eq!(av(&mut game, id, code, false), 67.);
        let snap = game.snapshot();
        let restored = Game::restore(
            &data,
            World::restore(&forms, &refs, &snap.sim).unwrap(),
            Default::default(),
            &snap,
        )
        .unwrap();
        assert_eq!(inspect_actor_value(&restored, id, code).unwrap(), 67.);
    }
}
fn script_data(tes4: bool, name: &str, src: &str) -> (GameData, FormStore, RefTable) {
    script_condition(tes4, name, src, 10)
}
fn script_condition(tes4: bool, name: &str, src: &str, wire: u16) -> (GameData, FormStore, RefTable) {
    let mut bytes = header(tes4, &[]);
    let compiled = fnv_script::compile::compile(src, &FunctionTable::builtin().unwrap(), &NoNames, None);
    assert!(compiled.errors().next().is_none(), "{:?}", compiled.diags);
    let mut hdr = [0; 20];
    hdr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    let mut cond = vec![0; if tes4 { 24 } else { 28 }];
    cond[4..8].copy_from_slice(&160f32.to_le_bytes());
    cond[8] = 14;
    cond[12..14].copy_from_slice(&wire.to_le_bytes());
    let body = [sub(b"CTDA", &cond), sub(b"SCHR", &hdr), sub(b"SCDA", &compiled.bytes)].concat();
    let dial = [
        rec(b"DIAL", 2500, &sub(b"EDID", b"Answer\0"), tes4),
        group(2500, 7, &rec(b"INFO", 2501, &body, tes4), tes4),
    ]
    .concat();
    bytes.extend(grup_top(b"DIAL", &dial, tes4));
    let mut plugins = vec![Plugin::parse(&bytes, name.into()).unwrap()];
    if tes4 {
        plugins.push(actor_plugin("Visitor.esp", &[], "Vento", Some(35)));
    }
    build(tes4, plugins)
}
#[test]
fn compiled_fatigue_and_named_agility_are_distinct() {
    let (data, forms, refs) = script_data(
        true,
        "Ledger.esm",
        "if GetAV 10 == 160\nSetAV 4 71\nendif\nModAV 4 3\nDamageAV 10 12\nRestoreAV 10 5",
    );
    let mut game = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        Default::default(),
    );
    let player = FormId::PLAYER_REF;
    let conditions = &data.infos[&FormId(2501)].conditions;
    assert_eq!(conditions.len(), 1);
    assert_eq!(
        game.eval_conditions(conditions, Some(player), None, "INFO")[0].value,
        160.
    );
    assert_eq!(
        fnv_game::runner::call_value(&mut game, "player.GetAV Agility").unwrap(),
        40.
    );
    game.player.oblivion.as_mut().unwrap().attributes[3] = 10;
    assert_eq!(
        game.eval_conditions(conditions, Some(player), None, "INFO")[0].value,
        160.
    );
    assert_eq!(
        fnv_game::runner::call_value(&mut game, "player.GetAV Agility").unwrap(),
        10.
    );
    game.player.oblivion.as_mut().unwrap().attributes[3] = 40;
    game.run_result(
        0,
        RunCtx {
            self_ref: Some(player),
            ..Default::default()
        },
    );
    assert_eq!(
        fnv_game::runner::call_value(&mut game, "player.GetAV Speed").unwrap(),
        74.
    );
    assert_eq!(av(&mut game, player, 10, false), 40.);
    assert_eq!(av(&mut game, player, 17, false), 153.);
    assert_eq!(av(&mut game, player, 17, true), 160.);
}
#[test]
fn fallout_wire_codes_stay_native() {
    for name in ["FalloutNV.esm", "Fallout3.esm"] {
        let (data, forms, refs) = script_data(false, name, "SetAV 10 7\nSetAV 17 13\nSetAV 22 123");
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            Default::default(),
        );
        let player = FormId::PLAYER_REF;
        assert!(!game.is_oblivion());
        let health = fnv_game::combat::HEALTH;
        fnv_game::functions::add_actor_value_damage(&mut game, player, health, 14.);
        fnv_game::functions::actor::restore_oblivion_health(&mut game, player, 8.);
        assert_eq!(fnv_game::functions::actor::damage(&game, player, health), 14.);
        fnv_game::functions::restore_actor_value_damage(&mut game, player, health, 8.);
        assert_eq!(fnv_game::functions::actor::damage(&game, player, health), 6.);
        // The empty Fallout master supplies no player SPECIAL record.
        game.extra.entry(player).or_default().actor_values.insert(10, 5.);
        game.run_result(
            0,
            RunCtx {
                self_ref: Some(player),
                ..Default::default()
            },
        );
        for (code, value) in [(10, 7.), (17, 13.), (22, 123.)] {
            assert_eq!(av(&mut game, player, code, false), value);
        }
    }
}

#[test]
fn missing_or_replaced_npc_data_is_not_an_authored_zero() {
    let original = actor_plugin("Cloud.esm", &[], "Wind", Some(0));
    let (data, _, _) = build(true, vec![actor_plugin("Cloud.esm", &[], "Wind", Some(0))]);
    assert_eq!(data.actors[&FormId(2400)].tes4_stats.as_ref().unwrap().attributes[4], 0);
    let removed = actor_plugin("Clear.esp", &["Cloud.esm"], "Wind", None);
    let (data, _, _) = build(true, vec![original, removed]);
    assert!(data.actors[&FormId(2400)].tes4_stats.is_none());
}

#[test]
fn raw_pool_reads_and_skill_operands_do_not_alias_fallout() {
    let (data, forms, refs) = script_data(
        true,
        "Harbour.esm",
        "SetAV 8 87\nSetAV 9 43\nSetAV 12 19\nSetAV 32 27\nif GetBaseAV 10 == 160\nSetAV 31 53\nendif",
    );
    let mut game = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        Default::default(),
    );
    game.run_result(
        0,
        RunCtx {
            self_ref: Some(FormId::PLAYER_REF),
            ..Default::default()
        },
    );
    for (name, expected) in [
        ("Health", 87.),
        ("Magicka", 43.),
        ("Armorer", 19.),
        ("Speechcraft", 27.),
        ("Sneak", 53.),
    ] {
        assert_eq!(
            fnv_game::runner::call_value(&mut game, &format!("player.GetAV {name}")).unwrap(),
            expected,
            "{name}"
        );
    }
    game.run_source("player.SetAV Agility 46", Default::default()).unwrap();
    assert_eq!(av(&mut game, FormId::PLAYER_REF, 10, false), 46.);
    assert_eq!(av(&mut game, FormId::PLAYER_REF, 17, false), 160.);
}

#[test]
fn unsupported_wire_codes_do_not_read_or_write_luck() {
    // Wire code 11 (Encumbrance) is readable via GetAV/CTDA but read-only (SetAV fails).
    // Wire code 65000 is completely unsupported for both reads and writes.
    for (wire, read_supported) in [(11, true), (65000, false)] {
        let (data, forms, refs) = script_condition(
            true,
            "Unknown.esm",
            &format!("GetAV {wire}\nSetAV {wire} 91\nSetAV 4 77"),
            wire,
        );
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            Default::default(),
        );
        let player = FormId::PLAYER_REF;
        let before = av(&mut game, player, 11, false);
        game.run_result(
            0,
            RunCtx {
                self_ref: Some(player),
                ..Default::default()
            },
        );
        assert_eq!(av(&mut game, player, 11, false), before);
        use fnv_game::trace::EventKind;
        assert!(!game
            .events
            .iter()
            .any(|e| matches!(e.kind, EventKind::ScriptError { .. })));
        assert_eq!(
            game.events
                .iter()
                .filter(|e| matches!(&e.kind, EventKind::CallFailed { error, .. } if error.contains(&wire.to_string())))
                .count(),
            if read_supported { 1 } else { 2 }
        );
        assert_eq!(
            av(
                &mut game,
                player,
                OblivionAv::Attribute(OblivionAttribute::Speed).to_game_av_code(),
                false
            ),
            77.
        );
        let c = &data.infos[&FormId(2501)].conditions;
        assert!(!game.eval_conditions(c, Some(player), None, "INFO")[0].passed);
        assert!(!game
            .extra
            .get(&player)
            .is_some_and(|e| e.actor_values.contains_key(&wire)));
    }
}

#[test]
fn raw_fatigue_gate_is_strict_and_independent_of_agility() {
    let (data, forms, refs) = script_data(true, "Bridge.esm", "if GetAV 10 < 63\nModAV 4 1\nendif");
    for (pool, agility, want) in [(62., 80, 41.), (63., 12, 40.), (64., 12, 40.)] {
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            Default::default(),
        );
        let stats = game.player.oblivion.as_mut().unwrap();
        stats.fatigue = pool;
        stats.attributes[3] = agility;
        let player = FormId::PLAYER_REF;
        game.run_result(
            0,
            RunCtx {
                self_ref: Some(player),
                ..Default::default()
            },
        );
        assert_eq!(
            fnv_game::runner::call_value(&mut game, "player.GetAV Speed").unwrap(),
            want
        );
    }
}

#[test]
fn ai_wire_values_use_actor_data_and_independent_layers() {
    for wire in 33..=36u16 {
        let code = wire - 33;
        let initial = 51 + code;
        let src=format!("if GetAV {wire} == {initial}\nSetAV {wire} 63\nendif\nModAV {wire} 4\nif GetAV {wire} == 67\nForceAV {wire} 73\nendif");
        let (data, forms, refs) = script_condition(true, "Rules.esm", &src, wire);
        let mut game = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
        let id = FormId(0x01000961);
        let conditions = &data.infos[&FormId(2501)].conditions;
        assert_eq!(av(&mut game, id, code, false), f64::from(initial));
        assert_eq!(
            game.eval_conditions(conditions, Some(id), None, "INFO")[0].value,
            f64::from(initial)
        );
        let other = av(&mut game, id, wire, false);
        game.run_result(
            0,
            RunCtx {
                self_ref: Some(id),
                ..Default::default()
            },
        );
        assert_eq!(av(&mut game, id, code, false), 73.);
        assert_eq!(av(&mut game, id, wire, false), other);
        assert_eq!(game.eval_conditions(conditions, Some(id), None, "INFO")[0].value, 73.);
    }
}
#[test]
fn scripted_npc_layers_survive_cold_restore() {
    let src = [4, 12, 8]
        .map(|w| format!("SetAV {w} 80\nModAV {w} 4\nDamageAV {w} 9\nRestoreAV {w} 3"))
        .join("\n");
    let (data, forms, refs) = script_data(true, "Stats.esm", &src);
    let mut game = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
    let id = FormId(0x01000961);
    game.run_result(
        0,
        RunCtx {
            self_ref: Some(id),
            ..Default::default()
        },
    );
    let snap = game.snapshot();
    let mut restored = Game::restore(
        &data,
        World::restore(&forms, &refs, &snap.sim).unwrap(),
        Default::default(),
        &snap,
    )
    .unwrap();
    for key in [
        OblivionAv::Attribute(OblivionAttribute::Speed),
        OblivionAv::Skill(OblivionSkill::ALL[0]),
        OblivionAv::Health,
    ] {
        let code = key.to_game_av_code();
        for g in [&mut game, &mut restored] {
            assert_eq!(av(g, id, code, false), 78., "{key:?}");
            assert_eq!(inspect_actor_value(g, id, code).unwrap(), 78.);
        }
    }
}

#[test]
fn oversized_data_and_fallout_special_aliases_are_rejected() {
    let malformed = actor_with_tail("Extra.esm", &[], "Dune", Some(58), &[1]);
    let (data, _, _) = build(true, vec![malformed]);
    assert!(data.actors[&FormId(2400)].tes4_stats.is_none());
    let (data, forms, refs) = build(true, vec![actor_plugin("Origin.esm", &[], "Vista", Some(45))]);
    let mut game = Game::new(&data, World::new(&forms, &refs, Default::default()), Default::default());
    let id = FormId(2401);
    for code in [fnv_game::actor_values::PERCEPTION, fnv_game::actor_values::INTELLIGENCE] {
        game.world
            .set_actor_value(id, fnv_sim::forms::SPECIAL[(code - 5) as usize], 91.)
            .unwrap();
        assert!(inspect_actor_value_base(&game, id, code).is_err());
    }
}

#[test]
fn t28_base_encumbrance_uses_capacity_in_winning_tes4_scripts_and_conditions() {
    for (id, label, replacement) in [
        (3090, "Load", None),
        (6412, "Charge", Some(210)),
        (8150, "Last", Some(0)),
    ] {
        let plugin = |name: &str, masters: &[&str], threshold: u16| {
            let mut bytes = header(true, masters);
            let mut body = Vec::new();
            if threshold != 0 {
                let src = format!("if GetBaseAV 11 == {threshold}\nSetAV 4 73\nendif");
                let code = fnv_script::compile::compile(
                    &src,
                    &FunctionTable::builtin().unwrap(),
                    &NoNames,
                    None,
                );
                assert!(code.errors().next().is_none());
                let mut hdr = [0; 20];
                hdr[8..12].copy_from_slice(&(code.bytes.len() as u32).to_le_bytes());
                let mut cond = [0; 24];
                cond[4..8].copy_from_slice(&f32::from(threshold).to_le_bytes());
                cond[8..10].copy_from_slice(&0x115u16.to_le_bytes());
                cond[12..16].copy_from_slice(&11u32.to_le_bytes());
                body = [
                    sub(b"CTDA", &cond),
                    sub(b"SCHR", &hdr),
                    sub(b"SCDA", &code.bytes),
                ]
                .concat();
            }
            let dial = [
                rec(
                    b"DIAL",
                    id,
                    &sub(b"FULL", format!("{label}\0").as_bytes()),
                    true,
                ),
                group(id, 7, &rec(b"INFO", id + 1, &body, true), true),
            ]
            .concat();
            bytes.extend(grup_top(b"DIAL", &dial, true));
            Plugin::parse(&bytes, name.into()).unwrap()
        };
        let mut plugins = vec![plugin("Scale.esm", &[], 200)];
        if let Some(n) = replacement {
            plugins.push(plugin("Balance.esp", &["Scale.esm"], n));
        }
        let (data, forms, refs) = build(true, plugins);
        let info = &data.infos[&FormId(id + 1)];
        if replacement == Some(0) {
            assert!(info.begin.is_none());
            continue;
        }
        for strength in [40u8, 42] {
            let mut game = Game::new(
                &data,
                World::new(&forms, &refs, Default::default()),
                Default::default(),
            );
            game.player.oblivion.as_mut().unwrap().attributes[0] = strength;
            let player = FormId::PLAYER_REF;
            let expected = u16::from(strength) * 5 == replacement.unwrap_or(200);
            assert_eq!(
                game.eval_conditions(&info.conditions, Some(player), None, "INFO")[0].value,
                f64::from(strength) * 5.
            );
            game.run_result(
                info.begin.unwrap(),
                RunCtx {
                    self_ref: Some(player),
                    ..Default::default()
                },
            );
            assert_eq!(
                fnv_game::runner::call_value(&mut game, "player.GetAV Speed").unwrap() == 73.,
                expected
            );
        }
    }
}

#[test]
fn t153c_health_layers_and_independent_resources() {
    use fnv_game::{combat::HEALTH, functions::actor};
    let (data, forms, refs) = script_data(true, "Pools.esm", "RestoreAV 8 2");
    let pc = FormId::PLAYER_REF;
    for perm in [-3., 0., 5.] {
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), Default::default());
        let ch = g.player.oblivion.as_mut().unwrap();
        ch.max_health = 80.;
        ch.health = 76.; // four points of direct damage
        g.extra.entry(pc).or_default().av_permanent.insert(HEALTH,perm);
        actor::add_damage(&mut g,pc,HEALTH,6.);
        for code in [17, 1009] {
            actor::add_damage(&mut g,pc,code,9.);
        }
        let before = av(&mut g, pc, HEALTH, false);
        actor::restore_oblivion_health(&mut g,pc,8.);
        assert_eq!(g.player.oblivion.as_ref().unwrap().health,78.);
        assert_eq!(actor::damage(&g,pc,HEALTH),0.);
        assert_eq!(av(&mut g,pc,HEALTH,false),(before+8.).min(80.+perm));
        assert_eq!(g.extra[&pc].av_permanent[&HEALTH],perm);
        for code in [17,1009] { assert_eq!(actor::damage(&g,pc,code),9.); }
        assert_eq!(actor::damage(&g,pc,22),0.);
        actor::restore_oblivion_health(&mut g,pc,100.);
        assert_eq!(g.player.oblivion.as_ref().unwrap().health,80.);
        assert_eq!(av(&mut g,pc,HEALTH,false),80.+perm.min(0.));
    }
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), Default::default());
    let ch = g.player.oblivion.as_mut().unwrap();
    ch.max_health = 80.;
    ch.health = 80.;
    g.extra.entry(pc).or_default().av_temporary.insert(HEALTH,10.);
    actor::add_damage(&mut g,pc,HEALTH,84.);
    assert_eq!(av(&mut g,pc,HEALTH,false),6.);
    actor::restore_oblivion_health(&mut g,pc,3.);
    assert_eq!(av(&mut g,pc,HEALTH,false),9.);
    assert_eq!(g.extra[&pc].obl_temp_damage[&HEALTH],1.);
    actor::restore_oblivion_health(&mut g,pc,5.);
    assert_eq!(g.player.oblivion.as_ref().unwrap().health,4.);
    assert_eq!(av(&mut g,pc,HEALTH,false),14.);
    g.extra.get_mut(&pc).unwrap().av_temporary.remove(&HEALTH);
    assert_eq!(av(&mut g,pc,HEALTH,false),4.);
    g.run_result(0, RunCtx { self_ref: Some(pc), ..Default::default() });
    assert_eq!(av(&mut g,pc,HEALTH,false),6.);
    for sleeping in [false,true] {
        g.pass_hours(1.,sleeping);
        assert_eq!(av(&mut g,pc,HEALTH,false),80.);
        actor::add_damage(&mut g,pc,HEALTH,14.);
    }
    for amount in [0.,-5.,f32::NAN,f32::INFINITY] {
        actor::restore_oblivion_health(&mut g,pc,amount);
        assert_eq!(av(&mut g,pc,HEALTH,false),66.);
    }
    g.extra.get_mut(&pc).unwrap().dead = true;
    actor::restore_oblivion_health(&mut g,pc,8.);
    assert_eq!(actor::damage(&g,pc,HEALTH),14.);
}

#[test]
fn tes4_reputation_modav_reads_and_restores() {
    use fnv_script::oblivion::{OP_GET_PC_FAME, OP_GET_PC_INFAMY};
    for (wire, opcode) in [(38, OP_GET_PC_FAME), (39, OP_GET_PC_INFAMY)] {
        let (data, forms, refs) = script_condition(true, "Signal.esm", &format!("ModAV {wire} 7\nif GetAV {wire} == 7\nSetAV 4 71\nendif\nif GetAV {wire} == 14\nSetAV 4 72\nendif"), wire);
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            Default::default(),
        );
        let player = FormId::PLAYER_REF;
        let info = data.infos.values().next().unwrap();
        let ctx = fnv_game::functions::Ctx {
            unit: "Read".into(),
            opcode,
            on: None,
            self_ref: None,
            action_ref: None,
            quest: None,
            inst: None,
            in_condition: false,
        };
        for (expected, speed) in [(7., 71.), (14., 72.)] {
            game.run_result(
                info.begin.unwrap(),
                RunCtx {
                    self_ref: Some(player),
                    ..Default::default()
                },
            );
            assert_eq!(
                game.eval_conditions(&info.conditions, Some(player), None, "INFO")[0].value,
                expected
            );
            assert_eq!(game.call_function(&ctx, &[]).num(), expected);
            assert_eq!(
                fnv_game::runner::call_value(&mut game, "player.GetAV Speed").unwrap(),
                speed
            );
        }
        let bytes = fnv_game::snapshot_serde::snapshot_to_vec(&game.snapshot()).unwrap();
        drop(game);
        let snap = fnv_game::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
        let mut restored = Game::restore(
            &data,
            World::restore(&forms, &refs, &snap.sim).unwrap(),
            Default::default(),
            &snap,
        )
        .unwrap();
        assert_eq!(
            restored.eval_conditions(&info.conditions, Some(player), None, "INFO")[0].value,
            14.
        );
    }
}

#[test]
fn tes4_reputation_modav_checks_subject_and_operation() {
    use fnv_game::trace::EventKind;
    for (src, subject) in [
        ("ModAV 38 5", None),
        ("ModAV 39 4", Some(FormId(2400))),
        ("ModAV 39 1.5", Some(FormId::PLAYER_REF)),
        ("SetAV 38 4", Some(FormId::PLAYER_REF)),
        ("ForceAV 39 2", Some(FormId::PLAYER_REF)),
    ] {
        let (data, forms, refs) = script_data(true, "Limit.esm", src);
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            Default::default(),
        );
        game.run_result(
            0,
            RunCtx {
                self_ref: subject,
                ..Default::default()
            },
        );
        assert_eq!(
            (game.oblivion_scripts.fame, game.oblivion_scripts.infamy),
            (0, 0)
        );
        assert!(
            game.events
                .iter()
                .any(|e| matches!(e.kind, EventKind::CallFailed { .. })),
            "{src}"
        );
    }
    for name in ["FalloutNV.esm", "TaleOfTwoWastelands.esm"] {
        let (data, forms, refs) = script_data(false, name, "ModAV 38 5\nModAV 39 4");
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            Default::default(),
        );
        game.run_result(
            0,
            RunCtx {
                self_ref: Some(FormId::PLAYER_REF),
                ..Default::default()
            },
        );
        assert!(!game.is_oblivion());
        assert_eq!(
            (game.oblivion_scripts.fame, game.oblivion_scripts.infamy),
            (0, 0)
        );
    }
}

#[test]
fn tes4_reputation_modav_winning_quest_unit() {
    // Independent script on a quest result, with an explicit player SCRO overriding self.
    for (id, label, prefix, patch) in [
        (3001, "North", false, None),
        (3912, "Nord", true, None),
        (3912, "Nord", true, Some(9)),
        (3912, "Nord", true, Some(0)),
    ] {
        // Keep the player in the first master when the quest changes load index.
        let quest_id = id | (u32::from(prefix) << 24);
        let plugin = |name: &str, masters: &[&str], amount: i32| {
            let mut bytes = header(true, masters);
            let mut body = sub(b"EDID", format!("{label}\0").as_bytes());
            if amount != 0 {
                body.extend(sub(b"INDX", &17i16.to_le_bytes()));
                body.extend(sub(b"QSDT", &[0]));
                let mut code = Vec::new();
                for wire in [38, 39] {
                    let compiled = fnv_script::compile::compile(
                        &format!("ModAV {wire} {amount}"),
                        &FunctionTable::builtin().unwrap(),
                        &NoNames,
                        None,
                    );
                    assert!(compiled.errors().next().is_none());
                    code.extend([0x1c, 0, 1, 0]);
                    code.extend(compiled.bytes);
                }
                let mut hdr = [0; 20];
                hdr[4..8].copy_from_slice(&1u32.to_le_bytes());
                hdr[8..12].copy_from_slice(&(code.len() as u32).to_le_bytes());
                body.extend(sub(b"SCHR", &hdr));
                body.extend(sub(b"SCDA", &code));
                body.extend(sub(b"SCRO", &FormId::PLAYER_REF.0.to_le_bytes()));
            }
            bytes.extend(grup_top(
                b"QUST",
                &rec(b"QUST", quest_id, &body, true),
                true,
            ));
            Plugin::parse(&bytes, name.into()).unwrap()
        };
        let mut plugins = vec![];
        if prefix {
            plugins.push(Plugin::parse(&header(true, &[]), "Prior.esm".into()).unwrap());
        }
        plugins.push(plugin(
            "Map.esm",
            if prefix { &["Prior.esm"] } else { &[] },
            3,
        ));
        if let Some(n) = patch {
            plugins.push(plugin("Change.esp", &["Prior.esm", "Map.esm"], n));
        }
        let (data, forms, refs) = build(true, plugins);
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            Default::default(),
        );
        let q = &data.quests[&FormId(quest_id)];
        let unit = q.stages.get(&17).and_then(|entries| entries[0].unit);
        assert_eq!(unit.is_some(), patch != Some(0));
        if let Some(unit) = unit {
            game.run_result(
                unit,
                RunCtx {
                    quest: Some(q.form),
                    self_ref: Some(FormId(2400)),
                    ..Default::default()
                },
            );
        }
        let expected = patch.unwrap_or(3);
        assert_eq!(
            (game.oblivion_scripts.fame, game.oblivion_scripts.infamy),
            (expected, expected)
        );
    }
}

#[test]
fn tes4_reputation_modav_integer_bounds() {
    let (data, forms, refs) = script_data(true, "Edge.esm", "ModAV 38 12\nModAV 39 -9");
    let mut game = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        Default::default(),
    );
    game.oblivion_scripts.fame = i32::MAX - 2;
    game.oblivion_scripts.infamy = 7;
    game.run_result(
        0,
        RunCtx {
            self_ref: Some(FormId::PLAYER_REF),
            ..Default::default()
        },
    );
    assert_eq!(
        (game.oblivion_scripts.fame, game.oblivion_scripts.infamy),
        (i32::MAX, 0)
    );
}

mod t159b {
    use super::*;
    use fnv_game::functions::actor_value;
    use fnv_script::vm::{ArgValue, Value};

    #[derive(Clone, Copy)]
    struct Pool {
        spell: u16,
        flags: u32,
        int: u8,
        mult: Option<f32>,
        bonus: u8,
        size: usize,
        missing_data: bool,
    }
    impl Pool {
        fn authored(spell: u16) -> Self {
            Self {
                spell,
                flags: 0,
                int: 44,
                mult: None,
                bonus: 0,
                size: 16,
                missing_data: false,
            }
        }
        fn auto(mult: f32) -> Self {
            Self {
                flags: 16,
                mult: Some(mult),
                ..Self::authored(110)
            }
        }

        fn plugin(self, id: u32, label: &str, patch: bool, expected: u16) -> Plugin {
            let mut bytes = if patch {
                header(true, &["Pool.esm"])
            } else {
                header(true, &[])
            };
            let named = |kind: &str| {
                let name = format!("{label}{kind}\0");
                [sub(b"EDID", name.as_bytes()), sub(b"FULL", name.as_bytes())].concat()
            };
            let mut acbs = [0u8; 17];
            acbs[..4].copy_from_slice(&self.flags.to_le_bytes());
            acbs[4..6].copy_from_slice(&self.spell.to_le_bytes());
            acbs[6..8].copy_from_slice(&219u16.to_le_bytes());
            acbs[10] = 1;
            let mut body = named("N");
            if self.size > 0 {
                body.extend(sub(b"ACBS", &acbs[..self.size]));
            }
            body.extend(sub(b"RNAM", &(id + 3).to_le_bytes()));
            body.extend(sub(b"CNAM", &(id + 4).to_le_bytes()));
            if !self.missing_data {
                let mut stats = [0; 33];
                stats[21] = 80;
                stats[26] = self.int;
                body.extend(sub(b"DATA", &stats));
            }
            bytes.extend(grup_top(b"NPC_", &rec(b"NPC_", id, &body, true), true));
            let mut settings = vec![];
            for (offset, key, val) in [
                (6, "fNPCBaseMagickaMult", self.mult),
                (7, "fPCBaseMagickaMult", Some(if patch { 3. } else { 1. })),
            ] {
                if let Some(v) = val {
                    settings.extend(rec(
                        b"GMST",
                        id + offset,
                        &[
                            sub(b"EDID", format!("{key}\0").as_bytes()),
                            sub(b"DATA", &v.to_le_bytes()),
                        ]
                        .concat(),
                        true,
                    ));
                }
            }
            bytes.extend(grup_top(b"GMST", &settings, true));
            if !patch {
                let mut race = named("R");
                if self.bonus != 0 {
                    race.extend(sub(b"SPLO", &(id + 5).to_le_bytes()));
                    let mut m = [0; 44];
                    m[0] = 2;
                    bytes.extend(grup_top(
                        b"MGEF",
                        &rec(
                            b"MGEF",
                            id + 8,
                            &[sub(b"EDID", b"FOSP\0"), sub(b"DATA", &m)].concat(),
                            true,
                        ),
                        true,
                    ));
                    let mut effect = [0; 24];
                    effect[..4].copy_from_slice(b"FOSP");
                    effect[4] = self.bonus;
                    let mut spell = [0; 16];
                    spell[0] = 4;
                    let sp = [
                        named("A"),
                        sub(b"SPIT", &spell),
                        sub(b"EFID", b"FOSP"),
                        sub(b"EFIT", &effect),
                    ]
                    .concat();
                    bytes.extend(grup_top(b"SPEL", &rec(b"SPEL", id + 5, &sp, true), true));
                }
                bytes.extend(grup_top(b"RACE", &rec(b"RACE", id + 3, &race, true), true));
                bytes.extend(grup_top(
                    b"CLAS",
                    &rec(b"CLAS", id + 4, &named("C"), true),
                    true,
                ));
                bytes.extend(grup_top(
                    b"CREA",
                    &rec(b"CREA", id + 12, &named("Beast"), true),
                    true,
                ));
                let entry = [1u32.to_le_bytes(), id.to_le_bytes(), 1u32.to_le_bytes()].concat();
                bytes.extend(grup_top(
                    b"LVLC",
                    &rec(b"LVLC", id + 13, &sub(b"LVLO", &entry), true),
                    true,
                ));
                let mut refs = vec![];
                for (sig, r, base) in [
                    (b"ACHR", id + 1, id),
                    (b"ACRE", id + 11, id + 12),
                    (b"REFR", id + 14, id + 13),
                ] {
                    refs.extend(rec(sig, r, &sub(b"NAME", &base.to_le_bytes()), true));
                }
                let cell = [
                    rec(b"CELL", id + 2, &named("Room"), true),
                    group(id + 2, 6, &group(id + 2, 8, &refs, true), true),
                ]
                .concat();
                bytes.extend(grup_top(b"CELL", &cell, true));
                let table = FunctionTable::builtin().unwrap();
                let script = |source: &str| {
                    let code = fnv_script::compile::compile(source, &table, &NoNames, None);
                    assert!(code.errors().next().is_none(), "{:?}", code.diags);
                    let mut hdr = [0; 20];
                    hdr[8..12].copy_from_slice(&(code.bytes.len() as u32).to_le_bytes());
                    [sub(b"SCHR", &hdr), sub(b"SCDA", &code.bytes)].concat()
                };
                let src = format!(
                    "if GetAV 9 == {expected}\nSetAV 4 71\nendif\nif GetBaseAV 9 == {expected}\nModAV 4 3\nendif\nSetAV 1 80\nModAV 1 10\nModAV 9 -15"
                );
                let mut info = vec![];
                for op in [14u16, 277] {
                    let mut cond = [0; 24];
                    cond[4..8].copy_from_slice(&f32::from(expected).to_le_bytes());
                    cond[8..10].copy_from_slice(&op.to_le_bytes());
                    cond[12] = 9;
                    info.extend(sub(b"CTDA", &cond));
                }
                info.extend(script(&src));
                let mut responses = rec(b"INFO", id + 10, &info, true);
                for (offset, statement) in [
                    (15, "SetAV 1 80"),
                    (16, "ModAV 1 10"),
                    (17, "DamageAV 9 12"),
                    (18, "RestoreAV 9 7"),
                    (19, "SetAV 9 82"),
                ] {
                    responses.extend(rec(b"INFO", id + offset, &script(statement), true));
                }
                let dial = [
                    rec(b"DIAL", id + 9, &named("Talk"), true),
                    group(id + 9, 7, &responses, true),
                ]
                .concat();
                bytes.extend(grup_top(b"DIAL", &dial, true));
            }
            Plugin::parse(&bytes, if patch { "Change.esp" } else { "Pool.esm" }.into()).unwrap()
        }
    }

    fn run(
        pool: Pool,
        patch: Option<Pool>,
        shift: bool,
        expected: u16,
        f: impl FnOnce(&mut Game<'_>, u32),
    ) {
        let (id, label) = if shift {
            (7111, "Brise")
        } else {
            (4200, "Breeze")
        };
        let mut plugins = vec![];
        if shift {
            plugins.push(Plugin::parse(&header(true, &[]), "First.esm".into()).unwrap());
        }
        plugins.push(pool.plugin(id, label, false, expected));
        if let Some(next) = patch {
            plugins.push(next.plugin(id, "Alter", true, expected));
        }
        let (data, forms, refs) = build(true, plugins);
        let mut g = Game::new(
            &data,
            World::new(&forms, &refs, Default::default()),
            Default::default(),
        );
        f(&mut g, id + if shift { 1 << 24 } else { 0 });
    }
    fn check(g: &mut Game<'_>, r: FormId, base: f64, current: f64) {
        let code = OblivionAv::Magicka.to_game_av_code();
        assert_eq!(g.base_actor_value(r, code), Ok(base));
        assert_eq!(inspect_actor_value_base(g, r, code), Ok(base));
        assert_eq!(actor_value(g, r, code), Ok(current));
        assert_eq!(inspect_actor_value(g, r, code), Ok(current));
        assert_eq!(av(g, r, code, true), base);
        assert_eq!(av(g, r, code, false), current);
    }
    fn exercise(g: &mut Game<'_>, id: u32, expected: u16) {
        let r = FormId(id + 1);
        let value = f64::from(expected);
        check(g, r, value, value);
        check(g, FormId(id + 14), value, value);
        assert_eq!(av(g, r, OblivionAv::Fatigue.to_game_av_code(), true), 219.);
        let info = &g.data.infos[&FormId(id + 10)];
        let before = g.eval_conditions(&info.conditions, Some(r), None, "INFO");
        assert_eq!(before.len(), 2);
        assert!(before
            .iter()
            .all(|c| c.passed && c.value == value && c.on == Some(r.0)));
        g.run_result(
            info.begin.unwrap(),
            RunCtx {
                self_ref: Some(r),
                ..Default::default()
            },
        );
        assert_eq!(
            av(
                g,
                r,
                OblivionAv::Attribute(OblivionAttribute::Speed).to_game_av_code(),
                false
            ),
            74.
        );
        assert_eq!(
            av(
                g,
                r,
                OblivionAv::Attribute(OblivionAttribute::Intelligence).to_game_av_code(),
                false
            ),
            90.
        );
        check(g, r, value, value - 15.);
        let after = g.eval_conditions(&info.conditions, Some(r), None, "INFO");
        assert!(!after[0].passed && after[1].passed);
        assert_eq!(after[0].value, value - 15.);
        check(g, FormId(id + 14), value, value);
    }
    #[test]
    fn authored_and_remapped() {
        // Offset alone does not imply AutoCalc or require a multiplier.
        run(
            Pool {
                flags: 0x80,
                ..Pool::authored(55)
            },
            None,
            false,
            55,
            |g, id| exercise(g, id, 55),
        );
        for v in [230, 0, 50, 55, 66, 100, 137, 150] {
            run(Pool::authored(v), None, v % 2 == 1, v, |g, id| {
                exercise(g, id, v)
            });
        }
        run(
            Pool::authored(50),
            Some(Pool::authored(999)),
            true,
            999,
            |g, id| exercise(g, id, 999),
        );
    }
    #[test]
    fn fixed_autocalc() {
        for (mult, v) in [(1.5, 110), (0., 44), (2., 132), (4., 220)] {
            run(
                Pool::auto(1.5),
                Some(Pool {
                    spell: 999,
                    ..Pool::auto(mult)
                }),
                true,
                v,
                |g, id| exercise(g, id, v),
            );
        }
        run(
            Pool {
                int: 53,
                ..Pool::auto(1.5)
            },
            None,
            false,
            132,
            |g, id| exercise(g, id, 132),
        );
    }
    #[test]
    fn unsupported_inputs() {
        let code = OblivionAv::Magicka.to_game_av_code();
        let auto = Pool::auto(1.5);
        for (pool, why) in [
            (
                Pool {
                    flags: 0x90,
                    ..auto
                },
                "Intelligence",
            ),
            (
                Pool {
                    missing_data: true,
                    ..auto
                },
                "DATA",
            ),
            (Pool { size: 0, ..auto }, "ACBS"),
            (Pool { size: 8, ..auto }, "ACBS"),
            (Pool { size: 17, ..auto }, "ACBS"),
            (Pool { mult: None, ..auto }, "fNPCBaseMagickaMult"),
            (Pool::auto(-1.), "fNPCBaseMagickaMult"),
            (Pool::auto(f32::INFINITY), "fNPCBaseMagickaMult"),
            (Pool::auto(f32::NAN), "fNPCBaseMagickaMult"),
        ] {
            run(pool, None, false, 0, |g, id| {
                assert!(inspect_actor_value_base(g, FormId(id + 1), code)
                    .unwrap_err()
                    .contains(why));
                for r in [FormId(id + 11), FormId(id + 99), FormId(id)] {
                    assert!(inspect_actor_value_base(g, r, code).is_err());
                }
            });
        }
    }
    fn cold(g: &mut Game<'_>) {
        let bytes = fnv_game::snapshot_serde::snapshot_to_vec(&g.snapshot()).unwrap();
        let snap = fnv_game::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
        *g = Game::restore(
            g.data,
            World::restore(g.world.forms, g.world.placed, &snap.sim).unwrap(),
            g.cfg,
            &snap,
        )
        .unwrap();
    }
    #[test]
    fn racial_effects_and_persistence() {
        for (pool, base) in [
            (Pool::authored(150), 150.),
            (
                Pool {
                    int: 54,
                    ..Pool::auto(1.5)
                },
                135.,
            ),
        ] {
            for bonus in [50, 100] {
                run(
                    Pool { bonus, ..pool },
                    None,
                    bonus == 50,
                    base as u16,
                    |g, id| {
                        let r = FormId(id + 1);
                        check(g, r, base, base);
                        g.set_loaded([FormId(id + 2)].into_iter().collect());
                        for _ in 0..2 {
                            g.sync_actor_effects(r);
                        }
                        check(g, r, base, base + f64::from(bonus));
                        let unit = g.data.infos[&FormId(id + 10)].begin.unwrap();
                        g.run_result(
                            unit,
                            RunCtx {
                                self_ref: Some(r),
                                ..Default::default()
                            },
                        );
                        cold(g);
                        g.set_loaded([FormId(id + 2)].into_iter().collect());
                        for _ in 0..2 {
                            g.sync_actor_effects(r);
                        }
                        check(g, r, base, base + f64::from(bonus) - 15.);
                        let ctx = fnv_game::functions::Ctx {
                            unit: "Remove".into(),
                            opcode: 0x101d,
                            on: Some(r),
                            self_ref: None,
                            action_ref: None,
                            quest: None,
                            inst: None,
                            in_condition: false,
                        };
                        assert_eq!(
                            g.call_function(&ctx, &[ArgValue::Value(Value::Ref(id + 5))])
                                .num(),
                            1.
                        );
                        g.sync_actor_effects(r);
                        check(g, r, base, base - 15.);
                        cold(g);
                        g.set_loaded([FormId(id + 2)].into_iter().collect());
                        g.sync_actor_effects(r);
                        check(g, r, base, base - 15.);
                    },
                );
            }
        }
    }

    #[test]
    fn invalid_setting_kind_and_player_isolation() {
        let code = OblivionAv::Magicka.to_game_av_code();
        let (data, mut forms, refs) =
            build(true, vec![Pool::auto(1.5).plugin(4200, "Oak", false, 110)]);
        forms.settings.insert(
            "fnpcbasemagickamult".into(),
            fnv_sim::settings::Setting::Int(2),
        );
        let g = Game::new(
            &data,
            World::new(&forms, &refs, Default::default()),
            Default::default(),
        );
        assert!(inspect_actor_value_base(&g, FormId(4201), code)
            .unwrap_err()
            .contains("fNPCBaseMagickaMult"));
        assert_eq!(
            inspect_actor_value_base(&g, FormId::PLAYER_REF, code).unwrap(),
            f64::from(g.player.oblivion.as_ref().unwrap().max_magicka())
        );
        for name in ["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm"] {
            let (data, forms, refs) = script_data(false, name, "SetAV 10 7");
            let g = Game::new(
                &data,
                World::new(&forms, &refs, Default::default()),
                Default::default(),
            );
            assert!(!g.is_oblivion());
            assert_eq!(inspect_actor_value_base(&g, FormId(4201), code), Ok(0.));
        }
    }

    #[test]
    fn layers_do_not_rebake() {
        run(Pool::auto(1.5), None, false, 110, |g, id| {
            let actor = FormId(id + 1);
            let code = OblivionAv::Magicka.to_game_av_code();
            let ctx = RunCtx {
                self_ref: Some(actor),
                ..Default::default()
            };
            check(g, actor, 110., 110.);
            g.world
                .change_setting("fPCBaseMagickaMult", fnv_sim::settings::Setting::Float(3.))
                .unwrap();
            check(g, actor, 110., 110.);
            // Run each compiled TES4 operand separately to observe intermediate layers.
            let int = OblivionAv::Attribute(OblivionAttribute::Intelligence).to_game_av_code();
            g.run_result(g.data.infos[&FormId(id + 15)].begin.unwrap(), ctx);
            assert_eq!(av(g, actor, int, false), 80.);
            check(g, actor, 110., 110.);
            g.run_result(g.data.infos[&FormId(id + 16)].begin.unwrap(), ctx);
            assert_eq!(av(g, actor, int, false), 90.);
            check(g, actor, 110., 110.);
            g.run_result(g.data.infos[&FormId(id + 17)].begin.unwrap(), ctx);
            check(g, actor, 110., 98.);
            g.run_result(g.data.infos[&FormId(id + 18)].begin.unwrap(), ctx);
            check(g, actor, 110., 105.);
            g.run_result(g.data.infos[&FormId(id + 19)].begin.unwrap(), ctx);
            assert_eq!(inspect_actor_value_base(g, actor, code), Ok(82.));
            assert_eq!(g.base_actor_value(actor, code), Ok(110.));
            cold(g);
            assert_eq!(inspect_actor_value_base(g, actor, code), Ok(82.));
            assert_eq!(g.base_actor_value(actor, code), Ok(110.));
        });
    }
}
