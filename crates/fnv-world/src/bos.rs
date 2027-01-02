//! Clean-room `Data/BaseObjectSwapper/*.ini` loader and placement swap table
//! (`docs/spec-notes/base-object-swapper.md`).
//!
//! Discovers and compiles data-driven base-object swap rules (`[Forms]`, `[References]`,
//! `[Transforms]` `|disable`, sections limited to one cell (`[Forms|CellEditorID]`),
//! headerless files, `0xHEX~Plugin.esm` and `EditorID` specifiers, comma-separated swap
//! target lists, `posA` / `rot` / `scale` transforms, and `chanceS` / `chanceR` rolls)
//! against the active [`LoadOrder`].
//!
//! When no swap files exist or no valid rules are compiled, [`BosTable::is_empty`] is
//! `true` and [`BosTable::resolve`] returns the original base FormID immediately without
//! hashing or allocating.

use fnv_esm::LoadOrder;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};

/// Default session seed for `chanceR(...)` rolls [design].
const DEFAULT_RANDOM_SEED: u64 = 0x5EED_B050_2026_1121;
/// Domain-separation salts for SplitMix64 mixing [design].
const SEEDED_SALT: u64 = 0x9E37_79B9_7F4A_7C15;
const RANDOM_SALT: u64 = 0xD1B5_4A32_D192_ED03;
const VARIANT_SALT: u64 = 0x94D0_49BB_1331_11EB;

/// BOS INI dialect controlling game-specific extensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BosDialect {
    /// Default FNV/TTW behavior: `[Forms]` and `[References]` swaps only (`[Transforms]`
    /// is unsupported and `"disable"` is resolved as a normal EditorID/target).
    #[default]
    Legacy,
    /// TES4 (Oblivion) BOS extensions: enables `[Transforms]` and `|disable` rules.
    Tes4,
}

impl BosDialect {
    /// Select [`BosDialect::Tes4`] iff `lo` contains `Oblivion.esm` and does not contain
    /// `FalloutNV.esm` (case-insensitive basename comparison); otherwise
    /// [`BosDialect::Legacy`].
    pub fn for_load_order(lo: &LoadOrder<'_>) -> Self {
        let mut has_oblivion = false;
        let mut has_fnv = false;
        for p in lo.plugins {
            let base = p.name.rsplit(['/', '\\']).next().unwrap_or(&p.name);
            if base.eq_ignore_ascii_case("Oblivion.esm") {
                has_oblivion = true;
            } else if base.eq_ignore_ascii_case("FalloutNV.esm") {
                has_fnv = true;
            }
        }
        if has_oblivion && !has_fnv {
            Self::Tes4
        } else {
            Self::Legacy
        }
    }
}

/// Chance modifier parsed from the optional fourth (`traits`) column of a swap rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Chance {
    /// Unconditional swap (no trait column, or `NONE`).
    Always,
    /// `chanceS(pct)`: deterministic per-reference percentage in `[0.0, 100.0]`.
    Seeded(f32),
    /// `chanceR(pct)`: session-seeded random percentage in `[0.0, 100.0]`.
    Random(f32),
}

/// Where a rule puts the swapped object, parsed from the optional third column. `None`
/// keeps the reference's own value.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Transform {
    /// `posA(x,y,z)`: the position itself, not an offset from the reference's own.
    pub position: Option<[f32; 3]>,
    /// `rot(x,y,z)`: the rotation itself, in degrees in the file, in radians here (as
    /// [`crate::placed::Placement::rotation`]).
    pub rotation: Option<[f32; 3]>,
    /// `scale(s)`: the scale itself `[hypothesis]`: every reference the installed packs
    /// scale has scale 1, so a factor on its own scale would look the same.
    pub scale: Option<f32>,
}

/// The swap a rule makes of one placed reference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swap {
    pub base: u32,
    pub transform: Transform,
    /// When `true`, marks the reference `INITIALLY_DISABLED` (only for non-persistent
    /// references without an `XESP` enable parent) instead of swapping its base object.
    pub disable: bool,
}

/// One compiled swap rule targeting either a specific reference (`[References]`, or
/// `[Transforms]` on a placed reference) or a base form (`[Forms]`, or `[Transforms]` on
/// a base form).
#[derive(Debug, Clone, PartialEq)]
pub struct SwapRule {
    /// Resolved replacement base FormIDs (one entry for a single target; multiple for
    /// comma-separated variant lists). Empty when [`Self::disable`] is `true`.
    pub targets: Vec<u32>,
    /// When `true`, disables matching references instead of swapping their base object.
    pub disable: bool,
    pub chance: Chance,
    pub transform: Transform,
    /// The cell a conditional section (`[Forms|CellEditorID]`) limits the rule to.
    pub cell: Option<u32>,
    /// Monotonic index within the bucket so stacked rules for the same form receive
    /// independent hash streams.
    pub rule_index: u32,
}

/// Why a line, or one transform of a line, was not used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SkipReason {
    MissingPlugin,
    UnknownForm,
    UnsupportedSection,
    UnsupportedFilter,
    Malformed,
    /// The swap is made without this transform: the line itself is not skipped.
    UnknownTransform,
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            SkipReason::MissingPlugin => "skipped, plugin not loaded",
            SkipReason::UnknownForm => "skipped, form not in the load order",
            SkipReason::UnsupportedSection => "skipped, section not supported",
            SkipReason::UnsupportedFilter => "skipped, third column not supported",
            SkipReason::Malformed => "skipped, malformed",
            SkipReason::UnknownTransform => "swapped without an unknown transform",
        })
    }
}

/// The lines of one file that [`SkipReason`] applies to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkipNote {
    pub file: String,
    pub reason: SkipReason,
    pub count: usize,
    /// The first such line's number (from 1) and text.
    pub first_line: usize,
    pub first_text: String,
}

impl fmt::Display for SkipNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {} line(s) {} (first: line {}, `{}`)", self.file, self.count, self.reason, self.first_line, self.first_text)
    }
}

/// Load statistics returned by [`BosTable::report`] for concise startup logging and tests.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BosLoadReport {
    pub files_loaded: usize,
    pub form_rules: usize,
    pub reference_rules: usize,
    pub skipped_missing_plugin: usize,
    pub skipped_unknown_form: usize,
    pub skipped_unsupported_section: usize,
    pub skipped_unsupported_filter: usize,
    pub skipped_malformed: usize,
    /// The same skips by file and reason, with the unknown transforms, in file order.
    pub notes: Vec<SkipNote>,
}

impl BosLoadReport {
    pub fn total_rules(&self) -> usize {
        self.form_rules + self.reference_rules
    }

    pub fn total_skipped(&self) -> usize {
        self.skipped_missing_plugin
            + self.skipped_unknown_form
            + self.skipped_unsupported_section
            + self.skipped_unsupported_filter
            + self.skipped_malformed
    }

    /// Count `line` (number, text) of `file` under `reason`.
    fn note(&mut self, file: &str, reason: SkipReason, line: (usize, &str)) {
        match reason {
            SkipReason::MissingPlugin => self.skipped_missing_plugin += 1,
            SkipReason::UnknownForm => self.skipped_unknown_form += 1,
            SkipReason::UnsupportedSection => self.skipped_unsupported_section += 1,
            SkipReason::UnsupportedFilter => self.skipped_unsupported_filter += 1,
            SkipReason::Malformed => self.skipped_malformed += 1,
            SkipReason::UnknownTransform => {}
        }
        // A file's notes are the last ones, at most one per reason.
        if let Some(n) = self.notes.iter_mut().rev().take_while(|n| n.file == file).find(|n| n.reason == reason) {
            n.count += 1;
        } else {
            self.notes.push(SkipNote { file: file.to_string(), reason, count: 1, first_line: line.0, first_text: line.1.to_string() });
        }
    }
}

/// Compiled Base Object Swapper lookup table for one load order.
#[derive(Debug, Clone)]
pub struct BosTable {
    by_ref: HashMap<u32, Vec<SwapRule>>,
    by_form: HashMap<u32, Vec<SwapRule>>,
    random_seed: u64,
    report: BosLoadReport,
}

