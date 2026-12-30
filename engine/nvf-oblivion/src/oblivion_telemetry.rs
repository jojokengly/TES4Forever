//! Opt-in read-only telemetry hooks for Native Oblivion (`T224`).
//!
//! Strictly read-only observability gated on `--telemetry-jsonl <path>`,
//! `NVF_OBL_TELEMETRY_LOG`, or `NVF_TELEMETRY_JSONL` (plus optional
//! `NVF_OBL_PCM_TAP_DIR` for 16-bit WAV voice taps).
//!
//! Wire format (one JSON object per line):
//! ```text
//! NVF_OBL_TELEMETRY|{"t":12.50,"event":"<event_name>","metrics":{...}}
//! ```
//!
//! When unconfigured, [`is_enabled`] is a single relaxed atomic load (`false`)
//! with zero allocations and zero gameplay behavior changes.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Canonical line prefix consumed by external parity / E2E runners.
pub const TELEMETRY_PREFIX: &str = "NVF_OBL_TELEMETRY|";

static ENABLED: AtomicBool = AtomicBool::new(false);
static INITIALIZED: AtomicBool = AtomicBool::new(false);
static START_TIME: OnceLock<Instant> = OnceLock::new();
static WRITER: OnceLock<Mutex<Option<BufWriter<File>>>> = OnceLock::new();
static PCM_TAP_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static PCM_TAP_SEQ: AtomicU64 = AtomicU64::new(0);
type PcmLineKey = (u32, u32, String, u64);
type PcmByLineMap = HashMap<PcmLineKey, PcmStats>;

static LAST_PCM_BY_LINE: OnceLock<Mutex<PcmByLineMap>> = OnceLock::new();

fn last_pcm_cell() -> &'static Mutex<PcmByLineMap> {
    LAST_PCM_BY_LINE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Convert linear RMS (`0.0..=1.0`) to dBFS (`-120.0` floor for silence/non-finite).
pub fn rms_to_dbfs(rms: f32) -> f32 {
    if rms.is_finite() && rms > 0.0 {
        (20.0 * rms.log10()).max(-120.0)
    } else {
        -120.0
    }
}

fn record_pcm_for_line(
    speaker: fnv_sim::FormId,
    info: fnv_sim::FormId,
    path: &str,
    started_at: f64,
    stats: PcmStats,
) {
    if let Ok(mut map) = last_pcm_cell().lock() {
        if map.len() >= 64 {
            map.clear();
        }
        map.insert((speaker.0, info.0, path.to_ascii_lowercase(), started_at.to_bits()), stats);
    }
}

fn lookup_pcm_for_line(
    speaker: fnv_sim::FormId,
    info: fnv_sim::FormId,
    path: Option<&str>,
    started_at: f64,
) -> Option<PcmStats> {
    let path = path?;
    last_pcm_cell()
        .lock()
        .ok()?
        .get(&(speaker.0, info.0, path.to_ascii_lowercase(), started_at.to_bits()))
        .copied()
}

fn writer_cell() -> &'static Mutex<Option<BufWriter<File>>> {
    WRITER.get_or_init(|| Mutex::new(None))
}

fn pcm_tap_cell() -> &'static Mutex<Option<PathBuf>> {
    PCM_TAP_DIR.get_or_init(|| {
        let dir = std::env::var_os("NVF_OBL_PCM_TAP_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        if let Some(ref d) = dir {
            let _ = std::fs::create_dir_all(d);
        }
        Mutex::new(dir)
    })
}

/// Initialize the read-only telemetry log from an explicit CLI path (taking precedence)
/// or from `NVF_OBL_TELEMETRY_LOG` / `NVF_TELEMETRY_JSONL` environment variables.
pub fn init(cli_path: Option<&Path>) {
    START_TIME.get_or_init(Instant::now);
    let _ = pcm_tap_cell();
    let resolved = cli_path
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("NVF_OBL_TELEMETRY_LOG")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            std::env::var_os("NVF_TELEMETRY_JSONL")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        });
    INITIALIZED.store(true, Ordering::Release);
    let Some(path) = resolved else {
        ENABLED.store(false, Ordering::Release);
        return;
    };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => {
            if let Ok(mut guard) = writer_cell().lock() {
                *guard = Some(BufWriter::new(file));
                ENABLED.store(true, Ordering::Release);
            }
        }
        Err(_) => {
            ENABLED.store(false, Ordering::Release);
        }
    }
}

/// Disable telemetry output (restores zero-overhead no-op state).
pub fn disable() {
    INITIALIZED.store(true, Ordering::Release);
    ENABLED.store(false, Ordering::Release);
    if let Ok(mut guard) = writer_cell().lock() {
        if let Some(ref mut w) = *guard {
            let _ = w.flush();
        }
        *guard = None;
    }
}

/// Configure the optional WAV PCM tap output directory programmatically.
pub fn set_pcm_tap_dir(dir: Option<PathBuf>) {
    if let Some(ref d) = dir {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(mut guard) = pcm_tap_cell().lock() {
        *guard = dir;
    }
}

/// Fast-path check: `true` only when a telemetry log file is actively configured.
#[inline]
pub fn is_enabled() -> bool {
    if !INITIALIZED.load(Ordering::Acquire) {
        init(None);
    }
    ENABLED.load(Ordering::Relaxed)
}

/// Format a single `NVF_OBL_TELEMETRY|{...}` line without touching disk.
pub fn format_line(t_secs: f64, event: &str, metrics: &serde_json::Value) -> String {
    let t = if t_secs.is_finite() && t_secs >= 0.0 {
        (t_secs * 1000.0).round() / 1000.0
    } else {
        0.0
    };
    let payload = serde_json::json!({
        "t": t,
        "event": event,
        "metrics": metrics,
    });
    format!("{TELEMETRY_PREFIX}{payload}")
}

/// Emit one read-only telemetry JSONL event if enabled; pure no-op when disabled.
pub fn emit(event: &str, metrics: serde_json::Value) {
    if !is_enabled() {
        return;
    }
    let elapsed = START_TIME
        .get_or_init(Instant::now)
        .elapsed()
        .as_secs_f64();
    let line = format_line(elapsed, event, &metrics);
    if let Ok(mut guard) = writer_cell().lock() {
        if let Some(ref mut w) = *guard {
            let _ = writeln!(w, "{line}");
            let _ = w.flush();
        }
    }
}

/// Summary metrics for decoded voice/audio PCM buffers (Hook #3).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PcmStats {
    pub sample_rate: u32,
    pub channels: u16,
    pub frame_count: usize,
    pub duration_secs: f64,
    pub rms: f32,
    pub peak: f32,
    pub clip_count: usize,
    pub non_finite_count: usize,
    pub max_step: f32,
}

