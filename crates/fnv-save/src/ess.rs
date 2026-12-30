//! Read-only parser and importer for classic TES4 Oblivion save files (`.ess`).
//!
//! Layout follows the public TES4 save specification
//! `[documented: UESP Tes4Mod:Save_File_Format]`:
//!
//! ```text
//! file_header:
//!   magic             [u8; 12]    b"TES4SAVEGAME"
//!   major_version     u8
//!   minor_version     u8
//!   exe_time          SYSTEMTIME  16 bytes (8 x u16 LE)
//! save_header:
//!   header_version    u32 LE
//!   save_header_size  u32 LE      byte count starting at save_num through screenshot data
//!   save_num          u32 LE
//!   pc_name           bstring     u8 len + cp1252 bytes (typically NUL-terminated)
//!   pc_level          u16 LE
//!   pc_location       bstring     u8 len + cp1252 bytes (typically NUL-terminated)
//!   game_days         f32 LE
//!   game_ticks        u32 LE
//!   game_time         SYSTEMTIME  16 bytes
//!   screenshot_size   u32 LE      8 + 3 * width * height
//!   screenshot_width  u32 LE
//!   screenshot_height u32 LE
//!   screenshot_rgb    [u8; 3 * width * height]
//! plugins:
//!   plugins_count     u8
//!   plugins           plugins_count * (u8 len + cp1252 bytes)
//! body directory (immediately after plugins):
//!   form_ids_offset   u32 LE      absolute offset to form_ids table
//!   records_num       u32 LE      change record count
//!   next_object_id    u32 LE      next dynamic FormID
//!   world_id          u32 LE      current worldspace FormID
//!   world_x           i32 LE
//!   world_y           i32 LE
//!   pc_location_cell  u32 LE      current cell FormID
//!   pc_pos            [f32; 3]    player X, Y, Z position
//!   globals_num       u16 LE
//!   globals           globals_num * (iref: u32 LE, value: f32 LE)
//! change records (between body globals and form_ids_offset):
//!   form_id           u32 LE      iref or raw FormID
//!   type              u8          TES4 FormType code
//!   flags             u32 LE      bitmask of delta sub-blocks
//!   version           u8          record change schema version
//!   data_size         u16 LE      (or u32 LE when CHANGE_RECORD_EXTENDED_SIZE_FLAG is set)
//!   data              [u8; data_size]
//! at form_ids_offset:
//!   form_ids_num      u32 LE
//!   form_ids          [u32 LE; form_ids_num]
//! at world_spaces_offset (= form_ids_offset + 4 + 4 * form_ids_num):
//!   world_spaces_num  u32 LE
//!   world_spaces      [u32 LE; world_spaces_num]
//! ```
//!
//! **Local fixture note:** No real Classic Oblivion `.ess` file exists locally for testing;
//! `iref` indexing, `CHANGE_RECORD_EXTENDED_SIZE_FLAG`, numeric `EssFormType` mappings, and
//! change-record delta bitfields follow `[documented: UESP Tes4Mod:Save_File_Format]` and
//! should be cross-checked against a live Classic Oblivion `.ess` fixture once available.
//!
//! All parsing is strictly bounds-checked with checked integer arithmetic and explicit
//! allocation caps so arbitrary, truncated, or adversarial bytes return [`EssError`]
//! without panicking or exhausting memory.

use crate::{Place, PluginEntry, SaveGameKind, SaveHeader, SaveKind, AUTO_NAME, QUICK_NAME};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

/// 12-byte magic signature at the start of every classic TES4 Oblivion `.ess` file.
pub const ESS_MAGIC: &[u8; 12] = b"TES4SAVEGAME";

/// File extension for classic TES4 Oblivion saves (without leading dot).
pub const ESS_EXTENSION: &str = "ess";

/// Format tag emitted by [`EssLoadedSave::to_playable_json`].
pub const ESS_IMPORT_FORMAT: &str = "nvf.oblivion.ess_import/1";

/// Size of a Windows `SYSTEMTIME` structure in bytes (`8 x u16 LE`).
pub const SYSTEMTIME_BYTES: usize = 16;

/// [design] Safety cap for reading an `.ess` file from disk (256 MiB).
pub const MAX_ESS_BYTES: u64 = 256 * 1024 * 1024;

/// [design] Safety cap for embedded raw RGB screenshot pixel bytes (16 MiB).
pub const MAX_SCREENSHOT_BYTES: usize = 16 * 1024 * 1024;

/// [design] Safety cap for embedded screenshot width or height in pixels.
pub const MAX_SCREENSHOT_DIM: u32 = 4096;

/// Flag bit `0x4000_0000` on `REFR`/`ACHR`/`ACRE` change records is the zero-size
/// `Enabled/Disabled` flag, NOT an extended data size
/// `[documented: UESP Oblivion Mod:Save File Format/ACHR, /REFR]`.
/// Kept for source compatibility only; TES4 `.ess` `dataSize` is always `u16`.
pub const CHANGE_RECORD_EXTENDED_SIZE_FLAG: u32 = 0x4000_0000;

/// [design] Safety cap for TES4 post-global death-count entries.
pub const MAX_DEATH_COUNTS: usize = 65_536;

/// [design] Safety cap for TES4 post-global created records (`createdNum`).
pub const MAX_CREATED_RECORDS: usize = 200_000;

/// [design] Safety cap for TES4 post-global region entries.
pub const MAX_REGIONS: usize = 65_536;

/// Size of a TES4 mod record header in bytes (`type` + `dataSize` + `flags` + `formId` + `vcInfo`)
/// `[documented: UESP Oblivion Mod:Mod File Format]`.
pub const TES4_MOD_RECORD_HEADER_BYTES: usize = 20;

/// [design] Safety cap for the number of change records read from a single `.ess` file.
pub const MAX_CHANGE_RECORDS: usize = 500_000;

/// [design] Safety cap for a single change record's raw delta payload (16 MiB).
pub const MAX_RECORD_DATA_BYTES: usize = 16 * 1024 * 1024;

/// [design] Safety cap for trailing `form_ids` table entries.
pub const MAX_FORM_IDS: usize = 4_000_000;

/// [design] Safety cap for trailing `world_spaces` table entries.
pub const MAX_WORLD_SPACES: usize = 256_000;

/// [design] Safety cap for script variable entries decoded from one `QUST` record.
pub const MAX_QUEST_SCRIPT_VARS: usize = 4_096;

/// [design] Safety cap for inventory entries decoded from one reference record.
pub const MAX_INVENTORY_ITEMS: usize = 100_000;

/// [design] Safety cap for spell entries decoded from one actor base record.
pub const MAX_SPELLS_PER_ACTOR: usize = 16_384;

/// [design] Safety cap for faction entries decoded from one actor record.
pub const MAX_FACTIONS_PER_ACTOR: usize = 4_096;

/// [design] Safety cap for accumulated non-fatal [`EssLoadWarning`] entries.
pub const MAX_WARNINGS: usize = 10_000;

/// Base FormID of the player character in TES4 `[documented: UESP Tes4Mod:Save_File_Format]`.
pub const PLAYER_BASE_FORM_ID: u32 = 0x0000_0007;

/// Reference FormID of the player character in TES4 `[documented: UESP Tes4Mod:Save_File_Format]`.
pub const PLAYER_REF_FORM_ID: u32 = 0x0000_0014;

/// Common change-record flag indicating a leading `u32` form-flags word
/// `[documented: UESP Tes4Mod:Save_File_Format]`.
pub const CHANGE_FORM_FLAGS: u32 = 0x0000_0001;

/// `GLOB` change-record flag bit carrying the updated `f32` value
/// `[documented: UESP Tes4Mod:Save_File_Format]`.
pub const CHANGE_GLOB_VALUE: u32 = 0x0000_0001;

/// `QUST` change-record flag for quest flags (`u8`, bit 2)
/// `[documented: UESP Oblivion Mod:Save File Format/QUST]`.
pub const CHANGE_QUST_FLAGS: u32 = 0x0000_0004;
/// `QUST` change-record flag for quest script data (bit 27)
/// `[documented: UESP Oblivion Mod:Save File Format/QUST]`.
pub const CHANGE_QUST_SCRIPT_VARS: u32 = 0x0800_0000;
/// `QUST` change-record flag for quest stages table (bit 28)
/// `[documented: UESP Oblivion Mod:Save File Format/QUST]`.
pub const CHANGE_QUST_STAGES: u32 = 0x1000_0000;

/// `REFR`/`ACHR`/`ACRE` change-record flag for runtime-created references (bit 1, 36 bytes)
/// `[documented: UESP Oblivion Mod:Save File Format/REFR]`.
pub const CHANGE_REFR_CREATED: u32 = 0x0000_0002;
/// `REFR`/`ACHR`/`ACRE` change-record flag for cell `iref`, position, and rotation (bit 2, 28 bytes)
/// `[documented: UESP Oblivion Mod:Save File Format/REFR]`.
pub const CHANGE_REFR_MOVE: u32 = 0x0000_0004;
/// `REFR`/`ACHR`/`ACRE` change-record flag for Havok moved data (bit 3)
/// `[documented: UESP Oblivion Mod:Save File Format/REFR]`.
pub const CHANGE_REFR_HAVOK_MOVED: u32 = 0x0000_0008;
/// `REFR`/`ACHR`/`ACRE` change-record flag for reference scale (`f32` at end of record, bit 4)
/// `[documented: UESP Oblivion Mod:Save File Format/REFR]`.
pub const CHANGE_REFR_SCALE: u32 = 0x0000_0010;
/// `REFR`/`ACHR`/`ACRE` change-record flag for lock (`ExtraLock` property `0x31`, bit 6)
/// `[documented: UESP Oblivion Mod:Save File Format/REFR]`.
pub const CHANGE_REFR_LOCK: u32 = 0x0000_0040;
/// `ACHR`/`ACRE` change-record flag for faction membership (compatibility constant).
pub const CHANGE_REFR_FACTIONS: u32 = 0x0000_0100;
/// `REFR`/`ACHR`/`ACRE` change-record flag for Oblivion flag (bit 23).
pub const CHANGE_REFR_OBLIVION_FLAG: u32 = 0x0080_0000;
/// `REFR`/`ACHR`/`ACRE` change-record flag for inventory items (bit 27)
/// `[documented: UESP Oblivion Mod:Save File Format/REFR]`.
pub const CHANGE_REFR_INVENTORY: u32 = 0x0800_0000;
/// `REFR`/`ACHR`/`ACRE` change-record flag for enabled/disabled toggle (bit 30, ZERO bytes!)
/// `[documented: UESP Oblivion Mod:Save File Format/REFR]`.
pub const CHANGE_REFR_ENABLED: u32 = 0x4000_0000;
/// `REFR`/`ACHR`/`ACRE` change-record flag for cell changed header (bit 31, 16 bytes)
/// `[documented: UESP Oblivion Mod:Save File Format/REFR]`.
pub const CHANGE_REFR_CELL_CHANGED: u32 = 0x8000_0000;

/// `NPC_`/`CREA` change-record flag for base health (`u32`, bit 2, relative pos 7)
/// `[documented: UESP Oblivion Mod:Save File Format/NPC]`.
pub const CHANGE_ACTOR_BASE_HEALTH: u32 = 0x0000_0004;
/// `NPC_`/`CREA` change-record flag for the 8 core attributes (`[u8; 8]`, bit 3, relative pos 2)
/// `[documented: UESP Oblivion Mod:Save File Format/NPC]`.
pub const CHANGE_ACTOR_BASE_ATTRIBUTES: u32 = 0x0000_0008;
/// `NPC_`/`CREA` change-record flag for 16-byte ACBS base data (bit 4, relative pos 3)
/// `[documented: UESP Oblivion Mod:Save File Format/NPC]`.
pub const CHANGE_ACTOR_BASE_DATA: u32 = 0x0000_0010;
/// `NPC_`/`CREA` change-record flag for known spells (`u16` count + `[iref; count]`, bit 5, relative pos 5)
/// `[documented: UESP Oblivion Mod:Save File Format/NPC]`.
pub const CHANGE_ACTOR_BASE_SPELLLIST: u32 = 0x0000_0020;
/// `NPC_`/`CREA` change-record flag for faction memberships (bit 6, relative pos 4)
/// `[documented: UESP Oblivion Mod:Save File Format/NPC]`.
pub const CHANGE_ACTOR_BASE_FACTION: u32 = 0x0000_0040;
/// `NPC_`/`CREA` change-record flag for full display name override (`bstring`, bit 7, relative pos 9)
/// `[documented: UESP Oblivion Mod:Save File Format/NPC]`.
pub const CHANGE_ACTOR_BASE_FULLNAME: u32 = 0x0000_0080;
/// `NPC_`/`CREA` change-record flag for 4-byte AI data (bit 8, relative pos 6)
/// `[documented: UESP Oblivion Mod:Save File Format/NPC]`.
pub const CHANGE_ACTOR_BASE_AIDATA: u32 = 0x0000_0100;
/// `NPC_` change-record flag for the 21 Oblivion skills (`[u8; 21]`, bit 9, relative pos 10)
/// `[documented: UESP Oblivion Mod:Save File Format/NPC]`.
pub const CHANGE_ACTOR_BASE_SKILL: u32 = 0x0000_0200;
/// `NPC_`/`CREA` change-record flag for combat style (`iref`, bit 10, relative pos 11).
pub const CHANGE_ACTOR_BASE_PCLEVEL: u32 = 0x0000_0400;
/// `NPC_`/`CREA` change-record flag for base modifiers (`u16` count + `(u8, f32)`, bit 28, relative pos 8)
/// `[documented: UESP Oblivion Mod:Save File Format/NPC]`.
pub const CHANGE_ACTOR_BASE_MODIFIERS: u32 = 0x1000_0000;

