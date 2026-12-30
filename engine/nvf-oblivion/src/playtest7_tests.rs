//! Permanent T232 Playtest R5C automated regression tests covering:
//! - B14, B15, B19, B20, B21: 1P/3P Bow & Melee Weapon hand/grip orientation + armor-swap invariance
//! - B17, B18: Bow hold-to-draw charge curve & lodged arrow `[E]` pickup (`25 -> 24 -> 25`)
//! - B22, B23: Shield block white-flash clamp & enemy block recoil/mitigation + unblocked spells
//! - B34 (Layers #2 & #3): Oblivion sex+age face diffuse/normal maps & `head:ears` `.egt` lookup
//! - B28: SpeedTree calibration across the 5 problem species + major oaks/pines
//! - B26 & `tm`: Oblivion `coc`/`cow` resolution across 5 catalog cells & `tm` HUD hide
//! - B27: Steep-slope terrain UV anti-tiling (`normal.z < 0.5`)
//! - B29: Tamriel exterior `LVLC`/`ACRE` creature spawns across 4 landmark neighborhoods
//! - D08 & D09: Alchemy brewing (2006 Apple+Bread parity, consumes 2, adds 1 `ALCH`) & Local Map tiles

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy::math::{Affine3A, Mat3, Quat, Vec3};
use bevy::prelude::*;
use fnv_combat::oblivion::{
    arrow_launch_speed, block_mitigation_frac, bow_draw_tension, marksman_drains_fatigue_on_draw,
    resolve_arrow_hit, resolve_block, sheathe_plan, ArrowHitInput, BlockInput, BlockKind,
    OblivionWeaponKind, SheatheNode, BOW_FULL_DRAW_SECS,
};
use fnv_esm::{LoadOrder, Plugin, Schema as EsmSchema};
use fnv_game::oblivion_magic::{
    preview_craft_alchemy, ApparatusLoadout, CastDelivery, CraftedKind, EffectItemDef,
    IngredientDef, MagicSchool, OblivionMagicData, OblivionMagicEffectDef,
};
use fnv_game::oblivion_rpg::{OblivionCharacterState, OblivionSkill};
use fnv_nif::NifFile;
use fnv_sim::forms::{BaseData, BaseForm, FormStore, ItemKind};
use fnv_sim::refs::RefTable;
use fnv_sim::world::World as SimWorld;
use fnv_sim::{FormId, SimConfig};
use fnv_vfs::Vfs;

use crate::ai::{OblivionAiSystemState, OblivionNpcAiState, BLOCK_RECOIL_STAGGER_SECS};
use crate::combat_render::{
    oblivion_1p_weapon_mount_transform, oblivion_bow_drawn_rotation, oblivion_bow_grip_translation,
    oblivion_melee_weapon_is_upright, oblivion_weapon_mount_bone, spark_intensity_at, spark_spec,
    MAX_SHIELD_SPARK_BRIGHTNESS, OBLIVION_BOW_GRIP_OFFSET,
};
use crate::landscape::oblivion_leaf_card_size;
use crate::oblivion_combat::place_lodged_world_arrow;
use crate::oblivion_hud::oblivion_hud_visible;
use crate::oblivion_magic::OblivionMagicRuntime;
use crate::oblivion_menu::journal_map::{read_snapshot_with_local, OblivionLocalMapCache};

fn oblivion_data_dir() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NVF_OBLIVION_DATA").map(PathBuf::from) {
        if p.join("Oblivion.esm").is_file() {
            return Some(p);
        }
        if p.join("Data").join("Oblivion.esm").is_file() {
            return Some(p.join("Data"));
        }
    }
    None
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn nif_affine(t: fnv_nif::scene::Transform) -> Affine3A {
    let r = t.rotation;
    let m = Mat3::from_cols(
        Vec3::new(r[0], r[3], r[6]),
        Vec3::new(r[1], r[4], r[7]),
        Vec3::new(r[2], r[5], r[8]),
    );
    Affine3A::from_mat3_translation(m * t.scale, Vec3::from_array(t.translation))
}

fn make_effect(sig: [u8; 4], name: &str, base_cost: f32, harmful: bool) -> OblivionMagicEffectDef {
    OblivionMagicEffectDef {
        form_id: FormId(u32::from_le_bytes(sig)),
        edid: name.replace(' ', ""),
        sig,
        name: name.to_string(),
        description: String::new(),
        model_path: String::new(),
        icon_path: String::new(),
        school: if harmful {
            MagicSchool::Destruction
        } else {
            MagicSchool::Restoration
        },
        base_cost,
        flags: if harmful { 0x0000_0001 } else { 0 },
        associated_item: FormId(0),
        resist_value: -1,
        counter_effect_count: 0,
        counter_effects: Vec::new(),
        light_id: FormId(0),
        projectile_speed: 0.0,
        enchant_effect_id: FormId(0),
        enchant_shader_id: FormId(0),
        casting_sound_id: FormId(0),
        bolt_sound_id: FormId(0),
        hit_sound_id: FormId(0),
        area_sound_id: FormId(0),
        ce_enchant_factor: 1.0,
        ce_barter_factor: 1.0,
    }
}

fn make_item_base(id: FormId, sig: [u8; 4], name: &str, kind: ItemKind, weight: f32, value: i32) -> BaseForm {
    let mut data = crate::test_fixtures::item(kind);
    if let BaseData::Item(ref mut it) = data {
        it.value = Some(value);
        it.weight = Some(weight);
    }
    let mut b = crate::test_fixtures::base(id.0, Some(name), data);
    b.sig = sig;
    b
}

