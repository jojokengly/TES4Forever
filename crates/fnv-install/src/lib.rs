//! Keeps NVForever and the original game apart.
//!
//! Policy (docs/design/install-layout.md):
//! - The original game install is **read-only input**. NVForever never writes into it
//!   and never runs from inside it. Original saves in the game's per-user folder
//!   (`Documents\My Games\FalloutNV`) are read on explicit import only, never written
//!   (owner decision 2026-12-01, #4984). The original INIs remain unused. NVForever
//!   never writes the original plugin list
//!   (`%LOCALAPPDATA%\FalloutNV\plugins.txt`).
//! - Everything NVForever writes (settings, saves, logs, its own mods) lives under its own
//!   **home** directory, chosen by `TES4FOREVER_HOME`, the launcher's Home folder setting
//!   ([`home_location`]) or a platform default (Windows: `Documents\My Games\TES4Forever`);
//!   caches go to the local data folder.
//! - The game's location is kept in the home's `TES4Forever.ini`; before a run,
//!   [`GameInstall::missing_files`] names any base game file NVForever needs that is absent.
//! - Which plugins load, and in what order, is NVForever's own `plugins.txt` in the home
//!   ([`plugins`]), never the original game's list; a start from Mod Organizer 2 takes the
//!   list of MO2's profile instead ([`mo2`]).
//!
//! Path containment is checked on canonicalized paths, case-insensitively on Windows.

/// A line to stderr that never panics. `std::eprintln!` panics when the write fails, and a
/// game's stderr can be a pipe whose reader has gone (the launcher's, #8657); the line is
/// then lost, not the game. Shadows `std::eprintln!` in this crate.
macro_rules! eprintln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}

pub mod home_location;
pub mod mo2;
pub mod mod_order;
pub mod mod_tags;
pub mod plugins;
pub mod reports;
pub mod steam;

use serde::Deserialize;
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// The settings file in the home: the game's location (owner request 2026-10-16: an INI in
/// `My Games\TES4Forever`).
pub const CONFIG_FILE: &str = "TES4Forever.ini";
/// The settings file of earlier builds (home `%LOCALAPPDATA%\NVForever`), read when there
/// is no INI yet.
pub const LEGACY_CONFIG_FILE: &str = "nvforever.json";
pub const HOME_ENV: &str = "TES4FOREVER_HOME";
/// Set by the launcher on the game it starts: that run's stderr is the launcher's pipe,
/// which the launcher reads only until that run's own process ends
/// (`crates/nvf-launcher/src/watch.rs`, `DRAIN_GRACE`). A load handoff's new run must not
/// inherit it, or its stderr is a pipe nobody reads (#8657); the run log has its lines.
pub const LAUNCHER_STDERR_ENV: &str = "NVF_LAUNCHER_STDERR";

/// Which Bethesda game an install directory holds.
///
/// Auto-detection prefers `FalloutNV.esm` over `Oblivion.esm` so TTW or hybrid installs
/// always stay on [`GameKind::FalloutNV`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GameKind {
    #[default]
    FalloutNV,
    Oblivion,
}

impl GameKind {
    pub const fn is_fnv(self) -> bool {
        matches!(self, GameKind::FalloutNV)
    }

    pub const fn is_oblivion(self) -> bool {
        matches!(self, GameKind::Oblivion)
    }

    /// Primary master plugin filename (`FalloutNV.esm` or `Oblivion.esm`).
    pub const fn master_esm(self) -> &'static str {
        match self {
            GameKind::FalloutNV => "FalloutNV.esm",
            GameKind::Oblivion => "Oblivion.esm",
        }
    }

    /// Human-readable game title.
    pub const fn display_name(self) -> &'static str {
        match self {
            GameKind::FalloutNV => "Fallout: New Vegas",
            GameKind::Oblivion => "The Elder Scrolls IV: Oblivion",
        }
    }

    /// Original game's main INI filename in its per-user folder.
    pub const fn ini_filename(self) -> &'static str {
        match self {
            GameKind::FalloutNV => "Fallout.ini",
            GameKind::Oblivion => "Oblivion.ini",
        }
    }

    /// Original game's folder name under `Documents\My Games\` and `%LOCALAPPDATA%\`.
    pub const fn user_folder_name(self) -> &'static str {
        match self {
            GameKind::FalloutNV => "FalloutNV",
            GameKind::Oblivion => "Oblivion",
        }
    }

    /// Steam AppID for the classic release.
    pub const fn steam_app_id(self) -> u32 {
        match self {
            GameKind::FalloutNV => steam::APP_ID,
            GameKind::Oblivion => steam::OBLIVION_APP_ID,
        }
    }

    /// Base BSA archives shipped with the game (lowest precedence first).
    pub const fn default_bsas(self) -> &'static [&'static str] {
        match self {
            GameKind::FalloutNV => &DEFAULT_BSAS,
            GameKind::Oblivion => &OBLIVION_DEFAULT_BSAS,
        }
    }

    /// Required files in `Data` for a complete base install.
    pub const fn required_data_files(self) -> &'static [&'static str] {
        match self {
            GameKind::FalloutNV => &REQUIRED_DATA_FILES,
            GameKind::Oblivion => &OBLIVION_REQUIRED_DATA_FILES,
        }
    }

    /// Official DLC / add-on plugins shipped for the game (excluding the base master).
    pub const fn official_dlc_plugins(self) -> &'static [&'static str] {
        match self {
            GameKind::FalloutNV => &ADDON_MASTERS,
            GameKind::Oblivion => &OBLIVION_OFFICIAL_DLC_PLUGINS,
        }
    }

    /// Whether `name` is the game's base master or one of its official DLC plugins.
    pub fn is_official_plugin(self, name: &str) -> bool {
        name.eq_ignore_ascii_case(self.master_esm())
            || self.official_dlc_plugins().iter().any(|p| p.eq_ignore_ascii_case(name))
    }

    /// Detect which supported game's master resides in `data`.
    /// `FalloutNV.esm` takes precedence over `Oblivion.esm` so TTW installs stay FNV.
    pub fn detect_in_data(data: &Path) -> Option<GameKind> {
        let has_file = |name: &str| {
            let exact = data.join(name);
            if exact.is_file() {
                return true;
            }
            child_ci(data, name).is_some_and(|f| f.is_file())
        };
        if has_file("FalloutNV.esm") {
            Some(GameKind::FalloutNV)
        } else if has_file("Oblivion.esm") {
            Some(GameKind::Oblivion)
        } else {
            None
        }
    }
}

/// Base archives of Fallout: New Vegas (`SArchiveList`, lowest precedence first).
pub const DEFAULT_BSAS: [&str; 6] = [
    "Fallout - Textures.bsa",
    "Fallout - Textures2.bsa",
    "Fallout - Meshes.bsa",
    "Fallout - Voices1.bsa",
    "Fallout - Sound.bsa",
    "Fallout - Misc.bsa",
];

/// Base archives of classic The Elder Scrolls IV: Oblivion (`Oblivion_default.ini`
/// `[Archive]` `SMaster*ArchiveFileName*`, lowest precedence first).
pub const OBLIVION_DEFAULT_BSAS: [&str; 6] = [
    "Oblivion - Textures - Compressed.bsa",
    "Oblivion - Meshes.bsa",
    "Oblivion - Voices1.bsa",
    "Oblivion - Voices2.bsa",
    "Oblivion - Sounds.bsa",
    "Oblivion - Misc.bsa",
];

/// Files in an Oblivion `Data` folder NVForever cannot run without: the base master and
/// all 6 base BSA v103 archives (`Oblivion_default.ini` `[Archive]`).
pub const OBLIVION_REQUIRED_DATA_FILES: [&str; 7] = [
    "Oblivion.esm",
    "Oblivion - Textures - Compressed.bsa",
    "Oblivion - Meshes.bsa",
    "Oblivion - Voices1.bsa",
    "Oblivion - Voices2.bsa",
    "Oblivion - Sounds.bsa",
    "Oblivion - Misc.bsa",
];

/// The 10 official Oblivion DLC plugins (all `.esp`; `DLCShiveringIsles.esp` is an 85-byte
/// dummy loader that triggers the 4 Shivering Isles BSAs in `ObvData\Data\`).
pub const OBLIVION_OFFICIAL_DLC_PLUGINS: [&str; 10] = [
    "DLCBattlehornCastle.esp",
    "DLCFrostcrag.esp",
    "DLCHorseArmor.esp",
    "DLCMehrunesRazor.esp",
    "DLCOrrery.esp",
    "DLCShiveringIsles.esp",
    "DLCSpellTomes.esp",
    "DLCThievesDen.esp",
    "DLCVileLair.esp",
    "Knights.esp",
];

/// Files in the game's `Data` folder NVForever cannot run without: the base master, the
/// archives of the game's `SArchiveList` (`fnv_vfs::DEFAULT_ARCHIVE_LIST`, [observed]
/// identical in `Fallout_default.ini` and the owner's `Fallout.ini`) and `Update.bsa`
/// [observed in the owner's patched install, 1.4.0.525; it overrides the base archives'
/// meshes and textures]. The add-on masters are optional ([`ADDON_MASTERS`]).
pub const REQUIRED_DATA_FILES: [&str; 8] = [
    "FalloutNV.esm",
    "Fallout - Textures.bsa",
    "Fallout - Textures2.bsa",
    "Fallout - Meshes.bsa",
    "Fallout - Voices1.bsa",
    "Fallout - Sound.bsa",
    "Fallout - Misc.bsa",
    "Update.bsa",
];

