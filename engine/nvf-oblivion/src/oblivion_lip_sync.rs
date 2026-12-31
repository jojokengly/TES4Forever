//! Live TES4 Oblivion `.lip` 16-viseme facial lip-sync resource & system.
//!
//! Strictly gated on [`nvf_assets::data::oblivion_game`]. Uses
//! [`fnv_voice::oblivion_lip`] to:
//! 1. Resolve `.lip` files using exact paired path first, then `RACE.VNAM` /
//!    canonical shared-race fallbacks (and `altvoice` / `beggar` depth-7 folders).
//! 2. Cache parsed [`OblivionLip`] clips and sample 30 FPS 16-viseme + 17-modifier
//!    [`OblivionVisemePose`] values every frame for every active speaker in
//!    [`nvf_play::voice::VoiceState::spoken`].
//! 3. Expose live poses via [`OblivionLipSyncState::active_pose`] and fallback `.lip`
//!    bytes via [`OblivionLipSyncState::resolve_lip_bytes_for_path`] so `nvforever`'s
//!    `lips.rs` FaceGen `.tri` morph driver animates shared-race fallback `.lip` files
//!    directly on NPC head/mouth meshes.

use bevy::prelude::*;
use fnv_esm::LoadOrder;
use fnv_sim::FormId;
pub use fnv_voice::lip::Lip;
pub use fnv_voice::oblivion_lip::{
    OblivionGender, OblivionLip, OblivionViseme, OblivionVisemePose, OblivionVoiceRequest,
    OblivionVoiceResolver,
};
use fnv_voice::lip::lip_path;
use fnv_voice::parse_oblivion_voice_path;
use fnv_voice::VoiceBank;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use nvf_play::voice::VoiceState;
use nvf_play::{PlaySet, PlayWorld};

/// Live per-speaker 30 FPS sampled TES4 `.lip` pose and clip metadata.
#[derive(Clone, Debug)]
pub struct ActiveOblivionLip {
    pub speaker: FormId,
    pub sound_path: String,
    pub started_at: f64,
    pub lip_path: String,
    pub used_fallback_race: bool,
    pub frame_count: usize,
    pub duration_seconds: f64,
    pub position_seconds: f64,
    pub pose: OblivionVisemePose,
    pub clip: Arc<OblivionLip>,
}

/// Bevy resource holding the live TES4 `RACE.VNAM` `.lip` fallback resolver,
/// parsed `.lip` clip cache, and current-frame 16-viseme poses for speaking NPCs.
#[derive(Resource, Default)]
pub struct OblivionLipSyncState {
    resolver: Option<OblivionVoiceResolver>,
    resolver_initialized: bool,
    clips: HashMap<String, Option<Arc<OblivionLip>>>,
    active: HashMap<FormId, ActiveOblivionLip>,
    /// Tracks `(speaker, sound_path, started_at)` already logged so each line logs once.
    logged_lines: HashMap<FormId, (String, f64)>,
    pub loaded_clips: u64,
    pub fallback_resolutions: u64,
    pub missing_clips: u64,
    /// Corrupt or unsupported `.lip` payloads that resolved in VFS but failed parsing
    /// (counted separately from `missing_clips` to avoid double-counting).
    pub parse_errors: u64,
}