/// Errors returned while reading or parsing a TES4 `.ess` file.
#[derive(Debug, thiserror::Error)]
pub enum EssError {
    #[error("I/O error reading .ess file: {0}")]
    Io(#[from] std::io::Error),
    #[error("file exceeds {MAX_ESS_BYTES}-byte safety limit ({0} bytes)")]
    TooLarge(u64),
    #[error("bad .ess magic (expected \"TES4SAVEGAME\")")]
    BadMagic,
    #[error("unexpected end of .ess data at offset {offset} (needed {needed} bytes, {available} available)")]
    Truncated {
        offset: usize,
        needed: usize,
        available: usize,
    },
    #[error("invalid screenshot header: {0}")]
    InvalidScreenshot(String),
    #[error("invalid save_header_size {save_header_size} (parsed {parsed} bytes, {available} available)")]
    InvalidHeaderSize {
        save_header_size: u32,
        parsed: usize,
        available: usize,
    },
    #[error("arithmetic overflow while parsing {0}")]
    Overflow(&'static str),
    #[error("invalid table offset for {table}: offset {offset} out of bounds for {file_len}-byte buffer")]
    InvalidOffset {
        table: &'static str,
        offset: usize,
        file_len: usize,
    },
    #[error("{table} entry count {count} exceeds remaining buffer ({remaining} bytes, {stride} bytes/entry)")]
    CountOutOfBounds {
        table: &'static str,
        count: u64,
        remaining: usize,
        stride: usize,
    },
    #[error("{table} entry count {count} exceeds safety cap {cap}")]
    CountExceedsCap {
        table: &'static str,
        count: u64,
        cap: usize,
    },
    #[error("change record #{index} payload size {size} bytes exceeds {MAX_RECORD_DATA_BYTES}-byte cap")]
    RecordTooLarge { index: usize, size: usize },
}

/// Windows `SYSTEMTIME` stored in `.ess` headers (`16` bytes, 8 little-endian `u16` fields).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EssSystemTime {
    pub year: u16,
    pub month: u16,
    pub day_of_week: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub milliseconds: u16,
}

impl EssSystemTime {
    /// Decodes a 16-byte little-endian `SYSTEMTIME`.
    pub fn from_le_bytes(bytes: [u8; SYSTEMTIME_BYTES]) -> Self {
        let word = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        Self {
            year: word(0),
            month: word(2),
            day_of_week: word(4),
            day: word(6),
            hour: word(8),
            minute: word(10),
            second: word(12),
            milliseconds: word(14),
        }
    }

    /// Encodes this timestamp as a 16-byte little-endian `SYSTEMTIME`.
    pub fn to_le_bytes(self) -> [u8; SYSTEMTIME_BYTES] {
        let mut out = [0u8; SYSTEMTIME_BYTES];
        let words = [
            self.year,
            self.month,
            self.day_of_week,
            self.day,
            self.hour,
            self.minute,
            self.second,
            self.milliseconds,
        ];
        for (i, w) in words.into_iter().enumerate() {
            out[i * 2..i * 2 + 2].copy_from_slice(&w.to_le_bytes());
        }
        out
    }
}

/// One global variable entry `(iref, value)` from the `.ess` body header.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EssGlobal {
    pub iref: u32,
    pub value: f32,
}

/// Classification of a TES4 `.ess` `iref` reference
/// `[documented: UESP Tes4Mod:Save_File_Format]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EssRefKind {
    /// `0x0000_0000`: explicit null reference.
    Null,
    /// `0xFFxx_xxxx`: dynamic save-created FormID (not backed by a plugin file).
    Dynamic(u32),
    /// Index into the trailing `form_ids` table (`0..form_ids.len()`).
    TableIndex { index: u32, resolved: Option<u32> },
    /// Non-null, non-dynamic value outside the `form_ids` table bounds (e.g. a raw FormID
    /// from an older/modded layout or shifted load order).
    Raw(u32),
}

/// Resolves a TES4 `.ess` `iref` against the trailing `form_ids` table
/// `[documented: UESP Tes4Mod:Save_File_Format]`:
///
/// - `0x0000_0000` => `None`
/// - `iref & 0xFF00_0000 == 0xFF00_0000` => `Some(iref)` (dynamic save-created FormID)
/// - `(iref as usize) < form_ids.len()` => `form_ids[iref]` if non-zero, else `None`
/// - Otherwise => `None` (out-of-range index; use [`resolve_iref_tolerant`] when callers
///   also want raw plugin-FormID fallback handling).
pub fn resolve_iref(iref: u32, form_ids: &[u32]) -> Option<u32> {
    if iref == 0 {
        return None;
    }
    if iref & 0xFF00_0000 == 0xFF00_0000 {
        return Some(iref);
    }
    let idx = usize::try_from(iref).ok()?;
    let resolved = *form_ids.get(idx)?;
    (resolved != 0).then_some(resolved)
}

/// Classifies an `iref` value relative to `form_ids` without panicking.
pub fn classify_iref(iref: u32, form_ids: &[u32]) -> EssRefKind {
    if iref == 0 {
        return EssRefKind::Null;
    }
    if iref & 0xFF00_0000 == 0xFF00_0000 {
        return EssRefKind::Dynamic(iref);
    }
    if let Some(&id) = usize::try_from(iref).ok().and_then(|idx| form_ids.get(idx)) {
        return EssRefKind::TableIndex {
            index: iref,
            resolved: (id != 0).then_some(id),
        };
    }
    if iref & 0xFF00_0000 != 0 {
        EssRefKind::Raw(iref)
    } else {
        EssRefKind::TableIndex {
            index: iref,
            resolved: None,
        }
    }
}

/// Tolerant `iref` resolver for community load-order shifts and mixed raw-FormID fields.
///
/// Returns `(resolved_form_id, used_fallback_or_unresolved)`:
/// - Normal null / dynamic / in-range table lookup => `(result, false)`.
/// - Non-zero value with a non-zero plugin high byte outside `form_ids` => `(Some(iref), true)`.
/// - Out-of-bounds low index (`< 0x0100_0000`) => `(None, true)`.
pub fn resolve_iref_tolerant(iref: u32, form_ids: &[u32]) -> (Option<u32>, bool) {
    match classify_iref(iref, form_ids) {
        EssRefKind::Null => (None, false),
        EssRefKind::Dynamic(id) => (Some(id), false),
        EssRefKind::TableIndex { resolved: Some(id), .. } => (Some(id), false),
        EssRefKind::TableIndex { resolved: None, .. } => (None, true),
        EssRefKind::Raw(id) => (Some(id), true),
    }
}

/// Remaps a plugin-backed FormID from `save_plugins` load order into `installed_plugins`
/// (case-insensitive). Returns `(remapped_form_id, index_shifted)`.
///
/// Dynamic FormIDs (`0xFFxx_xxxx`) pass through unchanged. Returns `(None, false)` if the
/// owning plugin is absent from `save_plugins` or not present in `installed_plugins`.
pub fn remap_form_id_for_load_order(
    form_id: u32,
    save_plugins: &[String],
    installed_plugins: &[&str],
) -> (Option<u32>, bool) {
    if form_id == 0 {
        return (None, false);
    }
    let high = (form_id >> 24) as u8;
    if high == 0xFF {
        return (Some(form_id), false);
    }
    let Some(plugin_name) = save_plugins.get(usize::from(high)) else {
        return (None, false);
    };
    let Some(new_idx) = installed_plugins
        .iter()
        .position(|p| p.eq_ignore_ascii_case(plugin_name))
    else {
        return (None, false);
    };
    let Ok(new_high) = u8::try_from(new_idx) else {
        return (None, false);
    };
    let remapped = (u32::from(new_high) << 24) | (form_id & 0x00FF_FFFF);
    (Some(remapped), new_high != high)
}

/// Validates that required base master `Oblivion.esm` is present in both `save_plugins`
/// and `installed_plugins` (case-insensitive) for a TES4 `.ess` save.
pub fn check_required_masters(
    save_plugins: &[String],
    installed_plugins: &[&str],
) -> Result<(), String> {
    let master = "Oblivion.esm";
    let save_has = save_plugins.iter().any(|p| p.eq_ignore_ascii_case(master));
    let inst_has = installed_plugins
        .iter()
        .any(|p| p.eq_ignore_ascii_case(master));
    if !save_has {
        return Err(format!("save plugin list does not include required master {master}"));
    }
    if !inst_has {
        return Err(format!("missing required master {master}"));
    }
    Ok(())
}

/// Remaps a save [`Place`]'s worldspace and interior FormIDs from `save_plugins` to
/// `installed_plugins`. Returns an error if a non-empty placement ID refers to a plugin
/// that is no longer loaded.
pub fn remap_place_for_load_order(
    place: &Place,
    save_plugins: &[String],
    installed_plugins: &[&str],
) -> Result<(Place, usize), String> {
    if installed_plugins.is_empty() || save_plugins.is_empty() {
        return Ok((place.clone(), 0));
    }
    let mut out = place.clone();
    let mut shifted_count = 0usize;
    if let Some(world) = place.world.filter(|&w| w != 0) {
        match remap_form_id_for_load_order(world, save_plugins, installed_plugins) {
            (Some(mapped), shifted) => {
                out.world = Some(mapped);
                if shifted {
                    shifted_count += 1;
                }
            }
            (None, _) => {
                return Err(format!(
                    "save worldspace {world:#010X} belongs to a plugin that is not loaded"
                ));
            }
        }
    }
    if let Some(interior) = place.interior.filter(|&c| c != 0) {
        match remap_form_id_for_load_order(interior, save_plugins, installed_plugins) {
            (Some(mapped), shifted) => {
                out.interior = Some(mapped);
                if shifted {
                    shifted_count += 1;
                }
            }
            (None, _) => {
                return Err(format!(
                    "save interior cell {interior:#010X} belongs to a plugin that is not loaded"
                ));
            }
        }
    }
    Ok((out, shifted_count))
}

/// Numeric TES4 form type stored in `.ess` change-record headers
/// `[documented: UESP Oblivion Mod:Save File Format]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EssFormType {
    Glob,
    Clas,
    Fact,
    Acti,
    Appa,
    Armo,
    Book,
    Clot,
    Cont,
    Door,
    Ingr,
    Ligh,
    Misc,
    Stat,
    Weap,
    Ammo,
    Npc,
    Crea,
    Slgm,
    Keym,
    Alch,
    Cell,
    Wrld,
    Refr,
    Achr,
    Acre,
    Info,
    Qust,
    Pack,
    Csty,
    Unknown(u8),
}

impl EssFormType {
    /// Converts a raw TES4 numeric `FormType` byte into [`EssFormType`]
    /// `[documented: UESP Oblivion Mod:Save File Format]`.
    pub const fn from_raw(raw: u8) -> Self {
        match raw {
            4 => Self::Glob,
            5 => Self::Clas,
            6 => Self::Fact,
            18 => Self::Acti,
            19 => Self::Appa,
            20 => Self::Armo,
            21 => Self::Book,
            22 => Self::Clot,
            23 => Self::Cont,
            24 => Self::Door,
            25 => Self::Ingr,
            26 => Self::Ligh,
            27 => Self::Misc,
            28 => Self::Stat,
            33 => Self::Weap,
            34 => Self::Ammo,
            35 => Self::Npc,
            36 => Self::Crea,
            38 => Self::Slgm,
            39 => Self::Keym,
            40 => Self::Alch,
            48 => Self::Cell,
            49 => Self::Refr,
            50 => Self::Achr,
            51 => Self::Acre,
            52 => Self::Wrld,
            58 => Self::Info,
            59 => Self::Qust,
            61 => Self::Pack,
            62 => Self::Csty,
            other => Self::Unknown(other),
        }
    }

    /// Returns the raw numeric `FormType` byte corresponding to this variant.
    pub const fn raw(self) -> u8 {
        match self {
            Self::Glob => 4,
            Self::Clas => 5,
            Self::Fact => 6,
            Self::Acti => 18,
            Self::Appa => 19,
            Self::Armo => 20,
            Self::Book => 21,
            Self::Clot => 22,
            Self::Cont => 23,
            Self::Door => 24,
            Self::Ingr => 25,
            Self::Ligh => 26,
            Self::Misc => 27,
            Self::Stat => 28,
            Self::Weap => 33,
            Self::Ammo => 34,
            Self::Npc => 35,
            Self::Crea => 36,
            Self::Slgm => 38,
            Self::Keym => 39,
            Self::Alch => 40,
            Self::Cell => 48,
            Self::Refr => 49,
            Self::Achr => 50,
            Self::Acre => 51,
            Self::Wrld => 52,
            Self::Info => 58,
            Self::Qust => 59,
            Self::Pack => 61,
            Self::Csty => 62,
            Self::Unknown(v) => v,
        }
    }

