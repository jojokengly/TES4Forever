//! Wave 6V-P0 synthetic RED -> GREEN regression tests for Slices 2 and 3:
//! - Chargen `BSGN.ICON` / `CLAS.ICON` VFS resolution, alphabetical Class sorting,
//!   specialization art derivation, missing-icon safety, and `Back`/`Ok` controls.
//! - Interior Local Map exterior-marker & exterior-door-label filtering.
//! - Winning `FACT.FULL` display name resolution (overrides, translations, absent fallback).
//! - Classic parchment book header hint (`F9: Layout | Tab: Close`) clearance.

use bevy::prelude::*;
use fnv_esm::raw::{write_subrecords, Subrecord};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::oblivion_magic::resolve_icon_vfs_path;
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionSkill, OblivionSpecialization};
use fnv_game::{Game, GameConfig, GameData};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig};
use nvf_play::chargen::CardAction;

use crate::oblivion_menu::assets::OblivionBsaAssets;
use crate::oblivion_menu::journal_map::{
    map_markers_for_view, show_local_door_label, MapMarkerPin,
};
use crate::oblivion_menu::stats::resolve_faction_display_name;
use crate::oblivion_menu::style::OblivionUiKit;
use crate::oblivion_menu::submenus::{
    chargen_draft_illustration_path, resolve_specialization_icons, spawn_chargen_panel_for_kind_bsa,
    ChargenCardView,
};

fn sub(sig: &[u8; 4], data: Vec<u8>) -> Subrecord {
    Subrecord {
        sig: *sig,
        data,
        extended: false,
    }
}

fn z(text: &str) -> Vec<u8> {
    let mut b: Vec<u8> = text.chars().map(|c| c as u8).collect();
    b.push(0);
    b
}

