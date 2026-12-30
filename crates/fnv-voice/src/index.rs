//! What the records say about each dialogue line's sound: the names its path is built
//! from (docs/spec-notes/voice.md §2) and who speaks with which voice type.

use crate::path::{oblivion_voice_path, voice_path, voice_stem, OBLIVION_SOUND_EXTENSIONS, SOUND_EXTENSIONS};
use fnv_esm::raw::{group_type, record_flags, visit_records, HeaderFormat, Subrecord};
use fnv_esm::LoadOrder;
use std::collections::{BTreeMap, HashMap, HashSet};

/// One response of a line (INFO `TRDT` with the `NAM1` after it).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Response {
    /// `TRDT` response number: the last part of the file name [documented: xEdit
    /// "Response number", schema `gameplay.json`; observed as the file name's last
    /// number, voice.md §2].
    pub number: u8,
    /// `TRDT` sound: a SOUN the response names [documented: xEdit "Sound"; what the game
    /// does with it is not established, voice.md §6].
    pub sound: Option<u32>,
    /// Characters of the response text.
    pub chars: usize,
    /// Which consonant letter groups the text has (`lip::letter_groups`; used to check
    /// the `.lip` channels against the text, docs/spec-notes/lipsync.md §3.1).
    pub letters: u16,
}

/// A dialogue line (INFO), winning definition.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    /// `QSTI`.
    pub quest: Option<u32>,
    /// The DIAL whose "topic children" group holds the line.
    pub topic: Option<u32>,
    /// `ANAM`: the base form the line is restricted to.
    pub speaker: Option<u32>,
    /// In record order (the order of `fnv_game::data::InfoDef::response_chars`).
    pub responses: Vec<Response>,
}

/// The dialogue lines of a load order with what their sound paths are built from.
/// FormIDs are load-order ("global") ones.
#[derive(Debug, Clone, Default)]
pub struct VoiceIndex {
    /// Plugin file names in load order.
    pub plugins: Vec<String>,
    pub lines: HashMap<u32, Line>,
    /// Editor IDs of quests (QUST) and topics (DIAL).
    pub edids: HashMap<u32, String>,
    /// Voice types (VTYP) by FormID: the Editor ID is the folder name [observed: every
    /// voice folder of the owner's archives is a VTYP Editor ID, voice.md §2.1].
    pub voice_types: BTreeMap<u32, String>,
    /// Base form → its own voice type: NPC_ and CREA `VTCK`, TACT `VNAM` [documented:
    /// xEdit "Voice" / "Voice Type", schemas `gameplay.json`, `placed.json`].
    pub speakers: HashMap<u32, u32>,
    /// NPC_ and CREA `TPLT`, for those whose `ACBS` template flags have Traits set: the
    /// voice type is one of the traits the template then supplies [documented: xEdit
    /// hides race, sex, voice, height and weight when the flag is set,
    /// docs/spec-notes/actors.md §1].
    pub trait_templates: HashMap<u32, u32>,
    /// Every NPC_, CREA and TACT seen.
    pub speaker_forms: HashSet<u32>,
    /// True when built from a TES4 (Oblivion) load order (`sound\voice\<plugin>\<race>\<gender>\`).
    pub is_oblivion: bool,
    /// Oblivion synthetic voice-type FormID -> `(own_race_lower, Option<vnam_fallback_race_lower>, gender_folder)`.
    pub oblivion_voices: HashMap<u32, (String, Option<String>, String)>,
}

fn formid(lo: &LoadOrder, pi: usize, s: &Subrecord) -> Option<u32> {
    let local = u32::from_le_bytes(s.data.get(0..4)?.try_into().ok()?);
    if local == 0 {
        return None;
    }
    lo.to_global(pi, local)
}

fn zstring_len(data: &[u8]) -> usize {
    data.iter().position(|&b| b == 0).unwrap_or(data.len())
}

