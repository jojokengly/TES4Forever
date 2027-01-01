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
static POTION_DRINK_SOURCE: OnceLock<Mutex<HashMap<u32, bool>>> = OnceLock::new();
static ACTOR_WEAPON_DRAWN: OnceLock<Mutex<HashMap<u32, bool>>> = OnceLock::new();
static RESISTED_ARREST_GUARDS: OnceLock<Mutex<Vec<u32>>> = OnceLock::new();
static BOW_DRAW_ANIM_ACK: OnceLock<Mutex<Option<bool>>> = OnceLock::new();
static PENDING_POTION_CONSUME: OnceLock<Mutex<std::collections::VecDeque<PendingPotionConsume>>> =
    OnceLock::new();

fn last_pcm_cell() -> &'static Mutex<PcmByLineMap> {
    LAST_PCM_BY_LINE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn potion_source_cell() -> &'static Mutex<HashMap<u32, bool>> {
    POTION_DRINK_SOURCE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn actor_weapon_drawn_cell() -> &'static Mutex<HashMap<u32, bool>> {
    ACTOR_WEAPON_DRAWN.get_or_init(|| Mutex::new(HashMap::new()))
}

fn resisted_arrest_guards_cell() -> &'static Mutex<Vec<u32>> {
    RESISTED_ARREST_GUARDS.get_or_init(|| Mutex::new(Vec::new()))
}

fn bow_draw_anim_ack_cell() -> &'static Mutex<Option<bool>> {
    BOW_DRAW_ANIM_ACK.get_or_init(|| Mutex::new(None))
}

fn pending_potion_cell() -> &'static Mutex<std::collections::VecDeque<PendingPotionConsume>> {
    PENDING_POTION_CONSUME.get_or_init(|| Mutex::new(std::collections::VecDeque::new()))
}

/// Update the live `WeaponHold.drawn` state for an NPC reference (called from `weapons::reparent`).
pub fn update_actor_weapon_drawn(actor: fnv_sim::FormId, drawn: bool) {
    if !is_enabled() {
        return;
    }
    if let Ok(mut map) = actor_weapon_drawn_cell().lock() {
        if map.len() >= 256 && !map.contains_key(&actor.0) {
            map.clear();
        }
        map.insert(actor.0, drawn);
    }
}

/// Query the live observed `WeaponHold.drawn` state for `actor` (`false` when unobserved/holstered).
pub fn actor_weapon_drawn(actor: fnv_sim::FormId) -> bool {
    actor_weapon_drawn_cell()
        .lock()
        .ok()
        .and_then(|map| map.get(&actor.0).copied())
        .unwrap_or(false)
}

/// Record the specific guard(s) involved in an actual Resist Arrest decision.
pub fn record_resisted_arrest_guards(primary: fnv_sim::FormId, hostile_guards: &[fnv_sim::FormId]) {
    if !is_enabled() {
        return;
    }
    if let Ok(mut list) = resisted_arrest_guards_cell().lock() {
        if !list.contains(&primary.0) {
            list.push(primary.0);
        }
        for g in hostile_guards {
            if !list.contains(&g.0) {
                list.push(g.0);
            }
        }
    }
}

/// Clear tracked resisted-arrest guards when arrest resolves (paid fine / jail / bounty cleared).
pub fn clear_resisted_arrest_guards() {
    if let Ok(mut list) = resisted_arrest_guards_cell().lock() {
        list.clear();
    }
}

fn resisted_arrest_guards_snapshot() -> Vec<fnv_sim::FormId> {
    resisted_arrest_guards_cell()
        .lock()
        .ok()
        .map(|list| list.iter().copied().map(fnv_sim::FormId).collect())
        .unwrap_or_default()
}

/// Clear any prior bow draw animation acknowledgement when a new bow draw starts.
pub fn reset_bow_draw_anim_ack() {
    if let Ok(mut guard) = bow_draw_anim_ack_cell().lock() {
        *guard = None;
    }
}

/// Record consumer-side acceptance (`true`) or rejection (`false`) of the bow draw animation clip.
pub fn ack_bow_draw_anim_played(played: bool) {
    if !is_enabled() {
        return;
    }
    if let Ok(mut guard) = bow_draw_anim_ack_cell().lock() {
        // Once genuinely accepted & started, preserve `Some(true)` until release.
        if played || guard.is_none() {
            *guard = Some(played);
        }
    }
}

/// Consume the consumer-side bow draw animation acknowledgement on release (`None` if unconfirmed).
pub fn take_bow_draw_anim_ack() -> Option<bool> {
    bow_draw_anim_ack_cell()
        .lock()
        .ok()
        .and_then(|mut guard| guard.take())
}

/// Staged potion consumption telemetry awaiting `nvf_play::sfx` resolution of `PotionDrink` SFX.
#[derive(Debug, Clone)]
pub struct PendingPotionConsume {
    pub item_edid: String,
    pub sfx_path: String,
    pub by_hotkey: bool,
    pub active_potion_count: u32,
    pub count_delta: i32,
    pub hp_delta: f32,
    pub mp_delta: f32,
    pub sp_delta: f32,
}

/// Normalize a sound path relative to `Data\Sound\` via `nvf_play::sfx::normalize_sound_path`.
pub fn normalize_sound_rel_path(raw: &str) -> String {
    nvf_play::sfx::normalize_sound_path(raw).unwrap_or_default()
}

/// Stage a consumed potion for `potion_consume_event` emission once `nvf_play::sfx` resolves its SFX.
pub fn stage_potion_consume(mut pending: PendingPotionConsume) {
    if !is_enabled() {
        return;
    }
    pending.sfx_path = normalize_sound_rel_path(&pending.sfx_path);
    if pending.sfx_path.is_empty() {
        emit_potion_consume_event(
            &pending.item_edid,
            pending.by_hotkey,
            true,
            false,
            pending.active_potion_count,
            pending.count_delta,
            pending.hp_delta,
            pending.mp_delta,
            pending.sp_delta,
            Some(false),
        );
        return;
    }
    if let Ok(mut q) = pending_potion_cell().lock() {
        if q.len() >= 16 {
            q.pop_front();
        }
        q.push_back(pending);
    }
}

/// Finalize any staged potion consume whose normalized SFX path matches `path` with the
/// real `nvf_play::sfx` playback outcome (`played`).
pub fn finalize_potion_consume_sfx_for_path(path: &str, played: bool) {
    if !is_enabled() {
        return;
    }
    let norm = normalize_sound_rel_path(path);
    let matched = pending_potion_cell().lock().ok().and_then(|mut q| {
        let idx = q.iter().position(|p| p.sfx_path == norm)?;
        q.remove(idx)
    });
    if let Some(p) = matched {
        emit_potion_consume_event(
            &p.item_edid,
            p.by_hotkey,
            true,
            false,
            p.active_potion_count,
            p.count_delta,
            p.hp_delta,
            p.mp_delta,
            p.sp_delta,
            Some(played),
        );
    }
}

/// Record whether a pending potion drink request originated from a hotkey (`true`) vs inventory click (`false`).
pub fn record_potion_drink_source(potion_id: fnv_sim::FormId, by_hotkey: bool) {
    if !is_enabled() {
        return;
    }
    if let Ok(mut map) = potion_source_cell().lock() {
        if map.len() >= 32 {
            map.clear();
        }
        map.insert(potion_id.0, by_hotkey);
    }
}

/// Consume the recorded hotkey provenance for `potion_id` (`false` when unset).
pub fn take_potion_drink_source(potion_id: fnv_sim::FormId) -> bool {
    if !is_enabled() {
        return false;
    }
    potion_source_cell()
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&potion_id.0))
        .unwrap_or(false)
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
///
/// Emits canonical top-level `"t"`, `"ts_ms"`, `"event"`, `"metrics"` AND merges any
/// object fields from `metrics` onto the top level (without overwriting reserved keys)
/// so both legacy `metrics.*` consumers and Wave 3 flat-field consumers parse cleanly.
pub fn format_line(t_secs: f64, event: &str, metrics: &serde_json::Value) -> String {
    let t = if t_secs.is_finite() && t_secs >= 0.0 {
        (t_secs * 1000.0).round() / 1000.0
    } else {
        0.0
    };
    let ts_ms = if t_secs.is_finite() && t_secs >= 0.0 {
        (t_secs * 1000.0).round() as u64
    } else {
        0
    };
    let mut obj = serde_json::Map::new();
    obj.insert("t".to_string(), serde_json::json!(t));
    obj.insert("ts_ms".to_string(), serde_json::json!(ts_ms));
    obj.insert("event".to_string(), serde_json::json!(event));
    obj.insert("metrics".to_string(), metrics.clone());
    if let Some(map) = metrics.as_object() {
        for (k, v) in map {
            if !matches!(k.as_str(), "t" | "ts_ms" | "event" | "metrics") {
                obj.insert(k.clone(), v.clone());
            }
        }
    }
    let payload = serde_json::Value::Object(obj);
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

/// Emit Hook #1 (`screen_state`) from title/pause/menu observers (legacy 3-arg signature).
pub fn emit_screen_state(screen: &str, new_game_auto_started: bool, map_delta_px: f32) {
    emit_screen_state_full(screen, new_game_auto_started, map_delta_px, "", false, false);
}

/// Emit D01 `screen_state` with full live cell & Continue button state.
pub fn emit_screen_state_full(
    screen: &str,
    new_game_auto_started: bool,
    map_delta_px: f32,
    cell_edid: &str,
    is_exterior: bool,
    continue_button_clickable: bool,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "screen_state",
        serde_json::json!({
            "screen": screen,
            "screen_state": screen,
            "new_game_auto_started": new_game_auto_started,
            "map_transform_delta_px": map_delta_px,
            "cell_edid": cell_edid,
            "is_exterior": is_exterior,
            "continue_button_clickable": continue_button_clickable,
        }),
    );
}

/// Emit D01 `menu_action` for title/pause menu interactions (`by_click` reflects real pointer provenance).
pub fn emit_menu_action(action: &str, by_click: bool, from_screen: &str, to_screen: &str) {
    if !is_enabled() {
        return;
    }
    emit(
        "menu_action",
        serde_json::json!({
            "action": action,
            "by_click": by_click,
            "from_screen": from_screen,
            "to_screen": to_screen,
        }),
    );
}

// ---- D02: Generic Head/Hair Mesh Metrics & `racemenu_head_state` ----------------

/// Deterministic 64-bit FNV-1a hash of quantized vertex positions (`1e-3` unit grid).
pub fn hash_vertices_fnv1a(verts: &[[f32; 3]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in verts {
        for &c in v {
            let q = if c.is_finite() { (c * 1000.0).round() as i32 } else { 0 };
            for b in q.to_le_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
    h
}

/// Compute `(height_width_ratio, depth_width_ratio)` from a head mesh's vertex positions
/// (Gamebryo coordinates: `X` width, `Y` depth, `Z` height). Returns `(0.0, 0.0)` if degenerate.
pub fn compute_head_aabb_ratios(verts: &[[f32; 3]]) -> (f32, f32) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    let mut count = 0usize;
    for v in verts {
        if v.iter().all(|c| c.is_finite()) {
            for k in 0..3 {
                min[k] = min[k].min(v[k]);
                max[k] = max[k].max(v[k]);
            }
            count += 1;
        }
    }
    if count < 3 {
        return (0.0, 0.0);
    }
    let dx = (max[0] - min[0]).abs();
    let dy = (max[1] - min[1]).abs();
    let dz = (max[2] - min[2]).abs();
    if dx <= 1e-4 {
        return (0.0, 0.0);
    }
    (dz / dx, dy / dx)
}

/// Measure hair-to-skull penetration fraction and attachment validity purely from
/// live head and hair vertex sets (generic AABB inner-core ellipsoid test).
pub fn compute_hair_skull_penetration(head_verts: &[[f32; 3]], hair_verts: &[[f32; 3]]) -> (f32, bool) {
    if head_verts.len() < 3 || hair_verts.is_empty() {
        return (0.0, false);
    }
    let mut hmin = [f32::INFINITY; 3];
    let mut hmax = [f32::NEG_INFINITY; 3];
    let mut valid_head = 0usize;
    for v in head_verts {
        if v.iter().all(|c| c.is_finite()) {
            for k in 0..3 {
                hmin[k] = hmin[k].min(v[k]);
                hmax[k] = hmax[k].max(v[k]);
            }
            valid_head += 1;
        }
    }
    if valid_head < 3 {
        return (0.0, false);
    }
    let center = [
        (hmin[0] + hmax[0]) * 0.5,
        (hmin[1] + hmax[1]) * 0.5,
        (hmin[2] + hmax[2]) * 0.5,
    ];
    let half = [
        ((hmax[0] - hmin[0]) * 0.5).max(1e-3),
        ((hmax[1] - hmin[1]) * 0.5).max(1e-3),
        ((hmax[2] - hmin[2]) * 0.5).max(1e-3),
    ];
    // Inner skull core (82% of head semi-axes) to avoid false positives on the surface seam.
    let core = [half[0] * 0.82, half[1] * 0.82, half[2] * 0.82];
    let mut inside = 0usize;
    let mut valid_hair = 0usize;
    let mut hair_sum = [0.0f64; 3];
    for v in hair_verts {
        if !v.iter().all(|c| c.is_finite()) {
            continue;
        }
        valid_hair += 1;
        for k in 0..3 {
            hair_sum[k] += f64::from(v[k]);
        }
        let nx = (v[0] - center[0]) / core[0];
        let ny = (v[1] - center[1]) / core[1];
        let nz = (v[2] - center[2]) / core[2];
        if nx * nx + ny * ny + nz * nz < 1.0 {
            inside += 1;
        }
    }
    if valid_hair == 0 {
        return (0.0, false);
    }
    let hair_centroid = [
        (hair_sum[0] / valid_hair as f64) as f32,
        (hair_sum[1] / valid_hair as f64) as f32,
        (hair_sum[2] / valid_hair as f64) as f32,
    ];
    let offset_dist = ((hair_centroid[0] - center[0]).powi(2)
        + (hair_centroid[1] - center[1]).powi(2)
        + (hair_centroid[2] - center[2]).powi(2))
    .sqrt();
    let max_span = half[0].max(half[1]).max(half[2]);
    let attach_valid = offset_dist <= max_span * 2.5;
    (inside as f32 / valid_hair as f32, attach_valid)
}

/// Root-mean-square Euclidean vertex delta between two matching vertex arrays.
pub fn compute_vertex_rms_delta(a: &[[f32; 3]], b: &[[f32; 3]]) -> f32 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 0.0;
    }
    let mut sum_sq = 0.0f64;
    let mut valid = 0usize;
    for i in 0..n {
        if a[i].iter().all(|c| c.is_finite()) && b[i].iter().all(|c| c.is_finite()) {
            let dx = f64::from(a[i][0] - b[i][0]);
            let dy = f64::from(a[i][1] - b[i][1]);
            let dz = f64::from(a[i][2] - b[i][2]);
            sum_sq += dx * dx + dy * dy + dz * dz;
            valid += 1;
        }
    }
    if valid == 0 {
        0.0
    } else {
        (sum_sq / valid as f64).sqrt() as f32
    }
}

/// Structured D02 `racemenu_head_state` payload.
#[derive(Debug, Clone)]
pub struct RacemenuHeadSample<'a> {
    pub race_edid: &'a str,
    pub female: bool,
    pub head_nif: &'a str,
    pub hair_nif: &'a str,
    pub head_vertex_hash: u64,
    pub facegen_preset_hash: u64,
    pub head_height_width_ratio: f32,
    pub head_depth_width_ratio: f32,
    pub hair_skull_penetration_fraction: f32,
    pub hair_attach_offset_valid: bool,
    pub slider_vertex_rms_delta: f32,
    pub playable_race_count: usize,
    pub committed: bool,
}

/// Emit D02 `racemenu_head_state`.
pub fn emit_racemenu_head_state(s: &RacemenuHeadSample<'_>) {
    if !is_enabled() {
        return;
    }
    emit(
        "racemenu_head_state",
        serde_json::json!({
            "race_edid": s.race_edid,
            "female": s.female,
            "head_nif": s.head_nif,
            "hair_nif": s.hair_nif,
            "head_vertex_hash": format!("{:016X}", s.head_vertex_hash),
            "facegen_preset_hash": format!("{:016X}", s.facegen_preset_hash),
            "head_height_width_ratio": s.head_height_width_ratio,
            "head_depth_width_ratio": s.head_depth_width_ratio,
            "hair_skull_penetration_fraction": s.hair_skull_penetration_fraction,
            "hair_attach_offset_valid": s.hair_attach_offset_valid,
            "slider_vertex_rms_delta": s.slider_vertex_rms_delta,
            "playable_race_count": s.playable_race_count,
            "committed": s.committed,
        }),
    );
}

// ---- D03: Audio Distance Attenuation -------------------------------------------

/// Emit D03 `audio_distance_sample` for spatialized voice attenuation.
pub fn emit_audio_distance_sample(speaker: fnv_sim::FormId, distance_units: f32, gain_linear: f32) {
    if !is_enabled() {
        return;
    }
    emit(
        "audio_distance_sample",
        serde_json::json!({
            "speaker_form_id": format!("{:08X}", speaker.0),
            "distance_units": distance_units,
            "gain_db": rms_to_dbfs(gain_linear),
        }),
    );
}

// ---- D04: Dynamic & Hinged Physics Props ---------------------------------------

/// Emit D04 `physics_prop_sample` for generic dynamic/hinged prop kinematics.
/// Optional constraint/floor measurements (`oscillation_duration_secs`, `anchor_detached`,
/// `tunneled_below_floor`) are omitted when not genuinely measured by the caller.
#[allow(clippy::too_many_arguments)]
pub fn emit_physics_prop_sample(
    ref_id: u32,
    base_edid: &str,
    angular_deg: f32,
    peak_angular_displacement_deg: f32,
    oscillation_duration_secs: Option<f32>,
    anchor_detached: Option<bool>,
    linear_displacement_units: f32,
    tunneled_below_floor: Option<bool>,
    is_swing_rig: bool,
) {
    if !is_enabled() {
        return;
    }
    let mut payload = serde_json::json!({
        "ref_id": format!("{ref_id:08X}"),
        "base_edid": base_edid,
        "is_swing_rig": is_swing_rig,
        "angular_deg": angular_deg,
        "peak_angular_displacement_deg": peak_angular_displacement_deg,
        "linear_displacement_units": linear_displacement_units,
    });
    if let Some(osc) = oscillation_duration_secs {
        payload["oscillation_duration_secs"] = serde_json::json!(osc);
    }
    if let Some(detached) = anchor_detached {
        payload["anchor_detached"] = serde_json::json!(detached);
    }
    if let Some(tunneled) = tunneled_below_floor {
        payload["tunneled_below_floor"] = serde_json::json!(tunneled);
    }
    emit("physics_prop_sample", payload);
}

/// Emit D04 `physics_prop_sample` with optional physics-grounded `floor_penetration_units`
/// (and derived `tunneled_below_floor = pen > 0.0`), omitting both when no floor plane
/// was sampled. Preserves `emit_physics_prop_sample`'s signature for external callers.
#[allow(clippy::too_many_arguments)]
pub fn emit_physics_prop_sample_with_floor_penetration(
    ref_id: u32,
    base_edid: &str,
    angular_deg: f32,
    peak_angular_displacement_deg: f32,
    oscillation_duration_secs: Option<f32>,
    anchor_detached: Option<bool>,
    linear_displacement_units: f32,
    floor_penetration_units: Option<f32>,
    is_swing_rig: bool,
) {
    if !is_enabled() {
        return;
    }
    let mut payload = serde_json::json!({
        "ref_id": format!("{ref_id:08X}"),
        "base_edid": base_edid,
        "is_swing_rig": is_swing_rig,
        "angular_deg": angular_deg,
        "peak_angular_displacement_deg": peak_angular_displacement_deg,
        "linear_displacement_units": linear_displacement_units,
    });
    if let Some(osc) = oscillation_duration_secs {
        payload["oscillation_duration_secs"] = serde_json::json!(osc);
    }
    if let Some(detached) = anchor_detached {
        payload["anchor_detached"] = serde_json::json!(detached);
    }
    if let Some(pen) = floor_penetration_units {
        payload["floor_penetration_units"] = serde_json::json!(pen);
        payload["tunneled_below_floor"] = serde_json::json!(pen > 0.0);
    }
    emit("physics_prop_sample", payload);
}

// ---- D05: AI Combat Strike -----------------------------------------------------

/// Session-scoped counter of AI unarmed melee punches observed by `emit_ai_combat_strike`,
/// cleared on `reset_telemetry_observers` so consecutive sessions stay isolated.
static UNARMED_PUNCH_EVENTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Pure helper computing the minimum 3D Euclidean separation between any pair of loaded
/// actors where at least one actor is in combat (`None` if fewer than 2 actors or none in combat).
pub fn compute_min_combat_actor_separation(actors: &[([f32; 3], bool)]) -> Option<f32> {
    let mut best: Option<f32> = None;
    for i in 0..actors.len() {
        let (pi, ci) = actors[i];
        for &(pj, cj) in &actors[(i + 1)..] {
            if !ci && !cj {
                continue;
            }
            let d = ((pi[0] - pj[0]).powi(2) + (pi[1] - pj[1]).powi(2) + (pi[2] - pj[2]).powi(2))
                .sqrt();
            if d.is_finite() {
                best = Some(best.map_or(d, |b| b.min(d)));
            }
        }
    }
    best
}

/// Emit D05 `ai_combat_strike` when an AI actor performs a melee strike.
pub fn emit_ai_combat_strike(attacker_edid: &str, unarmed: bool) {
    if !is_enabled() {
        return;
    }
    if unarmed {
        UNARMED_PUNCH_EVENTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    emit(
        "ai_combat_strike",
        serde_json::json!({
            "attacker_edid": attacker_edid,
            "unarmed": unarmed,
        }),
    );
}

// ---- D06: Crime, Bounty, Guard Detection & Arrest ------------------------------

/// Structured D06 `crime_telemetry` payload.
#[derive(Debug, Clone)]
pub struct CrimeTelemetry<'a> {
    pub kind: &'a str,
    pub guard_ref: Option<fnv_sim::FormId>,
    pub bounty: i32,
    pub bounty_delta: i32,
    pub gold_delta: i32,
    pub stolen_confiscated: bool,
    pub guard_alerted: bool,
    pub guard_in_combat: bool,
    pub guard_weapon_drawn: bool,
    pub arrest_options: u32,
    pub elapsed_secs: f32,
}

/// Emit D06 `crime_telemetry`.
pub fn emit_crime_telemetry(c: &CrimeTelemetry<'_>) {
    if !is_enabled() {
        return;
    }
    let mut payload = serde_json::json!({
        "kind": c.kind,
        "bounty": c.bounty,
        "bounty_delta": c.bounty_delta,
        "gold_delta": c.gold_delta,
        "stolen_confiscated": c.stolen_confiscated,
        "guard_alerted": c.guard_alerted,
        "guard_in_combat": c.guard_in_combat,
        "guard_weapon_drawn": c.guard_weapon_drawn,
        "arrest_options": c.arrest_options,
        "elapsed_secs": c.elapsed_secs,
    });
    if let Some(g) = c.guard_ref {
        payload["guard_ref"] = serde_json::json!(format!("{:08X}", g.0));
    }
    emit("crime_telemetry", payload);
}

// ---- D07: Live Weapon Pose, Bow Shot & Lodged Arrow ----------------------------

/// Structured D07 `weapon_pose_sample` read from live skeleton parent bone & transforms.
#[derive(Debug, Clone)]
pub struct WeaponPoseSample<'a> {
    pub perspective: &'a str,
    pub weapon_kind: &'a str,
    pub weapon_edid: &'a str,
    pub attach_bone: &'a str,
    pub in_hand: bool,
    pub upright_dot: f32,
    pub forward_dot: f32,
    pub aim_axis: [f32; 3],
    pub local_pos: [f32; 3],
    pub local_rot_quat: [f32; 4],
    pub equipped_armor_form_ids: Option<Vec<String>>,
}

/// Emit D07 `weapon_pose_sample` from real live skeleton parent bone & transform axes.
/// Omits `equipped_armor_form_ids` when player equipment is unavailable (`None`).
pub fn emit_weapon_pose_sample(s: &WeaponPoseSample<'_>) {
    if !is_enabled() {
        return;
    }
    let mut payload = serde_json::json!({
        "perspective": s.perspective,
        "weapon_kind": s.weapon_kind,
        "weapon_edid": s.weapon_edid,
        "attach_bone": s.attach_bone,
        "in_hand": s.in_hand,
        "upright_dot": s.upright_dot,
        "forward_dot": s.forward_dot,
        "aim_axis": s.aim_axis,
        "local_pos": s.local_pos,
        "local_rot_quat": s.local_rot_quat,
    });
    if let Some(ids) = &s.equipped_armor_form_ids {
        payload["equipped_armor_form_ids"] = serde_json::json!(ids);
    }
    emit("weapon_pose_sample", payload);
}

/// Emit D07 `bow_shot_event` on player bow release (`draw_anim_played` omitted when unconfirmed).
pub fn emit_bow_shot_event(
    draw_anim_played: Option<bool>,
    draw_fraction: f32,
    speed_units_per_sec: f32,
    damage: f32,
) {
    if !is_enabled() {
        return;
    }
    let mut payload = serde_json::json!({
        "draw_fraction": draw_fraction,
        "speed_units_per_sec": speed_units_per_sec,
        "damage": damage,
    });
    if let Some(played) = draw_anim_played {
        payload["draw_anim_played"] = serde_json::json!(played);
    }
    emit("bow_shot_event", payload);
}

/// Emit D07 `lodged_arrow_event` with exact arrow reference & ammo FormIDs and before/after counts.
#[allow(clippy::too_many_arguments)]
pub fn emit_lodged_arrow_event(
    arrow_ref_id: u32,
    ammo_form_id: u32,
    prompt_shown: bool,
    picked_up: bool,
    despawned: bool,
    arrow_count_before: i32,
    arrow_count_after: i32,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "lodged_arrow_event",
        serde_json::json!({
            "arrow_ref_id": format!("{arrow_ref_id:08X}"),
            "ammo_form_id": format!("{ammo_form_id:08X}"),
            "prompt_shown": prompt_shown,
            "lodged_arrow_prompt_shown": prompt_shown,
            "picked_up": picked_up,
            "despawned": despawned,
            "lodged_arrow_despawned": despawned,
            "arrow_count_before": arrow_count_before,
            "arrow_count_after": arrow_count_after,
            "arrow_count_delta_after_e": arrow_count_after - arrow_count_before,
            "arrow_count": arrow_count_after,
        }),
    );
}

// ---- D08: Magic Casts & Impacts ------------------------------------------------

/// Structured D08 `magic_cast_event` payload.
#[derive(Debug, Clone)]
pub struct MagicCastTelemetry<'a> {
    pub cast_id: u64,
    pub projectile_id: Option<u64>,
    pub caster: u32,
    pub spell_id: u32,
    pub spell_edid: Option<&'a str>,
    pub school: &'a str,
    pub magicka_cost: f32,
    pub projectile_speed: Option<f32>,
    pub duration_secs: f32,
    pub player_hp_delta: f32,
    pub active_shield_magnitude: f32,
    pub summon_spawned: bool,
    pub summon_spawn_distance_units: Option<f32>,
    pub light_effect_active: bool,
}

/// Emit D08 `magic_cast_event`.
pub fn emit_magic_cast_event(m: &MagicCastTelemetry<'_>) {
    if !is_enabled() {
        return;
    }
    emit(
        "magic_cast_event",
        serde_json::json!({
            "cast_id": m.cast_id,
            "projectile_id": m.projectile_id,
            "caster": format!("0x{:08X}", m.caster),
            "spell_id": format!("0x{:08X}", m.spell_id),
            "spell_edid": m.spell_edid,
            "school": m.school,
            "magicka_cost": m.magicka_cost,
            "projectile_speed": m.projectile_speed,
            "duration_secs": m.duration_secs,
            "player_hp_delta": m.player_hp_delta,
            "active_shield_magnitude": m.active_shield_magnitude,
            "summon_spawned": m.summon_spawned,
            "summon_spawn_distance_units": m.summon_spawn_distance_units,
            "light_effect_active": m.light_effect_active,
        }),
    );
}

/// Emit D08 `magic_summon_event` strictly after a confirmed [`crate::oblivion_magic::OblivionSummonSpawned`]
/// completion with the real observed world position and caster-to-summon Euclidean distance.
#[allow(clippy::too_many_arguments)]
pub fn emit_magic_summon_event(
    cast_id: Option<u64>,
    caster: u32,
    spell_id: u32,
    spell_edid: Option<&str>,
    creature_id: u32,
    summon_ref: Option<u32>,
    spawn_pos: [f32; 3],
    summon_spawn_distance_units: Option<f32>,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "magic_summon_event",
        serde_json::json!({
            "cast_id": cast_id,
            "caster": format!("0x{caster:08X}"),
            "spell_id": format!("0x{spell_id:08X}"),
            "spell_edid": spell_edid,
            "creature_id": format!("0x{creature_id:08X}"),
            "summon_ref": summon_ref.map(|r| format!("0x{r:08X}")),
            "summon_spawned": true,
            "summon_spawn_distance_units": summon_spawn_distance_units,
            "spawn_pos": spawn_pos,
        }),
    );
}

/// Per-projectile flight timestamp, speed, and originating `cast_id` tracker keyed strictly
/// by monotonic `projectile_id` so overlapping casts of the same spell never conflate flight
/// times or cast correlation. Consumes entries on impact and prunes entries older than
/// `MAX_FLIGHT_AGE_SECS`.
#[derive(Default)]
pub struct ProjectileFlightTracker {
    launches: HashMap<u64, (f64, f32, Option<u64>)>,
}

impl ProjectileFlightTracker {
    /// Maximum age (seconds) before an abandoned in-flight launch timestamp is pruned.
    pub const MAX_FLIGHT_AGE_SECS: f64 = 30.0;

    pub fn record_launch(&mut self, projectile_id: u64, now: f64, speed: f32) {
        self.record_launch_with_cast(projectile_id, now, speed, None);
    }

    pub fn record_launch_with_cast(
        &mut self,
        projectile_id: u64,
        now: f64,
        speed: f32,
        cast_id: Option<u64>,
    ) {
        self.prune_expired(now);
        self.launches.insert(projectile_id, (now, speed, cast_id));
    }

    pub fn prune_expired(&mut self, now: f64) {
        self.launches
            .retain(|_, (t0, _, _)| now - *t0 <= Self::MAX_FLIGHT_AGE_SECS);
    }

    /// Consume the launch record for `projectile_id` on impact, returning
    /// `Some((flight_secs, launch_speed))` if present and unexpired, or `None` otherwise.
    pub fn take_on_impact(&mut self, projectile_id: u64, now: f64) -> Option<(f32, f32)> {
        self.take_on_impact_with_cast(projectile_id, now)
            .map(|(t, spd, _)| (t, spd))
    }