fn tes4_record(sig: &[u8; 4], id: u32, subs: &[Subrecord]) -> Vec<u8> {
    let payload = write_subrecords(subs);
    let mut out = Vec::with_capacity(20 + payload.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

fn tes4_grup(label: &[u8; 4], records: &[u8]) -> Vec<u8> {
    let total = 20 + records.len() as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&total.to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(records);
    out
}

fn tes4_plugin(name: &str, masters: &[&str], groups: &[Vec<u8>]) -> Plugin {
    let mut hdr_subs = vec![sub(b"HEDR", {
        let mut h = Vec::new();
        h.extend_from_slice(&1.0f32.to_le_bytes());
        h.extend_from_slice(&1u32.to_le_bytes());
        h.extend_from_slice(&0x800u32.to_le_bytes());
        h
    })];
    for m in masters {
        hdr_subs.push(sub(b"MAST", z(m)));
        hdr_subs.push(sub(b"DATA", 0u64.to_le_bytes().to_vec()));
    }
    let mut raw = tes4_record(b"TES4", 0, &hdr_subs);
    for g in groups {
        raw.extend_from_slice(g);
    }
    Plugin::parse(&raw, name.to_string()).expect("valid synthetic TES4 plugin")
}

fn clas_data(spec: u32, playable: bool) -> Vec<u8> {
    let mut d = Vec::with_capacity(48);
    d.extend_from_slice(&0u32.to_le_bytes()); // attr 0
    d.extend_from_slice(&1u32.to_le_bytes()); // attr 1
    d.extend_from_slice(&spec.to_le_bytes()); // specialization
    for s in 12u32..19u32 {
        d.extend_from_slice(&s.to_le_bytes());
    }
    d.extend_from_slice(&(if playable { 1u32 } else { 0u32 }).to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d
}

fn oblivion_env() -> (Schema, FunctionTable, serde_json::Value) {
    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let schema = Schema::load_dir(&repo_root.join("schemas/oblivion")).expect("load oblivion schemas");
    let fn_path = repo_root.join("schemas/script/functions.json");
    let fn_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&fn_path).expect("read functions.json"))
            .expect("parse functions.json");
    let fn_table = FunctionTable::load(&fn_path).expect("function table");
    (schema, fn_table, fn_json)
}

#[test]
fn chargen_icon_paths_resolve_menus_prefix_and_honor_overrides_and_sorting() {
    // Direct VFS path resolution: `Menus\...` must NOT double-prefix under `menus\icons\`.
    assert_eq!(
        resolve_icon_vfs_path(r"Menus\BirthSign\Birthsign_The Warrior.dds"),
        r"textures\menus\birthsign\birthsign_the warrior.dds"
    );
    assert_eq!(
        resolve_icon_vfs_path(r"Menus\Level_up\class_creation\class_creation_nightblade.dds"),
        r"textures\menus\level_up\class_creation\class_creation_nightblade.dds"
    );
    assert_eq!(
        resolve_icon_vfs_path(r"weapons\longsword.dds"),
        r"textures\menus\icons\weapons\longsword.dds"
    );

    // Build base + override synthetic plugins with renamed/translated classes & birthsigns.
    let base_clas = [
        tes4_record(
            b"CLAS",
            0x0000_0901,
            &[
                sub(b"EDID", z("SynthZeta")),
                sub(b"FULL", z("Zeta Vanguard")),
                sub(b"ICON", z(r"Menus\Level_up\class_creation\synth_zeta.dds")),
                sub(b"DATA", clas_data(0, true)),
            ],
        ),
        tes4_record(
            b"CLAS",
            0x0000_0902,
            &[
                sub(b"EDID", z("SynthAlpha")),
                sub(b"FULL", z("Alpha Mystic")),
                sub(b"ICON", z(r"Menus\Level_up\class_creation\synth_alpha.dds")),
                sub(b"DATA", clas_data(1, true)),
            ],
        ),
        tes4_record(
            b"CLAS",
            0x0000_0903,
            &[
                sub(b"EDID", z("SynthNoIcon")),
                sub(b"FULL", z("Middle Shadow")),
                sub(b"DATA", clas_data(2, true)),
            ],
        ),
    ]
    .concat();
    let base_bsgn = tes4_record(
        b"BSGN",
        0x0000_0910,
        &[
            sub(b"EDID", z("SynthSign")),
            sub(b"FULL", z("Star of Dawn")),
            sub(b"DESC", z("Original star.")),
            sub(b"ICON", z(r"Menus\BirthSign\orig_star.dds")),
        ],
    );
    let override_clas = tes4_record(
        b"CLAS",
        0x0000_0902,
        &[
            sub(b"EDID", z("SynthAlpha")),
            sub(b"FULL", z("Étoile Arcaniste")),
            sub(b"ICON", z(r"Menus\Level_up\class_creation\mod_arcaniste.dds")),
            sub(b"DATA", clas_data(1, true)),
        ],
    );
    let override_bsgn = tes4_record(
        b"BSGN",
        0x0000_0910,
        &[
            sub(b"EDID", z("SynthSign")),
            sub(b"FULL", z("Signe Modifié")),
            sub(b"DESC", z("Translated star.")),
            sub(b"ICON", z(r"Menus\BirthSign\mod_star.dds")),
        ],
    );

    let p0 = tes4_plugin(
        "Base.esm",
        &[],
        &[tes4_grup(b"CLAS", &base_clas), tes4_grup(b"BSGN", &base_bsgn)],
    );
    let p1 = tes4_plugin(
        "Override.esp",
        &["Base.esm"],
        &[tes4_grup(b"CLAS", &override_clas), tes4_grup(b"BSGN", &override_bsgn)],
    );
    let plugins = [p0, p1];
    let lo = LoadOrder::new(&plugins).expect("lo");
    let (schema, fn_table, fn_json) = oblivion_env();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, fn_table, &fn_json, &refs);
    let world = fnv_sim::World::new(&forms, &refs, SimConfig::default());
    let game = Game::new(&data, world, GameConfig::default());
    let menu = nvf_play::chargen::OblivionChargenMenu::open(
        fnv_game::oblivion_chargen::OblivionMenuKind::ClassMenu,
        &game,
    );

    // Classes sorted alphabetically by winning FULL name.
    let names: Vec<&str> = menu.classes.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["Middle Shadow", "Zeta Vanguard", "Étoile Arcaniste"]);

    // Winning override icon replaced original icon cleanly; missing icon stays None.
    assert_eq!(menu.classes[0].icon, None);
    assert_eq!(
        menu.classes[1].icon.as_deref(),
        Some(r"textures\menus\level_up\class_creation\synth_zeta.dds")
    );
    assert_eq!(
        menu.classes[2].icon.as_deref(),
        Some(r"textures\menus\level_up\class_creation\mod_arcaniste.dds")
    );
    assert_eq!(menu.birthsigns.len(), 1);
    assert_eq!(menu.birthsigns[0].name, "Signe Modifié");
    assert_eq!(
        menu.birthsigns[0].icon.as_deref(),
        Some(r"textures\menus\birthsign\mod_star.dds")
    );

    // Specialization icons derive purely from winning playable CLAS records (no name tables).
    let spec_icons = resolve_specialization_icons(&menu.classes);
    assert_eq!(
        spec_icons[0].as_deref(),
        Some(r"textures\menus\level_up\class_creation\synth_zeta.dds")
    );
    assert_eq!(
        spec_icons[1].as_deref(),
        Some(r"textures\menus\level_up\class_creation\mod_arcaniste.dds")
    );
    assert_eq!(spec_icons[2], None);
}

