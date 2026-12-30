//! Clean-room TES4 Oblivion verified BSA Sound, Creature Sound Inheritance (`CREA.CSCR`),
//! and Music (`CELL.XCMT` + `Data\Music\`) catalog.
//!
//! Strictly gated for TES4 / Oblivion (`HeaderFormat::Tes4`).
//! Every single BSA sound path and music file path in this module is empirically verified
//! against `Oblivion - Sounds.bsa`, `Oblivion.esm` (`SOUN`, `CREA`, `CELL`), and
//! `Data\Music\`, and cross-checked with clean-room UESP documentation:
//! - `[documented: UESP Oblivion:Music](https://en.uesp.net/wiki/Oblivion:Music)`
//! - `[documented: UESP CS Sound](https://cs.uesp.net/wiki/Sound)`
//! - `[documented: UESP Oblivion Mod:Mod File Format/CELL]` (`XCMT` music type)
//! - `[documented: UESP Oblivion Mod:Mod File Format/CREA]` (`CSCR`, `CSDT`, `CSDI`, `CSDC`)

use fnv_esm::raw::{record_flags, visit_records, HeaderFormat};
use fnv_esm::LoadOrder;
use std::collections::HashMap;

/// Maximum `CSCR` creature sound inheritance hops before breaking to guard against cycles
/// `[design]`.
pub const MAX_CSCR_HOPS: usize = 8;

/// TES4 `CELL.XCMT` music type byte `[documented: UESP Oblivion Mod:Mod File Format/CELL]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum OblivionMusicType {
    /// Absent or `0x00`: Default (Explore in exterior; Public/Dungeon by interior context).
    #[default]
    Default = 0,
    /// `0x01`: Public (cities, inns, houses, chapels -> `music\public\`).
    Public = 1,
    /// `0x02`: Dungeon (caves, forts, Ayleid ruins, mines -> `music\dungeon\`).
    Dungeon = 2,
}

impl OblivionMusicType {
    /// Decode a raw `CELL.XCMT` byte; unknown values fall back to [`Self::Default`].
    pub const fn from_xcmt(raw: u8) -> Self {
        match raw {
            1 => Self::Public,
            2 => Self::Dungeon,
            _ => Self::Default,
        }
    }

    pub const fn to_xcmt(self) -> u8 {
        self as u8
    }
}

/// The five music folders under `Data\Music\` `[documented: UESP Oblivion:Music]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OblivionMusicFolder {
    Explore,
    Public,
    Dungeon,
    Battle,
    Special,
}

impl OblivionMusicFolder {
    /// Normalized lowercase relative folder path under `Data\`.
    pub const fn folder_path(self) -> &'static str {
        match self {
            Self::Explore => "music\\explore",
            Self::Public => "music\\public",
            Self::Dungeon => "music\\dungeon",
            Self::Battle => "music\\battle",
            Self::Special => "music\\special",
        }
    }

    /// All verified stock track paths in this folder (lowercase, backslash-separated).
    pub const fn tracks(self) -> &'static [&'static str] {
        match self {
            Self::Explore => EXPLORE_TRACKS,
            Self::Public => PUBLIC_TRACKS,
            Self::Dungeon => DUNGEON_TRACKS,
            Self::Battle => BATTLE_TRACKS,
            Self::Special => SPECIAL_TRACKS,
        }
    }
}

/// Resolve the active [`OblivionMusicFolder`] from combat state, `CELL.XCMT`, and
/// whether the cell is an interior `[documented: UESP Oblivion:Music, CELL.XCMT]`.
pub const fn resolve_cell_music_folder(
    xcmt: OblivionMusicType,
    is_interior: bool,
    in_combat: bool,
) -> OblivionMusicFolder {
    if in_combat {
        return OblivionMusicFolder::Battle;
    }
    match xcmt {
        OblivionMusicType::Public => OblivionMusicFolder::Public,
        OblivionMusicType::Dungeon => OblivionMusicFolder::Dungeon,
        OblivionMusicType::Default => {
            if is_interior {
                OblivionMusicFolder::Public
            } else {
                OblivionMusicFolder::Explore
            }
        }
    }
}

