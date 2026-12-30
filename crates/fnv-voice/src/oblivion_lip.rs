//! Clean-room TES4 Oblivion `.lip` phoneme/viseme binary parser and canonical voice/lip
//! path resolver with shared-race fallbacks.
//!
//! Strictly gated for TES4 / Oblivion (`HeaderFormat::Tes4`, `Oblivion - Voices1.bsa` /
//! `Voices2.bsa`, `DLCShiveringIsles - Voices.bsa`).
//!
//! Clean-room provenance:
//! - `[documented: UESP Oblivion:Voice Actors](https://en.uesp.net/wiki/Oblivion:Voice_Actors)`
//!   (shared-race voice actor assignments: High Elf / Dark Elf / Wood Elf, Nord / Orc,
//!   Argonian / Khajiit, Imperial / Breton Female).
//! - `[documented: UESP Oblivion Mod:Mod File Format/RACE]` (`VNAM` male/female voice
//!   race FormID pair).
//! - `[observed: Oblivion.esm RACE.VNAM & Oblivion - Voices1.bsa / Voices2.bsa]`
//!   (111,204 `.mp3` and 69,912 `.lip` files; depth-6 `sound\voice\<plugin>\<race>\<m|f>\`
//!   and depth-7 `<altvoice|beggar>` layouts; 30 FPS 33-channel FaceFX/RLE `.lip` format).

use crate::lip::{Lip, LipError, CHANNELS, FRAMES_PER_SECOND, PHONEMES};
use crate::path::oblivion_voice_path;
use fnv_esm::raw::{record_flags, visit_records, HeaderFormat};
use fnv_esm::LoadOrder;
use fnv_vfs::Vfs;
use std::collections::HashMap;

/// Number of Oblivion speech viseme channels (indices `0..16`).
pub const OBLIVION_VISEME_COUNT: usize = PHONEMES;

/// Number of Oblivion facial expression/eye/head modifier channels (indices `16..33`).
pub const OBLIVION_MODIFIER_COUNT: usize = CHANNELS - PHONEMES;

/// Frames per second of TES4 `.lip` phoneme/viseme timelines (`30.0`).
pub const OBLIVION_LIP_FPS: f64 = FRAMES_PER_SECOND;

/// The 16 Oblivion speech visemes mapped to channels `0..16` of a TES4 `.lip` file
/// and the corresponding morph target names in Oblivion head `.tri` files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum OblivionViseme {
    Aah = 0,
    BigAah = 1,
    Bmp = 2,
    ChJSh = 3,
    Dst = 4,
    Ee = 5,
    Eh = 6,
    Fv = 7,
    I = 8,
    K = 9,
    N = 10,
    Oh = 11,
    OohQ = 12,
    R = 13,
    Th = 14,
    W = 15,
}

impl OblivionViseme {
    /// All 16 Oblivion speech visemes in channel order (`0..16`).
    pub const ALL: [Self; OBLIVION_VISEME_COUNT] = [
        Self::Aah,
        Self::BigAah,
        Self::Bmp,
        Self::ChJSh,
        Self::Dst,
        Self::Ee,
        Self::Eh,
        Self::Fv,
        Self::I,
        Self::K,
        Self::N,
        Self::Oh,
        Self::OohQ,
        Self::R,
        Self::Th,
        Self::W,
    ];

    /// Convert a channel index `0..16` into its [`OblivionViseme`].
    pub const fn from_channel(index: usize) -> Option<Self> {
        if index < Self::ALL.len() {
            Some(Self::ALL[index])
        } else {
            None
        }
    }

    /// Channel index (`0..16`).
    pub const fn channel(self) -> usize {
        self as usize
    }

