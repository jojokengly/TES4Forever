use super::*;
use crate::game::GameConfig;
use crate::trace::EventKind;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_oblivion::script_state::CompanionArrival;
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use fnv_world::pathgrid::PathGridPoint;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

struct FollowNav {
    grids: BTreeMap<FormId, PathGrid>,
    allow_walk: bool,
    allow_contact: bool,
    speed: f32,
}

impl Navigation for FollowNav {
    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        self.grids.get(&cell)
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        self.speed
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, _: Pos, _: Pos) -> bool {
        self.allow_walk
    }
    fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
        self.allow_contact
    }
    fn landing_clear(&self, _: &Game<'_>, _: FormId, _: FormId, _: Pos) -> bool {
        self.allow_walk
    }
    fn detached_door_contact(&self, _: &Game<'_>, _: FormId, _: FormId, _: Pos, _: FormId) -> bool {
        self.allow_contact
    }
}

fn line_grid(cell: u32, pts: Vec<Pos>) -> PathGrid {
    let mut adjacency = vec![Vec::new(); pts.len()];
    for i in 0..pts.len().saturating_sub(1) {
        adjacency[i].push((i + 1) as u16);
        adjacency[i + 1].push(i as u16);
    }
    PathGrid {
        form_id: cell + 100,
        cell,
        points: pts
            .into_iter()
            .map(|pos| PathGridPoint {
                pos,
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            })
            .collect(),
        adjacency,
        inter_cell: vec![],
        ref_links: vec![],
    }
}

