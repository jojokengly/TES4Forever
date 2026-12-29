//! #94D1 Slice N (`bhkConvexSweepShape`) integration and generality controls.
use super::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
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

fn grp(k: &[u8; 4], kind: u32, v: &[u8]) -> Vec<u8> {
    [
        b"GRUP".as_slice(),
        &((v.len() + 20) as u32).to_le_bytes(),
        k,
        &kind.to_le_bytes(),
        &[0; 4],
        v,
    ]
    .concat()
}

fn tes4_hdr(masters: &[&str]) -> Vec<u8> {
    let mut body = sub(
        b"HEDR",
        &[1f32.to_le_bytes(), 4u32.to_le_bytes(), 0x9000u32.to_le_bytes()].concat(),
    );
    for m in masters {
        body.extend(sub(b"MAST", format!("{m}\0").as_bytes()));
        body.extend(sub(b"DATA", &[0; 8]));
    }
    rec(b"TES4", 0, 0, &body)
}

#[test]
fn slice_n_installed_brinacrossinn_and_renamed_override() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let data_dir = Path::new(&root).join("Data");
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let esm_schema = Schema::load_dir(schemas.join("oblivion")).unwrap();
    let nif_schema = fnv_nif::Schema::load_dir(&schemas.join("nif")).unwrap();
    let vfs = Vfs::open(&data_dir, &["Oblivion - Meshes.bsa".to_owned()]).unwrap();

    // Verify HandScythe01.NIF and Oar01.NIF decode cleanly with zero issues and non-empty solid geometry.
    for path in ["meshes\\Clutter\\Farm\\HandScythe01.NIF", "meshes\\Clutter\\Farm\\Oar01.NIF"] {
        let bytes = vfs.read(path).unwrap_or_else(|| panic!("missing {path}")).unwrap();
        let file = NifFile::parse(&bytes, Some(&nif_schema)).unwrap();
        let dec = Decoded::new(&file, &bytes, &nif_schema);
        let (solid, _phantoms, issues) = fnv_collide::nif::collision_and_phantoms(&file, &dec);
        assert!(issues.is_empty(), "{path} issues: {issues:?}");
        assert!(!solid.is_empty(), "{path} must retain inner collision geometry");
        let (solid2, _phantoms2, issues2) = fnv_collide::nif::collision_and_phantoms(&file, &dec);
        assert!(issues2.is_empty());
        assert_eq!(solid.len(), solid2.len());
    }

    // Control 1: BrinaCrossInn (0x0002DC01) loads with zero unknown nav coverage (incl. 0x91148/0x91166/0x91167).
    let base_plugins = [Plugin::open(data_dir.join("Oblivion.esm")).unwrap()];
    let base_lo = LoadOrder::new(&base_plugins).unwrap();
    let cell = FormId(0x0002_DC01);
    let assets = Assets::open(&base_lo, &esm_schema, &data_dir, &schemas.join("nif"), [cell]).unwrap();
    assert!(
        assets.unknown.get(&cell).is_none_or(Vec::is_empty),
        "BrinaCrossInn must have zero unknown nav coverage: {:?}",
        assets.unknown
    );

    // Control 2 & 3: rename display names via winning override plugin + remapped check.
    let mut ovr = tes4_hdr(&["Oblivion.esm"]);
    ovr.extend(grp(
        b"MISC",
        0,
        &[
            rec(
                b"MISC",
                0x0002_5100,
                0,
                &[
                    sub(b"EDID", b"HandScythe01\0"),
                    sub(b"FULL", b"Sense\0"),
                    sub(b"MODL", b"Clutter\\Farm\\HandScythe01.NIF\0"),
                ]
                .concat(),
            ),
            rec(
                b"MISC",
                0x0002_5102,
                0,
                &[
                    sub(b"EDID", b"Oar01\0"),
                    sub(b"FULL", b"Ruder\0"),
                    sub(b"MODL", b"Clutter\\Farm\\Oar01.NIF\0"),
                ]
                .concat(),
            ),
        ]
        .concat(),
    ));
    ovr.extend(grp(
        b"CELL",
        0,
        &rec(b"CELL", 0x0002_DC01, 0, &[sub(b"FULL", b"Gasthaus\0"), sub(b"DATA", &[1])].concat()),
    ));
    let plugins = [
        Plugin::open(data_dir.join("Oblivion.esm")).unwrap(),
        Plugin::parse(&ovr, "RenameSweep.esp".into()).unwrap(),
    ];
    let ovr_lo = LoadOrder::new(&plugins).unwrap();
    let ovr_assets = Assets::open(&ovr_lo, &esm_schema, &data_dir, &schemas.join("nif"), [cell]).unwrap();
    assert!(
        ovr_assets.unknown.get(&cell).is_none_or(Vec::is_empty),
        "renamed BrinaCrossInn must still have zero unknown coverage: {:?}",
        ovr_assets.unknown
    );
}