/// Parses a TES4 `.lip` payload, tolerating the verified retail 2006 Oblivion `+1`
/// declared-length variant while rejecting arbitrary header corruption.
///
/// Provenance: observed directly in lawful local retail 2006 Oblivion BSA voice data
/// (`Oblivion - Voices1.bsa` and `Oblivion - Voices2.bsa`, e.g. `generic_greeting_00000931_1.lip`
/// across Imperial, Redguard, Breton, and High Elf voice folders) where the 12-byte `.lip`
/// header stores `declared == unpacked_len + 1` instead of the canonical `unpacked_len + 16`,
/// while the RLE-unpacked body equals `8 + frame_count * 33 * 4` bytes exactly.
pub fn parse_oblivion_lip_tolerant(bytes: &[u8]) -> Result<OblivionLip, fnv_voice::lip::LipError> {
    use fnv_voice::lip::{
        unpack_at_most, LipError, CHANNELS, DECLARED_EXTRA, HEADER_BYTES, MAX_UNPACKED,
    };
    match OblivionLip::parse(bytes) {
        Ok(lip) => Ok(lip),
        Err(orig_err @ (LipError::TooLong { .. } | LipError::Size { .. }))
            if bytes.len() >= HEADER_BYTES && bytes[0] != 0xFF =>
        {
            let declared = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
            let Ok(raw) = unpack_at_most(&bytes[HEADER_BYTES..], MAX_UNPACKED) else {
                return Err(orig_err);
            };
            if raw.len() < 8 {
                return Err(orig_err);
            }
            // Restrict recovery strictly to the evidenced vanilla `unpacked_len + 1` header
            // encoding; reject arbitrary/corrupt declared sizes (0, u32::MAX, +5, etc.).
            if declared != raw.len().saturating_add(1) {
                return Err(orig_err);
            }
            let frame_count = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize;
            let Some(expected_len) = frame_count
                .checked_mul(CHANNELS * 4)
                .and_then(|n| n.checked_add(8))
            else {
                return Err(orig_err);
            };
            if raw.len() != expected_len {
                return Err(orig_err);
            }
            let Some(fixed_declared) = u32::try_from(raw.len())
                .ok()
                .and_then(|n| n.checked_add(DECLARED_EXTRA))
            else {
                return Err(orig_err);
            };
            let mut normalized = bytes.to_vec();
            normalized[4..8].copy_from_slice(&fixed_declared.to_le_bytes());
            OblivionLip::parse(&normalized).map_err(|_| orig_err)
        }
        Err(err) => Err(err),
    }
}

impl OblivionLipSyncState {
    /// Ensure the `RACE.VNAM` voice/lip fallback resolver is initialized once from `lo`.
    pub fn ensure_resolver(&mut self, lo: &LoadOrder<'_>) -> &OblivionVoiceResolver {
        if !self.resolver_initialized {
            self.resolver_initialized = true;
            let resolver = OblivionVoiceResolver::from_load_order(lo);
            info!("oblivion lip: initialized RACE.VNAM voice/lip fallback resolver");
            self.resolver = Some(resolver);
        }
        self.resolver
            .get_or_insert_with(OblivionVoiceResolver::vanilla)
    }

    /// Resolve `.lip` bytes for `sound_path` using direct paired lookup first, then
    /// [`OblivionVoiceResolver`] (`altvoice` / `beggar` / `RACE.VNAM` shared-race fallback).
    pub fn resolve_lip_bytes_for_path(
        &mut self,
        bank: &VoiceBank,
        sound_path: &str,
        lo: &LoadOrder<'_>,
    ) -> Option<(String, Vec<u8>, bool)> {
        let direct = lip_path(sound_path);
        if let Some(bytes) = bank.read(&direct) {
            return Some((direct, bytes, false));
        }
        let parsed = parse_oblivion_voice_path(sound_path)?;
        let (qt, info_form_id, response_index) = parsed.parsed?;
        let (quest_edid, topic_edid) = qt.split_once('_')?;
        let gender = if parsed.gender.eq_ignore_ascii_case("f") {
            OblivionGender::Female
        } else {
            OblivionGender::Male
        };
        let req = OblivionVoiceRequest {
            plugin: parsed.plugin,
            race: parsed.race,
            gender,
            quest_edid,
            topic_edid,
            info_form_id,
            response_index,
            preferred_alt_voice: parsed.alt_voice,
        };
        let resolved = self.ensure_resolver(lo).resolve_in_vfs(bank.vfs(), &req);
        let chosen = resolved.lip_path?;
        let bytes = bank.read(&chosen)?;
        if resolved.used_fallback_race {
            self.fallback_resolutions += 1;
        }
        Some((chosen, bytes, resolved.used_fallback_race))
    }