    /// Canonical head `.tri` morph target label for this viseme.
    pub const fn morph_name(self) -> &'static str {
        match self {
            Self::Aah => "Aah",
            Self::BigAah => "BigAah",
            Self::Bmp => "BMP",
            Self::ChJSh => "ChJSh",
            Self::Dst => "DST",
            Self::Ee => "Ee",
            Self::Eh => "Eh",
            Self::Fv => "FV",
            Self::I => "I",
            Self::K => "K",
            Self::N => "N",
            Self::Oh => "Oh",
            Self::OohQ => "OohQ",
            Self::R => "R",
            Self::Th => "Th",
            Self::W => "W",
        }
    }

    /// Relative jaw/mouth openness contribution for driving simplified mouth rigs (`0.0..=1.0`)
    /// `[design]`.
    pub const fn jaw_openness_factor(self) -> f32 {
        match self {
            Self::BigAah => 1.0,
            Self::Aah => 0.85,
            Self::Oh => 0.75,
            Self::Eh => 0.60,
            Self::I => 0.45,
            Self::OohQ => 0.40,
            Self::Ee => 0.35,
            Self::R => 0.35,
            Self::K => 0.30,
            Self::Th => 0.25,
            Self::Dst | Self::N | Self::ChJSh | Self::W => 0.20,
            Self::Fv => 0.15,
            Self::Bmp => 0.0,
        }
    }
}

/// The 17 Oblivion facial expression, eye, and head-motion modifiers (channels `16..33`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum OblivionModifier {
    BlinkLeft = 0,
    BlinkRight = 1,
    BrowDownLeft = 2,
    BrowDownRight = 3,
    BrowInLeft = 4,
    BrowInRight = 5,
    BrowUpLeft = 6,
    BrowUpRight = 7,
    LookDown = 8,
    LookLeft = 9,
    LookRight = 10,
    LookUp = 11,
    SquintLeft = 12,
    SquintRight = 13,
    HeadPitch = 14,
    HeadRoll = 15,
    HeadYaw = 16,
}

impl OblivionModifier {
    pub const ALL: [Self; OBLIVION_MODIFIER_COUNT] = [
        Self::BlinkLeft,
        Self::BlinkRight,
        Self::BrowDownLeft,
        Self::BrowDownRight,
        Self::BrowInLeft,
        Self::BrowInRight,
        Self::BrowUpLeft,
        Self::BrowUpRight,
        Self::LookDown,
        Self::LookLeft,
        Self::LookRight,
        Self::LookUp,
        Self::SquintLeft,
        Self::SquintRight,
        Self::HeadPitch,
        Self::HeadRoll,
        Self::HeadYaw,
    ];

    /// Absolute `.lip` channel index (`16..33`).
    pub const fn channel(self) -> usize {
        OBLIVION_VISEME_COUNT + self as usize
    }

    /// Canonical head `.tri` morph target label for this modifier.
    pub const fn morph_name(self) -> &'static str {
        match self {
            Self::BlinkLeft => "BlinkLeft",
            Self::BlinkRight => "BlinkRight",
            Self::BrowDownLeft => "BrowDownLeft",
            Self::BrowDownRight => "BrowDownRight",
            Self::BrowInLeft => "BrowInLeft",
            Self::BrowInRight => "BrowInRight",
            Self::BrowUpLeft => "BrowUpLeft",
            Self::BrowUpRight => "BrowUpRight",
            Self::LookDown => "LookDown",
            Self::LookLeft => "LookLeft",
            Self::LookRight => "LookRight",
            Self::LookUp => "LookUp",
            Self::SquintLeft => "SquintLeft",
            Self::SquintRight => "SquintRight",
            Self::HeadPitch => "HeadPitch",
            Self::HeadRoll => "HeadRoll",
            Self::HeadYaw => "HeadYaw",
        }
    }
}

/// Decoded 12-byte header of a TES4 Oblivion `.lip` file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OblivionLipHeader {
    pub version: u32,
    pub flag: u32,
    pub frame_count: u32,
    pub start_frame: i32,
}

/// Instantaneous sampled viseme + modifier pose for real-time NPC mouth animation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OblivionVisemePose {
    /// Weights for the 16 speech visemes (`OblivionViseme::ALL` order).
    pub visemes: [f32; OBLIVION_VISEME_COUNT],
    /// Weights for the 17 facial/eye/head modifiers (`OblivionModifier::ALL` order).
    pub modifiers: [f32; OBLIVION_MODIFIER_COUNT],
    /// Strongest active speech viseme at this instant (if any weight > `0.001`).
    pub dominant_viseme: Option<OblivionViseme>,
    /// Derived jaw/mouth openness scalar clamped to `0.0..=1.0`.
    pub mouth_openness: f32,
}