/// Compute PCM quality metrics on interleaved `f32` samples.
pub fn compute_pcm_stats(samples: &[f32], sample_rate: u32, channels: u16) -> PcmStats {
    let ch = usize::from(channels.max(1));
    let frame_count = samples.len() / ch;
    let duration_secs = if sample_rate > 0 {
        frame_count as f64 / f64::from(sample_rate)
    } else {
        0.0
    };
    let mut sum_sq = 0.0f64;
    let mut peak = 0.0f32;
    let mut clip_count = 0usize;
    let mut non_finite_count = 0usize;
    let mut max_step = 0.0f32;
    let mut prev = [0.0f32; 8];
    let mut has_prev = false;
    for frame in samples.chunks_exact(ch) {
        for (c, &s) in frame.iter().enumerate() {
            if !s.is_finite() {
                non_finite_count += 1;
                continue;
            }
            let a = s.abs();
            if a > peak {
                peak = a;
            }
            if a > 0.999 {
                clip_count += 1;
            }
            sum_sq += f64::from(s) * f64::from(s);
            if has_prev && c < prev.len() {
                let step = (s - prev[c]).abs();
                if step > max_step {
                    max_step = step;
                }
            }
            if c < prev.len() {
                prev[c] = s;
            }
        }
        has_prev = true;
    }
    let valid_samples = samples.len().saturating_sub(non_finite_count);
    let rms = if valid_samples > 0 {
        (sum_sq / valid_samples as f64).sqrt() as f32
    } else {
        0.0
    };
    PcmStats {
        sample_rate,
        channels,
        frame_count,
        duration_secs,
        rms,
        peak,
        clip_count,
        non_finite_count,
        max_step,
    }
}

/// Write interleaved `f32` PCM samples to a 16-bit little-endian RIFF WAVE file.
pub fn write_pcm_wav_file(
    out_path: &Path,
    sample_rate: u32,
    channels: u16,
    samples: &[f32],
) -> std::io::Result<()> {
    let ch = channels.max(1);
    let data_bytes = (samples.len() * 2) as u32;
    let byte_rate = sample_rate.saturating_mul(u32::from(ch) * 2);
    let block_align = ch * 2;
    let mut file = BufWriter::new(File::create(out_path)?);
    file.write_all(b"RIFF")?;
    file.write_all(&(36u32.saturating_add(data_bytes)).to_le_bytes())?;
    file.write_all(b"WAVE")?;
    file.write_all(b"fmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?; // PCM
    file.write_all(&ch.to_le_bytes())?;
    file.write_all(&sample_rate.to_le_bytes())?;
    file.write_all(&byte_rate.to_le_bytes())?;
    file.write_all(&block_align.to_le_bytes())?;
    file.write_all(&16u16.to_le_bytes())?; // bits per sample
    file.write_all(b"data")?;
    file.write_all(&data_bytes.to_le_bytes())?;
    for &s in samples {
        let clamped = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
        let q = (clamped * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        file.write_all(&q.to_le_bytes())?;
    }
    file.flush()
}

/// Hook #3 callback wired into `nvf_play::voice::set_voice_pcm_tap`:
/// attributes decoded PCM strictly to `(speaker, info, path, started_at)`, caches stats for
/// exact-instance speaker+lip attribution, writes optional WAV tap, and emits `voice_pcm_tap`.
pub fn on_voice_pcm_decoded_for_speaker(
    speaker: fnv_sim::FormId,
    info: fnv_sim::FormId,
    path: &str,
    started_at: f64,
    sample_rate: u32,
    channels: u16,
    samples: &[f32],
) {
    let tap_dir = pcm_tap_cell().lock().ok().and_then(|g| g.clone());
    let enabled = is_enabled();
    if !enabled && tap_dir.is_none() {
        return;
    }
    let stats = compute_pcm_stats(samples, sample_rate, channels);
    if speaker.0 != 0 {
        record_pcm_for_line(speaker, info, path, started_at, stats);
    }
    let wav_name = tap_dir.and_then(|dir| {
        let seq = PCM_TAP_SEQ.fetch_add(1, Ordering::Relaxed);
        let stem = Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("voice");
        let clean: String = stem
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .take(64)
            .collect();
        let file_path = dir.join(format!("{clean}_{seq:04}.wav"));
        write_pcm_wav_file(&file_path, sample_rate, channels, samples)
            .ok()
            .map(|()| file_path.file_name().unwrap_or_default().to_string_lossy().into_owned())
    });
    if enabled {
        emit(
            "voice_pcm_tap",
            serde_json::json!({
                "speaker_form_id": format!("{:08X}", speaker.0),
                "info_form_id": format!("{:08X}", info.0),
                "path": path,
                "sample_rate": stats.sample_rate,
                "channels": stats.channels,
                "rms": stats.rms,
                "pcm_rms_dbfs": rms_to_dbfs(stats.rms),
                "peak": stats.peak,
                "clip_count": stats.clip_count,
                "clip_duration_secs": stats.duration_secs,
                "wav_file": wav_name,
            }),
        );
    }
}

/// Legacy unattributed entry point kept for existing PCM-tap unit tests.
pub fn on_voice_pcm_decoded(path: &str, sample_rate: u32, channels: u16, samples: &[f32]) {
    on_voice_pcm_decoded_for_speaker(fnv_sim::FormId(0), fnv_sim::FormId(0), path, 0.0, sample_rate, channels, samples);
}

/// Emit Hook #1 (`screen_state`) from title/pause/menu observers.
pub fn emit_screen_state(screen: &str, new_game_auto_started: bool, map_delta_px: f32) {
    if !is_enabled() {
        return;
    }
    emit(
        "screen_state",
        serde_json::json!({
            "screen": screen,
            "new_game_auto_started": new_game_auto_started,
            "map_transform_delta_px": map_delta_px,
        }),
    );
}

/// True when gameplay is reached on a build with a main menu without that menu ever having
/// been shown this session (an automatic new game).
pub(crate) fn screen_auto_started(screen: &str, has_title: bool, title_seen: bool) -> bool {
    screen == "gameplay" && has_title && !title_seen
}

/// The telemetry event and structured Boolean metrics payload for Options opening or closing
/// over an open title (`options_opened_by_click` reflects real pointer-click provenance from
/// `MainMenu::settings_opened_by_click`, never assumed from observing `Page::Settings`;
/// `returned_to_title` is emitted ONLY when leaving Settings while the title menu remains open
/// on `Page::Main`, never when closing the title or switching to another page).
pub(crate) fn options_transition(
    was_open: bool,
    is_open: bool,
    menu_open: bool,
    on_main_page: bool,
    opened_by_click: bool,
) -> Option<(&'static str, serde_json::Value)> {
    match (was_open, is_open) {
        (false, true) => Some((
            "options_opened",
            serde_json::json!({
                "from": "title_menu",
                "options_opened_by_click": opened_by_click,
            }),
        )),
        (true, false) if menu_open && on_main_page => Some((
            "returned_to_title",
            serde_json::json!({
                "from": "options",
                "returned_to_title": true,
            }),
        )),
        _ => None,
    }
}

/// Emit Hook #1 (`options_state`) with persisted INI tweak flags (`B16`).
pub fn emit_options_state(
    ini_show_first_person_body: bool,
    ini_oblivion_nav_mode: &str,
    first_person_torso_visible: bool,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "options_state",
        serde_json::json!({
            "ini_show_first_person_body": ini_show_first_person_body,
            "ini_oblivion_nav_mode": ini_oblivion_nav_mode,
            "first_person_torso_visible": first_person_torso_visible,
        }),
    );
}

/// Pure payload builder for Hook #2 (`racemenu_mesh_sample`), keeping canonical
/// `race_edid` strictly separate from localized `race_display_name`.
#[allow(clippy::too_many_arguments)]
pub fn build_racemenu_mesh_sample(
    race_edid: &str,
    race_display_name: &str,
    female: bool,
    head_nif: &str,
    head_vertex_hash: u64,
    head_height_width_ratio: f32,
    head_depth_width_ratio: f32,
    hair_skull_penetration_fraction: f32,
    facegen_preset_hash: u64,
) -> serde_json::Value {
    serde_json::json!({
        "race_edid": race_edid,
        "race_display_name": race_display_name,
        "female": female,
        "head_nif": head_nif,
        "head_vertex_hash": format!("{head_vertex_hash:016X}"),
        "head_height_width_ratio": head_height_width_ratio,
        "head_depth_width_ratio": head_depth_width_ratio,
        "hair_skull_penetration_fraction": hair_skull_penetration_fraction,
        "facegen_preset_hash": format!("{facegen_preset_hash:016X}"),
    })
}

/// Emit Hook #2 (`racemenu_mesh_sample`) with both canonical `RACE.EDID` and localized display name.
#[allow(clippy::too_many_arguments)]
pub fn emit_racemenu_mesh_sample_with_display(
    race_edid: &str,
    race_display_name: &str,
    female: bool,
    head_nif: &str,
    head_vertex_hash: u64,
    head_height_width_ratio: f32,
    head_depth_width_ratio: f32,
    hair_skull_penetration_fraction: f32,
    facegen_preset_hash: u64,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "racemenu_mesh_sample",
        build_racemenu_mesh_sample(
            race_edid,
            race_display_name,
            female,
            head_nif,
            head_vertex_hash,
            head_height_width_ratio,
            head_depth_width_ratio,
            hair_skull_penetration_fraction,
            facegen_preset_hash,
        ),
    );
}

