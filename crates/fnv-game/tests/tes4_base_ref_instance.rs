//! Regression tests for generic TES4 `Game::instance_of` unique-persistent-reference
//! resolution (`BaseForm.var` access in dialogue/result scripts).
//!
//! Covers all 7 generality controls plus Fallout: New Vegas isolation:
//! 1. Original unique persistent ref read/write shares state with the placed ref's `InstKey::Ref`.
//! 2. Renamed/translated `EDID` & `FULL` behaves identically.
//! 3. Remapped FormIDs & mod index load order behave identically.
//! 4. Winning override stripping `SCRI` OR adding a second persistent ref fails closed (`None`).
//! 5. Absent persistent ref (`0` placed persistent refs) fails closed (`None`).
//! 6. Unrelated `NPC_` with 1 persistent `ACHR` resolves via the same generic path.
//! 7. Cold `snapshot` / `restore` round-trip preserves the variable on `InstKey::Ref`.
//! 8. Fallout: New Vegas (`!is_oblivion()`) isolation control stays `None` for base forms.

use fnv_esm::raw::{write_subrecords, Subrecord};
use fnv_esm::{HeaderFormat, LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig, InstKey};
use fnv_game::GameData;
use fnv_script::vm::Value;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

const FLAG_PERSISTENT: u32 = 0x0000_0400;

fn sub(sig: &[u8; 4], data: Vec<u8>) -> Subrecord {
    Subrecord {
        sig: *sig,
        data,
        extended: false,
    }
}

fn z(s: &str) -> Vec<u8> {
    [s.as_bytes(), &[0]].concat()
}

fn rec(tes4: bool, sig: &[u8; 4], fid: u32, flags: u32, subs: &[Subrecord]) -> Vec<u8> {
    let payload = write_subrecords(subs);
    let mut out = Vec::with_capacity(24 + payload.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&fid.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&[0; 2]);
    }
    out.extend_from_slice(&payload);
    out
}

fn grup(tes4: bool, label: [u8; 4], gtype: i32, body: &[u8]) -> Vec<u8> {
    let hdr_len = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr_len + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    if !tes4 {
        out.extend_from_slice(&[0; 4]);
    }
    out.extend_from_slice(body);
    out
}

