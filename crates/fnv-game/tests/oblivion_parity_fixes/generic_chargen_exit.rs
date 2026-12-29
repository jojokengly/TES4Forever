use super::*;
use fnv_game::game::ActMode;
use fnv_script::compile::{compile, Env, FormInfo};
use fnv_script::unit::RefSlot;

struct Names(u32);
impl Env for Names {
    fn form(&self, name: &str) -> Option<FormInfo> {
        let (form, sig) = match name.to_ascii_lowercase().as_str() {
            "route" => (self.0, *b"QUST"),
            "shard" => (0x7051, *b"MISC"),
            "prism" => (0x7052, *b"MISC"),
            "gamedayspassed" => (0x7053, *b"GLOB"),
            _ => return None,
        };
        Some(FormInfo { form, sig })
    }
    fn info(&self, id: u32) -> Option<FormInfo> {
        ["route", "shard", "prism", "gamedayspassed"]
            .iter()
            .filter_map(|n| self.form(n))
            .find(|f| f.form == id)
    }
    fn editor_id(&self, _: u32) -> Option<String> {
        None
    }
    fn local_form(&self, id: u32) -> Option<u32> {
        Some(id)
    }
    fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> {
        None
    }
}

fn script(q: u32, id: u32, src: &str) -> Vec<u8> {
    let mut table = FunctionTable::builtin().unwrap();
    obl::apply_overrides(&mut table).unwrap();
    let mut unit = compile(src, &table, &Names(q), None);
    // The source compiler emits only empty button trailers. Encode the synthetic
    // OnActivate block directly using the TES4 MessageBoxButtons wire format.
    if src.contains("begin GameMode") {
        let mut args = 1u16.to_le_bytes().to_vec();
        let question = b"Select a lens";
        args.extend((question.len() as u16).to_le_bytes());
        args.extend(question);
        args.extend(0u16.to_le_bytes());
        args.extend(2u16.to_le_bytes());
        for label in [b"Amber", b"Azure"] {
            args.extend(0u16.to_le_bytes());
            args.extend((label.len() as u16).to_le_bytes());
            args.extend(label);
        }
        let mut block = vec![16, 0, 6, 0, 2, 0];
        block.extend(((args.len() + 4) as u32).to_le_bytes());
        block.extend(obl::OP_MESSAGE_BOX.to_le_bytes());
        block.extend((args.len() as u16).to_le_bytes());
        block.extend(args);
        block.extend([17, 0, 0, 0]);
        unit.bytes.splice(4..4, block);
    }
    assert!(unit.errors().next().is_none(), "{:?}", unit.diags);
    let refs: Vec<_> = unit
        .refs
        .iter()
        .map(|slot| match slot {
            RefSlot::Form(id) => *id,
            _ => panic!("unexpected variable"),
        })
        .collect();
    let mut header = [0; 20];
    header[4..8].copy_from_slice(&(refs.len() as u32).to_le_bytes());
    header[8..12].copy_from_slice(&(unit.bytes.len() as u32).to_le_bytes());
    header[12..16].copy_from_slice(&(unit.variables.len() as u32).to_le_bytes());
    header[18] = 1;
    let mut fields = vec![
        sub(b"EDID", format!("Facet{id}\0").as_bytes()),
        sub(b"SCHR", &header),
        sub(b"SCDA", &unit.bytes),
    ];
    for var in &unit.variables {
        let mut slot = [0; 24];
        slot[..4].copy_from_slice(&var.index.to_le_bytes());
        slot[16] = 1;
        fields.push(sub(b"SLSD", &slot));
        fields.push(sub(b"SCVR", format!("{}\0", var.name).as_bytes()));
    }
    fields.extend(refs.iter().map(|id| sub(b"SCRO", &id.to_le_bytes())));
    group(b"SCPT", id, &fields)
}

fn group(sig: &[u8; 4], id: u32, fields: &[Vec<u8>]) -> Vec<u8> {
    grup_top(sig, &rec(sig, id, 0, &fields.concat(), true), true)
}

fn quest(id: u32) -> Vec<u8> {
    let mut fields = vec![sub(b"EDID", b"Route\0")];
    for n in [23i16, 37] {
        fields.push(sub(b"INDX", &n.to_le_bytes()));
        fields.push(sub(b"QSDT", &[0]));
    }
    group(b"QUST", id, &fields)
}

fn placed(cell: u32, id: u32, base: u32, dest: Option<u32>) -> Vec<u8> {
    let mut fields = sub(b"NAME", &base.to_le_bytes());
    fields.extend(sub(b"DATA", &[0; 24]));
    if let Some(other) = dest {
        let mut link = other.to_le_bytes().to_vec();
        link.extend([0; 24]);
        fields.extend(sub(b"XTEL", &link));
    }
    let child = grup_children(cell, 8, &rec(b"REFR", id, 0, &fields, true), true);
    grup_top(
        b"CELL",
        &[
            rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), true),
            grup_children(cell, 6, &child, true),
        ]
        .concat(),
        true,
    )
}

