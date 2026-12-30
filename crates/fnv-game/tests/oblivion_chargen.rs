//! Unit tests for Oblivion (TES4) Wave 9.1 chargen hooks, crafting/service
//! wrappers, Dark Fissure Black Soul Gem altar, and console command parity.

use std::collections::BTreeSet;
use std::path::Path;

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::functions::console::ConsoleRequest;
use fnv_game::game::{Game, GameConfig};
use fnv_game::oblivion_chargen::{
    apply_birthsign_menu,
    apply_class_menu, apply_race_menu, execute_oblivion_console_command,
    perform_alchemy, perform_barter, perform_enchanting,
    perform_recharge_gem, perform_recharge_varla, perform_repair_hammer, perform_service_recharge,
    perform_service_repair, perform_spellmaking, perform_training, pop_pending_oblivion_menu,
    AlchemyServiceError, BarterServiceOutcome, ChargenError, ClassSelection,
    EnchantingServiceError, OblivionMenuKind, RaceSelection,
    RechargeServiceOutcome, RepairOutcome,
    SpellmakingServiceError, ACTI_ENCHANTING_ALTAR, ACTI_SPELLMAKING_ALTAR, APPA_ALEMBIC_TIERS,
    APPA_CALCINATOR_TIERS, APPA_MORTAR_APPRENTICE, APPA_MORTAR_CG, APPA_MORTAR_EXPERT,
    APPA_MORTAR_JOURNEYMAN, APPA_MORTAR_MASTER, APPA_MORTAR_NOVICE, APPA_MORTAR_TIERS,
    APPA_RETORT_TIERS,
    MISC_LOCKPICK,
    MISC_REPAIR_HAMMER, MISC_SKELETON_KEY, MISC_VARLA_STONE, MISC_WELKYND_STONE,
    QUEST_CHARACTERGEN, QUEST_MQ01,
    SLGM_AZURAS_STAR, SLGM_BLACK_EMPTY,
    SLGM_BLACK_FILLED, SLGM_EMPTY_GRAND, SLGM_FILLED_GRAND,
};
use fnv_game::oblivion_magic::{
    ApparatusLoadout, CastDelivery, CraftedKind, EffectItemDef, EnchantSource, EnchantTarget,
    EnchantingError, IngredientDef, InventorySoulGem, MagicSchool, OblivionMagicData,
    OblivionMagicEffectDef, SoulLevel, SpellmakingError, MGEF_FLAG_ENCHANTING,
    MGEF_FLAG_SPELLMAKING,
};
use fnv_game::oblivion_rpg::{
    OblivionAttribute, OblivionCharacterState, OblivionSkill, OblivionSpecialization,
    MAJOR_SKILL_UPS_PER_LEVEL,
};
use fnv_game::oblivion_scripts::GOLD_001;
use fnv_game::oblivion_systems::{TrainingOutcome, MAX_TRAINING_PER_LEVEL};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

const TEST_CELL: FormId = FormId(0x0000_1000);
const MERCHANT_NPC: FormId = FormId(0x0000_5001);
const MERCHANT_REF: FormId = FormId(0x0000_5002);
const TEST_DOOR_BASE: FormId = FormId(0x0000_6000);
const TEST_DOOR_REF: FormId = FormId(0x0000_6001);
const TEST_ITEM: FormId = FormId(0x0000_7001);
const TEST_RACE: FormId = FormId(0x0000_0D19);
const TEST_CLASS: FormId = FormId(0x0002_378A);
const TEST_BIRTHSIGN: FormId = FormId(0x0002_2A63);
const TEST_SPELL: FormId = FormId(0x0000_8001);

fn push_record(
    out: &mut Vec<u8>,
    sig: &[u8; 4],
    form_id: u32,
    tes4: bool,
    subs: &[(&[u8; 4], &[u8])],
) {
    let mut payload = Vec::new();
    for (ss, sd) in subs {
        payload.extend_from_slice(*ss);
        payload.extend_from_slice(&(sd.len() as u16).to_le_bytes());
        payload.extend_from_slice(sd);
    }
    out.extend_from_slice(sig);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // flags
    out.extend_from_slice(&form_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // vc_info
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&payload);
}

fn push_grup(out: &mut Vec<u8>, label: &[u8; 4], gtype: u32, tes4: bool, body: &[u8]) {
    let hdr_len = if tes4 { 20 } else { 24 };
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // stamp
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes()); // unknown
    }
    out.extend_from_slice(body);
}

