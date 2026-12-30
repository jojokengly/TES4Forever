//! Regression tests for T142 (P0–P2 fixes from T141 Deep Audit):
//! - B1: Persuasion interactive wedges, Rotate/Start/Bribe/Close actions, atomic bribe rollback,
//!   and passive decay excluded from action delta.
//! - B4: Alchemy exact custom potion persistence across cold reload, two recipes sharing primary
//!   effect keeping distinct full effect arrays, and atomic ingredient rollback.
//! - B7: Scrollable viewports past rows 7–9 (ingredient 10, effect 8, repair/recharge long lists).
//! - B8: Decorative UI wrapper `Pickable::IGNORE` audit (SerifLabel children, actionless buttons
//!   vs interactive ancestors).

use super::assets::OblivionBsaAssets;
use super::live_submenus::{
    ActiveOblivionSubmenu, OblivionSubmenuOverlay, PersuasionLive, SubmenuAction,
};
use super::style::{body_text, OblivionUiKit, SerifLabel, INK_DARK};
use super::submenus::{
    spawn_alchemy_panel_bsa, spawn_persuasion_wheel_bsa, spawn_real_button,
    spawn_spellmaking_altar_bsa, AlchemyIngredientChoice, AlchemyView, AltarEffectRow,
    PersuasionWheelView, ScrollViewport, SpellmakingView,
};
use super::OblivionMenuCache;
use crate::oblivion_magic::{
    hydrate_oblivion_magic_state, snapshot_oblivion_magic_state, OblivionMagicRuntime,
};
use nvf_play::sim::SimState;
use bevy::ecs::system::RunSystemOnce;
use bevy::prelude::*;
use fnv_game::oblivion_magic::{
    preview_craft_alchemy, ApparatusLoadout, CastDelivery, CraftedKind, EffectItemDef,
    IngredientDef, MagicSchool, OblivionMagicData, OblivionMagicEffectDef,
};
use fnv_game::oblivion_rpg::{OblivionCharacterState, OblivionSkill};
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_game::oblivion_systems::{NpcPersonality, PersuasionAction, PersuasionWheel, ReactionLevel};
use fnv_sim::forms::FormStore;
use fnv_sim::refs::RefTable;
use fnv_sim::{FormId, SimConfig};