#[test]
fn winning_door_script_controls_choice_and_travel() {
    for (base, q, patch, answer) in [
        (0x4bed6, 0x7031, false, None),
        (0x4bed6, 0x7031, false, Some(0)),
        (0x4bed6, 0x7031, true, Some(0)),
        (0x7123, 0x7131, false, Some(1)),
        (0x4bed6, 0x7031, false, Some(1)),
    ] {
        let door = FormId(base + 1);
        let binding = |id: u32| group(b"DOOR", base, &[sub(b"SCRI", &id.to_le_bytes())]);
        let prompt = |id, outcome: &str| {
            script(
                q,
                id,
                &format!(
                    r#"scn Facet{id}
short chosen
begin GameMode
set chosen to GetButtonPressed
if chosen == 0
{outcome}
elseif chosen == 1
ShowClassMenu
endif
end"#
                ),
            )
        };
        let groups = [
            quest(q),
            binding(0x7041),
            prompt(0x7041, "SetStage Route 23\nSetCrimeGold 0\nActivate"),
            prompt(0x7042, "SetStage Route 37"),
            placed(0x7320, door.0, base, Some(base + 2)),
            placed(0x7321, base + 2, base, None),
        ];
        let overrides = if patch { vec![binding(0x7042)] } else { vec![] };
        let (data, forms, refs) = build_layers(true, &groups, &overrides);
        let world = || World::new(&forms, &refs, SimConfig::default());
        let mut game = Game::new(&data, world(), GameConfig::default());
        game.loaded_cells.insert(FormId(0x7320));
        game.oblivion_scripts.crime_gold = 150;
        game.activate(FormId::PLAYER_REF, door, ActMode::Hand)
            .unwrap();
        assert!(game.front_box_state().is_some_and(|b| b.waiting()));
        game.tick();
        assert!(!game.quests.contains_key(&FormId(q)));
        if let Some(i) = answer {
            game.set_front_box_button(i).unwrap();
            let _ = game.set_front_box_button(1 - i);
        }
        game.close_menu();
        game.tick();
        game.tick();
        let travel = answer == Some(0) && !patch;
        assert_eq!(
            game.cell_of(FormId::PLAYER_REF),
            Some(FormId(if travel { 0x7321 } else { 0x900 }))
        );
        if answer == Some(1) {
            assert_eq!(game.oblivion_scripts.menu_requests, ["ClassMenu"]);
            game.close_menu();
        }
        let stage_attempts = game.events.iter().filter(|event| matches!(event.kind,
            EventKind::StageSet { quest, .. } | EventKind::StageIgnored { quest, .. } if quest == FormId(q)
        )).count();
        assert_eq!(stage_attempts, usize::from(answer == Some(0)));
        let saved = game.snapshot();
        let restored = Game::restore(&data, world(), GameConfig::default(), &saved).unwrap();
        for g in [&game, &restored] {
            assert_eq!(
                g.quests.get(&FormId(q)).map(|v| v.stage()),
                (answer == Some(0)).then_some(if patch { 37 } else { 23 })
            );
            assert_eq!(g.oblivion_scripts.crime_gold, if travel { 0 } else { 150 });
            assert!(g.front_box_state().is_none());
        }
    }
}