impl Default for BosTable {
    fn default() -> Self {
        Self {
            by_ref: HashMap::new(),
            by_form: HashMap::new(),
            random_seed: DEFAULT_RANDOM_SEED,
            report: BosLoadReport::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Forms,
    References,
    Transforms,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResolveErr {
    MissingPlugin,
    UnknownForm,
    Malformed,
}

impl From<ResolveErr> for SkipReason {
    fn from(e: ResolveErr) -> Self {
        match e {
            ResolveErr::MissingPlugin => SkipReason::MissingPlugin,
            ResolveErr::UnknownForm => SkipReason::UnknownForm,
            ResolveErr::Malformed => SkipReason::Malformed,
        }
    }
}

struct FormResolver<'a> {
    lo: &'a LoadOrder<'a>,
    plugins: HashMap<String, usize>,
    edids: Option<HashMap<String, u32>>,
}

impl<'a> FormResolver<'a> {
    fn new(lo: &'a LoadOrder<'a>) -> Self {
        let mut plugins = HashMap::with_capacity(lo.plugins.len());
        for (i, p) in lo.plugins.iter().enumerate() {
            plugins.insert(p.name.to_ascii_lowercase(), i);
        }
        Self { lo, plugins, edids: None }
    }

    fn edid_map(&mut self) -> &HashMap<String, u32> {
        self.edids.get_or_insert_with(|| build_edid_map(self.lo))
    }

    fn resolve(&mut self, raw_spec: &str) -> Result<u32, ResolveErr> {
        let spec = raw_spec.trim();
        if spec.is_empty() {
            return Err(ResolveErr::Malformed);
        }
        if let Some((hex_part, plugin_part)) = spec.split_once('~') {
            let plugin = plugin_part.trim();
            if plugin.is_empty() {
                return Err(ResolveErr::Malformed);
            }
            let hex = hex_part
                .trim()
                .strip_prefix("0x")
                .or_else(|| hex_part.trim().strip_prefix("0X"))
                .unwrap_or_else(|| hex_part.trim());
            if hex.is_empty() || hex.len() > 8 {
                return Err(ResolveErr::Malformed);
            }
            let local_raw = u32::from_str_radix(hex, 16).map_err(|_| ResolveErr::Malformed)?;
            let Some(&pi) = self.plugins.get(&plugin.to_ascii_lowercase()) else {
                return Err(ResolveErr::MissingPlugin);
            };
            // Primary mapping: `0xHEX~Plugin.esm` names a record in `Plugin.esm`'s own
            // load-order slot using the lower 24 bits (tolerating 8-digit FormIDs whose
            // top byte held an author's load-order index) [design].
            let primary = ((pi as u32) << 24) | (local_raw & 0x00FF_FFFF);
            if self.lo.exists(primary) {
                return Ok(primary);
            }
            // Fallback: interpret `local_raw` through the plugin's master table when the
            // record is an override defined by a master of `Plugin.esm`.
            if let Some(mapped) = self.lo.to_global(pi, local_raw) {
                if self.lo.exists(mapped) {
                    return Ok(mapped);
                }
            }
            return Err(ResolveErr::UnknownForm);
        }

        // Bare EditorID lookup (case-insensitive).
        let key = spec.to_ascii_lowercase();
        self.edid_map().get(&key).copied().ok_or(ResolveErr::UnknownForm)
    }

    /// The cell a section's condition names; anything else it might name (a worldspace, a
    /// region) is not supported.
    fn resolve_cell(&mut self, raw_spec: &str) -> Result<u32, SkipReason> {
        let fid = self.resolve(raw_spec)?;
        let def = self.lo.index.get(&fid).and_then(|d| d.last());
        match def.map(|d| self.lo.records[d.plugin as usize][d.ordinal as usize].header.sig) {
            Some(sig) if &sig == b"CELL" => Ok(fid),
            _ => Err(SkipReason::UnsupportedSection),
        }
    }

    /// Whether `fid` resolves to a placed reference (`REFR`/`ACHR`/`ACRE`) rather than a
    /// base form. Used to dispatch `[Transforms]` rules to `by_ref` vs `by_form`.
    fn is_placed_ref(&self, fid: u32) -> bool {
        let def = self.lo.index.get(&fid).and_then(|d| d.last());
        matches!(
            def.map(|d| self.lo.records[d.plugin as usize][d.ordinal as usize].header.sig),
            Some(sig) if matches!(&sig, b"REFR" | b"ACHR" | b"ACRE")
        )
    }
}

/// Build a case-insensitive winning `EDID -> global FormID` map directly from raw record
/// subrecords (no schema decode needed; called lazily only when at least one BOS INI uses
/// a bare EditorID).
fn build_edid_map(lo: &LoadOrder<'_>) -> HashMap<String, u32> {
    let mut map = HashMap::new();
    for (&fid, defs) in &lo.index {
        let Some(&d) = defs.last() else { continue };
        let rec = lo.records[d.plugin as usize][d.ordinal as usize];
        let Ok(subs) = rec.subrecords() else { continue };
        for s in subs {
            if &s.sig == b"EDID" {
                let end = s.data.iter().position(|&b| b == 0).unwrap_or(s.data.len());
                if end > 0 {
                    if let Ok(edid) = std::str::from_utf8(&s.data[..end]) {
                        let trimmed = edid.trim();
                        if !trimmed.is_empty() {
                            map.insert(trimmed.to_ascii_lowercase(), fid);
                        }
                    }
                }
                break;
            }
        }
    }
    map
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Map a 64-bit hash uniformly into `[0.0, 100.0)`.
fn hash_to_percent(h: u64) -> f32 {
    // 24 bits of mantissa precision in [0, 1), scaled to [0, 100).
    let unit = ((h >> 40) as f32) / ((1u32 << 24) as f32);
    unit * 100.0
}

fn parse_chance_traits(raw: &str) -> Result<Chance, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("NONE") {
        return Ok(Chance::Always);
    }
    let mut chance = Chance::Always;
    for token in trimmed.split([',', ' ', '\t']).map(str::trim).filter(|t| !t.is_empty()) {
        if token.eq_ignore_ascii_case("NONE") {
            continue;
        }
        let open = token.find('(').ok_or(())?;
        let close = token.rfind(')').ok_or(())?;
        if close != token.len() - 1 || close <= open + 1 {
            return Err(());
        }
        let name = token[..open].trim();
        let arg = token[open + 1..close].trim();
        let pct: f32 = arg.parse().map_err(|_| ())?;
        if !pct.is_finite() {
            return Err(());
        }
        let clamped = pct.clamp(0.0, 100.0);
        if name.eq_ignore_ascii_case("chanceS") {
            chance = Chance::Seeded(clamped);
        } else if name.eq_ignore_ascii_case("chanceR") {
            chance = Chance::Random(clamped);
        } else {
            return Err(());
        }
    }
    Ok(chance)
}

/// Split `raw` at the commas outside parentheses.
fn split_calls(raw: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0i32;
    raw.split(move |c| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        c == ',' && depth == 0
    })
    .map(str::trim)
    .filter(|t| !t.is_empty())
}

/// The third column: `NONE`, or `name(numbers)` calls separated by commas. Returns the
/// transform and whether some call in it is not known (it is left out).
fn parse_transform(raw: &str) -> Result<(Transform, bool), SkipReason> {
    let mut t = Transform::default();
    let mut unknown = false;
    for call in split_calls(raw).filter(|c| !c.eq_ignore_ascii_case("NONE")) {
        let Some((name, rest)) = call.split_once('(') else { return Err(SkipReason::UnsupportedFilter) };
        let args = rest.strip_suffix(')').ok_or(SkipReason::Malformed)?;
        let name = name.trim();
        let numbers = || -> Result<Vec<f32>, SkipReason> {
            args.split(',')
                .map(|a| a.trim().parse::<f32>().ok().filter(|v| v.is_finite()).ok_or(SkipReason::Malformed))
                .collect()
        };
        let triple = || <[f32; 3]>::try_from(numbers()?).map_err(|_| SkipReason::Malformed);
        if name.eq_ignore_ascii_case("posA") {
            t.position = Some(triple()?);
        } else if name.eq_ignore_ascii_case("rot") {
            t.rotation = Some(triple()?.map(f32::to_radians));
        } else if name.eq_ignore_ascii_case("scale") {
            match numbers()?[..] {
                [s] if s > 0.0 => t.scale = Some(s),
                _ => return Err(SkipReason::Malformed),
            }
        } else {
            unknown = true;
        }
    }
    Ok((t, unknown))
}

/// The last rule that fires. `in_cell` says whether the reference is in a cell; only rules
/// of a conditional section ask. When `can_disable` is `false`, `|disable` rules are
/// skipped before evaluation so they never shadow an earlier valid swap.
fn evaluate_rules(
    rules: &[SwapRule],
    ref_id: u32,
    orig_base: u32,
    can_disable: bool,
    random_seed: u64,
    in_cell: &impl Fn(u32) -> bool,
) -> Option<Swap> {
    let mut chosen = None;
    for rule in rules {
        if rule.disable && !can_disable {
            continue;
        }
        if rule.cell.is_some_and(|c| !in_cell(c)) {
            continue;
        }
        let key = ((ref_id as u64) << 32) | (rule.rule_index as u64);
        let fires = match rule.chance {
            Chance::Always => true,
            Chance::Seeded(pct) => {
                if pct <= 0.0 {
                    false
                } else if pct >= 100.0 {
                    true
                } else {
                    hash_to_percent(splitmix64(key ^ SEEDED_SALT)) < pct
                }
            }
            Chance::Random(pct) => {
                if pct <= 0.0 {
                    false
                } else if pct >= 100.0 {
                    true
                } else {
                    hash_to_percent(splitmix64(key ^ random_seed ^ RANDOM_SALT)) < pct
                }
            }
        };
        if !fires {
            continue;
        }
        if rule.disable {
            chosen = Some(Swap { base: orig_base, transform: Transform::default(), disable: true });
            continue;
        }
        if rule.targets.is_empty() {
            continue;
        }
        let target = if rule.targets.len() == 1 {
            rule.targets[0]
        } else {
            let salt = match rule.chance {
                Chance::Random(_) => random_seed ^ VARIANT_SALT,
                Chance::Always | Chance::Seeded(_) => VARIANT_SALT,
            };
            let idx = (splitmix64(key ^ salt) as usize) % rule.targets.len();
            rule.targets[idx]
        };
        chosen = Some(Swap { base: target, transform: rule.transform, disable: false });
    }
    chosen
}

impl BosTable {
    /// True when no valid swap rules are loaded (fast no-op path).
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.by_ref.is_empty() && self.by_form.is_empty()
    }

