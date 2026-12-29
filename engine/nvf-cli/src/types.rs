//! Pure CLI value enums, parser helpers, and default constants shared between `nvf-cli`
//! (`Args`) and `nvforever`.

use bevy::math::{IVec2, UVec2};
use bevy::window::{MonitorSelection, WindowMode};
use serde::{Deserialize, Serialize};

pub const MASTERS: [&str; 10] = [
    "FalloutNV.esm",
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

pub const DEFAULT_SHADOW_DISTANCE: f32 = 8_000.0;
pub const DEFAULT_SHADOW_THIN_RATIO: f32 = 0.0;
pub const FIRST_PERSON_FOV: f32 = 55.0;
pub const WALK_SPEED: f32 = fnv_ai::NPC_WALK;
pub const PILOT_MAX_SPEED: u32 = 24;

pub const QUALITY_PRESETS: [(&str, &str); 4] = [
    ("Low", "low.ini"),
    ("Medium", "medium.ini"),
    ("High", "high.ini"),
    ("Very High", "VeryHigh.ini"),
];
pub const QUALITY_STEAM_DECK: &str = "Steam Deck";

pub fn parse_pilot_speed(text: &str) -> Result<f64, String> {
    text.parse::<f64>()
        .ok()
        .filter(|speed| (1.0..=f64::from(PILOT_MAX_SPEED)).contains(speed))
        .ok_or_else(|| format!("pilot speed must be a number from 1 to {PILOT_MAX_SPEED}"))
}

pub fn parse_frame_generation(value: &str) -> Result<FrameGenKind, String> {
    FrameGenKind::parse(value).ok_or_else(|| format!("{value:?} is none of fsr, dlss, off"))
}

pub fn parse_smoothing(value: &str) -> Result<nvf_play::smooth_terrain::Smoothing, String> {
    nvf_play::smooth_terrain::Smoothing::parse(value)
        .ok_or_else(|| format!("{value:?} is none of off, 2x2, 4x4, 4x4-near"))
}

/// Where the residents' clock starts and how fast it runs.
#[derive(Clone, Copy)]
pub struct ResidentClock {
    pub hour: Option<f32>,
    pub days_passed: Option<f32>,
    pub rate: f64,
}

/// `--benchmark-settings`: where a run's look comes from beyond its preset.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BenchmarkSettingsSource {
    #[default]
    Flags,
    Stored,
}

/// `--benchmark-overlay`: whether the scene processes draw the performance overlay.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BenchmarkOverlay {
    #[default]
    On,
    Off,
}

/// `--benchmark-quality`: the install's quality preset a run applies over each look.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualityArg {
    Low,
    Medium,
    High,
    #[value(alias = "veryhigh")]
    VeryHigh,
    SteamDeck,
}

impl QualityArg {
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => QUALITY_PRESETS[0].0,
            Self::Medium => QUALITY_PRESETS[1].0,
            Self::High => QUALITY_PRESETS[2].0,
            Self::VeryHigh => QUALITY_PRESETS[3].0,
            Self::SteamDeck => QUALITY_STEAM_DECK,
        }
    }

    pub fn file(self) -> (&'static str, &'static str) {
        match self {
            Self::Low => QUALITY_PRESETS[0],
            Self::Medium => QUALITY_PRESETS[1],
            Self::High | Self::SteamDeck => QUALITY_PRESETS[2],
            Self::VeryHigh => QUALITY_PRESETS[3],
        }
    }

    pub fn arg(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::VeryHigh => "very-high",
            Self::SteamDeck => "steam-deck",
        }
    }
}

/// `--benchmark-process`: one engine process per scene (`fresh`), or one per preset for
/// its world routes (`shared`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BenchmarkProcess {
    #[default]
    Fresh,
    Shared,
}

/// `--benchmark-sweep`'s run.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SweepMode {
    #[default]
    Short,
    Long,
}

impl SweepMode {
    pub fn name(self) -> &'static str {
        match self {
            SweepMode::Short => "short",
            SweepMode::Long => "long",
        }
    }

    pub fn scenes(self) -> &'static [&'static str] {
        match self {
            SweepMode::Short => &["goodsprings-day"],
            SweepMode::Long => &["goodsprings-day", "strip-night", "saloon-interior", "hoover-vista"],
        }
    }

    pub fn passes(self) -> usize {
        match self {
            SweepMode::Short => 1,
            SweepMode::Long => 2,
        }
    }
}

/// `--benchmark-sweep-baseline`: the values the variants change from.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SweepBaseline {
    #[default]
    Defaults,
    Stored,
}