    /// Returns the four-character TES4 record tag (or `"UNKN"` for unknown codes).
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Glob => "GLOB",
            Self::Clas => "CLAS",
            Self::Fact => "FACT",
            Self::Acti => "ACTI",
            Self::Appa => "APPA",
            Self::Armo => "ARMO",
            Self::Book => "BOOK",
            Self::Clot => "CLOT",
            Self::Cont => "CONT",
            Self::Door => "DOOR",
            Self::Ingr => "INGR",
            Self::Ligh => "LIGH",
            Self::Misc => "MISC",
            Self::Stat => "STAT",
            Self::Weap => "WEAP",
            Self::Ammo => "AMMO",
            Self::Npc => "NPC_",
            Self::Crea => "CREA",
            Self::Slgm => "SLGM",
            Self::Keym => "KEYM",
            Self::Alch => "ALCH",
            Self::Cell => "CELL",
            Self::Wrld => "WRLD",
            Self::Refr => "REFR",
            Self::Achr => "ACHR",
            Self::Acre => "ACRE",
            Self::Info => "INFO",
            Self::Qust => "QUST",
            Self::Pack => "PACK",
            Self::Csty => "CSTY",
            Self::Unknown(_) => "UNKN",
        }
    }
}

/// Raw ChangeRecord envelope parsed from the `.ess` body
/// `[documented: UESP Tes4Mod:Save_File_Format]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EssChangeRecord {
    pub form_id: u32,
    pub form_type: EssFormType,
    pub raw_type: u8,
    pub flags: u32,
    pub version: u8,
    pub data: Vec<u8>,
}

/// Decoded global variable value (from header globals or `GLOB` change records).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EssGlobalValue {
    pub form_id: u32,
    pub value: f32,
}

/// One decoded stage entry header from a `QUST` change record (`B131`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EssQuestStageEntry {
    pub stage: u8,
    pub flags: u8,
    pub entry_count: u8,
}

/// Decoded value of a quest script local with verified type (`B131`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum EssScriptVarValue {
    Int(i32),
    Float(f64),
    Ref(u32),
}

/// A quest script local carrying explicit slot identity and declared type (`B131`).
///
/// Raw `.ess` `CHANGE_QUST_SCRIPT_VARS` segments have no verified slot mapping in the
/// archived 2006 fixture (`0/16` prefix matches, `16/16` ordinal misses), so the raw
/// decoder leaves `verified_script_vars` empty rather than guessing a slot offset.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EssQuestScriptVar {
    pub slot: u16,
    pub value: EssScriptVarValue,
}

/// Decoded quest state from a `QUST` change record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EssQuestState {
    pub form_id: u32,
    pub flags: u8,
    /// True only when `CHANGE_QUST_FLAGS` was present and decoded without truncation (`B131`).
    #[serde(default)]
    pub has_flags: bool,
    pub current_stage: u8,
    pub completed_stages: Vec<u8>,
    /// All decoded stage entry headers (preserving non-completed and multi-entry records, `B131`).
    #[serde(default)]
    pub stage_entries: Vec<EssQuestStageEntry>,
    /// Legacy sequential ordinals decoded from raw `.ess` `CHANGE_QUST_SCRIPT_VARS` segments.
    /// These do NOT carry verified declared slot identity or type; `ess_convert` treats them
    /// as unresolved (`B131`).
    pub script_vars: Vec<(u16, f64)>,
    /// Quest script locals with verified slot identity and type (`B131`).
    #[serde(default)]
    pub verified_script_vars: Vec<EssQuestScriptVar>,
}

/// Decoded inventory item delta `(item_form_id, count)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EssInventoryItem {
    pub item_form_id: u32,
    pub count: i32,
}

/// Aggregated player snapshot built from the `.ess` header/summary plus player `NPC_` and
/// `ACHR` change records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EssPlayerSnapshot {
    pub form_id: u32,
    pub name: String,
    pub level: u16,
    pub cell_form_id: Option<u32>,
    pub world_form_id: Option<u32>,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub attributes: Option<[u8; 8]>,
    pub skills: Option<[u8; 21]>,
    pub health: Option<f32>,
    pub magicka: Option<f32>,
    pub fatigue: Option<f32>,
    pub known_spells: Vec<u32>,
    pub inventory: Vec<EssInventoryItem>,
    pub factions: Vec<(u32, i8)>,
}

/// Decoded non-player reference delta from a `REFR`, `ACHR`, or `ACRE` change record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EssRefChange {
    pub form_id: u32,
    pub cell_form_id: Option<u32>,
    pub position: Option<[f32; 3]>,
    pub rotation: Option<[f32; 3]>,
    pub scale: Option<f32>,
    pub enabled: Option<bool>,
    pub lock_level: Option<u8>,
    pub inventory: Vec<EssInventoryItem>,
}

/// Category of non-fatal warning emitted while importing an `.ess` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EssWarningCode {
    MissingPlugin,
    UnresolvedFormRef,
    SkippedChangeRecordPayload,
    CommunityLoadOrderShift,
    UnknownFormType,
    UnparsedTrailer,
}

/// Non-fatal diagnostic emitted by [`parse_ess_save`] / [`load_ess`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EssLoadWarning {
    pub code: EssWarningCode,
    pub detail: String,
}

/// Parsed TES4 `.ess` header (file header, save header, thumbnail RGB, and plugin list).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EssHeader {
    pub major_version: u8,
    pub minor_version: u8,
    pub exe_time: EssSystemTime,
    pub header_version: u32,
    pub save_header_size: u32,
    pub save_num: u32,
    pub pc_name: String,
    pub pc_level: u16,
    pub pc_location: String,
    pub game_days: f32,
    pub game_ticks: u32,
    pub game_time: EssSystemTime,
    pub screenshot_size: u32,
    pub screenshot_width: u32,
    pub screenshot_height: u32,
    pub screenshot_rgb: Vec<u8>,
    pub plugins_count: u8,
    pub plugins: Vec<String>,
    /// Byte offset immediately following the plugin list (start of the body directory).
    pub body_offset: usize,
}

/// Summary of an Oblivion `.ess` file combining [`EssHeader`] with body directory offsets
/// and table counts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EssSummary {
    pub header: EssHeader,
    pub form_ids_offset: u32,
    pub world_spaces_offset: Option<u32>,
    pub change_records_count: u32,
    pub next_object_id: u32,
    pub world_id: u32,
    pub world_x: i32,
    pub world_y: i32,
    pub pc_location_cell: u32,
    pub pc_pos: [f32; 3],
    pub global_count: u16,
    pub globals: Vec<EssGlobal>,
    pub form_ids_count: Option<u32>,
    pub world_spaces_count: Option<u32>,
}

impl EssSummary {
    /// Builds a skeleton [`SaveHeader`] tagged as [`SaveGameKind::Oblivion`] from this
    /// `.ess` summary (for the load list / Wave 2 importer bridge).
    ///
    /// Derives the in-game date and hour from `header.game_days` (Oblivion starts on
    /// 3E 433, 27th of Last Seed / month index 7, at `game_days = 1.042` ≈ 1:00 AM
    /// `[documented: UESP Oblivion Mod:Save File Format]`; `[design]` mapping to
    /// `SaveHeader` calendar fields instead of wall-clock `game_time`).
    pub fn to_save_header(&self) -> SaveHeader {
        let mut h = SaveHeader::new(SaveKind::Manual).with_game_kind(SaveGameKind::Oblivion);
        h.play_seconds = f64::from(self.header.game_ticks) / 1000.0;
        let days = if self.header.game_days.is_finite() && self.header.game_days >= 0.0 {
            self.header.game_days
        } else {
            0.0
        };
        let extra_days = (days.floor() as u32).saturating_sub(1);
        let (year, month, day) = oblivion_calendar_from_days(extra_days);
        h.game_year = year;
        h.game_month = month;
        h.game_day = day;
        h.game_hour = (days.fract() * 24.0).clamp(0.0, 23.9999);
        h.game_days_passed = Some(days);
        h.player_name = self.header.pc_name.clone();
        h.level = u32::from(self.header.pc_level).max(1);
        h.location = self.header.pc_location.clone();
        h.place = Place {
            world: (self.world_id != 0).then_some(self.world_id),
            interior: (self.world_id == 0 && self.pc_location_cell != 0)
                .then_some(self.pc_location_cell),
            feet: self.pc_pos,
            heading_deg: 0.0,
            pitch_deg: 0.0,
        };
        h.plugins = self
            .header
            .plugins
            .iter()
            .map(|name| PluginEntry {
                name: name.clone(),
                size: 0,
            })
            .collect();
        h
    }
}

/// Converts whole elapsed Oblivion days after Day 1 (3E 433, 27th of Last Seed / month 7)
/// into `(year, month_0_indexed, day_1_indexed)`.
fn oblivion_calendar_from_days(extra_days: u32) -> (u32, u32, u32) {
    const MONTH_DAYS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut year = 433u32;
    let mut month = 7usize; // Last Seed (August, 0-indexed)
    let mut day = 27u32;
    let mut rem = extra_days;
    while rem > 0 {
        let dim = MONTH_DAYS[month];
        let left_in_month = dim.saturating_sub(day);
        if rem <= left_in_month {
            day += rem;
            break;
        }
        rem -= left_in_month + 1;
        day = 1;
        month += 1;
        if month >= 12 {
            month = 0;
            year = year.saturating_add(1);
        }
    }
    (year, month as u32, day)
}

/// Bounded summary of the TES4 post-global sections between `globals` and change records
/// `[documented: UESP Oblivion Mod:Save File Format]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EssPostGlobals {
    pub death_counts_count: u32,
    pub game_mode_seconds: f32,
    pub processes_size: u16,
    pub spec_event_size: u16,
    pub weather_size: u16,
    pub player_combat_count: u32,
    pub created_count: u32,
    pub quick_keys_size: u16,
    pub reticule_size: u16,
    pub interface_size: u16,
    pub regions_count: u16,
}

/// Full parsed TES4 `.ess` save produced by [`parse_ess_save`] / [`load_ess`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EssLoadedSave {
    pub header: EssHeader,
    pub summary: EssSummary,
    pub save_kind: SaveKind,
    #[serde(default)]
    pub post_globals: EssPostGlobals,
    #[serde(default)]
    pub temp_effects_size: u32,
    pub form_ids: Vec<u32>,
    pub world_spaces: Vec<u32>,
    pub change_records: Vec<EssChangeRecord>,
    pub player: EssPlayerSnapshot,
    pub quests: Vec<EssQuestState>,
    pub globals: Vec<EssGlobalValue>,
    pub ref_changes: Vec<EssRefChange>,
    pub warnings: Vec<EssLoadWarning>,
    pub missing_plugins: Vec<String>,
}

impl EssLoadedSave {
    /// Builds a [`SaveHeader`] tagged as [`SaveGameKind::Oblivion`] populated with the
    /// detected [`SaveKind`] and player state from change records.
    pub fn to_save_header(&self) -> SaveHeader {
        let mut h = self.summary.to_save_header();
        h.kind = self.save_kind;
        h.player_name = self.player.name.clone();
        h.level = u32::from(self.player.level).max(1);
        h.place = Place {
            world: self.player.world_form_id,
            interior: if self.player.world_form_id.is_some() {
                None
            } else {
                self.player.cell_form_id
            },
            feet: self.player.position,
            heading_deg: self.player.rotation[2].to_degrees(),
            pitch_deg: self.player.rotation[0].to_degrees(),
        };
        h
    }

    /// Serializes this imported `.ess` save into the portable JSON representation tagged
    /// with `"format": "nvf.oblivion.ess_import/1"`.
    pub fn to_playable_json(&self) -> serde_json::Value {
        serde_json::json!({
            "format": ESS_IMPORT_FORMAT,
            "save_kind": self.save_kind,
            "header": self.to_save_header(),
            "player": self.player,
            "quests": self.quests,
            "globals": self.globals,
            "ref_changes": self.ref_changes,
            "form_ids_count": self.form_ids.len(),
            "world_spaces": self.world_spaces,
            "change_records_count": self.change_records.len(),
            "plugins": self.header.plugins,
            "missing_plugins": self.missing_plugins,
            "warnings": self.warnings,
        })
    }

    /// Checks this save's plugin list against `installed_plugins` case-insensitively and
    /// returns `MissingPlugin` and `CommunityLoadOrderShift` warnings.
    pub fn check_plugin_compatibility(&self, installed_plugins: &[&str]) -> Vec<EssLoadWarning> {
        check_plugins_compat(&self.header.plugins, installed_plugins).0
    }
}

/// Detects [`SaveKind`] from a classic `.ess` filename.
///
/// - `quicksave.ess` (case-insensitive) => [`SaveKind::Quick`]
/// - `autosave.ess` (case-insensitive) => [`SaveKind::Auto`]
/// - anything else => [`SaveKind::Manual`]
pub fn detect_ess_save_kind(filename: &str) -> SaveKind {
    let path = Path::new(filename);
    let ext_ok = path
        .extension()
        .and_then(|e| e.to_str())
        .is_none_or(|e| e.eq_ignore_ascii_case(ESS_EXTENSION));
    if !ext_ok {
        return SaveKind::Manual;
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename);
    if stem.eq_ignore_ascii_case(QUICK_NAME) {
        SaveKind::Quick
    } else if stem.eq_ignore_ascii_case(AUTO_NAME) {
        SaveKind::Auto
    } else {
        SaveKind::Manual
    }
}