    /// Concise load counts (files, rules, skipped entries).
    pub fn report(&self) -> &BosLoadReport {
        &self.report
    }

    /// Override the session seed used for `chanceR(...)` rolls.
    pub fn with_random_seed(mut self, seed: u64) -> Self {
        self.random_seed = seed;
        self
    }

    /// Current session seed used for `chanceR(...)` rolls.
    pub fn random_seed(&self) -> u64 {
        self.random_seed
    }

    /// Like [`Self::swap`], except `|disable` rules are skipped before evaluation when
    /// `can_disable` is `false` so an ineligible `|disable` never shadows an earlier valid
    /// swap (including falling through from `[References]` to `[Forms]`).
    #[inline]
    pub fn swap_for(&self, ref_id: u32, orig_base: u32, can_disable: bool, in_cell: impl Fn(u32) -> bool) -> Option<Swap> {
        if self.is_empty() {
            return None;
        }
        let fired = |rules: Option<&Vec<SwapRule>>| evaluate_rules(rules?, ref_id, orig_base, can_disable, self.random_seed, &in_cell);
        fired(self.by_ref.get(&ref_id)).or_else(|| fired(self.by_form.get(&orig_base)))
    }

    /// The swap of placed reference `ref_id` whose authored base is `orig_base`, if a rule
    /// makes one; `in_cell` says whether the reference is in a given cell.
    ///
    /// Precedence:
    /// 1. When empty, returns `None` immediately with zero lookups `[design]`.
    /// 2. `[References]` rules matching `ref_id` win over `[Forms]` rules `[hypothesis]`.
    /// 3. `[Forms]` rules matching `orig_base` run in deterministic file/line order `[hypothesis]`.
    #[inline]
    pub fn swap(&self, ref_id: u32, orig_base: u32, in_cell: impl Fn(u32) -> bool) -> Option<Swap> {
        self.swap_for(ref_id, orig_base, true, in_cell)
    }

    /// The base FormID [`Self::swap`] gives a reference that is in no cell a rule names.
    pub fn resolve(&self, ref_id: u32, orig_base: u32) -> u32 {
        self.swap(ref_id, orig_base, |_| false).map_or(orig_base, |s| s.base)
    }

    /// Parse and compile `(source_name, ini_text)` pairs against `lo` in deterministic
    /// case-insensitive name order using [`BosDialect::Legacy`] (FNV/TTW default).
    pub fn load_from_sources<'a>(
        lo: &LoadOrder<'_>,
        sources: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> BosTable {
        Self::load_from_sources_with_dialect(lo, sources, BosDialect::Legacy)
    }

    /// Parse and compile `(source_name, ini_text)` pairs against `lo` in deterministic
    /// case-insensitive name order using the specified [`BosDialect`].
    pub fn load_from_sources_with_dialect<'a>(
        lo: &LoadOrder<'_>,
        sources: impl IntoIterator<Item = (&'a str, &'a str)>,
        dialect: BosDialect,
    ) -> BosTable {
        let mut items: Vec<(&'a str, &'a str)> = sources.into_iter().collect();
        if items.is_empty() {
            return BosTable::default();
        }
        items.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()).then_with(|| a.0.cmp(b.0)));

        let mut table = BosTable::default();
        let mut resolver = FormResolver::new(lo);

        for (name, text) in items {
            table.report.files_loaded += 1;
            let file = name.rsplit(['\\', '/']).next().unwrap_or(name);
            let text = text.strip_prefix('\u{feff}').unwrap_or(text);
            let mut section = Section::Forms; // Headerless files default to [Forms].
            // The section's cell condition, or why its lines can't be used.
            let mut condition: Result<Option<u32>, SkipReason> = Ok(None);

            for (n, raw_line) in text.lines().enumerate() {
                let line = raw_line.split(';').next().unwrap_or("").trim();
                if line.is_empty() {
                    continue;
                }
                if line.starts_with('[') && line.ends_with(']') {
                    let (header, cell) = match line[1..line.len() - 1].split_once('|') {
                        Some((h, c)) => (h.trim(), Some(c)),
                        None => (line[1..line.len() - 1].trim(), None),
                    };
                    condition = cell.map(|c| resolver.resolve_cell(c)).transpose();
                    section = if header.eq_ignore_ascii_case("Forms") {
                        Section::Forms
                    } else if header.eq_ignore_ascii_case("References") {
                        Section::References
                    } else if dialect == BosDialect::Tes4 && header.eq_ignore_ascii_case("Transforms") {
                        Section::Transforms
                    } else {
                        Section::Unsupported
                    };
                    continue;
                }
                let at = (n + 1, line);
                if section == Section::Unsupported {
                    table.report.note(file, SkipReason::UnsupportedSection, at);
                    continue;
                }
                let cell = match condition {
                    Ok(c) => c,
                    Err(why) => {
                        table.report.note(file, why, at);
                        continue;
                    }
                };

                let cols: Vec<&str> = line.split('|').map(str::trim).collect();
                if cols.len() < 2 || cols.len() > 4 || cols[0].is_empty() || cols[1].is_empty() {
                    table.report.note(file, SkipReason::Malformed, at);
                    continue;
                }
                let is_disable = dialect == BosDialect::Tes4 && cols[1].eq_ignore_ascii_case("disable");
                if section == Section::Transforms && !is_disable {
                    table.report.note(file, SkipReason::UnsupportedSection, at);
                    continue;
                }

                let (transform, unknown_transform, chance) = if is_disable {
                    match cols.len() {
                        2 => (Transform::default(), false, Chance::Always),
                        3 => match parse_chance_traits(cols[2]) {
                            Ok(c) => (Transform::default(), false, c),
                            Err(()) => {
                                table.report.note(file, SkipReason::Malformed, at);
                                continue;
                            }
                        },
                        4 => {
                            if !cols[2].is_empty() && !cols[2].eq_ignore_ascii_case("NONE") {
                                table.report.note(file, SkipReason::Malformed, at);
                                continue;
                            }
                            match parse_chance_traits(cols[3]) {
                                Ok(c) => (Transform::default(), false, c),
                                Err(()) => {
                                    table.report.note(file, SkipReason::Malformed, at);
                                    continue;
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                } else {
                    let (t, u) = match parse_transform(cols.get(2).unwrap_or(&"")) {
                        Ok(v) => v,
                        Err(why) => {
                            table.report.note(file, why, at);
                            continue;
                        }
                    };
                    let c = match cols.get(3) {
                        Some(&traits) => match parse_chance_traits(traits) {
                            Ok(c) => c,
                            Err(()) => {
                                table.report.note(file, SkipReason::Malformed, at);
                                continue;
                            }
                        },
                        None => Chance::Always,
                    };
                    (t, u, c)
                };

                let orig = match resolver.resolve(cols[0]) {
                    Ok(fid) => fid,
                    Err(e) => {
                        table.report.note(file, e.into(), at);
                        continue;
                    }
                };

                let targets = if is_disable {
                    Vec::new()
                } else {
                    let mut targets = Vec::new();
                    let mut had_missing_plugin = false;
                    let mut had_unknown = false;
                    for spec in cols[1].split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        match resolver.resolve(spec) {
                            Ok(fid) => targets.push(fid),
                            Err(ResolveErr::MissingPlugin) => had_missing_plugin = true,
                            Err(ResolveErr::UnknownForm) => had_unknown = true,
                            Err(ResolveErr::Malformed) => {}
                        }
                    }
                    if targets.is_empty() {
                        let why = if had_missing_plugin {
                            SkipReason::MissingPlugin
                        } else if had_unknown {
                            SkipReason::UnknownForm
                        } else {
                            SkipReason::Malformed
                        };
                        table.report.note(file, why, at);
                        continue;
                    }
                    targets
                };
                if unknown_transform {
                    table.report.note(file, SkipReason::UnknownTransform, at);
                }

                let is_ref_rule = match section {
                    Section::Forms => false,
                    Section::References => true,
                    Section::Transforms => resolver.is_placed_ref(orig),
                    Section::Unsupported => unreachable!(),
                };
                let bucket = if is_ref_rule {
                    table.report.reference_rules += 1;
                    table.by_ref.entry(orig).or_default()
                } else {
                    table.report.form_rules += 1;
                    table.by_form.entry(orig).or_default()
                };
                let rule_index = bucket.len() as u32;
                bucket.push(SwapRule { targets, disable: is_disable, chance, transform, cell, rule_index });
            }
        }

        table
    }

    /// Discover and load all `*.ini` files directly inside `bos_dir` (ignoring non-`.ini`
    /// files and missing directories) using [`BosDialect::Legacy`].
    pub fn load_from_dir(lo: &LoadOrder<'_>, bos_dir: &Path) -> BosTable {
        Self::load_from_dir_with_dialect(lo, bos_dir, BosDialect::Legacy)
    }

    /// Discover and load all `*.ini` files directly inside `bos_dir` (ignoring non-`.ini`
    /// files and missing directories) using the specified [`BosDialect`].
    pub fn load_from_dir_with_dialect(lo: &LoadOrder<'_>, bos_dir: &Path, dialect: BosDialect) -> BosTable {
        let Ok(rd) = std::fs::read_dir(bos_dir) else {
            return BosTable::default();
        };
        let mut files: Vec<(String, String)> = Vec::new();
        for entry in rd.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ini")) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let name = entry.file_name().to_string_lossy().into_owned();
            files.push((name, text));
        }
        if files.is_empty() {
            return BosTable::default();
        }
        BosTable::load_from_sources_with_dialect(lo, files.iter().map(|(n, t)| (n.as_str(), t.as_str())), dialect)
    }

    /// Discover and load `BaseObjectSwapper/*.ini` across layered data roots (lowest
    /// precedence first; a later root with the same INI filename overrides an earlier one).
    pub fn load_from_roots(lo: &LoadOrder<'_>, data_roots: &[&Path]) -> BosTable {
        let mut by_name: BTreeMap<String, PathBuf> = BTreeMap::new();
        for root in data_roots {
            let Some(bos_dir) = find_child_ci(root, "BaseObjectSwapper") else { continue };
            let Ok(rd) = std::fs::read_dir(&bos_dir) else { continue };
            for entry in rd.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ini")) {
                    continue;
                }
                let key = entry.file_name().to_string_lossy().to_ascii_lowercase();
                by_name.insert(key, path);
            }
        }
        if by_name.is_empty() {
            return BosTable::default();
        }
        let mut files: Vec<(String, String)> = Vec::with_capacity(by_name.len());
        for (name, path) in by_name {
            if let Ok(bytes) = std::fs::read(&path) {
                files.push((name, String::from_utf8_lossy(&bytes).into_owned()));
            }
        }
        BosTable::load_from_sources(lo, files.iter().map(|(n, t)| (n.as_str(), t.as_str())))
    }
}

