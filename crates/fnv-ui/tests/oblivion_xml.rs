//! Clean-room unit and empirical BSA integration tests for TES4 Oblivion Menu XML
//! (`fnv_ui::oblivion_xml`).
//!
//! Empirical BSA tests run when `NVF_OBLIVION_DATA` points to an Oblivion `Data` (or parent)
//! directory containing `Oblivion - Misc.bsa`.

use fnv_ui::oblivion_xml::{
    element_code, entity_value, resolve_include_path, resolve_menu_path, MemOblivionXmlSource,
    OblivionMenuTree, OblivionObjectKind, OblivionStringsTable, OblivionTraitValue,
    OblivionXmlSource, OBLIVION_FALSE, OBLIVION_STRINGS_XML, OBLIVION_TRUE,
};
use fnv_vfs::Vfs;
use std::path::PathBuf;

fn oblivion_data_dir() -> Option<PathBuf> {
    let root = std::env::var("NVF_OBLIVION_DATA").ok()?;
    let p = PathBuf::from(root);
    let data = p.join("Data");
    if data.is_dir() {
        Some(data)
    } else if p.is_dir() {
        Some(p)
    } else {
        None
    }
}

struct VfsXmlSource<'a>(&'a Vfs);

impl OblivionXmlSource for VfsXmlSource<'_> {
    fn read_xml(&self, normalized_path: &str) -> Option<Vec<u8>> {
        self.0.read(normalized_path)?.ok()
    }
}

#[test]
fn element_codes_entities_and_paths_match_uesp_spec() {
    assert_eq!(element_code("rect"), Some(0x0385));
    assert_eq!(element_code("image"), Some(0x0386));
    assert_eq!(element_code("text"), Some(0x0387));
    assert_eq!(element_code("nif"), Some(0x0388));
    assert_eq!(element_code("3d"), Some(0x0388));
    assert_eq!(element_code("menu"), Some(0x0389));
    assert_eq!(element_code("template"), Some(0x03E7));
    assert_eq!(element_code("copy"), Some(0x07D1));
    assert_eq!(element_code("onlyif"), Some(0x07E5));
    assert_eq!(element_code("onlyifnot"), Some(0x07E6));
    assert_eq!(element_code("user0"), Some(0x0FAE));
    assert_eq!(element_code("user25"), Some(0x0FC7));

    // TES4 boolean entities: &false; = 1, &true; = 2.
    assert_eq!(entity_value("false"), Some(1));
    assert_eq!(entity_value("true"), Some(2));
    assert_eq!(entity_value("left"), Some(1));
    assert_eq!(entity_value("center"), Some(2));
    assert_eq!(entity_value("right"), Some(4));
    assert_eq!(entity_value("InventoryMenu"), Some(0x03EA));
    assert_eq!(entity_value("HUDMainMenu"), Some(0x03EC));
    assert_eq!(entity_value("LockPickMenu"), Some(0x03F6));
    assert_eq!(entity_value("RechargeMenu"), Some(0x0419));
    assert_eq!(entity_value("does_not_stack"), Some(0x1778));

    assert_eq!(resolve_menu_path("main/hud_main_menu.xml"), "menus\\main\\hud_main_menu.xml");
    assert_eq!(resolve_menu_path("menus\\book_menu.xml"), "menus\\book_menu.xml");
    assert_eq!(resolve_include_path("button_floating.xml"), "menus\\prefabs\\button_floating.xml");
    assert_eq!(resolve_include_path("prefabs/fill_bar.xml"), "menus\\prefabs\\fill_bar.xml");
}

