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
        &[
            1f32.to_le_bytes(),
            8u32.to_le_bytes(),
            0x9000u32.to_le_bytes(),
        ]
        .concat(),
    );
    for m in masters {
        body.extend(sub(b"MAST", format!("{m}\0").as_bytes()));
        body.extend(sub(b"DATA", &[0; 8]));
    }
    rec(b"TES4", 0, 1, &body)
}

fn minimal_visual_nif() -> Vec<u8> {
    // Minimal valid 1-block Gamebryo 10.0.1.0 NiNode NIF (visual-only static graph, no collision).
    let mut nif = b"Gamebryo File Format, Version 10.0.1.0\n".to_vec();
    nif.extend_from_slice(&0x0A00_0100u32.to_le_bytes()); // version 10.0.1.0
    nif.extend_from_slice(&1u32.to_le_bytes()); // num_blocks
    nif.extend_from_slice(&1u16.to_le_bytes()); // num_block_types
    nif.extend_from_slice(&6u32.to_le_bytes()); // len("NiNode")
    nif.extend_from_slice(b"NiNode");
    nif.extend_from_slice(&0u16.to_le_bytes()); // block_type_index[0]
    nif.extend_from_slice(&0u32.to_le_bytes()); // num_groups
    // NiObject (<= 10.1.0.106):
    nif.extend_from_slice(&0u32.to_le_bytes()); // legacy_group
    // NiNode (bs_version == 0 <= 26):
    nif.extend_from_slice(&0u32.to_le_bytes()); // name len = 0
    nif.extend_from_slice(&0u32.to_le_bytes()); // num_extra_data = 0
    nif.extend_from_slice(&(-1i32).to_le_bytes()); // controller = -1
    nif.extend_from_slice(&0u16.to_le_bytes()); // flags = 0
    for f in [0.0f32, 0.0, 0.0] {
        nif.extend_from_slice(&f.to_le_bytes()); // translation
    }
    for f in [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
        nif.extend_from_slice(&f.to_le_bytes()); // identity rotation mat33
    }
    nif.extend_from_slice(&1.0f32.to_le_bytes()); // scale
    nif.extend_from_slice(&0u32.to_le_bytes()); // num_properties = 0
    nif.extend_from_slice(&(-1i32).to_le_bytes()); // collision_object = -1
    nif.extend_from_slice(&0u32.to_le_bytes()); // num_children = 0
    nif.extend_from_slice(&0u32.to_le_bytes()); // num_effects = 0
    // Footer:
    nif.extend_from_slice(&1u32.to_le_bytes()); // num_roots
    nif.extend_from_slice(&0i32.to_le_bytes()); // roots[0] = 0
    nif
}