impl VoiceIndex {
    /// Read a load order: later plugins replace earlier definitions of the same record.
    pub fn build(lo: &LoadOrder) -> VoiceIndex {
        let is_oblivion = lo.plugins.first().is_some_and(|p| p.format == HeaderFormat::Tes4);
        let mut ix = VoiceIndex {
            plugins: lo.plugins.iter().map(|p| p.name.clone()).collect(),
            is_oblivion,
            ..VoiceIndex::default()
        };
        let mut deleted_topics = HashSet::new();
        let mut races: HashMap<u32, String> = HashMap::new();
        let mut race_voice_overrides: HashMap<u32, (Option<u32>, Option<u32>)> = HashMap::new();
        let mut npc_race_gender: HashMap<u32, (u32, bool)> = HashMap::new();
        for (pi, p) in lo.plugins.iter().enumerate() {
            visit_records(p.nodes.get(1..).unwrap_or_default(), &mut |r, groups| {
                let sig = &r.header.sig;
                if !matches!(sig, b"INFO" | b"QUST" | b"DIAL" | b"VTYP" | b"NPC_" | b"CREA" | b"TACT" | b"RACE") {
                    return;
                }
                let Some(id) = lo.to_global(pi, r.header.form_id) else { return };
                let deleted = r.header.flags & record_flags::DELETED != 0;
                if sig == b"DIAL" {
                    if deleted {
                        deleted_topics.insert(id);
                    } else {
                        deleted_topics.remove(&id);
                    }
                }
                if deleted {
                    ix.lines.remove(&id);
                    ix.speakers.remove(&id);
                    ix.trait_templates.remove(&id);
                    ix.speaker_forms.remove(&id);
                    ix.edids.remove(&id);
                    ix.voice_types.remove(&id);
                    npc_race_gender.remove(&id);
                    races.remove(&id);
                    race_voice_overrides.remove(&id);
                    return;
                }
                let Ok(subs) = r.subrecords() else { return };
                let edid = || {
                    let s = subs.iter().find(|s| &s.sig == b"EDID")?;
                    Some(fnv_util::text::decode(&s.data[..zstring_len(&s.data)]))
                };
                match sig {
                    b"INFO" => {
                        let topic = groups
                            .iter()
                            .rev()
                            .find(|g| g.group_type == group_type::TOPIC_CHILDREN)
                            .and_then(|g| lo.to_global(pi, g.label_u32()));
                        let mut line = Line { topic, ..Line::default() };
                        for s in &subs {
                            match &s.sig {
                                b"QSTI" => line.quest = formid(lo, pi, s),
                                b"ANAM" => line.speaker = formid(lo, pi, s),
                                // Response number at byte 12, sound at 16 [documented:
                                // xEdit INFO TRDT, schema `gameplay.json`].
                                b"TRDT" if s.data.len() > 12 => {
                                    let sound = s.data.get(16..20).and_then(|b| {
                                        let local = u32::from_le_bytes(b.try_into().ok()?);
                                        (local != 0).then(|| lo.to_global(pi, local)).flatten()
                                    });
                                    line.responses.push(Response { number: s.data[12], sound, chars: 0, letters: 0 });
                                }
                                b"NAM1" => {
                                    if let Some(r) = line.responses.last_mut() {
                                        r.chars = zstring_len(&s.data);
                                        r.letters = crate::lip::letter_groups(&fnv_util::text::decode(&s.data[..r.chars]));
                                    }
                                }
                                _ => {}
                            }
                        }
                        ix.lines.insert(id, line);
                    }
                    b"QUST" | b"DIAL" => {
                        if let Some(e) = edid() {
                            ix.edids.insert(id, e);
                        }
                    }
                    b"VTYP" => {
                        if let Some(e) = edid() {
                            ix.voice_types.insert(id, e);
                        }
                    }
                    b"RACE" => {
                        if is_oblivion {
                            let full = subs
                                .iter()
                                .find(|s| &s.sig == b"FULL")
                                .map(|s| fnv_util::text::decode(&s.data[..zstring_len(&s.data)]))
                                .filter(|s| !s.trim().is_empty());
                            if let Some(name) = full.or_else(edid) {
                                races.insert(id, name.trim().to_ascii_lowercase());
                            }
                            if let Some(vnam) = subs.iter().find(|s| &s.sig == b"VNAM").filter(|s| s.data.len() >= 8) {
                                let m = u32::from_le_bytes([vnam.data[0], vnam.data[1], vnam.data[2], vnam.data[3]]);
                                let f = u32::from_le_bytes([vnam.data[4], vnam.data[5], vnam.data[6], vnam.data[7]]);
                                let mg = (m != 0).then(|| lo.to_global(pi, m)).flatten();
                                let fg = (f != 0).then(|| lo.to_global(pi, f)).flatten();
                                race_voice_overrides.insert(id, (mg, fg));
                            }
                        }
                    }
                    _ => {
                        let voice_sig: &[u8; 4] = if sig == b"TACT" { b"VNAM" } else { b"VTCK" };
                        match subs.iter().find(|s| &s.sig == voice_sig).and_then(|s| formid(lo, pi, s)) {
                            Some(v) => ix.speakers.insert(id, v),
                            None => ix.speakers.remove(&id),
                        };
                        ix.speaker_forms.insert(id);
                        if is_oblivion && sig == b"NPC_" {
                            if let Some(race) = subs.iter().find(|s| &s.sig == b"RNAM").and_then(|s| formid(lo, pi, s)) {
                                // Oblivion ACBS is 16 bytes; flags u32 bit 0 is Female.
                                let female = subs
                                    .iter()
                                    .find(|s| &s.sig == b"ACBS")
                                    .and_then(|s| s.data.first())
                                    .is_some_and(|b| b & 1 != 0);
                                npc_race_gender.insert(id, (race, female));
                            }
                        } else if !is_oblivion {
                            // ACBS template flags: u16 at byte 22, bit 0 Traits [documented:
                            // xEdit NPC_/CREA ACBS, schema `gameplay.json`].
                            let traits = sig != b"TACT"
                                && subs.iter().find(|s| &s.sig == b"ACBS").and_then(|s| s.data.get(22)).is_some_and(|b| b & 1 != 0);
                            match subs.iter().find(|s| &s.sig == b"TPLT" && traits).and_then(|s| formid(lo, pi, s)) {
                                Some(t) => ix.trait_templates.insert(id, t),
                                None => ix.trait_templates.remove(&id),
                            };
                        }
                    }
                }
            });
        }
        // A deleted topic takes its lines with it, as in the game's data (#10470).
        ix.lines.retain(|_, l| !l.topic.is_some_and(|t| deleted_topics.contains(&t)));
        if is_oblivion && ix.voice_types.is_empty() && !npc_race_gender.is_empty() {
            let mut key_to_id: BTreeMap<(String, Option<String>, String), u32> = BTreeMap::new();
            let mut next_id: u32 = 0xF000_0001;
            let mut npc_ids: Vec<u32> = npc_race_gender.keys().copied().collect();
            npc_ids.sort_unstable();
            for npc_id in npc_ids {
                if ix.speakers.contains_key(&npc_id) {
                    continue;
                }
                let (race_id, female) = npc_race_gender[&npc_id];
                let override_race = race_voice_overrides
                    .get(&race_id)
                    .and_then(|&(m, f)| if female { f } else { m });
                let own_name = races.get(&race_id).cloned();
                let fallback_name = override_race
                    .filter(|&ov| ov != race_id)
                    .and_then(|ov| races.get(&ov).cloned());
                let (primary_race, secondary_race) = match (own_name, fallback_name) {
                    (Some(own), Some(fb)) if own != fb => (own, Some(fb)),
                    (Some(own), _) => (own, None),
                    (None, Some(fb)) => (fb, None),
                    (None, None) => continue,
                };
                let gender = if female { "f" } else { "m" }.to_string();
                let key = (primary_race.clone(), secondary_race.clone(), gender.clone());
                let vt_id = *key_to_id.entry(key.clone()).or_insert_with(|| {
                    let id = next_id;
                    next_id = next_id.saturating_add(1);
                    ix.voice_types.insert(id, format!("{primary_race}\\{gender}"));
                    ix.oblivion_voices.insert(id, key.clone());
                    id
                });
                ix.speakers.insert(npc_id, vt_id);
            }
        }
        ix
    }