fn synthetic_plugin_bytes(tes4: bool) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&10i32.to_le_bytes());
    hedr.extend_from_slice(&0x800u32.to_le_bytes());

    let mut payload = Vec::new();
    payload.extend_from_slice(b"HEDR");
    payload.extend_from_slice(&(hedr.len() as u16).to_le_bytes());
    payload.extend_from_slice(&hedr);

    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&payload);

    // MISC records: Gold001, RepairHammer, VarlaStone, TestItem, plus
    // synthetic stand-ins for SLGM_EMPTY_GRAND / SLGM_BLACK_EMPTY (since
    // fnv-sim BASE_SIGS does not include SLGM yet).
    let mut misc_body = Vec::new();
    let mut gold_data = [0u8; 8];
    gold_data[0..4].copy_from_slice(&1i32.to_le_bytes());
    push_record(
        &mut misc_body,
        b"MISC",
        GOLD_001.0,
        tes4,
        &[(b"EDID", b"Gold001\0"), (b"DATA", &gold_data)],
    );
    push_record(
        &mut misc_body,
        b"MISC",
        MISC_REPAIR_HAMMER.0,
        tes4,
        &[(b"EDID", b"RepairHammer\0"), (b"DATA", &gold_data)],
    );
    push_record(
        &mut misc_body,
        b"MISC",
        MISC_VARLA_STONE.0,
        tes4,
        &[(b"EDID", b"VarlaStone\0"), (b"DATA", &gold_data)],
    );
    let mut item_data = [0u8; 8];
    item_data[0..4].copy_from_slice(&100i32.to_le_bytes());
    push_record(
        &mut misc_body,
        b"MISC",
        TEST_ITEM.0,
        tes4,
        &[(b"EDID", b"TestItem\0"), (b"DATA", &item_data)],
    );
    push_record(
        &mut misc_body,
        b"MISC",
        SLGM_EMPTY_GRAND.0,
        tes4,
        &[(b"EDID", b"SoulGemEmpty5Grand\0"), (b"DATA", &gold_data)],
    );
    push_record(
        &mut misc_body,
        b"MISC",
        SLGM_BLACK_EMPTY.0,
        tes4,
        &[(b"EDID", b"BlackSoulGem\0"), (b"DATA", &gold_data)],
    );
    push_grup(&mut out, b"MISC", 0, tes4, &misc_body);

    // DOOR base record for unlock command tests
    let mut door_body = Vec::new();
    push_record(
        &mut door_body,
        b"DOOR",
        TEST_DOOR_BASE.0,
        tes4,
        &[(b"EDID", b"TestDoor\0")],
    );
    push_grup(&mut out, b"DOOR", 0, tes4, &door_body);

    // NPC_ records for Player and Merchant
    let mut npc_body = Vec::new();
    push_record(&mut npc_body, b"NPC_", 0x0000_0007, tes4, &[(b"EDID", b"Player\0")]);
    push_record(
        &mut npc_body,
        b"NPC_",
        MERCHANT_NPC.0,
        tes4,
        &[(b"EDID", b"TestMerchant\0")],
    );
    push_grup(&mut out, b"NPC_", 0, tes4, &npc_body);

    if tes4 {
        let mut quests = Vec::new();
        push_record(&mut quests, b"QUST", 0x78a1, true, &[
            (b"EDID", b"GlassRoute\0"),
            (b"DATA", &[1, 27]),
            (b"INDX", &19i16.to_le_bytes()),
            (b"QSDT", &[0]),
        ]);
        push_grup(&mut out, b"QUST", 0, true, &quests);
    }

    // CELL containing PLAYER_REF, Merchant ref, and Door ref
    let mut cell_body = Vec::new();
    push_record(
        &mut cell_body,
        b"CELL",
        TEST_CELL.0,
        tes4,
        &[(b"EDID", b"TestCell\0"), (b"DATA", &[1u8])],
    );
    let mut refs_body = Vec::new();
    push_record(
        &mut refs_body,
        b"ACHR",
        FormId::PLAYER_REF.0,
        tes4,
        &[(b"NAME", &0x0000_0007u32.to_le_bytes()), (b"DATA", &[0u8; 24])],
    );
    push_record(
        &mut refs_body,
        b"ACHR",
        MERCHANT_REF.0,
        tes4,
        &[(b"NAME", &MERCHANT_NPC.0.to_le_bytes()), (b"DATA", &[0u8; 24])],
    );
    push_record(
        &mut refs_body,
        b"REFR",
        TEST_DOOR_REF.0,
        tes4,
        &[(b"NAME", &TEST_DOOR_BASE.0.to_le_bytes()), (b"DATA", &[0u8; 24])],
    );
    let mut persist_grup = Vec::new();
    push_grup(&mut persist_grup, &TEST_CELL.0.to_le_bytes(), 8, tes4, &refs_body);
    push_grup(&mut cell_body, &TEST_CELL.0.to_le_bytes(), 6, tes4, &persist_grup);
    push_grup(&mut out, b"CELL", 0, tes4, &cell_body);

    out
}

fn synthetic_game_data(tes4: bool) -> (GameData, FormStore, RefTable) {
    let name = if tes4 { "Oblivion.esm" } else { "FalloutNV.esm" };
    let plugin = Plugin::parse(&synthetic_plugin_bytes(tes4), name.into()).expect("parse plugin");
    let plugins = [plugin];
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        if tes4 {
            fnv_esm::HeaderFormat::Tes4
        } else {
            fnv_esm::HeaderFormat::Fallout
        },
    );
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin fn table");
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("functions json");
    let mut data = GameData::build(&lo, &schema, table, &functions, &refs);

    // Populate synthetic spell signatures/types for psb filtering tests.
    data.sigs.insert(FormId(0x0000_8001), *b"SPEL");
    data.spell_types.insert(FormId(0x0000_8001), 0); // Spell (included)
    data.sigs.insert(FormId(0x0000_8002), *b"SPEL");
    data.spell_types.insert(FormId(0x0000_8002), 1); // Disease (excluded)
    data.sigs.insert(FormId(0x0000_8003), *b"SPEL");
    data.spell_types.insert(FormId(0x0000_8003), 4); // Ability (excluded)
    data.sigs.insert(FormId(0x0000_8004), *b"SPEL");
    data.spell_types.insert(FormId(0x0000_8004), 2); // Power (included)
    data.sigs.insert(FormId(0x0000_8005), *b"SPEL");
    data.spell_types.insert(FormId(0x0000_8005), 5); // Poison (excluded)

    (data, forms, refs)
}

fn make_game<'a>(data: &'a GameData, world: World<'a>) -> Game<'a> {
    let mut g = Game::new(data, world, GameConfig::default());
    if data.is_oblivion() {
        g.player.oblivion = Some(OblivionCharacterState::default());
    }
    g
}