    /// Load (with caching) and parse a TES4 `.lip` clip for `sound_path`.
    pub fn load_clip_for_spoken(
        &mut self,
        bank: &VoiceBank,
        sound_path: &str,
        lo: &LoadOrder<'_>,
    ) -> Option<(String, Arc<OblivionLip>, bool)> {
        let direct = lip_path(sound_path);
        if let Some(Some(clip)) = self.clips.get(&direct) {
            return Some((direct, Arc::clone(clip), false));
        }
        let Some((resolved_path, bytes, used_fallback)) =
            self.resolve_lip_bytes_for_path(bank, sound_path, lo)
        else {
            self.missing_clips += 1;
            return None;
        };
        if let Some(cached) = self.clips.get(&resolved_path) {
            return cached
                .as_ref()
                .map(|c| (resolved_path, Arc::clone(c), used_fallback));
        }
        match parse_oblivion_lip_tolerant(&bytes) {
            Ok(lip) => {
                let arc = Arc::new(lip);
                self.loaded_clips += 1;
                self.clips.insert(resolved_path.clone(), Some(Arc::clone(&arc)));
                Some((resolved_path, arc, used_fallback))
            }
            Err(err) => {
                warn!("oblivion lip: failed to parse {resolved_path}: {err}");
                self.clips.insert(resolved_path, None);
                self.parse_errors += 1;
                None
            }
        }
    }

    /// Step active pose sampling against `voice.spoken()` at real clock `now`.
    /// Also directly usable from unit tests with synthetic [`OblivionLip`] clips.
    pub fn update_active_pose(
        &mut self,
        speaker: FormId,
        sound_path: String,
        lip_path: String,
        used_fallback_race: bool,
        clip: Arc<OblivionLip>,
        position_seconds: f64,
    ) -> Option<&OblivionVisemePose> {
        self.update_active_pose_at(
            speaker,
            sound_path,
            0.0,
            lip_path,
            used_fallback_race,
            clip,
            position_seconds,
        )
    }

    /// Step active pose sampling keyed by `(speaker, sound_path, started_at)` so
    /// restarting the same voice line path resets and resamples cleanly.
    #[allow(clippy::too_many_arguments)]
    pub fn update_active_pose_at(
        &mut self,
        speaker: FormId,
        sound_path: String,
        started_at: f64,
        lip_path: String,
        used_fallback_race: bool,
        clip: Arc<OblivionLip>,
        position_seconds: f64,
    ) -> Option<&OblivionVisemePose> {
        let pose = clip.sample_visemes(position_seconds)?;
        let frame_count = clip.frame_count();
        let duration_seconds = clip.duration_seconds();
        self.active.insert(
            speaker,
            ActiveOblivionLip {
                speaker,
                sound_path,
                started_at,
                lip_path,
                used_fallback_race,
                frame_count,
                duration_seconds,
                position_seconds,
                pose,
                clip,
            },
        );
        self.active.get(&speaker).map(|a| &a.pose)
    }

    /// Current sampled 16-viseme pose for `speaker`, if actively speaking a loaded `.lip`.
    /// Exposed as the single shared diagnostic/FaceGen pose feed so downstream head/mouth
    /// morph drivers never re-decode `.lip` files independently.
    pub fn active_pose(&self, speaker: FormId) -> Option<&OblivionVisemePose> {
        self.active.get(&speaker).map(|a| &a.pose)
    }

    /// Dominant active viseme for `speaker` at the current frame, if speaking a loaded `.lip`.
    pub fn dominant_viseme(&self, speaker: FormId) -> Option<OblivionViseme> {
        self.active.get(&speaker).and_then(|a| a.pose.dominant_viseme)
    }

    /// Full active clip + pose entry for `speaker`.
    pub fn active_entry(&self, speaker: FormId) -> Option<&ActiveOblivionLip> {
        self.active.get(&speaker)
    }

    /// Iterate over all speakers currently holding a live sampled 16-viseme pose.
    pub fn active_poses(&self) -> impl Iterator<Item = (FormId, &OblivionVisemePose)> {
        self.active.iter().map(|(&id, entry)| (id, &entry.pose))
    }

