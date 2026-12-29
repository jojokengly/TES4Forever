//! What a new game starts with, kept in `[General]` of the home's `TES4Forever.ini` under
//! the original's own key names, so a mod's INI lines can be copied in as they are (Tale
//! of Two Wastelands asks for `SCharGenQuest=001FFFF8` and an empty `SIntroMovie=`):
//!
//! - `sCharGenQuest=<FormID or Editor ID>`: the quest New Game starts
//!   (`crate::script::Runtime::start_opening`, `fnv_game::game::Game::start_chargen_quest`).
//!   Without the key, VCG00, as the original's defaults have it (`SCharGenQuest=00102037`
//!   [documented: Fallout_default.ini]). A FormID is the load-order one, eight hex digits
//!   with or without `0x` (a quest a mod adds into FalloutNV.esm's FormIDs, as TTW's
//!   `TTWStart` is, keeps its `00` [observed: TaleOfTwoWastelands.esm]). One that names no
//!   quest of the load order (TTW's lines left in after TTW is turned off) starts VCG00
//!   instead, with a warning in the log and a corner message naming the setting (#3229)
//!   [design: never a silent empty start].
//! - `sIntroMovie=<file>`: the film New Game plays before the opening (`crate::intro`), a
//!   loose file under `Data\Video`; empty: none. Without the key, `FNVIntro.bik` [owner,
//!   2026-10-15], not the original's default `Fallout INTRO Vsk.bik` (Fallout 3's film,
//!   which New Vegas does not ship [documented: Fallout_default.ini; observed: the owner's
//!   `Data\Video`, 2026-10-18]; TTW brings it). The opening's own call for `FNVIntro.bik`
//!   (VCG00 stage 0, a PlayBink) is a script's film and still plays when this names
//!   another film or none, as in the original [hypothesis].
//!
//! Both are read once as the game starts: a change counts from the next start. The
//! player's first place does not follow the quest: a new game starts at the opening's
//! marker in Doc Mitchell's house (`crate::script::new_game_start`) and a start quest
//! moves the player itself (TTW's MenuMode block moves the player to its own marker
//! [observed: TaleOfTwoWastelands.esm, SCPT 0x0C010FAD]). Unattended runs (test aids)
//! read the INI only under their own `TES4FOREVER_HOME`, as `crate::settings` does.
//!
//! Log: `game start: sCharGenQuest=… sIntroMovie=… (<where from>)`.

use crate::settings::SettingsFile;
use bevy::prelude::*;
use fnv_game::game::Game;
use fnv_install::ini_get;
use fnv_sim::FormId;

/// The INI section, the original's.
pub const SECTION: &str = "General";
pub const CHARGEN_KEY: &str = "sCharGenQuest";
pub const INTRO_KEY: &str = "sIntroMovie";
/// The quest New Game starts without `sCharGenQuest` (the original's default names it by
/// FormID, `00102037`).
pub const DEFAULT_CHARGEN_QUEST: &str = "VCG00";
/// Oblivion's starting interior cell (`0x0001FBB9` in `Oblivion.esm`).
pub const OBLIVION_NEW_GAME_CELL: &str = "ImperialDungeon01";
/// Test aid: `key=value` lines of `[General]`, `;`-separated, read in place of the INI's
/// in an unattended run (`sCharGenQuest=001FFFF8;sIntroMovie=`).
pub const TEST_AID_ENV: &str = "NVF_PLAY_TEST_GAME_START";
/// The intro film without `sIntroMovie` [owner, 2026-10-15].
pub const DEFAULT_INTRO: &str = "video\\fnvintro.bik";

/// What a new game starts with (module notes).
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct GameStart {
    /// `sCharGenQuest` as written (a FormID or an Editor ID).
    pub opening_quest: String,
    /// Explicit TES4 interior, independent of the optional opening quest.
    pub starting_cell: Option<String>,
    /// The intro film's path in the data (`video\…`, lower case); `None`: no film.
    pub intro: Option<String>,
}

impl Default for GameStart {
    fn default() -> GameStart {
        GameStart { starting_cell: None, opening_quest: DEFAULT_CHARGEN_QUEST.into(), intro: Some(DEFAULT_INTRO.into()) }
    }
}

impl GameStart {
    /// The keys of an INI's text; a key not there keeps its default.
    pub fn parse(text: &str) -> GameStart {
        Self::parse_for(text, false)
    }