/// Special one-shot/title music cues in `music\special\` `[documented: UESP Oblivion:Music]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OblivionSpecialTrack {
    /// Main menu theme ("Reign of the Septims").
    Title,
    /// Player death sting.
    Death,
    /// Level-up / major triumph fanfare.
    Success,
}

impl OblivionSpecialTrack {
    /// Verified relative path under `Data\`.
    pub const fn path(self) -> &'static str {
        match self {
            Self::Title => MUSIC_SPECIAL_TITLE,
            Self::Death => MUSIC_SPECIAL_DEATH,
            Self::Success => MUSIC_SPECIAL_SUCCESS,
        }
    }
}

/// Verified `Data\Music\Special\tes4title.mp3` path.
pub const MUSIC_SPECIAL_TITLE: &str = "music\\special\\tes4title.mp3";
/// Verified `Data\Music\Special\death.mp3` path.
pub const MUSIC_SPECIAL_DEATH: &str = "music\\special\\death.mp3";
/// Verified `Data\Music\Special\success.mp3` path (played on level-up).
pub const MUSIC_SPECIAL_SUCCESS: &str = "music\\special\\success.mp3";

/// Verified stock `music\special\` tracks (3).
pub const SPECIAL_TRACKS: &[&str] = &[
    MUSIC_SPECIAL_TITLE,
    MUSIC_SPECIAL_DEATH,
    MUSIC_SPECIAL_SUCCESS,
];

/// Verified stock `music\explore\` tracks (7).
pub const EXPLORE_TRACKS: &[&str] = &[
    "music\\explore\\atmosphere_01.mp3",
    "music\\explore\\atmosphere_03.mp3",
    "music\\explore\\atmosphere_04.mp3",
    "music\\explore\\atmosphere_06.mp3",
    "music\\explore\\atmosphere_07.mp3",
    "music\\explore\\atmosphere_08.mp3",
    "music\\explore\\atmosphere_09.mp3",
];

/// Verified stock `music\public\` tracks (5).
pub const PUBLIC_TRACKS: &[&str] = &[
    "music\\public\\town_01.mp3",
    "music\\public\\town_02.mp3",
    "music\\public\\town_03.mp3",
    "music\\public\\town_04.mp3",
    "music\\public\\town_05.mp3",
];

/// Verified stock `music\dungeon\` tracks (5).
pub const DUNGEON_TRACKS: &[&str] = &[
    "music\\dungeon\\dungeon_01_v2.mp3",
    "music\\dungeon\\dungeon_02.mp3",
    "music\\dungeon\\dungeon_03.mp3",
    "music\\dungeon\\dungeon_04.mp3",
    "music\\dungeon\\dungeon_05.mp3",
];

/// Verified stock `music\battle\` tracks (8).
pub const BATTLE_TRACKS: &[&str] = &[
    "music\\battle\\battle_01.mp3",
    "music\\battle\\battle_02.mp3",
    "music\\battle\\battle_03.mp3",
    "music\\battle\\battle_04.mp3",
    "music\\battle\\battle_05.mp3",
    "music\\battle\\battle_06.mp3",
    "music\\battle\\battle_07.mp3",
    "music\\battle\\battle_08.mp3",
];

/// Iterator over all 28 verified stock Oblivion music track paths.
pub fn all_music_track_paths() -> impl Iterator<Item = &'static str> {
    SPECIAL_TRACKS
        .iter()
        .chain(EXPLORE_TRACKS.iter())
        .chain(PUBLIC_TRACKS.iter())
        .chain(DUNGEON_TRACKS.iter())
        .chain(BATTLE_TRACKS.iter())
        .copied()
}

/// Map of TES4 `CELL` FormID -> `XCMT` [`OblivionMusicType`].
#[derive(Clone, Debug, Default)]
pub struct OblivionCellMusicMap {
    cells: HashMap<u32, OblivionMusicType>,
}