fn push_warning(warnings: &mut Vec<EssLoadWarning>, code: EssWarningCode, detail: String) {
    if warnings.len() < MAX_WARNINGS {
        warnings.push(EssLoadWarning { code, detail });
    }
}

fn check_plugins_compat(
    save_plugins: &[String],
    installed_plugins: &[&str],
) -> (Vec<EssLoadWarning>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut missing = Vec::new();
    let mut seen_missing = HashSet::new();

    for (save_idx, plugin) in save_plugins.iter().enumerate() {
        let installed_idx = installed_plugins
            .iter()
            .position(|inst| inst.eq_ignore_ascii_case(plugin));
        match installed_idx {
            None => {
                if seen_missing.insert(plugin.to_ascii_lowercase()) {
                    missing.push(plugin.clone());
                }
                push_warning(
                    &mut warnings,
                    EssWarningCode::MissingPlugin,
                    format!("plugin \"{plugin}\" (load index {save_idx}) is not installed"),
                );
            }
            Some(inst_idx) if inst_idx != save_idx => {
                push_warning(
                    &mut warnings,
                    EssWarningCode::CommunityLoadOrderShift,
                    format!(
                        "plugin \"{plugin}\" shifted from load index {save_idx} to {inst_idx}"
                    ),
                );
            }
            Some(_) => {}
        }
    }

    (warnings, missing)
}