    pub(crate) fn parse_for(text: &str, oblivion: bool) -> GameStart {
        let mut s = GameStart::default();
        if oblivion {
            s.opening_quest.clear();
            s.starting_cell = ini_get(text, SECTION, "SStartingCell")
                .map(|s| unquote(&s).trim().to_owned()).filter(|s| !s.is_empty());
        }
        if let Some(q) = ini_get(text, SECTION, CHARGEN_KEY).map(|v| unquote(&v).to_string()).filter(|v| !v.is_empty()) {
            s.opening_quest = q;
        }
        if let Some(v) = ini_get(text, SECTION, INTRO_KEY) {
            s.intro = film_path(unquote(&v));
        }
        s
    }

    /// The start-up's: the INI this run reads ([`SettingsFile::for_run`]), else the
    /// defaults.
    pub fn for_run(unattended: bool) -> GameStart {
        // A benchmark's play mode reads nothing of the player's INI (#5421).
        let file = if crate::benchmark_run() { None } else { SettingsFile::for_run(unattended).0 };
        let text = file.as_deref().and_then(|p| std::fs::read_to_string(p).ok());
        let oblivion = nvf_assets::data::oblivion_game();
        let mut s = GameStart::parse_for(text.as_deref().unwrap_or_default(), oblivion);
        // [design] Read only imported INIs in the engine home. Never probe the
        // original game's profile. Explicit engine keys (including blanks) win.
        if let Some(file) = file.as_ref().filter(|_| oblivion) {
            let imports = ["Oblivion.ini", "Oblivion_default.ini"]
                .map(|name| file.with_file_name(name))
                .map(std::fs::read_to_string);
            let imported = |key| {
                if text.as_deref().and_then(|t| ini_get(t, SECTION, key)).is_some() {
                    return None;
                }
                imports.iter().flatten().find(|t| ini_get(t, SECTION, key).is_some())
                    .map(|t| Self::parse_for(t, true))
            };
            if let Some(profile) = imported(CHARGEN_KEY) {
                s.opening_quest = profile.opening_quest;
            }
            if let Some(profile) = imported("SStartingCell") {
                s.starting_cell = profile.starting_cell;
            }
        }
        let mut from = match (&file, &text) {
            (Some(p), Some(_)) => p.display().to_string(),
            (Some(p), None) => format!("defaults, no {}", p.display()),
            (None, _) if crate::benchmark_run() => "defaults, benchmark run".into(),
            (None, _) => "defaults, unattended run".into(),
        };
        // Test aid: `[General]` lines in place of the INI's, for an unattended run (the
        // game writes its own rows into the home's INI, so a fixture INI would not stay
        // as committed).
        if let Some(lines) = unattended.then(|| std::env::var(TEST_AID_ENV).ok()).flatten() {
            s = GameStart::parse_for(&format!("[{SECTION}]\n{}\n", lines.replace(';', "\n")), oblivion);
            from = format!("test aid {TEST_AID_ENV}");
        }
        if oblivion && s.intro.as_deref() == Some(DEFAULT_INTRO) {
            s.intro = film_path("OblivionIntro.bik");
        }
        crate::__nvf_fast_log_info!("game start: {CHARGEN_KEY}={} {INTRO_KEY}={} ({from})", s.opening_quest, s.intro.as_deref().unwrap_or("(none)"));
        s
    }

    /// The run's, read once: the resource when one is there (a test's), else
    /// [`GameStart::for_run`], inserted.
    pub fn of_app(app: &mut App) -> GameStart {
        if let Some(s) = app.world().get_resource::<GameStart>() {
            return s.clone();
        }
        let s = GameStart::for_run(crate::test_aid::Unattended::from_env().0);
        app.insert_resource(s.clone());
        s
    }

    fn quest_id(&self) -> Option<FormId> {
        let s = self.opening_quest.trim();
        let hex = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
        (hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(hex, 16).ok().map(FormId)).flatten()
    }

    /// The start quest in `g`'s data.
    pub fn quest(&self, g: &Game) -> Result<FormId, String> {
        let s = self.opening_quest.trim();
        let q = if let Some(id) = self.quest_id() {
            id
        } else {
            g.data.by_edid(s).ok_or_else(|| format!("no form named {s:?} in the load order"))?
        };
        if g.data.is_quest(q) {
            Ok(q)
        } else {
            Err(not_a_quest(s, q))
        }
    }
}

