//! TES4 `NPC_.DATA` personality -> `ActorDef::disposition_base` regression controls.
//!
//! Synthetic records with original test values only. Covers: authored low personality kept
//! for both auto-calc and hand-set NPCs, absent / zero personality falling back to the
//! neutral default, a winning override plugin replacing the base value, a remapped
//! FormID, and FNV actors unaffected by the TES4 path.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable};
use std::path::Path;

const ACBS_AUTOCALC: u32 = 1 << 4;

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

/// TES4 `NPC_` with `ACBS` flags and an optional 33-byte `DATA` (21 skills, u16 health,
/// 2 unused, 8 attributes; personality is attribute index 6).
fn tes4_npc(id: u32, edid: &str, acbs_flags: u32, personality: Option<u8>) -> Vec<u8> {
    let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
    let mut acbs = acbs_flags.to_le_bytes().to_vec();
    acbs.extend_from_slice(&[0u8; 12]);
    body.extend_from_slice(&sub(b"ACBS", &acbs));
    if let Some(p) = personality {
        let mut data = vec![10u8; 21];
        data.extend_from_slice(&40u16.to_le_bytes());
        data.extend_from_slice(&[0, 0]);
        data.extend_from_slice(&[40, 41, 42, 43, 44, 45, p, 47]);
        body.extend_from_slice(&sub(b"DATA", &data));
    }
    rec(b"NPC_", id, &body, true)
}

fn plugin(name: &str, tes4: bool, masters: &[&str], npcs: &[Vec<u8>]) -> Plugin {
    let mut raw = header(tes4, masters);
    raw.extend_from_slice(&grup_top(b"NPC_", &npcs.concat(), tes4));
    Plugin::parse(&raw, name.into()).expect("synthetic plugin parses")
}

fn build(tes4: bool, plugins: Vec<Plugin>) -> (GameData, FormStore, RefTable) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema = Schema::load_dir(root.join(if tes4 { "schemas/oblivion" } else { "schemas/fnv" })).expect("schema");
    let table = FunctionTable::builtin().expect("fn table");
    let fns: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("fns");
    let lo = LoadOrder::new(&plugins).expect("load order");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &fns, &refs);
    (data, forms, refs)
}

fn disposition(data: &GameData, id: u32) -> i64 {
    data.actors.get(&FormId(id)).expect("actor decoded").disposition_base
}

const NPC_LOW_AUTO: u32 = 0x0000_7101;
const NPC_LOW_SET: u32 = 0x0000_7102;
const NPC_HIGH: u32 = 0x0000_7103;
const NPC_ZERO: u32 = 0x0000_7104;
const NPC_NO_DATA: u32 = 0x0000_7105;
const NPC_REMAPPED: u32 = 0x0000_9F01;

#[test]
fn tes4_authored_personality_is_kept_and_missing_falls_back_to_neutral() {
    let base = plugin(
        "Oblivion.esm",
        true,
        &[],
        &[
            tes4_npc(NPC_LOW_AUTO, "SynthLowAuto", ACBS_AUTOCALC, Some(22)),
            tes4_npc(NPC_LOW_SET, "SynthLowSet", 0, Some(22)),
            tes4_npc(NPC_HIGH, "SynthHigh", ACBS_AUTOCALC, Some(81)),
            tes4_npc(NPC_ZERO, "SynthZero", ACBS_AUTOCALC, Some(0)),
            tes4_npc(NPC_NO_DATA, "SynthNoData", 0, None),
            tes4_npc(NPC_REMAPPED, "SynthRemapped", ACBS_AUTOCALC, Some(22)),
        ],
    );
    let (data, _, _) = build(true, vec![base]);
    assert!(data.actors[&FormId(NPC_LOW_AUTO)].autocalc, "fixture sets the auto-calc flag");
    // Low authored personality is preserved regardless of the auto-calc flag.
    assert_eq!(disposition(&data, NPC_LOW_AUTO), 22);
    assert_eq!(disposition(&data, NPC_LOW_SET), 22);
    assert_eq!(disposition(&data, NPC_HIGH), 81);
    // Relationship, not identity: an unrelated FormID with the same data decodes the same.
    assert_eq!(disposition(&data, NPC_REMAPPED), 22);
    // Zero / absent personality never invents a value from the record: neutral default.
    assert_eq!(disposition(&data, NPC_ZERO), 50);
    assert_eq!(disposition(&data, NPC_NO_DATA), 50);
}

