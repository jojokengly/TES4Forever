//! Oblivion (TES4) OBScript opcode, Begin-block, and CTDA overlays.
//!
//! Kept strictly separate from `schemas/script/functions.json` so Fallout: New Vegas
//! and TTW command numbers, parameter encodings, and `Begin Function` (`0x000D`) remain
//! completely unchanged.

use crate::table::{EncodingSource, Function, FunctionTable, ParamEnc, TableError, TrailerEnc};
use serde_json::Value;

/// Compiled-in Oblivion override catalogue (`schemas/script/oblivion_overrides.json`).
pub const OVERRIDES_JSON: &str = include_str!("../../../schemas/script/oblivion_overrides.json");

/// Oblivion `Begin OnAlarm` event code (collides with xNVSE `Begin Function`).
pub const ON_ALARM_BLOCK: u16 = 0x000D;

// Key empirically verified Oblivion opcodes.
pub const OP_MESSAGE_BOX: u16 = 0x1000;
pub const OP_CAST: u16 = 0x101E;
pub const OP_GET_DISEASE: u16 = 0x1027;
pub const OP_GET_VAMPIRE: u16 = 0x1028;
pub const OP_GET_CLOTHING_VALUE: u16 = 0x1029;
pub const OP_SAME_RACE: u16 = 0x102B;
pub const OP_GET_GOLD: u16 = 0x1030;
pub const OP_MESSAGE: u16 = 0x1059;
pub const OP_IS_TORCH_OUT: u16 = 0x1066;
pub const OP_IS_SHIELD_OUT: u16 = 0x1067;
pub const OP_IS_YIELDING: u16 = 0x1068;
pub const OP_GET_WEAPON_ANIM_TYPE: u16 = 0x106D;
pub const OP_GET_CRIME_GOLD: u16 = 0x1074;
pub const OP_SET_CRIME_GOLD: u16 = 0x1075;
pub const OP_MOD_CRIME_GOLD: u16 = 0x1076;
pub const OP_GET_CRIME_KNOWN: u16 = 0x1077;
pub const OP_POS_WORLD: u16 = 0x1078;
pub const OP_GET_CRIME: u16 = 0x107A;
pub const OP_PAY_FINE: u16 = 0x107B;
pub const OP_PAY_FINE_THIEF: u16 = 0x107C;
pub const OP_IS_GUARD: u16 = 0x107D;
pub const OP_GOTO_JAIL: u16 = 0x107E;
pub const OP_CAN_PAY_CRIME_GOLD: u16 = 0x107F;
pub const OP_GET_PC_IS_CLASS: u16 = 0x1081;
pub const OP_SAME_RACE_AS_PC: u16 = 0x1086;
pub const OP_MOD_FACTION_REACTION: u16 = 0x10A9;
pub const OP_IS_PLAYER_IN_JAIL: u16 = 0x10AB;
pub const OP_IS_ACTOR_DETECTED: u16 = 0x10B5;
pub const OP_GET_AMOUNT_SOLD_STOLEN: u16 = 0x10BE;
pub const OP_MOD_AMOUNT_SOLD_STOLEN: u16 = 0x10BF;
pub const OP_CLOSE_CURRENT_OBLIVION_GATE: u16 = 0x10C0;
pub const OP_SET_PC_EXPELLED: u16 = 0x10C2;
pub const OP_GET_PC_FACTION_MURDER: u16 = 0x10C3;
pub const OP_SET_PC_FACTION_MURDER: u16 = 0x10C4;
pub const OP_GET_PC_FACTION_STEAL: u16 = 0x10C5;
pub const OP_SET_PC_FACTION_STEAL: u16 = 0x10C6;
pub const OP_GET_PC_FACTION_ATTACK: u16 = 0x10C7;
pub const OP_SET_PC_FACTION_ATTACK: u16 = 0x10C8;
pub const OP_SET_FORCE_RUN: u16 = 0x10D1;
pub const OP_SET_DOOR_DEFAULT_OPEN: u16 = 0x10D8;
pub const OP_SHOW_CLASS_MENU: u16 = 0x10D9;
pub const OP_SHOW_BIRTHSIGN_MENU: u16 = 0x10DB;
pub const OP_CLOSE_OBLIVION_GATE: u16 = 0x10DE;
pub const OP_GET_IS_BIRTHSIGN: u16 = 0x10E0;
pub const OP_GET_BRIBE_AMOUNT: u16 = 0x10E1;
pub const OP_VAMPIRE_FEED: u16 = 0x10E2;
pub const OP_HAS_VAMPIRE_FED: u16 = 0x10E3;
pub const OP_GET_IS_CLASS: u16 = 0x10E4;
pub const OP_GET_PC_IS_CLASS_SPEC: u16 = 0x10E5;
pub const OP_SHOW_SPELLMAKING: u16 = 0x10EA;
pub const OP_SHOW_ENCHANTMENT: u16 = 0x10EB;
pub const OP_SET_CLASS: u16 = 0x10F0;
pub const OP_MOD_PC_FAME: u16 = 0x10F8;
pub const OP_GET_PC_FAME: u16 = 0x10F9;
pub const OP_MOD_PC_INFAMY: u16 = 0x10FA;
pub const OP_GET_PC_INFAMY: u16 = 0x10FB;
pub const OP_SET_PC_FAME: u16 = 0x10FC;
pub const OP_SET_PC_INFAMY: u16 = 0x10FD;
pub const OP_MOD_PC_SKILL: u16 = 0x110F;
pub const OP_SET_CELL_FULL_NAME: u16 = 0x111B;
pub const OP_SET_ACTOR_FULL_NAME: u16 = 0x111C;
pub const OP_PLAY_MAGIC_SHADER_VISUALS: u16 = 0x1124;
pub const OP_STOP_MAGIC_SHADER_VISUALS: u16 = 0x1126;
pub const OP_ENABLE_LINKED_PATH_POINTS: u16 = 0x112A;
pub const OP_DISABLE_LINKED_PATH_POINTS: u16 = 0x112B;
pub const OP_SET_INVESTMENT_GOLD: u16 = 0x1130;
pub const OP_GET_INVESTMENT_GOLD: u16 = 0x1131;
pub const OP_IS_ACTOR_USING_A_TORCH: u16 = 0x1132;
pub const OP_RESET_FALL_DAMAGE_TIMER: u16 = 0x1134;
pub const OP_MOD_PC_MISC_STAT: u16 = 0x1137;
pub const OP_GET_PC_MISC_STAT: u16 = 0x1138;
pub const OP_GET_LAST_PERSUASION: u16 = 0x113B;
pub const OP_IS_CONTINUING_PACKAGE_PC_NEAR: u16 = 0x113E;
pub const OP_SET_NO_RUMORS: u16 = 0x1141;
pub const OP_GET_SERVICE_REFUSAL: u16 = 0x1143;
pub const OP_REFRESH_TOPIC_LIST: u16 = 0x1145;
pub const OP_IS_RIDING_HORSE: u16 = 0x1147;
pub const OP_IS_TURN_ARREST: u16 = 0x1149;
pub const OP_ESSENTIAL_DEATH_RELOAD: u16 = 0x114D;
pub const OP_SET_SHOW_QUEST_ITEMS: u16 = 0x114E;
pub const OP_IS_PLAYERS_LAST_RIDDEN_HORSE: u16 = 0x1153;
pub const OP_SET_ACTOR_REFRACTION: u16 = 0x1154;
pub const OP_SET_RIGID_BODY_MASS: u16 = 0x1156;
pub const OP_SHOW_DIALOG_SUBTITLES: u16 = 0x1164;
pub const OP_FORCE_CLOSE_OBLIVION_GATE: u16 = 0x1165;
pub const OP_CREATE_FULL_ACTOR_COPY: u16 = 0x1167;
pub const OP_DELETE_FULL_ACTOR_COPY: u16 = 0x1168;
pub const OP_PURGE_CELL_BUFFERS: u16 = 0x116B;
pub const OP_SET_PLAYER_IN_SE_WORLD: u16 = 0x116C;
pub const OP_GET_PLAYER_IN_SE_WORLD: u16 = 0x116D;
pub const OP_PUSH_ACTOR_AWAY: u16 = 0x116E;
pub const OP_SET_ACTORS_AI: u16 = 0x116F;
pub const OP_CLEAR_OWNERSHIP: u16 = 0x1170;

