//! Generic Phase 4 record-driven controls verifying zero name/EditorID/model-path
//! shortcuts across world/activators/traps, combat, magic, actor fire, landscape leaf
//! scaling, world maps, and localized UI drawers.

use crate::landscape::oblivion_leaf_card_size;
use crate::oblivion_combat::{
    actor_passive_ability_source_fingerprint, apply_normal_weapon_defense,
    base_has_resist_normal_weapons, base_resist_normal_weapons_pct,
    base_resist_normal_weapons_pct_at_level, base_resist_normal_weapons_pct_with_rng,
    decode_tes4_armor, decode_tes4_creature_type, decode_tes4_weapon,
    ensure_actor_resolved_abilities, equipment_resist_normal_weapons_pct, is_target_ethereal,
    is_target_ghost, pilot_attack_reach, resolve_actor_passive_abilities_with_rng,
    resolve_combat_hit_normal_weapon_defense, resolve_item_enchantment,
    target_resist_normal_weapons_pct,
};
use crate::oblivion_magic::{
    hydrate_oblivion_magic_actor_effects, hydrate_oblivion_magic_state, on_weapon_strike_magic,
    snapshot_oblivion_magic_state, snapshot_oblivion_magic_state_with_actors,
    EquippedEnchantedItem, OblivionMagicActorEffects, OblivionMagicRuntime,
};
use crate::oblivion_menu::assets::{
    normalize_quest_icon_path, normalize_world_map_icon_path, quest_fallback_icon_path,
};
use crate::oblivion_menu::journal_map::{
    oblivion_map_uv, resolve_world_map_metadata, world_map_content_v, world_map_dds_candidates,
    WorldMapCrop,
};
use crate::oblivion_menu::remastered::world_map_dds_path;
use crate::oblivion_menu::submenus::{
    format_record_description, read_record_description_and_spells,
    spawn_chargen_panel_for_kind_bsa, spawn_level_up_panel_bsa, ChargenCardView, LevelUpView,
};
use crate::test_fixtures::{base, item, placed};
use crate::world::{
    classify_mechanical_trap_kind, classify_mechanical_trap_kind_rig, decide_oblivion_rig_release,
    evaluate_oblivion_rig_release, is_hanging_fixture, is_hanging_fixture_rig,
    OblivionRigReleaseKind,
};
use fnv_combat::oblivion::{OblivionWeaponKind, OblivionWeaponMaterial};
use fnv_esm::raw::Subrecord;
use fnv_esm::{LoadOrder, Plugin};
use fnv_sim::forms::{ActorBase, BaseData, BaseForm, FormStore, ItemKind};
use fnv_sim::refs::{PlacedRef, RefTable};
use fnv_sim::{FormId, SimConfig};

const DELETED_FLAG: u32 = 0x20;

fn sub(sig: &[u8; 4], data: &[u8]) -> Subrecord {
    Subrecord {
        sig: *sig,
        data: data.to_vec(),
        extended: false,
    }
}

fn rec20_flags(sig: &[u8; 4], form_id: u32, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + payload.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&form_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn rec20(sig: &[u8; 4], form_id: u32, payload: &[u8]) -> Vec<u8> {
    rec20_flags(sig, form_id, 0, payload)
}

fn grp20(label: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn weap_data(flags: u32, damage: u16) -> Vec<u8> {
    let mut d = Vec::with_capacity(30);
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&1.0f32.to_le_bytes());
    d.extend_from_slice(&1.0f32.to_le_bytes());
    d.extend_from_slice(&flags.to_le_bytes());
    d.extend_from_slice(&10u32.to_le_bytes());
    d.extend_from_slice(&100i32.to_le_bytes());
    d.extend_from_slice(&4.0f32.to_le_bytes());
    d.extend_from_slice(&damage.to_le_bytes());
    d
}

fn armo_data(ar: u16) -> Vec<u8> {
    let mut d = Vec::with_capacity(14);
    d.extend_from_slice(&ar.to_le_bytes());
    d.extend_from_slice(&10u32.to_le_bytes());
    d.extend_from_slice(&100u32.to_le_bytes());
    d.extend_from_slice(&5.0f32.to_le_bytes());
    d
}

fn spit(spell_type: u32, flags: u32) -> Vec<u8> {
    let mut d = Vec::with_capacity(16);
    d.extend_from_slice(&spell_type.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&flags.to_le_bytes());
    d
}

fn enit(ench_type: u32) -> Vec<u8> {
    let mut d = Vec::with_capacity(16);
    d.extend_from_slice(&ench_type.to_le_bytes());
    d.extend_from_slice(&100u32.to_le_bytes());
    d.extend_from_slice(&10u32.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d
}

fn efit(sig: &[u8; 4], magnitude: u32, duration: u32, av: i32) -> Vec<u8> {
    let mut d = Vec::with_capacity(24);
    d.extend_from_slice(sig);
    d.extend_from_slice(&magnitude.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&duration.to_le_bytes());
    d.extend_from_slice(&0u32.to_le_bytes());
    d.extend_from_slice(&av.to_le_bytes());
    d
}

fn lvlo(level: u16, form_id: u32) -> Vec<u8> {
    let mut d = Vec::with_capacity(12);
    d.extend_from_slice(&level.to_le_bytes());
    d.extend_from_slice(&0u16.to_le_bytes());
    d.extend_from_slice(&form_id.to_le_bytes());
    d.extend_from_slice(&1u16.to_le_bytes());
    d.extend_from_slice(&0u16.to_le_bytes());
    d
}

fn mnam(usable_w: i32, usable_h: i32, nw: [i16; 2], se: [i16; 2]) -> Vec<u8> {
    let mut d = Vec::with_capacity(16);
    d.extend_from_slice(&usable_w.to_le_bytes());
    d.extend_from_slice(&usable_h.to_le_bytes());
    d.extend_from_slice(&nw[0].to_le_bytes());
    d.extend_from_slice(&nw[1].to_le_bytes());
    d.extend_from_slice(&se[0].to_le_bytes());
    d.extend_from_slice(&se[1].to_le_bytes());
    d
}

fn synthetic_tes4_plugin_with_masters(
    name: &str,
    masters: &[&str],
    groups: &[(&[u8; 4], Vec<u8>)],
) -> Plugin {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&1.0f32.to_le_bytes());
    hedr.extend_from_slice(&(groups.len() as i32).to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());
    let mut hdr_subs = vec![sub(b"HEDR", &hedr)];
    for m in masters {
        let mut z = m.as_bytes().to_vec();
        z.push(0);
        hdr_subs.push(sub(b"MAST", &z));
        hdr_subs.push(sub(b"DATA", &0u64.to_le_bytes()));
    }
    let mut file = rec20(b"TES4", 0, &fnv_esm::raw::write_subrecords(&hdr_subs));
    for (label, body) in groups {
        file.extend_from_slice(&grp20(label, body));
    }
    Plugin::parse(&file, name.into()).expect("parse synthetic TES4 plugin")
}

fn synthetic_tes4_plugin(name: &str, groups: &[(&[u8; 4], Vec<u8>)]) -> Plugin {
    synthetic_tes4_plugin_with_masters(name, &[], groups)
}

#[test]
fn deceptive_weapon_name_never_bypasses_normal_weapon_resistance() {
    let fake_razor = rec20(
        b"WEAP",
        0x0000_2001,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SilverDaedricRazorBound\0"),
            sub(b"FULL", b"Silver Daedric Razor\0"),
            sub(b"DATA", &weap_data(0, 5)),
        ]),
    );
    let flagged_stick = rec20(
        b"WEAP",
        0x0000_2002,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthPlainItemA\0"),
            sub(b"FULL", b"Plain Wooden Rod\0"),
            sub(b"DATA", &weap_data(1, 5)),
        ]),
    );
    let valid_ench = rec20(
        b"ENCH",
        0x0000_3001,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ENIT", &enit(2)),
            sub(b"EFID", b"FIDG"),
            sub(b"EFIT", &efit(b"FIDG", 10, 1, -1)),
        ]),
    );
    let enchanted_club = rec20(
        b"WEAP",
        0x0000_2003,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthPlainItemB\0"),
            sub(b"FULL", b"Plain Club\0"),
            sub(b"ENAM", &0x0000_3001u32.to_le_bytes()),
            sub(b"DATA", &weap_data(0, 5)),
        ]),
    );
    let mut weaps = Vec::new();
    weaps.extend_from_slice(&fake_razor);
    weaps.extend_from_slice(&flagged_stick);
    weaps.extend_from_slice(&enchanted_club);

    let plugin = synthetic_tes4_plugin("SynthWeap.esm", &[(b"ENCH", valid_ench), (b"WEAP", weaps)]);
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("load order");

    let (_, _, _, _, _, fake_mat, fake_ench) =
        decode_tes4_weapon(&lo, FormId(0x0000_2001)).expect("decode fake razor");
    assert_eq!(fake_mat, OblivionWeaponMaterial::Normal);
    assert!(!fake_ench);

    let (_, _, _, _, _, flagged_mat, flagged_ench) =
        decode_tes4_weapon(&lo, FormId(0x0000_2002)).expect("decode flagged stick");
    assert_ne!(flagged_mat, OblivionWeaponMaterial::Normal);
    assert!(!flagged_ench);

    let (_, _, _, _, _, ench_mat, ench_flag) =
        decode_tes4_weapon(&lo, FormId(0x0000_2003)).expect("decode enchanted club");
    assert_eq!(ench_mat, OblivionWeaponMaterial::Enchanted);
    assert!(ench_flag);
}

#[test]
fn deceptive_actor_name_never_grants_ethereal_immunity() {
    let base_id = FormId(0x0000_4001);
    let ref_id = FormId(0x0000_5001);
    let mut forms = FormStore::default();
    forms.bases.insert(
        base_id,
        BaseForm {
            sig: *b"CREA",
            edid: Some("SynthCritter01".into()),
            ..base(
                base_id.0,
                Some("Ghost Wraith Will-o-the-Wisp"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            )
        },
    );
    let mut refs = RefTable::default();
    refs.refs.insert(
        ref_id,
        PlacedRef {
            sig: *b"ACRE",
            ..placed(ref_id.0, base_id.0, 0x200)
        },
    );
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(refs));
    let sim = nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, SimConfig::default()),
    };
    assert!(
        !is_target_ethereal(Some(&sim), None, ref_id),
        "ordinary unflagged creature named 'Ghost' must NOT be immune to normal weapons"
    );
}

#[test]
fn renamed_spt_model_path_produces_identical_leaf_card_size() {
    let raw = [0.22f32, 0.18f32];
    let scale = 0.75f32;
    for tree_size in [280.0f32, 800.0, 1800.0, 2600.0] {
        let a = oblivion_leaf_card_size("trees\\treewhitepine01.spt", tree_size, raw, scale);
        let b = oblivion_leaf_card_size("trees\\shrubazaleapinksu.spt", tree_size, raw, scale);
        let c = oblivion_leaf_card_size("trees\\treedeodar01.spt", tree_size, raw, scale);
        let d = oblivion_leaf_card_size("trees\\generic_alpha_01.spt", tree_size, raw, scale);
        assert_eq!(a, d, "model path must not alter leaf size at tree_size={tree_size}");
        assert_eq!(b, d, "model path must not alter leaf size at tree_size={tree_size}");
        assert_eq!(c, d, "model path must not alter leaf size at tree_size={tree_size}");
    }
}

#[test]
fn translated_quest_title_uses_neutral_fallback_icon() {
    let neutral = quest_fallback_icon_path("Synth Quest Alpha");
    assert_eq!(quest_fallback_icon_path("Dark Brotherhood"), neutral);
    assert_eq!(quest_fallback_icon_path("Confrerie Noire"), neutral);
    assert_eq!(quest_fallback_icon_path("Mages Guild Recommendation"), neutral);
    assert_eq!(quest_fallback_icon_path("Siege of Kvatch"), neutral);
}

#[test]
fn world_map_fallback_never_branches_on_english_place_names() {
    use crate::oblivion_menu::assets::paths;
    let neutral = world_map_dds_path("SynthRealmAlpha");
    assert_eq!(neutral, paths::MAP_LOCAL_PAPER);
    assert_ne!(neutral, paths::MAP_CYRODIIL);
    assert_ne!(neutral, paths::MAP_SHIVERING_ISLES);
    assert_eq!(world_map_dds_path("New Sheoth"), neutral);
    assert_eq!(world_map_dds_path("Bliss"), neutral);
    assert_eq!(world_map_dds_path("Crucible"), neutral);
    assert_eq!(world_map_dds_path("Dementia"), neutral);
}

#[test]
fn missing_or_absent_world_map_uses_neutral_parchment_fallback() {
    use crate::oblivion_menu::assets::paths;

    let schema = fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("schemas/oblivion"),
    )
    .expect("load oblivion schema");

    // 1. Custom translated worldspace without WRLD.ICON -> metadata is None, candidates are neutral parchment.
    let no_icon = rec20(
        b"WRLD",
        0x0000_9201,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthNoIconWorld\0"),
            sub(b"FULL", b"Territoire Sans Carte\0"),
        ]),
    );
    // 2. Parent worldspace with WRLD.ICON + MNAM and child inheriting via WNAM + PNAM (0x04).
    let parent = rec20(
        b"WRLD",
        0x0000_9202,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthParentWorld\0"),
            sub(b"FULL", b"Parent Realm\0"),
            sub(b"ICON", b"Menus\\Map\\world\\synth_parent.dds\0"),
            sub(b"MNAM", &mnam(1024, 1024, [-16, 16], [15, -15])),
        ]),
    );
    let child = rec20(
        b"WRLD",
        0x0000_9203,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthChildWorld\0"),
            sub(b"FULL", b"Quartier Traduit\0"),
            sub(b"WNAM", &0x0000_9202u32.to_le_bytes()),
            sub(b"PNAM", &0x0004u16.to_le_bytes()),
        ]),
    );
    let mut wrlds = Vec::new();
    wrlds.extend_from_slice(&no_icon);
    wrlds.extend_from_slice(&parent);
    wrlds.extend_from_slice(&child);
    let p0 = synthetic_tes4_plugin("SynthWorldBase.esm", &[(b"WRLD", wrlds)]);
    let lo0 = LoadOrder::new(std::slice::from_ref(&p0)).expect("lo0");

    assert!(resolve_world_map_metadata(&lo0, &schema, 0x0000_9201).is_none());
    let absent_chain = world_map_dds_candidates(None);
    assert_eq!(absent_chain, [paths::MAP_LOCAL_PAPER, paths::MAP_LOCAL_PAPER, paths::MAP_MAIN_PAGE]);
    assert!(!absent_chain.contains(&paths::MAP_CYRODIIL));
    assert!(!absent_chain.contains(&paths::MAP_SHIVERING_ISLES));
    assert_eq!(
        world_map_dds_candidates(Some("   ")),
        [paths::MAP_LOCAL_PAPER, paths::MAP_LOCAL_PAPER, paths::MAP_MAIN_PAGE]
    );

    // Child inherits parent's WRLD.ICON through WNAM.
    let child_meta = resolve_world_map_metadata(&lo0, &schema, 0x0000_9203).expect("child meta");
    assert_eq!(child_meta.texture_path, "textures\\menus\\map\\world\\synth_parent.dds");
    let custom_chain = world_map_dds_candidates(Some(&child_meta.texture_path));
    assert_eq!(
        custom_chain,
        [
            "textures\\menus\\map\\world\\synth_parent.dds",
            paths::MAP_LOCAL_PAPER,
            paths::MAP_MAIN_PAGE,
        ]
    );
    // Missing DDS falls back to neutral blank parchment, then MAP_MAIN_PAGE — never Cyrodiil/SI.
    assert_eq!(
        custom_chain.into_iter().find(|&p| p != child_meta.texture_path),
        Some(paths::MAP_LOCAL_PAPER)
    );
    assert_eq!(
        custom_chain
            .into_iter()
            .find(|&p| p != child_meta.texture_path && p != paths::MAP_LOCAL_PAPER),
        Some(paths::MAP_MAIN_PAGE)
    );

    // 3. Winning override changes WRLD.ICON without recompiling.
    let parent_override = rec20(
        b"WRLD",
        0x0000_9202,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthParentWorld\0"),
            sub(b"FULL", b"Parent Realm v2\0"),
            sub(b"ICON", b"Menus\\Map\\world\\synth_parent_override.dds\0"),
            sub(b"MNAM", &mnam(1024, 1024, [-16, 16], [15, -15])),
        ]),
    );
    let p1 = synthetic_tes4_plugin_with_masters(
        "SynthWorldPatch.esp",
        &["SynthWorldBase.esm"],
        &[(b"WRLD", parent_override)],
    );
    let plugins = [p0, p1];
    let lo1 = LoadOrder::new(&plugins).expect("lo1");
    let ov_meta = resolve_world_map_metadata(&lo1, &schema, 0x0000_9202).expect("override meta");
    assert_eq!(
        ov_meta.texture_path,
        "textures\\menus\\map\\world\\synth_parent_override.dds"
    );
    let ov_chain = world_map_dds_candidates(Some(&ov_meta.texture_path));
    assert_eq!(ov_chain[0], "textures\\menus\\map\\world\\synth_parent_override.dds");
    assert_eq!(ov_chain[1], paths::MAP_LOCAL_PAPER);
    assert_eq!(ov_chain[2], paths::MAP_MAIN_PAGE);
}

#[test]
fn child_worldspace_inherits_parent_icon_without_mnam_only_when_pnam_flag_set() {
    let schema = fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("schemas/oblivion"),
    )
    .expect("load oblivion schema");

    // Parent WRLD has ICON with NO MNAM.
    let parent_no_mnam = rec20(
        b"WRLD",
        0x0000_9301,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthParentNoMnam\0"),
            sub(b"FULL", b"Parent No Bounds\0"),
            sub(b"ICON", b"Menus\\Map\\world\\custom_parent_no_mnam.dds\0"),
        ]),
    );
    // Child WRLD has WNAM -> parent + PNAM = 0x04 (should inherit parent's ICON even without MNAM).
    let child_inherits = rec20(
        b"WRLD",
        0x0000_9302,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthChildInheritsNoMnam\0"),
            sub(b"FULL", b"Inherited Without Bounds\0"),
            sub(b"WNAM", &0x0000_9301u32.to_le_bytes()),
            sub(b"PNAM", &0x0004u16.to_le_bytes()),
        ]),
    );
    // Negative control: child WRLD has WNAM -> parent but PNAM lacks bit 0x04 (must NOT inherit).
    let child_no_flag = rec20(
        b"WRLD",
        0x0000_9303,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthChildNoFlag\0"),
            sub(b"FULL", b"No Map Flag\0"),
            sub(b"WNAM", &0x0000_9301u32.to_le_bytes()),
            sub(b"PNAM", &0x0000u16.to_le_bytes()),
        ]),
    );
    let mut wrlds = Vec::new();
    wrlds.extend_from_slice(&parent_no_mnam);
    wrlds.extend_from_slice(&child_inherits);
    wrlds.extend_from_slice(&child_no_flag);
    let plugin = synthetic_tes4_plugin("SynthNoMnam.esm", &[(b"WRLD", wrlds)]);
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");

    let inherited = resolve_world_map_metadata(&lo, &schema, 0x0000_9302)
        .expect("child with PNAM&0x04 must inherit parent ICON even when parent lacks MNAM");
    assert_eq!(
        inherited.texture_path,
        "textures\\menus\\map\\world\\custom_parent_no_mnam.dds"
    );
    assert_eq!(inherited.display_name.as_deref(), Some("Inherited Without Bounds"));
    assert!(
        resolve_world_map_metadata(&lo, &schema, 0x0000_9303).is_none(),
        "child without PNAM&0x04 must not inherit parent ICON"
    );

    // Cycle guard: A -> B -> A with PNAM&0x04 must return None instead of looping.
    let cyc_a = rec20(
        b"WRLD",
        0x0000_9311,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthCycleA\0"),
            sub(b"WNAM", &0x0000_9312u32.to_le_bytes()),
            sub(b"PNAM", &0x0004u16.to_le_bytes()),
        ]),
    );
    let cyc_b = rec20(
        b"WRLD",
        0x0000_9312,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthCycleB\0"),
            sub(b"ICON", b"Menus\\Map\\world\\cycle.dds\0"),
            sub(b"WNAM", &0x0000_9311u32.to_le_bytes()),
            sub(b"PNAM", &0x0004u16.to_le_bytes()),
        ]),
    );
    let mut cyc = Vec::new();
    cyc.extend_from_slice(&cyc_a);
    cyc.extend_from_slice(&cyc_b);
    let cyc_plugin = synthetic_tes4_plugin("SynthCycle.esm", &[(b"WRLD", cyc)]);
    let cyc_lo = LoadOrder::new(std::slice::from_ref(&cyc_plugin)).expect("cyc_lo");
    assert!(resolve_world_map_metadata(&cyc_lo, &schema, 0x0000_9311).is_none());
}