/// The add-on masters NVForever loads when they are present (`fnv_vfs::DEFAULT_PLUGINS`
/// after `FalloutNV.esm`).
pub const ADDON_MASTERS: [&str; 9] = [
    "DeadMoney.esm",
    "HonestHearts.esm",
    "OldWorldBlues.esm",
    "LonesomeRoad.esm",
    "GunRunnersArsenal.esm",
    "ClassicPack.esm",
    "MercenaryPack.esm",
    "TribalPack.esm",
    "CaravanPack.esm",
];

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    /// The message embeds the io::Error, so it is not declared as #[source].
    #[error("{}: {}", .0.display(), .1)]
    Io(PathBuf, std::io::Error),
    #[error("{} is not a supported game install (expected Data\\Oblivion.esm or Data\\FalloutNV.esm inside it)", .0.display())]
    NotAGameInstall(PathBuf),
    #[error("TES4Forever and the original game overlap:{}", .0.iter().map(|x| format!("\n  - {x}")).collect::<String>())]
    Overlap(Vec<Violation>),
    #[error("refusing to write {}: {reason}", path.display())]
    WriteDenied { path: PathBuf, reason: String },
    #[error("config error: {0}")]
    Config(String),
    #[error("{} is missing game files TES4Forever needs:{}", .0.display(), .1.iter().map(|x| format!("\n  - Data\\{x}")).collect::<String>())]
    MissingFiles(PathBuf, Vec<String>),
}

/// The user's original game install. Opened read-only; NVForever never writes here.
#[derive(Debug, Clone)]
pub struct GameInstall {
    pub root: PathBuf,
    pub data: PathBuf,
}

impl GameInstall {
    /// Accepts either the install root (classic Steam/GOG/retail or Oblivion Remastered
    /// `ObvData`) or its `Data` folder. `Data`, `FalloutNV.esm`, and `Oblivion.esm` are
    /// found whatever their case, as a copy on a case-sensitive file system may name them
    /// (`data/falloutnv.esm`; #995). `FalloutNV.esm` takes precedence over `Oblivion.esm`.
    pub fn open(path: impl AsRef<Path>) -> Result<GameInstall, InstallError> {
        let p = canonical(path.as_ref())?;
        let has_master = |d: &Path| GameKind::detect_in_data(d).is_some();
        let (root, data) = match child_ci(&p, "Data").filter(|d| d.is_dir() && has_master(d)) {
            Some(d) => (p.clone(), d),
            None if has_master(&p) => (p.parent().map(Path::to_path_buf).unwrap_or_else(|| p.clone()), p.clone()),
            None => return Err(InstallError::NotAGameInstall(p)),
        };
        Ok(GameInstall { root, data })
    }

    /// Which supported game this install holds (`FalloutNV.esm` takes precedence).
    pub fn kind(&self) -> GameKind {
        GameKind::detect_in_data(&self.data).unwrap_or(GameKind::FalloutNV)
    }

    pub fn is_fnv(&self) -> bool {
        self.kind().is_fnv()
    }

    pub fn is_oblivion(&self) -> bool {
        self.kind().is_oblivion()
    }

    /// Primary master plugin name (`FalloutNV.esm` or `Oblivion.esm`).
    pub fn master_esm(&self) -> &'static str {
        self.kind().master_esm()
    }

    pub fn contains(&self, path: &Path) -> bool {
        is_within(path, &self.root)
    }

    /// The file in `Data` whose name matches `name` regardless of case (the game's own
    /// names are mixed case; a copy on a case-sensitive file system may differ).
    pub fn data_file(&self, name: &str) -> Option<PathBuf> {
        child_ci(&self.data, name).filter(|p| p.is_file())
    }

    /// The required base files for this game ([`GameKind::required_data_files`]) that are
    /// absent or empty, in that list's order.
    pub fn missing_files(&self) -> Vec<String> {
        self.kind()
            .required_data_files()
            .iter()
            .filter(|n| self.data_file(n).and_then(|p| p.metadata().ok()).is_none_or(|m| m.len() == 0))
            .map(|n| n.to_string())
            .collect()
    }

    /// `Ok` when every required file is there, else [`InstallError::MissingFiles`].
    pub fn check_files(&self) -> Result<(), InstallError> {
        let missing = self.missing_files();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(InstallError::MissingFiles(self.root.clone(), missing))
        }
    }

    /// The official DLC / add-on plugins present in `Data` for this game.
    pub fn addon_masters(&self) -> Vec<&'static str> {
        self.kind()
            .official_dlc_plugins()
            .iter()
            .copied()
            .filter(|n| self.data_file(n).is_some())
            .collect()
    }

    /// Official plugins present in `Data` (base master followed by official DLC plugins),
    /// preserving the filenames as found in `Data`. Excludes third-party mods and Oblivion
    /// Remastered `Altar*` plugins.
    pub fn official_plugins_present(&self) -> Vec<String> {
        let kind = self.kind();
        std::iter::once(kind.master_esm())
            .chain(kind.official_dlc_plugins().iter().copied())
            .filter_map(|name| {
                self.data_file(name)
                    .and_then(|p| p.file_name().map(|f| f.to_string_lossy().into_owned()))
            })
            .collect()
    }
}

/// NVForever's own writable directory tree.
#[derive(Debug, Clone)]
pub struct EngineHome {
    pub root: PathBuf,
    /// Generated data that can be made again (generated LOD): `<root>\cache`, except for
    /// the per-user default on Windows, where it stays in the local data folder so that
    /// gigabytes of cache never land in (possibly synced) Documents.
    pub cache_root: PathBuf,
    /// The nightly channel's view of the home (docs/design/nightly-channel.md §6): its saves
    /// in `saves/Nightly` and its cache in `<cache_root>/nightly`, so a nightly can never
    /// damage a stable save, and never mixes its cache formats with a stable build's (every
    /// nightly is the same version to Cargo). The INI, `plugins.txt`, mods and logs stay
    /// shared. Set from the build ([`nvf_build::channel`]); [`EngineHome::for_channel`]
    /// gives the other channel's view. The profiler channel is kept apart the same way, in
    /// `saves/Profiler` and `<cache_root>/profiler` [design: #8602].
    channel: nvf_build::Channel,
}

/// The nightly channel's folder in `saves` (docs/design/nightly-channel.md §6).
pub const NIGHTLY_SAVES: &str = "Nightly";
/// The nightly channel's folder in the cache.
pub const NIGHTLY_CACHE: &str = "nightly";

/// The profiler channel's folder in `saves` [design: #8602].
pub const PROFILER_SAVES: &str = "Profiler";
/// The profiler channel's folder in the cache [design: #8602].
pub const PROFILER_CACHE: &str = "profiler";

/// The name of TES4Forever's own folders (the default home, the local data folder): never
/// NVForever's, so the two programs installed side by side keep their settings, saves and
/// choices apart (TES4Forever #3).
pub const PRODUCT_DIR: &str = "TES4Forever";

/// The per-user local data directory (`directories` crate): Windows
/// `%LOCALAPPDATA%\TES4Forever` (the Local AppData known folder), macOS
/// `~/Library/Application Support/TES4Forever`, other Unix `$XDG_DATA_HOME/tes4forever` or
/// `~/.local/share/tes4forever` ([`PRODUCT_DIR`]).
pub(crate) fn local_data_dir() -> Option<PathBuf> {
    let lower = PRODUCT_DIR.to_ascii_lowercase();
    let name = if cfg!(any(windows, target_os = "macos")) { PRODUCT_DIR } else { lower.as_str() };
    directories::BaseDirs::new().map(|d| d.data_local_dir().join(name))
}

impl EngineHome {
    /// The home's folder, in order ([`home_location::resolve`]): `TES4FOREVER_HOME` if set;
    /// else the folder the launcher's Home folder setting chose, when it exists
    /// ([`home_location::LOCATION_FILE`], #6080); else on Windows
    /// `Documents\My Games\TES4Forever` (the Documents known folder, so a redirected Documents
    /// is followed; beside the original game's `My Games\FalloutNV`, never inside it),
    /// elsewhere the local data directory.
    pub fn default_root() -> Option<PathBuf> {
        home_location::current().map(|c| c.root)
    }

    /// The home this user runs with: [`EngineHome::default_root`], with the cache in the
    /// local data folder on Windows when the home is the default one (a chosen home or
    /// `TES4FOREVER_HOME` keeps it in `<home>\cache`).
    pub fn user() -> Option<EngineHome> {
        let choice = home_location::current()?;
        let cache_root = match local_data_dir() {
            Some(l) if cfg!(windows) && choice.source == home_location::HomeSource::Default => l.join("cache"),
            _ => choice.root.join("cache"),
        };
        Some(EngineHome { root: choice.root, cache_root, channel: nvf_build::channel() })
    }