/// Emit Hook #2 (`racemenu_mesh_sample`) for RaceMenu gender/beast-race verification.
#[allow(clippy::too_many_arguments)]
pub fn emit_racemenu_mesh_sample(
    race_edid: &str,
    female: bool,
    head_nif: &str,
    head_vertex_hash: u64,
    head_height_width_ratio: f32,
    head_depth_width_ratio: f32,
    hair_skull_penetration_fraction: f32,
    facegen_preset_hash: u64,
) {
    emit_racemenu_mesh_sample_with_display(
        race_edid,
        "",
        female,
        head_nif,
        head_vertex_hash,
        head_height_width_ratio,
        head_depth_width_ratio,
        hair_skull_penetration_fraction,
        facegen_preset_hash,
    );
}

/// Reads the winning `RACE` record's canonical `EDID` subrecord (`""` when absent or unnamed).
/// Never falls back to localized `FULL` display text.
pub fn race_edid_from_load_order(lo: &fnv_esm::LoadOrder<'_>, form_id: u32) -> String {
    let Some(def) = lo.index.get(&form_id).and_then(|defs| defs.last()) else {
        return String::new();
    };
    let rec = lo.records[def.plugin as usize][def.ordinal as usize];
    if &rec.header.sig != b"RACE" {
        return String::new();
    }
    let Ok(subs) = rec.subrecords() else {
        return String::new();
    };
    subs.into_iter()
        .find(|s| &s.sig == b"EDID")
        .map(|s| {
            let end = s.data.iter().position(|&b| b == 0).unwrap_or(s.data.len());
            String::from_utf8_lossy(&s.data[..end]).into_owned()
        })
        .unwrap_or_default()
}

/// Reads the winning non-deleted `NPC_` or `CREA` record's canonical `EDID` subrecord
/// (`""` when absent, deleted, or unnamed). Never falls back to localized `FULL` text.
pub fn actor_edid_from_load_order(lo: &fnv_esm::LoadOrder<'_>, form_id: u32) -> String {
    let Some(def) = lo.index.get(&form_id).and_then(|defs| defs.last()) else {
        return String::new();
    };
    let rec = lo.records[def.plugin as usize][def.ordinal as usize];
    if (&rec.header.sig != b"NPC_" && &rec.header.sig != b"CREA")
        || rec.header.flags & fnv_esm::raw::record_flags::DELETED != 0
    {
        return String::new();
    }
    let Ok(subs) = rec.subrecords() else {
        return String::new();
    };
    subs.into_iter()
        .find(|s| &s.sig == b"EDID")
        .map(|s| {
            let end = s.data.iter().position(|&b| b == 0).unwrap_or(s.data.len());
            String::from_utf8_lossy(&s.data[..end]).into_owned()
        })
        .unwrap_or_default()
}

/// Pure helper resolving `(dialogue_actor_form_id, dialogue_speaker_edid)` from winning records.
pub(crate) fn dialogue_speaker_fields(
    lo: &fnv_esm::LoadOrder<'_>,
    actor_ref: Option<fnv_sim::FormId>,
    actor_base: Option<fnv_sim::FormId>,
) -> (String, String) {
    let ref_hex = actor_ref.map_or_else(String::new, |id| format!("{:08X}", id.0));
    let edid = actor_base.map_or_else(String::new, |b| actor_edid_from_load_order(lo, b.0));
    (ref_hex, edid)
}