fn find_child_ci(parent: &Path, name: &str) -> Option<PathBuf> {
    let direct = parent.join(name);
    if direct.is_dir() {
        return Some(direct);
    }
    let rd = std::fs::read_dir(parent).ok()?;
    for entry in rd.flatten() {
        if entry.file_name().to_string_lossy().eq_ignore_ascii_case(name) {
            let p = entry.path();
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_esm::{Plugin, Schema};

    fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + data.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn z(s: &str) -> Vec<u8> {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        v
    }

    fn rec(sig: &[u8; 4], fid: u32, subs: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = subs.iter().flat_map(|s| s.iter().copied()).collect();
        let mut out = Vec::with_capacity(24 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn grup(label: [u8; 4], gtype: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(24 + body.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((24 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&gtype.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    fn tes4(masters: &[&str]) -> Vec<u8> {
        let mut subs = vec![sub(b"HEDR", &[0, 0, 0x80, 0x3F, 0, 0, 0, 0, 0, 0, 0, 0])];
        for m in masters {
            subs.push(sub(b"MAST", &z(m)));
            subs.push(sub(b"DATA", &[0; 8]));
        }
        rec(b"TES4", 0, &subs)
    }

    fn stat(fid: u32, edid: &str, model: &str) -> Vec<u8> {
        rec(b"STAT", fid, &[sub(b"EDID", &z(edid)), sub(b"MODL", &z(model))])
    }

    fn refr(fid: u32, base: u32, edid: Option<&str>) -> Vec<u8> {
        let mut subs = Vec::new();
        if let Some(e) = edid {
            subs.push(sub(b"EDID", &z(e)));
        }
        subs.push(sub(b"NAME", &base.to_le_bytes()));
        subs.push(sub(b"DATA", &[0u8; 24]));
        rec(b"REFR", fid, &subs)
    }

    fn build_two_plugin_fixture() -> Vec<Plugin> {
        // Master plugin (index 0): BaseMain.esm
        let cell_id: u32 = 0x0000_0200;
        let stats0 = [
            stat(0x0000_1001, "OrigBarrel", "clutter\\orig_barrel.nif"),
            stat(0x0000_1002, "OrigCrate", "clutter\\orig_crate.nif"),
            stat(0x0000_1003, "OrigCar", "vehicles\\orig_car.nif"),
        ]
        .concat();
        let cell = rec(b"CELL", cell_id, &[sub(b"EDID", &z("TestRoom")), sub(b"DATA", &[1])]);
        let refrs = [
            refr(0x0000_2001, 0x0000_1001, Some("RefBarrelA")),
            refr(0x0000_2002, 0x0000_1001, None),
            refr(0x0000_2003, 0x0000_1002, None),
            refr(0x0000_2004, 0x0000_1003, None),
        ]
        .concat();
        let cell_children = grup(cell_id.to_le_bytes(), 6, &grup(cell_id.to_le_bytes(), 9, &refrs));
        let cells = grup(*b"CELL", 0, &grup(0i32.to_le_bytes(), 2, &grup(0i32.to_le_bytes(), 3, &[cell, cell_children].concat())));
        let p0_bytes = [tes4(&[]), grup(*b"STAT", 0, &stats0), cells].concat();

        // Mod plugin (index 1): ModSwap.esp (master: BaseMain.esm)
        let stats1 = [
            stat(0x0100_0801, "SwapBarrel", "clutter\\swap_barrel.nif"),
            stat(0x0100_0802, "SwapCrate", "clutter\\swap_crate.nif"),
            stat(0x0100_0803, "SwapCarRed", "vehicles\\car_red.nif"),
            stat(0x0100_0804, "SwapCarBlue", "vehicles\\car_blue.nif"),
            stat(0x0100_0805, "SwapSpecialRef", "clutter\\special.nif"),
        ]
        .concat();
        let p1_bytes = [tes4(&["BaseMain.esm"]), grup(*b"STAT", 0, &stats1)].concat();

        vec![
            Plugin::parse(&p0_bytes, "BaseMain.esm".into()).unwrap(),
            Plugin::parse(&p1_bytes, "ModSwap.esp".into()).unwrap(),
        ]
    }

    #[test]
    fn empty_table_is_fast_noop() {
        let plugins = build_two_plugin_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();
        let table = BosTable::load_from_sources(&lo, std::iter::empty());
        assert!(table.is_empty());
        assert_eq!(table.report(), &BosLoadReport::default());
        assert_eq!(table.resolve(0x0000_2001, 0x0000_1001), 0x0000_1001);
    }

    #[test]
    fn forms_references_headerless_hex_edid_and_precedence() {
        let plugins = build_two_plugin_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();
        let headerless = "\u{feff}; headerless defaults to [Forms]\nOrigCrate|SwapCrate|NONE|chanceS(100.0)\n";
        let main_ini = "\
[Forms]
; 6-digit hex and 8-digit hex with author load-order prefix, case-insensitive plugin names
0x001001~basemain.esm|0x01000801~MODSWAP.ESP|NONE|NONE
; Missing plugin typo and unknown EditorID are skipped safely
0x001001~BaseMainn.esm|SwapBarrel
MissingForm|SwapBarrel
OrigBarrel|MissingTarget
; Non-NONE filters and unsupported sections are skipped safely
OrigBarrel|SwapCrate|SomeCellFilter|NONE

[References]
; Reference override wins over [Forms] for Ref 0x00002001
0x00002001~BaseMain.esm|SwapSpecialRef

[Transforms]
0x00002001~BaseMain.esm|pos(1,2,3)
";
        let table = BosTable::load_from_sources(&lo, [("01_headerless.ini", headerless), ("02_main.ini", main_ini)]);
        assert!(!table.is_empty());
        let r = table.report();
        assert_eq!(r.files_loaded, 2);
        assert_eq!(r.form_rules, 2);
        assert_eq!(r.reference_rules, 1);
        assert_eq!(r.skipped_missing_plugin, 1);
        assert_eq!(r.skipped_unknown_form, 2);
        assert_eq!(r.skipped_unsupported_filter, 1);
        assert_eq!(r.skipped_unsupported_section, 1);
        assert_eq!(r.skipped_malformed, 0);

        // [References] wins over [Forms] for 0x2001.
        assert_eq!(table.resolve(0x0000_2001, 0x0000_1001), 0x0100_0805);
        // [Forms] swaps 0x2002 (same OrigBarrel base, no [References] override).
        assert_eq!(table.resolve(0x0000_2002, 0x0000_1001), 0x0100_0801);
        // Headerless file swapped OrigCrate -> SwapCrate.
        assert_eq!(table.resolve(0x0000_2003, 0x0000_1002), 0x0100_0802);
        // Untouched base form passes through unchanged.
        assert_eq!(table.resolve(0x0000_2004, 0x0000_1003), 0x0000_1003);
    }

    #[test]
    fn a_conditional_section_applies_in_its_cell_only() {
        let plugins = build_two_plugin_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();
        let ini = "\
[Forms]
OrigBarrel|SwapBarrel
[Forms|testroom]
OrigBarrel|SwapCrate
[References|0x000200~BaseMain.esm]
0x002003~BaseMain.esm|SwapSpecialRef
[Forms|NoSuchCell]
OrigCar|SwapCarRed
[Forms|OrigCar]
OrigCar|SwapCarRed
OrigCar|SwapCarBlue
[Forms]
OrigCar|SwapCarRed|NONE|chanceS(0)
";
        let table = BosTable::load_from_sources(&lo, [("baseobjectswapper\\cells.ini", ini)]);
        let r = table.report();
        assert_eq!((r.form_rules, r.reference_rules), (3, 1));
        // A condition that names nothing, and one that names something other than a cell.
        assert_eq!((r.skipped_unknown_form, r.skipped_unsupported_section), (1, 2));
        let base = |r, b, cell: u32| table.swap(r, b, |c| c == cell).map(|s| s.base);
        assert_eq!(base(0x2001, 0x1001, 0x200), Some(0x0100_0802));
        assert_eq!(base(0x2001, 0x1001, 0x201), Some(0x0100_0801), "elsewhere the unconditional rule holds");
        assert_eq!(base(0x2003, 0x1002, 0x200), Some(0x0100_0805));
        assert_eq!(base(0x2003, 0x1002, 0x201), None);
        assert_eq!(base(0x2004, 0x1003, 0x200), None);
    }

    /// A persistent reference is stored in its worldspace's persistent cell: a condition
    /// names the exterior cell around it.
    #[test]
    fn a_persistent_reference_is_in_the_exterior_cell_around_it() {
        let plugins = build_two_plugin_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();
        let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
        let mut ix = crate::WorldIndex::build(&lo, &schema);
        ix.apply_bos(BosTable::load_from_sources(&lo, [("p.ini", "[Forms|TestRoom]\nOrigBarrel|SwapBarrel\n")]));
        const PERSISTENT: u32 = 0x300;
        const WORLD: u32 = 0x400;
        ix.refs.get_mut(&0x2001).unwrap().cell = PERSISTENT;
        ix.cells.insert(PERSISTENT, crate::Cell { form_id: PERSISTENT, world: Some(WORLD), ..Default::default() });
        let world = crate::Worldspace { persistent_cell: Some(PERSISTENT), grid: [((-1, 0), 0x200)].into(), ..Default::default() };
        ix.worldspaces.insert(WORLD, world);
        assert_eq!(ix.swap(0x2001, 0x1001, [-10.0, 10.0, 0.0]).map(|s| s.base), Some(0x0100_0801));
        assert_eq!(ix.swap(0x2001, 0x1001, [10.0, 10.0, 0.0]), None);
    }

    #[test]
    fn a_line_with_transforms_swaps_and_places() {
        let plugins = build_two_plugin_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();
        let swap = |third: &str| {
            let ini = format!("OrigBarrel|SwapBarrel|{third}|chanceR(100)");
            let table = BosTable::load_from_sources(&lo, [("t.ini", ini.as_str())]);
            (table.swap(0x2001, 0x1001, |_| false), table.report().clone())
        };
        let (s, r) = swap("posA(-100.0, 250.5,30),scale(0.75),rot(0,90,180)");
        let s = s.unwrap();
        assert_eq!(s.base, 0x0100_0801);
        assert_eq!(s.transform.position, Some([-100.0, 250.5, 30.0]));
        assert_eq!(s.transform.rotation, Some([0.0, 90f32.to_radians(), 180f32.to_radians()]));
        assert_eq!(s.transform.scale, Some(0.75));
        assert!(r.notes.is_empty());

        // Not named: the reference keeps its own.
        assert_eq!(swap("scale(0.5)").0.unwrap().transform, Transform { scale: Some(0.5), ..Transform::default() });
        assert_eq!(swap("NONE").0.unwrap().transform, Transform::default());

        // An unknown transform is noted; the swap and the known ones hold.
        let (s, r) = swap("wobble(1,2),scale(2)");
        assert_eq!(s.unwrap().transform.scale, Some(2.0));
        assert_eq!((r.total_skipped(), r.notes.len(), r.notes[0].reason), (0, 1, SkipReason::UnknownTransform));

        for bad in ["scale(0)", "scale(big)", "scale(1", "rot(1,2)", "posA()", "scale(NaN)"] {
            let (s, r) = swap(bad);
            assert_eq!((s, r.skipped_malformed), (None, 1), "{bad}");
        }
    }

    #[test]
    fn notes_say_which_file_and_why() {
        let plugins = build_two_plugin_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();
        let a = "[Forms]\nNope1|SwapBarrel\nOrigCar|SwapCarRed|Somewhere\nNope2|SwapBarrel ; gone\n";
        let table = BosTable::load_from_sources(&lo, [("baseobjectswapper\\b.ini", "Nope3|SwapBarrel"), ("baseobjectswapper\\a.ini", a)]);
        let said: Vec<String> = table.report().notes.iter().map(ToString::to_string).collect();
        assert_eq!(
            said,
            [
                "a.ini: 2 line(s) skipped, form not in the load order (first: line 2, `Nope1|SwapBarrel`)",
                "a.ini: 1 line(s) skipped, third column not supported (first: line 3, `OrigCar|SwapCarRed|Somewhere`)",
                "b.ini: 1 line(s) skipped, form not in the load order (first: line 1, `Nope3|SwapBarrel`)",
            ]
        );
        assert_eq!(table.report().total_skipped(), 4);
    }

    #[test]
    fn chance_s_determinism_chance_r_bounds_and_multi_variant_selection() {
        let plugins = build_two_plugin_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();

        // chanceS(50) is deterministic per RefID across repeated queries and reloads.
        let ini_seeded = "[Forms]\nOrigCar|SwapCarRed|NONE|chanceS(50)\nOrigCar|SwapCarBlue|NONE|chanceS(50)\n";
        let t1 = BosTable::load_from_sources(&lo, [("cars.ini", ini_seeded)]);
        let t2 = BosTable::load_from_sources(&lo, [("cars.ini", ini_seeded)]);
        let (mut kept, mut red, mut blue) = (0usize, 0usize, 0usize);
        for rid in 0x0001_0000u32..0x0001_0400 {
            let a = t1.resolve(rid, 0x0000_1003);
            let b = t2.resolve(rid, 0x0000_1003);
            assert_eq!(a, b, "chanceS must be deterministic for ref 0x{rid:08X}");
            match a {
                0x0000_1003 => kept += 1,
                0x0100_0803 => red += 1,
                0x0100_0804 => blue += 1,
                other => panic!("unexpected target 0x{other:08X}"),
            }
        }
        assert!(kept > 100 && red > 100 && blue > 250, "expected spread across original/red/blue: kept={kept} red={red} blue={blue}");

        // chanceR(0) never fires, chanceR(100) always fires, chanceR(50) responds to random_seed.
        let ini_zero = "[Forms]\nOrigCar|SwapCarRed|NONE|chanceR(0)\n";
        let t_zero = BosTable::load_from_sources(&lo, [("z.ini", ini_zero)]);
        assert!((0x100..0x180).all(|r| t_zero.resolve(r, 0x0000_1003) == 0x0000_1003));

        let ini_full = "[Forms]\nOrigCar|SwapCarRed|NONE|chanceR(100)\n";
        let t_full = BosTable::load_from_sources(&lo, [("f.ini", ini_full)]);
        assert!((0x100..0x180).all(|r| t_full.resolve(r, 0x0000_1003) == 0x0100_0803));

        let ini_half = "[Forms]\nOrigCar|SwapCarRed|NONE|chanceR(50)\n";
        let s1 = BosTable::load_from_sources(&lo, [("h.ini", ini_half)]).with_random_seed(1);
        let s2 = BosTable::load_from_sources(&lo, [("h.ini", ini_half)]).with_random_seed(2);
        let differs = (0x200..0x280).any(|r| s1.resolve(r, 0x0000_1003) != s2.resolve(r, 0x0000_1003));
        assert!(differs, "distinct random seeds should vary chanceR(50) outcomes");

        // Comma-separated RHS target list picks deterministically across all valid targets.
        let ini_csv = "[Forms]\nOrigCar|SwapCarRed,SwapCarBlue\n";
        let t_csv = BosTable::load_from_sources(&lo, [("csv.ini", ini_csv)]);
        let (mut c_red, mut c_blue) = (0usize, 0usize);
        for r in 0x300..0x380 {
            let pick = t_csv.resolve(r, 0x0000_1003);
            assert_eq!(pick, t_csv.resolve(r, 0x0000_1003));
            match pick {
                0x0100_0803 => c_red += 1,
                0x0100_0804 => c_blue += 1,
                other => panic!("unexpected csv pick 0x{other:08X}"),
            }
        }
        assert!(c_red > 15 && c_blue > 15, "csv list should distribute across targets: red={c_red} blue={c_blue}");
    }

    #[test]
    fn dir_loader_ignores_non_ini_and_world_index_placement_applies_swaps() {
        let plugins = build_two_plugin_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();
        let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();

        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("nvf_bos_test_{stamp}"));
        let bos_dir = dir.join("BaseObjectSwapper");
        std::fs::create_dir_all(&bos_dir).unwrap();
        std::fs::write(bos_dir.join("__folder_managed_by_vortex"), b"").unwrap();
        std::fs::write(bos_dir.join("01_barrels.ini"), b"[Forms]\nOrigBarrel|SwapBarrel\n").unwrap();
        std::fs::write(bos_dir.join("02_ref.ini"), b"[References]\n0x002001~BaseMain.esm|SwapSpecialRef\n").unwrap();

        // Missing folder returns empty table.
        assert!(BosTable::load_from_dir(&lo, &dir.join("DoesNotExist")).is_empty());

        let bos = BosTable::load_from_roots(&lo, &[dir.as_path()]);
        assert_eq!(bos.report().files_loaded, 2);
        assert_eq!(bos.report().form_rules, 1);
        assert_eq!(bos.report().reference_rules, 1);

        let mut ix = crate::WorldIndex::build(&lo, &schema);
        // Without BOS: authored base form.
        assert_eq!(ix.placement(&lo, &schema, 0x0000_2001).unwrap().base, Some(0x0000_1001));
        assert_eq!(ix.placement(&lo, &schema, 0x0000_2002).unwrap().base, Some(0x0000_1001));

        // With BOS applied on WorldIndex: [References] beats [Forms], [Forms] swaps remaining refs.
        ix.apply_bos(bos);
        assert_eq!(ix.placement(&lo, &schema, 0x0000_2001).unwrap().base, Some(0x0100_0805));
        assert_eq!(ix.placement(&lo, &schema, 0x0000_2002).unwrap().base, Some(0x0100_0801));
        assert_eq!(ix.placement(&lo, &schema, 0x0000_2003).unwrap().base, Some(0x0000_1002));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_sessions_with_different_seeds_vary_chance_r_while_keeping_chance_s_identical() {
        let plugins = build_two_plugin_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();
        let ini = "[Forms]\nOrigBarrel|SwapBarrel|NONE|chanceS(50)\nOrigCar|SwapCarRed|NONE|chanceR(50)\n";

        let session_a = BosTable::load_from_sources(&lo, [("session.ini", ini)]).with_random_seed(0x1111_2222_3333_4444);
        let session_b = BosTable::load_from_sources(&lo, [("session.ini", ini)]).with_random_seed(0x9999_AAAA_BBBB_CCCC);
        assert_eq!(session_a.random_seed(), 0x1111_2222_3333_4444);
        assert_eq!(session_b.random_seed(), 0x9999_AAAA_BBBB_CCCC);

        // chanceS(50) stays identical for every reference across both sessions.
        for rid in 0x0002_0000u32..0x0002_0100 {
            assert_eq!(
                session_a.resolve(rid, 0x0000_1001),
                session_b.resolve(rid, 0x0000_1001),
                "chanceS must stay identical across sessions for ref 0x{rid:08X}"
            );
        }

        // chanceR(50) varies across sessions with different seeds.
        let r_diffs = (0x0002_0000u32..0x0002_0100)
            .filter(|&rid| session_a.resolve(rid, 0x0000_1003) != session_b.resolve(rid, 0x0000_1003))
            .count();
        assert!(r_diffs > 20, "expected distinct chanceR outcomes across sessions, got {r_diffs} diffs");
    }

    fn rec_with_flags(sig: &[u8; 4], flags: u32, fid: u32, subs: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = subs.iter().flat_map(|s| s.iter().copied()).collect();
        let mut out = Vec::with_capacity(24 + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn xesp(parent_fid: u32, flags: u8) -> Vec<u8> {
        let mut data = Vec::with_capacity(8);
        data.extend_from_slice(&parent_fid.to_le_bytes());
        data.push(flags);
        data.extend_from_slice(&[0, 0, 0]);
        sub(b"XESP", &data)
    }

    fn build_disable_fixture() -> Vec<Plugin> {
        const LIGHT_BASE: u32 = 0x0001_0042;
        const LIGHT_SWAP: u32 = 0x0001_0043;
        const BARREL_ORIG: u32 = 0x0000_1001;
        const BARREL_SWAP: u32 = 0x0000_1002;
        const CAVE_CELL: u32 = 0x0000_0200;
        const OTHER_CELL: u32 = 0x0000_0201;

        let lights = [
            rec(b"LIGH", LIGHT_BASE, &[sub(b"EDID", &z("CaveAmbLight"))]),
            rec(b"LIGH", LIGHT_SWAP, &[sub(b"EDID", &z("SwapLight"))]),
        ]
        .concat();
        let stats = [
            stat(BARREL_ORIG, "OrigBarrel", "clutter\\orig_barrel.nif"),
            stat(BARREL_SWAP, "SwapBarrel", "clutter\\swap_barrel.nif"),
        ]
        .concat();

        let cave_cell = rec(b"CELL", CAVE_CELL, &[sub(b"EDID", &z("CaveCell")), sub(b"DATA", &[1])]);
        let ref_normal = refr(0x0000_3001, LIGHT_BASE, None);
        let ref_persistent = rec_with_flags(
            b"REFR",
            crate::placed::ref_flags::PERSISTENT,
            0x0000_3002,
            &[sub(b"NAME", &LIGHT_BASE.to_le_bytes()), sub(b"DATA", &[0u8; 24])],
        );
        let ref_with_xesp = rec_with_flags(
            b"REFR",
            0,
            0x0000_3003,
            &[
                sub(b"NAME", &LIGHT_BASE.to_le_bytes()),
                sub(b"DATA", &[0u8; 24]),
                xesp(0x0000_3002, 0),
            ],
        );
        let ref_barrel = refr(0x0000_3004, BARREL_ORIG, None);
        let ref_persistent_group = refr(0x0000_3006, LIGHT_BASE, None);
        let cave_refs = [ref_normal, ref_persistent, ref_with_xesp, ref_barrel].concat();
        let cave_children = grup(
            CAVE_CELL.to_le_bytes(),
            6,
            &[grup(CAVE_CELL.to_le_bytes(), 8, &ref_persistent_group), grup(CAVE_CELL.to_le_bytes(), 9, &cave_refs)].concat(),
        );

        let other_cell = rec(b"CELL", OTHER_CELL, &[sub(b"EDID", &z("OtherCell")), sub(b"DATA", &[1])]);
        let ref_other = refr(0x0000_3005, LIGHT_BASE, None);
        let other_children = grup(OTHER_CELL.to_le_bytes(), 6, &grup(OTHER_CELL.to_le_bytes(), 9, &ref_other));

        let cells = grup(
            *b"CELL",
            0,
            &grup(
                0i32.to_le_bytes(),
                2,
                &grup(0i32.to_le_bytes(), 3, &[cave_cell, cave_children, other_cell, other_children].concat()),
            ),
        );
        let bytes = [tes4(&[]), grup(*b"LIGH", 0, &lights), grup(*b"STAT", 0, &stats), cells].concat();
        vec![Plugin::parse(&bytes, "CustomMaster.esm".into()).unwrap()]
    }

    #[test]
    fn disable_rules_work_across_headerless_forms_references_and_transforms() {
        let plugins = build_disable_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();
        let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();

        // 1. Headerless [Forms] with 0xHEX~Plugin.esm|disable.
        let bos_headerless = BosTable::load_from_sources_with_dialect(
            &lo,
            [("01_lights.ini", "0x00010042~CustomMaster.esm|disable\n")],
            BosDialect::Tes4,
        );
        assert_eq!(bos_headerless.report().form_rules, 1);
        assert_eq!(bos_headerless.report().skipped_unknown_form, 0);
        assert_eq!(bos_headerless.report().total_skipped(), 0);
        assert_eq!(bos_headerless.resolve(0x0000_3001, 0x0001_0042), 0x0001_0042);

        let mut ix = crate::WorldIndex::build(&lo, &schema);
        ix.apply_bos(bos_headerless);
        let p_normal = ix.placement(&lo, &schema, 0x0000_3001).unwrap();
        assert!(p_normal.initially_disabled(), "non-persistent ref without XESP must be disabled");
        assert_eq!(p_normal.base, Some(0x0001_0042));
        // Negative controls: PERSISTENT flag, persistent-children group, and XESP enable_parent refs must NOT be disabled.
        let p_persistent = ix.placement(&lo, &schema, 0x0000_3002).unwrap();
        assert!(!p_persistent.initially_disabled(), "PERSISTENT ref must not be disabled by |disable");
        let p_persistent_group = ix.placement(&lo, &schema, 0x0000_3006).unwrap();
        assert!(!p_persistent_group.initially_disabled(), "persistent-group ref must not be disabled by |disable");
        let p_xesp = ix.placement(&lo, &schema, 0x0000_3003).unwrap();
        assert_eq!(p_xesp.enable_parent, Some((0x0000_3002, false)));
        assert!(!p_xesp.initially_disabled(), "ref with XESP enable_parent must not be disabled by |disable");
        // Unconditional rule also disables matching non-persistent ref in OtherCell.
        assert!(ix.placement(&lo, &schema, 0x0000_3005).unwrap().initially_disabled());

        // 2. Explicit [Forms] with bare EditorID (case-insensitive |DISABLE) + normal swap.
        let bos_forms = BosTable::load_from_sources_with_dialect(
            &lo,
            [("02_forms.ini", "[Forms]\nCaveAmbLight|DISABLE\nOrigBarrel|SwapBarrel\n")],
            BosDialect::Tes4,
        );
        assert_eq!(bos_forms.report().form_rules, 2);
        assert_eq!(bos_forms.report().total_skipped(), 0);
        ix.apply_bos(bos_forms);
        assert!(ix.placement(&lo, &schema, 0x0000_3001).unwrap().initially_disabled());
        assert!(!ix.placement(&lo, &schema, 0x0000_3002).unwrap().initially_disabled());
        assert!(!ix.placement(&lo, &schema, 0x0000_3003).unwrap().initially_disabled());
        let p_barrel = ix.placement(&lo, &schema, 0x0000_3004).unwrap();
        assert_eq!(p_barrel.base, Some(0x0000_1002), "normal base-swap must remain unchanged");
        assert!(!p_barrel.initially_disabled());

        // 3. Explicit [References] with |disable targets only that placed reference.
        let bos_refs = BosTable::load_from_sources_with_dialect(
            &lo,
            [("03_refs.ini", "[References]\n0x00003004~CustomMaster.esm|disable\n")],
            BosDialect::Tes4,
        );
        assert_eq!(bos_refs.report().reference_rules, 1);
        assert_eq!(bos_refs.report().form_rules, 0);
        assert_eq!(bos_refs.report().total_skipped(), 0);
        ix.apply_bos(bos_refs);
        assert!(!ix.placement(&lo, &schema, 0x0000_3001).unwrap().initially_disabled());
        assert!(ix.placement(&lo, &schema, 0x0000_3004).unwrap().initially_disabled());

        // 4. [Transforms] dispatches base forms to by_form and placed refs to by_ref.
        let bos_transforms = BosTable::load_from_sources_with_dialect(
            &lo,
            [(
                "04_transforms.ini",
                "[Transforms]\n0x00010042~CustomMaster.esm|disable\n0x00003004~CustomMaster.esm|disable\n",
            )],
            BosDialect::Tes4,
        );
        assert_eq!(bos_transforms.report().form_rules, 1);
        assert_eq!(bos_transforms.report().reference_rules, 1);
        assert_eq!(bos_transforms.report().total_skipped(), 0);
        ix.apply_bos(bos_transforms);
        assert!(ix.placement(&lo, &schema, 0x0000_3001).unwrap().initially_disabled());
        assert!(!ix.placement(&lo, &schema, 0x0000_3002).unwrap().initially_disabled());
        assert!(!ix.placement(&lo, &schema, 0x0000_3003).unwrap().initially_disabled());
        assert!(ix.placement(&lo, &schema, 0x0000_3004).unwrap().initially_disabled());
    }

    #[test]
    fn disable_rules_respect_cell_scope_chance_and_missing_forms() {
        let plugins = build_disable_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();
        let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
        let mut ix = crate::WorldIndex::build(&lo, &schema);

        // Cell-scoped [Forms|OtherCell] and [Transforms|OtherCell] do not affect CaveCell.
        for ini in [
            "[Forms|OtherCell]\nCaveAmbLight|disable\n",
            "[Transforms|OtherCell]\n0x00010042~CustomMaster.esm|disable\n",
        ] {
            let bos = BosTable::load_from_sources_with_dialect(&lo, [("scoped.ini", ini)], BosDialect::Tes4);
            assert_eq!(bos.report().form_rules, 1);
            assert_eq!(bos.report().total_skipped(), 0);
            ix.apply_bos(bos);
            assert!(!ix.placement(&lo, &schema, 0x0000_3001).unwrap().initially_disabled(), "CaveCell ref must not be disabled");
            assert!(ix.placement(&lo, &schema, 0x0000_3005).unwrap().initially_disabled(), "OtherCell ref must be disabled");
        }

        // chanceS(0) does NOT disable; chanceS(100) DOES disable (both 3-col and 4-col forms).
        for ini in [
            "[Transforms]\nCaveAmbLight|disable|chanceS(0)\n",
            "[Transforms]\nCaveAmbLight|disable|NONE|chanceS(0)\n",
        ] {
            let bos = BosTable::load_from_sources_with_dialect(&lo, [("c0.ini", ini)], BosDialect::Tes4);
            assert_eq!(bos.report().form_rules, 1);
            assert_eq!(bos.report().total_skipped(), 0);
            ix.apply_bos(bos);
            assert!(!ix.placement(&lo, &schema, 0x0000_3001).unwrap().initially_disabled());
        }
        for ini in [
            "[Transforms]\nCaveAmbLight|disable|chanceS(100)\n",
            "[Transforms]\nCaveAmbLight|disable|NONE|chanceS(100)\n",
        ] {
            let bos = BosTable::load_from_sources_with_dialect(&lo, [("c100.ini", ini)], BosDialect::Tes4);
            assert_eq!(bos.report().form_rules, 1);
            assert_eq!(bos.report().total_skipped(), 0);
            ix.apply_bos(bos);
            assert!(ix.placement(&lo, &schema, 0x0000_3001).unwrap().initially_disabled());
        }

        // Missing plugin, unknown orig form, malformed chance, non-empty transforms on |disable,
        // and non-disable [Transforms] lines.
        let bos_err = BosTable::load_from_sources_with_dialect(
            &lo,
            [(
                "errors.ini",
                "\
[Transforms]
0x00010042~NoSuchPlugin.esm|disable
NoSuchLight|disable
CaveAmbLight|disable|chanceS(bad)
CaveAmbLight|disable|posA(1,2,3)
CaveAmbLight|disable|posA(1,2,3)|chanceS(100)
0x00003004~CustomMaster.esm|posA(1,2,3)
[Forms]
CaveAmbLight|disable|posA(1,2,3)
CaveAmbLight|disable|scale(2)|chanceS(100)
",
            )],
            BosDialect::Tes4,
        );
        let r = bos_err.report();
        assert_eq!(r.total_rules(), 0);
        assert_eq!(r.skipped_missing_plugin, 1);
        assert_eq!(r.skipped_unknown_form, 1);
        assert_eq!(r.skipped_malformed, 5);
        assert_eq!(r.skipped_unsupported_section, 1);
    }

    #[test]
    fn bos_dialect_for_load_order_and_legacy_fnv_ttw_isolation() {
        const ORIG: u32 = 0x0000_1001;
        const DISABLE_STAT: u32 = 0x0000_1002;
        const CELL_ID: u32 = 0x0000_0200;
        const REF_ID: u32 = 0x0000_3001;

        let stats = [
            stat(ORIG, "OrigBarrel", "clutter\\orig_barrel.nif"),
            stat(DISABLE_STAT, "Disable", "clutter\\disable_stat.nif"),
        ]
        .concat();
        let cell = rec(b"CELL", CELL_ID, &[sub(b"EDID", &z("TestRoom")), sub(b"DATA", &[1])]);
        let r = refr(REF_ID, ORIG, None);
        let children = grup(CELL_ID.to_le_bytes(), 6, &grup(CELL_ID.to_le_bytes(), 9, &r));
        let cells = grup(
            *b"CELL",
            0,
            &grup(0i32.to_le_bytes(), 2, &grup(0i32.to_le_bytes(), 3, &[cell, children].concat())),
        );
        let master_bytes = [tes4(&[]), grup(*b"STAT", 0, &stats), cells].concat();
        let empty_plugin_bytes = tes4(&[]);

        // Oblivion-only load order -> BosDialect::Tes4.
        let obl_plugins = vec![Plugin::parse(&master_bytes, "Data\\Oblivion.esm".into()).unwrap()];
        let obl_lo = LoadOrder::new(&obl_plugins).unwrap();
        assert_eq!(BosDialect::for_load_order(&obl_lo), BosDialect::Tes4);

        // FNV-only load order -> BosDialect::Legacy.
        let fnv_plugins = vec![Plugin::parse(&master_bytes, "FalloutNV.esm".into()).unwrap()];
        let fnv_lo = LoadOrder::new(&fnv_plugins).unwrap();
        assert_eq!(BosDialect::for_load_order(&fnv_lo), BosDialect::Legacy);

        // Hybrid TTW load order (FalloutNV.esm + Oblivion.esm) -> BosDialect::Legacy.
        let hybrid_plugins = vec![
            Plugin::parse(&master_bytes, "FalloutNV.esm".into()).unwrap(),
            Plugin::parse(&empty_plugin_bytes, "Oblivion.esm".into()).unwrap(),
        ];
        let hybrid_lo = LoadOrder::new(&hybrid_plugins).unwrap();
        assert_eq!(BosDialect::for_load_order(&hybrid_lo), BosDialect::Legacy);

        // Identical INI on both FNV and hybrid TTW load orders: Legacy dialect keeps
        // "disable" as a normal EditorID swap target and rejects [Transforms].
        let ini = "[Forms]\nOrigBarrel|disable\n[Transforms]\nOrigBarrel|disable\n";
        let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();

        for (label, lo) in [("fnv-default", &fnv_lo), ("hybrid-ttw", &hybrid_lo)] {
            let dialect = BosDialect::for_load_order(lo);
            assert_eq!(dialect, BosDialect::Legacy, "{label}");
            let bos = if label == "fnv-default" {
                BosTable::load_from_sources(lo, [("legacy.ini", ini)])
            } else {
                BosTable::load_from_sources_with_dialect(lo, [("legacy.ini", ini)], dialect)
            };
            assert_eq!(bos.report().form_rules, 1, "{label}");
            assert_eq!(bos.report().skipped_unsupported_section, 1, "{label}");
            assert_eq!(bos.report().skipped_unknown_form, 0, "{label}");

            let mut ix = crate::WorldIndex::build(lo, &schema);
            ix.apply_bos(bos);
            let p = ix.placement(lo, &schema, REF_ID).unwrap();
            assert_eq!(p.base, Some(DISABLE_STAT), "{label}: Legacy must resolve EditorID 'Disable' as swap target");
            assert!(!p.initially_disabled(), "{label}: Legacy must not disable the reference");
        }
    }

    #[test]
    fn disable_does_not_shadow_earlier_swaps_on_protected_refs_and_respects_order() {
        let plugins = build_disable_fixture();
        let lo = LoadOrder::new(&plugins).unwrap();
        let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
        let mut ix = crate::WorldIndex::build(&lo, &schema);

        // 1. Swap followed by |disable: normal ref is disabled; all protected refs KEEP the swap!
        let bos_swap_then_disable = BosTable::load_from_sources_with_dialect(
            &lo,
            [("order1.ini", "[Forms]\nCaveAmbLight|SwapLight\nCaveAmbLight|disable\n")],
            BosDialect::Tes4,
        );
        assert_eq!(bos_swap_then_disable.report().form_rules, 2);
        ix.apply_bos(bos_swap_then_disable);

        let p_normal = ix.placement(&lo, &schema, 0x0000_3001).unwrap();
        assert!(p_normal.initially_disabled());
        assert_eq!(p_normal.base, Some(0x0001_0042));

        for protected in [0x0000_3002, 0x0000_3003, 0x0000_3006] {
            let p = ix.placement(&lo, &schema, protected).unwrap();
            assert!(!p.initially_disabled(), "protected ref 0x{protected:08X} must not be disabled");
            assert_eq!(p.base, Some(0x0001_0043), "protected ref 0x{protected:08X} must keep SwapLight");
        }

        // 2. [References] |disable on protected refs must fall through to [Forms] swap.
        let bos_ref_disable_fallthrough = BosTable::load_from_sources_with_dialect(
            &lo,
            [(
                "order2.ini",
                "\
[Forms]
CaveAmbLight|SwapLight
[References]
0x00003002~CustomMaster.esm|disable
0x00003003~CustomMaster.esm|disable
0x00003006~CustomMaster.esm|disable
",
            )],
            BosDialect::Tes4,
        );
        ix.apply_bos(bos_ref_disable_fallthrough);
        for protected in [0x0000_3002, 0x0000_3003, 0x0000_3006] {
            let p = ix.placement(&lo, &schema, protected).unwrap();
            assert!(!p.initially_disabled(), "protected ref 0x{protected:08X} must not be disabled");
            assert_eq!(p.base, Some(0x0001_0043), "protected ref 0x{protected:08X} must fall through to [Forms] SwapLight");
        }

        // 3. |disable followed by swap: normal ref swaps to SwapLight and is NOT disabled.
        let bos_disable_then_swap = BosTable::load_from_sources_with_dialect(
            &lo,
            [("order3.ini", "[Forms]\nCaveAmbLight|disable\nCaveAmbLight|SwapLight\n")],
            BosDialect::Tes4,
        );
        ix.apply_bos(bos_disable_then_swap);
        let p_normal = ix.placement(&lo, &schema, 0x0000_3001).unwrap();
        assert!(!p_normal.initially_disabled(), "later swap must supersede earlier |disable");
        assert_eq!(p_normal.base, Some(0x0001_0043));
    }
}