#[test]
fn chargen_custom_class_subscreens_render_back_ok_and_degrade_safely_when_icon_absent() {
    let mut world = World::new();
    world.init_resource::<OblivionBsaAssets>();
    world.init_resource::<Assets<Image>>();
    let kit = OblivionUiKit::default();
    let bsa = OblivionBsaAssets::default();

    // Missing icon must NOT panic or fabricate a placeholder box.
    let class_no_icon = nvf_play::chargen::OblivionClassEntry {
        form_id: Some(FormId(0x9001)),
        name: "Wanderer".into(),
        icon: None,
        specialization: OblivionSpecialization::Combat,
        favored_attributes: [OblivionAttribute::Strength, OblivionAttribute::Endurance],
        major_skills: OblivionSkill::ALL[..7].try_into().unwrap(),
    };
    let view = ChargenCardView {
        selected_class_details: Some(class_no_icon),
        classes: vec!["Wanderer".into()],
        birthsigns: vec!["Unnamed Star".into()],
        sign_icon: None,
        specialization_icons: [None, None, None],
        ..Default::default()
    };

    for page in ["Class", "Birthsign", "class_spec", "class_attributes", "class_skills"] {
        let root = world
            .commands()
            .spawn(Node::default())
            .with_children(|p| {
                spawn_chargen_panel_for_kind_bsa(p, &kit, &bsa, &view, Some(page));
            })
            .id();
        world.flush();
        if page.starts_with("class_") {
            let actions: Vec<CardAction> = world.query::<&CardAction>().iter(&world).copied().collect();
            assert!(
                actions.iter().any(|a| matches!(a, CardAction::Back)),
                "{page} must include Back control"
            );
            assert!(
                actions.iter().any(|a| matches!(a, CardAction::Accept)),
                "{page} must include Ok control"
            );
        }
        world.despawn(root);
    }

    // Draft illustration path degrades cleanly on missing spec icon and resolves attribute/skill art.
    let mut draft = nvf_play::chargen::ClassDraft::default();
    assert_eq!(chargen_draft_illustration_path(&view, &draft), None);
    draft.page = 1;
    assert!(chargen_draft_illustration_path(&view, &draft)
        .is_some_and(|p| p.contains("attributes_icon_large_")));
    draft.page = 2;
    assert!(chargen_draft_illustration_path(&view, &draft)
        .is_some_and(|p| p.contains("load_image_")));
}