impl OblivionCellMusicMap {
    /// Extract all `CELL.XCMT` values from a TES4 [`LoadOrder`].
    /// Strictly gated on `HeaderFormat::Tes4` (empty for FNV/FO3 load orders).
    pub fn from_load_order(lo: &LoadOrder) -> Self {
        let is_oblivion = lo.plugins.first().is_some_and(|p| p.format == HeaderFormat::Tes4);
        if !is_oblivion {
            return Self::default();
        }
        let mut cells = HashMap::new();
        for (pi, plugin) in lo.plugins.iter().enumerate() {
            visit_records(plugin.nodes.get(1..).unwrap_or_default(), &mut |r, _| {
                if &r.header.sig != b"CELL" {
                    return;
                }
                let Some(id) = lo.to_global(pi, r.header.form_id) else {
                    return;
                };
                if r.header.flags & record_flags::DELETED != 0 {
                    cells.remove(&id);
                    return;
                }
                let Ok(subs) = r.subrecords() else {
                    return;
                };
                if let Some(xcmt) = subs.iter().find(|s| &s.sig == b"XCMT").and_then(|s| s.data.first()) {
                    cells.insert(id, OblivionMusicType::from_xcmt(*xcmt));
                }
            });
        }
        Self { cells }
    }

    /// Music type of `cell_form_id`, defaulting to [`OblivionMusicType::Default`] if absent.
    pub fn music_type(&self, cell_form_id: u32) -> OblivionMusicType {
        self.cells.get(&cell_form_id).copied().unwrap_or(OblivionMusicType::Default)
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }
}

/// TES4 `CREA.CSDT` creature sound slot
/// `[documented: UESP Oblivion Mod:Mod File Format/CREA]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum CreatureSoundType {
    LeftFoot = 0,
    RightFoot = 1,
    LeftBackFoot = 2,
    RightBackFoot = 3,
    Idle = 4,
    Aware = 5,
    Attack = 6,
    Hit = 7,
    Death = 8,
    Weapon = 9,
    MovementLoop = 10,
    ConsciousLoop = 11,
}

impl CreatureSoundType {
    /// Decode a `CSDT` `u32` value.
    pub const fn from_csdt(code: u32) -> Option<Self> {
        Some(match code {
            0 => Self::LeftFoot,
            1 => Self::RightFoot,
            2 => Self::LeftBackFoot,
            3 => Self::RightBackFoot,
            4 => Self::Idle,
            5 => Self::Aware,
            6 => Self::Attack,
            7 => Self::Hit,
            8 => Self::Death,
            9 => Self::Weapon,
            10 => Self::MovementLoop,
            11 => Self::ConsciousLoop,
            _ => return None,
        })
    }

    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// One `CSDT` + `CSDI` + `CSDC` creature sound entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreatureSoundEntry {
    pub sound_type: CreatureSoundType,
    /// Global `SOUN` FormID (`CSDI`).
    pub sound_form_id: u32,
    /// Playback probability `0..=100` (`CSDC`).
    pub chance: u8,
}

/// Raw `CREA` sound definition before `CSCR` inheritance resolution.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CreatureSoundProfile {
    /// Optional `CSCR` parent `CREA` FormID from which sounds are inherited.
    pub inherits_from: Option<u32>,
    /// Creature's own `CSDT`/`CSDI`/`CSDC` sound entries.
    pub entries: Vec<CreatureSoundEntry>,
}

/// Normalized TES4 `SOUN` file or folder entry (`sound\...`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OblivionSoundRecord {
    pub edid: String,
    /// Normalized lowercase path prefixed with `sound\` (may be a single `.wav` file
    /// or a trailing-`\` directory of random `.wav` variants per UESP CS Sound).
    pub sound_path: String,
}

/// TES4 Creature sound table with `CREA.CSCR` inheritance resolution and `SOUN` path lookup.
#[derive(Clone, Debug, Default)]
pub struct CreatureSoundCatalog {
    pub creatures: HashMap<u32, CreatureSoundProfile>,
    pub sounds: HashMap<u32, OblivionSoundRecord>,
}