    /// Consume the launch record for `projectile_id` on impact, returning
    /// `Some((flight_secs, launch_speed, cast_id))` if present and unexpired, or `None` otherwise.
    pub fn take_on_impact_with_cast(
        &mut self,
        projectile_id: u64,
        now: f64,
    ) -> Option<(f32, f32, Option<u64>)> {
        self.prune_expired(now);
        let (t0, speed, cast_id) = self.launches.remove(&projectile_id)?;
        Some(((now - t0).max(0.0) as f32, speed, cast_id))
    }

    pub fn len(&self) -> usize {
        self.launches.len()
    }

    pub fn is_empty(&self) -> bool {
        self.launches.is_empty()
    }
}

/// Emit D08 `magic_impact_event` (omits `t_impact_secs` and `projectile_speed` when no matching launch exists).
#[allow(clippy::too_many_arguments)]
pub fn emit_magic_impact_event(
    cast_id: Option<u64>,
    projectile_id: Option<u64>,
    caster: u32,
    spell_id: u32,
    spell_edid: Option<&str>,
    t_impact_secs: Option<f32>,
    target_hp_delta: f32,
    projectile_speed: Option<f32>,
) {
    if !is_enabled() {
        return;
    }
    let mut payload = serde_json::json!({
        "cast_id": cast_id,
        "projectile_id": projectile_id,
        "caster": format!("0x{caster:08X}"),
        "spell_id": format!("0x{spell_id:08X}"),
        "spell_edid": spell_edid,
        "target_hp_delta": target_hp_delta,
    });
    if let (Some(spd), Some(obj)) = (projectile_speed, payload.as_object_mut()) {
        obj.insert("projectile_speed".to_string(), serde_json::json!(spd));
    }
    if let (Some(t), Some(obj)) = (t_impact_secs, payload.as_object_mut()) {
        obj.insert("t_impact_secs".to_string(), serde_json::json!(t));
    }
    emit("magic_impact_event", payload);
}

// ---- D09: Potions, Inventory & Crafting ----------------------------------------

/// Emit D09 `potion_consume_event` (`drink_sfx_played` comes strictly from the audio consumer).
#[allow(clippy::too_many_arguments)]
pub fn emit_potion_consume_event(
    item_edid: &str,
    by_hotkey: bool,
    consumed: bool,
    blocked_by_cap: bool,
    active_potion_count: u32,
    count_delta: i32,
    hp_delta: f32,
    mp_delta: f32,
    sp_delta: f32,
    drink_sfx_played: Option<bool>,
) {
    if !is_enabled() {
        return;
    }
    let mut payload = serde_json::json!({
        "item_edid": item_edid,
        "by_hotkey": by_hotkey,
        "consumed": consumed,
        "blocked_by_cap": blocked_by_cap,
        "fifth_potion_blocked": blocked_by_cap,
        "refused_at_max_4": blocked_by_cap,
        "active_potion_count": active_potion_count,
        "active_potions_count": active_potion_count,
        "count_delta": count_delta,
        "hp_delta": hp_delta,
        "mp_delta": mp_delta,
        "sp_delta": sp_delta,
    });
    if let Some(sfx) = drink_sfx_played {
        payload["drink_sfx_played"] = serde_json::json!(sfx);
    }
    emit("potion_consume_event", payload);
}

/// Emit D09 `inventory_action_event` (`equip|unequip|drop|take`) with exact item/ref IDs and counts.
#[allow(clippy::too_many_arguments)]
pub fn emit_inventory_action_event(
    action: &str,
    item_form_id: u32,
    world_ref_id: Option<u32>,
    succeeded: bool,
    world_ref_spawned: bool,
    count_before: i32,
    count_after: i32,
) {
    if !is_enabled() {
        return;
    }
    let mut payload = serde_json::json!({
        "action": action,
        "item_form_id": format!("{item_form_id:08X}"),
        "succeeded": succeeded,
        "world_ref_spawned": world_ref_spawned,
        "count_before": count_before,
        "count_after": count_after,
        "item_count": count_after,
    });
    if let Some(wr) = world_ref_id {
        payload["world_ref_id"] = serde_json::json!(format!("{wr:08X}"));
    }
    emit("inventory_action_event", payload);
}

/// Emit D09 `craft_action_event` (`alchemy|repair|lockpick|enchant|spellmake`).
#[allow(clippy::too_many_arguments)]
pub fn emit_craft_action_event(
    kind: &str,
    ingredients_delta: i32,
    potions_delta: i32,
    condition_delta: f32,
    sfx_played: bool,
    lock_unlocked: bool,
    soul_gem_delta: i32,
    custom_spell_learned: bool,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "craft_action_event",
        serde_json::json!({
            "kind": kind,
            "ingredients_delta": ingredients_delta,
            "potions_delta": potions_delta,
            "condition_delta": condition_delta,
            "sfx_played": sfx_played,
            "lock_unlocked": lock_unlocked,
            "soul_gem_delta": soul_gem_delta,
            "custom_spell_learned": custom_spell_learned,
        }),
    );
}

// ---- D11: Console `coc`/`cow` & Fast Travel ------------------------------------

/// Compute signed ground clearance (`player_z - ground_hit_z`) and void-fall detection.
/// Never applies `abs()` and never substitutes a destination Z when player or ground hit is absent.
pub fn compute_signed_ground_clearance(
    player_z: Option<f32>,
    ground_hit_z: Option<f32>,
) -> (Option<f32>, bool) {
    let Some(pz) = player_z else {
        return (None, false);
    };
    if !pz.is_finite() || pz < -50_000.0 {
        return (None, true);
    }
    match ground_hit_z.filter(|hz| hz.is_finite()) {
        Some(hz) => {
            let signed = pz - hz;
            (Some(signed), signed < -64.0)
        }
        None => (None, false),
    }
}

/// Emit D11 `cell_teleport_event` (`coc` / `cow`). Omits `ground_clearance_units` when unavailable.
#[allow(clippy::too_many_arguments)]
pub fn emit_cell_teleport_event(
    command: &str,
    requested: &str,
    resolved: bool,
    cell_form_id: u32,
    cell_edid: &str,
    is_exterior: bool,
    ground_clearance_units: Option<f32>,
    void_fall_detected: bool,
) {
    if !is_enabled() {
        return;
    }
    let mut payload = serde_json::json!({
        "command": command,
        "requested": requested,
        "resolved": resolved,
        "cell_form_id": format!("{cell_form_id:08X}"),
        "cell_edid": cell_edid,
        "is_exterior": is_exterior,
        "void_fall_detected": void_fall_detected,
    });
    if let Some(c) = ground_clearance_units {
        payload["ground_clearance_units"] = serde_json::json!(c);
    }
    emit("cell_teleport_event", payload);
}

/// Emit D11 `fast_travel_event` (omits `game_hours_advanced` when clock advance failed/`None`).
pub fn emit_fast_travel_event(
    arrived: bool,
    game_hours_advanced: Option<f32>,
    dest_cell_edid: &str,
) {
    if !is_enabled() {
        return;
    }
    let mut payload = serde_json::json!({
        "arrived": arrived,
        "fast_travel_arrived": arrived,
        "dest_cell_edid": dest_cell_edid,
    });
    if let Some(hours) = game_hours_advanced {
        payload["game_hours_advanced"] = serde_json::json!(hours);
    }
    emit("fast_travel_event", payload);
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

/// Emit Hook #1 (`options_state`) with live in-memory runtime tweak flags (`B16`).
/// Disk-persisted INI values are emitted exclusively on `options_persisted`.
pub fn emit_options_state(
    runtime_show_first_person_body: bool,
    runtime_oblivion_nav_mode: &str,
    first_person_torso_visible: bool,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "options_state",
        serde_json::json!({
            "runtime_show_first_person_body": runtime_show_first_person_body,
            "runtime_oblivion_nav_mode": runtime_oblivion_nav_mode,
            "first_person_torso_visible": first_person_torso_visible,
        }),
    );
}

/// Build the D01 `options_persisted` payload strictly from disk-persisted INI values,
/// omitting `first_person_torso_visible` whenever live torso visibility is unobserved (`None`).
pub fn build_options_persisted_payload(
    ini_show_first_person_body: Option<bool>,
    ini_oblivion_nav_mode: Option<&str>,
    first_person_torso_visible: Option<bool>,
) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    if let Some(v) = ini_show_first_person_body {
        obj.insert("ini_show_first_person_body".into(), serde_json::json!(v));
    }
    if let Some(m) = ini_oblivion_nav_mode {
        obj.insert("ini_oblivion_nav_mode".into(), serde_json::json!(m));
    }
    if let Some(vis) = first_person_torso_visible {
        obj.insert("first_person_torso_visible".into(), serde_json::json!(vis));
    }
    serde_json::Value::Object(obj)
}

/// Emit D01 `options_persisted` strictly from disk-persisted INI values, omitting
/// `first_person_torso_visible` when `None` (no live player body observed).
pub fn emit_options_persisted_opt(
    ini_show_first_person_body: Option<bool>,
    ini_oblivion_nav_mode: Option<&str>,
    first_person_torso_visible: Option<bool>,
) {
    if !is_enabled() {
        return;
    }
    emit(
        "options_persisted",
        build_options_persisted_payload(
            ini_show_first_person_body,
            ini_oblivion_nav_mode,
            first_person_torso_visible,
        ),
    );
}

/// Emit D01 `options_persisted` strictly from disk-persisted INI values and live 1P torso visibility (`B16`).
pub fn emit_options_persisted(
    ini_show_first_person_body: Option<bool>,
    ini_oblivion_nav_mode: Option<&str>,
    first_person_torso_visible: bool,
) {
    emit_options_persisted_opt(
        ini_show_first_person_body,
        ini_oblivion_nav_mode,
        Some(first_person_torso_visible),
    );
}

/// Classify the active top-level screen state, prioritizing active loading screens
/// (`"loading"`) so `"gameplay"` is emitted ONLY when real input is unblocked,
/// classifying active intro playback (`"intro"`) ahead of `"pause"`, and prioritizing
/// the in-game console overlay (`"console"`) ahead of `"inventory_menu"`.
#[allow(clippy::too_many_arguments)]
pub fn classify_screen_state(
    options_now: bool,
    load_now: bool,
    menu_open: bool,
    chargen_open: bool,
    intro_playing: bool,
    paused: bool,
    console_open: bool,
    play_is_menu: bool,
    loading_active: bool,
) -> &'static str {
    if loading_active {
        "loading"
    } else if options_now {
        "options"
    } else if load_now {
        "load"
    } else if menu_open {
        "title_menu"
    } else if chargen_open {
        "race_menu"
    } else if intro_playing {
        "intro"
    } else if paused {
        "pause"
    } else if console_open {
        "console"
    } else if play_is_menu {
        "inventory_menu"
    } else {
        "gameplay"
    }
}

/// Resolve the exterior `CELL` FormID at `feet` from a worldspace grid map, returning
/// `None` when the grid cell cannot be independently observed (never substituting a requested ID).
pub fn resolve_exterior_cell_form_id(
    grid: &std::collections::BTreeMap<(i32, i32), u32>,
    feet: [f32; 3],
) -> Option<u32> {
    let gx = (feet[0] / fnv_world::CELL_SIZE).floor() as i32;
    let gy = (feet[1] / fnv_world::CELL_SIZE).floor() as i32;
    grid.get(&(gx, gy)).copied()
}

/// Resolve the independently observed loaded `CELL` FormID (interior or exterior grid cell),
/// returning `None` when unavailable (never falling back to a requested ID or `WRLD` FormID).
fn resolve_destination_cell_form_id(
    pw: Option<&nvf_play::PlayWorld>,
    loc: Option<&nvf_play::Location>,
    player: Option<&nvf_play::player::Player>,
    is_exterior: bool,
) -> Option<u32> {
    let loc = loc?;
    if !is_exterior {
        return loc.interior;
    }
    let pw = pw?;
    let p = player?;
    let ws = pw.0.index.worldspaces.get(&loc.world)?;
    resolve_exterior_cell_form_id(&ws.grid, p.feet)
}

/// Settlement outcome for a pending `coc`/`cow` console teleport observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeleportSettleState {
    Waiting,
    Arrived,
    TimedOut,
}

/// Evaluates whether a pending `coc`/`cow` teleport has genuinely arrived at its requested
/// destination (with live location/player/physics present, exact exterior grid cell when
/// exterior, and an independently observed loaded `CELL` FormID), is still waiting, or timed out.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_teleport_settle(
    is_loading: bool,
    has_location_player_phys: bool,
    rec_is_exterior: bool,
    rec_cell_form_id: u32,
    expected_world: Option<u32>,
    target_grid: Option<(i32, i32)>,
    origin_interior: Option<u32>,
    origin_world: u32,
    origin_feet: [f32; 3],
    cur_interior: Option<u32>,
    cur_world: u32,
    cur_feet: [f32; 3],
    observed_cell_form_id: Option<u32>,
    frames_waited: u32,
) -> TeleportSettleState {
    if is_loading {
        return TeleportSettleState::Waiting;
    }
    if !has_location_player_phys {
        return if frames_waited >= 120 {
            TeleportSettleState::TimedOut
        } else {
            TeleportSettleState::Waiting
        };
    }
    let dest_matches = if rec_is_exterior {
        let observed_grid = fnv_world::cell_of(cur_feet[0], cur_feet[1]);
        let world_matches = expected_world.is_none_or(|w| cur_world == w);
        let grid_matches = target_grid.is_some_and(|g| g == observed_grid);
        let cell_matches =
            observed_cell_form_id.is_some_and(|cid| rec_cell_form_id == 0 || cid == rec_cell_form_id);
        cur_interior.is_none() && world_matches && grid_matches && cell_matches
    } else {
        observed_cell_form_id == Some(rec_cell_form_id) && cur_interior == Some(rec_cell_form_id)
    };
    let loc_changed = cur_interior != origin_interior || cur_world != origin_world;
    let moved = (cur_feet[0] - origin_feet[0]).hypot(cur_feet[1] - origin_feet[1]) > 16.0
        || (cur_feet[2] - origin_feet[2]).abs() > 16.0;
    if dest_matches && (loc_changed || moved) {
        TeleportSettleState::Arrived
    } else if frames_waited >= 120 {
        TeleportSettleState::TimedOut
    } else {
        TeleportSettleState::Waiting
    }
}

/// Generically resolve a winning TES4 `LVLC` leveled creature list (including nested `LVLC`
/// chains up to depth 16) to a concrete winning `CREA` or `NPC_` FormID using `player_level`,
/// `LVLD` `chance_none`, `LVLF` flags, and a deterministic per-reference seed preserving
/// placement identity. Returns `None` when the list is absent, deleted, empty, cyclic, or
/// rolls `chance_none` (no spawn).
pub fn resolve_oblivion_lvlc_to_crea(
    lo: &fnv_esm::LoadOrder<'_>,
    base: fnv_sim::FormId,
    ref_id: fnv_sim::FormId,
    player_level: u16,
) -> Option<fnv_sim::FormId> {
    let mut current = base;
    let mut visited = std::collections::HashSet::new();
    for depth in 0..16u32 {
        let def_entry = lo.index.get(&current.0)?.last()?;
        let pi = def_entry.plugin as usize;
        let rec = lo.records[pi][def_entry.ordinal as usize];
        if rec.header.flags & fnv_esm::raw::record_flags::DELETED != 0 {
            return None;
        }
        match &rec.header.sig {
            b"CREA" | b"NPC_" => return Some(current),
            b"LVLC" => {
                if !visited.insert(current) {
                    return None;
                }
                let def = fnv_oblivion::living_world::decode_leveled_list_with_plugin_index(
                    rec,
                    Some(lo),
                    Some(pi),
                )?;
                let seed = u64::from(ref_id.0)
                    ^ (u64::from(depth).wrapping_mul(0x9E37_79B9_7F4A_7C15));
                let picks = fnv_oblivion::living_world::resolve_leveled_list(
                    &def,
                    player_level.max(1),
                    seed,
                );
                let &(next_id, _) = picks.first()?;
                current = next_id;
            }
            _ => return None,
        }
    }
    None
}

/// Resolve canonical winning species `EDID` for a creature/LVLC base FormID, preferring
/// `forms_edid` -> `LoadOrder` `EDID`, and falling back to hex FormID only if `EDID` is absent.
pub fn canonical_species_edid(
    lo: &fnv_esm::LoadOrder<'_>,
    forms_edid: Option<&str>,
    base_id: fnv_sim::FormId,
) -> String {
    if let Some(edid) = forms_edid.filter(|s| !s.is_empty()) {
        return edid.to_string();
    }
    let from_lo = actor_edid_from_load_order(lo, base_id.0);
    if !from_lo.is_empty() {
        return from_lo;
    }
    format!("{:08X}", base_id.0)
}

