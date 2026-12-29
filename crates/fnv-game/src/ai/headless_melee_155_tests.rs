use super::*;
use crate::functions::actor;
use crate::game::{event, GameConfig};
use crate::GameData;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::{FormStore, RefTable, SimConfig, World};
use std::path::Path;
use std::sync::Arc;

struct MeleeNav {
    allow_contact: bool,
}

impl Navigation for MeleeNav {
    fn grid(&self, _: FormId) -> Option<&PathGrid> {
        None
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        180.0
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, _: Pos, _: Pos) -> bool {
        true
    }
    fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
        self.allow_contact
    }
}

fn sub(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(tag);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn tes4_rec(tag: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(tag);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn tes4_grup(label: &[u8; 4], kind: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn weap_rec(id: u32, edid: &str, wtype: u32, speed: f32, reach: f32, base_damage: u16) -> Vec<u8> {
    let mut data = [0u8; 30];
    data[0..4].copy_from_slice(&wtype.to_le_bytes());
    data[4..8].copy_from_slice(&speed.to_le_bytes());
    data[8..12].copy_from_slice(&reach.to_le_bytes());
    data[20..24].copy_from_slice(&100i32.to_le_bytes());
    data[24..28].copy_from_slice(&5.0f32.to_le_bytes());
    data[28..30].copy_from_slice(&base_damage.to_le_bytes());
    let mut body = sub(b"EDID", format!("{edid}\0").as_bytes());
    body.extend(sub(b"MODL", b"weapons\\synthetic\\mace.nif\0"));
    body.extend(sub(b"DATA", &data));
    tes4_rec(b"WEAP", id, &body)
}

struct MeleeIds {
    cell: FormId,
    npc_ref: FormId,
    npc2_ref: FormId,
    weap: FormId,
    bow: FormId,
    quest: FormId,
}

#[allow(clippy::too_many_arguments)]
fn build_fixture(
    base: u32,
    edid_prefix: &str,
    weap_dmg: u16,
    weap_speed: f32,
    weap_reach: f32,
    override_weap_dmg: Option<u16>,
    allow_contact: bool,
    with_nav: bool,
    tes4: bool,
) -> (GameData, FormStore, RefTable, MeleeIds) {
    let ids = MeleeIds {
        cell: FormId(base + 1),
        npc_ref: FormId(base + 2),
        npc2_ref: FormId(base + 3),
        weap: FormId(base + 10),
        bow: FormId(base + 11),
        quest: FormId(base + 20),
    };
    let npc_base = base + 4;
    let npc2_base = base + 5;
    let player_scpt = base + 21;

    let mut hedr = Vec::with_capacity(12);
    hedr.extend_from_slice(&(if tes4 { 0.8f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&0u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut raw = tes4_rec(b"TES4", 0, &sub(b"HEDR", &hedr));

    // Player OnHit script: Begin OnHit / SetStage <quest> 10 / End.
    let mut code = vec![29, 0, 0, 0, 16, 0, 6, 0];
    code.extend(event::ON_HIT.to_le_bytes());
    code.extend([
        14, 0, 0, 0, 0x39, 0x10, 10, 0, 2, 0, b'r', 1, 0, b'n', 10, 0, 0, 0, 17, 0, 0, 0,
    ]);
    let mut schr = [0u8; 20];
    schr[4] = 1;
    schr[8] = code.len() as u8;
    schr[18] = 1;
    let scpt_body = [
        sub(b"EDID", format!("{edid_prefix}HitScpt\0").as_bytes()),
        sub(b"SCHR", &schr),
        sub(b"SCDA", &code),
        sub(b"SCRO", &ids.quest.0.to_le_bytes()),
    ]
    .concat();
    raw.extend(tes4_grup(b"SCPT", 0, &tes4_rec(b"SCPT", player_scpt, &scpt_body)));
    raw.extend(tes4_grup(
        b"QUST",
        0,
        &tes4_rec(
            b"QUST",
            ids.quest.0,
            &[
                sub(b"EDID", format!("{edid_prefix}Q\0").as_bytes()),
                sub(b"INDX", &10i16.to_le_bytes()),
                sub(b"QSDT", &[0]),
            ]
            .concat(),
        ),
    ));
    let mut weaps = weap_rec(
        ids.weap.0,
        &format!("{edid_prefix}Mace"),
        2,
        weap_speed,
        weap_reach,
        weap_dmg,
    );
    weaps.extend(weap_rec(ids.bow.0, &format!("{edid_prefix}Bow"), 5, 1.0, 1.0, weap_dmg));
    raw.extend(tes4_grup(b"WEAP", 0, &weaps));

    let mut npcs = tes4_rec(
        b"NPC_",
        7,
        &[sub(b"EDID", b"Player\0"), sub(b"SCRI", &player_scpt.to_le_bytes())].concat(),
    );
    npcs.extend(tes4_rec(
        b"NPC_",
        npc_base,
        &sub(b"EDID", format!("{edid_prefix}Fighter\0").as_bytes()),
    ));
    npcs.extend(tes4_rec(
        b"NPC_",
        npc2_base,
        &sub(b"EDID", format!("{edid_prefix}Target\0").as_bytes()),
    ));
    raw.extend(tes4_grup(b"NPC_", 0, &npcs));

    let pos_bytes = |x: f32| {
        let mut d = [0u8; 24];
        d[0..4].copy_from_slice(&x.to_le_bytes());
        d
    };
    let mut refs = tes4_rec(
        b"ACHR",
        FormId::PLAYER_REF.0,
        &[sub(b"NAME", &7u32.to_le_bytes()), sub(b"DATA", &pos_bytes(0.0))].concat(),
    );
    refs.extend(tes4_rec(
        b"ACHR",
        ids.npc_ref.0,
        &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &pos_bytes(64.0))].concat(),
    ));
    refs.extend(tes4_rec(
        b"ACHR",
        ids.npc2_ref.0,
        &[sub(b"NAME", &npc2_base.to_le_bytes()), sub(b"DATA", &pos_bytes(110.0))].concat(),
    ));
    let cell = tes4_rec(
        b"CELL",
        ids.cell.0,
        &[sub(b"EDID", format!("{edid_prefix}Cell\0").as_bytes()), sub(b"DATA", &[1])].concat(),
    );
    raw.extend(tes4_grup(
        b"CELL",
        0,
        &[cell, tes4_grup(b"CELL", 6, &tes4_grup(&ids.cell.0.to_le_bytes(), 8, &refs))].concat(),
    ));

    let mut plugins = vec![Plugin::parse(&raw, "MeleeBase.esm".into()).unwrap()];
    if let Some(ov_dmg) = override_weap_dmg {
        let mut oh = Vec::with_capacity(12);
        oh.extend_from_slice(&0.8f32.to_le_bytes());
        oh.extend_from_slice(&0u32.to_le_bytes());
        oh.extend_from_slice(&0x800u32.to_le_bytes());
        let mut ov = tes4_rec(
            b"TES4",
            0,
            &[
                sub(b"HEDR", &oh),
                sub(b"MAST", b"MeleeBase.esm\0"),
                sub(b"DATA", &0u64.to_le_bytes()),
            ]
            .concat(),
        );
        ov.extend(tes4_grup(
            b"WEAP",
            0,
            &weap_rec(ids.weap.0, &format!("{edid_prefix}MaceOv"), 2, weap_speed, weap_reach, ov_dmg),
        ));
        plugins.push(Plugin::parse(&ov, "MeleeOv.esp".into()).unwrap());
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join(if tes4 { "oblivion" } else { "fnv" })).unwrap();
    let path = root.join("script/functions.json");
    let table = fnv_script::FunctionTable::load(&path).unwrap();
    let catalogue = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let lo = LoadOrder::new(&plugins).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(&lo, &schema, table, &catalogue, &refs);
    if with_nav {
        data.headless_navigation = Some(Arc::new(MeleeNav { allow_contact }));
    }
    (data, forms, refs, ids)
}

fn setup_combat(g: &mut Game<'_>, ids: &MeleeIds, target: FormId, weapon: Option<FormId>, cond: f32) {
    g.new_game();
    g.cfg.headless_packages = true;
    g.set_loaded([ids.cell].into_iter().collect());
    g.set_actor_place(FormId::PLAYER_REF, Some(ids.cell), [0.0, 0.0, 0.0], 0.0)
        .unwrap();
    g.set_actor_place(ids.npc_ref, Some(ids.cell), [64.0, 0.0, 0.0], 0.0)
        .unwrap();
    g.set_actor_place(ids.npc2_ref, Some(ids.cell), [110.0, 0.0, 0.0], 0.0)
        .unwrap();
    if let Some(w) = weapon {
        let inv = g.world.inventory_mut(ids.npc_ref).unwrap();
        inv.add(w, 1);
        if cond < 1.0 {
            inv.set_condition_one(w, Default::default(), cond);
        }
        inv.set_equipped(w);
    }
    assert!(g.start_combat(ids.npc_ref, target));
}

fn hp(g: &mut Game<'_>, who: FormId) -> f64 {
    actor::actor_value(g, who, crate::combat::HEALTH).unwrap()
}

#[test]
fn t155_headless_melee_c1_c2_c3_c4_hits_cooldown_and_override() {
    for (base, pfx, dmg, ov) in [
        (0x0004_0000, "Orig", 10u16, None),
        (0x0005_1200, "Trans", 10u16, None),
        (0x0004_0000, "Override", 10u16, Some(25u16)),
    ] {
        let (data, forms, refs, ids) = build_fixture(base, pfx, dmg, 1.0, 1.0, ov, true, true, true);
        let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        setup_combat(&mut g, &ids, FormId::PLAYER_REF, Some(ids.weap), 1.0);
        let before_hp = hp(&mut g, FormId::PLAYER_REF);

        g.tick();
        let after_1 = hp(&mut g, FormId::PLAYER_REF);
        let expected_dmg = ov.unwrap_or(dmg) as f64;
        assert!(
            (before_hp - after_1 - expected_dmg).abs() < 1e-3,
            "{pfx}: expected drop {expected_dmg}, before={before_hp}, after={after_1}"
        );
        assert_eq!(g.extra[&FormId::PLAYER_REF].last_hit.and_then(|h| h.attacker), Some(ids.npc_ref));
        assert_eq!(g.extra[&FormId::PLAYER_REF].last_hit.and_then(|h| h.weapon), Some(ids.weap));
        assert_eq!(g.quests.get(&ids.quest).map(|q| q.stage()), Some(10), "{pfx}: OnHit script must fire");

        // Cooldown prevents 60Hz spam over the next 10 frames.
        for _ in 0..10 {
            g.tick();
        }
        let after_cd = hp(&mut g, FormId::PLAYER_REF);
        assert!(
            (after_cd - after_1).abs() < 1e-3,
            "{pfx}: cooldown must block immediate repeat swings (after_1={after_1}, after_cd={after_cd})"
        );

        // After ~1.0s (65 frames total at default 60Hz), a second swing lands.
        for _ in 0..55 {
            g.tick();
        }
        let after_2 = hp(&mut g, FormId::PLAYER_REF);
        assert!(
            after_1 - after_2 >= expected_dmg - 1e-3,
            "{pfx}: expected second swing after cooldown (after_1={after_1}, after_2={after_2})"
        );
    }
}

#[test]
fn t155_headless_melee_c5_c6_c7_guards_npc_target_and_save_load() {
    let (data, forms, refs, ids) = build_fixture(0x0006_0000, "Guard", 10, 1.0, 1.0, None, true, true, true);

    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    setup_combat(&mut g, &ids, FormId::PLAYER_REF, None, 1.0);
    let b = hp(&mut g, FormId::PLAYER_REF);
    g.tick();
    assert_eq!(hp(&mut g, FormId::PLAYER_REF), b, "unarmed");

    let mut g_broken = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    setup_combat(&mut g_broken, &ids, FormId::PLAYER_REF, Some(ids.weap), 0.0);
    let b = hp(&mut g_broken, FormId::PLAYER_REF);
    g_broken.tick();
    assert_eq!(hp(&mut g_broken, FormId::PLAYER_REF), b, "broken");

    let mut g_bow = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    setup_combat(&mut g_bow, &ids, FormId::PLAYER_REF, Some(ids.bow), 1.0);
    let b = hp(&mut g_bow, FormId::PLAYER_REF);
    g_bow.tick();
    assert_eq!(hp(&mut g_bow, FormId::PLAYER_REF), b, "bow");

    let mut g_far = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    setup_combat(&mut g_far, &ids, FormId::PLAYER_REF, Some(ids.weap), 1.0);
    g_far.set_actor_place(ids.npc_ref, Some(ids.cell), [400.0, 0.0, 0.0], 0.0).unwrap();
    let b = hp(&mut g_far, FormId::PLAYER_REF);
    g_far.tick();
    assert_eq!(hp(&mut g_far, FormId::PLAYER_REF), b, "out of reach");

    let mut g_menu = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    setup_combat(&mut g_menu, &ids, FormId::PLAYER_REF, Some(ids.weap), 1.0);
    g_menu.menu = Some(1001);
    let b = hp(&mut g_menu, FormId::PLAYER_REF);
    g_menu.tick();
    assert_eq!(hp(&mut g_menu, FormId::PLAYER_REF), b, "paused");

    let (d_blk, f_blk, r_blk, ids_blk) = build_fixture(0x0006_1000, "Blk", 10, 1.0, 1.0, None, false, true, true);
    let mut g_blk = Game::new(&d_blk, World::new(&f_blk, &r_blk, SimConfig::default()), GameConfig::default());
    setup_combat(&mut g_blk, &ids_blk, FormId::PLAYER_REF, Some(ids_blk.weap), 1.0);
    let b = hp(&mut g_blk, FormId::PLAYER_REF);
    g_blk.tick();
    assert_eq!(hp(&mut g_blk, FormId::PLAYER_REF), b, "wall blocked");

    let (d_nonav, f_nonav, r_nonav, ids_nonav) = build_fixture(0x0006_2000, "NoNav", 10, 1.0, 1.0, None, true, false, true);
    let mut g_nonav = Game::new(&d_nonav, World::new(&f_nonav, &r_nonav, SimConfig::default()), GameConfig::default());
    setup_combat(&mut g_nonav, &ids_nonav, FormId::PLAYER_REF, Some(ids_nonav.weap), 1.0);
    let b = hp(&mut g_nonav, FormId::PLAYER_REF);
    g_nonav.tick();
    assert_eq!(hp(&mut g_nonav, FormId::PLAYER_REF), b, "no nav");

    let (d_fnv, f_fnv, r_fnv, ids_fnv) = build_fixture(0x0006_3000, "Fnv", 10, 1.0, 1.0, None, true, true, false);
    let mut g_fnv = Game::new(&d_fnv, World::new(&f_fnv, &r_fnv, SimConfig::default()), GameConfig::default());
    setup_combat(&mut g_fnv, &ids_fnv, FormId::PLAYER_REF, Some(ids_fnv.weap), 1.0);
    let b = hp(&mut g_fnv, FormId::PLAYER_REF);
    g_fnv.tick();
    assert_eq!(hp(&mut g_fnv, FormId::PLAYER_REF), b, "FNV ignored");

    // C6: NPC-vs-NPC combat works identically.
    let mut g_npc = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    setup_combat(&mut g_npc, &ids, ids.npc2_ref, Some(ids.weap), 1.0);
    let hp2_before = hp(&mut g_npc, ids.npc2_ref);
    g_npc.tick();
    let hp2_after = hp(&mut g_npc, ids.npc2_ref);
    assert!(hp2_after < hp2_before, "NPC vs NPC hit must drop health");

    // C7: Cold save/load mid-combat continues cleanly.
    let mut g_sl = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    setup_combat(&mut g_sl, &ids, FormId::PLAYER_REF, Some(ids.weap), 1.0);
    g_sl.tick();
    let after_1 = hp(&mut g_sl, FormId::PLAYER_REF);
    let bytes = crate::snapshot_serde::snapshot_to_vec(&g_sl.snapshot()).unwrap();
    let snap = crate::snapshot_serde::snapshot_from_slice(&bytes).unwrap();
    let world = World::restore(&forms, &refs, &snap.sim).unwrap();
    let mut restored = Game::restore(&data, world, GameConfig::default(), &snap).unwrap();
    restored.cfg.headless_packages = true;
    let restored_before = hp(&mut restored, FormId::PLAYER_REF);
    restored.tick();
    assert!(
        restored_before - hp(&mut restored, FormId::PLAYER_REF) <= 10.0 + 1e-3,
        "restore must stay bounded (after_1={after_1})"
    );
}

struct ExtMeleeIds {
    world: FormId,
    persist_cell: FormId,
    ext_00: FormId,
    ext_10: FormId,
    int_cell: FormId,
    npc_ref: FormId,
    weap: FormId,
    quest: FormId,
}

fn build_ext_fixture(base: u32, edid_prefix: &str, weap_dmg: u16) -> (GameData, FormStore, RefTable, ExtMeleeIds) {
    let ids = ExtMeleeIds {
        world: FormId(base + 1),
        persist_cell: FormId(base + 2),
        ext_00: FormId(base + 3),
        ext_10: FormId(base + 4),
        int_cell: FormId(base + 5),
        npc_ref: FormId(base + 6),
        weap: FormId(base + 10),
        quest: FormId(base + 20),
    };
    let npc_base = base + 7;
    let player_scpt = base + 21;

    let mut hedr = Vec::with_capacity(12);
    hedr.extend_from_slice(&0.8f32.to_le_bytes());
    hedr.extend_from_slice(&0u32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut raw = tes4_rec(b"TES4", 0, &sub(b"HEDR", &hedr));

    let mut code = vec![29, 0, 0, 0, 16, 0, 6, 0];
    code.extend(event::ON_HIT.to_le_bytes());
    code.extend([
        14, 0, 0, 0, 0x39, 0x10, 10, 0, 2, 0, b'r', 1, 0, b'n', 10, 0, 0, 0, 17, 0, 0, 0,
    ]);
    let mut schr = [0u8; 20];
    schr[4] = 1;
    schr[8] = code.len() as u8;
    schr[18] = 1;
    let scpt_body = [
        sub(b"EDID", format!("{edid_prefix}HitScpt\0").as_bytes()),
        sub(b"SCHR", &schr),
        sub(b"SCDA", &code),
        sub(b"SCRO", &ids.quest.0.to_le_bytes()),
    ]
    .concat();
    raw.extend(tes4_grup(b"SCPT", 0, &tes4_rec(b"SCPT", player_scpt, &scpt_body)));
    raw.extend(tes4_grup(
        b"QUST",
        0,
        &tes4_rec(
            b"QUST",
            ids.quest.0,
            &[
                sub(b"EDID", format!("{edid_prefix}Q\0").as_bytes()),
                sub(b"INDX", &10i16.to_le_bytes()),
                sub(b"QSDT", &[0]),
            ]
            .concat(),
        ),
    ));
    raw.extend(tes4_grup(
        b"WEAP",
        0,
        &weap_rec(ids.weap.0, &format!("{edid_prefix}Mace"), 2, 1.0, 1.0, weap_dmg),
    ));
    let mut npcs = tes4_rec(
        b"NPC_",
        7,
        &[sub(b"EDID", b"Player\0"), sub(b"SCRI", &player_scpt.to_le_bytes())].concat(),
    );
    npcs.extend(tes4_rec(
        b"NPC_",
        npc_base,
        &sub(b"EDID", format!("{edid_prefix}Fighter\0").as_bytes()),
    ));
    raw.extend(tes4_grup(b"NPC_", 0, &npcs));

    let pos_bytes = |x: f32| {
        let mut d = [0u8; 24];
        d[0..4].copy_from_slice(&x.to_le_bytes());
        d
    };
    let int_rec = tes4_rec(
        b"CELL",
        ids.int_cell.0,
        &[sub(b"EDID", format!("{edid_prefix}Int\0").as_bytes()), sub(b"DATA", &[1])].concat(),
    );
    raw.extend(tes4_grup(
        b"CELL",
        0,
        &tes4_grup(&0i32.to_le_bytes(), 2, &tes4_grup(&0i32.to_le_bytes(), 3, &int_rec)),
    ));

    let wrld = tes4_rec(
        b"WRLD",
        ids.world.0,
        &sub(b"EDID", format!("{edid_prefix}World\0").as_bytes()),
    );
    let persist_cell = tes4_rec(
        b"CELL",
        ids.persist_cell.0,
        &[sub(b"EDID", format!("{edid_prefix}Persist\0").as_bytes()), sub(b"DATA", &[0])].concat(),
    );
    let persist_npc = tes4_rec(
        b"ACHR",
        ids.npc_ref.0,
        &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &pos_bytes(64.0))].concat(),
    );
    let persist_children = tes4_grup(
        &ids.persist_cell.0.to_le_bytes(),
        6,
        &tes4_grup(&ids.persist_cell.0.to_le_bytes(), 8, &persist_npc),
    );
    let ext_00 = tes4_rec(
        b"CELL",
        ids.ext_00.0,
        &[
            sub(b"EDID", format!("{edid_prefix}Ext00\0").as_bytes()),
            sub(b"DATA", &[0]),
            sub(b"XCLC", &[0i32.to_le_bytes(), 0i32.to_le_bytes()].concat()),
        ]
        .concat(),
    );
    let ext_10 = tes4_rec(
        b"CELL",
        ids.ext_10.0,
        &[
            sub(b"EDID", format!("{edid_prefix}Ext10\0").as_bytes()),
            sub(b"DATA", &[0]),
            sub(b"XCLC", &[1i32.to_le_bytes(), 0i32.to_le_bytes()].concat()),
        ]
        .concat(),
    );
    let ext_grid = tes4_grup(
        &0i32.to_le_bytes(),
        4,
        &tes4_grup(&0i32.to_le_bytes(), 5, &[ext_00, ext_10].concat()),
    );
    let world_children = tes4_grup(
        &ids.world.0.to_le_bytes(),
        1,
        &[persist_cell, persist_children, ext_grid].concat(),
    );
    raw.extend(tes4_grup(b"WRLD", 0, &[wrld, world_children].concat()));

    let plugins = vec![Plugin::parse(&raw, "MeleeExt.esm".into()).unwrap()];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("oblivion")).unwrap();
    let path = root.join("script/functions.json");
    let table = fnv_script::FunctionTable::load(&path).unwrap();
    let catalogue = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let lo = LoadOrder::new(&plugins).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(&lo, &schema, table, &catalogue, &refs);
    data.headless_navigation = Some(Arc::new(MeleeNav { allow_contact: true }));
    (data, forms, refs, ids)
}

fn setup_ext_combat(
    g: &mut Game<'_>,
    ids: &ExtMeleeIds,
    loaded: &[FormId],
    player_cell: FormId,
    player_x: f32,
    npc_x: f32,
) {
    g.new_game();
    g.cfg.headless_packages = true;
    g.set_loaded(loaded.iter().copied().collect());
    g.set_actor_place(FormId::PLAYER_REF, Some(player_cell), [player_x, 0.0, 0.0], 0.0)
        .unwrap();
    g.set_actor_place(ids.npc_ref, Some(ids.persist_cell), [npc_x, 0.0, 0.0], 0.0)
        .unwrap();
    let inv = g.world.inventory_mut(ids.npc_ref).unwrap();
    inv.add(ids.weap, 1);
    inv.set_equipped(ids.weap);
    assert!(g.start_combat(ids.npc_ref, FormId::PLAYER_REF));
}

#[test]
fn t160_persistent_exterior_actor_and_seam_melee() {
    let (data, forms, refs, ids) = build_ext_fixture(0x0007_0000, "Ext", 10);

    // Persistent exterior actor (`cell_of == persist_cell`, never in `loaded_cells`)
    // standing inside loaded exterior cell `ext_00` must hit player and fire OnHit.
    let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    setup_ext_combat(&mut g, &ids, &[ids.ext_00], ids.ext_00, 0.0, 64.0);
    assert_eq!(g.cell_of(ids.npc_ref), Some(ids.persist_cell));
    assert!(!g.loaded_cells.contains(&ids.persist_cell));
    assert_eq!(g.loaded_pose(ids.npc_ref).map(|p| p.cell), Some(ids.ext_00));
    let before = hp(&mut g, FormId::PLAYER_REF);
    g.tick();
    let after = hp(&mut g, FormId::PLAYER_REF);
    assert!(
        (before - after - 10.0).abs() < 1e-3,
        "persistent exterior actor must hit player (before={before}, after={after})"
    );
    assert_eq!(g.quests.get(&ids.quest).map(|q| q.stage()), Some(10), "OnHit must fire");

    // Cross-cell-seam exterior melee: player in ext_00, actor in ext_10 (both loaded, same worldspace).
    let mut g_seam = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    setup_ext_combat(&mut g_seam, &ids, &[ids.ext_00, ids.ext_10], ids.ext_00, 4080.0, 4120.0);
    assert_eq!(g_seam.loaded_pose(FormId::PLAYER_REF).map(|p| p.cell), Some(ids.ext_00));
    assert_eq!(g_seam.loaded_pose(ids.npc_ref).map(|p| p.cell), Some(ids.ext_10));
    let b = hp(&mut g_seam, FormId::PLAYER_REF);
    g_seam.tick();
    let a = hp(&mut g_seam, FormId::PLAYER_REF);
    assert!(
        (b - a - 10.0).abs() < 1e-3,
        "cross-seam same-worldspace exterior actor must hit player (before={b}, after={a})"
    );
}

#[test]
fn t160_negative_unloaded_exterior_and_mismatched_space() {
    let (data, forms, refs, ids) = build_ext_fixture(0x0007_1000, "ExtNeg", 10);

    // Unloaded exterior cell: actor's physical cell ext_10 is not loaded -> refuse swing.
    let mut g_unloaded = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    setup_ext_combat(&mut g_unloaded, &ids, &[ids.ext_00], ids.ext_00, 4080.0, 4120.0);
    assert!(g_unloaded.loaded_pose(ids.npc_ref).is_none());
    let b = hp(&mut g_unloaded, FormId::PLAYER_REF);
    g_unloaded.tick();
    assert_eq!(hp(&mut g_unloaded, FormId::PLAYER_REF), b, "unloaded exterior cell must not hit");

    // Different travel_space: player in interior cell, actor in exterior cell (both loaded) -> refuse swing.
    let mut g_space = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
    setup_ext_combat(&mut g_space, &ids, &[ids.ext_00, ids.int_cell], ids.int_cell, 0.0, 64.0);
    assert_eq!(g_space.loaded_pose(FormId::PLAYER_REF).map(|p| p.cell), Some(ids.int_cell));
    assert_eq!(g_space.loaded_pose(ids.npc_ref).map(|p| p.cell), Some(ids.ext_00));
    let b = hp(&mut g_space, FormId::PLAYER_REF);
    g_space.tick();
    assert_eq!(hp(&mut g_space, FormId::PLAYER_REF), b, "mismatched travel_space must not hit");
}
