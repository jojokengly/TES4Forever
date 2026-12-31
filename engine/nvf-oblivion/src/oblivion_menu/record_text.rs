//! Generic, record-driven text for Oblivion menus.
//!
//! * Loading-screen tips: delegated directly to [`fnv_world::loadscreen::load_screens`]
//!   (winning, non-deleted `LSCR` records decoded through `fnv_esm`'s configured text
//!   encoding, sharing the exact same reader as `nvf-play::loading`).
//! * Chargen descriptions: the winning `SKIL` records' `DESC` and `DATA` specialization,
//!   indexed directly by `OblivionSpecialization` / `OblivionSkill` enum variants (never
//!   reverse-mapped through English display labels).
//!
//! No FormID, EditorID, name or prose is embedded here; every string comes from the
//! player's load order.

use fnv_esm::{LoadOrder, Schema};
use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionRpgData, OblivionSkill, OblivionSpecialization};
use fnv_oblivion::gmst::OblivionGmstTable;
use fnv_world::loadscreen::LoadScreen;
use std::sync::{Arc, RwLock};

/// One winning loading-screen record's player-facing content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadingTip {
    pub form_id: u32,
    pub tip: String,
    /// Raw `LSCR.ICON` path as authored.
    pub icon: Option<String>,
}

/// Convert winning [`LoadScreen`] records (from [`fnv_world::loadscreen::load_screens`])
/// into loading tips, skipping any record with a blank `DESC`.
pub fn tips_from_load_screens(screens: &[LoadScreen]) -> Vec<LoadingTip> {
    screens
        .iter()
        .filter_map(|s| {
            let tip = s.text.trim();
            if tip.is_empty() {
                return None;
            }
            Some(LoadingTip {
                form_id: s.form_id,
                tip: tip.to_string(),
                icon: s.texture.as_deref().map(str::trim).filter(|i| !i.is_empty()).map(str::to_string),
            })
        })
        .collect()
}

/// Read every winning, non-deleted `LSCR` tip via the shared [`fnv_world::loadscreen`]
/// reader (using configured plugin text decoding rather than raw byte casts).
pub fn read_loading_tips(lo: &LoadOrder, schema: &Schema) -> Vec<LoadingTip> {
    let screens = fnv_world::loadscreen::load_screens(lo, schema);
    tips_from_load_screens(&screens)
}

/// File stem of an asset path in either slash style, lower-cased first so any mixed-case
/// `.dds` extension (`.DdS`, `.DDS`, etc.) normalizes identically.
pub fn asset_stem(path: &str) -> String {
    let lower = path.rsplit(['/', '\\']).next().unwrap_or(path).to_ascii_lowercase();
    lower.strip_suffix(".dds").unwrap_or(&lower).to_string()
}

/// Choose the tip for a loading illustration: the `LSCR` whose `ICON` is that art when one
/// exists, otherwise a stable pick by `seed` over the loaded tips. `None` when no `LSCR`
/// carries a tip (the band stays empty rather than inventing text).
pub fn pick_loading_tip<'a>(tips: &'a [LoadingTip], art_path: Option<&str>, seed: u32) -> Option<&'a LoadingTip> {
    if tips.is_empty() {
        return None;
    }
    if let Some(stem) = art_path.map(asset_stem) {
        if let Some(hit) = tips.iter().find(|t| t.icon.as_deref().is_some_and(|i| asset_stem(i) == stem)) {
            return Some(hit);
        }
    }
    tips.get(seed as usize % tips.len())
}

/// Resolved tip text for `art_path` (empty when the load order has no `LSCR` tips).
pub fn loading_tip_text(tips: &[LoadingTip], art_path: Option<&str>, seed: u32) -> String {
    pick_loading_tip(tips, art_path, seed).map(|t| t.tip.clone()).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Chargen (custom class) descriptions
// ---------------------------------------------------------------------------

/// One loaded `SKIL` as the class pages need it, keyed by canonical [`OblivionSkill`] enum
/// rather than presentation strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillText {
    pub skill: OblivionSkill,
    pub specialization: OblivionSpecialization,
    pub display_name: String,
    pub description: String,
}

static CHARGEN_TEXT: RwLock<Option<Arc<Vec<SkillText>>>> = RwLock::new(None);

/// Publish the winning `SKIL` records for the chargen pages (called once per run when the
/// menu cache loads).
pub fn publish_skill_text(rpg: &OblivionRpgData) {
    let list: Vec<SkillText> = rpg
        .skills
        .values()
        .map(|d| SkillText {
            skill: d.skill,
            specialization: d.specialization,
            display_name: d.skill.name().to_string(),
            description: d.description.trim().to_string(),
        })
        .collect();
    if let Ok(mut slot) = CHARGEN_TEXT.write() {
        *slot = Some(Arc::new(list));
    }
}