/// Bounds-checked little-endian cursor over an immutable byte slice.
struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8], pos: usize) -> Self {
        Self { bytes, pos }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], EssError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(EssError::Overflow("cursor position"))?;
        if end > self.bytes.len() {
            return Err(EssError::Truncated {
                offset: self.pos,
                needed: n,
                available: self.remaining(),
            });
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, EssError> {
        Ok(self.take(1)?[0])
    }

    fn i8(&mut self) -> Result<i8, EssError> {
        Ok(i8::from_le_bytes([self.u8()?]))
    }

    fn u16(&mut self) -> Result<u16, EssError> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    fn u32(&mut self) -> Result<u32, EssError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn i32(&mut self) -> Result<i32, EssError> {
        let s = self.take(4)?;
        Ok(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn f32(&mut self) -> Result<f32, EssError> {
        Ok(f32::from_bits(self.u32()?))
    }

    fn vec3(&mut self) -> Result<[f32; 3], EssError> {
        Ok([self.f32()?, self.f32()?, self.f32()?])
    }

    fn system_time(&mut self) -> Result<EssSystemTime, EssError> {
        let s = self.take(SYSTEMTIME_BYTES)?;
        let mut buf = [0u8; SYSTEMTIME_BYTES];
        buf.copy_from_slice(s);
        Ok(EssSystemTime::from_le_bytes(buf))
    }

    /// Reads a TES4 `.ess` `bstring`: `u8` length followed by that many Windows-1252 bytes.
    /// Any trailing NUL inside the byte slice is stripped via `cp1252::decode_z`.
    fn bstring(&mut self) -> Result<String, EssError> {
        let len = usize::from(self.u8()?);
        let raw = self.take(len)?;
        Ok(fnv_util::cp1252::decode_z(raw))
    }
}

/// Parses the header (file header, save header, thumbnail RGB, and plugin list) of a
/// classic TES4 Oblivion `.ess` file from bytes.
pub fn parse_ess_header(bytes: &[u8]) -> Result<EssHeader, EssError> {
    let mut cur = Cursor::new(bytes, 0);

    let magic = cur.take(ESS_MAGIC.len())?;
    if magic != ESS_MAGIC {
        return Err(EssError::BadMagic);
    }
    let major_version = cur.u8()?;
    let minor_version = cur.u8()?;
    let exe_time = cur.system_time()?;

    let header_version = cur.u32()?;
    let save_header_size = cur.u32()?;
    let save_header_start = cur.pos;
    let save_header_end = save_header_start
        .checked_add(
            usize::try_from(save_header_size)
                .map_err(|_| EssError::Overflow("save_header_size"))?,
        )
        .ok_or(EssError::Overflow("save_header_end"))?;
    if save_header_end > bytes.len() {
        return Err(EssError::InvalidHeaderSize {
            save_header_size,
            parsed: 0,
            available: bytes.len().saturating_sub(save_header_start),
        });
    }

    let save_num = cur.u32()?;
    let pc_name = cur.bstring()?;
    let pc_level = cur.u16()?;
    let pc_location = cur.bstring()?;
    let game_days = cur.f32()?;
    let game_ticks = cur.u32()?;
    let game_time = cur.system_time()?;

    let screenshot_size = cur.u32()?;
    let screenshot_width = cur.u32()?;
    let screenshot_height = cur.u32()?;

    if screenshot_width > MAX_SCREENSHOT_DIM || screenshot_height > MAX_SCREENSHOT_DIM {
        return Err(EssError::InvalidScreenshot(format!(
            "dimensions {screenshot_width}x{screenshot_height} exceed {MAX_SCREENSHOT_DIM}"
        )));
    }
    let pixel_count = usize::try_from(screenshot_width)
        .ok()
        .and_then(|w| usize::try_from(screenshot_height).ok().and_then(|h| w.checked_mul(h)))
        .ok_or(EssError::Overflow("screenshot pixel count"))?;
    let rgb_len = pixel_count
        .checked_mul(3)
        .ok_or(EssError::Overflow("screenshot RGB byte count"))?;
    if rgb_len > MAX_SCREENSHOT_BYTES {
        return Err(EssError::InvalidScreenshot(format!(
            "RGB payload {rgb_len} bytes exceeds {MAX_SCREENSHOT_BYTES}-byte limit"
        )));
    }
    let expected_ss_size = 8usize
        .checked_add(rgb_len)
        .ok_or(EssError::Overflow("screenshot_size"))?;
    if usize::try_from(screenshot_size).ok() != Some(expected_ss_size) {
        return Err(EssError::InvalidScreenshot(format!(
            "screenshot_size {screenshot_size} does not match 8 + 3*{screenshot_width}*{screenshot_height} = {expected_ss_size}"
        )));
    }
    let screenshot_rgb = cur.take(rgb_len)?.to_vec();

    let parsed_header_bytes = cur.pos.saturating_sub(save_header_start);
    if cur.pos > save_header_end {
        return Err(EssError::InvalidHeaderSize {
            save_header_size,
            parsed: parsed_header_bytes,
            available: bytes.len().saturating_sub(save_header_start),
        });
    }
    // Respect any trailing reserved bytes included in `save_header_size`.
    cur.pos = save_header_end;

    let plugins_count = cur.u8()?;
    let mut plugins = Vec::with_capacity(usize::from(plugins_count));
    for _ in 0..plugins_count {
        plugins.push(cur.bstring()?);
    }

    Ok(EssHeader {
        major_version,
        minor_version,
        exe_time,
        header_version,
        save_header_size,
        save_num,
        pc_name,
        pc_level,
        pc_location,
        game_days,
        game_ticks,
        game_time,
        screenshot_size,
        screenshot_width,
        screenshot_height,
        screenshot_rgb,
        plugins_count,
        plugins,
        body_offset: cur.pos,
    })
}

fn parse_ess_summary_with_offset(bytes: &[u8]) -> Result<(EssSummary, usize), EssError> {
    let header = parse_ess_header(bytes)?;
    let mut cur = Cursor::new(bytes, header.body_offset);

    let form_ids_offset = cur.u32()?;
    let change_records_count = cur.u32()?;
    let next_object_id = cur.u32()?;
    let world_id = cur.u32()?;
    let world_x = cur.i32()?;
    let world_y = cur.i32()?;
    let pc_location_cell = cur.u32()?;
    let pc_pos = cur.vec3()?;

    let global_count = cur.u16()?;
    let globals_bytes = usize::from(global_count)
        .checked_mul(8)
        .ok_or(EssError::Overflow("globals table size"))?;
    if globals_bytes > cur.remaining() {
        return Err(EssError::CountOutOfBounds {
            table: "globals",
            count: u64::from(global_count),
            remaining: cur.remaining(),
            stride: 8,
        });
    }
    let mut globals = Vec::with_capacity(usize::from(global_count));
    for _ in 0..global_count {
        let iref = cur.u32()?;
        let value = cur.f32()?;
        globals.push(EssGlobal { iref, value });
    }
    let after_globals = cur.pos;

    let (form_ids_count, world_spaces_offset, world_spaces_count) = if form_ids_offset == 0 {
        (None, None, None)
    } else {
        let fi_off = usize::try_from(form_ids_offset)
            .map_err(|_| EssError::Overflow("form_ids_offset"))?;
        if fi_off < cur.pos || fi_off >= bytes.len() {
            return Err(EssError::InvalidOffset {
                table: "form_ids",
                offset: fi_off,
                file_len: bytes.len(),
            });
        }
        let mut tcur = Cursor::new(bytes, fi_off);
        let fi_count = tcur.u32()?;
        let fi_bytes = usize::try_from(fi_count)
            .ok()
            .and_then(|n| n.checked_mul(4))
            .ok_or(EssError::Overflow("form_ids table size"))?;
        if fi_bytes > tcur.remaining() {
            return Err(EssError::CountOutOfBounds {
                table: "form_ids",
                count: u64::from(fi_count),
                remaining: tcur.remaining(),
                stride: 4,
            });
        }
        let _ = tcur.take(fi_bytes)?;

        let ws_off_usize = tcur.pos;
        let ws_off = u32::try_from(ws_off_usize).ok();
        let ws_count = tcur.u32()?;
        let ws_bytes = usize::try_from(ws_count)
            .ok()
            .and_then(|n| n.checked_mul(4))
            .ok_or(EssError::Overflow("world_spaces table size"))?;
        if ws_bytes > tcur.remaining() {
            return Err(EssError::CountOutOfBounds {
                table: "world_spaces",
                count: u64::from(ws_count),
                remaining: tcur.remaining(),
                stride: 4,
            });
        }
        (Some(fi_count), ws_off, Some(ws_count))
    };

    Ok((
        EssSummary {
            header,
            form_ids_offset,
            world_spaces_offset,
            change_records_count,
            next_object_id,
            world_id,
            world_x,
            world_y,
            pc_location_cell,
            pc_pos,
            global_count,
            globals,
            form_ids_count,
            world_spaces_count,
        },
        after_globals,
    ))
}

/// Parses the header plus the body directory offsets, globals, and table counts of a
/// classic TES4 Oblivion `.ess` file from bytes.
pub fn parse_ess_summary(bytes: &[u8]) -> Result<EssSummary, EssError> {
    parse_ess_summary_with_offset(bytes).map(|(summary, _)| summary)
}

fn read_u32_table(
    cur: &mut Cursor<'_>,
    table: &'static str,
    cap: usize,
) -> Result<Vec<u32>, EssError> {
    let count = cur.u32()?;
    let count_usize =
        usize::try_from(count).map_err(|_| EssError::Overflow(table))?;
    if count_usize > cap {
        return Err(EssError::CountExceedsCap {
            table,
            count: u64::from(count),
            cap,
        });
    }
    let byte_len = count_usize
        .checked_mul(4)
        .ok_or(EssError::Overflow(table))?;
    if byte_len > cur.remaining() {
        return Err(EssError::CountOutOfBounds {
            table,
            count: u64::from(count),
            remaining: cur.remaining(),
            stride: 4,
        });
    }
    let mut out = Vec::with_capacity(count_usize);
    for _ in 0..count_usize {
        out.push(cur.u32()?);
    }
    Ok(out)
}

fn parse_change_records(
    slice: &[u8],
    expected_count: u32,
) -> Result<(Vec<EssChangeRecord>, usize), EssError> {
    let count = usize::try_from(expected_count)
        .map_err(|_| EssError::Overflow("change_records_count"))?;
    if count > MAX_CHANGE_RECORDS {
        return Err(EssError::CountExceedsCap {
            table: "change_records",
            count: u64::from(expected_count),
            cap: MAX_CHANGE_RECORDS,
        });
    }
    // Minimum ChangeRecord envelope size is 12 bytes (4 form_id + 1 type + 4 flags + 1 ver + 2 size).
    let min_bytes = count
        .checked_mul(12)
        .ok_or(EssError::Overflow("change_records minimum size"))?;
    if min_bytes > slice.len() {
        return Err(EssError::CountOutOfBounds {
            table: "change_records",
            count: u64::from(expected_count),
            remaining: slice.len(),
            stride: 12,
        });
    }

    let mut cur = Cursor::new(slice, 0);
    let mut records = Vec::with_capacity(count);
    for index in 0..count {
        let form_id = cur.u32()?;
        let raw_type = cur.u8()?;
        let flags = cur.u32()?;
        let version = cur.u8()?;
        // TES4 `.ess` change record `dataSize` is always `u16` (`0x4000_0000` is the
        // zero-size `Enabled/Disabled` flag on REFR/ACHR/ACRE, not an extended length)
        // [documented: UESP Oblivion Mod:Save File Format].
        let data_size = usize::from(cur.u16()?);
        if data_size > MAX_RECORD_DATA_BYTES {
            return Err(EssError::RecordTooLarge {
                index,
                size: data_size,
            });
        }
        let data = cur.take(data_size)?.to_vec();
        records.push(EssChangeRecord {
            form_id,
            form_type: EssFormType::from_raw(raw_type),
            raw_type,
            flags,
            version,
            data,
        });
    }
    Ok((records, cur.pos))
}

fn resolve_ref_warn(
    iref: u32,
    form_ids: &[u32],
    context: &str,
    warnings: &mut Vec<EssLoadWarning>,
) -> Option<u32> {
    let (resolved, fallback_or_missing) = resolve_iref_tolerant(iref, form_ids);
    if fallback_or_missing {
        let detail = match resolved {
            Some(raw) => format!("{context}: iref {iref:#010X} treated as raw FormID {raw:#010X}"),
            None => format!("{context}: iref {iref:#010X} unresolved against {} form_ids", form_ids.len()),
        };
        push_warning(warnings, EssWarningCode::UnresolvedFormRef, detail);
    }
    resolved
}

fn decode_quest_record(
    form_id: u32,
    record: &EssChangeRecord,
    warnings: &mut Vec<EssLoadWarning>,
) -> EssQuestState {
    let empty_state = || EssQuestState {
        form_id,
        flags: 0,
        has_flags: false,
        current_stage: 0,
        completed_stages: Vec::new(),
        stage_entries: Vec::new(),
        script_vars: Vec::new(),
        verified_script_vars: Vec::new(),
    };
    let mut state = empty_state();
    let mut cur = Cursor::new(&record.data, 0);

    if record.flags & CHANGE_FORM_FLAGS != 0 && cur.u32().is_err() {
        push_warning(
            warnings,
            EssWarningCode::SkippedChangeRecordPayload,
            format!("QUST {form_id:#010X}: truncated form flags"),
        );
        return empty_state();
    }
    if record.flags & CHANGE_QUST_FLAGS != 0 {
        match cur.u8() {
            Ok(qflags) => {
                state.flags = qflags;
                state.has_flags = true;
            }
            Err(_) => {
                push_warning(
                    warnings,
                    EssWarningCode::SkippedChangeRecordPayload,
                    format!("QUST {form_id:#010X}: truncated quest flags"),
                );
                return empty_state();
            }
        }
    }
    // UESP Save File Format/QUST wire order: Quest Flags (bit 2), Quest Stages (bit 28), Quest Script (bit 27).
    if record.flags & CHANGE_QUST_STAGES != 0 {
        let Ok(stage_num) = cur.u8() else {
            push_warning(
                warnings,
                EssWarningCode::SkippedChangeRecordPayload,
                format!("QUST {form_id:#010X}: truncated stage count"),
            );
            return empty_state();
        };
        let count_usize = usize::from(stage_num);
        state.completed_stages = Vec::with_capacity(count_usize);
        state.stage_entries = Vec::with_capacity(count_usize);
        for _ in 0..count_usize {
            let (Ok(stage_idx), Ok(stage_flag), Ok(entry_num)) = (cur.u8(), cur.u8(), cur.u8()) else {
                push_warning(
                    warnings,
                    EssWarningCode::SkippedChangeRecordPayload,
                    format!("QUST {form_id:#010X}: truncated stage entry header"),
                );
                return empty_state();
            };
            let skip = usize::from(entry_num) * 5;
            if cur.take(skip).is_err() {
                push_warning(
                    warnings,
                    EssWarningCode::SkippedChangeRecordPayload,
                    format!("QUST {form_id:#010X}: truncated stage entry dates"),
                );
                return empty_state();
            }
            state.stage_entries.push(EssQuestStageEntry {
                stage: stage_idx,
                flags: stage_flag,
                entry_count: entry_num,
            });
            if stage_flag & 0x01 != 0 {
                state.completed_stages.push(stage_idx);
                state.current_stage = state.current_stage.max(stage_idx);
            }
        }
    }
    if record.flags & CHANGE_QUST_SCRIPT_VARS != 0 {
        // UESP QUST Script: `u16 dataNum` + `u8` + variable 12-byte segments.
        // Validate the declared count AND full byte payload BEFORE applying any
        // mutation so over-limit or truncated records are rejected atomically (`B131`).
        let (Ok(count), Ok(_pad)) = (cur.u16(), cur.u8()) else {
            push_warning(
                warnings,
                EssWarningCode::SkippedChangeRecordPayload,
                format!("QUST {form_id:#010X}: truncated script variable header"),
            );
            return empty_state();
        };
        let count_usize = usize::from(count);
        if count_usize > MAX_QUEST_SCRIPT_VARS {
            push_warning(
                warnings,
                EssWarningCode::SkippedChangeRecordPayload,
                format!(
                    "QUST {form_id:#010X}: script variable count {count} exceeds limit {MAX_QUEST_SCRIPT_VARS}"
                ),
            );
            return empty_state();
        }
        let needed = count_usize.checked_mul(12);
        if needed.is_none_or(|n| n > cur.remaining()) {
            push_warning(
                warnings,
                EssWarningCode::SkippedChangeRecordPayload,
                format!("QUST {form_id:#010X}: truncated script variable payload"),
            );
            return empty_state();
        }
        for i in 0..count_usize {
            let Ok(seg) = cur.take(12) else {
                push_warning(
                    warnings,
                    EssWarningCode::SkippedChangeRecordPayload,
                    format!("QUST {form_id:#010X}: truncated script variable entry"),
                );
                return empty_state();
            };
            let val = f64::from_le_bytes([seg[4], seg[5], seg[6], seg[7], seg[8], seg[9], seg[10], seg[11]]);
            if val.is_finite() {
                state.script_vars.push((i as u16, val));
            }
        }
    }

    state
}

fn decode_inventory(
    cur: &mut Cursor<'_>,
    form_ids: &[u32],
    context: &str,
    warnings: &mut Vec<EssLoadWarning>,
) -> Option<Vec<EssInventoryItem>> {
    let count = cur.u16().ok()?;
    let count_usize = usize::from(count);
    let needed = count_usize.checked_mul(8)?;
    if count_usize > MAX_INVENTORY_ITEMS || needed > cur.remaining() {
        push_warning(
            warnings,
            EssWarningCode::SkippedChangeRecordPayload,
            format!("{context}: inventory count {count} out of bounds"),
        );
        return None;
    }
    let mut items = Vec::with_capacity(count_usize);
    for _ in 0..count_usize {
        let (Ok(item_iref), Ok(item_count)) = (cur.u32(), cur.i32()) else {
            push_warning(
                warnings,
                EssWarningCode::SkippedChangeRecordPayload,
                format!("{context}: truncated inventory entry"),
            );
            return Some(items);
        };
        if let Some(item_form_id) = resolve_ref_warn(item_iref, form_ids, context, warnings) {
            items.push(EssInventoryItem {
                item_form_id,
                count: item_count,
            });
        }
    }
    Some(items)
}

fn decode_factions(
    cur: &mut Cursor<'_>,
    form_ids: &[u32],
    context: &str,
    warnings: &mut Vec<EssLoadWarning>,
) -> Option<Vec<(u32, i8)>> {
    let count = cur.u16().ok()?;
    let count_usize = usize::from(count);
    let needed = count_usize.checked_mul(5)?;
    if count_usize > MAX_FACTIONS_PER_ACTOR || needed > cur.remaining() {
        push_warning(
            warnings,
            EssWarningCode::SkippedChangeRecordPayload,
            format!("{context}: faction count {count} out of bounds"),
        );
        return None;
    }
    let mut factions = Vec::with_capacity(count_usize);
    for _ in 0..count_usize {
        let (Ok(fac_iref), Ok(rank)) = (cur.u32(), cur.i8()) else {
            push_warning(
                warnings,
                EssWarningCode::SkippedChangeRecordPayload,
                format!("{context}: truncated faction entry"),
            );
            return Some(factions);
        };
        if let Some(fac_id) = resolve_ref_warn(fac_iref, form_ids, context, warnings) {
            factions.push((fac_id, rank));
        }
    }
    Some(factions)
}

fn apply_player_base_record(
    player: &mut EssPlayerSnapshot,
    record: &EssChangeRecord,
    form_ids: &[u32],
    warnings: &mut Vec<EssLoadWarning>,
) {
    let mut cur = Cursor::new(&record.data, 0);
    let ctx = "player NPC_";

    // Exact UESP Save File Format/NPC wire order:
    // 1. Form Flags (bit 0, 4B) -> 2. Base Attributes (bit 3, 8B) -> 3. Base Data ACBS (bit 4, 16B) ->
    // 4. Factions (bit 6) -> 5. Spell List (bit 5) -> 6. AI Data (bit 8, 4B) -> 7. Base Health (bit 2, 4B u32) ->
    // 8. Base Modifiers (bit 28) -> 9. Full Name (bit 7) -> 10. Skills (bit 9, 21B) -> 11. Combat Style (bit 10, 4B).
    if record.flags & CHANGE_FORM_FLAGS != 0 && cur.u32().is_err() {
        push_warning(
            warnings,
            EssWarningCode::SkippedChangeRecordPayload,
            format!("{ctx}: truncated form flags"),
        );
        return;
    }
    if record.flags & CHANGE_ACTOR_BASE_ATTRIBUTES != 0 {
        match cur.take(8) {
            Ok(slice) => {
                let mut attrs = [0u8; 8];
                attrs.copy_from_slice(slice);
                player.attributes = Some(attrs);
            }
            Err(_) => {
                push_warning(
                    warnings,
                    EssWarningCode::SkippedChangeRecordPayload,
                    format!("{ctx}: truncated attributes"),
                );
                return;
            }
        }
    }
    if record.flags & CHANGE_ACTOR_BASE_DATA != 0 {
        // 16-byte TES4 ACBS: flags(u32), baseMagicka(u16), baseFatigue(u16), barterGold(u16), level(i16), calcMin(u16), calcMax(u16)
        match (cur.u32(), cur.u16(), cur.u16(), cur.u16(), cur.u16(), cur.u16(), cur.u16()) {
            (Ok(_flags), Ok(magicka), Ok(fatigue), Ok(_barter), Ok(level_raw), Ok(_cmin), Ok(_cmax)) => {
                let level = level_raw as i16;
                if level > 0 {
                    player.level = level as u16;
                }
                player.magicka = Some(f32::from(magicka));
                player.fatigue = Some(f32::from(fatigue));
            }
            _ => {
                push_warning(
                    warnings,
                    EssWarningCode::SkippedChangeRecordPayload,
                    format!("{ctx}: truncated ACBS base data"),
                );
                return;
            }
        }
    }
    if record.flags & CHANGE_ACTOR_BASE_FACTION != 0 {
        match decode_factions(&mut cur, form_ids, ctx, warnings) {
            Some(facs) => player.factions.extend(facs),
            None => return,
        }
    }
    if record.flags & CHANGE_ACTOR_BASE_SPELLLIST != 0 {
        let Ok(count) = cur.u16() else {
            push_warning(
                warnings,
                EssWarningCode::SkippedChangeRecordPayload,
                format!("{ctx}: truncated spell count"),
            );
            return;
        };
        let count_usize = usize::from(count);
        let needed = count_usize.checked_mul(4);
        if count_usize > MAX_SPELLS_PER_ACTOR || needed.is_none_or(|n| n > cur.remaining()) {
            push_warning(
                warnings,
                EssWarningCode::SkippedChangeRecordPayload,
                format!("{ctx}: spell count {count} out of bounds"),
            );
            return;
        }
        for _ in 0..count_usize {
            let Ok(spell_iref) = cur.u32() else {
                break;
            };
            if let Some(spell_id) = resolve_ref_warn(spell_iref, form_ids, ctx, warnings) {
                player.known_spells.push(spell_id);
            }
        }
    }
    if record.flags & CHANGE_ACTOR_BASE_AIDATA != 0 && cur.take(4).is_err() {
        push_warning(
            warnings,
            EssWarningCode::SkippedChangeRecordPayload,
            format!("{ctx}: truncated AI data"),
        );
        return;
    }
    if record.flags & CHANGE_ACTOR_BASE_HEALTH != 0 {
        match cur.u32() {
            Ok(base_hp) => player.health = Some(base_hp as f32),
            Err(_) => {
                push_warning(
                    warnings,
                    EssWarningCode::SkippedChangeRecordPayload,
                    format!("{ctx}: truncated base health"),
                );
                return;
            }
        }
    }
    if record.flags & CHANGE_ACTOR_BASE_MODIFIERS != 0 {
        let Ok(mod_count) = cur.u16() else {
            push_warning(
                warnings,
                EssWarningCode::SkippedChangeRecordPayload,
                format!("{ctx}: truncated base modifiers count"),
            );
            return;
        };
        let needed = usize::from(mod_count) * 5;
        if cur.take(needed).is_err() {
            push_warning(
                warnings,
                EssWarningCode::SkippedChangeRecordPayload,
                format!("{ctx}: truncated base modifiers"),
            );
            return;
        }
    }
    if record.flags & CHANGE_ACTOR_BASE_FULLNAME != 0 {
        match cur.bstring() {
            Ok(name) => {
                if !name.is_empty() {
                    player.name = name;
                }
            }
            Err(_) => {
                push_warning(
                    warnings,
                    EssWarningCode::SkippedChangeRecordPayload,
                    format!("{ctx}: truncated full name"),
                );
                return;
            }
        }
    }
    if record.flags & CHANGE_ACTOR_BASE_SKILL != 0 {
        match cur.take(21) {
            Ok(slice) => {
                let mut skills = [0u8; 21];
                skills.copy_from_slice(slice);
                player.skills = Some(skills);
            }
            Err(_) => {
                push_warning(
                    warnings,
                    EssWarningCode::SkippedChangeRecordPayload,
                    format!("{ctx}: truncated skills"),
                );
            }
        }
    }
}

fn decode_ref_change(
    form_id: u32,
    record: &EssChangeRecord,
    form_ids: &[u32],
    warnings: &mut Vec<EssLoadWarning>,
) -> (EssRefChange, Vec<(u32, i8)>) {
    let mut change = EssRefChange {
        form_id,
        cell_form_id: None,
        position: None,
        rotation: None,
        scale: None,
        enabled: None,
        lock_level: None,
        inventory: Vec::new(),
    };
    let mut factions = Vec::new();
    let mut cur = Cursor::new(&record.data, 0);
    let ctx = format!("{} {form_id:#010X}", record.form_type.tag());

    // Exact UESP Save File Format/REFR & ACHR wire order:
    // 1. Cell Changed (bit 31, 16B) -> 2. Created (bit 1, 36B) | Moved (bit 2, 28B) | HavokMoved (bit 3, 28B) ->
    // 3. Oblivion Flag (bit 23, 4B if none of 1/2/3) -> 6. Form Flags (bit 0, 4B) -> 7. Inventory (bit 27) ->
    // 10. Properties (lock 0x31) -> 30. Scale (bit 4, final 4B f32); Enabled/Disabled (bit 30) is 0 bytes!
    let mut has_pos_block = false;
    if record.flags & CHANGE_REFR_CELL_CHANGED != 0 && cur.take(16).is_err() {
        push_warning(
            warnings,
            EssWarningCode::SkippedChangeRecordPayload,
            format!("{ctx}: truncated cell changed header"),
        );
        return (change, factions);
    }
    if record.flags & CHANGE_REFR_CREATED != 0 {
        has_pos_block = true;
        match (cur.u32(), cur.u32(), cur.u32(), cur.vec3(), cur.vec3()) {
            (Ok(_cflags), Ok(_base_iref), Ok(cell_iref), Ok(pos), Ok(rot)) => {
                change.cell_form_id = resolve_ref_warn(cell_iref, form_ids, &ctx, warnings);
                change.position = Some(pos);
                change.rotation = Some(rot);
            }
            _ => {
                push_warning(
                    warnings,
                    EssWarningCode::SkippedChangeRecordPayload,
                    format!("{ctx}: truncated created block"),
                );
                return (change, factions);
            }
        }
    } else if record.flags & (CHANGE_REFR_MOVE | CHANGE_REFR_HAVOK_MOVED) != 0 {
        has_pos_block = true;
        match (cur.u32(), cur.vec3(), cur.vec3()) {
            (Ok(cell_iref), Ok(pos), Ok(rot)) => {
                change.cell_form_id = resolve_ref_warn(cell_iref, form_ids, &ctx, warnings);
                change.position = Some(pos);
                change.rotation = Some(rot);
            }
            _ => {
                push_warning(
                    warnings,
                    EssWarningCode::SkippedChangeRecordPayload,
                    format!("{ctx}: truncated move block"),
                );
                return (change, factions);
            }
        }
    }
    if !has_pos_block && record.flags & CHANGE_REFR_OBLIVION_FLAG != 0 && cur.u32().is_err() {
        push_warning(
            warnings,
            EssWarningCode::SkippedChangeRecordPayload,
            format!("{ctx}: truncated oblivion flag"),
        );
        return (change, factions);
    }
    if record.flags & CHANGE_FORM_FLAGS != 0 && cur.u32().is_err() {
        push_warning(
            warnings,
            EssWarningCode::SkippedChangeRecordPayload,
            format!("{ctx}: truncated form flags"),
        );
        return (change, factions);
    }
    if record.flags & CHANGE_REFR_INVENTORY != 0 {
        match decode_inventory(&mut cur, form_ids, &ctx, warnings) {
            Some(items) => change.inventory = items,
            None => return (change, factions),
        }
    }
    if record.flags & CHANGE_REFR_LOCK != 0 && cur.remaining() >= 3 {
        // Scan Properties (`u16 prop_count`) for `0x31` `ExtraLock` (`u8 lock_level + u32 key_iref + u8 flags`).
        if let Ok(prop_count) = cur.u16() {
            for _ in 0..prop_count {
                let Ok(tag) = cur.u8() else { break };
                match tag {
                    0x31 => {
                        if let Ok(lock) = cur.u8() {
                            change.lock_level = Some(lock);
                        }
                        let _ = cur.take(5);
                        break;
                    }
                    0x27 | 0x3D | 0x52 => { let _ = cur.take(4); }
                    0x33 => { let _ = cur.take(1); }
                    0x35 => {}
                    0x32 => { let _ = cur.take(28); }
                    0x3E => { let _ = cur.take(16); }
                    _ => break,
                }
            }
        }
    }
    if record.flags & CHANGE_REFR_SCALE != 0 && record.data.len() >= 4 {
        // UESP REFR/ACHR spec: Scale (`f32`) sits at the final 4 bytes of the record.
        let tail = &record.data[record.data.len() - 4..];
        let s = f32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]);
        if s.is_finite() && s > 0.0 {
            change.scale = Some(s);
        }
    }
    // Bit 30 (`CHANGE_REFR_ENABLED`) is a zero-byte toggle flag in UESP v125 — consumes 0 bytes!
    if record.flags & CHANGE_REFR_ENABLED != 0 {
        change.enabled = Some(true);
    }
    let _ = &mut factions;

    (change, factions)
}