// Key empirically verified Oblivion CTDA function indices (opcode - 0x1000).
pub const CTDA_GET_DISEASE: u16 = 39;
pub const CTDA_GET_VAMPIRE: u16 = 40;
pub const CTDA_GET_CLOTHING_VALUE: u16 = 41;
pub const CTDA_SAME_RACE: u16 = 43;
pub const CTDA_GET_GOLD: u16 = 48;
pub const CTDA_IS_TORCH_OUT: u16 = 102;
pub const CTDA_IS_SHIELD_OUT: u16 = 103;
pub const CTDA_IS_YIELDING: u16 = 104;
pub const CTDA_GET_WEAPON_ANIM_TYPE: u16 = 109;
pub const CTDA_GET_CRIME_GOLD: u16 = 116;
pub const CTDA_GET_CRIME: u16 = 122;
pub const CTDA_IS_GUARD: u16 = 125;
pub const CTDA_CAN_PAY_CRIME_GOLD: u16 = 127;
pub const CTDA_GET_PC_IS_CLASS: u16 = 129;
pub const CTDA_SAME_RACE_AS_PC: u16 = 134;
pub const CTDA_IS_PLAYER_IN_JAIL: u16 = 171;
pub const CTDA_GET_AMOUNT_SOLD_STOLEN: u16 = 190;
pub const CTDA_GET_PC_FACTION_MURDER: u16 = 195;
pub const CTDA_GET_PC_FACTION_STEAL: u16 = 197;
pub const CTDA_GET_PC_FACTION_ATTACK: u16 = 199;
pub const CTDA_GET_IS_BIRTHSIGN: u16 = 224;
pub const CTDA_GET_BRIBE_AMOUNT: u16 = 225;
pub const CTDA_GET_IS_CLASS: u16 = 228;
pub const CTDA_GET_PC_IS_CLASS_SPEC: u16 = 229;
pub const CTDA_GET_PC_FAME: u16 = 249;
pub const CTDA_GET_PC_INFAMY: u16 = 251;
pub const CTDA_GET_INVESTMENT_GOLD: u16 = 305;
pub const CTDA_GET_LAST_PERSUASION: u16 = 315;
pub const CTDA_IS_CONTINUING_PACKAGE_PC_NEAR: u16 = 318;
pub const CTDA_GET_SERVICE_REFUSAL: u16 = 323;
pub const CTDA_IS_RIDING_HORSE: u16 = 327;
pub const CTDA_IS_TURN_ARREST: u16 = 329;
pub const CTDA_IS_PLAYERS_LAST_RIDDEN_HORSE: u16 = 339;
pub const CTDA_GET_PLAYER_IN_SE_WORLD: u16 = 365;

