//! §4 controls for #130 Stage A + Stage B: authored TES4 creature `BSBound` `"BBX"`
//! extraction and oriented box (`HitBox`) spell volumes scoped strictly to `spell_query`.
use super::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::ai::headless::{SpellAim, SpellOwner};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec(sig: &[u8; 4], id: u32, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn grup_top(label: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn grup_children(parent: u32, kind: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&parent.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn tes4_hdr() -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    rec(b"TES4", 0, 1, &sub(b"HEDR", &hedr))
}

/// Build a minimal valid Gamebryo 20.0.0.5 NIF with a root `NiNode` and `count` `"BBX"`
/// `BSBound` extras (0, 1, or 2 for duplicate rejection tests).
fn synth_skeleton_nif(center: Pos, dims: Pos, node_rot: [f32; 9], node_scale: f32, bbx_count: usize, bbx_name: &str) -> Vec<u8> {
    let mut blocks: Vec<(u16, Vec<u8>)> = Vec::new();
    // Block 0: NiNode
    let mut node = Vec::new();
    let name_bytes = b"Scene Root";
    node.extend_from_slice(&(name_bytes.len() as u32).to_le_bytes());
    node.extend_from_slice(name_bytes);
    node.extend_from_slice(&(bbx_count as u32).to_le_bytes());
    for i in 0..bbx_count {
        node.extend_from_slice(&((i + 1) as i32).to_le_bytes());
    }
    node.extend_from_slice(&(-1i32).to_le_bytes()); // controller
    node.extend_from_slice(&14u16.to_le_bytes()); // flags
    for v in [0.0f32, 0.0, 0.0] {
        node.extend_from_slice(&v.to_le_bytes());
    }
    for v in node_rot {
        node.extend_from_slice(&v.to_le_bytes());
    }
    node.extend_from_slice(&node_scale.to_le_bytes());
    node.extend_from_slice(&0u32.to_le_bytes()); // properties
    node.extend_from_slice(&(-1i32).to_le_bytes()); // collision_object
    node.extend_from_slice(&0u32.to_le_bytes()); // children
    node.extend_from_slice(&0u32.to_le_bytes()); // effects
    blocks.push((0, node));

    // Block 1..=bbx_count: BSBound
    for _ in 0..bbx_count {
        let mut bbx = Vec::new();
        let nb = bbx_name.as_bytes();
        bbx.extend_from_slice(&(nb.len() as u32).to_le_bytes());
        bbx.extend_from_slice(nb);
        for v in center {
            bbx.extend_from_slice(&v.to_le_bytes());
        }
        for v in dims {
            bbx.extend_from_slice(&v.to_le_bytes());
        }
        blocks.push((1, bbx));
    }

    // Oblivion Gamebryo 20.0.0.5 header (user_version 10, bs_version 11, no block_sizes/strings).
    let mut out = Vec::new();
    out.extend_from_slice(b"Gamebryo File Format, Version 20.0.0.5\n");
    out.extend_from_slice(&0x1400_0005u32.to_le_bytes());
    out.push(1); // little endian
    out.extend_from_slice(&10u32.to_le_bytes()); // user_version
    out.extend_from_slice(&(blocks.len() as u32).to_le_bytes());
    out.extend_from_slice(&11u32.to_le_bytes()); // bs_version
    for _ in 0..3 {
        out.push(1);
        out.push(0);
    }
    out.extend_from_slice(&2u16.to_le_bytes()); // num_block_types
    for t in [b"NiNode".as_slice(), b"BSBound".as_slice()] {
        out.extend_from_slice(&(t.len() as u32).to_le_bytes());
        out.extend_from_slice(t);
    }
    for &(ti, _) in &blocks {
        out.extend_from_slice(&ti.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes()); // num_groups
    for (_, data) in blocks {
        out.extend_from_slice(&data);
    }
    out.extend_from_slice(&1u32.to_le_bytes()); // num_roots
    out.extend_from_slice(&0u32.to_le_bytes()); // root 0
    out
}

fn human_body(g: &Game<'_>, id: FormId) -> Option<Body> {
    if id == FormId::PLAYER_REF {
        return Some(Body::walker(140., 1.));
    }
    let p = g.world.placed.get(id)?;
    (g.world.forms.sig(p.base) == Some(*b"NPC_")).then(|| Body::walker(140., 1.))
}

fn player_eye(g: &Game<'_>) -> Option<Pos> {
    let s = g.world.peek(FormId::PLAYER_REF)?;
    Some([s.pos[0], s.pos[1], s.pos[2] + 24.0])
}

#[test]
fn control2_3_4_5_6_7_synthetic_crea_bbx_obb_controls() {
    let nif_schema = fnv_nif::Schema::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let esm_schema = Schema::load_dir(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    // Validate NIF extraction negatives directly (missing, duplicate, negative dims, mirrored/shear rotation).
    let id_mat = fnv_world::transform::IDENTITY;
    assert!(creature_bounds::extract_bbx_from_nif(
        &synth_skeleton_nif([0., 0., 20.], [24., 56., 20.], id_mat, 1.0, 1, "BBX"),
        &nif_schema
    )
    .is_some());
    assert!(creature_bounds::extract_bbx_from_nif(
        &synth_skeleton_nif([0., 0., 20.], [24., 56., 20.], id_mat, 1.0, 1, "Other"),
        &nif_schema
    )
    .is_none());
    assert!(creature_bounds::extract_bbx_from_nif(
        &synth_skeleton_nif([0., 0., 20.], [24., 56., 20.], id_mat, 1.0, 0, "BBX"),
        &nif_schema
    )
    .is_none());
    assert!(creature_bounds::extract_bbx_from_nif(
        &synth_skeleton_nif([0., 0., 20.], [24., 56., 20.], id_mat, 1.0, 2, "BBX"),
        &nif_schema
    )
    .is_none());
    assert!(creature_bounds::extract_bbx_from_nif(
        &synth_skeleton_nif([0., 0., 20.], [24., 0., 20.], id_mat, 1.0, 1, "BBX"),
        &nif_schema
    )
    .is_none());
    assert!(creature_bounds::extract_bbx_from_nif(
        &synth_skeleton_nif([0., 0., 20.], [24., 56., f32::NAN], id_mat, 1.0, 1, "BBX"),
        &nif_schema
    )
    .is_none());
    let mirror = [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    assert!(creature_bounds::extract_bbx_from_nif(
        &synth_skeleton_nif([0., 0., 20.], [24., 56., 20.], mirror, 1.0, 1, "BBX"),
        &nif_schema
    )
    .is_none());
    let shear = [1.0, 0.5, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    assert!(creature_bounds::extract_bbx_from_nif(
        &synth_skeleton_nif([0., 0., 20.], [24., 56., 20.], shear, 1.0, 1, "BBX"),
        &nif_schema
    )
    .is_none());
    assert!(creature_bounds::extract_bbx_from_nif(
        &synth_skeleton_nif([0., 0., 20.], [24., 56., 20.], id_mat, -1.0, 1, "BBX"),
        &nif_schema
    )
    .is_none());

    // Build synthetic plugin with renamed/translated creature, BNAM=1.3, XSCL=1.5, NPC, and floor.
    for (base, mesh_name, edid, full) in [
        (0x0000_2000u32, "renamed_quad.nif", "QuadA", "Beast"),
        (0x0001_5000u32, "autre_bete.nif", "BestiaX", "Bête"),
    ] {
        let cell = FormId(base + 1);
        let floor_base = FormId(base + 2);
        let floor_ref = FormId(base + 3);
        let crea_base = FormId(base + 4);
        let crea_ref = FormId(base + 5);
        let npc_base = FormId(base + 6);
        let npc_ref = FormId(base + 7);
        let wall_base = FormId(base + 8);
        let mesh_rel = format!("creatures\\test\\{mesh_name}");

        let tmp = tempfile::tempdir().unwrap();
        let mesh_dir = tmp.path().join("meshes\\creatures\\test");
        std::fs::create_dir_all(&mesh_dir).unwrap();
        std::fs::write(
            mesh_dir.join(mesh_name),
            synth_skeleton_nif([0., 0., 20.], [24., 56., 20.], id_mat, 1.0, 1, "BBX"),
        )
        .unwrap();

        let mut bytes = tes4_hdr();
        bytes.extend(grup_top(
            b"STAT",
            &[
                rec(b"STAT", floor_base.0, 0, &sub(b"EDID", b"Floor\0")),
                rec(b"STAT", wall_base.0, 0, &sub(b"EDID", b"Wall\0")),
            ]
            .concat(),
        ));
        bytes.extend(grup_top(
            b"NPC_",
            &[
                rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &[sub(b"EDID", b"Player\0"), sub(b"ACBS", &[0; 16])].concat()),
                rec(b"NPC_", npc_base.0, 0, &[sub(b"EDID", b"Guard\0"), sub(b"ACBS", &[0; 16])].concat()),
            ]
            .concat(),
        ));
        let mut crea_data = vec![0u8; 16];
        crea_data[6..8].copy_from_slice(&50u16.to_le_bytes()); // health
        bytes.extend(grup_top(
            b"CREA",
            &rec(
                b"CREA",
                crea_base.0,
                0,
                &[
                    sub(b"EDID", format!("{edid}\0").as_bytes()),
                    sub(b"FULL", format!("{full}\0").as_bytes()),
                    sub(b"MODL", format!("{mesh_rel}\0").as_bytes()),
                    sub(b"BNAM", &1.3f32.to_le_bytes()),
                    sub(b"DATA", &crea_data),
                    sub(b"ACBS", &[0; 16]),
                ]
                .concat(),
            ),
        ));
        let ref_data = |pos: Pos, yaw: f32| {
            let mut v = [0u8; 24];
            v[0..4].copy_from_slice(&pos[0].to_le_bytes());
            v[4..8].copy_from_slice(&pos[1].to_le_bytes());
            v[8..12].copy_from_slice(&pos[2].to_le_bytes());
            v[20..24].copy_from_slice(&yaw.to_le_bytes());
            sub(b"DATA", &v)
        };
        let children = [
            rec(b"REFR", floor_ref.0, 0x400, &[sub(b"NAME", &floor_base.0.to_le_bytes()), ref_data([0., 0., -5.], 0.)].concat()),
            rec(
                b"ACRE",
                crea_ref.0,
                0x400,
                &[
                    sub(b"NAME", &crea_base.0.to_le_bytes()),
                    ref_data([0., 0., 0.], std::f32::consts::FRAC_PI_2),
                    sub(b"XSCL", &1.5f32.to_le_bytes()),
                ]
                .concat(),
            ),
            rec(b"ACHR", npc_ref.0, 0x400, &[sub(b"NAME", &npc_base.0.to_le_bytes()), ref_data([0., 300., 0.], 0.)].concat()),
        ]
        .concat();
        bytes.extend(grup_top(
            b"CELL",
            &[
                rec(b"CELL", cell.0, 0, &[sub(b"EDID", b"Arena\0"), sub(b"DATA", &[1u8])].concat()),
                grup_children(cell.0, 6, &grup_children(cell.0, 9, &children)),
            ]
            .concat(),
        ));
        let esp = tmp.path().join("test.esp");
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
        let mut assets = Assets::load(&lo, &esm_schema, &vfs, &nif_schema, [cell]);
        assert!(matches!(assets.creatures.get(&crea_base), Some(creature_bounds::CreatureEntry::Valid(_))), "base={base:#x} missing creature bounds");
        Arc::get_mut(&mut assets).unwrap().cells.insert(
            cell,
            Cell {
                drops: None,
                space: Space::Interior(cell.0),
                land: None,
                water: None,
                entries: vec![Entry {
                    id: floor_ref,
                    base: floor_base,
                    pose: RefPose { form_id: floor_ref.0, position: [0., 0., -5.], rotation: Iso::IDENTITY.rotation, scale: 1. },
                    door: None,
                    speedtree: None,
                    geometry: Some(fnv_phys::RefCollision { objects: vec![block([600., 600., 5.])], ..Default::default() }),
                }],
            },
        );
        let nav = assets.new_spell_case(human_body, player_eye);
        let spells = nav.spell_geometry().unwrap();
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        g.set_actor_place(FormId::PLAYER_REF, Some(cell), [0., -200., 0.], 0.).unwrap();
        g.set_loaded([cell].into_iter().collect());

        // Control 6: local_volumes MUST still exclude CREA (byte-exact unchanged!).
        let case_ref = assets.new_case(human_body);
        assert!(!case_ref.landing_clear(&g, FormId::PLAYER_REF, cell, [0., 0., 0.]));

        // eff_scale = BNAM (1.3) * XSCL (1.5) = 1.95 -> half = [46.8, 109.2, 39.0], top = 78.0!
        // With yaw = FRAC_PI_2, world X half-extent is 109.2, world Y half-extent is 46.8!
        let aim = spells.aim(&g, crea_ref, 500.).unwrap();
        let hit = spells.ray(&g, aim, aim.eye, 500.).unwrap().unwrap();
        assert_eq!(hit.owner, SpellOwner::Actor(crea_ref));

        // Ray above top (z = 82.0 > 78.0) misses (no capsule inflation!).
        let miss_above = spells.ray(&g, SpellAim { cell, eye: [0., -200., 82.], direction: [0., 1., 0.] }, [0., -200., 82.], 400.).unwrap();
        assert!(miss_above.is_none());

        // Control 3/4: SetScale 1.8 replaces XSCL 1.5 -> eff_scale = 1.3 * 1.8 = 2.34 (top = 93.6!).
        g.world.get(crea_ref).unwrap().scale = Some(1.8);
        let hit_scaled = spells.ray(&g, SpellAim { cell, eye: [0., -200., 82.], direction: [0., 1., 0.] }, [0., -200., 82.], 400.).unwrap();
        assert_eq!(hit_scaled.map(|h| h.owner), Some(SpellOwner::Actor(crea_ref)), "SetScale 1.8 -> top 93.6 must now hit z=82");

        // Control 5: invalid SetScale (0.0 / NaN) fails closed!
        g.world.get(crea_ref).unwrap().scale = Some(0.0);
        assert!(spells.aim(&g, crea_ref, 500.).is_err());
        g.world.get(crea_ref).unwrap().scale = Some(1.8);

        // Control 6: splash uses OBB center (z=46.8), NOT hardcoded feet+64 (64.0).
        let sp = spells.splash(&g, cell, fnv_game::ai::headless::SpellHit { owner: SpellOwner::Other, point: [0., 0., 10.], normal: [0., 0., 1.] }, 40.0).unwrap();
        assert!(sp.contains(&SpellOwner::Actor(crea_ref)), "splash r=40 at z=10 must hit OBB center z=46.8");
        let sp_miss = spells.splash(&g, cell, fnv_game::ai::headless::SpellHit { owner: SpellOwner::Other, point: [0., 0., 10.], normal: [0., 0., 1.] }, 30.0).unwrap();
        assert!(!sp_miss.contains(&SpellOwner::Actor(crea_ref)), "splash r=30 at z=10 must miss OBB center z=46.8");

        // Control 7: cold SaveLoad preserves SetScale and rebuilds OBB cleanly.
        let snap = g.snapshot();
        let mut g2 = Game::restore(&data, World::restore(&forms, &refs, &snap.sim).unwrap(), GameConfig::default(), &snap).unwrap();
        g2.set_loaded([cell].into_iter().collect());
        let nav2 = assets.new_spell_case(human_body, player_eye);
        let hit2 = nav2.spell_geometry().unwrap().ray(&g2, SpellAim { cell, eye: [0., -200., 82.], direction: [0., 1., 0.] }, [0., -200., 82.], 400.).unwrap();
        assert_eq!(hit2.map(|h| h.owner), Some(SpellOwner::Actor(crea_ref)));

        // Control 4: disabled creature disappears immediately.
        g2.world.set_enabled(crea_ref, false).unwrap();
        let hit_off = nav2.spell_geometry().unwrap().ray(&g2, SpellAim { cell, eye: [0., -200., 40.], direction: [0., 1., 0.] }, [0., -200., 40.], 400.).unwrap();
        assert!(hit_off.is_none());
    }
}

#[test]
fn control1_installed_se37_nd03_da_crea_bounds_and_lawful_stance() {
    let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let dir = Path::new(&root).join("Data");
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let names = [
        "Oblivion.esm",
        "DLCShiveringIsles.esp",
        "Knights.esp",
        "DLCHorseArmor.esp",
        "DLCOrrery.esp",
        "DLCFrostcrag.esp",
        "DLCSpellTomes.esp",
        "DLCMehrunesRazor.esp",
        "DLCVileLair.esp",
        "DLCThievesDen.esp",
        "DLCBattlehornCastle.esp",
    ];
    let existing: Vec<_> = names
        .iter()
        .filter(|n| dir.join(n).exists())
        .map(|n| Plugin::open(dir.join(n)).unwrap())
        .collect();
    let lo = LoadOrder::new(&existing).unwrap();
    let esm_schema = Schema::load_dir(schemas.join("oblivion")).unwrap();
    let forms = FormStore::build(&lo, &esm_schema);
    let refs = RefTable::build(&lo, &esm_schema);
    let data = GameData::build(
        &lo,
        &esm_schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    let cells = [0x0000_D22Du32, 0x0000_7C20, 0x0000_686C, 0x0000_686B].map(FormId);
    let assets = Assets::open(&lo, &esm_schema, &dir, &schemas.join("nif"), cells).unwrap();
    let se37_base = FormId(0x0001_1B6A);
    let knights_pi = lo
        .plugins
        .iter()
        .position(|p| p.name.eq_ignore_ascii_case("Knights.esp"))
        .expect("Knights.esp");
    let nd03_base = FormId(lo.to_global(knights_pi, 0x0100_0FB0).unwrap());
    let rat_base = FormId(0x0008_DFE8);
    let dog_base = FormId(0x0002_6B84);
    for (label, bid, expect_bnam) in [
        ("SE37_Baliwog", se37_base, 1.2f32),
        ("ND03_Bear", nd03_base, 1.3),
        ("DA_Rat", rat_base, 1.0),
        ("DA_Dog", dog_base, 1.0),
    ] {
        let Some(creature_bounds::CreatureEntry::Valid(b)) = assets.creatures.get(&bid) else {
            panic!("missing valid {label}: {:?}", assets.creatures.get(&bid));
        };
        assert!((b.base_scale.unwrap_or(1.0) - expect_bnam).abs() < 1e-4, "{label} bnam={:?}", b.base_scale);
        assert!(b.half_extents.iter().all(|v| v.is_finite() && *v > 0.0));
        eprintln!("130_INSTALLED {label} base={bid} center={:?} half={:?} bnam={:?}", b.center_local, b.half_extents, b.base_scale);
    }

    // Separate lawful non-overlapping stance for SE37 D22D target 0x00078556 (NO quest credit!).
    let target = FormId(0x0007_8556);
    let d22d = FormId(0x0000_D22D);
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    let tp = refs.get(target).unwrap();
    let yaw = tp.rot[2];
    let (sy, cy) = yaw.sin_cos();
    let stance = [tp.pos[0] + cy * 140.0, tp.pos[1] - sy * 140.0, tp.pos[2]];
    g.set_actor_place(FormId::PLAYER_REF, Some(d22d), stance, 0.).unwrap();
    g.set_loaded([d22d].into_iter().collect());
    let nav = assets.new_spell_case(human_body, player_eye);
    let spells = nav.spell_geometry().unwrap();
    let aim = spells.aim(&g, target, 300.).unwrap();
    let hit = spells.ray(&g, aim, aim.eye, 300.).unwrap().unwrap();
    assert_eq!(hit.owner, SpellOwner::Actor(target));
    // Above Baliwog top (feet.z + 48.0 < feet.z + 52.0 < inflated 57.6): must miss!
    let high_eye = [stance[0], stance[1], tp.pos[2] + 54.0];
    let dir_flat = {
        let dx = tp.pos[0] - high_eye[0];
        let dy = tp.pos[1] - high_eye[1];
        let len = dx.hypot(dy);
        [dx / len, dy / len, 0.0]
    };
    let miss_high = spells.ray(&g, SpellAim { cell: d22d, eye: high_eye, direction: dir_flat }, high_eye, 300.).unwrap();
    assert!(miss_high.is_none(), "SE37 Baliwog must NOT inflate vertically above z+48.0");
    // local_volumes (non-spell callers) remains unchanged and still excludes CREA.
    assert!(!assets.new_case(human_body).landing_clear(&g, FormId::PLAYER_REF, d22d, tp.pos));
}