impl OblivionVisemePose {
    /// Weight of a specific speech viseme.
    pub const fn viseme_weight(&self, viseme: OblivionViseme) -> f32 {
        self.visemes[viseme.channel()]
    }

    /// Weight of a specific facial/eye/head modifier.
    pub const fn modifier_weight(&self, modifier: OblivionModifier) -> f32 {
        self.modifiers[modifier as usize]
    }
}

/// One sparse phoneme/viseme keyframe extracted from an [`OblivionLip`] timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OblivionLipKeyframe {
    pub frame_index: usize,
    pub time_seconds: f64,
    pub viseme: OblivionViseme,
    pub weight: f32,
}

/// Parsed TES4 Oblivion `.lip` file ready for mouth-viseme sampling and keyframe extraction.
#[derive(Clone, Debug, PartialEq)]
pub struct OblivionLip {
    inner: Lip,
}

impl OblivionLip {
    /// Parse raw TES4 `.lip` bytes cleanly; corrupt or truncated files return `Err` and
    /// never panic.
    pub fn parse(bytes: &[u8]) -> Result<Self, LipError> {
        let inner = Lip::parse(bytes)?;
        Ok(Self { inner })
    }

    /// Encode back to the canonical TES4 `.lip` binary representation.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.inner.to_bytes()
    }

    /// Header metadata (`version`, `flag`, `frame_count`, `start_frame`).
    pub fn header(&self) -> OblivionLipHeader {
        OblivionLipHeader {
            version: self.inner.version,
            flag: self.inner.flag,
            frame_count: self.inner.frames.len() as u32,
            start_frame: self.inner.start_frame,
        }
    }

    /// Total number of 30 FPS animation frames.
    pub fn frame_count(&self) -> usize {
        self.inner.frames.len()
    }

    /// Timestamp of the first frame in seconds relative to audio start (often slightly negative).
    pub fn start_seconds(&self) -> f64 {
        self.inner.start_seconds()
    }

    /// Timestamp of the last frame in seconds relative to audio start.
    pub fn end_seconds(&self) -> f64 {
        self.inner.end_seconds()
    }

    /// Total timeline span in seconds (`frame_count / 30.0`).
    pub fn duration_seconds(&self) -> f64 {
        self.inner.frames.len() as f64 / OBLIVION_LIP_FPS
    }

    /// Timestamp of frame `index` in seconds relative to audio start.
    pub fn frame_time(&self, index: usize) -> f64 {
        self.inner.time_of(index)
    }

    /// Sample linearly interpolated viseme and modifier weights at `seconds` after voice start.
    pub fn sample_visemes(&self, seconds: f64) -> Option<OblivionVisemePose> {
        let raw = self.inner.sample(seconds)?;
        let mut visemes = [0.0f32; OBLIVION_VISEME_COUNT];
        let mut modifiers = [0.0f32; OBLIVION_MODIFIER_COUNT];
        visemes.copy_from_slice(&raw[..OBLIVION_VISEME_COUNT]);
        modifiers.copy_from_slice(&raw[OBLIVION_VISEME_COUNT..CHANNELS]);

        let mut dominant_viseme = None;
        let mut dominant_weight = 0.001f32;
        let mut openness = 0.0f32;
        for v in OblivionViseme::ALL {
            let w = visemes[v.channel()].max(0.0);
            if w > dominant_weight {
                dominant_weight = w;
                dominant_viseme = Some(v);
            }
            openness += w * v.jaw_openness_factor();
        }
        Some(OblivionVisemePose {
            visemes,
            modifiers,
            dominant_viseme,
            mouth_openness: openness.clamp(0.0, 1.0),
        })
    }

    /// Extract sparse speech viseme keyframes (local peaks and transitions above `threshold`)
    /// sorted chronologically.
    pub fn extract_keyframes(&self, threshold: f32) -> Vec<OblivionLipKeyframe> {
        let min_w = threshold.max(0.001);
        let frames = &self.inner.frames;
        let mut out = Vec::new();
        for (fi, cur) in frames.iter().enumerate() {
            let time_seconds = self.inner.time_of(fi);
            for viseme in OblivionViseme::ALL {
                let c = viseme.channel();
                let w = cur[c];
                if w < min_w {
                    continue;
                }
                let prev = fi.checked_sub(1).and_then(|p| frames.get(p)).map_or(0.0, |f| f[c]);
                let next = frames.get(fi + 1).map_or(0.0, |f| f[c]);
                // Record local maxima and onset frames where a viseme rises above threshold.
                let is_onset = prev < min_w;
                let is_peak = w >= prev && w > next;
                if is_onset || is_peak {
                    out.push(OblivionLipKeyframe {
                        frame_index: fi,
                        time_seconds,
                        viseme,
                        weight: w,
                    });
                }
            }
        }
        out
    }

    /// Access the underlying decoded [`Lip`] representation.
    pub fn as_lip(&self) -> &Lip {
        &self.inner
    }
}