fn sub(k: &[u8; 4], v: &[u8]) -> Vec<u8> {
    [k.as_slice(), &(v.len() as u16).to_le_bytes(), v].concat()
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

fn rec(k: &[u8; 4], id: u32, flags: u32, v: &[u8], tes4: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(k);
    out.extend_from_slice(&(v.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    if !tes4 {
        out.extend_from_slice(&[0; 4]);
    }
    out.extend_from_slice(v);
    out
}

fn grp(k: &[u8; 4], kind: u32, v: &[u8], tes4: bool) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::new();
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((v.len() + hdr) as u32).to_le_bytes());
    out.extend_from_slice(k);
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    if !tes4 {
        out.extend_from_slice(&[0; 4]);
    }
    out.extend_from_slice(v);
    out
}

fn cell_children(cell_id: u32, persistent: &[u8], tes4: bool) -> Vec<u8> {
    grp(
        &cell_id.to_le_bytes(),
        6,
        &grp(&cell_id.to_le_bytes(), 8, persistent, tes4),
        tes4,
    )
}

fn pos_bytes(p: Pos) -> Vec<u8> {
    let mut out = Vec::with_capacity(24);
    for v in p {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[0u8; 12]);
    out
}

fn xtel(to_door: u32, p: Pos) -> Vec<u8> {
    let mut out = Vec::with_capacity(32);
    out.extend_from_slice(&to_door.to_le_bytes());
    for v in p {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[0u8; 16]);
    out
}

fn xloc(level: u8) -> Vec<u8> {
    let mut out = vec![level, 0, 0, 0];
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

fn pack_rec(id: u32, edid: &str, ty: u8, target: Option<(u32, u32, i32)>, tes4: bool) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    let mut pkdt = Vec::with_capacity(8);
    pkdt.extend_from_slice(&0u32.to_le_bytes());
    pkdt.push(ty);
    pkdt.extend_from_slice(&[0u8; 3]);
    body.extend_from_slice(&sub(b"PKDT", &pkdt));
    body.extend_from_slice(&sub(b"PSDT", &[-1i8 as u8, -1i8 as u8, 0, 0, 0, 0, 0, 0]));
    if let Some((tt, form, dist)) = target {
        let mut ptdt = Vec::with_capacity(12);
        ptdt.extend_from_slice(&tt.to_le_bytes());
        ptdt.extend_from_slice(&form.to_le_bytes());
        ptdt.extend_from_slice(&dist.to_le_bytes());
        body.extend_from_slice(&sub(b"PTDT", &ptdt));
    }
    rec(b"PACK", id, 0, &body, tes4)
}

fn plugin_bytes(groups: Vec<Vec<u8>>, masters: &[&str], tes4: bool) -> Vec<u8> {
    let mut payload = Vec::new();
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&0i32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    payload.extend_from_slice(&sub(b"HEDR", &hedr));
    for m in masters {
        payload.extend_from_slice(&sub(b"MAST", &cstr(m)));
        payload.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&(if masters.is_empty() { 1u32 } else { 0u32 }).to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&payload);
    for g in groups {
        out.extend_from_slice(&g);
    }
    out
}

#[derive(Clone, Copy)]
struct FixtureCfg {
    tes4: bool,
    shift: u32,
    rename: bool,
    pkg_ty: u8,
    target: Option<(u32, u32, i32)>,
    override_dist: Option<i32>,
    reciprocal: bool,
    locked: bool,
}

impl Default for FixtureCfg {
    fn default() -> Self {
        Self {
            tes4: true,
            shift: 0,
            rename: false,
            pkg_ty: 1,
            target: Some((0, 0x14, 0)),
            override_dist: None,
            reciprocal: true,
            locked: false,
        }
    }
}

struct FixtureIds {
    cell_a: FormId,
    cell_b: FormId,
    door_a: FormId,
    door_b: FormId,
    npc_ref: FormId,
    npc_base: FormId,
    pack: FormId,
}

fn load_fixture(cfg: FixtureCfg) -> (crate::data::GameData, FormStore, RefTable, FixtureIds) {
    let s = cfg.shift;
    let ids = FixtureIds {
        cell_a: FormId(0x0001_5001 + s),
        cell_b: FormId(0x0001_5002 + s),
        door_a: FormId(0x0001_6001 + s),
        door_b: FormId(0x0001_6002 + s),
        npc_ref: FormId(0x0001_4001 + s),
        npc_base: FormId(0x0001_3001 + s),
        pack: FormId(0x0001_2001 + s),
    };
    let door_base = 0x0001_1001 + s;
    let (pack_name, npc_name, cell_a_name, cell_b_name, door_name) = if cfg.rename {
        ("BegleiterFolgen", "Wanderer_DE", "HalleAlpha", "HalleBeta", "Tuer")
    } else {
        ("SynthFollow", "SynthCompanion", "HallA", "HallB", "PortalDoor")
    };
    let mut door_a_body = [
        sub(b"NAME", &door_base.to_le_bytes()),
        sub(b"DATA", &pos_bytes([100., 0., 0.])),
        sub(b"XTEL", &xtel(ids.door_b.0, [0., 0., 0.])),
    ]
    .concat();
    if cfg.locked {
        door_a_body.extend_from_slice(&sub(b"XLOC", &xloc(50)));
    }
    let mut door_b_body = [
        sub(b"NAME", &door_base.to_le_bytes()),
        sub(b"DATA", &pos_bytes([0., 0., 0.])),
    ]
    .concat();
    if cfg.reciprocal {
        door_b_body.extend_from_slice(&sub(b"XTEL", &xtel(ids.door_a.0, [100., 0., 0.])));
    }
    let master = plugin_bytes(
        vec![
            grp(b"DOOR", 0, &rec(b"DOOR", door_base, 0, &[sub(b"EDID", &cstr(door_name)), sub(b"FULL", &cstr(door_name))].concat(), cfg.tes4), cfg.tes4),
            grp(b"PACK", 0, &pack_rec(ids.pack.0, pack_name, cfg.pkg_ty, cfg.target, cfg.tes4), cfg.tes4),
            grp(
                b"NPC_",
                0,
                &[
                    rec(b"NPC_", 0x07, 0, &sub(b"EDID", &cstr("Player")), cfg.tes4),
                    rec(
                        b"NPC_",
                        ids.npc_base.0,
                        0,
                        &[
                            sub(b"EDID", &cstr(npc_name)),
                            sub(b"FULL", &cstr(npc_name)),
                            sub(b"PKID", &ids.pack.0.to_le_bytes()),
                        ]
                        .concat(),
                        cfg.tes4,
                    ),
                ]
                .concat(),
                cfg.tes4,
            ),
            grp(
                b"CELL",
                0,
                &[
                    rec(b"CELL", ids.cell_a.0, 0, &[sub(b"EDID", &cstr(cell_a_name)), sub(b"DATA", &[1])].concat(), cfg.tes4),
                    cell_children(
                        ids.cell_a.0,
                        &[
                            rec(b"ACHR", 0x14, 0, &[sub(b"NAME", &7u32.to_le_bytes()), sub(b"DATA", &pos_bytes([600., 0., 0.]))].concat(), cfg.tes4),
                            rec(b"ACHR", ids.npc_ref.0, 0, &[sub(b"NAME", &ids.npc_base.0.to_le_bytes()), sub(b"DATA", &pos_bytes([0., 0., 0.]))].concat(), cfg.tes4),
                            rec(b"REFR", ids.door_a.0, 0, &door_a_body, cfg.tes4),
                        ]
                        .concat(),
                        cfg.tes4,
                    ),
                    rec(b"CELL", ids.cell_b.0, 0, &[sub(b"EDID", &cstr(cell_b_name)), sub(b"DATA", &[1])].concat(), cfg.tes4),
                    cell_children(ids.cell_b.0, &rec(b"REFR", ids.door_b.0, 0, &door_b_body, cfg.tes4), cfg.tes4),
                ]
                .concat(),
                cfg.tes4,
            ),
        ],
        &[],
        cfg.tes4,
    );
    let mut plugins = vec![Plugin::parse(&master, "SynthBase.esm".into()).expect("parse base")];
    if let Some(ov_dist) = cfg.override_dist {
        let ov_target = cfg.target.map(|(tt, f, _)| (tt, f, ov_dist));
        let patch = plugin_bytes(
            vec![grp(b"PACK", 0, &pack_rec(ids.pack.0, pack_name, cfg.pkg_ty, ov_target, cfg.tes4), cfg.tes4)],
            &["SynthBase.esm"],
            cfg.tes4,
        );
        plugins.push(Plugin::parse(&patch, "SynthPatch.esp".into()).expect("parse patch"));
    }
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if cfg.tes4 { fnv_esm::HeaderFormat::Tes4 } else { fnv_esm::HeaderFormat::Fallout },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = fnv_script::FunctionTable::builtin().expect("table");
    let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = crate::data::GameData::build(&lo, &schema, table, &functions, &refs);
    (data, forms, refs, ids)
}

fn game_cfg() -> GameConfig {
    GameConfig {
        headless_packages: true,
        package_interval: Some(1.0),
        frame_seconds: 0.1,
        ..GameConfig::default()
    }
}

fn nav_for(ids: &FixtureIds) -> FollowNav {
    let mut grids = BTreeMap::new();
    grids.insert(
        ids.cell_a,
        line_grid(ids.cell_a.0, vec![[0., 0., 0.], [100., 0., 0.], [200., 0., 0.], [344., 0., 0.], [600., 0., 0.]]),
    );
    grids.insert(ids.cell_b, line_grid(ids.cell_b.0, vec![[0., 0., 0.], [128., 0., 0.]]));
    FollowNav {
        grids,
        allow_walk: true,
        allow_contact: true,
        speed: 120.0,
    }
}

fn setup_loaded(g: &mut Game<'_>, ids: &FixtureIds) {
    g.new_game();
    g.set_loaded([ids.cell_a].into_iter().collect());
    g.set_actor_place(FormId::PLAYER_REF, Some(ids.cell_a), [600., 0., 0.], 0.).unwrap();
    g.set_actor_place(ids.npc_ref, Some(ids.cell_a), [0., 0., 0.], 0.).unwrap();
    g.extra.entry(ids.npc_ref).or_default().current_package = Some(ids.pack);
    g.extra.entry(ids.npc_ref).or_default().package_activation_gen = 1;
}

fn done_events(g: &Game<'_>, actor: FormId) -> usize {
    g.events
        .iter()
        .filter(|e| matches!(&e.kind, EventKind::BlockRun { on: Some(w), block, .. } if *w == actor && block == "OnPackageDone"))
        .count()
}

#[test]
fn gate1_loaded_zero_follow_closes_to_default_without_finishing_or_overshoot() {
    for cfg in [
        FixtureCfg::default(),
        FixtureCfg { rename: true, shift: 0x2000, ..Default::default() },
        FixtureCfg { target: Some((1, 0x07, 0)), ..Default::default() }, // ObjectId(PLAYER_BASE), MotierreFollow shape
    ] {
        let (data, forms, refs, ids) = load_fixture(cfg);
        let nav = nav_for(&ids);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), game_cfg());
        setup_loaded(&mut g, &ids);
        let mut pending = Vec::new();
        for _ in 0..80 {
            g.step_loaded_actor(ids.npc_ref, &nav, 0.1, &mut pending);
        }
        let x = g.world.get(ids.npc_ref).unwrap().pos[0];
        assert!((x - 344.0).abs() < 0.01, "expected actor to stop at 256u from player (x=344), got x={x}");
        assert!(!g.extra[&ids.npc_ref].package_goal_met);
        assert_eq!(done_events(&g, ids.npc_ref), 0);
        assert_eq!(g.extra[&ids.npc_ref].ai_phase, Some(AiPhase::There));
    }
}