impl CreatureSoundCatalog {
    /// Build from a TES4 [`LoadOrder`].
    /// Strictly gated on `HeaderFormat::Tes4` (returns empty for FNV/FO3 load orders).
    pub fn from_load_order(lo: &LoadOrder) -> Self {
        let is_oblivion = lo.plugins.first().is_some_and(|p| p.format == HeaderFormat::Tes4);
        if !is_oblivion {
            return Self::default();
        }
        let mut catalog = Self::default();
        for (pi, plugin) in lo.plugins.iter().enumerate() {
            visit_records(plugin.nodes.get(1..).unwrap_or_default(), &mut |r, _| {
                let sig = &r.header.sig;
                if !matches!(sig, b"CREA" | b"SOUN") {
                    return;
                }
                let Some(id) = lo.to_global(pi, r.header.form_id) else {
                    return;
                };
                if r.header.flags & record_flags::DELETED != 0 {
                    catalog.creatures.remove(&id);
                    catalog.sounds.remove(&id);
                    return;
                }
                let Ok(subs) = r.subrecords() else {
                    return;
                };
                if sig == b"SOUN" {
                    let edid = read_zstring(&subs, b"EDID").unwrap_or_default();
                    let raw_fn = read_zstring(&subs, b"FNAM").unwrap_or_default();
                    if !raw_fn.is_empty() {
                        catalog.sounds.insert(
                            id,
                            OblivionSoundRecord {
                                edid,
                                sound_path: normalize_sound_fnam(&raw_fn),
                            },
                        );
                    }
                    return;
                }

                let mut profile = CreatureSoundProfile::default();
                let mut current_type: Option<CreatureSoundType> = None;
                let mut current_sound: Option<u32> = None;
                for s in &subs {
                    match &s.sig {
                        b"CSCR" if s.data.len() >= 4 => {
                            let local = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                            profile.inherits_from = (local != 0).then(|| lo.to_global(pi, local)).flatten();
                        }
                        b"CSDT" if s.data.len() >= 4 => {
                            let code = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                            current_type = CreatureSoundType::from_csdt(code);
                            current_sound = None;
                        }
                        b"CSDI" if s.data.len() >= 4 => {
                            let local = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
                            current_sound = (local != 0).then(|| lo.to_global(pi, local)).flatten();
                        }
                        b"CSDC" if !s.data.is_empty() => {
                            if let (Some(sound_type), Some(sound_form_id)) = (current_type, current_sound) {
                                profile.entries.push(CreatureSoundEntry {
                                    sound_type,
                                    sound_form_id,
                                    chance: s.data[0].min(100),
                                });
                            }
                            current_sound = None;
                        }
                        _ => {}
                    }
                }
                catalog.creatures.insert(id, profile);
            });
        }
        catalog
    }

    /// Resolve the effective sound-owning `CREA` FormID by following `CSCR` links
    /// (bounded to [`MAX_CSCR_HOPS`] to prevent infinite loops on cyclic modded records).
    pub fn resolve_sound_owner(&self, crea_form_id: u32) -> Option<u32> {
        let mut cur = crea_form_id;
        for _ in 0..=MAX_CSCR_HOPS {
            let profile = self.creatures.get(&cur)?;
            if !profile.entries.is_empty() {
                return Some(cur);
            }
            match profile.inherits_from {
                Some(parent) if parent != cur => cur = parent,
                _ => return Some(cur),
            }
        }
        Some(cur)
    }

    /// Resolve all effective [`CreatureSoundEntry`] items for `crea_form_id` after `CSCR`
    /// inheritance.
    pub fn resolve_entries(&self, crea_form_id: u32) -> &[CreatureSoundEntry] {
        self.resolve_sound_owner(crea_form_id)
            .and_then(|owner| self.creatures.get(&owner))
            .map(|p| p.entries.as_slice())
            .unwrap_or(&[])
    }

    /// Resolve `(sound_path, chance)` pairs for a specific [`CreatureSoundType`] on
    /// `crea_form_id`, following `CSCR` inheritance.
    pub fn resolve_sound_paths(&self, crea_form_id: u32, sound_type: CreatureSoundType) -> Vec<(&str, u8)> {
        self.resolve_entries(crea_form_id)
            .iter()
            .filter(|e| e.sound_type == sound_type)
            .filter_map(|e| {
                let rec = self.sounds.get(&e.sound_form_id)?;
                Some((rec.sound_path.as_str(), e.chance))
            })
            .collect()
    }
}