/// Speaker gender folder in Oblivion voice BSAs (`m` or `f`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OblivionGender {
    Male,
    Female,
}

impl OblivionGender {
    pub const fn folder(self) -> &'static str {
        match self {
            Self::Male => "m",
            Self::Female => "f",
        }
    }

    pub const fn from_female_flag(female: bool) -> Self {
        if female {
            Self::Female
        } else {
            Self::Male
        }
    }
}

/// Normalize an Oblivion Race EditorID, lore name, or display name to its exact lowercase
/// BSA voice folder name (e.g. `"DarkElf"` / `"Dunmer"` -> `"dark elf"`,
/// `"HighElf"` / `"Altmer"` -> `"high elf"`, `"WoodElf"` / `"Bosmer"` -> `"wood elf"`).
pub fn normalize_oblivion_race_folder(race: &str) -> String {
    let trimmed = race.trim().to_ascii_lowercase();
    let compact: String = trimmed.chars().filter(|c| !c.is_ascii_whitespace() && *c != '_' && *c != '-').collect();
    match compact.as_str() {
        "imperial" => "imperial".to_string(),
        "breton" => "breton".to_string(),
        "redguard" => "redguard".to_string(),
        "nord" => "nord".to_string(),
        "orc" | "orsimer" => "orc".to_string(),
        "highelf" | "altmer" => "high elf".to_string(),
        "darkelf" | "dunmer" => "dark elf".to_string(),
        "woodelf" | "bosmer" => "wood elf".to_string(),
        "argonian" => "argonian".to_string(),
        "khajiit" => "khajiit".to_string(),
        "dremora" => "dremora".to_string(),
        "goldensaint" | "aureal" => "golden saint".to_string(),
        "darkseducer" | "mazken" => "dark seducer".to_string(),
        "sheogorath" => "sheogorath".to_string(),
        _ => trimmed,
    }
}

/// Canonical TES4 Oblivion shared-race voice fallback folder, when a race shares voice lines
/// with another race `[documented: UESP Oblivion:Voice Actors]` and verified against
/// `Oblivion.esm` `RACE.VNAM`:
/// - `Dark Elf` (M/F) -> `High Elf`
/// - `Wood Elf` (M/F) -> `High Elf`
/// - `Khajiit` (M/F) -> `Argonian`
/// - `Orc` (M/F) -> `Nord`
/// - `Breton` (Female only) -> `Imperial` (Male Breton has distinct voice actor Ralph Cosham)
pub fn canonical_shared_race_fallback(race_folder: &str, gender: OblivionGender) -> Option<&'static str> {
    let norm = normalize_oblivion_race_folder(race_folder);
    match (norm.as_str(), gender) {
        ("dark elf" | "wood elf", _) => Some("high elf"),
        ("khajiit", _) => Some("argonian"),
        ("orc", _) => Some("nord"),
        ("breton", OblivionGender::Female) => Some("imperial"),
        _ => None,
    }
}

/// Dynamic race voice fallback map combining canonical TES4 `RACE.VNAM` rules with any
/// loaded TES4 ESM/ESP `RACE` overrides.
#[derive(Clone, Debug, Default)]
pub struct OblivionRaceVoiceMap {
    /// Lowercase normalized race folder -> `(male_fallback_folder, female_fallback_folder)`.
    overrides: HashMap<String, (Option<String>, Option<String>)>,
}

impl OblivionRaceVoiceMap {
    /// Create a map containing only the built-in vanilla Oblivion shared-race fallback rules.
    pub fn vanilla() -> Self {
        Self::default()
    }

