//! §4 controls for #151A: `Game::aquatic_actor` distinguishes strictly aquatic
//! creatures (`swims && !flies && !walks`) from amphibious walking creatures
//! (`swims && walks && !flies`) for headless TES4 gravity eligibility.
use crate::actor_values::acbs;
use crate::ai::headless::{Navigation, Surface};
use crate::data::GameData;
use crate::game::{Game, GameConfig};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use fnv_world::pathgrid::PathGrid;
use std::path::Path;
use std::sync::{Arc, Mutex};

struct FixedSurfaceNav(Mutex<Surface>);

impl Navigation for FixedSurfaceNav {
    fn grid(&self, _cell: FormId) -> Option<&PathGrid> {
        None
    }
    fn speed(&self, _game: &Game<'_>, _actor: FormId) -> f32 {
        96.0
    }
    fn walkable(&self, _game: &Game<'_>, _actor: FormId, _from: [f32; 3], _to: [f32; 3]) -> bool {
        false
    }
    fn contact(&self, _game: &Game<'_>, _actor: FormId, _target: FormId) -> bool {
        false
    }
    fn surface_below(&self, _game: &Game<'_>, _actor: FormId, _cell: FormId, _feet: [f32; 3]) -> Surface {
        *self.0.lock().unwrap()
    }
}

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

fn group(k: &[u8; 4], kind: u32, v: &[u8]) -> Vec<u8> {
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
        &[1f32.to_le_bytes(), 8u32.to_le_bytes(), 0x9000u32.to_le_bytes()].concat(),
    );
    for m in masters {
        body.extend(sub(b"MAST", format!("{m}\0").as_bytes()));
        body.extend(sub(b"DATA", &[0; 8]));
    }
    rec(b"TES4", 0, u32::from(masters.is_empty()), &body)
}

fn ref_pos(pos: [f32; 3]) -> Vec<u8> {
    let mut v = [0u8; 24];
    v[0..4].copy_from_slice(&pos[0].to_le_bytes());
    v[4..8].copy_from_slice(&pos[1].to_le_bytes());
    v[8..12].copy_from_slice(&pos[2].to_le_bytes());
    sub(b"DATA", &v)
}

fn crea_record(id: u32, edid: &str, full: &str, acbs_flags: u32, hp: u16) -> Vec<u8> {
    let mut acbs_bytes = [0u8; 16];
    acbs_bytes[0..4].copy_from_slice(&acbs_flags.to_le_bytes());
    let mut data = [0u8; 20];
    data[6..8].copy_from_slice(&hp.to_le_bytes());
    data[16] = 15; // speed
    rec(
        b"CREA",
        id,
        0,
        &[
            sub(b"EDID", format!("{edid}\0").as_bytes()),
            sub(b"FULL", format!("{full}\0").as_bytes()),
            sub(b"ACBS", &acbs_bytes),
            sub(b"DATA", &data),
        ]
        .concat(),
    )
}

struct Fixture {
    forms: fnv_sim::FormStore,
    refs: fnv_sim::RefTable,
    data: GameData,
    cell: FormId,
    amphib_ref: FormId,
    fish_ref: FormId,
    flyer_ref: FormId,
}

struct TmpDir(std::path::PathBuf);
impl TmpDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("nvf-151a-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn actor_z(g: &Game<'_>, id: FormId) -> f32 {
    g.world
        .peek(id)
        .map(|s| s.pos[2])
        .or_else(|| g.world.placed.get(id).map(|p| p.pos[2]))
        .unwrap()
}