#[test]
fn tes4_winning_override_replaces_base_personality() {
    let base = plugin("Oblivion.esm", true, &[], &[tes4_npc(NPC_LOW_AUTO, "SynthLowAuto", ACBS_AUTOCALC, Some(22))]);
    let over = plugin(
        "SynthOverride.esp",
        true,
        &["Oblivion.esm"],
        &[tes4_npc(NPC_LOW_AUTO, "SynthLowAuto", ACBS_AUTOCALC, Some(64))],
    );
    let (data, _, _) = build(true, vec![base, over]);
    assert_eq!(disposition(&data, NPC_LOW_AUTO), 64, "winning override decides");

    // An override that drops DATA falls back to the neutral default, not the master's value.
    let base = plugin("Oblivion.esm", true, &[], &[tes4_npc(NPC_LOW_AUTO, "SynthLowAuto", ACBS_AUTOCALC, Some(22))]);
    let over = plugin("SynthOverride.esp", true, &["Oblivion.esm"], &[tes4_npc(NPC_LOW_AUTO, "SynthLowAuto", 0, None)]);
    let (data, _, _) = build(true, vec![base, over]);
    assert_eq!(disposition(&data, NPC_LOW_AUTO), 50);
}

#[test]
fn fnv_actors_do_not_take_the_tes4_personality_path() {
    // FNV NPC_ with no DATA/ACBS: the TES4-only fallback must not apply.
    let mut raw = header(false, &[]);
    raw.extend_from_slice(&grup_top(b"NPC_", &rec(b"NPC_", NPC_LOW_SET, &sub(b"EDID", b"SynthFnv\0"), false), false));
    let p = Plugin::parse(&raw, "FalloutNV.esm".into()).expect("fnv plugin parses");
    let (data, _, _) = build(false, vec![p]);
    assert_eq!(disposition(&data, NPC_LOW_SET), 0, "FNV keeps its own disposition_base source");
}

#[test]
fn effective_disposition_uses_winning_autocalc_personality() {
    use fnv_game::oblivion_scripts::effective_disposition;
    for (override_value, expected) in [(None, 25.0), (Some(65), 55.0)] {
        let mut plugins = vec![plugin("Base.esm", true, &[], &[
            tes4_npc(NPC_LOW_AUTO, "Speaker", ACBS_AUTOCALC, Some(25)),
            tes4_npc(NPC_LOW_SET, "Listener", 0, Some(25)),
        ])];
        if let Some(value) = override_value {
            plugins.push(plugin("Change.esp", true, &["Base.esm"], &[
                tes4_npc(NPC_LOW_AUTO, "Orateur", ACBS_AUTOCALC, Some(value)),
            ]));
        }
        let (data, forms, refs) = build(true, plugins);
        let mut world = fnv_sim::World::new(&forms, &refs, Default::default());
        let speaker = world.place(FormId(NPC_LOW_AUTO), None, [0.; 3], [0.; 3], 1).unwrap();
        let listener = world.place(FormId(NPC_LOW_SET), None, [0.; 3], [0.; 3], 1).unwrap();
        let game = fnv_game::Game::new(&data, world, Default::default());
        assert!(data.actors[&FormId(NPC_LOW_AUTO)].autocalc);
        assert_eq!(effective_disposition(&game, speaker, listener), expected);
    }
}

mod race_reactions {
    use super::*;
    use fnv_game::functions::Ctx;
    use fnv_game::oblivion_scripts::effective_disposition;
    use fnv_script::vm::{ArgValue, Value};

    const SOURCE: u32 = 0x6431;
    const TARGET: u32 = 0x6432;
    const OTHER: u32 = 0x6433;

    fn race(id: u32, name: &[u8], relation: Option<(u32, i32)>, tes4: bool) -> Vec<u8> {
        let mut body = sub(b"FULL", name);
        if let Some((target, modifier)) = relation {
            let mut pair = target.to_le_bytes().to_vec();
            pair.extend(modifier.to_le_bytes());
            body.extend(sub(b"XNAM", &pair));
        }
        rec(b"RACE", id, &body, tes4)
    }