#[test]
fn gate2_portal_request_admits_zero_follow_and_rejects_invalid() {
    let (data, forms, refs, ids) = load_fixture(FixtureCfg::default());
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), game_cfg());
    setup_loaded(&mut g, &ids);
    g.set_loaded([ids.cell_a, ids.cell_b].into_iter().collect());
    g.set_actor_place(FormId::PLAYER_REF, Some(ids.cell_b), [128., 0., 0.], 0.).unwrap();
    // Without a witnessed player door crossing, portal_request must still deny.
    assert!(g.portal_request(ids.npc_ref).is_none());
    let arrival = CompanionArrival {
        door: ids.door_a,
        destination: ids.cell_b,
        origin: Some(ids.cell_a),
        source_bits: [0.0f32, 0., 0.].map(f32::to_bits),
        anchor_bits: [0.0f32, 0., 0.].map(f32::to_bits),
        yaw_bits: 0.0f32.to_bits(),
        package: Some(ids.pack),
        slot: 0,
        retry_ticks: 0,
    };
    g.oblivion_scripts.companion_arrivals.insert(ids.npc_ref, arrival);
    assert!(g.portal_request(ids.npc_ref).is_some(), "Follow(player, 0) must emit a portal request");

    for bad in [
        FixtureCfg { target: Some((0, 0x14, -1)), ..Default::default() },
        FixtureCfg { target: None, ..Default::default() },
        FixtureCfg { tes4: false, ..Default::default() },
    ] {
        let (data, forms, refs, ids) = load_fixture(bad);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), game_cfg());
        g.new_game();
        g.set_loaded([ids.cell_a, ids.cell_b].into_iter().collect());
        g.set_actor_place(FormId::PLAYER_REF, Some(ids.cell_b), [128., 0., 0.], 0.).unwrap();
        g.set_actor_place(ids.npc_ref, Some(ids.cell_a), [0., 0., 0.], 0.).unwrap();
        g.extra.entry(ids.npc_ref).or_default().current_package = Some(ids.pack);
        g.extra.entry(ids.npc_ref).or_default().package_activation_gen = 1;
        g.oblivion_scripts.companion_arrivals.insert(
            ids.npc_ref,
            CompanionArrival {
                door: ids.door_a,
                destination: ids.cell_b,
                origin: Some(ids.cell_a),
                source_bits: [0.0f32, 0., 0.].map(f32::to_bits),
                anchor_bits: [0.0f32, 0., 0.].map(f32::to_bits),
                yaw_bits: 0.0f32.to_bits(),
                package: Some(ids.pack),
                slot: 0,
                retry_ticks: 0,
            },
        );
        assert!(g.portal_request(ids.npc_ref).is_none());
    }
}

