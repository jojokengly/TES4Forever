//! T259 — P0 `terrain.wesl` `layer_repeat` WGSL Fix + Permanent Shader Define-Matrix Guard
//! + T247/Wave-11 Follow-Ups (`B53`, `B43`, `B44`, `B45`, `B54`, `B55`, `B56`, `B57`, `B58`).

use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use fnv_game::oblivion_magic::{
    preview_craft_alchemy, ApparatusLoadout, CastDelivery, CraftedKind, EffectItemDef,
    IngredientDef, MagicSchool, OblivionMagicData, OblivionMagicEffectDef, PotionDef, SpellDef,
    SpellType,
};
use fnv_game::oblivion_rpg::{MasteryTier, OblivionAttribute, OblivionCharacterState, OblivionSkill};
use fnv_game::oblivion_systems::{
    release_player_from_jail, send_player_to_jail,
};
use fnv_sim::forms::{BaseData, BaseForm, FormStore, Item, ItemKind};
use fnv_sim::{FormId, RefTable, World as SimWorld};
use std::collections::{BTreeMap, BTreeSet};

use crate::combat_render::{oblivion_1p_shield_rest_transform, oblivion_1p_shield_transform};
use crate::oblivion_magic::{
    apply_oblivion_potion_effects_to_game, sync_player_passive_diseases, ActiveTargetDot,
    OblivionMagicActorEffects, OblivionMagicRuntime,
};
use crate::oblivion_menu::live_submenus::{
    sync_submenu_play_state, ActiveOblivionSubmenu, EnchantingLive, GuardArrestLive,
    OblivionSubmenuOverlay, SpellmakingLive,
};
use crate::world::{
    horse_rider_mount_position, HORSE_ATTACH_BONE, HORSE_RIDER_SEATED_EYE_HEIGHT,
    TORCH02_FORM_ID,
};

pub(crate) fn empty_oblivion_game_data() -> fnv_game::data::GameData {
    let lo = fnv_esm::LoadOrder::new(&[]).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = fnv_esm::schema::Schema::load_dir(root.join("oblivion")).unwrap();
    let table = fnv_script::FunctionTable::builtin().expect("builtin table");
    let json: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let refs = RefTable::default();
    let mut data = fnv_game::data::GameData::build(&lo, &schema, table, &json, &refs);
    data.header_format = fnv_esm::raw::HeaderFormat::Tes4;
    data
}

fn empty_item(kind: ItemKind, slots: Option<u32>) -> Item {
    Item {
        kind,
        value: Some(10),
        money: None,
        auto_worth: None,
        weight: Some(1.0),
        slots,
        projectile: None,
        health: Some(100),
        non_playable: false,
        cant_drop: false,
        armor_class: Default::default(),
        power_armor: false,
        armor_dr: None,
        armor_dt: None,
        weapon_damage: None,
        weight_mods: [0.0; 3],
        drawable: false,
        not_for_npcs: false,
        thrown: false,
        quest_item: false,
        icon: None,
        placed_count: None,
        teaches: None,
        cant_be_taken: false,
        modulates_voice: false,
        weapon_traits: None,
    }
}

// ---------------------------------------------------------------------------
// 1. B53 + B27 — `terrain.wesl` Permanent Define-Matrix Symbol Guard
// ---------------------------------------------------------------------------

fn eval_wesl_cond(expr: &str, defs: &BTreeMap<&str, bool>) -> bool {
    let s = expr.trim();
    if let Some(inner) = strip_outer_parens(s) {
        return eval_wesl_cond(inner, defs);
    }
    if let Some(pos) = find_top_level_op(s, "||") {
        return eval_wesl_cond(&s[..pos], defs) || eval_wesl_cond(&s[pos + 2..], defs);
    }
    if let Some(pos) = find_top_level_op(s, "&&") {
        return eval_wesl_cond(&s[..pos], defs) && eval_wesl_cond(&s[pos + 2..], defs);
    }
    if let Some(rest) = s.strip_prefix('!') {
        return !eval_wesl_cond(rest, defs);
    }
    defs.get(s).copied().unwrap_or(false)
}