/// The start's warning when `sCharGenQuest` names no quest the load order can start
/// (issue #1394): New Game then starts the New Vegas opening instead (#3229), easy to
/// mistake for the INI line being ignored. A mod's start quest (Tale of Two Wastelands' `001FFFF8`) is
/// not a quest until its plugin is enabled in NVForever's own `plugins.txt`
/// [observed: `fnvtool esm decode`, FalloutNV.esm has no `001FFFF8`]; NVForever reads only
/// its own `TES4Forever.ini`, never the original's `Fallout.ini` (docs/design/install-layout.md).
pub fn not_a_quest(value: &str, resolved: FormId) -> String {
    format!(
        "{value} ({resolved}) is not a quest in the load order; New Game starts the New \
         Vegas opening (VCG00) instead. If {value} names a mod's start quest, \
         enable that plugin in TES4Forever's own plugins.txt (TES4Forever reads only its own \
         TES4Forever.ini, never the original's)"
    )
}

/// The corner message of a New Game that fell back to the New Vegas opening (#3229).
pub fn fallback_notice(value: &str) -> String {
    fnv_util::words::trf(
        "The start quest {value} (sCharGenQuest in TES4Forever.ini) is not in the load order: the New Vegas opening starts instead.",
        &[("value", &value)],
    )
}

/// The opening's notice goes to the corner messages, once.
pub(crate) fn notice(mut script: Option<ResMut<crate::script::ScriptState>>, mut corner: Option<ResMut<crate::corner_messages::CornerMessages>>) {
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
    let Some(c) = corner.as_deref_mut() else { return };
    let Some(text) = rt.opening_notice.take() else { return };
    crate::__nvf_fast_log_info!("new game notice: {text}");
    c.push(crate::script_events::Note { text, seconds: Some(8.0), ..Default::default() });
}

/// A value without the quotes around it.
fn unquote(v: &str) -> &str {
    let v = v.trim();
    v.strip_prefix('"').and_then(|r| r.strip_suffix('"')).unwrap_or(v)
}

