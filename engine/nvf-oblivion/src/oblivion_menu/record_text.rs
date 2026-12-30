//! Generic, record-driven text for Oblivion menus.
//!
//! * Loading-screen tips: the winning `LSCR` records' `DESC` (tip text) and `ICON`
//!   (illustration) subrecords, resolved from the loaded plugins.
//! * Chargen descriptions: the winning `SKIL` records' `DESC` and `DATA` specialization,
//!   published for the custom-class Specialization and Major Skills pages.
//!
//! No FormID, EditorID, name or prose is embedded here; every string comes from the
//! player's load order.

use fnv_esm::{LoadOrder, Subrecord};
use fnv_game::oblivion_rpg::{OblivionRpgData, OblivionSkill, OblivionSpecialization};
use std::sync::{Arc, RwLock};

/// `LSCR` record flag: deleted (`0x20`) [documented: UESP TES4 record header flags].
const RECORD_DELETED_FLAG: u32 = 0x20;

/// One winning loading-screen record's player-facing content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadingTip {
    pub form_id: u32,
    pub tip: String,
    /// Raw `LSCR.ICON` path as authored (backslashes, no `textures\` prefix guaranteed).
    pub icon: Option<String>,
}

/// Decode a TES4 z-string (NUL-terminated, Windows-1252 text).
fn zstring(data: &[u8]) -> String {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    let bytes = &data[..end];
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// Pure decoder: `DESC` tip + optional `ICON` from an `LSCR`'s subrecords. `None` when the
/// record carries no non-blank tip.
pub fn tip_from_subrecords(form_id: u32, subs: &[Subrecord]) -> Option<LoadingTip> {
    let mut tip = None;
    let mut icon = None;
    for s in subs {
        match &s.sig {
            b"DESC" => {
                let t = zstring(&s.data);
                let t = t.trim();
                if !t.is_empty() {
                    tip = Some(t.to_string());
                }
            }
            b"ICON" => {
                let i = zstring(&s.data);
                let i = i.trim();
                if !i.is_empty() {
                    icon = Some(i.to_string());
                }
            }
            _ => {}
        }
    }
    Some(LoadingTip { form_id, tip: tip?, icon })
}

/// Every winning (last-loaded, not deleted) `LSCR` with a tip, in ascending FormID order.
pub fn read_loading_tips(lo: &LoadOrder) -> Vec<LoadingTip> {
    let mut ids: Vec<u32> = lo.index.keys().copied().collect();
    ids.sort_unstable();
    let mut out = Vec::new();
    for gid in ids {
        let Some((_, rec)) = lo.winner(gid) else { continue };
        if &rec.header.sig != b"LSCR" || rec.header.flags & RECORD_DELETED_FLAG != 0 {
            continue;
        }
        let Ok(subs) = rec.subrecords() else { continue };
        if let Some(tip) = tip_from_subrecords(gid, &subs) {
            out.push(tip);
        }
    }
    out
}

/// File stem of an asset path in either slash style, lower-cased, without `.dds`.
pub fn asset_stem(path: &str) -> String {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    file.trim_end_matches(".dds").trim_end_matches(".DDS").to_ascii_lowercase()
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

/// One loaded `SKIL` as the class pages need it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillText {
    pub skill: OblivionSkill,
    pub specialization: OblivionSpecialization,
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

/// Description lines for a Specialization row: the skills the loaded `SKIL` records file
/// under it, joined in skill order.
pub fn specialization_text(skills: &[SkillText], spec_label: &str) -> String {
    let Some(spec) = OblivionSpecialization::ALL.into_iter().find(|s| s.name().eq_ignore_ascii_case(spec_label))
    else {
        return String::new();
    };
    let mut names: Vec<(OblivionSkill, &'static str)> = skills
        .iter()
        .filter(|s| s.specialization == spec)
        .map(|s| (s.skill, s.skill.name()))
        .collect();
    names.sort_by_key(|(skill, _)| *skill);
    names.into_iter().map(|(_, n)| n).collect::<Vec<_>>().join(", ")
}

/// The loaded `SKIL.DESC` of the skill named `skill_label`.
pub fn skill_text(skills: &[SkillText], skill_label: &str) -> String {
    skills
        .iter()
        .find(|s| s.skill.name().eq_ignore_ascii_case(skill_label))
        .map(|s| s.description.clone())
        .unwrap_or_default()
}

/// Description for the highlighted row of a custom-class page (`0` Specialization,
/// `2` Major Skills; Favored Attributes carry no loaded description record).
pub fn class_page_description(page: usize, row_label: &str) -> String {
    let Some(skills) = published() else { return String::new() };
    match page {
        0 => specialization_text(&skills, row_label),
        1 => String::new(),
        _ => skill_text(&skills, row_label),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(sig: &[u8; 4], text: &str) -> Subrecord {
        let mut data = text.as_bytes().to_vec();
        data.push(0);
        Subrecord { sig: *sig, data, extended: false }
    }

    #[test]
    fn lscr_tip_and_icon_come_from_record_subrecords() {
        let subs = [sub(b"EDID", "Anything"), sub(b"ICON", "Loading\\load_a.dds"), sub(b"DESC", "  Tip one.  ")];
        let t = tip_from_subrecords(7, &subs).unwrap();
        assert_eq!((t.form_id, t.tip.as_str(), t.icon.as_deref()), (7, "Tip one.", Some("Loading\\load_a.dds")));
    }

    #[test]
    fn lscr_without_tip_is_skipped() {
        assert!(tip_from_subrecords(1, &[sub(b"DESC", "   ")]).is_none());
        assert!(tip_from_subrecords(1, &[sub(b"ICON", "x.dds")]).is_none());
    }

    #[test]
    fn tip_choice_prefers_matching_icon_stem_and_is_independent_of_names() {
        let tips = vec![
            LoadingTip { form_id: 1, tip: "alpha".into(), icon: Some("Loading\\Load_One.dds".into()) },
            LoadingTip { form_id: 2, tip: "beta".into(), icon: Some("loading\\load_two.dds".into()) },
        ];
        assert_eq!(loading_tip_text(&tips, Some(r"textures\menus\loading\load_two.dds"), 0), "beta");
        assert_eq!(loading_tip_text(&tips, Some("textures/menus/loading/LOAD_ONE.dds"), 1), "alpha");
        // Unknown art: stable seed pick, never empty while tips exist.
        assert_eq!(loading_tip_text(&tips, Some("textures/other.dds"), 3), "beta");
        assert_eq!(loading_tip_text(&tips, None, 2), "alpha");
    }

    #[test]
    fn no_lscr_means_no_invented_tip() {
        assert_eq!(loading_tip_text(&[], Some("a.dds"), 0), "");
    }

    #[test]
    fn specialization_lists_loaded_skills_and_skill_uses_its_description() {
        let skills = vec![
            SkillText { skill: OblivionSkill::Blade, specialization: OblivionSpecialization::Combat, description: "d-blade".into() },
            SkillText { skill: OblivionSkill::Alchemy, specialization: OblivionSpecialization::Magic, description: "d-alch".into() },
        ];
        assert_eq!(specialization_text(&skills, "Combat"), "Blade");
        assert_eq!(specialization_text(&skills, "magic"), "Alchemy");
        assert_eq!(specialization_text(&skills, "Stealth"), "");
        assert_eq!(skill_text(&skills, "Alchemy"), "d-alch");
        assert_eq!(skill_text(&skills, "Unknown"), "");
    }

    #[test]
    fn remapped_specialization_follows_the_record_not_a_table() {
        let skills = vec![SkillText {
            skill: OblivionSkill::Blade,
            specialization: OblivionSpecialization::Stealth,
            description: String::new(),
        }];
        assert_eq!(specialization_text(&skills, "Stealth"), "Blade");
        assert_eq!(specialization_text(&skills, "Combat"), "");
    }
}