fn sample_magic_data() -> OblivionMagicData {
    let mut data = OblivionMagicData::default();
    let fidg = OblivionMagicEffectDef {
        form_id: FormId(0x0000_9001),
        edid: "FIDG".into(),
        sig: *b"FIDG",
        name: "Fire Damage".into(),
        description: "Deals fire damage".into(),
        model_path: String::new(),
        icon_path: String::new(),
        flags: MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING,
        base_cost: 7.5,
        associated_item: FormId(0),
        school: MagicSchool::Destruction,
        resist_value: 61,
        counter_effect_count: 0,
        counter_effects: Vec::new(),
        light_id: FormId(0),
        projectile_speed: 1000.0,
        enchant_effect_id: FormId(0),
        enchant_shader_id: FormId(0),
        casting_sound_id: FormId(0),
        bolt_sound_id: FormId(0),
        hit_sound_id: FormId(0),
        area_sound_id: FormId(0),
        ce_enchant_factor: 1.0,
        ce_barter_factor: 1.0,
    };
    let reht = OblivionMagicEffectDef {
        form_id: FormId(0x0000_9002),
        edid: "REHT".into(),
        sig: *b"REHT",
        name: "Restore Health".into(),
        description: "Restores health".into(),
        model_path: String::new(),
        icon_path: String::new(),
        flags: MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING,
        base_cost: 10.0,
        associated_item: FormId(0),
        school: MagicSchool::Restoration,
        resist_value: 0,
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
    };
    data.magic_effects_by_sig.insert(*b"FIDG", fidg.form_id);
    data.magic_effects.insert(fidg.form_id, fidg);
    data.magic_effects_by_sig.insert(*b"REHT", reht.form_id);
    data.magic_effects.insert(reht.form_id, reht);
    data
}

#[test]
fn empirical_oblivion_constants_match_audit() {
    assert_eq!(QUEST_CHARACTERGEN, FormId(0x0002_466E));
    assert_eq!(QUEST_MQ01, FormId(0x0001_E723));
    assert_eq!(SLGM_EMPTY_GRAND, FormId(0x0001_5B8E));
    assert_eq!(SLGM_FILLED_GRAND, FormId(0x0003_82DF));
    assert_eq!(SLGM_BLACK_EMPTY, FormId(0x0000_0192));
    assert_eq!(SLGM_BLACK_FILLED, FormId(0x0003_82E0));
    assert_eq!(SLGM_AZURAS_STAR, FormId(0x0000_0193));
    assert_eq!(ACTI_SPELLMAKING_ALTAR, FormId(0x0001_DFDB));
    assert_eq!(ACTI_ENCHANTING_ALTAR, FormId(0x0001_DFD8));
    assert_eq!(MISC_REPAIR_HAMMER, FormId(0x0000_000C));
    assert_eq!(MISC_LOCKPICK, FormId(0x0000_000A));
    assert_eq!(MISC_SKELETON_KEY, FormId(0x0000_000B));
    assert_eq!(MISC_WELKYND_STONE, FormId(0x0000_0191));
    assert_eq!(MISC_VARLA_STONE, FormId(0x0000_0194));
    assert_eq!(APPA_MORTAR_NOVICE, FormId(0x0001_05E3));
    assert_eq!(APPA_MORTAR_APPRENTICE, FormId(0x0006_E312));
    assert_eq!(APPA_MORTAR_JOURNEYMAN, FormId(0x0006_EE57));
    assert_eq!(APPA_MORTAR_EXPERT, FormId(0x0006_EE60));
    assert_eq!(APPA_MORTAR_MASTER, FormId(0x0006_EE68));
    assert_eq!(APPA_MORTAR_CG, FormId(0x000C_7968));
    assert_eq!(APPA_MORTAR_TIERS.len(), 5);
    assert_eq!(APPA_ALEMBIC_TIERS.len(), 5);
    assert_eq!(APPA_CALCINATOR_TIERS.len(), 5);
    assert_eq!(APPA_RETORT_TIERS.len(), 5);
}