    fn fixture(
        tes4: bool,
        shifted: bool,
        patch: Option<Vec<u8>>,
        source: Option<u32>,
    ) -> (GameData, FormStore, RefTable) {
        let mut plugins = Vec::new();
        if shifted {
            plugins.push(Plugin::parse(&header(tes4, &[]), "Preceding.esm".into()).unwrap());
        }
        let mut bytes = header(tes4, &[]);
        let races = [
            race(SOURCE, b"Nuage\0", Some((TARGET, -10)), tes4),
            race(TARGET, b"Pluie\0", Some((SOURCE, 10)), tes4),
            race(OTHER, b"Vent\0", None, tes4),
        ];
        bytes.extend(grup_top(b"RACE", &races.concat(), tes4));
        if tes4 {
            let npc = tes4_npc(NPC_LOW_AUTO, "Orateur", ACBS_AUTOCALC, Some(50));
            let mut body = npc[20..].to_vec();
            if let Some(race) = source {
                body.extend(sub(b"RNAM", &race.to_le_bytes()));
            }
            bytes.extend(grup_top(
                b"NPC_",
                &rec(b"NPC_", NPC_LOW_AUTO, &body, true),
                true,
            ));
        }
        plugins.push(Plugin::parse(&bytes, "Clouds.esm".into()).unwrap());
        if let Some(record) = patch {
            let mut bytes = header(tes4, &["Clouds.esm"]);
            bytes.extend(grup_top(b"RACE", &record, tes4));
            plugins.push(Plugin::parse(&bytes, "Weather.esp".into()).unwrap());
        }
        build(tes4, plugins)
    }

    fn check(
        shifted: bool,
        patch: Option<Vec<u8>>,
        source: Option<u32>,
        target: Option<u32>,
        expected: f64,
    ) {
        let (data, forms, refs) = fixture(true, shifted, patch, source);
        let global = |id| FormId(id | (u32::from(shifted) << 24));
        let mut world = fnv_sim::World::new(&forms, &refs, Default::default());
        let speaker = world
            .place(global(NPC_LOW_AUTO), None, [0.; 3], [0.; 3], 1)
            .unwrap();
        let mut game = fnv_game::Game::new(&data, world, Default::default());
        game.player.oblivion = None;
        game.player.race = target.map(global);
        let player = FormId::PLAYER_REF;
        assert_eq!(game.actor_race(speaker), source.map(global));
        assert_eq!(game.actor_race(player), target.map(global));
        let ctx = Ctx {
            unit: "Relations".into(),
            opcode: 0x104c,
            on: Some(speaker),
            self_ref: None,
            action_ref: None,
            quest: None,
            inst: None,
            in_condition: false,
        };
        let args = [ArgValue::Value(Value::Ref(player.0))];
        for _ in 0..2 {
            assert_eq!(effective_disposition(&game, speaker, player), expected);
            assert_eq!(game.call_function(&ctx, &args), Value::Num(expected));
        }
        game.extra
            .entry(speaker)
            .or_default()
            .dispositions
            .insert(player, 28.0);
        assert_eq!(game.call_function(&ctx, &args), Value::Num(28.0));
    }

    #[test]
    fn directional_modifiers_and_remapped_override_apply_once() {
        for shifted in [false, true] {
            check(shifted, None, Some(SOURCE), Some(TARGET), 40.);
            check(shifted, None, Some(TARGET), Some(SOURCE), 60.);
            let patch = race(SOURCE, b"Wolke\0", Some((TARGET, 15)), true);
            check(shifted, Some(patch), Some(SOURCE), Some(TARGET), 65.);
        }
    }