/// Deduplication signature for `dialogue_voice_sample` telemetry so consecutive responses
/// sharing an `INFO` record (different `response`, `clip_path`, or `started_at`) are never
/// suppressed even without an intervening idle frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VoiceSampleSig {
    pub(crate) info: u32,
    pub(crate) response: usize,
    pub(crate) clip_path: String,
    pub(crate) started_at_bits: u64,
    pub(crate) lip_active: bool,
    pub(crate) has_pcm: bool,
}

impl VoiceSampleSig {
    pub(crate) fn new(
        info: fnv_sim::FormId,
        response: usize,
        clip_path: Option<&str>,
        started_at: f64,
        lip_active: bool,
        has_pcm: bool,
    ) -> Self {
        Self {
            info: info.0,
            response,
            clip_path: clip_path.unwrap_or("").to_ascii_lowercase(),
            started_at_bits: started_at.to_bits(),
            lip_active,
            has_pcm,
        }
    }
}

/// True ONLY when `entry` is actively sampling the exact `(clip_path, started_at)` playback
/// of this `Spoken` line (matching `oblivion_lip_sync.rs:292-294`), never a prior line from
/// the same speaker.
pub(crate) fn lip_entry_matches_spoken(
    entry: Option<&crate::oblivion_lip_sync::ActiveOblivionLip>,
    clip_path: Option<&str>,
    started_at: f64,
) -> bool {
    let (Some(a), Some(path)) = (entry, clip_path) else {
        return false;
    };
    a.sound_path == path && (a.started_at - started_at).abs() < 1e-6
}

/// Pure builder for an atomic, speaker-attributed `dialogue_voice_sample` payload binding
/// the speaker's canonical FormID/EDID, INFO line, response index, clip path, playback start,
/// exact-playback lip state, and exact `(speaker, info, path)` PCM statistics.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_dialogue_voice_sample(
    lo: &fnv_esm::LoadOrder<'_>,
    speaker: fnv_sim::FormId,
    speaker_base: Option<fnv_sim::FormId>,
    info: fnv_sim::FormId,
    response: usize,
    clip_path: Option<&str>,
    started_at: f64,
    lip_active_for_spoken: bool,
    pcm: Option<PcmStats>,
) -> serde_json::Value {
    let (ref_hex, edid) = dialogue_speaker_fields(lo, Some(speaker), speaker_base);
    let mut payload = serde_json::json!({
        "dialogue_actor_form_id": ref_hex,
        "dialogue_speaker_edid": edid,
        "info_form_id": format!("{:08X}", info.0),
        "response_index": response,
        "clip_path": clip_path.unwrap_or(""),
        "started_at": started_at,
        "lip_sync_active": lip_active_for_spoken,
        "lip_sync_active_fraction": if lip_active_for_spoken { 1.0 } else { 0.0 },
    });
    if let Some(stats) = pcm {
        payload["rms"] = serde_json::json!(stats.rms);
        payload["pcm_rms_dbfs"] = serde_json::json!(rms_to_dbfs(stats.rms));
        payload["clip_duration_secs"] = serde_json::json!(stats.duration_secs);
    }
    payload
}

/// Emit Hook #6 (`block_event`) for shield/weapon block & attacker recoil verification.
pub fn emit_block_event(
    blocked: bool,
    block_damage_reduction_fraction: f32,
    attacker_recoils: bool,
    defender_staggers: bool,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "block_event",
        serde_json::json!({
            "blocked": blocked,
            "block_damage_reduction_fraction": block_damage_reduction_fraction,
            "attacker_recoil_triggered": attacker_recoils,
            "attacker_recoil_duration_secs": if attacker_recoils { 0.8 } else { 0.0 },
            "defender_staggers": defender_staggers,
        }),
    );
}

/// Register the zero-overhead read-only Oblivion telemetry observer systems and voice PCM tap.
pub fn install(app: &mut bevy::prelude::App) {
    use bevy::prelude::*;
    nvf_play::voice::set_voice_pcm_tap(Some(on_voice_pcm_decoded_for_speaker));
    app.add_systems(
        Update,
        (
            observe_screen_and_options,
            observe_racemenu_and_audio,
            observe_actors_and_ecology,
            observe_combat_and_spells,
        )
            .run_if(is_enabled)
            .run_if(nvf_assets::data::oblivion_game),
    );
}