/// Parses the bounded TES4 post-global sections between `globals` and `records[0]`
/// `[documented: UESP Oblivion Mod:Save File Format]`:
/// `tesClassSize` (death counts + `gameModeSeconds`), `processes`, `specEvent`, `weather`,
/// `playerCombatCount`, `createdData`, `quickKeys`, `reticule`, `interface`, and `regions`.
fn parse_post_globals(slice: &[u8]) -> Result<(EssPostGlobals, usize), EssError> {
    let mut cur = Cursor::new(slice, 0);
    let mut out = EssPostGlobals::default();

    // tesClassSize: numDeathCounts (u32) + deathCounts (iref u32, count u16) + gameModeSeconds (f32)
    let tes_class_size = usize::from(cur.u16()?);
    let tc_bytes = cur.take(tes_class_size)?;
    if tes_class_size >= 8 {
        let mut tc = Cursor::new(tc_bytes, 0);
        let num_deaths = tc.u32()?;
        let num_deaths_usize =
            usize::try_from(num_deaths).map_err(|_| EssError::Overflow("death_counts"))?;
        if num_deaths_usize > MAX_DEATH_COUNTS {
            return Err(EssError::CountExceedsCap {
                table: "death_counts",
                count: u64::from(num_deaths),
                cap: MAX_DEATH_COUNTS,
            });
        }
        let needed = num_deaths_usize
            .checked_mul(6)
            .and_then(|n| n.checked_add(4))
            .ok_or(EssError::Overflow("death_counts size"))?;
        if needed > tc.remaining() {
            return Err(EssError::CountOutOfBounds {
                table: "death_counts",
                count: u64::from(num_deaths),
                remaining: tc.remaining(),
                stride: 6,
            });
        }
        let _ = tc.take(num_deaths_usize * 6)?;
        out.death_counts_count = num_deaths;
        out.game_mode_seconds = tc.f32()?;
    }

    // processes, specEvent, weather (each u16 size + raw bytes)
    out.processes_size = cur.u16()?;
    let _ = cur.take(usize::from(out.processes_size))?;
    out.spec_event_size = cur.u16()?;
    let _ = cur.take(usize::from(out.spec_event_size))?;
    out.weather_size = cur.u16()?;
    let _ = cur.take(usize::from(out.weather_size))?;

    // playerCombatCount (u32)
    out.player_combat_count = cur.u32()?;

    // createdNum (u32) + TES4 mod records (20-byte header + u32 dataSize at offset 4)
    let created_num = cur.u32()?;
    let created_usize =
        usize::try_from(created_num).map_err(|_| EssError::Overflow("created_records"))?;
    if created_usize > MAX_CREATED_RECORDS {
        return Err(EssError::CountExceedsCap {
            table: "created_records",
            count: u64::from(created_num),
            cap: MAX_CREATED_RECORDS,
        });
    }
    let min_created = created_usize
        .checked_mul(TES4_MOD_RECORD_HEADER_BYTES)
        .ok_or(EssError::Overflow("created_records minimum size"))?;
    if min_created > cur.remaining() {
        return Err(EssError::CountOutOfBounds {
            table: "created_records",
            count: u64::from(created_num),
            remaining: cur.remaining(),
            stride: TES4_MOD_RECORD_HEADER_BYTES,
        });
    }
    for index in 0..created_usize {
        let hdr = cur.take(TES4_MOD_RECORD_HEADER_BYTES)?;
        let data_size = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        if data_size > MAX_RECORD_DATA_BYTES {
            return Err(EssError::RecordTooLarge {
                index,
                size: data_size,
            });
        }
        let _ = cur.take(data_size)?;
    }
    out.created_count = created_num;

    // quickKeys, reticule, interface (each u16 size + raw bytes)
    out.quick_keys_size = cur.u16()?;
    let _ = cur.take(usize::from(out.quick_keys_size))?;
    out.reticule_size = cur.u16()?;
    let _ = cur.take(usize::from(out.reticule_size))?;
    out.interface_size = cur.u16()?;
    let _ = cur.take(usize::from(out.interface_size))?;

    // regionsSize (u16) -> regionsNum (u16) + regions (iref u32 + unknown6 u32)
    let regions_size = usize::from(cur.u16()?);
    let rg_bytes = cur.take(regions_size)?;
    if regions_size >= 2 {
        let mut rg = Cursor::new(rg_bytes, 0);
        let regions_num = rg.u16()?;
        let regions_usize = usize::from(regions_num);
        if regions_usize > MAX_REGIONS {
            return Err(EssError::CountExceedsCap {
                table: "regions",
                count: u64::from(regions_num),
                cap: MAX_REGIONS,
            });
        }
        let needed = regions_usize
            .checked_mul(8)
            .ok_or(EssError::Overflow("regions size"))?;
        if needed > rg.remaining() {
            return Err(EssError::CountOutOfBounds {
                table: "regions",
                count: u64::from(regions_num),
                remaining: rg.remaining(),
                stride: 8,
            });
        }
        out.regions_count = regions_num;
    }

    Ok((out, cur.pos))
}