fn build_fixture(
    base: u32,
    edid: &str,
    full: &str,
    cell_name: &str,
    amphib_flags: u32,
    override_flags: Option<u32>,
    start_z: f32,
    hp: u16,
    surface: Surface,
) -> (TmpDir, Vec<Plugin>, Fixture) {
    let tmp = TmpDir::new(&format!("{base:x}"));
    let schema = Schema::load_dir(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap();
    let cell = FormId(base + 1);
    let amphib_base = FormId(base + 2);
    let amphib_ref = FormId(base + 3);
    let fish_base = FormId(base + 4);
    let fish_ref = FormId(base + 5);
    let flyer_base = FormId(base + 6);
    let flyer_ref = FormId(base + 7);

    let mut esp = tes4_hdr(&[]);
    esp.extend(group(
        b"CREA",
        0,
        &[
            crea_record(amphib_base.0, edid, full, amphib_flags, hp),
            crea_record(fish_base.0, "StrictFish", "Fish", 1 << acbs::SWIMS, hp),
            crea_record(
                flyer_base.0,
                "FlyCrea",
                "Flyer",
                (1 << acbs::SWIMS) | (1 << acbs::WALKS) | (1 << acbs::FLIES),
                hp,
            ),
        ]
        .concat(),
    ));
    let children = [
        rec(b"ACRE", amphib_ref.0, 0x400, &[sub(b"NAME", &amphib_base.0.to_le_bytes()), ref_pos([0., 0., start_z])].concat()),
        rec(b"ACRE", fish_ref.0, 0x400, &[sub(b"NAME", &fish_base.0.to_le_bytes()), ref_pos([100., 0., start_z])].concat()),
        rec(b"ACRE", flyer_ref.0, 0x400, &[sub(b"NAME", &flyer_base.0.to_le_bytes()), ref_pos([200., 0., start_z])].concat()),
    ]
    .concat();
    esp.extend(group(
        b"CELL",
        0,
        &[
            rec(b"CELL", cell.0, 0, &[sub(b"EDID", format!("{cell_name}\0").as_bytes()), sub(b"DATA", &[1u8])].concat()),
            group(&cell.0.to_le_bytes(), 6, &group(&cell.0.to_le_bytes(), 9, &children)),
        ]
        .concat(),
    ));
    let p0 = tmp.path().join("base.esp");
    std::fs::write(&p0, &esp).unwrap();
    let mut plugins = vec![Plugin::open(&p0).unwrap()];

    if let Some(ov_flags) = override_flags {
        let mut ov = tes4_hdr(&["base.esp"]);
        ov.extend(group(
            b"CREA",
            0,
            &crea_record(amphib_base.0, edid, full, ov_flags, hp),
        ));
        let p1 = tmp.path().join("override.esp");
        std::fs::write(&p1, &ov).unwrap();
        plugins.push(Plugin::open(&p1).unwrap());
    }

    let lo = LoadOrder::new(&plugins).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    data.headless_navigation = Some(Arc::new(FixedSurfaceNav(Mutex::new(surface))));
    let fix = Fixture {
        forms,
        refs,
        data,
        cell,
        amphib_ref,
        fish_ref,
        flyer_ref,
    };
    (tmp, plugins, fix)
}

fn test_cfg() -> GameConfig {
    GameConfig {
        headless_packages: true,
        package_interval: Some(0.1),
        frame_seconds: 1.0 / 60.0,
        ..GameConfig::default()
    }
}

#[test]
fn aquatic_151a_controls_1_to_7() {
    let amphib = (1 << acbs::SWIMS) | (1 << acbs::WALKS);

    // Controls 1, 2, 3: amphibious CREA (38.69u above LAND, matching ND03BearMarker) settles
    // with 0.0 fall damage across renamed/translated and remapped FormIDs; strictly aquatic
    // (swims && !walks) and flying (flies) remain airborne.
    for (base, edid, full, cell_name) in [
        (0x0000_8100u32, "AmphibAlpha", "River Bear", "GroveA"),
        (0x0001_4200u32, "OursBeta", "Ours", "BosquetB"),
    ] {
        let (_tmp, _plugins, fix) = build_fixture(
            base,
            edid,
            full,
            cell_name,
            amphib,
            None,
            38.69,
            100,
            Surface::Solid { z: 0.0 },
        );
        let mut g = Game::new(
            &fix.data,
            World::new(&fix.forms, &fix.refs, SimConfig::default()),
            test_cfg(),
        );
        g.set_loaded([fix.cell].into_iter().collect());
        assert!(!g.aquatic_actor(fix.amphib_ref), "swims+walks must NOT be aquatic_actor");
        assert!(g.aquatic_actor(fix.fish_ref), "swims without walks/flies MUST remain aquatic_actor");
        assert!(!g.aquatic_actor(fix.flyer_ref), "flies must NOT be aquatic_actor");
        for _ in 0..120 {
            g.tick();
        }
        assert_eq!(actor_z(&g, fix.amphib_ref), 0.0, "amphibious CREA must settle onto LAND");
        assert!(!g.is_dead(fix.amphib_ref), "38.69u drop must deal 0.0 damage");
        assert_eq!(actor_z(&g, fix.fish_ref), 38.69, "strictly aquatic CREA must NOT fall");
        assert_eq!(actor_z(&g, fix.flyer_ref), 38.69, "flying CREA must NOT fall");

        // Control 7: cold SaveLoad after settling keeps grounded Z=0.0 with zero re-fall.
        let snap = g.snapshot();
        let mut g2 = Game::restore(
            &fix.data,
            World::restore(&fix.forms, &fix.refs, &snap.sim).unwrap(),
            test_cfg(),
            &snap,
        )
        .unwrap();
        g2.set_loaded([fix.cell].into_iter().collect());
        for _ in 0..30 {
            g2.tick();
        }
        assert_eq!(actor_z(&g2, fix.amphib_ref), 0.0);
        assert!(!g2.is_dead(fix.amphib_ref));
    }

    // Control 4: winning override clearing ACBS.Walks stops amphibious CREA from falling.
    {
        let (_tmp, _plugins, fix) = build_fixture(
            0x0000_A100,
            "OvClear",
            "ClearWalks",
            "OvCell1",
            amphib,
            Some(1 << acbs::SWIMS),
            38.69,
            100,
            Surface::Solid { z: 0.0 },
        );
        let mut g = Game::new(
            &fix.data,
            World::new(&fix.forms, &fix.refs, SimConfig::default()),
            test_cfg(),
        );
        g.set_loaded([fix.cell].into_iter().collect());
        assert!(g.aquatic_actor(fix.amphib_ref));
        for _ in 0..120 {
            g.tick();
        }
        assert_eq!(actor_z(&g, fix.amphib_ref), 38.69);
    }

    // Control 4: winning override setting ACBS.Walks enables dry-land settling.
    {
        let (_tmp, _plugins, fix) = build_fixture(
            0x0000_B100,
            "OvSet",
            "SetWalks",
            "OvCell2",
            1 << acbs::SWIMS,
            Some(amphib),
            38.69,
            100,
            Surface::Solid { z: 0.0 },
        );
        let mut g = Game::new(
            &fix.data,
            World::new(&fix.forms, &fix.refs, SimConfig::default()),
            test_cfg(),
        );
        g.set_loaded([fix.cell].into_iter().collect());
        assert!(!g.aquatic_actor(fix.amphib_ref));
        for _ in 0..120 {
            g.tick();
        }
        assert_eq!(actor_z(&g, fix.amphib_ref), 0.0);
    }

    // Control 6: amphibious CREA dropped onto Surface::Water takes 0.0 fall damage;
    // high drop onto Surface::Solid still applies lethal #135 damage.
    {
        let (_tmp, _plugins, fix) = build_fixture(
            0x0000_C100,
            "WaterDrop",
            "Swimmer",
            "WaterCell",
            amphib,
            None,
            1500.0,
            3,
            Surface::Water { z: 0.0 },
        );
        let mut g = Game::new(
            &fix.data,
            World::new(&fix.forms, &fix.refs, SimConfig::default()),
            test_cfg(),
        );
        g.set_loaded([fix.cell].into_iter().collect());
        for _ in 0..240 {
            g.tick();
        }
        assert_eq!(actor_z(&g, fix.amphib_ref), 0.0);
        assert!(!g.is_dead(fix.amphib_ref), "water landing must deal 0.0 damage");
    }
    {
        let (_tmp, _plugins, fix) = build_fixture(
            0x0000_D100,
            "SolidDrop",
            "Faller",
            "CliffCell",
            amphib,
            None,
            1500.0,
            3,
            Surface::Solid { z: 0.0 },
        );
        let mut g = Game::new(
            &fix.data,
            World::new(&fix.forms, &fix.refs, SimConfig::default()),
            test_cfg(),
        );
        g.set_loaded([fix.cell].into_iter().collect());
        for _ in 0..240 {
            g.tick();
        }
        assert_eq!(actor_z(&g, fix.amphib_ref), 0.0);
        assert!(g.is_dead(fix.amphib_ref), "high drop onto solid must apply lethal #135 damage");
    }
}