    /// The home of earlier builds (`%LOCALAPPDATA%\NVForever`) on Windows when the home is
    /// the default one: its settings and saves are brought over once
    /// ([`EngineHome::adopt_legacy`]).
    pub fn legacy() -> Option<EngineHome> {
        let default = home_location::current().is_some_and(|c| c.source == home_location::HomeSource::Default);
        if !default || !cfg!(windows) {
            return None;
        }
        // Earlier builds were all stable: their saves are stable saves.
        local_data_dir().map(|d| EngineHome::new(d).for_channel(nvf_build::Channel::Stable))
    }

    /// A home with everything under `root` (tests, `--home`, `TES4FOREVER_HOME`).
    pub fn new(root: impl Into<PathBuf>) -> EngineHome {
        let root = root.into();
        EngineHome { cache_root: root.join("cache"), root, channel: nvf_build::channel() }
    }

    /// This home as the given channel sees it: the stable launcher copies saves into the
    /// nightly's folder and removes the nightly's cache through it.
    pub fn for_channel(&self, channel: nvf_build::Channel) -> EngineHome {
        EngineHome { channel, ..self.clone() }
    }

    /// The channel whose view of the home this is.
    pub fn channel(&self) -> nvf_build::Channel {
        self.channel
    }

    /// Whether this is the nightly channel's view of the home.
    pub fn is_nightly(&self) -> bool {
        self.channel == nvf_build::Channel::Nightly
    }

    /// `TES4Forever.ini` in the home. When there is no file of exactly that name but one
    /// whose name differs only in case (`tes4forever.ini`, made by hand on a case-sensitive
    /// file system), that file is the one read and written, as the game's own files are
    /// found ([`child_ci`], #995). Every reader and writer of the INI goes through here.
    pub fn config_file(&self) -> PathBuf {
        child_ci(&self.root, CONFIG_FILE).unwrap_or_else(|| self.root.join(CONFIG_FILE))
    }
    /// The saves: `<home>/saves`, `<home>/saves/Nightly` on the nightly channel, `<home>/saves/Profiler` on the profiler channel. A stable
    /// build never lists the nightly's (save lists read the folder's files, not its folders).
    pub fn saves(&self) -> PathBuf {
        let saves = self.root.join("saves");
        match self.channel {
            nvf_build::Channel::Stable => saves,
            nvf_build::Channel::Nightly => saves.join(NIGHTLY_SAVES),
            nvf_build::Channel::Profiler => saves.join(PROFILER_SAVES),
        }
    }
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }
    /// Where F12 saves its shots (`nvforever-NNN.png`, [`first_unused`]) [#1987].
    pub fn screenshots(&self) -> PathBuf {
        self.root.join("screenshots")
    }
    /// The cache: [`EngineHome::cache_root`], or its `nightly` / `profiler` folder on those channels.
    pub fn cache(&self) -> PathBuf {
        match self.channel {
            nvf_build::Channel::Stable => self.cache_root.clone(),
            nvf_build::Channel::Nightly => self.cache_root.join(NIGHTLY_CACHE),
            nvf_build::Channel::Profiler => self.cache_root.join(PROFILER_CACHE),
        }
    }
    /// NVForever's own mod folder (plugins/archives/loose files layered over the
    /// read-only game Data). Mods are never installed into the game's Data folder.
    pub fn mods(&self) -> PathBuf {
        self.root.join("mods")
    }
    /// Resolves `<home>/profiles/<name>` after validating that `name` is a single plain
    /// folder segment (no path separators, drive prefixes, `.`, or `..`) and that an
    /// existing target stays inside `<home>/profiles` after symlink resolution.
    pub fn launcher_profile_dir(&self, name: &str) -> Result<PathBuf, InstallError> {
        if name.is_empty()
            || name.trim() != name
            || name == "."
            || name == ".."
            || name.contains(['/', '\\', ':', '\0'])
        {
            return Err(InstallError::Config(format!("invalid profile name: {name:?}")));
        }
        let mut comps = Path::new(name).components();
        if !matches!((comps.next(), comps.next()), (Some(std::path::Component::Normal(_)), None)) {
            return Err(InstallError::Config(format!("invalid profile name: {name:?}")));
        }
        let profiles = self.root.join("profiles");
        if std::fs::symlink_metadata(&profiles).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(InstallError::Config(format!(
                "profiles folder {} must not be a symlink",
                profiles.display()
            )));
        }
        let dir = profiles.join(name);
        if std::fs::symlink_metadata(&dir).is_ok() {
            let base = std::fs::canonicalize(&profiles).map_err(|e| InstallError::Io(profiles.clone(), e))?;
            let resolved = std::fs::canonicalize(&dir).map_err(|e| InstallError::Io(dir.clone(), e))?;
            if !is_within(&resolved, &base) || resolved == base {
                return Err(InstallError::Config(format!(
                    "profile folder {} leaves {}",
                    dir.display(),
                    profiles.display()
                )));
            }
        }
        Ok(dir)
    }

    pub fn subdirs(&self) -> [PathBuf; 4] {
        [self.saves(), self.logs(), self.cache(), self.mods()]
    }

    pub fn create(&self) -> Result<(), InstallError> {
        for d in std::iter::once(self.root.clone()).chain(self.subdirs()) {
            guard_write(&d, None)?;
            std::fs::create_dir_all(&d).map_err(|e| InstallError::Io(d.clone(), e))?;
        }
        Ok(())
    }

    /// First run of a new home: when it has no settings file yet, take the game's
    /// location from `old`'s settings and copy `old`'s saves that are not here already
    /// (copies; the old folder is left as it was). Returns the names of the saves copied.
    pub fn adopt_legacy(&self, old: &EngineHome) -> Result<Vec<String>, InstallError> {
        if is_within(&self.root, &old.root) || is_within(&old.root, &self.root) || self.config_file().exists() {
            return Ok(Vec::new());
        }
        // Written even without a game folder (`Path=` empty, asked for at the start): the
        // INI marks the home as set up, so saves are copied once and a save deleted here
        // later does not come back.
        Config::load(old)?.save(self, None)?;
        // The old home's player has started the game before.
        let p = self.config_file();
        let text = std::fs::read_to_string(&p).map_err(|e| InstallError::Io(p.clone(), e))?;
        write_whole(&p, after_first_start(&text).as_bytes())?;
        let mut copied = Vec::new();
        let Ok(entries) = std::fs::read_dir(old.saves()) else { return Ok(copied) };
        for e in entries.flatten() {
            let from = e.path();
            let to = self.saves().join(e.file_name());
            if !from.is_file() || to.exists() {
                continue;
            }
            guard_write(&to, None)?;
            std::fs::create_dir_all(self.saves()).map_err(|err| InstallError::Io(self.saves(), err))?;
            std::fs::copy(&from, &to).map_err(|err| InstallError::Io(to.clone(), err))?;
            copied.push(e.file_name().to_string_lossy().into_owned());
        }
        copied.sort();
        Ok(copied)
    }
}

/// The original game's per-user folder (INIs, saves; its plugins.txt is in
/// `%LOCALAPPDATA%\FalloutNV` [observed]). Original saves here are read on explicit import only, never
/// written (owner decision 2026-12-01, #4984). Windows: `Documents\My Games\FalloutNV` [documented: community/xEdit
/// docs; verify on the user's PC], where Documents is the Documents known folder, so a
/// Documents folder redirected (e.g. to OneDrive or another drive) is followed.
/// The original game's per-user folder for `kind` (Windows: `Documents\My Games\<game>`).
pub fn original_user_dir_for(kind: GameKind) -> Option<PathBuf> {
    if cfg!(windows) {
        directories::UserDirs::new()
            .and_then(|u| u.document_dir().map(|d| d.join("My Games").join(kind.user_folder_name())))
    } else {
        None
    }
}