#[test]
fn winning_chargen_inputs_follow_links() {
    let race = |name: &[u8], flag: u8| {
        let mut data = [0; 36];
        data[32] = flag;
        group(
            b"RACE",
            0x7241,
            &[
                sub(b"FULL", name),
                sub(b"DATA", &data),
                sub(
                    b"ATTR",
                    &[
                        31, 32, 33, 34, 35, 36, 37, 38, 41, 42, 43, 44, 45, 46, 47, 48,
                    ],
                ),
                sub(b"SPLO", &0x7244u32.to_le_bytes()),
            ],
        )
    };
    let mut class: Vec<_> = [0u32, 4, 1, 12, 14, 16, 18, 20, 22, 24, 1, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    class.extend([0; 4]);
    let mut effect = [0; 24];
    effect[..4].copy_from_slice(b"FOSP");
    effect[4] = 17;
    let mut spell = [0; 16];
    spell[0] = 4;
    let groups = [
        race(b"Cloud\0", 1),
        group(
            b"CLAS",
            0x7242,
            &[sub(b"FULL", b"Orfebre\0"), sub(b"DATA", &class)],
        ),
        group(
            b"BSGN",
            0x7243,
            &[
                sub(b"FULL", b"Luciole\0"),
                sub(b"SPLO", &0x7244u32.to_le_bytes()),
            ],
        ),
        group(
            b"SPEL",
            0x7244,
            &[
                sub(b"SPIT", &spell),
                sub(b"EFID", b"FOSP"),
                sub(b"EFIT", &effect),
            ],
        ),
    ];
    for flag in [0, 1] {
        let (data, _, _) = build_layers(true, &groups, &[race(b"Nuage\0", flag)]);
        let records = &data.chargen_records;
        assert_eq!(records.races.len(), flag as usize);
        if flag != 0 {
            let race = &records.races[&FormId(0x7241)];
            assert_eq!(race.name, "Nuage");
            assert_eq!(race.attributes[1][2], 43);
            assert_eq!(records.magicka(&race.spells), 17.0);
        }
        let sign = &records.signs[&FormId(0x7243)];
        assert_eq!(sign.name, "Luciole");
        assert_eq!(records.magicka(&sign.spells), 17.0);
        let class = &records.classes[&FormId(0x7242)];
        assert_eq!(class.name, "Orfebre");
        assert_eq!(class.major_skills[3] as u8, 18);
        assert_eq!(class.specialization as u8, 1);
        assert_eq!(class.primary_attributes[1] as u8, 4);
    }
}

#[test]
fn container_effect_uses_clock_inventory_and_winning_binding() {
    let q = 0x7031;
    let binding = |id: u32| {
        group(
            b"CONT",
            0x7021,
            &[sub(b"DATA", &[0; 5]), sub(b"SCRI", &id.to_le_bytes())],
        )
    };
    let hit = |id, n, stage| {
        script(q,id,&format!("scn Facet{id}\nbegin OnMagicEffectHit\nif GameDaysPassed >= 6\nRemoveItem Shard 1\nAddItem Prism {n}\nSetStage Route {stage}\nendif\nend"))
    };
    let groups = [
        quest(q),
        binding(0x7041),
        hit(0x7041, 1, 23),
        hit(0x7042, 2, 37),
        group(b"MISC", 0x7051, &[sub(b"EDID", b"Shard\0")]),
        group(b"MISC", 0x7052, &[sub(b"EDID", b"Prism\0")]),
        group(
            b"GLOB",
            0x7053,
            &[
                sub(b"EDID", b"GameDaysPassed\0"),
                sub(b"FNAM", b"f"),
                sub(b"FLTV", &0f32.to_le_bytes()),
            ],
        ),
        group(b"SPEL", 0x7054, &[sub(b"EFID", b"FIDG")]),
        placed(0x7320, 0x7022, 0x7021, None),
    ];
    for (patch, day, n) in [
        (vec![], 5., 0),
        (vec![], 7., 1),
        (vec![binding(0x7042)], 7., 2),
        (
            vec![group(b"CONT", 0x7021, &[sub(b"DATA", &[0; 5])])],
            7.,
            0,
        ),
    ] {
        let (data, forms, refs) = build_layers(true, &groups, &patch);
        let mut g = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            GameConfig::default(),
        );
        let target = FormId(0x7022);
        g.world.add_item(target, FormId(0x7051), 1).unwrap();
        g.set_global_by_script(FormId(0x7053), day).unwrap();
        let result = g.call_function(
            &make_ctx(obl::OP_CAST, Some(FormId::PLAYER_REF)),
            &[
                ArgValue::Value(Value::Ref(0x7054)),
                ArgValue::Value(Value::Ref(target.0)),
            ],
        );
        assert_eq!(result, Value::Num(1.));
        assert_eq!(g.world.item_count(target, FormId(0x7052)).unwrap(), n);
        assert_eq!(
            g.world.item_count(target, FormId(0x7051)).unwrap(),
            i32::from(n == 0)
        );
        assert_eq!(
            g.quests.get(&FormId(q)).map(|v| v.stage()),
            (n > 0).then_some(if n == 1 { 23 } else { 37 })
        );
    }
}

#[test]
fn absent_door_script_or_quest_never_invents_an_outcome() {
    let door = group(b"DOOR", 0x7520, &[sub(b"SCRI", &0x7521u32.to_le_bytes())]);
    let reference = placed(0x7522, 0x7523, 0x7520, None);
    let handler = script(
        0x7524,
        0x7521,
        "scn Facet29985\nbegin OnActivate\nSetStage Route 23\nend",
    );
    for groups in [
        vec![],
        vec![door.clone(), reference.clone()],
        vec![door, reference, handler],
    ] {
        let (data, forms, refs) = build_game_data(true, &groups);
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            GameConfig::default(),
        );
        game.oblivion_scripts.crime_gold = 150;
        let _ = game.activate(FormId::PLAYER_REF, FormId(0x7523), ActMode::Hand);
        game.tick();
        assert!(!game.quests.contains_key(&FormId(0x7524)));
        assert!(game.front_box_state().is_none());
        assert_eq!(game.oblivion_scripts.crime_gold, 150);
        assert_eq!(game.cell_of(FormId::PLAYER_REF), Some(FormId(0x900)));
    }
}