impl SweepBaseline {
    pub fn id(self) -> &'static str {
        match self {
            SweepBaseline::Defaults => "defaults",
            SweepBaseline::Stored => "stored",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            SweepBaseline::Defaults => "defaults (a fresh install's)",
            SweepBaseline::Stored => "stored (TES4Forever.ini, read only)",
        }
    }
}

/// CPU placement setting values (`--cpu-placement`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum CpuPlacementMode {
    Auto,
    Off,
}

impl CpuPlacementMode {
    pub fn parse(v: &str) -> Option<CpuPlacementMode> {
        match v.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(CpuPlacementMode::Auto),
            "off" => Some(CpuPlacementMode::Off),
            _ => None,
        }
    }
}

/// Which frame generation `--frame-generation` asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FrameGenKind {
    #[default]
    Off,
    Fsr,
    Dlss,
}

impl FrameGenKind {
    pub const ALL: [FrameGenKind; 3] = [FrameGenKind::Off, FrameGenKind::Fsr, FrameGenKind::Dlss];

    pub fn name(self) -> &'static str {
        match self {
            FrameGenKind::Off => "Off",
            FrameGenKind::Fsr => "FSR 3.1",
            FrameGenKind::Dlss => "DLSS",
        }
    }

    pub fn stored(self) -> &'static str {
        match self {
            FrameGenKind::Off => "off",
            FrameGenKind::Fsr => "fsr",
            FrameGenKind::Dlss => "dlss",
        }
    }

    pub fn parse(text: &str) -> Option<FrameGenKind> {
        let t = text.trim().to_ascii_lowercase();
        FrameGenKind::ALL
            .into_iter()
            .find(|k| k.stored() == t || k.name().to_ascii_lowercase() == t)
            .or(match t.as_str() {
                "true" | "on" | "1" | "yes" | "fsr 3" | "fsr3" => Some(FrameGenKind::Fsr),
                "false" | "0" | "no" => Some(FrameGenKind::Off),
                _ => None,
            })
    }
}

/// Which upscaler `--upscaler` selects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, clap::ValueEnum)]
pub enum Upscaler {
    #[default]
    Off,
    Fsr,
    Dlss,
    Sgsr2,
    Bilinear,
    #[value(name = "metalfx")]
    MetalFx,
}

impl Upscaler {
    pub const ALL: [Upscaler; 6] = [
        Upscaler::Off,
        Upscaler::Fsr,
        Upscaler::Dlss,
        Upscaler::Sgsr2,
        Upscaler::Bilinear,
        Upscaler::MetalFx,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Fsr => "FSR 3.1",
            Self::Dlss => "DLSS",
            Self::Sgsr2 => "SGSR 2",
            Self::Bilinear => "Bilinear",
            Self::MetalFx => "MetalFX",
        }
    }
}

/// The qualities the upscalers offer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, clap::ValueEnum)]
pub enum UpscaleQuality {
    NativeAa,
    #[default]
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
}

impl UpscaleQuality {
    pub const ALL: [UpscaleQuality; 5] = [
        UpscaleQuality::NativeAa,
        UpscaleQuality::Quality,
        UpscaleQuality::Balanced,
        UpscaleQuality::Performance,
        UpscaleQuality::UltraPerformance,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::NativeAa => "Native AA",
            Self::Quality => "Quality",
            Self::Balanced => "Balanced",
            Self::Performance => "Performance",
            Self::UltraPerformance => "Ultra Performance",
        }
    }

    pub fn ratio(self) -> f32 {
        match self {
            Self::NativeAa => 1.0,
            Self::Quality => 1.5,
            Self::Balanced => 1.7,
            Self::Performance => 2.0,
            Self::UltraPerformance => 3.0,
        }
    }

    pub fn render_size(self, output: UVec2) -> UVec2 {
        (output.as_vec2() / self.ratio()).as_uvec2().max(UVec2::ONE)
    }
}

/// DLSS neural model selection (`--dlss-model`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, clap::ValueEnum)]
pub enum DlssModel {
    #[default]
    Default,
    K,
    L,
    M,
    J,
}

impl DlssModel {
    pub const ALL: [DlssModel; 5] = [
        DlssModel::Default,
        DlssModel::K,
        DlssModel::L,
        DlssModel::M,
        DlssModel::J,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::K => "K",
            Self::L => "L",
            Self::M => "M",
            Self::J => "J",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        let name = name.trim();
        let by_name = |n: &str| Self::ALL.into_iter().find(|m| m.name().eq_ignore_ascii_case(n));
        match name.get(..7).filter(|p| p.eq_ignore_ascii_case("preset ")) {
            Some(_) => by_name(name[7..].trim()).filter(|m| *m != Self::Default),
            None => by_name(name),
        }
    }
}