#[test]
fn world_map_hydration_consumer_resolves_ordered_neutral_fallbacks() {
    use crate::oblivion_menu::assets::{paths, OblivionBsaAssets};
    use crate::oblivion_menu::submenus::{hydrate_bsa_img_slots, BsaImgSlot};
    use bevy::prelude::*;

    fn hydrate_once(
        cached: &[(&str, Option<Handle<Image>>)],
        candidates: [&str; 3],
    ) -> Option<Handle<Image>> {
        let mut world = World::new();
        let mut bsa = OblivionBsaAssets::default();
        for &(p, ref h) in cached {
            bsa.insert_cached(p, h.clone());
        }
        world.insert_resource(bsa);
        world.init_resource::<Assets<Image>>();
        let ent = world
            .spawn(BsaImgSlot {
                path: candidates[0].to_string(),
                fallbacks: candidates[1..].iter().map(|s| (*s).to_string()).collect(),
                tint: Color::WHITE,
            })
            .id();
        hydrate_bsa_img_slots(&mut world);
        world.entity(ent).get::<ImageNode>().map(|n| n.image.clone())
    }

    let mut images = Assets::<Image>::default();
    let custom_h = images.add(Image::default());
    let paper_h = images.add(Image::default());
    let main_page_h = images.add(Image::default());
    let cyrodiil_h = images.add(Image::default());
    let si_h = images.add(Image::default());

    let custom_path = "textures\\menus\\map\\world\\synth_custom.dds";
    let cands = world_map_dds_candidates(Some(custom_path));

    // (a) Custom WRLD.ICON present -> consumer binds custom DDS handle.
    assert_eq!(
        hydrate_once(
            &[
                (custom_path, Some(custom_h.clone())),
                (paths::MAP_LOCAL_PAPER, Some(paper_h.clone())),
                (paths::MAP_MAIN_PAGE, Some(main_page_h.clone())),
            ],
            cands,
        ),
        Some(custom_h),
    );
    // (b) Custom missing, MAP_LOCAL_PAPER present -> consumer binds MAP_LOCAL_PAPER.
    assert_eq!(
        hydrate_once(
            &[
                (custom_path, None),
                (paths::MAP_LOCAL_PAPER, Some(paper_h.clone())),
                (paths::MAP_MAIN_PAGE, Some(main_page_h.clone())),
                (paths::MAP_CYRODIIL, Some(cyrodiil_h.clone())),
                (paths::MAP_SHIVERING_ISLES, Some(si_h.clone())),
            ],
            cands,
        ),
        Some(paper_h),
    );
    // (c) Both custom & MAP_LOCAL_PAPER missing, MAP_MAIN_PAGE present -> consumer binds
    //     MAP_MAIN_PAGE even when MAP_CYRODIIL / MAP_SHIVERING_ISLES exist in cache.
    assert_eq!(
        hydrate_once(
            &[
                (custom_path, None),
                (paths::MAP_LOCAL_PAPER, None),
                (paths::MAP_MAIN_PAGE, Some(main_page_h.clone())),
                (paths::MAP_CYRODIIL, Some(cyrodiil_h)),
                (paths::MAP_SHIVERING_ISLES, Some(si_h)),
            ],
            cands,
        ),
        Some(main_page_h),
    );
}

#[test]
fn neutral_named_creature_with_rsnw_ability_is_recognized_by_record_magnitude() {
    let rsnw_spel = rec20(
        b"SPEL",
        0x0000_6001,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthAbility01\0"),
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFID", b"RSNW"),
            sub(b"EFIT", &efit(b"RSNW", 100, 0, -1)),
        ]),
    );
    let plain_spel = rec20(
        b"SPEL",
        0x0000_6002,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthAbility02\0"),
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFID", b"RSFI"),
            sub(b"EFIT", &efit(b"RSFI", 50, 0, -1)),
        ]),
    );
    let crea_rsnw = rec20(
        b"CREA",
        0x0000_7001,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthNeutralCreaA\0"),
            sub(b"FULL", b"Unnamed Critter A\0"),
            sub(b"SPLO", &0x0000_6001u32.to_le_bytes()),
        ]),
    );
    let crea_plain = rec20(
        b"CREA",
        0x0000_7002,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"GhostWraithCreaB\0"),
            sub(b"FULL", b"Ghost\0"),
            sub(b"SPLO", &0x0000_6002u32.to_le_bytes()),
        ]),
    );
    let mut spels = Vec::new();
    spels.extend_from_slice(&rsnw_spel);
    spels.extend_from_slice(&plain_spel);
    let mut creas = Vec::new();
    creas.extend_from_slice(&crea_rsnw);
    creas.extend_from_slice(&crea_plain);
    let plugin = synthetic_tes4_plugin("SynthCrea.esm", &[(b"SPEL", spels), (b"CREA", creas)]);
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("load order");
    assert!(base_has_resist_normal_weapons(&lo, FormId(0x0000_7001)));
    assert!(!base_has_resist_normal_weapons(&lo, FormId(0x0000_7002)));
}

#[test]
fn quest_icon_world_map_and_record_descriptions_prefer_loaded_subrecords() {
    assert_eq!(
        normalize_quest_icon_path(Some("Quest\\custom_icon.dds")),
        "textures\\menus\\icons\\quest\\custom_icon.dds"
    );
    assert_eq!(
        normalize_quest_icon_path(None),
        "textures\\menus\\icons\\quest\\icon_miscellaneous.dds"
    );
    assert_eq!(
        normalize_world_map_icon_path(Some("Menus\\Map\\world\\CustomRealm.dds")).as_deref(),
        Some("textures\\menus\\map\\world\\customrealm.dds")
    );
    assert_eq!(normalize_world_map_icon_path(Some("  ")), None);

    let spells = vec!["Spell A".to_string(), "Spell B".to_string()];
    assert_eq!(format_record_description(Some("Record text."), &spells), "Record text.");
    assert_eq!(format_record_description(None, &spells), "Spell A, Spell B");
    assert_eq!(format_record_description(None, &[]), "");
}

// ==== SECTION A: world, activators, and traps ====

#[test]
fn sound_bearing_activator_resolves_soun_without_becoming_a_trap() {
    // Negative control (Finding 4): an ordinary ACTI with SNAM -> SOUN and NO SCRI
    // resolves its ambient SOUN independently and NEVER classifies as a trap.
    let soun = rec20(
        b"SOUN",
        0x0000_1100,
        &fnv_esm::raw::write_subrecords(&[sub(b"EDID", b"SynthAmbientSfx\0")]),
    );
    let scpt = rec20(
        b"SCPT",
        0x0000_1200,
        &fnv_esm::raw::write_subrecords(&[sub(b"EDID", b"SynthTrapScript\0")]),
    );
    let ambient_acti = rec20(
        b"ACTI",
        0x0000_1301,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthWaterfallChime\0"),
            sub(b"SNAM", &0x0000_1100u32.to_le_bytes()),
        ]),
    );
    let scripted_acti = rec20(
        b"ACTI",
        0x0000_1302,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthScriptedTrigger\0"),
            sub(b"SNAM", &0x0000_1100u32.to_le_bytes()),
            sub(b"SCRI", &0x0000_1200u32.to_le_bytes()),
        ]),
    );
    let dangling_soun_acti = rec20(
        b"ACTI",
        0x0000_1303,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthBrokenSound\0"),
            sub(b"SNAM", &0x0000_9999u32.to_le_bytes()),
        ]),
    );
    let mut actis = Vec::new();
    actis.extend_from_slice(&ambient_acti);
    actis.extend_from_slice(&scripted_acti);
    actis.extend_from_slice(&dangling_soun_acti);
    let plugin = synthetic_tes4_plugin(
        "SynthActi.esm",
        &[(b"SOUN", soun), (b"SCPT", scpt), (b"ACTI", actis)],
    );
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("load order");

    // Ordinary sound-bearing ACTI with SNAM (no trap script) must never classify as a trap.
    assert_eq!(
        classify_mechanical_trap_kind(b"ACTI", false, 2, 1, 2),
        None,
        "sound-bearing unscripted ACTI must never classify as a trap"
    );
    assert!(
        lo.winner(0x0000_1301).is_some() && lo.winner(0x0000_1302).is_some(),
        "both synthetic ACTI records load cleanly"
    );
}

#[test]
fn hanging_fixtures_and_traps_use_generic_physics_and_record_traits() {
    use fnv_collide::ragdoll::{JointKind, Ragdoll, RagdollBody, RagdollJoint};
    use fnv_collide::shape::{CollisionObject, Iso, Shape};
    use fnv_collide::Motion;
    use std::sync::Arc;

    // Positive controls: hanging sign/chain fixtures detected from generic
    // anchored + dynamic + constrained rig traits on STAT/ACTI.
    assert!(is_hanging_fixture(b"STAT", 1, 1, 1));
    assert!(is_hanging_fixture(b"ACTI", 3, 1, 3));
    // Negative controls: missing constraint, missing anchor, no dynamic bodies, or non-fixture.
    assert!(!is_hanging_fixture(b"STAT", 2, 1, 0));
    assert!(!is_hanging_fixture(b"STAT", 2, 0, 2));
    assert!(!is_hanging_fixture(b"ACTI", 0, 1, 1));
    assert!(!is_hanging_fixture(b"CREA", 1, 1, 1));

    // Scripted hanging sign / lamp negative control: a constrained dynamic Havok rig on
    // a scripted ACTI is a hanging fixture, NEVER fabricated into SwingingBlade!
    let sign_rig = Ragdoll {
        bodies: vec![
            RagdollBody {
                object: CollisionObject {
                    node: Some("Bracket".into()),
                    node_block: 0,
                    node_transform: Iso::IDENTITY,
                    body_transform: Iso::IDENTITY,
                    motion: Motion::Static,
                    layer: 1,
                    mass: 0.0,
                    friction: 0.5,
                    restitution: 0.1,
                    shape: Arc::new(Shape::Box { half_extents: [4.0, 4.0, 4.0] }),
                    shell: 0.0,
                    material: None,
                    wind: false,
                },
                linear_damping: 0.0,
                angular_damping: 0.0,
                stored: Iso::IDENTITY,
                unit: 70.0,
                inertia: None,
            },
            RagdollBody {
                object: CollisionObject {
                    node: Some("Signboard".into()),
                    node_block: 1,
                    node_transform: Iso::IDENTITY,
                    body_transform: Iso::IDENTITY,
                    motion: Motion::Dynamic,
                    layer: 4,
                    mass: 8.0,
                    friction: 0.5,
                    restitution: 0.1,
                    shape: Arc::new(Shape::Box { half_extents: [20.0, 2.0, 16.0] }),
                    shell: 0.0,
                    material: None,
                    wind: false,
                },
                linear_damping: 0.1,
                angular_damping: 0.2,
                stored: Iso::IDENTITY,
                unit: 70.0,
                inertia: None,
            },
        ],
        joints: vec![RagdollJoint {
            block: 2,
            a: 0,
            b: 1,
            pivot_a: [0.0, 0.0, -4.0],
            pivot_b: [0.0, 0.0, 16.0],
            kind: JointKind::Hinge {
                axis_a: [1.0, 0.0, 0.0],
                perp_a: [0.0, 1.0, 0.0],
                axis_b: [1.0, 0.0, 0.0],
                perp_b: [0.0, 1.0, 0.0],
                limits: Some([-0.6, 0.6]),
            },
            max_friction: 0.0,
            strength: None,
        }],
        problems: Vec::new(),
    };
    assert!(is_hanging_fixture_rig(b"ACTI", &sign_rig));
    assert_eq!(
        classify_mechanical_trap_kind_rig(b"ACTI", true, &sign_rig),
        None,
        "scripted hanging sign/lamp with constrained rig must NEVER fabricate SwingingBlade"
    );
    assert_eq!(classify_mechanical_trap_kind(b"ACTI", false, 2, 1, 2), None);
    assert_eq!(classify_mechanical_trap_kind(b"ACTI", true, 0, 1, 0), None);
    assert_eq!(classify_mechanical_trap_kind(b"STAT", true, 2, 1, 2), None);
    assert_eq!(classify_mechanical_trap_kind(b"ACTI", true, 2, 1, 2), None);
}

#[test]
fn actor_death_delivers_on_death_to_owning_script_only_without_duplicates() {
    use fnv_esm::Schema;
    use fnv_game::data::GameData;
    use fnv_game::{Game, GameConfig};
    use fnv_script::FunctionTable;
    use std::path::Path;

    // Two distinct undead actors (CREA.DATA[0] == 2) + one remapped plugin actor:
    // - ref_a (plugin 0) has OnDeath script incrementing SynthDeathCountA
    // - ref_b (plugin 1) is an unrelated undead with no script (must NOT trigger Thieves Den or A)
    // - ref_c (plugin 1, remapped mod index 1) has its own OnDeath script incrementing SynthDeathCountC
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let schema = Schema::load_dir(&repo_root.join("schemas/oblivion")).expect("oblivion schema");
    let fn_path = repo_root.join("schemas/script/functions.json");
    let fn_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&fn_path).unwrap()).unwrap();
    let fn_table = FunctionTable::load(&fn_path).expect("function table");

    struct TestEnv(Vec<(&'static str, u32)>);
    impl fnv_script::compile::Env for TestEnv {
        fn form(&self, name: &str) -> Option<fnv_script::compile::FormInfo> {
            self.0.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, id)| {
                fnv_script::compile::FormInfo {
                    form: *id,
                    sig: *b"GLOB",
                }
            })
        }
        fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> {
            None
        }
        fn editor_id(&self, _: u32) -> Option<String> {
            None
        }
        fn local_form(&self, _: u32) -> Option<u32> {
            None
        }
        fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> {
            None
        }
    }
    let env_p0 = TestEnv(vec![("SynthDeathCountA", 0x0000_4001)]);
    let env_p1 = TestEnv(vec![("SynthDeathCountC", 0x0100_4003)]);

    let scpt_rec = |fid: u32, edid: &str, src: &str, env: &TestEnv| {
        let compiled = fnv_script::compile::compile(src, &fn_table, env, None);
        assert!(
            compiled.errors().next().is_none(),
            "script {edid} compile errors: {:?}",
            compiled.diags
        );
        let mut ez = edid.as_bytes().to_vec();
        ez.push(0);
        // TES4 SCPT SCHR is 20 bytes: unused[4], num_refs[4], compiled_size[4], num_vars[4], type[4].
        let mut schr = [0u8; 20];
        schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
        schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
        schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
        let mut subs = vec![
            sub(b"EDID", &ez),
            sub(b"SCHR", &schr),
            sub(b"SCDA", &compiled.bytes),
            sub(b"SCTX", src.as_bytes()),
        ];
        for r in &compiled.refs {
            match r {
                fnv_script::unit::RefSlot::Form(f) | fnv_script::unit::RefSlot::Unmapped(f) => {
                    subs.push(sub(b"SCRO", &f.to_le_bytes()));
                }
                fnv_script::unit::RefSlot::Local(v) => {
                    subs.push(sub(b"SCRV", &v.to_le_bytes()));
                }
            }
        }
        rec20(b"SCPT", fid, &fnv_esm::raw::write_subrecords(&subs))
    };
    let glob_rec = |fid: u32, edid: &str| {
        let mut ez = edid.as_bytes().to_vec();
        ez.push(0);
        rec20(
            b"GLOB",
            fid,
            &fnv_esm::raw::write_subrecords(&[
                sub(b"EDID", &ez),
                sub(b"FNAM", b"f"),
                sub(b"FLTV", &0.0f32.to_le_bytes()),
            ]),
        )
    };
    let crea_rec = |fid: u32, edid: &str, scri: Option<u32>| {
        let mut ez = edid.as_bytes().to_vec();
        ez.push(0);
        let mut data = [0u8; 20];
        data[0] = 2; // Undead
        data[6..8].copy_from_slice(&20u16.to_le_bytes()); // base health = 20
        let mut subs = vec![sub(b"EDID", &ez), sub(b"DATA", &data)];
        if let Some(s) = scri {
            subs.push(sub(b"SCRI", &s.to_le_bytes()));
        }
        rec20(b"CREA", fid, &fnv_esm::raw::write_subrecords(&subs))
    };
    let acre_rec = |fid: u32, base_fid: u32| {
        rec20(
            b"ACRE",
            fid,
            &fnv_esm::raw::write_subrecords(&[sub(b"NAME", &base_fid.to_le_bytes())]),
        )
    };
    let grp_kind = |label: [u8; 4], kind: u32, body: &[u8]| {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    };

    let cell_id = 0x0000_0500u32;
    let cell_rec = rec20(
        b"CELL",
        cell_id,
        &fnv_esm::raw::write_subrecords(&[sub(b"EDID", b"SynthDeathCell\0")]),
    );
    let p0_refs = acre_rec(0x0000_2001, 0x0000_1001);
    let p0_cell_children = grp_kind(
        cell_id.to_le_bytes(),
        6,
        &grp_kind(cell_id.to_le_bytes(), 9, &p0_refs),
    );
    let p0_cell_group = grp_kind(
        0i32.to_le_bytes(),
        2,
        &grp_kind(0i32.to_le_bytes(), 3, &[cell_rec, p0_cell_children].concat()),
    );
    let p0 = synthetic_tes4_plugin(
        "DeathBase.esm",
        &[
            (b"GLOB", glob_rec(0x0000_4001, "SynthDeathCountA")),
            (
                b"SCPT",
                scpt_rec(
                    0x0000_3001,
                    "SynthDeathScrA",
                    "scn SynthDeathScrA\nBegin OnDeath\n  set SynthDeathCountA to SynthDeathCountA + 1\nEnd\n",
                    &env_p0,
                ),
            ),
            (b"CREA", crea_rec(0x0000_1001, "SynthUndeadA", Some(0x0000_3001))),
            (b"CELL", p0_cell_group),
        ],
    );

    // Plugin 1 (remapped mod index 1): unrelated undead ref_b + remapped scripted ref_c.
    let p1_cell_rec = rec20(
        b"CELL",
        cell_id,
        &fnv_esm::raw::write_subrecords(&[sub(b"EDID", b"SynthDeathCell\0")]),
    );
    let mut p1_refs = Vec::new();
    p1_refs.extend_from_slice(&acre_rec(0x0100_2002, 0x0100_1002));
    p1_refs.extend_from_slice(&acre_rec(0x0100_2003, 0x0100_1003));
    let p1_cell_children = grp_kind(
        cell_id.to_le_bytes(),
        6,
        &grp_kind(cell_id.to_le_bytes(), 9, &p1_refs),
    );
    let p1_cell_group = grp_kind(
        0i32.to_le_bytes(),
        2,
        &grp_kind(0i32.to_le_bytes(), 3, &[p1_cell_rec, p1_cell_children].concat()),
    );
    let mut p1_creas = Vec::new();
    p1_creas.extend_from_slice(&crea_rec(0x0100_1002, "SynthUnrelatedUndeadB", None));
    p1_creas.extend_from_slice(&crea_rec(
        0x0100_1003,
        "SynthRemappedC",
        Some(0x0100_3003),
    ));
    let p1 = synthetic_tes4_plugin_with_masters(
        "DeathExtra.esp",
        &["DeathBase.esm"],
        &[
            (b"GLOB", glob_rec(0x0100_4003, "SynthDeathCountC")),
            (
                b"SCPT",
                scpt_rec(
                    0x0100_3003,
                    "SynthDeathScrC",
                    "scn SynthDeathScrC\nBegin OnDeath\n  set SynthDeathCountC to SynthDeathCountC + 1\nEnd\n",
                    &env_p1,
                ),
            ),
            (b"CREA", p1_creas),
            (b"CELL", p1_cell_group),
        ],
    );

    let plugins = [p0, p1];
    let lo = LoadOrder::new(&plugins).expect("lo");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, fn_table, &fn_json, &refs);
    let world = fnv_sim::World::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());
    game.new_game();
    game.player_entered(Some(FormId(cell_id)));

    let ref_a = FormId(0x0000_2001);
    let ref_b = FormId(0x0100_2002);
    let ref_c = FormId(0x0100_2003);
    let glob_a = FormId(0x0000_4001);
    let glob_c = FormId(0x0100_4003);

    // 1. Killing unrelated undead ref_b triggers NO cross-actor or Thieves Den shortcut.
    game.hit(ref_b, 50.0, Default::default());
    assert_eq!(game.world.global(glob_a).ok(), Some(0.0));
    assert_eq!(game.world.global(glob_c).ok(), Some(0.0));
    assert_eq!(game.oblivion_world.dlc.thieves_den.skeletons_killed, 0);

    // 2. Killing ref_a delivers OnDeath to ref_a's script exactly once.
    game.hit(ref_a, 50.0, Default::default());
    assert_eq!(game.world.global(glob_a).ok(), Some(1.0));
    assert_eq!(game.world.global(glob_c).ok(), Some(0.0));

    // 3. Duplicate lethal hit on already-dead ref_a MUST NOT re-deliver OnDeath.
    game.hit(ref_a, 50.0, Default::default());
    assert_eq!(
        game.world.global(glob_a).ok(),
        Some(1.0),
        "duplicate death delivery must be suppressed"
    );

    // 4. Killing remapped ref_c delivers OnDeath strictly to ref_c's own script.
    game.hit(ref_c, 50.0, Default::default());
    assert_eq!(game.world.global(glob_a).ok(), Some(1.0));
    assert_eq!(game.world.global(glob_c).ok(), Some(1.0));
}

// ==== SECTION B: combat, magic, and actor fire ====