#[test]
fn fnv_zero_regression_guards_all_entry_points() {
    let (data, forms, refs) = synthetic_game_data(false);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = make_game(&data, world);
    let magic = sample_magic_data();
    let known: BTreeSet<[u8; 4]> = [*b"FIDG"].into_iter().collect();

    assert!(!game.is_oblivion());
    game.oblivion_scripts.menu_requests.push("RaceMenu".into());
    assert_eq!(pop_pending_oblivion_menu(&mut game), None);
    assert_eq!(
        apply_race_menu(
            &mut game,
            RaceSelection {
                race: TEST_RACE,
                base_attributes: [50; 8],
                magicka_bonus: 50.0,
            }
        ),
        Err(ChargenError::NotOblivion)
    );
    assert_eq!(
        apply_class_menu(
            &mut game,
            ClassSelection {
                class: Some(TEST_CLASS),
                specialization: OblivionSpecialization::Combat,
                favored_attributes: [OblivionAttribute::Strength, OblivionAttribute::Endurance],
                major_skills: [
                    OblivionSkill::Blade,
                    OblivionSkill::Block,
                    OblivionSkill::Armorer,
                    OblivionSkill::HeavyArmor,
                    OblivionSkill::Athletics,
                    OblivionSkill::Destruction,
                    OblivionSkill::Restoration,
                ],
            }
        ),
        Err(ChargenError::NotOblivion)
    );
    assert_eq!(
        apply_birthsign_menu(&mut game, TEST_BIRTHSIGN, 100.0),
        Err(ChargenError::NotOblivion)
    );

    let eff = EffectItemDef {
        effect_sig: *b"FIDG",
        magnitude: 5,
        area: 0,
        duration: 1,
        delivery: CastDelivery::OnTouch,
        actor_value: 0,
    };
    assert!(matches!(
        perform_spellmaking(&mut game, true, &known, "Spark".into(), vec![eff], &magic, TEST_SPELL),
        Err(SpellmakingServiceError::NotOblivion)
    ));
    assert!(matches!(
        perform_enchanting(
            &mut game,
            true,
            EnchantTarget::Weapon,
            &EnchantSource::SoulGem(SoulLevel::Grand),
            "Ember".into(),
            vec![eff],
            &magic,
        ),
        Err(EnchantingServiceError::NotOblivion)
    ));
    assert!(matches!(
        perform_alchemy(&mut game, &[], &ApparatusLoadout::default(), &magic),
        Err(AlchemyServiceError::NotOblivion)
    ));
    assert_eq!(
        perform_barter(&mut game, MERCHANT_REF, TEST_ITEM, 100, 1, true, 50, 50, 0.0),
        BarterServiceOutcome::NotOblivion
    );
    assert_eq!(
        perform_training(&mut game, OblivionSkill::Blade, 70),
        TrainingOutcome::NotOblivion
    );

    let mut cond = 50.0;
    assert_eq!(
        perform_repair_hammer(&mut game, &mut cond, false, 0.0),
        RepairOutcome::NotOblivion
    );
    assert_eq!(
        perform_service_repair(&mut game, &mut cond, 100, 50, 50),
        RepairOutcome::NotOblivion
    );

    let mut charge = 100.0;
    let mut gem = InventorySoulGem {
        form_id: SLGM_FILLED_GRAND,
        capacity: SoulLevel::Grand,
        soul: SoulLevel::Grand,
        is_black: false,
        is_reusable: false,
    };
    assert_eq!(
        perform_recharge_gem(&mut game, &mut charge, 500.0, &mut gem),
        RechargeServiceOutcome::NotOblivion
    );
    let mut items = [(100.0, 500.0)];
    assert_eq!(
        perform_recharge_varla(&mut game, &mut items),
        RechargeServiceOutcome::NotOblivion
    );
    assert_eq!(
        perform_service_recharge(&mut game, &mut charge, 500.0, 1.0),
        RechargeServiceOutcome::NotOblivion
    );
    assert_eq!(execute_oblivion_console_command(&mut game, "showracemenu"), None);
    assert_eq!(execute_oblivion_console_command(&mut game, "psb"), None);
    assert!(game.console_requests.is_empty());
}

#[test]
fn menu_router_preserves_unrelated_requests() {
    let (data, forms, refs) = synthetic_game_data(true);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = make_game(&data, world);

    assert_eq!(OblivionMenuKind::from_request_name("racemenu"), Some(OblivionMenuKind::RaceMenu));
    assert_eq!(
        OblivionMenuKind::from_request_name("SpellmakingMenu"),
        Some(OblivionMenuKind::SpellMaking)
    );
    assert_eq!(
        OblivionMenuKind::from_request_name("ENCHANTMENTMENU"),
        Some(OblivionMenuKind::Enchantment)
    );
    assert_eq!(
        OblivionMenuKind::from_request_name("AlchemyMenu"),
        Some(OblivionMenuKind::Alchemy)
    );
    assert_eq!(
        OblivionMenuKind::from_request_name("BarterMenu"),
        Some(OblivionMenuKind::Barter)
    );
    assert_eq!(
        OblivionMenuKind::from_request_name("TrainingMenu"),
        Some(OblivionMenuKind::Training)
    );
    assert_eq!(
        OblivionMenuKind::from_request_name("RepairMenu"),
        Some(OblivionMenuKind::Repair)
    );
    assert_eq!(
        OblivionMenuKind::from_request_name("RechargeMenu"),
        Some(OblivionMenuKind::Recharge)
    );
    assert_eq!(OblivionMenuKind::from_request_name("UnknownMenu"), None);

    // Non-menu entries survive pop_pending_oblivion_menu
    game.oblivion_scripts.menu_requests.push("ToggleMapMarkers:1".into());
    for kind in [OblivionMenuKind::RaceMenu, OblivionMenuKind::BirthsignMenu, OblivionMenuKind::ClassMenu] {
        assert!(fnv_game::oblivion_chargen::enqueue_oblivion_menu(&mut game, kind));
    }
    assert_eq!(pop_pending_oblivion_menu(&mut game), Some(OblivionMenuKind::RaceMenu));
    assert_eq!(pop_pending_oblivion_menu(&mut game), Some(OblivionMenuKind::BirthsignMenu));
    assert_eq!(pop_pending_oblivion_menu(&mut game), Some(OblivionMenuKind::ClassMenu));
    assert_eq!(pop_pending_oblivion_menu(&mut game), None);
    assert_eq!(game.oblivion_scripts.menu_requests, vec!["ToggleMapMarkers:1"]);
}