#[test]
fn gate3_detached_companion_handoff_admits_zero_follow_and_respects_door_guards() {
    for (label, cfg, expect_teleport) in [
        ("zero_reciprocal_unlocked", FixtureCfg::default(), true),
        ("non_reciprocal", FixtureCfg { reciprocal: false, ..Default::default() }, false),
        ("locked_door", FixtureCfg { locked: true, ..Default::default() }, false),
        ("negative_dist", FixtureCfg { target: Some((0, 0x14, -1)), ..Default::default() }, false),
    ] {
        let (mut data, forms, refs, ids) = load_fixture(cfg);
        data.headless_navigation = Some(Arc::new(nav_for(&ids)));
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), game_cfg());
        g.new_game();
        g.set_loaded([ids.cell_b].into_iter().collect());
        g.set_actor_place(FormId::PLAYER_REF, Some(ids.cell_b), [128., 0., 0.], 0.).unwrap();
        g.set_actor_place(ids.npc_ref, Some(ids.cell_a), [100., 0., 0.], 0.).unwrap();
        g.extra.entry(ids.npc_ref).or_default().current_package = Some(ids.pack);
        g.extra.entry(ids.npc_ref).or_default().package_activation_gen = 1;
        let arrival = CompanionArrival {
            door: ids.door_a,
            destination: ids.cell_b,
            origin: Some(ids.cell_a),
            source_bits: [100.0f32, 0., 0.].map(f32::to_bits),
            anchor_bits: [0.0f32, 0., 0.].map(f32::to_bits),
            yaw_bits: 0.0f32.to_bits(),
            package: Some(ids.pack),
            slot: 0,
            retry_ticks: 0,
        };
        g.oblivion_scripts.companion_arrivals.insert(ids.npc_ref, arrival);
        g.tick_headless_packages(0.5);
        let cell_after = g.cell_of(ids.npc_ref);
        if expect_teleport {
            assert_eq!(cell_after, Some(ids.cell_b), "{label}: expected detached handoff into cell_b");
            assert!(!g.extra[&ids.npc_ref].package_goal_met);
        } else {
            assert_eq!(cell_after, Some(ids.cell_a), "{label}: must stay blocked in cell_a");
        }
    }
}