/// The command line and saved settings expose the same upscaling modes (`--fsr`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum FsrMode {
    #[default]
    Off,
    NativeAa,
    Quality,
    Balanced,
    Performance,
    UltraPerformance,
}

impl FsrMode {
    pub fn quality(self) -> Option<UpscaleQuality> {
        match self {
            Self::Off => None,
            Self::NativeAa => Some(UpscaleQuality::NativeAa),
            Self::Quality => Some(UpscaleQuality::Quality),
            Self::Balanced => Some(UpscaleQuality::Balanced),
            Self::Performance => Some(UpscaleQuality::Performance),
            Self::UltraPerformance => Some(UpscaleQuality::UltraPerformance),
        }
    }
}

/// The look as a whole (`--graphics`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum GraphicsPreset {
    Vanilla,
    Enhanced,
}

/// How the old window was shown during a handoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShownAs {
    Windowed,
    Borderless,
    Exclusive,
}

impl ShownAs {
    pub fn word(self) -> &'static str {
        match self {
            ShownAs::Windowed => "windowed",
            ShownAs::Borderless => "borderless",
            ShownAs::Exclusive => "exclusive",
        }
    }

    pub fn from_word(w: &str) -> Option<ShownAs> {
        [ShownAs::Windowed, ShownAs::Borderless, ShownAs::Exclusive]
            .into_iter()
            .find(|s| s.word() == w)
    }

    pub fn describe(self) -> &'static str {
        match self {
            ShownAs::Windowed => "windowed",
            ShownAs::Borderless => "borderless full screen",
            ShownAs::Exclusive => "exclusive full screen",
        }
    }

    pub fn of(mode: WindowMode) -> ShownAs {
        match mode {
            WindowMode::Windowed => ShownAs::Windowed,
            WindowMode::BorderlessFullscreen(_) => ShownAs::Borderless,
            WindowMode::Fullscreen(..) => ShownAs::Exclusive,
        }
    }
}

/// The old window as the new run covers it (`--handoff-window`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OldWindow {
    pub mode: ShownAs,
    pub at: IVec2,
    pub size: UVec2,
}

impl OldWindow {
    pub fn text(&self) -> String {
        format!(
            "{},{},{},{}x{}",
            self.mode.word(),
            self.at.x,
            self.at.y,
            self.size.x,
            self.size.y
        )
    }

    pub fn parse(s: &str) -> Option<OldWindow> {
        let mut parts = s.splitn(4, ',');
        let mode = ShownAs::from_word(parts.next()?.trim())?;
        let at = IVec2::new(
            parts.next()?.trim().parse().ok()?,
            parts.next()?.trim().parse().ok()?,
        );
        let (w, h) = parts.next()?.trim().split_once(['x', 'X'])?;
        let size = UVec2::new(w.trim().parse().ok()?, h.trim().parse().ok()?);
        (size.x > 0 && size.y > 0).then_some(OldWindow { mode, at, size })
    }

    pub fn describe(&self) -> String {
        format!(
            "{}x{} at {},{}, {}",
            self.size.x,
            self.size.y,
            self.at.x,
            self.at.y,
            self.mode.describe()
        )
    }
}

pub fn parse_at(s: &str) -> Option<IVec2> {
    let (x, y) = s.split_once(',')?;
    Some(IVec2::new(x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// `--light-shadows=<mode>`: the mode lamp shadows start in.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightShadowMode {
    Off,
    Performance,
    Quality,
}

/// `--sun-shadows=<mode>`: the mode the sun's shadows start in.
#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SunShadowMode {
    Performance,
    Quality,
}

/// Ambient occlusion quality level (`--ssao`).
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AoLevel {
    Performance,
    #[default]
    Quality,
}

impl AoLevel {
    pub fn name(self) -> &'static str {
        match self {
            AoLevel::Performance => "Performance",
            AoLevel::Quality => "Quality",
        }
    }
}

/// How placed actors are posed (`--actor-pose`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum ActorPose {
    Bind,
    #[default]
    Idle,
}

/// How NPCs' weapons are shown (`--weapons`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum WeaponMode {
    None,
    #[default]
    Holstered,
    Drawn,
}

/// `--window`: how the game's window is shown.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowChoice {
    #[default]
    Windowed,
    Borderless,
}

impl WindowChoice {
    pub fn mode(self) -> WindowMode {
        match self {
            WindowChoice::Windowed => WindowMode::Windowed,
            WindowChoice::Borderless => {
                WindowMode::BorderlessFullscreen(MonitorSelection::Primary)
            }
        }
    }
}