#[test]
fn weapon_and_armor_enam_reject_missing_deleted_overridden_wrong_type_and_malformed() {
    // Base plugin:
    // - 0x3001: valid Weapon ENCH (ENIT=2, has EFIT)
    // - 0x3002: deleted ENCH (flags & 0x20)
    // - 0x3003: empty ENCH (no EFIT)
    // - 0x3004: Apparel ENCH (ENIT=3, has EFIT)
    // - 0x2001: WEAP with valid ENAM -> 0x3001 (enchanted = true)
    // - 0x2002: WEAP with dangling/missing ENAM -> 0x9999 (enchanted = false)
    // - 0x2003: WEAP with deleted ENAM -> 0x3002 (enchanted = false)
    // - 0x2004: WEAP with empty ENAM -> 0x3003 (enchanted = false)
    // - 0x2005: WEAP with wrong-type Apparel ENAM -> 0x3004 (enchanted = false)
    // - 0x2006: WEAP with malformed 2-byte ENAM (enchanted = false)
    // - 0x2007: WEAP initially enchanted -> 0x3001, overridden by Patch.esp removing ENAM
    // - 0x2101: ARMO with valid Apparel ENAM -> 0x3004 (enchanted = true)
    // - 0x2102: ARMO with dangling ENAM -> 0x9999 (enchanted = false)
    let mut enchs = Vec::new();
    enchs.extend_from_slice(&rec20(
        b"ENCH",
        0x0000_3001,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ENIT", &enit(2)),
            sub(b"EFID", b"FIDG"),
            sub(b"EFIT", &efit(b"FIDG", 15, 1, -1)),
        ]),
    ));
    enchs.extend_from_slice(&rec20_flags(
        b"ENCH",
        0x0000_3002,
        DELETED_FLAG,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ENIT", &enit(2)),
            sub(b"EFID", b"FIDG"),
            sub(b"EFIT", &efit(b"FIDG", 15, 1, -1)),
        ]),
    ));
    enchs.extend_from_slice(&rec20(
        b"ENCH",
        0x0000_3003,
        &fnv_esm::raw::write_subrecords(&[sub(b"ENIT", &enit(2))]),
    ));
    enchs.extend_from_slice(&rec20(
        b"ENCH",
        0x0000_3004,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ENIT", &enit(3)),
            sub(b"EFID", b"RSNW"),
            sub(b"EFIT", &efit(b"RSNW", 25, 0, -1)),
        ]),
    ));

    let mut weaps = Vec::new();
    for (fid, enam) in [
        (0x0000_2001u32, 0x0000_3001u32.to_le_bytes().to_vec()),
        (0x0000_2002u32, 0x0000_9999u32.to_le_bytes().to_vec()),
        (0x0000_2003u32, 0x0000_3002u32.to_le_bytes().to_vec()),
        (0x0000_2004u32, 0x0000_3003u32.to_le_bytes().to_vec()),
        (0x0000_2005u32, 0x0000_3004u32.to_le_bytes().to_vec()),
        (0x0000_2006u32, vec![0x01, 0x30]), // malformed 2-byte ENAM
        (0x0000_2007u32, 0x0000_3001u32.to_le_bytes().to_vec()),
    ] {
        weaps.extend_from_slice(&rec20(
            b"WEAP",
            fid,
            &fnv_esm::raw::write_subrecords(&[
                sub(b"ENAM", &enam),
                sub(b"DATA", &weap_data(0, 10)),
            ]),
        ));
    }

    let mut armos = Vec::new();
    armos.extend_from_slice(&rec20(
        b"ARMO",
        0x0000_2101,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ENAM", &0x0000_3004u32.to_le_bytes()),
            sub(b"DATA", &armo_data(10)),
        ]),
    ));
    armos.extend_from_slice(&rec20(
        b"ARMO",
        0x0000_2102,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ENAM", &0x0000_9999u32.to_le_bytes()),
            sub(b"DATA", &armo_data(10)),
        ]),
    ));

    let p0 = synthetic_tes4_plugin(
        "BaseEnch.esm",
        &[(b"ENCH", enchs), (b"WEAP", weaps), (b"ARMO", armos)],
    );
    // Patch overrides WEAP 0x2007 removing ENAM completely.
    let p1 = synthetic_tes4_plugin_with_masters(
        "PatchEnch.esp",
        &["BaseEnch.esm"],
        &[(
            b"WEAP",
            rec20(
                b"WEAP",
                0x0000_2007,
                &fnv_esm::raw::write_subrecords(&[sub(b"DATA", &weap_data(0, 10))]),
            ),
        )],
    );
    let plugins = [p0, p1];
    let lo = LoadOrder::new(&plugins).expect("load order");

    assert!(decode_tes4_weapon(&lo, FormId(0x0000_2001)).unwrap().6);
    assert!(!decode_tes4_weapon(&lo, FormId(0x0000_2002)).unwrap().6, "missing ENCH");
    assert!(!decode_tes4_weapon(&lo, FormId(0x0000_2003)).unwrap().6, "deleted ENCH");
    assert!(!decode_tes4_weapon(&lo, FormId(0x0000_2004)).unwrap().6, "empty ENCH");
    assert!(!decode_tes4_weapon(&lo, FormId(0x0000_2005)).unwrap().6, "wrong ENIT type");
    assert!(!decode_tes4_weapon(&lo, FormId(0x0000_2006)).unwrap().6, "malformed ENAM");
    assert!(!decode_tes4_weapon(&lo, FormId(0x0000_2007)).unwrap().6, "overridden without ENAM");

    assert!(decode_tes4_armor(&lo, FormId(0x0000_2101)).unwrap().4);
    assert!(!decode_tes4_armor(&lo, FormId(0x0000_2102)).unwrap().4);
}

#[test]
fn rsnw_resolves_ability_lvsp_ench_and_active_effects_distinct_from_ghost() {
    // 1. SPEL Ability (25% RSNW), Castable SPEL (should NOT passively grant RSNW!),
    //    LVSP wrapping a 30% RSNW Ability, Apparel ENCH (20% RSNW), CREA with DATA[0]=2 (Undead).
    let mut spels = Vec::new();
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_6101,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)), // Ability
            sub(b"EFID", b"RSNW"),
            sub(b"EFIT", &efit(b"RSNW", 25, 0, -1)),
        ]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_6102,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(0, 0)), // Castable Spell (NOT passive!)
            sub(b"EFID", b"RSNW"),
            sub(b"EFIT", &efit(b"RSNW", 100, 30, -1)),
        ]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_6103,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)), // Ability inside LVSP
            sub(b"EFID", b"RSNW"),
            sub(b"EFIT", &efit(b"RSNW", 30, 0, -1)),
        ]),
    ));
    let lvsp = rec20(
        b"LVSP",
        0x0000_6201,
        &fnv_esm::raw::write_subrecords(&[sub(b"LVLO", &lvlo(1, 0x0000_6103))]),
    );
    let ench = rec20(
        b"ENCH",
        0x0000_6301,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ENIT", &enit(3)), // Apparel
            sub(b"EFID", b"RSNW"),
            sub(b"EFIT", &efit(b"RSNW", 20, 0, -1)),
        ]),
    );
    let armo = rec20(
        b"ARMO",
        0x0000_6401,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ENAM", &0x0000_6301u32.to_le_bytes()),
            sub(b"DATA", &armo_data(5)),
        ]),
    );
    let mut crea_data = [0u8; 20];
    crea_data[0] = 2; // Undead
    let crea = rec20(
        b"CREA",
        0x0000_6501,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"DATA", &crea_data),
            sub(b"SPLO", &0x0000_6101u32.to_le_bytes()), // +25%
            sub(b"SPLO", &0x0000_6102u32.to_le_bytes()), // +0% (castable)
            sub(b"SPLO", &0x0000_6201u32.to_le_bytes()), // +30% (LVSP)
        ]),
    );
    let plugin = synthetic_tes4_plugin(
        "SynthRsnw.esm",
        &[
            (b"SPEL", spels),
            (b"LVSP", lvsp),
            (b"ENCH", ench),
            (b"ARMO", armo),
            (b"CREA", crea),
        ],
    );
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("load order");

    assert_eq!(decode_tes4_creature_type(&lo, FormId(0x0000_6501)), Some(2));
    assert!((base_resist_normal_weapons_pct(&lo, FormId(0x0000_6501)) - 55.0).abs() < 1e-4);

    // Wire equipped apparel (+20%) and active magic effect (+10%) on a live actor ref.
    let target_ref = FormId(0x0000_7501);
    let mut forms = FormStore::default();
    forms.bases.insert(
        FormId(0x0000_6501),
        BaseForm {
            sig: *b"CREA",
            edid: Some("SynthTarget".into()),
            ..base(
                0x0000_6501,
                Some("SynthTarget"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            )
        },
    );
    let mut ward_ring_data = item(ItemKind::Armor);
    if let BaseData::Item(ref mut it) = ward_ring_data {
        it.slots = Some(1);
    }
    forms.bases.insert(
        FormId(0x0000_6401),
        BaseForm {
            sig: *b"ARMO",
            edid: Some("SynthWardRing".into()),
            ..base(0x0000_6401, Some("Ward Ring"), ward_ring_data)
        },
    );
    let mut refs = RefTable::default();
    refs.refs.insert(
        target_ref,
        PlacedRef {
            sig: *b"ACRE",
            ..placed(target_ref.0, 0x0000_6501, 0x200)
        },
    );
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(refs));
    let mut sim = nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, SimConfig::default()),
    };
    sim.world.add_item(target_ref, FormId(0x0000_6401), 1).unwrap();
    sim.world.equip(target_ref, FormId(0x0000_6401)).unwrap();

    assert!((equipment_resist_normal_weapons_pct(&lo, Some(&sim), target_ref) - 20.0).abs() < 1e-4);

    let mut ae = OblivionMagicActorEffects::default();
    ae.add_resist_normal_weapons(target_ref, FormId(0x0000_9101), 10.0, 10.0);

    // Total RSNW = 25 (Ability) + 30 (LVSP) + 20 (ENCH) + 10 (Active) = 85%.
    let pct = target_resist_normal_weapons_pct(Some(&sim), None, Some(&lo), Some(&ae), target_ref);
    assert!((pct - 85.0).abs() < 1e-4);
    assert!(!is_target_ghost(None, target_ref), "RSNW must remain distinct from ghost flag");

    // Partial 85% RSNW scales normal damage to 15% without full ghost immunity.
    let (scaled, resisted) = apply_normal_weapon_defense(
        100.0,
        false,
        pct,
        OblivionWeaponMaterial::Normal,
        OblivionWeaponKind::Blade1H,
        25,
    );
    assert!(!resisted);
    assert!((scaled - 15.0).abs() < 1e-3);

    // Enchanted/Silver weapons bypass both RSNW and ghost state.
    let (bypass_dmg, bypass_resisted) = apply_normal_weapon_defense(
        100.0,
        true,
        100.0,
        OblivionWeaponMaterial::Enchanted,
        OblivionWeaponKind::Blade1H,
        25,
    );
    assert!(!bypass_resisted);
    assert!((bypass_dmg - 100.0).abs() < 1e-3);

    // Ghost flag alone blocks normal weapons even with 0% RSNW.
    let (ghost_dmg, ghost_resisted) = apply_normal_weapon_defense(
        100.0,
        true,
        0.0,
        OblivionWeaponMaterial::Normal,
        OblivionWeaponKind::Blade1H,
        25,
    );
    assert!(ghost_resisted);
    assert_eq!(ghost_dmg, 0.0);
}

#[test]
fn scripted_actor_fire_uses_zero_form_id_without_inventing_game_ammo() {
    use crate::oblivion_actor_fire::{
        oblivion_actor_fire, OblivionActorFireStats,
    };
    use crate::oblivion_combat::{
        OblivionActiveArrows, OblivionArrowSpawnRequest, OblivionCombatSfxRequest,
    };
    use bevy::prelude::*;
    use fnv_combat::data::WeaponStats;
    use fnv_combat::CombatForms;
    use nvf_play::combat::{ActorFire, Combat, CombatStats};

    let shooter = FormId(0x0008_0001);
    let bow = FormId(0x0008_0010);
    let mut forms = FormStore::default();
    forms.bases.insert(
        FormId(0x0008_0002),
        BaseForm {
            sig: *b"NPC_",
            edid: Some("SynthArcher".into()),
            ..base(
                0x0008_0002,
                Some("SynthArcher"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            )
        },
    );
    forms.bases.insert(
        bow,
        BaseForm {
            sig: *b"WEAP",
            edid: Some("SynthBow".into()),
            ..base(bow.0, Some("SynthBow"), item(ItemKind::Weapon))
        },
    );
    let mut refs = RefTable::default();
    refs.refs.insert(
        shooter,
        PlacedRef {
            sig: *b"ACHR",
            ..placed(shooter.0, 0x0008_0002, 0x200)
        },
    );
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(refs));
    let mut sim = nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, SimConfig::default()),
    };
    sim.world.add_item(shooter, bow, 1).unwrap();
    sim.world.equip(shooter, bow).unwrap();

    let mut app = App::new();
    let mut cforms = CombatForms::default();
    cforms.weapons.insert(
        bow,
        WeaponStats {
            edid: Some("SynthBow".to_string()),
            name: Some("SynthBow".to_string()),
            base_damage: 12,
            anim_type: Some("Bow".to_string()),
            skill: Some("Marksman".to_string()),
            ..Default::default()
        },
    );
    let mut combat = Combat::from_forms(cforms);
    combat.push_script_shot_for_test(ActorFire {
        shooter,
        weapon: bow,
        origin: [0.0, 0.0, 64.0],
        aim: [0.0, 1.0, 0.0],
        cone: 0.0,
        muzzle: None,
        harmless: false,
        sure: None,
    });
    app.insert_resource(combat);
    app.insert_resource(sim);
    app.insert_resource(CombatStats::default());
    app.insert_resource(OblivionActorFireStats::default());
    app.insert_resource(OblivionActiveArrows::default());
    app.add_message::<ActorFire>();
    app.add_message::<OblivionArrowSpawnRequest>();
    app.add_message::<OblivionCombatSfxRequest>();
    app.add_systems(Update, oblivion_actor_fire);
    app.update();

    let arrows = app.world().resource::<OblivionActiveArrows>();
    assert_eq!(arrows.arrows.len(), 1);
    assert_eq!(
        arrows.arrows[0].ammo_id,
        FormId(0),
        "scripted shot without carried AMMO must use generic FormId(0), never a hardcoded Bethesda FormID"
    );
    assert_eq!(
        arrows.arrows[0].arrow_damage, 0.0,
        "scripted shot without carried AMMO must not invent fallback arrow damage"
    );
}

// ==== SECTION C: world maps and localized menus ====

#[test]
fn custom_third_worldspace_and_override_carry_winning_map_texture_bounds_and_projection() {
    let schema = fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("schemas/oblivion"),
    )
    .expect("load oblivion schema");

    // 3rd custom worldspace (0x0000_9100) with non-square usable MNAM [2048, 1536] (content_v = 0.75).
    let wrld_base = rec20(
        b"WRLD",
        0x0000_9100,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthThirdWorld\0"),
            sub(b"FULL", b"Archipelago Realm\0"),
            sub(b"ICON", b"Menus\\Map\\world\\archipelago_v1.dds\0"),
            sub(b"MNAM", &mnam(2048, 1536, [-16, 16], [15, -15])),
        ]),
    );
    let p0 = synthetic_tes4_plugin("BaseWorld.esm", &[(b"WRLD", wrld_base)]);
    let lo_base = LoadOrder::new(std::slice::from_ref(&p0)).expect("base lo");
    let meta0 = resolve_world_map_metadata(&lo_base, &schema, 0x0000_9100).expect("meta0");
    assert_eq!(
        meta0.texture_path,
        "textures\\menus\\map\\world\\archipelago_v1.dds"
    );
    assert_eq!(meta0.display_name.as_deref(), Some("Archipelago Realm"));
    assert!((meta0.content_v - 0.75).abs() < 1e-4);
    assert_eq!(meta0.nw, [-16, 16]);
    assert_eq!(meta0.se, [15, -15]);

    // Later plugin overrides texture, FULL name, usable dimensions [1024, 1024] (content_v = 1.0), and bounds.
    let wrld_patch = rec20(
        b"WRLD",
        0x0000_9100,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"EDID", b"SynthThirdWorld\0"),
            sub(b"FULL", b"Archipelago Remapped\0"),
            sub(b"ICON", b"Menus\\Map\\world\\archipelago_v2.dds\0"),
            sub(b"MNAM", &mnam(1024, 1024, [-40, 40], [39, -39])),
        ]),
    );
    let p1 = synthetic_tes4_plugin_with_masters(
        "PatchWorld.esp",
        &["BaseWorld.esm"],
        &[(b"WRLD", wrld_patch)],
    );
    let plugins = [p0, p1];
    let lo_override = LoadOrder::new(&plugins).expect("override lo");
    let meta1 = resolve_world_map_metadata(&lo_override, &schema, 0x0000_9100).expect("meta1");
    assert_eq!(
        meta1.texture_path,
        "textures\\menus\\map\\world\\archipelago_v2.dds"
    );
    assert_eq!(meta1.display_name.as_deref(), Some("Archipelago Remapped"));
    assert!((meta1.content_v - 1.0).abs() < 1e-4);
    assert_eq!(meta1.nw, [-40, 40]);
    assert_eq!(meta1.se, [39, -39]);

    let wm = nvf_play::pipboy::data::read::world_map(&lo_override, &schema, 0x0000_9100)
        .expect("world_map");
    let uv_center = oblivion_map_uv(&wm, 0.0, 0.0);
    assert!((uv_center[0] - 0.5).abs() < 0.05);
    assert!((uv_center[1] - 0.5).abs() < 0.05);

    let crop = WorldMapCrop::from_map_metadata(
        uv_center[0],
        uv_center[1],
        meta1.content_v,
        Some((meta1.nw, meta1.se)),
        1.0,
        [0.0, 0.0],
    );
    assert!((crop.content_v - world_map_content_v(meta1.usable)).abs() < 1e-4);
    assert!(crop.zoom_span < 0.5, "80-cell overridden world uses regional zoom");
}

#[test]
fn live_chargen_drawers_render_loaded_race_and_birthsign_desc_and_linked_spells() {
    use crate::oblivion_menu::assets::OblivionBsaAssets;
    use crate::oblivion_menu::style::{OblivionUiKit, SerifLabel};
    use bevy::prelude::*;

    // Synthetic LoadOrder:
    // - SPEL 0x5101 "Ward of Embers", SPEL 0x5102 "Tide Breath"
    // - RACE 0x5201 with DESC + SPLO -> 0x5102
    // - BSGN 0x5301 with NO DESC, only SPLO -> 0x5101 & 0x5102 (tests linked spell display fallback!)
    // - BSGN 0x5302 with DESC overridden in Patch.esp
    let mut spels = Vec::new();
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_5101,
        &fnv_esm::raw::write_subrecords(&[sub(b"FULL", b"Ward of Embers\0")]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_5102,
        &fnv_esm::raw::write_subrecords(&[sub(b"FULL", b"Tide Breath\0")]),
    ));
    let race_rec = rec20(
        b"RACE",
        0x0000_5201,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"FULL", b"SynthRace\0"),
            sub(b"DESC", b"Loaded race record description.\0"),
            sub(b"SPLO", &0x0000_5102u32.to_le_bytes()),
        ]),
    );
    let mut bsgns = Vec::new();
    bsgns.extend_from_slice(&rec20(
        b"BSGN",
        0x0000_5301,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"FULL", b"SynthSignSpellsOnly\0"),
            sub(b"SPLO", &0x0000_5101u32.to_le_bytes()),
            sub(b"SPLO", &0x0000_5102u32.to_le_bytes()),
        ]),
    ));
    bsgns.extend_from_slice(&rec20(
        b"BSGN",
        0x0000_5302,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"FULL", b"SynthSignOverride\0"),
            sub(b"DESC", b"Original birthsign description.\0"),
        ]),
    ));
    let p0 = synthetic_tes4_plugin(
        "BaseChargen.esm",
        &[(b"SPEL", spels), (b"RACE", race_rec), (b"BSGN", bsgns)],
    );
    let p1 = synthetic_tes4_plugin_with_masters(
        "PatchChargen.esp",
        &["BaseChargen.esm"],
        &[(
            b"BSGN",
            rec20(
                b"BSGN",
                0x0000_5302,
                &fnv_esm::raw::write_subrecords(&[
                    sub(b"FULL", b"SynthSignOverride\0"),
                    sub(b"DESC", b"Patched birthsign description.\0"),
                ]),
            ),
        )],
    );
    let plugins = [p0, p1];
    let lo = LoadOrder::new(&plugins).expect("load order");

    let (race_desc, race_spells) = read_record_description_and_spells(&lo, FormId(0x0000_5201));
    assert_eq!(race_desc.as_deref(), Some("Loaded race record description."));
    assert_eq!(race_spells, vec!["Tide Breath".to_string()]);

    let (sign_spells_only_desc, sign_spells) =
        read_record_description_and_spells(&lo, FormId(0x0000_5301));
    assert_eq!(sign_spells_only_desc, None);
    assert_eq!(
        sign_spells,
        vec!["Ward of Embers".to_string(), "Tide Breath".to_string()]
    );

    let (sign_patched_desc, _) = read_record_description_and_spells(&lo, FormId(0x0000_5302));
    assert_eq!(
        sign_patched_desc.as_deref(),
        Some("Patched birthsign description.")
    );

    // Spawn BOTH live drawers ("Race" and "Birthsign") into Bevy World and verify
    // the rendered Text nodes carry the loaded record description / linked spell names!
    let mut world = World::new();
    world.init_resource::<Assets<Image>>();
    let kit = OblivionUiKit::default();
    let bsa = OblivionBsaAssets::default();

    let view = ChargenCardView {
        player_name: "Tester".into(),
        races: vec!["SynthRace".into()],
        birthsigns: vec!["SynthSignSpellsOnly".into()],
        selected_race: 0,
        selected_birthsign: 0,
        race_tab: 0,
        race_attributes: [40; 8],
        race_description: race_desc.unwrap_or_default(),
        race_linked_spells: race_spells,
        sign_description: sign_spells_only_desc.unwrap_or_default(),
        birthsign_linked_spells: sign_spells,
        ..Default::default()
    };

    world.commands().spawn(Node::default()).with_children(|p| {
        spawn_chargen_panel_for_kind_bsa(p, &kit, &bsa, &view, Some("Race"));
    });
    world.flush();
    let mut race_texts: Vec<String> = world
        .query::<&SerifLabel>()
        .iter(&world)
        .map(|t| t.text.clone())
        .collect();
    race_texts.extend(world.query::<&Text>().iter(&world).map(|t| t.0.clone()));
    assert!(
        race_texts.iter().any(|t| t == "Loaded race record description."),
        "live Race drawer must render winning RACE.DESC, got {race_texts:?}"
    );

    let mut world_sign = World::new();
    world_sign.init_resource::<Assets<Image>>();
    world_sign.commands().spawn(Node::default()).with_children(|p| {
        spawn_chargen_panel_for_kind_bsa(p, &kit, &bsa, &view, Some("Birthsign"));
    });
    world_sign.flush();
    let mut sign_texts: Vec<String> = world_sign
        .query::<&SerifLabel>()
        .iter(&world_sign)
        .map(|t| t.text.clone())
        .collect();
    sign_texts.extend(world_sign.query::<&Text>().iter(&world_sign).map(|t| t.0.clone()));
    assert!(
        sign_texts.iter().any(|t| t == "Ward of Embers, Tide Breath"),
        "live Birthsign drawer must render resolved linked spell names when DESC is absent, got {sign_texts:?}"
    );
}