pub fn original_user_dir() -> Option<PathBuf> {
    original_user_dir_for(GameKind::FalloutNV)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation(pub String);

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The original game's load-order folder, `%LOCALAPPDATA%\FalloutNV` (its `plugins.txt`
/// [observed]). NVForever's own list has the same file name, so a home pointed here
/// would write over the original's [#1987]. NVForever reads MO2's copy there
/// (`mo2::plugins_file`) and never writes it.
/// The original game's load-order folder for `kind` (Windows: `%LOCALAPPDATA%\<game>`).
pub fn original_load_order_dir_for(kind: GameKind) -> Option<PathBuf> {
    if cfg!(windows) {
        directories::BaseDirs::new().map(|d| d.data_local_dir().join(kind.user_folder_name()))
    } else {
        None
    }
}

pub fn original_load_order_dir() -> Option<PathBuf> {
    original_load_order_dir_for(GameKind::FalloutNV)
}

/// The original games' folders outside their installs: user folders and load-order folders
/// for both Fallout: New Vegas and Oblivion.
pub(crate) fn original_dirs() -> impl Iterator<Item = PathBuf> {
    [
        original_user_dir_for(GameKind::FalloutNV),
        original_load_order_dir_for(GameKind::FalloutNV),
        original_user_dir_for(GameKind::Oblivion),
        original_load_order_dir_for(GameKind::Oblivion),
    ]
    .into_iter()
    .flatten()
}

/// The first `<dir>\<stem>NNN.<ext>` (from 001) that does not exist yet: a screenshot that
/// keeps the earlier runs' [#1987].
pub fn first_unused(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    (1u32..)
        .map(|n| dir.join(format!("{stem}{n:03}.{ext}")))
        .find(|p| !p.exists())
        .expect("a free number")
}

/// The files a program runs as, for the separation checks: always `exe` itself, and the
/// AppImage file too when `exe` lies inside the AppImage's tree (the runtime sets `APPDIR` to
/// that tree and `APPIMAGE` to the file, docs/design/linux-appimage.md). A check is only ever
/// added, never dropped: a stray `APPDIR` or `APPIMAGE` (inherited from another AppImage, or
/// set by hand) cannot hide the program itself. `APPIMAGE` counts only when it is absolute and
/// a regular file, and `APPDIR` is compared in its resolved form, since the runtime builds it
/// from `TMPDIR` as given while `current_exe()` is resolved [documented: type2-runtime
/// runtime.c @20251108]. So an AppImage kept inside the game folder is refused as an
/// unpacked release there is (#6630).
pub fn running_files(exe: &Path, appdir: Option<&Path>, appimage: Option<&Path>) -> Vec<PathBuf> {
    let mut files = vec![exe.to_path_buf()];
    if let (Some(dir), Some(file)) = (appdir, appimage) {
        let inside = !dir.as_os_str().is_empty() && std::fs::canonicalize(dir).is_ok_and(|d| exe.starts_with(&d));
        if inside && file.is_absolute() && file.is_file() {
            files.push(file.to_path_buf());
            if let Ok(resolved) = std::fs::canonicalize(file) {
                if resolved != file {
                    files.push(resolved);
                }
            }
        }
    }
    files
}

/// [`running_files`] for this process: its own program, and the AppImage file it was started
/// from (the runtime's `APPDIR` and `APPIMAGE`). Empty when the program's path is unknown.
pub fn running_exes() -> Vec<PathBuf> {
    let Ok(exe) = std::env::current_exe() else { return Vec::new() };
    let (dir, file) = (std::env::var_os("APPDIR").map(PathBuf::from), std::env::var_os("APPIMAGE").map(PathBuf::from));
    running_files(&exe, dir.as_deref(), file.as_deref())
}

/// All the ways the two installs could interact. Empty = cleanly separated.
/// `exes` are the files NVForever runs as ([`running_exes`]): none of them may lie in the game.
pub fn check_separation(home: &EngineHome, game: &GameInstall, exes: &[PathBuf]) -> Vec<Violation> {
    let mut v = Vec::new();
    if is_within(&home.root, &game.root) {
        v.push(Violation(format!(
            "TES4Forever home {} is inside the game install {}",
            home.root.display(),
            game.root.display()
        )));
    }
    if is_within(&game.root, &home.root) {
        v.push(Violation(format!(
            "the game install {} is inside the TES4Forever home {}",
            game.root.display(),
            home.root.display()
        )));
    }
    for e in exes {
        if is_within(e, &game.root) {
            v.push(Violation(format!(
                "the TES4Forever executable {} is inside the game install; install it in its own folder",
                e.display()
            )));
        }
    }
    v.extend(original_overlaps(&home.root));
    v
}

/// The original game's folders outside its install that `home` is inside or holds.
pub(crate) fn original_overlaps(home: &Path) -> Vec<Violation> {
    original_dirs()
        .filter(|u| is_within(home, u) || is_within(u, home))
        .map(|u| Violation(format!("TES4Forever home {} overlaps the original game's user folder {}", home.display(), u.display())))
        .collect()
}

/// The folders NVForever never writes into, as far as this process knows them: the game
/// install it remembered ([`remember_game`]) and the original game's user and load-order
/// folders ([`original_user_dir`], [`original_load_order_dir`]). A folder the player picks
/// for NVForever's own output (Photo Mode's photos, #6639) is refused inside any of them;
/// [`guard_write`] holds the same line for every single file.
pub fn protected_folders() -> Vec<PathBuf> {
    GAME_IN_USE.get().map(|g| g.root.clone()).into_iter().chain(original_dirs()).collect()
}

/// The game install this process reads, set once at start-up ([`remember_game`]).
pub(crate) static GAME_IN_USE: std::sync::OnceLock<GameInstall> = std::sync::OnceLock::new();

/// Remember the game install this process reads, so that [`guard_write`] refuses writes
/// into it even where the caller has no [`GameInstall`] at hand (a save, a test aid's
/// output). The first call wins; later ones are ignored.
pub fn remember_game(game: &GameInstall) {
    let _ = GAME_IN_USE.set(game.clone());
}

/// [`remember_game`] for the install whose `Data` folder (or root) is `data`, when it
/// opens; a folder that is not a game install is ignored.
pub fn remember_game_at(data: &Path) {
    if let Ok(g) = GameInstall::open(data) {
        remember_game(&g);
    }
}

/// The entry `name` of the folder `dir`, matched regardless of case: the exact name when
/// it exists, else the first entry whose name equals it ignoring ASCII case. `None` when
/// neither exists. The game's own names are mixed case; a copy on a case-sensitive file
/// system may differ (#995).
pub fn child_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.exists() {
        return Some(exact);
    }
    std::fs::read_dir(dir).ok()?.flatten().find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name)).map(|e| e.path())
}

/// Gatekeeper for every file NVForever writes: never into `game`, the remembered game
/// install ([`remember_game`]) or the original game's user folder.
pub fn guard_write(path: &Path, game: Option<&GameInstall>) -> Result<(), InstallError> {
    for g in [game, GAME_IN_USE.get()].into_iter().flatten() {
        if g.contains(path) {
            return Err(InstallError::WriteDenied {
                path: path.to_path_buf(),
                reason: format!("it is inside the original game install {}", g.root.display()),
            });
        }
    }
    for u in original_dirs() {
        if is_within(path, &u) {
            return Err(InstallError::WriteDenied {
                path: path.to_path_buf(),
                reason: format!("it is inside the original game's user folder {}", u.display()),
            });
        }
    }
    Ok(())
}

/// The home's settings, `TES4Forever.ini`:
///
/// ```ini
/// [Game]
/// Path=F:\SteamLibrary\steamapps\common\Fallout New Vegas
///
/// [Text]
/// CodePage=1251
/// ```
///
/// `Path` is the original game's install folder (the one holding `Data`), read-only input.
/// `CodePage` is the encoding of the game's text (`fnv_util::text`, #1439): 1252
/// (the default, English installs), 1251 (Russian), 1250 (Central European), or
/// 936 (GB18030/GBK for simplified Chinese). [`Config::save`] preserves this setting.
/// Saving changes only the keys it owns and keeps every other line, so the file can carry
/// comments and settings of later builds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config {
    /// The original game's install folder (read-only input).
    pub game_dir: Option<PathBuf>,
    /// `[Text] CodePage`, as written (checked where it is used); None: not set.
    pub code_page: Option<String>,
    /// `[Interface] CjkFontPath`, absolute or relative to the INI.
    pub cjk_font_path: Option<PathBuf>,
}

/// `nvforever.json` of earlier builds; unknown keys are ignored.
#[derive(Deserialize)]
struct LegacyConfig {
    #[serde(default)]
    game_dir: Option<PathBuf>,
}

const INI_HEADER: &str = "; TES4Forever settings. Path is your Oblivion folder (the one holding Data);\n; change it here, or delete this file to be asked again at the next start.\n; [design, #2215] Pip-Boy pages use their menu files by default.\n; To use hand-built Pip-Boy pages, add a [UI] section with an empty TileMenus= line.\n";

impl Config {
    /// The INI, else the `nvforever.json` of an earlier build in the same folder, else
    /// nothing set.
    pub fn load(home: &EngineHome) -> Result<Config, InstallError> {
        let p = home.config_file();
        match std::fs::read_to_string(&p) {
            Ok(t) => return Ok(Config::from_ini(&t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(InstallError::Io(p, e)),
        }
        let legacy = home.root.join(LEGACY_CONFIG_FILE);
        let text = match std::fs::read_to_string(&legacy) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Config::default()),
            Err(e) => return Err(InstallError::Io(legacy, e)),
        };
        let c: LegacyConfig =
            serde_json::from_str(&text).map_err(|e| InstallError::Config(format!("{}: {e}", legacy.display())))?;
        Ok(Config {
            game_dir: c.game_dir,
            ..Config::default()
        })
    }

    pub fn from_ini(text: &str) -> Config {
        Config {
            game_dir: ini_get(text, "Game", "Path").filter(|s| !s.is_empty()).map(PathBuf::from),
            code_page: ini_get(text, "Text", "CodePage").filter(|s| !s.is_empty()),
            cjk_font_path: ini_get(text, "Interface", "CjkFontPath")
                .map(|path| path.trim_matches('"').trim().to_owned())
                .filter(|path| !path.is_empty())
                .map(PathBuf::from),
        }
    }

    /// `text` (an existing INI, or empty) with this config's keys set. A new INI is marked
    /// as not started with yet ([`FIRST_START_KEY`]).
    pub fn to_ini(&self, text: &str) -> String {
        let new = text.trim().is_empty();
        let base = if new { INI_HEADER.to_string() } else { text.to_string() };
        let path = self.game_dir.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let t = ini_set(&base, "Game", "Path", &path);
        if new {
            with_first_start(&t)
        } else {
            t
        }
    }

    pub fn save(&self, home: &EngineHome, game: Option<&GameInstall>) -> Result<(), InstallError> {
        let p = home.config_file();
        guard_write(&p, game)?;
        let old = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(InstallError::Io(p, e)),
        };
        std::fs::create_dir_all(&home.root).map_err(|e| InstallError::Io(home.root.clone(), e))?;
        write_whole(&p, self.to_ini(&old).as_bytes())
    }
}