fn read_zstring(subs: &[fnv_esm::raw::Subrecord], sig: &[u8; 4]) -> Option<String> {
    let sub = subs.iter().find(|s| &s.sig == sig)?;
    let end = sub.data.iter().position(|&b| b == 0).unwrap_or(sub.data.len());
    Some(fnv_util::text::decode(&sub.data[..end]))
}

/// Normalize a `SOUN.FNAM` string to lowercase backslashes rooted under `sound\`.
pub fn normalize_sound_fnam(fnam: &str) -> String {
    let norm = fnam.trim().replace('/', "\\").trim_start_matches('\\').to_ascii_lowercase();
    if norm.starts_with("sound\\") {
        norm
    } else if norm.is_empty() {
        String::new()
    } else {
        format!("sound\\{norm}")
    }
}

/// Canonical Oblivion UI, book, craft, lockpick, quest, and skill SFX cues.
/// Every WAV path returned by [`OblivionUiSfx::bsa_paths`] is verified present in
/// `Oblivion - Sounds.bsa`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OblivionUiSfx {
    /// Parchment/book page turn (`ITMBookPageTurn`, 3 variants).
    ParchmentPageTurn,
    /// Book open (`ITMBookOpen`).
    BookOpen,
    /// Book close (`ITMBookClose`).
    BookClose,
    /// Scroll open (`ITMScrollOpen`).
    ScrollOpen,
    /// Scroll close (`ITMScrollClose`).
    ScrollClose,
    /// Journal / Inventory open (`UIInventoryOpen`, 3 variants).
    InventoryOpen,
    /// Journal / Inventory close (`UIInventoryClose`, 3 variants).
    InventoryClose,
    /// Menu button OK / confirm click (`UIMenuOK`).
    MenuClick,
    /// Menu cancel / back click (`UIMenuCancel`).
    MenuCancel,
    /// Menu tab switch (`UIMenuTabs`, 3 variants).
    MenuTab,
    /// Menu hover / focus (`UIMenuFocus`, 3 variants).
    MenuFocus,
    /// Menu prev/next arrow (`UIMenuPrevNext`).
    MenuPrevNext,
    /// Menu bracket (`UIMenuBracket`).
    MenuBracket,
    /// Persuasion wheel wedge rollover (`UISpeechRollover`).
    PersuasionRollover,
    /// Persuasion wheel rotation (`UISpeechRotate`).
    PersuasionRotate,
    /// Gold coin pick up / trade (`ITMGoldUp`).
    GoldCoinUp,
    /// Gold coin drop / spend (`ITMGoldDown`).
    GoldCoinDown,
    /// Alchemy potion creation (`UIPotionCreate`).
    AlchemyPotionCreate,
    /// Alchemy mortar & pestle / apparatus up (`ITMApparatusUp`).
    AlchemyMortarUp,
    /// Alchemy mortar & pestle / apparatus down (`ITMApparatusDown`).
    AlchemyMortarDown,
    /// Armorer repair hammer strike (`UIArmorWeaponRepair`).
    RepairHammer,
    /// Armorer repair hammer break (`UIArmorWeaponRepairBreak`).
    RepairHammerBreak,
    /// Soul gem recharge / item enchantment (`UIItemEnchant`).
    SoulGemRecharge,
    /// Soul gem pick up (`ITMSoulGemUp`).
    SoulGemUp,
    /// Soul gem drop (`ITMSoulGemDown`).
    SoulGemDown,
    /// Soul trap capture (`ITMSoulTrap`).
    SoulTrap,
    /// Lockpick tumbler click cue (`UILockClickNow`).
    LockpickClick,
    /// Lockpick attempt (`UILockPickAttempt`).
    LockpickAttempt,
    /// Lockpick tumbler nudge (`UILockTumblerNudge`).
    LockpickTumblerNudge,
    /// Lockpick scrape (`UILockPickScrape`, 6 variants).
    LockpickScrape,
    /// Lockpick tumbler movement loop (`UILockTumblerMoveLP`, 2 variants).
    LockpickTumblerMoveLoop,
    /// Lockpick tumbler fall (`UILockTumblerFall`).
    LockpickTumblerFall,
    /// Lockpick tumbler lock-in (`UILockTumblerLock`).
    LockpickTumblerLock,
    /// Lockpick break (`UILockPickBreak`).
    LockpickBreak,
    /// Lockpick unlock success (`UILockSuccess`).
    LockpickUnlock,
    /// New quest started drum (`UIQuestNew`).
    QuestNew,
    /// Quest stage updated drum (`UIQuestUpdate`).
    QuestUpdateDrum,
    /// Skill-up chime (`UIStatsSkillUp`).
    SkillUpChime,
    /// HUD/UI message pop (`UIMessage`).
    MessageNotify,
    /// HUD/UI message fade (`UIMessageFade`).
    MessageFade,
}