fn published() -> Option<Arc<Vec<SkillText>>> {
    CHARGEN_TEXT.read().ok().and_then(|s| s.clone())
}

/// Description lines for a [`OblivionSpecialization`]: the skills the loaded `SKIL` records
/// file under `spec`, joined in skill order using each entry's presentation name.
pub fn specialization_text_for(skills: &[SkillText], spec: OblivionSpecialization) -> String {
    let mut names: Vec<(OblivionSkill, &str)> = skills
        .iter()
        .filter(|s| s.specialization == spec)
        .map(|s| {
            let label = if s.display_name.trim().is_empty() { s.skill.name() } else { s.display_name.as_str() };
            (s.skill, label)
        })
        .collect();
    names.sort_by_key(|(skill, _)| *skill);
    names.into_iter().map(|(_, n)| n).collect::<Vec<_>>().join(", ")
}

/// The loaded `SKIL.DESC` for canonical [`OblivionSkill`] `skill`.
pub fn skill_text_for(skills: &[SkillText], skill: OblivionSkill) -> String {
    skills
        .iter()
        .find(|s| s.skill == skill)
        .map(|s| s.description.clone())
        .unwrap_or_default()
}

/// Loaded `SKIL.DESC` for `skill` from the published winning records (empty when no `SKIL`
/// record carries a description, so callers can omit the paragraph cleanly).
pub fn skill_description(skill: OblivionSkill) -> String {
    published().map(|skills| skill_text_for(&skills, skill)).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Attribute descriptions (winning GMST strings)
// ---------------------------------------------------------------------------

/// Candidate GMST editor ids for an attribute's description paragraph, in lookup order.
/// `sAttributeDesc<Attr>` holds the real player-facing descriptions in TES4 masters (while
/// legacy `s<Attr>Description` entries may hold unused placeholder text), so prefer
/// `sAttributeDesc*` first and fall back to `s*Description` only when absent.
/// The attribute is identified by enum variant, never by its display label.
fn attribute_description_keys(attr: OblivionAttribute) -> [&'static str; 2] {
    match attr {
        OblivionAttribute::Strength => ["sAttributeDescStrength", "sStrengthDescription"],
        OblivionAttribute::Intelligence => ["sAttributeDescIntelligence", "sIntelligenceDescription"],
        OblivionAttribute::Willpower => ["sAttributeDescWillpower", "sWillpowerDescription"],
        OblivionAttribute::Agility => ["sAttributeDescAgility", "sAgilityDescription"],
        OblivionAttribute::Speed => ["sAttributeDescSpeed", "sSpeedDescription"],
        OblivionAttribute::Endurance => ["sAttributeDescEndurance", "sEnduranceDescription"],
        OblivionAttribute::Personality => ["sAttributeDescPersonality", "sPersonalityDescription"],
        OblivionAttribute::Luck => ["sAttributeDescLuck", "sLuckDescription"],
    }
}

/// Attribute description read strictly from the loaded (winning) `GMST` strings; empty when
/// the load order defines none. No prose is embedded here.
pub fn attribute_description_from(table: Option<&OblivionGmstTable>, attr: OblivionAttribute) -> String {
    let Some(table) = table else { return String::new() };
    attribute_description_keys(attr)
        .iter()
        .find_map(|k| table.get_loaded_str(k).map(str::trim).filter(|s| !s.is_empty()))
        .map(str::to_string)
        .unwrap_or_default()
}

static ATTRIBUTE_TEXT: RwLock<Option<Arc<Vec<String>>>> = RwLock::new(None);

/// Publish the winning attribute description strings (indexed like [`OblivionAttribute::ALL`]).
pub fn publish_attribute_text(table: Option<&OblivionGmstTable>) {
    let list: Vec<String> =
        OblivionAttribute::ALL.iter().map(|&a| attribute_description_from(table, a)).collect();
    if let Ok(mut slot) = ATTRIBUTE_TEXT.write() {
        *slot = Some(Arc::new(list));
    }
}

fn published_attribute_text(cursor: usize) -> String {
    ATTRIBUTE_TEXT
        .read()
        .ok()
        .and_then(|s| s.clone())
        .and_then(|l| l.get(cursor).cloned())
        .unwrap_or_default()
}

/// Description for the highlighted row of a custom-class page (`0` Specialization,
/// `1` Favored Attributes via loaded GMST strings, `2` Major Skills), resolved
/// directly from `cursor` into [`OblivionSpecialization::ALL`] / [`OblivionAttribute::ALL`] /
/// [`OblivionSkill::ALL`].
pub fn class_page_description(page: usize, cursor: usize) -> String {
    if page == 1 {
        return published_attribute_text(cursor);
    }
    let Some(skills) = published() else { return String::new() };
    match page {
        0 => OblivionSpecialization::ALL
            .get(cursor)
            .map(|&spec| specialization_text_for(&skills, spec))
            .unwrap_or_default(),
        _ => OblivionSkill::ALL
            .get(cursor)
            .map(|&skill| skill_text_for(&skills, skill))
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_esm::{Plugin, Subrecord};

    fn tes4_lscr_plugin(name: &str, masters: &[&str], records: &[(u32, u32, &[u8], Option<&[u8]>)]) -> Plugin {
        let mut hdr_subs = vec![Subrecord {
            sig: *b"HEDR",
            data: {
                let mut d = Vec::new();
                d.extend_from_slice(&1.0f32.to_le_bytes());
                d.extend_from_slice(&(records.len() as u32).to_le_bytes());
                d.extend_from_slice(&0x0000_2000u32.to_le_bytes());
                d
            },
            extended: false,
        }];
        for m in masters {
            let mut nm = m.as_bytes().to_vec();
            nm.push(0);
            hdr_subs.push(Subrecord { sig: *b"MAST", data: nm, extended: false });
            hdr_subs.push(Subrecord { sig: *b"DATA", data: 0u64.to_le_bytes().to_vec(), extended: false });
        }
        let hdr_payload = fnv_esm::raw::write_subrecords(&hdr_subs);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(hdr_payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&hdr_payload);

        let mut recs = Vec::new();
        for &(form_id, flags, desc, icon) in records {
            let mut subs = Vec::new();
            let mut d = desc.to_vec();
            d.push(0);
            subs.push(Subrecord { sig: *b"DESC", data: d, extended: false });
            if let Some(ic) = icon {
                let mut i = ic.to_vec();
                i.push(0);
                subs.push(Subrecord { sig: *b"ICON", data: i, extended: false });
            }
            let payload = fnv_esm::raw::write_subrecords(&subs);
            recs.extend_from_slice(b"LSCR");
            recs.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            recs.extend_from_slice(&flags.to_le_bytes());
            recs.extend_from_slice(&form_id.to_le_bytes());
            recs.extend_from_slice(&0u32.to_le_bytes());
            recs.extend_from_slice(&payload);
        }
        let grup_size = (20 + recs.len()) as u32;
        bytes.extend_from_slice(b"GRUP");
        bytes.extend_from_slice(&grup_size.to_le_bytes());
        bytes.extend_from_slice(b"LSCR");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&recs);
        Plugin::parse(&bytes, name.to_string()).expect("synthetic LSCR plugin parses")
    }

    #[test]
    fn shared_lscr_reader_decodes_cp1252_overrides_and_respects_deleted_winners() {
        // Windows-1252 0x92 is typographic apostrophe U+2019 (NOT U+0092 control char).
        let base = tes4_lscr_plugin(
            "SynthBase.esm",
            &[],
            &[
                (0x0000_0901, 0, b"Base tip A", Some(b"Loading\\Load_One.DdS")),
                (0x0000_0902, 0, b"To be deleted", Some(b"Loading\\Load_Two.dds")),
            ],
        );
        let ovr = tes4_lscr_plugin(
            "SynthOvr.esp",
            &["SynthBase.esm"],
            &[
                (0x0000_0901, 0, b"Traveler\x92s guild tip", Some(b"Loading\\Load_One.DdS")),
                (0x0000_0902, 0x20, b"Deleted winner", Some(b"Loading\\Load_Two.dds")),
            ],
        );
        let plugins = [base, ovr];
        let lo = LoadOrder::new(&plugins).expect("load order");
        let schema_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("schemas")
            .join("oblivion");
        let schema = Schema::load_dir(&schema_dir).expect("oblivion schema loads");
        let tips = read_loading_tips(&lo, &schema);
        assert_eq!(tips.len(), 1, "deleted LSCR winner must be excluded");
        assert_eq!(tips[0].tip, "Traveler\u{2019}s guild tip", "Windows-1252 0x92 must decode to U+2019");
        assert_eq!(
            loading_tip_text(&tips, Some(r"textures\menus\loading\load_one.dDs"), 0),
            "Traveler\u{2019}s guild tip",
            "mixed-case .DdS / .dDs extensions must match"
        );
    }

    #[test]
    fn tip_choice_prefers_matching_icon_stem_and_is_independent_of_names() {
        let tips = vec![
            LoadingTip { form_id: 1, tip: "alpha".into(), icon: Some("Loading\\Load_One.DdS".into()) },
            LoadingTip { form_id: 2, tip: "beta".into(), icon: Some("loading\\load_two.dds".into()) },
        ];
        assert_eq!(loading_tip_text(&tips, Some(r"textures\menus\loading\load_two.DDS"), 0), "beta");
        assert_eq!(loading_tip_text(&tips, Some("textures/menus/loading/LOAD_ONE.dds"), 1), "alpha");
        assert_eq!(loading_tip_text(&tips, Some("textures/other.dds"), 3), "beta");
        assert_eq!(loading_tip_text(&tips, None, 2), "alpha");
    }

    #[test]
    fn no_lscr_means_no_invented_tip() {
        assert_eq!(loading_tip_text(&[], Some("a.dds"), 0), "");
    }

    #[test]
    fn enum_based_class_lookup_works_regardless_of_translated_display_names() {
        let skills = vec![
            SkillText {
                skill: OblivionSkill::Blade,
                specialization: OblivionSpecialization::Combat,
                display_name: "Lame".into(),
                description: "desc-lame".into(),
            },
            SkillText {
                skill: OblivionSkill::Alchemy,
                specialization: OblivionSpecialization::Magic,
                display_name: "Alchimie".into(),
                description: "desc-alchimie".into(),
            },
        ];
        assert_eq!(specialization_text_for(&skills, OblivionSpecialization::Combat), "Lame");
        assert_eq!(specialization_text_for(&skills, OblivionSpecialization::Magic), "Alchimie");
        assert_eq!(specialization_text_for(&skills, OblivionSpecialization::Stealth), "");
        assert_eq!(skill_text_for(&skills, OblivionSkill::Alchemy), "desc-alchimie");
        assert_eq!(skill_text_for(&skills, OblivionSkill::Sneak), "");
    }

    #[test]
    fn remapped_specialization_follows_the_record_not_a_table() {
        let skills = vec![SkillText {
            skill: OblivionSkill::Blade,
            specialization: OblivionSpecialization::Stealth,
            display_name: "Blade".into(),
            description: String::new(),
        }];
        assert_eq!(specialization_text_for(&skills, OblivionSpecialization::Stealth), "Blade");
        assert_eq!(specialization_text_for(&skills, OblivionSpecialization::Combat), "");
    }

    #[test]
    fn attribute_description_reads_loaded_gmst_and_winning_override() {
        use fnv_oblivion::gmst::GmstValue;
        let mut table = OblivionGmstTable::empty();
        // When both GMST families are present, `sAttributeDesc*` wins over legacy `s*Description`.
        table.set_override("sStrengthDescription", GmstValue::Str("legacy sentinel".into()));
        table.set_override("sAttributeDescStrength", GmstValue::Str("synthetic base text".into()));
        assert_eq!(attribute_description_from(Some(&table), OblivionAttribute::Strength), "synthetic base text");
        // A later plugin's winning override on `sAttributeDesc*` replaces the text without any code change.
        table.set_override("sAttributeDescStrength", GmstValue::Str("  patched text ".into()));
        assert_eq!(attribute_description_from(Some(&table), OblivionAttribute::Strength), "patched text");
        // Legacy `s*Description` still serves as fallback when `sAttributeDesc*` is absent.
        table.set_override("sAgilityDescription", GmstValue::Str("fallback text".into()));
        assert_eq!(attribute_description_from(Some(&table), OblivionAttribute::Agility), "fallback text");
        // Other attributes without a loaded string stay empty (no invented prose).
        assert_eq!(attribute_description_from(Some(&table), OblivionAttribute::Luck), "");
    }

    #[test]
    fn attribute_description_is_empty_when_gmsts_are_absent_or_blank() {
        use fnv_oblivion::gmst::GmstValue;
        assert_eq!(attribute_description_from(None, OblivionAttribute::Speed), "");
        let mut table = OblivionGmstTable::empty();
        table.set_override("sSpeedDescription", GmstValue::Str("   ".into()));
        assert_eq!(attribute_description_from(Some(&table), OblivionAttribute::Speed), "");
    }

    #[test]
    fn skill_description_is_empty_without_a_loaded_skil_description() {
        let skills = vec![SkillText {
            skill: OblivionSkill::Sneak,
            specialization: OblivionSpecialization::Stealth,
            display_name: "Sneak".into(),
            description: String::new(),
        }];
        assert_eq!(skill_text_for(&skills, OblivionSkill::Sneak), "");
        assert_eq!(skill_text_for(&skills, OblivionSkill::Blade), "");
    }
}