fn strip_outer_parens(s: &str) -> Option<&str> {
    if !s.starts_with('(') || !s.ends_with(')') {
        return None;
    }
    let mut depth = 0i32;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 && i + 1 < s.len() {
                    return None;
                }
            }
            _ => {}
        }
    }
    (depth == 0).then(|| &s[1..s.len() - 1])
}

fn find_top_level_op(s: &str, op: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let op_b = op.as_bytes();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i + op_b.len() <= bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ if depth == 0 && &bytes[i..i + op_b.len()] == op_b => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn parse_leading_if(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    let rest = trimmed.strip_prefix("@if(")?;
    let mut depth = 1i32;
    for (i, ch) in rest.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&rest[..i], rest[i + 1..].trim_start()));
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_import_symbols(import_tail: &str) -> Vec<String> {
    let stmt = import_tail.trim().trim_end_matches(';');
    if let (Some(l), Some(r)) = (stmt.find('{'), stmt.rfind('}')) {
        stmt[l + 1..r]
            .split(',')
            .map(|tok| tok.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    } else if let Some(last) = stmt.rsplit("::").next() {
        vec![last.trim().to_string()]
    } else {
        Vec::new()
    }
}

fn extract_fn_name(tail: &str) -> Option<String> {
    let after = tail.strip_prefix("fn ")?;
    let name: String = after
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Evaluates `terrain.wesl` line-by-line under a concrete WESL define set, returning
/// `(active_declared_and_imported_symbols, active_source_lines)`.
fn preprocess_wesl_for_defines(
    src: &str,
    defs: &BTreeMap<&str, bool>,
) -> (BTreeSet<String>, Vec<(usize, String)>) {
    let mut declared = BTreeSet::new();
    let mut active_lines = Vec::new();
    let mut brace_stack: Vec<bool> = Vec::new();

    for (idx, raw_line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let code = raw_line.split("//").next().unwrap_or("");
        let trimmed = code.trim();
        let parent_active = brace_stack.iter().all(|&b| b);

        let (line_active, body) = if let Some((cond, tail)) = parse_leading_if(trimmed) {
            (parent_active && eval_wesl_cond(cond, defs), tail)
        } else {
            (parent_active, trimmed)
        };

        let opens = body.chars().filter(|&c| c == '{').count();
        let closes = body.chars().filter(|&c| c == '}').count();

        if line_active && !body.is_empty() {
            if let Some(imp) = body.strip_prefix("import ") {
                for sym in extract_import_symbols(imp) {
                    declared.insert(sym);
                }
            } else if let Some(fn_name) = extract_fn_name(body) {
                declared.insert(fn_name);
            }
            active_lines.push((line_no, body.to_string()));
        }

        if opens >= closes {
            for _ in 0..(opens - closes) {
                brace_stack.push(line_active);
            }
        } else {
            for _ in 0..(closes - opens) {
                brace_stack.pop();
            }
        }
    }
    (declared, active_lines)
}

#[test]
fn t259_b53_terrain_wesl_all_helpers_declared_across_all_define_combinations() {
    let terrain_wesl = include_str!("../../nvforever/src/terrain.wesl");
    let sampling_wesl = nvf_assets::terrain_sampling::SAMPLING_SOURCE;

    // 1. Unconditional helper declarations required for both Oblivion & FNV terrain rendering.
    assert!(
        terrain_wesl.contains("\nfn layer_repeat(instance_index: u32) -> f32 {"),
        "B53: layer_repeat MUST be declared unconditionally (not gated by @if(TERRAIN_ANTI_TILING))"
    );
    assert!(
        !terrain_wesl.contains("@if(TERRAIN_ANTI_TILING) fn layer_repeat("),
        "B53 regression: layer_repeat must never be gated by TERRAIN_ANTI_TILING"
    );
    assert!(
        sampling_wesl.contains("fn terrain_steep_uv_offset("),
        "B27: terrain_steep_uv_offset must be declared unconditionally in terrain_sampling.wesl"
    );

    let watched_helpers = [
        "layer_repeat",
        "layer_tile",
        "terrain_steep_uv_offset",
        "terrain_footprint",
        "terrain_taps",
        "layer_diffuse_antitiled",
        "layer_normal_antitiled",
        "parallax_tap",
        "parallax_shift",
        "parallax_shift_taps",
        "parallax_self_shadow",
        "height_params",
        "base_diffuse",
        "base_reference",
        "layer_reference",
    ];

    // 2. Sweep ALL 64 combinations of the 6 core terrain shader defines!
    let keys = [
        "BINDLESS",
        "TERRAIN_ANTI_TILING",
        "TERRAIN_HEIGHT_BLEND",
        "TERRAIN_PARALLAX",
        "VERTEX_UVS_A",
        "NVF_PHYSICAL_PBR",
    ];
    for mask in 0..(1u32 << keys.len()) {
        let mut defs = BTreeMap::new();
        for (bit, &k) in keys.iter().enumerate() {
            defs.insert(k, (mask & (1 << bit)) != 0);
        }
        defs.insert("SURFACE_BAKE", false);
        defs.insert("VERTEX_COLORS", true);
        defs.insert("VERTEX_UVS_B", true);
        defs.insert("VERTEX_TANGENTS", true);

        let (declared, active_lines) = preprocess_wesl_for_defines(terrain_wesl, &defs);
        for (line_no, line) in &active_lines {
            if line.starts_with("fn ") || line.starts_with("import ") {
                continue;
            }
            for helper in watched_helpers {
                let needle = format!("{helper}(");
                if let Some(pos) = line.find(&needle) {
                    let prev_ident = pos > 0
                        && (line.as_bytes()[pos - 1].is_ascii_alphanumeric()
                            || line.as_bytes()[pos - 1] == b'_');
                    if !prev_ident {
                        assert!(
                            declared.contains(helper),
                            "B53 shader compile break: `{helper}()` called at terrain.wesl:{line_no} \
                             but NOT declared/imported under defines {defs:?}"
                        );
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 2. B43 — Altar & Guard Arrest Cursor Release Never Recaptured Across Frames
// ---------------------------------------------------------------------------

#[test]
fn t259_b43_altars_and_guard_arrest_hold_external_modal_and_unlock_cursor() {
    let mut app = App::new();
    app.add_plugins(bevy::state::app::StatesPlugin);
    app.insert_state(nvf_play::PlayState::Playing);
    app.init_resource::<OblivionSubmenuOverlay>();
    app.init_resource::<nvf_play::ExternalModalOverlay>();
    app.world_mut().spawn((
        PrimaryWindow,
        CursorOptions {
            visible: false,
            grab_mode: CursorGrabMode::Confined,
            ..default()
        },
    ));
    app.add_systems(Update, sync_submenu_play_state);

    let cases: [(&str, ActiveOblivionSubmenu); 3] = [
        (
            "Spellmaking Altar",
            ActiveOblivionSubmenu::Spellmaking(SpellmakingLive {
                spell_name: "Test Bolt".into(),
                added: Vec::new(),
                added_sigs: Vec::new(),
                added_meta: Vec::new(),
                selected_known: 0,
                editing: None,
                known_scroll: 0,
                added_scroll: 0,
                status: None,
            }),
        ),
        (
            "Enchanting Altar",
            ActiveOblivionSubmenu::Enchanting(EnchantingLive {
                item_name: "Iron Longsword".into(),
                item_id: None,
                soul_gem_name: "Grand Soul Gem".into(),
                soul_gem_id: None,
                added: Vec::new(),
                added_sigs: Vec::new(),
                added_meta: Vec::new(),
                selected_known: 0,
                editing: None,
                known_scroll: 0,
                added_scroll: 0,
                status: None,
            }),
        ),
        (
            "Guard Arrest",
            ActiveOblivionSubmenu::GuardArrest(GuardArrestLive {
                guard: FormId(0x0001_C351),
                guard_name: "Imperial Watch".into(),
                bounty: 100,
                resolved: false,
                status: None,
            }),
        ),
    ];

    for (label, menu) in cases {
        {
            let mut q = app.world_mut().query_filtered::<&mut CursorOptions, With<PrimaryWindow>>();
            let mut c = q.single_mut(app.world_mut()).unwrap();
            c.visible = false;
            c.grab_mode = CursorGrabMode::Confined;
        }
        app.world_mut().resource_mut::<OblivionSubmenuOverlay>().active = Some(menu);

        for frame in 0..5 {
            app.update();
            assert!(
                app.world().resource::<nvf_play::ExternalModalOverlay>().0,
                "{label} frame {frame}: ExternalModalOverlay must stay true so hold_player never reverts PlayState::Menu"
            );
            let mut q = app.world_mut().query_filtered::<&CursorOptions, With<PrimaryWindow>>();
            let c = q.single(app.world()).unwrap();
            assert!(c.visible, "{label} frame {frame}: cursor must be visible");
            assert_eq!(
                c.grab_mode,
                CursorGrabMode::None,
                "{label} frame {frame}: cursor must be unlocked"
            );
            if frame >= 1 {
                assert_eq!(
                    *app.world().resource::<State<nvf_play::PlayState>>().get(),
                    nvf_play::PlayState::Menu,
                    "{label} frame {frame}: PlayState must remain Menu without flipping back to Playing"
                );
            }
        }

        app.world_mut().resource_mut::<OblivionSubmenuOverlay>().close();
        app.update();
        app.update();
        assert!(!app.world().resource::<nvf_play::ExternalModalOverlay>().0);
        assert_eq!(
            *app.world().resource::<State<nvf_play::PlayState>>().get(),
            nvf_play::PlayState::Playing
        );
    }
}

// ---------------------------------------------------------------------------
// 3. B44 Follow-Up — Jail Bed Release Teleports to Prison Exterior & Clears State
// ---------------------------------------------------------------------------

#[test]
fn t259_b44_jail_bed_release_clears_imprisonment_and_teleports_to_prison_exterior() {
    let data = empty_oblivion_game_data();
    let forms = FormStore::default();
    let mut refs = RefTable::default();
    let player = crate::test_fixtures::placed(FormId::PLAYER_REF.0, 7, 90);
    refs.refs.insert(player.id, player);
    for (id, cell) in [(201, 91), (202, 92)] {
        let mut marker = crate::test_fixtures::placed(id, 4, cell);
        marker.pos = [id as f32, 1., 2.];
        refs.refs.insert(marker.id, marker);
    }
    refs.cell_world.insert(FormId(92), FormId(93));
    let world = SimWorld::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    game.player.oblivion = Some(OblivionCharacterState::default());

    game.oblivion_scripts.crime_gold = 100;
    game.oblivion_scripts.jail_cell_override = Some(FormId(91));
    let _ = send_player_to_jail(&mut game, 42);
    assert_eq!(game.world.peek(FormId::PLAYER_REF).unwrap().pos, [201., 1., 2.]);
    assert!(game.oblivion_scripts.player_in_jail);

    if let Some(obl) = game.player.oblivion.as_mut() {
        obl.health = 15.0;
    }

    assert!(
        release_player_from_jail(&mut game),
        "release_player_from_jail must return true when player_in_jail was set"
    );
    assert!(
        !game.oblivion_scripts.player_in_jail,
        "player_in_jail must be cleared after serving sentence"
    );
    assert_eq!(game.oblivion_scripts.crime_gold, 0);
    assert_eq!(game.world.peek(FormId::PLAYER_REF).unwrap().pos, [202., 1., 2.]);
    assert!(game.oblivion_scripts.jail_cell_override.is_none());
    let obl = game.player.oblivion.as_ref().unwrap();
    assert!(
        (obl.health - obl.max_health).abs() < 1e-3,
        "serving jail sleep must restore full health"
    );
    assert!(!release_player_from_jail(&mut game));
}

// ---------------------------------------------------------------------------
// 4. B45 Follow-Up — 1P Shield Covers Left Forearm/Hand Without Clipping Camera
// ---------------------------------------------------------------------------

#[test]
fn t259_b45_1p_shield_covers_left_hand_on_block_without_clipping() {
    let base = Transform::IDENTITY;
    let rest = oblivion_1p_shield_rest_transform(base);
    let block = oblivion_1p_shield_transform(rest, true);

    assert!(rest.translation.x > 0.0, "rest shield must not slide behind wrist: {:?}", rest.translation);
    assert!(block.translation.x > rest.translation.x + 2.0, "block must advance shield over hand: {:?}", block.translation);
    assert!(rest.translation.y <= -2.0 && block.translation.y < rest.translation.y);
    assert!(rest.scale.x >= 0.80 && rest.scale.x <= 0.92);
    assert_eq!(oblivion_1p_shield_transform(rest, false), rest);
}

// ---------------------------------------------------------------------------
// 5. B54 — Trainer AIDT Skill Index & Max Training Level (Ida Vlinorman 14/40)
// ---------------------------------------------------------------------------

#[test]
fn t259_b54_trainer_aidt_decodes_ida_vlinorman_acrobatics_max_40() {
    let mut data = empty_oblivion_game_data();
    let ida_base = FormId(0x0001_C4C5);
    let ida_ref = FormId(0x0001_C4C6);
    let ida = fnv_game::data::ActorDef {
        sig: *b"NPC_",
        services: fnv_game::services::TRAINING,
        train_skill: Some(14), // 0x0E = Acrobatics in TES4 AIDT
        train_level: Some(40), // Basic trainer max 40
        ..Default::default()
    };
    data.actors.insert(ida_base, ida);

    let forms = FormStore::default();
    let mut refs = RefTable::default();
    refs.refs.insert(
        ida_ref,
        fnv_sim::refs::PlacedRef {
            sig: *b"ACHR",
            ..crate::test_fixtures::placed(ida_ref.0, ida_base.0, 0x0000_003C)
        },
    );
    let world = SimWorld::new(&forms, &refs, Default::default());
    let game = fnv_game::Game::new(&data, world, Default::default());

    let (sk_idx, max_lvl) = game.trainer_spec(ida_ref).expect("Ida trainer spec must resolve");
    assert_eq!(sk_idx, Some(14));
    assert_eq!(max_lvl, Some(40));
    assert_eq!(
        OblivionSkill::ALL[usize::from(sk_idx.unwrap())],
        OblivionSkill::Acrobatics,
        "AIDT train_skill=14 MUST map to Acrobatics (not Destruction!)"
    );
}

// ---------------------------------------------------------------------------
// 6. B55 — Brewed Poison DoT (`Nightshade + Wisp Stalk`) = `1/s × 5s` & 5 HP Multi-Tick
// ---------------------------------------------------------------------------

fn sample_alchemy_magic_data() -> OblivionMagicData {
    let mut d = OblivionMagicData::default();
    let dghe_id = FormId(0x0002_0001);
    d.magic_effects_by_sig.insert(*b"DGHE", dghe_id);
    d.magic_effects.insert(
        dghe_id,
        OblivionMagicEffectDef {
            form_id: dghe_id,
            edid: "DGHE".into(),
            sig: *b"DGHE",
            name: "Damage Health".into(),
            description: String::new(),
            model_path: String::new(),
            icon_path: String::new(),
            flags: 0x0001 | 0x0004,
            base_cost: 12.0,
            associated_item: FormId(0),
            school: MagicSchool::Destruction,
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
        },
    );
    d
}

#[test]
fn t259_b55_brewed_poison_nightshade_wisp_stalk_1_for_5s_and_multi_tick_dot() {
    let magic = sample_alchemy_magic_data();
    let mut ch = OblivionCharacterState::default();
    assert_eq!(ch.attribute(OblivionAttribute::Luck), 50);
    ch.skills[OblivionSkill::Alchemy.index()] = 5;

    let eff_dghe = EffectItemDef {
        effect_sig: *b"DGHE",
        magnitude: 0,
        area: 0,
        duration: 0,
        delivery: CastDelivery::OnSelf,
        actor_value: -1,
    };
    let nightshade = IngredientDef {
        form_id: FormId(0x0003_3688),
        edid: "Nightshade".into(),
        name: "Nightshade".into(),
        value: 1,
        weight: 0.1,
        flags: 0,
        effects: vec![eff_dghe],
    };
    let wisp_stalk = IngredientDef {
        form_id: FormId(0x0006_251F),
        edid: "WispStalkCaps".into(),
        name: "Wisp Stalk Caps".into(),
        value: 1,
        weight: 0.1,
        flags: 0,
        effects: vec![eff_dghe],
    };
    let loadout = ApparatusLoadout {
        mortar_and_pestle: Some(10.0),
        calcinator: None,
        retort: None,
        alembic: None,
    };
    let brewed = preview_craft_alchemy(&ch, &[&nightshade, &wisp_stalk], &loadout, &magic)
        .expect("Nightshade + Wisp Stalk Caps must brew a Poison of Damage Health");
    assert_eq!(brewed.kind, CraftedKind::Poison);
    assert_eq!(brewed.effects.len(), 1);
    assert_eq!(brewed.effects[0].magnitude, 1.0, "expected 1 pt/s at Alchemy 5 + Novice Mortar");
    assert_eq!(
        brewed.effects[0].duration, 5.0,
        "expected exact 5s duration matching 2006 Oblivion (not 3s!)"
    );

    let mut ae = OblivionMagicActorEffects::default();
    let rat = FormId(0x0009_0001);
    let immediate_hp = brewed.effects[0].magnitude;
    ae.queue_dot(ActiveTargetDot {
        target: rat,
        caster: None,
        weapon: Some(FormId(0xFD40_0001)),
        hit_pos: [0.0, 0.0, 0.0],
        hp_per_sec: brewed.effects[0].magnitude,
        remaining_secs: (brewed.effects[0].duration - 1.0).max(0.0),
        is_poison: true,
    });
    let mut dot_total = 0.0f32;
    for _ in 0..20 {
        for tick in ae.drain_dot_ticks(0.25) {
            assert_eq!(tick.target, rat);
            assert!(tick.is_poison && tick.caster.is_none());
            dot_total += tick.damage;
        }
    }
    assert!(ae.active_dots.is_empty(), "DoT must expire cleanly after 4s remaining");
    assert!(
        ((immediate_hp + dot_total) - 5.0).abs() < 1e-4,
        "total brewed poison damage must be 5.0 HP, got {}",
        immediate_hp + dot_total
    );
}

// ---------------------------------------------------------------------------
// 7. B56 — Disease `SPEL` Passive Attribute Penalties & Cure Disease (`Ataxia`)
// ---------------------------------------------------------------------------

#[test]
fn t259_b56_disease_ataxia_drains_strength_agility_and_cure_disease_restores() {
    let data = empty_oblivion_game_data();
    let forms = FormStore::default();
    let refs = RefTable::default();
    let world = SimWorld::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    let mut ch = OblivionCharacterState::default();
    ch.set_attribute(OblivionAttribute::Strength, 50);
    ch.set_attribute(OblivionAttribute::Agility, 40);
    game.player.oblivion = Some(ch);

    let mut magic_data = OblivionMagicData::default();
    let drat_id = FormId(0x0002_0010);
    let cudi_id = FormId(0x0002_0011);
    magic_data.magic_effects_by_sig.insert(*b"DRAT", drat_id);
    magic_data.magic_effects.insert(
        drat_id,
        OblivionMagicEffectDef {
            form_id: drat_id,
            edid: "DRAT".into(),
            sig: *b"DRAT",
            name: "Drain Attribute".into(),
            description: String::new(),
            model_path: String::new(),
            icon_path: String::new(),
            flags: 0x0001 | 0x0004,
            base_cost: 0.7,
            associated_item: FormId(0),
            school: MagicSchool::Destruction,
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
        },
    );
    magic_data.magic_effects_by_sig.insert(*b"CUDI", cudi_id);
    magic_data.magic_effects.insert(
        cudi_id,
        OblivionMagicEffectDef {
            form_id: cudi_id,
            edid: "CUDI".into(),
            sig: *b"CUDI",
            name: "Cure Disease".into(),
            description: String::new(),
            model_path: String::new(),
            icon_path: String::new(),
            flags: 0,
            base_cost: 1400.0,
            associated_item: FormId(0),
            school: MagicSchool::Restoration,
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
        },
    );

    let ataxia_id = FormId(0x0009_840B);
    magic_data.spells.insert(
        ataxia_id,
        SpellDef {
            form_id: ataxia_id,
            edid: "DisAtaxia".into(),
            name: "Ataxia".into(),
            spell_type: SpellType::Disease,
            cost: 0,
            mastery: MasteryTier::Novice,
            flags: 0,
            effects: vec![
                EffectItemDef {
                    effect_sig: *b"DRAT",
                    magnitude: 5,
                    area: 0,
                    duration: 0,
                    delivery: CastDelivery::OnSelf,
                    actor_value: 0,
                },
                EffectItemDef {
                    effect_sig: *b"DRAT",
                    magnitude: 5,
                    area: 0,
                    duration: 0,
                    delivery: CastDelivery::OnSelf,
                    actor_value: 3,
                },
            ],
        },
    );
    let cure_pot = PotionDef {
        form_id: FormId(0x0009_0010),
        edid: "PotionCureDisease".into(),
        name: "Potion of Cure Disease".into(),
        model_path: String::new(),
        icon_path: String::new(),
        weight: 0.5,
        value: 25,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"CUDI",
            magnitude: 0,
            area: 0,
            duration: 0,
            delivery: CastDelivery::OnSelf,
            actor_value: -1,
        }],
    };
    let mut runtime = OblivionMagicRuntime {
        data: Some(std::sync::Arc::new(magic_data.clone())),
        ..Default::default()
    };

    game.extra.entry(FormId::PLAYER_REF).or_default().spells.push(ataxia_id);
    sync_player_passive_diseases(&mut runtime, &mut game);

    let obl = game.player.oblivion.as_ref().unwrap();
    assert_eq!(obl.attribute(OblivionAttribute::Strength), 45, "Ataxia must drain Strength 50 -> 45");
    assert_eq!(obl.attribute(OblivionAttribute::Agility), 35, "Ataxia must drain Agility 40 -> 35");

    // Idempotent across repeated sync frames.
    sync_player_passive_diseases(&mut runtime, &mut game);
    let obl = game.player.oblivion.as_ref().unwrap();
    assert_eq!(obl.attribute(OblivionAttribute::Strength), 45);
    assert_eq!(obl.attribute(OblivionAttribute::Agility), 35);

    // Cure Disease strips Ataxia and restores Strength 50 / Agility 40.
    let _ = apply_oblivion_potion_effects_to_game(&mut runtime, &mut game, &magic_data, &cure_pot);
    let obl = game.player.oblivion.as_ref().unwrap();
    assert_eq!(obl.attribute(OblivionAttribute::Strength), 50, "Cure Disease must restore Strength -> 50");
    assert_eq!(obl.attribute(OblivionAttribute::Agility), 40, "Cure Disease must restore Agility -> 40");
    assert!(
        !game.extra.get(&FormId::PLAYER_REF).is_some_and(|e| e.spells.contains(&ataxia_id)),
        "Cure Disease must remove Ataxia from Game::extra[PLAYER_REF].spells"
    );
}

// ---------------------------------------------------------------------------
// 8. B57 (Torch Left-Hand Equip + Shield Clash) & B58 (Horse Saddle Origin)
// ---------------------------------------------------------------------------

#[test]
fn t259_b57_b58_torch_light_equips_in_left_hand_and_horse_rider_origin_zero_offset() {
    let mut forms = FormStore::default();
    let torch_id = FormId(TORCH02_FORM_ID);
    let shield_id = FormId(0x0003_52C1);
    forms.bases.insert(
        torch_id,
        BaseForm {
            id: torch_id,
            sig: *b"LIGH",
            edid: Some("Torch02".into()),
            name: Some("Torch".into()),
            script: None,
            prompt: None,
            voice_filter: false,
            data: BaseData::Item(empty_item(ItemKind::Light, None)),
        },
    );
    forms.bases.insert(
        shield_id,
        BaseForm {
            id: shield_id,
            sig: *b"ARMO",
            edid: Some("IronShield".into()),
            name: Some("Iron Shield".into()),
            script: None,
            prompt: None,
            voice_filter: false,
            data: BaseData::Item(empty_item(ItemKind::Armor, Some(1 << 13))),
        },
    );
    forms.bases.insert(
        FormId::PLAYER_BASE,
        BaseForm {
            id: FormId::PLAYER_BASE,
            sig: *b"NPC_",
            edid: Some("Player".into()),
            name: Some("Player".into()),
            script: None,
            prompt: None,
            voice_filter: false,
            data: BaseData::Actor(fnv_sim::forms::ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        },
    );
    let mut refs = RefTable::default();
    refs.refs.insert(
        FormId::PLAYER_REF,
        fnv_sim::refs::PlacedRef {
            sig: *b"ACHR",
            ..crate::test_fixtures::placed(FormId::PLAYER_REF.0, FormId::PLAYER_BASE.0, 0x0000_003C)
        },
    );
    let mut world = SimWorld::new(&forms, &refs, Default::default());
    world.add_item(FormId::PLAYER_REF, shield_id, 1).unwrap();
    world.add_item(FormId::PLAYER_REF, torch_id, 1).unwrap();

    world.equip(FormId::PLAYER_REF, shield_id).expect("shield equips");
    assert!(world.peek(FormId::PLAYER_REF).unwrap().inventory.as_ref().unwrap().is_equipped(shield_id));

    let eq = world.equip(FormId::PLAYER_REF, torch_id).expect("B57: Torch LIGH must equip cleanly");
    assert!(!eq.consumed);
    assert!(eq.unequipped.contains(&shield_id), "equipping Torch must unequip left-hand Shield");
    let inv = world.peek(FormId::PLAYER_REF).unwrap().inventory.as_ref().unwrap();
    assert!(inv.is_equipped(torch_id), "GetEquipped(Torch02) must be true");
    assert!(!inv.is_equipped(shield_id));

    let eq2 = world.equip(FormId::PLAYER_REF, shield_id).expect("re-equipping shield succeeds");
    assert!(eq2.unequipped.contains(&torch_id));

    // B58: Mounted horse rider origin stays aligned to horse origin (XYZ offset 0), never +97.47u!
    let horse_origin = [1234.5, -6789.0, 420.25];
    let rider_pos = horse_rider_mount_position(horse_origin);
    assert_eq!(rider_pos, horse_origin, "B58: mounted player feet must align to horse origin (0 Z offset)");
    assert_eq!(HORSE_ATTACH_BONE, "Bip02 Spine1");
    const { assert!(HORSE_RIDER_SEATED_EYE_HEIGHT > 130.0 && HORSE_RIDER_SEATED_EYE_HEIGHT < 165.0); }
}