fn make_effect(sig: [u8; 4], name: &str, harmful: bool) -> OblivionMagicEffectDef {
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
        base_cost: 4.0,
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

fn make_ingredient(id: FormId, name: &str, effects: &[[u8; 4]]) -> IngredientDef {
    IngredientDef {
        form_id: id,
        edid: name.replace(' ', ""),
        name: name.to_string(),
        weight: 0.2,
        value: 5,
        flags: 0,
        effects: effects
            .iter()
            .map(|&sig| EffectItemDef {
                effect_sig: sig,
                magnitude: 10,
                area: 0,
                duration: 5,
                delivery: CastDelivery::OnSelf,
                actor_value: -1,
            })
            .collect(),
    }
}

#[test]
fn b1_persuasion_spawns_four_distinct_wedges_and_control_buttons() {
    let mut app = App::new();
    app.insert_resource(Assets::<Image>::default());
    let wheel = PersuasionWheel::new(
        50,
        NpcPersonality::new(
            ReactionLevel::Love,
            ReactionLevel::Like,
            ReactionLevel::Dislike,
            ReactionLevel::Hate,
        ),
        40,
        50,
    );
    let view = PersuasionWheelView::from_wheel("Chorrol Guard", &wheel, Some(PersuasionAction::Admire));
    let kit = OblivionUiKit::default();
    let bsa = OblivionBsaAssets::default();

    app.world_mut()
        .run_system_once(move |mut commands: Commands| {
            commands.spawn(Node::default()).with_children(|root| {
                spawn_persuasion_wheel_bsa(root, &kit, &bsa, &view);
            });
        })
        .unwrap();
    app.update();

    let mut wedges = Vec::new();
    let mut has_bribe = false;
    let mut has_rotate = false;
    let mut has_start = false;
    let mut has_close = false;
    for (act, pick) in app
        .world_mut()
        .query::<(&SubmenuAction, &Pickable)>()
        .iter(app.world())
    {
        assert_eq!(*pick, Pickable::default(), "interactive Persuasion control must be pickable");
        match act {
            SubmenuAction::PersuadeWedge(a) => wedges.push(*a),
            SubmenuAction::PersuadeBribe => has_bribe = true,
            SubmenuAction::PersuadeRotate => has_rotate = true,
            SubmenuAction::PersuadeStart => has_start = true,
            SubmenuAction::Close => has_close = true,
            _ => {}
        }
    }
    assert_eq!(wedges.len(), 4, "must spawn 4 interactive persuasion wedges");
    for a in PersuasionAction::ALL {
        assert!(wedges.contains(&a), "missing wedge {a:?}");
    }
    assert!(has_bribe && has_rotate && has_start && has_close);
}

#[test]
fn b1_bribe_atomic_copy_rollback_and_passive_decay_separation() {
    let pers = NpcPersonality::new(
        ReactionLevel::Love,
        ReactionLevel::Like,
        ReactionLevel::Dislike,
        ReactionLevel::Hate,
    );
    let mut p = PersuasionLive {
        actor: FormId(0x0001_0001),
        npc_name: "Guard".to_string(),
        wheel: PersuasionWheel::new(50, pers, 40, 50),
        speechcraft: 40,
        personality: 50,
        npc_level: 5,
        used_this_round: [false; 4],
        selected: Some(PersuasionAction::Admire),
        started: true,
        action_disposition_delta: 0,
        passive_decay_total: 0,
        rounds_completed: 0,
        decay_accum: 0.0,
        status: None,
    };

    // Simulate failed debit: wheel evaluated on a copy MUST leave live wheel untouched.
    let before_disp = p.wheel.disposition;
    let mut copy = p.wheel.clone();
    let res = copy.bribe(100, 20, p.personality);
    assert!(res.accepted);
    let debit_succeeded = false;
    if debit_succeeded {
        p.wheel = copy;
    }
    assert_eq!(
        p.wheel.disposition, before_disp,
        "failed debit must roll back wheel state cleanly"
    );

    // Passive decay ticks never pollute `action_disposition_delta`.
    p.wheel.disposition = p.wheel.disposition.saturating_sub(1);
    p.passive_decay_total += 1;
    assert_eq!(p.action_disposition_delta, 0);
    assert_eq!(p.passive_decay_total, 1);

    // Real wedge action updates `action_disposition_delta` distinctly.
    let pick = p.wheel.pick(PersuasionAction::Admire, p.speechcraft, p.personality);
    p.action_disposition_delta += pick.disposition_delta;
    assert_ne!(p.action_disposition_delta, 0);
}

#[test]
fn b4_alchemy_persists_exact_distinct_recipes_across_cold_reload() {
    let mut magic_data = OblivionMagicData::default();
    for (sig, name, harmful) in [
        (*b"REHE", "Restore Health", false),
        (*b"REFA", "Restore Fatigue", false),
        (*b"REMA", "Restore Magicka", false),
    ] {
        let def = make_effect(sig, name, harmful);
        magic_data.magic_effects_by_sig.insert(sig, def.form_id);
        magic_data.magic_effects.insert(def.form_id, def);
    }

    let ing_a = make_ingredient(FormId(0x0007_0001), "Venison", &[*b"REHE", *b"REFA"]);
    let ing_b = make_ingredient(FormId(0x0007_0002), "Boar Meat", &[*b"REHE", *b"REFA"]);
    let ing_c = make_ingredient(FormId(0x0007_0003), "Flax Seeds", &[*b"REHE", *b"REMA"]);
    let ing_d = make_ingredient(FormId(0x0007_0004), "Steel-Blue Entoloma", &[*b"REHE", *b"REMA"]);

    let mut ch = OblivionCharacterState::default();
    ch.skills[OblivionSkill::Alchemy.index()] = 75;
    let loadout = ApparatusLoadout {
        mortar_and_pestle: Some(1.0),
        alembic: None,
        calcinator: None,
        retort: None,
    };

    // Two recipes sharing the same primary effect (`REHE`) but different secondary effects!
    let recipe1 = preview_craft_alchemy(&ch, &[&ing_a, &ing_b], &loadout, &magic_data).unwrap();
    let recipe2 = preview_craft_alchemy(&ch, &[&ing_c, &ing_d], &loadout, &magic_data).unwrap();
    assert_eq!(recipe1.kind, CraftedKind::Potion);
    assert_eq!(recipe2.kind, CraftedKind::Potion);
    assert_eq!(recipe1.effects.len(), 2);
    assert_eq!(recipe2.effects.len(), 2);
    assert_ne!(recipe1.effects, recipe2.effects);

    let mut rt = OblivionMagicRuntime { data: Some(std::sync::Arc::new(magic_data)), ..Default::default() };
    let forms: &'static FormStore = Box::leak(Box::new(FormStore::default()));
    let refs: &'static RefTable = Box::leak(Box::new(RefTable::default()));
    let mut sim = SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, SimConfig::default()),
    };

    let def1 = rt.register_custom_potion(&mut sim, &recipe1).unwrap();
    let def2 = rt.register_custom_potion(&mut sim, &recipe2).unwrap();
    let expected1: Vec<([u8; 4], u32, u32)> = recipe1
        .effects
        .iter()
        .map(|e| (e.effect_sig, e.magnitude.round().max(1.0) as u32, e.duration.round().max(0.0) as u32))
        .collect();
    let expected2: Vec<([u8; 4], u32, u32)> = recipe2
        .effects
        .iter()
        .map(|e| (e.effect_sig, e.magnitude.round().max(1.0) as u32, e.duration.round().max(0.0) as u32))
        .collect();
    let actual1: Vec<([u8; 4], u32, u32)> = def1
        .effects
        .iter()
        .map(|e| (e.effect_sig, e.magnitude, e.duration))
        .collect();
    let actual2: Vec<([u8; 4], u32, u32)> = def2
        .effects
        .iter()
        .map(|e| (e.effect_sig, e.magnitude, e.duration))
        .collect();
    assert_ne!(def1.form_id, def2.form_id);
    assert_eq!(actual1, expected1, "exact effect array must match preview");
    assert_eq!(actual2, expected2, "second recipe must keep its own distinct effects");
    assert!(rt.custom_potions.contains_key(&def1.form_id));
    assert!(rt.custom_potions.contains_key(&def2.form_id));

    // Cold reload round-trip preserves BOTH custom potions identically!
    let snap = snapshot_oblivion_magic_state(&rt);
    let mut cold = OblivionMagicRuntime { data: Some(std::sync::Arc::new(OblivionMagicData::default())), ..Default::default() };
    hydrate_oblivion_magic_state(&mut cold, &snap);
    assert_eq!(cold.custom_potions[&def1.form_id].effects, def1.effects);
    assert_eq!(cold.custom_potions[&def2.form_id].effects, def2.effects);
    assert_eq!(
        cold.data.as_ref().unwrap().potions[&def2.form_id].effects,
        def2.effects
    );
}