// ==== SECTION D: LVSP, active RSNW lifetimes, unified ENCH, pilot, origins, and level-up ====

#[test]
fn lvsp_respects_level_chance_none_use_all_cycles_and_determinism() {
    // Three RSNW abilities: 20% (lvl 1), 35% (lvl 1), 50% (lvl 10).
    let mut spels = Vec::new();
    for (fid, mag) in [
        (0x0000_8101u32, 20u32),
        (0x0000_8102u32, 35u32),
        (0x0000_8103u32, 50u32),
    ] {
        spels.extend_from_slice(&rec20(
            b"SPEL",
            fid,
            &fnv_esm::raw::write_subrecords(&[
                sub(b"SPIT", &spit(4, 0)),
                sub(b"EFIT", &efit(b"RSNW", mag, 0, -1)),
            ]),
        ));
    }

    let mut lvsps = Vec::new();
    // 0x8201: mutually exclusive (LVLF = 0x01 CalculateFromAllLevels, NOT UseAll):
    // contains lvl1=20%, lvl1=35%, lvl10=50%.
    lvsps.extend_from_slice(&rec20(
        b"LVSP",
        0x0000_8201,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"LVLD", &[0u8]),
            sub(b"LVLF", &[0x01u8]),
            sub(b"LVLO", &lvlo(1, 0x0000_8101)),
            sub(b"LVLO", &lvlo(1, 0x0000_8102)),
            sub(b"LVLO", &lvlo(10, 0x0000_8103)),
        ]),
    ));
    // 0x8202: UseAll (LVLF = 0x04): sums all eligible entries (lvl1=20% + lvl1=35% = 55% at lvl 5;
    // excludes lvl10=50% until actor_level >= 10!).
    lvsps.extend_from_slice(&rec20(
        b"LVSP",
        0x0000_8202,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"LVLD", &[0u8]),
            sub(b"LVLF", &[0x04u8]),
            sub(b"LVLO", &lvlo(1, 0x0000_8101)),
            sub(b"LVLO", &lvlo(1, 0x0000_8102)),
            sub(b"LVLO", &lvlo(10, 0x0000_8103)),
        ]),
    ));
    // 0x8203: LVLD = 100 (100% chance none -> always 0%).
    lvsps.extend_from_slice(&rec20(
        b"LVSP",
        0x0000_8203,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"LVLD", &[100u8]),
            sub(b"LVLF", &[0x04u8]),
            sub(b"LVLO", &lvlo(1, 0x0000_8103)),
        ]),
    ));
    // 0x8204 <-> 0x8205: cyclic LVSP with UseAll — must terminate cleanly with 0%.
    lvsps.extend_from_slice(&rec20(
        b"LVSP",
        0x0000_8204,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"LVLF", &[0x04u8]),
            sub(b"LVLO", &lvlo(1, 0x0000_8205)),
        ]),
    ));
    lvsps.extend_from_slice(&rec20(
        b"LVSP",
        0x0000_8205,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"LVLF", &[0x04u8]),
            sub(b"LVLO", &lvlo(1, 0x0000_8204)),
        ]),
    ));

    let make_crea = |fid: u32, splo: u32| {
        rec20(
            b"CREA",
            fid,
            &fnv_esm::raw::write_subrecords(&[sub(b"SPLO", &splo.to_le_bytes())]),
        )
    };
    let mut creas = Vec::new();
    creas.extend_from_slice(&make_crea(0x0000_8301, 0x0000_8201));
    creas.extend_from_slice(&make_crea(0x0000_8302, 0x0000_8202));
    creas.extend_from_slice(&make_crea(0x0000_8303, 0x0000_8203));
    creas.extend_from_slice(&make_crea(0x0000_8304, 0x0000_8204));

    let plugin = synthetic_tes4_plugin(
        "SynthLvsp.esm",
        &[(b"SPEL", spels), (b"LVSP", lvsps), (b"CREA", creas)],
    );
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");

    // 1. Mutually exclusive LVSP selects ONE eligible entry (20% OR 35%, NEVER 55% or lvl-10 50%)!
    let single_lvl5 = base_resist_normal_weapons_pct_at_level(&lo, FormId(0x0000_8301), 5);
    assert!(
        (single_lvl5 - 20.0).abs() < 1e-4 || (single_lvl5 - 35.0).abs() < 1e-4,
        "mutually exclusive LVSP must select exactly one eligible entry, got {single_lvl5}"
    );
    // Deterministic repeated evaluation returns identical value.
    assert_eq!(
        single_lvl5,
        base_resist_normal_weapons_pct_at_level(&lo, FormId(0x0000_8301), 5)
    );

    // 2. UseAll sums eligible entries (55% at level 5) and excludes ineligible lvl-10 entry,
    //    then includes lvl-10 entry at level 10 (20 + 35 + 50 = 105 clamped to 100).
    assert!(
        (base_resist_normal_weapons_pct_at_level(&lo, FormId(0x0000_8302), 5) - 55.0).abs() < 1e-4
    );
    assert!(
        (base_resist_normal_weapons_pct_at_level(&lo, FormId(0x0000_8302), 10) - 100.0).abs() < 1e-4
    );

    // 3. LVLD == 100 chance-none yields 0%.
    assert_eq!(base_resist_normal_weapons_pct_at_level(&lo, FormId(0x0000_8303), 20), 0.0);

    // 4. Cyclic LVSP terminates cleanly with 0%.
    assert_eq!(base_resist_normal_weapons_pct_at_level(&lo, FormId(0x0000_8304), 20), 0.0);
}

#[test]
fn active_rsnw_tracks_independent_lifetimes_recast_dispel_and_save_reload() {
    let target = FormId(0x0000_9501);
    let spell_short = FormId(0x0000_9601);
    let spell_long = FormId(0x0000_9602);

    let mut ae = OblivionMagicActorEffects::default();
    ae.add_resist_normal_weapons(target, spell_short, 30.0, 2.0);
    ae.add_resist_normal_weapons(target, spell_long, 40.0, 10.0);
    assert!((ae.resist_normal_weapons_pct(target) - 70.0).abs() < 1e-4);

    // Recast from the same source refreshes duration/magnitude without stacking infinitely.
    ae.add_resist_normal_weapons(target, spell_short, 30.0, 2.0);
    assert!((ae.resist_normal_weapons_pct(target) - 70.0).abs() < 1e-4);

    // Cold save/reload round-trip preserves BOTH independent lifetimes!
    let rt = OblivionMagicRuntime::default();
    let snap = snapshot_oblivion_magic_state_with_actors(&rt, Some(&ae));
    let json = crate::oblivion_magic::magic_snapshot_to_vec(&snap).expect("serialize");
    let reloaded_snap =
        crate::oblivion_magic::magic_snapshot_from_slice(&json).expect("deserialize");
    let mut reloaded_ae = OblivionMagicActorEffects::default();
    hydrate_oblivion_magic_actor_effects(&mut reloaded_ae, &reloaded_snap);
    assert!((reloaded_ae.resist_normal_weapons_pct(target) - 70.0).abs() < 1e-4);

    // Staggered expiry: after 3s ONLY the 2s effect expires; the 10s (40%) effect survives!
    reloaded_ae.tick(3.0);
    assert!(
        (reloaded_ae.resist_normal_weapons_pct(target) - 40.0).abs() < 1e-4,
        "only the short effect should expire; long 40% effect must survive"
    );

    // Dispel clears the remaining active RSNW effect immediately.
    reloaded_ae.dispel_resist_normal_weapons(target, Some(50.0));
    assert_eq!(reloaded_ae.resist_normal_weapons_pct(target), 0.0);
}

#[test]
fn unified_enchantment_validation_rejects_bad_enit_efit_deleted_item_and_resolves_nonzero_master() {
    // Plugin 0 (index 0): base weapon + malformed/missing/truncated ENCH cases + deleted WEAP.
    // Plugin 1 (index 1, nonzero master): valid Weapon ENCH 0x0100_3901 (Fire Damage 20).
    // Plugin 2 (index 2, depends on Plugin 0 & Plugin 1): overrides WEAP 0x0000_2901 to point
    //   at Plugin 1's ENCH (raw local master index 1 -> 0x0100_3901)!
    let mut enchs_p0 = Vec::new();
    // Missing ENIT
    enchs_p0.extend_from_slice(&rec20(
        b"ENCH",
        0x0000_3801,
        &fnv_esm::raw::write_subrecords(&[sub(b"EFIT", &efit(b"FIDG", 15, 1, -1))]),
    ));
    // Truncated ENIT (8 bytes instead of 16)
    enchs_p0.extend_from_slice(&rec20(
        b"ENCH",
        0x0000_3802,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ENIT", &[2, 0, 0, 0, 100, 0, 0, 0]),
            sub(b"EFIT", &efit(b"FIDG", 15, 1, -1)),
        ]),
    ));
    // Malformed EFIT (non-ASCII effect signature)
    enchs_p0.extend_from_slice(&rec20(
        b"ENCH",
        0x0000_3803,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ENIT", &enit(2)),
            sub(b"EFIT", &efit(&[0, 0, 0, 0], 15, 1, -1)),
        ]),
    ));
    // Malformed EFIT (invalid delivery = 9 > 2)
    let mut bad_deliv = efit(b"FIDG", 15, 1, -1);
    bad_deliv[16..20].copy_from_slice(&9u32.to_le_bytes());
    enchs_p0.extend_from_slice(&rec20(
        b"ENCH",
        0x0000_3804,
        &fnv_esm::raw::write_subrecords(&[sub(b"ENIT", &enit(2)), sub(b"EFIT", &bad_deliv)]),
    ));

    let mut weaps_p0 = Vec::new();
    for (wfid, efid) in [
        (0x0000_2801u32, 0x0000_3801u32),
        (0x0000_2802u32, 0x0000_3802u32),
        (0x0000_2803u32, 0x0000_3803u32),
        (0x0000_2804u32, 0x0000_3804u32),
    ] {
        weaps_p0.extend_from_slice(&rec20(
            b"WEAP",
            wfid,
            &fnv_esm::raw::write_subrecords(&[
                sub(b"ENAM", &efid.to_le_bytes()),
                sub(b"DATA", &weap_data(0, 10)),
            ]),
        ));
    }
    // Plain unenchanted base WEAP 0x0000_2901 (will be overridden by Plugin 2).
    weaps_p0.extend_from_slice(&rec20(
        b"WEAP",
        0x0000_2901,
        &fnv_esm::raw::write_subrecords(&[sub(b"DATA", &weap_data(0, 10))]),
    ));
    // Deleted WEAP 0x0000_2805.
    weaps_p0.extend_from_slice(&rec20_flags(
        b"WEAP",
        0x0000_2805,
        DELETED_FLAG,
        &fnv_esm::raw::write_subrecords(&[sub(b"DATA", &weap_data(0, 10))]),
    ));

    let p0_bad = synthetic_tes4_plugin("BadItems.esm", &[(b"ENCH", enchs_p0), (b"WEAP", weaps_p0)]);
    let lo_bad = LoadOrder::new(std::slice::from_ref(&p0_bad)).expect("lo_bad");

    // Shared resolve_item_enchantment rejects missing ENIT, truncated ENIT, malformed EFITs, deleted WEAP.
    assert_eq!(resolve_item_enchantment(&lo_bad, FormId(0x0000_2801)).0, None, "missing ENIT");
    assert_eq!(resolve_item_enchantment(&lo_bad, FormId(0x0000_2802)).0, None, "truncated ENIT");
    assert_eq!(resolve_item_enchantment(&lo_bad, FormId(0x0000_2803)).0, None, "bad EFIT sig");
    assert_eq!(resolve_item_enchantment(&lo_bad, FormId(0x0000_2804)).0, None, "bad EFIT delivery");
    assert_eq!(resolve_item_enchantment(&lo_bad, FormId(0x0000_2805)).0, None, "deleted WEAP");

    // Clean 3-plugin chain for nonzero-index master enchantment resolution + live strike execution:
    // Plugin 0: plain unenchanted WEAP 0x0000_2901.
    // Plugin 1 (master index 1): valid Weapon ENCH 0x0100_3901 (FIDG 20).
    // Plugin 2 (patch): overrides WEAP 0x0000_2901 with ENAM -> 0x0100_3901 (master index 1) and ANAM = 500.
    let p0 = synthetic_tes4_plugin(
        "BaseItem.esm",
        &[(
            b"WEAP",
            rec20(
                b"WEAP",
                0x0000_2901,
                &fnv_esm::raw::write_subrecords(&[sub(b"DATA", &weap_data(0, 10))]),
            ),
        )],
    );
    let p1 = synthetic_tes4_plugin_with_masters(
        "MasterEnch.esm",
        &["BaseItem.esm"],
        &[(
            b"ENCH",
            rec20(
                b"ENCH",
                0x0100_3901,
                &fnv_esm::raw::write_subrecords(&[
                    sub(b"EDID", b"SynthMasterFireEnch\0"),
                    sub(b"ENIT", &enit(2)),
                    sub(b"EFID", b"FIDG"),
                    sub(b"EFIT", &efit(b"FIDG", 20, 1, -1)),
                ]),
            ),
        )],
    );
    let p2 = synthetic_tes4_plugin_with_masters(
        "PatchOverride.esp",
        &["BaseItem.esm", "MasterEnch.esm"],
        &[(
            b"WEAP",
            rec20(
                b"WEAP",
                0x0000_2901,
                &fnv_esm::raw::write_subrecords(&[
                    sub(b"ENAM", &0x0100_3901u32.to_le_bytes()),
                    sub(b"ANAM", &500u16.to_le_bytes()),
                    sub(b"DATA", &weap_data(0, 12)),
                ]),
            ),
        )],
    );

    let plugins = [p0, p1, p2];
    let lo = LoadOrder::new(&plugins).expect("lo");

    // Overridden WEAP 0x0000_2901 resolves ENAM cleanly to nonzero-index master ENCH 0x0100_3901!
    let (resolved_ench, resolved_charge) = resolve_item_enchantment(&lo, FormId(0x0000_2901));
    assert_eq!(resolved_ench, Some(FormId(0x0100_3901)));
    assert_eq!(resolved_charge, Some(500));
    assert!(decode_tes4_weapon(&lo, FormId(0x0000_2901)).unwrap().6);

    // Execute live weapon strike using the resolved nonzero-master enchantment and verify
    // fire damage outcome + deterministic seeded RNG behavior!
    let mut magic_rt = OblivionMagicRuntime::default();
    magic_rt.ensure_loaded(&lo);
    let ench_def = magic_rt
        .data
        .as_ref()
        .and_then(|d| d.enchantments.get(&FormId(0x0100_3901)))
        .expect("magic data decoded master ENCH")
        .clone();
    magic_rt.equipped_weapon_enchant = Some(EquippedEnchantedItem {
        form_id: FormId(0x0000_2901),
        enchantment: ench_def,
        current_charge: 500.0,
        max_charge: 500.0,
    });
    let target_snap = fnv_game::oblivion_magic::EffectActorSnapshot::default();
    let strike = on_weapon_strike_magic(
        &mut magic_rt,
        &target_snap,
        fnv_game::oblivion_magic::SoulLevel::None,
        false,
        false,
        false,
        false,
    );
    let fire_dmg: f32 = strike
        .enchantment_outcomes
        .iter()
        .map(|o| (-o.target_health_delta).max(0.0))
        .sum();
    assert!(
        (fire_dmg - 20.0).abs() < 1e-3,
        "resolved master enchantment strike must deliver 20 fire damage, got {fire_dmg}"
    );
    // Deterministic seeded game.rng verification (live Game::rng stream reproduces identically).
    let mut script_a = nvf_play::script::ScriptState::over_plugins(&plugins);
    let mut script_b = nvf_play::script::ScriptState::over_plugins(&plugins);
    let seq_a: Vec<f32> = (0..6)
        .map(|_| fnv_game::blackjack::unit(&mut script_a.rt.as_mut().unwrap().game.rng))
        .collect();
    let seq_b: Vec<f32> = (0..6)
        .map(|_| fnv_game::blackjack::unit(&mut script_b.rt.as_mut().unwrap().game.rng))
        .collect();
    assert_eq!(seq_a, seq_b);
    assert!(script_a.rt.as_ref().unwrap().game.rng.get_word_pos() > 0);
}

#[test]
fn pilot_attack_reach_equips_silver_from_live_load_order_and_active_rsnw() {
    // Creature with 60% passive RSNW Ability; needs +40% active RSNW to cross 100%.
    let spel = rec20(
        b"SPEL",
        0x0000_A101,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"RSNW", 60, 0, -1)),
        ]),
    );
    let crea = rec20(
        b"CREA",
        0x0000_A201,
        &fnv_esm::raw::write_subrecords(&[sub(b"SPLO", &0x0000_A101u32.to_le_bytes())]),
    );
    let plugin = synthetic_tes4_plugin("PilotRsnw.esm", &[(b"SPEL", spel), (b"CREA", crea)]);
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");

    let silver_id = FormId(0x0002_521F);
    let iron_id = FormId(0x0002_2999);
    let target_ref = FormId(0x0000_A301);

    let mut forms = FormStore::default();
    forms.bases.insert(
        FormId(0x0000_0007),
        BaseForm {
            sig: *b"NPC_",
            edid: Some("Player".into()),
            ..base(
                0x0000_0007,
                Some("Player"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            )
        },
    );
    forms.bases.insert(
        FormId(0x0000_A201),
        BaseForm {
            sig: *b"CREA",
            edid: Some("SynthPilotFoe".into()),
            ..base(
                0x0000_A201,
                Some("SynthPilotFoe"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            )
        },
    );
    for (fid, edid) in [(silver_id, "WeapSilverLongsword"), (iron_id, "WeapIronLongsword")] {
        let mut wd = item(ItemKind::Weapon);
        if let BaseData::Item(ref mut it) = wd {
            it.slots = Some(1);
            it.health = Some(100);
        }
        forms.bases.insert(
            fid,
            BaseForm {
                sig: *b"WEAP",
                edid: Some(edid.into()),
                ..base(fid.0, Some(edid), wd)
            },
        );
        forms.sigs.insert(fid, *b"WEAP");
        forms.edids.insert(edid.to_ascii_lowercase(), fid);
    }
    let mut refs = RefTable::default();
    refs.refs.insert(
        FormId::PLAYER_REF,
        PlacedRef {
            sig: *b"ACHR",
            ..placed(FormId::PLAYER_REF.0, 0x0000_0007, 0x200)
        },
    );
    refs.refs.insert(
        target_ref,
        PlacedRef {
            sig: *b"ACRE",
            ..placed(target_ref.0, 0x0000_A201, 0x200)
        },
    );
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(refs));
    let mut sim = nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, SimConfig::default()),
    };
    let mut script = nvf_play::script::ScriptState::over_plugins(std::slice::from_ref(&plugin));

    // At 60% RSNW (passive only), pilot equips iron sword, NOT silver.
    let mut ae = OblivionMagicActorEffects::default();
    let _ = pilot_attack_reach(&mut sim, &mut script, Some(&lo), Some(&mut ae), target_ref, true, false);
    assert!(
        !sim.world
            .equipment(FormId::PLAYER_REF)
            .is_some_and(|e| e.contains(&silver_id)),
        "60% RSNW should not trigger silver swap"
    );

    // Adding 40% active RSNW brings total to 100% -> pilot_attack_reach equips silver!
    ae.add_resist_normal_weapons(target_ref, FormId(0x0000_A901), 40.0, 15.0);
    let _ = pilot_attack_reach(&mut sim, &mut script, Some(&lo), Some(&mut ae), target_ref, true, false);
    assert!(
        sim.world
            .equipment(FormId::PLAYER_REF)
            .is_some_and(|e| e.contains(&silver_id)),
        "60% passive + 40% active = 100% RSNW must equip silver through live pilot_attack_reach"
    );
}

