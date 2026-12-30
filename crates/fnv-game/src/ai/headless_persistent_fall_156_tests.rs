//! §4 controls for #156: persistent exterior actors stored in `ws.persistent_cell`
//! must be resolved via `loaded_pose` (`exterior_cell_at`) in `fall.rs` and
//! `ground_pickup.rs` instead of raw `cell_of(id)`.
use super::{DropGeometry, DropPose, DropRefusal, Navigation, Surface};
use crate::actor_values::{acbs, HEALTH};
use crate::data::GameData;
use crate::functions::actor;
use crate::game::{Game, GameConfig};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use fnv_world::pathgrid::PathGrid;
use std::path::Path;
use std::sync::{Arc, Mutex};

struct StubDropGeo;
impl DropGeometry for StubDropGeo {
    fn settle(&self, _game: &Game<'_>, _id: FormId) -> Result<DropPose, DropRefusal> {
        Err(DropRefusal::Unsupported)
    }
    fn hand_contact(&self, _game: &Game<'_>, _actor: FormId, _id: FormId) -> Option<bool> {
        Some(true)
    }
    fn invalidate(&self) {}
}

struct StubNav {
    surface: Mutex<Surface>,
    drop_geo: Option<StubDropGeo>,
}

impl Navigation for StubNav {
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
    fn surface_below(
        &self,
        _game: &Game<'_>,
        _actor: FormId,
        _cell: FormId,
        _feet: [f32; 3],
    ) -> Surface {
        *self.surface.lock().unwrap()
    }
    fn drop_geometry(&self) -> Option<&dyn DropGeometry> {
        self.drop_geo.as_ref().map(|d| d as &dyn DropGeometry)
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

fn tes4_hdr(masters: &[&str]) -> Vec<u8> {
    let mut body = sub(
        b"HEDR",
        &[1f32.to_le_bytes(), 16u32.to_le_bytes(), 0x9000u32.to_le_bytes()].concat(),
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

fn actor_z(g: &Game<'_>, id: FormId) -> f32 {
    g.world
        .peek(id)
        .map(|s| s.pos[2])
        .or_else(|| g.world.placed.get(id).map(|p| p.pos[2]))
        .unwrap()
}

struct ExtFixture {
    _plugins: Vec<Plugin>,
    forms: FormStore,
    refs: RefTable,
    data: GameData,
    nav: Arc<StubNav>,
    pcell: FormId,
    ext_cell: FormId,
    other_cell: FormId,
    bear_ref: FormId,
    npc_ref: FormId,
    enemy_ref: FormId,
    weap_base: FormId,
}

fn build_ext_fixture(
    base: u32,
    bear_start_z: f32,
    gmst_override: Option<(&str, f32)>,
    with_drop_geo: bool,
) -> ExtFixture {
    let wrld = base + 1;
    let pcell = base + 2;
    let ext_cell = base + 3;
    let other_cell = base + 4;
    let bear_base = base + 0x10;
    let npc_base = base + 0x11;
    let enemy_base = base + 0x12;
    let weap_base = base + 0x13;
    let bear_ref = base + 0x20;
    let npc_ref = base + 0x21;
    let enemy_ref = base + 0x22;
    let player_ref = base + 0x23;

    let mut esp = tes4_hdr(&[]);
    // Player + unarmed NPC + enemy NPC
    let npc_acbs = [0u8; 16];
    let mut npc_data = [20u8; 33];
    npc_data[21..23].copy_from_slice(&100u16.to_le_bytes());
    esp.extend(group(
        b"NPC_",
        0,
        &[
            rec(b"NPC_", FormId::PLAYER_BASE.0, 0, &[sub(b"EDID", b"Player\0"), sub(b"ACBS", &npc_acbs)].concat()),
            rec(b"NPC_", npc_base, 0, &[sub(b"EDID", b"PersNpc\0"), sub(b"ACBS", &npc_acbs), sub(b"DATA", &npc_data)].concat()),
            rec(b"NPC_", enemy_base, 0, &[sub(b"EDID", b"EnemyNpc\0"), sub(b"ACBS", &npc_acbs), sub(b"DATA", &npc_data)].concat()),
        ]
        .concat(),
    ));
    // Amphibious walking creature (`SWIMS | WALKS`, matching Oblivion walking bears).
    let mut crea_acbs = [0u8; 16];
    crea_acbs[0..4].copy_from_slice(&((1u32 << acbs::SWIMS) | (1u32 << acbs::WALKS)).to_le_bytes());
    let mut crea_data = [0u8; 20];
    crea_data[6..8].copy_from_slice(&100u16.to_le_bytes());
    crea_data[16] = 15;
    esp.extend(group(
        b"CREA",
        0,
        &rec(
            b"CREA",
            bear_base,
            0,
            &[sub(b"EDID", b"PersBear\0"), sub(b"ACBS", &crea_acbs), sub(b"DATA", &crea_data)].concat(),
        ),
    ));
    // Drawable melee weapon (`WEAP`: type u32=0 blade1h, speed f32=1.0, reach f32=1.0, flags u32=0, value u32=10, health u32=100, weight f32=5.0, damage u16=10).
    let mut weap_data = [0u8; 30];
    weap_data[4..8].copy_from_slice(&1.0f32.to_le_bytes());
    weap_data[8..12].copy_from_slice(&1.0f32.to_le_bytes());
    weap_data[16..20].copy_from_slice(&10u32.to_le_bytes());
    weap_data[20..24].copy_from_slice(&100u32.to_le_bytes());
    weap_data[24..28].copy_from_slice(&5.0f32.to_le_bytes());
    weap_data[28..30].copy_from_slice(&10u16.to_le_bytes());
    esp.extend(group(
        b"WEAP",
        0,
        &rec(
            b"WEAP",
            weap_base,
            0,
            &[
                sub(b"EDID", b"PersBlade\0"),
                sub(b"FULL", b"Test Blade\0"),
                sub(b"MODL", b"weapons\\iron\\longsword.nif\0"),
                sub(b"DATA", &weap_data),
            ]
            .concat(),
        ),
    ));

    // Persistent world cell holds persistent exterior actors at grid (0, 0) coordinates [100, 100, z].
    let xclc_00 = [0i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
    let xclc_10 = [1i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
    let pers_refs = [
        rec(b"ACRE", bear_ref, 0x400, &[sub(b"NAME", &bear_base.to_le_bytes()), ref_pos([100.0, 100.0, bear_start_z])].concat()),
        rec(b"ACHR", npc_ref, 0x400, &[sub(b"NAME", &npc_base.to_le_bytes()), ref_pos([100.0, 100.0, 0.0])].concat()),
        rec(b"ACHR", enemy_ref, 0x400, &[sub(b"NAME", &enemy_base.to_le_bytes()), ref_pos([200.0, 100.0, 0.0])].concat()),
        rec(b"ACHR", player_ref, 0x400, &[sub(b"NAME", &FormId::PLAYER_BASE.0.to_le_bytes()), ref_pos([100.0, 100.0, 0.0])].concat()),
    ]
    .concat();
    let wrld_children = [
        rec(b"CELL", pcell, 0x400, &[sub(b"EDID", b"PersistCell\0"), sub(b"XCLC", &xclc_00)].concat()),
        group(&pcell.to_le_bytes(), 6, &group(&pcell.to_le_bytes(), 8, &pers_refs)),
        group(
            &[0u8; 4],
            4,
            &group(
                &[0u8; 4],
                5,
                &[
                    rec(b"CELL", ext_cell, 0, &[sub(b"EDID", b"Ext00\0"), sub(b"XCLC", &xclc_00)].concat()),
                    rec(b"CELL", other_cell, 0, &[sub(b"EDID", b"Ext10\0"), sub(b"XCLC", &xclc_10)].concat()),
                ]
                .concat(),
            ),
        ),
    ]
    .concat();
    esp.extend(group(
        b"WRLD",
        0,
        &[rec(b"WRLD", wrld, 0, &sub(b"EDID", b"TestWorld\0")), group(&wrld.to_le_bytes(), 1, &wrld_children)].concat(),
    ));

    let mut plugins = vec![Plugin::parse(&esp, "Pers156.esm".into()).unwrap()];
    if let Some((name, val)) = gmst_override {
        let mut ov = tes4_hdr(&["Pers156.esm"]);
        ov.extend(group(
            b"GMST",
            0,
            &rec(
                b"GMST",
                0x0100_0500,
                0,
                &[sub(b"EDID", format!("{name}\0").as_bytes()), sub(b"DATA", &val.to_le_bytes())].concat(),
            ),
        ));
        plugins.push(Plugin::parse(&ov, "Pers156Ov.esp".into()).unwrap());
    }
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion")).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    let nav = Arc::new(StubNav {
        surface: Mutex::new(Surface::Solid { z: 7480.86 }),
        drop_geo: with_drop_geo.then_some(StubDropGeo),
    });
    data.headless_navigation = Some(nav.clone());
    ExtFixture {
        _plugins: plugins,
        forms,
        refs,
        data,
        nav,
        pcell: FormId(pcell),
        ext_cell: FormId(ext_cell),
        other_cell: FormId(other_cell),
        bear_ref: FormId(bear_ref),
        npc_ref: FormId(npc_ref),
        enemy_ref: FormId(enemy_ref),
        weap_base: FormId(weap_base),
    }
}

fn new_ext_game<'a>(fx: &'a ExtFixture) -> Game<'a> {
    let cfg = GameConfig {
        headless_packages: true,
        frame_seconds: 1.0 / 60.0,
        ..GameConfig::default()
    };
    let mut g = Game::new(&fx.data, World::new(&fx.forms, &fx.refs, SimConfig::default()), cfg);
    // Force runtime RefState.cell to ws.persistent_cell (unremapped persistent exterior state)
    // so both fall.rs:96 and ground_pickup.rs:57 are exercised directly.
    let bear_z = actor_z(&g, fx.bear_ref);
    g.set_actor_place(fx.bear_ref, Some(fx.pcell), [100.0, 100.0, bear_z], 0.0)
        .unwrap();
    g.set_actor_place(fx.npc_ref, Some(fx.pcell), [100.0, 100.0, 0.0], 0.0)
        .unwrap();
    g.set_actor_place(fx.enemy_ref, Some(fx.pcell), [200.0, 100.0, 0.0], 0.0)
        .unwrap();
    g
}

#[test]
fn persistent_exterior_fall_156_lands_and_respects_controls() {
    // Control 1: persistent exterior amphibious bear (raw cell == ws.persistent_cell)
    // drops 38.69u onto exterior LAND (7480.86) when ext_cell is loaded.
    let fx = build_ext_fixture(0x0000_2000, 7519.55, None, false);
    assert_eq!(fx.refs.get(fx.bear_ref).unwrap().cell, Some(fx.ext_cell));
    let mut g = new_ext_game(&fx);
    assert_eq!(g.cell_of(fx.bear_ref), Some(fx.pcell));
    g.set_loaded([fx.ext_cell].into_iter().collect());
    assert!(!g.loaded_cells.contains(&fx.pcell));
    for _ in 0..90 {
        g.tick();
    }
    assert!(
        (actor_z(&g, fx.bear_ref) - 7480.86).abs() < 1e-3,
        "persistent exterior actor must land on 7480.86; got {}",
        actor_z(&g, fx.bear_ref)
    );
    assert_eq!(actor::damage(&g, fx.bear_ref, HEALTH), 0.0);

    // Control 2 (negative): unloaded exterior cell must leave persistent actor untouched.
    let mut g_unloaded = new_ext_game(&fx);
    g_unloaded.set_loaded([fx.other_cell].into_iter().collect());
    for _ in 0..90 {
        g_unloaded.tick();
    }
    assert!((actor_z(&g_unloaded, fx.bear_ref) - 7519.55).abs() < 1e-3);

    // Control 3 (negative): Surface::Uncovered fails closed.
    *fx.nav.surface.lock().unwrap() = Surface::Uncovered;
    let mut g_uncov = new_ext_game(&fx);
    g_uncov.set_loaded([fx.ext_cell].into_iter().collect());
    for _ in 0..90 {
        g_uncov.tick();
    }
    assert!((actor_z(&g_uncov, fx.bear_ref) - 7519.55).abs() < 1e-3);

    // Control 4: cold SaveLoad mid-fall resumes and lands once cleanly.
    *fx.nav.surface.lock().unwrap() = Surface::Solid { z: 7480.86 };
    let mut g_mid = new_ext_game(&fx);
    g_mid.set_loaded([fx.ext_cell].into_iter().collect());
    for _ in 0..6 {
        g_mid.tick();
    }
    let mid_z = actor_z(&g_mid, fx.bear_ref);
    assert!(mid_z < 7519.55 && mid_z > 7480.86, "expected mid-fall z, got {mid_z}");
    let snap = g_mid.snapshot();
    let mut g_restored = Game::restore(
        &fx.data,
        World::restore(&fx.forms, &fx.refs, &snap.sim).unwrap(),
        GameConfig {
            headless_packages: true,
            frame_seconds: 1.0 / 60.0,
            ..GameConfig::default()
        },
        &snap,
    )
    .unwrap();
    g_restored.set_loaded([fx.ext_cell].into_iter().collect());
    for _ in 0..90 {
        g_restored.tick();
    }
    assert!((actor_z(&g_restored, fx.bear_ref) - 7480.86).abs() < 1e-3);

    // Control 5: GMST override applies to persistent exterior high drops.
    let fx_kill = build_ext_fixture(0x0000_3000, 7980.86, Some(("fJumpFallTimeMult", 1000.0)), false);
    let mut g_kill = new_ext_game(&fx_kill);
    g_kill.set_loaded([fx_kill.ext_cell].into_iter().collect());
    for _ in 0..180 {
        g_kill.tick();
    }
    assert!(g_kill.is_dead(fx_kill.bear_ref), "overridden GMST must kill persistent exterior actor");
}

fn drop_weapon_in(g: &mut Game<'_>, weap: FormId, cell: FormId, pos: [f32; 3]) -> FormId {
    g.world.add_item(FormId::PLAYER_REF, weap, 1).unwrap();
    g.set_actor_place(FormId::PLAYER_REF, Some(cell), pos, 0.0)
        .unwrap();
    g.world
        .player_drop_item_at(weap, 1, fnv_sim::Pick::ANY)
        .unwrap()[0]
}

#[test]
fn persistent_exterior_ground_pickup_156() {
    let fx = build_ext_fixture(0x0000_4000, 0.0, None, true);
    assert_eq!(fx.refs.get(fx.npc_ref).unwrap().cell, Some(fx.ext_cell));
    *fx.nav.surface.lock().unwrap() = Surface::Solid { z: 0.0 };

    // Positive: unarmed persistent exterior NPC picks up melee weapon dropped in ext_cell.
    let mut g = new_ext_game(&fx);
    assert_eq!(g.cell_of(fx.npc_ref), Some(fx.pcell));
    g.set_loaded([fx.ext_cell].into_iter().collect());
    assert!(g.start_combat(fx.npc_ref, fx.enemy_ref));
    let _drop = drop_weapon_in(&mut g, fx.weap_base, fx.ext_cell, [100.0, 100.0, 0.0]);
    for _ in 0..4 {
        g.tick();
    }
    assert!(
        g.world.item_count(fx.npc_ref, fx.weap_base).unwrap_or(0) > 0,
        "persistent exterior NPC must pick up dropped melee weapon in loaded ext_cell"
    );

    // Negative: unloaded ext_cell blocks pickup.
    let mut g_unloaded = new_ext_game(&fx);
    g_unloaded.set_loaded([fx.other_cell].into_iter().collect());
    assert!(g_unloaded.start_combat(fx.npc_ref, fx.enemy_ref));
    let _drop2 = drop_weapon_in(&mut g_unloaded, fx.weap_base, fx.ext_cell, [100.0, 100.0, 0.0]);
    for _ in 0..4 {
        g_unloaded.tick();
    }
    assert_eq!(g_unloaded.world.item_count(fx.npc_ref, fx.weap_base).unwrap_or(0), 0);

    // Negative: weapon dropped in a different exterior cell is ignored.
    let mut g_other = new_ext_game(&fx);
    g_other.set_loaded([fx.ext_cell, fx.other_cell].into_iter().collect());
    assert!(g_other.start_combat(fx.npc_ref, fx.enemy_ref));
    let _drop3 = drop_weapon_in(&mut g_other, fx.weap_base, fx.other_cell, [4200.0, 100.0, 0.0]);
    for _ in 0..4 {
        g_other.tick();
    }
    assert_eq!(g_other.world.item_count(fx.npc_ref, fx.weap_base).unwrap_or(0), 0);
}