impl OblivionUiSfx {
    /// All [`OblivionUiSfx`] variants for exhaustive verification.
    pub const ALL: &'static [Self] = &[
        Self::ParchmentPageTurn,
        Self::BookOpen,
        Self::BookClose,
        Self::ScrollOpen,
        Self::ScrollClose,
        Self::InventoryOpen,
        Self::InventoryClose,
        Self::MenuClick,
        Self::MenuCancel,
        Self::MenuTab,
        Self::MenuFocus,
        Self::MenuPrevNext,
        Self::MenuBracket,
        Self::PersuasionRollover,
        Self::PersuasionRotate,
        Self::GoldCoinUp,
        Self::GoldCoinDown,
        Self::AlchemyPotionCreate,
        Self::AlchemyMortarUp,
        Self::AlchemyMortarDown,
        Self::RepairHammer,
        Self::RepairHammerBreak,
        Self::SoulGemRecharge,
        Self::SoulGemUp,
        Self::SoulGemDown,
        Self::SoulTrap,
        Self::LockpickClick,
        Self::LockpickAttempt,
        Self::LockpickTumblerNudge,
        Self::LockpickScrape,
        Self::LockpickTumblerMoveLoop,
        Self::LockpickTumblerFall,
        Self::LockpickTumblerLock,
        Self::LockpickBreak,
        Self::LockpickUnlock,
        Self::QuestNew,
        Self::QuestUpdateDrum,
        Self::SkillUpChime,
        Self::MessageNotify,
        Self::MessageFade,
    ];

    /// Matching `SOUN` record EditorID in `Oblivion.esm`.
    pub const fn sound_edid(self) -> &'static str {
        match self {
            Self::ParchmentPageTurn => "ITMBookPageTurn",
            Self::BookOpen => "ITMBookOpen",
            Self::BookClose => "ITMBookClose",
            Self::ScrollOpen => "ITMScrollOpen",
            Self::ScrollClose => "ITMScrollClose",
            Self::InventoryOpen => "UIInventoryOpen",
            Self::InventoryClose => "UIInventoryClose",
            Self::MenuClick => "UIMenuOK",
            Self::MenuCancel => "UIMenuCancel",
            Self::MenuTab => "UIMenuTabs",
            Self::MenuFocus => "UIMenuFocus",
            Self::MenuPrevNext => "UIMenuPrevNext",
            Self::MenuBracket => "UIMenuBracket",
            Self::PersuasionRollover => "UISpeechRollover",
            Self::PersuasionRotate => "UISpeechRotate",
            Self::GoldCoinUp => "ITMGoldUp",
            Self::GoldCoinDown => "ITMGoldDown",
            Self::AlchemyPotionCreate => "UIPotionCreate",
            Self::AlchemyMortarUp => "ITMApparatusUp",
            Self::AlchemyMortarDown => "ITMApparatusDown",
            Self::RepairHammer => "UIArmorWeaponRepair",
            Self::RepairHammerBreak => "UIArmorWeaponRepairBreak",
            Self::SoulGemRecharge => "UIItemEnchant",
            Self::SoulGemUp => "ITMSoulGemUp",
            Self::SoulGemDown => "ITMSoulGemDown",
            Self::SoulTrap => "ITMSoulTrap",
            Self::LockpickClick => "UILockClickNow",
            Self::LockpickAttempt => "UILockPickAttempt",
            Self::LockpickTumblerNudge => "UILockTumblerNudge",
            Self::LockpickScrape => "UILockPickScrape",
            Self::LockpickTumblerMoveLoop => "UILockTumblerMoveLP",
            Self::LockpickTumblerFall => "UILockTumblerFall",
            Self::LockpickTumblerLock => "UILockTumblerLock",
            Self::LockpickBreak => "UILockPickBreak",
            Self::LockpickUnlock => "UILockSuccess",
            Self::QuestNew => "UIQuestNew",
            Self::QuestUpdateDrum => "UIQuestUpdate",
            Self::SkillUpChime => "UIStatsSkillUp",
            Self::MessageNotify => "UIMessage",
            Self::MessageFade => "UIMessageFade",
        }
    }

    /// Verified `.wav` path(s) in `Oblivion - Sounds.bsa` (lowercase, backslash-separated).
    pub const fn bsa_paths(self) -> &'static [&'static str] {
        match self {
            Self::ParchmentPageTurn => &[
                "sound\\fx\\itm\\book\\pageturn\\itm_book_pageturn_01.wav",
                "sound\\fx\\itm\\book\\pageturn\\itm_book_pageturn_02.wav",
                "sound\\fx\\itm\\book\\pageturn\\itm_book_pageturn_03.wav",
            ],
            Self::BookOpen => &["sound\\fx\\itm\\book\\itm_book_open.wav"],
            Self::BookClose => &["sound\\fx\\itm\\book\\itm_book_close.wav"],
            Self::ScrollOpen => &["sound\\fx\\itm\\itm_scroll_open.wav"],
            Self::ScrollClose => &["sound\\fx\\itm\\itm_scroll_close.wav"],
            Self::InventoryOpen => &[
                "sound\\fx\\ui\\inventory\\open\\ui_inventory_open_01.wav",
                "sound\\fx\\ui\\inventory\\open\\ui_inventory_open_02.wav",
                "sound\\fx\\ui\\inventory\\open\\ui_inventory_open_03.wav",
            ],
            Self::InventoryClose => &[
                "sound\\fx\\ui\\inventory\\close\\ui_inventory_close_01.wav",
                "sound\\fx\\ui\\inventory\\close\\ui_inventory_close_02.wav",
                "sound\\fx\\ui\\inventory\\close\\ui_inventory_close_03.wav",
            ],
            Self::MenuClick => &["sound\\fx\\ui\\menu\\ui_menu_ok.wav"],
            Self::MenuCancel => &["sound\\fx\\ui\\menu\\ui_menu_cancel.wav"],
            Self::MenuTab => &[
                "sound\\fx\\ui\\menu\\tabs\\ui_menu_tab_01.wav",
                "sound\\fx\\ui\\menu\\tabs\\ui_menu_tab_02.wav",
                "sound\\fx\\ui\\menu\\tabs\\ui_menu_tab_03.wav",
            ],
            Self::MenuFocus => &[
                "sound\\fx\\ui\\menu\\focus\\ui_menu_focus_01.wav",
                "sound\\fx\\ui\\menu\\focus\\ui_menu_focus_02.wav",
                "sound\\fx\\ui\\menu\\focus\\ui_menu_focus_03.wav",
            ],
            Self::MenuPrevNext => &["sound\\fx\\ui\\menu\\ui_menu_prevnext.wav"],
            Self::MenuBracket => &["sound\\fx\\ui\\menu\\ui_menu_bracket.wav"],
            Self::PersuasionRollover => &["sound\\fx\\ui\\ui_speechrollover.wav"],
            Self::PersuasionRotate => &["sound\\fx\\ui\\ui_speechrotate.wav"],
            Self::GoldCoinUp => &["sound\\fx\\itm\\itm_gold_up.wav"],
            Self::GoldCoinDown => &["sound\\fx\\itm\\itm_gold_down.wav"],
            Self::AlchemyPotionCreate => &["sound\\fx\\ui\\ui_potioncreate.wav"],
            Self::AlchemyMortarUp => &["sound\\fx\\itm\\itm_apparatus_up.wav"],
            Self::AlchemyMortarDown => &["sound\\fx\\itm\\itm_apparatus_down.wav"],
            Self::RepairHammer => &["sound\\fx\\ui\\ui_armorweapon_repair.wav"],
            Self::RepairHammerBreak => &["sound\\fx\\ui\\ui_armorweapon_repairbreak.wav"],
            Self::SoulGemRecharge => &["sound\\fx\\ui\\ui_itemenchant.wav"],
            Self::SoulGemUp => &["sound\\fx\\itm\\itm_soulgem_up.wav"],
            Self::SoulGemDown => &["sound\\fx\\itm\\itm_soulgem_down.wav"],
            Self::SoulTrap => &["sound\\fx\\itm\\itm_soultrap.wav"],
            Self::LockpickClick => &["sound\\fx\\ui\\lock\\ui_lock_clicknow.wav"],
            Self::LockpickAttempt => &["sound\\fx\\ui\\lock\\ui_lock_pickattempt.wav"],
            Self::LockpickTumblerNudge => &["sound\\fx\\ui\\lock\\ui_lock_tumblernudge.wav"],
            Self::LockpickScrape => &[
                "sound\\fx\\ui\\lock\\pickscrape\\ui_lock_pickscrape_01.wav",
                "sound\\fx\\ui\\lock\\pickscrape\\ui_lock_pickscrape_02.wav",
                "sound\\fx\\ui\\lock\\pickscrape\\ui_lock_pickscrape_03.wav",
                "sound\\fx\\ui\\lock\\pickscrape\\ui_lock_pickscrape_04.wav",
                "sound\\fx\\ui\\lock\\pickscrape\\ui_lock_pickscrape_05.wav",
                "sound\\fx\\ui\\lock\\pickscrape\\ui_lock_pickscrape_06.wav",
            ],
            Self::LockpickTumblerMoveLoop => &[
                "sound\\fx\\ui\\lock\\tumblermovelp\\ui_lock_tumblermove_lp_01.wav",
                "sound\\fx\\ui\\lock\\tumblermovelp\\ui_lock_tumblermove_lp_02.wav",
            ],
            Self::LockpickTumblerFall => &["sound\\fx\\ui\\lock\\ui_lock_tumblerfall.wav"],
            Self::LockpickTumblerLock => &["sound\\fx\\ui\\lock\\ui_lock_tumblerlock.wav"],
            Self::LockpickBreak => &["sound\\fx\\ui\\lock\\ui_lock_pickbreak.wav"],
            Self::LockpickUnlock => &["sound\\fx\\ui\\lock\\ui_lock_success.wav"],
            Self::QuestNew => &["sound\\fx\\ui\\ui_questnew.wav"],
            Self::QuestUpdateDrum => &["sound\\fx\\ui\\ui_questupdate.wav"],
            Self::SkillUpChime => &["sound\\fx\\ui\\ui_stats_skillup.wav"],
            Self::MessageNotify => &["sound\\fx\\ui\\ui_message.wav"],
            Self::MessageFade => &["sound\\fx\\ui\\ui_messagefade.wav"],
        }
    }

    /// Deterministic variant selection by `variant_index` (wraps via `% len`).
    pub const fn pick_path(self, variant_index: usize) -> &'static str {
        let paths = self.bsa_paths();
        paths[variant_index % paths.len()]
    }
}

/// Level-up fanfare music track (`music\special\success.mp3`, played on level-up per
/// `[documented: UESP Oblivion:Music]`).
pub const LEVEL_UP_FANFARE_PATH: &str = MUSIC_SPECIAL_SUCCESS;

/// Iterator over every verified UI SFX `.wav` path in [`OblivionUiSfx::ALL`].
pub fn all_ui_sfx_bsa_paths() -> impl Iterator<Item = &'static str> {
    OblivionUiSfx::ALL
        .iter()
        .flat_map(|cue| cue.bsa_paths().iter().copied())
}