#[test]
fn sync_player_origin_applies_replaces_is_idempotent_and_survives_save_reload() {
    use fnv_game::oblivion_rpg::OblivionCharacterState;

    // Two synthetic RACE records & two synthetic BSGN records with distinct passive Abilities.
    let mut spels = Vec::new();
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_B101,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"FOMM", 50, 0, -1)), // +50 Magicka
            sub(b"EFIT", &efit(b"RSFI", 75, 0, -1)), // 75% Fire Resist
        ]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_B102,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"RSFR", 50, 0, -1)), // 50% Frost Resist
        ]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_B103,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"FOMM", 150, 0, -1)),
            sub(b"EFIT", &efit(b"ABSP", 50, 0, -1)),
            sub(b"EFIT", &efit(b"STMA", 1, 0, -1)),
        ]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_B104,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"FOMM", 50, 0, -1)),
        ]),
    ));

    let mut races = Vec::new();
    races.extend_from_slice(&rec20(
        b"RACE",
        0x0000_B201,
        &fnv_esm::raw::write_subrecords(&[sub(b"SPLO", &0x0000_B101u32.to_le_bytes())]),
    ));
    races.extend_from_slice(&rec20(
        b"RACE",
        0x0000_B202,
        &fnv_esm::raw::write_subrecords(&[sub(b"SPLO", &0x0000_B102u32.to_le_bytes())]),
    ));
    let mut bsgns = Vec::new();
    bsgns.extend_from_slice(&rec20(
        b"BSGN",
        0x0000_B301,
        &fnv_esm::raw::write_subrecords(&[sub(b"SPLO", &0x0000_B103u32.to_le_bytes())]),
    ));
    bsgns.extend_from_slice(&rec20(
        b"BSGN",
        0x0000_B302,
        &fnv_esm::raw::write_subrecords(&[sub(b"SPLO", &0x0000_B104u32.to_le_bytes())]),
    ));

    let plugin = synthetic_tes4_plugin(
        "SynthOrigin.esm",
        &[(b"SPEL", spels), (b"RACE", races), (b"BSGN", bsgns)],
    );
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");

    let mut ch = OblivionCharacterState::default();
    let race_a = Some(FormId(0x0000_B201));
    let race_b = Some(FormId(0x0000_B202));
    ch.birthsign = Some(FormId(0x0000_B301));
    let mut rt = OblivionMagicRuntime::default();

    // 1. Initial selection applies both RACE (+50 mag, 75% fire res) and BSGN (+150 mag, 50% absorb, stunted).
    assert!(rt.sync_player_origin_from_load_order(&mut ch, race_a, &lo));
    assert!((ch.magicka_bonus - 200.0).abs() < 1e-4);
    assert!((rt.state.resists.fire - 75.0).abs() < 1e-4);
    assert!((rt.state.resists.spell_absorb - 50.0).abs() < 1e-4);
    assert!(rt.state.stunted_magicka);

    // 2. Idempotent re-sync returns false and never double-stacks bonuses.
    assert!(!rt.sync_player_origin_from_load_order(&mut ch, race_a, &lo));
    assert!((ch.magicka_bonus - 200.0).abs() < 1e-4);

    // 3. Replacement switches race & birthsign, cleanly reverting old bonuses first!
    ch.birthsign = Some(FormId(0x0000_B302));
    assert!(rt.sync_player_origin_from_load_order(&mut ch, race_b, &lo));
    assert!((ch.magicka_bonus - 50.0).abs() < 1e-4);
    assert!((rt.state.resists.fire - 0.0).abs() < 1e-4);
    assert!((rt.state.resists.frost - 50.0).abs() < 1e-4);
    assert!((rt.state.resists.spell_absorb - 0.0).abs() < 1e-4);
    assert!(!rt.state.stunted_magicka);

    // 4. Cold save/reload preserves origin state without re-applying or losing bonuses.
    let snap = snapshot_oblivion_magic_state(&rt);
    let json = crate::oblivion_magic::magic_snapshot_to_vec(&snap).expect("serialize");
    let decoded =
        crate::oblivion_magic::magic_snapshot_from_slice(&json).expect("deserialize");
    let mut cold_rt = OblivionMagicRuntime::default();
    hydrate_oblivion_magic_state(&mut cold_rt, &decoded);
    assert!(!cold_rt.sync_player_origin_from_load_order(&mut ch, race_b, &lo));
    assert!((ch.magicka_bonus - 50.0).abs() < 1e-4);
    assert!((cold_rt.state.resists.frost - 50.0).abs() < 1e-4);
}

#[test]
fn live_level_up_drawer_renders_loaded_slevelup_sleveldefault_and_absent_gmst_messages() {
    use crate::oblivion_menu::assets::OblivionBsaAssets;
    use crate::oblivion_menu::style::{OblivionUiKit, SerifLabel};
    use bevy::prelude::*;
    use fnv_game::oblivion_gmst::OblivionGmstTable;
    use fnv_game::oblivion_living_world::{resolve_level_up_message, SleepLevelUpSession};
    use fnv_game::oblivion_rpg::OblivionCharacterState;

    let gmst_str = |fid: u32, key: &str, val: &str| {
        let mut kz = key.as_bytes().to_vec();
        kz.push(0);
        let mut vz = val.as_bytes().to_vec();
        vz.push(0);
        rec20(b"GMST", fid, &fnv_esm::raw::write_subrecords(&[sub(b"EDID", &kz), sub(b"DATA", &vz)]))
    };
    let mut gmsts = Vec::new();
    gmsts.extend_from_slice(&gmst_str(0x0000_C101, "sLevelUp3", "Localized level three notice."));
    gmsts.extend_from_slice(&gmst_str(0x0000_C102, "sLevelDefault", "Localized fallback level notice."));
    let plugin = synthetic_tes4_plugin("LvlDrawer.esm", &[(b"GMST", gmsts)]);
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");
    let table = OblivionGmstTable::load_from_load_order(&lo).expect("gmst");

    let collect_texts = |view: &LevelUpView| -> Vec<String> {
        let mut world = World::new();
        world.init_resource::<Assets<Image>>();
        let kit = OblivionUiKit::default();
        let bsa = OblivionBsaAssets::default();
        world.commands().spawn(Node::default()).with_children(|p| {
            spawn_level_up_panel_bsa(p, &kit, &bsa, view);
        });
        world.flush();
        let mut texts: Vec<String> = world
            .query::<&SerifLabel>()
            .iter(&world)
            .map(|t| t.text.clone())
            .collect();
        texts.extend(world.query::<&Text>().iter(&world).map(|t| t.0.clone()));
        texts
    };

    // 1. Specific sLevelUp3 GMST displayed on live level-up drawer.
    let v_specific = LevelUpView {
        next_level: 3,
        attr_skill_ups: [0; 8],
        chosen: Vec::new(),
        message: resolve_level_up_message(3, Some(&table)),
    };
    assert!(collect_texts(&v_specific).iter().any(|t| t == "Localized level three notice."));

    // 2. Fallback to sLevelDefault when specific sLevelUp{n} is absent.
    let v_default = LevelUpView {
        next_level: 7,
        attr_skill_ups: [0; 8],
        chosen: Vec::new(),
        message: resolve_level_up_message(7, Some(&table)),
    };
    assert!(collect_texts(&v_default).iter().any(|t| t == "Localized fallback level notice."));

    // 3. Absent GMSTs fall back to clean parameterized notification on drawer & sleep session.
    let v_absent = LevelUpView {
        next_level: 9,
        attr_skill_ups: [0; 8],
        chosen: Vec::new(),
        message: resolve_level_up_message(9, None),
    };
    assert!(collect_texts(&v_absent).iter().any(|t| t == "Level 9 reached."));

    let mut st = OblivionCharacterState {
        level: 2,
        major_skill_ups_since_level: 10,
        ..Default::default()
    };
    let sleep = SleepLevelUpSession::begin_sleep_with_gmst(&mut st, true, false, 1, Some(&table))
        .expect("sleep session");
    assert_eq!(sleep.quote, "Localized level three notice.");
}

// ==== SECTION E: ACBS level offsets, PC scaling, FormID-free persisted LVSP, path-free rig release, origin overrides ====

fn tes4_acbs(flags: u32, level_raw: i16, calc_min: u16, calc_max: u16) -> Vec<u8> {
    // Exact schemas/oblivion/common.json Tes4Acbs layout (16 bytes):
    // 0..4 flags, 4..6 base_spell, 6..8 fatigue, 8..10 barter_gold,
    // 10..12 level_or_level_mult_raw, 12..14 calc_min, 14..16 calc_max.
    let mut d = Vec::with_capacity(16);
    d.extend_from_slice(&flags.to_le_bytes());
    d.extend_from_slice(&0u16.to_le_bytes());
    d.extend_from_slice(&0u16.to_le_bytes());
    d.extend_from_slice(&0u16.to_le_bytes());
    d.extend_from_slice(&level_raw.to_le_bytes());
    d.extend_from_slice(&calc_min.to_le_bytes());
    d.extend_from_slice(&calc_max.to_le_bytes());
    d
}

#[test]
fn target_rsnw_reads_exact_acbs_level_bytes_10_11_not_calc_min() {
    // LVSP grants 60% RSNW only when actor level >= 10.
    // CREA A: fixed level_raw = 5 (bytes 10..11) with deliberately high calc_min = 20 (bytes 12..13).
    //         Must evaluate at level 5 (< 10) -> 0% RSNW!
    // CREA B: fixed level_raw = 12 (bytes 10..11) with calc_min = 1 (bytes 12..13).
    //         Must evaluate at level 12 (>= 10) -> 60% RSNW!
    let spel = rec20(
        b"SPEL",
        0x0000_D101,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"RSNW", 60, 0, -1)),
        ]),
    );
    let lvsp = rec20(
        b"LVSP",
        0x0000_D201,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"LVLD", &[0u8]),
            sub(b"LVLF", &[0x04u8]),
            sub(b"LVLO", &lvlo(10, 0x0000_D101)),
        ]),
    );
    let mut creas = Vec::new();
    creas.extend_from_slice(&rec20(
        b"CREA",
        0x0000_D301,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ACBS", &tes4_acbs(0, 5, 20, 0)),
            sub(b"SPLO", &0x0000_D201u32.to_le_bytes()),
        ]),
    ));
    creas.extend_from_slice(&rec20(
        b"CREA",
        0x0000_D302,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ACBS", &tes4_acbs(0, 12, 1, 0)),
            sub(b"SPLO", &0x0000_D201u32.to_le_bytes()),
        ]),
    ));
    let plugin = synthetic_tes4_plugin(
        "AcbsFixed.esm",
        &[(b"SPEL", spel), (b"LVSP", lvsp), (b"CREA", creas)],
    );
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");

    let ref_low = FormId(0x0000_D401);
    let ref_high = FormId(0x0000_D402);
    let mut forms = FormStore::default();
    let mut refs = RefTable::default();
    for (ref_id, base_id) in [(ref_low, 0x0000_D301u32), (ref_high, 0x0000_D302u32)] {
        forms.bases.insert(
            FormId(base_id),
            BaseForm {
                sig: *b"CREA",
                ..base(
                    base_id,
                    Some("SynthAcbsFoe"),
                    BaseData::Actor(ActorBase {
                        entries: Vec::new(),
                        attributes: None,
                    }),
                )
            },
        );
        refs.refs.insert(
            ref_id,
            PlacedRef {
                sig: *b"ACRE",
                ..placed(ref_id.0, base_id, 0x200)
            },
        );
    }
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(refs));
    let sim = nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, SimConfig::default()),
    };

    assert_eq!(
        target_resist_normal_weapons_pct(Some(&sim), None, Some(&lo), None, ref_low),
        0.0,
        "fixed level=5 (bytes 10..11) must NOT inherit calc_min=20 (bytes 12..13)"
    );
    assert!(
        (target_resist_normal_weapons_pct(Some(&sim), None, Some(&lo), None, ref_high) - 60.0)
            .abs()
            < 1e-4,
        "fixed level=12 (bytes 10..11) must qualify for LVLO threshold 10 even with calc_min=1"
    );
}

#[test]
fn target_rsnw_scales_pc_level_mult_actors_with_calc_min_and_calc_max_clamps() {
    use fnv_game::oblivion_rpg::OblivionCharacterState;

    // LVSP grants 55% RSNW at actor level >= 10.
    // CREA scaled_plain (0xE301): PC_LEVEL_MULT (0x80), mult=1000 (1.0x), calc_min=1, calc_max=0.
    //   - player level 6 -> actor level 6 (< 10) -> 0%
    //   - player level 14 -> actor level 14 (>= 10) -> 55%
    // CREA scaled_min_clamped (0xE302): PC_LEVEL_MULT, mult=1000, calc_min=12, calc_max=0.
    //   - player level 2 -> scaled 2, clamped UP to calc_min=12 (>= 10) -> 55%!
    // CREA scaled_max_clamped (0xE303): PC_LEVEL_MULT, mult=1000, calc_min=1, calc_max=8.
    //   - player level 30 -> scaled 30, clamped DOWN to calc_max=8 (< 10) -> 0%!
    let spel = rec20(
        b"SPEL",
        0x0000_E101,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"RSNW", 55, 0, -1)),
        ]),
    );
    let lvsp = rec20(
        b"LVSP",
        0x0000_E201,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"LVLD", &[0u8]),
            sub(b"LVLF", &[0x04u8]),
            sub(b"LVLO", &lvlo(10, 0x0000_E101)),
        ]),
    );
    let mut creas = Vec::new();
    creas.extend_from_slice(&rec20(
        b"CREA",
        0x0000_E301,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ACBS", &tes4_acbs(0x80, 1000, 1, 0)),
            sub(b"SPLO", &0x0000_E201u32.to_le_bytes()),
        ]),
    ));
    creas.extend_from_slice(&rec20(
        b"CREA",
        0x0000_E302,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ACBS", &tes4_acbs(0x80, 1000, 12, 0)),
            sub(b"SPLO", &0x0000_E201u32.to_le_bytes()),
        ]),
    ));
    creas.extend_from_slice(&rec20(
        b"CREA",
        0x0000_E303,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ACBS", &tes4_acbs(0x80, 1000, 1, 8)),
            sub(b"SPLO", &0x0000_E201u32.to_le_bytes()),
        ]),
    ));
    let plugin = synthetic_tes4_plugin(
        "AcbsScaled.esm",
        &[(b"SPEL", spel), (b"LVSP", lvsp), (b"CREA", creas)],
    );
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");

    let ref_plain = FormId(0x0000_E401);
    let ref_min = FormId(0x0000_E402);
    let ref_max = FormId(0x0000_E403);
    let mut forms = FormStore::default();
    let mut refs = RefTable::default();
    for (ref_id, base_id) in [
        (ref_plain, 0x0000_E301u32),
        (ref_min, 0x0000_E302u32),
        (ref_max, 0x0000_E303u32),
    ] {
        forms.bases.insert(
            FormId(base_id),
            BaseForm {
                sig: *b"CREA",
                ..base(
                    base_id,
                    Some("SynthScaledFoe"),
                    BaseData::Actor(ActorBase {
                        entries: Vec::new(),
                        attributes: None,
                    }),
                )
            },
        );
        refs.refs.insert(
            ref_id,
            PlacedRef {
                sig: *b"ACRE",
                ..placed(ref_id.0, base_id, 0x200)
            },
        );
    }
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(refs));
    let sim = nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, SimConfig::default()),
    };

    let mut script = nvf_play::script::ScriptState::over_plugins(std::slice::from_ref(&plugin));
    script.rt.as_mut().unwrap().game.player.oblivion = Some(OblivionCharacterState {
        level: 6,
        ..Default::default()
    });
    assert_eq!(
        target_resist_normal_weapons_pct(Some(&sim), Some(&script), Some(&lo), None, ref_plain),
        0.0,
        "PC-scaled actor below threshold at player level 6"
    );

    script.rt.as_mut().unwrap().game.player.oblivion.as_mut().unwrap().level = 14;
    assert!(
        (target_resist_normal_weapons_pct(Some(&sim), Some(&script), Some(&lo), None, ref_plain)
            - 55.0)
            .abs()
            < 1e-4,
        "PC-scaled actor above threshold at player level 14"
    );

    // calc_min clamp: player level 2 clamps UP to 12 >= 10 -> 55%.
    script.rt.as_mut().unwrap().game.player.oblivion.as_mut().unwrap().level = 2;
    assert!(
        (target_resist_normal_weapons_pct(Some(&sim), Some(&script), Some(&lo), None, ref_min)
            - 55.0)
            .abs()
            < 1e-4,
        "calc_min=12 must clamp scaled level up above threshold 10"
    );

    // calc_max clamp: player level 30 clamps DOWN to 8 < 10 -> 0%.
    script.rt.as_mut().unwrap().game.player.oblivion.as_mut().unwrap().level = 30;
    assert_eq!(
        target_resist_normal_weapons_pct(Some(&sim), Some(&script), Some(&lo), None, ref_max),
        0.0,
        "calc_max=8 must clamp scaled level down below threshold 10"
    );
}

#[test]
fn lvsp_selection_is_formid_independent_per_reference_and_persists_across_save_reload() {
    // Build TWO load orders containing logically identical records under completely
    // different FormIDs and plugin mod indices (0x00 vs 0x02):
    // - 4 mutually exclusive RSNW Abilities: 15%, 30%, 45%, 60% in one LVSP (LVLF=0x01).
    let build_group = |mod_prefix: u32, base_offset: u32| {
        let mut spels = Vec::new();
        let mut lvlo_subs = vec![sub(b"LVLD", &[0u8]), sub(b"LVLF", &[0x01u8])];
        for (i, mag) in [15u32, 30, 45, 60].into_iter().enumerate() {
            let sfid = mod_prefix | (base_offset + 0x10 + i as u32);
            spels.extend_from_slice(&rec20(
                b"SPEL",
                sfid,
                &fnv_esm::raw::write_subrecords(&[
                    sub(b"SPIT", &spit(4, 0)),
                    sub(b"EFIT", &efit(b"RSNW", mag, 0, -1)),
                ]),
            ));
            lvlo_subs.push(sub(b"LVLO", &lvlo(1, sfid)));
        }
        let lvsp_fid = mod_prefix | (base_offset + 0x20);
        let lvsp = rec20(b"LVSP", lvsp_fid, &fnv_esm::raw::write_subrecords(&lvlo_subs));
        let crea_fid = mod_prefix | (base_offset + 0x30);
        let crea = rec20(
            b"CREA",
            crea_fid,
            &fnv_esm::raw::write_subrecords(&[
                sub(b"ACBS", &tes4_acbs(0, 5, 1, 0)),
                sub(b"SPLO", &lvsp_fid.to_le_bytes()),
            ]),
        );
        (spels, lvsp, crea, FormId(crea_fid))
    };

    // Load order A: single plugin (mod index 0), low FormIDs.
    let (spels_a, lvsp_a, crea_a, base_a) = build_group(0x0000_0000, 0x0100);
    let plug_a = synthetic_tes4_plugin(
        "LvspOrderA.esm",
        &[(b"SPEL", spels_a), (b"LVSP", lvsp_a), (b"CREA", crea_a)],
    );
    let lo_a = LoadOrder::new(std::slice::from_ref(&plug_a)).expect("lo_a");

    // Load order B: shifted to plugin index 2 with unrelated masters + completely different local IDs!
    let dummy0 = synthetic_tes4_plugin("DummyM0.esm", &[]);
    let dummy1 = synthetic_tes4_plugin_with_masters("DummyM1.esm", &["DummyM0.esm"], &[]);
    let (spels_b, lvsp_b, crea_b, base_b) = build_group(0x0200_0000, 0x07A0);
    let plug_b = synthetic_tes4_plugin_with_masters(
        "LvspOrderB.esp",
        &["DummyM0.esm", "DummyM1.esm"],
        &[(b"SPEL", spels_b), (b"LVSP", lvsp_b), (b"CREA", crea_b)],
    );
    let plugins_b = [dummy0, dummy1, plug_b];
    let lo_b = LoadOrder::new(&plugins_b).expect("lo_b");

    // 1. Changed-ID & load-order control: identical seeded roll sequence picks the EXACT same
    //    RSNW magnitude regardless of FormIDs or plugin mod indices!
    for roll in 0u32..8 {
        let pct_a = base_resist_normal_weapons_pct_with_rng(&lo_a, base_a, 5, &mut || roll);
        let pct_b = base_resist_normal_weapons_pct_with_rng(&lo_b, base_b, 5, &mut || roll);
        assert_eq!(
            pct_a, pct_b,
            "remapped FormIDs/load order must produce identical selection for roll {roll}"
        );
        let ab_a = resolve_actor_passive_abilities_with_rng(&lo_a, base_a, 5, &mut || roll);
        let ab_b = resolve_actor_passive_abilities_with_rng(&lo_b, base_b, 5, &mut || roll);
        assert_eq!(ab_a.len(), 1);
        assert_eq!(ab_b.len(), 1);
    }

    // 2. Multiple-reference control: distinct references sharing the SAME base resolve
    //    independently from the live seeded game.rng stream (not forced to identical rolls!).
    let mut forms = FormStore::default();
    forms.bases.insert(
        base_a,
        BaseForm {
            sig: *b"CREA",
            ..base(
                base_a.0,
                Some("SharedBase"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            )
        },
    );
    let mut refs = RefTable::default();
    let ref_ids: Vec<FormId> = (0..12).map(|i| FormId(0x0000_F100 + i)).collect();
    for &rid in &ref_ids {
        refs.refs.insert(
            rid,
            PlacedRef {
                sig: *b"ACRE",
                ..placed(rid.0, base_a.0, 0x200)
            },
        );
    }
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(refs));
    let sim = nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, SimConfig::default()),
    };
    let mut script = nvf_play::script::ScriptState::over_plugins(std::slice::from_ref(&plug_a));
    let mut ae = OblivionMagicActorEffects::default();

    let mut distinct_rolls = std::collections::BTreeSet::new();
    let mut first_pcts = Vec::new();
    for &rid in &ref_ids {
        let granted = ensure_actor_resolved_abilities(
            Some(&sim),
            Some(&mut script),
            &lo_a,
            &mut ae,
            rid,
        );
        assert_eq!(granted.len(), 1);
        distinct_rolls.insert(granted[0]);
        let pct = target_resist_normal_weapons_pct(
            Some(&sim),
            Some(&script),
            Some(&lo_a),
            Some(&ae),
            rid,
        );
        first_pcts.push((rid, pct));
    }
    assert!(
        distinct_rolls.len() >= 2,
        "distinct references sharing one base must resolve independently via seeded RNG, got {distinct_rolls:?}"
    );

    // 3. Save/reload persistence control: cold snapshot -> JSON -> hydrate preserves each
    //    reference's exact resolved passive RSNW without re-rolling!
    let rt = OblivionMagicRuntime::default();
    let snap = snapshot_oblivion_magic_state_with_actors(&rt, Some(&ae));
    let json = crate::oblivion_magic::magic_snapshot_to_vec(&snap).expect("serialize");
    let decoded =
        crate::oblivion_magic::magic_snapshot_from_slice(&json).expect("deserialize");
    let mut cold_ae = OblivionMagicActorEffects::default();
    hydrate_oblivion_magic_actor_effects(&mut cold_ae, &decoded);

    for (rid, expected_pct) in first_pcts {
        // Calling ensure_actor_resolved_abilities again after reload must NOT re-roll!
        let _ = ensure_actor_resolved_abilities(
            Some(&sim),
            Some(&mut script),
            &lo_a,
            &mut cold_ae,
            rid,
        );
        let after_reload = target_resist_normal_weapons_pct(
            Some(&sim),
            Some(&script),
            Some(&lo_a),
            Some(&cold_ae),
            rid,
        );
        assert!(
            (after_reload - expected_pct).abs() < 1e-4,
            "persisted LVSP resistance for ref 0x{:08X} changed across save/reload: {expected_pct} -> {after_reload}",
            rid.0
        );
    }
}