#[test]
fn overrides_negative_controls_find_and_cold_saveload() {
    // Winning override 0 -> 400 stops at x=200 (400u from player at 600).
    let (data, forms, refs, ids) = load_fixture(FixtureCfg { override_dist: Some(400), ..Default::default() });
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), game_cfg());
    let nav = nav_for(&ids);
    setup_loaded(&mut g, &ids);
    let mut pending = Vec::new();
    for _ in 0..80 {
        g.step_loaded_actor(ids.npc_ref, &nav, 0.1, &mut pending);
    }
    assert!((g.world.get(ids.npc_ref).unwrap().pos[0] - 200.0).abs() < 0.01);

    // Winning override 0 -> -1, def.target == None, and Find(0) stay strictly rejected.
    for cfg in [
        FixtureCfg { override_dist: Some(-1), ..Default::default() },
        FixtureCfg { target: None, ..Default::default() },
        FixtureCfg { pkg_ty: 0, target: Some((0, 0x14, 0)), ..Default::default() },
    ] {
        let (data, forms, refs, ids) = load_fixture(cfg);
        let nav = nav_for(&ids);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), game_cfg());
        setup_loaded(&mut g, &ids);
        let mut pending = Vec::new();
        for _ in 0..20 {
            g.step_loaded_actor(ids.npc_ref, &nav, 0.1, &mut pending);
        }
        assert_eq!(g.world.get(ids.npc_ref).unwrap().pos[0], 0.0);
    }

    // Cold JSON GameSnapshot round-trip mid-approach preserves continuous zero-Follow.
    let (data, forms, refs, ids) = load_fixture(FixtureCfg::default());
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), game_cfg());
    let nav = nav_for(&ids);
    setup_loaded(&mut g, &ids);
    let mut pending = Vec::new();
    for _ in 0..10 {
        g.step_loaded_actor(ids.npc_ref, &nav, 0.1, &mut pending);
    }
    let mid_x = g.world.get(ids.npc_ref).unwrap().pos[0];
    assert!(mid_x > 0.0 && mid_x < 344.0);
    let json = serde_json::to_vec(&g.checked_snapshot().expect("snapshot")).expect("serialize");
    let snap: crate::game::GameSnapshot = serde_json::from_slice(&json).expect("deserialize");
    let mut g2 = Game::restore(&data, World::new(&forms, &refs, SimConfig::default()), game_cfg(), &snap).expect("restore");
    for _ in 0..80 {
        g2.step_loaded_actor(ids.npc_ref, &nav, 0.1, &mut pending);
    }
    assert!((g2.world.get(ids.npc_ref).unwrap().pos[0] - 344.0).abs() < 0.01);
    assert!(!g2.extra[&ids.npc_ref].package_goal_met);
    assert_eq!(done_events(&g2, ids.npc_ref), 0);
}