    #[test]
    fn absent_cleared_deleted_and_unrelated_relations_are_neutral() {
        check(false, None, None, Some(TARGET), 50.);
        check(false, None, Some(SOURCE), None, 50.);
        check(false, None, Some(SOURCE), Some(OTHER), 50.);
        check(false, None, Some(OTHER), Some(TARGET), 50.);
        check(
            false,
            Some(race(SOURCE, b"Clear\0", None, true)),
            Some(SOURCE),
            Some(TARGET),
            50.,
        );
        for id in [SOURCE, TARGET] {
            let mut deleted = race(id, b"Gone\0", Some((TARGET, 15)), true);
            deleted[8..12].copy_from_slice(&fnv_esm::raw::record_flags::DELETED.to_le_bytes());
            check(false, Some(deleted), Some(SOURCE), Some(TARGET), 50.);
        }
        let missing = 0x6543;
        check(
            false,
            Some(race(SOURCE, b"Absent\0", Some((missing, 12)), true)),
            Some(SOURCE),
            Some(missing),
            50.,
        );
    }

    #[test]
    fn signed_reactions_are_clamped_after_addition() {
        for (modifier, expected) in [(300, 100.), (-300, 0.)] {
            check(
                false,
                Some(race(SOURCE, b"Range\0", Some((TARGET, modifier)), true)),
                Some(SOURCE),
                Some(TARGET),
                expected,
            );
        }
    }

    #[test]
    fn fallout_race_records_do_not_populate_tes4_reactions() {
        let (data, _, _) = fixture(false, false, None, None);
        assert!(!data.is_oblivion());
        assert_eq!(data.sig(FormId(SOURCE)), Some(*b"RACE"));
        assert!(data.race_reactions.is_empty());
    }

    #[test]
    #[ignore = "requires the original TES4 installation"]
    fn original_master_reactions_match_the_signed_record_pairs() {
        let root = std::env::var_os("NVF_OBLIVION_DATA").expect("original installation");
        let plugin = Plugin::open(Path::new(&root).join("Data").join("Oblivion.esm")).unwrap();
        let mut expected = std::collections::HashMap::new();
        {
            let lo = LoadOrder::new(std::slice::from_ref(&plugin)).unwrap();
            for (&source, defs) in &lo.index {
                let def = defs.last().unwrap();
                let rec = lo.records[0][def.ordinal as usize];
                if &rec.header.sig != b"RACE" {
                    continue;
                }
                for field in rec
                    .subrecords()
                    .unwrap()
                    .iter()
                    .filter(|s| &s.sig == b"XNAM")
                {
                    assert_eq!(field.data.len(), 8);
                    let target = u32::from_le_bytes(field.data[..4].try_into().unwrap());
                    let modifier = i32::from_le_bytes(field.data[4..].try_into().unwrap());
                    assert!(expected
                        .insert((FormId(source), FormId(target)), modifier)
                        .is_none());
                }
            }
        }
        assert!(expected.values().any(|&m| m < 0));
        assert!(expected.values().any(|&m| m > 0));
        let (data, _, _) = build(true, vec![plugin]);
        for &(_, target) in expected.keys() {
            assert_eq!(data.sig(target), Some(*b"RACE"));
        }
        assert_eq!(data.race_reactions, expected);
    }
}

#[test]
fn t32_charm_is_directional_and_mod_disposition_keeps_only_permanent_changes() {
    use fnv_game::oblivion_scripts::effective_disposition;
    let (data, forms, refs) = build(true, vec![plugin("Voices.esm", true, &[], &[
        tes4_npc(NPC_LOW_SET, "Visitor", 0, Some(50)),
    ])]);
    let mut world = fnv_sim::World::new(&forms, &refs, Default::default());
    let actor = world.place(FormId(NPC_LOW_SET), None, [0.; 3], [0.; 3], 1).unwrap();
    let player = FormId::PLAYER_REF;
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    game.extra.entry(actor).or_default().dispositions.insert(player, 83.);
    let other = effective_disposition(&game, actor, actor);
    game.oblivion_charms.insert(actor, (player, 30));
    assert_eq!(effective_disposition(&game, actor, player), 100.);
    assert_eq!(effective_disposition(&game, actor, actor), other);
    game.run_source("ModDisposition player -7", fnv_game::game::RunCtx {
        self_ref: Some(actor), ..Default::default()
    }).unwrap();
    assert_eq!(game.extra[&actor].dispositions[&player], 76.);
    game.oblivion_charms.clear();
    assert_eq!(effective_disposition(&game, actor, player), 76.);
}