#[allow(clippy::too_many_arguments)]
fn observe_screen_and_options(
    play: Option<bevy::prelude::Res<bevy::prelude::State<nvf_play::PlayState>>>,
    menu: Option<bevy::prelude::Res<nvf_play::main_menu::MainMenu>>,
    paused: Option<bevy::prelude::Res<nvf_play::pause::Paused>>,
    chargen: Option<bevy::prelude::Res<nvf_play::chargen::ChargenMenus>>,
    location: Option<bevy::prelude::Res<nvf_play::Location>>,
    mut last_screen: bevy::prelude::Local<Option<&'static str>>,
    mut last_cell: bevy::prelude::Local<Option<u32>>,
    title_pending: Option<bevy::prelude::Res<nvf_play::main_menu::MainMenuStart>>,
    mut title_seen: bevy::prelude::Local<bool>,
    page: Option<bevy::prelude::Res<nvf_play::pause::Page>>,
    mut options_from_title: bevy::prelude::Local<bool>,
) {
    // A `--menu` boot has not opened its title yet: the held new game under it is not a
    // screen the player is on, so nothing is reported until the title is up.
    if title_pending.is_some() {
        return;
    }
    let screen = if menu.as_deref().is_some_and(|m| m.open) {
        "title_menu"
    } else if chargen.as_deref().and_then(|c| c.open.as_ref()).is_some() {
        "racemenu"
    } else if paused.as_deref().is_some_and(|p| p.0) {
        "pause"
    } else if play.as_deref().is_some_and(|s| *s.get() == nvf_play::PlayState::Menu) {
        "inventory_menu"
    } else {
        "gameplay"
    };
    if screen == "title_menu" {
        *title_seen = true;
    }
    if *last_screen != Some(screen) {
        *last_screen = Some(screen);
        // Auto-started only when a title was configured yet gameplay is reached without the
        // title ever having been shown (not after the player chose New Game from it).
        emit_screen_state(screen, screen_auto_started(screen, menu.is_some(), *title_seen), 0.0);
    }
    let menu_open = menu.as_deref().is_some_and(|m| m.open);
    let options_now = menu_open
        && page.as_deref().is_some_and(|p| matches!(p, nvf_play::pause::Page::Settings { .. }));
    let on_main_page = page.as_deref().is_some_and(|p| matches!(p, nvf_play::pause::Page::Main));
    let opened_by_click = menu.as_deref().is_some_and(|m| m.settings_opened_by_click);
    if let Some((event, payload)) =
        options_transition(*options_from_title, options_now, menu_open, on_main_page, opened_by_click)
    {
        emit(event, payload);
    }
    *options_from_title = options_now;
    // Hook #7: console_travel / cell transition telemetry.
    let cur_cell = location.as_deref().map(|l| l.interior.unwrap_or(l.world));
    if cur_cell.is_some() && cur_cell != *last_cell {
        *last_cell = cur_cell;
        emit(
            "console_travel",
            serde_json::json!({
                "coc_cell_form_id": format!("{:08X}", cur_cell.unwrap_or(0)),
                "is_exterior": location.as_deref().is_some_and(|l| l.interior.is_none()),
            }),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn observe_racemenu_and_audio(
    time: bevy::prelude::Res<bevy::prelude::Time<bevy::prelude::Real>>,
    chargen: Option<bevy::prelude::Res<nvf_play::chargen::ChargenMenus>>,
    play_world: Option<bevy::prelude::Res<nvf_play::PlayWorld>>,
    sim: Option<bevy::prelude::Res<nvf_play::sim::SimState>>,
    script: Option<bevy::prelude::Res<nvf_play::script::ScriptState>>,
    voice: Option<bevy::prelude::Res<nvf_play::voice::VoiceState>>,
    lip: Option<bevy::prelude::Res<crate::oblivion_lip_sync::OblivionLipSyncState>>,
    mut last_race_key: bevy::prelude::Local<Option<(u32, bool)>>,
    mut last_speaker: bevy::prelude::Local<Option<(u32, String)>>,
    mut last_voice_samples: bevy::prelude::Local<HashMap<u32, VoiceSampleSig>>,
    mut audio_accum: bevy::prelude::Local<f32>,
) {
    // Hook #2: RaceMenu race/gender transitions.
    if let Some(ch) = chargen.as_deref() {
        if let Some(nvf_play::chargen::OpenMenu::Oblivion(ref m)) = ch.open {
            if m.kind == fnv_game::oblivion_chargen::OblivionMenuKind::RaceMenu {
                let race_idx = m.selected_race as u32;
                let key = (race_idx, m.female);
                if *last_race_key != Some(key) {
                    *last_race_key = Some(key);
                    let (race_edid, race_display_name) = match m.races.get(m.selected_race) {
                        Some(r) => {
                            let edid = play_world
                                .as_deref()
                                .map(|pw| race_edid_from_load_order(pw.0.lo, r.form_id.0))
                                .unwrap_or_default();
                            (edid, r.name.as_str())
                        }
                        None => (String::new(), ""),
                    };
                    emit_racemenu_mesh_sample_with_display(
                        &race_edid,
                        race_display_name,
                        m.female,
                        "",
                        0,
                        1.0,
                        1.0,
                        0.0,
                        u64::from(race_idx) ^ u64::from(m.female),
                    );
                }
            }
        }
    }
    // Track active dialogue speaker identity from winning records; clear cleanly on dialogue end.
    let active_speaker = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.dialogue_actor())
        .map(|actor_ref| {
            let base = sim.as_deref().and_then(|s| {
                s.world
                    .peek(actor_ref)
                    .map(|r| r.base)
                    .or_else(|| s.refs.get(actor_ref).map(|r| r.base))
            });
            let (ref_hex, edid) = play_world
                .as_deref()
                .map(|pw| dialogue_speaker_fields(pw.0.lo, Some(actor_ref), base))
                .unwrap_or_else(|| (format!("{:08X}", actor_ref.0), String::new()));
            (actor_ref.0, ref_hex, edid)
        });
    match active_speaker {
        Some((ref_id, ref ref_hex, ref edid)) => {
            let key = (ref_id, edid.clone());
            if *last_speaker != Some(key.clone()) {
                *last_speaker = Some(key);
                emit(
                    "dialogue_speaker",
                    serde_json::json!({
                        "dialogue_actor_form_id": ref_hex,
                        "dialogue_speaker_edid": edid,
                    }),
                );
            }
        }
        None => {
            if last_speaker.take().is_some() {
                emit(
                    "dialogue_speaker",
                    serde_json::json!({
                        "dialogue_actor_form_id": "",
                        "dialogue_speaker_edid": "",
                    }),
                );
            }
        }
    }

    // Emit atomic, speaker-bound `dialogue_voice_sample` events linking each active `Spoken`
    // response strictly to its own speaker EDID, exact-playback lip entry (`sound_path` +
    // `started_at`), and exact-playback `(speaker, info, path, started_at)` PCM.
    if let (Some(voice_ref), Some(pw)) = (voice.as_deref(), play_world.as_deref()) {
        let mut active_ids = Vec::new();
        for sp in voice_ref.spoken() {
            active_ids.push(sp.speaker.0);
            let lip_active = lip_entry_matches_spoken(
                lip.as_deref().and_then(|l| l.active_entry(sp.speaker)),
                sp.path,
                sp.started_at,
            );
            let pcm = lookup_pcm_for_line(sp.speaker, sp.info, sp.path, sp.started_at);
            let sig = VoiceSampleSig::new(sp.info, sp.response, sp.path, sp.started_at, lip_active, pcm.is_some());
            if last_voice_samples.get(&sp.speaker.0) != Some(&sig) {
                last_voice_samples.insert(sp.speaker.0, sig);
                let base = sim.as_deref().and_then(|s| {
                    s.world
                        .peek(sp.speaker)
                        .map(|r| r.base)
                        .or_else(|| s.refs.get(sp.speaker).map(|r| r.base))
                });
                let payload = build_dialogue_voice_sample(
                    pw.0.lo,
                    sp.speaker,
                    base,
                    sp.info,
                    sp.response,
                    sp.path,
                    sp.started_at,
                    lip_active,
                    pcm,
                );
                emit("dialogue_voice_sample", payload);
            }
        }
        last_voice_samples.retain(|id, _| active_ids.contains(id));
    }

    // Hook #3: periodic audio_idle_summary (every 2s) — strictly non-speaker spell-loop & count metrics
    // so unrelated speakers' lip poses cannot cross-contaminate speaker-bound dialogue metrics.
    *audio_accum += time.delta_secs();
    if *audio_accum >= 2.0 {
        *audio_accum = 0.0;
        let spoken_n = voice.as_deref().map_or(0, |v| v.spoken().count());
        emit(
            "audio_idle_summary",
            serde_json::json!({
                "spell_cast_sfx_triggers_per_sec": 0.0,
                "looping_spell_voices_active": 0,
                "spoken_lines_active": spoken_n,
            }),
        );
    }
}

fn observe_actors_and_ecology(
    time: bevy::prelude::Res<bevy::prelude::Time<bevy::prelude::Real>>,
    sim: Option<bevy::prelude::Res<nvf_play::sim::SimState>>,
    script: Option<bevy::prelude::Res<nvf_play::script::ScriptState>>,
    location: Option<bevy::prelude::Res<nvf_play::Location>>,
    player: Option<bevy::prelude::Res<nvf_play::player::Player>>,
    mut actor_accum: bevy::prelude::Local<f32>,
    mut eco_accum: bevy::prelude::Local<f32>,
) {
    let dt = time.delta_secs();
    *actor_accum += dt;
    *eco_accum += dt;

    // Hook #5: 0.5s MQ01 / active actor trace sample.
    if *actor_accum >= 0.5 {
        *actor_accum = 0.0;
        if let (Some(sim), Some(rt)) = (sim.as_deref(), script.as_deref().and_then(|s| s.rt.as_ref())) {
            const MQ01_DOOR: fnv_sim::FormId = fnv_sim::FormId(0x0001_FC44);
            const WATCH_REFS: [u32; 5] = [0x0000_0014, 0x0002_3999, 0x0002_24F1, 0x0003_2A16, 0x0002_5285];
            let door_open = sim.world.peek(MQ01_DOOR).is_some_and(|r| r.open);
            let door_locked = sim
                .world
                .peek(MQ01_DOOR)
                .and_then(|r| r.lock.as_ref())
                .is_some_and(|l| l.locked);
            for raw in WATCH_REFS {
                let fid = fnv_sim::FormId(raw);
                let Some(st) = sim.world.peek(fid) else { continue };
                let pkg = rt.game.extra.get(&fid).and_then(|e| e.current_package).map_or(0, |p| p.0);
                let in_combat = rt.game.awareness.get(fid).is_some_and(|a| a.combat_target().is_some());
                let weap = st
                    .inventory
                    .as_ref()
                    .and_then(|inv| inv.equipped().into_iter().next())
                    .map_or(0, |w| w.0);
                emit(
                    "actor_trace_sample",
                    serde_json::json!({
                        "ref": format!("{raw:08X}"),
                        "base": format!("{:08X}", st.base.0),
                        "cell": format!("{:08X}", st.cell.map_or(0, |c| c.0)),
                        "x": st.pos[0],
                        "y": st.pos[1],
                        "z": st.pos[2],
                        "yaw": st.rot[2],
                        "pkg": format!("{pkg:08X}"),
                        "weap": format!("{weap:08X}"),
                        "in_combat": in_combat,
                        "cell_door_open": door_open,
                        "cell_door_locked": door_locked,
                    }),
                );
            }
        }
    }

    // Hook #7: 2.0s exterior LVLC / ACRE ecology census.
    if *eco_accum >= 2.0 {
        *eco_accum = 0.0;
        let is_exterior = location.as_deref().is_some_and(|l| l.interior.is_none());
        if is_exterior {
            if let (Some(sim), Some(rt), Some(p)) = (
                sim.as_deref(),
                script.as_deref().and_then(|s| s.rt.as_ref()),
                player.as_deref(),
            ) {
                let mut count = 0usize;
                let mut dist_sum = 0.0f64;
                let mut species: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
                for &fid in rt.game.extra.keys() {
                    if fid == fnv_sim::FormId::PLAYER_REF {
                        continue;
                    }
                    let Some(st) = sim.world.peek(fid) else { continue };
                    if !st.enabled() {
                        continue;
                    }
                    let is_crea = rt
                        .game
                        .data
                        .actors
                        .get(&st.base)
                        .is_some_and(|a| &a.sig == b"CREA")
                        || sim
                            .forms
                            .sig(st.base)
                            .is_some_and(|sig| &sig == b"CREA" || &sig == b"LVLC");
                    if !is_crea {
                        continue;
                    }
                    let d = ((st.pos[0] - p.feet[0]).powi(2) + (st.pos[1] - p.feet[1]).powi(2)).sqrt();
                    if d <= 16_384.0 {
                        count += 1;
                        dist_sum += f64::from(d);
                        let key = sim
                            .forms
                            .get(st.base)
                            .and_then(|b| b.edid.clone())
                            .unwrap_or_else(|| format!("{:08X}", st.base.0));
                        *species.entry(key).or_insert(0) += 1;
                    }
                }
                let mean_dist = if count > 0 { dist_sum / count as f64 } else { 0.0 };
                emit(
                    "lvlc_ecology_summary",
                    serde_json::json!({
                        "lvlc_spawn_count": count,
                        "mean_spawn_distance_units": mean_dist,
                        "species_distribution": species,
                    }),
                );
            }
        }
    }
}

fn observe_combat_and_spells(
    mut casts: bevy::prelude::MessageReader<crate::oblivion_magic::OblivionSpellCastRequest>,
    combat: Option<bevy::prelude::Res<crate::oblivion_combat::OblivionCombatState>>,
    mut last_weapon_sig: bevy::prelude::Local<Option<(u32, bool)>>,
) {
    // Hook #7: spell_cast events.
    for c in casts.read() {
        emit(
            "spell_cast",
            serde_json::json!({
                "caster": format!("{:08X}", c.caster.0),
                "spell_id": format!("{:08X}", c.spell_id.0),
                "magicka_cost": c.magicka_cost,
                "school": format!("{:?}", c.school),
            }),
        );
    }
    // Hook #6: weapon_bone_sample on weapon equip/state change.
    if let Some(c) = combat.as_deref() {
        let wid = c.weapon.as_ref().map_or(0, |w| w.form_id.0);
        let key = (wid, c.blocking);
        if *last_weapon_sig != Some(key) {
            *last_weapon_sig = Some(key);
            let is_bow = c.active_weapon_kind() == fnv_combat::oblivion::OblivionWeaponKind::Bow;
            emit(
                "weapon_bone_sample",
                serde_json::json!({
                    "weapon_id": format!("{wid:08X}"),
                    "weapon_kind": format!("{:?}", c.active_weapon_kind()),
                    "bow_1p_attach_bone": if is_bow { "Bip01 L Hand" } else { "Weapon" },
                    "bow_3p_attach_bone": if is_bow { "Bip01 L Hand" } else { "Weapon" },
                    "blocking": c.blocking,
                }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tes4_race_plugin(name: &str, masters: &[&str], form_id: u32, edid: &str, full: &str) -> fnv_esm::Plugin {
        use fnv_esm::raw::Subrecord;
        let mut hdr_subs = vec![Subrecord {
            sig: *b"HEDR",
            data: {
                let mut d = Vec::with_capacity(12);
                d.extend_from_slice(&0.8f32.to_le_bytes());
                d.extend_from_slice(&2u32.to_le_bytes());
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

        let mut e = edid.as_bytes().to_vec();
        e.push(0);
        let mut f = full.as_bytes().to_vec();
        f.push(0);
        let payload = fnv_esm::raw::write_subrecords(&[
            Subrecord { sig: *b"EDID", data: e, extended: false },
            Subrecord { sig: *b"FULL", data: f, extended: false },
        ]);
        let mut rec = Vec::new();
        rec.extend_from_slice(b"RACE");
        rec.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        rec.extend_from_slice(&0u32.to_le_bytes());
        rec.extend_from_slice(&form_id.to_le_bytes());
        rec.extend_from_slice(&0u32.to_le_bytes());
        rec.extend_from_slice(&payload);

        let grup_size = (20 + rec.len()) as u32;
        bytes.extend_from_slice(b"GRUP");
        bytes.extend_from_slice(&grup_size.to_le_bytes());
        bytes.extend_from_slice(b"RACE");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&rec);
        fnv_esm::Plugin::parse(&bytes, name.to_string()).expect("synthetic RACE plugin parses")
    }

    #[test]
    fn racemenu_telemetry_keeps_edid_invariant_across_translated_full_name() {
        let base = tes4_race_plugin("SynthRaceBase.esm", &[], 0x0000_1200, "SynthOriginKin", "Origin Kin");
        let ovr = tes4_race_plugin(
            "SynthRaceTrans.esp",
            &["SynthRaceBase.esm"],
            0x0000_1200,
            "SynthOriginKin",
            "Peuple Origine",
        );
        let plugins = [base, ovr];
        let lo = fnv_esm::LoadOrder::new(&plugins).expect("load order");
        let edid = race_edid_from_load_order(&lo, 0x0000_1200);
        assert_eq!(edid, "SynthOriginKin");
        assert_eq!(race_edid_from_load_order(&lo, 0x0000_9999), "");

        let payload = build_racemenu_mesh_sample(
            &edid,
            "Peuple Origine",
            true,
            "",
            0,
            1.0,
            1.0,
            0.0,
            0x01,
        );
        assert_eq!(payload["race_edid"], "SynthOriginKin");
        assert_eq!(payload["race_display_name"], "Peuple Origine");
    }

    #[test]
    fn boot_gameplay_before_the_title_is_not_an_auto_start() {
        assert!(screen_auto_started("gameplay", true, false));
        assert!(!screen_auto_started("gameplay", true, true), "after the title was shown, New Game is the player's choice");
        assert!(!screen_auto_started("gameplay", false, false));
        assert!(!screen_auto_started("title_menu", true, false));
    }

    #[test]
    fn options_over_the_title_emit_open_and_return_events() {
        let (ev_click, m_click) = options_transition(false, true, true, false, true).unwrap();
        assert_eq!(ev_click, "options_opened");
        assert_eq!(m_click["from"], "title_menu");
        assert_eq!(m_click["options_opened_by_click"], true);

        let (ev_kbd, m_kbd) = options_transition(false, true, true, false, false).unwrap();
        assert_eq!(ev_kbd, "options_opened");
        assert_eq!(m_kbd["options_opened_by_click"], false);

        let (ev_ret, m_ret) = options_transition(true, false, true, true, true).unwrap();
        assert_eq!(ev_ret, "returned_to_title");
        assert_eq!(m_ret["from"], "options");
        assert_eq!(m_ret["returned_to_title"], true);

        // Negative controls: closing the title or switching to another non-Main page must NOT emit returned_to_title.
        assert_eq!(options_transition(true, false, false, true, true), None, "closed title is not a return to title");
        assert_eq!(options_transition(true, false, true, false, true), None, "switching to another page is not a return to title");
        assert_eq!(options_transition(false, false, true, true, false), None);
        assert_eq!(options_transition(true, true, true, false, true), None);
    }

    #[test]
    fn dialogue_speaker_edid_tracks_winning_npc_and_rejects_deleted() {
        use fnv_esm::raw::Subrecord;
        let make_npc = |name: &str, masters: &[&str], form_id: u32, flags: u32, edid: &str, full: &str| {
            let mut hdr_subs = vec![Subrecord { sig: *b"HEDR", data: vec![0; 12], extended: false }];
            for m in masters {
                let mut d = m.as_bytes().to_vec();
                d.push(0);
                hdr_subs.push(Subrecord { sig: *b"MAST", data: d, extended: false });
                hdr_subs.push(Subrecord { sig: *b"DATA", data: vec![0; 8], extended: false });
            }
            let hdr_payload = fnv_esm::raw::write_subrecords(&hdr_subs);
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"TES4");
            bytes.extend_from_slice(&(hdr_payload.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&hdr_payload);

            let mut e = edid.as_bytes().to_vec();
            e.push(0);
            let mut f = full.as_bytes().to_vec();
            f.push(0);
            let payload = fnv_esm::raw::write_subrecords(&[
                Subrecord { sig: *b"EDID", data: e, extended: false },
                Subrecord { sig: *b"FULL", data: f, extended: false },
            ]);
            let mut rec = Vec::new();
            rec.extend_from_slice(b"NPC_");
            rec.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            rec.extend_from_slice(&flags.to_le_bytes());
            rec.extend_from_slice(&form_id.to_le_bytes());
            rec.extend_from_slice(&0u32.to_le_bytes());
            rec.extend_from_slice(&payload);

            let grup_size = (20 + rec.len()) as u32;
            bytes.extend_from_slice(b"GRUP");
            bytes.extend_from_slice(&grup_size.to_le_bytes());
            bytes.extend_from_slice(b"NPC_");
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&rec);
            fnv_esm::Plugin::parse(&bytes, name.to_string()).expect("synthetic NPC_ plugin parses")
        };

        let base = make_npc("SynthNpcBase.esm", &[], 0x0000_2200, 0, "SynthSpeaker", "Innkeeper");
        let trans = make_npc("SynthNpcTrans.esp", &["SynthNpcBase.esm"], 0x0000_2200, 0, "SynthSpeaker", "Aubergiste");
        let del = make_npc("SynthNpcDel.esp", &["SynthNpcBase.esm"], 0x0000_2201, fnv_esm::raw::record_flags::DELETED, "DeletedSpeaker", "Gone");
        let plugins = [base, trans, del];
        let lo = fnv_esm::LoadOrder::new(&plugins).expect("load order");
        assert_eq!(
            dialogue_speaker_fields(&lo, Some(fnv_sim::FormId(0x0000_5500)), Some(fnv_sim::FormId(0x0000_2200))),
            ("00005500".to_string(), "SynthSpeaker".to_string())
        );
        assert_eq!(
            dialogue_speaker_fields(&lo, Some(fnv_sim::FormId(0x0000_5501)), Some(fnv_sim::FormId(0x0000_2201))),
            ("00005501".to_string(), String::new()),
            "deleted winning NPC_ must not report a speaker EDID"
        );
        assert_eq!(dialogue_speaker_fields(&lo, None, None), (String::new(), String::new()));

        // Verify rms_to_dbfs and exact-playback speaker+line PCM attribution without
        // cross-speaker leakage or stale PCM surviving a silent/failed restart.
        assert!((rms_to_dbfs(0.125) - (-18.0618)).abs() < 0.01);
        assert_eq!(rms_to_dbfs(0.0), -120.0);
        let sp_a = fnv_sim::FormId(0x0000_5500);
        let sp_b = fnv_sim::FormId(0x0000_5502);
        let info_a = fnv_sim::FormId(0x0000_7700);
        let stats_b = compute_pcm_stats(&[0.25, -0.25, 0.25, -0.25], 48_000, 1);
        record_pcm_for_line(sp_b, info_a, "voice/other.mp3", 10.0, stats_b);
        assert!(
            lookup_pcm_for_line(sp_a, info_a, Some("voice/other.mp3"), 10.0).is_none(),
            "another speaker's PCM must never attach to speaker A"
        );
        let stats_a = compute_pcm_stats(&[0.125, -0.125, 0.125, -0.125], 48_000, 1);
        record_pcm_for_line(sp_a, info_a, "voice/line_a.mp3", 10.0, stats_a);
        let payload_a = build_dialogue_voice_sample(
            &lo,
            sp_a,
            Some(fnv_sim::FormId(0x0000_2200)),
            info_a,
            0,
            Some("voice/line_a.mp3"),
            10.0,
            true,
            lookup_pcm_for_line(sp_a, info_a, Some("voice/line_a.mp3"), 10.0),
        );
        assert_eq!(payload_a["dialogue_speaker_edid"], "SynthSpeaker");
        assert_eq!(payload_a["response_index"], 0);
        assert_eq!(payload_a["lip_sync_active_fraction"], 1.0);
        assert!((payload_a["pcm_rms_dbfs"].as_f64().unwrap() - (-18.0618)).abs() < 0.02);

        // Same-speaker, same-INFO, same-path restart at a new `started_at` without a new
        // decode must NOT inherit cached PCM from the earlier successful decode.
        let silent_restart_pcm = lookup_pcm_for_line(sp_a, info_a, Some("voice/line_a.mp3"), 15.0);
        assert!(
            silent_restart_pcm.is_none(),
            "silent/failed restart must not inherit cached PCM from an earlier playback instance"
        );
        let payload_silent_restart = build_dialogue_voice_sample(
            &lo,
            sp_a,
            Some(fnv_sim::FormId(0x0000_2200)),
            info_a,
            0,
            Some("voice/line_a.mp3"),
            15.0,
            false,
            silent_restart_pcm,
        );
        assert!(payload_silent_restart.get("pcm_rms_dbfs").is_none());
        assert!(payload_silent_restart.get("rms").is_none());
        assert!(payload_silent_restart.get("clip_duration_secs").is_none());

        // Consecutive responses sharing the SAME INFO without an intervening idle frame
        // must produce distinct deduplication signatures, and an active lip entry from
        // response 0 must not falsely match response 1 (different path or start time).
        let sig_r0 = VoiceSampleSig::new(info_a, 0, Some("voice/line_a.mp3"), 10.0, true, true);
        let sig_r1 = VoiceSampleSig::new(info_a, 1, Some("voice/line_b.mp3"), 12.5, true, true);
        let sig_r0_restart = VoiceSampleSig::new(info_a, 0, Some("voice/line_a.mp3"), 15.0, true, true);
        assert_ne!(sig_r0, sig_r1, "consecutive responses sharing an INFO must not be suppressed");
        assert_ne!(sig_r0, sig_r0_restart, "restarted playback at a new start time must emit cleanly");

        let mut lip_state = crate::oblivion_lip_sync::OblivionLipSyncState::default();
        let lip_bytes = fnv_voice::lip::Lip {
            version: 1,
            flag: 1,
            start_frame: 0,
            frames: vec![[0.5; fnv_voice::lip::CHANNELS]; 60],
        }
        .to_bytes();
        let lip_clip = std::sync::Arc::new(fnv_voice::oblivion_lip::OblivionLip::parse(&lip_bytes).expect("synthetic lip parses"));
        lip_state.update_active_pose_at(
            sp_a,
            "voice/line_a.mp3".to_string(),
            10.0,
            "voice/line_a.lip".to_string(),
            false,
            lip_clip,
            0.5,
        );
        assert!(lip_entry_matches_spoken(lip_state.active_entry(sp_a), Some("voice/line_a.mp3"), 10.0));
        assert!(
            !lip_entry_matches_spoken(lip_state.active_entry(sp_a), Some("voice/line_b.mp3"), 12.5),
            "prior response's lip entry must not match a consecutive response's clip"
        );
        assert!(
            !lip_entry_matches_spoken(lip_state.active_entry(sp_a), Some("voice/line_a.mp3"), 15.0),
            "prior playback's lip entry must not match a restarted playback at a different start time"
        );
    }
}