/// Parses a complete TES4 Oblivion `.ess` save from bytes, resolving embedded `iref`s
/// against `form_ids`, keeping change-record header FormIDs distinct from irefs,
/// decoding post-global sections and supported ChangeRecord payloads, and validating
/// plugin compatibility against `installed_plugins` (case-insensitively).
pub fn parse_ess_save(
    bytes: &[u8],
    filename: Option<&str>,
    installed_plugins: &[&str],
) -> Result<EssLoadedSave, EssError> {
    let (summary, after_globals) = parse_ess_summary_with_offset(bytes)?;
    let header = summary.header.clone();
    let save_kind = filename.map(detect_ess_save_kind).unwrap_or(SaveKind::Manual);

    let (mut warnings, missing_plugins) =
        check_plugins_compat(&header.plugins, installed_plugins);

    let (form_ids, world_spaces, body_end) = if summary.form_ids_offset == 0 {
        (Vec::new(), Vec::new(), bytes.len())
    } else {
        let fi_off = usize::try_from(summary.form_ids_offset)
            .map_err(|_| EssError::Overflow("form_ids_offset"))?;
        let mut tcur = Cursor::new(bytes, fi_off);
        let form_ids = read_u32_table(&mut tcur, "form_ids", MAX_FORM_IDS)?;
        let world_spaces = read_u32_table(&mut tcur, "world_spaces", MAX_WORLD_SPACES)?;
        if tcur.remaining() > 0 {
            push_warning(
                &mut warnings,
                EssWarningCode::UnparsedTrailer,
                format!(
                    "{} trailing bytes after world_spaces table",
                    tcur.remaining()
                ),
            );
        }
        (form_ids, world_spaces, fi_off)
    };

    let post_slice = bytes.get(after_globals..body_end).ok_or(EssError::InvalidOffset {
        table: "post_globals",
        offset: after_globals,
        file_len: bytes.len(),
    })?;
    let (post_globals, post_consumed) = parse_post_globals(post_slice)?;
    let records_start = after_globals + post_consumed;

    let records_slice = bytes.get(records_start..body_end).ok_or(EssError::InvalidOffset {
        table: "change_records",
        offset: records_start,
        file_len: bytes.len(),
    })?;

    let (change_records, after_records) = if summary.change_records_count == 0 {
        (Vec::new(), 0usize)
    } else {
        parse_change_records(records_slice, summary.change_records_count)?
    };

    // Parse trailing Temporary Effects (tempEffectsSize: u32 + data[tempEffectsSize])
    // [documented: UESP Oblivion Mod:Save File Format].
    let mut temp_effects_size = 0u32;
    let tail_slice = &records_slice[after_records..];
    if tail_slice.len() >= 4 {
        let mut te_cur = Cursor::new(tail_slice, 0);
        let te_size = te_cur.u32()?;
        let te_usize = usize::try_from(te_size)
            .map_err(|_| EssError::Overflow("temp_effects_size"))?;
        if te_usize > te_cur.remaining() {
            return Err(EssError::CountOutOfBounds {
                table: "temp_effects",
                count: u64::from(te_size),
                remaining: te_cur.remaining(),
                stride: 1,
            });
        }
        let _ = te_cur.take(te_usize)?;
        temp_effects_size = te_size;
        if te_cur.remaining() > 0 {
            push_warning(
                &mut warnings,
                EssWarningCode::UnparsedTrailer,
                format!(
                    "{} unparsed bytes between temp_effects and form_ids",
                    te_cur.remaining()
                ),
            );
        }
    } else if !tail_slice.is_empty() {
        return Err(EssError::CountOutOfBounds {
            table: "temp_effects",
            count: 4,
            remaining: tail_slice.len(),
            stride: 1,
        });
    }

    let mut globals_map: BTreeMap<u32, f32> = BTreeMap::new();
    for g in &summary.globals {
        if let Some(id) = resolve_ref_warn(g.iref, &form_ids, "header global", &mut warnings) {
            globals_map.insert(id, g.value);
        }
    }

    let mut player = EssPlayerSnapshot {
        form_id: PLAYER_REF_FORM_ID,
        name: header.pc_name.clone(),
        level: header.pc_level,
        cell_form_id: (summary.pc_location_cell != 0).then_some(summary.pc_location_cell),
        world_form_id: (summary.world_id != 0).then_some(summary.world_id),
        position: summary.pc_pos,
        rotation: [0.0; 3],
        attributes: None,
        skills: None,
        health: None,
        magicka: None,
        fatigue: None,
        known_spells: Vec::new(),
        inventory: Vec::new(),
        factions: Vec::new(),
    };
    let mut quests = Vec::new();
    let mut ref_changes = Vec::new();

    for record in &change_records {
        // ChangeRecord headers store raw FormIDs (NOT irefs)
        // [documented: UESP Oblivion Mod:Save File Format].
        // Keep header FormIDs strictly separate from embedded irefs inside payloads.
        let effective_id = record.form_id;
        if effective_id == 0 {
            continue;
        }

        match record.form_type {
            EssFormType::Glob => {
                if record.flags & CHANGE_GLOB_VALUE != 0 {
                    let mut cur = Cursor::new(&record.data, 0);
                    match cur.f32() {
                        Ok(value) => {
                            globals_map.insert(effective_id, value);
                        }
                        Err(_) => {
                            push_warning(
                                &mut warnings,
                                EssWarningCode::SkippedChangeRecordPayload,
                                format!("GLOB {effective_id:#010X}: truncated f32 value"),
                            );
                        }
                    }
                }
            }
            EssFormType::Qust => {
                quests.push(decode_quest_record(effective_id, record, &mut warnings));
            }
            EssFormType::Npc if effective_id == PLAYER_BASE_FORM_ID => {
                apply_player_base_record(&mut player, record, &form_ids, &mut warnings);
            }
            EssFormType::Achr if effective_id == PLAYER_REF_FORM_ID => {
                let (rc, facs) = decode_ref_change(effective_id, record, &form_ids, &mut warnings);
                if let Some(cell) = rc.cell_form_id {
                    player.cell_form_id = Some(cell);
                }
                if let Some(pos) = rc.position {
                    player.position = pos;
                }
                if let Some(rot) = rc.rotation {
                    player.rotation = rot;
                }
                if !rc.inventory.is_empty() {
                    player.inventory.extend(rc.inventory);
                }
                if !facs.is_empty() {
                    player.factions.extend(facs);
                }
            }
            EssFormType::Refr | EssFormType::Achr | EssFormType::Acre => {
                let (rc, _) = decode_ref_change(effective_id, record, &form_ids, &mut warnings);
                ref_changes.push(rc);
            }
            EssFormType::Unknown(raw) => {
                push_warning(
                    &mut warnings,
                    EssWarningCode::UnknownFormType,
                    format!(
                        "change record {effective_id:#010X} has unknown FormType code {raw}"
                    ),
                );
            }
            _ => {}
        }
    }

    let globals = globals_map
        .into_iter()
        .map(|(form_id, value)| EssGlobalValue { form_id, value })
        .collect();

    Ok(EssLoadedSave {
        header,
        summary,
        save_kind,
        post_globals,
        temp_effects_size,
        form_ids,
        world_spaces,
        change_records,
        player,
        quests,
        globals,
        ref_changes,
        warnings,
        missing_plugins,
    })
}

fn read_ess_bytes(path: &Path) -> Result<Vec<u8>, EssError> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_ESS_BYTES {
        return Err(EssError::TooLarge(meta.len()));
    }
    Ok(fs::read(path)?)
}

/// Reads and parses only the header of an `.ess` file on disk (read-only).
pub fn read_ess_header(path: &Path) -> Result<EssHeader, EssError> {
    let bytes = read_ess_bytes(path)?;
    parse_ess_header(&bytes)
}

/// Reads and parses the header and body summary of an `.ess` file on disk (read-only).
pub fn read_ess_summary(path: &Path) -> Result<EssSummary, EssError> {
    let bytes = read_ess_bytes(path)?;
    parse_ess_summary(&bytes)
}

/// Reads and fully imports a classic TES4 Oblivion `.ess` file from disk (read-only).
///
/// Detects [`SaveKind::Quick`] / [`SaveKind::Auto`] / [`SaveKind::Manual`] from
/// `path.file_name()` and checks the save's plugin list case-insensitively against
/// `installed_plugins`, emitting [`EssWarningCode::MissingPlugin`] warnings rather than
/// failing on missing community plugins.
pub fn load_ess(path: &Path, installed_plugins: &[&str]) -> Result<EssLoadedSave, EssError> {
    let bytes = read_ess_bytes(path)?;
    let filename = path.file_name().and_then(|n| n.to_str());
    parse_ess_save(&bytes, filename, installed_plugins)
}

/// Minimal pure-Rust CRC-32 (IEEE 802.3) used to frame PNG chunks for `.ess` thumbnails.
fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Minimal Adler-32 checksum for zlib-framed stored PNG scanline data.
fn adler32(bytes: &[u8]) -> u32 {
    const MOD: u32 = 65521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in bytes {
        a = (a + u32::from(byte)) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(tag);
    out.extend_from_slice(payload);
    let crc = crc32_ieee(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Encodes an `.ess` uncompressed 24-bit RGB screenshot buffer into a valid PNG thumbnail.
/// Returns `None` if dimensions are zero, exceed [`MAX_SCREENSHOT_DIM`], or do not match
/// `rgb.len()`.
pub fn encode_rgb_png(width: u32, height: u32, rgb: &[u8]) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || width > MAX_SCREENSHOT_DIM || height > MAX_SCREENSHOT_DIM {
        return None;
    }
    let row_bytes = (width as usize).checked_mul(3)?;
    let expected = row_bytes.checked_mul(height as usize)?;
    if rgb.len() != expected || expected > MAX_SCREENSHOT_BYTES {
        return None;
    }
    let raw_len = (row_bytes + 1).checked_mul(height as usize)?;
    let mut raw = Vec::with_capacity(raw_len);
    for row in rgb.chunks_exact(row_bytes) {
        raw.push(0u8); // PNG filter type 0 (None)
        raw.extend_from_slice(row);
    }

    // Zlib header (CMF=0x78, FLG=0x01) + stored deflate blocks (max 65535 bytes each) + Adler32.
    let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65535 + 1) * 5 + 6);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut offset = 0usize;
    while offset < raw.len() {
        let remain = raw.len() - offset;
        let block = remain.min(65535);
        let is_last = offset + block == raw.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len = block as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + block]);
        offset += block;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 2; // color type: Truecolor RGB
    ihdr[10] = 0; // compression
    ihdr[11] = 0; // filter
    ihdr[12] = 0; // interlace
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    Some(png)
}

/// Reads an `.ess` file's summary into a [`SaveHeader`] (with `SaveKind` detected from the
/// filename and `saved_unix` populated from filesystem mtime) plus optional PNG thumbnail bytes.
pub fn read_ess_save_header(path: &Path) -> Result<(SaveHeader, Vec<u8>), EssError> {
    let summary = read_ess_summary(path)?;
    let mut header = summary.to_save_header();
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        header.kind = detect_ess_save_kind(name);
    }
    if let Ok(meta) = fs::metadata(path) {
        if let Ok(mtime) = meta.modified() {
            if let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH) {
                header.saved_unix = dur.as_secs();
            }
        }
    }
    let shot = encode_rgb_png(
        summary.header.screenshot_width,
        summary.header.screenshot_height,
        &summary.header.screenshot_rgb,
    )
    .unwrap_or_default();
    Ok((header, shot))
}

#[cfg(test)]
mod w16_desktop_tests {
    use super::*;

    fn build_w16_ess(form_ids: &[u32], records: &[u8], records_num: u32, with_temp_effects: bool) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(ESS_MAGIC);
        b.push(0);
        b.push(125);
        b.extend_from_slice(&EssSystemTime::default().to_le_bytes());

        let mut sh = Vec::new();
        sh.extend_from_slice(&1u32.to_le_bytes());
        let name = b"Hero\0";
        sh.push(name.len() as u8);
        sh.extend_from_slice(name);
        sh.extend_from_slice(&5u16.to_le_bytes());
        let loc = b"Chorrol\0";
        sh.push(loc.len() as u8);
        sh.extend_from_slice(loc);
        // Day 2, 12:00 PM (game_days = 2.5) while real-world wall clock is 2026-12-20 03:45
        sh.extend_from_slice(&2.5f32.to_le_bytes());
        sh.extend_from_slice(&7_200_000u32.to_le_bytes());
        sh.extend_from_slice(
            &EssSystemTime { year: 2026, month: 12, day: 20, hour: 3, minute: 45, ..Default::default() }
                .to_le_bytes(),
        );
        sh.extend_from_slice(&8u32.to_le_bytes()); // screenshot size (0x0)
        sh.extend_from_slice(&0u32.to_le_bytes());
        sh.extend_from_slice(&0u32.to_le_bytes());

        b.extend_from_slice(&125u32.to_le_bytes());
        b.extend_from_slice(&(sh.len() as u32).to_le_bytes());
        b.extend_from_slice(&sh);

        // plugins
        b.push(1);
        let plug = b"Oblivion.esm";
        b.push(plug.len() as u8);
        b.extend_from_slice(plug);