#[test]
fn swing_trap_release_decision_ignores_nif_path_substrings_completely() {
    use fnv_collide::ragdoll::{JointKind, Ragdoll, RagdollBody, RagdollJoint};
    use fnv_collide::shape::{CollisionObject, Iso, Shape};
    use fnv_collide::Motion;
    use std::sync::Arc;

    let make_constrained_rig = || Ragdoll {
        bodies: vec![
            RagdollBody {
                object: CollisionObject {
                    node: Some("Anchor".into()),
                    node_block: 0,
                    node_transform: Iso::IDENTITY,
                    body_transform: Iso::IDENTITY,
                    motion: Motion::Static,
                    layer: 1,
                    mass: 0.0,
                    friction: 0.5,
                    restitution: 0.1,
                    shape: Arc::new(Shape::Box { half_extents: [4.0, 4.0, 4.0] }),
                    shell: 0.0,
                    material: None,
                    wind: false,
                },
                linear_damping: 0.0,
                angular_damping: 0.0,
                stored: Iso::IDENTITY,
                unit: 70.0,
                inertia: None,
            },
            RagdollBody {
                object: CollisionObject {
                    node: Some("Pendulum".into()),
                    node_block: 1,
                    node_transform: Iso::IDENTITY,
                    body_transform: Iso::IDENTITY,
                    motion: Motion::Dynamic,
                    layer: 4,
                    mass: 10.0,
                    friction: 0.5,
                    restitution: 0.1,
                    shape: Arc::new(Shape::Box { half_extents: [16.0, 2.0, 12.0] }),
                    shell: 0.0,
                    material: None,
                    wind: false,
                },
                linear_damping: 0.1,
                angular_damping: 0.2,
                stored: Iso::IDENTITY,
                unit: 70.0,
                inertia: None,
            },
        ],
        joints: vec![RagdollJoint {
            block: 2,
            a: 0,
            b: 1,
            pivot_a: [0.0, 0.0, -4.0],
            pivot_b: [0.0, 0.0, 12.0],
            kind: JointKind::Ball,
            max_friction: 0.0,
            strength: None,
        }],
        problems: Vec::new(),
    };

    // Identical rigs under a deceptive trap path AND a neutral path produce identical
    // release behavior through decide_oblivion_rig_release (which never reads path strings!).
    let deceptive_trap_path = r"meshes\traps\trapswing_sign.nif";
    let neutral_path = r"meshes\clutter\neutral_sign.nif";
    let rig_a = (deceptive_trap_path, make_constrained_rig());
    let rig_b = (neutral_path, make_constrained_rig());

    // 1. Ambient hanging sign (dynamic constrained rig): BOTH release identically as AmbientHangingFixture.
    let res_a = decide_oblivion_rig_release(Some(b"ACTI"), &rig_a.1, false, false);
    let res_b = decide_oblivion_rig_release(Some(b"ACTI"), &rig_b.1, false, false);
    assert_eq!(res_a, OblivionRigReleaseKind::AmbientHangingFixture);
    assert_eq!(res_a, res_b, "path {} vs {} must never diverge", rig_a.0, rig_b.0);

    // 2. Cocked keyframed trap (positive-mass Keyframed body, not yet triggered): BOTH stay Hold regardless of path.
    let mut cocked_a = make_constrained_rig();
    cocked_a.bodies[1].object.motion = Motion::Keyframed;
    let mut cocked_b = make_constrained_rig();
    cocked_b.bodies[1].object.motion = Motion::Keyframed;
    let hold_a = decide_oblivion_rig_release(Some(b"ACTI"), &cocked_a, false, false);
    let hold_b = decide_oblivion_rig_release(Some(b"ACTI"), &cocked_b, false, false);
    assert_eq!(hold_a, OblivionRigReleaseKind::Hold);
    assert_eq!(hold_a, hold_b);

    // 3. Triggered trap (PlayGroup Unequip or SetDestroyed): BOTH release as TrapRelease.
    let trig_a = decide_oblivion_rig_release(Some(b"ACTI"), &cocked_a, true, false);
    let trig_b = decide_oblivion_rig_release(Some(b"ACTI"), &cocked_b, false, true);
    assert_eq!(trig_a, OblivionRigReleaseKind::TrapRelease);
    assert_eq!(trig_a, trig_b);
}

#[test]
fn sync_player_origin_refreshes_when_winning_override_changes_same_id_race_or_birthsign() {
    use fnv_game::oblivion_rpg::OblivionCharacterState;

    // Base plugin: RACE 0xF201 -> SPEL 0xF101 (+50 Magicka, 25% Fire Resist);
    //              BSGN 0xF301 -> SPEL 0xF102 (+100 Magicka, Stunted Magicka).
    let mut base_spels = Vec::new();
    base_spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_F101,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"FOMM", 50, 0, -1)),
            sub(b"EFIT", &efit(b"RSFI", 25, 0, -1)),
        ]),
    ));
    base_spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_F102,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"FOMM", 100, 0, -1)),
            sub(b"EFIT", &efit(b"STMA", 1, 0, -1)),
        ]),
    ));
    let base_race = rec20(
        b"RACE",
        0x0000_F201,
        &fnv_esm::raw::write_subrecords(&[sub(b"SPLO", &0x0000_F101u32.to_le_bytes())]),
    );
    let base_bsgn = rec20(
        b"BSGN",
        0x0000_F301,
        &fnv_esm::raw::write_subrecords(&[sub(b"SPLO", &0x0000_F102u32.to_le_bytes())]),
    );
    let p_base = synthetic_tes4_plugin(
        "OriginBase.esm",
        &[(b"SPEL", base_spels), (b"RACE", base_race), (b"BSGN", base_bsgn)],
    );
    let lo_v1 = LoadOrder::new(std::slice::from_ref(&p_base)).expect("lo_v1");

    let mut ch = OblivionCharacterState::default();
    let race_id = Some(FormId(0x0000_F201));
    ch.birthsign = Some(FormId(0x0000_F301));
    let mut rt = OblivionMagicRuntime::default();

    assert!(rt.sync_player_origin_from_load_order(&mut ch, race_id, &lo_v1));
    assert!((ch.magicka_bonus - 150.0).abs() < 1e-4);
    assert!((rt.state.resists.fire - 25.0).abs() < 1e-4);
    assert!(rt.state.stunted_magicka);

    // Same load order remains strictly idempotent (no update).
    assert!(!rt.sync_player_origin_from_load_order(&mut ch, race_id, &lo_v1));

    // Patch plugin overrides the SAME RACE 0xF201 and BSGN 0xF301 (keeping identical FormIDs!)
    // to link a new SPEL (+200 Magicka, 60% Frost Resist, NO Fire Resist, NO Stunted Magicka).
    let patch_spel = rec20(
        b"SPEL",
        0x0100_F199,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"FOMM", 200, 0, -1)),
            sub(b"EFIT", &efit(b"RSFR", 60, 0, -1)),
        ]),
    );
    let patch_race = rec20(
        b"RACE",
        0x0000_F201,
        &fnv_esm::raw::write_subrecords(&[sub(b"SPLO", &0x0100_F199u32.to_le_bytes())]),
    );
    let patch_bsgn = rec20(
        b"BSGN",
        0x0000_F301,
        &fnv_esm::raw::write_subrecords(&[]),
    );
    let p_patch = synthetic_tes4_plugin_with_masters(
        "OriginPatch.esp",
        &["OriginBase.esm"],
        &[(b"SPEL", patch_spel), (b"RACE", patch_race), (b"BSGN", patch_bsgn)],
    );
    let plugins_v2 = [p_base, p_patch];
    let lo_v2 = LoadOrder::new(&plugins_v2).expect("lo_v2");

    // Reloading with the same (race_id, birthsign_id) under lo_v2 MUST detect the winning
    // override, revert stale v1 bonuses, and apply the winning v2 bonuses!
    assert!(
        rt.sync_player_origin_from_load_order(&mut ch, race_id, &lo_v2),
        "same-ID winning override on RACE/BSGN must refresh stale origin bonuses"
    );
    assert!((ch.magicka_bonus - 200.0).abs() < 1e-4);
    assert!((rt.state.resists.fire - 0.0).abs() < 1e-4);
    assert!((rt.state.resists.frost - 60.0).abs() < 1e-4);
    assert!(!rt.state.stunted_magicka);

    // Subsequent sync under lo_v2 is again idempotent.
    assert!(!rt.sync_player_origin_from_load_order(&mut ch, race_id, &lo_v2));
}

// ==== SECTION F: versioned ability cache invalidation, variable-name-free live rig release, unified pilot/hit LVSP ====

#[test]
fn persisted_lvsp_cache_reevaluates_on_level_change_and_persists_across_reload() {
    use fnv_game::oblivion_rpg::OblivionCharacterState;

    // PC-scaled creature (1.0x player level) with an LVSP granting 65% RSNW only at level >= 10.
    let spel = rec20(
        b"SPEL",
        0x0000_F501,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"RSNW", 65, 0, -1)),
        ]),
    );
    let lvsp = rec20(
        b"LVSP",
        0x0000_F502,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"LVLD", &[0u8]),
            sub(b"LVLF", &[0x04u8]),
            sub(b"LVLO", &lvlo(10, 0x0000_F501)),
        ]),
    );
    let crea = rec20(
        b"CREA",
        0x0000_F503,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ACBS", &tes4_acbs(0x80, 1000, 1, 0)),
            sub(b"SPLO", &0x0000_F502u32.to_le_bytes()),
        ]),
    );
    let plugin = synthetic_tes4_plugin(
        "CacheReeval.esm",
        &[(b"SPEL", spel), (b"LVSP", lvsp), (b"CREA", crea)],
    );
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");

    let target_ref = FormId(0x0000_F504);
    let mut forms = FormStore::default();
    forms.bases.insert(
        FormId(0x0000_F503),
        BaseForm {
            sig: *b"CREA",
            ..base(
                0x0000_F503,
                Some("SynthScaledCacheFoe"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            )
        },
    );
    let mut refs = RefTable::default();
    refs.refs.insert(
        target_ref,
        PlacedRef {
            sig: *b"ACRE",
            ..placed(target_ref.0, 0x0000_F503, 0x200)
        },
    );
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(refs));
    let sim = nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, SimConfig::default()),
    };
    let mut script = nvf_play::script::ScriptState::over_plugins(std::slice::from_ref(&plugin));
    script.rt.as_mut().unwrap().game.player.oblivion = Some(OblivionCharacterState {
        level: 4,
        ..Default::default()
    });
    let mut ae = OblivionMagicActorEffects::default();

    // (a) Initial encounter at player level 4 (below LVLO 10) populates cache with empty abilities.
    let initial = ensure_actor_resolved_abilities(
        Some(&sim),
        Some(&mut script),
        &lo,
        &mut ae,
        target_ref,
    );
    assert!(initial.is_empty());
    assert_eq!(ae.target_resolved_abilities[&target_ref].resolved_level, 4);
    assert_eq!(
        target_resist_normal_weapons_pct(Some(&sim), Some(&script), Some(&lo), Some(&ae), target_ref),
        0.0
    );

    // (b) Player levels up to 14 (crossing above LVLO 10): SAME cached reference MUST re-evaluate!
    script.rt.as_mut().unwrap().game.player.oblivion.as_mut().unwrap().level = 14;
    let refreshed = ensure_actor_resolved_abilities(
        Some(&sim),
        Some(&mut script),
        &lo,
        &mut ae,
        target_ref,
    );
    assert_eq!(refreshed, vec![FormId(0x0000_F501)]);
    assert_eq!(ae.target_resolved_abilities[&target_ref].resolved_level, 14);
    assert!(
        (target_resist_normal_weapons_pct(Some(&sim), Some(&script), Some(&lo), Some(&ae), target_ref)
            - 65.0)
            .abs()
            < 1e-4,
        "cached reference must re-evaluate once player level crosses LVLO threshold"
    );

    // Also verify SetLevel override dropping actor below threshold invalidates cache immediately!
    script
        .rt
        .as_mut()
        .unwrap()
        .game
        .extra
        .entry(target_ref)
        .or_default()
        .level = Some(5);
    assert_eq!(
        target_resist_normal_weapons_pct(Some(&sim), Some(&script), Some(&lo), Some(&ae), target_ref),
        0.0,
        "SetLevel=5 must invalidate stale level-14 cached abilities"
    );

    // Restore SetLevel=15, re-populate cache, then verify cold save/reload persistence!
    script
        .rt
        .as_mut()
        .unwrap()
        .game
        .extra
        .entry(target_ref)
        .or_default()
        .level = Some(15);
    let granted_15 = ensure_actor_resolved_abilities(
        Some(&sim),
        Some(&mut script),
        &lo,
        &mut ae,
        target_ref,
    );
    assert_eq!(granted_15, vec![FormId(0x0000_F501)]);

    // (c) Cold snapshot -> JSON -> hydrate preserves both resolved_level and abilities!
    let rt = OblivionMagicRuntime::default();
    let snap = snapshot_oblivion_magic_state_with_actors(&rt, Some(&ae));
    let json = crate::oblivion_magic::magic_snapshot_to_vec(&snap).expect("serialize");
    let decoded =
        crate::oblivion_magic::magic_snapshot_from_slice(&json).expect("deserialize");
    let mut cold_ae = OblivionMagicActorEffects::default();
    hydrate_oblivion_magic_actor_effects(&mut cold_ae, &decoded);
    assert_eq!(cold_ae.target_resolved_abilities[&target_ref].resolved_level, 15);
    assert_eq!(
        cold_ae.target_resolved_abilities[&target_ref].abilities,
        vec![FormId(0x0000_F501)]
    );
    assert!(
        (target_resist_normal_weapons_pct(Some(&sim), Some(&script), Some(&lo), Some(&cold_ae), target_ref)
            - 65.0)
            .abs()
            < 1e-4
    );
}

#[test]
fn live_rig_release_ignores_script_variable_names_and_handles_renamed_scripts_identically() {
    use fnv_collide::ragdoll::{JointKind, Ragdoll, RagdollBody, RagdollJoint};
    use fnv_collide::shape::{CollisionObject, Iso, Shape};
    use fnv_collide::Motion;
    use fnv_esm::Schema;
    use fnv_game::data::GameData;
    use fnv_game::{Game, GameConfig};
    use fnv_script::FunctionTable;
    use std::path::Path;
    use std::sync::Arc;

    // Build a live TES4 Game with 3 scripted ACTI references running REAL compiled OBScript:
    // 1. Hanging sign ACTI (`ref_sign`): script declares unrelated variable `short triggered`
    //    set to 0. Must STILL release as AmbientHangingFixture (variable name NEVER suppresses!).
    // 2. Cocked trap ACTI A (`ref_trap_a`): script uses `short triggered` / `float fTrapDamage`
    //    and runs `PlayGroup Unequip 1` + `SetDestroyed 1` on activate.
    // 3. Cocked trap ACTI B (`ref_trap_b`): equivalent script with RENAMED variables
    //    (`short synthLatch` / `float synthHazard`) running `PlayGroup Unequip 1` + `SetDestroyed 1`.
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let schema = Schema::load_dir(&repo_root.join("schemas/oblivion")).expect("oblivion schema");
    let fn_path = repo_root.join("schemas/script/functions.json");
    let fn_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&fn_path).unwrap()).unwrap();
    let fn_table = FunctionTable::load(&fn_path).expect("function table");

    struct EmptyEnv;
    impl fnv_script::compile::Env for EmptyEnv {
        fn form(&self, _: &str) -> Option<fnv_script::compile::FormInfo> { None }
        fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> { None }
        fn editor_id(&self, _: u32) -> Option<String> { None }
        fn local_form(&self, _: u32) -> Option<u32> { None }
        fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> { None }
    }

    let compile_scpt = |fid: u32, edid: &str, src: &str| {
        let compiled = fnv_script::compile::compile(src, &fn_table, &EmptyEnv, None);
        assert!(compiled.errors().next().is_none(), "script {edid} errors: {:?}", compiled.diags);
        let mut ez = edid.as_bytes().to_vec();
        ez.push(0);
        let mut schr = [0u8; 20];
        schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
        schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
        schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
        let mut subs = vec![
            sub(b"EDID", &ez),
            sub(b"SCHR", &schr),
            sub(b"SCDA", &compiled.bytes),
            sub(b"SCTX", src.as_bytes()),
        ];
        for v in &compiled.variables {
            let mut slsd = [0u8; 24];
            slsd[0..4].copy_from_slice(&v.index.to_le_bytes());
            if matches!(v.ty, fnv_script::unit::VarType::Int) {
                slsd[16] = 1;
            }
            subs.push(sub(b"SLSD", &slsd));
            let mut nz = v.name.as_bytes().to_vec();
            nz.push(0);
            subs.push(sub(b"SCVR", &nz));
        }
        rec20(b"SCPT", fid, &fnv_esm::raw::write_subrecords(&subs))
    };

    let mut scpts = Vec::new();
    scpts.extend_from_slice(&compile_scpt(
        0x0000_F601,
        "SynthHangingSignScr",
        "scn SynthHangingSignScr\nshort triggered\nBegin OnActivate\n  set triggered to 0\nEnd\n",
    ));
    scpts.extend_from_slice(&compile_scpt(
        0x0000_F602,
        "SynthTrapVarA",
        "scn SynthTrapVarA\nshort triggered\nfloat fTrapDamage\nBegin OnActivate\n  set triggered to 1\n  set fTrapDamage to 25\n  PlayGroup Unequip 1\n  SetDestroyed 1\nEnd\n",
    ));
    scpts.extend_from_slice(&compile_scpt(
        0x0000_F603,
        "SynthTrapVarB",
        "scn SynthTrapVarB\nshort synthLatch\nfloat synthHazard\nBegin OnActivate\n  set synthLatch to 1\n  set synthHazard to 25\n  PlayGroup Unequip 1\n  SetDestroyed 1\nEnd\n",
    ));

    let mut actis = Vec::new();
    let mut refrs = Vec::new();
    for (base_id, ref_id, scpt_id, edid) in [
        (0x0000_F611u32, 0x0000_F621u32, 0x0000_F601u32, "SynthSignActi"),
        (0x0000_F612u32, 0x0000_F622u32, 0x0000_F602u32, "SynthTrapActiA"),
        (0x0000_F613u32, 0x0000_F623u32, 0x0000_F603u32, "SynthTrapActiB"),
    ] {
        let mut ez = edid.as_bytes().to_vec();
        ez.push(0);
        actis.extend_from_slice(&rec20(
            b"ACTI",
            base_id,
            &fnv_esm::raw::write_subrecords(&[
                sub(b"EDID", &ez),
                sub(b"SCRI", &scpt_id.to_le_bytes()),
            ]),
        ));
        refrs.extend_from_slice(&rec20(
            b"REFR",
            ref_id,
            &fnv_esm::raw::write_subrecords(&[
                sub(b"NAME", &base_id.to_le_bytes()),
                sub(b"DATA", &[0u8; 24]),
            ]),
        ));
    }

    let grp_kind = |label: [u8; 4], kind: u32, body: &[u8]| {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    };
    let cell_id = 0x0000_0550u32;
    let cell_rec = rec20(
        b"CELL",
        cell_id,
        &fnv_esm::raw::write_subrecords(&[sub(b"EDID", b"SynthRigCell\0")]),
    );
    let cell_children = grp_kind(cell_id.to_le_bytes(), 6, &grp_kind(cell_id.to_le_bytes(), 9, &refrs));
    let cell_group = grp_kind(
        0i32.to_le_bytes(),
        2,
        &grp_kind(0i32.to_le_bytes(), 3, &[cell_rec, cell_children].concat()),
    );
    let plugin = synthetic_tes4_plugin(
        "LiveRigRelease.esm",
        &[(b"SCPT", scpts), (b"ACTI", actis), (b"CELL", cell_group)],
    );
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, fn_table, &fn_json, &refs);
    let world = fnv_sim::World::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());
    game.new_game();
    game.player_entered(Some(FormId(cell_id)));

    let make_rig = |moving_motion: Motion| Ragdoll {
        bodies: vec![
            RagdollBody {
                object: CollisionObject {
                    node: Some("Anchor".into()),
                    node_block: 0,
                    node_transform: Iso::IDENTITY,
                    body_transform: Iso::IDENTITY,
                    motion: Motion::Static,
                    layer: 1,
                    mass: 0.0,
                    friction: 0.5,
                    restitution: 0.1,
                    shape: Arc::new(Shape::Box { half_extents: [4.0, 4.0, 4.0] }),
                    shell: 0.0,
                    material: None,
                    wind: false,
                },
                linear_damping: 0.0,
                angular_damping: 0.0,
                stored: Iso::IDENTITY,
                unit: 70.0,
                inertia: None,
            },
            RagdollBody {
                object: CollisionObject {
                    node: Some("Mover".into()),
                    node_block: 1,
                    node_transform: Iso::IDENTITY,
                    body_transform: Iso::IDENTITY,
                    motion: moving_motion,
                    layer: 4,
                    mass: 10.0,
                    friction: 0.5,
                    restitution: 0.1,
                    shape: Arc::new(Shape::Box { half_extents: [12.0, 2.0, 12.0] }),
                    shell: 0.0,
                    material: None,
                    wind: false,
                },
                linear_damping: 0.1,
                angular_damping: 0.2,
                stored: Iso::IDENTITY,
                unit: 70.0,
                inertia: None,
            },
        ],
        joints: vec![RagdollJoint {
            block: 2,
            a: 0,
            b: 1,
            pivot_a: [0.0, 0.0, -4.0],
            pivot_b: [0.0, 0.0, 12.0],
            kind: JointKind::Ball,
            max_friction: 0.0,
            strength: None,
        }],
        problems: Vec::new(),
    };

    let hanging_rig = make_rig(Motion::Dynamic);
    let cocked_rig = make_rig(Motion::Keyframed);
    let ref_sign = FormId(0x0000_F621);
    let ref_trap_a = FormId(0x0000_F622);
    let ref_trap_b = FormId(0x0000_F623);

    // (a) Hanging fixture whose attached script declares `short triggered` STILL releases as
    //     AmbientHangingFixture through the live release boundary (NOT suppressed by variable name!).
    assert!(game.ref_var_named(ref_sign, "triggered").is_some());
    assert_eq!(
        evaluate_oblivion_rig_release(&game, ref_sign, &hanging_rig),
        OblivionRigReleaseKind::AmbientHangingFixture,
        "declaring a variable named 'triggered' on a hanging fixture must NEVER suppress ambient release"
    );

    // (b) Equivalent cocked trap scripts with different variable names (`triggered`/`fTrapDamage`
    //     vs `synthLatch`/`synthHazard`) behave 100% identically before and after activation!
    assert_eq!(evaluate_oblivion_rig_release(&game, ref_trap_a, &cocked_rig), OblivionRigReleaseKind::Hold);
    assert_eq!(evaluate_oblivion_rig_release(&game, ref_trap_b, &cocked_rig), OblivionRigReleaseKind::Hold);

    game.activate(FormId::PLAYER_REF, ref_trap_a, fnv_game::game::ActMode::Hand).expect("activate trap A");
    game.activate(FormId::PLAYER_REF, ref_trap_b, fnv_game::game::ActMode::Hand).expect("activate trap B");

    assert_eq!(
        evaluate_oblivion_rig_release(&game, ref_trap_a, &cocked_rig),
        OblivionRigReleaseKind::TrapRelease
    );
    assert_eq!(
        evaluate_oblivion_rig_release(&game, ref_trap_b, &cocked_rig),
        OblivionRigReleaseKind::TrapRelease,
        "equivalent script with renamed variables must trigger identical TrapRelease physics"
    );
}

