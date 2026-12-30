//! Integration tests for TES4 (Oblivion) base form loading in `fnv-sim` (`NEW-P0-5` & `NEW-P0-6`).
//!
//! Verifies:
//! - `NEW-P0-5`: `INGR`, `SGST`, `SLGM`, `APPA` load as `BaseData::Item` with exact `ItemKind`,
//!   value, and weight; `FLOR` loads as `BaseData::Activator` (never `Loaded::Skip`).
//! - `NEW-P0-6`: All 6 TES4 field mismatches strictly under `HeaderFormat::Tes4`:
//!   1. `WEAP`: `drawable == true` without FNV `DNAM`
//!   2. `ARMO`: `DATA.armor_rating / 100.0 -> armor_dr`, `BMDT` `slots & 0xFFFF`, Heavy Armor
//!      (bit 23) & Non-Playable (bit 22)
//!   3. `AMMO`: `DATA.weight` (instead of FNV `DAT2`)
//!   4. `ALCH`: real `ENIT.value` preserved regardless of `"No Auto-Calc"` flag
//!   5. `BOOK`: 21-skill TES4 skill book mapping (`12..=32`)
//!   6. `NPC_`: 8 Oblivion attributes on `FormStore::oblivion_attributes` & `World::actor_value`
//! - Zero regression on identical `HeaderFormat::Fallout` (FNV/TTW) records.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::forms::{ArmorClass, BaseData, ItemKind};
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn rec(sig: &[u8; 4], id: u32, flags: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr_len = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr_len + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_top(label: &[u8; 4], body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr_len = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr_len + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup_children(parent_id: u32, group_type: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr_len = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr_len + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&parent_id.to_le_bytes());
    out.extend_from_slice(&group_type.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn tes4_header(tes4: bool, num_records: u32) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&num_records.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    rec(b"TES4", 0, 1, &sub(b"HEDR", &hedr), tes4)
}

fn load_schema(tes4: bool) -> Schema {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = if tes4 {
        root.join("schemas/oblivion")
    } else {
        root.join("schemas/fnv")
    };
    Schema::load_dir(&dir).expect("schema should load")
}

fn build_sim(tes4: bool, groups: &[Vec<u8>]) -> (FormStore, RefTable) {
    let mut raw = tes4_header(tes4, 16);
    for g in groups {
        raw.extend_from_slice(g);
    }
    let name = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
    let plugins = vec![Plugin::parse(&raw, name.into()).expect("synthetic plugin parses")];
    let lo = LoadOrder::new(&plugins).expect("load order builds");
    let schema = load_schema(tes4);
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    (forms, refs)
}

#[test]
fn tes4_ingr_sgst_slgm_appa_flor_loaded_not_skipped() {
    let ingr_id = 0x0000_2001u32;
    let sgst_id = 0x0000_2002u32;
    let slgm_id = 0x0000_2003u32;
    let appa_id = 0x0000_2004u32;
    let flor_id = 0x0000_2005u32;

    // INGR: DATA = f32 weight (0.1), ENIT = { value: 25, flags: 1 (No Auto-Calc), unused[3] }
    let mut ingr = Vec::new();
    ingr.extend_from_slice(&sub(b"EDID", b"NirnrootTest\0"));
    ingr.extend_from_slice(&sub(b"FULL", b"Nirnroot\0"));
    ingr.extend_from_slice(&sub(b"DATA", &0.1f32.to_le_bytes()));
    let mut ingr_enit = Vec::new();
    ingr_enit.extend_from_slice(&25i32.to_le_bytes());
    ingr_enit.extend_from_slice(&[1u8, 0, 0, 0]);
    ingr.extend_from_slice(&sub(b"ENIT", &ingr_enit));

    // SGST: DATA = { uses: u8(60), value: i32(750), weight: f32(1.0) }
    let mut sgst = Vec::new();
    sgst.extend_from_slice(&sub(b"EDID", b"SigilStoneTest\0"));
    sgst.extend_from_slice(&sub(b"FULL", b"Transcendent Sigil Stone\0"));
    let mut sgst_data = Vec::new();
    sgst_data.push(60u8);
    sgst_data.extend_from_slice(&750i32.to_le_bytes());
    sgst_data.extend_from_slice(&1.0f32.to_le_bytes());
    sgst.extend_from_slice(&sub(b"DATA", &sgst_data));

    // SLGM: DATA = { value: i32(500), weight: f32(0.5) }
    let mut slgm = Vec::new();
    slgm.extend_from_slice(&sub(b"EDID", b"BlackSoulGemTest\0"));
    slgm.extend_from_slice(&sub(b"FULL", b"Black Soul Gem\0"));
    let mut slgm_data = Vec::new();
    slgm_data.extend_from_slice(&500i32.to_le_bytes());
    slgm_data.extend_from_slice(&0.5f32.to_le_bytes());
    slgm.extend_from_slice(&sub(b"DATA", &slgm_data));

    // APPA: DATA = { type: u8(0), value: i32(75), weight: f32(1.25), quality: f32(25.0) }
    let mut appa = Vec::new();
    appa.extend_from_slice(&sub(b"EDID", b"NoviceMortarTest\0"));
    appa.extend_from_slice(&sub(b"FULL", b"Novice Mortar and Pestle\0"));
    let mut appa_data = Vec::new();
    appa_data.push(0u8);
    appa_data.extend_from_slice(&75i32.to_le_bytes());
    appa_data.extend_from_slice(&1.25f32.to_le_bytes());
    appa_data.extend_from_slice(&25.0f32.to_le_bytes());
    appa.extend_from_slice(&sub(b"DATA", &appa_data));

    // FLOR: harvestable plant
    let mut flor = Vec::new();
    flor.extend_from_slice(&sub(b"EDID", b"FloraNirnrootTest\0"));
    flor.extend_from_slice(&sub(b"FULL", b"Nirnroot\0"));

    // Include minimal Player base + ref so World::add_item(PLAYER_REF, ...) succeeds.
    let player_npc = sub(b"EDID", b"Player\0");
    let mut pcell = Vec::new();
    pcell.extend_from_slice(&sub(b"EDID", b"PlayerTestCell\0"));
    pcell.extend_from_slice(&sub(b"DATA", &[1u8]));
    let p_achr = sub(b"NAME", &0x0000_0007u32.to_le_bytes());
    let pcell_id = 0x0000_0900u32;
    let pcell_group = [
        rec(b"CELL", pcell_id, 0, &pcell, true),
        grup_children(
            pcell_id,
            6,
            &grup_children(pcell_id, 8, &rec(b"ACHR", 0x0000_0014, 0, &p_achr, true), true),
            true,
        ),
    ]
    .concat();

    let groups = [
        grup_top(b"NPC_", &rec(b"NPC_", 0x0000_0007, 0, &player_npc, true), true),
        grup_top(b"CELL", &pcell_group, true),
        grup_top(b"INGR", &rec(b"INGR", ingr_id, 0, &ingr, true), true),
        grup_top(b"SGST", &rec(b"SGST", sgst_id, 0, &sgst, true), true),
        grup_top(b"SLGM", &rec(b"SLGM", slgm_id, 0, &slgm, true), true),
        grup_top(b"APPA", &rec(b"APPA", appa_id, 0, &appa, true), true),
        grup_top(b"FLOR", &rec(b"FLOR", flor_id, 0, &flor, true), true),
    ];

    let (forms, refs) = build_sim(true, &groups);

    let ingr_item = forms.item(FormId(ingr_id)).expect("INGR must load as Item");
    assert_eq!(ingr_item.kind, ItemKind::Ingredient);
    assert_eq!(ingr_item.value, Some(25));
    assert!((ingr_item.weight.unwrap() - 0.1).abs() < 1e-5);

    let sgst_item = forms.item(FormId(sgst_id)).expect("SGST must load as Item");
    assert_eq!(sgst_item.kind, ItemKind::SigilStone);
    assert_eq!(sgst_item.value, Some(750));
    assert!((sgst_item.weight.unwrap() - 1.0).abs() < 1e-5);

    let slgm_item = forms.item(FormId(slgm_id)).expect("SLGM must load as Item");
    assert_eq!(slgm_item.kind, ItemKind::SoulGem);
    assert_eq!(slgm_item.value, Some(500));
    assert!((slgm_item.weight.unwrap() - 0.5).abs() < 1e-5);

    let appa_item = forms.item(FormId(appa_id)).expect("APPA must load as Item");
    assert_eq!(appa_item.kind, ItemKind::Apparatus);
    assert_eq!(appa_item.value, Some(75));
    assert!((appa_item.weight.unwrap() - 1.25).abs() < 1e-5);

    let flor_form = forms.get(FormId(flor_id)).expect("FLOR must load as BaseForm");
    assert_eq!(flor_form.sig, *b"FLOR");
    assert!(matches!(flor_form.data, BaseData::Activator));

    // All 4 inventory item kinds must add cleanly into World player inventory.
    let mut world = World::new(&forms, &refs, SimConfig::default());
    for id in [ingr_id, sgst_id, slgm_id, appa_id] {
        world.add_item(FormId::PLAYER_REF, FormId(id), 2).expect("add TES4 item");
        assert_eq!(world.item_count(FormId::PLAYER_REF, FormId(id)).unwrap(), 2);
    }
}

#[test]
fn tes4_weap_drawable_armo_dr_heavy_nonplayable_ammo_weight_alch_value_book_skill_npc_attrs() {
    let weap_id = 0x0000_3001u32;
    let armo_heavy_id = 0x0000_3002u32;
    let armo_nonplay_id = 0x0000_3003u32;
    let ammo_id = 0x0000_3004u32;
    let alch_noauto_id = 0x0000_3005u32;
    let alch_prebaked_id = 0x0000_3006u32;
    let book_armorer_id = 0x0000_3007u32;
    let book_destr_id = 0x0000_3008u32;
    let book_sneak_id = 0x0000_3009u32;
    let book_speech_id = 0x0000_300Au32;
    let npc_base_id = 0x0000_300Bu32;
    let npc_ref_id = 0x0000_300Cu32;
    let cell_id = 0x0000_300Du32;

    // 1. TES4 WEAP: MODL + DATA (type=0 Blade 1H, no DNAM!)
    let mut weap = Vec::new();
    weap.extend_from_slice(&sub(b"EDID", b"DaedricLongswordTest\0"));
    weap.extend_from_slice(&sub(b"MODL", b"Weapons\\Daedric\\Longsword.nif\0"));
    let mut wdata = Vec::new();
    wdata.extend_from_slice(&0u32.to_le_bytes()); // Blade One Hand
    wdata.extend_from_slice(&1.0f32.to_le_bytes()); // speed
    wdata.extend_from_slice(&1.0f32.to_le_bytes()); // reach
    wdata.extend_from_slice(&0u32.to_le_bytes()); // flags
    wdata.extend_from_slice(&2700i32.to_le_bytes()); // value
    wdata.extend_from_slice(&672i32.to_le_bytes()); // health
    wdata.extend_from_slice(&44.0f32.to_le_bytes()); // weight
    wdata.extend_from_slice(&24u16.to_le_bytes()); // base_damage
    weap.extend_from_slice(&sub(b"DATA", &wdata));

    // 2. TES4 ARMO Heavy Playable: BMDT bit 2 (Upper Body) + bit 23 (Heavy Armor), DATA.armor_rating = 2000 (20.0)
    let mut armo_h = Vec::new();
    armo_h.extend_from_slice(&sub(b"EDID", b"DaedricCuirassTest\0"));
    let bmdt_heavy: u32 = (1 << 2) | (1 << 23);
    armo_h.extend_from_slice(&sub(b"BMDT", &bmdt_heavy.to_le_bytes()));
    let mut adata = Vec::new();
    adata.extend_from_slice(&2000u16.to_le_bytes()); // armor_rating (x100)
    adata.extend_from_slice(&4500i32.to_le_bytes()); // value
    adata.extend_from_slice(&1600i32.to_le_bytes()); // health
    adata.extend_from_slice(&60.0f32.to_le_bytes()); // weight
    armo_h.extend_from_slice(&sub(b"DATA", &adata));

    // 2b. TES4 ARMO Non-Playable Light: BMDT bit 0 (Head) + bit 22 (Non-Playable)
    let mut armo_np = Vec::new();
    armo_np.extend_from_slice(&sub(b"EDID", b"BoundHelmTest\0"));
    let bmdt_np: u32 = (1 << 0) | (1 << 22);
    armo_np.extend_from_slice(&sub(b"BMDT", &bmdt_np.to_le_bytes()));
    let mut adata_np = Vec::new();
    adata_np.extend_from_slice(&500u16.to_le_bytes());
    adata_np.extend_from_slice(&0i32.to_le_bytes());
    adata_np.extend_from_slice(&100i32.to_le_bytes());
    adata_np.extend_from_slice(&0.0f32.to_le_bytes());
    armo_np.extend_from_slice(&sub(b"DATA", &adata_np));

    // 3. TES4 AMMO: DATA = { speed(f32), flags(u8), unused[3], value(i32), weight(f32), damage(u16) } (no DAT2!)
    let mut ammo = Vec::new();
    ammo.extend_from_slice(&sub(b"EDID", b"IronArrowTest\0"));
    let mut amdata = Vec::new();
    amdata.extend_from_slice(&1.0f32.to_le_bytes());
    amdata.extend_from_slice(&[0u8, 0, 0, 0]);
    amdata.extend_from_slice(&2i32.to_le_bytes());
    amdata.extend_from_slice(&0.1f32.to_le_bytes());
    amdata.extend_from_slice(&8u16.to_le_bytes());
    ammo.extend_from_slice(&sub(b"DATA", &amdata));

    // 4. TES4 ALCH: both "No Auto-Calc" set (flags=1, value=275) AND pre-baked CS potion (flags=0, value=197)
    let make_alch = |edid: &[u8], val: i32, flags: u8| {
        let mut a = Vec::new();
        a.extend_from_slice(&sub(b"EDID", edid));
        a.extend_from_slice(&sub(b"DATA", &0.5f32.to_le_bytes()));
        let mut enit = Vec::new();
        enit.extend_from_slice(&val.to_le_bytes());
        enit.extend_from_slice(&[flags, 0, 0, 0]);
        a.extend_from_slice(&sub(b"ENIT", &enit));
        a.extend_from_slice(&sub(b"EFID", b"REHE"));
        a
    };
    let alch_noauto = make_alch(b"NirnrootElixirTest\0", 275, 1);
    let alch_prebaked = make_alch(b"PotionShockShieldSTest\0", 197, 0);

    // 5. TES4 BOOK: skill byte 0 (Armorer -> AV 12), 10 (Destruction -> AV 22, collides with FNV "Sneak"!),
    //    19 (Sneak -> AV 31), 20 (Speechcraft -> AV 32)
    let make_book = |edid: &[u8], skill_byte: i8| {
        let mut b = Vec::new();
        b.extend_from_slice(&sub(b"EDID", edid));
        let mut bdata = Vec::new();
        bdata.push(0u8); // flags
        bdata.push(skill_byte as u8); // skill
        bdata.extend_from_slice(&50i32.to_le_bytes());
        bdata.extend_from_slice(&1.0f32.to_le_bytes());
        b.extend_from_slice(&sub(b"DATA", &bdata));
        b
    };

    // 6. TES4 NPC_: DATA = { skills[21], base_health(u16), unused[2], Tes4Attributes8 }
    let mut npc = Vec::new();
    npc.extend_from_slice(&sub(b"EDID", b"MartinSeptimTest\0"));
    let mut ndata = Vec::new();
    ndata.extend_from_slice(&[30u8; 21]); // 21 skills
    ndata.extend_from_slice(&120u16.to_le_bytes()); // base_health
    ndata.extend_from_slice(&[0u8; 2]); // unused
    // Str=55, Int=70, Wil=65, Agi=45, Spd=50, End=60, Per=75, Luc=50
    let expected_obl_attrs: [u8; 8] = [55, 70, 65, 45, 50, 60, 75, 50];
    ndata.extend_from_slice(&expected_obl_attrs);
    npc.extend_from_slice(&sub(b"DATA", &ndata));

    // Place NPC_ in a cell so World::actor_value can query it
    let mut cell_body = Vec::new();
    cell_body.extend_from_slice(&sub(b"EDID", b"WeynonTest\0"));
    cell_body.extend_from_slice(&sub(b"DATA", &[1u8]));
    let achr_body = sub(b"NAME", &npc_base_id.to_le_bytes());
    let cell_group = [
        rec(b"CELL", cell_id, 0, &cell_body, true),
        grup_children(
            cell_id,
            6,
            &grup_children(cell_id, 8, &rec(b"ACHR", npc_ref_id, 0, &achr_body, true), true),
            true,
        ),
    ]
    .concat();

    let groups = [
        grup_top(b"WEAP", &rec(b"WEAP", weap_id, 0, &weap, true), true),
        grup_top(
            b"ARMO",
            &[
                rec(b"ARMO", armo_heavy_id, 0, &armo_h, true),
                rec(b"ARMO", armo_nonplay_id, 0, &armo_np, true),
            ]
            .concat(),
            true,
        ),
        grup_top(b"AMMO", &rec(b"AMMO", ammo_id, 0, &ammo, true), true),
        grup_top(
            b"ALCH",
            &[
                rec(b"ALCH", alch_noauto_id, 0, &alch_noauto, true),
                rec(b"ALCH", alch_prebaked_id, 0, &alch_prebaked, true),
            ]
            .concat(),
            true,
        ),
        grup_top(
            b"BOOK",
            &[
                rec(b"BOOK", book_armorer_id, 0, &make_book(b"SKLxArmorer\0", 0), true),
                rec(b"BOOK", book_destr_id, 0, &make_book(b"SKLxDestruction\0", 10), true),
                rec(b"BOOK", book_sneak_id, 0, &make_book(b"SKLxSneak\0", 19), true),
                rec(b"BOOK", book_speech_id, 0, &make_book(b"SKLxSpeechcraft\0", 20), true),
            ]
            .concat(),
            true,
        ),
        grup_top(b"NPC_", &rec(b"NPC_", npc_base_id, 0, &npc, true), true),
        grup_top(b"CELL", &cell_group, true),
    ];

    let (forms, refs) = build_sim(true, &groups);

    // Assert 1: WEAP drawable == true without DNAM
    let w = forms.item(FormId(weap_id)).expect("WEAP loaded");
    assert!(w.drawable, "TES4 WEAP with MODL + DATA.type must be drawable");
    assert_eq!(w.value, Some(2700));
    assert_eq!(w.weapon_damage, Some(24.0));

    // Assert 2: ARMO DR, masked biped slots, Heavy Armor bit 23, Non-Playable bit 22
    let ah = forms.item(FormId(armo_heavy_id)).expect("Heavy ARMO loaded");
    assert_eq!(ah.armor_dr, Some(20.0));
    assert_eq!(ah.armor_class, ArmorClass::Heavy);
    assert!(!ah.non_playable);
    assert_eq!(ah.slots, Some(1 << 2), "TES4 BMDT slots must mask to 0xFFFF");

    let anp = forms.item(FormId(armo_nonplay_id)).expect("NonPlayable ARMO loaded");
    assert_eq!(anp.armor_dr, Some(5.0));
    assert_eq!(anp.armor_class, ArmorClass::Light);
    assert!(anp.non_playable, "TES4 BMDT bit 22 must set non_playable");
    assert_eq!(anp.slots, Some(1 << 0));

    // Assert 3: AMMO weight from TES4 DATA
    let am = forms.item(FormId(ammo_id)).expect("AMMO loaded");
    assert!((am.weight.expect("TES4 AMMO weight") - 0.1).abs() < 1e-5);
    assert_eq!(am.value, Some(2));

    // Assert 4: ALCH preserves real ENIT.value (not overwritten to 1 gold!)
    let a1 = forms.item(FormId(alch_noauto_id)).expect("ALCH no-auto loaded");
    assert_eq!(a1.worth(), Some(275));
    let a2 = forms.item(FormId(alch_prebaked_id)).expect("ALCH pre-baked loaded");
    assert_eq!(a2.worth(), Some(197));

    // Assert 5: BOOK teaches exact TES4 21-skill AVs (12..=32), including Destruction=22 vs Sneak=31
    assert_eq!(forms.item(FormId(book_armorer_id)).unwrap().teaches, Some(12));
    assert_eq!(forms.item(FormId(book_destr_id)).unwrap().teaches, Some(22));
    assert_eq!(forms.item(FormId(book_sneak_id)).unwrap().teaches, Some(31));
    assert_eq!(forms.item(FormId(book_speech_id)).unwrap().teaches, Some(32));

    // Assert 6: NPC_ 8 Oblivion attributes loaded and queryable via FormStore and World::actor_value
    assert_eq!(forms.oblivion_attributes(FormId(npc_base_id)), Some(expected_obl_attrs));
    let BaseData::Actor(actor_base) = &forms.get(FormId(npc_base_id)).unwrap().data else {
        panic!("expected ActorBase");
    };
    assert!(actor_base.attributes.is_some());

    let world = World::new(&forms, &refs, SimConfig::default());
    assert_eq!(world.actor_value(FormId(npc_ref_id), "strength").unwrap(), 55.0);
    assert_eq!(world.actor_value(FormId(npc_ref_id), "intelligence").unwrap(), 70.0);
    assert_eq!(world.actor_value(FormId(npc_ref_id), "willpower").unwrap(), 65.0);
    assert_eq!(world.actor_value(FormId(npc_ref_id), "agility").unwrap(), 45.0);
    assert_eq!(world.actor_value(FormId(npc_ref_id), "speed").unwrap(), 50.0);
    assert_eq!(world.actor_value(FormId(npc_ref_id), "endurance").unwrap(), 60.0);
    assert_eq!(world.actor_value(FormId(npc_ref_id), "personality").unwrap(), 75.0);
    assert_eq!(world.actor_value(FormId(npc_ref_id), "luck").unwrap(), 50.0);

    // ---- Mandatory FNV Zero-Regression Guard (HeaderFormat::Fallout) ----
    let fnv_book_id = 0x0000_4001u32;
    let fnv_alch_id = 0x0000_4002u32;
    let fnv_npc_id = 0x0000_4003u32;

    // FNV BOOK with skill byte 10 = Sneak -> FNV AV 42 (32 + 10)
    let fnv_book = make_book(b"FnvSneakBook\0", 10);
    // FNV ALCH with flags=0 (Auto-Calc on), value=0, 3 EFIDs -> auto_worth = Some(3)
    let mut fnv_alch = Vec::new();
    fnv_alch.extend_from_slice(&sub(b"EDID", b"FnvSunsetSars\0"));
    fnv_alch.extend_from_slice(&sub(b"DATA", &1.0f32.to_le_bytes()));
    let mut fnv_enit = vec![0u8; 20];
    fnv_enit[0..4].copy_from_slice(&0i32.to_le_bytes());
    fnv_alch.extend_from_slice(&sub(b"ENIT", &fnv_enit));
    for ef in [1u32, 2, 3] {
        fnv_alch.extend_from_slice(&sub(b"EFID", &ef.to_le_bytes()));
    }
    // FNV NPC_ with 7 SPECIAL attributes [6, 5, 7, 4, 8, 6, 5]
    let mut fnv_npc = Vec::new();
    fnv_npc.extend_from_slice(&sub(b"EDID", b"FnvDocMitchell\0"));
    let mut fnv_ndata = Vec::new();
    fnv_ndata.extend_from_slice(&50i32.to_le_bytes()); // base_health
    fnv_ndata.extend_from_slice(&[6u8, 5, 7, 4, 8, 6, 5]); // SPECIAL
    fnv_npc.extend_from_slice(&sub(b"DATA", &fnv_ndata));

    let fnv_groups = [
        grup_top(b"BOOK", &rec(b"BOOK", fnv_book_id, 0, &fnv_book, false), false),
        grup_top(b"ALCH", &rec(b"ALCH", fnv_alch_id, 0, &fnv_alch, false), false),
        grup_top(b"NPC_", &rec(b"NPC_", fnv_npc_id, 0, &fnv_npc, false), false),
    ];
    let (fnv_forms, _) = build_sim(false, &fnv_groups);

    assert_eq!(fnv_forms.item(FormId(fnv_book_id)).unwrap().teaches, Some(42));
    assert_eq!(fnv_forms.item(FormId(fnv_alch_id)).unwrap().worth(), Some(3));
    assert!(fnv_forms.oblivion_attributes(FormId(fnv_npc_id)).is_none());
    let BaseData::Actor(fnv_actor) = &fnv_forms.get(FormId(fnv_npc_id)).unwrap().data else {
        panic!("expected FNV ActorBase");
    };
    assert_eq!(fnv_actor.attributes, Some([6, 5, 7, 4, 8, 6, 5]));
}

#[test]
#[ignore = "requires local Oblivion.esm via NVF_OBLIVION_DATA"]
fn real_oblivion_esm_loads_537_items_and_tes4_fields() {
    let root = std::env::var("NVF_OBLIVION_DATA").expect("set NVF_OBLIVION_DATA to Oblivion root or Data dir");
    let root_path = Path::new(&root);
    let data_dir = if root_path.join("Oblivion.esm").is_file() {
        root_path.to_path_buf()
    } else {
        root_path.join("Data")
    };
    let esm_path = data_dir.join("Oblivion.esm");
    let raw = std::fs::read(&esm_path).expect("read Oblivion.esm");
    let plugins = vec![Plugin::parse(&raw, "Oblivion.esm".into()).expect("parse Oblivion.esm")];
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema = load_schema(true);
    let forms = FormStore::build(&lo, &schema);

    let mut ingr = 0usize;
    let mut sgst = 0usize;
    let mut slgm = 0usize;
    let mut appa = 0usize;
    let mut flor = 0usize;
    let mut weap_drawable = 0usize;
    let mut armo_heavy_with_dr = 0usize;
    let mut ammo_with_weight = 0usize;
    let mut alch_gt10 = 0usize;
    let mut book_skills = std::collections::BTreeSet::new();

    for base in forms.bases.values() {
        match &base.data {
            BaseData::Item(it) => match it.kind {
                ItemKind::Ingredient => ingr += 1,
                ItemKind::SigilStone => sgst += 1,
                ItemKind::SoulGem => slgm += 1,
                ItemKind::Apparatus => appa += 1,
                ItemKind::Weapon if it.drawable => weap_drawable += 1,
                ItemKind::Armor
                    if &base.sig == b"ARMO"
                        && it.armor_class == ArmorClass::Heavy
                        && it.armor_dr.is_some_and(|d| d > 0.0) =>
                {
                    armo_heavy_with_dr += 1;
                }
                ItemKind::Ammo if it.weight.is_some_and(|w| w > 0.0) => ammo_with_weight += 1,
                ItemKind::Aid if it.worth().is_some_and(|v| v > 10) => alch_gt10 += 1,
                ItemKind::Book => {
                    if let Some(sk) = it.teaches {
                        book_skills.insert(sk);
                    }
                }
                _ => {}
            },
            BaseData::Activator if &base.sig == b"FLOR" => flor += 1,
            _ => {}
        }
    }

    assert!(ingr >= 170, "expected >=170 INGR loaded, got {ingr}");
    assert_eq!(sgst, 150, "expected 150 SGST loaded, got {sgst}");
    assert!(slgm >= 20, "expected >=20 SLGM loaded, got {slgm}");
    assert!(appa >= 20, "expected >=20 APPA loaded, got {appa}");
    assert!(flor >= 150, "expected >=150 FLOR loaded, got {flor}");
    assert!(weap_drawable >= 1000, "expected >=1000 drawable TES4 WEAP, got {weap_drawable}");
    assert!(armo_heavy_with_dr >= 200, "expected >=200 Heavy ARMO with DR, got {armo_heavy_with_dr}");
    assert!(ammo_with_weight >= 100, "expected >=100 AMMO with weight, got {ammo_with_weight}");
    assert!(alch_gt10 >= 150, "expected >=150 ALCH with real price > 10g, got {alch_gt10}");
    assert_eq!(book_skills.len(), 21, "expected all 21 Oblivion book skills (12..=32), got {book_skills:?}");
    assert!(forms.oblivion_attributes.len() >= 2000, "expected >=2000 NPC_ 8-attr records, got {}", forms.oblivion_attributes.len());
}