    /// File name of the plugin that owns a FormID (its load-order byte).
    pub fn plugin_of(&self, form: u32) -> Option<&str> {
        self.plugins.get((form >> 24) as usize).map(String::as_str)
    }

    /// The voice type an actor base or talking activator speaks with: its template's
    /// when the template supplies its traits and is an actor record, else its own. A
    /// template that is a levelled list picks its actor at run time; the record's own
    /// voice type stands in then [hypothesis, voice.md §7]. A game resolves the list first
    /// and passes the picked entry (`fnv_game::Game::voice_base`), so this fallback is for
    /// tools that see only a base form.
    pub fn voice_of(&self, base: u32) -> Option<u32> {
        let mut b = base;
        for _ in 0..8 {
            match self.trait_templates.get(&b) {
                Some(t) if self.speaker_forms.contains(t) => b = *t,
                _ => break,
            }
        }
        self.speakers.get(&b).copied()
    }

    /// File name (no extension) of response `response` (index in record order) of a line.
    /// `None` when the line, the response, or the Editor ID of its quest or topic is
    /// missing.
    pub fn stem(&self, info: u32, response: usize) -> Option<String> {
        let line = self.lines.get(&info)?;
        let r = line.responses.get(response)?;
        Some(voice_stem(self.edids.get(&line.quest?)?, self.edids.get(&line.topic?)?, info, r.number))
    }