/// The data path of a film named in the INI: a file in `Data\Video` (`video\` added
/// unless given), lower case, backslashes; empty: none.
pub fn film_path(name: &str) -> Option<String> {
    let n = name.trim().replace('/', "\\").to_ascii_lowercase();
    let n = n.trim_start_matches('\\');
    if n.is_empty() {
        return None;
    }
    Some(if n.starts_with("video\\") { n.to_string() } else { format!("video\\{n}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_the_keys_the_opening_and_its_film_are_the_defaults() {
        assert_eq!(GameStart::parse(""), GameStart::default());
        assert_eq!(GameStart::parse("[Settings]\ngrass=1\n").opening_quest, "VCG00");
        assert_eq!(GameStart::default().intro.as_deref(), Some("video\\fnvintro.bik"));
    }

    #[test]
    fn ttws_lines_copied_in_name_its_quest_and_no_film() {
        let ini = "[Game]\nPath=F:\\FNV\n\n[General]\n; Tale of Two Wastelands specific\nSCharGenQuest=001FFFF8\nSIntroMovie=\n";
        let s = GameStart::parse(ini);
        assert_eq!(s.opening_quest, "001FFFF8");
        assert_eq!(s.intro, None);
    }

    #[test]
    fn a_film_is_a_file_in_the_video_folder() {
        assert_eq!(film_path("Fallout INTRO Vsk.bik").as_deref(), Some("video\\fallout intro vsk.bik"));
        assert_eq!(film_path("Video/FNVIntro.bik").as_deref(), Some("video\\fnvintro.bik"));
        assert_eq!(film_path("  ").as_deref(), None);
        assert_eq!(GameStart::parse("[General]\nsIntroMovie=\"B01.bik\"\n").intro.as_deref(), Some("video\\b01.bik"));
        // An empty quest keeps the default rather than starting nothing.
        assert_eq!(GameStart::parse("[General]\nsCharGenQuest=\n").opening_quest, "VCG00");
    }

    #[test]
    fn a_start_quest_not_in_the_load_order_names_the_plugin_to_enable() {
        let m = not_a_quest("001FFFF8", FormId(0x001FFFF8));
        assert!(m.contains("001FFFF8 (0x001FFFF8) is not a quest in the load order"), "{m}");
        assert!(m.contains("New Game starts the New Vegas opening (VCG00) instead"), "{m}");
        assert!(m.contains("enable that plugin in TES4Forever's own plugins.txt"), "{m}");
        assert!(m.contains("TES4Forever reads only its own TES4Forever.ini, never the original's"), "{m}");
        let n = fallback_notice("001FFFF8");
        assert!(n.contains("001FFFF8") && n.contains("sCharGenQuest") && n.contains("New Vegas opening starts instead"), "{n}");
    }
}

/// The INI section and key of the base archive list, the original's (`[Archive]
/// SArchiveList` [documented: its `Fallout_default.ini`; observed: the owner's
/// `Fallout.ini`, docs/spec-notes/bsa.md]), read from NVForever's own INI, never the
/// game's (docs/design/install-layout.md).
pub const ARCHIVE_SECTION: &str = "Archive";
pub const ARCHIVE_LIST_KEY: &str = "SArchiveList";

/// The base archive list an INI's text sets, if it sets a non-empty one.
pub fn archive_list_of(text: &str) -> Option<Vec<String>> {
    let list = fnv_vfs::parse_archive_list(unquote(&ini_get(text, ARCHIVE_SECTION, ARCHIVE_LIST_KEY)?));
    (!list.is_empty()).then_some(list)
}

/// The base archive list TES4Forever.ini sets for this run (issue #1142: a mod setup that
/// adds base archives), with the file it came from; `None` without the key, and in an
/// unattended run without its own home (as every INI key, `SettingsFile::for_run`).
pub fn archive_list_for_run() -> Option<(Vec<String>, String)> {
    let file = SettingsFile::for_run(crate::test_aid::Unattended::from_env().0).0?;
    let list = archive_list_of(&std::fs::read_to_string(&file).ok()?)?;
    Some((list, file.display().to_string()))
}

#[cfg(test)]
mod archive_list_tests {
    use super::*;

    #[test]
    fn the_inis_archive_list_replaces_the_default_only_when_set() {
        let text = "[Archive]\nSArchiveList=Fallout - Textures.bsa, Fallout - Textures2.bsa, Fallout - Meshes.bsa, MyBase.bsa\n";
        assert_eq!(archive_list_of(text).unwrap().last().map(String::as_str), Some("MyBase.bsa"));
        assert_eq!(archive_list_of(text).unwrap().len(), 4);
        assert_eq!(archive_list_of("[Archive]\nSArchiveList=\n"), None);
        assert_eq!(archive_list_of("[General]\nSArchiveList=a.bsa\n"), None);
    }
}

// [hypothesis] A direct SetInCharGen(true) followed by a player MoveTo in the
// same result script describes a potential new game entry. See new-game-start.md.
fn destination(unit: &fnv_script::ScriptUnit, program: &fnv_script::Program) -> Option<u32> {
    use fnv_script::{ir::{Arg, Stmt}, unit::RefSlot};
    let mut entering = false;
    for stmt in &program.top {
        let Stmt::Call { call } = stmt else { continue };
        match (call.opcode, call.args.as_slice()) {
            (0x10e7, [Arg::Int(value)]) => entering = *value != 0,
            (0x109e, [Arg::Ref(target)]) if entering
                && call.on.and_then(|r| unit.slot(r)) == Some(RefSlot::Form(FormId::PLAYER_REF.0)) => {
                if let Some(RefSlot::Form(id)) = unit.slot(*target) {
                    return Some(id);
                }
            }
            _ => {}
        }
    }
    None
}

fn unique<T>(mut choices: impl Iterator<Item = T>) -> Option<T> {
    let first = choices.next()?;
    choices.next().is_none().then_some(first)
}

impl GameStart {
    pub(crate) fn inferred_stage(&self, g: &Game) -> Option<(FormId, i32)> {
        if !g.is_oblivion() || !self.opening_quest.is_empty() {
            return None;
        }
        let cell = self.starting_cell.as_deref();
        unique(g.data.quests.iter().flat_map(|(&id, q)| {
            q.stages.iter().filter_map(move |(&stage, entries)| {
                let [entry] = entries.as_slice() else { return None };
                if !entry.conditions.is_empty() { return None }
                let script = g.data.unit(entry.unit?);
                let marker = FormId(destination(&script.unit, &script.program)?);
                let parent = g.world.placed.get(marker)?.cell?;
                if g.world.placed.cell_world.contains_key(&parent) { return None }
                if cell.is_some_and(|s| g.world.placed.cell_by_edid(s).or_else(|| fnv_world::fields::formid_of(&serde_json::Value::String(s.into())).map(FormId)) != Some(parent)) {
                    return None;
                }
                Some((id, stage))
            })
        }))
    }

    pub(crate) fn tes4_location(&self, lo: &fnv_esm::LoadOrder, schema: &fnv_esm::Schema,
        index: &fnv_world::index::WorldIndex) -> Result<crate::script::NewGameStart, String> {
        use crate::script::NewGameStart;
        let requested = self.starting_cell.as_deref().map(|name| {
            index.cell_by_name(name).filter(|c| c.world.is_none()).ok_or_else(|| format!("no interior cell {name}"))
        }).transpose()?;
        let (_, table) = crate::script::function_catalogue()?;
        let mut candidates = Vec::new();
        for (&id, defs) in &lo.index {
            let Some(last) = defs.last() else { continue };
            let pi = last.plugin as usize;
            let rec = lo.records[pi][last.ordinal as usize];
            if rec.header.sig != *b"QUST" || rec.header.flags & fnv_esm::raw::record_flags::DELETED != 0 {
                continue;
            }
            let units = fnv_script::unit::read_record(rec, &lo.plugins[pi].name, &|local| lo.to_global(pi, local), schema, &mut Default::default());
            for unit in units {
                if !matches!(unit.owner, fnv_script::UnitOwner::QuestStage { .. }) { continue }
                let decoded = fnv_script::decode_unit_with_dialect(&unit, &table, fnv_script::ScriptDialect::Oblivion);
                let Some(marker) = destination(&unit, &decoded.program) else { continue };
                let Some(parent) = index.refs.get(&marker).and_then(|r| index.cells.get(&r.cell)) else { continue };
                if parent.world.is_some() || requested.is_some_and(|c| c.form_id != parent.form_id) { continue }
                let Some(p) = fnv_world::placed::placement(lo, schema, marker) else { continue };
                if p.flags & fnv_esm::raw::record_flags::DELETED != 0 { continue }
                let named = fnv_world::fields::Fields::new(rec, pi, schema).ok().and_then(|f| f.string(b"EDID"));
                let selected = named.is_some_and(|s| s.eq_ignore_ascii_case(&self.opening_quest))
                    || self.quest_id() == Some(FormId(id));
                candidates.push((selected, NewGameStart { interior: parent.form_id, feet: p.position,
                    heading_deg: crate::activate::outcome::heading_deg(p.rotation) }));
            }
        }
        let prefer = candidates.iter().any(|(selected, _)| *selected);
        if let Some((_, entry)) = unique(candidates.into_iter().filter(|(selected, _)| *selected == prefer)) {
            return Ok(entry);
        }
        let cell = requested.ok_or("no unique character generation destination")?;
        let refs = cell.refs.iter().filter_map(|&id| {
            let p = fnv_world::placed::placement(lo, schema, id)?;
            Some((id, p.base?, p.position, p.rotation))
        });
        let spot = crate::player::safe::coc_spot(refs, &[]).ok_or("no starting marker in interior")?;
        Ok(NewGameStart { interior: cell.form_id, feet: spot.feet,
            heading_deg: crate::activate::outcome::heading_deg([0., 0., spot.heading]) })
    }
}

#[cfg(test)]
mod game_start_records {
    use super::*;

    #[test]
    fn alternate_cell_survives_parsing_only_for_tes4() {
        let ini = "[General]\nSStartingCell=Harbour\n";
        assert_ne!(GameStart::parse_for(ini, true), GameStart::parse_for("", true));
        assert_eq!(GameStart::parse(ini), GameStart::default());
    }

    #[test]
    fn installed_entry_uses_a_placed_destination() {
        let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") else { return };
        let esm = std::path::Path::new(&root).join("Data").join("Oblivion.esm");
        let plugins = [fnv_esm::Plugin::open(&esm).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        let schema = fnv_esm::Schema::load_dir(fnv_esm::schema::schema_dir_for(&schemas, plugins[0].format)).unwrap();
        let index = fnv_world::index::WorldIndex::build(&lo, &schema);
        let entry = GameStart::parse_for("", true).tes4_location(&lo, &schema, &index).unwrap();
        let marker = fnv_world::placed::placement(&lo, &schema, 0x32ab5).unwrap();
        assert_eq!(entry.feet, marker.position);
        assert_eq!(entry.interior, index.refs[&0x32ab5].cell);
        drop(index);
        drop(lo);
        let state = crate::script::ScriptState::over_plugins(&plugins);
        let game = &state.rt.as_ref().unwrap().game;
        let start = GameStart::parse_for("", true);
        assert_eq!(start.inferred_stage(game), Some((FormId(0x2466e), 5)));
    }
}