#[test]
fn operators_booleans_user_traits_and_indexed_copy_evaluate_per_spec() {
    let mut src = MemOblivionXmlSource::new();
    src.insert(
        OBLIVION_STRINGS_XML,
        br#"<rect name="Strings"><_exit> Exit </_exit><_take> Take </_take></rect>"#.to_vec(),
    );
    src.insert(
        "menus\\prefabs\\test_btn.xml",
        br#"
        <image name="inc_btn">
            <x> <copy src="parent()" trait="x"/> <add> 12 </add> </x>
            <string> <copy src="strings()" trait="_exit"/> </string>
        </image>
        "#
        .to_vec(),
    );

    let xml = r#"
    <menu name="TestMenu">
        <class> &InventoryMenu; </class>
        <user0> 10 </user0>
        <user1> 4 </user1>
        <user2> &true; </user2>
        <user3> &false; </user3>
        <user25> 99 </user25>

        <rect name="box">
            <x> 100 </x>
            <width>
                <copy src="parent()" trait="user0"/>
                <add>
                    <copy src="parent()" trait="user1"/>
                    <mul> 5 </mul>
                </add>
                <sub> 6 </sub>
                <div> 2 </div>
            </width>
            <height>
                <copy> 50 </copy>
                <onlyif src="parent()" trait="user2"/>
            </height>
            <alpha>
                <copy> 255 </copy>
                <onlyifnot src="parent()" trait="user2"/>
            </alpha>
            <depth>
                <copy> 7 </copy>
                <onlyifnot src="parent()" trait="user3"/>
            </depth>
            <visible>
                <copy src="parent()" trait="user0"/>
                <gt> 5 </gt>
            </visible>
            <_gte_ok> <copy> 10 </copy> <gte> 10 </gte> </_gte_ok>
            <_lt_ok> <copy> 3 </copy> <lt> 4 </lt> </_lt_ok>
            <_lte_fail> <copy> 5 </copy> <lte> 4 </lte> </_lte_fail>
            <_eq_ok> <copy> 10 </copy> <eq src="parent()" trait="user0"/> </_eq_ok>
            <_neq_ok> <copy> 10 </copy> <neq> 9 </neq> </_neq_ok>

            <include src="test_btn.xml"/>
        </rect>

        <image name="fruit">
            <user0> 2 </user0>
            <_srcfile_1> icons\apple.dds </_srcfile_1>
            <_srcfile_2> icons\pear.dds </_srcfile_2>
            <_srcfile_3> icons\banana.dds </_srcfile_3>
            <filename>
                <copy src="me()" trait="user0"/>
                <copy src="me()" trait="_srcfile_"/>
            </filename>
        </image>

        <nif name="Gradient_25">
            <filename> menus\persuasion\gradient.nif </filename>
            <depth3d> 1 </depth3d>
        </nif>

        <template name="row_tpl">
            <text name="row_label">
                <string> <copy src="strings()" trait="_take"/> </string>
                <x> <copy src="parent()" trait="x"/> </x>
            </text>
        </template>
    </menu>
    "#;

    let mut tree = OblivionMenuTree::parse_with_source(xml, &src);
    assert_eq!(tree.includes_resolved, vec!["menus\\prefabs\\test_btn.xml"]);
    assert!(tree.missing_includes.is_empty());

    let root = tree.menu_root().expect("menu root");
    assert_eq!(root.kind, OblivionObjectKind::Menu);
    assert_eq!(root.trait_num("class"), Some(f64::from(0x03EAu16)));
    assert_eq!(root.user_trait(0), Some(&OblivionTraitValue::Num(10.0)));
    assert_eq!(root.user_trait(25), Some(&OblivionTraitValue::Num(99.0)));

    let box_id = tree.find_by_name("box").expect("box tile");
    let bx = tree.tile(box_id).expect("box");
    // ((10 + (4 * 5)) - 6) / 2 = (30 - 6) / 2 = 12
    assert_eq!(bx.trait_num("width"), Some(12.0));
    // onlyif(&true;) -> keeps 50
    assert_eq!(bx.trait_num("height"), Some(50.0));
    // onlyifnot(&true;) -> 0
    assert_eq!(bx.trait_num("alpha"), Some(0.0));
    // onlyifnot(&false;) -> keeps 7
    assert_eq!(bx.trait_num("depth"), Some(7.0));
    // comparisons return TES4 &true; (2.0) / &false; (1.0)
    assert_eq!(bx.trait_num("visible"), Some(OBLIVION_TRUE));
    assert_eq!(bx.trait_num("_gte_ok"), Some(OBLIVION_TRUE));
    assert_eq!(bx.trait_num("_lt_ok"), Some(OBLIVION_TRUE));
    assert_eq!(bx.trait_num("_lte_fail"), Some(OBLIVION_FALSE));
    assert_eq!(bx.trait_num("_eq_ok"), Some(OBLIVION_TRUE));
    assert_eq!(bx.trait_num("_neq_ok"), Some(OBLIVION_TRUE));

    // Included prefab evaluated against parent() and strings()
    let inc_id = tree.find_by_name("inc_btn").expect("included button");
    let inc = tree.tile(inc_id).expect("inc_btn");
    assert_eq!(inc.trait_num("x"), Some(112.0));
    assert_eq!(inc.trait_str("string").as_deref(), Some("Exit"));

    // Indexed <copy> mechanic: user0=2 + trait="_srcfile_" -> _srcfile_2
    let fruit_id = tree.find_by_name("fruit").expect("fruit");
    assert_eq!(tree.tile(fruit_id).and_then(|t| t.trait_str("filename")).as_deref(), Some("icons\\pear.dds"));
    // Changing user0 to 3 dynamically switches to _srcfile_3!
    tree.set_trait(fruit_id, "user0", OblivionTraitValue::Num(3.0));
    assert_eq!(tree.tile(fruit_id).and_then(|t| t.trait_str("filename")).as_deref(), Some("icons\\banana.dds"));

    // <nif> tile parsed cleanly
    let nif_id = tree.find_by_name("Gradient_25").expect("nif tile");
    assert_eq!(tree.tile(nif_id).map(|t| t.kind), Some(OblivionObjectKind::Nif));

    // <template> instantiation
    let added = tree.instantiate_template("row_tpl", box_id, &src);
    assert_eq!(added.len(), 1);
    let row = tree.tile(added[0]).expect("instantiated row");
    assert_eq!(row.kind, OblivionObjectKind::Text);
    assert_eq!(row.trait_num("x"), Some(100.0));
    assert_eq!(row.trait_str("string").as_deref(), Some("Take"));
}