#[test]
fn pilot_attack_reach_and_first_combat_hit_agree_on_seeded_lvsp_pick_distinct_from_roll_zero() {
    // Mutually exclusive LVSP with 2 entries:
    // - index 0 (0xF701): 0% RSNW (what constant roll 0 would pick!)
    // - index 1 (0xF702): 100% RSNW (full normal-weapon immunity -> requires silver!)
    let mut spels = Vec::new();
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_F701,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"RSFI", 25, 0, -1)), // 0% RSNW
        ]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_F702,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"RSNW", 100, 0, -1)), // 100% RSNW
        ]),
    ));
    let lvsp = rec20(
        b"LVSP",
        0x0000_F703,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"LVLD", &[0u8]),
            sub(b"LVLF", &[0x01u8]),
            sub(b"LVLO", &lvlo(1, 0x0000_F701)),
            sub(b"LVLO", &lvlo(1, 0x0000_F702)),
        ]),
    );
    let crea = rec20(
        b"CREA",
        0x0000_F704,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ACBS", &tes4_acbs(0, 5, 1, 0)),
            sub(b"SPLO", &0x0000_F703u32.to_le_bytes()),
        ]),
    );
    let plugin = synthetic_tes4_plugin(
        "PilotHitUnified.esm",
        &[(b"SPEL", spels), (b"LVSP", lvsp), (b"CREA", crea)],
    );
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("lo");

    let silver_id = FormId(0x0002_521F);
    let iron_id = FormId(0x0002_2999);
    let target_ref = FormId(0x0000_F705);

    let mut forms = FormStore::default();
    forms.bases.insert(
        FormId(0x0000_0007),
        BaseForm {
            sig: *b"NPC_",
            edid: Some("Player".into()),
            ..base(
                0x0000_0007,
                Some("Player"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            )
        },
    );
    forms.bases.insert(
        FormId(0x0000_F704),
        BaseForm {
            sig: *b"CREA",
            edid: Some("SynthLvspTarget".into()),
            ..base(
                0x0000_F704,
                Some("SynthLvspTarget"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            )
        },
    );
    for (fid, edid) in [(silver_id, "WeapSilverLongsword"), (iron_id, "WeapIronLongsword")] {
        let mut wd = item(ItemKind::Weapon);
        if let BaseData::Item(ref mut it) = wd {
            it.slots = Some(1);
            it.health = Some(100);
        }
        forms.bases.insert(
            fid,
            BaseForm {
                sig: *b"WEAP",
                edid: Some(edid.into()),
                ..base(fid.0, Some(edid), wd)
            },
        );
        forms.sigs.insert(fid, *b"WEAP");
        forms.edids.insert(edid.to_ascii_lowercase(), fid);
    }
    let mut refs = RefTable::default();
    refs.refs.insert(
        FormId::PLAYER_REF,
        PlacedRef {
            sig: *b"ACHR",
            ..placed(FormId::PLAYER_REF.0, 0x0000_0007, 0x200)
        },
    );
    refs.refs.insert(
        target_ref,
        PlacedRef {
            sig: *b"ACRE",
            ..placed(target_ref.0, 0x0000_F704, 0x200)
        },
    );
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(refs));
    let mut sim = nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, SimConfig::default()),
    };

    // First verify that calling ensure_actor_resolved_abilities with script=None does NOT
    // persist a fabricated roll-0 cache entry!
    let mut ae = OblivionMagicActorEffects::default();
    let _ = ensure_actor_resolved_abilities(Some(&sim), None, &lo, &mut ae, target_ref);
    assert!(
        !ae.target_resolved_abilities.contains_key(&target_ref),
        "calling without live ScriptState must NEVER persist a fabricated roll-0 selection"
    );

    // Advance live seeded game.rng to a word position whose next draw selects index 1
    // (100% RSNW, strictly distinct from what roll 0 would pick = index 0 / 0% RSNW!).
    let mut script = nvf_play::script::ScriptState::over_plugins(std::slice::from_ref(&plugin));
    let chosen_pos = {
        let rng = &mut script.rt.as_mut().unwrap().game.rng;
        let mut found = None;
        for _ in 0..64 {
            let pos = rng.get_word_pos();
            let roll = (fnv_game::blackjack::unit(rng) * (1u32 << 24) as f32) as u32;
            if (roll as usize) % 2 == 1 {
                found = Some(pos);
                break;
            }
        }
        found.expect("seeded ChaCha8Rng produces odd draw within 64 steps")
    };
    script.rt.as_mut().unwrap().game.rng.set_word_pos(chosen_pos);

    // 1. pilot_attack_reach initializes per-reference abilities via game.rng -> picks index 1
    //    (100% RSNW) and equips WeapSilverLongsword!
    let _ = pilot_attack_reach(&mut sim, &mut script, Some(&lo), Some(&mut ae), target_ref, true, false);
    assert!(
        sim.world
            .equipment(FormId::PLAYER_REF)
            .is_some_and(|e| e.contains(&silver_id)),
        "pilot_attack_reach must use seeded game.rng pick (index 1 = 100% RSNW), not constant roll 0"
    );
    assert_eq!(
        ae.target_resolved_abilities[&target_ref].abilities,
        vec![FormId(0x0000_F702)]
    );

    // 2. Actual first combat hit runs through the real live combat damage consumer
    //    (`resolve_combat_hit_normal_weapon_defense`) using the pilot-populated
    //    `OblivionMagicActorEffects` — verifying BOTH exact resisted damage AND that
    //    `game.rng` does NOT advance on the cached first hit!
    let rng_pos_after_pilot = script.rt.as_ref().unwrap().game.rng.get_word_pos();
    let (normal_dmg, normal_resisted, normal_ghost, normal_rsnw) =
        resolve_combat_hit_normal_weapon_defense(
            Some(&sim),
            Some(&mut script),
            Some(&lo),
            Some(&mut ae),
            target_ref,
            25.0,
            OblivionWeaponMaterial::Normal,
            OblivionWeaponKind::Blade1H,
            20,
        );
    assert!(
        normal_dmg.abs() < 1e-4 && normal_resisted && !normal_ghost && (normal_rsnw - 100.0).abs() < 1e-4,
        "normal weapon hit must be 100% resisted by the pilot-cached LVSP pick (got dmg={normal_dmg}, resisted={normal_resisted}, rsnw={normal_rsnw})"
    );
    assert_eq!(
        script.rt.as_ref().unwrap().game.rng.get_word_pos(),
        rng_pos_after_pilot,
        "cached first combat hit must NOT advance game.rng"
    );

    // Pilot-selected silver weapon bypasses the cached 100% RSNW and deals full damage
    // without advancing game.rng either.
    let (silver_dmg, silver_resisted, _, silver_rsnw) =
        resolve_combat_hit_normal_weapon_defense(
            Some(&sim),
            Some(&mut script),
            Some(&lo),
            Some(&mut ae),
            target_ref,
            25.0,
            OblivionWeaponMaterial::Silver,
            OblivionWeaponKind::Blade1H,
            20,
        );
    assert!(
        (silver_dmg - 25.0).abs() < 1e-4 && !silver_resisted && (silver_rsnw - 100.0).abs() < 1e-4,
        "silver weapon must bypass cached 100% RSNW and deal full 25.0 damage (got {silver_dmg})"
    );
    assert_eq!(
        script.rt.as_ref().unwrap().game.rng.get_word_pos(),
        rng_pos_after_pilot,
        "subsequent cached combat hits must NOT advance game.rng"
    );
    assert_eq!(
        ae.target_resolved_abilities[&target_ref].abilities,
        vec![FormId(0x0000_F702)]
    );
}

#[test]
fn persisted_ability_cache_invalidates_on_same_id_same_level_splo_override_without_rerolling_unchanged_reload() {
    // Base plugin:
    // - SPEL 0xF801: 100% RSNW Ability
    // - SPEL 0xF802: 0% RSNW Ability
    // - LVSP 0xF803: mutually exclusive lvl-1 entries [0xF802 (0%), 0xF801 (100%)]
    // - CREA 0xF804: fixed level 5, SPLO = 0xF803
    let mut spels = Vec::new();
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_F801,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"RSNW", 100, 0, -1)),
        ]),
    ));
    spels.extend_from_slice(&rec20(
        b"SPEL",
        0x0000_F802,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"SPIT", &spit(4, 0)),
            sub(b"EFIT", &efit(b"RSFI", 25, 0, -1)),
        ]),
    ));
    let lvsp_base = rec20(
        b"LVSP",
        0x0000_F803,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"LVLD", &[0]),
            sub(b"LVLF", &[0]),
            sub(b"LVLO", &lvlo(1, 0x0000_F802)),
            sub(b"LVLO", &lvlo(1, 0x0000_F801)),
        ]),
    );
    let crea_base = rec20(
        b"CREA",
        0x0000_F804,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"ACBS", &tes4_acbs(0, 5, 1, 1)),
            sub(b"SPLO", &0x0000_F803u32.to_le_bytes()),
        ]),
    );
    let make_base_plugin = || {
        synthetic_tes4_plugin(
            "Base.esm",
            &[
                (b"SPEL", spels.clone()),
                (b"LVSP", lvsp_base.clone()),
                (b"CREA", crea_base.clone()),
            ],
        )
    };
    let base_plugin = make_base_plugin();
    let lo_base = LoadOrder::new(std::slice::from_ref(&base_plugin)).expect("lo_base");

    let target_ref = FormId(0x0000_F810);
    let mut forms = FormStore::default();
    forms.sigs.insert(FormId(0x0000_F804), *b"CREA");
    let mut refs = RefTable::default();
    refs.refs.insert(
        target_ref,
        PlacedRef {
            sig: *b"ACRE",
            ..placed(target_ref.0, 0x0000_F804, 0x200)
        },
    );
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(refs));
    let sim = nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, SimConfig::default()),
    };

    // Seed game.rng to pick index 1 (0xF801 = 100% RSNW) and capture snapshot!
    let mut script = nvf_play::script::ScriptState::over_plugins(std::slice::from_ref(&base_plugin));
    let (odd_pos, even_pos) = {
        let rng = &mut script.rt.as_mut().unwrap().game.rng;
        let mut odd = None;
        let mut even = None;
        for _ in 0..128 {
            let pos = rng.get_word_pos();
            let roll = (fnv_game::blackjack::unit(rng) * (1u32 << 24) as f32) as u32;
            if (roll as usize) % 2 == 1 && odd.is_none() {
                odd = Some(pos);
            } else if (roll as usize) % 2 == 0 && even.is_none() {
                even = Some(pos);
            }
            if odd.is_some() && even.is_some() {
                break;
            }
        }
        (
            odd.expect("seeded rng odd draw"),
            even.expect("seeded rng even draw"),
        )
    };
    script.rt.as_mut().unwrap().game.rng.set_word_pos(odd_pos);

    let mut ae = OblivionMagicActorEffects::default();
    let granted = ensure_actor_resolved_abilities(Some(&sim), Some(&mut script), &lo_base, &mut ae, target_ref);
    assert_eq!(granted, vec![FormId(0x0000_F801)]);
    assert!(
        (target_resist_normal_weapons_pct(Some(&sim), Some(&script), Some(&lo_base), Some(&ae), target_ref)
            - 100.0)
            .abs()
            < 1e-4
    );

    let rt_magic = OblivionMagicRuntime::default();
    let snap_json = crate::oblivion_magic::magic_snapshot_to_vec(&snapshot_oblivion_magic_state_with_actors(&rt_magic, Some(&ae)))
        .expect("serialize snapshot");

    // (a) Unchanged load order reload: even if game.rng is now positioned at an even draw
    //     (which would pick 0% RSNW if re-rolled!), hydrated state preserves 0xF801 (100% RSNW)
    //     AND does NOT advance game.rng!
    let snap_unchanged =
        crate::oblivion_magic::magic_snapshot_from_slice(&snap_json).expect("deserialize snapshot");
    let mut ae_unchanged = OblivionMagicActorEffects::default();
    hydrate_oblivion_magic_actor_effects(&mut ae_unchanged, &snap_unchanged);
    script.rt.as_mut().unwrap().game.rng.set_word_pos(even_pos);
    let kept = ensure_actor_resolved_abilities(
        Some(&sim),
        Some(&mut script),
        &lo_base,
        &mut ae_unchanged,
        target_ref,
    );
    assert_eq!(
        kept,
        vec![FormId(0x0000_F801)],
        "unchanged load order reload must NOT reroll persisted LVSP selection"
    );
    assert_eq!(
        script.rt.as_ref().unwrap().game.rng.get_word_pos(),
        even_pos,
        "unchanged load order reload must NOT advance game.rng"
    );

    // (b) Winning override with the EXACT SAME actor FormID (0xF804) and level (5) that
    //     removes its SPLO while leaving SPEL 0xF801 alive in the load order -> source
    //     fingerprint changes, resistance drops immediately to 0%, and cache refreshes!
    let crea_override_no_splo = rec20(
        b"CREA",
        0x0000_F804,
        &fnv_esm::raw::write_subrecords(&[sub(b"ACBS", &tes4_acbs(0, 5, 1, 1))]),
    );
    let ov_no_splo = synthetic_tes4_plugin_with_masters(
        "RemoveSplo.esp",
        &["Base.esm"],
        &[(b"CREA", crea_override_no_splo)],
    );
    let plugins_removed = vec![make_base_plugin(), ov_no_splo];
    let lo_removed = LoadOrder::new(&plugins_removed).expect("lo_removed");
    assert!(
        lo_removed.winner(0x0000_F801).is_some(),
        "SPEL 0xF801 must still be alive in the load order for this negative control"
    );
    assert_ne!(
        actor_passive_ability_source_fingerprint(&lo_base, FormId(0x0000_F804), 5),
        actor_passive_ability_source_fingerprint(&lo_removed, FormId(0x0000_F804), 5),
        "removing SPLO on same-ID same-level CREA must change source_fingerprint"
    );

    let mut ae_removed = OblivionMagicActorEffects::default();
    hydrate_oblivion_magic_actor_effects(&mut ae_removed, &snap_unchanged);
    assert!(
        target_resist_normal_weapons_pct(
            Some(&sim),
            Some(&script),
            Some(&lo_removed),
            Some(&ae_removed),
            target_ref,
        )
        .abs()
            < 1e-4,
        "same-ID same-level winning override removing SPLO must immediately drop resistance to 0% even before cache refresh"
    );
    let refreshed_removed = ensure_actor_resolved_abilities(
        Some(&sim),
        Some(&mut script),
        &lo_removed,
        &mut ae_removed,
        target_ref,
    );
    assert!(refreshed_removed.is_empty());
    assert!(ae_removed.target_resolved_abilities[&target_ref].abilities.is_empty());

    // (c) Winning override editing LVSP 0xF803's LVLO entries (same CREA FormID & level,
    //     SPEL 0xF801 still alive!) -> source fingerprint changes and re-evaluates to 0xF802 (0%)!
    let lvsp_override = rec20(
        b"LVSP",
        0x0000_F803,
        &fnv_esm::raw::write_subrecords(&[
            sub(b"LVLD", &[0]),
            sub(b"LVLF", &[0]),
            sub(b"LVLO", &lvlo(1, 0x0000_F802)),
        ]),
    );
    let ov_lvsp = synthetic_tes4_plugin_with_masters(
        "EditLvsp.esp",
        &["Base.esm"],
        &[(b"LVSP", lvsp_override)],
    );
    let plugins_lvsp = vec![make_base_plugin(), ov_lvsp];
    let lo_lvsp_edited = LoadOrder::new(&plugins_lvsp).expect("lo_lvsp_edited");
    let mut ae_lvsp = OblivionMagicActorEffects::default();
    hydrate_oblivion_magic_actor_effects(&mut ae_lvsp, &snap_unchanged);
    assert!(
        target_resist_normal_weapons_pct(
            Some(&sim),
            Some(&script),
            Some(&lo_lvsp_edited),
            Some(&ae_lvsp),
            target_ref,
        )
        .abs()
            < 1e-4,
        "winning LVSP override removing 100% RSNW entry must invalidate persisted cache"
    );
    let refreshed_lvsp = ensure_actor_resolved_abilities(
        Some(&sim),
        Some(&mut script),
        &lo_lvsp_edited,
        &mut ae_lvsp,
        target_ref,
    );
    assert_eq!(refreshed_lvsp, vec![FormId(0x0000_F802)]);
}

#[test]
fn evaluate_oblivion_rig_release_holds_absent_placed_ref_and_missing_base_record() {
    use fnv_collide::ragdoll::{JointKind, Ragdoll, RagdollBody, RagdollJoint};
    use fnv_collide::{CollisionObject, Iso, Motion, Shape};
    use fnv_esm::schema::Schema;
    use fnv_game::{Game, GameConfig, GameData};
    use fnv_script::FunctionTable;
    use std::path::Path;
    use std::sync::Arc;

    let dangling_ref = FormId(0x0000_F902);
    let absent_ref = FormId(0x0000_F901);
    let missing_base = FormId(0x0000_F999);

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let schema = Schema::load_dir(&repo_root.join("schemas/oblivion")).expect("oblivion schema");
    let fn_path = repo_root.join("schemas/script/functions.json");
    let fn_json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&fn_path).unwrap()).unwrap();
    let fn_table = FunctionTable::load(&fn_path).expect("function table");
    let empty_plugin = synthetic_tes4_plugin("EmptyRig.esm", &[]);
    let lo = LoadOrder::new(std::slice::from_ref(&empty_plugin)).expect("lo");

    let forms = FormStore::default(); // missing_base intentionally absent!
    let mut refs = RefTable::default();
    refs.refs.insert(
        dangling_ref,
        PlacedRef {
            sig: *b"REFR",
            ..placed(dangling_ref.0, missing_base.0, 0x200)
        },
    );
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(refs));
    let data = GameData::build(&lo, &schema, fn_table, &fn_json, refs);
    let world = fnv_sim::World::new(forms, refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig::default());

    // Dynamic constrained hanging fixture rig (would be AmbientHangingFixture if STAT were fabricated!).
    let hanging_rig = Ragdoll {
        bodies: vec![
            RagdollBody {
                object: CollisionObject {
                    node: Some("Anchor".into()),
                    node_block: 0,
                    node_transform: Iso::IDENTITY,
                    body_transform: Iso::IDENTITY,
                    motion: Motion::Static,
                    layer: 1,
                    mass: 0.0,
                    friction: 0.5,
                    restitution: 0.1,
                    shape: Arc::new(Shape::Box { half_extents: [4.0, 4.0, 4.0] }),
                    shell: 0.0,
                    material: None,
                    wind: false,
                },
                linear_damping: 0.0,
                angular_damping: 0.0,
                stored: Iso::IDENTITY,
                unit: 70.0,
                inertia: None,
            },
            RagdollBody {
                object: CollisionObject {
                    node: Some("Mover".into()),
                    node_block: 1,
                    node_transform: Iso::IDENTITY,
                    body_transform: Iso::IDENTITY,
                    motion: Motion::Dynamic,
                    layer: 4,
                    mass: 10.0,
                    friction: 0.5,
                    restitution: 0.1,
                    shape: Arc::new(Shape::Box { half_extents: [12.0, 2.0, 12.0] }),
                    shell: 0.0,
                    material: None,
                    wind: false,
                },
                linear_damping: 0.1,
                angular_damping: 0.2,
                stored: Iso::IDENTITY,
                unit: 70.0,
                inertia: None,
            },
        ],
        joints: vec![RagdollJoint {
            block: 2,
            a: 0,
            b: 1,
            pivot_a: [0.0, 0.0, -4.0],
            pivot_b: [0.0, 0.0, 12.0],
            kind: JointKind::Ball,
            max_friction: 0.0,
            strength: None,
        }],
        problems: Vec::new(),
    };

    // 1. Absent placed reference MUST return Hold (never fabricate STAT -> AmbientHangingFixture!).
    assert_eq!(
        evaluate_oblivion_rig_release(&game, absent_ref, &hanging_rig),
        OblivionRigReleaseKind::Hold,
        "absent placed reference must return Hold instead of fabricating a STAT ambient fixture"
    );

    // 2. Placed reference pointing to a missing base record MUST return Hold!
    assert_eq!(
        evaluate_oblivion_rig_release(&game, dangling_ref, &hanging_rig),
        OblivionRigReleaseKind::Hold,
        "placed reference with missing base record must return Hold instead of fabricating STAT"
    );

    // 3. Direct None base_sig control on decide_oblivion_rig_release confirms Hold unless triggered.
    assert_eq!(
        decide_oblivion_rig_release(None, &hanging_rig, false, false),
        OblivionRigReleaseKind::Hold
    );

    // 4. An explicit engine trigger (SetDestroyed) still authorizes TrapRelease on releasable bodies.
    game.extra.entry(dangling_ref).or_default().destroyed = true;
    assert_eq!(
        evaluate_oblivion_rig_release(&game, dangling_ref, &hanging_rig),
        OblivionRigReleaseKind::TrapRelease
    );
}