#[test]
fn chargen_race_class_birthsign_validation_and_pools() {
    let (data, forms, refs) = synthetic_game_data(true);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = make_game(&data, world);

    // Apply race with attributes out of bounds to confirm 1..=100 clamping
    apply_race_menu(
        &mut game,
        RaceSelection {
            race: TEST_RACE,
            base_attributes: [0, 50, 40, 40, 40, 45, 40, 150],
            magicka_bonus: 50.0,
        },
    )
    .expect("race menu");
    let s = game.player.oblivion.as_ref().expect("state");
    assert_eq!(s.attribute(OblivionAttribute::Strength), 1);
    assert_eq!(s.attribute(OblivionAttribute::Luck), 100);
    assert_eq!(s.max_health, 90.0);
    assert_eq!(s.max_magicka(), 150.0);
    assert_eq!(game.extra.get(&FormId::PLAYER_REF).and_then(|e| e.race), Some(TEST_RACE));

    // Reject duplicate favored attribute
    assert_eq!(
        apply_class_menu(
            &mut game,
            ClassSelection {
                class: Some(TEST_CLASS),
                specialization: OblivionSpecialization::Magic,
                favored_attributes: [OblivionAttribute::Intelligence, OblivionAttribute::Intelligence],
                major_skills: [
                    OblivionSkill::Destruction,
                    OblivionSkill::Alteration,
                    OblivionSkill::Conjuration,
                    OblivionSkill::Illusion,
                    OblivionSkill::Mysticism,
                    OblivionSkill::Restoration,
                    OblivionSkill::Alchemy,
                ],
            }
        ),
        Err(ChargenError::DuplicateFavoredAttribute(OblivionAttribute::Intelligence))
    );

    // Reject duplicate major skill
    assert_eq!(
        apply_class_menu(
            &mut game,
            ClassSelection {
                class: Some(TEST_CLASS),
                specialization: OblivionSpecialization::Magic,
                favored_attributes: [OblivionAttribute::Intelligence, OblivionAttribute::Willpower],
                major_skills: [
                    OblivionSkill::Destruction,
                    OblivionSkill::Destruction,
                    OblivionSkill::Conjuration,
                    OblivionSkill::Illusion,
                    OblivionSkill::Mysticism,
                    OblivionSkill::Restoration,
                    OblivionSkill::Alchemy,
                ],
            }
        ),
        Err(ChargenError::DuplicateMajorSkill(OblivionSkill::Destruction))
    );

    // Valid class application updates attributes, skills, and pools
    apply_class_menu(
        &mut game,
        ClassSelection {
            class: Some(TEST_CLASS),
            specialization: OblivionSpecialization::Magic,
            favored_attributes: [OblivionAttribute::Intelligence, OblivionAttribute::Willpower],
            major_skills: [
                OblivionSkill::Destruction,
                OblivionSkill::Alteration,
                OblivionSkill::Conjuration,
                OblivionSkill::Illusion,
                OblivionSkill::Mysticism,
                OblivionSkill::Restoration,
                OblivionSkill::Alchemy,
            ],
        },
    )
    .expect("valid class");
    let s = game.player.oblivion.as_ref().expect("state");
    assert_eq!(s.attribute(OblivionAttribute::Intelligence), 55);
    assert_eq!(s.attribute(OblivionAttribute::Willpower), 45);
    assert_eq!(s.skill(OblivionSkill::Destruction), 30); // 5 + 5 spec + 20 major
    assert_eq!(s.skill(OblivionSkill::Blade), 5);

    // Re-picking class reverses old favored bonuses (no +10 stacking!)
    apply_class_menu(
        &mut game,
        ClassSelection {
            class: Some(FormId(0x0002_378B)),
            specialization: OblivionSpecialization::Combat,
            favored_attributes: [OblivionAttribute::Endurance, OblivionAttribute::Intelligence],
            major_skills: [
                OblivionSkill::Blade,
                OblivionSkill::Block,
                OblivionSkill::Armorer,
                OblivionSkill::HeavyArmor,
                OblivionSkill::Athletics,
                OblivionSkill::Blunt,
                OblivionSkill::HandToHand,
            ],
        },
    )
    .expect("respec class");
    let s = game.player.oblivion.as_ref().expect("state");
    assert_eq!(s.attribute(OblivionAttribute::Intelligence), 55);
    assert_eq!(s.attribute(OblivionAttribute::Willpower), 40);
    assert_eq!(s.attribute(OblivionAttribute::Endurance), 50);
    assert_eq!(s.max_health, 100.0);

    // Birthsign stacks independently with race bonus (Race +50 + Birthsign +10 = +60)
    // and clamps magicka downward if reduced.
    apply_birthsign_menu(&mut game, TEST_BIRTHSIGN, 10.0).expect("birthsign");
    let s = game.player.oblivion.as_ref().expect("state");
    assert_eq!(s.birthsign, Some(TEST_BIRTHSIGN));
    assert_eq!(s.magicka_bonus, 60.0);
    assert_eq!(s.max_magicka(), 170.0);
    assert!(s.magicka <= s.max_magicka());
}

