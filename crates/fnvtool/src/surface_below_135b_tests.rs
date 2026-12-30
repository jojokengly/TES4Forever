//! §4 controls for #135B: `Case::surface_below` in `crates/fnvtool/src/headless_nav.rs`.
//! Reuses `Case::scene` / `PhysWorld::ray` and winning cell/placed water heights,
//! independent of `self.body` (covers `NPC_` and `CREA`), zero `fnv-game`/`fnv-phys` edits,
//! zero quest credit.
use super::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::ai::headless::Surface;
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

fn ref_data(pos: Pos) -> Vec<u8> {
    let mut v = [0u8; 24];
    v[0..4].copy_from_slice(&pos[0].to_le_bytes());
    v[4..8].copy_from_slice(&pos[1].to_le_bytes());
    v[8..12].copy_from_slice(&pos[2].to_le_bytes());
    sub(b"DATA", &v)
}

fn block(half: Pos, layer: u8) -> CollisionObject {
    CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Static,
        layer,
        mass: 0.0,
        friction: 0.5,
        restitution: 0.0,
        shape: Arc::new(Shape::Box { half_extents: half }),
        shell: 0.0,
        material: None,
        wind: false,
    }
}

fn no_body(_g: &Game<'_>, _a: FormId) -> Option<Body> {
    None
}

fn human_only_body(g: &Game<'_>, a: FormId) -> Option<Body> {
    let p = g.world.placed.get(a)?;
    (g.world.forms.sig(p.base) == Some(*b"NPC_")).then(|| Body::walker(140.0, 1.0))
}