    /// Number of speakers with a live sampled `.lip` pose this frame.
    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    /// Clears any active pose and logged line marker for `speaker` (e.g. when a new
    /// line starts whose `.lip` file is missing or fails to parse).
    pub fn invalidate_speaker(&mut self, speaker: FormId) {
        self.active.remove(&speaker);
        self.logged_lines.remove(&speaker);
    }

    /// Retain only active speakers still in `speaking_now`.
    pub fn prune_inactive(&mut self, speaking_now: &HashSet<FormId>) {
        self.active.retain(|id, _| speaking_now.contains(id));
        self.logged_lines.retain(|id, _| speaking_now.contains(id));
    }
}

/// Plugin installing [`OblivionLipSyncState`] and its per-frame 30 FPS sampler.
/// Strictly gated on [`nvf_assets::data::oblivion_game`].
pub struct OblivionLipSyncPlugin;

impl Plugin for OblivionLipSyncPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OblivionLipSyncState>().add_systems(
            Update,
            step_oblivion_lip_sync
                .in_set(PlaySet::Sync)
                .run_if(nvf_assets::data::oblivion_game),
        );
    }
}

fn step_oblivion_lip_sync(
    real: Res<Time<Real>>,
    voice: Option<Res<VoiceState>>,
    play_world: Option<Res<PlayWorld>>,
    mut state: ResMut<OblivionLipSyncState>,
) {
    let (Some(voice), Some(pw)) = (voice.as_deref(), play_world.as_deref()) else {
        state.prune_inactive(&HashSet::new());
        return;
    };
    let Some(bank) = voice.bank.as_deref() else {
        state.prune_inactive(&HashSet::new());
        return;
    };
    let _ = state.ensure_resolver(pw.0.lo);
    let now = real.elapsed_secs_f64();
    let mut speaking_now = HashSet::new();

    for spoken in voice.spoken() {
        let Some(sound_path) = spoken.path else {
            continue;
        };
        speaking_now.insert(spoken.speaker);
        let pos = spoken.position(now).max(0.0);

        let same_line = state.active.get(&spoken.speaker).is_some_and(|a| {
            a.sound_path == sound_path && (a.started_at - spoken.started_at).abs() < 1e-6
        });
        if same_line {
            if let Some(entry) = state.active.get_mut(&spoken.speaker) {
                if let Some(pose) = entry.clip.sample_visemes(pos) {
                    entry.position_seconds = pos;
                    entry.pose = pose;
                }
            }
            continue;
        }

        let already_logged = state
            .logged_lines
            .get(&spoken.speaker)
            .is_some_and(|(p, t)| p == sound_path && (*t - spoken.started_at).abs() < 1e-6);
        if already_logged {
            continue;
        }
        // Invalidate any previous line's active viseme pose immediately on line change,
        // even if resolving or parsing the new `.lip` fails.
        state.active.remove(&spoken.speaker);
        state
            .logged_lines
            .insert(spoken.speaker, (sound_path.to_string(), spoken.started_at));

        match state.load_clip_for_spoken(bank, sound_path, pw.0.lo) {
            Some((resolved_lip, clip, used_fallback)) => {
                let frames = clip.frame_count();
                let dur = clip.duration_seconds();
                let pose = state.update_active_pose_at(
                    spoken.speaker,
                    sound_path.to_string(),
                    spoken.started_at,
                    resolved_lip.clone(),
                    used_fallback,
                    clip,
                    pos,
                );
                let dom = pose
                    .and_then(|p| p.dominant_viseme)
                    .map_or("rest", |v| v.morph_name());
                let nonzero_visemes = pose
                    .map(|p| p.visemes.iter().filter(|&&w| w > 1e-4).count())
                    .unwrap_or(0);
                if used_fallback {
                    info!(
                        "oblivion lip: shared-race fallback {resolved_lip} ({frames} frames, {dur:.2} s, dominant={dom}, nonzero_visemes={nonzero_visemes}) for speaker {:08X}",
                        spoken.speaker.0
                    );
                } else {
                    info!(
                        "oblivion lip: loaded {resolved_lip} ({frames} frames, {dur:.2} s, fallback_race=false, dominant={dom}, nonzero_visemes={nonzero_visemes}) for speaker {:08X}",
                        spoken.speaker.0
                    );
                }
            }
            None => {
                // `missing_clips` / `parse_errors` are incremented inside `load_clip_for_spoken`
                // so parse failures are never double-counted.
                debug!(
                    "oblivion lip: no .lip found for {sound_path} (speaker {:08X})",
                    spoken.speaker.0
                );
            }
        }
    }

    state.prune_inactive(&speaking_now);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_inactive_clears_active_and_logged_lines() {
        let mut st = OblivionLipSyncState::default();
        let speaker = FormId(0x0001_2345);
        st.logged_lines
            .insert(speaker, ("sound\\voice\\test.mp3".to_string(), 1.5));
        st.prune_inactive(&HashSet::new());
        assert_eq!(st.active_count(), 0);
        assert!(st.logged_lines.is_empty());
    }

    #[test]
    fn same_path_restart_is_detected_by_started_at() {
        let mut st = OblivionLipSyncState::default();
        let speaker = FormId(0x0001_2345);
        let path = "sound\\voice\\oblivion.esm\\imperial\\m\\test.mp3";
        st.logged_lines.insert(speaker, (path.to_string(), 10.0));
        let same_start = st
            .logged_lines
            .get(&speaker)
            .is_some_and(|(p, t)| p == path && (*t - 10.0).abs() < 1e-6);
        let restarted = st
            .logged_lines
            .get(&speaker)
            .is_some_and(|(p, t)| p == path && (*t - 15.0).abs() < 1e-6);
        assert!(same_start);
        assert!(!restarted);
    }

    #[test]
    fn parse_oblivion_lip_tolerant_handles_plus_one_declared_header_and_rejects_truncation() {
        let mut frame = [0.0f32; fnv_voice::lip::CHANNELS];
        frame[0] = 0.75;
        let lip = Lip {
            version: 1,
            flag: 1,
            start_frame: -4,
            frames: vec![frame; 6],
        };
        let canonical = lip.to_bytes();
        // Standard +16 declared length parses cleanly.
        let parsed_std = parse_oblivion_lip_tolerant(&canonical).expect("canonical lip parses");
        assert_eq!(parsed_std.frame_count(), 6);

        // Vanilla variant: declared == unpacked_len + 1 instead of unpacked_len + 16.
        let mut plus_one = canonical.clone();
        let declared_std = u32::from_le_bytes([plus_one[4], plus_one[5], plus_one[6], plus_one[7]]);
        let declared_plus_one = declared_std - 15;
        plus_one[4..8].copy_from_slice(&declared_plus_one.to_le_bytes());
        assert!(OblivionLip::parse(&plus_one).is_err(), "strict parser rejects +1 header");
        let parsed_tolerant =
            parse_oblivion_lip_tolerant(&plus_one).expect("tolerant parser accepts +1 header with exact frame body");
        assert_eq!(parsed_tolerant.frame_count(), 6);
        let pose = parsed_tolerant.sample_visemes(0.0).expect("pose at t=0");
        assert!((pose.visemes[0] - 0.75).abs() < 1e-4);

        // Unrelated/corrupt declared sizes must be REJECTED even with a valid frame body.
        let unpacked_len = declared_std - fnv_voice::lip::DECLARED_EXTRA;
        for bad_declared in [0u32, u32::MAX, unpacked_len + 5] {
            let mut bad = canonical.clone();
            bad[4..8].copy_from_slice(&bad_declared.to_le_bytes());
            assert!(
                parse_oblivion_lip_tolerant(&bad).is_err(),
                "corrupt declared size {bad_declared} must be rejected"
            );
        }

        // Genuinely truncated body must still fail.
        let mut truncated = plus_one;
        truncated.truncate(fnv_voice::lip::HEADER_BYTES + 4);
        assert!(parse_oblivion_lip_tolerant(&truncated).is_err());
    }
}