#[test]
fn slice0_diagnostics_and_slicem_marker_classifier_controls() {
    let nif_schema =
        fnv_nif::Schema::load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"))
            .unwrap();
    let esm_schema =
        Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"))
            .unwrap();

    // Shared marker classifier check: only reserved engine PRISON_MARKER passes.
    assert!(fnv_game::oblivion_systems::is_prison_marker_base(FormId(4)));
    assert!(!fnv_game::oblivion_systems::is_prison_marker_base(FormId(0x5000)));

    let minimal_nif = minimal_visual_nif();
    let parsed = NifFile::parse(&minimal_nif, Some(&nif_schema)).unwrap();
    let decoded = Decoded::new(&parsed, &minimal_nif, &nif_schema);
    let (solid, phantoms, issues) = fnv_collide::nif::collision_and_phantoms(&parsed, &decoded);
    assert!(solid.is_empty() && phantoms.is_empty() && issues.is_empty());
    assert!(is_visual_only_static_nif(
        &parsed, &decoded, &solid, &phantoms, &issues
    ));

    // Synthetic cell testing:
    // - missing cell -> MissingCellRecord
    // - missing VFS model -> VfsReadFailed
    // - corrupt NIF -> NifDecodeFailed
    // - ordinary empty DOOR (non-PRISON_MARKER) -> EmptyDoor (NOT relaxed globally!)
    // - PRISON_MARKER with clean visual-only NIF -> admitted as known-empty Entry!
    let tmp = tempfile::tempdir().unwrap();
    let meshes = tmp.path().join("meshes");
    std::fs::create_dir(&meshes).unwrap();
    std::fs::write(meshes.join("corrupt.nif"), b"not a nif").unwrap();
    std::fs::write(meshes.join("visual.nif"), &minimal_nif).unwrap();
    let vfs = Vfs::open(tmp.path(), &[]).unwrap();

    let cell_id = FormId(0x5100);
    let missing_cell = FormId(0x5999);
    let mut raw = tes4_hdr(&[]);
    raw.extend(grp(
        b"STAT",
        0,
        &[
            rec(
                b"STAT",
                0x5010,
                0,
                &[sub(b"EDID", b"Missing\0"), sub(b"MODL", b"absent.nif\0")].concat(),
            ),
            rec(
                b"STAT",
                0x5011,
                0,
                &[sub(b"EDID", b"Corrupt\0"), sub(b"MODL", b"corrupt.nif\0")].concat(),
            ),
        ]
        .concat(),
    ));
    raw.extend(grp(
        b"DOOR",
        0,
        &[
            rec(
                b"DOOR",
                4,
                0,
                &[
                    sub(b"EDID", b"Translated\0"),
                    sub(b"FULL", b"Zelle\0"),
                    sub(b"MODL", b"visual.nif\0"),
                ]
                .concat(),
            ),
            rec(
                b"DOOR",
                0x5020,
                0,
                &[sub(b"EDID", b"PlainEmpty\0"), sub(b"MODL", b"visual.nif\0")].concat(),
            ),
        ]
        .concat(),
    ));
    let refr = |id: u32, base: u32| {
        rec(
            b"REFR",
            id,
            0,
            &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
        )
    };
    let mut cell = rec(b"CELL", cell_id.0, 0, &sub(b"DATA", &[1]));
    let refs_bytes = [
        refr(0x5201, 0x5010),
        refr(0x5202, 0x5011),
        refr(0x5203, 4),
        refr(0x5204, 0x5020),
    ]
    .concat();
    cell.extend(grp(
        &cell_id.0.to_le_bytes(),
        6,
        &grp(&cell_id.0.to_le_bytes(), 8, &refs_bytes),
    ));
    raw.extend(grp(b"CELL", 0, &cell));

    let plugins = [Plugin::parse(&raw, "NavCov.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let assets = Assets::load(&lo, &esm_schema, &vfs, &nif_schema, [cell_id, missing_cell]);
    let assets_repeat = Assets::load(&lo, &esm_schema, &vfs, &nif_schema, [cell_id, missing_cell]);
    assert_eq!(assets.unknown, assets_repeat.unknown);
    assert_eq!(assets.diagnostics, assets_repeat.diagnostics);

    // Missing cell reports MissingCellRecord.
    assert_eq!(
        assets.diagnostics[&missing_cell][0].reason,
        CoverageReason::MissingCellRecord
    );

    // Exact per-ref typed diagnostics in cell_id:
    let diags = &assets.diagnostics[&cell_id];
    let find = |id: u32| diags.iter().find(|d| d.reference == FormId(id));
    assert!(matches!(
        find(0x5201).unwrap().reason,
        CoverageReason::VfsReadFailed(_)
    ));
    assert_eq!(
        find(0x5201).unwrap().mesh_path.as_deref(),
        Some("meshes\\absent.nif")
    );
    assert!(matches!(
        find(0x5202).unwrap().reason,
        CoverageReason::NifDecodeFailed(_)
    ));
    assert_eq!(
        find(0x5202).unwrap().mesh_path.as_deref(),
        Some("meshes\\corrupt.nif")
    );
    // Slice M: PRISON_MARKER (0x5203) is admitted as known-empty Entry (NOT in diagnostics/unknown!).
    assert!(find(0x5203).is_none());
    assert!(!assets.unknown[&cell_id].contains(&FormId(0x5203)));
    let marker_entry = assets.cells[&cell_id]
        .entries
        .iter()
        .find(|e| e.id == FormId(0x5203))
        .expect("known-empty marker entry must be retained");
    assert!(marker_entry.door.is_none());
    assert!(marker_entry
        .geometry
        .as_ref()
        .is_some_and(|rc| rc.objects.is_empty()));
    // Ordinary empty DOOR (0x5204) remains strictly refused with EmptyDoor!
    assert_eq!(find(0x5204).unwrap().reason, CoverageReason::EmptyDoor);
    assert!(assets.unknown[&cell_id].contains(&FormId(0x5204)));
}

#[test]
fn slicem_scripted_marker_override_and_installed_hitlist_check() {
    let esm_schema =
        Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"))
            .unwrap();
    let nif_schema =
        fnv_nif::Schema::load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"))
            .unwrap();

    // Control 4: winning override plugin adding SCRI to PRISON_MARKER refuses marker admission!
    let tmp = tempfile::tempdir().unwrap();
    let meshes = tmp.path().join("meshes");
    std::fs::create_dir(&meshes).unwrap();
    let minimal_nif = minimal_visual_nif();
    std::fs::write(meshes.join("visual.nif"), &minimal_nif).unwrap();
    let vfs = Vfs::open(tmp.path(), &[]).unwrap();

    let cell_id = FormId(0x6100);
    let mut base_raw = tes4_hdr(&[]);
    base_raw.extend(grp(
        b"DOOR",
        0,
        &rec(
            b"DOOR",
            4,
            0,
            &[sub(b"EDID", b"Marker\0"), sub(b"MODL", b"visual.nif\0")].concat(),
        ),
    ));
    let mut cell = rec(b"CELL", cell_id.0, 0, &sub(b"DATA", &[1]));
    cell.extend(grp(
        &cell_id.0.to_le_bytes(),
        6,
        &grp(
            &cell_id.0.to_le_bytes(),
            8,
            &rec(
                b"REFR",
                0x6201,
                0,
                &[sub(b"NAME", &4u32.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
            ),
        ),
    ));
    base_raw.extend(grp(b"CELL", 0, &cell));
    let base_plugin = Plugin::parse(&base_raw, "Base.esm".into()).unwrap();
    let base_lo = LoadOrder::new(std::slice::from_ref(&base_plugin)).unwrap();
    let base_assets = Assets::load(&base_lo, &esm_schema, &vfs, &nif_schema, [cell_id]);
    assert!(!base_assets.unknown.contains_key(&cell_id));
    assert!(!base_assets.diagnostics.contains_key(&cell_id));

    let mut ovr_raw = tes4_hdr(&["Base.esm"]);
    ovr_raw.extend(grp(
        b"SCPT",
        0,
        &rec(b"SCPT", 0x0100_6050, 0, &sub(b"EDID", b"DoorScri\0")),
    ));
    ovr_raw.extend(grp(
        b"DOOR",
        0,
        &rec(
            b"DOOR",
            4,
            0,
            &[
                sub(b"EDID", b"Marker\0"),
                sub(b"MODL", b"visual.nif\0"),
                sub(b"SCRI", &0x0100_6050u32.to_le_bytes()),
            ]
            .concat(),
        ),
    ));
    let plugins = [
        base_plugin,
        Plugin::parse(&ovr_raw, "Override.esp".into()).unwrap(),
    ];
    let lo = LoadOrder::new(&plugins).unwrap();
    let assets = Assets::load(&lo, &esm_schema, &vfs, &nif_schema, [cell_id]);
    assert!(assets.unknown[&cell_id].contains(&FormId(0x6201)));
    assert_eq!(
        assets.diagnostics[&cell_id][0].reason,
        CoverageReason::EmptyDoor
    );

    // Installed Oblivion check (when NVF_OBLIVION_DATA is provided):
    // - 0x00000AE3 / 0x0002A0D0 / 0x0002C17C: Slice M clears base 4 (Marker_Prison.nif)
    // - 0x0002C166: Slice N (bhkConvexSweepShape) STAYS HELD as IncompleteCollision
    // - 0x0000454B: Slice S2 (#94D1-S2) now resolves SpeedTree .spt via levels[0] core trunk
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let data_dir = Path::new(&root).join("Data");
    let obs_plugins: Vec<_> = ["Oblivion.esm", "Knights.esp", "DLCShiveringIsles.esp"]
        .into_iter()
        .map(|n| Plugin::open(data_dir.join(n)).unwrap())
        .collect();
    let obs_lo = LoadOrder::new(&obs_plugins).unwrap();
    let obs_assets = Assets::open(
        &obs_lo,
        &esm_schema,
        &data_dir,
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
        [0x00AE3, 0x2A0D0, 0x2C17C, 0x2C166, 0x0454B].map(FormId),
    )
    .unwrap();
    for mcell in [0x00AE3, 0x2A0D0, 0x2C17C].map(FormId) {
        let marker_diags: Vec<_> = obs_assets
            .diagnostics
            .get(&mcell)
            .into_iter()
            .flatten()
            .filter(|d| d.base == Some(FormId(4)))
            .collect();
        assert!(
            marker_diags.is_empty(),
            "Slice M must clear PRISON_MARKER in {mcell:?}: {marker_diags:?}"
        );
    }
    let slice_n_diags: Vec<_> = obs_assets
        .diagnostics
        .get(&FormId(0x2C166))
        .into_iter()
        .flatten()
        .filter(|d| matches!(d.reason, CoverageReason::IncompleteCollision { .. }))
        .collect();
    assert!(
        slice_n_diags.is_empty(),
        "Slice N already cleared IncompleteCollision in 0x0002C166: {slice_n_diags:?}"
    );
    let slice_s_diags: Vec<_> = obs_assets
        .diagnostics
        .get(&FormId(0x0454B))
        .into_iter()
        .flatten()
        .filter(|d| d.reason == CoverageReason::SpeedTreeUnsupported)
        .collect();
    assert!(
        slice_s_diags.is_empty(),
        "Slice S2 must clear SpeedTreeUnsupported in 0x0000454B: {slice_s_diags:?}"
    );
}