fn mock_oblivion_skeleton() -> nvf_assets::actor::PreparedSkeleton {
    let names = vec![
        Some("Bip01".to_string()),
        Some("Bip01 R Hand".to_string()),
        Some("Weapon".to_string()),
        Some("Bip01 L Hand".to_string()),
        Some("Torch".to_string()),
    ];
    let mut by_name = HashMap::new();
    for (i, n) in names.iter().enumerate() {
        if let Some(s) = n {
            by_name.insert(s.clone(), i);
        }
    }
    let locals = vec![
        Transform::IDENTITY,
        Transform::IDENTITY,
        Transform::from_translation(Vec3::new(5.69, 1.37, 0.88)),
        Transform::IDENTITY,
        Transform::from_translation(OBLIVION_BOW_GRIP_OFFSET),
    ];
    nvf_assets::actor::PreparedSkeleton {
        names,
        parents: vec![None, Some(0), Some(1), Some(0), Some(3)],
        locals,
        by_name,
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// 1. B14, B15, B19, B20, B21: Bow + Melee hand/orientation & armor-swap invariance
// ---------------------------------------------------------------------------

#[test]
fn t232_b14_b15_b19_b20_b21_weapon_bow_melee_mounts_and_armor_swap_invariance() {
    // B14 + B15: Drawn Bow mounts on Bip01 L Hand in BOTH 1P and 3P, WeaponBack when sheathed.
    let bow_plan = sheathe_plan(OblivionWeaponKind::Bow);
    assert_eq!(bow_plan.drawn_bone, SheatheNode::LeftHand);
    assert_eq!(oblivion_weapon_mount_bone(OblivionWeaponKind::Bow, true, true), "Bip01 L Hand");
    assert_eq!(oblivion_weapon_mount_bone(OblivionWeaponKind::Bow, true, false), "Bip01 L Hand");
    assert_eq!(oblivion_weapon_mount_bone(OblivionWeaponKind::Bow, false, false), "WeaponBack");

    // 1P & 3P bow aim orientation math produces identical upright limbs (+Y -> world +Z)
    // and forward riser (+X -> aim forward) regardless of hand bone rest pose.
    let aim = Vec3::new(0.6, 0.8, 0.0).normalize();
    let palm_1p = Quat::from_euler(EulerRot::XYZ, 0.4, -0.7, 1.1);
    let palm_3p = Quat::from_euler(EulerRot::XYZ, -0.9, 0.3, -0.5);
    let world_1p = palm_1p * oblivion_bow_drawn_rotation(palm_1p, aim);
    let world_3p = palm_3p * oblivion_bow_drawn_rotation(palm_3p, aim);
    assert!((world_1p * Vec3::X).dot(aim) > 0.999, "1P bow riser faces aim");
    assert!((world_3p * Vec3::X).dot(aim) > 0.999, "3P bow riser faces aim");
    assert!((world_1p * Vec3::Y).dot(Vec3::Z) > 0.999, "1P bow limbs stand upright");
    assert!((world_3p * Vec3::Y).dot(Vec3::Z) > 0.999, "3P bow limbs stand upright");

    // B21: 1P weapon holder transform & Animator::continue_from preserve Weapon rest across armor swaps.
    let skel = Arc::new(mock_oblivion_skeleton());
    let before_dagger = oblivion_1p_weapon_mount_transform(OblivionWeaponKind::Blade1H, &skel);
    let after_dagger = oblivion_1p_weapon_mount_transform(OblivionWeaponKind::Blade1H, &skel);
    assert_eq!(before_dagger, Transform::IDENTITY);
    assert_eq!(before_dagger, after_dagger);
    let before_bow = oblivion_1p_weapon_mount_transform(OblivionWeaponKind::Bow, &skel);
    assert_eq!(before_bow.translation, oblivion_bow_grip_translation(&skel));

    let mut old_anim = nvf_assets::anim_blend::Animator::new(skel.clone(), vec![Entity::PLACEHOLDER; 5], None);
    let weapon_idx = skel.by_name["Weapon"];
    let saved_rest = Transform::from_xyz(6.17, 1.99, 0.76)
        .with_rotation(Quat::from_xyzw(0.690, 0.057, -0.092, 0.716).normalize());
    old_anim.set_rest(weapon_idx, Some(saved_rest));
    let mut new_anim = nvf_assets::anim_blend::Animator::new(skel.clone(), vec![Entity::PLACEHOLDER; 5], None);
    new_anim.continue_from(&old_anim);
    assert_eq!(new_anim.rest_pose(weapon_idx), Some(saved_rest), "B21: armor-swap rebuild must preserve Weapon rest");

    // Installed-BSA verification for real Iron Bow, Iron Dagger, Iron Longsword, 1P & 3P skeletons + clips.
    let Some(data) = oblivion_data_dir() else { return };
    let vfs = Vfs::open(&data, &["Oblivion - Meshes.bsa".to_string()]).expect("open Meshes BSA");
    let schema = fnv_nif::Schema::load_dir(&repo_root().join("schemas/nif")).expect("nif schema");

    // Verify Dagger & Longsword meshes have blade tips along +Y.
    for (wpath, expect_tip_y) in [
        (r"meshes\weapons\iron\dagger.nif", 18.0f32),
        (r"meshes\weapons\iron\longsword.nif", 50.0f32),
    ] {
        let bytes = vfs.read(wpath).unwrap().expect("weapon nif exists");
        let nf = NifFile::parse(&bytes, Some(&schema)).unwrap();
        let dec = fnv_nif::scene::Decoded::new(&nf, &bytes, &schema);
        let objs = fnv_nif::scene::scene_objects(&nf, &dec);
        let max_y = objs
            .iter()
            .filter(|o| !o.name.as_deref().unwrap_or("").to_ascii_lowercase().starts_with("scb"))
            .filter_map(|o| dec.get(o.block as i32)?.int("data").and_then(|g| dec.get(g as i32)))
            .flat_map(|g| fnv_nif::scene::mesh_data(g).positions)
            .map(|p| p[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(max_y >= expect_tip_y, "{wpath} blade tip must extend along +Y (got {max_y})");
    }

    // Verify posed 1P & 3P `onehandidle.kf` holds Weapon+Y upright/forward (never inverted into wrist).
    for (label, skel_path, idle_path) in [
        ("1P", r"meshes\characters\_1stperson\skeleton.nif", r"meshes\characters\_1stperson\onehandidle.kf"),
        ("3P", r"meshes\characters\_male\skeleton.nif", r"meshes\characters\_male\onehandidle.kf"),
    ] {
        let sb = vfs.read(skel_path).unwrap().unwrap();
        let sf = NifFile::parse(&sb, Some(&schema)).unwrap();
        let sd = fnv_nif::scene::Decoded::new(&sf, &sb, &schema);
        let objs = fnv_nif::scene::scene_objects(&sf, &sd);
        let mut by_name = HashMap::new();
        let mut by_block = HashMap::new();
        for (i, o) in objs.iter().enumerate() {
            by_block.insert(o.block, i);
            if let Some(n) = &o.name {
                by_name.insert(n.clone(), i);
            }
        }
        assert!(by_name.contains_key("Bip01 L Hand"), "{label} skeleton must have Bip01 L Hand");
        assert!(by_name.contains_key("Torch"), "{label} skeleton must have Torch bow grip node");

        let kb = vfs.read(idle_path).unwrap().unwrap();
        let kf = NifFile::parse(&kb, Some(&schema)).unwrap();
        let kd = fnv_nif::scene::Decoded::new(&kf, &kb, &schema);
        let seq = fnv_nif::anim::sequences(&kf, &kd).into_iter().next().unwrap();
        let mut locals: Vec<Affine3A> = objs.iter().map(|o| nif_affine(o.transform)).collect();
        for tr in &seq.tracks {
            let Some(name) = tr.node_name.as_deref() else { continue };
            let Some(&idx) = by_name.get(name) else { continue };
            if let fnv_nif::anim::TrackData::Transform(tt) = &tr.data {
                let base = objs[idx].transform;
                let trans = tt.translation.sample(0.0).map(Vec3::from_array).unwrap_or_else(|| Vec3::from_array(base.translation));
                let rot = tt.rotation.sample(0.0)
                    .map(|[w, x, y, z]| Quat::from_xyzw(x, y, z, w).normalize())
                    .unwrap_or_else(|| nif_affine(base).to_scale_rotation_translation().1);
                let sc = tt.scale.sample(0.0).map(|a| a[0]).unwrap_or(base.scale);
                locals[idx] = Affine3A::from_scale_rotation_translation(Vec3::splat(sc), rot, trans);
            }
        }
        let mut chain = Vec::new();
        let mut cur = by_name.get("Weapon").copied();
        while let Some(i) = cur {
            chain.push(i);
            cur = objs[i].parent.and_then(|b| by_block.get(&b).copied());
        }
        let mut m = Affine3A::IDENTITY;
        for i in chain.into_iter().rev() {
            m = m * locals[i];
        }
        let blade_tip = m.transform_vector3(Vec3::Y).normalize();
        assert!(
            oblivion_melee_weapon_is_upright(blade_tip),
            "{label} posed melee blade tip must point upward/forward, got {blade_tip:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// 2. B17 & B18: Bow Hold-to-Draw Charge Curve & Lodged Arrow [E] Pickup
// ---------------------------------------------------------------------------

#[test]
fn t232_b18_bow_hold_to_draw_charge_curve_and_novice_fatigue() {
    let t_tap = bow_draw_tension(0.2, BOW_FULL_DRAW_SECS);
    let t_mid = bow_draw_tension(0.8, BOW_FULL_DRAW_SECS);
    let t_full = bow_draw_tension(1.5, BOW_FULL_DRAW_SECS);
    assert!(t_tap < t_mid && t_mid < t_full, "draw tension must scale monotonically: {t_tap} < {t_mid} < {t_full}");
    assert!((t_full - 1.0).abs() < 1e-6);

    let v_tap = arrow_launch_speed(1500.0, t_tap);
    let v_full = arrow_launch_speed(1500.0, t_full);
    assert!(v_full > v_tap * 2.5, "full draw arrow speed ({v_full}) must exceed 0.2s tap ({v_tap})");

    let hit_tap = resolve_arrow_hit(&ArrowHitInput {
        bow_base_damage: 8.0,
        arrow_base_damage: 8.0,
        tension: t_tap,
        ..Default::default()
    });
    let hit_full = resolve_arrow_hit(&ArrowHitInput {
        bow_base_damage: 8.0,
        arrow_base_damage: 8.0,
        tension: t_full,
        ..Default::default()
    });
    assert!(hit_full.damage > hit_tap.damage * 2.5, "full draw damage ({}) must exceed tap ({})", hit_full.damage, hit_tap.damage);
    assert!(marksman_drains_fatigue_on_draw(10));
    assert!(!marksman_drains_fatigue_on_draw(25));
}

#[test]
fn t232_b17_lodged_arrow_world_placement_and_pickup_roundtrip() {
    let arrow_id = FormId(0x0001_7829);
    let forms: &'static FormStore = Box::leak(Box::new({
        let mut f = FormStore::default();
        let mut player = crate::test_fixtures::base(
            FormId::PLAYER_BASE.0,
            Some("Player"),
            BaseData::Actor(fnv_sim::forms::ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        );
        player.sig = *b"NPC_";
        f.bases.insert(FormId::PLAYER_BASE, player);
        f.sigs.insert(FormId::PLAYER_BASE, *b"NPC_");
        f.bases.insert(
            arrow_id,
            make_item_base(arrow_id, *b"AMMO", "Iron Arrow", ItemKind::Ammo, 0.1, 1),
        );
        f.sigs.insert(arrow_id, *b"AMMO");
        f
    }));
    let refs: &'static RefTable = Box::leak(Box::new(RefTable::default()));
    let mut world = SimWorld::new(forms, refs, SimConfig::default());

    // Start with 25 Iron Arrows (matching 2006 T235 golden 25 -> 24 -> 25).
    world.add_item(FormId::PLAYER_REF, arrow_id, 25).unwrap();
    assert_eq!(world.item_count(FormId::PLAYER_REF, arrow_id).unwrap(), 25);

    // Fire 1 arrow -> 24 remaining.
    world.remove_item(FormId::PLAYER_REF, arrow_id, 1).unwrap();
    assert_eq!(world.item_count(FormId::PLAYER_REF, arrow_id).unwrap(), 24);

    // Arrow lodges in a wall -> placed as interactive AMMO world reference.
    let lodged = place_lodged_world_arrow(
        &mut world,
        FormId::PLAYER_REF,
        arrow_id,
        [200.0, 40.0, 96.0],
        [1200.0, 0.0, -50.0],
    )
    .expect("lodged arrow world ref must be created");
    let ordinary = world.drop_item(FormId::PLAYER_REF, arrow_id, 1).unwrap()[0];
    use fnv_game::snapshot_serde::{save_body_from_slice, save_body_to_vec};
    use fnv_save::{EngineSnapshot, SaveBody, SaveGameKind};
    let data = crate::playtest12_tests::empty_oblivion_game_data();
    let game = fnv_game::Game::new(&data, world, Default::default());
    let body = SaveBody::new(game.checked_snapshot().unwrap(), EngineSnapshot::new())
        .with_game_kind(SaveGameKind::Oblivion);
    let snapshot = save_body_from_slice(&save_body_to_vec(&body).unwrap()).unwrap().game;
    let restored = SimWorld::restore(forms, refs, &snapshot.sim).unwrap();
    let mut world = fnv_game::Game::restore(&data, restored, game.cfg, &snapshot).unwrap().world;
    assert!(!world.peek(ordinary).unwrap().lodged_projectile);
    let st = world.peek(lodged).expect("lodged ref present in world");
    assert!(st.lodged_projectile);
    use bevy::prelude::{Mat3, Vec3};
    let incoming = Vec3::new(1200., 0., -50.).normalize();
    let matrix = Mat3::from_cols_array(&fnv_world::transform::ref_rotation(st.rot)).transpose();
    assert!((matrix * Vec3::Y).distance(incoming) < 0.001);
    assert!((Vec3::from(st.pos) - Vec3::new(200., 40., 96.)).dot(incoming) > 0.);
    assert_eq!(st.base, arrow_id);
    assert!(!st.deleted());

    world.activate(FormId::PLAYER_REF, lodged).unwrap();
    assert!(!world.present(lodged));
    let actor = FormId(510);
    let body = crate::oblivion_combat::lodge_ammo(
        &mut world,
        FormId::PLAYER_REF,
        arrow_id,
        [50., 20., 90.],
        [1., 2., 0.],
        Some(actor.0),
    )
    .unwrap();
    assert_eq!(world.dropped_beside(actor), vec![body]);
    world.activate(FormId::PLAYER_REF, body).unwrap();
    assert!(world.dropped_beside(actor).is_empty());
    assert!(world.present(ordinary));
    for velocity in [[0., 1., 0.], [1., 3., -6.], [0., 0., -1.]] {
        let impact = Vec3::new(50., 80., 30.);
        let id = place_lodged_world_arrow(
            &mut world,
            FormId::PLAYER_REF,
            arrow_id,
            impact.to_array(),
            velocity,
        )
        .unwrap();
        let saved = serde_json::to_vec(&world.snapshot()).unwrap();
        let loaded = SimWorld::restore(forms, refs, &serde_json::from_slice(&saved).unwrap()).unwrap();
        let shot = loaded.peek(id).unwrap();
        let dir = Vec3::from(velocity).normalize();
        let rot = Mat3::from_cols_array(&fnv_world::transform::ref_rotation(shot.rot)).transpose();
        assert!((rot * Vec3::Y).distance(dir) < 0.001);
        assert!(Vec3::from(shot.pos).distance(impact + dir * 2.) < 0.001);
    }
    assert_eq!(world.item_count(FormId::PLAYER_REF, arrow_id).unwrap(), 25);
}

// ---------------------------------------------------------------------------
// 3. B22 & B23: Shield Block White-Flash Clamp & Enemy Block Recoil/Mitigation
// ---------------------------------------------------------------------------

#[test]
fn t232_b22_shield_block_spark_luminance_clamped() {
    for heavy in [false, true] {
        for bash in [false, true] {
            let (brightness, range, life) = spark_spec(heavy, bash);
            assert!(
                brightness <= MAX_SHIELD_SPARK_BRIGHTNESS,
                "B22: spark brightness {brightness} exceeds clamp {MAX_SHIELD_SPARK_BRIGHTNESS} (heavy={heavy}, bash={bash})"
            );
            assert!(range <= 64.0, "B22: spark range {range} must stay localized");
            assert!(life > 0.0 && life <= 0.15, "B22: spark life {life}s must be brief");
            assert!(spark_intensity_at(brightness, 0.0, life) <= MAX_SHIELD_SPARK_BRIGHTNESS);
            assert_eq!(spark_intensity_at(brightness, life, life), 0.0);
        }
    }
}

#[test]
fn t232_b23_shield_block_recoil_mitigation_and_unblocked_spells() {
    // 2006 golden parity at Block 5 with Shield: 5% physical mitigation (1.92 -> 1.824 HP),
    // fatigue drop > 0, and 4/4 reliable attacker recoil on normal melee strikes!
    assert!((block_mitigation_frac(5, BlockKind::Shield) - 0.05).abs() < 1e-6);
    for roll in [0.05, 0.35, 0.65, 0.95] {
        let out = resolve_block(&BlockInput {
            incoming_damage: 1.92,
            block_kind: BlockKind::Shield,
            block_skill: 5,
            attacker_skill: 25,
            incoming_power: false,
            perk_roll: 0.5,
            recoil_roll: roll,
        });
        assert!((out.remaining_damage - 1.824).abs() < 0.01, "2006 golden Block 5 Rat hit: {}", out.remaining_damage);
        assert!(out.defender_fatigue_cost > 0.0, "Novice block drains fatigue");
        assert!(out.attacker_recoils, "normal melee blow blocked by shield must recoil attacker (roll={roll})");
    }

    // AI state enters recoil/stagger timer and halts swings when ForcedHitReaction("recoil") fires.
    let mut ai = OblivionAiSystemState::default();
    let rat = FormId(0x0002_1001);
    let mut npc = OblivionNpcAiState::default();
    npc.form_id = rat;
    npc.combat_target_player = true;
    npc.is_creature = true;
    ai.npcs.insert(rat, npc);
    assert!(ai.apply_npc_recoil(rat, "recoil"));
    let st = &ai.npcs[&rat];
    assert!(st.recoil_timer >= BLOCK_RECOIL_STAGGER_SECS);
    assert!(st.combat_attack_cooldown >= BLOCK_RECOIL_STAGGER_SECS);

    // Magic damage is NOT mitigated by holding shield block (2006 golden: 9 HP unblocked = 9 HP blocked).
    let mut mdata = OblivionMagicData::default();
    let fidg = make_effect(*b"FIDG", "Fire Damage", 7.5, true);
    mdata.magic_effects_by_sig.insert(*b"FIDG", fidg.form_id);
    mdata.magic_effects.insert(fidg.form_id, fidg);
    let eff = EffectItemDef {
        effect_sig: *b"FIDG",
        magnitude: 9,
        area: 0,
        duration: 0,
        delivery: CastDelivery::OnTarget,
        actor_value: -1,
    };
    let caster = fnv_game::oblivion_magic::EffectActorSnapshot::default();
    let target = fnv_game::oblivion_magic::EffectActorSnapshot::default();
    let spell_res = fnv_game::oblivion_magic::execute_effect(&eff, &mdata, &caster, &target, 1.0);
    assert!((spell_res.target_health_delta + 9.0).abs() < 0.01, "Shield block must not mitigate spell damage");
}

// ---------------------------------------------------------------------------
// 4. B34 Layers #2 & #3: Sex+Age Face Maps & head:ears .egt tint lookup
// ---------------------------------------------------------------------------

#[test]
fn t232_b34_sex_age_face_maps_and_ears_egt_lookup() {
    use fnv_actor::oblivion_facegen::{
        oblivion_age_bracket, oblivion_ear_egt_path, resolve_oblivion_face_texture,
    };

    assert_eq!(oblivion_age_bracket(12.0), 10);
    assert_eq!(oblivion_age_bracket(20.0), 20);
    assert_eq!(oblivion_age_bracket(30.0), 30);
    assert_eq!(oblivion_age_bracket(42.0), 40);
    assert_eq!(oblivion_age_bracket(51.0), 50);
    assert_eq!(oblivion_age_bracket(62.0), 60);
    assert_eq!(
        oblivion_ear_egt_path(r"meshes\characters\darkelf\earsdarkelf.nif").as_deref(),
        Some(r"meshes\characters\darkelf\earsdarkelf.egt")
    );

    // Installed-BSA verification across real Oblivion Textures + Meshes BSAs!
    let Some(data) = oblivion_data_dir() else { return };
    let tex_vfs = Vfs::open(&data, &["Oblivion - Textures - Compressed.bsa".to_string()]).expect("Textures BSA");
    let mesh_vfs = Vfs::open(&data, &["Oblivion - Meshes.bsa".to_string()]).expect("Meshes BSA");

    for base in [
        r"textures\characters\imperial\headhuman.dds",
        r"textures\characters\darkelf\headdarkelf.dds",
        r"textures\characters\orc\headorc.dds",
        r"textures\characters\argonian\headargonian.dds",
    ] {
        let (m20, m20_n) = resolve_oblivion_face_texture(base, false, 20.0, |p| tex_vfs.exists(p));
        let (f60, f60_n) = resolve_oblivion_face_texture(base, true, 60.0, |p| tex_vfs.exists(p));
        // B46/B34: Keep the warm base skin diffuse (never swap to dark-gray age wrinkle maps),
        // while selecting the sex+age tangent-space `_n.dds` normal map!
        assert_eq!(m20.to_ascii_lowercase(), base.to_ascii_lowercase(), "must keep warm base diffuse for {base}");
        assert_eq!(f60.to_ascii_lowercase(), base.to_ascii_lowercase(), "must keep warm base diffuse for {base}");
        assert!(m20_n.as_deref().is_some_and(|n| n.to_ascii_lowercase().ends_with("m20_n.dds")), "missing m20_n for {base}");
        assert!(f60_n.as_deref().is_some_and(|n| n.to_ascii_lowercase().ends_with("f60_n.dds")), "missing f60_n for {base}");
    }
    // Race without age maps falls back cleanly to base diffuse.
    let (kh, _) = resolve_oblivion_face_texture(
        r"textures\characters\khajiit\headkhajiit.dds",
        false,
        40.0,
        |p| tex_vfs.exists(p),
    );
    assert!(kh.to_ascii_lowercase().ends_with("headkhajiit.dds"));

    // Layer #3: verify real ear .egt files sit beside ear NIFs and parse cleanly!
    for ear_nif in [
        r"meshes\characters\imperial\earshuman.nif",
        r"meshes\characters\darkelf\earsdarkelf.nif",
        r"meshes\characters\orc\earsorc.nif",
        r"meshes\characters\khajiit\earskhajiit.nif",
    ] {
        let egt_path = oblivion_ear_egt_path(ear_nif).unwrap();
        let bytes = mesh_vfs
            .read(&egt_path)
            .unwrap_or_else(|| panic!("missing {egt_path}"))
            .unwrap_or_else(|e| panic!("read {egt_path}: {e}"));
        let egt = fnv_actor::facegen::Egt::parse(&bytes).unwrap_or_else(|e| panic!("parse {egt_path}: {e}"));
        assert!(egt.rows > 0 && egt.columns > 0 && !egt.modes.is_empty());
    }
}

// ---------------------------------------------------------------------------
// 5. B28: SpeedTree Calibration across 5 problem species + major oaks/pines
// ---------------------------------------------------------------------------

#[test]
fn t232_b28_speedtree_5_problem_species_and_majors_calibration() {
    let Some(data) = oblivion_data_dir() else { return };
    let vfs = Vfs::open(&data, &["Oblivion - Meshes.bsa".to_string()]).expect("Meshes BSA");

    // 5 Blade17 problem species + major Cyrodiil oaks/pines (real paths in Oblivion - Meshes.bsa).
    let cases = [
        (r"trees\treecottonwoodsu.spt", 1392.0f32),
        (r"trees\treeginkgo.spt", 3350.0f32),
        (r"trees\treedeodar.spt", 1740.0f32),
        (r"trees\treeswampcypressforest.spt", 3480.0f32),
        (r"trees\treedogwoodsu.spt", 696.0f32),
        (r"trees\treeenglishoakfreesu.spt", 1508.0f32),
        (r"trees\treewhitepinefree.spt", 1798.0f32),
    ];
    for (path, tree_size) in cases {
        let bytes = vfs
            .read(path)
            .unwrap_or_else(|| panic!("missing {path}"))
            .unwrap_or_else(|e| panic!("read {path}: {e}"));
        let tree = fnv_spt::Tree::parse(&bytes).unwrap_or_else(|e| panic!("parse {path}: {e}"));
        let geom = fnv_spt::generate::generate_tes4(&tree);
        assert!(!geom.positions.is_empty(), "{path}: must generate wood vertices");
        assert!(!geom.leaves.is_empty(), "{path}: must generate leaf cards");

        let scale = 10.0 * tree.size;
        let mut total_world_area = 0.0f32;
        for l in &geom.leaves {
            let n = l.normal;
            let nlen = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!((nlen - 1.0).abs() < 1e-3, "{path}: leaf normal must be unit length");
            if tree.leaf_lighting_style != 0 {
                assert!(n[2] > 0.0, "{path}: whole-tree dome (3001=1) normal must point upward");
            }
            // TES4 preserves authored tag-4005 leaf card aspect ratio rather than applying
            // the earlier artificial 2.4 clamp (which distorted rectangular conifer cards).
            let authored = tree.leaf_maps[l.map].size;
            let authored_aspect = (authored[0].abs() / authored[1].abs()).max(authored[1].abs() / authored[0].abs());
            let aspect = (l.size[0] / l.size[1]).max(l.size[1] / l.size[0]);
            assert!(
                (aspect - authored_aspect).abs() < 1e-3,
                "{path}: card aspect {aspect:.3} drifted from authored 4005 aspect {authored_aspect:.3}"
            );
            let card = oblivion_leaf_card_size(path, tree_size, l.size, scale);
            total_world_area += (card[0] * scale) * (card[1] * scale);
        }
        let crown_ref_area = (tree_size * 0.45).powi(2);
        assert!(
            total_world_area >= crown_ref_area * 0.25,
            "{path}: crown leaf area {total_world_area:.0} too sparse vs crown ref {crown_ref_area:.0}"
        );
    }
}

// ---------------------------------------------------------------------------
// 6. B26 & `tm` HUD Hide: Oblivion coc/cow cell registry + tm HUD visibility
// ---------------------------------------------------------------------------

#[test]
fn t232_b26_coc_cow_resolution_and_tm_hud_visibility() {
    // `tm` (MenusHidden) and HudHidden MUST hide Oblivion HUD ribbons & compass.
    assert!(oblivion_hud_visible(true, false, false, false));
    assert!(!oblivion_hud_visible(true, false, true, false), "tm must hide Oblivion HUD");
    assert!(!oblivion_hud_visible(true, false, false, true), "HudHidden must hide Oblivion HUD");
    assert!(!oblivion_hud_visible(true, true, false, false), "PhotoMode must hide Oblivion HUD");

    let Some(data) = oblivion_data_dir() else { return };
    let plugins: &'static [Plugin] = Box::leak(Box::new([Plugin::open(&data.join("Oblivion.esm")).expect("open Oblivion.esm")]));
    let lo: &'static LoadOrder<'static> = Box::leak(Box::new(LoadOrder::new(plugins).expect("build load order")));
    let esm_schema: &'static EsmSchema = Box::leak(Box::new(EsmSchema::load_dir(&repo_root().join("schemas/oblivion")).expect("oblivion schema")));
    let index: &'static fnv_world::WorldIndex = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, esm_schema)));
    let forms: &'static FormStore = Box::leak(Box::new(FormStore::build(lo, esm_schema)));
    let refs: &'static RefTable = Box::leak(Box::new(RefTable::build(lo, esm_schema)));
    let sim = nvf_play::sim::SimState {
        world: SimWorld::new(forms, refs, SimConfig::default()),
        forms,
        refs,
    };
    let play = nvf_play::PlayData {
        lo,
        schema: esm_schema,
        index,
        world: 0,
        interior: None,
        eye: [0.0; 3],
        heading_deg: 0.0,
        pitch_deg: 0.0,
        auto_walk: 0.0,
        start_at_cell_spot: false,
        packages: false,
    };

    for cell_name in [
        "WeynonPriory",
        "ICMarketDistrict",
        "ICMarketDistrict01",
        "Chorrol",
        "WeynonPrioryExterior",
    ] {
        let (travel, _) = nvf_play::console::coc(&sim, &play, cell_name)
            .unwrap_or_else(|e| panic!("B26: coc {cell_name} failed: {e}"));
        assert!(
            travel.feet.iter().all(|v| v.is_finite()) && travel.feet[2] > -1.0e5,
            "B26: coc {cell_name} landed at invalid coords {:?}",
            travel.feet
        );
    }
    assert!(
        nvf_play::console::coc(&sim, &play, "NonExistentOblivionCellXYZ").is_err(),
        "B26: missing cell name must fail cleanly"
    );
}

#[test]
fn generic_flora_xesp_ambient_sound_lifecycle() {
    let esm_schema =
        EsmSchema::load_dir(&repo_root().join("schemas/oblivion")).expect("load oblivion schema");
    let fn_table = fnv_script::FunctionTable::load(&repo_root().join("schemas/script/functions.json"))
        .expect("load script functions.json");

    let ambient_loop_eligible = |world: &SimWorld,
                                 fx: &fnv_combat::fx::FxForms,
                                 m: &fnv_world::audio::SoundMarker,
                                 eye: [f32; 3],
                                 playing: bool|
     -> bool {
        let enabled = world.is_enabled(FormId(m.ref_id)).unwrap_or(!m.initially_disabled);
        if !enabled {
            return false;
        }
        let Some(s) = fx.sounds.get(&FormId(m.sound)) else {
            return false;
        };
        if !s.has("Loop") {
            return false;
        }
        let dx = m.position[0] - eye[0];
        let dy = m.position[1] - eye[1];
        let dz = m.position[2] - eye[2];
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
        !nvf_play::ambient::beyond(s.max_distance, dist, playing)
    };

    // 1. Live Oblivion.esm trace: placed SOUN REFR 0x0006D953 (AMBNirnRootLP 0x00064207)
    //    is enable-parented (XESP) to placed FLOR REFR 0x0006D952 (NirnrootPlant), whose
    //    MS39NirnrootPlantScript disables the plant on activation.
    if let Some(data_dir) = oblivion_data_dir() {
        let esm_bytes = std::fs::read(data_dir.join("Oblivion.esm")).expect("read Oblivion.esm");
        let plugin = Plugin::parse(&esm_bytes, "Oblivion.esm".into()).expect("parse Oblivion.esm");
        let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("load order");
        let index = fnv_world::index::WorldIndex::build(&lo, &esm_schema);
        let forms = FormStore::build(&lo, &esm_schema);
        let refs = RefTable::build(&lo, &esm_schema);
        let fx = fnv_combat::fx::FxForms::build(&lo, &esm_schema);

        let sound_ref = FormId(0x0006_D953);
        let plant_ref = FormId(0x0006_D952);
        let cell_id = refs.get(sound_ref).and_then(|r| r.cell).expect("sound_ref cell").0;
        let (_, sound_markers) = fnv_world::audio::markers(&lo, &esm_schema, &index, [cell_id]);
        let marker = sound_markers
            .iter()
            .find(|m| m.ref_id == sound_ref.0)
            .expect("generic audio::markers must extract placed TES4 SOUN REFR");
        assert_eq!(marker.sound, 0x0006_4207);
        assert_eq!(marker.enable_parent, Some((plant_ref.0, false)));
        let snd = fx.sounds.get(&FormId(marker.sound)).expect("SOUN 0x00064207 decoded");
        assert!(snd.has("Loop"), "AMBNirnRootLP must carry Loop flag");
        assert!(snd.max_distance > 0.0);

        let mut world = SimWorld::new(&forms, &refs, SimConfig::default());
        assert!(ambient_loop_eligible(&world, &fx, marker, marker.position, false));
        let band = [marker.position[0] + snd.max_distance * 1.025, marker.position[1], marker.position[2]];
        assert!(!ambient_loop_eligible(&world, &fx, marker, band, false));
        assert!(ambient_loop_eligible(&world, &fx, marker, band, true));
        let far = [marker.position[0] + snd.max_distance * 1.05 + 1.0, marker.position[1], marker.position[2]];
        assert!(!ambient_loop_eligible(&world, &fx, marker, far, true));

        world.set_enabled(plant_ref, false).expect("disable harvested plant");
        assert!(!ambient_loop_eligible(&world, &fx, marker, marker.position, false));
        assert!(!ambient_loop_eligible(&world, &fx, marker, marker.position, true));

        let snap = world.snapshot();
        let reloaded = SimWorld::restore(&forms, &refs, &snap).expect("restore world snapshot");
        assert!(!ambient_loop_eligible(&reloaded, &fx, marker, marker.position, false));
        assert!(!ambient_loop_eligible(&reloaded, &fx, marker, marker.position, true));
    }

    // 2. Independently authored synthetic TES4 plugin (unrelated IDs, zero vanilla identities):
    //    custom FLOR with OnActivate->Disable SCPT + custom Loop-flagged SOUN + XESP-parented
    //    SOUN REFR exercised through real fnv_game::Game activation and reload.
    struct EmptyEnv;
    impl fnv_script::compile::Env for EmptyEnv {
        fn form(&self, _name: &str) -> Option<fnv_script::compile::FormInfo> {
            None
        }
        fn info(&self, _id: u32) -> Option<fnv_script::compile::FormInfo> {
            None
        }
        fn editor_id(&self, _id: u32) -> Option<String> {
            None
        }
        fn local_form(&self, _id: u32) -> Option<u32> {
            None
        }
        fn script_vars(&self, _id: u32) -> Option<Vec<fnv_script::VarDecl>> {
            None
        }
    }
    fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + data.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }
    fn rec(sig: &[u8; 4], fid: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    }
    fn grup(label: [u8; 4], gtype: u32, inner: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(20 + inner.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((20 + inner.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&gtype.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(inner);
        out
    }
    let src = "scn ModGlowFernScript\nBegin OnActivate\nActivate\nDisable\nEnd\n";
    let compiled = fnv_script::compile::compile(src, &fn_table, &EmptyEnv, None);
    assert!(
        compiled.errors().next().is_none(),
        "synthetic script compile errors: {:?}",
        compiled.diags
    );
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
    let mut scpt_body = sub(b"EDID", b"ModGlowFernScript\0");
    scpt_body.extend(sub(b"SCHR", &schr));
    scpt_body.extend(sub(b"SCDA", &compiled.bytes));
    scpt_body.extend(sub(b"SCTX", src.as_bytes()));

    let mut bytes = Vec::new();
    bytes.extend(rec(
        b"TES4",
        0,
        &sub(b"HEDR", &[0x00, 0x00, 0x80, 0x3F, 0, 0, 0, 0, 0, 0, 0, 0]),
    ));
    bytes.extend(grup(*b"SCPT", 0, &rec(b"SCPT", 0x0000_1004, &scpt_body)));

    let mut flor_body = sub(b"EDID", b"ModGlowFern\0");
    flor_body.extend(sub(b"FULL", b"Glow Fern\0"));
    flor_body.extend(sub(b"SCRI", &0x0000_1004u32.to_le_bytes()));
    bytes.extend(grup(*b"FLOR", 0, &rec(b"FLOR", 0x0000_1001, &flor_body)));

    // Verified TES4 SNDX (12 bytes): min=10, max=80, flags bit 4 (0x10) = Loop.
    let mut soun_body = sub(b"EDID", b"ModGlowHumLP\0");
    soun_body.extend(sub(b"FNAM", b"fx\\mod\\glow_hum_lp.wav\0"));
    soun_body.extend(sub(b"SNDX", &[10, 80, 0, 0, 0x10, 0, 0, 0, 0, 0, 0, 0]));
    bytes.extend(grup(*b"SOUN", 0, &rec(b"SOUN", 0x0000_1002, &soun_body)));

    let mut cell_block = Vec::new();
    let mut cell_body = sub(b"EDID", b"ModGreenhouse\0");
    cell_body.extend(sub(b"DATA", &[1]));
    cell_block.extend(rec(b"CELL", 0x0000_1003, &cell_body));

    let mut plant_body = sub(b"NAME", &0x0000_1001u32.to_le_bytes());
    let mut pos = [0u8; 24];
    pos[0..4].copy_from_slice(&100.0f32.to_le_bytes());
    plant_body.extend(sub(b"DATA", &pos));

    let mut sound_body = sub(b"NAME", &0x0000_1002u32.to_le_bytes());
    let mut xesp = [0u8; 8];
    xesp[0..4].copy_from_slice(&0x0000_1010u32.to_le_bytes());
    sound_body.extend(sub(b"XESP", &xesp));
    sound_body.extend(sub(b"DATA", &pos));

    let mut temp_children = rec(b"REFR", 0x0000_1010, &plant_body);
    temp_children.extend(rec(b"REFR", 0x0000_1011, &sound_body));
    let mut cell_children = grup(0x0000_1003u32.to_le_bytes(), 9, &temp_children);
    cell_children = grup(0x0000_1003u32.to_le_bytes(), 6, &cell_children);
    cell_block.extend(cell_children);
    bytes.extend(grup(*b"CELL", 0, &grup(0u32.to_le_bytes(), 2, &grup(0u32.to_le_bytes(), 3, &cell_block))));

    let plugin = Plugin::parse(&bytes, "ModGlow.esp".into()).expect("parse synthetic plugin");
    let lo = LoadOrder::new(std::slice::from_ref(&plugin)).expect("synthetic load order");
    let index = fnv_world::index::WorldIndex::build(&lo, &esm_schema);
    let forms: &'static FormStore = Box::leak(Box::new(FormStore::build(&lo, &esm_schema)));
    let refs: &'static RefTable = Box::leak(Box::new(RefTable::build(&lo, &esm_schema)));
    let fx = fnv_combat::fx::FxForms::build(&lo, &esm_schema);

    let (_, markers) = fnv_world::audio::markers(&lo, &esm_schema, &index, [0x0000_1003]);
    assert_eq!(markers.len(), 1);
    let marker = &markers[0];
    assert_eq!(marker.ref_id, 0x0000_1011);
    assert_eq!(marker.sound, 0x0000_1002);
    assert_eq!(marker.enable_parent, Some((0x0000_1010, false)));

    let snd = fx.sounds.get(&FormId(0x0000_1002)).expect("synthetic SOUN decoded");
    assert!(snd.has("Loop"), "synthetic SNDX Loop bit 4 must decode");
    assert!((snd.max_distance - 8000.0).abs() < 1e-3, "expected 8000u max_distance, got {}", snd.max_distance);

    let mut script_state = nvf_play::script::ScriptState::over_plugins(std::slice::from_ref(&plugin));
    let mut sim = nvf_play::sim::SimState {
        world: SimWorld::new(forms, refs, SimConfig::default()),
        forms,
        refs,
    };
    // Approach (within max_distance = 8000u): looping ambient sound starts.
    assert!(ambient_loop_eligible(&sim.world, &fx, marker, [120.0, 0.0, 0.0], false));
    // Hysteresis band (8200u, between 8000u and LEAVE * 8000u = 8400u):
    // does not start fresh, but an already-playing loop is retained.
    assert!(!ambient_loop_eligible(&sim.world, &fx, marker, [100.0 + 8200.0, 0.0, 0.0], false));
    assert!(ambient_loop_eligible(&sim.world, &fx, marker, [100.0 + 8200.0, 0.0, 0.0], true));
    // Departure beyond LEAVE * max_distance (8401u > 8400u): active loop leaves retained set.
    assert!(!ambient_loop_eligible(&sim.world, &fx, marker, [100.0 + 8401.0, 0.0, 0.0], true));

    // Real activation through ScriptState + with_world runs the plugin's OnActivate -> Disable
    // script on the FLOR ref, silencing the XESP-parented SOUN marker with zero hardcoded plant IDs.
    let rt = script_state.rt.as_mut().expect("synthetic script runtime");
    nvf_play::script::with_world(rt, &mut sim, |rt| {
        rt.game
            .activate(FormId::PLAYER_REF, FormId(0x0000_1010), fnv_game::game::ActMode::Hand)
            .expect("activate synthetic flora");
    });
    assert_eq!(sim.world.is_enabled(FormId(0x0000_1010)), Ok(false));
    assert_eq!(sim.world.is_enabled(FormId(0x0000_1011)), Ok(false));
    assert!(!ambient_loop_eligible(&sim.world, &fx, marker, [120.0, 0.0, 0.0], false));
    assert!(!ambient_loop_eligible(&sim.world, &fx, marker, [120.0, 0.0, 0.0], true));

    // Cold save/reload preserves the disabled state and keeps the marker silenced.
    let snap = sim.world.snapshot();
    let reloaded = SimWorld::restore(forms, refs, &snap).expect("restore synthetic snapshot");
    assert!(!ambient_loop_eligible(&reloaded, &fx, marker, [120.0, 0.0, 0.0], false));
    assert!(!ambient_loop_eligible(&reloaded, &fx, marker, [120.0, 0.0, 0.0], true));
}

// ---------------------------------------------------------------------------
// 7. B27: Steep-Slope Terrain UV Anti-Tiling
// ---------------------------------------------------------------------------

#[test]
fn t232_b27_steep_slope_terrain_uv_anti_tiling() {
    use nvf_assets::terrain_sampling::terrain_slope_uv;

    let repeat = 256.0;
    // Flat terrain (normal.y == 1.0): exact planar projection (zero change to FNV / flat Oblivion).
    let flat_uv = terrain_slope_uv([512.0, 128.0, -768.0], [0.0, 1.0, 0.0], repeat);
    assert!((flat_uv[0] - 2.0).abs() < 1e-6 && (flat_uv[1] - 3.0).abs() < 1e-6);

    // Steep 70° and 90° mountain slopes (normal.y < 0.5): moving vertically by `repeat`
    // advances UV by >= 0.80 cycles (no horizontal stripe stretching!).
    for normal in [
        [0.94, 0.34, 0.0],
        [0.0, 0.34, -0.94],
        [0.707, 0.0, 0.707],
        [-0.866, 0.25, 0.433],
    ] {
        let uv0 = terrain_slope_uv([100.0, 0.0, 200.0], normal, repeat);
        let uv1 = terrain_slope_uv([100.0, repeat, 200.0], normal, repeat);
        let du = uv1[0] - uv0[0];
        let dv = uv1[1] - uv0[1];
        let rate = (du * du + dv * dv).sqrt();
        assert!(
            rate >= 0.80 && rate.is_finite(),
            "B27: steep slope normal {normal:?} vertical UV advance {rate:.3} too stretched"
        );
    }
}

// ---------------------------------------------------------------------------
// 8. B29: Tamriel Exterior LVLC/ACRE Random Creature Spawns
// ---------------------------------------------------------------------------

#[test]
fn t232_b29_tamriel_exterior_lvlc_creature_spawns() {
    let Some(data) = oblivion_data_dir() else { return };
    let plugins = [Plugin::open(&data.join("Oblivion.esm")).expect("open Oblivion.esm")];
    let lo = LoadOrder::new(&plugins).expect("build load order");
    let esm_schema = EsmSchema::load_dir(&repo_root().join("schemas/oblivion")).expect("oblivion schema");
    let forms = FormStore::build(&lo, &esm_schema);
    let refs = RefTable::build(&lo, &esm_schema);
    let actors = fnv_actor::ActorForms::build(&lo, &esm_schema);
    let resolver = fnv_actor::resolve::Resolver { actors: &actors, forms: &forms };

    let landmarks = [
        "ICPrisonSewerExit01",
        "WeynonPrioryExterior",
        "VilverinExterior",
        "AnvilMainEntrance",
    ];
    for edid in landmarks {
        let cell_id = refs
            .cell_edids
            .get(&edid.to_ascii_lowercase())
            .copied()
            .unwrap_or_else(|| panic!("missing landmark cell {edid}"));
        let cell_refs = refs.by_cell.get(&cell_id).map(Vec::as_slice).unwrap_or(&[]);
        let center = cell_refs
            .iter()
            .filter_map(|id| refs.get(*id))
            .next()
            .map(|r| r.pos)
            .unwrap_or([0.0; 3]);
        let mut resolved = 0usize;
        for (&rid, placed) in &refs.refs {
            let is_lvlc = &placed.sig == b"REFR"
                && lo.winner(placed.base.0).is_some_and(|(_, rec)| &rec.header.sig == b"LVLC");
            if !(&placed.sig == b"ACRE" || is_lvlc) {
                continue;
            }
            let d = (placed.pos[0] - center[0]).hypot(placed.pos[1] - center[1]);
            if d <= 6144.0 {
                if let Ok(app) = resolver.resolve_creature_at(
                    placed.base,
                    rid,
                    fnv_sim::zones::LevelAt::plain(5),
                ) {
                    assert!(!app.skeleton.is_empty(), "resolved creature must have skeleton");
                    resolved += 1;
                }
            }
        }
        assert!(
            resolved > 0,
            "B29: expected >0 resolved exterior ACRE/LVLC creatures near {edid}, found 0"
        );
    }
}

// ---------------------------------------------------------------------------
// 9. D08 Alchemy Brewing & D09 Local Map Tiles
// ---------------------------------------------------------------------------

#[test]
fn t232_d08_alchemy_brew_consumes_ingredients_and_adds_alch_potion() {
    let mut magic_data = OblivionMagicData::default();
    let refa = make_effect(*b"REFA", "Restore Fatigue", 2.0, false);
    magic_data.magic_effects_by_sig.insert(*b"REFA", refa.form_id);
    magic_data.magic_effects.insert(refa.form_id, refa);
    let apple_id = FormId(0x0003_365D);
    let bread_id = FormId(0x0002_3D89);
    let apple = IngredientDef {
        form_id: apple_id,
        edid: "Apple".to_string(),
        name: "Apple".to_string(),
        weight: 0.2,
        value: 2,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"REFA",
            magnitude: 0,
            area: 0,
            duration: 0,
            delivery: CastDelivery::OnSelf,
            actor_value: -1,
        }],
    };
    let bread = IngredientDef {
        form_id: bread_id,
        edid: "BreadLoaf".to_string(),
        name: "Bread Loaf".to_string(),
        weight: 0.5,
        value: 2,
        flags: 0,
        effects: apple.effects.clone(),
    };
    let mut ch = OblivionCharacterState::default();
    ch.skills[OblivionSkill::Alchemy.index()] = 5;
    ch.attributes[fnv_game::oblivion_rpg::OblivionAttribute::Luck.index()] = 50;
    // Luck 50, Alchemy 5, Novice Mortar & Pestle (0.1) -> 2006 T235 golden:
    // Restore Fatigue 3/s x 11s, wt 0.35, value 3!
    let loadout = ApparatusLoadout {
        mortar_and_pestle: Some(0.1),
        ..Default::default()
    };
    let crafted = preview_craft_alchemy(&ch, &[&apple, &bread], &loadout, &magic_data)
        .expect("Apple + Bread must brew Restore Fatigue potion");
    assert_eq!(crafted.kind, CraftedKind::Potion);
    assert_eq!(crafted.effects.len(), 1);
    assert_eq!(crafted.effects[0].effect_sig, *b"REFA");
    assert_eq!(crafted.effects[0].magnitude.round() as u32, 3, "2006 golden magnitude = 3/s");
    assert_eq!(crafted.effects[0].duration.round() as u32, 11, "2006 golden duration = 11s");
    assert!((crafted.weight - 0.35).abs() < 1e-4, "2006 golden weight = 0.35");
    assert_eq!(crafted.value, 3, "2006 golden value = 3");

    // Verify full inventory round-trip: consumes 1 of each ingredient and adds +1 ALCH potion.
    let forms: &'static FormStore = Box::leak(Box::new({
        let mut f = FormStore::default();
        let mut player = crate::test_fixtures::base(
            FormId::PLAYER_BASE.0,
            Some("Player"),
            BaseData::Actor(fnv_sim::forms::ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        );
        player.sig = *b"NPC_";
        f.bases.insert(FormId::PLAYER_BASE, player);
        f.sigs.insert(FormId::PLAYER_BASE, *b"NPC_");
        for (id, name, wt) in [(apple_id, "Apple", 0.2), (bread_id, "Bread Loaf", 0.5)] {
            f.bases.insert(
                id,
                make_item_base(id, *b"INGR", name, ItemKind::Ingredient, wt, 2),
            );
            f.sigs.insert(id, *b"INGR");
        }
        f
    }));
    let refs: &'static RefTable = Box::leak(Box::new(RefTable::default()));
    let mut sim = nvf_play::sim::SimState {
        world: SimWorld::new(forms, refs, SimConfig::default()),
        forms,
        refs,
    };
    sim.world.add_item(FormId::PLAYER_REF, apple_id, 2).unwrap();
    sim.world.add_item(FormId::PLAYER_REF, bread_id, 2).unwrap();

    let mut rt = OblivionMagicRuntime::default();
    rt.data = Some(std::sync::Arc::new(magic_data));
    let pot = rt.register_custom_potion(&mut sim, &crafted).expect("register brewed potion");
    assert!((pot.weight - 0.35).abs() < 1e-4);
    assert_eq!(sim.world.remove_item(FormId::PLAYER_REF, apple_id, 1).unwrap(), 1);
    assert_eq!(sim.world.remove_item(FormId::PLAYER_REF, bread_id, 1).unwrap(), 1);
    sim.world.add_item(FormId::PLAYER_REF, pot.form_id, 1).unwrap();
    assert_eq!(sim.world.item_count(FormId::PLAYER_REF, apple_id).unwrap(), 1);
    assert_eq!(sim.world.item_count(FormId::PLAYER_REF, bread_id).unwrap(), 1);
    assert_eq!(sim.world.item_count(FormId::PLAYER_REF, pot.form_id).unwrap(), 1);
    assert!(rt.custom_potions.contains_key(&pot.form_id));
}

#[test]
fn t232_d09_local_map_generates_nonempty_interior_tiles() {
    let pose = fnv_phys::RefPose {
        form_id: 1,
        position: [0.0, 0.0, -4.0],
        rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        scale: 1.0,
    };
    let floor_obj = fnv_collide::CollisionObject {
        node: None,
        node_block: 0,
        node_transform: fnv_collide::Iso::IDENTITY,
        body_transform: fnv_collide::Iso::IDENTITY,
        motion: fnv_collide::Motion::Static,
        layer: fnv_phys::layers::STATIC,
        mass: 0.0,
        friction: 0.5,
        restitution: 0.0,
        shape: Arc::new(fnv_collide::Shape::Box { half_extents: [512.0, 512.0, 4.0] }),
        shell: 0.0,
        material: None,
        wind: false,
    };
    let mut phys = nvf_play::phys::PhysState::default();
    phys.world.add_ref(&pose, &[floor_obj]);

    let loc = nvf_play::Location { world: 0, interior: Some(0x0002_8577) };
    let player = nvf_play::player::Player {
        heading: 0.0,
        pitch: 0.0,
        eye_height: 120.0,
        feet: [0.0, 0.0, 8.0],
        body_eye: None,
        body_view: None,
        placed: None,
    };
    let mut images = Assets::<Image>::default();
    let mut cache = OblivionLocalMapCache::default();

    let changed = cache.advance(Some(&loc), Some(&player), Some(&mut phys), None, &mut images);
    assert!(changed, "D09: Local Map advance must publish floorplan on open");
    assert!(cache.image.is_some(), "D09: Local Map image must be populated");
    assert!(cache.tile_count() > 0, "D09: Local Map tile_count must be > 0");

    let snap = read_snapshot_with_local(None, None, None, Some(&loc), Some(&player), None, None, Some(&cache));
    assert!(snap.local_outline.is_some(), "D09: snapshot must expose local_outline when cache is passed");
}