    /// Build from a TES4 [`LoadOrder`], reading `RACE` `FULL`/`EDID` and `VNAM` subrecords.
    /// Strictly gated on `HeaderFormat::Tes4`: returns an empty map for FNV/FO3 load orders.
    pub fn from_load_order(lo: &LoadOrder) -> Self {
        let is_oblivion = lo.plugins.first().is_some_and(|p| p.format == HeaderFormat::Tes4);
        if !is_oblivion {
            return Self::default();
        }
        let mut names_by_id: HashMap<u32, String> = HashMap::new();
        let mut vnam_by_id: HashMap<u32, (Option<u32>, Option<u32>)> = HashMap::new();

        for (pi, plugin) in lo.plugins.iter().enumerate() {
            visit_records(plugin.nodes.get(1..).unwrap_or_default(), &mut |r, _| {
                if &r.header.sig != b"RACE" {
                    return;
                }
                let Some(id) = lo.to_global(pi, r.header.form_id) else {
                    return;
                };
                if r.header.flags & record_flags::DELETED != 0 {
                    names_by_id.remove(&id);
                    vnam_by_id.remove(&id);
                    return;
                }
                let Ok(subs) = r.subrecords() else {
                    return;
                };
                let zstr = |sig: &[u8; 4]| -> Option<String> {
                    let s = subs.iter().find(|sub| &sub.sig == sig)?;
                    let end = s.data.iter().position(|&b| b == 0).unwrap_or(s.data.len());
                    let text = fnv_util::text::decode(&s.data[..end]);
                    let trimmed = text.trim();
                    (!trimmed.is_empty()).then(|| normalize_oblivion_race_folder(trimmed))
                };
                if let Some(folder) = zstr(b"FULL").or_else(|| zstr(b"EDID")) {
                    names_by_id.insert(id, folder);
                }
                if let Some(vnam) = subs.iter().find(|sub| &sub.sig == b"VNAM").filter(|sub| sub.data.len() >= 8) {
                    let m_local = u32::from_le_bytes([vnam.data[0], vnam.data[1], vnam.data[2], vnam.data[3]]);
                    let f_local = u32::from_le_bytes([vnam.data[4], vnam.data[5], vnam.data[6], vnam.data[7]]);
                    let mg = (m_local != 0).then(|| lo.to_global(pi, m_local)).flatten();
                    let fg = (f_local != 0).then(|| lo.to_global(pi, f_local)).flatten();
                    vnam_by_id.insert(id, (mg, fg));
                }
            });
        }

        let mut overrides = HashMap::new();
        for (race_id, (m_id, f_id)) in vnam_by_id {
            let Some(race_name) = names_by_id.get(&race_id) else {
                continue;
            };
            let m_name = m_id.and_then(|id| names_by_id.get(&id).cloned());
            let f_name = f_id.and_then(|id| names_by_id.get(&id).cloned());
            overrides.insert(race_name.clone(), (m_name, f_name));
        }
        Self { overrides }
    }

    /// Return the ordered list of race folders to probe for `(race, gender)`:
    /// `[primary_race, optional_fallback_race]`.
    pub fn race_chain(&self, race: &str, gender: OblivionGender) -> Vec<String> {
        let primary = normalize_oblivion_race_folder(race);
        let mut chain = vec![primary.clone()];
        let fallback = self
            .overrides
            .get(&primary)
            .and_then(|(m, f)| match gender {
                OblivionGender::Male => m.clone(),
                OblivionGender::Female => f.clone(),
            })
            .or_else(|| canonical_shared_race_fallback(&primary, gender).map(str::to_string));
        if let Some(fb) = fallback {
            if fb != primary {
                chain.push(fb);
            }
        }
        chain
    }
}

/// Parameters identifying a single Oblivion dialogue response voice/lip pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OblivionVoiceRequest<'a> {
    pub plugin: &'a str,
    pub race: &'a str,
    pub gender: OblivionGender,
    pub quest_edid: &'a str,
    pub topic_edid: &'a str,
    pub info_form_id: u32,
    pub response_index: u8,
    /// Optional preferred depth-7 subfolder (e.g. `Some("altvoice")` or `Some("beggar")`).
    pub preferred_alt_voice: Option<&'a str>,
}