    /// The paths a response's sound can have for a voice type, one per extension of
    /// [`SOUND_EXTENSIONS`], in the plugin folder of the line's FormID [observed: the 38
    /// sounds of base-game lines that a DLC plugin overrides are in the base game's
    /// folder; hypothesis: the game never looks in the overriding plugin's, voice.md §3].
    pub fn paths(&self, info: u32, response: usize, voice_type: u32) -> Vec<String> {
        let (Some(line), Some(plugin)) = (self.lines.get(&info), self.plugin_of(info)) else {
            return Vec::new();
        };
        let (Some(r), Some(quest), Some(topic)) =
            (line.responses.get(response), line.quest.and_then(|q| self.edids.get(&q)), line.topic.and_then(|t| self.edids.get(&t)))
        else {
            return Vec::new();
        };
        if self.is_oblivion {
            let entry = self
                .oblivion_voices
                .get(&voice_type)
                .map(|(own, fb, g)| (own.as_str(), fb.as_deref(), g.as_str()))
                .or_else(|| {
                    self.voice_types
                        .get(&voice_type)
                        .and_then(|v| v.split_once('\\'))
                        .map(|(r, g)| (r, None, g))
                });
            let Some((own_race, fallback_race, gender)) = entry else {
                return Vec::new();
            };
            // Always probe the speaker's OWN race folder (root, altvoice, beggar) BEFORE the
            // `RACE.VNAM` fallback race (unlocks 60,121 Dark Elf / Wood Elf / Khajiit / Orc /
            // Breton female MP3s in Oblivion - Voices*.bsa).
            let mut out = Vec::with_capacity(OBLIVION_SOUND_EXTENSIONS.len() * 6);
            for race in std::iter::once(own_race).chain(fallback_race.filter(|&fb| fb != own_race)) {
                for alt in [None, Some("altvoice"), Some("beggar")] {
                    for ext in OBLIVION_SOUND_EXTENSIONS {
                        out.push(oblivion_voice_path(plugin, race, gender, alt, quest, topic, info, r.number, ext));
                    }
                }
            }
            return out;
        }
        let Some(voice) = self.voice_types.get(&voice_type) else {
            return Vec::new();
        };
        SOUND_EXTENSIONS.iter().map(|ext| voice_path(plugin, voice, quest, topic, info, r.number, ext)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oblivion_paths_use_race_gender_and_alt_fallbacks() {
        let mut ix = VoiceIndex {
            plugins: vec!["Oblivion.esm".into()],
            is_oblivion: true,
            ..Default::default()
        };
        ix.edids.insert(1, "MS14LongQuestNameExceedingFNV".into());
        ix.edids.insert(2, "ReturnHomeWithLongTopic".into());
        ix.lines.insert(
            0x0001_C1CD,
            Line {
                quest: Some(1),
                topic: Some(2),
                speaker: None,
                responses: vec![Response { number: 1, sound: None, chars: 5, letters: 0 }],
            },
        );
        let vt = 0xF000_0001;
        ix.voice_types.insert(vt, "dark elf\\f".into());
        ix.oblivion_voices.insert(vt, ("dark elf".into(), Some("high elf".into()), "f".into()));
        let paths = ix.paths(0x0001_C1CD, 0, vt);
        assert_eq!(
            paths,
            vec![
                "sound\\voice\\oblivion.esm\\dark elf\\f\\ms14longquestnameexceedingfnv_returnhomewithlongtopic_0001c1cd_1.mp3",
                "sound\\voice\\oblivion.esm\\dark elf\\f\\altvoice\\ms14longquestnameexceedingfnv_returnhomewithlongtopic_0001c1cd_1.mp3",
                "sound\\voice\\oblivion.esm\\dark elf\\f\\beggar\\ms14longquestnameexceedingfnv_returnhomewithlongtopic_0001c1cd_1.mp3",
                "sound\\voice\\oblivion.esm\\high elf\\f\\ms14longquestnameexceedingfnv_returnhomewithlongtopic_0001c1cd_1.mp3",
                "sound\\voice\\oblivion.esm\\high elf\\f\\altvoice\\ms14longquestnameexceedingfnv_returnhomewithlongtopic_0001c1cd_1.mp3",
                "sound\\voice\\oblivion.esm\\high elf\\f\\beggar\\ms14longquestnameexceedingfnv_returnhomewithlongtopic_0001c1cd_1.mp3",
            ]
        );
    }
}