fn header(tes4: bool, masters: &[&str], master_flag: bool) -> Vec<u8> {
    let mut subs = vec![sub(
        b"HEDR",
        [
            (if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes(),
            0i32.to_le_bytes(),
            0x900u32.to_le_bytes(),
        ]
        .concat(),
    )];
    for m in masters {
        subs.push(sub(b"MAST", z(m)));
        subs.push(sub(b"DATA", vec![0u8; 8]));
    }
    rec(tes4, b"TES4", 0, u32::from(master_flag), &subs)
}

fn scpt_rec(tes4: bool, fid: u32, edid: &str, var_name: &str) -> Vec<u8> {
    let table = FunctionTable::builtin().expect("builtins");
    struct EmptyEnv;
    impl fnv_script::compile::Env for EmptyEnv {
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
    let src = format!("scn {edid}\nshort {var_name}\nbegin GameMode\nend\n");
    let c = fnv_script::compile::compile(&src, &table, &EmptyEnv, None);
    assert!(c.errors().next().is_none(), "{src}: {:?}", c.diags);
    // Minimal SCHR (20 bytes: unused, ref_count, compiled_size, var_count, type u16, flags u16).
    let mut schr = Vec::with_capacity(20);
    schr.extend_from_slice(&0u32.to_le_bytes());
    schr.extend_from_slice(&0u32.to_le_bytes());
    schr.extend_from_slice(&(c.bytes.len() as u32).to_le_bytes());
    schr.extend_from_slice(&1u32.to_le_bytes());
    schr.extend_from_slice(&0u16.to_le_bytes());
    schr.extend_from_slice(&(if tes4 { 0u16 } else { 1u16 }).to_le_bytes());
    // SLSD: index u32, unused 12 bytes, type u32 (1 = int/short), unused 4 bytes
    let mut slsd = Vec::with_capacity(24);
    slsd.extend_from_slice(&1u32.to_le_bytes());
    slsd.extend_from_slice(&[0u8; 12]);
    slsd.extend_from_slice(&1u32.to_le_bytes());
    slsd.extend_from_slice(&0u32.to_le_bytes());
    rec(
        tes4,
        b"SCPT",
        fid,
        0,
        &[
            sub(b"EDID", z(edid)),
            sub(b"SCHR", schr),
            sub(b"SCDA", c.bytes),
            sub(b"SCTX", src.into_bytes()),
            sub(b"SLSD", slsd),
            sub(b"SCVR", z(var_name)),
        ],
    )
}

fn cell_with_refs(tes4: bool, cell_fid: u32, cell_edid: &str, refs: &[Vec<u8>]) -> Vec<u8> {
    let cell_rec = rec(tes4, b"CELL", cell_fid, 0, &[sub(b"EDID", z(cell_edid))]);
    let persistent_children: Vec<u8> = refs.iter().flat_map(|r| r.iter().copied()).collect();
    let cell_children = grup(
        tes4,
        cell_fid.to_le_bytes(),
        6,
        &grup(tes4, cell_fid.to_le_bytes(), 8, &persistent_children),
    );
    let mut body = cell_rec;
    body.extend_from_slice(&cell_children);
    let sub_block = grup(tes4, 0u32.to_le_bytes(), 3, &body);
    let block = grup(tes4, 0u32.to_le_bytes(), 2, &sub_block);
    grup(tes4, *b"CELL", 0, &block)
}

fn build_fixture(tes4: bool, base_files: Vec<(&str, Vec<u8>)>) -> (GameData, FormStore, RefTable) {
    let plugins: Vec<Plugin> = base_files
        .into_iter()
        .map(|(n, b)| Plugin::parse(&b, n.to_string()).expect("parse synthetic plugin"))
        .collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 {
            HeaderFormat::Tes4
        } else {
            HeaderFormat::Fallout
        },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtins");
    let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    (data, forms, refs)
}

#[allow(clippy::too_many_arguments)]
fn make_base_plugin(
    tes4: bool,
    master_flag: bool,
    base_sig: &[u8; 4],
    base_fid: u32,
    base_edid: &str,
    base_full: &str,
    script_fid: Option<u32>,
    script_edid: &str,
    cell_fid: u32,
    ref_specs: &[(u32, u32, u32)], // (ref_fid, target_base, ref_flags)
) -> Vec<u8> {
    let mut out = header(tes4, &[], master_flag);
    if let Some(sfid) = script_fid {
        out.extend_from_slice(&grup(tes4, *b"SCPT", 0, &scpt_rec(tes4, sfid, script_edid, "flagVar")));
    }
    let mut base_subs = vec![sub(b"EDID", z(base_edid)), sub(b"FULL", z(base_full))];
    if let Some(sfid) = script_fid {
        base_subs.push(sub(b"SCRI", sfid.to_le_bytes().to_vec()));
    }
    out.extend_from_slice(&grup(tes4, *base_sig, 0, &rec(tes4, base_sig, base_fid, 0, &base_subs)));
    let ref_sig = if base_sig == b"NPC_" { b"ACHR" } else { b"REFR" };
    let refs: Vec<Vec<u8>> = ref_specs
        .iter()
        .map(|&(rfid, bfid, rflags)| {
            rec(
                tes4,
                ref_sig,
                rfid,
                rflags,
                &[sub(b"NAME", bfid.to_le_bytes().to_vec())],
            )
        })
        .collect();
    out.extend_from_slice(&cell_with_refs(tes4, cell_fid, "SynthCell", &refs));
    out
}

#[test]
fn control1_to_3_and_6_7_unique_persistent_base_resolves_and_persists() {
    // Controls 1 (original ACTI), 2 (renamed/translated), 3 (remapped mod index via plugin slot 1)
    let cases = [
        (
            b"ACTI",
            0x0000_1001,
            "SynthTrig",
            "Trigger A",
            0x0000_2001,
            0x0000_3001,
            0x0000_4001,
        ),
        (
            b"ACTI",
            0x0000_1001,
            "TranslatedObj_99",
            "Objet Traduit",
            0x0000_2001,
            0x0000_3001,
            0x0000_4001,
        ),
        (
            b"NPC_",
            0x0000_1200,
            "SynthActor",
            "Custom Actor",
            0x0000_2200,
            0x0000_3200,
            0x0000_4200,
        ),
    ];
    for (sig, base_fid, edid, full, script_fid, cell_fid, ref_fid) in cases {
        let bytes = make_base_plugin(
            true,
            true,
            sig,
            base_fid,
            edid,
            full,
            Some(script_fid),
            "SynthScript",
            cell_fid,
            &[(ref_fid, base_fid, FLAG_PERSISTENT)],
        );
        let (data, forms, refs) = build_fixture(true, vec![("Oblivion.esm", bytes)]);
        let world = World::new(&forms, &refs, SimConfig::default());
        let mut g = Game::new(&data, world, GameConfig::default());

        let via_base = g.instance_of(FormId(base_fid));
        let via_ref = g.instance_of(FormId(ref_fid));
        assert_eq!(
            via_base,
            Some((
                InstKey::Ref {
                    reference: FormId(ref_fid)
                },
                FormId(script_fid)
            )),
            "{edid}: base form must resolve to unique persistent placed ref"
        );
        assert_eq!(
            via_base, via_ref,
            "{edid}: base and placed ref must share identical InstKey"
        );

        g.run_source(
            &format!("set {edid}.flagVar to 12\nset {edid}.flagVar to {edid}.flagVar + 3"),
            Default::default(),
        )
        .unwrap();
        assert_eq!(
            g.var(
                InstKey::Ref {
                    reference: FormId(ref_fid)
                },
                1
            ),
            Value::Num(15.0)
        );

        let vm_save = g.snapshot();
        let mut reloaded = Game::restore(
            &data,
            World::restore(&forms, &refs, &vm_save.sim).unwrap(),
            GameConfig::default(),
            &vm_save,
        )
        .unwrap();
        reloaded
            .run_source(&format!("set {edid}.flagVar to {edid}.flagVar + 1"), Default::default())
            .unwrap();
        assert_eq!(
            reloaded.var(
                InstKey::Ref {
                    reference: FormId(ref_fid)
                },
                1
            ),
            Value::Num(16.)
        );

        // Write via base form's resolved instance; verify placed ref reads it back.
        let (key, script) = via_base.unwrap();
        g.store(key, Some(script), 1, Value::Num(7.0), "test", true);
        let (rkey, _) = via_ref.unwrap();
        assert_eq!(g.var(rkey, 1), Value::Num(7.0));

        // Control 7: Cold snapshot/restore round-trip preserves variable on InstKey::Ref.
        let snap = g.snapshot();
        let restored = Game::restore(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            GameConfig::default(),
            &snap,
        )
        .expect("restore snapshot");
        assert_eq!(
            restored.var(
                InstKey::Ref {
                    reference: FormId(ref_fid)
                },
                1
            ),
            Value::Num(7.0)
        );
        assert_eq!(
            restored.instance_of(FormId(base_fid)),
            Some((
                InstKey::Ref {
                    reference: FormId(ref_fid)
                },
                FormId(script_fid)
            ))
        );
    }

    // Control 3b: Remapped load-order index (plugin at index 1 on top of empty Oblivion.esm)
    let empty_master = header(true, &[], true);
    let mod_bytes = make_base_plugin(
        true,
        false,
        b"ACTI",
        0x0000_0900,
        "RemappedTrig",
        "Remapped",
        Some(0x0000_0910),
        "RemappedScp",
        0x0000_0920,
        &[(0x0000_0930, 0x0000_0900, FLAG_PERSISTENT)],
    );
    let (data, forms, refs) =
        build_fixture(true, vec![("Oblivion.esm", empty_master), ("SynthMod.esp", mod_bytes)]);
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    g.run_source(
        "set RemappedTrig.flagVar to 4\nset RemappedTrig.flagVar to RemappedTrig.flagVar + 5",
        Default::default(),
    )
    .unwrap();
    assert_eq!(
        g.var(
            InstKey::Ref {
                reference: FormId(0x0100_0930)
            },
            1
        ),
        Value::Num(9.)
    );
    assert_eq!(
        g.instance_of(FormId(0x0100_0900)),
        Some((
            InstKey::Ref {
                reference: FormId(0x0100_0930)
            },
            FormId(0x0100_0910)
        ))
    );
}

#[test]
fn control4_and_5_absent_ambiguous_or_stripped_script_fail_closed() {
    // Control 5: 0 persistent refs (unplaced base form) fails closed.
    let zero_refs = make_base_plugin(
        true,
        true,
        b"ACTI",
        0x0000_1001,
        "UnplacedTrig",
        "Unplaced",
        Some(0x0000_2001),
        "UnplacedScp",
        0x0000_3001,
        &[],
    );
    let (data, forms, refs) = build_fixture(true, vec![("Oblivion.esm", zero_refs)]);
    let g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    assert_eq!(
        g.instance_of(FormId(0x0000_1001)),
        None,
        "0 persistent refs must fail closed"
    );

    // Control 4a: 2 persistent refs of the same base form (ambiguous) fail closed.
    let two_refs = make_base_plugin(
        true,
        true,
        b"ACTI",
        0x0000_1001,
        "AmbigTrig",
        "Ambiguous",
        Some(0x0000_2001),
        "AmbigScp",
        0x0000_3001,
        &[
            (0x0000_4001, 0x0000_1001, FLAG_PERSISTENT),
            (0x0000_4002, 0x0000_1001, FLAG_PERSISTENT),
        ],
    );
    let (data, forms, refs) = build_fixture(true, vec![("Oblivion.esm", two_refs)]);
    let g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    assert_eq!(
        g.instance_of(FormId(0x0000_1001)),
        None,
        "2 persistent refs must fail closed"
    );

    // Control 4b: Winning override strips SCRI from the base form -> fails closed.
    let base_bytes = make_base_plugin(
        true,
        true,
        b"ACTI",
        0x0000_1001,
        "OrigTrig",
        "Original",
        Some(0x0000_2001),
        "OrigScp",
        0x0000_3001,
        &[(0x0000_4001, 0x0000_1001, FLAG_PERSISTENT)],
    );
    let mut strip_override = header(true, &["Oblivion.esm"], false);
    strip_override.extend_from_slice(&grup(
        true,
        *b"ACTI",
        0,
        &rec(
            true,
            b"ACTI",
            0x0000_1001,
            0,
            &[sub(b"EDID", z("OrigTrig")), sub(b"FULL", z("Stripped"))],
        ),
    ));
    let (data, forms, refs) = build_fixture(
        true,
        vec![("Oblivion.esm", base_bytes), ("StripOverride.esp", strip_override)],
    );
    let g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    assert_eq!(
        g.instance_of(FormId(0x0000_1001)),
        None,
        "stripped base SCRI override must fail closed"
    );
}

#[test]
fn fallout_new_vegas_isolation_control() {
    let bytes = make_base_plugin(
        false,
        true,
        b"ACTI",
        0x0000_1001,
        "FnvTrig",
        "FNV Trigger",
        Some(0x0000_2001),
        "FnvScp",
        0x0000_3001,
        &[(0x0000_4001, 0x0000_1001, FLAG_PERSISTENT)],
    );
    let (data, forms, refs) = build_fixture(false, vec![("FalloutNV.esm", bytes)]);
    let g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    assert_eq!(
        g.instance_of(FormId(0x0000_1001)),
        None,
        "FNV base-form instance_of must remain None"
    );
    assert!(
        g.instance_of(FormId(0x0000_4001)).is_some(),
        "FNV placed ref must still resolve"
    );
}

#[test]
fn live_eligibility_changes_without_rebuilding_the_index() {
    let mut bytes = make_base_plugin(
        true,
        true,
        b"ACTI",
        2100,
        "Copper",
        "Cuivre",
        Some(2110),
        "Relay",
        2200,
        &[(2300, 2100, FLAG_PERSISTENT)],
    );
    let temp = rec(true, b"REFR", 2301, 0, &[sub(b"NAME", 2100u32.to_le_bytes().to_vec())]);
    let group = grup(
        true,
        2201u32.to_le_bytes(),
        6,
        &grup(true, 2201u32.to_le_bytes(), 9, &temp),
    );
    bytes.extend(grup(
        true,
        *b"CELL",
        0,
        &[rec(true, b"CELL", 2201, 0, &[]), group].concat(),
    ));
    let (data, forms, refs) = build_fixture(true, vec![("Copper.esm", bytes)]);
    let mut game = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    let (base, r, s) = (FormId(2100), FormId(2300), FormId(2301));
    assert!(refs.get(s).is_some_and(|p| !p.in_persistent_group));
    assert_eq!(game.instance_of(base), game.instance_of(r));
    game.world.set_enabled(r, false).unwrap();
    assert_eq!(game.instance_of(base), None);
    game.world.set_enabled(r, true).unwrap();
    game.other.persistent_overrides.insert(r, false);
    assert_eq!(game.instance_of(base), None);
    game.other.persistent_overrides.insert(s, true);
    assert_eq!(
        game.instance_of(base),
        Some((InstKey::Ref { reference: s }, FormId(2110)))
    );
    game.other.persistent_overrides.insert(r, true);
    assert_eq!(game.instance_of(base), None);
    game.world.set_deleted(s, true).unwrap();
    assert_eq!(game.instance_of(base), game.instance_of(r));
    game.world.set_deleted(s, false).unwrap();
    game.world.set_enabled(s, false).unwrap();
    assert_eq!(game.instance_of(base), game.instance_of(r));
    let saved = game.snapshot();
    let restored = Game::restore(
        &data,
        World::restore(&forms, &refs, &saved.sim).unwrap(),
        GameConfig::default(),
        &saved,
    )
    .unwrap();
    assert_eq!(
        restored.instance_of(base),
        Some((InstKey::Ref { reference: r }, FormId(2110)))
    );
}

#[test]
fn later_plugin_can_introduce_ambiguity() {
    let master = make_base_plugin(
        true,
        true,
        b"ACTI",
        2100,
        "Amber",
        "Ambre",
        Some(2110),
        "Beacon",
        2200,
        &[(2300, 2100, FLAG_PERSISTENT)],
    );
    let mut patch = header(true, &["Amber.esm"], false);
    patch.extend(cell_with_refs(
        true,
        0x01000811,
        "Annex",
        &[rec(
            true,
            b"REFR",
            0x01000812,
            FLAG_PERSISTENT,
            &[sub(b"NAME", 2100u32.to_le_bytes().to_vec())],
        )],
    ));
    let (data, forms, refs) = build_fixture(true, vec![("Amber.esm", master), ("Patch.esp", patch)]);
    let g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    assert!(g.instance_of(FormId(0x01000812)).is_some());
    assert_eq!(g.instance_of(FormId(2100)), None);
}

#[test]
fn disabled_enable_parent_controls_base_lookup() {
    let mut bytes = make_base_plugin(
        true,
        true,
        b"ACTI",
        4100,
        "RelaySwitch",
        "Contact",
        Some(4110),
        "RelayLogic",
        4200,
        &[],
    );
    let child = rec(
        true,
        b"REFR",
        4300,
        FLAG_PERSISTENT,
        &[
            sub(b"NAME", 4100u32.to_le_bytes().to_vec()),
            sub(b"XESP", [4301u32.to_le_bytes(), [0; 4]].concat()),
        ],
    );
    bytes.extend(grup(
        true,
        *b"ACTI",
        0,
        &rec(true, b"ACTI", 4101, 0, &[sub(b"EDID", z("SourceRelay"))]),
    ));
    let parent = rec(
        true,
        b"REFR",
        4301,
        FLAG_PERSISTENT | fnv_sim::refs::FLAG_INITIALLY_DISABLED,
        &[sub(b"NAME", 4101u32.to_le_bytes().to_vec())],
    );
    bytes.extend(cell_with_refs(true, 4201, "Gallery", &[child, parent]));
    let (data, forms, refs) = build_fixture(true, vec![("Relays.esm", bytes)]);
    let mut game = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    assert_eq!(game.instance_of(FormId(4100)), None);
    game.world.set_enabled(FormId(4301), true).unwrap();
    assert_eq!(
        game.instance_of(FormId(4100)),
        Some((
            InstKey::Ref {
                reference: FormId(4300)
            },
            FormId(4110)
        ))
    );
    game.world.set_enabled(FormId(4301), false).unwrap();
    assert_eq!(game.instance_of(FormId(4100)), None);
}
