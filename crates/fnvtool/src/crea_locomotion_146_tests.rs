//! §4 controls for #146: TES4 `CREA` headless locomotion body reusing `#130` `BSBound` `"BBX"`.
//! Option A sphere-clamped upright capsule (`[design: sphere-clamped upright capsule]`),
//! winning `Speed` AV + `fMoveCharWalkMin`/`fMoveCharWalkMax` GMSTs (`[hypothesis]`),
//! single-application `eff_scale = BNAM * ref_scale` (`[existing hypothesis]`),
//! cross-actor `local_volumes` consistency, zero `NPC_` fallback, zero quest credit.
use super::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::ai::headless::{SpellAim, SpellOwner};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionAv};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

const SPEED_AV: u16 = OblivionAv::Attribute(OblivionAttribute::Speed).to_game_av_code();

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

fn synth_skeleton_nif(center: Pos, dims: Pos, bbx_count: usize) -> Vec<u8> {
    let id_mat = fnv_world::transform::IDENTITY;
    let mut blocks: Vec<(u16, Vec<u8>)> = Vec::new();
    let mut node = Vec::new();
    let name_bytes = b"Scene Root";
    node.extend_from_slice(&(name_bytes.len() as u32).to_le_bytes());
    node.extend_from_slice(name_bytes);
    node.extend_from_slice(&(bbx_count as u32).to_le_bytes());
    for i in 0..bbx_count {
        node.extend_from_slice(&((i + 1) as i32).to_le_bytes());
    }
    node.extend_from_slice(&(-1i32).to_le_bytes());
    node.extend_from_slice(&14u16.to_le_bytes());
    for v in [0.0f32, 0.0, 0.0] {
        node.extend_from_slice(&v.to_le_bytes());
    }
    for v in id_mat {
        node.extend_from_slice(&v.to_le_bytes());
    }
    node.extend_from_slice(&1.0f32.to_le_bytes());
    node.extend_from_slice(&0u32.to_le_bytes());
    node.extend_from_slice(&(-1i32).to_le_bytes());
    node.extend_from_slice(&0u32.to_le_bytes());
    node.extend_from_slice(&0u32.to_le_bytes());
    blocks.push((0, node));

    for _ in 0..bbx_count {
        let mut bbx = Vec::new();
        let nb = b"BBX";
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

    let mut out = Vec::new();
    out.extend_from_slice(b"Gamebryo File Format, Version 20.0.0.5\n");
    out.extend_from_slice(&0x1400_0005u32.to_le_bytes());
    out.push(1);
    out.extend_from_slice(&10u32.to_le_bytes());
    out.extend_from_slice(&(blocks.len() as u32).to_le_bytes());
    out.extend_from_slice(&11u32.to_le_bytes());
    for _ in 0..3 {
        out.push(1);
        out.push(0);
    }
    out.extend_from_slice(&2u16.to_le_bytes());
    for t in [b"NiNode".as_slice(), b"BSBound".as_slice()] {
        out.extend_from_slice(&(t.len() as u32).to_le_bytes());
        out.extend_from_slice(t);
    }
    for (ti, _) in &blocks {
        out.extend_from_slice(&ti.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes());
    for (_, b) in &blocks {
        out.extend_from_slice(b);
    }
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out
}

fn block(half: Pos) -> CollisionObject {
    CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Static,
        layer: layers::STATIC,
        mass: 0.0,
        friction: 0.5,
        restitution: 0.0,
        shape: Arc::new(Shape::Box { half_extents: half }),
        shell: 0.0,
        material: None,
        wind: false,
    }
}

fn human_only_body(g: &Game<'_>, a: FormId) -> Option<Body> {
    if a == FormId::PLAYER_REF {
        let s = g.world.peek(a)?.scale.unwrap_or(1.0);
        return Some(Body::walker(140.0, s));
    }
    let p = g.world.placed.get(a)?;
    (g.world.forms.sig(p.base) == Some(*b"NPC_")).then(|| {
        let s = g.world.peek(a).and_then(|st| st.scale).or(p.scale).unwrap_or(1.0);
        Body::walker(140.0, s)
    })
}

fn player_eye(g: &Game<'_>) -> Option<Pos> {
    let p = g.world.peek(FormId::PLAYER_REF)?.pos;
    let s = g.world.peek(FormId::PLAYER_REF)?.scale.unwrap_or(1.0);
    Some([p[0], p[1], p[2] + 112.0 * s])
}

fn ref_data(pos: Pos, yaw: f32) -> Vec<u8> {
    let mut v = [0u8; 24];
    v[0..4].copy_from_slice(&pos[0].to_le_bytes());
    v[4..8].copy_from_slice(&pos[1].to_le_bytes());
    v[8..12].copy_from_slice(&pos[2].to_le_bytes());
    v[20..24].copy_from_slice(&yaw.to_le_bytes());
    sub(b"DATA", &v)
}

fn gmst_f32(id: u32, edid: &str, value: f32) -> Vec<u8> {
    rec(
        b"GMST",
        id,
        0,
        &[
            sub(b"EDID", format!("{edid}\0").as_bytes()),
            sub(b"DATA", &value.to_le_bytes()),
        ]
        .concat(),
    )
}

#[test]
fn control1_to_7_crea_locomotion_bbx_controls() {
    let nif_schema = fnv_nif::Schema::load_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let esm_schema = Schema::load_dir(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();

    // Control 2 & 3: renamed/translated display data + remapped FormIDs produce identical body/speed.
    for (base, mesh_name, edid, full, custom_gmst) in [
        (0x0000_2000u32, "quad_alpha.nif", "QuadAlpha", "Forest Beast", false),
        (0x0001_5000u32, "bete_omega.nif", "BeteOmega", "Bête", true),
    ] {
        let cell = FormId(base + 1);
        let floor_base = FormId(base + 2);
        let floor_ref = FormId(base + 3);
        let crea_base = FormId(base + 4);
        let crea_ref = FormId(base + 5);
        let rat_base = FormId(base + 6);
        let rat_ref = FormId(base + 7);
        let bad_base = FormId(base + 8);
        let bad_ref = FormId(base + 9);
        let nodata_base = FormId(base + 10);
        let nodata_ref = FormId(base + 11);
        let npc_base = FormId(base + 12);
        let npc_ref = FormId(base + 13);
        let wall_base = FormId(base + 14);
        let wall_l = FormId(base + 15);
        let wall_r = FormId(base + 16);
        let gmst_min = FormId(base + 17);
        let gmst_max = FormId(base + 18);

        let tmp = tempfile::tempdir().unwrap();
        let mesh_dir = tmp.path().join("meshes\\creatures\\synth");
        std::fs::create_dir_all(&mesh_dir).unwrap();
        let mesh_rel = format!("creatures\\synth\\{mesh_name}");
        // Elongated quadruped (ND03Bear-proportioned: half_x=16.48, half_y=60.58, half_z=30.68, center_z=30.60).
        std::fs::write(
            mesh_dir.join(mesh_name),
            synth_skeleton_nif([0., 0., 30.60], [16.48, 60.58, 30.68], 1),
        )
        .unwrap();
        // Low/wide creature (DA_Rat-proportioned: height=40 < 2 * half_x=48).
        std::fs::write(
            mesh_dir.join("low_wide.nif"),
            synth_skeleton_nif([0., 0., 20.0], [24.0, 40.0, 20.0], 1),
        )
        .unwrap();
        // Invalid skeleton: duplicate BBX.
        std::fs::write(
            mesh_dir.join("dup_bbx.nif"),
            synth_skeleton_nif([0., 0., 20.0], [16.0, 20.0, 20.0], 2),
        )
        .unwrap();

        let mut crea_data = vec![0u8; 20];
        crea_data[6..8].copy_from_slice(&80u16.to_le_bytes()); // health
        crea_data[16] = 40; // Tes4Attributes8.speed (default GMST: 106.0, custom GMST: 100.0)

        let mut rat_data = vec![0u8; 20];
        rat_data[6..8].copy_from_slice(&15u16.to_le_bytes());
        rat_data[16] = 60;

        let short_data = vec![0u8; 16]; // missing Tes4Attributes8 -> fail closed

        let mut bytes = tes4_hdr();
        if custom_gmst {
            bytes.extend(grup_top(
                b"GMST",
                &[
                    gmst_f32(gmst_min.0, "fMoveCharWalkMin", 60.0),
                    gmst_f32(gmst_max.0, "fMoveCharWalkMax", 160.0),
                ]
                .concat(),
            ));
        }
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
                rec(b"NPC_", npc_base.0, 0, &[sub(b"EDID", b"Walker\0"), sub(b"ACBS", &[0; 16])].concat()),
            ]
            .concat(),
        ));
        bytes.extend(grup_top(
            b"CREA",
            &[
                rec(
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
                rec(
                    b"CREA",
                    rat_base.0,
                    0,
                    &[
                        sub(b"EDID", b"LowWide\0"),
                        sub(b"MODL", b"creatures\\synth\\low_wide.nif\0"),
                        sub(b"BNAM", &1.0f32.to_le_bytes()),
                        sub(b"DATA", &rat_data),
                        sub(b"ACBS", &[0; 16]),
                    ]
                    .concat(),
                ),
                rec(
                    b"CREA",
                    bad_base.0,
                    0,
                    &[
                        sub(b"EDID", b"BadBbx\0"),
                        sub(b"MODL", b"creatures\\synth\\dup_bbx.nif\0"),
                        sub(b"BNAM", &1.0f32.to_le_bytes()),
                        sub(b"DATA", &crea_data),
                        sub(b"ACBS", &[0; 16]),
                    ]
                    .concat(),
                ),
                rec(
                    b"CREA",
                    nodata_base.0,
                    0,
                    &[
                        sub(b"EDID", b"ShortData\0"),
                        sub(b"MODL", format!("{mesh_rel}\0").as_bytes()),
                        sub(b"BNAM", &1.0f32.to_le_bytes()),
                        sub(b"DATA", &short_data),
                        sub(b"ACBS", &[0; 16]),
                    ]
                    .concat(),
                ),
            ]
            .concat(),
        ));

        // Gap along Y=200 between two walls: x in [-36, +36] (total clear width = 72u).
        // At eff_scale = 1.3 * 1.5 = 1.95 -> shoulder radius = 16.48 * 1.95 = 32.136 -> diameter = 64.27 < 72 (FITS!).
        // At SetScale = 1.8 -> eff_scale = 2.34 -> shoulder radius = 16.48 * 2.34 = 38.56 -> diameter = 77.13 > 72 (BLOCKED!).
        let children = [
            rec(b"REFR", floor_ref.0, 0x400, &[sub(b"NAME", &floor_base.0.to_le_bytes()), ref_data([0., 0., -5.], 0.)].concat()),
            rec(b"REFR", wall_l.0, 0x400, &[sub(b"NAME", &wall_base.0.to_le_bytes()), ref_data([-136., 200., 100.], 0.)].concat()),
            rec(b"REFR", wall_r.0, 0x400, &[sub(b"NAME", &wall_base.0.to_le_bytes()), ref_data([136., 200., 100.], 0.)].concat()),
            rec(
                b"ACRE",
                crea_ref.0,
                0x400,
                &[
                    sub(b"NAME", &crea_base.0.to_le_bytes()),
                    ref_data([0., 0., 0.], 0.),
                    sub(b"XSCL", &1.5f32.to_le_bytes()),
                ]
                .concat(),
            ),
            rec(
                b"ACRE",
                rat_ref.0,
                0x400,
                &[sub(b"NAME", &rat_base.0.to_le_bytes()), ref_data([300., 0., 0.], 0.)].concat(),
            ),
            rec(
                b"ACRE",
                bad_ref.0,
                0x400,
                &[sub(b"NAME", &bad_base.0.to_le_bytes()), ref_data([-300., 0., 0.], 0.)].concat(),
            ),
            rec(
                b"ACRE",
                nodata_ref.0,
                0x400,
                &[sub(b"NAME", &nodata_base.0.to_le_bytes()), ref_data([-300., -300., 0.], 0.)].concat(),
            ),
            rec(
                b"ACHR",
                npc_ref.0,
                0x400,
                &[sub(b"NAME", &npc_base.0.to_le_bytes()), ref_data([0., -250., 0.], 0.)].concat(),
            ),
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
        assert!(matches!(assets.creatures.get(&crea_base), Some(creature_bounds::CreatureEntry::Valid(_))));
        assert!(matches!(assets.creatures.get(&rat_base), Some(creature_bounds::CreatureEntry::Valid(_))));
        assert!(matches!(assets.creatures.get(&bad_base), Some(creature_bounds::CreatureEntry::Invalid)));
        assert!(matches!(assets.creatures.get(&nodata_base), Some(creature_bounds::CreatureEntry::Valid(_))));
        Arc::get_mut(&mut assets).unwrap().cells.insert(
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
                        geometry: Some(fnv_phys::RefCollision { objects: vec![block([800., 800., 5.])], ..Default::default() }),
                    },
                    Entry {
                        id: wall_l,
                        base: wall_base,
                        pose: RefPose { form_id: wall_l.0, position: [-136., 200., 100.], rotation: Iso::IDENTITY.rotation, scale: 1. },
                        door: None,
                        speedtree: None,
                        geometry: Some(fnv_phys::RefCollision { objects: vec![block([100., 20., 100.])], ..Default::default() }),
                    },
                    Entry {
                        id: wall_r,
                        base: wall_base,
                        pose: RefPose { form_id: wall_r.0, position: [136., 200., 100.], rotation: Iso::IDENTITY.rotation, scale: 1. },
                        door: None,
                        speedtree: None,
                        geometry: Some(fnv_phys::RefCollision { objects: vec![block([100., 20., 100.])], ..Default::default() }),
                    },
                ],
            },
        );
        let nav = assets.new_spell_case(human_only_body, player_eye);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        g.set_actor_place(FormId::PLAYER_REF, Some(cell), [0., -400., 0.], 0.).unwrap();
        g.set_loaded([cell].into_iter().collect());
        // Disable bad_ref and nodata_ref first so local_volumes covers the valid arena cleanly.
        g.world.set_enabled(bad_ref, false).unwrap();
        g.world.set_enabled(nodata_ref, false).unwrap();

        // Control 1: valid CREA speed & shoulder-width traversal (NOT 140.0, NOT 0.0!).
        let expected_speed = if custom_gmst { 100.0 } else { 106.0 };
        let spd = nav.speed(&g, crea_ref);
        assert!((spd - expected_speed).abs() < 1e-3, "expected speed {expected_speed}, got {spd}");
        assert!(nav.walkable(&g, crea_ref, [0., 0., 0.], [0., 120., 0.]), "CREA must walk over open floor");
        assert!(nav.walkable(&g, crea_ref, [0., 0., 0.], [0., 260., 0.]), "shoulder width 64.27u must fit 72u gap at scale 1.95");

        // Control 4: SetScale 1.8 replaces XSCL 1.5 -> eff_scale = 2.34 -> diameter 77.13 > 72u (BLOCKED!).
        g.world.get(crea_ref).unwrap().scale = Some(1.8);
        assert!(!nav.walkable(&g, crea_ref, [0., 0., 0.], [0., 260., 0.]), "enlarged shoulder width 77.13u must NOT fit 72u gap");

        // Control 4: Speed AV override (SetAV + ModAV) changes walk speed using winning GMSTs.
        g.extra.entry(crea_ref).or_default().actor_values.insert(SPEED_AV, 100.0);
        let expected_fast = if custom_gmst { 160.0 } else { 130.0 };
        assert!((nav.speed(&g, crea_ref) - expected_fast).abs() < 1e-3, "expected fast speed {expected_fast}, got {}", nav.speed(&g, crea_ref));

        // Control 5: Speed=0 and invalid SetScale fail closed.
        g.extra.entry(crea_ref).or_default().actor_values.insert(SPEED_AV, 0.0);
        assert_eq!(nav.speed(&g, crea_ref), 0.0);
        assert!(!nav.walkable(&g, crea_ref, [0., 0., 0.], [0., 100., 0.]));
        g.extra.entry(crea_ref).or_default().actor_values.remove(&SPEED_AV);
        g.world.get(crea_ref).unwrap().scale = Some(f32::NAN);
        assert_eq!(nav.speed(&g, crea_ref), 0.0);
        assert!(!nav.walkable(&g, crea_ref, [0., 0., 0.], [0., 100., 0.]));
        g.world.get(crea_ref).unwrap().scale = Some(1.5);

        // Control 6: Low/wide creature (height 40 < 2 * half_x 48) clamps to sphere r=20, h=40 without panic or inflation.
        let rat_spd = nav.speed(&g, rat_ref);
        let expected_rat_spd = if custom_gmst { 120.0 } else { 114.0 };
        assert!((rat_spd - expected_rat_spd).abs() < 1e-3, "expected rat speed {expected_rat_spd}, got {rat_spd}");
        assert!(nav.walkable(&g, rat_ref, [300., 0., 0.], [300., 120., 0.]), "sphere-clamped low/wide CREA must walk without panic");

        // Control 6: Cross-actor local_volumes blocks NPC_ from landing on living CREA.
        assert!(!nav.landing_clear(&g, npc_ref, cell, [0., 0., 0.]), "NPC_ must respect living CREA obstacle");
        assert!(nav.landing_clear(&g, npc_ref, cell, [150., 0., 0.]), "NPC_ clear of CREA must succeed");

        // Control 6: #130 spell HitBox remains exact (no vertical inflation on low/wide rat: top z=40, miss at z=44!).
        let spells = nav.spell_geometry().unwrap();
        let high_miss = spells
            .ray(
                &g,
                SpellAim { cell, eye: [300., -200., 44.], direction: [0., 1., 0.] },
                [300., -200., 44.],
                350.,
            )
            .unwrap();
        assert!(high_miss.is_none(), "low/wide CREA spell HitBox must stay exact (no vertical inflation)");
        let body_hit = spells
            .ray(
                &g,
                SpellAim { cell, eye: [300., -200., 20.], direction: [0., 1., 0.] },
                [300., -200., 20.],
                350.,
            )
            .unwrap();
        assert_eq!(body_hit.map(|h| h.owner), Some(SpellOwner::Actor(rat_ref)));

        // Control 5: Invalid BBX CREA and short-DATA CREA fail closed (zero NPC_ fallback),
        // and enabling invalid CREA makes local_volumes fail closed.
        g.world.set_enabled(bad_ref, true).unwrap();
        assert_eq!(nav.speed(&g, bad_ref), 0.0);
        assert!(!nav.walkable(&g, bad_ref, [-300., 0., 0.], [-300., 50., 0.]));
        assert!(!nav.landing_clear(&g, npc_ref, cell, [150., 0., 0.]), "CreatureEntry::Invalid must fail closed in local_volumes");
        g.world.set_enabled(bad_ref, false).unwrap();

        g.world.set_enabled(nodata_ref, true).unwrap();
        assert_eq!(nav.speed(&g, nodata_ref), 0.0);
        assert!(!nav.walkable(&g, nodata_ref, [-300., -300., 0.], [-300., -250., 0.]));
        g.world.set_enabled(nodata_ref, false).unwrap();

        // Control 7: Cold SaveLoad preserves CREA speed, scale, and walkability identically.
        g.world.get(crea_ref).unwrap().scale = Some(1.8);
        g.extra.entry(crea_ref).or_default().actor_values.insert(SPEED_AV, 100.0);
        g.set_actor_place(crea_ref, Some(cell), [0., 60., 0.], 0.).unwrap();
        let snap = g.snapshot();
        let restored_world = World::restore(&forms, &refs, &snap.sim).unwrap();
        let g2 = Game::restore(&data, restored_world, GameConfig::default(), &snap).unwrap();
        let nav2 = assets.new_spell_case(human_only_body, player_eye);
        assert!((nav2.speed(&g2, crea_ref) - expected_fast).abs() < 1e-3);
        assert!(nav2.walkable(&g2, crea_ref, [0., 60., 0.], [0., 120., 0.]));
        assert!(!nav2.walkable(&g2, crea_ref, [0., 60., 0.], [0., 260., 0.]));
    }
}