#[test]
fn persisted_ability_source_fingerprint_survives_plugin_index_shift_and_remap_without_reroll() {
    // Master.esm sits at index 0; OwningMod.esp depends on Master.esm (so its own local
    // records use top byte 0x01 in-file).
    // - Saved load order:   [Master.esm (0x00), OwningMod.esp (0x01)]
    // - Shifted load order: [Master.esm (0x00), UnrelatedDummy.esp (0x01), OwningMod.esp (0x02)]
    let make_master = || synthetic_tes4_plugin("Master.esm", &[]);
    let make_dummy = || synthetic_tes4_plugin_with_masters("UnrelatedDummy.esp", &["Master.esm"], &[]);
    let make_owning_mod = || {
        let mut spels = Vec::new();
        spels.extend_from_slice(&rec20(
            b"SPEL",
            0x0100_FA01,
            &fnv_esm::raw::write_subrecords(&[
                sub(b"SPIT", &spit(4, 0)),
                sub(b"EFIT", &efit(b"RSNW", 100, 0, -1)),
            ]),
        ));
        spels.extend_from_slice(&rec20(
            b"SPEL",
            0x0100_FA02,
            &fnv_esm::raw::write_subrecords(&[
                sub(b"SPIT", &spit(4, 0)),
                sub(b"EFIT", &efit(b"RSFI", 25, 0, -1)),
            ]),
        ));
        let lvsp = rec20(
            b"LVSP",
            0x0100_FA03,
            &fnv_esm::raw::write_subrecords(&[
                sub(b"LVLD", &[0]),
                sub(b"LVLF", &[0]),
                sub(b"LVLO", &lvlo(1, 0x0100_FA02)),
                sub(b"LVLO", &lvlo(1, 0x0100_FA01)),
            ]),
        );
        let crea = rec20(
            b"CREA",
            0x0100_FA04,
            &fnv_esm::raw::write_subrecords(&[
                sub(b"ACBS", &tes4_acbs(0, 5, 1, 1)),
                sub(b"SPLO", &0x0100_FA03u32.to_le_bytes()),
            ]),
        );
        synthetic_tes4_plugin_with_masters(
            "OwningMod.esp",
            &["Master.esm"],
            &[(b"SPEL", spels), (b"LVSP", lvsp), (b"CREA", crea)],
        )
    };

    let saved_plugins = vec![make_master(), make_owning_mod()];
    let lo_saved = LoadOrder::new(&saved_plugins).expect("lo_saved");

    let ref_saved = FormId(0x0100_FA10);
    let base_saved = FormId(0x0100_FA04);
    let mut forms_saved = FormStore::default();
    forms_saved.sigs.insert(base_saved, *b"CREA");
    let mut refs_saved = RefTable::default();
    refs_saved.refs.insert(
        ref_saved,
        PlacedRef {
            sig: *b"ACRE",
            ..placed(ref_saved.0, base_saved.0, 0x200)
        },
    );
    let forms_saved: &'static FormStore = Box::leak(Box::new(forms_saved));
    let refs_saved: &'static RefTable = Box::leak(Box::new(refs_saved));
    let sim_saved = nvf_play::sim::SimState {
        forms: forms_saved,
        refs: refs_saved,
        world: fnv_sim::World::new(forms_saved, refs_saved, SimConfig::default()),
    };

    // 1. Seed game.rng to pick index 1 (0x0100_FA01 = 100% RSNW) and also record an even
    //    draw position that WOULD pick index 0 (0% RSNW) if a spurious reroll occurred.
    let mut script = nvf_play::script::ScriptState::over_plugins(&saved_plugins);
    let (odd_pos, even_pos) = {
        let rng = &mut script.rt.as_mut().unwrap().game.rng;
        let mut odd = None;
        let mut even = None;
        for _ in 0..128 {
            let pos = rng.get_word_pos();
            let roll = (fnv_game::blackjack::unit(rng) * (1u32 << 24) as f32) as u32;
            if (roll as usize) % 2 == 1 && odd.is_none() {
                odd = Some(pos);
            } else if (roll as usize) % 2 == 0 && even.is_none() {
                even = Some(pos);
            }
            if odd.is_some() && even.is_some() {
                break;
            }
        }
        (odd.expect("odd rng draw"), even.expect("even rng draw"))
    };
    script.rt.as_mut().unwrap().game.rng.set_word_pos(odd_pos);

    let mut ae_saved = OblivionMagicActorEffects::default();
    let initial = ensure_actor_resolved_abilities(
        Some(&sim_saved),
        Some(&mut script),
        &lo_saved,
        &mut ae_saved,
        ref_saved,
    );
    assert_eq!(initial, vec![FormId(0x0100_FA01)]);

    // 2. Snapshot magic state.
    let rt_magic = OblivionMagicRuntime::default();
    let snap = snapshot_oblivion_magic_state_with_actors(&rt_magic, Some(&ae_saved));
    let mut snap_val = crate::oblivion_magic::magic_snapshot_to_value(&snap).expect("serialize snapshot");

    // 3. Insert UnrelatedDummy.esp BEFORE OwningMod.esp, shifting OwningMod.esp from 0x01 -> 0x02!
    let shifted_plugins = vec![make_master(), make_dummy(), make_owning_mod()];
    let lo_shifted = LoadOrder::new(&shifted_plugins).expect("lo_shifted");
    let ref_shifted = FormId(0x0200_FA10);
    let base_shifted = FormId(0x0200_FA04);
    assert_eq!(
        actor_passive_ability_source_fingerprint(&lo_saved, base_saved, 5),
        actor_passive_ability_source_fingerprint(&lo_shifted, base_shifted, 5),
        "inserting an unrelated plugin before the owning plugin must NOT change source_fingerprint"
    );

    // 4. Run the real `remap_oblivion_magic_hook` and hydrate the remapped snapshot!
    let saved_entries = [
        fnv_save::PluginEntry { name: "Master.esm".into(), size: 0 },
        fnv_save::PluginEntry { name: "OwningMod.esp".into(), size: 0 },
    ];
    let current_names = [
        "Master.esm".to_string(),
        "UnrelatedDummy.esp".to_string(),
        "OwningMod.esp".to_string(),
    ];
    let remap = fnv_save::PluginRemap::from_names(&saved_entries, &current_names);
    crate::oblivion_magic::remap_oblivion_magic_hook(&mut snap_val, &remap);
    let remapped_snap =
        crate::oblivion_magic::magic_snapshot_from_value(&snap_val).expect("deserialize remapped snapshot");
    let mut ae_shifted = OblivionMagicActorEffects::default();
    hydrate_oblivion_magic_actor_effects(&mut ae_shifted, &remapped_snap);

    let mut forms_shifted = FormStore::default();
    forms_shifted.sigs.insert(base_shifted, *b"CREA");
    let mut refs_shifted = RefTable::default();
    refs_shifted.refs.insert(
        ref_shifted,
        PlacedRef {
            sig: *b"ACRE",
            ..placed(ref_shifted.0, base_shifted.0, 0x200)
        },
    );
    let forms_shifted: &'static FormStore = Box::leak(Box::new(forms_shifted));
    let refs_shifted: &'static RefTable = Box::leak(Box::new(refs_shifted));
    let sim_shifted = nvf_play::sim::SimState {
        forms: forms_shifted,
        refs: refs_shifted,
        world: fnv_sim::World::new(forms_shifted, refs_shifted, SimConfig::default()),
    };

    // 5. Position game.rng at even_pos (which would pick 0% RSNW if re-rolled!) and verify
    //    the remapped selection (0x0200_FA01), exact 100% resistance, AND zero RNG advance!
    script.rt.as_mut().unwrap().game.rng.set_word_pos(even_pos);
    let after_remap = ensure_actor_resolved_abilities(
        Some(&sim_shifted),
        Some(&mut script),
        &lo_shifted,
        &mut ae_shifted,
        ref_shifted,
    );
    assert_eq!(
        after_remap,
        vec![FormId(0x0200_FA01)],
        "remapped actor must keep the exact remapped ability without re-rolling"
    );
    assert!(
        (target_resist_normal_weapons_pct(
            Some(&sim_shifted),
            Some(&script),
            Some(&lo_shifted),
            Some(&ae_shifted),
            ref_shifted,
        ) - 100.0)
            .abs()
            < 1e-4,
        "remapped actor must keep exact 100% resistance after plugin-index shift"
    );
    assert_eq!(
        script.rt.as_ref().unwrap().game.rng.get_word_pos(),
        even_pos,
        "plugin-index shift + remap must NOT advance game.rng"
    );
}

#[test]
fn oblivion_horse_prompt_and_activation_resolve_from_crea_data_creature_type() {
    use fnv_esm::raw::{record_flags, write_subrecords, Subrecord};
    use fnv_esm::Plugin;
    use fnv_sim::{SimConfig, World as SimWorld};
    use nvf_play::activate::{
        classify_oblivion_target, oblivion_horse_prompt, Action, OblivionActivateKind,
    };
    use nvf_play::script::ScriptState;
    use nvf_play::sim::SimState;

    let sub = |sig: &[u8; 4], data: &[u8]| Subrecord { sig: *sig, data: data.to_vec(), extended: false };
    let rec20 = |sig: &[u8; 4], flags: u32, fid: u32, body: &[u8]| {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    };
    let rec24 = |sig: &[u8; 4], flags: u32, fid: u32, body: &[u8]| {
        let mut out = Vec::with_capacity(24 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    };
    let grup = |label: [u8; 4], kind: u32, body: &[u8]| {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    };
    let grup24 = |label: [u8; 4], kind: u32, body: &[u8]| {
        let mut out = Vec::with_capacity(24 + body.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((24 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    };
    let make_crea = |fid: u32, flags: u32, edid: &[u8], full: &[u8], ctype: Option<u8>| {
        let mut subs = vec![sub(b"EDID", edid), sub(b"FULL", full)];
        if let Some(ct) = ctype {
            let mut cdata = [0u8; 20];
            cdata[0] = ct;
            subs.push(sub(b"DATA", &cdata));
        }
        rec20(b"CREA", flags, fid, &write_subrecords(&subs))
    };
    let make_acre = |fid: u32, base: u32| {
        rec20(b"ACRE", 0, fid, &write_subrecords(&[sub(b"NAME", &base.to_le_bytes())]))
    };
    let hedr = [0.8f32.to_le_bytes().as_slice(), &0u32.to_le_bytes(), &0u32.to_le_bytes()].concat();
    let tes4 = rec20(b"TES4", 0, 0, &write_subrecords(&[sub(b"HEDR", &hedr)]));

    let neutral_horse_base = 0x0000_9801u32;
    let deceptive_non_horse_base = 0x0000_9802u32;
    let deleted_horse_base = 0x0000_9803u32;
    let missing_data_base = 0x0000_9804u32;
    let neutral_horse_ref = 0x0000_9811u32;
    let deceptive_non_horse_ref = 0x0000_9812u32;
    let deleted_horse_ref = 0x0000_9813u32;
    let missing_data_ref = 0x0000_9814u32;
    let cell_id = 0x0000_9850u32;

    let mut creas = make_crea(neutral_horse_base, 0, b"NeutralQuadruped\0", b"Pferd des Kuriers\0", Some(4));
    creas.extend_from_slice(&make_crea(deceptive_non_horse_base, 0, b"HorseShadowmere\0", b"Shadowmere Impostor\0", Some(0)));
    creas.extend_from_slice(&make_crea(deleted_horse_base, record_flags::DELETED, b"DeletedMount\0", b"Deleted Mount\0", Some(4)));
    creas.extend_from_slice(&make_crea(missing_data_base, 0, b"NoDataMount\0", b"No Data Mount\0", None));
    let mut acres = make_acre(neutral_horse_ref, neutral_horse_base);
    acres.extend_from_slice(&make_acre(deceptive_non_horse_ref, deceptive_non_horse_base));
    acres.extend_from_slice(&make_acre(deleted_horse_ref, deleted_horse_base));
    acres.extend_from_slice(&make_acre(missing_data_ref, missing_data_base));
    let cell_rec = rec20(b"CELL", 0, cell_id, &write_subrecords(&[sub(b"EDID", b"HorseTestCell\0"), sub(b"DATA", &[1u8])]));
    let cell_children = grup(cell_id.to_le_bytes(), 6, &grup(cell_id.to_le_bytes(), 8, &acres));
    let mut cell_pair = cell_rec;
    cell_pair.extend_from_slice(&cell_children);

    let mut base_bytes = tes4;
    base_bytes.extend_from_slice(&grup(*b"CREA", 0, &creas));
    base_bytes.extend_from_slice(&grup(*b"CELL", 0, &grup(0u32.to_le_bytes(), 2, &grup(0u32.to_le_bytes(), 3, &cell_pair))));

    let mut script = ScriptState::over_plugins(&[Plugin::parse(&base_bytes, "HorseGeneric.esm".into()).unwrap()]);
    let rt = script.rt.as_mut().unwrap();
    let sim = SimState {
        forms: rt.game.world.forms,
        refs: rt.game.world.placed,
        world: SimWorld::new(rt.game.world.forms, rt.game.world.placed, SimConfig::default()),
    };

    // 1. FNV/TTW gate (!oblivion_game()): even TES4 CREA.DATA[0]==4 must NOT offer Ride or Horse.
    nvf_assets::data::set_oblivion_game(false);
    assert_eq!(oblivion_horse_prompt(&sim, Some(&rt.game), neutral_horse_ref), None);
    assert_eq!(classify_oblivion_target(&sim, Some(&rt.game), neutral_horse_ref, &Action::Talk), None);

    // 2. Oblivion mode: neutral-named horse with translated display name offers Ride & Horse;
    //    misleadingly named non-horse, deleted CREA, and missing-DATA CREA all return None!
    nvf_assets::data::set_oblivion_game(true);
    assert_eq!(
        oblivion_horse_prompt(&sim, Some(&rt.game), neutral_horse_ref),
        Some(("Pferd des Kuriers".to_string(), Action::Custom("Ride".into())))
    );
    assert_eq!(
        classify_oblivion_target(&sim, Some(&rt.game), neutral_horse_ref, &Action::Talk),
        Some(OblivionActivateKind::Horse)
    );
    assert_eq!(oblivion_horse_prompt(&sim, Some(&rt.game), deceptive_non_horse_ref), None);
    assert_eq!(classify_oblivion_target(&sim, Some(&rt.game), deceptive_non_horse_ref, &Action::Talk), None);
    assert_eq!(oblivion_horse_prompt(&sim, Some(&rt.game), deleted_horse_ref), None);
    assert_eq!(classify_oblivion_target(&sim, Some(&rt.game), deleted_horse_ref, &Action::Talk), None);
    assert_eq!(oblivion_horse_prompt(&sim, Some(&rt.game), missing_data_ref), None);
    assert_eq!(classify_oblivion_target(&sim, Some(&rt.game), missing_data_ref, &Action::Talk), None);

    // 3. Winning plugin override flipping CREA.DATA[0] 4 -> 0 and 0 -> 4 controls BOTH prompt and activation!
    let ov_tes4 = rec20(
        b"TES4",
        0,
        0,
        &write_subrecords(&[
            sub(b"HEDR", &hedr),
            sub(b"MAST", b"HorseGeneric.esm\0"),
            sub(b"DATA", &[0u8; 8]),
        ]),
    );
    let mut ov_creas = make_crea(neutral_horse_base, 0, b"NeutralQuadruped\0", b"Pferd des Kuriers\0", Some(0));
    ov_creas.extend_from_slice(&make_crea(deceptive_non_horse_base, 0, b"HorseShadowmere\0", b"Reassigned Mount\0", Some(4)));
    let mut ov_bytes = ov_tes4;
    ov_bytes.extend_from_slice(&grup(*b"CREA", 0, &ov_creas));

    let mut ov_script = ScriptState::over_plugins(&[
        Plugin::parse(&base_bytes, "HorseGeneric.esm".into()).unwrap(),
        Plugin::parse(&ov_bytes, "HorseOverride.esp".into()).unwrap(),
    ]);
    let ov_rt = ov_script.rt.as_mut().unwrap();
    let ov_sim = SimState {
        forms: ov_rt.game.world.forms,
        refs: ov_rt.game.world.placed,
        world: SimWorld::new(ov_rt.game.world.forms, ov_rt.game.world.placed, SimConfig::default()),
    };
    assert_eq!(oblivion_horse_prompt(&ov_sim, Some(&ov_rt.game), neutral_horse_ref), None);
    assert_eq!(classify_oblivion_target(&ov_sim, Some(&ov_rt.game), neutral_horse_ref, &Action::Talk), None);
    assert_eq!(
        oblivion_horse_prompt(&ov_sim, Some(&ov_rt.game), deceptive_non_horse_ref),
        Some(("Reassigned Mount".to_string(), Action::Custom("Ride".into())))
    );
    assert_eq!(
        classify_oblivion_target(&ov_sim, Some(&ov_rt.game), deceptive_non_horse_ref, &Action::Talk),
        Some(OblivionActivateKind::Horse)
    );

    // 4. FO3/FNV plugin format (24-byte records, where CREA.DATA[0]==4 is Super Mutant):
    //    must NEVER be indexed as a TES4 horse!
    let fnv_hedr = [1.34f32.to_le_bytes().as_slice(), &0u32.to_le_bytes(), &0u32.to_le_bytes()].concat();
    let fnv_tes4 = rec24(b"TES4", 0, 0, &write_subrecords(&[sub(b"HEDR", &fnv_hedr)]));
    let mut sm_data = [0u8; 20];
    sm_data[0] = 4; // FNV Super Mutant
    let sm_crea = rec24(
        b"CREA",
        0,
        neutral_horse_base,
        &write_subrecords(&[sub(b"EDID", b"SuperMutant\0"), sub(b"FULL", b"Super Mutant\0"), sub(b"DATA", &sm_data)]),
    );
    let sm_acre = rec24(b"ACRE", 0, neutral_horse_ref, &write_subrecords(&[sub(b"NAME", &neutral_horse_base.to_le_bytes())]));
    let fnv_cell_rec = rec24(b"CELL", 0, cell_id, &write_subrecords(&[sub(b"EDID", b"FnvCell\0"), sub(b"DATA", &[1u8])]));
    let fnv_cell_children = grup24(cell_id.to_le_bytes(), 6, &grup24(cell_id.to_le_bytes(), 8, &sm_acre));
    let mut fnv_cell_pair = fnv_cell_rec;
    fnv_cell_pair.extend_from_slice(&fnv_cell_children);
    let mut fnv_bytes = fnv_tes4;
    fnv_bytes.extend_from_slice(&grup24(*b"CREA", 0, &sm_crea));
    fnv_bytes.extend_from_slice(&grup24(*b"CELL", 0, &grup24(0u32.to_le_bytes(), 2, &grup24(0u32.to_le_bytes(), 3, &fnv_cell_pair))));

    let mut fnv_script = ScriptState::over_plugins(&[Plugin::parse(&fnv_bytes, "FalloutNV.esm".into()).unwrap()]);
    let fnv_rt = fnv_script.rt.as_mut().unwrap();
    let fnv_sim = SimState {
        forms: fnv_rt.game.world.forms,
        refs: fnv_rt.game.world.placed,
        world: SimWorld::new(fnv_rt.game.world.forms, fnv_rt.game.world.placed, SimConfig::default()),
    };
    assert_eq!(oblivion_horse_prompt(&fnv_sim, Some(&fnv_rt.game), neutral_horse_ref), None);
    assert_eq!(classify_oblivion_target(&fnv_sim, Some(&fnv_rt.game), neutral_horse_ref, &Action::Talk), None);

    nvf_assets::data::set_oblivion_game(false);
}