/// Resolve the winning creature/actor display name (`FULL` subrecord) from the active
/// `LoadOrder` for D10 ecology census `species_distribution`, falling back to winning
/// `EDID` (`LoadOrder` or `forms_edid`) when `FULL` is absent/empty, and only to 8-char
/// hex FormID if neither exists. Completely record-driven with zero hardcoded species tables.
pub fn species_display_name(
    lo: &fnv_esm::LoadOrder<'_>,
    forms_edid: Option<&str>,
    base_id: fnv_sim::FormId,
) -> String {
    if let Some(def) = lo.index.get(&base_id.0).and_then(|defs| defs.last()) {
        let rec = lo.records[def.plugin as usize][def.ordinal as usize];
        if (&rec.header.sig == b"CREA" || &rec.header.sig == b"NPC_")
            && rec.header.flags & fnv_esm::raw::record_flags::DELETED == 0
        {
            if let Ok(subs) = rec.subrecords() {
                if let Some(full) = subs
                    .iter()
                    .find(|s| &s.sig == b"FULL")
                    .map(|s| {
                        let end = s.data.iter().position(|&b| b == 0).unwrap_or(s.data.len());
                        String::from_utf8_lossy(&s.data[..end]).trim().to_string()
                    })
                    .filter(|s| !s.is_empty())
                {
                    return full;
                }
                if let Some(edid) = subs
                    .iter()
                    .find(|s| &s.sig == b"EDID")
                    .map(|s| {
                        let end = s.data.iter().position(|&b| b == 0).unwrap_or(s.data.len());
                        String::from_utf8_lossy(&s.data[..end]).trim().to_string()
                    })
                    .filter(|s| !s.is_empty())
                {
                    return edid;
                }
            }
        }
    }
    if let Some(edid) = forms_edid.map(str::trim).filter(|s| !s.is_empty()) {
        return edid.to_string();
    }
    format!("{:08X}", base_id.0)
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

/// Reads the winning non-deleted `QUST` record's canonical `EDID` subrecord (`""` when absent).
pub fn quest_edid_from_load_order(lo: &fnv_esm::LoadOrder<'_>, form_id: u32) -> String {
    let Some(def) = lo.index.get(&form_id).and_then(|defs| defs.last()) else {
        return String::new();
    };
    let rec = lo.records[def.plugin as usize][def.ordinal as usize];
    if &rec.header.sig != b"QUST"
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

/// Resolves the canonical EDID of the player's current cell (interior or exterior) from `PlayWorld`.
fn cell_edid_from_location(
    pw: Option<&nvf_play::PlayWorld>,
    loc: Option<&nvf_play::Location>,
    player: Option<&nvf_play::player::Player>,
) -> String {
    let (Some(pw), Some(loc)) = (pw, loc) else {
        return String::new();
    };
    if let Some(cid) = loc.interior {
        return pw
            .0
            .index
            .cells
            .get(&cid)
            .and_then(|c| c.edid.clone())
            .unwrap_or_default();
    }
    if let (Some(ws), Some(p)) = (pw.0.index.worldspaces.get(&loc.world), player) {
        let gx = (p.feet[0] / fnv_world::CELL_SIZE).floor() as i32;
        let gy = (p.feet[1] / fnv_world::CELL_SIZE).floor() as i32;
        if let Some(cid) = ws.grid.get(&(gx, gy)) {
            if let Some(edid) = pw.0.index.cells.get(cid).and_then(|c| c.edid.clone()) {
                return edid;
            }
        }
        if let Some(edid) = ws.edid.clone() {
            return edid;
        }
    }
    String::new()
}

/// Reads the live `GameHour` global from the script runtime if available.
fn current_game_hour(script: Option<&nvf_play::script::ScriptState>) -> f32 {
    let Some(rt) = script.and_then(|s| s.rt.as_ref()) else {
        return 0.0;
    };
    if let Some((gid, default_val)) = rt.game.world.forms.global_by_edid("GameHour") {
        rt.game.world.global(gid).ok().unwrap_or(default_val)
    } else {
        0.0
    }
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

/// Compute time-weighted lip-sync active fraction (`active_secs / total_secs`), returning
/// `None` when no playback duration has elapsed yet (never snapping to an instantaneous 0/1).
pub fn time_weighted_lip_fraction(active_secs: f32, total_secs: f32) -> Option<f32> {
    if !total_secs.is_finite() || total_secs <= 0.0 || !active_secs.is_finite() {
        return None;
    }
    Some((active_secs / total_secs).clamp(0.0, 1.0))
}

/// Pure builder for an atomic, speaker-attributed `dialogue_voice_sample` payload binding
/// the speaker's canonical FormID/EDID, INFO line, response index, clip path, playback start,
/// exact-playback lip state, time-weighted lip fraction (omitted when unavailable), and
/// exact `(speaker, info, path)` PCM statistics.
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
    lip_active_fraction: Option<f32>,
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
    });
    if let Some(frac) = lip_active_fraction {
        payload["lip_sync_active_fraction"] = serde_json::json!(frac);
    }
    if let Some(stats) = pcm {
        let total_samples = stats.frame_count.saturating_mul(usize::from(stats.channels.max(1)));
        let clip_frac = if total_samples > 0 {
            stats.clip_count as f64 / total_samples as f64
        } else {
            0.0
        };
        payload["rms"] = serde_json::json!(stats.rms);
        payload["pcm_rms_dbfs"] = serde_json::json!(rms_to_dbfs(stats.rms));
        payload["clip_duration_secs"] = serde_json::json!(stats.duration_secs);
        payload["pcm_sample_rate_hz"] = serde_json::json!(stats.sample_rate);
        payload["pcm_clipping_fraction"] = serde_json::json!(clip_frac);
        payload["pcm_nan_samples"] = serde_json::json!(stats.non_finite_count);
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

/// Monotonic session generation incremented whenever a save/load/new-game session reset occurs.
static TELEMETRY_SESSION_EPOCH: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

/// Returns the current telemetry session epoch.
fn current_telemetry_session_epoch() -> u64 {
    TELEMETRY_SESSION_EPOCH.load(std::sync::atomic::Ordering::Acquire)
}

/// Durable cross-system queue capturing [`nvf_play::combat::BlockedBlow`] entries at the exact
/// `std::mem::take(&mut combat.blocked_blows)` drain boundary in `npc_combat.rs`, ensuring
/// consecutive equal-length batches are never lost regardless of ECS system ordering.
static DRAINED_BLOCKED_BLOWS: Mutex<Vec<nvf_play::combat::BlockedBlow>> = Mutex::new(Vec::new());

/// Records drained [`nvf_play::combat::BlockedBlow`] entries immediately at the drain boundary.
/// No-op when telemetry is disabled or `blows` is empty.
pub fn record_drained_blocked_blows(blows: &[nvf_play::combat::BlockedBlow]) {
    if !is_enabled() || blows.is_empty() {
        return;
    }
    if let Ok(mut q) = DRAINED_BLOCKED_BLOWS.lock() {
        q.extend_from_slice(blows);
    }
}

fn take_drained_blocked_blows() -> Vec<nvf_play::combat::BlockedBlow> {
    DRAINED_BLOCKED_BLOWS
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}

/// Durable cross-system queue capturing confirmed witnessed crimes reported directly by
/// Oblivion subsystems outside `nvf_play::crime` (e.g., witnessed horse theft in `world.rs`).
type ConfirmedWitnessedCrime = (&'static str, Option<fnv_sim::FormId>, Vec<fnv_sim::FormId>);
static CONFIRMED_WITNESSED_CRIMES: Mutex<Vec<ConfirmedWitnessedCrime>> =
    Mutex::new(Vec::new());

/// Records a confirmed witnessed crime (only when `witnesses` is non-empty).
pub fn record_confirmed_witnessed_crime(
    kind: &'static str,
    victim: Option<fnv_sim::FormId>,
    witnesses: &[fnv_sim::FormId],
) {
    if !is_enabled() || witnesses.is_empty() {
        return;
    }
    if let Ok(mut q) = CONFIRMED_WITNESSED_CRIMES.lock() {
        q.push((kind, victim, witnesses.to_vec()));
    }
}

fn take_confirmed_witnessed_crimes() -> Vec<ConfirmedWitnessedCrime> {
    CONFIRMED_WITNESSED_CRIMES
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}

/// Snapshot of `travel::Pending::last_completed().seq` captured synchronously at the last
/// save/reload reset boundary so retained arrival records are never re-emitted in the new
/// session while brand-new Session 1 or Session 2 trips (even on frame 0) still emit cleanly.
static TELEMETRY_FT_RESET_SEQ: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Save/load/new-game session reset hook registered via [`nvf_play::save::add_reset_hook`]:
/// advances the session epoch, snapshots any retained `travel::Pending` arrival sequence,
/// and clears cross-session telemetry queues so all observers re-baseline cleanly without
/// emitting spurious transitions or suppressing real events.
pub fn reset_telemetry_observers(world: &mut bevy::prelude::World) {
    let retained_ft_seq = world
        .get_resource::<nvf_play::pipboy::data::travel::Pending>()
        .and_then(|p| p.last_completed())
        .map_or(0, |r| r.seq);
    TELEMETRY_FT_RESET_SEQ.store(retained_ft_seq, std::sync::atomic::Ordering::Release);
    TELEMETRY_SESSION_EPOCH.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    UNARMED_PUNCH_EVENTS.store(0, std::sync::atomic::Ordering::Release);
    if let Ok(mut q) = DRAINED_BLOCKED_BLOWS.lock() {
        q.clear();
    }
    if let Ok(mut q) = CONFIRMED_WITNESSED_CRIMES.lock() {
        q.clear();
    }
    clear_resisted_arrest_guards();
}

/// Register the zero-overhead read-only Oblivion telemetry observer systems and voice PCM tap.
pub fn install(app: &mut bevy::prelude::App) {
    use bevy::prelude::*;
    nvf_play::voice::set_voice_pcm_tap(Some(on_voice_pcm_decoded_for_speaker));
    nvf_play::sfx::set_sound_path_tap(Some(finalize_potion_consume_sfx_for_path));
    nvf_play::save::add_reset_hook(app, reset_telemetry_observers);
    app.add_systems(
        Update,
        (
            observe_screen_and_options,
            observe_racemenu_and_audio,
            observe_actors_and_ecology,
            observe_combat_and_spells,
            observe_block_telemetry,
            observe_inventory_actions,
            observe_crime_and_travel,
            observe_dynamic_clutter_props,
        )
            .run_if(is_enabled)
            .run_if(nvf_assets::data::oblivion_game),
    );
}

#[derive(Default)]
struct ScreenOptionsLocal {
    last_screen: Option<&'static str>,
    last_cell: Option<u32>,
    last_menu_action_seq: u64,
    title_seen: bool,
    options_from_title: bool,
    last_persisted_ini: Option<(Option<bool>, Option<&'static str>)>,
    ini_poll_accum: f32,
    last_obl_options_open: bool,
}

/// Telemetry exterior sampling radius in game units (`10_240.0` = `2.5` exterior cell
/// widths at `4096.0` u/cell around the player in the current exterior worldspace),
/// summarizing local exterior creature spawns without pulling in distant worldspaces
/// or interior cells.
const EXTERIOR_ECOLOGY_CENSUS_RADIUS_UNITS: f32 = 10_240.0;

/// Cumulative per-worldspace exterior ecology route census: retains unique observed
/// `CREA`/`LVLC` reference FormIDs across multi-cell exterior routes in the active
/// worldspace, resetting cleanly whenever the player enters an interior, changes
/// exterior worldspace, or starts a new session.
#[derive(Default)]
struct ExteriorEcologyRouteCensus {
    session_epoch: u64,
    world: Option<fnv_sim::FormId>,
    observed: HashMap<fnv_sim::FormId, (String, f32)>,
}

impl ExteriorEcologyRouteCensus {
    fn reset(&mut self) {
        self.world = None;
        self.observed.clear();
    }

    fn begin_world(&mut self, current_world: fnv_sim::FormId) {
        if self.world != Some(current_world) {
            self.world = Some(current_world);
            self.observed.clear();
        }
    }

    /// Synchronizes session epoch and active exterior worldspace on every frame (before any
    /// sampling throttle) so rapid `WorldA -> WorldB -> WorldA`, interior round-trips, or
    /// same-world session restarts immediately reset prior route observations.
    fn sync_frame(&mut self, session_epoch: u64, current_world: Option<fnv_sim::FormId>) {
        if self.session_epoch != session_epoch {
            self.session_epoch = session_epoch;
            self.reset();
        }
        match current_world {
            Some(w) => self.begin_world(w),
            None => self.reset(),
        }
    }

    fn record(&mut self, ref_id: fnv_sim::FormId, species: String, dist: f32) {
        self.observed
            .entry(ref_id)
            .and_modify(|(sp, best_d)| {
                *sp = species.clone();
                if dist < *best_d {
                    *best_d = dist;
                }
            })
            .or_insert((species, dist));
    }

    fn summary(&self) -> (usize, f64, std::collections::BTreeMap<String, usize>) {
        let count = self.observed.len();
        let mut dist_sum = 0.0f64;
        let mut species: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        for (sp, d) in self.observed.values() {
            dist_sum += f64::from(*d);
            *species.entry(sp.clone()).or_insert(0) += 1;
        }
        let mean_dist = if count > 0 { dist_sum / count as f64 } else { 0.0 };
        (count, mean_dist, species)
    }
}

/// Returns `true` iff `actor_cell` belongs to exterior worldspace `current_world`
/// (either a grid cell in `cell_world` or the worldspace's persistent cell), strictly
/// excluding interior cells, sibling worldspaces, and unplaced (`None`) cells.
fn actor_in_exterior_worldspace(
    actor_cell: Option<fnv_sim::FormId>,
    current_world: fnv_sim::FormId,
    cell_world: &HashMap<fnv_sim::FormId, fnv_sim::FormId>,
    world_persistent: &HashMap<fnv_sim::FormId, fnv_sim::FormId>,
) -> bool {
    let Some(cell) = actor_cell else {
        return false;
    };
    cell_world.get(&cell) == Some(&current_world)
        || world_persistent.get(&current_world) == Some(&cell)
}

/// Reads disk-persisted `[Settings] first-person-body` and `[Oblivion] oblivion_nav_mode`
/// strictly from `path` (never fabricating from runtime RAM state) and emits
/// `options_persisted` when at least one disk key exists and the pair changed since
/// `last_sig`. Returns `true` iff an event was emitted.
fn poll_and_emit_disk_options_persisted(
    path: &std::path::Path,
    last_sig: &mut Option<(Option<bool>, Option<&'static str>)>,
) -> bool {
    let ini_1p = crate::nav::load_persisted_bool_setting(
        path,
        nvf_play::settings::SECTION,
        "first-person-body",
    );
    let ini_nav = crate::nav::load_persisted_nav_mode(path).map(|m| m.cli_name());
    if ini_1p.is_some() || ini_nav.is_some() {
        let sig = (ini_1p, ini_nav);
        if *last_sig != Some(sig) {
            *last_sig = Some(sig);
            // Omit `first_person_torso_visible` (`None`) here so disk-only polling
            // never fabricates `false` or conflicts with `player_body.rs`'s live check.
            emit_options_persisted_opt(ini_1p, ini_nav, None);
            return true;
        }
    }
    false
}

/// Computes the real observed 3D Euclidean distance from `caster_pos` to the actual
/// post-spawn world position `actual_spawn_pos` reported by `OblivionSummonSpawned`.
/// Never reconstructs or predicts placement from a formula; returns `None` if `caster_pos`
/// is unavailable or non-finite.
fn observed_summon_distance_units(
    caster_pos: Option<[f32; 3]>,
    actual_spawn_pos: bevy::prelude::Vec3,
) -> Option<f32> {
    let origin = caster_pos?;
    let dx = actual_spawn_pos.x - origin[0];
    let dy = actual_spawn_pos.y - origin[1];
    let dz = actual_spawn_pos.z - origin[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    dist.is_finite().then_some(dist)
}

/// Resolves a loaded spell's canonical `EDID` from runtime magic data or `SimState::forms`.
fn resolve_spell_edid(
    spell_id: fnv_sim::FormId,
    magic_rt: Option<&crate::oblivion_magic::OblivionMagicRuntime>,
    sim: Option<&nvf_play::sim::SimState>,
) -> Option<String> {
    magic_rt
        .and_then(|rt| rt.data.as_ref())
        .and_then(|d| d.spells.get(&spell_id))
        .map(|sp| sp.edid.as_str())
        .filter(|e| !e.is_empty())
        .map(str::to_string)
        .or_else(|| {
            sim.and_then(|s| s.forms.get(spell_id))
                .and_then(|f| f.edid.clone())
                .filter(|e| !e.is_empty())
        })
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn observe_screen_and_options(
    time: bevy::prelude::Res<bevy::prelude::Time<bevy::prelude::Real>>,
    play: Option<bevy::prelude::Res<bevy::prelude::State<nvf_play::PlayState>>>,
    menu: Option<bevy::prelude::Res<nvf_play::main_menu::MainMenu>>,
    paused: Option<bevy::prelude::Res<nvf_play::pause::Paused>>,
    console: Option<bevy::prelude::Res<nvf_play::console::Console>>,
    chargen: Option<bevy::prelude::Res<nvf_play::chargen::ChargenMenus>>,
    location: Option<bevy::prelude::Res<nvf_play::Location>>,
    play_world: Option<bevy::prelude::Res<nvf_play::PlayWorld>>,
    player: Option<bevy::prelude::Res<nvf_play::player::Player>>,
    title_pending: Option<bevy::prelude::Res<nvf_play::main_menu::MainMenuStart>>,
    page: Option<bevy::prelude::Res<nvf_play::pause::Page>>,
    (loading, start_cover, obl_options, settings_file, intro): (
        Option<bevy::prelude::Res<nvf_play::loading::Loading>>,
        Option<bevy::prelude::Res<nvf_play::loading::StartCover>>,
        Option<bevy::prelude::Res<crate::oblivion_options::OblivionOptionsState>>,
        Option<bevy::prelude::Res<nvf_play::settings::SettingsFile>>,
        Option<bevy::prelude::Res<nvf_play::intro::Intro>>,
    ),
    mut local: bevy::prelude::Local<ScreenOptionsLocal>,
) {
    // Emit disk-backed `options_persisted` once on startup (even on the title menu before a
    // player body spawns) and whenever the persisted INI on disk changes (polling immediately
    // while Oblivion Options is open or just closed). Reads strictly from disk, never RAM.
    let obl_options_open = obl_options.as_deref().is_some_and(|o| o.open);
    let options_toggled = obl_options_open || local.last_obl_options_open;
    local.last_obl_options_open = obl_options_open;
    local.ini_poll_accum += time.delta_secs();
    if local.last_persisted_ini.is_none() || options_toggled || local.ini_poll_accum >= 0.5 {
        local.ini_poll_accum = 0.0;
        let fallback_path = if settings_file.is_none() {
            nvf_play::settings::SettingsFile::for_run(false).0
        } else {
            None
        };
        let ini_path = settings_file
            .as_deref()
            .and_then(|sf| sf.0.as_deref())
            .or(fallback_path.as_deref());
        if let Some(path) = ini_path {
            poll_and_emit_disk_options_persisted(path, &mut local.last_persisted_ini);
        }
    }

    // A `--menu` boot has not opened its title yet: the held new game under it is not a
    // screen the player is on, so nothing is reported until the title is up.
    if title_pending.is_some() {
        return;
    }
    let loading_active = play
        .as_deref()
        .is_some_and(|s| *s.get() == nvf_play::PlayState::Loading)
        || loading.as_deref().is_some_and(|l| l.active())
        || start_cover.is_some();
    let menu_open = menu.as_deref().is_some_and(|m| m.open);
    let intro_playing = intro.as_deref().is_some_and(|i| i.is_playing() || i.holds_game());
    let options_now = menu_open
        && (page
            .as_deref()
            .is_some_and(|p| matches!(p, nvf_play::pause::Page::Settings { .. }))
            || obl_options_open);
    let load_now = menu_open
        && page.as_deref().is_some_and(|p| matches!(p, nvf_play::pause::Page::Load { .. }));
    let screen = classify_screen_state(
        options_now,
        load_now,
        menu_open,
        chargen.as_deref().and_then(|c| c.open.as_ref()).is_some(),
        intro_playing,
        paused.as_deref().is_some_and(|p| p.0),
        console.as_deref().is_some_and(|c| c.open),
        play.as_deref().is_some_and(|s| *s.get() == nvf_play::PlayState::Menu),
        loading_active,
    );
    if screen == "title_menu" {
        local.title_seen = true;
    }
    let cell_edid = cell_edid_from_location(play_world.as_deref(), location.as_deref(), player.as_deref());
    let is_exterior = location.as_deref().is_some_and(|l| l.interior.is_none());
    let continue_clickable = menu
        .as_deref()
        .is_some_and(|m| nvf_play::main_menu::Entry::Continue.enabled(m.saves, m.coop));

    if local.last_screen != Some(screen) {
        local.last_screen = Some(screen);
        // Auto-started only when a title was configured yet gameplay is reached without the
        // title ever having been shown (not after the player chose New Game from it).
        emit_screen_state_full(
            screen,
            screen_auto_started(screen, menu.is_some(), local.title_seen),
            0.0,
            &cell_edid,
            is_exterior,
            continue_clickable,
        );
    }

    // D01: Observe real title menu entry activations with pointer-click provenance.
    if let Some((entry, by_click, seq)) = menu.as_deref().and_then(|m| m.last_entry_action) {
        if seq != local.last_menu_action_seq {
            local.last_menu_action_seq = seq;
            use nvf_play::main_menu::Entry;
            let (action, to_screen) = match entry {
                Entry::Continue => ("continue", "gameplay"),
                Entry::New => ("new", "gameplay"),
                Entry::Load => ("load", "load"),
                Entry::Settings => ("options", "options"),
                Entry::Quit => ("exit", "exit"),
                Entry::JoinLobby => ("join", "title_menu"),
                Entry::Split => ("split", "title_menu"),
            };
            emit_menu_action(action, by_click, "title_menu", to_screen);
        }
    }

    let on_main_page = page.as_deref().is_some_and(|p| matches!(p, nvf_play::pause::Page::Main))
        && !obl_options_open;
    let opened_by_click = menu.as_deref().is_some_and(|m| m.settings_opened_by_click);
    if let Some((event, payload)) = options_transition(
        local.options_from_title,
        options_now,
        menu_open,
        on_main_page,
        opened_by_click,
    ) {
        emit(event, payload);
        if event == "returned_to_title" {
            emit_menu_action("return_to_title", false, "options", "title_menu");
        }
    }
    local.options_from_title = options_now;

    // Hook #7: console_travel / cell transition telemetry (legacy compatibility).
    let cur_cell = location.as_deref().and_then(|l| {
        resolve_destination_cell_form_id(
            play_world.as_deref(),
            Some(l),
            player.as_deref(),
            l.interior.is_none(),
        )
        .or(l.interior)
    });
    if cur_cell.is_some() && cur_cell != local.last_cell {
        local.last_cell = cur_cell;
        emit(
            "console_travel",
            serde_json::json!({
                "coc_cell_form_id": format!("{:08X}", cur_cell.unwrap_or(0)),
                "cell_edid": cell_edid,
                "is_exterior": is_exterior,
            }),
        );
    }
}

type LipPlaybackKey = (u32, u32, usize, String, u64);

#[derive(Clone, Debug)]
struct LipPlaybackRecord {
    speaker: fnv_sim::FormId,
    speaker_base: Option<fnv_sim::FormId>,
    info: fnv_sim::FormId,
    response: usize,
    clip_path: String,
    started_at: f64,
    active_secs: f32,
    total_secs: f32,
    last_lip_active: bool,
}

/// Drain and finalize all inactive/completed lip-sync playback accumulators so their full
/// duration-weighted `lip_sync_active_fraction` (including any silent tail) is emitted.
fn finalize_inactive_lip_playbacks(
    accum: &mut HashMap<LipPlaybackKey, LipPlaybackRecord>,
    active_keys: &[LipPlaybackKey],
    lo: &fnv_esm::LoadOrder<'_>,
) -> Vec<serde_json::Value> {
    let finished: Vec<LipPlaybackKey> = accum
        .keys()
        .filter(|k| !active_keys.contains(k))
        .cloned()
        .collect();
    let mut payloads = Vec::with_capacity(finished.len());
    for key in finished {
        if let Some(rec) = accum.remove(&key) {
            let clip_opt = (!rec.clip_path.is_empty()).then_some(rec.clip_path.as_str());
            let frac = time_weighted_lip_fraction(rec.active_secs, rec.total_secs);
            let pcm = lookup_pcm_for_line(rec.speaker, rec.info, clip_opt, rec.started_at);
            payloads.push(build_dialogue_voice_sample(
                lo,
                rec.speaker,
                rec.speaker_base,
                rec.info,
                rec.response,
                clip_opt,
                rec.started_at,
                rec.last_lip_active,
                frac,
                pcm,
            ));
        }
    }
    payloads
}

#[derive(Default)]
struct RacemenuAudioLocal {
    last_race_key: Option<(u32, bool)>,
    last_speaker: Option<(u32, String)>,
    last_voice_samples: HashMap<u32, VoiceSampleSig>,
    last_audio_dist: HashMap<u32, i32>,
    lip_accum: HashMap<LipPlaybackKey, LipPlaybackRecord>,
    audio_accum: f32,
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
    player: Option<bevy::prelude::Res<nvf_play::player::Player>>,
    mut local: bevy::prelude::Local<RacemenuAudioLocal>,
) {
    let dt = time.delta_secs();
    // Hook #2: legacy racemenu_mesh_sample on RaceMenu race/gender transitions
    // (real mesh-level `racemenu_head_state` is emitted from `player_body.rs` when head/hair meshes build).
    if let Some(ch) = chargen.as_deref() {
        if let Some(nvf_play::chargen::OpenMenu::Oblivion(ref m)) = ch.open {
            if m.kind == fnv_game::oblivion_chargen::OblivionMenuKind::RaceMenu {
                let race_idx = m.selected_race as u32;
                let key = (race_idx, m.female);
                if local.last_race_key != Some(key) {
                    local.last_race_key = Some(key);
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
            if local.last_speaker != Some(key.clone()) {
                local.last_speaker = Some(key);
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
            if local.last_speaker.take().is_some() {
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

    // Emit atomic, speaker-bound `dialogue_voice_sample` events AND spatial `audio_distance_sample`
    // linking each active `Spoken` response strictly to its own speaker EDID, exact-playback lip
    // entry (`sound_path` + `started_at`), time-weighted lip active fraction, and exact-playback PCM.
    if let (Some(voice_ref), Some(pw)) = (voice.as_deref(), play_world.as_deref()) {
        let mut active_ids = Vec::new();
        let mut active_lip_keys = Vec::new();
        for sp in voice_ref.spoken() {
            active_ids.push(sp.speaker.0);
            let lip_active = lip_entry_matches_spoken(
                lip.as_deref().and_then(|l| l.active_entry(sp.speaker)),
                sp.path,
                sp.started_at,
            );
            let base = sim.as_deref().and_then(|s| {
                s.world
                    .peek(sp.speaker)
                    .map(|r| r.base)
                    .or_else(|| s.refs.get(sp.speaker).map(|r| r.base))
            });
            let lip_key: LipPlaybackKey = (
                sp.speaker.0,
                sp.info.0,
                sp.response,
                sp.path.unwrap_or("").to_ascii_lowercase(),
                sp.started_at.to_bits(),
            );
            active_lip_keys.push(lip_key.clone());
            let entry = local.lip_accum.entry(lip_key).or_insert_with(|| LipPlaybackRecord {
                speaker: sp.speaker,
                speaker_base: base,
                info: sp.info,
                response: sp.response,
                clip_path: sp.path.unwrap_or("").to_string(),
                started_at: sp.started_at,
                active_secs: 0.0,
                total_secs: 0.0,
                last_lip_active: lip_active,
            });
            entry.last_lip_active = lip_active;
            if dt.is_finite() && dt > 0.0 {
                entry.total_secs += dt;
                if lip_active {
                    entry.active_secs += dt;
                }
            }
            let lip_frac = time_weighted_lip_fraction(entry.active_secs, entry.total_secs);
            let pcm = lookup_pcm_for_line(sp.speaker, sp.info, sp.path, sp.started_at);
            let sig = VoiceSampleSig::new(sp.info, sp.response, sp.path, sp.started_at, lip_active, pcm.is_some());
            if local.last_voice_samples.get(&sp.speaker.0) != Some(&sig) {
                local.last_voice_samples.insert(sp.speaker.0, sig);
                let payload = build_dialogue_voice_sample(
                    pw.0.lo,
                    sp.speaker,
                    base,
                    sp.info,
                    sp.response,
                    sp.path,
                    sp.started_at,
                    lip_active,
                    lip_frac,
                    pcm,
                );
                emit("dialogue_voice_sample", payload);
            }
            // D03: Real spatial distance attenuation sample from live speaker & player positions.
            if let (Some(s), Some(p)) = (sim.as_deref(), player.as_deref()) {
                if let Some(st) = s.world.peek(sp.speaker) {
                    let eye = p.eye();
                    let dist = ((st.pos[0] - eye[0]).powi(2)
                        + (st.pos[1] - eye[1]).powi(2)
                        + (st.pos[2] - eye[2]).powi(2))
                    .sqrt();
                    let bucket = (dist / 16.0).round() as i32;
                    if local.last_audio_dist.get(&sp.speaker.0) != Some(&bucket) {
                        local.last_audio_dist.insert(sp.speaker.0, bucket);
                        let gain = nvf_play::voice::oblivion_voice_distance_gain(dist);
                        emit_audio_distance_sample(sp.speaker, dist, gain);
                    }
                }
            }
        }
        // Finalize any completed/stopped playback accumulators before pruning so long silent
        // tails are reflected in the final duration-weighted `lip_sync_active_fraction`.
        for final_payload in finalize_inactive_lip_playbacks(&mut local.lip_accum, &active_lip_keys, pw.0.lo) {
            emit("dialogue_voice_sample", final_payload);
        }
        local.last_voice_samples.retain(|id, _| active_ids.contains(id));
        local.last_audio_dist.retain(|id, _| active_ids.contains(id));
    }

    // Hook #3: periodic audio_idle_summary (every 2s) — strictly non-speaker spell-loop & count metrics
    // so unrelated speakers' lip poses cannot cross-contaminate speaker-bound dialogue metrics.
    local.audio_accum += dt;
    if local.audio_accum >= 2.0 {
        local.audio_accum = 0.0;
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

#[allow(clippy::too_many_arguments)]
fn observe_actors_and_ecology(
    time: bevy::prelude::Res<bevy::prelude::Time<bevy::prelude::Real>>,
    sim: Option<bevy::prelude::Res<nvf_play::sim::SimState>>,
    script: Option<bevy::prelude::Res<nvf_play::script::ScriptState>>,
    play_world: Option<bevy::prelude::Res<nvf_play::PlayWorld>>,
    location: Option<bevy::prelude::Res<nvf_play::Location>>,
    player: Option<bevy::prelude::Res<nvf_play::player::Player>>,
    ai_state: Option<bevy::prelude::Res<crate::ai::OblivionAiSystemState>>,
    leveled: Option<bevy::prelude::Res<crate::world::OblivionLeveledWorldState>>,
    mut actor_accum: bevy::prelude::Local<f32>,
    mut eco_accum: bevy::prelude::Local<f32>,
    mut eco_census: bevy::prelude::Local<ExteriorEcologyRouteCensus>,
) {
    let dt = time.delta_secs();
    *actor_accum += dt;
    *eco_accum += dt;

    // D05: Generic ~2 Hz `ai_actor_snapshot` of loaded actors, active quests, and shop doors.
    if *actor_accum >= 0.5 {
        *actor_accum = 0.0;
        if let (Some(sim), Some(rt), Some(pw)) = (
            sim.as_deref(),
            script.as_deref().and_then(|s| s.rt.as_ref()),
            play_world.as_deref(),
        ) {
            let game_hour = current_game_hour(script.as_deref());
            let cell_edid = cell_edid_from_location(Some(pw), location.as_deref(), player.as_deref());
            let cur_interior = location.as_deref().and_then(|l| l.interior);
            let p_feet = player.as_deref().map_or([0.0; 3], |p| p.feet);

            // Collect candidate actor FormIDs generically from AI state + script extra state.
            let mut seen = std::collections::BTreeSet::new();
            let mut candidates: Vec<(f32, fnv_sim::FormId)> = Vec::new();
            if let Some(ai) = ai_state.as_deref() {
                for &fid in ai.npcs.keys() {
                    seen.insert(fid);
                }
            }
            for &fid in rt.game.extra.keys() {
                seen.insert(fid);
            }
            for fid in seen {
                if fid == fnv_sim::FormId::PLAYER_REF {
                    continue;
                }
                let Some(st) = sim.world.peek(fid) else { continue };
                if !st.enabled() {
                    continue;
                }
                if let Some(ic) = cur_interior {
                    if st.cell != Some(fnv_sim::FormId(ic)) {
                        continue;
                    }
                }
                let d2 = (st.pos[0] - p_feet[0]).powi(2) + (st.pos[1] - p_feet[1]).powi(2);
                if cur_interior.is_none() && d2 > 8192.0 * 8192.0 {
                    continue;
                }
                candidates.push((d2, fid));
            }
            candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
            candidates.truncate(64);

            let mut actors = Vec::with_capacity(candidates.len());
            let mut sep_inputs: Vec<([f32; 3], bool)> = Vec::with_capacity(candidates.len());
            let mut any_sit_eat = false;
            for (_, fid) in candidates {
                let Some(st) = sim.world.peek(fid) else { continue };
                let edid = actor_edid_from_load_order(pw.0.lo, st.base.0);
                let npc_ai = ai_state.as_deref().and_then(|ai| ai.npcs.get(&fid));
                let in_combat = rt
                    .game
                    .awareness
                    .get(fid)
                    .is_some_and(|a| a.combat_target().is_some())
                    || ai_state.as_deref().is_some_and(|ai| ai.combatants.contains(&fid))
                    || npc_ai.is_some_and(|n| n.combat_target_player || n.combat_route_active);
                let eq_weap = sim
                    .world
                    .equipment(fid)
                    .or_else(|| st.inventory.as_ref().map(|inv| inv.equipped()))
                    .and_then(|eq| {
                        eq.into_iter().find(|&w| {
                            crate::oblivion_combat::decode_tes4_weapon(pw.0.lo, w).is_some()
                        })
                    });
                let weapon_equipped = eq_weap.is_some();
                let weapon_kind = eq_weap
                    .and_then(|w| crate::oblivion_combat::decode_tes4_weapon(pw.0.lo, w))
                    .map_or("Unarmed".to_string(), |(k, ..)| format!("{k:?}"));
                let pkg_type = npc_ai
                    .and_then(|npc| npc.current_package)
                    .map_or_else(|| "None".to_string(), |p| format!("{p:?}"));
                if matches!(pkg_type.as_str(), "Eat" | "Sit" | "SitEat") {
                    any_sit_eat = true;
                }
                sep_inputs.push((st.pos, in_combat));
                actors.push(serde_json::json!({
                    "ref_id": format!("{:08X}", fid.0),
                    "edid": edid,
                    "pos": [st.pos[0], st.pos[1], st.pos[2]],
                    "in_combat": in_combat,
                    "weapon_equipped": weapon_equipped,
                    "weapon_kind": weapon_kind,
                    "pkg_type": pkg_type,
                }));
            }

            // Active quest stages resolved generically from winning QUST EDIDs.
            let mut quest_stages = serde_json::Map::new();
            for (&qid, qst) in &rt.game.quests {
                if !qst.running && !qst.completed && qst.stages_done.is_empty() {
                    continue;
                }
                let stage = qst
                    .stage()
                    .max(qst.stages_done.iter().next_back().copied().unwrap_or(0));
                let qedid = quest_edid_from_load_order(pw.0.lo, qid.0);
                let key = if qedid.is_empty() { format!("{:08X}", qid.0) } else { qedid };
                quest_stages.insert(key, serde_json::json!(stage));
            }

            // Generic shop door open/total census from `ai.shop_hours` door references.
            let mut shop_doors_total = 0u32;
            let mut shop_doors_open = 0u32;
            if let Some(ai) = ai_state.as_deref() {
                for &door_ref in ai.shop_hours.keys() {
                    if let Some(st) = sim.world.peek(door_ref) {
                        let in_scope =
                            cur_interior.is_none_or(|ic| st.cell == Some(fnv_sim::FormId(ic)));
                        if in_scope {
                            shop_doors_total += 1;
                            let locked = st.lock.as_ref().is_some_and(|l| l.locked);
                            if !locked || st.open {
                                shop_doors_open += 1;
                            }
                        }
                    } else if cur_interior.is_none() {
                        if let Some(r) = sim.refs.get(door_ref) {
                            let d2 = (r.pos[0] - p_feet[0]).powi(2) + (r.pos[1] - p_feet[1]).powi(2);
                            if d2 <= 8192.0 * 8192.0 {
                                shop_doors_total += 1;
                                let locked = sim.world.lock_of(door_ref).is_some_and(|l| l.locked);
                                if !locked {
                                    shop_doors_open += 1;
                                }
                            }
                        }
                    }
                }
            }

            let mut snap_payload = serde_json::json!({
                "game_hour": game_hour,
                "cell_edid": cell_edid,
                "actors": actors,
                "quest_stages": quest_stages,
                "shop_doors_open": shop_doors_open,
                "shop_doors_total": shop_doors_total,
                "sit_eat_active": any_sit_eat,
            });
            if let Some(min_sep) = compute_min_combat_actor_separation(&sep_inputs) {
                snap_payload["min_combat_actor_separation_units"] = serde_json::json!(min_sep);
            }
            let unarmed_punches = UNARMED_PUNCH_EVENTS.load(std::sync::atomic::Ordering::Relaxed);
            if unarmed_punches > 0 || sep_inputs.iter().any(|(_, c)| *c) {
                snap_payload["unarmed_punch_events"] = serde_json::json!(unarmed_punches);
            }
            emit("ai_actor_snapshot", snap_payload);
        }
    }

    // D10: Per-frame exterior worldspace & session transition tracking (before the 2.0s
    // census throttle) so rapid `WorldA -> WorldB -> WorldA` or session restarts reset cleanly.
    let session_epoch = current_telemetry_session_epoch();
    let current_world = location
        .as_deref()
        .filter(|l| l.interior.is_none())
        .map(|l| fnv_sim::FormId(l.world));
    eco_census.sync_frame(session_epoch, current_world);
    if *eco_accum >= 2.0 {
        *eco_accum = 0.0;
        if let Some(current_world) = current_world {
            if let (Some(sim), Some(rt), Some(p), Some(pw)) = (
                sim.as_deref(),
                script.as_deref().and_then(|s| s.rt.as_ref()),
                player.as_deref(),
                play_world.as_deref(),
            ) {
                let mut seen = std::collections::BTreeSet::new();
                for &fid in rt.game.extra.keys() {
                    seen.insert(fid);
                }
                if let Some(ai) = ai_state.as_deref() {
                    for &fid in ai.npcs.keys() {
                        seen.insert(fid);
                    }
                }
                if let Some(lev) = leveled.as_deref() {
                    for &fid in &lev.lvlc_spawn_refs {
                        seen.insert(fid);
                    }
                }
                for fid in seen {
                    if fid == fnv_sim::FormId::PLAYER_REF {
                        continue;
                    }
                    let Some(st) = sim.world.peek(fid) else { continue };
                    if !st.enabled() {
                        continue;
                    }
                    let actor_cell = st
                        .cell
                        .or_else(|| sim.refs.get(fid).and_then(|r| r.cell));
                    if !actor_in_exterior_worldspace(
                        actor_cell,
                        current_world,
                        &sim.refs.cell_world,
                        &sim.refs.world_persistent,
                    ) {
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
                    if !is_crea || !is_lvlc_origin_actor(sim, leveled.as_deref(), fid, st.base) {
                        continue;
                    }
                    let d = ((st.pos[0] - p.feet[0]).powi(2) + (st.pos[1] - p.feet[1]).powi(2)).sqrt();
                    if d <= EXTERIOR_ECOLOGY_CENSUS_RADIUS_UNITS {
                        let forms_edid = sim.forms.get(st.base).and_then(|b| b.edid.clone());
                        let key = species_display_name(pw.0.lo, forms_edid.as_deref(), st.base);
                        eco_census.record(fid, key, d);
                    }
                }
                let (count, mean_dist, species) = eco_census.summary();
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

/// Returns `true` iff actor reference `fid` originated from a leveled creature (`LVLC`)
/// placement (either tracked dynamically in `OblivionLeveledWorldState::lvlc_spawn_refs`,
/// or an ESM `REFR` whose original `placed.base` or `resolved_base` has signature `b"LVLC"`).
/// Excludes static non-`LVLC` `ACRE` placements purely by record origin with zero creature
/// name strings or hardcoded FormIDs.
fn is_lvlc_origin_actor(
    sim: &nvf_play::sim::SimState,
    leveled: Option<&crate::world::OblivionLeveledWorldState>,
    fid: fnv_sim::FormId,
    resolved_base: fnv_sim::FormId,
) -> bool {
    leveled.is_some_and(|l| l.is_lvlc_spawn_ref(fid))
        || sim
            .refs
            .get(fid)
            .and_then(|placed| sim.forms.sig(placed.base))
            .is_some_and(|sig| &sig == b"LVLC")
        || sim.forms.sig(resolved_base).is_some_and(|sig| &sig == b"LVLC")
}

#[allow(clippy::too_many_arguments)]
fn observe_combat_and_spells(
    time: bevy::prelude::Res<bevy::prelude::Time<bevy::prelude::Real>>,
    mut casts: bevy::prelude::MessageReader<crate::oblivion_magic::OblivionSpellCastRequest>,
    mut projs: bevy::prelude::MessageReader<crate::oblivion_magic::OblivionMagicProjectileSpawn>,
    mut proj_impacts: bevy::prelude::MessageReader<crate::oblivion_magic::OblivionMagicProjectileImpact>,
    mut impacts: bevy::prelude::MessageReader<crate::oblivion_magic::OblivionMagicImpactEvent>,
    mut spawned_summons: bevy::prelude::MessageReader<crate::oblivion_magic::OblivionSummonSpawned>,
    magic_rt: Option<bevy::prelude::Res<crate::oblivion_magic::OblivionMagicRuntime>>,
    sim: Option<bevy::prelude::Res<nvf_play::sim::SimState>>,
    player: Option<bevy::prelude::Res<nvf_play::player::Player>>,
    mut flight_tracker: bevy::prelude::Local<ProjectileFlightTracker>,
) {
    let now = time.elapsed_secs_f64();
    flight_tracker.prune_expired(now);

    // Collect this frame's casts, projectile spawns, confirmed summon spawns, and impacts.
    // All cross-event correlation uses authoritative `cast_id` propagated from the cast origin
    // (zero heuristic FIFO or same-frame guessing).
    let frame_casts: Vec<_> = casts.read().cloned().collect();
    let frame_projs: Vec<_> = projs.read().cloned().collect();
    let frame_summons: Vec<_> = spawned_summons.read().cloned().collect();
    let frame_impacts: Vec<_> = impacts.read().cloned().collect();

    // Index this frame's projectile spawns strictly by authoritative `(cast_id, caster, spell_id)`
    // (when `cast_id != 0`) and record every projectile launch into `ProjectileFlightTracker`.
    let mut frame_projs_by_cast: HashMap<
        (u64, fnv_sim::FormId, fnv_sim::FormId),
        std::collections::VecDeque<(u64, f32)>,
    > = HashMap::new();
    for p in &frame_projs {
        let spd = (p.velocity[0].powi(2) + p.velocity[1].powi(2) + p.velocity[2].powi(2)).sqrt();
        let auth_cid = (p.cast_id != 0).then_some(p.cast_id);
        flight_tracker.record_launch_with_cast(p.projectile_id, now, spd, auth_cid);
        if p.cast_id != 0 {
            frame_projs_by_cast
                .entry((p.cast_id, p.caster, p.spell_id))
                .or_default()
                .push_back((p.projectile_id, spd));
        }
    }

    // Index this frame's projectile impact IDs so each `OblivionMagicImpactEvent` consumes
    // its own exact `projectile_id` without double-emitting.
    let mut frame_proj_ids: HashMap<(fnv_sim::FormId, fnv_sim::FormId, [u8; 4]), std::collections::VecDeque<u64>> =
        HashMap::new();
    for pi in proj_impacts.read() {
        frame_proj_ids
            .entry((pi.spell_id, pi.target, pi.effect_sig))
            .or_default()
            .push_back(pi.projectile_id);
    }

    // Precompute real observed distances for this frame's confirmed `OblivionSummonSpawned`
    // completions and index strictly by authoritative `(cast_id, caster, spell_id)` (non-zero only).
    let mut summon_dists: Vec<Option<f32>> = Vec::with_capacity(frame_summons.len());
    let mut confirmed_summons_by_auth_cast: HashMap<
        (u64, fnv_sim::FormId, fnv_sim::FormId),
        Option<f32>,
    > = HashMap::new();
    for s in &frame_summons {
        let caster_pos = if s.caster == fnv_sim::FormId::PLAYER_REF {
            player.as_deref().map(|p| p.feet)
        } else {
            sim.as_deref()
                .and_then(|st| st.world.peek(s.caster))
                .map(|v| v.pos)
        };
        let dist = observed_summon_distance_units(caster_pos, s.spawn_pos);
        summon_dists.push(dist);
        if s.cast_id != 0 {
            confirmed_summons_by_auth_cast.insert((s.cast_id, s.caster, s.spell_id), dist);
        }
    }

    // Track consumed self-effect impacts so each impact matches at most one originating cast.
    let mut consumed_self_impacts = vec![false; frame_impacts.len()];

    // D08: `magic_cast_event` + legacy `spell_cast`.
    for c in &frame_casts {
        let cast_id = c.cast_id;
        let school = format!("{:?}", c.school);
        let spell_edid = resolve_spell_edid(c.spell_id, magic_rt.as_deref(), sim.as_deref());
        let matched_proj = if cast_id != 0 {
            frame_projs_by_cast
                .get_mut(&(cast_id, c.caster, c.spell_id))
                .and_then(std::collections::VecDeque::pop_front)
        } else {
            None
        };
        let (projectile_id, projectile_speed) = match matched_proj {
            Some((pid, spd)) => (Some(pid), Some(spd)),
            None => (None, None),
        };
        // Correlate self-effect impact strictly by `(cast_id, caster, spell_id, target == caster)`.
        let self_imp = if cast_id != 0 {
            frame_impacts
                .iter()
                .enumerate()
                .find(|(idx, i)| {
                    !consumed_self_impacts[*idx]
                        && i.cast_id == cast_id
                        && i.caster == c.caster
                        && i.spell_id == c.spell_id
                        && i.target == c.caster
                })
                .map(|(idx, i)| {
                    consumed_self_impacts[idx] = true;
                    i
                })
        } else {
            None
        };
        let player_hp_delta = self_imp.map_or(0.0, |i| i.outcome.target_health_delta);
        let duration_secs = self_imp.map_or_else(
            || {
                magic_rt
                    .as_deref()
                    .and_then(|rt| rt.data.as_ref())
                    .and_then(|d| d.spells.get(&c.spell_id))
                    .and_then(|sp| sp.effects.iter().map(|e| e.duration as f32).reduce(f32::max))
                    .unwrap_or(0.0)
            },
            |i| i.outcome.duration_secs,
        );
        let active_shield_magnitude = magic_rt
            .as_deref()
            .map_or(0.0, |rt| rt.actor.armor_rating_bonus);
        let light_effect_active = magic_rt
            .as_deref()
            .is_some_and(|rt| rt.actor.light_radius > 0.0);
        // Correlate confirmed summon strictly by `(cast_id, caster, spell_id)` (non-zero only).
        let summon_entry = if cast_id != 0 {
            confirmed_summons_by_auth_cast.remove(&(cast_id, c.caster, c.spell_id))
        } else {
            None
        };
        emit_magic_cast_event(&MagicCastTelemetry {
            cast_id,
            projectile_id,
            caster: c.caster.0,
            spell_id: c.spell_id.0,
            spell_edid: spell_edid.as_deref(),
            school: &school,
            magicka_cost: c.magicka_cost,
            projectile_speed,
            duration_secs,
            player_hp_delta,
            active_shield_magnitude,
            summon_spawned: summon_entry.is_some(),
            summon_spawn_distance_units: summon_entry.flatten(),
            light_effect_active,
        });
        emit(
            "spell_cast",
            serde_json::json!({
                "cast_id": cast_id,
                "projectile_id": projectile_id,
                "caster": format!("0x{:08X}", c.caster.0),
                "spell_id": format!("0x{:08X}", c.spell_id.0),
                "spell_edid": spell_edid.as_deref(),
                "magicka_cost": c.magicka_cost,
                "school": school,
            }),
        );
    }

    // D08: `magic_summon_event` strictly for live-cast (`cast_id != 0`) confirmed post-spawn
    // `OblivionSummonSpawned` completions. Save-restored summons (`cast_id == 0`) are excluded
    // so restoration can never falsely confirm an earlier failed cast.
    for (idx, s) in frame_summons.iter().enumerate() {
        if s.cast_id == 0 {
            continue;
        }
        let spell_edid = resolve_spell_edid(s.spell_id, magic_rt.as_deref(), sim.as_deref());
        emit_magic_summon_event(
            Some(s.cast_id),
            s.caster.0,
            s.spell_id.0,
            spell_edid.as_deref(),
            s.creature_id.0,
            s.summon_ref.map(|r| r.0),
            [s.spawn_pos.x, s.spawn_pos.y, s.spawn_pos.z],
            summon_dists[idx],
        );
    }

    // D08: `magic_impact_event` for all spell impacts.
    for imp in &frame_impacts {
        let pid = frame_proj_ids
            .get_mut(&(imp.spell_id, imp.target, imp.effect_sig))
            .and_then(std::collections::VecDeque::pop_front);
        let (t_impact, spd, tracked_cid) = match pid {
            Some(proj_id) => match flight_tracker.take_on_impact_with_cast(proj_id, now) {
                Some((t, s, cid)) => (Some(t), Some(s), cid),
                None => (None, None, None),
            },
            None => (None, None, None),
        };
        let cast_id = (imp.cast_id != 0).then_some(imp.cast_id).or(tracked_cid);
        let spell_edid = resolve_spell_edid(imp.spell_id, magic_rt.as_deref(), sim.as_deref());
        emit_magic_impact_event(
            cast_id,
            pid,
            imp.caster.0,
            imp.spell_id.0,
            spell_edid.as_deref(),
            t_impact,
            imp.outcome.target_health_delta,
            spd,
        );
    }
}

#[derive(Clone)]
struct PendingTeleportObservation {
    rec: nvf_play::console::ConsoleTeleportRecord,
    origin_interior: Option<u32>,
    origin_world: u32,
    origin_feet: [f32; 3],
    frames_waited: u32,
    settled_frames: u32,
}

#[derive(Default)]
struct BlockObserverLocal {
    session_epoch: u64,
}

/// Pure helper computing damage reduction fraction from a confirmed [`nvf_play::combat::BlockedBlow`].
/// Returns `None` when raw damage is non-positive or non-finite (never fabricating a reduction).
fn blocked_blow_reduction_fraction(damage: f32, dealt: f32) -> Option<f32> {
    if !damage.is_finite() || !dealt.is_finite() || damage <= 0.0 {
        return None;
    }
    Some(((damage - dealt) / damage).clamp(0.0, 1.0))
}

/// Processes drained [`nvf_play::combat::BlockedBlow`] entries for `PLAYER_REF`
/// and emits `block_event` strictly for confirmed player blocks.
fn process_drained_blocked_blows(
    blows: &[nvf_play::combat::BlockedBlow],
    frame_forced: &[nvf_play::combat::ForcedHitReaction],
    ai_state: Option<&crate::ai::OblivionAiSystemState>,
) {
    if blows.is_empty() {
        return;
    }
    let defender_staggers = frame_forced
        .iter()
        .any(|f| f.form_id == fnv_sim::FormId::PLAYER_REF.0 && f.by == "stagger");
    for blow in blows {
        if blow.blocker != fnv_sim::FormId::PLAYER_REF {
            continue;
        }
        let Some(reduction) = blocked_blow_reduction_fraction(blow.damage, blow.dealt) else {
            continue;
        };
        let attacker_recoils = frame_forced.iter().any(|f| {
            f.form_id == blow.attacker.0
                && matches!(
                    f.by,
                    "recoil" | "recoil_armed" | "recoil_unarmed" | "stagger" | "knockdown"
                )
        }) || ai_state
            .and_then(|ai| ai.npcs.get(&blow.attacker))
            .is_some_and(|npc| npc.recoil_timer > 0.0);
        emit_block_event(true, reduction, attacker_recoils, defender_staggers);
    }
}

/// D07: Read-only ECS observer for confirmed player shield/weapon block & attacker recoil events,
/// consuming the durable queue captured at `npc_combat.rs`'s `std::mem::take` drain boundary.
fn observe_block_telemetry(
    ai_state: Option<bevy::prelude::Res<crate::ai::OblivionAiSystemState>>,
    mut forced: bevy::prelude::MessageReader<nvf_play::combat::ForcedHitReaction>,
    mut local: bevy::prelude::Local<BlockObserverLocal>,
) {
    let session_epoch = current_telemetry_session_epoch();
    if local.session_epoch != session_epoch {
        local.session_epoch = session_epoch;
    }
    let frame_forced: Vec<nvf_play::combat::ForcedHitReaction> = forced.read().copied().collect();
    let drained = take_drained_blocked_blows();
    process_drained_blocked_blows(&drained, &frame_forced, ai_state.as_deref());
}

#[derive(Default)]
struct InventoryObserverLocal {
    session_epoch: u64,
    initialized: bool,
    counts: HashMap<u32, i32>,
    equipped: std::collections::HashSet<u32>,
    known_drops: std::collections::HashSet<u32>,
}

/// Pure step function for `observe_inventory_actions`, resetting cleanly on session epoch
/// changes so consecutive sessions with reused FormIDs never emit spurious transitions
/// or suppress real inventory actions.
fn step_inventory_observer(
    local: &mut InventoryObserverLocal,
    session_epoch: u64,
    cur_counts: HashMap<u32, i32>,
    cur_equipped: std::collections::HashSet<u32>,
    player_drops: &[(u32, u32)],
) {
    if local.session_epoch != session_epoch {
        *local = InventoryObserverLocal {
            session_epoch,
            ..Default::default()
        };
    }

    if !local.initialized {
        local.initialized = true;
        local.counts = cur_counts;
        local.equipped = cur_equipped;
        for &(ref_id, _) in player_drops {
            local.known_drops.insert(ref_id);
        }
        return;
    }

    let mut newly_equipped: Vec<u32> = cur_equipped.difference(&local.equipped).copied().collect();
    newly_equipped.sort_unstable();
    for fid in newly_equipped {
        let before = local.counts.get(&fid).copied().unwrap_or(0);
        let after = cur_counts.get(&fid).copied().unwrap_or(0);
        emit_inventory_action_event("equip", fid, None, true, false, before, after);
    }

    let mut newly_unequipped: Vec<u32> = local.equipped.difference(&cur_equipped).copied().collect();
    newly_unequipped.sort_unstable();
    for fid in newly_unequipped {
        let before = local.counts.get(&fid).copied().unwrap_or(0);
        let after = cur_counts.get(&fid).copied().unwrap_or(0);
        emit_inventory_action_event("unequip", fid, None, true, false, before, after);
    }

    let mut new_drops: Vec<(u32, u32)> = Vec::new();
    for &(ref_id, base_id) in player_drops {
        if !local.known_drops.contains(&ref_id) {
            local.known_drops.insert(ref_id);
            new_drops.push((ref_id, base_id));
        }
    }
    new_drops.sort_unstable();
    for (world_ref_id, item_fid) in new_drops {
        let before = local.counts.get(&item_fid).copied().unwrap_or(0);
        let after = cur_counts.get(&item_fid).copied().unwrap_or(0);
        if after < before {
            emit_inventory_action_event(
                "drop",
                item_fid,
                Some(world_ref_id),
                true,
                true,
                before,
                after,
            );
        }
    }

    local.counts = cur_counts;
    local.equipped = cur_equipped;
}

/// D09: Read-only ECS observer for real player `equip`, `unequip`, and `drop` transitions
/// directly against authoritative `SimState::world` player inventory & `player_drop` world refs.
/// Seeds silently on the first observed inventory frame of each session so initial equipment
/// never fabricates events.
fn observe_inventory_actions(
    sim: Option<bevy::prelude::Res<nvf_play::sim::SimState>>,
    mut local: bevy::prelude::Local<InventoryObserverLocal>,
) {
    let session_epoch = current_telemetry_session_epoch();
    let Some(sim) = sim.as_deref() else {
        *local = InventoryObserverLocal {
            session_epoch,
            ..Default::default()
        };
        return;
    };
    let Some(inv) = sim
        .world
        .peek(fnv_sim::FormId::PLAYER_REF)
        .and_then(|r| r.inventory.as_ref())
    else {
        return;
    };

    let mut cur_counts: HashMap<u32, i32> = HashMap::new();
    let mut cur_equipped: std::collections::HashSet<u32> = std::collections::HashSet::new();
    for (item_id, ex, count) in inv.groups() {
        if count <= 0 {
            continue;
        }
        *cur_counts.entry(item_id.0).or_insert(0) += count;
        if ex.equipped {
            cur_equipped.insert(item_id.0);
        }
    }

    let player_drops: Vec<(u32, u32)> = sim
        .world
        .non_actor_created()
        .filter(|(_, st)| st.player_drop)
        .map(|(ref_id, st)| (ref_id.0, st.base.0))
        .collect();

    step_inventory_observer(&mut local, session_epoch, cur_counts, cur_equipped, &player_drops);
}

/// Maximum real-time window (seconds) to confirm a dispatched fast-travel arrival before
/// expiring it so later unrelated visits within horizontal tolerance cannot falsely confirm.
const FAST_TRAVEL_CONFIRM_TIMEOUT_SECS: f64 = 15.0;

#[derive(Clone)]
struct PendingFastTravelObservation {
    rec: nvf_play::pipboy::data::travel::FastTravelArrivalRecord,
    started_at: f64,
    session_epoch: u64,
}

#[derive(Debug, PartialEq)]
enum FastTravelConfirmation {
    Pending,
    ExpiredOrInvalidated,
    Confirmed { hours: Option<f32> },
}

/// Pure evaluator for pending fast-travel confirmation: invalidates on session change,
/// cancellation (`active_record_present == false`), replacement by a newer `seq`, or
/// expiry past [`FAST_TRAVEL_CONFIRM_TIMEOUT_SECS`].
#[allow(clippy::too_many_arguments)]
fn evaluate_pending_fast_travel(
    pending: &mut Option<PendingFastTravelObservation>,
    last_ft_seq: &mut u64,
    latest_record: Option<&nvf_play::pipboy::data::travel::FastTravelArrivalRecord>,
    now: f64,
    session_epoch: u64,
    cur_interior: Option<u32>,
    cur_world: Option<u32>,
    cur_feet: Option<[f32; 3]>,
) -> FastTravelConfirmation {
    match latest_record {
        Some(rec) => {
            if rec.seq != *last_ft_seq {
                *last_ft_seq = rec.seq;
                *pending = Some(PendingFastTravelObservation {
                    rec: rec.clone(),
                    started_at: now,
                    session_epoch,
                });
            }
        }
        None => {
            // Cancelled or cleared in `travel::Pending`.
            if pending.take().is_some() {
                return FastTravelConfirmation::ExpiredOrInvalidated;
            }
            return FastTravelConfirmation::Pending;
        }
    }

    let Some(active) = pending.as_ref() else {
        return FastTravelConfirmation::Pending;
    };
    if active.session_epoch != session_epoch
        || now < active.started_at
        || (now - active.started_at) > FAST_TRAVEL_CONFIRM_TIMEOUT_SECS
    {
        *pending = None;
        return FastTravelConfirmation::ExpiredOrInvalidated;
    }

    let cell_matches = match (active.rec.dest_cell, active.rec.dest_world, cur_interior, cur_world) {
        (Some(c), None, Some(ic), _) => ic == c,
        (_, Some(w), None, Some(cw)) => cw == w,
        _ => false,
    };
    let pos_matches = cur_feet.is_some_and(|feet| {
        let d2 = (feet[0] - active.rec.dest_feet[0]).powi(2)
            + (feet[1] - active.rec.dest_feet[1]).powi(2);
        d2 <= 1024.0 * 1024.0
    });
    if cell_matches && pos_matches {
        let hours = active.rec.observed_hours_advanced;
        *pending = None;
        FastTravelConfirmation::Confirmed { hours }
    } else {
        FastTravelConfirmation::Pending
    }
}

#[derive(Default)]
struct CrimeTravelLocal {
    session_epoch: u64,
    last_bounty: Option<i32>,
    guard_detect_emitted: bool,
    guard_arrive_emitted: bool,
    last_arrest_open: bool,
    last_resisted_guard_state: HashMap<u32, (bool, bool)>,
    crime_start_t: Option<f64>,
    last_teleport_seq: u64,
    pending_teleport: Option<PendingTeleportObservation>,
    last_ft_seq: u64,
    pending_ft_arrival: Option<PendingFastTravelObservation>,
    last_lodged_prompt: Option<u32>,
    known_lodged_arrows: HashMap<u32, fnv_sim::FormId>,
}

#[allow(clippy::too_many_arguments)]
fn observe_crime_and_travel(
    time: bevy::prelude::Res<bevy::prelude::Time<bevy::prelude::Real>>,
    ai_state: Option<bevy::prelude::Res<crate::ai::OblivionAiSystemState>>,
    submenu: Option<bevy::prelude::Res<crate::oblivion_menu::live_submenus::OblivionSubmenuOverlay>>,
    console: Option<bevy::prelude::Res<nvf_play::console::Console>>,
    play_state: Option<bevy::prelude::Res<bevy::prelude::State<nvf_play::PlayState>>>,
    location: Option<bevy::prelude::Res<nvf_play::Location>>,
    play_world: Option<bevy::prelude::Res<nvf_play::PlayWorld>>,
    player: Option<bevy::prelude::Res<nvf_play::player::Player>>,
    mut phys: Option<bevy::prelude::ResMut<nvf_play::phys::PhysState>>,
    ft_pending: Option<bevy::prelude::Res<nvf_play::pipboy::data::travel::Pending>>,
    sim: Option<bevy::prelude::Res<nvf_play::sim::SimState>>,
    target: Option<bevy::prelude::Res<nvf_play::activate::Target>>,
    mut ref_changes: bevy::prelude::MessageReader<nvf_play::RefChanged>,
    mut ui_sounds: bevy::prelude::MessageReader<nvf_play::ui_sounds::UiSound>,
    mut witnessed_crimes: bevy::prelude::MessageReader<nvf_play::crime::WitnessedCrimeEvent>,
    mut local: bevy::prelude::Local<CrimeTravelLocal>,
) {
    let now = time.elapsed_secs_f64();
    let session_epoch = current_telemetry_session_epoch();
    if local.session_epoch != session_epoch {
        let baseline_ft_seq = TELEMETRY_FT_RESET_SEQ.load(std::sync::atomic::Ordering::Acquire);
        *local = CrimeTravelLocal {
            session_epoch,
            last_ft_seq: baseline_ft_seq,
            ..Default::default()
        };
    }

    // D06: Observe live bounty changes, strictly confirmed witnessed-crime reports
    // (`WitnessedCrimeEvent` from `nvf_play::crime` + confirmed witnessed horse thefts —
    // NEVER `pending_crime_alarm` or bare script bounty edits!), player-directed guard
    // detection & arrival (never unrelated guards fighting monsters), repeated crime episodes
    // while bounty > 0, and GuardArrest dialogue opening.
    let mut confirmed_witness_count = 0usize;
    for ev in witnessed_crimes.read() {
        if !ev.witnesses.is_empty() {
            confirmed_witness_count += 1;
        }
    }
    for (_, _, witnesses) in take_confirmed_witnessed_crimes() {
        if !witnesses.is_empty() {
            confirmed_witness_count += 1;
        }
    }

    if let Some(ai) = ai_state.as_deref() {
        let bounty = ai.player_bounty;
        let arrest_open = submenu.as_deref().is_some_and(|ov| {
            matches!(
                ov.active,
                Some(crate::oblivion_menu::live_submenus::ActiveOblivionSubmenu::GuardArrest(_))
            )
        });
        let arrest_guard = submenu.as_deref().and_then(|ov| match &ov.active {
            Some(crate::oblivion_menu::live_submenus::ActiveOblivionSubmenu::GuardArrest(ga)) => {
                Some(ga.guard)
            }
            _ => None,
        });

        // Strictly correlate to a guard pursuing/arresting/targeting the player,
        // never an unrelated guard fighting monsters or NPCs.
        let responsible_guard = ai
            .pending_guard_arrests
            .first()
            .copied()
            .or(arrest_guard)
            .or_else(|| {
                ai.npcs
                    .iter()
                    .find(|(id, n)| {
                        n.is_guard
                            && !n.is_dead
                            && (n.combat_target_player || ai.resisting_guards.contains(id))
                    })
                    .map(|(id, _)| *id)
            });
        let guard_alerted = responsible_guard.is_some();
        let guard_in_combat = responsible_guard.is_some_and(|g| ai.combatants.contains(&g));
        let guard_weapon_drawn = responsible_guard.is_some_and(actor_weapon_drawn);

        if confirmed_witness_count > 0 {
            // Start a fresh crime episode for each confirmed witnessed crime even if bounty > 0
            // or an awake guard is already present in the cell.
            local.crime_start_t = Some(now);
            local.guard_detect_emitted = false;
            local.guard_arrive_emitted = false;
        }
        let elapsed = local.crime_start_t.map_or(0.0, |t0| (now - t0).max(0.0) as f32);

        for _ in 0..confirmed_witness_count {
            emit_crime_telemetry(&CrimeTelemetry {
                kind: "witness",
                guard_ref: None,
                bounty,
                bounty_delta: local.last_bounty.map_or(0, |prev| bounty - prev),
                gold_delta: 0,
                stolen_confiscated: false,
                guard_alerted,
                guard_in_combat,
                guard_weapon_drawn,
                arrest_options: 0,
                elapsed_secs: elapsed,
            });
        }

        if let Some(prev) = local.last_bounty {
            if bounty != prev {
                emit_crime_telemetry(&CrimeTelemetry {
                    kind: "bounty",
                    guard_ref: None,
                    bounty,
                    bounty_delta: bounty - prev,
                    gold_delta: 0,
                    stolen_confiscated: false,
                    guard_alerted,
                    guard_in_combat,
                    guard_weapon_drawn,
                    arrest_options: 0,
                    elapsed_secs: elapsed,
                });
            }
        }
        local.last_bounty = Some(bounty);

        if let Some(g) = responsible_guard {
            if !local.guard_detect_emitted {
                local.guard_detect_emitted = true;
                emit_crime_telemetry(&CrimeTelemetry {
                    kind: "guard_detect",
                    guard_ref: Some(g),
                    bounty,
                    bounty_delta: 0,
                    gold_delta: 0,
                    stolen_confiscated: false,
                    guard_alerted: true,
                    guard_in_combat: ai.combatants.contains(&g),
                    guard_weapon_drawn: actor_weapon_drawn(g),
                    arrest_options: 0,
                    elapsed_secs: elapsed,
                });
            }
        } else if confirmed_witness_count == 0 {
            local.guard_detect_emitted = false;
        }

        let arriving_guard = ai.pending_guard_arrests.first().copied().or(arrest_guard);
        if let Some(g) = arriving_guard {
            if !local.guard_arrive_emitted {
                local.guard_arrive_emitted = true;
                emit_crime_telemetry(&CrimeTelemetry {
                    kind: "guard_arrive",
                    guard_ref: Some(g),
                    bounty,
                    bounty_delta: 0,
                    gold_delta: 0,
                    stolen_confiscated: false,
                    guard_alerted: true,
                    guard_in_combat: ai.combatants.contains(&g),
                    guard_weapon_drawn: actor_weapon_drawn(g),
                    arrest_options: 0,
                    elapsed_secs: elapsed,
                });
            }
        } else if confirmed_witness_count == 0 && !arrest_open {
            local.guard_arrive_emitted = false;
        }

        // Emit `resist_arrest` updates ONLY for guards explicitly recorded by a Resist Arrest choice,
        // reading THAT guard's actual `ai.combatants` membership and real `WeaponHold.drawn` state.
        let resisted_guards = resisted_arrest_guards_snapshot();
        for g in &resisted_guards {
            let in_combat = ai.combatants.contains(g);
            let weapon_drawn = actor_weapon_drawn(*g);
            let pair = (in_combat, weapon_drawn);
            if local.last_resisted_guard_state.get(&g.0).copied() != Some(pair) {
                local.last_resisted_guard_state.insert(g.0, pair);
                emit_crime_telemetry(&CrimeTelemetry {
                    kind: "resist_arrest",
                    guard_ref: Some(*g),
                    bounty,
                    bounty_delta: 0,
                    gold_delta: 0,
                    stolen_confiscated: false,
                    guard_alerted: true,
                    guard_in_combat: in_combat,
                    guard_weapon_drawn: weapon_drawn,
                    arrest_options: 0,
                    elapsed_secs: elapsed,
                });
            }
        }
        local
            .last_resisted_guard_state
            .retain(|id, _| resisted_guards.iter().any(|g| g.0 == *id));

        if arrest_open && !local.last_arrest_open {
            // Oblivion arrest dialogue presents 3 choices: Go to Jail, Pay Gold, Resist Arrest.
            emit_crime_telemetry(&CrimeTelemetry {
                kind: "guard_dialogue",
                guard_ref: arrest_guard,
                bounty,
                bounty_delta: 0,
                gold_delta: 0,
                stolen_confiscated: false,
                guard_alerted: true,
                guard_in_combat: arrest_guard.is_some_and(|g| ai.combatants.contains(&g)),
                guard_weapon_drawn: arrest_guard.is_some_and(actor_weapon_drawn),
                arrest_options: 3,
                elapsed_secs: elapsed,
            });
        }
        local.last_arrest_open = arrest_open;

        if bounty == 0 && !guard_alerted && confirmed_witness_count == 0 && !arrest_open {
            local.crime_start_t = None;
            local.guard_detect_emitted = false;
            local.guard_arrive_emitted = false;
            clear_resisted_arrest_guards();
            local.last_resisted_guard_state.clear();
        }
    }

    // D11: Console `coc` / `cow` cell teleport events with DEFERRED post-load ground
    // clearance (`64u` ray start inside human height, never hitting interior ceilings!)
    // and resolved exterior `CELL` FormID (never `WRLD` FormID).
    if let Some(rec) = console.as_deref().and_then(|c| c.last_teleport.as_ref()) {
        if rec.seq != local.last_teleport_seq {
            local.last_teleport_seq = rec.seq;
            if !rec.resolved {
                emit_cell_teleport_event(
                    rec.command,
                    &rec.requested,
                    false,
                    rec.cell_form_id,
                    "",
                    rec.is_exterior,
                    None,
                    false,
                );
            } else {
                local.pending_teleport = Some(PendingTeleportObservation {
                    rec: rec.clone(),
                    origin_interior: location.as_deref().and_then(|l| l.interior),
                    origin_world: location.as_deref().map_or(0, |l| l.world),
                    origin_feet: player.as_deref().map_or([0.0; 3], |p| p.feet),
                    frames_waited: 0,
                    settled_frames: 0,
                });
            }
        }
    }
    if let Some(pending) = local.pending_teleport.as_mut() {
        let is_loading = play_state
            .as_deref()
            .is_some_and(|s| *s.get() == nvf_play::PlayState::Loading);
        pending.frames_waited = pending.frames_waited.saturating_add(1);
        let has_location_player_phys = location.is_some() && player.is_some() && phys.is_some();
        let cur_interior = location.as_deref().and_then(|l| l.interior);
        let cur_world = location.as_deref().map_or(0, |l| l.world);
        let cur_feet = player.as_deref().map_or([0.0; 3], |p| p.feet);
        let observed_cell_id = resolve_destination_cell_form_id(
            play_world.as_deref(),
            location.as_deref(),
            player.as_deref(),
            pending.rec.is_exterior,
        );
        match evaluate_teleport_settle(
            is_loading,
            has_location_player_phys,
            pending.rec.is_exterior,
            pending.rec.cell_form_id,
            pending.rec.world_form_id,
            pending.rec.target_grid,
            pending.origin_interior,
            pending.origin_world,
            pending.origin_feet,
            cur_interior,
            cur_world,
            cur_feet,
            observed_cell_id,
            pending.frames_waited,
        ) {
            TeleportSettleState::Waiting => {
                pending.settled_frames = 0;
            }
            TeleportSettleState::TimedOut => {
                let done = local.pending_teleport.take().unwrap();
                let cell_id = observed_cell_id.unwrap_or(0);
                let cell_edid = observed_cell_id
                    .and_then(|cid| play_world.as_deref()?.0.index.cells.get(&cid)?.edid.clone())
                    .filter(|e| !e.is_empty())
                    .unwrap_or_else(|| {
                        cell_edid_from_location(
                            play_world.as_deref(),
                            location.as_deref(),
                            player.as_deref(),
                        )
                    });
                emit_cell_teleport_event(
                    done.rec.command,
                    &done.rec.requested,
                    false,
                    cell_id,
                    &cell_edid,
                    done.rec.is_exterior,
                    None,
                    false,
                );
            }
            TeleportSettleState::Arrived => {
                pending.settled_frames = pending.settled_frames.saturating_add(1);
                if pending.settled_frames >= 2 {
                    let done = local.pending_teleport.take().unwrap();
                    let Some(actual_cell_id) = observed_cell_id else {
                        emit_cell_teleport_event(
                            done.rec.command,
                            &done.rec.requested,
                            false,
                            0,
                            "",
                            done.rec.is_exterior,
                            None,
                            false,
                        );
                        return;
                    };
                    let cell_edid = play_world
                        .as_deref()
                        .and_then(|pw| pw.0.index.cells.get(&actual_cell_id))
                        .and_then(|c| c.edid.clone())
                        .filter(|e| !e.is_empty())
                        .unwrap_or_else(|| {
                            cell_edid_from_location(
                                play_world.as_deref(),
                                location.as_deref(),
                                player.as_deref(),
                            )
                        });
                    let player_z = player.as_deref().map(|p| p.feet[2]);
                    let ground_hit_z = player.as_deref().zip(phys.as_deref_mut()).and_then(|(p, ph)| {
                        ph.ground_below(p.feet, 64.0, 8192.0).map(|hit| hit.point[2])
                    });
                    let (clearance, mut void_fall) =
                        compute_signed_ground_clearance(player_z, ground_hit_z);
                    if player_z.is_some() && ground_hit_z.is_none() {
                        void_fall = true;
                    }
                    emit_cell_teleport_event(
                        done.rec.command,
                        &done.rec.requested,
                        true,
                        actual_cell_id,
                        &cell_edid,
                        done.rec.is_exterior,
                        clearance,
                        void_fall,
                    );
                }
            }
        }
    }

    // D11: Fast travel arrival confirmed strictly against the dispatched destination with
    // session, cancellation, replacement, and timeout invalidation.
    let local_state = &mut *local;
    let ft_outcome = evaluate_pending_fast_travel(
        &mut local_state.pending_ft_arrival,
        &mut local_state.last_ft_seq,
        ft_pending.as_deref().and_then(|p| p.last_completed()),
        now,
        session_epoch,
        location.as_deref().and_then(|l| l.interior),
        location.as_deref().map(|l| l.world),
        player.as_deref().map(|p| p.feet),
    );
    if let FastTravelConfirmation::Confirmed { hours } = ft_outcome {
        let dest_edid =
            cell_edid_from_location(play_world.as_deref(), location.as_deref(), player.as_deref());
        emit_fast_travel_event(true, hours, &dest_edid);
    }

    // D09: Lockpick unlock event observed from live UI unlock sound.
    for snd in ui_sounds.read() {
        if snd.menu == nvf_play::ui_sounds::UiMenu::Lockpick
            && snd.event == nvf_play::ui_sounds::UiEvent::Unlocked
        {
            emit_craft_action_event("lockpick", 0, 0, 0.0, true, true, 0, false);
        }
    }

    // D09 (`take`) & D07 (lodged arrow pickup/despawn): strictly post-execution via `RefChanged`.
    if let Some(s) = sim.as_deref() {
        for (ref_id, st) in s.world.non_actor_created() {
            if st.lodged_projectile && st.enabled() {
                local.known_lodged_arrows.insert(ref_id.0, st.base);
            }
        }
    }
    for rc in ref_changes.read() {
        if rc.taker == Some(fnv_sim::FormId::PLAYER_REF.0) {
            if let Some((item, count)) = rc.transfer {
                if count > 0 {
                    let post_count = sim
                        .as_deref()
                        .and_then(|s| s.world.peek(fnv_sim::FormId::PLAYER_REF))
                        .and_then(|r| r.inventory.as_ref())
                        .map_or(0, |inv| inv.count(item));
                    let pre_count = post_count.saturating_sub(count);
                    emit_inventory_action_event(
                        "take",
                        item.0,
                        Some(rc.form_id),
                        true,
                        false,
                        pre_count,
                        post_count,
                    );
                    let st_opt = sim
                        .as_deref()
                        .and_then(|s| s.world.peek(fnv_sim::FormId(rc.form_id)));
                    let tracked_ammo = local.known_lodged_arrows.remove(&rc.form_id);
                    let is_lodged = st_opt.is_some_and(|st| st.lodged_projectile)
                        || tracked_ammo == Some(item);
                    if is_lodged {
                        let despawned = st_opt.is_none_or(|st| !st.enabled());
                        emit_lodged_arrow_event(
                            rc.form_id,
                            item.0,
                            false,
                            true,
                            despawned,
                            pre_count,
                            post_count,
                        );
                    }
                }
            }
        }
    }

    // D07: Lodged arrow crosshair prompt telemetry (`prompt_shown: true`).
    let aimed_lodged = target
        .as_deref()
        .and_then(|t| t.0.as_ref())
        .and_then(|tgt| {
            let fid = fnv_sim::FormId(tgt.form_id);
            let s = sim.as_deref()?;
            let st = s.world.peek(fid)?;
            st.lodged_projectile.then_some((tgt.form_id, st.base))
        });
    match aimed_lodged {
        Some((ref_id, ammo_base)) => {
            local.known_lodged_arrows.insert(ref_id, ammo_base);
            if local.last_lodged_prompt != Some(ref_id) {
                local.last_lodged_prompt = Some(ref_id);
                let arrow_count = sim
                    .as_deref()
                    .and_then(|s| s.world.peek(fnv_sim::FormId::PLAYER_REF))
                    .and_then(|r| r.inventory.as_ref())
                    .map_or(0, |inv| inv.count(ammo_base));
                emit_lodged_arrow_event(
                    ref_id,
                    ammo_base.0,
                    true,
                    false,
                    false,
                    arrow_count,
                    arrow_count,
                );
            }
        }
        None => {
            local.last_lodged_prompt = None;
        }
    }
}

/// Physics-grounded floor-plane penetration depth for a dynamic body: returns `None` when
/// no real floor plane was sampled, `Some(0.0)` when the body rests at or above the floor
/// plane, and `Some(floor_z - body_z)` (> 0) when the body dips below the sampled floor plane.
pub fn compute_floor_penetration_units(body_z: f32, floor_z: Option<f32>) -> Option<f32> {
    let fz = floor_z?;
    if !body_z.is_finite() || !fz.is_finite() {
        return None;
    }
    Some((fz - body_z).max(0.0))
}

/// Convert a row-major 3x3 rotation matrix into a normalized unit quaternion.
pub fn quat_from_row_major_mat3(m: [f32; 9]) -> bevy::prelude::Quat {
    let mat = bevy::prelude::Mat3::from_cols_array(&[
        m[0], m[3], m[6],
        m[1], m[4], m[7],
        m[2], m[5], m[8],
    ]);
    bevy::prelude::Quat::from_mat3(&mat).normalize()
}

/// Genuine motion-reversal / velocity-sign-change oscillation tracker for displaced dynamic
/// clutter bodies. Measures the exact elapsed span from first motion to the last real
/// linear-velocity or signed 3D incremental angular-velocity reversal (body-local
/// `delta_q = prev_rot.conjugate() * cur_rot`). Continuous same-direction 360°+ rotations
/// and monotonic slides return `None` (never raw displaced time or unsigned `acos` flips).
#[derive(Clone, Debug, Default)]
pub struct ClutterOscillationTracker {
    prev_t: Option<f64>,
    prev_pos: [f32; 3],
    prev_rot: Option<bevy::prelude::Quat>,
    first_motion_t: Option<f64>,
    last_reversal_t: Option<f64>,
    last_lin_signs: [i8; 3],
    last_ang_dir: Option<bevy::prelude::Vec3>,
    reversal_count: u32,
}

impl ClutterOscillationTracker {
    const LIN_DEADZONE_UPS: f32 = 1.5;
    const ANG_DEADZONE_DPS: f32 = 3.0;

    pub fn record_sample(&mut self, now: f64, pos: [f32; 3], rot_mat: [f32; 9]) {
        let cur_rot = quat_from_row_major_mat3(rot_mat);
        let (Some(prev_t), Some(prev_rot)) = (self.prev_t, self.prev_rot) else {
            self.prev_t = Some(now);
            self.prev_pos = pos;
            self.prev_rot = Some(cur_rot);
            return;
        };
        let dt = (now - prev_t) as f32;
        if !dt.is_finite() || dt <= 1e-4 {
            return;
        }
        let vel = [
            (pos[0] - self.prev_pos[0]) / dt,
            (pos[1] - self.prev_pos[1]) / dt,
            (pos[2] - self.prev_pos[2]) / dt,
        ];
        let mut delta_q = (prev_rot.conjugate() * cur_rot).normalize();
        if delta_q.w < 0.0 {
            delta_q = -delta_q;
        }
        let (axis, angle_rad) = delta_q.to_axis_angle();
        let ang_speed_dps = if angle_rad.is_finite() && angle_rad > 1e-5 {
            angle_rad.to_degrees() / dt
        } else {
            0.0
        };
        let speed = (vel[0] * vel[0] + vel[1] * vel[1] + vel[2] * vel[2]).sqrt();
        if self.first_motion_t.is_none()
            && (speed > Self::LIN_DEADZONE_UPS || ang_speed_dps > Self::ANG_DEADZONE_DPS)
        {
            self.first_motion_t = Some(now);
        }

        let mut reversed = false;
        for (i, &v) in vel.iter().enumerate() {
            let sign = if v > Self::LIN_DEADZONE_UPS {
                1
            } else if v < -Self::LIN_DEADZONE_UPS {
                -1
            } else {
                0
            };
            if sign != 0 {
                if self.last_lin_signs[i] != 0 && self.last_lin_signs[i] != sign {
                    reversed = true;
                }
                self.last_lin_signs[i] = sign;
            }
        }
        if ang_speed_dps > Self::ANG_DEADZONE_DPS && axis.is_finite() {
            let cur_dir = axis.normalize_or_zero();
            if cur_dir.length_squared() > 0.5 {
                if let Some(prev_dir) = self.last_ang_dir {
                    if prev_dir.dot(cur_dir) < -0.5 {
                        reversed = true;
                    }
                }
                self.last_ang_dir = Some(cur_dir);
            }
        }
        if reversed {
            self.reversal_count = self.reversal_count.saturating_add(1);
            self.last_reversal_t = Some(now);
        }

        self.prev_t = Some(now);
        self.prev_pos = pos;
        self.prev_rot = Some(cur_rot);
    }

    pub fn oscillation_duration_secs(&self) -> Option<f32> {
        if self.reversal_count == 0 {
            return None;
        }
        let (t0, t1) = (self.first_motion_t?, self.last_reversal_t?);
        Some((t1 - t0).max(0.0) as f32)
    }
}

#[derive(Clone, Debug)]
struct DynamicClutterBaseline {
    origin_pos: [f32; 3],
    origin_up: [f32; 3],
    peak_angle_deg: f32,
    osc: ClutterOscillationTracker,
    last_emit_t: f64,
}

/// Generic D04 read-only observer for dynamic/clutter rigid bodies displaced in physics
/// (zero-cost when telemetry is disabled via `.run_if(is_enabled)`).
/// Records genuine live `drawn_ref_pose` readings, physics-grounded downward floor-plane
/// penetration (`phys.ray` excluding self), and genuine velocity/angular-velocity sign
/// reversal oscillation durations (`None` when monotonic or floor unsampled).
fn observe_dynamic_clutter_props(
    time: bevy::prelude::Res<bevy::prelude::Time<bevy::prelude::Real>>,
    mut phys: Option<bevy::prelude::ResMut<nvf_play::phys::PhysState>>,
    sim: Option<bevy::prelude::Res<nvf_play::sim::SimState>>,
    play_world: Option<bevy::prelude::Res<nvf_play::PlayWorld>>,
    mut tracked: bevy::prelude::Local<HashMap<u32, DynamicClutterBaseline>>,
) {
    let Some(phys) = phys.as_deref_mut() else {
        return;
    };
    let now = time.elapsed_secs_f64();

    // Drop baselines for dynamic refs no longer in the active physics world.
    tracked.retain(|id, _| phys.placed_dynamic.contains_key(id));

    let moved_poses: Vec<(u32, [f32; 3], [f32; 9])> = phys
        .placed_dynamic
        .iter()
        .filter(|(_, placed)| placed.moved)
        .filter_map(|(&ref_id, _)| {
            let (pos, rot_mat) = phys.drawn_ref_pose(ref_id)?;
            Some((ref_id, pos, rot_mat))
        })
        .collect();

    for (ref_id, pos, rot_mat) in moved_poses {
        let cur_up = [rot_mat[2], rot_mat[5], rot_mat[8]];
        let base = tracked.entry(ref_id).or_insert_with(|| DynamicClutterBaseline {
            origin_pos: pos,
            origin_up: cur_up,
            peak_angle_deg: 0.0,
            osc: ClutterOscillationTracker::default(),
            last_emit_t: -10.0,
        });
        let dx = pos[0] - base.origin_pos[0];
        let dy = pos[1] - base.origin_pos[1];
        let dz = pos[2] - base.origin_pos[2];
        let lin_disp = (dx * dx + dy * dy + dz * dz).sqrt();
        let l0 = (base.origin_up[0].powi(2) + base.origin_up[1].powi(2) + base.origin_up[2].powi(2)).sqrt();
        let l1 = (cur_up[0].powi(2) + cur_up[1].powi(2) + cur_up[2].powi(2)).sqrt();
        let angle_deg = if l0 > 1e-4 && l1 > 1e-4 {
            let dot = (base.origin_up[0] * cur_up[0]
                + base.origin_up[1] * cur_up[1]
                + base.origin_up[2] * cur_up[2])
                / (l0 * l1);
            dot.clamp(-1.0, 1.0).acos().to_degrees()
        } else {
            0.0
        };
        if angle_deg > base.peak_angle_deg {
            base.peak_angle_deg = angle_deg;
        }
        base.osc.record_sample(now, pos, rot_mat);

        if (lin_disp > 0.5 || angle_deg > 1.0) && (now - base.last_emit_t) >= 0.25 {
            base.last_emit_t = now;
            // Sample actual floor/support plane beneath the dynamic body, excluding its own collider.
            let filter = fnv_phys::Filter {
                exclude: vec![fnv_phys::Key::Ref(ref_id)],
                exclude_layers: fnv_phys::layers::object_ignores()
                    .union(fnv_phys::layers::actor_volumes()),
                ..Default::default()
            };
            let floor_z = phys
                .ray([pos[0], pos[1], pos[2] + 64.0], [0.0, 0.0, -1.0], 320.0, filter)
                .map(|hit| hit.point[2]);
            let floor_penetration_units = compute_floor_penetration_units(pos[2], floor_z);
            let oscillation_duration_secs = base.osc.oscillation_duration_secs();
            let prop_edid = sim
                .as_deref()
                .and_then(|s| {
                    let st = s.world.peek(fnv_sim::FormId(ref_id))?;
                    let forms_edid = s.forms.get(st.base).and_then(|b| b.edid.clone());
                    Some(if let Some(pw) = play_world.as_deref() {
                        canonical_species_edid(pw.0.lo, forms_edid.as_deref(), st.base)
                    } else {
                        forms_edid
                            .filter(|e| !e.is_empty())
                            .unwrap_or_else(|| format!("{:08X}", st.base.0))
                    })
                })
                .unwrap_or_else(|| format!("{ref_id:08X}"));
            emit_physics_prop_sample_with_floor_penetration(
                ref_id,
                &prop_edid,
                angle_deg,
                base.peak_angle_deg,
                oscillation_duration_secs,
                None,
                lin_disp,
                floor_penetration_units,
                false,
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
            Some(0.75),
            lookup_pcm_for_line(sp_a, info_a, Some("voice/line_a.mp3"), 10.0),
        );
        assert_eq!(payload_a["dialogue_speaker_edid"], "SynthSpeaker");
        assert_eq!(payload_a["response_index"], 0);
        assert_eq!(payload_a["lip_sync_active_fraction"], 0.75);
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
            None,
            silent_restart_pcm,
        );
        assert!(payload_silent_restart.get("lip_sync_active_fraction").is_none());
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

    #[test]
    fn format_line_emits_ts_ms_t_event_metrics_and_flat_fields() {
        let line = format_line(
            12.345,
            "weapon_pose_sample",
            &serde_json::json!({
                "perspective": "1p",
                "attach_bone": "Bip01 L Hand",
                "upright_dot": 0.98,
            }),
        );
        let raw = line.strip_prefix(TELEMETRY_PREFIX).expect("prefix");
        let v: serde_json::Value = serde_json::from_str(raw).expect("valid json");
        assert_eq!(v["t"], 12.345);
        assert_eq!(v["ts_ms"], 12345);
        assert_eq!(v["event"], "weapon_pose_sample");
        assert_eq!(v["metrics"]["attach_bone"], "Bip01 L Hand");
        assert_eq!(v["attach_bone"], "Bip01 L Hand");
        assert_eq!(v["perspective"], "1p");
    }

    #[test]
    fn racemenu_mesh_metrics_compute_real_hashes_ratios_penetration_and_rms() {
        // Synthetic unit box head: X in [-5, 5] (w=10), Y in [-6, 6] (d=12), Z in [-7, 7] (h=14).
        let head = vec![
            [-5.0, -6.0, -7.0],
            [5.0, -6.0, -7.0],
            [5.0, 6.0, -7.0],
            [-5.0, 6.0, -7.0],
            [-5.0, -6.0, 7.0],
            [5.0, -6.0, 7.0],
            [5.0, 6.0, 7.0],
            [-5.0, 6.0, 7.0],
        ];
        let (hw, dw) = compute_head_aabb_ratios(&head);
        assert!((hw - 1.4).abs() < 1e-4, "expected H/W=1.4 got {hw}");
        assert!((dw - 1.2).abs() < 1e-4, "expected D/W=1.2 got {dw}");

        // Distinct deformed mesh must change vertex hash and produce exact RMS delta.
        let deformed: Vec<[f32; 3]> = head.iter().map(|v| [v[0] + 0.3, v[1], v[2]]).collect();
        assert_ne!(hash_vertices_fnv1a(&head), hash_vertices_fnv1a(&deformed));
        let rms = compute_vertex_rms_delta(&head, &deformed);
        assert!((rms - 0.3).abs() < 1e-4, "expected rms=0.3 got {rms}");

        // Hair cap outside the skull core -> 0% penetration, valid attach offset.
        let outer_hair = vec![[0.0, 0.0, 8.0], [3.0, 0.0, 7.5], [-3.0, 0.0, 7.5]];
        let (pen_outer, valid_outer) = compute_hair_skull_penetration(&head, &outer_hair);
        assert_eq!(pen_outer, 0.0);
        assert!(valid_outer);

        // Hair vertices buried at skull center -> 100% penetration.
        let inner_hair = vec![[0.0, 0.0, 0.0], [0.5, 0.5, 0.5]];
        let (pen_inner, _) = compute_hair_skull_penetration(&head, &inner_hair);
        assert_eq!(pen_inner, 1.0);
    }

    #[test]
    fn voice_sample_includes_pcm_sample_rate_clipping_and_nan_counts() {
        let base = tes4_race_plugin("SynthVoice.esm", &[], 0x0000_1200, "SynthRace", "Race");
        let plugins = [base];
        let lo = fnv_esm::LoadOrder::new(&plugins).expect("load order");
        let samples = [0.5f32, -0.5, 1.0, f32::NAN];
        let stats = compute_pcm_stats(&samples, 22_050, 1);
        assert_eq!(stats.sample_rate, 22_050);
        assert_eq!(stats.clip_count, 1);
        assert_eq!(stats.non_finite_count, 1);
        let payload = build_dialogue_voice_sample(
            &lo,
            fnv_sim::FormId(0x0000_5500),
            None,
            fnv_sim::FormId(0x0000_7700),
            0,
            Some("voice/test.mp3"),
            2.0,
            true,
            time_weighted_lip_fraction(0.6, 1.0),
            Some(stats),
        );
        assert_eq!(payload["pcm_sample_rate_hz"], 22_050);
        assert!((payload["pcm_clipping_fraction"].as_f64().unwrap() - 0.25).abs() < 1e-6);
        assert_eq!(payload["pcm_nan_samples"], 1);
        assert!((payload["lip_sync_active_fraction"].as_f64().unwrap() - 0.6).abs() < 1e-6);
    }

    #[test]
    fn signed_ground_clearance_detects_below_ground_and_absent_surface() {
        // Above ground: positive clearance, no void fall.
        let (c_above, vf_above) = compute_signed_ground_clearance(Some(128.0), Some(100.0));
        assert_eq!(c_above, Some(28.0));
        assert!(!vf_above);

        // Slightly below ground: negative signed clearance (never abs()!).
        let (c_below, vf_below) = compute_signed_ground_clearance(Some(90.0), Some(100.0));
        assert_eq!(c_below, Some(-10.0));
        assert!(!vf_below);

        // Deep below ground: negative signed clearance + void_fall_detected = true.
        let (c_void, vf_void) = compute_signed_ground_clearance(Some(-50.0), Some(100.0));
        assert_eq!(c_void, Some(-150.0));
        assert!(vf_void);

        // Absent player or absent surface hit: clearance is None (never substituted with dest_z).
        assert_eq!(compute_signed_ground_clearance(None, Some(100.0)), (None, false));
        assert_eq!(compute_signed_ground_clearance(Some(100.0), None), (None, false));
    }

    #[test]
    fn time_weighted_lip_fraction_returns_ratio_and_none_when_zero_duration() {
        assert_eq!(time_weighted_lip_fraction(0.0, 0.0), None);
        assert_eq!(time_weighted_lip_fraction(0.5, -1.0), None);
        let frac = time_weighted_lip_fraction(0.75, 2.0).expect("valid ratio");
        assert!((frac - 0.375).abs() < 1e-6);
    }

    #[test]
    fn wave3_domain_emitters_noop_when_disabled_and_serialize_when_enabled() {
        let tmp = std::env::temp_dir().join(format!("nvf-obl-w3-tel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("mkdir");
        let log_path = tmp.join("w3.jsonl");

        // Disabled -> zero bytes written.
        disable();
        emit_menu_action("options", true, "title_menu", "options");
        emit_bow_shot_event(Some(true), 1.0, 1800.0, 18.0);
        assert!(!log_path.exists());

        // Enabled -> all Wave 3 domain emitters write valid JSONL with ts_ms + flat fields.
        init(Some(&log_path));
        emit_screen_state_full("title_menu", false, 0.0, "", false, true);
        emit_menu_action("new", true, "title_menu", "gameplay");
        emit_racemenu_head_state(&RacemenuHeadSample {
            race_edid: "SynthRace",
            female: true,
            head_nif: "head.nif",
            hair_nif: "hair.nif",
            head_vertex_hash: 0x1122_3344,
            facegen_preset_hash: 0x5566_7788,
            head_height_width_ratio: 1.35,
            head_depth_width_ratio: 1.15,
            hair_skull_penetration_fraction: 0.01,
            hair_attach_offset_valid: true,
            slider_vertex_rms_delta: 0.12,
            playable_race_count: 10,
            committed: true,
        });
        emit_audio_distance_sample(fnv_sim::FormId(0x0000_1234), 400.0, 0.5);
        emit_physics_prop_sample(
            0x0000_2345,
            "PropA",
            14.0,
            22.0,
            Some(1.5),
            Some(false),
            0.2,
            Some(false),
            true,
        );
        emit_ai_combat_strike("SynthBandit", false);
        emit_crime_telemetry(&CrimeTelemetry {
            kind: "pay_fine",
            guard_ref: Some(fnv_sim::FormId(0x0000_6789)),
            bounty: 0,
            bounty_delta: -100,
            gold_delta: -100,
            stolen_confiscated: true,
            guard_alerted: false,
            guard_in_combat: false,
            guard_weapon_drawn: false,
            arrest_options: 3,
            elapsed_secs: 2.0,
        });
        emit_weapon_pose_sample(&WeaponPoseSample {
            perspective: "1p",
            weapon_kind: "Bow",
            weapon_edid: "SynthBow",
            attach_bone: "Bip01 L Hand",
            in_hand: true,
            upright_dot: 0.99,
            forward_dot: 0.98,
            aim_axis: [0.0, 1.0, 0.0],
            local_pos: [1.0, 2.0, 3.0],
            local_rot_quat: [0.0, 0.0, 0.0, 1.0],
            equipped_armor_form_ids: Some(vec!["00001234".to_string()]),
        });
        emit_bow_shot_event(Some(true), 0.95, 1750.0, 20.0);
        emit_lodged_arrow_event(0x0000_8801, 0x0000_8802, true, true, false, 24, 25);
        emit_magic_cast_event(&MagicCastTelemetry {
            cast_id: 1,
            projectile_id: Some(77),
            caster: fnv_sim::FormId::PLAYER_REF.0,
            spell_id: 0x0000_3456,
            spell_edid: Some("SynthFlare"),
            school: "Destruction",
            magicka_cost: 12.0,
            projectile_speed: Some(900.0),
            duration_secs: 1.0,
            player_hp_delta: 0.0,
            active_shield_magnitude: 0.0,
            summon_spawned: false,
            summon_spawn_distance_units: None,
            light_effect_active: false,
        });
        emit_magic_impact_event(
            Some(1),
            Some(77),
            fnv_sim::FormId::PLAYER_REF.0,
            0x0000_3456,
            Some("SynthFlare"),
            Some(0.45),
            -15.0,
            Some(900.0),
        );
        emit_potion_consume_event("SynthPotion", false, true, false, 1, -1, 20.0, 0.0, 0.0, Some(true));
        emit_inventory_action_event("drop", 0x0000_9901, Some(0x0000_9902), true, true, 5, 4);
        emit_craft_action_event("alchemy", -2, 1, 0.0, true, false, 0, false);
        emit_cell_teleport_event("coc", "SynthCell", true, 0x0000_4567, "SynthCell", false, Some(0.5), false);
        emit_fast_travel_event(true, Some(2.5), "SynthDest");
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read w3.jsonl");
        let events: Vec<String> = text
            .lines()
            .map(|l| {
                let v: serde_json::Value =
                    serde_json::from_str(l.strip_prefix(TELEMETRY_PREFIX).unwrap()).unwrap();
                assert!(v.get("ts_ms").and_then(|x| x.as_u64()).is_some());
                v["event"].as_str().unwrap().to_string()
            })
            .collect();
        assert_eq!(events.len(), 17);
        for req in [
            "screen_state",
            "menu_action",
            "racemenu_head_state",
            "audio_distance_sample",
            "physics_prop_sample",
            "ai_combat_strike",
            "crime_telemetry",
            "weapon_pose_sample",
            "bow_shot_event",
            "lodged_arrow_event",
            "magic_cast_event",
            "magic_impact_event",
            "potion_consume_event",
            "inventory_action_event",
            "craft_action_event",
            "cell_teleport_event",
            "fast_travel_event",
        ] {
            assert!(events.iter().any(|e| e == req), "missing event {req}");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn r3_negative_controls_for_guard_draw_acks_identities_clock_and_lip_finalization() {
        let tmp = std::env::temp_dir().join(format!("nvf-obl-r3-neg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("mkdir");
        let log_path = tmp.join("r3.jsonl");
        init(Some(&log_path));

        // 1. Equipped weapon with WeaponHold.drawn == false reports guard_weapon_drawn == false;
        //    non-resisted guard is never in resisted_arrest_guards_snapshot().
        clear_resisted_arrest_guards();
        let guard_a = fnv_sim::FormId(0x0000_6100);
        let guard_b = fnv_sim::FormId(0x0000_6101);
        update_actor_weapon_drawn(guard_a, false);
        assert!(!actor_weapon_drawn(guard_a), "holstered WeaponHold must report drawn=false");
        assert!(resisted_arrest_guards_snapshot().is_empty(), "non-resisted guard must not be tracked");
        record_resisted_arrest_guards(guard_a, &[]);
        assert!(resisted_arrest_guards_snapshot().contains(&guard_a));
        assert!(!resisted_arrest_guards_snapshot().contains(&guard_b));
        clear_resisted_arrest_guards();

        // 2. Rejected bow draw animation / unplayed potion SFX must NOT report true.
        reset_bow_draw_anim_ack();
        ack_bow_draw_anim_played(false);
        assert_eq!(take_bow_draw_anim_ack(), Some(false));
        assert_eq!(take_bow_draw_anim_ack(), None, "unconfirmed draw must return None");
        emit_bow_shot_event(Some(false), 0.5, 900.0, 10.0);

        stage_potion_consume(PendingPotionConsume {
            item_edid: "SynthPot".to_string(),
            sfx_path: "sound\\fx\\missing_potion.wav".to_string(),
            by_hotkey: true,
            active_potion_count: 1,
            count_delta: -1,
            hp_delta: 15.0,
            mp_delta: 0.0,
            sp_delta: 0.0,
        });
        finalize_potion_consume_sfx_for_path("fx\\missing_potion.wav", false);

        // 3. inventory_action_event & lodged_arrow_event carry exact IDs & before/after counts.
        emit_inventory_action_event("drop", 0x0000_AA01, Some(0x0000_AA02), true, true, 5, 4);
        emit_lodged_arrow_event(0x0000_BB01, 0x0000_BB02, false, true, true, 24, 25);

        // 4. Failed advance_hours (None) omits game_hours_advanced from fast_travel_event.
        emit_fast_travel_event(true, None, "SynthDest");
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read r3.jsonl");
        let parsed: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l.strip_prefix(TELEMETRY_PREFIX).unwrap()).unwrap())
            .collect();
        assert_eq!(parsed.len(), 5);
        assert_eq!(parsed[0]["event"], "bow_shot_event");
        assert_eq!(parsed[0]["draw_anim_played"], false);
        assert_eq!(parsed[1]["event"], "potion_consume_event");
        assert_eq!(parsed[1]["drink_sfx_played"], false);
        assert_eq!(parsed[1]["by_hotkey"], true);
        assert_eq!(parsed[2]["event"], "inventory_action_event");
        assert_eq!(parsed[2]["item_form_id"], "0000AA01");
        assert_eq!(parsed[2]["world_ref_id"], "0000AA02");
        assert_eq!(parsed[2]["count_before"], 5);
        assert_eq!(parsed[2]["count_after"], 4);
        assert_eq!(parsed[2]["item_count"], 4);
        assert_eq!(parsed[3]["event"], "lodged_arrow_event");
        assert_eq!(parsed[3]["arrow_ref_id"], "0000BB01");
        assert_eq!(parsed[3]["ammo_form_id"], "0000BB02");
        assert_eq!(parsed[3]["arrow_count_before"], 24);
        assert_eq!(parsed[3]["arrow_count_after"], 25);
        assert_eq!(parsed[3]["arrow_count"], 25);
        assert_eq!(parsed[4]["event"], "fast_travel_event");
        assert!(
            parsed[4].get("game_hours_advanced").is_none(),
            "failed advance_hours must omit game_hours_advanced"
        );

        // 5. Lip accumulator with active initial frames + long silent tail emits reduced finalized fraction.
        let base = tes4_race_plugin("SynthLipFin.esm", &[], 0x0000_1200, "SynthRace", "Race");
        let plugins = [base];
        let lo = fnv_esm::LoadOrder::new(&plugins).expect("load order");
        let mut accum = HashMap::new();
        let key: LipPlaybackKey = (0x5500, 0x7700, 0, "voice/tail.mp3".to_string(), 1.0f64.to_bits());
        accum.insert(
            key,
            LipPlaybackRecord {
                speaker: fnv_sim::FormId(0x5500),
                speaker_base: None,
                info: fnv_sim::FormId(0x7700),
                response: 0,
                clip_path: "voice/tail.mp3".to_string(),
                started_at: 1.0,
                active_secs: 0.5,
                total_secs: 2.5,
                last_lip_active: false,
            },
        );
        let finalized = finalize_inactive_lip_playbacks(&mut accum, &[], &lo);
        assert_eq!(finalized.len(), 1);
        assert!(accum.is_empty());
        let frac = finalized[0]["lip_sync_active_fraction"].as_f64().unwrap();
        assert!((frac - 0.2).abs() < 1e-5, "expected finalized 0.5/2.5=0.2 got {frac}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sound_path_tap_matches_relative_prefixed_folder_and_missing_paths() {
        let tmp = std::env::temp_dir().join(format!("nvf-obl-r4-sfx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("mkdir");
        let log_path = tmp.join("r4_sfx.jsonl");

        // Disabled -> staging & finalizing are pure no-ops, creating no log file.
        disable();
        stage_potion_consume(PendingPotionConsume {
            item_edid: "SynthPotDisabled".to_string(),
            sfx_path: "fx\\beep.wav".to_string(),
            by_hotkey: false,
            active_potion_count: 1,
            count_delta: -1,
            hp_delta: 10.0,
            mp_delta: 0.0,
            sp_delta: 0.0,
        });
        finalize_potion_consume_sfx_for_path("fx\\beep.wav", true);
        assert!(!log_path.exists());

        // Enabled -> relative, sound\-prefixed, folder, and missing paths all normalize & match.
        init(Some(&log_path));
        for (staged_path, resolved_path, played) in [
            ("fx\\beep.wav", "fx\\beep.wav", true),
            ("Sound/FX/Beep.wav", "fx\\beep.wav", true),
            ("data\\sound\\fx\\takes", "fx\\takes", true),
            ("sound\\fx\\no_such_file.wav", "fx\\no_such_file.wav", false),
        ] {
            stage_potion_consume(PendingPotionConsume {
                item_edid: "SynthPot".to_string(),
                sfx_path: staged_path.to_string(),
                by_hotkey: false,
                active_potion_count: 1,
                count_delta: -1,
                hp_delta: 10.0,
                mp_delta: 0.0,
                sp_delta: 0.0,
            });
            finalize_potion_consume_sfx_for_path(resolved_path, played);
        }
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read r4_sfx.jsonl");
        let parsed: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l.strip_prefix(TELEMETRY_PREFIX).unwrap()).unwrap())
            .collect();
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0]["drink_sfx_played"], true);
        assert_eq!(parsed[1]["drink_sfx_played"], true);
        assert_eq!(parsed[2]["drink_sfx_played"], true);
        assert_eq!(parsed[3]["drink_sfx_played"], false);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn w4_console_open_classifies_as_console_not_inventory_menu() {
        // Positive: open console must classify as "console" even when PlayState::Menu is active.
        assert_eq!(
            classify_screen_state(false, false, false, false, false, false, true, true, false),
            "console"
        );
        assert_eq!(
            classify_screen_state(false, false, false, false, false, false, true, false, false),
            "console"
        );
        // Negative control: closed console in PlayState::Menu still classifies as "inventory_menu".
        assert_eq!(
            classify_screen_state(false, false, false, false, false, false, false, true, false),
            "inventory_menu"
        );
        assert_eq!(
            classify_screen_state(false, false, false, false, false, false, false, false, false),
            "gameplay"
        );
    }

    #[test]
    fn w5_classify_screen_state_loading_beats_gameplay_and_transitions_cleanly() {
        // While loading screen is active, "loading" must beat "gameplay", "console", and "title_menu".
        assert_eq!(
            classify_screen_state(false, false, false, false, false, false, false, false, true),
            "loading"
        );
        assert_eq!(
            classify_screen_state(false, false, true, false, false, false, false, false, true),
            "loading"
        );
        assert_eq!(
            classify_screen_state(false, false, false, false, false, false, true, false, true),
            "loading"
        );
        // Once loading clears, transitions cleanly to "gameplay".
        assert_eq!(
            classify_screen_state(false, false, false, false, false, false, false, false, false),
            "gameplay"
        );
    }

    #[test]
    fn w6_classify_screen_state_intro_beats_pause_and_pause_preserved_without_intro() {
        // Active intro playback holds `paused = true` in `intro.rs`, and must classify as `"intro"`.
        assert_eq!(
            classify_screen_state(false, false, false, false, true, true, false, false, false),
            "intro"
        );
        // Without intro playback, `paused = true` still classifies as `"pause"`.
        assert_eq!(
            classify_screen_state(false, false, false, false, false, true, false, false, false),
            "pause"
        );
    }

    #[test]
    fn w4_deferred_teleport_waits_for_settle_and_resolves_exterior_cell_form_id() {
        // Negative control: while loading cover is active, teleport is Waiting.
        assert_eq!(
            evaluate_teleport_settle(
                true,
                true,
                true,
                0x0000_9911,
                Some(0x0000_003C),
                Some((1, 1)),
                Some(0x0002_60E5),
                0x0000_003C,
                [100.0, 200.0, -600.0],
                None,
                0x0000_003C,
                [4200.0, 4200.0, 120.0],
                Some(0x0000_9911),
                3,
            ),
            TeleportSettleState::Waiting
        );
        // Negative control: missing location/player/phys never settles as Arrived.
        assert_eq!(
            evaluate_teleport_settle(
                false,
                false,
                true,
                0x0000_9911,
                Some(0x0000_003C),
                Some((1, 1)),
                Some(0x0002_60E5),
                0x0000_003C,
                [100.0, 200.0, -600.0],
                None,
                0x0000_003C,
                [4200.0, 4200.0, 120.0],
                Some(0x0000_9911),
                10,
            ),
            TeleportSettleState::Waiting
        );
        // Negative control: cow moving >16u in the same world to the WRONG grid cell (2, 1)
        // instead of target (1, 1) must stay Waiting and then TimedOut (never Arrived).
        assert_eq!(
            evaluate_teleport_settle(
                false,
                true,
                true,
                0x0000_9911,
                Some(0x0000_003C),
                Some((1, 1)),
                None,
                0x0000_003C,
                [100.0, 200.0, 100.0],
                None,
                0x0000_003C,
                [8300.0, 4200.0, 120.0],
                Some(0x0000_9922),
                20,
            ),
            TeleportSettleState::Waiting
        );
        assert_eq!(
            evaluate_teleport_settle(
                false,
                true,
                true,
                0x0000_9911,
                Some(0x0000_003C),
                Some((1, 1)),
                None,
                0x0000_003C,
                [100.0, 200.0, 100.0],
                None,
                0x0000_003C,
                [8300.0, 4200.0, 120.0],
                Some(0x0000_9922),
                120,
            ),
            TeleportSettleState::TimedOut
        );
        // Negative control: missing observed exterior CELL FormID (None) never settles as Arrived.
        assert_eq!(
            evaluate_teleport_settle(
                false,
                true,
                true,
                0x0000_9911,
                Some(0x0000_003C),
                Some((1, 1)),
                Some(0x0002_60E5),
                0x0000_003C,
                [100.0, 200.0, -600.0],
                None,
                0x0000_003C,
                [4200.0, 4200.0, 120.0],
                None,
                10,
            ),
            TeleportSettleState::Waiting
        );
        // Negative control: wrong interior never settles and times out at 120 frames.
        assert_eq!(
            evaluate_teleport_settle(
                false,
                true,
                false,
                0x0002_60E5,
                None,
                None,
                Some(0x0001_0001),
                0x0000_003C,
                [100.0, 200.0, -600.0],
                Some(0x0001_0001),
                0x0000_003C,
                [100.0, 200.0, -600.0],
                Some(0x0001_0001),
                120,
            ),
            TeleportSettleState::TimedOut
        );
        // Positive: after loading finishes and location is exterior at exact target grid (1, 1), Arrives.
        assert_eq!(
            evaluate_teleport_settle(
                false,
                true,
                true,
                0x0000_9911,
                Some(0x0000_003C),
                Some((1, 1)),
                Some(0x0002_60E5),
                0x0000_003C,
                [100.0, 200.0, -600.0],
                None,
                0x0000_003C,
                [4200.0, 4200.0, 120.0],
                Some(0x0000_9911),
                4,
            ),
            TeleportSettleState::Arrived
        );
        // Exterior CELL FormID resolution returns Some(CELL) on hit and None on miss (no fallback).
        let mut grid = std::collections::BTreeMap::new();
        grid.insert((1, 1), 0x0000_9911);
        assert_eq!(
            resolve_exterior_cell_form_id(&grid, [4200.0, 4200.0, 120.0]),
            Some(0x0000_9911)
        );
        assert_eq!(
            resolve_exterior_cell_form_id(&grid, [90_000.0, 90_000.0, 120.0]),
            None
        );
        // Signed clearance with 64u ray hits the real floor (0.5u above), not a +211u ceiling.
        let (clr, void_fall) = compute_signed_ground_clearance(Some(100.5), Some(100.0));
        assert_eq!(clr, Some(0.5));
        assert!(!void_fall);
    }

    #[test]
    fn w4_weapon_pose_sample_serializes_equipped_armor_form_ids_and_options_persisted() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!(
            "nvf_obl_telemetry_w4_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let log_path = tmp.join("w4.jsonl");
        init(Some(&log_path));
        emit_weapon_pose_sample(&WeaponPoseSample {
            perspective: "1p",
            weapon_kind: "Blade1H",
            weapon_edid: "SynthDagger",
            attach_bone: "Weapon",
            in_hand: true,
            upright_dot: 0.96,
            forward_dot: 0.97,
            aim_axis: [0.0, 1.0, 0.0],
            local_pos: [0.0, 0.0, 0.0],
            local_rot_quat: [0.0, 0.0, 0.0, 1.0],
            equipped_armor_form_ids: Some(vec!["00010001".to_string(), "00010002".to_string()]),
        });
        // Negative control: unavailable equipment (None) omits key; sheathed in_hand=false recorded.
        emit_weapon_pose_sample(&WeaponPoseSample {
            perspective: "1p",
            weapon_kind: "Blade1H",
            weapon_edid: "SynthDagger",
            attach_bone: "Weapon",
            in_hand: false,
            upright_dot: 0.96,
            forward_dot: 0.97,
            aim_axis: [0.0, 1.0, 0.0],
            local_pos: [0.0, 0.0, 0.0],
            local_rot_quat: [0.0, 0.0, 0.0, 1.0],
            equipped_armor_form_ids: None,
        });
        emit_weapon_pose_sample(&WeaponPoseSample {
            perspective: "1p",
            weapon_kind: "Blade1H",
            weapon_edid: "SynthDagger",
            attach_bone: "Weapon",
            in_hand: true,
            upright_dot: 0.96,
            forward_dot: 0.97,
            aim_axis: [0.0, 1.0, 0.0],
            local_pos: [0.0, 0.0, 0.0],
            local_rot_quat: [0.0, 0.0, 0.0, 1.0],
            equipped_armor_form_ids: Some(Vec::new()),
        });
        // Runtime options_state uses runtime_* keys; options_persisted uses ini_* keys.
        emit_options_state(true, "classic", true);
        emit_options_persisted(Some(false), Some("ClassicPgrd"), false);
        emit_options_persisted(None, None, false);
        // Generic dynamic clutter sample omits unsupported oscillation/anchor/tunnel fields
        // and carries is_swing_rig=false; swing-rig sample carries is_swing_rig=true.
        emit_physics_prop_sample(0x0000_7777, "SynthClutter", 12.5, 18.0, None, None, 4.2, None, false);
        emit_physics_prop_sample(0x0000_8888, "SynthSwing", 20.0, 35.0, None, Some(false), 40.0, None, true);
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read w4.jsonl");
        let parsed: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l.strip_prefix(TELEMETRY_PREFIX).unwrap()).unwrap())
            .collect();
        assert_eq!(parsed.len(), 8);
        assert_eq!(parsed[0]["event"], "weapon_pose_sample");
        assert_eq!(parsed[0]["in_hand"], true);
        assert_eq!(
            parsed[0]["equipped_armor_form_ids"],
            serde_json::json!(["00010001", "00010002"])
        );
        assert_eq!(parsed[1]["in_hand"], false);
        assert!(parsed[1].get("equipped_armor_form_ids").is_none());
        assert_eq!(parsed[2]["in_hand"], true);
        assert_eq!(parsed[2]["equipped_armor_form_ids"], serde_json::json!([]));

        assert_eq!(parsed[3]["event"], "options_state");
        assert_eq!(parsed[3]["runtime_show_first_person_body"], true);
        assert_eq!(parsed[3]["runtime_oblivion_nav_mode"], "classic");
        assert!(parsed[3].get("ini_show_first_person_body").is_none());
        assert!(parsed[3].get("ini_oblivion_nav_mode").is_none());

        assert_eq!(parsed[4]["event"], "options_persisted");
        assert_eq!(parsed[4]["ini_show_first_person_body"], false);
        assert_eq!(parsed[4]["ini_oblivion_nav_mode"], "ClassicPgrd");
        assert_eq!(parsed[4]["first_person_torso_visible"], false);
        assert_eq!(parsed[5]["event"], "options_persisted");
        assert!(parsed[5].get("ini_show_first_person_body").is_none());
        assert!(parsed[5].get("ini_oblivion_nav_mode").is_none());

        assert_eq!(parsed[6]["event"], "physics_prop_sample");
        assert_eq!(parsed[6]["is_swing_rig"], false);
        assert_eq!(parsed[6]["angular_deg"], 12.5);
        assert_eq!(parsed[6]["peak_angular_displacement_deg"], 18.0);
        assert!(parsed[6].get("oscillation_duration_secs").is_none());
        assert!(parsed[6].get("anchor_detached").is_none());
        assert!(parsed[6].get("tunneled_below_floor").is_none());

        assert_eq!(parsed[7]["event"], "physics_prop_sample");
        assert_eq!(parsed[7]["is_swing_rig"], true);
        assert_eq!(parsed[7]["anchor_detached"], false);
        assert!(parsed[7].get("oscillation_duration_secs").is_none());
        assert!(parsed[7].get("tunneled_below_floor").is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn w4_canonical_species_edid_prefers_edid_over_hex_fallback() {
        use fnv_esm::raw::Subrecord;
        let hdr_payload = fnv_esm::raw::write_subrecords(&[Subrecord {
            sig: *b"HEDR",
            data: vec![0; 12],
            extended: false,
        }]);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(hdr_payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&hdr_payload);

        let crea_payload = fnv_esm::raw::write_subrecords(&[Subrecord {
            sig: *b"EDID",
            data: b"SynthCreatureAlpha\0".to_vec(),
            extended: false,
        }]);
        let mut rec = Vec::new();
        rec.extend_from_slice(b"CREA");
        rec.extend_from_slice(&(crea_payload.len() as u32).to_le_bytes());
        rec.extend_from_slice(&0u32.to_le_bytes());
        rec.extend_from_slice(&0x0000_5511u32.to_le_bytes());
        rec.extend_from_slice(&0u32.to_le_bytes());
        rec.extend_from_slice(&crea_payload);

        let grup_size = (20 + rec.len()) as u32;
        bytes.extend_from_slice(b"GRUP");
        bytes.extend_from_slice(&grup_size.to_le_bytes());
        bytes.extend_from_slice(b"CREA");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&rec);

        let plugin = fnv_esm::Plugin::parse(&bytes, "SynthEco.esp".into())
            .expect("synthetic CREA plugin parses");
        let plugins = [plugin];
        let lo = fnv_esm::LoadOrder::new(&plugins).expect("load order");
        // Positive: resolves canonical EDID from LoadOrder even when FormIndex has no entry.
        assert_eq!(
            canonical_species_edid(&lo, None, fnv_sim::FormId(0x0000_5511)),
            "SynthCreatureAlpha"
        );
        // Negative control: absent EDID falls back to 8-char hex FormID.
        assert_eq!(
            canonical_species_edid(&lo, None, fnv_sim::FormId(0x0000_9999)),
            "00009999"
        );
    }

    #[test]
    fn w5_species_display_name_resolves_full_override_and_edid_fallback() {
        use fnv_esm::raw::Subrecord;
        let make_crea_plugin = |name: &str, masters: &[&str], form_id: u32, edid: &str, full: Option<&str>| {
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

            let mut subs = Vec::new();
            if !edid.is_empty() {
                let mut e = edid.as_bytes().to_vec();
                e.push(0);
                subs.push(Subrecord { sig: *b"EDID", data: e, extended: false });
            }
            if let Some(f) = full {
                let mut fd = f.as_bytes().to_vec();
                fd.push(0);
                subs.push(Subrecord { sig: *b"FULL", data: fd, extended: false });
            }
            let payload = fnv_esm::raw::write_subrecords(&subs);
            let mut rec = Vec::new();
            rec.extend_from_slice(b"CREA");
            rec.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            rec.extend_from_slice(&0u32.to_le_bytes());
            rec.extend_from_slice(&form_id.to_le_bytes());
            rec.extend_from_slice(&0u32.to_le_bytes());
            rec.extend_from_slice(&payload);

            let grup_size = (20 + rec.len()) as u32;
            bytes.extend_from_slice(b"GRUP");
            bytes.extend_from_slice(&grup_size.to_le_bytes());
            bytes.extend_from_slice(b"CREA");
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&rec);

            fnv_esm::Plugin::parse(&bytes, name.into()).expect("synthetic CREA plugin")
        };

        // 1. Base plugin provides FULL display name.
        let base_only = [make_crea_plugin("Base.esm", &[], 0x0000_6001, "SynthFaunaEdid", Some("Meadow Stag"))];
        let lo_base = fnv_esm::LoadOrder::new(&base_only).expect("base lo");
        assert_eq!(
            species_display_name(&lo_base, Some("SynthFaunaEdid"), fnv_sim::FormId(0x0000_6001)),
            "Meadow Stag"
        );

        // 2. Override plugin renames/translates FULL display name; 3. Record with EDID only falls back to EDID.
        let base = make_crea_plugin("Base.esm", &[], 0x0000_6001, "SynthFaunaEdid", Some("Meadow Stag"));
        let ovr = make_crea_plugin("Trans.esp", &["Base.esm"], 0x0000_6001, "SynthFaunaEdid", Some("Cerf des Pres"));
        let no_full = make_crea_plugin("NoFull.esp", &["Base.esm"], 0x0000_6002, "SynthNoFullEdid", None);
        let stacked = [base, ovr, no_full];
        let lo_stacked = fnv_esm::LoadOrder::new(&stacked).expect("stacked lo");
        assert_eq!(
            species_display_name(&lo_stacked, Some("SynthFaunaEdid"), fnv_sim::FormId(0x0000_6001)),
            "Cerf des Pres"
        );
        assert_eq!(
            species_display_name(&lo_stacked, None, fnv_sim::FormId(0x0000_6002)),
            "SynthNoFullEdid"
        );
        assert_eq!(
            species_display_name(&lo_stacked, None, fnv_sim::FormId(0x0000_9998)),
            "00009998"
        );
    }

    #[test]
    fn w5_floor_penetration_units_measures_real_floor_crossing_and_missing_floor() {
        // Resting above floor -> 0.0 penetration.
        assert_eq!(compute_floor_penetration_units(105.0, Some(100.0)), Some(0.0));
        assert_eq!(compute_floor_penetration_units(100.0, Some(100.0)), Some(0.0));
        // Dipping below floor -> exact positive penetration depth.
        let pen = compute_floor_penetration_units(96.25, Some(100.0)).expect("positive penetration");
        assert!((pen - 3.75).abs() < 1e-4, "expected 3.75, got {pen}");
        // Missing floor sample -> None (never fabricated).
        assert_eq!(compute_floor_penetration_units(96.25, None), None);
    }

    #[test]
    fn w5_r2_options_persisted_omits_unobserved_torso_visibility_and_preserves_live_value() {
        // (a) Startup/disk-only without player body omits `first_person_torso_visible`.
        let disk_only = build_options_persisted_payload(Some(true), Some("Navmesh"), None);
        assert_eq!(disk_only["ini_show_first_person_body"], true);
        assert_eq!(disk_only["ini_oblivion_nav_mode"], "Navmesh");
        assert!(
            disk_only.get("first_person_torso_visible").is_none(),
            "disk-only poll must omit first_person_torso_visible when unobserved"
        );

        // (b) Live gameplay with visible torso + changed INI emits `true` cleanly.
        let live_visible = build_options_persisted_payload(Some(true), Some("ClassicPgrd"), Some(true));
        assert_eq!(live_visible["ini_show_first_person_body"], true);
        assert_eq!(live_visible["ini_oblivion_nav_mode"], "ClassicPgrd");
        assert_eq!(live_visible["first_person_torso_visible"], true);
    }

    #[test]
    fn w5_clutter_oscillation_tracker_rejects_monotonic_slide_and_measures_reversals() {
        let row_major = |q: bevy::prelude::Quat| -> [f32; 9] {
            let m = bevy::prelude::Mat3::from_quat(q).to_cols_array();
            [m[0], m[3], m[6], m[1], m[4], m[7], m[2], m[5], m[8]]
        };
        let id_rot = row_major(bevy::prelude::Quat::IDENTITY);

        // 1. Monotonic linear slide without any velocity sign reversal -> None.
        let mut mono = ClutterOscillationTracker::default();
        mono.record_sample(1.0, [0.0, 0.0, 10.0], id_rot);
        mono.record_sample(1.1, [5.0, 0.0, 10.0], id_rot);
        mono.record_sample(1.2, [10.0, 0.0, 10.0], id_rot);
        mono.record_sample(1.3, [15.0, 0.0, 10.0], id_rot);
        assert_eq!(mono.oscillation_duration_secs(), None);

        // 2. Continuous 360° same-direction rotation across 180° -> None (zero false reversals).
        let mut spin = ClutterOscillationTracker::default();
        for step in 0..=12 {
            let t = 1.0 + f64::from(step) * 0.1;
            let rad = (f32::from(step as u16) * 30.0).to_radians();
            spin.record_sample(t, [0.0, 0.0, 10.0], row_major(bevy::prelude::Quat::from_rotation_x(rad)));
        }
        assert_eq!(
            spin.oscillation_duration_secs(),
            None,
            "continuous 360-degree same-direction rotation must not produce false reversals"
        );

        // 3. Pure yaw alternating oscillation around Z -> positive measured span.
        let mut yaw_osc = ClutterOscillationTracker::default();
        yaw_osc.record_sample(2.0, [0.0, 0.0, 10.0], row_major(bevy::prelude::Quat::from_rotation_z(0.0)));
        yaw_osc.record_sample(2.1, [0.0, 0.0, 10.0], row_major(bevy::prelude::Quat::from_rotation_z(15f32.to_radians())));
        yaw_osc.record_sample(2.3, [0.0, 0.0, 10.0], row_major(bevy::prelude::Quat::from_rotation_z(-15f32.to_radians())));
        yaw_osc.record_sample(2.6, [0.0, 0.0, 10.0], row_major(bevy::prelude::Quat::from_rotation_z(10f32.to_radians())));
        let yaw_dur = yaw_osc.oscillation_duration_secs().expect("yaw oscillation span");
        assert!((yaw_dur - 0.5).abs() < 1e-4, "expected 0.5s (2.6 - 2.1), got {yaw_dur}");

        // 4. Genuine alternating tilt oscillation around X -> positive measured span.
        let mut tilt_osc = ClutterOscillationTracker::default();
        tilt_osc.record_sample(3.0, [0.0, 0.0, 10.0], row_major(bevy::prelude::Quat::from_rotation_x(0.0)));
        tilt_osc.record_sample(3.1, [0.0, 0.0, 10.0], row_major(bevy::prelude::Quat::from_rotation_x(20f32.to_radians())));
        tilt_osc.record_sample(3.3, [0.0, 0.0, 10.0], row_major(bevy::prelude::Quat::from_rotation_x(-10f32.to_radians())));
        tilt_osc.record_sample(3.5, [0.0, 0.0, 10.0], row_major(bevy::prelude::Quat::from_rotation_x(12f32.to_radians())));
        let tilt_dur = tilt_osc.oscillation_duration_secs().expect("tilt oscillation span");
        assert!((tilt_dur - 0.4).abs() < 1e-4, "expected 0.4s (3.5 - 3.1), got {tilt_dur}");
    }

    #[test]
    fn w6_lvlc_resolves_concrete_crea_with_winning_override_translated_full_and_chance_none() {
        use fnv_esm::raw::{write_subrecords, Subrecord};
        use fnv_esm::{LoadOrder, Plugin};

        let sub = |sig: [u8; 4], data: &[u8]| Subrecord { sig, data: data.to_vec(), extended: false };
        let make_header = |count: i32, masters: &[&str]| -> Vec<u8> {
            let mut hedr = Vec::new();
            hedr.extend_from_slice(&1.0f32.to_le_bytes());
            hedr.extend_from_slice(&count.to_le_bytes());
            hedr.extend_from_slice(&0x800u32.to_le_bytes());
            let mut subs = vec![sub(*b"HEDR", &hedr)];
            for m in masters {
                let mut z = m.as_bytes().to_vec();
                z.push(0);
                subs.push(sub(*b"MAST", &z));
                subs.push(sub(*b"DATA", &0u64.to_le_bytes()));
            }
            let payload = write_subrecords(&subs);
            let mut out = Vec::new();
            out.extend_from_slice(b"TES4");
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&payload);
            out
        };
        let push_rec = |out: &mut Vec<u8>, sig: &[u8; 4], fid: u32, subs: &[Subrecord]| {
            let payload = write_subrecords(subs);
            out.extend_from_slice(sig);
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&fid.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&payload);
        };
        let lvlo_bytes = |level: u16, form_id: u32| -> [u8; 12] {
            let mut b = [0u8; 12];
            b[0..2].copy_from_slice(&level.to_le_bytes());
            b[4..8].copy_from_slice(&form_id.to_le_bytes());
            b[8..10].copy_from_slice(&1u16.to_le_bytes());
            b
        };

        let crea_a = 0x0000_8101u32;
        let crea_b = 0x0000_8102u32;
        let lvlc_main = 0x0000_8201u32;
        let lvlc_none = 0x0000_8202u32;

        // Base plugin: LVLC -> CREA_A ("SynthElk"), plus 100% chance_none LVLC.
        let mut base_bytes = make_header(4, &[]);
        push_rec(
            &mut base_bytes,
            b"CREA",
            crea_a,
            &[sub(*b"EDID", b"SynthCreaA\0"), sub(*b"FULL", b"SynthElk\0")],
        );
        push_rec(
            &mut base_bytes,
            b"CREA",
            crea_b,
            &[sub(*b"EDID", b"SynthCreaB\0"), sub(*b"FULL", b"SynthHound\0")],
        );
        let lvlo_a = lvlo_bytes(1, crea_a);
        push_rec(
            &mut base_bytes,
            b"LVLC",
            lvlc_main,
            &[
                sub(*b"EDID", b"SynthListMain\0"),
                sub(*b"LVLD", &[0u8]),
                sub(*b"LVLF", &[0u8]),
                sub(*b"LVLO", &lvlo_a),
            ],
        );
        push_rec(
            &mut base_bytes,
            b"LVLC",
            lvlc_none,
            &[
                sub(*b"EDID", b"SynthListNone\0"),
                sub(*b"LVLD", &[100u8]),
                sub(*b"LVLF", &[0u8]),
                sub(*b"LVLO", &lvlo_a),
            ],
        );

        let base_plugins = [Plugin::parse(&base_bytes, "SynthBase.esm".to_string()).expect("base plugin")];
        let base_lo = LoadOrder::new(&base_plugins).expect("base load order");
        let ref_id = fnv_sim::FormId(0x0000_9001);
        let picked = resolve_oblivion_lvlc_to_crea(&base_lo, fnv_sim::FormId(lvlc_main), ref_id, 1);
        assert_eq!(picked, Some(fnv_sim::FormId(crea_a)));
        assert_eq!(species_display_name(&base_lo, None, picked.unwrap()), "SynthElk");

        // 100% chance_none and absent LVLC return None (never fabricate a creature).
        assert_eq!(
            resolve_oblivion_lvlc_to_crea(&base_lo, fnv_sim::FormId(lvlc_none), ref_id, 1),
            None
        );
        assert_eq!(
            resolve_oblivion_lvlc_to_crea(&base_lo, fnv_sim::FormId(0x0000_DEAD), ref_id, 1),
            None
        );

        // Winning override plugin swaps LVLC to CREA_B and translates its FULL name.
        let mut ovr_bytes = make_header(2, &["SynthBase.esm"]);
        let lvlo_b = lvlo_bytes(1, crea_b);
        push_rec(
            &mut ovr_bytes,
            b"CREA",
            crea_b,
            &[sub(*b"EDID", b"SynthCreaB\0"), sub(*b"FULL", b"Loup Synthetique\0")],
        );
        push_rec(
            &mut ovr_bytes,
            b"LVLC",
            lvlc_main,
            &[
                sub(*b"EDID", b"SynthListMain\0"),
                sub(*b"LVLD", &[0u8]),
                sub(*b"LVLF", &[0u8]),
                sub(*b"LVLO", &lvlo_b),
            ],
        );
        let ovr_plugins = [
            Plugin::parse(&base_bytes, "SynthBase.esm".to_string()).expect("base plugin"),
            Plugin::parse(&ovr_bytes, "SynthOverride.esp".to_string()).expect("override plugin"),
        ];
        let ovr_lo = LoadOrder::new(&ovr_plugins).expect("override load order");
        let picked_ovr =
            resolve_oblivion_lvlc_to_crea(&ovr_lo, fnv_sim::FormId(lvlc_main), ref_id, 1);
        assert_eq!(picked_ovr, Some(fnv_sim::FormId(crea_b)));
        assert_eq!(
            species_display_name(&ovr_lo, None, picked_ovr.unwrap()),
            "Loup Synthetique"
        );
    }

    #[test]
    fn w6_r2_projectile_flight_tracker_handles_overlapping_same_spell_reversed_order_unmatched_and_expiry() {
        let mut tracker = ProjectileFlightTracker::default();
        // (a) Two overlapping casts of the SAME spell (distinct monotonic projectile_ids):
        //     projectile 101 launches at t=1.0s (speed 1000), projectile 102 at t=1.4s (speed 1200).
        tracker.record_launch(101, 1.0, 1000.0);
        tracker.record_launch(102, 1.4, 1200.0);
        assert_eq!(tracker.len(), 2);

        // Reversed-order impact: projectile 102 lands first at t=1.65s -> 0.25s flight.
        let (t102, s102) = tracker.take_on_impact(102, 1.65).expect("proj 102 tracked");
        assert!((t102 - 0.25).abs() < 1e-4, "expected 0.25s, got {t102}");
        assert!((s102 - 1200.0).abs() < 1e-4);

        // Projectile 101 lands later at t=2.10s -> 1.10s flight (NOT overwritten by 102!).
        let (t101, s101) = tracker.take_on_impact(101, 2.10).expect("proj 101 tracked");
        assert!((t101 - 1.10).abs() < 1e-4, "expected 1.10s, got {t101}");
        assert!((s101 - 1000.0).abs() < 1e-4);

        // (b) Consumed or unknown projectile_id returns None (never reuses a stale timestamp).
        assert_eq!(tracker.take_on_impact(101, 2.20), None);
        assert_eq!(tracker.take_on_impact(999, 2.20), None);
        assert!(tracker.is_empty());

        // (c) Abandoned projectile older than MAX_FLIGHT_AGE_SECS is pruned cleanly.
        tracker.record_launch(201, 5.0, 800.0);
        tracker.record_launch(202, 32.0, 800.0);
        tracker.prune_expired(36.0);
        assert_eq!(tracker.len(), 1);
        assert_eq!(tracker.take_on_impact(201, 36.0), None);
        let (t202, _) = tracker.take_on_impact(202, 36.5).expect("fresh proj 202 remains");
        assert!((t202 - 4.5).abs() < 1e-4);
    }

    #[test]
    fn w7_d10_exterior_ecology_filter_excludes_interiors_other_worlds_and_over_6000u() {
        let world_a = fnv_sim::FormId(0x00AA_0001);
        let world_b = fnv_sim::FormId(0x00AA_0002);
        let ext_cell_a = fnv_sim::FormId(0x00BB_0001);
        let pers_cell_a = fnv_sim::FormId(0x00BB_0002);
        let ext_cell_b = fnv_sim::FormId(0x00BB_0003);
        let interior_cell = fnv_sim::FormId(0x00CC_0001);

        let mut cell_world = HashMap::new();
        cell_world.insert(ext_cell_a, world_a);
        cell_world.insert(ext_cell_b, world_b);
        let mut world_persistent = HashMap::new();
        world_persistent.insert(world_a, pers_cell_a);

        // Current exterior grid & persistent cells pass; interior, sibling world, and None fail.
        assert!(actor_in_exterior_worldspace(Some(ext_cell_a), world_a, &cell_world, &world_persistent));
        assert!(actor_in_exterior_worldspace(Some(pers_cell_a), world_a, &cell_world, &world_persistent));
        assert!(!actor_in_exterior_worldspace(Some(interior_cell), world_a, &cell_world, &world_persistent));
        assert!(!actor_in_exterior_worldspace(Some(ext_cell_b), world_a, &cell_world, &world_persistent));
        assert!(!actor_in_exterior_worldspace(None, world_a, &cell_world, &world_persistent));

        // Distance gate: creatures within 10_240u (2.5 exterior cell widths) are included;
        // > 10_240u are excluded.
        let origin = [1000.0f32, 2000.0, 0.0];
        let samples = [
            (Some(ext_cell_a), [1500.0f32, 2000.0]),    // 500u, exterior -> counted
            (Some(ext_cell_a), [11_239.0f32, 2000.0]),  // 10_239u, exterior -> counted
            (Some(ext_cell_a), [11_241.0f32, 2000.0]),  // 10_241u, exterior -> excluded
            (Some(interior_cell), [1050.0f32, 2000.0]), // 50u, interior -> excluded
        ];
        let counted: Vec<f32> = samples
            .iter()
            .filter(|&&(cell, _)| {
                actor_in_exterior_worldspace(cell, world_a, &cell_world, &world_persistent)
            })
            .map(|&(_, pos)| ((pos[0] - origin[0]).powi(2) + (pos[1] - origin[1]).powi(2)).sqrt())
            .filter(|&d| d <= EXTERIOR_ECOLOGY_CENSUS_RADIUS_UNITS)
            .collect();
        assert_eq!(counted.len(), 2);
        assert!((counted[0] - 500.0).abs() < 1e-3);
        assert!((counted[1] - 10_239.0).abs() < 1e-3);

        // Cumulative route census: retains unique refs across multi-cell exterior walks,
        // deduplicates repeated observations, and resets cleanly on worldspace change or interior entry.
        let mut census = ExteriorEcologyRouteCensus::default();
        census.begin_world(world_a);
        census.record(fnv_sim::FormId(0x9001), "Wolf".to_string(), 1200.0);
        census.record(fnv_sim::FormId(0x9002), "Mud Crab".to_string(), 8500.0);
        // Second cell along route: 0x9001 re-observed closer, 0x9003 newly discovered.
        census.begin_world(world_a);
        census.record(fnv_sim::FormId(0x9001), "Wolf".to_string(), 600.0);
        census.record(fnv_sim::FormId(0x9003), "Rat".to_string(), 10_000.0);
        let (count, mean_dist, species) = census.summary();
        assert_eq!(count, 3);
        assert!((mean_dist - (600.0 + 8500.0 + 10_000.0) / 3.0).abs() < 1e-3);
        assert_eq!(species.get("Wolf"), Some(&1));
        assert_eq!(species.get("Mud Crab"), Some(&1));
        assert_eq!(species.get("Rat"), Some(&1));

        // Switching to sibling exterior worldspace resets previous world's refs.
        census.begin_world(world_b);
        assert_eq!(census.summary().0, 0);
        census.record(fnv_sim::FormId(0x9004), "Deer".to_string(), 400.0);
        assert_eq!(census.summary().0, 1);

        // Entering an interior resets the exterior route census.
        census.reset();
        assert_eq!(census.summary().0, 0);
    }

    #[test]
    fn w7_d01_disk_options_persisted_fails_closed_when_absent_and_emits_on_disk_changes() {
        let dir = std::env::temp_dir().join(format!("tes4_w7_d01_ini_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ini = dir.join("NVForever.ini");

        // Absent INI file must fail closed (no emission, last_sig stays None).
        let mut last_sig = None;
        assert!(!poll_and_emit_disk_options_persisted(&ini, &mut last_sig));
        assert_eq!(last_sig, None);

        // Unrelated keys only must also fail closed.
        std::fs::write(&ini, "[Display]\nfoo=bar\n").unwrap();
        assert!(!poll_and_emit_disk_options_persisted(&ini, &mut last_sig));
        assert_eq!(last_sig, None);

        // Persisted disk keys emit once on startup, dedupe on repeat, and re-emit on change.
        std::fs::write(
            &ini,
            "[Settings]\nfirst-person-body=1\n[Oblivion]\noblivion_nav_mode=hybrid\n",
        )
        .unwrap();
        assert!(poll_and_emit_disk_options_persisted(&ini, &mut last_sig));
        assert_eq!(last_sig, Some((Some(true), Some("hybrid"))));
        assert!(!poll_and_emit_disk_options_persisted(&ini, &mut last_sig));

        std::fs::write(
            &ini,
            "[Settings]\nfirst-person-body=0\n[Oblivion]\noblivion_nav_mode=navmesh\n",
        )
        .unwrap();
        assert!(poll_and_emit_disk_options_persisted(&ini, &mut last_sig));
        assert_eq!(last_sig, Some((Some(false), Some("navmesh"))));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w7_r2_d08_failed_summon_request_without_confirmed_spawn_never_reports_spawned() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tes4_w7_r2_failed_summon_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("failed_summon.jsonl");
        init(Some(&log_path));

        let mut app = bevy::prelude::App::new();
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Real>::default());
        app.insert_resource(nvf_play::player::Player {
            heading: 0.5,
            pitch: 0.0,
            eye_height: 120.0,
            feet: [100.0, 200.0, 10.0],
            body_eye: None,
            body_view: None,
            placed: None,
        });
        app.add_message::<crate::oblivion_magic::OblivionSpellCastRequest>();
        app.add_message::<crate::oblivion_magic::OblivionMagicProjectileSpawn>();
        app.add_message::<crate::oblivion_magic::OblivionMagicProjectileImpact>();
        app.add_message::<crate::oblivion_magic::OblivionMagicImpactEvent>();
        app.add_message::<crate::oblivion_magic::OblivionSummonSpawnRequest>();
        app.add_message::<crate::oblivion_magic::OblivionSummonSpawned>();
        app.add_systems(bevy::prelude::Update, observe_combat_and_spells);

        let spell = fnv_sim::FormId(0x00AA_5001);
        let crea = fnv_sim::FormId(0x00AA_5002);
        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 101,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: spell,
            school: fnv_game::oblivion_magic::MagicSchool::Conjuration,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
            perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 35.0,
            origin: None,
        });
        // Emit ONLY a spawn request (simulating a spawn that failed/never completed) —
        // NO `OblivionSummonSpawned` completion message.
        app.world_mut().write_message(crate::oblivion_magic::OblivionSummonSpawnRequest {
            cast_id: 101,
            caster: fnv_sim::FormId::PLAYER_REF,
            source_spell: spell,
            target_kind: fnv_game::oblivion_magic::SummonTargetKind::Creature,
            target_form_id: crea,
            target_edid: "SynthSummon".to_string(),
            nif_path: String::new(),
            anim_folder: String::new(),
            kf_clips: Vec::new(),
            allied_to_caster: true,
            duration_secs: 30.0,
        });

        app.update();
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read failed_summon.jsonl");
        let parsed: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
            .map(|j| serde_json::from_str(j).unwrap())
            .collect();
        let cast_ev = parsed
            .iter()
            .find(|v| v["event"] == "magic_cast_event")
            .expect("magic_cast_event emitted");
        assert_eq!(cast_ev["spell_id"], "0x00AA5001");
        assert_eq!(cast_ev["caster"], "0x00000014");
        assert_eq!(cast_ev["summon_spawned"], false);
        assert!(cast_ev["summon_spawn_distance_units"].is_null());
        assert!(
            parsed.iter().all(|v| v["event"] != "magic_summon_event"),
            "failed spawn request must never emit magic_summon_event"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w7_r2_d08_displaced_confirmed_summon_reports_real_observed_distance_not_formula() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tes4_w7_r2_displaced_summon_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("displaced_summon.jsonl");
        init(Some(&log_path));

        let mut app = bevy::prelude::App::new();
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Real>::default());
        app.insert_resource(nvf_play::player::Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 120.0,
            feet: [100.0, 200.0, 10.0],
            body_eye: None,
            body_view: None,
            placed: None,
        });
        app.add_message::<crate::oblivion_magic::OblivionSpellCastRequest>();
        app.add_message::<crate::oblivion_magic::OblivionMagicProjectileSpawn>();
        app.add_message::<crate::oblivion_magic::OblivionMagicProjectileImpact>();
        app.add_message::<crate::oblivion_magic::OblivionMagicImpactEvent>();
        app.add_message::<crate::oblivion_magic::OblivionSummonSpawned>();
        app.add_systems(bevy::prelude::Update, observe_combat_and_spells);

        let spell = fnv_sim::FormId(0x00AA_6001);
        let crea = fnv_sim::FormId(0x00AA_6002);
        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 201,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: spell,
            school: fnv_game::oblivion_magic::MagicSchool::Conjuration,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
            perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 35.0,
            origin: None,
        });
        // Confirmed post-spawn at an actual displaced position exactly 450.0u away (+X)
        // — proving telemetry reports real observed distance (450.0), NOT nominal 94.25u!
        app.world_mut().write_message(crate::oblivion_magic::OblivionSummonSpawned {
            cast_id: 201,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: spell,
            creature_id: crea,
            summon_ref: None,
            spawn_pos: bevy::prelude::Vec3::new(550.0, 200.0, 10.0),
        });

        app.update();
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read displaced_summon.jsonl");
        let parsed: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
            .map(|j| serde_json::from_str(j).unwrap())
            .collect();
        let cast_ev = parsed
            .iter()
            .find(|v| v["event"] == "magic_cast_event")
            .expect("magic_cast_event emitted");
        assert_eq!(cast_ev["summon_spawned"], true);
        let cast_dist = cast_ev["summon_spawn_distance_units"].as_f64().expect("distance");
        assert!((cast_dist - 450.0).abs() < 1e-3, "expected 450.0, got {cast_dist}");

        let summon_ev = parsed
            .iter()
            .find(|v| v["event"] == "magic_summon_event")
            .expect("magic_summon_event emitted");
        assert_eq!(summon_ev["spell_id"], "0x00AA6001");
        assert_eq!(summon_ev["creature_id"], "0x00AA6002");
        assert_eq!(summon_ev["caster"], "0x00000014");
        assert_eq!(summon_ev["summon_spawned"], true);
        let sum_dist = summon_ev["summon_spawn_distance_units"].as_f64().expect("distance");
        assert!((sum_dist - 450.0).abs() < 1e-3, "expected 450.0, got {sum_dist}");

        // Missing caster pose still fails closed (`None`).
        assert_eq!(
            observed_summon_distance_units(None, bevy::prelude::Vec3::new(550.0, 200.0, 10.0)),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w7_r3_d08_overlapping_same_spell_casts_forward_distinct_cast_id_and_projectile_id_to_json() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tes4_w7_r3_corr_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("corr.jsonl");
        init(Some(&log_path));

        let mut app = bevy::prelude::App::new();
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Real>::default());
        app.insert_resource(nvf_play::player::Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 120.0,
            feet: [0.0, 0.0, 0.0],
            body_eye: None,
            body_view: None,
            placed: None,
        });
        app.add_message::<crate::oblivion_magic::OblivionSpellCastRequest>();
        app.add_message::<crate::oblivion_magic::OblivionMagicProjectileSpawn>();
        app.add_message::<crate::oblivion_magic::OblivionMagicProjectileImpact>();
        app.add_message::<crate::oblivion_magic::OblivionMagicImpactEvent>();
        app.add_message::<crate::oblivion_magic::OblivionSummonSpawned>();
        app.add_systems(bevy::prelude::Update, observe_combat_and_spells);

        let proj_spell = fnv_sim::FormId(0x00AA_7001);
        let sum_spell = fnv_sim::FormId(0x00AA_7002);
        let crea_id = fnv_sim::FormId(0x00AA_7003);
        let target = fnv_sim::FormId(0x00AA_7004);

        // Frame 1: two overlapping casts of the SAME Destruction projectile spell (proj 501 & 502)
        // plus a Conjuration summon cast whose confirmed spawn arrives on Frame 2.
        for (cid, pid) in [(1u64, 501u64), (2u64, 502u64)] {
            app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
                cast_id: cid,
                caster: fnv_sim::FormId::PLAYER_REF,
                spell_id: proj_spell,
                school: fnv_game::oblivion_magic::MagicSchool::Destruction,
                delivery: fnv_game::oblivion_magic::CastDelivery::OnTarget,
                perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
                clip_path: "",
                cast_sound_path: String::new(),
                magicka_cost: 15.0,
                origin: None,
            });
            app.world_mut().write_message(crate::oblivion_magic::OblivionMagicProjectileSpawn {
                cast_id: cid,
                projectile_id: pid,
                caster: fnv_sim::FormId::PLAYER_REF,
                spell_id: proj_spell,
                effect_sig: *b"FIDG",
                school: fnv_game::oblivion_magic::MagicSchool::Destruction,
                delivery: fnv_game::oblivion_magic::CastDelivery::OnTarget,
                nif_path: String::new(),
                origin: [0.0; 3],
                velocity: [0.0, 1000.0, 0.0],
                area_radius: 0.0,
                bolt_sound_path: String::new(),
                light_id: fnv_sim::FormId(0),
            });
        }
        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 3,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: sum_spell,
            school: fnv_game::oblivion_magic::MagicSchool::Conjuration,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
            perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 40.0,
            origin: None,
        });
        app.update();

        // Frame 2: impacts land in REVERSED order (502 before 501) and the summon completes!
        for (cid, pid) in [(2u64, 502u64), (1u64, 501u64)] {
            app.world_mut().write_message(crate::oblivion_magic::OblivionMagicProjectileImpact {
                projectile_id: pid,
                spell_id: proj_spell,
                target,
                effect_sig: *b"FIDG",
            });
            app.world_mut().write_message(crate::oblivion_magic::OblivionMagicImpactEvent {
                cast_id: cid,
                caster: fnv_sim::FormId::PLAYER_REF,
                target,
                spell_id: proj_spell,
                position: [0.0, 200.0, 0.0],
                effect_sig: *b"FIDG",
                school: fnv_game::oblivion_magic::MagicSchool::Destruction,
                nif_path: String::new(),
                efsh: None,
                hit_sound_path: String::new(),
                area_sound_path: String::new(),
                outcome: fnv_game::oblivion_magic::EffectExecOutcome::default(),
            });
        }
        app.world_mut().write_message(crate::oblivion_magic::OblivionSummonSpawned {
            cast_id: 3,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: sum_spell,
            creature_id: crea_id,
            summon_ref: None,
            spawn_pos: bevy::prelude::Vec3::new(0.0, 125.0, 0.0),
        });
        app.update();
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read corr.jsonl");
        let parsed: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
            .map(|j| serde_json::from_str(j).unwrap())
            .collect();
        let casts: Vec<&serde_json::Value> = parsed.iter().filter(|v| v["event"] == "magic_cast_event").collect();
        assert_eq!(casts.len(), 3);
        assert_eq!(casts[0]["cast_id"], 1);
        assert_eq!(casts[0]["projectile_id"], 501);
        assert_eq!(casts[1]["cast_id"], 2);
        assert_eq!(casts[1]["projectile_id"], 502);
        assert_eq!(casts[2]["cast_id"], 3);
        assert!(casts[2]["projectile_id"].is_null());

        let impacts: Vec<&serde_json::Value> = parsed.iter().filter(|v| v["event"] == "magic_impact_event").collect();
        assert_eq!(impacts.len(), 2);
        // Reversed arrival: projectile 502 carries cast_id 2; projectile 501 carries cast_id 1.
        assert_eq!(impacts[0]["projectile_id"], 502);
        assert_eq!(impacts[0]["cast_id"], 2);
        assert_eq!(impacts[1]["projectile_id"], 501);
        assert_eq!(impacts[1]["cast_id"], 1);

        let summons: Vec<&serde_json::Value> = parsed.iter().filter(|v| v["event"] == "magic_summon_event").collect();
        assert_eq!(summons.len(), 1);
        assert_eq!(summons[0]["cast_id"], 3);
        assert!((summons[0]["summon_spawn_distance_units"].as_f64().unwrap() - 125.0).abs() < 1e-3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w7_r4_d08_delayed_summon_a_during_cast_b_and_failed_a_then_b_correlate_strictly_by_cast_id() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tes4_w7_r4_summon_auth_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("summon_auth.jsonl");
        init(Some(&log_path));

        let mut app = bevy::prelude::App::new();
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Real>::default());
        app.insert_resource(nvf_play::player::Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: 120.0,
            feet: [0.0, 0.0, 0.0],
            body_eye: None,
            body_view: None,
            placed: None,
        });
        app.add_message::<crate::oblivion_magic::OblivionSpellCastRequest>();
        app.add_message::<crate::oblivion_magic::OblivionMagicProjectileSpawn>();
        app.add_message::<crate::oblivion_magic::OblivionMagicProjectileImpact>();
        app.add_message::<crate::oblivion_magic::OblivionMagicImpactEvent>();
        app.add_message::<crate::oblivion_magic::OblivionSummonSpawned>();
        app.add_systems(bevy::prelude::Update, observe_combat_and_spells);

        let spell = fnv_sim::FormId(0x00AA_9001);
        let crea = fnv_sim::FormId(0x00AA_9002);

        // (1) Delayed summon A (cast_id=10) completes during cast B (cast_id=11) of the SAME spell/caster.
        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 10,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: spell,
            school: fnv_game::oblivion_magic::MagicSchool::Conjuration,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
            perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 30.0,
            origin: None,
        });
        app.update();

        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 11,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: spell,
            school: fnv_game::oblivion_magic::MagicSchool::Conjuration,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
            perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 30.0,
            origin: None,
        });
        app.world_mut().write_message(crate::oblivion_magic::OblivionSummonSpawned {
            cast_id: 10,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: spell,
            creature_id: crea,
            summon_ref: None,
            spawn_pos: bevy::prelude::Vec3::new(0.0, 220.0, 0.0),
        });
        app.update();

        // (2) Failed summon C (cast_id=20, never spawns) followed by successful summon D (cast_id=21).
        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 20,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: spell,
            school: fnv_game::oblivion_magic::MagicSchool::Conjuration,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
            perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 30.0,
            origin: None,
        });
        app.update();

        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 21,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: spell,
            school: fnv_game::oblivion_magic::MagicSchool::Conjuration,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
            perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 30.0,
            origin: None,
        });
        app.world_mut().write_message(crate::oblivion_magic::OblivionSummonSpawned {
            cast_id: 21,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: spell,
            creature_id: crea,
            summon_ref: None,
            spawn_pos: bevy::prelude::Vec3::new(0.0, 310.0, 0.0),
        });
        app.update();
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read summon_auth.jsonl");
        let parsed: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
            .map(|j| serde_json::from_str(j).unwrap())
            .collect();
        let casts: Vec<&serde_json::Value> = parsed.iter().filter(|v| v["event"] == "magic_cast_event").collect();
        let summons: Vec<&serde_json::Value> = parsed.iter().filter(|v| v["event"] == "magic_summon_event").collect();
        assert_eq!(casts.len(), 4);
        assert_eq!(summons.len(), 2);

        // Cast B (cast_id=11) must NOT steal delayed summon A (cast_id=10)!
        assert_eq!(casts[1]["cast_id"], 11);
        assert_eq!(casts[1]["summon_spawned"], false);
        assert!(casts[1]["summon_spawn_distance_units"].is_null());
        assert_eq!(summons[0]["cast_id"], 10);
        assert!((summons[0]["summon_spawn_distance_units"].as_f64().unwrap() - 220.0).abs() < 1e-3);

        // Failed cast C (cast_id=20) leaves zero stale state; summon D attaches strictly to cast_id=21!
        assert_eq!(casts[2]["cast_id"], 20);
        assert_eq!(casts[2]["summon_spawned"], false);
        assert_eq!(casts[3]["cast_id"], 21);
        assert_eq!(casts[3]["summon_spawned"], true);
        assert!((casts[3]["summon_spawn_distance_units"].as_f64().unwrap() - 310.0).abs() < 1e-3);
        assert_eq!(summons[1]["cast_id"], 21);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w7_r4_d08_self_effects_isolate_cross_caster_and_overlapping_same_caster_casts() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tes4_w7_r4_self_eff_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("self_eff.jsonl");
        init(Some(&log_path));

        let mut app = bevy::prelude::App::new();
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Real>::default());
        app.add_message::<crate::oblivion_magic::OblivionSpellCastRequest>();
        app.add_message::<crate::oblivion_magic::OblivionMagicProjectileSpawn>();
        app.add_message::<crate::oblivion_magic::OblivionMagicProjectileImpact>();
        app.add_message::<crate::oblivion_magic::OblivionMagicImpactEvent>();
        app.add_message::<crate::oblivion_magic::OblivionSummonSpawned>();
        app.add_systems(bevy::prelude::Update, observe_combat_and_spells);

        let heal_spell = fnv_sim::FormId(0x00AA_9101);
        let npc_caster = fnv_sim::FormId(0x0001_2345);

        // (1) Cross-caster same-spell self-effect: NPC heals +10.0 in same frame as player casts
        //     with no impact -> NPC's impact must NEVER populate player's magic_cast_event!
        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 30,
            caster: npc_caster,
            spell_id: heal_spell,
            school: fnv_game::oblivion_magic::MagicSchool::Restoration,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
            perspective: fnv_combat::oblivion::AnimPerspective::ThirdPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 12.0,
            origin: None,
        });
        app.world_mut().write_message(crate::oblivion_magic::OblivionMagicImpactEvent {
            cast_id: 30,
            caster: npc_caster,
            target: npc_caster,
            spell_id: heal_spell,
            position: [0.0; 3],
            effect_sig: *b"REHE",
            school: fnv_game::oblivion_magic::MagicSchool::Restoration,
            nif_path: String::new(),
            efsh: None,
            hit_sound_path: String::new(),
            area_sound_path: String::new(),
            outcome: fnv_game::oblivion_magic::EffectExecOutcome {
                target_health_delta: 10.0,
                duration_secs: 5.0,
                ..Default::default()
            },
        });
        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 31,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: heal_spell,
            school: fnv_game::oblivion_magic::MagicSchool::Restoration,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
            perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 12.0,
            origin: None,
        });
        app.update();

        // (2) Overlapping same-spell self-effects by player: cast 40 (+8.0) and cast 41 (+2.0)
        //     -> each cast receives ONLY its own cast_id's impact!
        for (cid, hp) in [(40u64, 8.0f32), (41u64, 2.0f32)] {
            app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
                cast_id: cid,
                caster: fnv_sim::FormId::PLAYER_REF,
                spell_id: heal_spell,
                school: fnv_game::oblivion_magic::MagicSchool::Restoration,
                delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
                perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
                clip_path: "",
                cast_sound_path: String::new(),
                magicka_cost: 12.0,
                origin: None,
            });
            app.world_mut().write_message(crate::oblivion_magic::OblivionMagicImpactEvent {
                cast_id: cid,
                caster: fnv_sim::FormId::PLAYER_REF,
                target: fnv_sim::FormId::PLAYER_REF,
                spell_id: heal_spell,
                position: [0.0; 3],
                effect_sig: *b"REHE",
                school: fnv_game::oblivion_magic::MagicSchool::Restoration,
                nif_path: String::new(),
                efsh: None,
                hit_sound_path: String::new(),
                area_sound_path: String::new(),
                outcome: fnv_game::oblivion_magic::EffectExecOutcome {
                    target_health_delta: hp,
                    duration_secs: hp,
                    ..Default::default()
                },
            });
        }
        app.update();
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read self_eff.jsonl");
        let parsed: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
            .map(|j| serde_json::from_str(j).unwrap())
            .collect();
        let casts: Vec<&serde_json::Value> = parsed.iter().filter(|v| v["event"] == "magic_cast_event").collect();
        assert_eq!(casts.len(), 4);
        assert_eq!(casts[0]["cast_id"], 30);
        assert!((casts[0]["player_hp_delta"].as_f64().unwrap() - 10.0).abs() < 1e-3);
        assert_eq!(casts[1]["cast_id"], 31);
        assert!((casts[1]["player_hp_delta"].as_f64().unwrap() - 0.0).abs() < 1e-3);
        assert_eq!(casts[2]["cast_id"], 40);
        assert!((casts[2]["player_hp_delta"].as_f64().unwrap() - 8.0).abs() < 1e-3);
        assert_eq!(casts[3]["cast_id"], 41);
        assert!((casts[3]["player_hp_delta"].as_f64().unwrap() - 2.0).abs() < 1e-3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w7_r5_d08_save_restored_zero_cast_id_summon_never_confirms_failed_cast() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "nvf_w7_r5_restore_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let log_path = dir.join("restore.jsonl");
        init(Some(&log_path));

        let mut app = bevy::prelude::App::new();
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Real>::default())
            .add_message::<crate::oblivion_magic::OblivionSpellCastRequest>()
            .add_message::<crate::oblivion_magic::OblivionMagicProjectileSpawn>()
            .add_message::<crate::oblivion_magic::OblivionMagicProjectileImpact>()
            .add_message::<crate::oblivion_magic::OblivionMagicImpactEvent>()
            .add_message::<crate::oblivion_magic::OblivionSummonSpawned>()
            .add_systems(bevy::prelude::Update, observe_combat_and_spells);

        let summon_spell = fnv_sim::FormId(0x00F5_0001);
        let creature_id = fnv_sim::FormId(0x00F5_0002);

        // Frame 1: player casts summon_spell (cast_id 50) which fails to spawn.
        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 50,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: summon_spell,
            school: fnv_game::oblivion_magic::MagicSchool::Conjuration,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
            perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 49.0,
            origin: None,
        });
        app.update();

        // Frame 2: a save-restored summon (cast_id == 0) for the exact same caster and spell spawns.
        app.world_mut().write_message(crate::oblivion_magic::OblivionSummonSpawned {
            cast_id: 0,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: summon_spell,
            creature_id,
            summon_ref: None,
            spawn_pos: bevy::prelude::Vec3::new(100.0, 0.0, 0.0),
        });
        app.update();
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read restore.jsonl");
        let parsed: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
            .map(|j| serde_json::from_str(j).unwrap())
            .collect();
        let casts: Vec<&serde_json::Value> = parsed.iter().filter(|v| v["event"] == "magic_cast_event").collect();
        let summons: Vec<&serde_json::Value> = parsed.iter().filter(|v| v["event"] == "magic_summon_event").collect();
        assert_eq!(casts.len(), 1);
        assert_eq!(casts[0]["cast_id"], 50);
        assert_eq!(casts[0]["summon_spawned"], false);
        assert!(casts[0]["summon_spawn_distance_units"].is_null());
        assert!(
            summons.is_empty(),
            "save-restored cast_id==0 summon must not emit a D08 cast-confirmation magic_summon_event"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w7_r5_d08_unmatched_launch_never_inherits_another_casts_projectile_speed() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "nvf_w7_r5_proj_spd_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let log_path = dir.join("proj_spd.jsonl");
        init(Some(&log_path));

        let mut app = bevy::prelude::App::new();
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Real>::default())
            .add_message::<crate::oblivion_magic::OblivionSpellCastRequest>()
            .add_message::<crate::oblivion_magic::OblivionMagicProjectileSpawn>()
            .add_message::<crate::oblivion_magic::OblivionMagicProjectileImpact>()
            .add_message::<crate::oblivion_magic::OblivionMagicImpactEvent>()
            .add_message::<crate::oblivion_magic::OblivionSummonSpawned>()
            .add_systems(bevy::prelude::Update, observe_combat_and_spells);

        let bolt_spell = fnv_sim::FormId(0x00F5_0010);
        let other_caster = fnv_sim::FormId(0x00F5_0020);
        let target_ref = fnv_sim::FormId(0x00F5_0030);

        // Frame 1: another caster launches a projectile at 1000.0 u/s for bolt_spell.
        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 60,
            caster: other_caster,
            spell_id: bolt_spell,
            school: fnv_game::oblivion_magic::MagicSchool::Destruction,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnTarget,
            perspective: fnv_combat::oblivion::AnimPerspective::ThirdPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 14.0,
            origin: None,
        });
        app.world_mut().write_message(crate::oblivion_magic::OblivionMagicProjectileSpawn {
            projectile_id: 700,
            cast_id: 60,
            caster: other_caster,
            spell_id: bolt_spell,
            origin: [0.0; 3],
            velocity: [1000.0, 0.0, 0.0],
            nif_path: String::new(),
            school: fnv_game::oblivion_magic::MagicSchool::Destruction,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnTarget,
            area_radius: 0.0,
            effect_sig: *b"FIDG",
            bolt_sound_path: String::new(),
            light_id: fnv_sim::FormId(0),
        });
        app.update();

        // Frame 2: player casts the same spell with NO matching projectile launch, and an
        // unmatched impact arrives -> neither event may inherit other_caster's 1000.0 speed.
        app.world_mut().write_message(crate::oblivion_magic::OblivionSpellCastRequest {
            cast_id: 61,
            caster: fnv_sim::FormId::PLAYER_REF,
            spell_id: bolt_spell,
            school: fnv_game::oblivion_magic::MagicSchool::Destruction,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnTarget,
            perspective: fnv_combat::oblivion::AnimPerspective::FirstPerson,
            clip_path: "",
            cast_sound_path: String::new(),
            magicka_cost: 14.0,
            origin: None,
        });
        app.world_mut().write_message(crate::oblivion_magic::OblivionMagicImpactEvent {
            cast_id: 61,
            caster: fnv_sim::FormId::PLAYER_REF,
            target: target_ref,
            spell_id: bolt_spell,
            position: [0.0; 3],
            effect_sig: *b"FIDG",
            school: fnv_game::oblivion_magic::MagicSchool::Destruction,
            nif_path: String::new(),
            efsh: None,
            hit_sound_path: String::new(),
            area_sound_path: String::new(),
            outcome: fnv_game::oblivion_magic::EffectExecOutcome {
                target_health_delta: -6.0,
                ..Default::default()
            },
        });
        app.update();
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read proj_spd.jsonl");
        let parsed: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
            .map(|j| serde_json::from_str(j).unwrap())
            .collect();
        let casts: Vec<&serde_json::Value> = parsed.iter().filter(|v| v["event"] == "magic_cast_event").collect();
        let impacts: Vec<&serde_json::Value> = parsed.iter().filter(|v| v["event"] == "magic_impact_event").collect();
        assert_eq!(casts.len(), 2);
        assert_eq!(casts[0]["cast_id"], 60);
        assert!((casts[0]["projectile_speed"].as_f64().unwrap() - 1000.0).abs() < 1e-3);
        assert_eq!(casts[1]["cast_id"], 61);
        assert!(
            casts[1]["projectile_speed"].is_null(),
            "unmatched cast must not inherit another cast's projectile_speed"
        );
        assert_eq!(impacts.len(), 1);
        assert_eq!(impacts[0]["cast_id"], 61);
        assert!(
            impacts[0].get("projectile_speed").is_none(),
            "unmatched impact must omit projectile_speed instead of inheriting another cast's speed"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w8_r2_d07_drained_blocked_blows_consecutive_equal_len_npc_only_and_mixed() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tes4_w8_r2_block_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("block_r2.jsonl");
        init(Some(&log_path));
        let _ = take_drained_blocked_blows();

        let attacker_a = fnv_sim::FormId(0x0001_5555);
        let attacker_b = fnv_sim::FormId(0x0001_5556);
        let npc_blocker = fnv_sim::FormId(0x0001_6666);

        // (a) NPC-only batch -> zero emissions.
        record_drained_blocked_blows(&[nvf_play::combat::BlockedBlow {
            attacker: attacker_a,
            blocker: npc_blocker,
            damage: 20.0,
            dealt: 5.0,
        }]);
        let batch0 = take_drained_blocked_blows();
        process_drained_blocked_blows(&batch0, &[], None);

        // (b) Consecutive equal-length 1-blow player batches -> BOTH emit cleanly!
        record_drained_blocked_blows(&[nvf_play::combat::BlockedBlow {
            attacker: attacker_a,
            blocker: fnv_sim::FormId::PLAYER_REF,
            damage: 20.0,
            dealt: 4.0,
        }]);
        let batch1 = take_drained_blocked_blows();
        let forced1 = [nvf_play::combat::ForcedHitReaction {
            form_id: attacker_a.0,
            location: 0,
            by: "recoil_armed",
        }];
        process_drained_blocked_blows(&batch1, &forced1, None);

        record_drained_blocked_blows(&[nvf_play::combat::BlockedBlow {
            attacker: attacker_b,
            blocker: fnv_sim::FormId::PLAYER_REF,
            damage: 25.0,
            dealt: 10.0,
        }]);
        let batch2 = take_drained_blocked_blows();
        let forced2 = [nvf_play::combat::ForcedHitReaction {
            form_id: attacker_b.0,
            location: 0,
            by: "recoil_unarmed",
        }];
        process_drained_blocked_blows(&batch2, &forced2, None);

        // (c) Mixed attacker batch -> emits strictly for blocker == PLAYER_REF with attacker_b recoil only.
        record_drained_blocked_blows(&[
            nvf_play::combat::BlockedBlow {
                attacker: attacker_a,
                blocker: npc_blocker,
                damage: 30.0,
                dealt: 15.0,
            },
            nvf_play::combat::BlockedBlow {
                attacker: attacker_a,
                blocker: fnv_sim::FormId::PLAYER_REF,
                damage: 40.0,
                dealt: 20.0,
            },
        ]);
        let batch3 = take_drained_blocked_blows();
        // ForcedHitReaction is for attacker_b, NOT attacker_a -> attacker_recoil_triggered must be false.
        process_drained_blocked_blows(&batch3, &forced2, None);
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read block_r2.jsonl");
        let events: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
            .map(|j| serde_json::from_str(j).unwrap())
            .filter(|v: &serde_json::Value| v["event"] == "block_event")
            .collect();
        assert_eq!(events.len(), 3, "both consecutive 1-blow batches + mixed player blow must emit");
        assert!((events[0]["block_damage_reduction_fraction"].as_f64().unwrap() - 0.8).abs() < 1e-4);
        assert_eq!(events[0]["attacker_recoil_triggered"], true);
        assert!((events[1]["block_damage_reduction_fraction"].as_f64().unwrap() - 0.6).abs() < 1e-4);
        assert_eq!(events[1]["attacker_recoil_triggered"], true);
        assert!((events[2]["block_damage_reduction_fraction"].as_f64().unwrap() - 0.5).abs() < 1e-4);
        assert_eq!(events[2]["attacker_recoil_triggered"], false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w8_r3_h6_crime_witness_requires_confirmed_event_never_alarm_or_script_bounty() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tes4_w8_r3_crime_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("crime_r3.jsonl");
        init(Some(&log_path));
        let _ = take_confirmed_witnessed_crimes();

        let mut app = bevy::prelude::App::new();
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Real>::default());
        app.add_message::<nvf_play::RefChanged>();
        app.add_message::<nvf_play::ui_sounds::UiSound>();
        app.add_message::<nvf_play::crime::WitnessedCrimeEvent>();
        let mut ai = crate::ai::OblivionAiSystemState::default();
        let unrelated_guard = fnv_sim::FormId(0x0002_3331);
        let arresting_guard = fnv_sim::FormId(0x0002_3333);
        let witness_npc = fnv_sim::FormId(0x0002_4444);
        ai.npcs.insert(
            unrelated_guard,
            crate::ai::OblivionNpcAiState {
                form_id: unrelated_guard,
                is_guard: true,
                provoked: true,
                combat_target_player: false, // fighting a monster, NOT the player
                ..Default::default()
            },
        );
        ai.combatants.insert(unrelated_guard);
        ai.npcs.insert(
            arresting_guard,
            crate::ai::OblivionNpcAiState {
                form_id: arresting_guard,
                is_guard: true,
                ..Default::default()
            },
        );
        app.insert_resource(ai);
        app.add_systems(bevy::prelude::Update, observe_crime_and_travel);

        // Baseline frame: unrelated guard fighting a monster must emit ZERO guard_detect.
        app.update();

        // (a) Script-only bounty increase WITH `pending_crime_alarm = Some(...)` STILL emits
        // ONLY `bounty` and ZERO `witness`!
        {
            let mut ai_mut = app
                .world_mut()
                .resource_mut::<crate::ai::OblivionAiSystemState>();
            ai_mut.player_bounty = 40;
            ai_mut.pending_crime_alarm = Some((0x0001_0001, 2.0));
        }
        app.update();

        // (b) Confirmed WitnessedCrimeEvent with an awake guard already in the cell
        // (and NO pending_crime_alarm) DOES emit `witness` + `bounty` + `guard_detect` + `guard_arrive`!
        {
            let mut ai_mut = app
                .world_mut()
                .resource_mut::<crate::ai::OblivionAiSystemState>();
            ai_mut.pending_crime_alarm = None;
            ai_mut.player_bounty = 80;
            ai_mut.npcs.get_mut(&arresting_guard).unwrap().combat_target_player = true;
            ai_mut.pending_guard_arrests.push(arresting_guard);
        }
        app.world_mut()
            .write_message(nvf_play::crime::WitnessedCrimeEvent {
                kind: "steal",
                victim: Some(witness_npc),
                witnesses: vec![witness_npc],
            });
        app.update();

        // (c) Repeated confirmed witnessed crime while bounty is STILL > 0 (e.g., horse theft)
        // starts a fresh episode and emits cleanly again!
        app.world_mut()
            .resource_mut::<crate::ai::OblivionAiSystemState>()
            .player_bounty = 330;
        record_confirmed_witnessed_crime("HorseTheft", Some(fnv_sim::FormId(0x0002_5555)), &[witness_npc]);
        app.update();
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read crime_r3.jsonl");
        let events: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
            .map(|j| serde_json::from_str::<serde_json::Value>(j).unwrap())
            .filter(|v| v["event"] == "crime_telemetry")
            .collect();
        let kinds: Vec<&str> = events
            .iter()
            .map(|v| v["kind"].as_str().unwrap_or(""))
            .collect();
        // Frame 1 (script bounty + alarm): ["bounty"] ONLY (ZERO witness, ZERO unrelated guard_detect!)
        // Frame 2 (confirmed WitnessedCrimeEvent + guard): ["witness", "bounty", "guard_detect", "guard_arrive"]
        // Frame 3 (repeated confirmed witnessed crime while bounty > 0): ["witness", "bounty", "guard_detect", "guard_arrive"]
        assert_eq!(
            kinds,
            vec![
                "bounty",
                "witness",
                "bounty",
                "guard_detect",
                "guard_arrive",
                "witness",
                "bounty",
                "guard_detect",
                "guard_arrive"
            ]
        );
        for ev in events.iter().filter(|v| v["kind"] == "guard_detect") {
            assert_eq!(ev["guard_ref"], "00023333");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w8_r3_h7_reload_for_pilot_resets_telemetry_observers_with_same_sim_state() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tes4_w8_r3_reload_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("reload_r3.jsonl");
        init(Some(&log_path));
        let _ = take_drained_blocked_blows();

        let sword = fnv_sim::FormId(0x0001_0001);
        let push_sub = |out: &mut Vec<u8>, tag: [u8; 4], data: &[u8]| {
            out.extend_from_slice(&tag);
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
        };
        let push_rec = |out: &mut Vec<u8>, rec_type: &[u8; 4], form_id: u32, payload: &[u8]| {
            out.extend_from_slice(rec_type);
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&form_id.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(payload);
        };
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&1.0f32.to_le_bytes());
        hedr.extend_from_slice(&3i32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        let mut hpay = Vec::new();
        push_sub(&mut hpay, *b"HEDR", &hedr);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(hpay.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&hpay);

        let mut player_pay = Vec::new();
        push_sub(&mut player_pay, *b"EDID", b"SynthReloadPlayer\0");
        push_rec(&mut bytes, b"NPC_", fnv_sim::FormId::PLAYER_BASE.0, &player_pay);

        let mut weap_data = [0u8; 26];
        weap_data[4..8].copy_from_slice(&1.0f32.to_le_bytes()); // speed
        weap_data[8..12].copy_from_slice(&1.0f32.to_le_bytes()); // reach
        weap_data[16..20].copy_from_slice(&10u32.to_le_bytes()); // value
        weap_data[20..24].copy_from_slice(&100u32.to_le_bytes()); // health
        weap_data[24..26].copy_from_slice(&8u16.to_le_bytes()); // damage
        let mut weap_pay = Vec::new();
        push_sub(&mut weap_pay, *b"EDID", b"SynthReloadBlade\0");
        push_sub(&mut weap_pay, *b"DATA", &weap_data);
        push_rec(&mut bytes, b"WEAP", sword.0, &weap_pay);

        let plugins: &'static [fnv_esm::Plugin] = Box::leak(Box::new([
            fnv_esm::Plugin::parse(&bytes, "SynthReloadTelemetry.esm".to_string())
                .expect("parse synthetic reload plugin"),
        ]));
        let lo: &'static fnv_esm::LoadOrder<'static> =
            Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).expect("lo")));
        let schema_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion");
        let schema: &'static fnv_esm::Schema = Box::leak(Box::new(
            fnv_esm::Schema::load_dir(&schema_dir).expect("load oblivion schema"),
        ));
        let forms: &'static fnv_sim::FormStore =
            Box::leak(Box::new(fnv_sim::FormStore::build(lo, schema)));
        let refs: &'static fnv_sim::RefTable =
            Box::leak(Box::new(fnv_sim::RefTable::build(lo, schema)));
        let index: &'static fnv_world::WorldIndex =
            Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        let mut sim_world = fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default());
        sim_world
            .add_item(fnv_sim::FormId::PLAYER_REF, sword, 2)
            .expect("session 1 add_item");
        sim_world
            .equip(fnv_sim::FormId::PLAYER_REF, sword)
            .expect("session 1 equip");
        let sim = nvf_play::sim::SimState {
            forms,
            refs,
            world: sim_world,
        };

        struct OblivionModeGuard(bool);
        impl Drop for OblivionModeGuard {
            fn drop(&mut self) {
                nvf_assets::data::set_oblivion_game(self.0);
            }
        }
        let _oblivion_guard = OblivionModeGuard(nvf_assets::data::oblivion_game());
        nvf_assets::data::set_oblivion_game(true);

        let mut app = bevy::prelude::App::new();
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Real>::default());
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Virtual>::default());
        app.insert_resource(sim);
        app.insert_resource(nvf_play::script::ScriptState::over_plugins(plugins));
        app.add_plugins(nvf_play::softlock::SoftlockPlugin);
        app.insert_resource(bevy::prelude::State::new(nvf_play::PlayState::Playing));
        app.init_resource::<nvf_play::pause::Paused>();
        app.add_message::<nvf_play::loading::TravelRequest>();
        app.add_message::<nvf_play::save::SaveRequest>();
        app.add_message::<nvf_play::RefChanged>();
        app.add_message::<nvf_play::ui_sounds::UiSound>();
        app.add_message::<nvf_play::crime::WitnessedCrimeEvent>();
        app.add_message::<nvf_play::combat::ForcedHitReaction>();
        nvf_play::save::add_reset_hook(&mut app, reset_telemetry_observers);
        app.add_systems(
            bevy::prelude::Update,
            (
                observe_inventory_actions,
                observe_crime_and_travel,
                observe_block_telemetry,
            ),
        );

        // Session 1: seed baseline silently (sword equipped, count 2) and queue a stale drained blow.
        record_drained_blocked_blows(&[nvf_play::combat::BlockedBlow {
            attacker: fnv_sim::FormId(0x0001_5555),
            blocker: fnv_sim::FormId::PLAYER_REF,
            damage: 20.0,
            dealt: 5.0,
        }]);
        app.update();
        let epoch_before = current_telemetry_session_epoch();

        // Invoke real `reload_for_pilot` with unchanged load order & same `SimState` resource.
        let game_snap = app
            .world()
            .resource::<nvf_play::script::ScriptState>()
            .rt
            .as_ref()
            .unwrap()
            .game
            .snapshot();
        let load = nvf_play::save::PendingLoad {
            path: dir.join("pilot_reload.nvfsave"),
            body: fnv_save::SaveBody::new(game_snap, fnv_save::EngineSnapshot::new()),
            code_mod_versions: Vec::new(),
            order: None,
        };
        let play_data = nvf_play::PlayData {
            lo,
            schema,
            index,
            world: 0x3C,
            interior: None,
            eye: [0.0, 0.0, 120.0],
            heading_deg: 0.0,
            pitch_deg: 0.0,
            auto_walk: 0.0,
            start_at_cell_spot: false,
            packages: false,
        };
        nvf_play::save::reload_for_pilot(app.world_mut(), load, play_data)
            .expect("reload_for_pilot must succeed");

        let epoch_after = current_telemetry_session_epoch();
        assert!(
            epoch_after > epoch_before,
            "reload_for_pilot must fire telemetry reset hook and increment session epoch"
        );

        // Session 2: same SimState allocation, reused `sword` FormID now unequipped (count 2).
        // First frame must re-seed silently with ZERO spurious `unequip` events!
        {
            let mut sim_mut = app.world_mut().resource_mut::<nvf_play::sim::SimState>();
            sim_mut
                .world
                .add_item(fnv_sim::FormId::PLAYER_REF, sword, 2)
                .expect("session 2 add_item");
        }
        app.update();

        // Next frame in Session 2: real equip of reused `sword` FormID MUST emit `equip`!
        {
            let mut sim_mut = app.world_mut().resource_mut::<nvf_play::sim::SimState>();
            sim_mut
                .world
                .equip(fnv_sim::FormId::PLAYER_REF, sword)
                .expect("session 2 equip");
        }
        app.update();
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read reload_r3.jsonl");
        let inv_events: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
            .map(|j| serde_json::from_str::<serde_json::Value>(j).unwrap())
            .filter(|v| v["event"] == "inventory_action_event")
            .collect();
        assert_eq!(
            inv_events.len(),
            1,
            "Session 2 must emit zero spurious unequip on re-seed and must not suppress real equip"
        );
        assert_eq!(inv_events[0]["action"], "equip");
        assert_eq!(inv_events[0]["item_form_id"], "00010001");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w8_r2_session_reset_clears_inventory_and_observer_baselines_for_reused_form_ids() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tes4_w8_r2_sess_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("sess_r2.jsonl");
        init(Some(&log_path));

        let mut local = InventoryObserverLocal::default();
        let sword = 0x0001_0001u32;
        let drop_ref = 0xFF00_0001u32;

        // Session 1: initial frame seeds sword equipped + drop_ref already on ground -> ZERO events.
        step_inventory_observer(
            &mut local,
            1,
            HashMap::from([(sword, 2)]),
            std::collections::HashSet::from([sword]),
            &[(drop_ref, sword)],
        );

        // Session 2 (reset): completely different starting inventory (sword unequipped, no drops)
        // must re-seed silently with ZERO spurious unequip events, AND allow a real drop of the
        // reused `drop_ref` FormID on the next frame!
        step_inventory_observer(
            &mut local,
            2,
            HashMap::from([(sword, 2)]),
            std::collections::HashSet::new(),
            &[],
        );
        step_inventory_observer(
            &mut local,
            2,
            HashMap::from([(sword, 1)]),
            std::collections::HashSet::new(),
            &[(drop_ref, sword)],
        );
        disable();

        let text = std::fs::read_to_string(&log_path).expect("read sess_r2.jsonl");
        let inv_events: Vec<serde_json::Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
            .map(|j| serde_json::from_str::<serde_json::Value>(j).unwrap())
            .filter(|v| v["event"] == "inventory_action_event")
            .collect();
        assert_eq!(inv_events.len(), 1, "only the real Session 2 drop must emit");
        assert_eq!(inv_events[0]["action"], "drop");
        assert_eq!(inv_events[0]["world_ref_id"], "FF000001");
        assert_eq!(inv_events[0]["count_before"], 2);
        assert_eq!(inv_events[0]["count_after"], 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w8_r2_d10_per_frame_world_transition_a_b_a_resets_route_census() {
        let world_a = fnv_sim::FormId(0x0000_003C);
        let world_b = fnv_sim::FormId(0x0000_003D);
        let mut census = ExteriorEcologyRouteCensus::default();
        census.sync_frame(1, Some(world_a));
        census.record(fnv_sim::FormId(0x9001), "Wolf".to_string(), 500.0);
        assert_eq!(census.summary().0, 1);

        // Rapid WorldA -> WorldB -> WorldA transition between 2.0s sample ticks must reset WorldA refs!
        census.sync_frame(1, Some(world_b));
        assert_eq!(census.summary().0, 0);
        census.sync_frame(1, Some(world_a));
        assert_eq!(census.summary().0, 0);

        // Session restart in the same WorldA also resets prior refs!
        census.record(fnv_sim::FormId(0x9002), "Rat".to_string(), 800.0);
        assert_eq!(census.summary().0, 1);
        census.sync_frame(2, Some(world_a));
        assert_eq!(census.summary().0, 0);
    }

    #[test]
    fn w8_r2_d11_fast_travel_confirmation_expires_and_invalidates_on_replacement() {
        let rec1 = nvf_play::pipboy::data::travel::FastTravelArrivalRecord {
            seq: 1,
            dest_cell: None,
            dest_world: Some(0x3C),
            dest_feet: [1000.0, 2000.0, 100.0],
            observed_hours_advanced: Some(2.5),
        };
        let rec2 = nvf_play::pipboy::data::travel::FastTravelArrivalRecord {
            seq: 2,
            dest_cell: None,
            dest_world: Some(0x3C),
            dest_feet: [9000.0, 9000.0, 100.0],
            observed_hours_advanced: Some(4.0),
        };

        // 1. Timeout expiry: visiting dest1 after > 15s must NOT falsely confirm!
        let mut pending = None;
        let mut last_seq = 0;
        assert_eq!(
            evaluate_pending_fast_travel(
                &mut pending,
                &mut last_seq,
                Some(&rec1),
                10.0,
                1,
                None,
                Some(0x3C),
                Some([0.0, 0.0, 0.0]),
            ),
            FastTravelConfirmation::Pending
        );
        assert_eq!(
            evaluate_pending_fast_travel(
                &mut pending,
                &mut last_seq,
                Some(&rec1),
                26.0, // > 15.0s elapsed
                1,
                None,
                Some(0x3C),
                Some([1000.0, 2000.0, 100.0]),
            ),
            FastTravelConfirmation::ExpiredOrInvalidated
        );

        // 2. Replacement: rec2 replaces rec1, so visiting rec1's coords does NOT confirm; visiting rec2's DOES.
        assert_eq!(
            evaluate_pending_fast_travel(
                &mut pending,
                &mut last_seq,
                Some(&rec2),
                30.0,
                1,
                None,
                Some(0x3C),
                Some([1000.0, 2000.0, 100.0]),
            ),
            FastTravelConfirmation::Pending
        );
        assert_eq!(
            evaluate_pending_fast_travel(
                &mut pending,
                &mut last_seq,
                Some(&rec2),
                32.0,
                1,
                None,
                Some(0x3C),
                Some([9050.0, 8990.0, 100.0]),
            ),
            FastTravelConfirmation::Confirmed { hours: Some(4.0) }
        );
    }

    #[test]
    fn w8_r4_reload_for_pilot_does_not_reemit_retained_fast_travel_and_emits_new_trip() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("tes4_w8_r4_ft_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("ft_reload_r4.jsonl");
        init(Some(&log_path));

        struct OblivionModeGuard(bool);
        impl Drop for OblivionModeGuard {
            fn drop(&mut self) {
                nvf_assets::data::set_oblivion_game(self.0);
            }
        }
        let _oblivion_guard = OblivionModeGuard(nvf_assets::data::oblivion_game());
        nvf_assets::data::set_oblivion_game(true);

        let lo: &'static fnv_esm::LoadOrder<'static> =
            Box::leak(Box::new(fnv_esm::LoadOrder::new(&[]).expect("lo")));
        let schema: &'static fnv_esm::Schema = Box::leak(Box::new(fnv_esm::Schema::default()));
        let index: &'static fnv_world::WorldIndex =
            Box::leak(Box::new(fnv_world::WorldIndex::default()));
        let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

        let mate_ref = 0x0009_1234u32;
        let dest_world = 0x3Cu32;
        let mate_feet = [1000.0_f32, 2000.0, 100.0];
        let expected_landing = nvf_play::pipboy::data::travel::landing_beside(mate_feet, 0.0);

        let mut app = bevy::prelude::App::new();
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Real>::default());
        app.insert_resource(bevy::prelude::Time::<bevy::prelude::Virtual>::default());
        app.insert_resource(bevy::prelude::State::new(nvf_play::PlayState::Playing));
        app.init_resource::<nvf_play::pause::Paused>();
        app.insert_resource(sim);
        app.insert_resource(nvf_play::script::ScriptState::over_plugins(&[]));
        app.add_plugins(nvf_play::softlock::SoftlockPlugin);
        app.init_resource::<nvf_play::phys::PhysState>();
        app.init_resource::<nvf_play::pipboy::data::travel::Pending>();
        app.insert_resource(nvf_play::Location {
            world: dest_world,
            interior: None,
        });
        app.insert_resource(nvf_play::player::Player {
            heading: 0.0,
            pitch: 0.0,
            eye_height: nvf_play::player::EYE_HEIGHT,
            feet: expected_landing,
            body_eye: None,
            body_view: None,
            placed: None,
        });
        app.insert_resource(nvf_play::coop_mates::SocialMates {
            me: Some(0),
            interior: false,
            mates: vec![nvf_play::coop_mates::Mate {
                id: 1,
                name: "SynthTravelAnchor".to_string(),
                reference: mate_ref,
                here: true,
                feet: mate_feet,
                yaw: 0.0,
                down: false,
                body: None,
                lost: false,
                interior: None,
                world: dest_world,
                combat: false,
                no_travel: false,
                loading: false,
            }],
        });
        app.add_message::<nvf_play::pipboy::data::travel::FastTravelGo>();
        app.add_message::<nvf_play::menu::MenuInput>();
        app.add_message::<nvf_play::loading::TravelRequest>();
        app.add_message::<nvf_play::save::SaveRequest>();
        app.add_message::<nvf_play::wait::HourPassed>();
        app.add_message::<nvf_play::RefChanged>();
        app.add_message::<nvf_play::ui_sounds::UiSound>();
        app.add_message::<nvf_play::crime::WitnessedCrimeEvent>();
        nvf_play::save::add_reset_hook(&mut app, reset_telemetry_observers);
        use bevy::prelude::IntoScheduleConfigs;
        app.add_systems(
            bevy::prelude::Update,
            (
                nvf_play::pipboy::data::travel::go,
                nvf_play::pipboy::data::travel::depart,
                observe_crime_and_travel,
            )
                .chain(),
        );

        let count_ft_events = |path: &std::path::Path| -> usize {
            std::fs::read_to_string(path)
                .unwrap_or_default()
                .lines()
                .filter_map(|l| l.strip_prefix(TELEMETRY_PREFIX))
                .filter_map(|j| serde_json::from_str::<serde_json::Value>(j).ok())
                .filter(|v| v["event"] == "fast_travel_event")
                .count()
        };

        // Session 1: complete a real fast-travel trip -> emits exactly 1 fast_travel_event.
        app.world_mut()
            .write_message(nvf_play::pipboy::data::travel::FastTravelGo(mate_ref));
        app.update();
        assert_eq!(
            app.world()
                .resource::<nvf_play::pipboy::data::travel::Pending>()
                .last_completed()
                .map(|r| r.seq),
            Some(1)
        );
        assert_eq!(
            count_ft_events(&log_path),
            1,
            "Session 1 completed trip must emit 1 fast_travel_event"
        );

        // Reload via real `reload_for_pilot` into the SAME destination with the SAME `Pending`
        // resource (retaining seq=1). Must emit ZERO repeated fast_travel_events!
        let game_snap = app
            .world()
            .resource::<nvf_play::script::ScriptState>()
            .rt
            .as_ref()
            .unwrap()
            .game
            .snapshot();
        let load = nvf_play::save::PendingLoad {
            path: dir.join("ft_reload.nvfsave"),
            body: fnv_save::SaveBody::new(game_snap, fnv_save::EngineSnapshot::new()),
            code_mod_versions: Vec::new(),
            order: None,
        };
        let play_data = nvf_play::PlayData {
            lo,
            schema,
            index,
            world: dest_world,
            interior: None,
            eye: [
                expected_landing[0],
                expected_landing[1],
                expected_landing[2] + nvf_play::player::EYE_HEIGHT,
            ],
            heading_deg: 0.0,
            pitch_deg: 0.0,
            auto_walk: 0.0,
            start_at_cell_spot: false,
            packages: false,
        };
        nvf_play::save::reload_for_pilot(app.world_mut(), load, play_data)
            .expect("reload_for_pilot must succeed");
        app.update();
        app.update();
        assert_eq!(
            app.world()
                .resource::<nvf_play::pipboy::data::travel::Pending>()
                .last_completed()
                .map(|r| r.seq),
            Some(1),
            "retained travel::Pending record persists across reload"
        );
        assert_eq!(
            count_ft_events(&log_path),
            1,
            "reloading into the same destination with retained Pending(seq=1) must NOT re-emit"
        );

        // Session 2: complete a genuinely new fast-travel trip (seq=2) -> emits exactly 1 new event.
        app.world_mut()
            .write_message(nvf_play::pipboy::data::travel::FastTravelGo(mate_ref));
        app.update();
        assert_eq!(
            app.world()
                .resource::<nvf_play::pipboy::data::travel::Pending>()
                .last_completed()
                .map(|r| r.seq),
            Some(2)
        );
        assert_eq!(
            count_ft_events(&log_path),
            2,
            "genuinely new Session 2 fast-travel trip must emit exactly 1 new event"
        );

        disable();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w8_blocked_blow_reduction_fraction_fails_closed_on_invalid_damage() {
        assert_eq!(blocked_blow_reduction_fraction(0.0, 0.0), None);
        assert_eq!(blocked_blow_reduction_fraction(-10.0, 0.0), None);
        assert_eq!(blocked_blow_reduction_fraction(f32::NAN, 1.0), None);
        assert!((blocked_blow_reduction_fraction(20.0, 5.0).unwrap() - 0.75).abs() < 1e-5);
        assert!((blocked_blow_reduction_fraction(20.0, 20.0).unwrap() - 0.0).abs() < 1e-5);
    }

    #[test]
    fn w9_compute_min_combat_actor_separation_and_d09_potion_cap_aliases() {
        static TEST_LOCK: Mutex<()> = Mutex::new(());
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Negative controls: < 2 actors or no combat actors -> None.
        assert_eq!(compute_min_combat_actor_separation(&[]), None);
        assert_eq!(
            compute_min_combat_actor_separation(&[([0.0, 0.0, 0.0], true)]),
            None
        );
        assert_eq!(
            compute_min_combat_actor_separation(&[
                ([0.0, 0.0, 0.0], false),
                ([50.0, 0.0, 0.0], false),
            ]),
            None
        );
        // Positive control: picks minimum distance involving at least one combat actor.
        let sep = compute_min_combat_actor_separation(&[
            ([0.0, 0.0, 0.0], false),
            ([10.0, 0.0, 0.0], false),
            ([100.0, 0.0, 0.0], true),
            ([160.0, 0.0, 0.0], true),
        ])
        .expect("combat pair exists");
        assert!((sep - 60.0).abs() < 1e-4, "expected 60.0, got {sep}");

        // D09 potion_consume_event emits both canonical and alias keys cleanly.
        let dir = std::env::temp_dir().join(format!("tes4_w9_d09_pot_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("telemetry.jsonl");
        init(Some(&log_path));
        UNARMED_PUNCH_EVENTS.store(0, std::sync::atomic::Ordering::Release);
        emit_ai_combat_strike("SynthAssailant", true);
        emit_ai_combat_strike("SynthAssailant", false);
        assert_eq!(
            UNARMED_PUNCH_EVENTS.load(std::sync::atomic::Ordering::Relaxed),
            1
        );
        emit_potion_consume_event("SynthPot", false, false, true, 4, 0, 0.0, 0.0, 0.0, Some(false));
        disable();
        let raw = std::fs::read_to_string(&log_path).unwrap();
        assert!(raw.contains("\"active_potions_count\":4"));
        assert!(raw.contains("\"refused_at_max_4\":true"));
        assert!(raw.contains("\"fifth_potion_blocked\":true"));
        assert!(raw.contains("\"unarmed\":true"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn w10_lvlc_ecology_census_excludes_static_non_lvlc_acres() {
        use crate::test_fixtures::{base, placed};
        use fnv_sim::forms::{ActorBase, BaseData, FormStore};
        use fnv_sim::refs::RefTable;
        use fnv_sim::FormId;

        let lvlc_base = FormId(0x0010_1001);
        let resolved_crea_base = FormId(0x0010_2001);
        let static_crea_base = FormId(0x0010_2002);
        let lvlc_ref = FormId(0x0020_1001);
        let static_ref = FormId(0x0020_1002);
        let cell_id = 0x0030_0001;

        let mut forms = FormStore::default();
        let mut lvlc_form = base(
            lvlc_base.0,
            Some("SynthWildernessList"),
            BaseData::Actor(ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        );
        lvlc_form.sig = *b"LVLC";
        forms.bases.insert(lvlc_base, lvlc_form);
        forms.sigs.insert(lvlc_base, *b"LVLC");

        let mut resolved_crea = base(
            resolved_crea_base.0,
            Some("SynthWildCreature"),
            BaseData::Actor(ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        );
        resolved_crea.sig = *b"CREA";
        forms.bases.insert(resolved_crea_base, resolved_crea);
        forms.sigs.insert(resolved_crea_base, *b"CREA");

        let mut static_crea = base(
            static_crea_base.0,
            Some("SynthStaticCreature"),
            BaseData::Actor(ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        );
        static_crea.sig = *b"CREA";
        forms.bases.insert(static_crea_base, static_crea);
        forms.sigs.insert(static_crea_base, *b"CREA");

        let mut refs = RefTable::default();
        let mut p_lvlc = placed(lvlc_ref.0, lvlc_base.0, cell_id);
        p_lvlc.sig = *b"ACRE";
        refs.refs.insert(lvlc_ref, p_lvlc);

        let mut p_static = placed(static_ref.0, static_crea_base.0, cell_id);
        p_static.sig = *b"ACRE";
        refs.refs.insert(static_ref, p_static);

        let forms: &'static FormStore = Box::leak(Box::new(forms));
        let refs: &'static RefTable = Box::leak(Box::new(refs));
        let sim = nvf_play::sim::SimState {
            forms,
            refs,
            world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
        };

        let mut leveled = crate::world::OblivionLeveledWorldState::default();
        let dynamic_lvlc_ref = FormId(0xFF00_0042);
        leveled.lvlc_spawn_refs.insert(dynamic_lvlc_ref);

        // Positive control 1: placed ACRE whose original ESM base is LVLC is included
        // even after runtime resolves its live `st.base` to a concrete CREA.
        assert!(
            is_lvlc_origin_actor(&sim, Some(&leveled), lvlc_ref, resolved_crea_base),
            "LVLC-origin placed ref must be included in exterior ecology census"
        );
        // Positive control 2: dynamic LVLC spawn tracked in OblivionLeveledWorldState::lvlc_spawn_refs
        // (not in static RefTable) is included.
        assert!(
            is_lvlc_origin_actor(&sim, Some(&leveled), dynamic_lvlc_ref, resolved_crea_base),
            "dynamic LVLC spawn ref must be included in exterior ecology census"
        );
        // Negative control: static non-LVLC ACRE (base sig == CREA) is excluded purely
        // by record origin without checking any creature name.
        assert!(
            !is_lvlc_origin_actor(&sim, Some(&leveled), static_ref, static_crea_base),
            "static non-LVLC CREA ACRE must be excluded from exterior ecology census"
        );
    }
}