/// Write a small text file whole or not at all: beside its place as `<name>.tmp`,
/// flushed, then renamed over the old one. A crash or a full disk mid-write leaves the
/// old file, not a cut one (a cut plugins.txt would come back with the lost plugins
/// switched off, #1982). The caller has passed `path` through [`guard_write`].
pub fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), InstallError> {
    use std::io::Write;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    let io = |e| InstallError::Io(path.to_path_buf(), e);
    {
        let mut f = std::fs::File::create(&tmp).map_err(io)?;
        f.write_all(bytes).map_err(io)?;
        f.sync_all().map_err(io)?;
    }
    std::fs::rename(&tmp, path).map_err(io)
}

/// The name of an INI line's `[section]`, if it is one.
fn ini_section(line: &str) -> Option<&str> {
    let t = line.trim();
    t.strip_prefix('[').and_then(|r| r.strip_suffix(']')).map(str::trim)
}

/// `key=value` of an INI line that is not a comment, both trimmed.
fn ini_pair(line: &str) -> Option<(&str, &str)> {
    let t = line.trim();
    if t.starts_with(';') || t.starts_with('#') {
        return None;
    }
    t.split_once('=').map(|(k, v)| (k.trim(), v.trim()))
}

/// Every `key=value` line of `[section]` (the section's name compared without case), in
/// file order, comments left out; a key given twice is listed twice. The launcher lists
/// the `[Settings]` rows with it.
pub fn ini_pairs(text: &str, section: &str) -> Vec<(String, String)> {
    let mut in_section = false;
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(s) = ini_section(line) {
            in_section = s.eq_ignore_ascii_case(section);
        } else if in_section {
            if let Some((k, v)) = ini_pair(line) {
                out.push((k.to_string(), v.to_string()));
            }
        }
    }
    out
}

/// The value of `key` in `[section]` (names compared without case); the first one wins.
pub fn ini_get(text: &str, section: &str, key: &str) -> Option<String> {
    let mut in_section = false;
    for line in text.lines() {
        if let Some(s) = ini_section(line) {
            in_section = s.eq_ignore_ascii_case(section);
        } else if in_section {
            if let Some((_, v)) = ini_pair(line).filter(|(k, _)| k.eq_ignore_ascii_case(key)) {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// `[Game] FirstStart`: `1` in an INI NVForever has not started with yet. Whatever makes a
/// new INI (the first start, `fnvtool setup`, the launcher) writes it, and the engine's
/// start sets it to `0` [design, #3909: an INI without the key was made before it, by a
/// player who has started the game, so nothing is taken for a first start].
pub const FIRST_START_KEY: &str = "FirstStart";

/// `text` marked as an INI the engine has not started with yet ([`FIRST_START_KEY`]).
pub fn with_first_start(text: &str) -> String {
    ini_set(text, "Game", FIRST_START_KEY, "1")
}

/// Whether the INI `text` is marked as not started with yet ([`FIRST_START_KEY`]).
pub fn first_start_pending(text: &str) -> bool {
    ini_get(text, "Game", FIRST_START_KEY).is_some_and(|v| v.trim() == "1")
}

/// `text` marked as started with ([`FIRST_START_KEY`] `0`).
pub fn after_first_start(text: &str) -> String {
    ini_set(text, "Game", FIRST_START_KEY, "0")
}

/// `text` with `key=value` in `[section]`: the first such line replaced, else the key added
/// after the section's last line, else the section added at the end. Other lines are kept.
pub fn ini_set(text: &str, section: &str, key: &str, value: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let entry = format!("{key}={value}");
    let mut in_section = false;
    let mut last_in_section: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        if let Some(s) = ini_section(line) {
            in_section = s.eq_ignore_ascii_case(section);
            if in_section {
                last_in_section = Some(i);
            }
        } else if in_section {
            if ini_pair(line).is_some_and(|(k, _)| k.eq_ignore_ascii_case(key)) {
                lines[i] = entry;
                return lines.join("\n") + "\n";
            }
            if !line.trim().is_empty() {
                last_in_section = Some(i);
            }
        }
    }
    match last_in_section {
        Some(i) => lines.insert(i + 1, entry),
        None => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!("[{section}]"));
            lines.push(entry);
        }
    }
    lines.join("\n") + "\n"
}

/// The canonical path, without Windows' verbatim prefix where the plain form means the
/// same (`\\?\C:\x` → `C:\x`, `\\?\UNC\srv\x` → `\\srv\x`): it is shown to the player and
/// stored in the INI.
fn canonical(p: &Path) -> Result<PathBuf, InstallError> {
    std::fs::canonicalize(p).map(|c| plain(&c)).map_err(|e| InstallError::Io(p.to_path_buf(), e))
}

fn plain(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') && rest.len() < 260 => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

/// Best-effort absolute, normalized form even for paths that do not exist yet:
/// canonicalize the longest existing ancestor and append the rest lexically.
pub fn normalize(p: &Path) -> PathBuf {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir().map(|c| c.join(p)).unwrap_or_else(|_| p.to_path_buf())
    };
    let mut existing = abs.clone();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(c) = std::fs::canonicalize(&existing) {
            let mut out = c;
            for t in tail.iter().rev() {
                out.push(t);
            }
            return lexical(&out);
        }
        // Walk up by component, not file_name(): file_name() is None for a path that
        // ends in `..`, which used to drop to the uncanonicalized path, so a symlinked
        // base (macOS /var -> /private/var) no longer matched its canonical form.
        let last = match existing.components().next_back() {
            Some(c @ (Component::Normal(_) | Component::ParentDir | Component::CurDir)) => c.as_os_str().to_os_string(),
            _ => return lexical(&abs),
        };
        match existing.parent() {
            Some(parent) => {
                tail.push(last);
                existing = parent.to_path_buf();
            }
            None => return lexical(&abs),
        }
    }
}

fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn key(p: &Path) -> String {
    let s = normalize(p).to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

/// True if `inner` is `outer` or below it.
pub fn is_within(inner: &Path, outer: &Path) -> bool {
    let i = key(inner);
    let o = key(outer);
    i == o || i.starts_with(&(o + "/"))
}

/// Reads `<profile_dir>/archives.txt` in order, skipping blank and comment (`#` / `;`)
/// lines and deduplicating case-insensitively (first occurrence wins). Returns `None` when
/// the file is missing, unreadable, or holds no entries.
pub fn read_launcher_profile_archives(profile_dir: &Path) -> Option<(Vec<String>, PathBuf)> {
    let path = profile_dir.join("archives.txt");
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
        let base = std::fs::canonicalize(profile_dir).ok()?;
        let resolved = std::fs::canonicalize(&path).ok()?;
        if !is_within(&resolved, &base) {
            return None;
        }
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if seen.insert(trimmed.to_ascii_lowercase()) {
            out.push(trimmed.to_string());
        }
    }
    (!out.is_empty()).then_some((out, path))
}

#[cfg(test)]
mod tests {
    /// The smoke runner starts every game launch without a home of its own from the INI a
    /// fresh install gets (tools/smoke/smoke/player.py, #7903): its fixture is this, with an
    /// empty `Path=` the runner fills in.
    #[test]
    fn the_smoke_runs_fresh_ini_is_the_launchers() {
        let fixture = include_str!("../../../tools/smoke/fixtures/fresh-install.ini").replace("\r\n", "\n");
        assert_eq!(Config::default().to_ini(""), fixture, "update tools/smoke/fixtures/fresh-install.ini to match");
        assert!(first_start_pending(&fixture));
    }

    use super::*;