fn parse_hex16(s: &str) -> Option<u16> {
    u16::from_str_radix(s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s), 16).ok()
}

fn parse_param_enc(s: &str) -> Result<ParamEnc, TableError> {
    match s {
        "value" => Ok(ParamEnc::Value),
        "axis" => Ok(ParamEnc::Axis),
        "string" => Ok(ParamEnc::String),
        _ => match s.strip_prefix("enum:") {
            Some(k) if !k.is_empty() => Ok(ParamEnc::Enum(k.to_string())),
            _ => Err(TableError::Format(format!("oblivion_overrides: unknown param encoding {s:?}"))),
        },
    }
}

fn parse_trailer_enc(s: &str) -> Result<TrailerEnc, TableError> {
    match s {
        "format_vars" => Ok(TrailerEnc::FormatVars),
        "int32" => Ok(TrailerEnc::Int32),
        "message_box_buttons" => Ok(TrailerEnc::MessageBoxButtons),
        _ => Err(TableError::Format(format!("oblivion_overrides: unknown trailer encoding {s:?}"))),
    }
}

/// Applies `schemas/script/oblivion_overrides.json` onto `table`.
///
/// Only call this for Oblivion (TES4) load orders; never mutate the default FNV table.
pub fn apply_overrides(table: &mut FunctionTable) -> Result<(), TableError> {
    let doc: Value = serde_json::from_str(OVERRIDES_JSON)
        .map_err(|e| TableError::Json("oblivion_overrides".into(), e))?;
    if doc.get("schema").and_then(Value::as_str) != Some("fnv.script.oblivion_overrides/1") {
        return Err(TableError::Format("oblivion_overrides: not fnv.script.oblivion_overrides/1".into()));
    }

    for b in doc.get("begin_blocks").and_then(Value::as_array).into_iter().flatten() {
        if let (Some(code), Some(name)) = (
            b.get("code").and_then(Value::as_str).and_then(parse_hex16),
            b.get("block").and_then(Value::as_str),
        ) {
            table.blocks.insert(code, name.to_string());
        }
    }

    for f in doc.get("functions").and_then(Value::as_array).into_iter().flatten() {
        let opcode = f
            .get("opcode")
            .and_then(Value::as_str)
            .and_then(parse_hex16)
            .ok_or_else(|| TableError::Format("oblivion_overrides: missing/invalid opcode".into()))?;
        let name = f
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| TableError::Format(format!("oblivion_overrides: missing name for 0x{opcode:04X}")))?
            .to_string();
        let encodings = f
            .get("params")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(parse_param_enc)
            .collect::<Result<Vec<_>, _>>()?;
        let trailer = f
            .get("trailer")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(parse_trailer_enc)
            .collect::<Result<Vec<_>, _>>()?;
        let condition_index = f.get("condition_index").and_then(Value::as_u64).map(|v| v as u16);

        let fun = Function {
            opcode,
            name: name.clone(),
            origin: Some("TES4".into()),
            aliases: Vec::new(),
            observed_spellings: Vec::new(),
            params: Vec::new(),
            calling_reference: None,
            condition_index,
            script_calls: 0,
            scripts_using: 0,
            condition_uses: 0,
            console_only: false,
            native_decode_deferred: false,
            encodings,
            trailer,
            encoding_source: EncodingSource::Observed,
            param_count: None,
            block: None,
            number_types: Default::default(),
        };
        table.register_override(fun);
    }
    Ok(())
}