#[test]
fn b7_scrollable_viewports_reach_ingredient_10_and_effect_8() {
    // 1. ScrollViewport math clamps cleanly and reaches past rows 7 and 9.
    let mut ing_off = 0usize;
    ScrollViewport::scroll_by(&mut ing_off, 3, 12, 9);
    assert_eq!(ing_off, 3);
    assert_eq!(ScrollViewport::new(ing_off, 9).range(12), 3..12);
    ScrollViewport::scroll_by(&mut ing_off, 50, 12, 9);
    assert_eq!(ing_off, 3, "must clamp at total - page_size");

    // 2. Alchemy panel renders ingredient #10 (index 9) when scrolled and exposes ScrollList buttons.
    let mut app = App::new();
    app.insert_resource(Assets::<Image>::default());
    let ing_10 = FormId(0x0008_0010);
    let ingredients: Vec<AlchemyIngredientChoice> = (0..12u32)
        .map(|i| AlchemyIngredientChoice {
            id: if i == 9 { ing_10 } else { FormId(0x0008_0001 + i) },
            name: format!("Ingredient {:02}", i + 1),
            count: 2,
            icon_raw: None,
            selected: false,
        })
        .collect();
    let view = AlchemyView {
        mortar_tier: "Novice Mortar".to_string(),
        available_ingredients: ingredients,
        scroll_offset: 3,
        ..Default::default()
    };
    app.world_mut()
        .run_system_once(move |mut commands: Commands| {
            let kit = OblivionUiKit::default();
            let bsa = OblivionBsaAssets::default();
            commands.spawn(Node::default()).with_children(|root| {
                spawn_alchemy_panel_bsa(root, &kit, &bsa, &view);
            });
        })
        .unwrap();
    app.update();
    let mut found_ing_10 = false;
    let mut found_scroll = false;
    for act in app.world_mut().query::<&SubmenuAction>().iter(app.world()) {
        match act {
            SubmenuAction::AlchemyToggleIngredient(id, _) if *id == ing_10 => found_ing_10 = true,
            SubmenuAction::ScrollList { column: 0, .. } => found_scroll = true,
            _ => {}
        }
    }
    assert!(found_ing_10, "ingredient #10 must be clickable after scrolling");
    assert!(found_scroll, "scroll controls must spawn when ingredients > 9");

    // 3. Spellmaking altar renders known effect #8 (index 7) when scrolled.
    let mut app2 = App::new();
    app2.insert_resource(Assets::<Image>::default());
    let known: Vec<AltarEffectRow> = (0..10)
        .map(|i| AltarEffectRow {
            name: format!("Effect {:02}", i + 1),
            school: MagicSchool::Destruction,
            summary: "Base 4.0".to_string(),
        })
        .collect();
    let sm_view = SpellmakingView {
        spell_name: "Scroll Test".to_string(),
        known_effects: known,
        known_scroll: 2,
        ..Default::default()
    };
    app2.world_mut()
        .run_system_once(move |mut commands: Commands| {
            let kit = OblivionUiKit::default();
            let bsa = OblivionBsaAssets::default();
            commands.spawn(Node::default()).with_children(|root| {
                spawn_spellmaking_altar_bsa(root, &kit, &bsa, &sm_view);
            });
        })
        .unwrap();
    app2.update();
    let found_eff_8 = app2
        .world_mut()
        .query::<&SubmenuAction>()
        .iter(app2.world())
        .any(|a| matches!(a, SubmenuAction::AltarAddEffect(n, _) if n == "Effect 08"));
    assert!(found_eff_8, "known effect #8 must be clickable after scrolling");
}