#[test]
fn chargen_magicka_bonus_stacks_both_orders_and_preserves_effects() {
    use fnv_game::oblivion_chargen::set_active_effect_magicka_bonus;

    // Order A: Race (+100 High Elf) -> Birthsign (+150 Atronach) -> Effect (+25)
    let (data_a, forms_a, refs_a) = synthetic_game_data(true);
    let mut game_a = make_game(&data_a, World::new(&forms_a, &refs_a, SimConfig::default()));
    apply_race_menu(
        &mut game_a,
        RaceSelection {
            race: TEST_RACE,
            base_attributes: [30, 50, 40, 40, 30, 40, 40, 50],
            magicka_bonus: 100.0,
        },
    )
    .expect("race A");
    apply_birthsign_menu(&mut game_a, TEST_BIRTHSIGN, 150.0).expect("sign A");
    set_active_effect_magicka_bonus(&mut game_a, 25.0).expect("effect A");
    let sa = game_a.player.oblivion.as_ref().expect("state A");
    assert_eq!(sa.magicka_bonus, 275.0);
    assert_eq!(sa.max_magicka(), 375.0);

    // Order B: Birthsign (+150 Atronach) -> Race (+100 High Elf) -> Effect (+25)
    let (data_b, forms_b, refs_b) = synthetic_game_data(true);
    let mut game_b = make_game(&data_b, World::new(&forms_b, &refs_b, SimConfig::default()));
    apply_birthsign_menu(&mut game_b, TEST_BIRTHSIGN, 150.0).expect("sign B");
    apply_race_menu(
        &mut game_b,
        RaceSelection {
            race: TEST_RACE,
            base_attributes: [30, 50, 40, 40, 30, 40, 40, 50],
            magicka_bonus: 100.0,
        },
    )
    .expect("race B");
    set_active_effect_magicka_bonus(&mut game_b, 25.0).expect("effect B");
    let sb = game_b.player.oblivion.as_ref().expect("state B");
    assert_eq!(sb.magicka_bonus, 275.0);
    assert_eq!(sb.max_magicka(), 375.0);

    // Re-picking Birthsign (+150 -> +50 Mage) replaces ONLY the sign bonus
    apply_birthsign_menu(&mut game_b, FormId(0x0001_FD93), 50.0).expect("re-sign B");
    let sb2 = game_b.player.oblivion.as_ref().expect("state B2");
    assert_eq!(sb2.magicka_bonus, 175.0);
    assert_eq!(sb2.max_magicka(), 275.0);
}

#[test]
fn crafting_altars_spellmaking_enchanting_alchemy() {
    let (data, forms, refs) = synthetic_game_data(true);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = make_game(&data, world);
    let magic = sample_magic_data();
    let known: BTreeSet<[u8; 4]> = [*b"FIDG"].into_iter().collect();
    let eff = EffectItemDef {
        effect_sig: *b"FIDG",
        magnitude: 5,
        area: 0,
        duration: 1,
        delivery: CastDelivery::OnTouch,
        actor_value: 0,
    };

    // Spellmaking requires altar
    assert!(matches!(
        perform_spellmaking(&mut game, false, &known, "Touch".into(), vec![eff], &magic, TEST_SPELL),
        Err(SpellmakingServiceError::Spellmaking(SpellmakingError::AltarRequired))
    ));
    // Spellmaking requires gold
    assert!(matches!(
        perform_spellmaking(&mut game, true, &known, "Touch".into(), vec![eff], &magic, TEST_SPELL),
        Err(SpellmakingServiceError::InsufficientGold { .. })
    ));
    game.world.add_item(FormId::PLAYER_REF, GOLD_001, 500).expect("add gold");
    let created =
        perform_spellmaking(&mut game, true, &known, "Touch".into(), vec![eff], &magic, TEST_SPELL)
            .expect("spellmaking succeeds");
    assert_eq!(game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap(), 500 - created.gold_cost as i32);
    assert!(game.player.oblivion.as_ref().unwrap().known_spells.contains(&TEST_SPELL));

    // Enchanting with soul gem requires altar, sigil stone works anywhere for 0 gold
    assert!(matches!(
        perform_enchanting(
            &mut game,
            false,
            EnchantTarget::Weapon,
            &EnchantSource::SoulGem(SoulLevel::Grand),
            "Flame".into(),
            vec![eff],
            &magic,
        ),
        Err(EnchantingServiceError::Enchanting(EnchantingError::AltarRequired))
    ));
    let gold_before = game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap();
    let ench = perform_enchanting(
        &mut game,
        true,
        EnchantTarget::Weapon,
        &EnchantSource::SoulGem(SoulLevel::Grand),
        "Flame".into(),
        vec![eff],
        &magic,
    )
    .expect("soul gem enchant");
    assert_eq!(game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap(), gold_before - ench.gold_cost as i32);

    let sigil = perform_enchanting(
        &mut game,
        false,
        EnchantTarget::Apparel,
        &EnchantSource::SigilStone { uses: 1, effect: eff },
        "SigilWard".into(),
        vec![],
        &magic,
    )
    .expect("sigil stone enchant");
    assert_eq!(sigil.gold_cost, 0);
    assert!(sigil.constant_effect);

    // Alchemy requires Mortar & Pestle, brews potion, awards XP
    let ingr1 = IngredientDef {
        form_id: FormId(0x0000_9101),
        edid: "HerbA".into(),
        name: "Herb A".into(),
        weight: 0.1,
        value: 2,
        flags: 0,
        effects: vec![EffectItemDef {
            effect_sig: *b"REHT",
            magnitude: 0,
            area: 0,
            duration: 0,
            delivery: CastDelivery::OnSelf,
            actor_value: 0,
        }],
    };
    let ingr2 = IngredientDef {
        form_id: FormId(0x0000_9102),
        edid: "HerbB".into(),
        name: "Herb B".into(),
        weight: 0.1,
        value: 2,
        flags: 0,
        effects: ingr1.effects.clone(),
    };
    assert!(matches!(
        perform_alchemy(&mut game, &[&ingr1, &ingr2], &ApparatusLoadout::default(), &magic),
        Err(AlchemyServiceError::Alchemy(_))
    ));
    let alch_xp_before = game.player.oblivion.as_ref().unwrap().skill_xp[OblivionSkill::Alchemy.index()];
    let alch_lvl_before = game.player.oblivion.as_ref().unwrap().skill(OblivionSkill::Alchemy);
    let potion = perform_alchemy(
        &mut game,
        &[&ingr1, &ingr2],
        &ApparatusLoadout {
            mortar_and_pestle: Some(25.0),
            ..Default::default()
        },
        &magic,
    )
    .expect("alchemy brew");
    assert_eq!(potion.kind, CraftedKind::Potion);
    let state = game.player.oblivion.as_ref().unwrap();
    assert!(
        state.skill(OblivionSkill::Alchemy) > alch_lvl_before
            || state.skill_xp[OblivionSkill::Alchemy.index()] > alch_xp_before
    );
}