    /// This crate's `eprintln!` loses the line, not the program, when stderr is a pipe
    /// whose reader has gone (#8657): a child of this test with its stderr piped writes only
    /// after the pipe is closed. `std::eprintln!` would panic there.
    #[test]
    fn a_line_to_a_closed_stderr_pipe_does_not_panic() {
        let dir = tmp("closed-stderr");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "tests::writes_after_the_pipe_closes", "--nocapture", "--test-threads=1"])
            .env("NVF_CLOSED_STDERR_TEST", &dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stderr.take());
        std::fs::write(dir.join("closed"), b"").unwrap();
        let ended = child.wait().unwrap();
        assert!(ended.success(), "the writer: {ended}");
        assert!(dir.join("done").exists(), "the writer did not get past its lines");
    }

    #[test]
    #[ignore = "entered only by a_line_to_a_closed_stderr_pipe_does_not_panic"]
    fn writes_after_the_pipe_closes() {
        let dir = PathBuf::from(std::env::var_os("NVF_CLOSED_STDERR_TEST").expect("the parent test only"));
        let start = std::time::Instant::now();
        while !dir.join("closed").exists() {
            assert!(start.elapsed() < std::time::Duration::from_secs(60), "the parent never closed the pipe");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        for n in 0..100 {
            eprintln!("a warning into a closed pipe ({n})");
        }
        std::fs::write(dir.join("done"), b"").unwrap();
    }

    /// The AppImage file is checked beside the program, never in its place (#6630).
    #[test]
    fn running_files_add_the_appimage_inside_its_tree() {
        let t = tmp("running");
        let dir = t.join(".mount_NVForeABC");
        let exe = dir.join("usr/lib/nvforever/nvforever");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let file = t.join("NVForever-x86_64.AppImage");
        std::fs::write(&file, b"").unwrap();
        std::fs::write(&exe, b"").unwrap();
        let exe = std::fs::canonicalize(&exe).unwrap();
        let file = std::fs::canonicalize(&file).unwrap();
        assert_eq!(running_files(&exe, Some(&dir), Some(&file)), vec![exe.clone(), file.clone()]);
        // Not under the tree (a tarball started from an AppImage's child), no APPDIR, an empty
        // one, APPDIR elsewhere, APPIMAGE empty, relative or missing: the program only.
        let other = Path::new("/opt/nvf/nvforever");
        assert_eq!(running_files(other, Some(&dir), Some(&file)), vec![other.to_path_buf()]);
        assert_eq!(running_files(&exe, None, Some(&file)), vec![exe.clone()]);
        assert_eq!(running_files(&exe, Some(Path::new("")), Some(&file)), vec![exe.clone()]);
        assert_eq!(running_files(&exe, Some(&t.join("elsewhere")), Some(&file)), vec![exe.clone()]);
        assert_eq!(running_files(&exe, Some(&dir), Some(Path::new(""))), vec![exe.clone()]);
        assert_eq!(running_files(&exe, Some(&dir), Some(Path::new("NVForever-x86_64.AppImage"))), vec![exe.clone()]);
        assert_eq!(running_files(&exe, Some(&dir), Some(&t.join("gone.AppImage"))), vec![exe.clone()]);
        // APPDIR="/" puts every program inside, yet the program itself is still checked.
        assert!(running_files(&exe, Some(Path::new("/")), Some(&file)).contains(&exe));
        #[cfg(unix)]
        {
            // APPDIR through a symlinked base (the runtime keeps TMPDIR as given), the program
            // resolved: still inside.
            let link = t.join("link");
            std::os::unix::fs::symlink(&t, &link).unwrap();
            assert_eq!(running_files(&exe, Some(&link.join(".mount_NVForeABC")), Some(&file)), vec![exe.clone(), file.clone()]);
            // Symlink outside game folder -> AppImage inside game folder (and vice versa):
            // both the raw path and its resolved target are returned for separation checks.
            let game_dir = t.join("game");
            let outside_dir = t.join("outside");
            std::fs::create_dir_all(&game_dir).unwrap();
            std::fs::create_dir_all(&outside_dir).unwrap();
            let inside_img = game_dir.join("NVForever-x86_64.AppImage");
            let outside_link = outside_dir.join("NVForever-x86_64.AppImage");
            std::fs::write(&inside_img, b"").unwrap();
            std::os::unix::fs::symlink(&inside_img, &outside_link).unwrap();
            assert_eq!(
                running_files(&exe, Some(&dir), Some(&outside_link)),
                vec![exe.clone(), outside_link.clone(), std::fs::canonicalize(&inside_img).unwrap()]
            );
            let outside_img = outside_dir.join("real.AppImage");
            let inside_link = game_dir.join("link.AppImage");
            std::fs::write(&outside_img, b"").unwrap();
            std::os::unix::fs::symlink(&outside_img, &inside_link).unwrap();
            assert_eq!(
                running_files(&exe, Some(&dir), Some(&inside_link)),
                vec![exe.clone(), inside_link.clone(), std::fs::canonicalize(&outside_img).unwrap()]
            );
        }
        std::fs::remove_dir_all(&t).ok();
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvf-install-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A write with no game at hand is still refused inside the remembered install
    /// (#994); outside it, it is allowed.
    #[test]
    fn remembered_game_refuses_writes_without_a_game_at_hand() {
        let root = tmp("remembered");
        let g = fake_game(&root.join("game"));
        remember_game_at(&g.data);
        let inside = root.join("game").join("Data").join("out").join("trace.jsonl");
        assert!(matches!(guard_write(&inside, None), Err(InstallError::WriteDenied { .. })));
        assert!(matches!(guard_write(&root.join("game").join("shot.png"), None), Err(InstallError::WriteDenied { .. })));
        assert!(guard_write(&root.join("elsewhere").join("trace.jsonl"), None).is_ok());
        // The same install is among the folders a chosen output folder may not be in.
        assert!(protected_folders().iter().any(|p| is_within(&root.join("game"), p)));
    }

    /// The original's load-order folder is guarded as its user folder is, and a home
    /// there is reported (Windows, where the folder is known) [#1987]. Nothing is written.
    #[test]
    fn the_originals_load_order_folder_is_guarded() {
        let Some(lo) = original_load_order_dir() else { return };
        assert!(matches!(guard_write(&lo.join("plugins.txt"), None), Err(InstallError::WriteDenied { .. })));
        let root = tmp("loadorder");
        let g = fake_game(&root.join("game"));
        assert_eq!(check_separation(&EngineHome::new(lo.clone()), &g, &[]).len(), 1);
        assert_eq!(check_separation(&EngineHome::new(lo.join("TES4Forever")), &g, &[]).len(), 1);
        // NVForever's own folder beside it is fine.
        let own = lo.parent().unwrap().join("TES4Forever-guard-test");
        assert!(guard_write(&own.join("plugins.txt"), None).is_ok());
    }

    /// Screenshots take the first number not used yet, so a run keeps the last run's.
    #[test]
    fn a_screenshot_takes_the_first_free_number() {
        let d = tmp("shots");
        assert_eq!(first_unused(&d, "nvforever-", "png"), d.join("nvforever-001.png"));
        std::fs::write(d.join("nvforever-001.png"), b"").unwrap();
        std::fs::write(d.join("nvforever-002.png"), b"").unwrap();
        assert_eq!(first_unused(&d, "nvforever-", "png"), d.join("nvforever-003.png"));
        assert_eq!(EngineHome::new(&d).screenshots(), d.join("screenshots"));
    }

    /// A copy whose names differ in case from the game's (`data/falloutnv.esm`,
    /// `deadmoney.esm`), as on a case-sensitive file system, still opens, and its files
    /// are found by the game's names (#995).
    #[test]
    fn a_lower_case_copy_opens_and_finds_the_masters() {
        let root = tmp("lowercase");
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("falloutnv.esm"), b"TES4").unwrap();
        std::fs::write(data.join("deadmoney.esm"), b"TES4").unwrap();
        for at in [root.clone(), data.clone()] {
            let g = GameInstall::open(&at).unwrap();
            assert!(g.data.file_name().unwrap().eq_ignore_ascii_case("data"), "{}", g.data.display());
            assert!(g.data_file("FalloutNV.esm").is_some());
            let dm = child_ci(&g.data, "DeadMoney.esm").expect("the add-on master by the game's name");
            assert!(dm.is_file());
        }
        assert!(child_ci(&data, "HonestHearts.esm").is_none());
    }

    fn fake_game(root: &Path) -> GameInstall {
        std::fs::create_dir_all(root.join("Data")).unwrap();
        std::fs::write(root.join("Data").join("FalloutNV.esm"), b"TES4").unwrap();
        GameInstall::open(root).unwrap()
    }

    #[test]
    fn containment() {
        let t = tmp("contain");
        assert!(is_within(&t.join("a/b"), &t));
        assert!(is_within(&t, &t));
        assert!(!is_within(&t.join("ab"), &t.join("a")));
        assert!(is_within(&t.join("a/../a/b"), &t.join("a")));
        std::fs::remove_dir_all(&t).ok();
    }

    /// A base reached through a symlink (macOS: /var -> /private/var) and a path with
    /// `..` below a directory that does not exist yet.
    #[cfg(unix)]
    #[test]
    fn containment_through_symlink_with_dotdot() {
        let t = tmp("symlink");
        std::fs::create_dir_all(t.join("real")).unwrap();
        std::os::unix::fs::symlink(t.join("real"), t.join("link")).unwrap();
        let base = t.join("link");
        assert!(is_within(&base.join("a/../a/b"), &base.join("a")));
        assert!(is_within(&base.join("a/../a/b"), &t.join("real/a")));
        assert!(!is_within(&base.join("a/../c"), &base.join("a")));
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn game_open_accepts_root_or_data() {
        let t = tmp("open");
        let g = fake_game(&t.join("FNV"));
        assert!(g.data.ends_with("Data"));
        let g2 = GameInstall::open(t.join("FNV").join("Data")).unwrap();
        assert_eq!(g.root, g2.root);
        assert!(matches!(GameInstall::open(&t), Err(InstallError::NotAGameInstall(_))));
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn separation_rules() {
        let t = tmp("sep");
        let g = fake_game(&t.join("FNV"));
        let ok = EngineHome::new(t.join("TES4Forever"));
        assert!(check_separation(&ok, &g, &[t.join("TES4Forever-bin/tes4forever.exe")]).is_empty());
        let inside = EngineHome::new(t.join("FNV").join("TES4Forever"));
        assert_eq!(check_separation(&inside, &g, &[]).len(), 1);
        let around = EngineHome::new(t.clone());
        assert_eq!(check_separation(&around, &g, &[]).len(), 1);
        assert_eq!(check_separation(&ok, &g, &[t.join("FNV/tes4forever.exe")]).len(), 1);
        assert_eq!(check_separation(&ok, &g, &[t.join("TES4Forever-bin/tes4forever"), t.join("FNV/NVForever-x86_64.AppImage")]).len(), 1);
        assert_eq!(check_separation(&inside, &g, &[t.join("TES4Forever-bin/tes4forever"), t.join("FNV/NVForever-x86_64.AppImage")]).len(), 2);
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn writes_into_game_are_denied() {
        let t = tmp("guard");
        let g = fake_game(&t.join("FNV"));
        assert!(guard_write(&t.join("FNV/Data/new.esp"), Some(&g)).is_err());
        assert!(guard_write(&t.join("FNV/../FNV/x.txt"), Some(&g)).is_err());
        assert!(guard_write(&t.join("elsewhere/x.txt"), Some(&g)).is_ok());
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn config_roundtrip() {
        let t = tmp("cfg");
        let home = EngineHome::new(t.join("home"));
        home.create().unwrap();
        assert_eq!(Config::load(&home).unwrap(), Config::default());
        let c = Config { game_dir: Some(t.join("FNV")), ..Config::default() };
        c.save(&home, None).unwrap();
        assert_eq!(Config::load(&home).unwrap(), c);
        let text = std::fs::read_to_string(home.config_file()).unwrap();
        assert!(text.starts_with("; TES4Forever settings") && text.contains("\n[Game]\nPath="), "{text}");
        // #3909: a new INI is marked as not started with yet; a save keeps the mark's value.
        assert!(first_start_pending(&text), "{text}");
        let again = Config { game_dir: Some(t.join("Other")), ..Config::default() }.to_ini(&after_first_start(&text));
        assert!(!first_start_pending(&again), "{again}");
        assert!(!first_start_pending("[Game]\nPath=F:\\FNV\n"), "an INI from before the key has been started with");
        std::fs::remove_dir_all(&t).ok();
    }

    /// A hand-made `tes4forever.ini` on a case-sensitive file system is the INI read and
    /// written: a save does not put a second `TES4Forever.ini` beside it. With both names
    /// present the exact one wins, as `child_ci` finds it (#995).
    #[test]
    fn an_existing_ini_is_used_whatever_its_case() {
        let t = tmp("cfg-case");
        let home = EngineHome::new(t.join("home"));
        home.create().unwrap();
        let lower = home.root.join("tes4forever.ini");
        std::fs::write(&lower, "[Game]\nPath=F:\\FNV\n").unwrap();
        let exact = home.root.join(CONFIG_FILE);
        if exact.exists() {
            // A case-insensitive file system (Windows, macOS): both names are one file, so
            // there is no other case to find.
            std::fs::remove_dir_all(&t).ok();
            return;
        }
        assert_eq!(home.config_file(), lower);
        assert_eq!(Config::load(&home).unwrap().game_dir, Some(PathBuf::from("F:\\FNV")));
        Config { game_dir: Some(PathBuf::from("D:\\FNV")), ..Config::default() }.save(&home, None).unwrap();
        assert!(!exact.exists(), "the save made a second INI");
        assert_eq!(Config::load(&home).unwrap().game_dir, Some(PathBuf::from("D:\\FNV")));
        std::fs::write(&exact, "[Game]\nPath=G:\\FNV\n").unwrap();
        assert_eq!(home.config_file(), exact);
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn code_page_is_read_and_kept() {
        assert_eq!(Config::from_ini("[Text]\nCodePage=\n").code_page, None);
        for page in ["1251", "936", "65001", "UTF-8"] {
            let ini = format!("[Game]\nPath=C:\\FNV\n\n[Text]\nCodePage = {page}\n");
            assert_eq!(Config::from_ini(&ini).code_page.as_deref(), Some(page));
            let again = Config { game_dir: Some(PathBuf::from("D:\\FNV")), ..Config::default() }.to_ini(&ini);
            assert_eq!(Config::from_ini(&again).code_page.as_deref(), Some(page));
        }
    }

    #[test]
    fn cjk_font_path_is_optional_and_kept_when_saving() {
        let text = "[Interface]\nCjkFontPath = \"fonts/My CJK font.otf\"\n";
        let path = Path::new("fonts/My CJK font.otf");
        assert_eq!(Config::from_ini(text).cjk_font_path.as_deref(), Some(path));
        assert_eq!(
            Config::from_ini("[Interface]\nCjkFontPath=\n").cjk_font_path,
            None
        );
        assert_eq!(
            Config::from_ini(&Config::default().to_ini(text))
                .cjk_font_path
                .as_deref(),
            Some(path)
        );
    }

    #[test]
    fn verbatim_prefix_dropped() {
        assert_eq!(plain(Path::new(r"\\?\F:\Steam\FNV")), PathBuf::from(r"F:\Steam\FNV"));
        assert_eq!(plain(Path::new(r"\\?\UNC\srv\share\FNV")), PathBuf::from(r"\\srv\share\FNV"));
        assert_eq!(plain(Path::new(r"\\?\Volume{x}\FNV")), PathBuf::from(r"\\?\Volume{x}\FNV"));
        assert_eq!(plain(Path::new("/home/x")), PathBuf::from("/home/x"));
    }

    #[test]
    fn ini_keeps_missing_and_empty_tile_menu_lists_distinct() {
        for (text, expected) in [
            ("", None),
            ("[UI]\n;TileMenus=MapMenu\n", None),
            ("[UI]\nTileMenus=\n", Some("")),
            ("[ui]\ntilemenus =   \n", Some("")),
            ("[UI]\nTileMenus=MapMenu,StatsMenu\n", Some("MapMenu,StatsMenu")),
        ] {
            assert_eq!(ini_get(text, "UI", "TileMenus").as_deref(), expected);
            let saved = Config::default().to_ini(text);
            assert_eq!(ini_get(&saved, "UI", "TileMenus").as_deref(), expected);
        }
        let new = Config::default().to_ini("");
        assert!(new.contains("add a [UI] section with an empty TileMenus= line"));
    }

    #[test]
    fn ini_pairs_lists_one_section() {
        let t = "[Game]
Path=X

[settings]
; c
a=1
 b = 0.50 
[Other]
c=2
";
        assert_eq!(ini_pairs(t, "Settings"), vec![("a".to_string(), "1".to_string()), ("b".to_string(), "0.50".to_string())]);
        assert!(ini_pairs(t, "None").is_empty());
    }

    #[test]
    fn ini_keeps_other_lines() {
        let text = "; mine\n[Display]\nW=1\n\n[game]\n; the folder\npath = C:\\Old\nOther=2\n";
        assert_eq!(ini_get(text, "Game", "Path").as_deref(), Some("C:\\Old"));
        assert_eq!(
            ini_set(text, "Game", "Path", "F:\\FNV"),
            "; mine\n[Display]\nW=1\n\n[game]\n; the folder\nPath=F:\\FNV\nOther=2\n"
        );
        assert_eq!(ini_set("[Display]\nW=1\n", "Game", "Path", "X"), "[Display]\nW=1\n\n[Game]\nPath=X\n");
        assert_eq!(ini_set("[Game]\nOther=2\n\n[Display]\n", "Game", "Path", "X"), "[Game]\nOther=2\nPath=X\n\n[Display]\n");
        assert_eq!(ini_get("[Game]\n;Path=no\n", "Game", "Path"), None);
        assert_eq!(ini_get("Path=top\n[Other]\nPath=no\n", "Game", "Path"), None);
    }

    #[test]
    fn the_nightly_keeps_its_saves_and_cache_apart() {
        let home = EngineHome::new("/h");
        assert!(!home.is_nightly(), "tests build as stable");
        let nightly = home.for_channel(nvf_build::Channel::Nightly);
        assert_eq!(nightly.saves(), Path::new("/h/saves/Nightly"));
        assert_eq!(nightly.cache(), Path::new("/h/cache/nightly"));
        // Shared: the settings, mods and logs.
        assert_eq!(nightly.config_file(), home.config_file());
        assert_eq!(nightly.mods(), home.mods());
        assert_eq!(nightly.logs(), home.logs());
        let stable = nightly.for_channel(nvf_build::Channel::Stable);
        assert_eq!(stable.saves(), Path::new("/h/saves"));
        assert_eq!(stable.cache(), Path::new("/h/cache"));
    }

    #[test]
    fn the_profiler_keeps_its_saves_and_cache_apart() {
        let home = EngineHome::new("/h");
        let profiler = home.for_channel(nvf_build::Channel::Profiler);
        assert_eq!(profiler.channel(), nvf_build::Channel::Profiler);
        assert!(!profiler.is_nightly());
        assert_eq!(profiler.saves(), Path::new("/h/saves/Profiler"));
        assert_eq!(profiler.cache(), Path::new("/h/cache/profiler"));
        assert_eq!(profiler.config_file(), home.config_file());
        assert_eq!(profiler.mods(), home.mods());
        assert_eq!(profiler.logs(), home.logs());
        let nightly = profiler.for_channel(nvf_build::Channel::Nightly);
        assert_eq!(nightly.saves(), Path::new("/h/saves/Nightly"));
        assert_eq!(nightly.for_channel(nvf_build::Channel::Stable).saves(), Path::new("/h/saves"));
    }

    #[test]
    fn legacy_json_is_read_and_adopted() {
        let t = tmp("legacy");
        let old = EngineHome::new(t.join("old"));
        old.create().unwrap();
        std::fs::write(old.root.join(LEGACY_CONFIG_FILE), r#"{"format":"nvforever.config/1","game_dir":"F:\\FNV"}"#).unwrap();
        std::fs::write(old.saves().join("a.nvfsave"), b"1").unwrap();
        let new = EngineHome::new(t.join("new"));
        new.create().unwrap();
        std::fs::write(new.saves().join("b.nvfsave"), b"2").unwrap();
        std::fs::write(old.saves().join("b.nvfsave"), b"old").unwrap();
        assert_eq!(new.adopt_legacy(&old).unwrap(), ["a.nvfsave"]);
        assert_eq!(Config::load(&new).unwrap().game_dir, Some(PathBuf::from("F:\\FNV")));
        assert!(new.config_file().is_file());
        assert!(!first_start_pending(&std::fs::read_to_string(new.config_file()).unwrap()), "an old home's player has started before (#3909)");
        assert_eq!(std::fs::read(new.saves().join("b.nvfsave")).unwrap(), b"2");
        assert!(old.saves().join("a.nvfsave").is_file());
        // Once the INI is there, nothing is taken again.
        std::fs::write(old.saves().join("c.nvfsave"), b"3").unwrap();
        assert!(new.adopt_legacy(&old).unwrap().is_empty());
        // Without an old game folder the INI is still written, with the path empty.
        let bare = EngineHome::new(t.join("bare"));
        std::fs::remove_file(old.root.join(LEGACY_CONFIG_FILE)).unwrap();
        assert_eq!(bare.adopt_legacy(&old).unwrap().len(), 3);
        assert_eq!(Config::load(&bare).unwrap(), Config::default());
        assert!(bare.adopt_legacy(&old).unwrap().is_empty());
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn required_files() {
        let t = tmp("required");
        let g = fake_game(&t.join("FNV"));
        assert_eq!(g.missing_files(), REQUIRED_DATA_FILES[1..].to_vec());
        assert!(matches!(g.check_files(), Err(InstallError::MissingFiles(_, ref m)) if m.len() == 7));
        for n in &REQUIRED_DATA_FILES[1..7] {
            // Any case of the name will do.
            std::fs::write(g.data.join(n.to_uppercase()), b"BSA").unwrap();
        }
        // An empty file counts as missing.
        std::fs::write(g.data.join("Update.bsa"), b"").unwrap();
        assert_eq!(g.missing_files(), ["Update.bsa"]);
        std::fs::write(g.data.join("Update.bsa"), b"BSA").unwrap();
        assert!(g.missing_files().is_empty());
        assert!(g.check_files().is_ok());
        assert!(g.addon_masters().is_empty());
        std::fs::write(g.data.join("honesthearts.esm"), b"TES4").unwrap();
        assert_eq!(g.addon_masters(), ["HonestHearts.esm"]);
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn launcher_profile_dir_rejects_traversal_and_symlink_escapes() {
        let t = tmp("profile-dir");
        let home = EngineHome::new(t.join("home"));
        let profiles = home.root.join("profiles");
        std::fs::create_dir_all(profiles.join("Default")).unwrap();
        assert_eq!(home.launcher_profile_dir("Default").unwrap(), profiles.join("Default"));
        assert_eq!(home.launcher_profile_dir("NotCreatedYet").unwrap(), profiles.join("NotCreatedYet"));

        for bad in ["", " ", " Default", "Default ", ".", "..", "a/b", "a\\b", "C:foo", "a\0b"] {
            assert!(home.launcher_profile_dir(bad).is_err(), "expected err for {bad:?}");
        }

        #[cfg(unix)]
        {
            let outside = t.join("outside");
            std::fs::create_dir_all(&outside).unwrap();
            let escape = profiles.join("Escape");
            std::os::unix::fs::symlink(&outside, &escape).unwrap();
            assert!(home.launcher_profile_dir("Escape").is_err());

            let linked_home = EngineHome::new(t.join("linked-home"));
            std::fs::create_dir_all(&linked_home.root).unwrap();
            std::os::unix::fs::symlink(&outside, linked_home.root.join("profiles")).unwrap();
            assert!(linked_home.launcher_profile_dir("Default").is_err());
        }
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn oblivion_detection_and_fnv_precedence() {
        let t = tmp("obl-detect");
        // Pure Oblivion classic install layout.
        let classic = t.join("Oblivion");
        std::fs::create_dir_all(classic.join("Data")).unwrap();
        std::fs::write(classic.join("Data").join("Oblivion.esm"), b"TES4").unwrap();
        let g = GameInstall::open(&classic).unwrap();
        assert_eq!(g.kind(), GameKind::Oblivion);
        assert!(g.is_oblivion());
        assert!(!g.is_fnv());
        assert_eq!(g.master_esm(), "Oblivion.esm");
        assert_eq!(g.missing_files(), OBLIVION_REQUIRED_DATA_FILES[1..].to_vec());
        // Opening via Data directory works identically.
        let g_data = GameInstall::open(classic.join("Data")).unwrap();
        assert_eq!(g_data.kind(), GameKind::Oblivion);
        assert_eq!(g_data.root, g.root);
        // Fill required BSAs + official DLC + Altar* + user mod.
        for n in &OBLIVION_REQUIRED_DATA_FILES[1..] {
            std::fs::write(classic.join("Data").join(n), b"BSA").unwrap();
        }
        assert!(g.missing_files().is_empty());
        assert!(g.check_files().is_ok());
        std::fs::write(classic.join("Data").join("DLCShiveringIsles.esp"), b"TES4").unwrap();
        std::fs::write(classic.join("Data").join("Knights.esp"), b"TES4").unwrap();
        std::fs::write(classic.join("Data").join("AltarESPMain.esp"), b"TES4").unwrap();
        std::fs::write(classic.join("Data").join("UserMod.esp"), b"TES4").unwrap();
        assert_eq!(g.addon_masters(), ["DLCShiveringIsles.esp", "Knights.esp"]);
        assert_eq!(g.official_plugins_present(), ["Oblivion.esm", "DLCShiveringIsles.esp", "Knights.esp"]);
        // Oblivion Remastered ObvData layout.
        let obv = t.join("Content").join("Dev").join("ObvData");
        std::fs::create_dir_all(obv.join("Data")).unwrap();
        std::fs::write(obv.join("Data").join("Oblivion.esm"), b"TES4").unwrap();
        let g_obv = GameInstall::open(&obv).unwrap();
        assert_eq!(g_obv.kind(), GameKind::Oblivion);
        assert_eq!(g_obv.root, canonical(&obv).unwrap());
        // Precedence: FalloutNV.esm wins when both exist (TTW-safe).
        let hybrid = t.join("Hybrid");
        std::fs::create_dir_all(hybrid.join("Data")).unwrap();
        std::fs::write(hybrid.join("Data").join("FalloutNV.esm"), b"TES4").unwrap();
        std::fs::write(hybrid.join("Data").join("Oblivion.esm"), b"TES4").unwrap();
        let g_hybrid = GameInstall::open(&hybrid).unwrap();
        assert_eq!(g_hybrid.kind(), GameKind::FalloutNV);
        assert!(g_hybrid.is_fnv());
        assert!(!g_hybrid.is_oblivion());
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn read_launcher_profile_archives_preserves_order_and_dedups_ci() {
        let t = tmp("profile-archives");
        std::fs::create_dir_all(&t).unwrap();
        assert!(read_launcher_profile_archives(&t).is_none());

        let file = t.join("archives.txt");
        std::fs::write(&file, "  # comment\n; semicolon\n\n   \n").unwrap();
        assert!(read_launcher_profile_archives(&t).is_none());

        std::fs::write(
            &file,
            "\u{feff}Fallout - Textures.bsa\r\n# header\n; another\nModB.bsa\nmodb.BSA\nModA.bsa\n\n",
        )
        .unwrap();
        let (list, from) = read_launcher_profile_archives(&t).expect("non-empty list");
        assert_eq!(from, file);
        assert_eq!(list, ["Fallout - Textures.bsa", "ModB.bsa", "ModA.bsa"]);

        #[cfg(unix)]
        {
            let outside_dir = tmp("profile-archives-outside");
            let outside_file = outside_dir.join("archives.txt");
            std::fs::write(&outside_file, "Outside.bsa\n").unwrap();
            std::fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink(&outside_file, &file).unwrap();
            assert!(read_launcher_profile_archives(&t).is_none());
            std::fs::remove_dir_all(&outside_dir).ok();
        }
        std::fs::remove_dir_all(&t).ok();
    }

    #[test]
    fn real_oblivion_install_opens_read_only() {
        let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else { return };
        let g = GameInstall::open(&root).expect("open NVF_OBLIVION_DATA");
        assert_eq!(g.kind(), GameKind::Oblivion);
        assert!(g.missing_files().is_empty(), "missing: {:?}", g.missing_files());
        assert_eq!(g.addon_masters().len(), OBLIVION_OFFICIAL_DLC_PLUGINS.len(), "{:?}", g.addon_masters());
        let official = g.official_plugins_present();
        assert_eq!(official.len(), 1 + OBLIVION_OFFICIAL_DLC_PLUGINS.len(), "{official:?}");
        assert!(!official.iter().any(|p| p.to_ascii_lowercase().starts_with("altar")), "{official:?}");
    }
}