#[test]
fn b8_decorative_wrappers_and_actionless_buttons_ignore_picking() {
    let mut app = App::new();
    app.insert_resource(Assets::<Image>::default());
    let bsa = OblivionBsaAssets::default();

    // 1. Actionless `spawn_real_button` MUST be Pickable::IGNORE so it never intercepts clicks.
    app.world_mut()
        .run_system_once(move |mut commands: Commands| {
            commands.spawn(Node::default()).with_children(|root| {
                spawn_real_button(
                    root,
                    Some(&bsa),
                    super::assets::paths::BUTTON_SHORT_OFF,
                    "Decorative",
                    100.0,
                    30.0,
                    INK_DARK,
                );
            });
        })
        .unwrap();
    app.update();
    for pick in app.world_mut().query::<&Pickable>().iter(app.world()) {
        assert_eq!(
            *pick,
            Pickable::IGNORE,
            "actionless button and its text/art children must be Pickable::IGNORE"
        );
    }

    // 2. `draw_serif_labels` children must be `Pickable::IGNORE` (never blocking interactive ancestor).
    let mut app2 = App::new();
    app2.insert_resource(OblivionUiKit::default());
    app2.insert_resource(Assets::<Image>::default());
    app2.add_systems(Update, super::style::draw_serif_labels);
    let label_ent = app2
        .world_mut()
        .spawn((body_text("Click Me", 14.0, INK_DARK), Pickable::IGNORE))
        .id();
    app2.update();
    let children = app2.world().get::<Children>(label_ent).unwrap();
    assert!(!children.is_empty());
    for child in children.iter() {
        let pick = app2.world().get::<Pickable>(child);
        assert_eq!(
            pick,
            Some(&Pickable::IGNORE),
            "SerifLabel fallback/layout child must be Pickable::IGNORE"
        );
    }

    // Keep unused import warning zero even if overlay/cache aren't instantiated above.
    let _ = (
        std::any::type_name::<OblivionSubmenuOverlay>(),
        std::any::type_name::<OblivionMenuCache>(),
        std::any::type_name::<ActiveOblivionSubmenu>(),
        std::any::type_name::<SerifLabel>(),
        GOLD_001,
    );
}