#[test]
fn interior_local_map_filters_exterior_markers_and_exterior_door_labels() {
    let pins = vec![
        MapMarkerPin {
            name: "Exterior Town".into(),
            kind: 1,
            u: 0.4,
            v: 0.4,
            discovered: true,
        },
        MapMarkerPin {
            name: "Exterior Region".into(),
            kind: 2,
            u: 0.6,
            v: 0.5,
            discovered: true,
        },
    ];
    // Interior Local Map must show ZERO exterior world markers.
    assert!(map_markers_for_view(true, true, &pins).is_empty());
    // World Map still shows world markers even when opened from inside an interior.
    assert_eq!(map_markers_for_view(true, false, &pins).len(), 2);
    // Exterior Local Map / World Map keeps markers.
    assert_eq!(map_markers_for_view(false, true, &pins).len(), 2);

    // Interior exit doors leading outside suppress permanent exterior-region name badges,
    // while interior-to-interior doors keep their labels.
    assert!(!show_local_door_label(true, true));
    assert!(show_local_door_label(true, false));
    assert!(show_local_door_label(false, true));
}

#[test]
fn faction_display_name_reads_winning_fact_full_and_honors_overrides_and_empty_fallback() {
    let base_facts = [
        tes4_record(
            b"FACT",
            0x0002_0813,
            &[sub(b"EDID", z("SynthGuild")), sub(b"FULL", z("Order of the Synth"))],
        ),
        tes4_record(
            b"FACT",
            0x0002_0814,
            &[sub(b"EDID", z("NamelessGuild"))], // genuinely absent FULL
        ),
    ]
    .concat();
    let override_fact = tes4_record(
        b"FACT",
        0x0002_0813,
        &[sub(b"EDID", z("SynthGuild")), sub(b"FULL", z("Guilde Traduite"))],
    );

    // Base plugin: resolves FACT.FULL without needing SimState.
    let (schema0, fn_table0, fn_json0) = oblivion_env();
    let p0_only = [tes4_plugin("Base.esm", &[], &[tes4_grup(b"FACT", &base_facts)])];
    let lo0 = LoadOrder::new(&p0_only).expect("lo0");
    let refs0 = RefTable::build(&lo0, &schema0);
    let g0 = GameData::build(&lo0, &schema0, fn_table0, &fn_json0, &refs0);
    assert_eq!(
        resolve_faction_display_name(&g0, None, FormId(0x0002_0813)),
        "Order of the Synth"
    );
    // Absent FULL falls back honestly to raw FormID.
    assert_eq!(
        resolve_faction_display_name(&g0, None, FormId(0x0002_0814)),
        "Faction 00020814"
    );

    // Winning override / translation replaces FACT.FULL cleanly.
    let (schema1, fn_table1, fn_json1) = oblivion_env();
    let p0 = tes4_plugin("Base.esm", &[], &[tes4_grup(b"FACT", &base_facts)]);
    let p1 = tes4_plugin("Trans.esp", &["Base.esm"], &[tes4_grup(b"FACT", &override_fact)]);
    let plugins1 = [p0, p1];
    let lo1 = LoadOrder::new(&plugins1).expect("lo1");
    let refs1 = RefTable::build(&lo1, &schema1);
    let g1 = GameData::build(&lo1, &schema1, fn_table1, &fn_json1, &refs1);
    assert_eq!(
        resolve_faction_display_name(&g1, None, FormId(0x0002_0813)),
        "Guilde Traduite"
    );
}

#[test]
fn classic_book_header_hint_clears_top_clasp_and_reserves_non_overlapping_row() {
    let hint = crate::oblivion_menu::classic_header_hint_node();
    assert_eq!(hint.flex_shrink, 0.0);
    assert!(matches!(hint.min_height, Val::Px(h) if h >= 22.0));
    assert!(matches!(hint.padding.right, Val::Px(r) if r <= 20.0));
    assert!(matches!(hint.padding.bottom, Val::Px(b) if b >= 8.0));
    assert!(matches!(hint.margin.bottom, Val::Px(m) if m >= 4.0));
}