        // Body directory
        let off_pos = b.len();
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&records_num.to_le_bytes());
        b.extend_from_slice(&0xFF00_0005u32.to_le_bytes());
        b.extend_from_slice(&0x0000_003Cu32.to_le_bytes()); // world_id
        b.extend_from_slice(&0i32.to_le_bytes());
        b.extend_from_slice(&0i32.to_le_bytes());
        b.extend_from_slice(&0x0000_1000u32.to_le_bytes()); // pc_location_cell
        for v in [10.0f32, 20.0, 30.0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&0u16.to_le_bytes()); // globals_num

        // Nonempty TES4 post-global sections
        // tesClassSize: 1 death count (6 bytes) + count u32 (4) + gameModeSeconds f32 (4) = 14
        b.extend_from_slice(&14u16.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes()); // iref
        b.extend_from_slice(&3u16.to_le_bytes()); // deathCount
        b.extend_from_slice(&123.5f32.to_le_bytes());
        // processes (3 bytes)
        b.extend_from_slice(&3u16.to_le_bytes());
        b.extend_from_slice(&[0xAA, 0xBB, 0xCC]);
        // specEvent (2 bytes)
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&[0x11, 0x22]);
        // weather (4 bytes)
        b.extend_from_slice(&4u16.to_le_bytes());
        b.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
        // playerCombatCount
        b.extend_from_slice(&2u32.to_le_bytes());
        // createdNum = 1 (20-byte TES4 header + 5-byte payload)
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(b"SPEL");
        b.extend_from_slice(&5u32.to_le_bytes()); // dataSize
        b.extend_from_slice(&0u32.to_le_bytes()); // flags
        b.extend_from_slice(&0xFF00_0001u32.to_le_bytes()); // formId
        b.extend_from_slice(&0u32.to_le_bytes()); // vcInfo
        b.extend_from_slice(&[1, 2, 3, 4, 5]);
        // quickKeys (1 + 5 = 6 bytes)
        b.extend_from_slice(&6u16.to_le_bytes());
        b.push(0);
        b.push(1);
        b.extend_from_slice(&1u32.to_le_bytes());
        // reticule (1 byte)
        b.extend_from_slice(&1u16.to_le_bytes());
        b.push(0x42);
        // interface (2 bytes)
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&[0x07, 0x08]);
        // regions (u16 size = 2 + 8 = 10)
        b.extend_from_slice(&10u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&9u32.to_le_bytes());

        // Change records
        b.extend_from_slice(records);

        // Trailing temp effects
        if with_temp_effects {
            b.extend_from_slice(&4u32.to_le_bytes());
            b.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        }

        // form_ids + world_spaces
        let fi_off = b.len() as u32;
        b[off_pos..off_pos + 4].copy_from_slice(&fi_off.to_le_bytes());
        b.extend_from_slice(&(form_ids.len() as u32).to_le_bytes());
        for &id in form_ids {
            b.extend_from_slice(&id.to_le_bytes());
        }
        b.extend_from_slice(&0u32.to_le_bytes());
        b
    }

    #[test]
    fn uesp_form_types_match_spec() {
        assert_eq!(EssFormType::from_raw(19), EssFormType::Appa);
        assert_eq!(EssFormType::from_raw(48), EssFormType::Cell);
        assert_eq!(EssFormType::from_raw(49), EssFormType::Refr);
        assert_eq!(EssFormType::from_raw(50), EssFormType::Achr);
        assert_eq!(EssFormType::from_raw(51), EssFormType::Acre);
        assert_eq!(EssFormType::from_raw(58), EssFormType::Info);
        assert_eq!(EssFormType::from_raw(59), EssFormType::Qust);
        assert_eq!(EssFormType::from_raw(61), EssFormType::Pack);
    }

    #[test]
    fn parses_post_globals_temp_effects_raw_header_ids_and_flag_40000000() {
        // Deliberately populate form_ids[0x14] with a NON-player ID so iref lookup would break!
        let mut form_ids = vec![0u32; 25];
        form_ids[1] = 0x0000_000F; // gold
        form_ids[0x14] = 0x0000_BEEF;

        // Player ACHR (raw header FormID 0x14, type 50, flags include 0x4000_0000 Enabled/Disabled
        // which MUST still read a u16 dataSize!) with 1 inventory entry (iref 1 -> gold, count 42).
        let mut data = Vec::new();
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes()); // iref 1 -> 0x0F
        data.extend_from_slice(&42i32.to_le_bytes());
        let mut rec = Vec::new();
        rec.extend_from_slice(&PLAYER_REF_FORM_ID.to_le_bytes());
        rec.push(50); // ACHR
        rec.extend_from_slice(&(CHANGE_REFR_INVENTORY | 0x4000_0000).to_le_bytes());
        rec.push(125);
        rec.extend_from_slice(&(data.len() as u16).to_le_bytes());
        rec.extend_from_slice(&data);

        // QUST (raw header FormID 0x0001_E724, type 59) using UESP v125 flags (bit 2 flags + bit 28 stages)
        let qdata = vec![
            0x02, // quest flags (1 byte)
            1,    // stageNum = 1
            20,   // stageIndex = 20
            0x01, // stageFlag = done
            0,    // stageEntryNum = 0
        ];
        let mut rec2 = Vec::new();
        rec2.extend_from_slice(&0x0001_E724u32.to_le_bytes());
        rec2.push(59); // QUST
        rec2.extend_from_slice(&(CHANGE_QUST_FLAGS | CHANGE_QUST_STAGES).to_le_bytes());
        rec2.push(125);
        rec2.extend_from_slice(&(qdata.len() as u16).to_le_bytes());
        rec2.extend_from_slice(&qdata);

        let bytes = build_w16_ess(&form_ids, &[rec, rec2].concat(), 2, true);
        let loaded = parse_ess_save(&bytes, Some("test.ess"), &["Oblivion.esm"]).unwrap();
        assert_eq!(loaded.post_globals.death_counts_count, 1);
        assert_eq!(loaded.post_globals.created_count, 1);
        assert_eq!(loaded.post_globals.player_combat_count, 2);
        assert_eq!(loaded.post_globals.regions_count, 1);
        assert_eq!(loaded.temp_effects_size, 4);
        assert_eq!(loaded.player.inventory.len(), 1);
        assert_eq!(loaded.player.inventory[0].item_form_id, 0x0000_000F);
        assert_eq!(loaded.player.inventory[0].count, 42);
        assert_eq!(loaded.quests.len(), 1);
        assert_eq!(loaded.quests[0].form_id, 0x0001_E724);
        assert_eq!(loaded.quests[0].current_stage, 20);

        // Calendar/hour comes from game_days (2.5 -> Day 28, Last Seed, 433, 12:00), NOT 2026-12-20 03:45!
        let h = loaded.summary.to_save_header();
        assert_eq!((h.game_year, h.game_month, h.game_day), (433, 7, 28));
        assert!((h.game_hour - 12.0).abs() < 0.01);
    }

    #[test]
    fn check_required_masters_rejects_missing_oblivion_esm() {
        assert!(check_required_masters(&[], &["Oblivion.esm"]).is_err());
        assert!(check_required_masters(&["Mod.esp".into()], &["Oblivion.esm", "Mod.esp"]).is_err());
        assert!(check_required_masters(&["Oblivion.esm".into()], &["FalloutNV.esm"]).is_err());
        assert!(check_required_masters(&["Oblivion.esm".into()], &["oblivion.esm"]).is_ok());
    }

    #[test]
    fn truncated_temp_effects_trailer_is_rejected() {
        let mut bytes = build_w16_ess(&[0x0000_000F], &[], 0, true);
        let (summary, _) = parse_ess_summary_with_offset(&bytes).unwrap();
        let fi_off = summary.form_ids_offset as usize;
        let tail = bytes[fi_off..].to_vec();
        // Original builder writes 8 bytes of temp_effects (u32 len=4 + 4 bytes). Replace with 2 bytes.
        assert!(fi_off >= 8);
        bytes.truncate(fi_off - 8);
        bytes.extend_from_slice(&[0x04, 0x00]);
        let new_fi_off = bytes.len() as u32;
        bytes.extend_from_slice(&tail);
        let old_pat = summary.form_ids_offset.to_le_bytes();
        let pos = bytes[..new_fi_off as usize]
            .windows(4)
            .position(|w| w == old_pat)
            .expect("form_ids_offset present in header");
        bytes[pos..pos + 4].copy_from_slice(&new_fi_off.to_le_bytes());

        let err = parse_ess_save(&bytes, Some("trunc.ess"), &["Oblivion.esm"]).unwrap_err();
        assert!(matches!(err, EssError::CountOutOfBounds { table: "temp_effects", .. }), "{err:?}");
    }

    #[test]
    fn quest_record_preserves_flag_presence_and_all_stage_entries() {
        let mut warnings = Vec::new();
        // 1. Absent CHANGE_QUST_FLAGS -> has_flags must remain false (B131).
        let absent = EssChangeRecord {
            form_id: 0x0001_0001,
            form_type: EssFormType::Qust,
            raw_type: 59,
            flags: CHANGE_QUST_STAGES,
            version: 0,
            // 2 stages: stage 10 (flag 0x00, 1 entry date), stage 20 (flag 0x01, 2 entry dates)
            data: vec![
                2,
                10, 0x00, 1, 0, 0, 0, 0, 0,
                20, 0x01, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        };
        let q_absent = decode_quest_record(0x0001_0001, &absent, &mut warnings);
        assert!(!q_absent.has_flags);
        assert_eq!(q_absent.flags, 0);
        assert_eq!(q_absent.completed_stages, vec![20]);
        assert_eq!(q_absent.current_stage, 20);
        assert_eq!(
            q_absent.stage_entries,
            vec![
                EssQuestStageEntry { stage: 10, flags: 0x00, entry_count: 1 },
                EssQuestStageEntry { stage: 20, flags: 0x01, entry_count: 2 },
            ]
        );

        // 2. Explicit CHANGE_QUST_FLAGS = 0x00 -> has_flags true, flags 0 (explicit stop).
        let stopped = EssChangeRecord {
            form_id: 0x0001_0002,
            form_type: EssFormType::Qust,
            raw_type: 59,
            flags: CHANGE_QUST_FLAGS,
            version: 0,
            data: vec![0x00],
        };
        let q_stopped = decode_quest_record(0x0001_0002, &stopped, &mut warnings);
        assert!(q_stopped.has_flags);
        assert_eq!(q_stopped.flags, 0x00);

        // 3. Explicit completed + running (0x03).
        let comp_run = EssChangeRecord {
            form_id: 0x0001_0003,
            form_type: EssFormType::Qust,
            raw_type: 59,
            flags: CHANGE_QUST_FLAGS,
            version: 0,
            data: vec![0x03],
        };
        let q_cr = decode_quest_record(0x0001_0003, &comp_run, &mut warnings);
        assert!(q_cr.has_flags);
        assert_eq!(q_cr.flags, 0x03);
        assert!(warnings.is_empty(), "{warnings:?}");
        let mut truncated_payload = vec![0x00u8, 2, 10, 0x01, 0];
        let rec_trunc = EssChangeRecord {
            form_id: 0x0000_1014,
            form_type: EssFormType::Qust,
            raw_type: 59,
            flags: CHANGE_QUST_FLAGS | CHANGE_QUST_STAGES,
            version: 125,
            data: std::mem::take(&mut truncated_payload),
        };
        let mut w_trunc = Vec::new();
        let q_trunc = decode_quest_record(rec_trunc.form_id, &rec_trunc, &mut w_trunc);
        assert!(!q_trunc.has_flags, "explicit flags=0 must be rolled back when stages truncate");
        assert!(q_trunc.stage_entries.is_empty());
        assert!(!w_trunc.is_empty());

        let mut w_vars = Vec::new();
        let rec_trunc_vars = EssChangeRecord {
            form_id: 0x0000_1015,
            form_type: EssFormType::Qust,
            raw_type: 59,
            flags: CHANGE_QUST_FLAGS | CHANGE_QUST_SCRIPT_VARS,
            version: 125,
            data: vec![0x03u8, 2, 0, 0, 1, 2, 3, 4], // claims 2 vars, only 4 bytes left
        };
        let q_trunc_vars = decode_quest_record(rec_trunc_vars.form_id, &rec_trunc_vars, &mut w_vars);
        assert!(!q_trunc_vars.has_flags, "truncated script vars must reject atomically");
        assert!(q_trunc_vars.script_vars.is_empty());
        assert!(!w_vars.is_empty());

        // Exact limit (4096 valid segments) -> accepted cleanly with flags and all entries.
        let mk_var_payload = |declared: u16, present: usize| {
            let mut d = vec![0x00u8]; // explicit stop flag
            d.extend_from_slice(&declared.to_le_bytes());
            d.push(0); // pad
            for i in 0..present {
                d.extend_from_slice(&0u32.to_le_bytes());
                d.extend_from_slice(&(i as f64).to_le_bytes());
            }
            d
        };
        let mut w_exact = Vec::new();
        let rec_exact = EssChangeRecord {
            form_id: 0x0000_1016,
            form_type: EssFormType::Qust,
            raw_type: 59,
            flags: CHANGE_QUST_FLAGS | CHANGE_QUST_SCRIPT_VARS,
            version: 125,
            data: mk_var_payload(MAX_QUEST_SCRIPT_VARS as u16, MAX_QUEST_SCRIPT_VARS),
        };
        let q_exact = decode_quest_record(rec_exact.form_id, &rec_exact, &mut w_exact);
        assert!(q_exact.has_flags, "exact MAX_QUEST_SCRIPT_VARS count must succeed");
        assert_eq!(q_exact.flags, 0);
        assert_eq!(q_exact.script_vars.len(), MAX_QUEST_SCRIPT_VARS);
        assert!(w_exact.is_empty(), "exact limit must emit no warnings");

        // Over-limit complete (4097 declared, 4097 present) -> rejected atomically with warning.
        let mut w_over_full = Vec::new();
        let rec_over_full = EssChangeRecord {
            form_id: 0x0000_1017,
            form_type: EssFormType::Qust,
            raw_type: 59,
            flags: CHANGE_QUST_FLAGS | CHANGE_QUST_SCRIPT_VARS,
            version: 125,
            data: mk_var_payload((MAX_QUEST_SCRIPT_VARS + 1) as u16, MAX_QUEST_SCRIPT_VARS + 1),
        };
        let q_over_full = decode_quest_record(rec_over_full.form_id, &rec_over_full, &mut w_over_full);
        assert!(!q_over_full.has_flags, "over-limit complete vars must not commit explicit stop");
        assert!(q_over_full.script_vars.is_empty());
        assert!(!w_over_full.is_empty());

        // Over-limit short (4097 declared, 4096 present) -> rejected atomically with warning.
        let mut w_over_short = Vec::new();
        let rec_over_short = EssChangeRecord {
            form_id: 0x0000_1018,
            form_type: EssFormType::Qust,
            raw_type: 59,
            flags: CHANGE_QUST_FLAGS | CHANGE_QUST_SCRIPT_VARS,
            version: 125,
            data: mk_var_payload((MAX_QUEST_SCRIPT_VARS + 1) as u16, MAX_QUEST_SCRIPT_VARS),
        };
        let q_over_short = decode_quest_record(rec_over_short.form_id, &rec_over_short, &mut w_over_short);
        assert!(!q_over_short.has_flags, "over-limit short vars must not commit explicit stop");
        assert!(q_over_short.script_vars.is_empty());
        assert!(!w_over_short.is_empty());
    }
}
