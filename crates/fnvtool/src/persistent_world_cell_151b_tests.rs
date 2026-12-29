//! §4 controls for #151B Option 1: `CoverageReason::PersistentWorldCell` for
//! `WRLD` `persistent_cell` containers (`LAND == None`). Records typed diagnostic,
//! keeps cell strictly absent from `assets.cells` (direct queries fail closed),
//! and omits from `assets.unknown` while non-persistent `LAND == None` exterior
//! cells still fail closed in `assets.unknown` with `MissingLandOrWorld`.
use super::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::ai::headless::Surface;
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

fn sub(k: &[u8; 4], v: &[u8]) -> Vec<u8> {
    [k.as_slice(), &(v.len() as u16).to_le_bytes(), v].concat()
}

fn rec(k: &[u8; 4], id: u32, flags: u32, v: &[u8]) -> Vec<u8> {
    [
        k.as_slice(),
        &(v.len() as u32).to_le_bytes(),
        &flags.to_le_bytes(),
        &id.to_le_bytes(),
        &[0; 4],
        v,
    ]
    .concat()
}

fn group(label: &[u8; 4], kind: u32, v: &[u8]) -> Vec<u8> {
    [
        b"GRUP".as_slice(),
        &((v.len() + 20) as u32).to_le_bytes(),
        label,
        &kind.to_le_bytes(),
        &[0; 4],
        v,
    ]
    .concat()
}

fn tes4_hdr() -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    rec(b"TES4", 0, 1, &sub(b"HEDR", &hedr))
}

fn no_body(_g: &Game<'_>, _a: FormId) -> Option<Body> {
    None
}

#[test]
fn persistent_world_cell_151b_option1_and_fail_closed_controls() {
    let esm_schema = Schema::load_dir(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    let nif_schema = fnv_nif::Schema::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();

    // Control 2 & 3: renamed/translated WRLD/CELL and remapped FormIDs behave identically.
    for (base, wrld_edid, pcell_edid, ext_edid) in [
        (0x0000_9000u32, "SynthWorldA", "PersistA", "BrokenExtA"),
        (0x0001_9000u32, "MondeB", "PersistantB", "ExterieurB"),
    ] {
        let wrld = FormId(base + 1);
        let pcell = FormId(base + 2);
        let ext_no_land = FormId(base + 3);
        let xclc_00 = [0i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
        let xclc_10 = [1i32.to_le_bytes(), 0i32.to_le_bytes()].concat();

        // First CELL inside a WRLD GRUP is its `persistent_cell` (`flags=0x400`, no LAND).
        let wrld_children = [
            rec(
                b"CELL",
                pcell.0,
                0x400,
                &[sub(b"EDID", format!("{pcell_edid}\0").as_bytes()), sub(b"XCLC", &xclc_00)].concat(),
            ),
            group(
                &[0u8; 4],
                4,
                &group(
                    &[0u8; 4],
                    5,
                    &rec(
                        b"CELL",
                        ext_no_land.0,
                        0,
                        &[sub(b"EDID", format!("{ext_edid}\0").as_bytes()), sub(b"XCLC", &xclc_10)].concat(),
                    ),
                ),
            ),
        ]
        .concat();
        let mut bytes = tes4_hdr();
        bytes.extend(group(
            b"WRLD",
            0,
            &[
                rec(b"WRLD", wrld.0, 0, &sub(b"EDID", format!("{wrld_edid}\0").as_bytes())),
                group(&wrld.0.to_le_bytes(), 1, &wrld_children),
            ]
            .concat(),
        ));

        let tmp = tempfile::tempdir().unwrap();
        let esp = tmp.path().join("pcell.esp");
        std::fs::write(&esp, &bytes).unwrap();
        let plugins = [Plugin::open(&esp).unwrap()];
        let lo = LoadOrder::new(&plugins).unwrap();
        let forms = FormStore::build(&lo, &esm_schema);
        let refs = RefTable::build(&lo, &esm_schema);
        let data = GameData::build(
            &lo,
            &esm_schema,
            fnv_script::FunctionTable::builtin().unwrap(),
            &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
            &refs,
        );
        let vfs = Vfs::open(tmp.path(), &[]).unwrap();
        let assets = Assets::load(&lo, &esm_schema, &vfs, &nif_schema, [pcell, ext_no_land]);

        // Option 1: persistent_cell has typed diagnostic, absent from cells, omitted from unknown.
        assert!(!assets.unknown.contains_key(&pcell), "persistent_cell must be omitted from unknown");
        assert!(!assets.cells.contains_key(&pcell), "persistent_cell must stay absent from cells");
        assert!(
            assets
                .diagnostics
                .get(&pcell)
                .is_some_and(|ds| ds.iter().any(|d| d.reason == CoverageReason::PersistentWorldCell)),
            "persistent_cell must record CoverageReason::PersistentWorldCell"
        );

        // Guardrail 1: non-persistent exterior cell with LAND=None MUST stay unknown / MissingLandOrWorld!
        assert!(assets.unknown.contains_key(&ext_no_land));
        assert!(
            assets
                .diagnostics
                .get(&ext_no_land)
                .is_some_and(|ds| ds.iter().any(|d| d.reason == CoverageReason::MissingLandOrWorld)),
            "non-persistent LAND=None cell must remain MissingLandOrWorld"
        );

        // Direct spatial queries against persistent_cell MUST still fail closed.
        let nav = assets.new_case(no_body);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        g.set_loaded([pcell, ext_no_land].into_iter().collect());
        assert_eq!(nav.surface_below(&g, FormId::PLAYER_REF, pcell, [0., 0., 100.]), Surface::Uncovered);
        assert!(!nav.walkable(&g, FormId::PLAYER_REF, [0., 0., 0.], [10., 0., 0.]));
    }
}