/// Ordered candidate `.mp3` and `.lip` paths generated for an [`OblivionVoiceRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OblivionVoiceCandidates {
    pub mp3_paths: Vec<String>,
    pub lip_paths: Vec<String>,
}

/// Resolved live voice and/or lip-sync asset paths found in a [`Vfs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OblivionResolvedVoice {
    pub mp3_path: Option<String>,
    pub lip_path: Option<String>,
    pub used_fallback_race: bool,
}

/// Canonical TES4 Oblivion voice (`.mp3`) and lip-sync (`.lip`) path resolver supporting
/// exact race lookup, depth-7 alt/beggar variants, and shared-race voice fallbacks.
#[derive(Clone, Debug, Default)]
pub struct OblivionVoiceResolver {
    race_map: OblivionRaceVoiceMap,
}

impl OblivionVoiceResolver {
    pub fn vanilla() -> Self {
        Self {
            race_map: OblivionRaceVoiceMap::vanilla(),
        }
    }

    pub fn with_race_map(race_map: OblivionRaceVoiceMap) -> Self {
        Self { race_map }
    }

    pub fn from_load_order(lo: &LoadOrder) -> Self {
        Self {
            race_map: OblivionRaceVoiceMap::from_load_order(lo),
        }
    }

    /// Generate all candidate `.mp3` and `.lip` paths in priority order (primary race first,
    /// optional altvoice/beggar variants, then shared-race fallback).
    pub fn candidates(&self, req: &OblivionVoiceRequest<'_>) -> OblivionVoiceCandidates {
        let races = self.race_map.race_chain(req.race, req.gender);
        let gender = req.gender.folder();
        let mut mp3_paths = Vec::new();
        let mut lip_paths = Vec::new();

        let mut alt_order: Vec<Option<&str>> = Vec::with_capacity(4);
        if let Some(pref) = req.preferred_alt_voice.filter(|s| !s.is_empty()) {
            alt_order.push(Some(pref));
        }
        alt_order.push(None);
        for extra in ["altvoice", "beggar"] {
            if !alt_order.contains(&Some(extra)) {
                alt_order.push(Some(extra));
            }
        }

        for race in &races {
            for &alt in &alt_order {
                mp3_paths.push(oblivion_voice_path(
                    req.plugin,
                    race,
                    gender,
                    alt,
                    req.quest_edid,
                    req.topic_edid,
                    req.info_form_id,
                    req.response_index,
                    "mp3",
                ));
                lip_paths.push(oblivion_voice_path(
                    req.plugin,
                    race,
                    gender,
                    alt,
                    req.quest_edid,
                    req.topic_edid,
                    req.info_form_id,
                    req.response_index,
                    "lip",
                ));
            }
        }
        OblivionVoiceCandidates { mp3_paths, lip_paths }
    }

    /// Resolve the first existing `.mp3` and `.lip` pair in `vfs` (e.g. opened over
    /// `Oblivion - Voices1.bsa` and `Oblivion - Voices2.bsa`).
    pub fn resolve_in_vfs(&self, vfs: &Vfs, req: &OblivionVoiceRequest<'_>) -> OblivionResolvedVoice {
        let primary_race = normalize_oblivion_race_folder(req.race);
        let primary_prefix = format!(
            "sound\\voice\\{}\\{}\\{}\\",
            req.plugin.to_ascii_lowercase(),
            primary_race,
            req.gender.folder()
        );
        let cands = self.candidates(req);
        let mp3_path = cands.mp3_paths.iter().find(|p| vfs.exists(p)).cloned();
        // Prefer the `.lip` paired with the matched `.mp3`, else first existing `.lip`.
        let paired_lip = mp3_path
            .as_deref()
            .and_then(|p| p.strip_suffix(".mp3"))
            .map(|stem| format!("{stem}.lip"))
            .filter(|p| vfs.exists(p));
        let lip_path = paired_lip.or_else(|| cands.lip_paths.iter().find(|p| vfs.exists(p)).cloned());
        let used_fallback_race = mp3_path
            .as_deref()
            .or(lip_path.as_deref())
            .is_some_and(|p| !p.starts_with(&primary_prefix));
        OblivionResolvedVoice {
            mp3_path,
            lip_path,
            used_fallback_race,
        }
    }
}