/// Returns Oblivion `CTDA` / `CTDT` parameter-type overrides (`condition_index -> types`).
pub fn ctda_param_types() -> Vec<(u16, Vec<String>)> {
    let Ok(doc) = serde_json::from_str::<Value>(OVERRIDES_JSON) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (k, v) in doc.get("ctda_param_types").and_then(Value::as_object).into_iter().flatten() {
        let Ok(ci) = k.parse::<u16>() else { continue };
        let types = v
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        out.push((ci, types));
    }
    out
}

/// Returns `true` if `opcode` is an Oblivion override registered in `oblivion_overrides.json`.
pub fn is_override_opcode(opcode: u16) -> bool {
    matches!(
        opcode,
        OP_MESSAGE_BOX
            | OP_CAST
            | OP_GET_DISEASE
            | OP_GET_VAMPIRE
            | OP_GET_CLOTHING_VALUE
            | OP_SAME_RACE
            | OP_GET_GOLD
            | OP_MESSAGE
            | OP_IS_TORCH_OUT
            | OP_IS_SHIELD_OUT
            | OP_IS_YIELDING
            | OP_GET_WEAPON_ANIM_TYPE
            | OP_GET_CRIME_GOLD
            | OP_SET_CRIME_GOLD
            | OP_MOD_CRIME_GOLD
            | OP_GET_CRIME_KNOWN
            | OP_POS_WORLD
            | OP_GET_CRIME
            | OP_PAY_FINE
            | OP_PAY_FINE_THIEF
            | OP_IS_GUARD
            | OP_GOTO_JAIL
            | OP_CAN_PAY_CRIME_GOLD
            | OP_GET_PC_IS_CLASS
            | OP_SAME_RACE_AS_PC
            | OP_MOD_FACTION_REACTION
            | OP_IS_PLAYER_IN_JAIL
            | OP_IS_ACTOR_DETECTED
            | OP_GET_AMOUNT_SOLD_STOLEN
            | OP_MOD_AMOUNT_SOLD_STOLEN
            | OP_CLOSE_CURRENT_OBLIVION_GATE
            | OP_SET_PC_EXPELLED
            | OP_GET_PC_FACTION_MURDER
            | OP_SET_PC_FACTION_MURDER
            | OP_GET_PC_FACTION_STEAL
            | OP_SET_PC_FACTION_STEAL
            | OP_GET_PC_FACTION_ATTACK
            | OP_SET_PC_FACTION_ATTACK
            | OP_SET_FORCE_RUN
            | OP_SET_DOOR_DEFAULT_OPEN
            | OP_SHOW_CLASS_MENU
            | OP_SHOW_BIRTHSIGN_MENU
            | OP_CLOSE_OBLIVION_GATE
            | OP_GET_IS_BIRTHSIGN
            | OP_GET_BRIBE_AMOUNT
            | OP_VAMPIRE_FEED
            | OP_HAS_VAMPIRE_FED
            | OP_GET_IS_CLASS
            | OP_GET_PC_IS_CLASS_SPEC
            | OP_SHOW_SPELLMAKING
            | OP_SHOW_ENCHANTMENT
            | OP_SET_CLASS
            | OP_MOD_PC_FAME
            | OP_GET_PC_FAME
            | OP_MOD_PC_INFAMY
            | OP_GET_PC_INFAMY
            | OP_SET_PC_FAME
            | OP_SET_PC_INFAMY
            | OP_MOD_PC_SKILL
            | OP_SET_CELL_FULL_NAME
            | OP_SET_ACTOR_FULL_NAME
            | OP_PLAY_MAGIC_SHADER_VISUALS
            | OP_STOP_MAGIC_SHADER_VISUALS
            | OP_ENABLE_LINKED_PATH_POINTS
            | OP_DISABLE_LINKED_PATH_POINTS
            | OP_SET_INVESTMENT_GOLD
            | OP_GET_INVESTMENT_GOLD
            | OP_IS_ACTOR_USING_A_TORCH
            | OP_RESET_FALL_DAMAGE_TIMER
            | OP_MOD_PC_MISC_STAT
            | OP_GET_PC_MISC_STAT
            | OP_GET_LAST_PERSUASION
            | OP_IS_CONTINUING_PACKAGE_PC_NEAR
            | OP_SET_NO_RUMORS
            | OP_GET_SERVICE_REFUSAL
            | OP_REFRESH_TOPIC_LIST
            | OP_IS_RIDING_HORSE
            | OP_IS_TURN_ARREST
            | OP_ESSENTIAL_DEATH_RELOAD
            | OP_SET_SHOW_QUEST_ITEMS
            | OP_IS_PLAYERS_LAST_RIDDEN_HORSE
            | OP_SET_ACTOR_REFRACTION
            | OP_SET_RIGID_BODY_MASS
            | OP_SHOW_DIALOG_SUBTITLES
            | OP_FORCE_CLOSE_OBLIVION_GATE
            | OP_CREATE_FULL_ACTOR_COPY
            | OP_DELETE_FULL_ACTOR_COPY
            | OP_PURGE_CELL_BUFFERS
            | OP_SET_PLAYER_IN_SE_WORLD
            | OP_GET_PLAYER_IN_SE_WORLD
            | OP_PUSH_ACTOR_AWAY
            | OP_SET_ACTORS_AI
            | OP_CLEAR_OWNERSHIP
    )
}