#[test]
fn barter_training_repair_and_recharge_services() {
    let (data, forms, refs) = synthetic_game_data(true);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = make_game(&data, world);

    // Barter: buy & sell zero-sum transfers
    game.world.add_item(FormId::PLAYER_REF, GOLD_001, 500).unwrap();
    game.world.add_item(MERCHANT_REF, TEST_ITEM, 2).unwrap();
    game.world.add_item(MERCHANT_REF, GOLD_001, 500).unwrap();

    // Aggressive haggle rejected
    assert!(matches!(
        perform_barter(&mut game, MERCHANT_REF, TEST_ITEM, 100, 1, true, 90, 20, 50.0),
        BarterServiceOutcome::HaggleRejected { .. }
    ));

    let buy = perform_barter(&mut game, MERCHANT_REF, TEST_ITEM, 100, 1, true, 50, 70, 0.0);
    let paid = match buy {
        BarterServiceOutcome::Completed { gold_transferred, .. } => gold_transferred,
        other => panic!("expected Completed buy, got {other:?}"),
    };
    assert_eq!(game.world.item_count(FormId::PLAYER_REF, TEST_ITEM).unwrap(), 1);
    assert_eq!(game.world.item_count(MERCHANT_REF, TEST_ITEM).unwrap(), 1);
    assert_eq!(game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap(), 500 - paid);
    assert_eq!(game.world.item_count(MERCHANT_REF, GOLD_001).unwrap(), 500 + paid);

    let sell = perform_barter(&mut game, MERCHANT_REF, TEST_ITEM, 100, 1, false, 50, 70, 0.0);
    assert!(matches!(sell, BarterServiceOutcome::Completed { .. }));
    assert_eq!(game.world.item_count(FormId::PLAYER_REF, TEST_ITEM).unwrap(), 0);
    assert_eq!(game.world.item_count(MERCHANT_REF, TEST_ITEM).unwrap(), 2);

    // Training cap (5/level)
    game.world.add_item(FormId::PLAYER_REF, GOLD_001, 10_000).unwrap();
    for i in 0..MAX_TRAINING_PER_LEVEL {
        let out = perform_training(&mut game, OblivionSkill::Blade, 80);
        assert!(matches!(out, TrainingOutcome::Trained { sessions_used, .. } if sessions_used == i + 1));
    }
    assert!(matches!(
        perform_training(&mut game, OblivionSkill::Blade, 80),
        TrainingOutcome::LevelCapReached { used: 5, max: 5 }
    ));

    // Repair hammer: missing hammer, enchanted gate, 100 vs 125 Expert, Master unbreakable
    let mut cond = 40.0;
    assert_eq!(
        perform_repair_hammer(&mut game, &mut cond, false, 0.0),
        RepairOutcome::NoHammer
    );
    game.world.add_item(FormId::PLAYER_REF, MISC_REPAIR_HAMMER, 2).unwrap();
    assert_eq!(
        perform_repair_hammer(&mut game, &mut cond, true, 0.99),
        RepairOutcome::RequiresJourneymanArmorer
    );
    let rep = perform_repair_hammer(&mut game, &mut cond, false, 0.0);
    assert!(matches!(rep, RepairOutcome::Repaired { hammer_broke: true, .. }));
    assert_eq!(game.world.item_count(FormId::PLAYER_REF, MISC_REPAIR_HAMMER).unwrap(), 1);

    game.player.oblivion.as_mut().unwrap().skills[OblivionSkill::Armorer.index()] = 75;
    let mut expert_cond = 95.0;
    let rep_exp = perform_repair_hammer(&mut game, &mut expert_cond, true, 0.99);
    assert!(matches!(rep_exp, RepairOutcome::Repaired { new_condition, .. } if (new_condition - 125.0).abs() < 1e-3));

    game.player.oblivion.as_mut().unwrap().skills[OblivionSkill::Armorer.index()] = 100;
    let mut master_cond = 50.0;
    let rep_mst = perform_repair_hammer(&mut game, &mut master_cond, true, 0.0);
    assert!(matches!(rep_mst, RepairOutcome::Repaired { hammer_broke: false, .. }));

    // Service repair restores to 100 and charges gold
    let mut svc_cond = 50.0;
    let gold_before_rep = game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap();
    let svc_rep = perform_service_repair(&mut game, &mut svc_cond, 200, 50, 50);
    assert!(matches!(svc_rep, RepairOutcome::Repaired { new_condition, gold_paid, .. } if (new_condition - 100.0).abs() < 1e-3 && gold_paid > 0));
    assert!(game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap() < gold_before_rep);

    // Recharge: Azura's Star reusable, Varla Stone, service recharge
    let mut charge = 100.0;
    let mut azura = InventorySoulGem {
        form_id: SLGM_AZURAS_STAR,
        capacity: SoulLevel::Grand,
        soul: SoulLevel::Grand,
        is_black: false,
        is_reusable: true,
    };
    let r_gem = perform_recharge_gem(&mut game, &mut charge, 1000.0, &mut azura);
    assert!(matches!(
        r_gem,
        RechargeServiceOutcome::RechargedWithGem(o) if !o.gem_consumed && (o.new_charge - 1000.0).abs() < 1e-3
    ));
    assert!(azura.is_empty());

    let mut enchanted_items = [(10.0, 500.0), (50.0, 1000.0)];
    assert_eq!(
        perform_recharge_varla(&mut game, &mut enchanted_items),
        RechargeServiceOutcome::NoVarlaStone
    );
    game.world.add_item(FormId::PLAYER_REF, MISC_VARLA_STONE, 1).unwrap();
    assert_eq!(
        perform_recharge_varla(&mut game, &mut enchanted_items),
        RechargeServiceOutcome::RechargedWithVarla { items_recharged: 2 }
    );
    assert_eq!(game.world.item_count(FormId::PLAYER_REF, MISC_VARLA_STONE).unwrap(), 0);
    assert_eq!(enchanted_items[0].0, 500.0);
    assert_eq!(enchanted_items[1].0, 1000.0);

    let mut svc_charge = 400.0;
    let r_svc = perform_service_recharge(&mut game, &mut svc_charge, 500.0, 0.5);
    assert_eq!(
        r_svc,
        RechargeServiceOutcome::RechargedByService {
            charge_restored: 100.0,
            new_charge: 500.0,
            gold_paid: 50,
        }
    );
}