#[test]
fn cyclic_includes_do_not_infinite_loop() {
    let mut src = MemOblivionXmlSource::new();
    src.insert("menus\\prefabs\\a.xml", br#"<rect name="a"><include src="b.xml"/></rect>"#.to_vec());
    src.insert("menus\\prefabs\\b.xml", br#"<rect name="b"><include src="a.xml"/></rect>"#.to_vec());
    let tree = OblivionMenuTree::parse_with_source(
        r#"<menu name="Cycle"><include src="a.xml"/></menu>"#,
        &src,
    );
    assert!(tree.find_by_name("a").is_some());
    assert!(tree.find_by_name("b").is_some());
    assert!(tree.warnings.iter().any(|w| w.contains("cyclic <include>")));
}

#[test]
fn parses_all_real_vanilla_oblivion_misc_bsa_xml_menus() {
    let Some(data_dir) = oblivion_data_dir() else {
        eprintln!("skipping parses_all_real_vanilla_oblivion_misc_bsa_xml_menus (NVF_OBLIVION_DATA unset)");
        return;
    };
    let vfs = Vfs::open(&data_dir, &["Oblivion - Misc.bsa".to_string()]).expect("open Oblivion - Misc.bsa");
    let source = VfsXmlSource(&vfs);

    // Verify strings.xml loads cleanly.
    let strings = OblivionStringsTable::load(&source);
    assert!(strings.len() > 50, "expected >50 entries in menus\\strings.xml, got {}", strings.len());
    assert_eq!(strings.get("_exit"), Some("Exit"));

    let xml_paths = vfs.paths(|p| p.starts_with("menus\\") && p.ends_with(".xml"));
    assert!(xml_paths.len() >= 80, "expected >=80 XML files in Oblivion - Misc.bsa, got {}", xml_paths.len());

    let mut parsed_count = 0usize;
    let mut total_tiles = 0usize;
    let mut total_includes = 0usize;
    let mut total_templates = 0usize;
    for path in &xml_paths {
        let tree = OblivionMenuTree::load_menu(path, &source)
            .unwrap_or_else(|| panic!("failed to read {path} from Oblivion - Misc.bsa"));
        parsed_count += 1;
        total_tiles += tree.tiles.len();
        total_includes += tree.includes_resolved.len();
        total_templates += tree.templates.len();
        // Every evaluated numeric trait must be finite (no NaN/Inf).
        for tile in &tree.tiles {
            for prop in tile.properties.values() {
                if let OblivionTraitValue::Num(n) = prop.evaluated {
                    assert!(n.is_finite(), "non-finite value in {path} tile={} prop={}", tile.name, prop.name);
                }
            }
        }
    }
    assert_eq!(parsed_count, xml_paths.len());
    assert!(total_tiles > 1000, "expected >1000 tiles across all menus, got {total_tiles}");
    assert!(total_includes > 150, "expected >150 resolved includes across all menus, got {total_includes}");
    assert!(total_templates > 30, "expected >30 templates across all menus, got {total_templates}");

    // Spot-check key vanilla Oblivion menus.
    let hud = OblivionMenuTree::load_menu("menus\\main\\hud_main_menu.xml", &source).expect("hud_main_menu.xml");
    assert_eq!(hud.menu_root().and_then(|r| r.trait_num("class")), Some(f64::from(0x03ECu16)));
    assert!(hud.missing_includes.is_empty(), "hud missing includes: {:?}", hud.missing_includes);

    let inv = OblivionMenuTree::load_menu("menus\\main\\inventory_menu.xml", &source).expect("inventory_menu.xml");
    assert_eq!(inv.menu_root().and_then(|r| r.trait_num("class")), Some(f64::from(0x03EAu16)));
    assert!(inv.missing_includes.is_empty());

    let persuasion = OblivionMenuTree::load_menu("menus\\dialog\\persuasion_menu.xml", &source).expect("persuasion_menu.xml");
    assert!(
        persuasion.tiles.iter().any(|t| t.kind == OblivionObjectKind::Nif),
        "expected <nif> tiles in menus\\dialog\\persuasion_menu.xml"
    );

    let lockpick = OblivionMenuTree::load_menu("menus\\lockpick_menu.xml", &source).expect("lockpick_menu.xml");
    assert_eq!(lockpick.menu_root().and_then(|r| r.trait_num("class")), Some(f64::from(0x03F6u16)));

    eprintln!(
        "=== Oblivion XML Misc.bsa Verification === files={} tiles={} includes={} templates={} strings={}",
        parsed_count,
        total_tiles,
        total_includes,
        total_templates,
        strings.len()
    );
}