#[test]
fn controls_1_to_7_surface_below_solid_water_submerged_and_fail_closed() {
    let esm_schema = Schema::load_dir(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    let nif_schema = fnv_nif::Schema::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();

    // Control 2 & 3: renamed/translated display data and remapped FormIDs produce identical surfaces.
    for (base, cell_name, crea_full) in [
        (0x0000_3000u32, "DropArena", "Sky Hound"),
        (0x0001_7000u32, "Fosse", "Chien"),
    ] {
        let cell = FormId(base + 1);
        let unknown_cell = FormId(base + 2);
        let floor_base = FormId(base + 3);
        let floor_ref = FormId(base + 4);
        let plat_base = FormId(base + 5);
        let plat_ref = FormId(base + 6);
        let water_base = FormId(base + 7);
        let water_ref = FormId(base + 8);
        let crea_base = FormId(base + 9);
        let crea_ref = FormId(base + 10);
        let npc_base = FormId(base + 11);
        let npc_ref = FormId(base + 12);

        let mut crea_data = vec![0u8; 20];
        crea_data[6..8].copy_from_slice(&3u16.to_le_bytes()); // hp = 3

        let mut bytes = tes4_hdr();
        bytes.extend(grup_top(
            b"STAT",
            &[
                rec(b"STAT", floor_base.0, 0, &sub(b"EDID", b"Floor\0")),
                rec(b"STAT", plat_base.0, 0, &sub(b"EDID", b"Platform\0")),
                rec(b"STAT", water_base.0, 0, &sub(b"EDID", b"WaterPlane\0")),
            ]
            .concat(),
        ));
        bytes.extend(grup_top(
            b"NPC_",
            &[
                rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &[sub(b"EDID", b"Player\0"), sub(b"ACBS", &[0; 16])].concat()),
                rec(b"NPC_", npc_base.0, 0, &[sub(b"EDID", b"Human\0"), sub(b"ACBS", &[0; 16])].concat()),
            ]
            .concat(),
        ));
        bytes.extend(grup_top(
            b"CREA",
            &rec(
                b"CREA",
                crea_base.0,
                0,
                &[
                    sub(b"EDID", b"DropCrea\0"),
                    sub(b"FULL", format!("{crea_full}\0").as_bytes()),
                    sub(b"DATA", &crea_data),
                    sub(b"ACBS", &[0; 16]),
                ]
                .concat(),
            ),
        ));
        let children = [
            rec(b"REFR", floor_ref.0, 0x400, &[sub(b"NAME", &floor_base.0.to_le_bytes()), ref_data([0., 0., -5.])].concat()),
            rec(b"REFR", plat_ref.0, 0x400, &[sub(b"NAME", &plat_base.0.to_le_bytes()), ref_data([400., 0., 500.])].concat()),
            rec(b"REFR", water_ref.0, 0x400, &[sub(b"NAME", &water_base.0.to_le_bytes()), ref_data([-400., 0., 100.])].concat()),
            rec(b"ACRE", crea_ref.0, 0x400, &[sub(b"NAME", &crea_base.0.to_le_bytes()), ref_data([0., 0., 11_071.])].concat()),
            rec(b"ACHR", npc_ref.0, 0x400, &[sub(b"NAME", &npc_base.0.to_le_bytes()), ref_data([0., 100., 0.])].concat()),
        ]
        .concat();
        bytes.extend(grup_top(
            b"CELL",
            &[
                rec(b"CELL", cell.0, 0, &[sub(b"EDID", format!("{cell_name}\0").as_bytes()), sub(b"DATA", &[1u8])].concat()),
                grup_children(cell.0, 6, &grup_children(cell.0, 9, &children)),
                rec(b"CELL", unknown_cell.0, 0, &[sub(b"EDID", b"Unknown\0"), sub(b"DATA", &[1u8])].concat()),
            ]
            .concat(),
        ));

        let tmp = tempfile::tempdir().unwrap();
        let esp = tmp.path().join("surface.esp");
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
        let mut assets = Assets::load(&lo, &esm_schema, &vfs, &nif_schema, []);
        let a_mut = Arc::get_mut(&mut assets).unwrap();
        a_mut.unknown.insert(unknown_cell, vec![]);
        a_mut.cells.insert(
            cell,
            Cell {
                drops: None,
                space: Space::Interior(cell.0),
                land: None,
                water: None,
                entries: vec![
                    Entry {
                        id: floor_ref,
                        base: floor_base,
                        pose: RefPose { form_id: floor_ref.0, position: [0., 0., -5.], rotation: Iso::IDENTITY.rotation, scale: 1. },
                        door: None,
                        speedtree: None,
                        geometry: Some(fnv_phys::RefCollision { objects: vec![block([1000., 1000., 5.], layers::STATIC)], ..Default::default() }),
                    },
                    Entry {
                        id: plat_ref,
                        base: plat_base,
                        pose: RefPose { form_id: plat_ref.0, position: [400., 0., 500.], rotation: Iso::IDENTITY.rotation, scale: 1. },
                        door: None,
                        speedtree: None,
                        geometry: Some(fnv_phys::RefCollision { objects: vec![block([100., 100., 10.], layers::STATIC)], ..Default::default() }),
                    },
                    Entry {
                        id: water_ref,
                        base: water_base,
                        pose: RefPose { form_id: water_ref.0, position: [-400., 0., 100.], rotation: Iso::IDENTITY.rotation, scale: 1. },
                        door: None,
                        speedtree: None,
                        geometry: Some(fnv_phys::RefCollision {
                            water: vec![block([150., 150., 100.], layers::WATER)],
                            ..Default::default()
                        }),
                    },
                ],
            },
        );

        let nav = assets.new_case(no_body);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        g.set_actor_place(FormId::PLAYER_REF, Some(cell), [0., -500., 0.], 0.).unwrap();
        g.set_loaded([cell].into_iter().collect());

        // Control 1 & 6: high-altitude CREA (even with no_body!) gets exact Solid { z: 0.0 }!
        assert_eq!(nav.surface_below(&g, crea_ref, cell, [0., 0., 11_071.]), Surface::Solid { z: 0.0 });
        // Control 4: elevated platform above floor catches actor at z=510.0 (not terrain below!).
        assert_eq!(nav.surface_below(&g, crea_ref, cell, [400., 0., 1000.]), Surface::Solid { z: 510.0 });
        // Control 4: high-altitude drop (>2048u) above placed water volume detects Surface::Water!
        assert_eq!(nav.surface_below(&g, crea_ref, cell, [-400., 0., 5000.]), Surface::Water { z: 200.0 });
        // Control 6 (Guardrail 1): submerged actor (wz > feet.z + 2.0) MUST return Surface::Uncovered!
        assert_eq!(nav.surface_below(&g, crea_ref, cell, [-400., 0., 50.]), Surface::Uncovered);

        // Control 4: disabling elevated platform exposes floor underneath immediately (epoch change).
        g.world.set_enabled(plat_ref, false).unwrap();
        assert_eq!(nav.surface_below(&g, crea_ref, cell, [400., 0., 1000.]), Surface::Solid { z: 0.0 });

        // Control 5: unknown cell, unloaded cell, non-finite pos, ray miss -> Surface::Uncovered.
        assert_eq!(nav.surface_below(&g, crea_ref, unknown_cell, [0., 0., 100.]), Surface::Uncovered);
        assert_eq!(nav.surface_below(&g, crea_ref, cell, [5000., 0., 100.]), Surface::Uncovered);
        assert_eq!(nav.surface_below(&g, crea_ref, cell, [f32::NAN, 0., 100.]), Surface::Uncovered);

        // Control 4: cell water level (`data.water`) overrides seabed and fails closed on NaN.
        let mut water_assets = (*assets).clone_for_water_test(cell, Some(250.0));
        let nav_w = water_assets.new_case(human_only_body);
        assert_eq!(nav_w.surface_below(&g, crea_ref, cell, [0., 0., 5000.]), Surface::Water { z: 250.0 });
        // Submerged below cell water -> Surface::Uncovered (NOT Solid seabed!).
        assert_eq!(nav_w.surface_below(&g, crea_ref, cell, [0., 0., 100.]), Surface::Uncovered);
        // Standing above floor when platform is higher than cell water -> Solid { z: 510.0 }.
        g.world.set_enabled(plat_ref, true).unwrap();
        assert_eq!(nav_w.surface_below(&g, crea_ref, cell, [400., 0., 1000.]), Surface::Solid { z: 510.0 });
        water_assets = (*assets).clone_for_water_test(cell, Some(f32::NAN));
        assert_eq!(water_assets.new_case(human_only_body).surface_below(&g, crea_ref, cell, [0., 0., 100.]), Surface::Uncovered);

        // Control 7: cold SaveLoad after landing reports grounded Solid { z: 0.0 } (`above <= 2.0`).
        g.set_actor_place(crea_ref, Some(cell), [0., 0., 0.], 0.).unwrap();
        let snap = g.snapshot();
        let mut g2 = Game::restore(&data, World::restore(&forms, &refs, &snap.sim).unwrap(), GameConfig::default(), &snap).unwrap();
        g2.set_loaded([cell].into_iter().collect());
        let nav2 = assets.new_case(no_body);
        assert!(
            matches!(nav2.surface_below(&g2, crea_ref, cell, [0., 0., 0.]), Surface::Solid { z } if z.abs() < 1e-3),
            "expected grounded Solid near 0.0 after cold SaveLoad"
        );
    }
}

trait TestAssetsExt {
    fn clone_for_water_test(&self, cell: FormId, water: Option<f32>) -> Arc<Assets>;
}

impl TestAssetsExt for Assets {
    fn clone_for_water_test(&self, cell: FormId, water: Option<f32>) -> Arc<Assets> {
        let mut cells = BTreeMap::new();
        for (&id, c) in &self.cells {
            cells.insert(
                id,
                Cell {
                    drops: c.drops.clone(),
                    space: c.space,
                    land: c.land.clone(),
                    water: if id == cell { water } else { c.water },
                    entries: c
                        .entries
                        .iter()
                        .map(|e| Entry {
                            id: e.id,
                            base: e.base,
                            pose: e.pose,
                            door: e.door.clone(),
                            speedtree: e.speedtree.clone(),
                            geometry: e.geometry.clone(),
                        })
                        .collect(),
                },
            );
        }
        Arc::new(Assets {
            beds: beds::Catalog::default(),
            grids: self.grids.clone(),
            cells,
            spaces: self.spaces.clone(),
            creatures: self.creatures.clone(),
            unknown: self.unknown.clone(),
            diagnostics: self.diagnostics.clone(),
        })
    }
}