#[test]
fn oblivion_console_command_parity_dispatcher() {
    let (data, forms, refs) = synthetic_game_data(true);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = make_game(&data, world);

    // Unknown command passes through as None
    assert_eq!(execute_oblivion_console_command(&mut game, "somefnvcommand 1"), None);

    // coc
    assert!(execute_oblivion_console_command(&mut game, "coc TestCell").unwrap().is_ok());
    assert!(matches!(
        game.console_requests.last(),
        Some(ConsoleRequest::Travel { interior: Some(c), .. }) if *c == TEST_CELL
    ));
    assert!(execute_oblivion_console_command(&mut game, "coc NonExistentCell").unwrap().is_err());

    // player.additem & optional prefix
    assert!(execute_oblivion_console_command(&mut game, "player.additem 0x0000000F 25").unwrap().is_ok());
    assert!(execute_oblivion_console_command(&mut game, "additem 0x0000000F 5").unwrap().is_ok());
    assert_eq!(game.world.item_count(FormId::PLAYER_REF, GOLD_001).unwrap(), 30);

    // player.addspell
    assert!(execute_oblivion_console_command(&mut game, "player.addspell 0x00008001").unwrap().is_ok());
    assert!(game.player.oblivion.as_ref().unwrap().known_spells.contains(&TEST_SPELL));

    // setstage
    assert!(execute_oblivion_console_command(&mut game, "setstage GlassRoute 19").unwrap().is_ok());
    assert_eq!(game.quests.get(&FormId(0x78a1)).map(|q| q.stage()), Some(19));

    // Menu commands
    for cmd in [
        "showracemenu",
        "showclassmenu",
        "showbirthsignmenu",
        "showspellmaking",
        "showenchantment",
    ] {
        assert!(execute_oblivion_console_command(&mut game, cmd).unwrap().is_ok());
    }
    assert_eq!(pop_pending_oblivion_menu(&mut game), Some(OblivionMenuKind::RaceMenu));
    assert_eq!(pop_pending_oblivion_menu(&mut game), Some(OblivionMenuKind::ClassMenu));
    assert_eq!(pop_pending_oblivion_menu(&mut game), Some(OblivionMenuKind::BirthsignMenu));
    assert_eq!(pop_pending_oblivion_menu(&mut game), Some(OblivionMenuKind::SpellMaking));
    assert_eq!(pop_pending_oblivion_menu(&mut game), Some(OblivionMenuKind::Enchantment));

    // advlevel
    assert!(execute_oblivion_console_command(&mut game, "advlevel").unwrap().is_ok());
    assert_eq!(
        game.player.oblivion.as_ref().unwrap().major_skill_ups_since_level,
        MAJOR_SKILL_UPS_PER_LEVEL
    );

    // unlock
    game.world.lock(TEST_DOOR_REF, Some(50)).expect("lock door");
    assert!(game.world.lock_of(TEST_DOOR_REF).unwrap().locked);
    assert!(execute_oblivion_console_command(&mut game, "unlock 0x00006001").unwrap().is_ok());
    assert!(!game.world.lock_of(TEST_DOOR_REF).unwrap().locked);
    assert!(execute_oblivion_console_command(&mut game, "unlock").unwrap().is_ok());

    // tmm
    assert!(execute_oblivion_console_command(&mut game, "tmm 1").unwrap().is_ok());
    assert!(execute_oblivion_console_command(&mut game, "tmm 0").unwrap().is_ok());
    assert!(execute_oblivion_console_command(&mut game, "tmm 2").unwrap().is_err());
    assert!(game.oblivion_scripts.menu_requests.iter().any(|s| s == "ToggleMapMarkers:1"));
    assert!(game.oblivion_scripts.menu_requests.iter().any(|s| s == "ToggleMapMarkers:0"));

    // psb adds playable SPEL (Spell + Power) and skips Disease, Ability, Poison
    assert!(execute_oblivion_console_command(&mut game, "psb").unwrap().is_ok());
    let known = &game.player.oblivion.as_ref().unwrap().known_spells;
    assert!(known.contains(&FormId(0x0000_8001)));
    assert!(known.contains(&FormId(0x0000_8004)));
    assert!(!known.contains(&FormId(0x0000_8002)));
    assert!(!known.contains(&FormId(0x0000_8003)));
    assert!(!known.contains(&FormId(0x0000_8005)));
}
