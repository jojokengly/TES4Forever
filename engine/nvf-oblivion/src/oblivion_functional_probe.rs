//! Gated functional probe & affirmative proof event stream (`T141` / `ENGINE-LOG-HOOKS-NEEDED.md`).
//!
//! Strictly inactive unless `NVF_PLAY_TEST_FUNCTIONS` points to a valid `request.json` file
//! (or a `proof <id>` step is explicitly scheduled via `NVF_PLAY_TEST_SCRIPT`).
//! Zero overhead and zero log noise during normal gameplay, FNV, or TTW runs.

mod combat;
mod interactions;
mod options;
mod play;
mod receipts;
mod scene;
mod services;
pub(crate) use services::button;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use fnv_sim::FormId;
pub use scene::install_materials;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Global counter incremented by Oblivion-gated systems so the independent FNV control
/// (`goodsprings`) can verify `tes4_systems == 0`.
static TES4_SYSTEM_TICKS: AtomicU64 = AtomicU64::new(0);

/// Records one execution of an Oblivion-gated system (no-op unless probe is active).
#[inline]
pub fn record_tes4_system_tick() {
    TES4_SYSTEM_TICKS.fetch_add(1, Ordering::Relaxed);
}

/// Returns total recorded Oblivion-gated system ticks in this process.
#[inline]
pub fn tes4_system_ticks() -> u64 {
    TES4_SYSTEM_TICKS.load(Ordering::Relaxed)
}

/// Request schema written by `run_functional_suite.py --run full`.
#[derive(Debug, Clone, Deserialize)]
pub struct ProofRequest {
    pub version: u32,
    pub run: String,
    pub phase: String,
    pub steps: Vec<ProofStep>,
}

/// Single ordered step in `request.json`.
/// `action` is human documentation only and is NEVER evaluated as code.
#[derive(Debug, Clone, Deserialize)]
pub struct ProofStep {
    pub id: String,
    #[allow(dead_code)]
    pub action: String,
    #[serde(default)]
    pub after: Option<String>,
}

/// Queue for ad-hoc `proof <id>` script commands (`script.rs` -> `test_aid.rs`).
#[derive(Resource, Default, Debug)]
pub struct OblivionFunctionalProbeQueue {
    pub pending_ids: Vec<String>,
}

/// Real loading-screen UI observation captured while `Loading::active()` is true.
#[derive(Resource, Default, Clone, Debug)]
struct LoadingObservation {
    observed: bool,
    tip_chars: usize,
    art_loaded: bool,
    clipped: bool,
}

fn observe_loading_screen(
    loading: Option<Res<nvf_play::loading::Loading>>,
    mut obs: ResMut<LoadingObservation>,
    hints: Query<(
        &nvf_play::loading::OblivionLoadingHint,
        &UiGlobalTransform,
        &ComputedNode,
        &InheritedVisibility,
    )>,
    images_q: Query<(&ImageNode, &InheritedVisibility)>,
    images: Option<Res<Assets<Image>>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
) {
    if !loading.is_some_and(|l| l.active()) {
        return;
    }
    let view = windows
        .iter()
        .next()
        .map(|w| w.physical_size().as_vec2());
    for (hint, t, node, vis) in &hints {
        let chars = hint.0.trim().chars().count();
        if chars == 0 || !vis.get() {
            continue;
        }
        let size = node.size();
        let clipped = view.is_some_and(|v| {
            size.min_element() > 0.0
                && ((t.translation - size * 0.5).min_element() < -1.0
                    || (t.translation + size * 0.5).x > v.x + 1.0
                    || (t.translation + size * 0.5).y > v.y + 1.0)
        });
        obs.observed = true;
        obs.tip_chars = obs.tip_chars.max(chars);
        obs.clipped = clipped;
    }
    if let Some(assets) = images.as_deref() {
        let loaded = images_q
            .iter()
            .any(|(img, vis)| vis.get() && assets.contains(img.image.id()));
        if loaded {
            obs.observed = true;
            obs.art_loaded = true;
        }
    }
}

/// Completed screenshot receipt handed back from the Bevy `ScreenshotCaptured` observer.
#[derive(Clone, Debug)]
struct CapturedPngReceipt {
    step_id: String,
    file_name: String,
    sha256: String,
}

/// Per-step bounded state machine phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepStage {
    Prepare,
    Settle(u8),
    Drive,
    Observe,
    AwaitScreenshot,
    AwaitClose(u8),
}

/// Active functional probe driver resource (only inserted when `NVF_PLAY_TEST_FUNCTIONS` is set).
const MAX_FIXTURE_RESTORE_RETRIES: u16 = 60;

#[derive(Resource)]
struct ProbeRunner {
    request: ProofRequest,
    interaction: interactions::Interaction,
    cursor: usize,
    stage: StepStage,
    frame: u64,
    announced_ready: bool,
    story_start: Option<receipts::Sample>,
    active_gate: Option<FormId>,
    walk_speed: Option<f32>,
    start_secs: Option<f32>,
    initial: Option<BTreeMap<&'static str, String>>,
    ticks: u16,
    apex: f32,
    play: play::Actions,
    items: services::Items,
    survey: scene::Survey,
    paired_door: scene::PairedDoorState,
    option: options::Trial,
    before: receipts::Sample,
    baseline_feet: Option<[f32; 3]>,
    save_issued: bool,
    save_closed: SaveWindow,
    step_fields: Map<String, Value>,
    interventions: Vec<String>,
    fixture_provisioned: bool,
    fixture_provision_errors: Vec<String>,
    prepared_book: Option<(FormId, Option<FormId>, i32)>,
    wait_menu_was_open: bool,
    fixture_restore: FixtureRestoreSnapshot,
    restore_retry_frames: u16,
    restore_failed_fatal: Option<&'static str>,
    bow_setup_ready: bool,
    bow_setup_error: Option<String>,
    sword_setup_ready: bool,
    sword_setup_error: Option<String>,
    pre_cast_mp: Option<f64>,
    observed_magicka_spent: Option<f64>,
    before_active_effects: Option<Vec<combat::ActiveEffectSnap>>,
    selected_travel_dest: Option<receipts::SelectedTravelDestination>,
    travel_baseline_seq: u64,
    screenshot_wait_frames: u16,
    pending_receipt: Arc<Mutex<Option<CapturedPngReceipt>>>,
}

impl ProbeRunner {
    fn new(request: ProofRequest) -> Self {
        Self {
            request,
            interaction: Default::default(),
            cursor: 0,
            stage: StepStage::Prepare,
            frame: 0,
            announced_ready: false,
            story_start: None,
            active_gate: None,
            walk_speed: None,
            start_secs: None,
            initial: None,
            ticks: 0,
            apex: 0.,
            play: default(),
            items: default(),
            survey: default(),
            paired_door: scene::PairedDoorState::Fresh,
            option: default(),
            before: default(),
            baseline_feet: None,
            save_issued: false,
            save_closed: default(),
            step_fields: Map::new(),
            interventions: Vec::new(),
            fixture_provisioned: false,
            fixture_provision_errors: Vec::new(),
            prepared_book: None,
            wait_menu_was_open: false,
            fixture_restore: FixtureRestoreSnapshot::default(),
            restore_retry_frames: 0,
            restore_failed_fatal: None,
            bow_setup_ready: true,
            bow_setup_error: None,
            sword_setup_ready: true,
            sword_setup_error: None,
            pre_cast_mp: None,
            observed_magicka_spent: None,
            before_active_effects: None,
            selected_travel_dest: None,
            travel_baseline_seq: 0,
            screenshot_wait_frames: 0,
            pending_receipt: Arc::new(Mutex::new(None)),
        }
    }

    /// Resets per-step survey state while preserving explicit 3-state paired-door tracking
    /// (`Fresh -> Active -> Invalidated`) across `closed -> opened -> door_collision`.
    ///
    /// A failed initial selection (no candidate door or missing `Location`), space change,
    /// disappeared door, or relocked door transitions to `Invalidated`, which persists
    /// through all remaining paired steps instead of resetting to `Fresh` or silently
    /// substituting another door. Only an explicit new paired sequence (`closed`) or an
    /// unrelated step resets back to `Fresh`.
    fn prepare_paired_door(&mut self, step_id: &str, space_id: Option<u32>) {
        if matches!(step_id, "opened" | "door_collision") {
            let next = match (self.paired_door, space_id) {
                (scene::PairedDoorState::Active { space, door_id }, Some(cur_space))
                    if space == cur_space =>
                {
                    scene::PairedDoorState::Active { space, door_id }
                }
                (scene::PairedDoorState::Active { .. }, _)
                | (scene::PairedDoorState::Invalidated, _) => scene::PairedDoorState::Invalidated,
                (scene::PairedDoorState::Fresh, _) => scene::PairedDoorState::Fresh,
            };
            self.paired_door = next;
            let mut survey = scene::Survey::default();
            survey.set_paired_state(next);
            self.survey = survey;
            return;
        }
        self.paired_door = scene::PairedDoorState::Fresh;
        self.survey = default();
    }
}

/// Installs the gated functional probe ONLY when `NVF_PLAY_TEST_FUNCTIONS` is set in the environment.
pub(crate) fn install(app: &mut App) {
    app.init_resource::<OblivionFunctionalProbeQueue>();
    let Some(path) = std::env::var_os("NVF_PLAY_TEST_FUNCTIONS") else {
        return;
    };
    let path = PathBuf::from(path);
    let raw = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            warn!(
                "oblivion_functional_probe: cannot read {}: {e}",
                path.display()
            );
            return;
        }
    };
    let req: ProofRequest = match serde_json::from_str(&raw) {
        Ok(r) => r,
        Err(e) => {
            warn!(
                "oblivion_functional_probe: invalid request {}: {e}",
                path.display()
            );
            return;
        }
    };
    if req.version != 1 {
        warn!(
            "oblivion_functional_probe: unsupported request version {} (expected 1)",
            req.version
        );
        return;
    }
    let valid = match req.phase.as_str() {
        "story" | "cold" => nvf_assets::data::oblivion_game(),
        "fnv" => {
            !nvf_assets::data::oblivion_game() && req.steps.iter().all(|s| s.id == "goodsprings")
        }
        _ => false,
    };
    if !valid
        || req.steps.iter().any(|s| {
            s.id.is_empty() || !s.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    {
        warn!("functional probe: incompatible game or invalid request");
        return;
    }
    if req.phase == "story" || req.phase == "cold" {
        app.init_resource::<Checkpoint>();
        // Registered only for the isolated runner. The observer contributes
        // no bytes to the save and does not participate in restoration.
        nvf_play::save::add_save_hook(
            app,
            nvf_play::save::SaveHook {
                key: "functional_snapshot_observer",
                save: |world| {
                    if let Some(checkpoint) = world.get_resource::<Checkpoint>() {
                        if checkpoint.armed {
                            if let Ok(mut values) = checkpoint.values.lock() {
                                if values.is_none() {
                                    *values = Some(compute_six_state_digests(world));
                                }
                            }
                        }
                    }
                    None
                },
                load: |_, _| {},
                remap: None,
            },
        );
        if req.phase == "cold" {
            app.add_systems(
                Update,
                cold_checkpoint.after(nvf_play::save::SaveSnapshotSystems),
            )
            .add_systems(PostUpdate, cold_checkpoint);
        }
    }
    if req.phase == "story" {
        app.add_systems(
            PreUpdate,
            options::pointer
                .after(bevy::input::InputSystems)
                .before(bevy::ui::UiSystems::Focus),
        )
        .add_systems(
            Update,
            options::picked.before(nvf_play::main_menu::MenuChoice),
        )
        .add_systems(
            Update,
            interactions::tap
                .after(nvf_play::PlaySet::Input)
                .before(nvf_play::PlaySet::Activation),
        )
        .add_systems(PreUpdate, play::hotkeys.after(bevy::input::InputSystems))
        .add_systems(PreUpdate, play::book_keys.after(bevy::input::InputSystems))
        .add_systems(PreUpdate, play::sneak_keys.after(bevy::input::InputSystems))
        .add_systems(PreUpdate, play::grab_keys.after(bevy::input::InputSystems))
        .add_systems(PreUpdate, options::bindings_keys.after(bevy::input::InputSystems))
        .add_systems(Last, play::rested)
        .add_systems(PreUpdate, combat::keys.after(bevy::input::InputSystems))
        .add_systems(Last, combat::results)
        .init_resource::<LoadingObservation>()
        .add_systems(Update, observe_loading_screen);
    }
    let ready_run = req.run.clone();
    let ready_phase = req.phase.clone();
    app.insert_resource(ProbeRunner::new(req))
        .add_systems(Startup, move || {
            info!("NVF_PROOF_READY {ready_run} {ready_phase}");
        })
        .add_systems(
            Update,
            receipts::movement
                .after(nvf_play::PlaySet::Input)
                .before(nvf_play::PlaySet::Physics),
        )
        .add_systems(Update, step_probe_world.after(nvf_play::PlaySet::Ui));
}

/// Pure FIPS 180-4 SHA-256 returning a 64-character lowercase hex digest (zero external deps).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, b) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*b);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(out, "{word:08x}");
    }
    out
}

/// Computes SHA-256 of a completed file on disk.
pub fn sha256_file(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some(sha256_hex(&bytes))
}

/// Minimum pixel dimension accepted by [`write_captured_png`] so Bevy's `1×1` minimized
/// window placeholder texture is never written to disk or emitted as a proof receipt.
const MIN_CAPTURE_DIM: u32 = 64;

/// Encodes a Bevy `ScreenshotCaptured` image buffer to a 1280×720 RGBA PNG on disk
/// and returns its lowercase SHA-256 digest over the exact completed file bytes.
fn write_captured_png(image: &Image, path: &Path) -> Option<String> {
    let size = image.texture_descriptor.size;
    let w = size.width;
    let h = size.height;
    if w < MIN_CAPTURE_DIM || h < MIN_CAPTURE_DIM {
        warn!(
            "functional probe: rejecting tiny/minimized capture {}x{} for {} (min {}x{})",
            w,
            h,
            path.display(),
            MIN_CAPTURE_DIM,
            MIN_CAPTURE_DIM,
        );
        return None;
    }
    let data = image.data.as_deref()?;
    if data.len() < (w as usize) * (h as usize) * 4 {
        return None;
    }
    let bgra = matches!(
        image.texture_descriptor.format,
        TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb
    );
    let mut rgba = Vec::with_capacity((w as usize) * (h as usize) * 4);
    for px in data
        .as_chunks::<4>()
        .0
        .iter()
        .take((w as usize) * (h as usize))
    {
        if bgra {
            rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
        } else {
            rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
    }
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgba).ok()?;
    }
    std::fs::write(path, &encoded).ok()?;
    Some(sha256_hex(&encoded))
}

#[derive(Resource, Default)]
struct Checkpoint {
    armed: bool,
    values: Mutex<Option<BTreeMap<&'static str, String>>>,
}

// apply_engine runs after PlaySet::Sync in Update. Read the restored
// resources at the first PostUpdate before the next simulation tick.
fn cold_checkpoint(world: &World) {
    if !receipts::saved(world, "Loaded ") {
        return;
    }
    if let Ok(mut values) = world.resource::<Checkpoint>().values.lock() {
        if values.is_none() {
            *values = Some(compute_six_state_digests(world));
        }
    }
}

/// Builds the 6 independent canonical state-group digests (`magic`, `world`, `combat`,
/// `ai`, `inventory`, `quest`) required by `ENGINE-LOG-HOOKS-NEEDED.md` for `save` / `reload`.
pub fn compute_six_state_digests(world: &World) -> BTreeMap<&'static str, String> {
    let mut out = BTreeMap::new();

    // 1. magic: persistent OblivionMagicRuntime + active effect timers + custom defs
    let magic_val = world
        .get_resource::<crate::oblivion_magic::OblivionMagicRuntime>()
        .map(|rt| {
            let ae = world.get_resource::<crate::oblivion_magic::OblivionMagicActorEffects>();
            let snap = crate::oblivion_magic::snapshot_oblivion_magic_state_with_actors(rt, ae);
            serde_json::to_value(snap).unwrap_or(Value::Null)
        })
        .unwrap_or(Value::Null);
    out.insert("magic", sha256_hex(canonical_json(&magic_val).as_bytes()));

    // 2. world: calendar + location + OblivionWorldState (gates/dlc/stolen)
    let cal_val = world
        .get_resource::<nvf_play::sim::SimState>()
        .and_then(|s| s.world.calendar().ok())
        .map(|c| {
            json!({
                "year": c.year,
                "month": c.month,
                "day": c.day,
                "hour": c.hour.to_bits(),
                "days_passed": c.days_passed.to_bits(),
            })
        })
        .unwrap_or(Value::Null);
    let obl_world_val = world
        .get_resource::<nvf_play::script::ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .map(|rt| fnv_game::snapshot_serde::oblivion_world_to_value(&rt.game.oblivion_world).unwrap_or(Value::Null))
        .unwrap_or(Value::Null);
    let location = world
        .get_resource::<nvf_play::Location>()
        .map(|l| (l.world, l.interior));
    let world_val =
        json!({ "calendar": cal_val,"location":location, "oblivion_world": obl_world_val });
    out.insert("world", sha256_hex(canonical_json(&world_val).as_bytes()));

    // 3. combat: OblivionCombatState persistent snapshot
    let combat_val = world
        .get_resource::<crate::oblivion_combat::OblivionCombatState>()
        .map(|c| serde_json::to_value(c).unwrap_or(Value::Null))
        .unwrap_or(Value::Null);
    out.insert("combat", sha256_hex(canonical_json(&combat_val).as_bytes()));

    // 4. ai: crime_gold, completed daily packages, dispositions, linked pathpoints
    let ai_val = world
        .get_resource::<nvf_play::script::ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .map(|rt| {
            json!({
                "crime_gold": rt.game.oblivion_scripts.crime_gold,
                "completed_daily": rt.game.oblivion_scripts.completed_daily_packages.iter().map(|f| f.0).collect::<Vec<_>>(),
                "hostile_guards": rt.game.oblivion_scripts.hostile_guards.iter().map(|f| f.0).collect::<Vec<_>>(),
                "linked_pathpoints": rt.game.oblivion_scripts.linked_pathpoints_enabled.iter().map(|(k, v)| (k.0, *v)).collect::<Vec<_>>(),
            })
        })
        .unwrap_or(Value::Null);
    use crate::oblivion_ai_save::AiPersistence;
    let ai_progress = world
        .get_resource::<crate::ai::OblivionAiSystemState>()
        .map(|ai| {
            let mut payload = ai.save_payload();
            payload.npcs.sort_by_key(|n| n.id);
            for n in &mut payload.npcs {
                n.completed.sort_unstable();
            }
            payload
        });
    out.insert(
        "ai",
        sha256_hex(canonical_json(&json!([ai_val, ai_progress])).as_bytes()),
    );

    // 5. inventory: sorted PLAYER_REF inventory groups (base FormId, count, condition bits, equipped)
    let inv_val = world
        .get_resource::<nvf_play::sim::SimState>()
        .and_then(|s| s.world.peek(FormId::PLAYER_REF))
        .and_then(|r| r.inventory.as_ref())
        .map(|inv| {
            let mut rows: Vec<_> = inv
                .groups()
                .filter(|(_, _, c)| *c > 0)
                .map(|(id, ex, c)| {
                    (
                        id.0,
                        c,
                        ex.condition.map_or(u32::MAX, f32::to_bits),
                        ex.equipped,
                        ex.owner,
                        ex.mods,
                        ex.live,
                        ex.magazine,
                    )
                })
                .collect();
            rows.sort_unstable();
            json!(rows)
        })
        .unwrap_or(Value::Null);
    out.insert("inventory", sha256_hex(canonical_json(&inv_val).as_bytes()));

    // 6. quest: sorted active quest stages + Oblivion character RPG progression
    let quest_val = world
        .get_resource::<nvf_play::script::ScriptState>()
        .and_then(|s| s.rt.as_ref())
        .map(|rt| {
            let mut quests: Vec<_> = rt
                .game
                .quests
                .iter()
                .map(|(qid, st)| (qid.0, st.stage(),st.running,st.completed,st.failed,&st.stages_done))
                .collect();
            quests.sort_unstable();
            json!({
                "quests": quests,
                "player_oblivion": rt.game.player.oblivion.as_ref().map(|o| fnv_game::snapshot_serde::oblivion_character_to_value(o).unwrap_or(Value::Null)),
            })
        })
        .unwrap_or(Value::Null);
    out.insert("quest", sha256_hex(canonical_json(&quest_val).as_bytes()));

    out
}

/// Deterministic canonical JSON serializer with sorted object keys.
fn canonical_json(v: &Value) -> String {
    match v {
        Value::Object(map) => {
            let sorted: BTreeMap<&String, &Value> = map.iter().collect();
            let mut s = String::from("{");
            for (i, (k, val)) in sorted.into_iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str(&serde_json::to_string(k).unwrap_or_default());
                s.push(':');
                s.push_str(&canonical_json(val));
            }
            s.push('}');
            s
        }
        Value::Array(arr) => {
            let mut s = String::from("[");
            for (i, val) in arr.iter().enumerate() {
                if i > 0 {
                    s.push(',');
                }
                s.push_str(&canonical_json(val));
            }
            s.push(']');
            s
        }
        _ => serde_json::to_string(v).unwrap_or_else(|_| "null".to_string()),
    }
}

/// Locates the unique `t141.nvfsave` file under the active save dir (`SaveConfig::dir`
/// when present, else `fnv_install::HOME_ENV` = `TES4FOREVER_HOME`) and hashes its bytes.
fn find_t141_save_sha256_in(save_dir: Option<&std::path::Path>, tes4_home: Option<&std::ffi::OsStr>) -> Option<String> {
    let root = save_dir
        .map(PathBuf::from)
        .or_else(|| tes4_home.filter(|v| !v.is_empty()).map(PathBuf::from))?;
    let mut stack = vec![root];
    let mut found = Vec::new();
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().and_then(|n| n.to_str()) == Some("t141.nvfsave") {
                found.push(p);
            }
        }
    }
    if found.len() != 1 || found[0].metadata().ok()?.len() == 0 {
        return None;
    }
    sha256_file(&found[0])
}

/// Resolves `t141.nvfsave` strictly from the live `SaveConfig` (respecting `SaveConfig::none()`)
/// or from `fnv_install::HOME_ENV` (`TES4FOREVER_HOME`) when `SaveConfig` is absent.
fn find_t141_save_sha256(world: &World) -> Option<String> {
    if let Some(cfg) = world.get_resource::<nvf_play::save::SaveConfig>() {
        return find_t141_save_sha256_in(cfg.dir.as_deref(), None);
    }
    let env = std::env::var_os(fnv_install::HOME_ENV);
    find_t141_save_sha256_in(None, env.as_deref())
}

/// Formats one structured `NVF_PROOF <json>` line matching `run_functional_suite.py::events`.
pub fn format_proof_event(
    run: &str,
    process: u32,
    id: &str,
    frame: u64,
    file: &str,
    sha256: &str,
    fields: &Map<String, Value>,
) -> String {
    let mut obj = Map::new();
    obj.insert("version".to_string(), json!(1));
    obj.insert("run".to_string(), json!(run));
    obj.insert("process".to_string(), json!(process));
    obj.insert("id".to_string(), json!(id));
    obj.insert("frame".to_string(), json!(frame.max(1)));
    obj.insert("file".to_string(), json!(file));
    obj.insert("sha256".to_string(), json!(sha256));
    for (k, v) in fields {
        if !matches!(
            k.as_str(),
            "version" | "run" | "process" | "id" | "frame" | "file" | "sha256"
        ) {
            obj.insert(k.clone(), v.clone());
        }
    }
    format!(
        "NVF_PROOF {}",
        serde_json::to_string(&Value::Object(obj)).unwrap_or_else(|_| "{}".to_string())
    )
}

/// Observes live committed engine state for a step without fabricating outcomes from expected values.
fn observe_step_state(
    world: &World,
    step_id: &str,
    baseline_feet: Option<[f32; 3]>,
) -> Map<String, Value> {
    let mut f = Map::new();
    match step_id {
        "goodsprings" => {
            let is_obl = nvf_assets::data::oblivion_game();
            f.insert("game".into(), json!(if is_obl { "TES4" } else { "FNV" }));
            let walked = match (
                baseline_feet,
                world
                    .get_resource::<nvf_play::player::Player>()
                    .map(|p| p.feet),
            ) {
                (Some(a), Some(b)) => {
                    let dx = b[0] - a[0];
                    let dy = b[1] - a[1];
                    (dx * dx + dy * dy).sqrt() > 1.0
                }
                _ => false,
            };
            f.insert("walked".into(), json!(walked));
            f.insert("tes4_systems".into(), json!(tes4_system_ticks()));
        }
        "save" | "reload" => {
            let digests = world
                .get_resource::<Checkpoint>()
                .and_then(|c| c.values.lock().ok()?.clone())
                .unwrap_or_default();
            let mut state_map = Map::new();
            for (k, v) in digests {
                state_map.insert(k.to_string(), json!(v));
            }
            f.insert("state".into(), Value::Object(state_map));
            if let Some(save_sha) = find_t141_save_sha256(world) {
                f.insert("save_sha256".into(), json!(save_sha));
            }
        }
        "wait" => {
            let closed = world
                .get_resource::<nvf_play::wait::WaitMenu>()
                .is_none_or(|m| !m.is_open());
            f.insert("closed".into(), json!(closed));
        }
        _ => {
            // Generic live telemetry for any scheduled `proof <id>` check.
            if let Some(p) = world.get_resource::<nvf_play::player::Player>() {
                f.insert("feet".into(), json!(p.feet));
            }
            if let Some(st) = world.get_resource::<nvf_play::combat::CombatStats>() {
                f.insert("actor_shots".into(), json!(st.actor_shots));
                f.insert("actor_strikes".into(), json!(st.actor_strikes));
            }
        }
    }
    f
}

fn race_open(world: &World) -> bool {
    use nvf_play::chargen::{ChargenMenus, OpenMenu};
    matches!(world.get_resource::<ChargenMenus>().and_then(|m| m.open.as_ref()),
        Some(OpenMenu::Oblivion(m)) if m.kind == fnv_game::oblivion_chargen::OblivionMenuKind::RaceMenu)
}

fn commit_race(
    menu: &mut nvf_play::chargen::OblivionChargenMenu,
    g: &mut fnv_game::Game<'_>,
    creator: Option<&nvf_play::creator::CreatorData>,
) -> Result<bool, String> {
    if menu.kind != fnv_game::oblivion_chargen::OblivionMenuKind::RaceMenu {
        return Ok(false);
    }
    menu.apply_live_appearance(g, creator);
    menu.commit(g)
}

fn after_capture(
    world: &mut World,
    request: &ProofRequest,
    cursor: usize,
    interventions: &mut Vec<String>,
) -> StepStage {
    use nvf_play::chargen::{ChargenMenus, OpenMenu};
    let step = &request.steps[cursor];
    if step.id.starts_with("opt_") || step.id == "display_confirm" {
        let on_title = world
            .get_resource::<nvf_play::main_menu::MainMenu>()
            .is_some_and(|m| m.open);
        if on_title {
            if let Some(mut opts) =
                world.get_resource_mut::<crate::oblivion_options::OblivionOptionsState>()
            {
                opts.close();
            }
            if let Some(mut page) = world.get_resource_mut::<nvf_play::pause::Page>() {
                *page = nvf_play::pause::Page::Main;
            }
        } else {
            close_all_menus(world);
        }
    } else if matches!(step.id.as_str(), "bindings" | "greeting" | "portrait") {
        close_all_menus(world);
    }
    if step.id.eq_ignore_ascii_case("cast_conjuration") {
        combat::dismiss_summons(world);
    }
    if step.id == "arrest" {
        maybe_diagnostic_repair(world, interventions, &step.id, "post_arrest");
    }
    if request.phase != "story"
        || step.id != "mq01_race"
        || step.after.as_deref() != Some("chargen_finish")
        || !race_open(world)
    {
        return StepStage::Prepare;
    }
    world.resource_scope(|world, mut menus: Mut<ChargenMenus>| {
        if menus.answered {
            return;
        }
        let Some(OpenMenu::Oblivion(menu)) = menus.open.as_mut() else {
            return;
        };
        let creator = world
            .get_resource::<nvf_play::creator::CreatorData>()
            .cloned();
        match interactions::live(world, |g| commit_race(menu, g, creator.as_ref())) {
            Some(Ok(true)) => {
                menus.answered = true;
                menus.dirty = true;
            }
            other => warn!("functional probe: RaceMenu Done refused: {other:?}"),
        }
    });
    StepStage::AwaitClose(60)
}

/// Opt-in diagnostic-only repair switch. Off by default so zero-bypass functional
/// suite runs preserve uninterrupted gameplay failures honestly; when explicitly enabled
/// for downstream persistence diagnostics, every repair is recorded in `NVF_PROOF`
/// (`probe_repaired: true`) so repaired runs are excluded from zero-bypass acceptance.
fn diagnostic_repair_enabled() -> bool {
    std::env::var("NVF_PROBE_DIAGNOSTIC_REPAIR")
        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn stamp_probe_interventions(interventions: &[String], fields: &mut Map<String, Value>) {
    if !interventions.is_empty() {
        fields.insert("probe_repaired".into(), json!(true));
        fields.insert("probe_interventions".into(), json!(interventions));
    }
}

/// Single guarded entry point for any diagnostic-only state mutation in the functional
/// probe. Strictly off by default (`NVF_PROBE_DIAGNOSTIC_REPAIR=1` required); whenever
/// enabled, records `"{step_id}:{reason}"` in `interventions` so every subsequent
/// `NVF_PROOF` carries `probe_repaired: true` and is excluded from zero-bypass acceptance.
pub(super) fn maybe_diagnostic_mutate_if<F: FnOnce(&mut World)>(
    enabled: bool,
    world: &mut World,
    interventions: &mut Vec<String>,
    step_id: &str,
    reason: &str,
    mutate: F,
) -> bool {
    if !enabled {
        return false;
    }
    interventions.push(format!("{step_id}:{reason}"));
    mutate(world);
    true
}

pub(super) fn maybe_diagnostic_mutate<F: FnOnce(&mut World)>(
    world: &mut World,
    interventions: &mut Vec<String>,
    step_id: &str,
    reason: &str,
    mutate: F,
) -> bool {
    maybe_diagnostic_mutate_if(
        diagnostic_repair_enabled(),
        world,
        interventions,
        step_id,
        reason,
        mutate,
    )
}

/// Single guarded entry point for every diagnostic-only gameplay repair. Never runs in
/// default zero-bypass mode; when explicitly opted in via `NVF_PROBE_DIAGNOSTIC_REPAIR=1`,
/// records the intervention on `ProbeRunner` so all subsequent receipts are marked
/// `probe_repaired: true`.
fn maybe_diagnostic_repair(
    world: &mut World,
    interventions: &mut Vec<String>,
    step_id: &str,
    reason: &str,
) -> bool {
    maybe_diagnostic_mutate(world, interventions, step_id, reason, stabilize_player_after_combat)
}

/// Clears residual guard combat/bounty/aggro and revives/restores player health ONLY
/// when explicit diagnostic repair is enabled (`NVF_PROBE_DIAGNOSTIC_REPAIR=1`),
/// recording the intervention on the runner.
fn stabilize_player_after_combat(world: &mut World) {
    if let Some(mut ai) = world.get_resource_mut::<crate::ai::OblivionAiSystemState>() {
        crate::ai::clear_guard_arrest_on_resolution(&mut ai);
        ai.player_bounty = 0;
        for npc in ai.npcs.values_mut() {
            if npc.is_guard {
                npc.combat_target_player = false;
                npc.provoked = false;
                npc.combat_route_active = false;
                npc.guard_arrest_cooldown = 0.0;
            }
        }
    }
    interactions::live(world, |g| {
        g.oblivion_scripts.crime_gold = 0;
        let mut guards: Vec<FormId> = std::mem::take(&mut g.oblivion_scripts.hostile_guards)
            .into_iter()
            .collect();
        for (actor, _) in g.player_combat_holders() {
            if fnv_game::oblivion_systems::is_guard_actor(g, actor) {
                guards.push(actor);
            }
        }
        guards.sort_unstable();
        guards.dedup();
        for guard in guards {
            g.stop_combat(guard);
        }
        if g.is_dead(FormId::PLAYER_REF) {
            g.resurrect(FormId::PLAYER_REF, false);
        }
        let max_hp = g.health_now_and_full(FormId::PLAYER_REF).1.max(1.0);
        fnv_game::functions::actor::restore(
            g,
            FormId::PLAYER_REF,
            fnv_game::actor_values::HEALTH,
            max_hp,
        );
        if let Some(o) = g.player.oblivion.as_mut() {
            o.health = o.max_health;
        }
    });
}

/// Clears non-inventory overlays/pause/console before opening Inventory/Magic for hotkey
/// wheel binding without sending a racing `Command::Close` that could cancel `OpenInventory`.
fn clear_blocking_overlays_for_inventory(world: &mut World) {
    if let Some(mut console) = world.get_resource_mut::<nvf_play::console::Console>() {
        console.open = false;
        console.open_asked = false;
    }
    if let Some(mut overlay) =
        world.get_resource_mut::<crate::oblivion_menu::live_submenus::OblivionSubmenuOverlay>()
    {
        overlay.parent = None;
        overlay.close();
    }
    if let Some(mut opts) =
        world.get_resource_mut::<crate::oblivion_options::OblivionOptionsState>()
    {
        opts.close();
    }
    if let Some(mut paused) = world.get_resource_mut::<nvf_play::pause::Paused>() {
        paused.0 = false;
    }
    if let Some(mut wait) = world.get_resource_mut::<nvf_play::wait::WaitMenu>() {
        wait.0 = None;
    }
    if let Some(mut levelup) = world.get_resource_mut::<nvf_play::levelup::LevelUpMenu>() {
        levelup.open = None;
    }
    if let Some(mut lockpick) = world.get_resource_mut::<nvf_play::lockpick::LockpickScreen>() {
        lockpick.0 = None;
    }
    if let Some(mut script) = world.get_resource_mut::<nvf_play::script::ScriptState>() {
        if let Some(rt) = script.rt.as_mut() {
            rt.game.dialogue = None;
            rt.game.menu = None;
        }
    }
    if let Some(mut next) = world.get_resource_mut::<NextState<nvf_play::PlayState>>() {
        next.set(nvf_play::PlayState::Playing);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeySettle {
    Proceed,
    Wait,
    RetryOpen,
}

const HOTKEY_SETTLE_MAX_RETRIES: u16 = 30;

/// Bounded readiness check for `hotkey*` steps before entering `Drive`: waits until
/// `ActiveMenu` is open in `Mode::Inventory` and `OblivionMenuState` has an active hotkey
/// candidate (populated once the Magic tab renders), retrying `OpenInventory` if closed.
fn hotkey_settle_decision(inv_open: bool, candidate_ready: bool, retries: u16) -> HotkeySettle {
    if (inv_open && candidate_ready) || retries >= HOTKEY_SETTLE_MAX_RETRIES {
        HotkeySettle::Proceed
    } else if !inv_open {
        HotkeySettle::RetryOpen
    } else {
        HotkeySettle::Wait
    }
}

/// Re-aims the player at the actual physics hit-volume center of the nearest living combat
/// target during `melee` (without bypassing hit detection or inflicting damage directly).
fn aim_melee_target(world: &mut World) {
    let Some(eye) = world
        .get_resource::<nvf_play::player::Player>()
        .map(|p| p.eye())
    else {
        return;
    };
    let targets: Vec<(FormId, Option<[f32; 3]>)> = interactions::live(world, |g| {
        g.player_combat_holders()
            .filter(|(id, _)| !g.is_dead(*id))
            .map(|(id, _)| (id, g.world.peek(id).map(|a| a.pos)))
            .collect()
    })
    .unwrap_or_default();
    if targets.is_empty() {
        return;
    }
    let best = {
        let phys = world.get_resource::<nvf_play::phys::PhysState>();
        let d2 = |c: [f32; 3]| (c[0] - eye[0]).powi(2) + (c[1] - eye[1]).powi(2) + (c[2] - eye[2]).powi(2);
        targets
            .into_iter()
            .filter_map(|(id, pos)| {
                let pt = phys
                    .and_then(|p| p.world.actor_aim_point(id.0))
                    .or_else(|| pos.map(|p| [p[0], p[1], p[2] + 18.0]))?;
                Some((d2(pt), pt))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, pt)| pt)
    };
    if let Some(target_pt) = best {
        if let Some(mut player) = world.get_resource_mut::<nvf_play::player::Player>() {
            let (h, p) = nvf_play::dialogue_look::aim(eye, target_pt);
            player.heading = h;
            player.pitch = p;
        }
    }
}

/// Closes every open menu/overlay so `PlayState::Playing` is restored before
/// `save t141` or live `cast_*` spell probes execute (prevents `save: not now: a menu is open`).
pub(super) fn close_all_menus(world: &mut World) {
    if let Some(mut console) = world.get_resource_mut::<nvf_play::console::Console>() {
        console.open = false;
        console.open_asked = false;
    }
    if let Some(mut active) = world.get_resource_mut::<nvf_play::menu::ActiveMenu>() {
        active.0 = None;
    }
    world.write_message(nvf_play::menu::MenuInput(
        nvf_play::menu::model::Command::Close,
    ));
    if let Some(mut overlay) =
        world.get_resource_mut::<crate::oblivion_menu::live_submenus::OblivionSubmenuOverlay>()
    {
        overlay.parent = None;
        overlay.close();
    }
    if let Some(mut opts) =
        world.get_resource_mut::<crate::oblivion_options::OblivionOptionsState>()
    {
        opts.close();
    }
    if let Some(mut page) = world.get_resource_mut::<nvf_play::pause::Page>() {
        *page = nvf_play::pause::Page::Main;
    }
    if let Some(mut req) = world.get_resource_mut::<nvf_play::pause::PageRequest>() {
        req.0 = None;
    }
    if let Some(mut paused) = world.get_resource_mut::<nvf_play::pause::Paused>() {
        paused.0 = false;
    }
    if let Some(mut wait) = world.get_resource_mut::<nvf_play::wait::WaitMenu>() {
        wait.0 = None;
    }
    if let Some(mut levelup) = world.get_resource_mut::<nvf_play::levelup::LevelUpMenu>() {
        levelup.open = None;
    }
    if let Some(mut lockpick) = world.get_resource_mut::<nvf_play::lockpick::LockpickScreen>() {
        lockpick.0 = None;
    }
    if let Some(mut chargen) = world.get_resource_mut::<nvf_play::chargen::ChargenMenus>() {
        chargen.open = None;
        chargen.answered = false;
    }
    if let Some(mut main) = world.get_resource_mut::<nvf_play::main_menu::MainMenu>() {
        main.open = false;
    }
    if let Some(mut script) = world.get_resource_mut::<nvf_play::script::ScriptState>() {
        if let Some(rt) = script.rt.as_mut() {
            rt.game.dialogue = None;
            rt.game.menu = None;
        }
    }
    if let Some(mut next) = world.get_resource_mut::<NextState<nvf_play::PlayState>>() {
        next.set(nvf_play::PlayState::Playing);
    }
}

#[derive(Default)]
struct SaveWindow {
    first: Option<std::time::Instant>,
    consecutive: u16,
}

impl SaveWindow {
    fn sample(&mut self, clear: bool, now: std::time::Instant) -> bool {
        if !clear {
            *self = Self::default();
            return false;
        }
        self.consecutive = self.consecutive.saturating_add(1);
        let first = *self.first.get_or_insert(now);
        self.consecutive >= 3 && now.duration_since(first) >= std::time::Duration::from_millis(150)
    }
}

fn save_blocker(world: &World) -> Option<String> {
    use nvf_play::PlayState;
    let blocked = if world
        .get_resource::<nvf_play::console::Console>()
        .is_some_and(|c| c.open || c.open_asked)
    {
        "console"
    } else if world
        .get_resource::<nvf_play::console::ConsoleAid>()
        .is_some_and(|c| c.capture_pending())
    {
        "queued console command"
    } else if world
        .get_resource::<nvf_play::menu::ActiveMenu>()
        .is_some_and(|m| m.0.is_some())
    {
        "active menu"
    } else if world
        .get_resource::<nvf_play::pause::Paused>()
        .is_some_and(|p| p.0)
    {
        "pause"
    } else if world
        .get_resource::<crate::oblivion_options::OblivionOptionsState>()
        .is_some_and(|m| m.open)
    {
        "options"
    } else if world
        .get_resource::<crate::oblivion_menu::live_submenus::OblivionSubmenuOverlay>()
        .is_some_and(|m| m.active.is_some() || m.parent.is_some())
    {
        "submenu overlay"
    } else if world
        .get_resource::<State<PlayState>>()
        .is_some_and(|s| *s.get() != PlayState::Playing)
        || matches!(world.get_resource::<NextState<PlayState>>(), Some(NextState::Pending(s)) if *s != PlayState::Playing)
    {
        "gameplay transition"
    } else {
        return nvf_play::save::not_now(world);
    };
    Some(blocked.into())
}

#[test]
fn save_waits_for_uninterrupted_play_after_console_close() {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut window = SaveWindow::default();
    let mut world = World::new();
    world.insert_resource(nvf_play::pause::Paused(true));
    assert!(save_blocker(&world).is_some());
    world.insert_resource(nvf_play::pause::Paused(false));
    world.insert_resource(State::new(nvf_play::PlayState::Playing));
    world.insert_resource(NextState::Pending(nvf_play::PlayState::Menu));
    assert_eq!(save_blocker(&world).as_deref(), Some("gameplay transition"));
    world.insert_resource(NextState::<nvf_play::PlayState>::Unchanged);
    assert!(save_blocker(&world).is_none());
    for (ms, clear, expected) in [
        (0, true, false),
        (80, true, false),
        (160, false, false),
        (180, true, false),
        (340, true, false),
        (350, true, true),
    ] {
        assert_eq!(
            window.sample(clear, start + Duration::from_millis(ms)),
            expected
        );
    }
}

fn should_resnapshot_before_on_drive_tick_one(step_id: &str) -> bool {
    matches!(
        step_id,
        "walk" | "run" | "jump" | "stairs" | "swim" | "breath" | "wall" | "wait" | "sleep"
            | "travel"
    )
}

/// Pure transition rule for `wait`: enter `StepStage::Observe` on the exact frame
/// `WaitMenu` closes after having been open so late autosave/day ticks cannot turn
/// a 1-hour wait into 25 hours.
fn should_transition_wait_to_observe(was_open: bool, is_open: bool) -> bool {
    was_open && !is_open
}

/// Returns the sorted list of save-state group names whose digests did not change
/// between `initial` and `state` (for `save` step diagnostics).
fn unchanged_state_groups(
    initial: &BTreeMap<&'static str, String>,
    state: &Map<String, Value>,
) -> Vec<&'static str> {
    initial
        .iter()
        .filter(|(k, v)| state.get(**k).and_then(Value::as_str) == Some(v.as_str()))
        .map(|(k, _)| *k)
        .collect()
}

/// Generically discovers a winning `BOOK` record from `LoadOrder` by scroll flag,
/// minimum `DESC` text length, optional plugin mod index, and optional `SCRI` presence.
/// Zero hardcoded FormIDs or English names.
pub(super) fn discover_generic_book(
    lo: &fnv_esm::LoadOrder,
    want_scroll: bool,
    min_text_len: usize,
    required_mod_index: Option<u8>,
    require_script: bool,
) -> Option<FormId> {
    let mut ids: Vec<u32> = lo.index.keys().copied().collect();
    ids.sort_unstable();
    for fid in ids {
        if let Some(mod_idx) = required_mod_index {
            if (fid >> 24) as u8 != mod_idx {
                continue;
            }
        }
        let Some(def) = lo.index.get(&fid).and_then(|v| v.last()) else {
            continue;
        };
        let rec = lo.records[def.plugin as usize][def.ordinal as usize];
        if &rec.header.sig != b"BOOK"
            || rec.header.flags & fnv_world::placed::ref_flags::DELETED != 0
        {
            continue;
        }
        let mut is_scroll = false;
        let mut desc_len = 0usize;
        let mut has_name = false;
        let mut has_script = false;
        let _ = rec.visit_subrecords(|sig, data| match sig {
            b"DATA" if !data.is_empty() => {
                is_scroll = (data[0] & 0x01) != 0;
            }
            b"DESC" => {
                let text = String::from_utf8_lossy(data);
                desc_len = text.trim_end_matches('\0').trim().len();
            }
            b"FULL" => {
                has_name = data.iter().any(|&b| b != 0 && !b.is_ascii_whitespace());
            }
            b"SCRI" if data.len() >= 4 => {
                has_script = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) != 0;
            }
            _ => {}
        });
        if is_scroll == want_scroll
            && desc_len >= min_text_len
            && (has_name || required_mod_index.is_some())
            && (!require_script || has_script)
        {
            return Some(FormId(fid));
        }
    }
    None
}

/// Generically discovers the lowest-FormID non-quest item matching `sig` and `predicate`
/// from `FormStore` (zero hardcoded FormIDs or English names).
pub(super) fn discover_generic_item(
    forms: &fnv_sim::forms::FormStore,
    sig: [u8; 4],
    predicate: impl Fn(FormId) -> bool,
) -> Option<FormId> {
    let mut ids: Vec<FormId> = forms.bases.keys().copied().collect();
    ids.sort_unstable();
    ids.into_iter().find(|&k| {
        forms.sig(k) == Some(sig)
            && !forms.is_quest_item(k)
            && forms
                .get(k)
                .is_some_and(|b| b.name.as_deref().is_some_and(|n| !n.trim().is_empty()))
            && predicate(k)
    })
}

/// Generically discovers a non-quest `CREA` base record from `FormStore` for isolated
/// combat target staging when no living hostile exists in the loaded cell.
fn discover_generic_creature(forms: &fnv_sim::forms::FormStore) -> Option<FormId> {
    let mut ids: Vec<FormId> = forms.bases.keys().copied().collect();
    ids.sort_unstable();
    ids.into_iter().find(|&k| {
        forms.sig(k) == Some(*b"CREA")
            && !forms.is_quest_item(k)
            && forms
                .get(k)
                .is_some_and(|b| b.name.as_deref().is_some_and(|n| !n.trim().is_empty()))
    })
}

/// Snapshot of temporary player skill/resource overrides applied during `StepStage::Prepare`
/// (e.g. Armorer for `repair*`, magic school skill + magicka/health for `cast_*`), restored
/// immediately upon every step completion, timeout, or probe abort so later steps and
/// post-probe state never inherit elevated skills or resources.
#[derive(Default, Clone, Debug, PartialEq)]
pub(super) struct FixtureRestoreSnapshot {
    saved_skills: Vec<(fnv_game::oblivion_rpg::OblivionSkill, u8)>,
    saved_magicka_bonus: Option<f32>,
    saved_magicka: Option<f32>,
    saved_health: Option<f32>,
}

impl FixtureRestoreSnapshot {
    fn record_skill(&mut self, skill: fnv_game::oblivion_rpg::OblivionSkill, prev: u8) {
        if !self.saved_skills.iter().any(|(s, _)| *s == skill) {
            self.saved_skills.push((skill, prev));
        }
    }

    fn record_magicka_bonus(&mut self, prev: f32) {
        self.saved_magicka_bonus.get_or_insert(prev);
    }

    fn record_magicka(&mut self, prev: f32) {
        self.saved_magicka.get_or_insert(prev);
    }

    fn record_health(&mut self, prev: f32) {
        self.saved_health.get_or_insert(prev);
    }

    fn is_empty(&self) -> bool {
        self.saved_skills.is_empty()
            && self.saved_magicka_bonus.is_none()
            && self.saved_magicka.is_none()
            && self.saved_health.is_none()
    }
}

/// Restores all temporary `Prepare` skill/resource overrides captured in `snap`, clearing
/// `snap` ONLY AFTER live `ScriptState`/`SimState` access and `player.oblivion` writes
/// actually succeed. Returns `Ok(false)` when nothing needed restoration, `Ok(true)` when
/// restored and cleared, or `Err(reason)` while keeping `snap` intact for retry.
fn restore_fixture_overrides(
    world: &mut World,
    snap: &mut FixtureRestoreSnapshot,
) -> Result<bool, &'static str> {
    if snap.is_empty() {
        return Ok(false);
    }
    let applied = interactions::live(world, |g| {
        let Some(o) = g.player.oblivion.as_mut() else {
            return false;
        };
        for &(skill, prev) in &snap.saved_skills {
            o.skills[skill.index()] = prev;
        }
        if let Some(prev) = snap.saved_magicka_bonus {
            o.magicka_bonus = prev;
        }
        if let Some(prev) = snap.saved_magicka {
            o.magicka = prev;
        }
        if let Some(prev) = snap.saved_health {
            o.health = prev;
            let cur_av = fnv_game::functions::actor_value(
                g,
                FormId::PLAYER_REF,
                fnv_game::actor_values::HEALTH,
            )
            .unwrap_or(f64::from(prev));
            if cur_av < f64::from(prev) {
                fnv_game::functions::actor::restore(
                    g,
                    FormId::PLAYER_REF,
                    fnv_game::actor_values::HEALTH,
                    f64::from(prev) - cur_av,
                );
            }
        }
        true
    });
    match applied {
        Some(true) => {
            *snap = FixtureRestoreSnapshot::default();
            Ok(true)
        }
        Some(false) => Err("player.oblivion unavailable during fixture restore"),
        None => Err("live ScriptState/SimState unavailable during fixture restore"),
    }
}

#[derive(Default, Debug)]
pub(super) struct ProvisionOutcome {
    pub(super) provisioned: bool,
    pub(super) errors: Vec<String>,
    pub(super) prepared_book: Option<(FormId, Option<FormId>, i32)>,
}

/// Adds `delta` copies of `item` to `player` and verifies both `add_item` success and
/// the resulting inventory count (`after >= before + delta`). Records an explicit
/// diagnostic in `errors` and returns `false` on any failure.
fn add_and_verify_item(
    g: &mut fnv_game::Game<'_>,
    player: FormId,
    item: FormId,
    delta: i32,
    label: &str,
    errors: &mut Vec<String>,
) -> bool {
    if delta <= 0 {
        return false;
    }
    let before = g.world.item_count(player, item).unwrap_or(0);
    if let Err(err) = g.world.add_item(player, item, delta) {
        errors.push(format!("{label}: add_item {:08X} failed: {err:?}", item.0));
        return false;
    }
    let after = g.world.item_count(player, item).unwrap_or(0);
    if after < before + delta {
        errors.push(format!(
            "{label}: add_item {:08X} count unverified (before={before}, delta={delta}, after={after})",
            item.0
        ));
        return false;
    }
    true
}

/// Sets item condition for `item` in `player`'s inventory and verifies the resulting
/// condition matches `target` within `0.02`. Records a diagnostic and returns `false` on failure.
fn set_condition_and_verify(
    g: &mut fnv_game::Game<'_>,
    player: FormId,
    item: FormId,
    target: f32,
    label: &str,
    errors: &mut Vec<String>,
) -> bool {
    let Ok(inv) = g.world.inventory_mut(player) else {
        errors.push(format!("{label}: player inventory unavailable for condition override"));
        return false;
    };
    let Some(existing_extra) = inv
        .groups()
        .find(|&(k, _, c)| k == item && c > 0)
        .map(|(_, ex, _)| ex)
    else {
        errors.push(format!(
            "{label}: set_condition_one {:08X} skipped (item absent from inventory)",
            item.0
        ));
        return false;
    };
    if !inv.set_condition_one(item, existing_extra, target) {
        errors.push(format!("{label}: set_condition_one {:08X} returned false", item.0));
        return false;
    }
    let verified = g
        .world
        .peek(player)
        .and_then(|p| p.inventory.as_ref())
        .and_then(|inv| inv.groups().find(|&(k, _, c)| k == item && c > 0))
        .is_some_and(|(_, ex, _)| (ex.condition.unwrap_or(1.0) - target).abs() <= 0.02);
    if !verified {
        errors.push(format!(
            "{label}: condition override {:08X} did not take effect (target={target})",
            item.0
        ));
        return false;
    }
    true
}

/// Isolated Pillar 2 test-driver `Prepare` prerequisite loadout provisioning.
/// Runs ONLY inside `StepStage::Prepare` when `NVF_PLAY_TEST_FUNCTIONS` is active
/// (never in production gameplay), resolves prerequisite items/gold/spells/skills
/// generically by record signature, flags, and type from loaded `FormStore`/`GameData`
/// (only engine constants `GOLD_001`, `MISC_REPAIR_HAMMER`, `MISC_LOCKPICK`), and NEVER
/// sets `probe_repaired: true` or bypasses any measured consumer.
/// Every mutation result is verified before marking `provisioned = true`.
pub(super) fn provision_step_prerequisites(
    world: &mut World,
    step_id: &str,
    restore_snap: &mut FixtureRestoreSnapshot,
) -> ProvisionOutcome {
    use crate::oblivion_combat::decode_tes4_weapon;
    use crate::oblivion_magic::OblivionMagicRuntime;
    use crate::oblivion_menu::repair_recharge::{
        collect_rechargeable_items, is_item_enchanted,
    };
    use crate::oblivion_menu::OblivionMenuCache;
    use fnv_combat::oblivion::OblivionWeaponKind;
    use fnv_game::oblivion_chargen::{MISC_LOCKPICK, MISC_REPAIR_HAMMER};
    use fnv_game::oblivion_dlc::{dlc_mod_index, PLUGIN_SPELL_TOMES};
    use fnv_game::oblivion_magic::{
        ApparatusType, MagicSchool, SoulLevel, SpellType, MGEF_FLAG_ENCHANTING,
        MGEF_FLAG_SPELLMAKING,
    };
    use fnv_game::oblivion_rpg::{MasteryTier, OblivionSkill};
    use fnv_game::oblivion_scripts::GOLD_001;
    use fnv_sim::forms::ItemKind;

    let needs_cache = matches!(
        step_id,
        "alchemy"
            | "ingredient_scroll"
            | "effect_scroll"
            | "spellmake"
            | "enchant"
            | "recharge"
            | "repair"
            | "repair_enchanted"
            | "repair_expert"
    );
    if needs_cache && world.contains_resource::<OblivionMenuCache>() {
        world.resource_scope(|world, mut cache: Mut<OblivionMenuCache>| {
            cache.ensure_loaded(world.get_resource::<nvf_play::PlayWorld>());
        });
    }

    let lo = world.get_resource::<nvf_play::PlayWorld>().map(|pw| pw.0.lo);
    let mut out = ProvisionOutcome::default();
    let player = FormId::PLAYER_REF;

    match step_id {
        "weapon" => {
            let candidate = world.get_resource::<nvf_play::sim::SimState>().and_then(|sim| {
                let has_unequipped = sim
                    .world
                    .peek(player)
                    .and_then(|p| p.inventory.as_ref())
                    .is_some_and(|inv| {
                        inv.groups().any(|(k, ex, c)| {
                            c > 0
                                && !ex.equipped
                                && sim.forms.sig(k) == Some(*b"WEAP")
                                && !sim.forms.is_quest_item(k)
                        })
                    });
                if has_unequipped {
                    return None;
                }
                discover_generic_item(sim.forms, *b"WEAP", |k| {
                    !is_item_enchanted(k, None, lo)
                })
                .or_else(|| discover_generic_item(sim.forms, *b"WEAP", |_| true))
            });
            if let Some(weap) = candidate {
                interactions::live(world, |g| {
                    if add_and_verify_item(g, player, weap, 1, "weapon", &mut out.errors) {
                        out.provisioned = true;
                    }
                });
            }
        }
        "armor" => {
            let candidate = world.get_resource::<nvf_play::sim::SimState>().and_then(|sim| {
                let has_unequipped = sim
                    .world
                    .peek(player)
                    .and_then(|p| p.inventory.as_ref())
                    .is_some_and(|inv| {
                        inv.groups().any(|(k, ex, c)| {
                            c > 0
                                && !ex.equipped
                                && sim.forms.sig(k) == Some(*b"ARMO")
                                && !sim.forms.is_quest_item(k)
                        })
                    });
                if has_unequipped {
                    return None;
                }
                discover_generic_item(sim.forms, *b"ARMO", |k| {
                    !is_item_enchanted(k, None, lo)
                })
                .or_else(|| discover_generic_item(sim.forms, *b"ARMO", |_| true))
            });
            if let Some(armo) = candidate {
                interactions::live(world, |g| {
                    if add_and_verify_item(g, player, armo, 1, "armor", &mut out.errors) {
                        out.provisioned = true;
                    }
                });
            }
        }
        "drop" => {
            let candidate = world.get_resource::<nvf_play::sim::SimState>().and_then(|sim| {
                let has_unequipped_misc = sim
                    .world
                    .peek(player)
                    .and_then(|p| p.inventory.as_ref())
                    .is_some_and(|inv| {
                        inv.groups().any(|(k, ex, c)| {
                            c > 0
                                && !ex.equipped
                                && k != GOLD_001
                                && sim.forms.sig(k) == Some(*b"MISC")
                                && !sim.forms.is_quest_item(k)
                        })
                    });
                if has_unequipped_misc {
                    return None;
                }
                discover_generic_item(sim.forms, *b"MISC", |k| k != GOLD_001)
            });
            if let Some(misc) = candidate {
                interactions::live(world, |g| {
                    if add_and_verify_item(g, player, misc, 1, "drop", &mut out.errors) {
                        out.provisioned = true;
                    }
                });
            }
        }
        "book" | "scroll" => {
            let want_scroll = step_id == "scroll";
            let Some(book_id) = lo.and_then(|lo| {
                if want_scroll {
                    discover_generic_book(lo, true, 1, None, false)
                } else {
                    discover_generic_book(lo, false, 900, None, false)
                        .or_else(|| discover_generic_book(lo, false, 401, None, false))
                }
            }) else {
                out.errors.push(format!(
                    "{step_id}: no qualifying BOOK record found in load order"
                ));
                return out;
            };
            if want_scroll {
                let mut before_count = None;
                interactions::live(world, |g| {
                    let before = g.world.item_count(player, book_id).unwrap_or(0);
                    before_count = Some(before);
                    if before == 0 {
                        if add_and_verify_item(g, player, book_id, 1, "scroll", &mut out.errors) {
                            out.provisioned = true;
                            out.prepared_book = Some((book_id, None, before));
                        }
                    } else {
                        out.prepared_book = Some((book_id, None, before));
                    }
                });
            } else {
                let player_pos = world
                    .get_resource::<nvf_play::player::Player>()
                    .map(|p| (p.feet, p.heading));
                let placed = interactions::live(world, |g| {
                    let before = g.world.item_count(player, book_id).unwrap_or(0);
                    let cell = g.world.peek(player)?.cell;
                    let pos = if let Some((feet, heading)) = player_pos {
                        let (s, c) = heading.sin_cos();
                        [feet[0] + s * 48.0, feet[1] + c * 48.0, feet[2] + 8.0]
                    } else {
                        g.world.peek(player)?.pos
                    };
                    match g.world.place(book_id, cell, pos, [0.; 3], 1) {
                        Ok(world_ref) => Some((world_ref, before)),
                        Err(err) => {
                            out.errors.push(format!(
                                "book: place {:08X} failed: {err:?}",
                                book_id.0
                            ));
                            None
                        }
                    }
                })
                .flatten();
                if let Some((world_ref, before)) = placed {
                    world.write_message(nvf_play::RefChanged::new(world_ref.0));
                    out.prepared_book = Some((book_id, Some(world_ref), before));
                    out.provisioned = true;
                }
            }
        }
        "sword" | "melee" => {
            let (has_blade, has_shield, need_blade, need_shield) = world
                .get_resource::<nvf_play::sim::SimState>()
                .map(|sim| {
                    let inv = sim.world.peek(player).and_then(|p| p.inventory.as_ref());
                    let is_1h_blade = |k: FormId| {
                        lo.is_some_and(|lo| {
                            matches!(
                                decode_tes4_weapon(lo, k),
                                Some((OblivionWeaponKind::Blade1H, ..))
                            )
                        })
                    };
                    let is_shield = |k: FormId| {
                        sim.forms.item(k).is_some_and(|item| {
                            item.kind == ItemKind::Armor
                                && item.slots.is_some_and(|bits| bits & (1 << 13) != 0)
                        })
                    };
                    let has_blade = inv.is_some_and(|i| {
                        i.groups().any(|(k, _, c)| c > 0 && is_1h_blade(k))
                    });
                    let has_shield = inv.is_some_and(|i| {
                        i.groups().any(|(k, _, c)| c > 0 && is_shield(k))
                    });
                    // Strictly require a qualifying 1H blade — never fall back to unrelated WEAP (e.g. bow).
                    let blade = if has_blade {
                        None
                    } else {
                        discover_generic_item(sim.forms, *b"WEAP", is_1h_blade)
                    };
                    let shield = if has_shield {
                        None
                    } else {
                        discover_generic_item(sim.forms, *b"ARMO", is_shield)
                    };
                    (has_blade, has_shield, blade, shield)
                })
                .unwrap_or((false, false, None, None));
            if !has_blade && need_blade.is_none() {
                out.errors.push(format!(
                    "{step_id}: unavailable_prerequisite: no qualifying 1H blade WEAP in load order"
                ));
            }
            if !has_shield && need_shield.is_none() {
                out.errors.push(format!(
                    "{step_id}: unavailable_prerequisite: no qualifying shield ARMO in load order"
                ));
            }
            if need_blade.is_some() || need_shield.is_some() {
                interactions::live(world, |g| {
                    if let Some(blade) = need_blade {
                        if add_and_verify_item(g, player, blade, 1, step_id, &mut out.errors) {
                            out.provisioned = true;
                        }
                    }
                    if let Some(shield) = need_shield {
                        if add_and_verify_item(g, player, shield, 1, step_id, &mut out.errors) {
                            out.provisioned = true;
                        }
                    }
                });
            }
            if step_id == "melee" {
                let player_pos = world
                    .get_resource::<nvf_play::player::Player>()
                    .map(|p| (p.feet, p.heading));
                let staged = interactions::live(world, |g| {
                    let has_living_hostile = g
                        .player_combat_holders()
                        .any(|(id, _)| !g.is_dead(id));
                    if has_living_hostile {
                        return None;
                    }
                    let (feet, heading) = player_pos?;
                    let (s, c) = heading.sin_cos();
                    let pos = [feet[0] + s * 70., feet[1] + c * 70., feet[2]];
                    let cell = g.world.peek(player)?.cell?;
                    let crea = discover_generic_creature(g.world.forms)?;
                    match g.world.place(crea, Some(cell), pos, [0.; 3], 1) {
                        Ok(actor) => {
                            g.start_combat(actor, player);
                            Some(actor)
                        }
                        Err(err) => {
                            out.errors.push(format!("melee: place creature failed: {err:?}"));
                            None
                        }
                    }
                })
                .flatten();
                if let Some(actor) = staged {
                    world.write_message(nvf_play::RefChanged::new(actor.0));
                    out.provisioned = true;
                }
            }
        }
        "draw" | "release" => {
            let (has_bow, ammo_count, need_bow, need_ammo) = world
                .get_resource::<nvf_play::sim::SimState>()
                .map(|sim| {
                    let inv = sim.world.peek(player).and_then(|p| p.inventory.as_ref());
                    let is_bow = |k: FormId| {
                        lo.is_some_and(|lo| {
                            matches!(
                                decode_tes4_weapon(lo, k),
                                Some((OblivionWeaponKind::Bow, ..))
                            )
                        })
                    };
                    let has_bow = inv.is_some_and(|i| {
                        i.groups().any(|(k, _, c)| c > 0 && is_bow(k))
                    });
                    let ammo_count: i32 = inv.map_or(0, |i| {
                        i.groups()
                            .filter(|(k, _, c)| *c > 0 && sim.forms.sig(*k) == Some(*b"AMMO"))
                            .map(|(_, _, c)| c)
                            .sum()
                    });
                    let bow = if has_bow {
                        None
                    } else {
                        discover_generic_item(sim.forms, *b"WEAP", is_bow)
                    };
                    let ammo = if ammo_count >= 20 {
                        None
                    } else {
                        discover_generic_item(sim.forms, *b"AMMO", |_| true)
                            .map(|k| (k, 20 - ammo_count))
                    };
                    (has_bow, ammo_count, bow, ammo)
                })
                .unwrap_or((false, 0, None, None));
            if !has_bow && need_bow.is_none() {
                out.errors.push(format!(
                    "{step_id}: unavailable_prerequisite: no qualifying bow WEAP in load order"
                ));
            }
            if ammo_count < 20 && need_ammo.is_none() {
                out.errors.push(format!(
                    "{step_id}: unavailable_prerequisite: no qualifying AMMO in load order"
                ));
            }
            if need_bow.is_some() || need_ammo.is_some() {
                interactions::live(world, |g| {
                    if let Some(bow) = need_bow {
                        if add_and_verify_item(g, player, bow, 1, step_id, &mut out.errors) {
                            out.provisioned = true;
                        }
                    }
                    if let Some((ammo, count)) = need_ammo {
                        if add_and_verify_item(g, player, ammo, count, step_id, &mut out.errors) {
                            out.provisioned = true;
                        }
                    }
                });
            }
            if step_id == "release" {
                let player_pos = world
                    .get_resource::<nvf_play::player::Player>()
                    .map(|p| (p.feet, p.heading));
                let staged = interactions::live(world, |g| {
                    let (feet, heading) = player_pos?;
                    let (s, c) = heading.sin_cos();
                    let pos = [feet[0] + s * 140., feet[1] + c * 140., feet[2]];
                    let cell = g.world.peek(player)?.cell?;
                    let crea = discover_generic_creature(g.world.forms)?;
                    match g.world.place(crea, Some(cell), pos, [0.; 3], 1) {
                        Ok(actor) => Some((actor, pos)),
                        Err(err) => {
                            out.errors.push(format!("release: place creature failed: {err:?}"));
                            None
                        }
                    }
                })
                .flatten();
                if let Some((actor, pos)) = staged {
                    world.write_message(nvf_play::RefChanged::new(actor.0));
                    if let Some(mut p) = world.get_resource_mut::<nvf_play::player::Player>() {
                        let (h, pitch) =
                            nvf_play::dialogue_look::aim(p.eye(), [pos[0], pos[1], pos[2] + 18.]);
                        p.heading = h;
                        p.pitch = pitch;
                    }
                    out.provisioned = true;
                }
            }
        }
        id if id.starts_with("cast_") => {
            if let (Some(school), Some(data)) = (
                id.strip_prefix("cast_"),
                world
                    .get_resource::<OblivionMagicRuntime>()
                    .and_then(|m| m.data.clone()),
            ) {
                let lowest_spell = data
                    .spells
                    .values()
                    .filter(|s| {
                        s.cost > 0
                            && s.spell_type == SpellType::Spell
                            && s.effects
                                .first()
                                .and_then(|e| data.effect_by_sig(e.effect_sig))
                                .is_some_and(|m| format!("{:?}", m.school) == school)
                    })
                    .min_by_key(|s| {
                        let first_eff = s.effects.first();
                        let prefer_on_self = school == "Alteration"
                            && first_eff.is_some_and(|e| {
                                e.delivery == fnv_game::oblivion_magic::CastDelivery::OnSelf
                            });
                        let prefer_rehe = school == "Restoration"
                            && first_eff.is_some_and(|e| {
                                e.delivery == fnv_game::oblivion_magic::CastDelivery::OnSelf
                                    && e.effect_sig == *b"REHE"
                            });
                        (!prefer_rehe, !prefer_on_self, s.cost, s.form_id.0)
                    })
                    .cloned();
                if let Some(spell) = lowest_spell {
                    let dom_school = spell
                        .effects
                        .first()
                        .and_then(|e| data.effect_by_sig(e.effect_sig))
                        .map(|m| m.school)
                        .unwrap_or(MagicSchool::Destruction);
                    let req_skill = match spell.mastery {
                        MasteryTier::Novice => 5,
                        MasteryTier::Apprentice => 25,
                        MasteryTier::Journeyman => 50,
                        MasteryTier::Expert => 75,
                        MasteryTier::Master => 100,
                    };
                    let needed_mp = (spell.cost as f32).max(40.0) + 10.0;
                    let player_pos = world
                        .get_resource::<nvf_play::player::Player>()
                        .map(|p| (p.feet, p.heading));
                    let mut did_change = false;
                    let staged = interactions::live(world, |g| {
                        if let Some(o) = g.player.oblivion.as_mut() {
                            if !o.known_spells.contains(&spell.form_id) {
                                o.known_spells.push(spell.form_id);
                                did_change = true;
                            }
                            let sk = dom_school.as_skill();
                            let prev_sk = o.skill(sk);
                            if prev_sk < req_skill {
                                restore_snap.record_skill(sk, prev_sk);
                                o.skills[sk.index()] = req_skill;
                                did_change = true;
                            }
                            let max_mp = o.max_magicka();
                            if max_mp < needed_mp {
                                restore_snap.record_magicka_bonus(o.magicka_bonus);
                                o.magicka_bonus += needed_mp - max_mp;
                                did_change = true;
                            }
                            if o.magicka < needed_mp {
                                restore_snap.record_magicka(o.magicka);
                                o.magicka = o.max_magicka();
                                did_change = true;
                            }
                            if school == "Restoration" {
                                let target_hp = (o.max_health * 0.5).max(1.0);
                                if o.health > target_hp {
                                    restore_snap.record_health(o.health);
                                    o.health = target_hp;
                                    did_change = true;
                                }
                            }
                        }
                        if school == "Restoration" {
                            let (cur_hp, full_hp) = g.health_now_and_full(player);
                            let target_hp = (full_hp * 0.5).max(1.0);
                            if cur_hp > target_hp {
                                restore_snap.record_health(cur_hp as f32);
                                fnv_game::functions::actor::add_damage(
                                    g,
                                    player,
                                    fnv_game::actor_values::HEALTH,
                                    cur_hp - target_hp,
                                );
                                did_change = true;
                            }
                        }
                        if school == "Destruction" {
                            let (feet, heading) = player_pos?;
                            let (s, c) = heading.sin_cos();
                            let pos = [feet[0] + s * 110., feet[1] + c * 110., feet[2]];
                            let cell = g.world.peek(player)?.cell?;
                            let crea = discover_generic_creature(g.world.forms)?;
                            return match g.world.place(crea, Some(cell), pos, [0.; 3], 1) {
                                Ok(actor) => Some((actor, pos)),
                                Err(err) => {
                                    out.errors.push(format!(
                                        "cast_Destruction: place creature failed: {err:?}"
                                    ));
                                    None
                                }
                            };
                        }
                        None
                    })
                    .flatten();
                    if let Some((actor, pos)) = staged {
                        world.write_message(nvf_play::RefChanged::new(actor.0));
                        if let Some(mut p) = world.get_resource_mut::<nvf_play::player::Player>() {
                            let (h, pitch) = nvf_play::dialogue_look::aim(
                                p.eye(),
                                [pos[0], pos[1], pos[2] + 32.],
                            );
                            p.heading = h;
                            p.pitch = pitch;
                        }
                        did_change = true;
                    }
                    out.provisioned |= did_change;
                } else {
                    out.errors.push(format!(
                        "{id}: unavailable_prerequisite: no playable spell in school {school}"
                    ));
                }
            }
        }
        "bribe" | "buy" | "train" | "sell" => {
            if step_id == "sell" {
                let candidate = world.get_resource::<nvf_play::sim::SimState>().and_then(|sim| {
                    let has_sellable = sim
                        .world
                        .peek(player)
                        .and_then(|p| p.inventory.as_ref())
                        .is_some_and(|inv| {
                            inv.groups().any(|(k, ex, c)| {
                                c > 0
                                    && k != GOLD_001
                                    && !ex.equipped
                                    && !sim.forms.is_quest_item(k)
                                    && sim.forms.item(k).and_then(|i| i.value).unwrap_or(0) > 0
                            })
                        });
                    if has_sellable {
                        return None;
                    }
                    discover_generic_item(sim.forms, *b"MISC", |k| {
                        k != GOLD_001 && sim.forms.item(k).and_then(|i| i.value).unwrap_or(0) > 0
                    })
                    .or_else(|| {
                        discover_generic_item(sim.forms, *b"WEAP", |k| {
                            sim.forms.item(k).and_then(|i| i.value).unwrap_or(0) > 0
                        })
                    })
                });
                if let Some(item) = candidate {
                    interactions::live(world, |g| {
                        if add_and_verify_item(g, player, item, 1, "sell", &mut out.errors) {
                            out.provisioned = true;
                        }
                    });
                }
            } else {
                let gold_now = world
                    .get_resource::<nvf_play::sim::SimState>()
                    .and_then(|s| s.world.peek(player))
                    .and_then(|p| p.inventory.as_ref())
                    .map_or(0, |inv| inv.count(GOLD_001));
                if gold_now < 5000 {
                    interactions::live(world, |g| {
                        if add_and_verify_item(
                            g,
                            player,
                            GOLD_001,
                            5000 - gold_now,
                            step_id,
                            &mut out.errors,
                        ) {
                            out.provisioned = true;
                        }
                    });
                }
            }
        }
        "alchemy" | "ingredient_scroll" => {
            let plan = world
                .get_resource::<OblivionMenuCache>()
                .map(|cache| {
                    let magic = &cache.magic;
                    let mortar = magic
                        .apparatus
                        .iter()
                        .find(|(_, a)| matches!(a.apparatus_type, ApparatusType::MortarAndPestle))
                        .map(|(&k, _)| k);
                    let mut ingredients: Vec<_> = magic
                        .ingredients
                        .values()
                        .filter(|i| !i.name.is_empty() && !i.effects.is_empty())
                        .collect();
                    ingredients.sort_by(|a, b| a.name.cmp(&b.name).then(a.form_id.cmp(&b.form_id)));
                    let mut chosen = Vec::new();
                    let mut by_sig = BTreeMap::new();
                    for ing in &ingredients {
                        if let Some(first) = by_sig.insert(ing.effects[0].effect_sig, ing.form_id) {
                            chosen.push(first);
                            chosen.push(ing.form_id);
                            break;
                        }
                    }
                    let target_count = if step_id == "ingredient_scroll" { 24 } else { 10 };
                    for ing in &ingredients {
                        if chosen.len() >= target_count {
                            break;
                        }
                        if !chosen.contains(&ing.form_id) {
                            chosen.push(ing.form_id);
                        }
                    }
                    (mortar, chosen)
                });
            if let Some((mortar, ingrs)) = plan {
                interactions::live(world, |g| {
                    if let Some(m) = mortar {
                        if g.world.item_count(player, m).unwrap_or(0) == 0
                            && add_and_verify_item(g, player, m, 1, step_id, &mut out.errors)
                        {
                            out.provisioned = true;
                        }
                    }
                    for ing in ingrs {
                        if g.world.item_count(player, ing).unwrap_or(0) == 0
                            && add_and_verify_item(g, player, ing, 1, step_id, &mut out.errors)
                        {
                            out.provisioned = true;
                        }
                    }
                });
            }
        }
        "effect_scroll" | "spellmake" | "enchant" | "recharge" => {
            let gold_now = world
                .get_resource::<nvf_play::sim::SimState>()
                .and_then(|s| s.world.peek(player))
                .and_then(|p| p.inventory.as_ref())
                .map_or(0, |inv| inv.count(GOLD_001));
            if gold_now < 5000 {
                interactions::live(world, |g| {
                    if add_and_verify_item(
                        g,
                        player,
                        GOLD_001,
                        5000 - gold_now,
                        step_id,
                        &mut out.errors,
                    ) {
                        out.provisioned = true;
                    }
                });
            }
            if step_id != "recharge" {
                let spell_ids: Vec<FormId> = world
                    .get_resource::<OblivionMenuCache>()
                    .map(|cache| {
                        let magic = &cache.magic;
                        let target = if step_id == "effect_scroll" { 20 } else { 8 };
                        let mut seen = std::collections::BTreeSet::new();
                        let mut out_ids = Vec::new();
                        let mut keys: Vec<FormId> = magic.spells.keys().copied().collect();
                        keys.sort_unstable();
                        for k in keys {
                            let Some(sp) = magic.spells.get(&k) else { continue };
                            if sp.effects.iter().any(|e| {
                                magic.effect_by_sig(e.effect_sig).is_some_and(|m| {
                                    m.has_flag(MGEF_FLAG_SPELLMAKING)
                                        && m.has_flag(MGEF_FLAG_ENCHANTING)
                                }) && seen.insert(e.effect_sig)
                            }) {
                                out_ids.push(k);
                                if out_ids.len() >= target {
                                    break;
                                }
                            }
                        }
                        out_ids
                    })
                    .unwrap_or_default();
                if !spell_ids.is_empty() {
                    interactions::live(world, |g| {
                        if let Some(o) = g.player.oblivion.as_mut() {
                            for k in spell_ids {
                                if !o.known_spells.contains(&k) {
                                    o.known_spells.push(k);
                                    out.provisioned = true;
                                }
                            }
                        }
                    });
                }
            }
            if matches!(step_id, "enchant" | "recharge") {
                let gem_id = world.get_resource::<OblivionMenuCache>().and_then(|cache| {
                    cache
                        .magic
                        .soul_gems
                        .iter()
                        .filter(|(_, g)| g.soul != SoulLevel::None && !g.is_reusable)
                        .max_by_key(|(&k, g)| (g.soul as u8, std::cmp::Reverse(k.0)))
                        .map(|(&k, _)| k)
                });
                if let Some(gem) = gem_id {
                    let have = world
                        .get_resource::<nvf_play::sim::SimState>()
                        .and_then(|s| s.world.peek(player))
                        .and_then(|p| p.inventory.as_ref())
                        .map_or(0, |inv| inv.count(gem));
                    if have < 2 {
                        interactions::live(world, |g| {
                            if add_and_verify_item(
                                g,
                                player,
                                gem,
                                2 - have,
                                step_id,
                                &mut out.errors,
                            ) {
                                out.provisioned = true;
                            }
                        });
                    }
                }
                if step_id == "enchant" {
                    let target_gear = world
                        .get_resource::<nvf_play::sim::SimState>()
                        .and_then(|sim| {
                            let has_plain = sim
                                .world
                                .peek(player)
                                .and_then(|p| p.inventory.as_ref())
                                .is_some_and(|inv| {
                                    inv.groups().any(|(k, _, c)| {
                                        c > 0
                                            && matches!(
                                                sim.forms.sig(k).as_ref(),
                                                Some(b"WEAP" | b"ARMO")
                                            )
                                            && !sim.forms.is_quest_item(k)
                                            && !is_item_enchanted(k, None, lo)
                                    })
                                });
                            if has_plain {
                                return None;
                            }
                            discover_generic_item(sim.forms, *b"WEAP", |k| {
                                !is_item_enchanted(k, None, lo)
                            })
                            .or_else(|| {
                                discover_generic_item(sim.forms, *b"ARMO", |k| {
                                    !is_item_enchanted(k, None, lo)
                                })
                            })
                        });
                    if let Some(gear) = target_gear {
                        interactions::live(world, |g| {
                            if add_and_verify_item(g, player, gear, 1, "enchant", &mut out.errors)
                            {
                                out.provisioned = true;
                            }
                        });
                    }
                } else {
                    let ench_weapons: Vec<FormId> = world
                        .get_resource::<nvf_play::sim::SimState>()
                        .map(|sim| {
                            let mut ids: Vec<FormId> = sim.forms.bases.keys().copied().collect();
                            ids.sort_unstable();
                            ids.into_iter()
                                .filter(|&k| {
                                    sim.forms.sig(k) == Some(*b"WEAP")
                                        && !sim.forms.is_quest_item(k)
                                        && is_item_enchanted(k, None, lo)
                                })
                                .take(2)
                                .collect()
                        })
                        .unwrap_or_default();
                    if !ench_weapons.is_empty() {
                        interactions::live(world, |g| {
                            for w in &ench_weapons {
                                if g.world.item_count(player, *w).unwrap_or(0) == 0
                                    && add_and_verify_item(
                                        g,
                                        player,
                                        *w,
                                        1,
                                        "recharge",
                                        &mut out.errors,
                                    )
                                {
                                    out.provisioned = true;
                                }
                            }
                        });
                        let rows = if let (Some(sim), Some(cache)) = (
                            world.get_resource::<nvf_play::sim::SimState>(),
                            world.get_resource::<OblivionMenuCache>(),
                        ) {
                            collect_rechargeable_items(
                                sim,
                                world.get_resource::<OblivionMagicRuntime>(),
                                &cache.magic,
                                lo,
                            )
                        } else {
                            Vec::new()
                        };
                        if let Some(mut rt) = world.get_resource_mut::<OblivionMagicRuntime>() {
                            for row in rows.into_iter().take(2) {
                                rt.item_instance_charges.insert(
                                    (row.key.form_id, row.key.instance_key),
                                    row.max_charge * 0.25,
                                );
                                out.provisioned = true;
                            }
                        }
                    }
                }
            }
        }
        "repair" | "repair_enchanted" | "repair_expert" => {
            let want_enchanted = step_id == "repair_enchanted";
            let target_cond = if step_id == "repair_expert" { 1.0 } else { 0.6 };
            let hammers_now = world
                .get_resource::<nvf_play::sim::SimState>()
                .and_then(|s| s.world.peek(player))
                .and_then(|p| p.inventory.as_ref())
                .map_or(0, |inv| inv.count(MISC_REPAIR_HAMMER));
            let weap = world.get_resource::<nvf_play::sim::SimState>().and_then(|sim| {
                discover_generic_item(sim.forms, *b"WEAP", |k| {
                    is_item_enchanted(k, None, lo) == want_enchanted
                })
            });
            interactions::live(world, |g| {
                if hammers_now < 5
                    && add_and_verify_item(
                        g,
                        player,
                        MISC_REPAIR_HAMMER,
                        5 - hammers_now,
                        step_id,
                        &mut out.errors,
                    )
                {
                    out.provisioned = true;
                }
                if let Some(w) = weap {
                    let owned_ok = if g.world.item_count(player, w).unwrap_or(0) == 0 {
                        add_and_verify_item(g, player, w, 1, step_id, &mut out.errors)
                    } else {
                        true
                    };
                    if owned_ok
                        && set_condition_and_verify(
                            g,
                            player,
                            w,
                            target_cond,
                            step_id,
                            &mut out.errors,
                        )
                    {
                        out.provisioned = true;
                    }
                } else {
                    out.errors.push(format!(
                        "{step_id}: unavailable_prerequisite: no qualifying WEAP (enchanted={want_enchanted})"
                    ));
                }
                if let Some(o) = g.player.oblivion.as_mut() {
                    let idx = OblivionSkill::Armorer.index();
                    let prev = o.skills[idx];
                    let target = match step_id {
                        "repair_expert" => 75,
                        "repair_enchanted" => 25,
                        _ => prev.max(25),
                    };
                    if prev != target {
                        restore_snap.record_skill(OblivionSkill::Armorer, prev);
                        o.skills[idx] = target;
                        out.provisioned = true;
                    }
                }
            });
        }
        "lock" => {
            let picks_now = world
                .get_resource::<nvf_play::sim::SimState>()
                .and_then(|s| s.world.peek(player))
                .and_then(|p| p.inventory.as_ref())
                .map_or(0, |inv| inv.count(MISC_LOCKPICK));
            if picks_now < 10 {
                interactions::live(world, |g| {
                    if add_and_verify_item(
                        g,
                        player,
                        MISC_LOCKPICK,
                        10 - picks_now,
                        "lock",
                        &mut out.errors,
                    ) {
                        out.provisioned = true;
                    }
                });
            }
        }
        "sleep" => {
            interactions::live(world, |g| {
                if let Some(o) = g.player.oblivion.as_mut() {
                    if o.major_skill_ups_since_level < 10 {
                        o.major_skill_ups_since_level = 10;
                        out.provisioned = true;
                    }
                }
            });
        }
        "dlc_DLCSpellTomes" => {
            let mod_idx = world
                .get_resource::<nvf_play::script::ScriptState>()
                .and_then(|s| s.rt.as_ref())
                .and_then(|rt| dlc_mod_index(rt.game.data, PLUGIN_SPELL_TOMES));
            if let (Some(idx), Some(lo)) = (mod_idx, lo) {
                let tome = discover_generic_book(lo, false, 0, Some(idx), true)
                    .or_else(|| discover_generic_book(lo, false, 0, Some(idx), false));
                if let Some(book_id) = tome {
                    interactions::live(world, |g| {
                        if g.world.item_count(player, book_id).unwrap_or(0) == 0
                            && add_and_verify_item(
                                g,
                                player,
                                book_id,
                                1,
                                "dlc_DLCSpellTomes",
                                &mut out.errors,
                            )
                        {
                            out.provisioned = true;
                        }
                    });
                } else {
                    out.errors.push(
                        "dlc_DLCSpellTomes: unavailable_prerequisite: no BOOK in DLCSpellTomes.esp"
                            .into(),
                    );
                }
            }
        }
        _ => {}
    }
    out
}

/// Exclusive World system stepping the bounded functional probe state machine.
fn step_probe_world(world: &mut World) {
    if world
        .get_resource::<nvf_play::loading::Loading>()
        .is_some_and(|l| l.active())
        || (world
            .get_resource::<nvf_play::pause::WorldAidClock>()
            .is_some_and(|c| c.at(0.0).is_none())
            && !world
                .get_resource::<nvf_play::main_menu::MainMenu>()
                .is_some_and(|m| m.open)
            && !race_open(world)
            && !world.get_resource::<ProbeRunner>().is_some_and(|r| {
                r.request
                    .steps
                    .get(r.cursor)
                    .is_some_and(|s| {
                        s.id.starts_with("opt_")
                            || matches!(s.id.as_str(), "save" | "display_confirm" | "bindings")
                    })
            }))
    {
        return;
    }
    let Some(mut runner) = world.remove_resource::<ProbeRunner>() else {
        return;
    };
    runner.frame = runner.frame.saturating_add(1);
    if !runner.announced_ready {
        runner.announced_ready = true;
    }

    // Drain any ad-hoc `proof <id>` steps scheduled from `NVF_PLAY_TEST_SCRIPT`.
    if let Some(mut q) = world
        .get_resource_mut::<OblivionFunctionalProbeQueue>()
        .filter(|_| runner.request.phase == "story")
    {
        for id in q.pending_ids.drain(..) {
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                continue;
            }
            runner.request.steps.push(ProofStep {
                id,
                action: String::new(),
                after: None,
            });
        }
    }

    if runner.cursor >= runner.request.steps.len() {
        if let Err(reason) = restore_fixture_overrides(world, &mut runner.fixture_restore) {
            warn!("functional probe: deferred fixture restore at probe end ({reason})");
        }
        runner.items.restore(world);
        world.insert_resource(runner);
        return;
    }

    let step_id = runner.request.steps[runner.cursor].id.clone();
    match runner.stage {
        StepStage::Prepare => {
            if !runner.fixture_restore.is_empty() {
                match restore_fixture_overrides(world, &mut runner.fixture_restore) {
                    Ok(_) => {
                        runner.restore_retry_frames = 0;
                    }
                    Err(reason) => {
                        runner.restore_retry_frames =
                            runner.restore_retry_frames.saturating_add(1);
                        warn!(
                            "functional probe: blocking start of '{step_id}' until fixture restore succeeds (attempt {}/{MAX_FIXTURE_RESTORE_RETRIES}: {reason})",
                            runner.restore_retry_frames
                        );
                        if runner.restore_retry_frames >= MAX_FIXTURE_RESTORE_RETRIES {
                            error!(
                                "functional probe: aborting run at '{step_id}' — fixture restore failed after {MAX_FIXTURE_RESTORE_RETRIES} frames ({reason})"
                            );
                            runner.restore_failed_fatal = Some(reason);
                            runner.cursor = runner.request.steps.len();
                        }
                        world.insert_resource(runner);
                        return;
                    }
                }
            }
            runner.baseline_feet = world
                .get_resource::<nvf_play::player::Player>()
                .map(|p| p.feet);
            runner.ticks = 0;
            runner.start_secs = world.get_resource::<Time>().map(|t| t.elapsed_secs());
            runner.option = default();
            let space_id = world
                .get_resource::<nvf_play::Location>()
                .map(|l| l.interior.unwrap_or(l.world));
            runner.prepare_paired_door(&step_id, space_id);
            runner.items.restore(world);
            runner.items = default();
            runner.play = default();
            runner.save_issued = false;
            runner.fixture_provisioned = false;
            runner.fixture_provision_errors.clear();
            runner.prepared_book = None;
            runner.wait_menu_was_open = false;
            runner.bow_setup_ready = true;
            runner.bow_setup_error = None;
            runner.sword_setup_ready = true;
            runner.sword_setup_error = None;
            runner.pre_cast_mp = None;
            runner.observed_magicka_spent = None;
            runner.before_active_effects = None;
            runner.selected_travel_dest = None;
            runner.travel_baseline_seq = world
                .get_resource::<nvf_play::pipboy::data::travel::Pending>()
                .and_then(|p| p.last_completed())
                .map_or(0, |r| r.seq);
            if runner.request.phase == "story" {
                scene::prepare(world, &step_id);
                let prov = provision_step_prerequisites(
                    world,
                    &step_id,
                    &mut runner.fixture_restore,
                );
                runner.fixture_provisioned = prov.provisioned;
                runner.fixture_provision_errors = prov.errors;
                runner.prepared_book = prov.prepared_book;
                runner
                    .items
                    .prepare(world, &step_id, &mut runner.interventions);
                services::open(world, &step_id);
                if let Some(err) = combat::prepare(world, &step_id, &mut runner.interventions) {
                    if matches!(step_id.as_str(), "sword" | "melee") {
                        runner.sword_setup_ready = false;
                        runner.sword_setup_error = Some(err.clone());
                        runner
                            .step_fields
                            .insert("sword_setup_ready".into(), json!(false));
                        runner.step_fields.insert("sword".into(), json!(false));
                        runner.step_fields.insert("error".into(), json!(err));
                    } else {
                        runner.bow_setup_ready = false;
                        runner.bow_setup_error = Some(err.clone());
                        runner
                            .step_fields
                            .insert("bow_setup_ready".into(), json!(false));
                        runner.step_fields.insert("error".into(), json!(err));
                    }
                } else if matches!(step_id.as_str(), "draw" | "release") {
                    runner
                        .step_fields
                        .insert("bow_setup_ready".into(), json!(true));
                } else if matches!(step_id.as_str(), "sword" | "melee") {
                    runner
                        .step_fields
                        .insert("sword_setup_ready".into(), json!(true));
                }
            }
            if step_id.starts_with("opt_") || step_id == "display_confirm" {
                options::open(world);
            }
            if matches!(
                step_id.as_str(),
                "title_options" | "title_new" | "title_quit"
            ) {
                if let Some(mut page) = world.get_resource_mut::<nvf_play::pause::Page>() {
                    *page = nvf_play::pause::Page::Main;
                }
            }
            runner.apex = 0.;
            runner.before = receipts::Sample::read(world);
            if runner.story_start.is_none()
                && runner.request.phase == "story"
                && matches!(step_id.as_str(), "title_load" | "title_new")
            {
                // Capture pre-NewGame baseline before DLC startup quests fire so `dlc_*`
                // steps observe genuine `false -> true` quest startup transitions.
                runner.story_start = Some(receipts::Sample::read(world));
            }
            if runner.initial.is_none() && runner.request.phase == "story" && step_id == "mq01_race"
            {
                if runner.story_start.is_none() {
                    runner.story_start = Some(receipts::Sample::read(world));
                }
                runner.initial = Some(compute_six_state_digests(world));
            }
            runner.step_fields.clear();
            runner
                .items
                .sample_condition(world, &mut runner.step_fields);
            runner.interaction = Default::default();
            if matches!(step_id.as_str(), "local" | "world" | "journal" | "save") {
                maybe_diagnostic_repair(
                    world,
                    &mut runner.interventions,
                    &step_id,
                    "stabilize_player_after_combat",
                );
            }
            if matches!(
                step_id.as_str(),
                "hidden"
                    | "detected"
                    | "grab"
                    | "greeting"
                    | "portrait"
                    | "closed"
                    | "opened"
                    | "door_collision"
                    | "wait"
            ) {
                close_all_menus(world);
            }
            if step_id.starts_with("hotkey")
                || matches!(
                    step_id.as_str(),
                    "inventory"
                        | "weapon"
                        | "armor"
                        | "drop"
                        | "journal"
                        | "local"
                        | "world"
                        | "travel"
                )
            {
                if step_id.starts_with("hotkey") {
                    clear_blocking_overlays_for_inventory(world);
                }
                services::tab(
                    world,
                    if step_id == "travel" { "world" } else { &step_id },
                );
                world.write_message(nvf_play::menu::OpenInventory);
            }
            if step_id == "take_all" {
                let needs_restock = world
                    .get_resource::<nvf_play::menu::ActiveMenu>()
                    .and_then(|m| m.0.as_ref())
                    .is_none_or(|menu| {
                        !matches!(menu.mode, nvf_play::menu::model::Mode::Container(_))
                            || menu
                                .list(nvf_play::menu::model::Side::Container)
                                .rows
                                .iter()
                                .map(|r| r.count)
                                .sum::<i32>()
                                < 2
                    });
                if needs_restock {
                    close_all_menus(world);
                    if interactions::open_stocked_container_with_min_items(
                        world,
                        2,
                        &mut runner.fixture_provision_errors,
                    ) {
                        runner.fixture_provisioned = true;
                    }
                }
            }
            if step_id == "save" {
                close_all_menus(world);
                runner.save_closed = default();
                if let Some(mut checkpoint) = world.get_resource_mut::<Checkpoint>() {
                    checkpoint.armed = true;
                    if let Ok(mut values) = checkpoint.values.lock() {
                        *values = None;
                    }
                }
                runner.save_issued = false;
            }
            runner.stage = StepStage::Settle(4);
        }
        StepStage::Settle(left) => {
            if left <= 1 {
                if step_id.starts_with("hotkey") {
                    let inv_open = world
                        .get_resource::<nvf_play::menu::ActiveMenu>()
                        .is_some_and(|m| {
                            m.0.as_ref().is_some_and(|menu| {
                                menu.mode == nvf_play::menu::model::Mode::Inventory
                            })
                        });
                    let candidate_ready = world
                        .get_resource::<crate::oblivion_menu::OblivionMenuState>()
                        .is_some_and(|s| s.active_hotkey_candidate().is_some());
                    match hotkey_settle_decision(inv_open, candidate_ready, runner.ticks) {
                        HotkeySettle::Proceed => {
                            runner.ticks = 0;
                            runner.stage = StepStage::Drive;
                        }
                        HotkeySettle::RetryOpen => {
                            runner.ticks = runner.ticks.saturating_add(1);
                            clear_blocking_overlays_for_inventory(world);
                            services::tab(world, &step_id);
                            world.write_message(nvf_play::menu::OpenInventory);
                            runner.stage = StepStage::Settle(3);
                        }
                        HotkeySettle::Wait => {
                            runner.ticks = runner.ticks.saturating_add(1);
                            runner.stage = StepStage::Settle(2);
                        }
                    }
                } else {
                    runner.stage = StepStage::Drive;
                }
            } else {
                runner.stage = StepStage::Settle(left - 1);
            }
        }
        StepStage::Drive => {
            runner.ticks += 1;
            // Re-snapshot movement and time-advance baselines on Drive tick 1 (after
            // Prepare/Settle `coc` teleports and calendar rollovers complete) so prior
            // teleport displacement or 24h rollovers never corrupt `walk_speed` /
            // `speed_gain` / `hours` / `time_delta`.
            if runner.ticks == 1 && should_resnapshot_before_on_drive_tick_one(&step_id) {
                runner.before = receipts::Sample::read(world);
                runner.start_secs = world.get_resource::<Time>().map(|t| t.elapsed_secs());
                runner.apex = 0.;
            }
            if step_id == "wait" {
                let open_now = world
                    .get_resource::<nvf_play::wait::WaitMenu>()
                    .is_some_and(|m| m.is_open());
                if open_now {
                    if !runner.wait_menu_was_open {
                        // Resnapshot on the exact frame WaitMenu transitions false -> true
                        // (after any prior `daily` midnight rollover settles) so a 1-hour
                        // wait measures `hours = 1.0`, never `25.001`.
                        runner.before = receipts::Sample::read(world);
                    }
                    runner.wait_menu_was_open = true;
                } else if should_transition_wait_to_observe(runner.wait_menu_was_open, open_now) {
                    runner.stage = StepStage::Observe;
                    world.insert_resource(runner);
                    return;
                }
                if runner.ticks == 1 {
                    // OpenWait runs on Drive tick 1 (after Prepare's `coc WeynonPrioryHouse`
                    // has loaded and settled) so it is never refused by prior-cell hostiles.
                    world.write_message(nvf_play::wait::OpenWait {
                        sleep: Some(false),
                        unchecked: false,
                        hours: Some(1),
                        bed: None,
                    });
                } else if runner.ticks >= 4
                    && runner.ticks % 4 == 0
                    && world
                        .get_resource::<nvf_play::wait::WaitMenu>()
                        .and_then(|m| m.0.as_ref())
                        .is_some_and(|m| m.passing.is_none())
                {
                    world.write_message(nvf_play::wait::WaitInput(
                        nvf_play::wait::model::Command::Accept,
                    ));
                }
            }
            if step_id == "journal" && (4..=12).contains(&runner.ticks) {
                let local_cache = world
                    .get_resource::<crate::oblivion_menu::journal_map::OblivionLocalMapCache>();
                let snap = crate::oblivion_menu::journal_map::read_snapshot_with_local(
                    world.get_resource(),
                    world.get_resource(),
                    world.get_resource(),
                    world.get_resource(),
                    world.get_resource(),
                    world.get_resource(),
                    world
                        .get_resource::<crate::oblivion_menu::OblivionMenuState>()
                        .and_then(|m| m.active_quest),
                    local_cache,
                );
                let best_quest = snap
                    .quests
                    .iter()
                    .find(|q| !q.log_text.trim().is_empty())
                    .map(|q| q.id);
                if let Some(qid) = best_quest {
                    services::button::<crate::oblivion_menu::journal_map::QuestRowButton>(
                        world,
                        |b| b.0 == qid,
                    );
                }
            }
            if step_id == "travel" && runner.ticks == 8 {
                let pin_forms: Vec<u32> = world
                    .query::<&crate::oblivion_menu::journal_map::FastTravelPinButton>()
                    .iter(world)
                    .filter_map(|pin| pin.form)
                    .collect();
                let player_feet = world
                    .get_resource::<nvf_play::player::Player>()
                    .map(|p| Vec3::from(p.feet));
                let chosen_pin = world
                    .get_resource::<nvf_play::sim::SimState>()
                    .zip(player_feet)
                    .and_then(|(sim, feet)| {
                        pin_forms
                            .iter()
                            .copied()
                            .filter_map(|fid| {
                                let r = sim.refs.get(FormId(fid))?;
                                let dist = feet.distance(Vec3::from(r.pos));
                                (dist > 2000.0).then_some((dist, fid))
                            })
                            .max_by(|a, b| a.0.total_cmp(&b.0))
                            .map(|(_, fid)| fid)
                    })
                    .or_else(|| pin_forms.first().copied());
                if let Some(target_fid) = chosen_pin {
                    let clicked = services::button::<
                        crate::oblivion_menu::journal_map::FastTravelPinButton,
                    >(world, |p| p.form == Some(target_fid));
                    if clicked {
                        runner.selected_travel_dest = world
                            .get_resource::<nvf_play::sim::SimState>()
                            .and_then(|sim| {
                                let marker = sim.refs.get(FormId(target_fid))?;
                                let arrival = marker
                                    .linked
                                    .and_then(|lid| sim.refs.get(lid))
                                    .unwrap_or(marker);
                                let dest_cell = arrival.cell.map(|c| c.0);
                                let dest_world = arrival
                                    .cell
                                    .and_then(|c| sim.refs.world_of(c))
                                    .map(|w| w.0);
                                let dest_grid_cell = dest_world.and_then(|w| {
                                    sim.refs
                                        .world_cell_at(FormId(w), arrival.pos)
                                        .map(|c| c.0)
                                });
                                Some(receipts::SelectedTravelDestination {
                                    marker_ref: FormId(target_fid),
                                    dest_cell,
                                    dest_grid_cell,
                                    dest_world,
                                    dest_feet: arrival.pos,
                                    baseline_seq: runner.travel_baseline_seq,
                                })
                            });
                    }
                }
            }
            if step_id == "travel" && runner.ticks == 16 {
                services::button::<crate::oblivion_menu::journal_map::FastTravelPopupButton>(
                    world,
                    |b| b.0 == 0,
                );
            }
            if step_id == "stairs" && runner.ticks == 1 {
                let best_uphill = world
                    .get_resource::<nvf_play::player::Player>()
                    .map(|p| (p.feet, p.eye()))
                    .and_then(|(feet, eye)| {
                        let mut phys = world.get_resource_mut::<nvf_play::phys::PhysState>()?;
                        let samples: Vec<(f32, f32)> = (0..8)
                            .filter_map(|i| {
                                let angle = i as f32 * std::f32::consts::FRAC_PI_4;
                                let dir = [angle.sin(), angle.cos(), 0.0];
                                // Skip directions immediately blocked by a wall.
                                if phys
                                    .ray(
                                        eye,
                                        dir,
                                        64.0,
                                        fnv_phys::Filter {
                                            no_actors: true,
                                            ..default()
                                        },
                                    )
                                    .is_some()
                                {
                                    return None;
                                }
                                let probe_xy = [
                                    feet[0] + dir[0] * 72.0,
                                    feet[1] + dir[1] * 72.0,
                                    feet[2],
                                ];
                                let floor = phys.ground_below(probe_xy, 96.0, 128.0)?;
                                Some((angle, floor.point[2] - feet[2]))
                            })
                            .collect();
                        choose_uphill_heading(&samples)
                    });
                if let (Some(h), Some(mut player)) = (
                    best_uphill,
                    world.get_resource_mut::<nvf_play::player::Player>(),
                ) {
                    player.heading = h;
                    player.pitch = 0.0;
                }
            }
            if step_id == "wall" && runner.ticks == 1 {
                let best_heading = world
                    .get_resource::<nvf_play::player::Player>()
                    .map(|p| p.eye())
                    .and_then(|eye| {
                        let mut phys = world.get_resource_mut::<nvf_play::phys::PhysState>()?;
                        (0..8)
                            .filter_map(|i| {
                                let angle = i as f32 * std::f32::consts::FRAC_PI_4;
                                let dir = [angle.sin(), angle.cos(), 0.0];
                                let hit = phys.ray(
                                    eye,
                                    dir,
                                    256.0,
                                    fnv_phys::Filter {
                                        no_actors: true,
                                        ..default()
                                    },
                                )?;
                                Some((hit.distance, angle))
                            })
                            .min_by(|a, b| a.0.total_cmp(&b.0))
                            .map(|(_, angle)| angle)
                    });
                if let (Some(h), Some(mut player)) = (
                    best_heading,
                    world.get_resource_mut::<nvf_play::player::Player>(),
                ) {
                    player.heading = h;
                    player.pitch = 0.0;
                }
            }
            if let Some((a, b)) = runner.before.feet.zip(
                world
                    .get_resource::<nvf_play::player::Player>()
                    .map(|p| p.feet),
            ) {
                runner.apex = runner.apex.max(b[2] - a[2]);
            }
            if (step_id.starts_with("opt_")
                || matches!(step_id.as_str(), "display_confirm" | "bindings"))
                && !runner
                    .option
                    .drive(world, &step_id, runner.ticks, &mut runner.step_fields)
            {
                world.insert_resource(runner);
                return;
            }
            if step_id == "save" && !runner.save_issued {
                let blocked = save_blocker(world);
                let ready = runner
                    .save_closed
                    .sample(blocked.is_none(), std::time::Instant::now());
                if let Some(why) = blocked {
                    if runner.ticks % 10 == 1 {
                        info!("functional probe: waiting to save t141 ({why})");
                    }
                    if why.contains("dead") {
                        maybe_diagnostic_repair(
                            world,
                            &mut runner.interventions,
                            &step_id,
                            "revive_blocked_save",
                        );
                    }
                    close_all_menus(world);
                } else if ready {
                    // The console aid also queues a close, changing PlayState
                    // before write_saves. Submit the same manual request directly.
                    world.write_message(nvf_play::save::SaveRequest {
                        name: "t141".into(),
                        kind: fnv_save::SaveKind::Manual,
                    });
                    runner.save_issued = true;
                    info!("functional probe: submitted manual save t141 after stable gameplay");
                }
            }
            if step_id == "goodsprings" && runner.ticks >= 10 {
                let walked = runner
                    .baseline_feet
                    .zip(world.get_resource::<nvf_play::player::Player>())
                    .is_some_and(|(a, p)| (a[0] - p.feet[0]).hypot(a[1] - p.feet[1]) > 1.);
                if walked && receipts::activate(world) {
                    info!(
                        "functional probe: Goodsprings activation succeeded at tick {}",
                        runner.ticks
                    );
                    runner.step_fields.insert("activated".into(), json!(true));
                } else if walked {
                    receipts::aim_nearest_activatable(world, runner.ticks);
                }
            }
            if step_id == "wall" && runner.ticks >= 10 {
                if let (Some(player), Some(mut phys)) = (
                    world
                        .get_resource::<nvf_play::player::Player>()
                        .map(|p| (p.eye(), p.look_dir())),
                    world.get_resource_mut::<nvf_play::phys::PhysState>(),
                ) {
                    if let Some(hit) = phys.ray(
                        player.0,
                        [player.1[0], player.1[1], 0.],
                        36.,
                        fnv_phys::Filter {
                            no_actors: true,
                            ..default()
                        },
                    ) {
                        runner.step_fields.insert("contact".into(), json!(true));
                        runner.step_fields.insert(
                            "crossed".into(),
                            json!(
                                hit.distance < 0.01
                                    && hit.normal[0] * player.1[0] + hit.normal[1] * player.1[1]
                                        > 0.0
                            ),
                        );
                    }
                }
            }
            if runner.request.phase == "story" {
                runner.survey.tick(world, &step_id, runner.ticks);
                if matches!(step_id.as_str(), "closed" | "opened" | "door_collision") {
                    runner.paired_door = runner.survey.paired_state();
                }
                if (runner.ticks == 1 && services::supported(&step_id))
                    || (step_id == "recharge" && runner.ticks == 6)
                {
                    runner.before = receipts::Sample::read(world);
                }
                runner.items.tick(world, &step_id, runner.ticks);
                runner.play.tick(
                    world,
                    &step_id,
                    runner.ticks,
                    &mut runner.interventions,
                    runner.prepared_book,
                );
                services::click(world, &step_id, runner.ticks, &mut runner.items);
            }
            let limit = match step_id.as_str() {
                id if id.starts_with("population_") => 48,
                "weapon" | "armor" | "drop" | "exit" => 10,
                "take_all" => 20,
                "lock" if !runner.play.unlocked(world) => 240,
                "sleep" if !runner.play.slept => 240,
                "sack" => 38,
                "grab" if !runner.play.grab_done() => 120,
                "grab" => 46,
                "book" => 24,
                "scroll" => 16,
                key if key.starts_with("aim_") => 35,
                name if name.starts_with("hotkey") => 12,
                "fire" => 90,
                "audio" => 180,
                "closed"
                    if !runner.survey.has_active_door()
                        && !runner.survey.door_subject_invalidated() =>
                {
                    60
                }
                "closed" => 15,
                "opened" => 105,
                "door_collision" => 180,
                "schedule" => 150,
                "daily" => 90,
                "gate" | "sigil" => 90,
                "return" => 120,
                "dlc_DLCSpellTomes" => 12,
                "journal" => 16,
                "persuade" => 18,
                "portrait"
                    if world
                        .get_resource::<nvf_play::script::ScriptState>()
                        .and_then(|s| s.rt.as_ref())
                        .is_none_or(|rt| {
                            rt.game
                                .dialogue
                                .as_ref()
                                .is_none_or(|d| d.choices.is_empty())
                        }) =>
                {
                    90
                }
                "greeting" | "portrait" => 30,
                "travel" => 60,
                "level" => 24,
                name if services::supported(name) => 36,
                "plaza" | "water" | "sewer" | "night" | "rain" => 25,
                "terrain" if scene::terrain_pending(world) > 0 => 2400,
                "terrain" => 120,
                "title_load" | "title_new" | "title_options" | "title_quit" => 6,
                "intro"
                    if world
                        .get_resource::<nvf_play::intro::Intro>()
                        .is_some_and(|i| i.is_playing() && i.presented_frames() < 2) =>
                {
                    120
                }
                "mq01_valen"
                    if world
                        .get_resource::<nvf_play::intro::Intro>()
                        .is_some_and(|i| i.cover().is_some())
                        || !world
                            .get_resource::<nvf_play::script::ScriptState>()
                            .and_then(|s| s.rt.as_ref())
                            .is_some_and(|rt| {
                                rt.game
                                    .speech
                                    .iter()
                                    .any(|v| v.speaker == FormId(0x1fc43))
                            }) =>
                {
                    480
                }
                "sword" => 8,
                "draw" | "hidden" => 30,
                "detected"
                    if !world
                        .get_resource::<crate::oblivion_hud::OblivionHudState>()
                        .and_then(|h| h.sneak)
                        .is_some_and(|s| !matches!(s, nvf_play::hud::Sneak::Hidden)) =>
                {
                    60
                }
                "detected" => 10,
                "breath" => 60,
                "goodsprings" if !runner.step_fields.contains_key("activated") => 600,
                "wall" if !runner.step_fields.contains_key("contact") => 180,
                "walk" | "run" | "stairs" | "swim" | "wall" => 30,
                "jump" | "npc_bow" | "release" => 90,
                id if id.starts_with("cast_") => 60,
                "wait"
                    if !should_transition_wait_to_observe(
                        runner.wait_menu_was_open,
                        world
                            .get_resource::<nvf_play::wait::WaitMenu>()
                            .is_some_and(|m| m.is_open()),
                    ) =>
                {
                    240
                }
                "save" if !receipts::saved(world, "Saved ") => 300,
                "mq01_race" if !race_open(world) => 180,
                _ => 1,
            };
            if runner.ticks < limit {
                world.insert_resource(runner);
                return;
            }
            if step_id == "portrait" {
                let choices_ready = world
                    .get_resource::<nvf_play::script::ScriptState>()
                    .and_then(|s| s.rt.as_ref())
                    .and_then(|rt| rt.game.dialogue.as_ref())
                    .is_some_and(|d| !d.choices.is_empty());
                runner
                    .step_fields
                    .insert("choices_ready".into(), json!(choices_ready));
                if !choices_ready {
                    let msg = format!(
                        "portrait dialogue choices unavailable after {} ticks",
                        runner.ticks
                    );
                    warn!("functional probe: {msg}");
                    runner.step_fields.insert("error".into(), json!(msg));
                }
            }
            if step_id == "goodsprings" {
                let inserted = runner
                    .step_fields
                    .entry("activated")
                    .or_insert(json!(false));
                if inserted == &json!(false) {
                    let feet = world
                        .get_resource::<nvf_play::player::Player>()
                        .map(|p| p.feet);
                    let target = world
                        .get_resource::<nvf_play::activate::Target>()
                        .and_then(|t| t.0.as_ref())
                        .map(|t| (t.form_id, t.prompted()));
                    warn!(
                        "functional probe: Goodsprings activation timed out at tick {} (feet={feet:?}, target={target:?})",
                        runner.ticks
                    );
                }
            }
            if step_id == "melee" && !runner.sword_setup_ready {
                runner
                    .step_fields
                    .insert("sword_setup_ready".into(), json!(false));
                runner.step_fields.insert("sword".into(), json!(false));
                runner.step_fields.insert("hit".into(), json!(false));
                runner.step_fields.insert("hp_delta".into(), json!(0.0));
                if let Some(err) = runner.sword_setup_error.clone() {
                    runner.step_fields.insert("error".into(), json!(err));
                }
                runner.stage = StepStage::Observe;
            } else if runner.interaction.drive(
                world,
                &step_id,
                &mut runner.step_fields,
                &mut runner.interventions,
            ) {
                runner.stage = StepStage::Observe;
            } else if step_id == "melee" {
                aim_melee_target(world);
            }
        }
        StepStage::Observe => {
            if runner.fixture_provisioned {
                runner
                    .step_fields
                    .insert("fixture_provisioned".into(), json!(true));
            }
            if !runner.fixture_provision_errors.is_empty() {
                runner.step_fields.insert(
                    "fixture_provision_errors".into(),
                    json!(runner.fixture_provision_errors),
                );
            }
            runner
                .step_fields
                .extend(observe_step_state(world, &step_id, runner.baseline_feet));
            let now = receipts::Sample::read(world);
            runner
                .before
                .deltas(&now, &step_id, &mut runner.step_fields);
            if step_id == "travel" {
                let completed = world
                    .get_resource::<nvf_play::pipboy::data::travel::Pending>()
                    .and_then(|p| p.last_completed());
                let loc = world.get_resource::<nvf_play::Location>();
                let obs_feet = world
                    .get_resource::<nvf_play::player::Player>()
                    .map(|p| p.feet);
                let ext_grid = loc.and_then(|l| {
                    world
                        .get_resource::<nvf_play::PlayWorld>()
                        .and_then(|pw| pw.0.index.worldspaces.get(&l.world))
                        .map(|ws| &ws.grid)
                });
                let obs_loc = receipts::observe_live_travel_location(loc, obs_feet, ext_grid);
                let loading_active = world
                    .get_resource::<nvf_play::loading::Loading>()
                    .is_some_and(|l| l.active());
                let arrived = receipts::travel_arrival_confirmed(
                    runner.selected_travel_dest.as_ref(),
                    completed,
                    obs_loc,
                    obs_feet,
                    loading_active,
                );
                runner.step_fields.insert("arrived".into(), json!(arrived));
            }
            if step_id.starts_with("cast_") {
                if let Some(delta) = receipts::effective_cast_magicka_delta(
                    runner.observed_magicka_spent,
                    runner.before.mp,
                    now.mp,
                ) {
                    runner
                        .step_fields
                        .insert("magicka_delta".into(), json!(delta));
                }
            }
            if let Some(start) = &runner.story_start {
                receipts::quest_events(
                    world,
                    &step_id,
                    start,
                    &now,
                    &mut runner.active_gate,
                    &mut runner.step_fields,
                );
            }
            receipts::observe(world, &step_id, &mut runner.step_fields);
            if step_id == "loading" {
                if let Some(obs) = world
                    .get_resource::<LoadingObservation>()
                    .filter(|o| o.observed)
                {
                    runner.step_fields.insert("tip_chars".into(), json!(obs.tip_chars));
                    runner.step_fields.insert("art_loaded".into(), json!(obs.art_loaded));
                    runner.step_fields.insert("clipped".into(), json!(obs.clipped));
                }
            }
            options::view(world, &step_id, &mut runner.step_fields);
            runner
                .survey
                .report(world, &step_id, &mut runner.step_fields);
            runner
                .items
                .report(world, &step_id, &mut runner.step_fields);
            runner.play.report(world, &step_id, &mut runner.step_fields);
            if let Some((a, b)) = runner.before.feet.zip(now.feet).filter(|_| {
                matches!(
                    step_id.as_str(),
                    "walk" | "run" | "jump" | "stairs" | "swim" | "goodsprings"
                )
            }) {
                let d = Vec3::from(b) - Vec3::from(a);
                runner
                    .step_fields
                    .insert("distance".into(), json!(d.truncate().length()));
                runner.step_fields.insert("rise".into(), json!(d.z));
                runner
                    .step_fields
                    .insert("apex_delta".into(), json!(runner.apex));
                if let Some((from, to)) = runner
                    .start_secs
                    .zip(world.get_resource::<Time>().map(|t| t.elapsed_secs()))
                    .filter(|(a, b)| b > a)
                {
                    let speed = d.truncate().length() / (to - from);
                    if step_id == "walk" {
                        runner.walk_speed = Some(speed);
                    }
                    if let Some(walk) = runner.walk_speed.filter(|_| step_id == "run") {
                        runner
                            .step_fields
                            .insert("speed_gain".into(), json!(speed - walk));
                    }
                }
                if step_id == "jump" {
                    let landed = runner.apex > 0.
                        && runner.step_fields.get("grounded") == Some(&Value::Bool(true));
                    runner.step_fields.insert("landed".into(), json!(landed));
                }
            }
            if step_id == "save" || step_id == "reload" {
                let saving = step_id == "save";
                let ok = runner
                    .step_fields
                    .get("state")
                    .and_then(Value::as_object)
                    .is_some_and(|m| m.len() == 6)
                    && runner.step_fields.contains_key("save_sha256")
                    && receipts::saved(world, if saving { "Saved " } else { "Loaded " });
                runner.step_fields.insert(
                    if saving { "written" } else { "restored" }.into(),
                    json!(ok),
                );
                if let Some(initial) = runner.initial.as_ref().filter(|_| ok && saving) {
                    let changed = initial
                        .iter()
                        .filter(|(k, v)| runner.step_fields["state"][**k] != v.as_str())
                        .count();
                    let unchanged = runner
                        .step_fields
                        .get("state")
                        .and_then(Value::as_object)
                        .map(|m| unchanged_state_groups(initial, m))
                        .unwrap_or_default();
                    if !unchanged.is_empty() {
                        info!(
                            "functional probe: save changed_groups={changed}/6 unchanged={unchanged:?}"
                        );
                        runner
                            .step_fields
                            .insert("unchanged_groups".into(), json!(unchanged));
                    }
                    runner
                        .step_fields
                        .insert("changed_groups".into(), json!(changed));
                }
            }
            // Unconditionally emit `sword_setup_ready` at the end of Observe for `sword` and
            // `melee` (since Prepare clears `step_fields`), and enforce failed-setup overrides
            // AFTER every receipt observer so a stale OblivionCombatState cannot overwrite `sword=false`.
            if matches!(step_id.as_str(), "sword" | "melee") {
                runner
                    .step_fields
                    .insert("sword_setup_ready".into(), json!(runner.sword_setup_ready));
                if !runner.sword_setup_ready {
                    runner.step_fields.insert("sword".into(), json!(false));
                    if step_id == "melee" {
                        runner.step_fields.insert("hit".into(), json!(false));
                        runner.step_fields.insert("hp_delta".into(), json!(0.0));
                    }
                    if let Some(err) = runner.sword_setup_error.clone() {
                        runner.step_fields.insert("error".into(), json!(err));
                    }
                }
            }
            let file_name = format!("{step_id}.png");
            let file_path = PathBuf::from(&file_name);
            let receipt_slot = Arc::clone(&runner.pending_receipt);
            if let Ok(mut guard) = receipt_slot.lock() {
                *guard = None;
            }
            let cap_id = step_id.clone();
            let cap_name = file_name.clone();
            world
                .spawn(Screenshot::primary_window())
                .observe(move |ev: On<ScreenshotCaptured>| {
                    if let Some(digest) = write_captured_png(&ev.image, &file_path) {
                        if let Ok(mut guard) = receipt_slot.lock() {
                            *guard = Some(CapturedPngReceipt {
                                step_id: cap_id.clone(),
                                file_name: cap_name.clone(),
                                sha256: digest,
                            });
                        }
                    }
                });
            runner.screenshot_wait_frames = 0;
            runner.stage = StepStage::AwaitScreenshot;
        }
        StepStage::AwaitClose(left) => {
            if race_open(world) {
                if left == 0 {
                    if let Err(reason) =
                        restore_fixture_overrides(world, &mut runner.fixture_restore)
                    {
                        warn!("functional probe: deferred fixture restore on abort ({reason})");
                    }
                    runner.items.restore(world);
                    error!("functional probe: RaceMenu failed to close, aborting story");
                    return;
                }
                runner.stage = StepStage::AwaitClose(left - 1);
            } else {
                info!("functional probe: RaceMenu closed");
                runner.stage = StepStage::Prepare;
            }
        }
        StepStage::AwaitScreenshot => {
            runner.screenshot_wait_frames = runner.screenshot_wait_frames.saturating_add(1);
            let taken = runner
                .pending_receipt
                .lock()
                .ok()
                .and_then(|mut g| g.take());
            if (taken.is_some() || runner.screenshot_wait_frames >= 240) && step_id == "lock" {
                world.write_message(nvf_play::lockpick::LockpickInput::Exit);
            }
            if services::supported(&step_id)
                && (taken.is_some() || runner.screenshot_wait_frames >= 240)
            {
                services::close(world);
            }
            let keep_container = step_id == "take_one"
                && runner
                    .request
                    .steps
                    .get(runner.cursor + 1)
                    .is_some_and(|s| s.id == "take_all");
            if !keep_container
                && (step_id.starts_with("hotkey")
                    || matches!(
                        step_id.as_str(),
                        "take_one"
                            | "inventory"
                            | "weapon"
                            | "armor"
                            | "drop"
                            | "journal"
                            | "local"
                            | "world"
                    ))
                && (taken.is_some() || runner.screenshot_wait_frames >= 240)
            {
                world.write_message(nvf_play::menu::MenuInput(
                    nvf_play::menu::model::Command::Close,
                ));
            }
            if let Some(receipt) = taken {
                if let Err(reason) = restore_fixture_overrides(world, &mut runner.fixture_restore) {
                    warn!("functional probe: fixture restore failed after '{step_id}' ({reason})");
                    runner
                        .step_fields
                        .insert("fixture_restore_error".into(), json!(reason));
                }
                runner.items.restore(world);
                runner.prepared_book = None;
                stamp_probe_interventions(&runner.interventions, &mut runner.step_fields);
                let line = format_proof_event(
                    &runner.request.run,
                    std::process::id(),
                    &receipt.step_id,
                    runner.frame,
                    &receipt.file_name,
                    &receipt.sha256,
                    &runner.step_fields,
                );
                info!("{line}");
                runner.stage = after_capture(
                    world,
                    &runner.request,
                    runner.cursor,
                    &mut runner.interventions,
                );
                runner.cursor += 1;
            } else if runner.screenshot_wait_frames >= 240 {
                warn!(
                    "oblivion_functional_probe: screenshot timeout for step '{}'",
                    step_id
                );
                if let Err(reason) = restore_fixture_overrides(world, &mut runner.fixture_restore) {
                    warn!("functional probe: fixture restore failed on timeout '{step_id}' ({reason})");
                }
                runner.items.restore(world);
                runner.prepared_book = None;
                runner.stage = after_capture(
                    world,
                    &runner.request,
                    runner.cursor,
                    &mut runner.interventions,
                );
                runner.cursor += 1;
            }
        }
    }

    world.insert_resource(runner);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn services_prepare_default_mode_mutates_no_state_across_craft_and_repair_steps() {
        use crate::test_fixtures::{base, item};
        use fnv_game::oblivion_magic::{
            ApparatusDef, ApparatusType, IngredientDef, OblivionMagicEffectDef, SoulGemDef,
            SoulLevel, SpellDef, SpellType, MGEF_FLAG_ENCHANTING, MGEF_FLAG_SPELLMAKING,
        };
        use fnv_game::oblivion_rpg::{MasteryTier, OblivionSkill};
        use fnv_sim::forms::{ActorBase, BaseData, ItemKind};

        assert!(!diagnostic_repair_enabled());

        let mut forms = fnv_sim::forms::FormStore::default();
        forms.bases.insert(
            FormId::PLAYER_BASE,
            base(
                FormId::PLAYER_BASE.0,
                Some("Hero"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            ),
        );
        let gold_id = fnv_game::oblivion_scripts::GOLD_001;
        let hammer_id = fnv_game::oblivion_chargen::MISC_REPAIR_HAMMER;
        let sword_id = FormId(0x0009_1001);
        let mortar_id = FormId(0x0009_1002);
        let ingr_a = FormId(0x0009_1003);
        let ingr_b = FormId(0x0009_1004);
        let gem_id = FormId(0x0009_1005);
        let spell_id = FormId(0x0009_1006);
        let lockpick_id = FormId(0x0009_1007);

        forms
            .bases
            .insert(gold_id, base(gold_id.0, Some("Gold"), item(ItemKind::Misc)));
        forms.bases.insert(
            hammer_id,
            base(hammer_id.0, Some("Repair Hammer"), item(ItemKind::Misc)),
        );
        forms.bases.insert(
            sword_id,
            base(sword_id.0, Some("Synth Blade"), item(ItemKind::Weapon)),
        );
        forms.bases.insert(
            mortar_id,
            base(mortar_id.0, Some("Mortar"), item(ItemKind::Misc)),
        );
        forms
            .bases
            .insert(ingr_a, base(ingr_a.0, Some("Herb A"), item(ItemKind::Misc)));
        forms
            .bases
            .insert(ingr_b, base(ingr_b.0, Some("Herb B"), item(ItemKind::Misc)));
        forms
            .bases
            .insert(gem_id, base(gem_id.0, Some("Soul Gem"), item(ItemKind::Misc)));
        forms.bases.insert(
            lockpick_id,
            base(lockpick_id.0, Some("Lockpick"), item(ItemKind::Misc)),
        );
        forms.edids.insert("SynthBlade".into(), sword_id);
        forms.edids.insert("Lockpick".into(), lockpick_id);

        let forms: &'static fnv_sim::forms::FormStore = Box::leak(Box::new(forms));
        let refs: &'static fnv_sim::refs::RefTable =
            Box::leak(Box::new(fnv_sim::refs::RefTable::default()));

        let mut cache = crate::oblivion_menu::OblivionMenuCache::default();
        cache.magic.apparatus.insert(
            mortar_id,
            ApparatusDef {
                form_id: mortar_id,
                edid: "AppaMortar".into(),
                name: "Mortar".into(),
                apparatus_type: ApparatusType::MortarAndPestle,
                quality: 0.5,
                weight: 1.0,
                value: 10,
            },
        );
        let eff = fnv_game::oblivion_magic::EffectItemDef {
            effect_sig: *b"REHE",
            magnitude: 10,
            area: 0,
            duration: 5,
            delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
            actor_value: -1,
        };
        cache.magic.magic_effects_by_sig.insert(*b"REHE", FormId(1));
        cache.magic.magic_effects.insert(
            FormId(1),
            OblivionMagicEffectDef {
                form_id: FormId(1),
                edid: "REHE".into(),
                sig: *b"REHE",
                name: "Restore Health".into(),
                description: String::new(),
                model_path: String::new(),
                icon_path: String::new(),
                flags: MGEF_FLAG_SPELLMAKING | MGEF_FLAG_ENCHANTING,
                base_cost: 1.0,
                associated_item: FormId(0),
                school: fnv_game::oblivion_magic::MagicSchool::Restoration,
                resist_value: -1,
                counter_effect_count: 0,
                counter_effects: Vec::new(),
                light_id: FormId(0),
                projectile_speed: 0.0,
                enchant_effect_id: FormId(0),
                enchant_shader_id: FormId(0),
                casting_sound_id: FormId(0),
                bolt_sound_id: FormId(0),
                hit_sound_id: FormId(0),
                area_sound_id: FormId(0),
                ce_enchant_factor: 1.0,
                ce_barter_factor: 1.0,
            },
        );
        for (fid, name) in [(ingr_a, "Herb A"), (ingr_b, "Herb B")] {
            cache.magic.ingredients.insert(
                fid,
                IngredientDef {
                    form_id: fid,
                    edid: name.into(),
                    name: name.into(),
                    weight: 0.1,
                    value: 5,
                    flags: 0,
                    effects: vec![eff],
                },
            );
        }
        cache.magic.soul_gems.insert(
            gem_id,
            SoulGemDef {
                form_id: gem_id,
                edid: "SoulGemGrand".into(),
                name: "Grand Soul Gem".into(),
                soul: SoulLevel::Grand,
                capacity: SoulLevel::Grand,
                is_black: false,
                is_reusable: false,
                weight: 0.5,
                value: 200,
            },
        );
        cache.magic.spells.insert(
            spell_id,
            SpellDef {
                form_id: spell_id,
                edid: "SynthHeal".into(),
                name: "Synth Heal".into(),
                spell_type: SpellType::Spell,
                cost: 15,
                mastery: MasteryTier::Novice,
                flags: 0,
                effects: vec![eff],
            },
        );

        let mut world = World::new();
        world.insert_resource(crate::oblivion_magic::OblivionMagicRuntime::default());
        world.insert_resource(cache);
        world.insert_resource(nvf_play::sim::SimState {
            forms,
            refs,
            world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
        });

        let mut interventions = Vec::new();
        for step_id in [
            "enchant",
            "spellmake",
            "recharge",
            "repair",
            "repair_expert",
            "alchemy",
        ] {
            let mut items = services::Items::default();
            items.prepare(&mut world, step_id, &mut interventions);
        }

        // Default mode: ZERO items, ZERO gold, ZERO recharge charge mutations, ZERO interventions.
        let sim = world.resource::<nvf_play::sim::SimState>();
        let inv = sim
            .world
            .peek(FormId::PLAYER_REF)
            .and_then(|r| r.inventory.as_ref());
        assert_eq!(inv.map_or(0, |i| i.count(gold_id)), 0);
        assert_eq!(inv.map_or(0, |i| i.count(hammer_id)), 0);
        assert_eq!(inv.map_or(0, |i| i.count(sword_id)), 0);
        assert_eq!(inv.map_or(0, |i| i.count(mortar_id)), 0);
        assert_eq!(inv.map_or(0, |i| i.count(gem_id)), 0);
        assert!(world
            .resource::<crate::oblivion_magic::OblivionMagicRuntime>()
            .item_instance_charges
            .is_empty());
        assert!(interventions.is_empty());

        // Explicitly enabled diagnostic mutation stamps `probe_repaired: true`.
        assert!(maybe_diagnostic_mutate_if(
            true,
            &mut world,
            &mut interventions,
            "enchant",
            "grant_service_prerequisites",
            |w| {
                w.resource_mut::<nvf_play::sim::SimState>()
                    .world
                    .add_item(FormId::PLAYER_REF, gold_id, 50000)
                    .unwrap();
            },
        ));
        assert_eq!(
            world
                .resource_mut::<nvf_play::sim::SimState>()
                .world
                .item_count(FormId::PLAYER_REF, gold_id)
                .unwrap(),
            50000
        );
        let mut fields = Map::new();
        stamp_probe_interventions(&interventions, &mut fields);
        assert_eq!(fields.get("probe_repaired"), Some(&json!(true)));
        assert_eq!(
            fields.get("probe_interventions"),
            Some(&json!(["enchant:grant_service_prerequisites"]))
        );
        let _ = OblivionSkill::Armorer;
    }

    #[test]
    fn default_mode_gates_all_four_prerequisite_mutations_and_stamps_when_enabled() {
        assert!(!diagnostic_repair_enabled());

        // 1. Default mode (`enabled = false`): NONE of the four prerequisite sites mutate state
        //    and `interventions` stays empty (no `probe_repaired`).
        let mut world = World::new();
        world.insert_resource(crate::oblivion_menu::OblivionMenuState::default());
        let mut interventions = Vec::new();
        let mut mutated_sleep = false;
        let mut mutated_combat = false;
        let mut mutated_services = false;

        assert!(!maybe_diagnostic_mutate_if(
            false,
            &mut world,
            &mut interventions,
            "sleep",
            "grant_sleep_levelup_progress",
            |_| mutated_sleep = true,
        ));
        assert!(!maybe_diagnostic_mutate_if(
            false,
            &mut world,
            &mut interventions,
            "sword",
            "grant_and_equip_sword_shield",
            |_| mutated_combat = true,
        ));
        assert!(!maybe_diagnostic_mutate_if(
            false,
            &mut world,
            &mut interventions,
            "buy",
            "grant_service_prerequisites",
            |_| mutated_services = true,
        ));
        assert!(!maybe_diagnostic_mutate_if(
            false,
            &mut world,
            &mut interventions,
            "journal",
            "set_active_quest_override",
            |w| {
                w.resource_mut::<crate::oblivion_menu::OblivionMenuState>()
                    .active_quest = Some(FormId(0x0002_466E));
            },
        ));
        assert!(!mutated_sleep && !mutated_combat && !mutated_services);
        assert!(world
            .resource::<crate::oblivion_menu::OblivionMenuState>()
            .active_quest
            .is_none());
        assert!(interventions.is_empty());

        // Also exercise the live `combat::prepare`, `services::Items::prepare`, and `play::Actions::tick`
        // entry points in default mode: none may stamp interventions or mutate `active_quest`.
        combat::prepare(&mut world, "sword", &mut interventions);
        combat::prepare(&mut world, "draw", &mut interventions);
        let mut items = services::Items::default();
        items.prepare(&mut world, "buy", &mut interventions);
        items.prepare(&mut world, "weapon", &mut interventions);
        let mut actions = play::Actions::default();
        actions.tick(&mut world, "sleep", 1, &mut interventions, None);
        assert!(interventions.is_empty());

        // 2. Opt-in diagnostic mode (`enabled = true`): executes mutation AND stamps
        //    `probe_repaired: true` + `probe_interventions` so zero-bypass acceptance rejects it.
        assert!(maybe_diagnostic_mutate_if(
            true,
            &mut world,
            &mut interventions,
            "journal",
            "set_active_quest_override",
            |w| {
                w.resource_mut::<crate::oblivion_menu::OblivionMenuState>()
                    .active_quest = Some(FormId(0x0002_466E));
            },
        ));
        assert_eq!(
            world
                .resource::<crate::oblivion_menu::OblivionMenuState>()
                .active_quest,
            Some(FormId(0x0002_466E))
        );
        let mut fields = Map::new();
        stamp_probe_interventions(&interventions, &mut fields);
        assert_eq!(fields.get("probe_repaired"), Some(&json!(true)));
        assert_eq!(
            fields.get("probe_interventions"),
            Some(&json!(["journal:set_active_quest_override"]))
        );
    }

    #[test]
    fn loading_observation_stays_absent_until_observed_and_records_real_fields() {
        let mut obs = LoadingObservation::default();
        assert!(!obs.observed);
        obs.observed = true;
        obs.tip_chars = 42;
        obs.art_loaded = true;
        obs.clipped = false;
        assert_eq!(obs.tip_chars, 42);
        assert!(obs.art_loaded);
        assert!(!obs.clipped);
    }

    #[test]
    fn movement_baseline_resets_at_drive_tick_one_after_coc_teleport() {
        let mut app = App::new();
        app.insert_resource(Time::<()>::default())
            .insert_resource(nvf_play::player::Player {
                heading: 0.0,
                pitch: 0.0,
                eye_height: 120.0,
                feet: [10000.0, 10000.0, 0.0],
                body_eye: None,
                body_view: None,
                placed: None,
            })
            .insert_resource(ProbeRunner::new(ProofRequest {
                version: 1,
                run: "unit".into(),
                phase: "fnv".into(),
                steps: vec![ProofStep {
                    id: "walk".into(),
                    action: String::new(),
                    after: None,
                }],
            }))
            .add_systems(Update, step_probe_world);
        // Tick 1: Prepare samples pre-teleport feet [10000, 10000, 0].
        app.update();
        assert_eq!(
            app.world().resource::<ProbeRunner>().before.feet,
            Some([10000.0, 10000.0, 0.0])
        );
        // Simulate `coc` teleport during Settle.
        app.world_mut().resource_mut::<nvf_play::player::Player>().feet = [0.0, 0.0, 0.0];
        // Complete Settle(4) -> Drive tick 1.
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(
            app.world().resource::<ProbeRunner>().before.feet,
            Some([0.0, 0.0, 0.0]),
            "Drive tick 1 must re-baseline feet after coc teleport so walk_speed/speed_gain are accurate"
        );
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn proof_event_format_matches_suite_contract() {
        let mut fields = Map::new();
        fields.insert("game".into(), json!("FNV"));
        fields.insert("place".into(), json!("Goodsprings"));
        fields.insert("walked".into(), json!(true));
        fields.insert("activated".into(), json!(true));
        fields.insert("tes4_systems".into(), json!(0));

        let digest = sha256_hex(b"png-bytes");
        let line = format_proof_event(
            "20261220-abcde",
            4242,
            "goodsprings",
            17,
            "goodsprings.png",
            &digest,
            &fields,
        );
        assert!(line.starts_with("NVF_PROOF "));
        let parsed: Value = serde_json::from_str(line.strip_prefix("NVF_PROOF ").unwrap()).unwrap();
        assert_eq!(parsed["version"], 1);
        assert_eq!(parsed["run"], "20261220-abcde");
        assert_eq!(parsed["process"], 4242);
        assert_eq!(parsed["id"], "goodsprings");
        assert_eq!(parsed["frame"], 17);
        assert_eq!(parsed["file"], "goodsprings.png");
        assert_eq!(parsed["sha256"], digest);
        assert_eq!(parsed["tes4_systems"], 0);
    }

    #[test]
    fn six_state_digests_are_deterministic_and_sensitive_to_mutations() {
        use crate::test_fixtures::{base, item};
        use fnv_sim::forms::{ActorBase, BaseData, ItemKind};

        let mut forms = fnv_sim::forms::FormStore::default();
        forms.bases.insert(
            FormId::PLAYER_BASE,
            base(
                FormId::PLAYER_BASE.0,
                Some("Hero"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            ),
        );
        forms.bases.insert(
            FormId(0x0000_000F),
            base(0x0000_000F, Some("Gold"), item(ItemKind::Misc)),
        );
        let forms: &'static fnv_sim::forms::FormStore = Box::leak(Box::new(forms));
        let refs: &'static fnv_sim::refs::RefTable =
            Box::leak(Box::new(fnv_sim::refs::RefTable::default()));
        let mut world = World::new();
        world.insert_resource(crate::oblivion_magic::OblivionMagicRuntime::default());
        world.insert_resource(crate::oblivion_combat::OblivionCombatState::default());
        world.insert_resource(nvf_play::sim::SimState {
            forms,
            refs,
            world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
        });

        let d1 = compute_six_state_digests(&world);
        assert_eq!(d1.len(), 6);
        for k in ["magic", "world", "combat", "ai", "inventory", "quest"] {
            assert_eq!(d1[k].len(), 64, "digest for {k} must be 64 hex chars");
        }
        let d2 = compute_six_state_digests(&world);
        assert_eq!(d1, d2, "digests must be deterministic");

        // Mutate inventory & combat -> ONLY those group digests change.
        world
            .resource_mut::<nvf_play::sim::SimState>()
            .world
            .add_item(FormId::PLAYER_REF, FormId(0x0000_000F), 50)
            .unwrap();
        world
            .resource_mut::<crate::oblivion_combat::OblivionCombatState>()
            .skills
            .blade = 77;
        let d3 = compute_six_state_digests(&world);
        assert_ne!(d3["inventory"], d1["inventory"]);
        assert_ne!(d3["combat"], d1["combat"]);
        assert_eq!(d3["magic"], d1["magic"]);
    }

    #[test]
    fn script_proof_alias_parses_cleanly() {
        let parsed = nvf_play::script::parse_capture("4.5:proof npc_bow");
        assert_eq!(
            parsed,
            Some((4.5, nvf_play::script::Capture::Proof("npc_bow".to_string())))
        );
        assert_eq!(nvf_play::script::parse_capture("4.5:proof"), None);
    }

    #[test]
    fn hotkey_settle_decision_waits_retries_and_caps_cleanly() {
        assert_eq!(hotkey_settle_decision(true, true, 0), HotkeySettle::Proceed);
        assert_eq!(hotkey_settle_decision(false, false, 0), HotkeySettle::RetryOpen);
        assert_eq!(hotkey_settle_decision(true, false, 0), HotkeySettle::Wait);
        assert_eq!(
            hotkey_settle_decision(false, false, HOTKEY_SETTLE_MAX_RETRIES),
            HotkeySettle::Proceed
        );
    }

    #[test]
    fn stabilize_player_after_combat_clears_guard_aggro() {
        let mut world = World::new();
        let mut ai = crate::ai::OblivionAiSystemState::default();
        let guard = FormId(0x0001_C346);
        ai.player_bounty = 40;
        ai.pending_guard_arrests.push(guard);
        ai.resisting_guards.insert(guard);
        ai.guard_arrest_global_cooldown = 15.0;
        ai.npcs.insert(
            guard,
            crate::ai::OblivionNpcAiState {
                form_id: guard,
                is_guard: true,
                combat_target_player: true,
                provoked: true,
                combat_route_active: true,
                guard_arrest_cooldown: 10.0,
                ..Default::default()
            },
        );
        world.insert_resource(ai);

        stabilize_player_after_combat(&mut world);

        let ai = world.resource::<crate::ai::OblivionAiSystemState>();
        assert_eq!(ai.player_bounty, 0);
        assert!(ai.pending_guard_arrests.is_empty());
        assert!(ai.resisting_guards.is_empty());
        assert_eq!(ai.guard_arrest_global_cooldown, 0.0);
        let npc = &ai.npcs[&guard];
        assert!(!npc.combat_target_player);
        assert!(!npc.provoked);
        assert!(!npc.combat_route_active);
        assert_eq!(npc.guard_arrest_cooldown, 0.0);

        // Diagnostic repair is off by default and any recorded intervention stamps
        // probe_repaired so zero-bypass acceptance rejects repaired runs.
        assert!(!diagnostic_repair_enabled());
        let mut fields = Map::new();
        stamp_probe_interventions(&[], &mut fields);
        assert!(!fields.contains_key("probe_repaired"));
        stamp_probe_interventions(&["save:revive_blocked_save".into()], &mut fields);
        assert_eq!(fields.get("probe_repaired"), Some(&json!(true)));
        assert_eq!(
            fields.get("probe_interventions"),
            Some(&json!(["save:revive_blocked_save"]))
        );
    }

    #[test]
    fn default_mode_arrest_after_capture_and_timeout_leave_hostility_bounty_and_health_untouched() {
        assert!(!diagnostic_repair_enabled());
        let guard = FormId(0x0001_C346);
        let req = ProofRequest {
            version: 1,
            run: "r".into(),
            phase: "story".into(),
            steps: vec![ProofStep {
                id: "arrest".into(),
                action: String::new(),
                after: None,
            }],
        };

        for simulate_timeout in [false, true] {
            let mut world = World::new();
            let mut ai = crate::ai::OblivionAiSystemState::default();
            ai.player_bounty = 1000;
            ai.pending_guard_arrests.push(guard);
            ai.resisting_guards.insert(guard);
            ai.guard_arrest_global_cooldown = 12.0;
            ai.npcs.insert(
                guard,
                crate::ai::OblivionNpcAiState {
                    form_id: guard,
                    is_guard: true,
                    combat_target_player: true,
                    provoked: true,
                    combat_route_active: true,
                    guard_arrest_cooldown: 8.0,
                    ..Default::default()
                },
            );
            world.insert_resource(ai);

            let mut runner = ProbeRunner::new(req.clone());
            runner.stage = StepStage::AwaitScreenshot;
            if simulate_timeout {
                runner.screenshot_wait_frames = 240;
            } else if let Ok(mut slot) = runner.pending_receipt.lock() {
                *slot = Some(CapturedPngReceipt {
                    step_id: "arrest".into(),
                    file_name: "arrest.png".into(),
                    sha256: "0".repeat(64),
                });
            }
            world.insert_resource(runner);

            step_probe_world(&mut world);

            let ai = world.resource::<crate::ai::OblivionAiSystemState>();
            assert_eq!(ai.player_bounty, 1000, "default-mode arrest must not clear bounty");
            assert_eq!(ai.pending_guard_arrests, vec![guard]);
            assert!(ai.resisting_guards.contains(&guard));
            assert_eq!(ai.guard_arrest_global_cooldown, 12.0);
            let npc = &ai.npcs[&guard];
            assert!(npc.combat_target_player, "default-mode arrest must not clear guard hostility");
            assert!(npc.provoked);
            assert!(npc.combat_route_active);
            assert_eq!(npc.guard_arrest_cooldown, 8.0);
            assert!(world.resource::<ProbeRunner>().interventions.is_empty());
        }
    }
}

#[cfg(test)]
#[test]
fn probe_starts_on_first_uncovered_frame() {
    let mut world = World::new();
    world.insert_resource(ProbeRunner::new(ProofRequest {
        version: 1,
        run: String::new(),
        phase: String::new(),
        steps: Vec::new(),
    }));
    world.insert_resource(nvf_play::loading::Loading::starting_for_test(true));
    for _ in 0..40 {
        step_probe_world(&mut world);
    }
    assert_eq!(world.resource::<ProbeRunner>().frame, 0);
    assert!(!world.resource::<ProbeRunner>().announced_ready);
    world.remove_resource::<nvf_play::loading::Loading>();
    step_probe_world(&mut world);
    assert_eq!(world.resource::<ProbeRunner>().frame, 1);
}

#[cfg(test)]
fn test_chargen_pause(g: &mut fnv_game::Game<'_>) {
    use fnv_game::oblivion_chargen::OblivionMenuKind;
    use fnv_game::{actor_values::HEALTH, functions::actor_value};
    use nvf_play::chargen::{ChargenMenus, OblivionChargenMenu, OpenMenu};
    let mut game = fnv_game::Game::new(
        g.data,
        fnv_sim::World::new(g.world.forms, g.world.placed, default()),
        default(),
    );
    game.player.oblivion = Some(default());
    let mut app = App::new();
    #[derive(Resource, Default)]
    struct Attacks(Vec<fnv_game::combat::HitInfo>);
    let attacker = game
        .world
        .placed
        .refs
        .of_sig(b"ACRE")
        .iter()
        .copied()
        .find(|id| {
            game.world
                .placed
                .get(*id)
                .and_then(|r| game.world.forms.get(r.base))
                .is_some_and(|b| b.name.as_deref() == Some("Rat"))
        })
        .expect("installed rat");
    app.init_resource::<ChargenMenus>()
        .init_resource::<Attacks>()
        .configure_sets(
            Update,
            nvf_play::combat::CombatSteps.run_if(crate::world_unheld),
        )
        .add_systems(
            Update,
            (move |mut attacks: ResMut<Attacks>| {
                attacks.0.push(fnv_game::combat::HitInfo {
                    attacker: Some(attacker),
                    ..default()
                });
            })
            .in_set(nvf_play::combat::CombatSteps),
        );
    let frame = |app: &mut App, game: &mut fnv_game::Game<'_>| {
        app.update();
        for hit in app.world_mut().resource_mut::<Attacks>().0.drain(..) {
            game.hit(FormId::PLAYER_REF, 10000., hit);
        }
    };
    for kind in [
        OblivionMenuKind::ClassMenu,
        OblivionMenuKind::BirthsignMenu,
        OblivionMenuKind::RaceMenu,
    ] {
        app.world_mut().resource_mut::<ChargenMenus>().open =
            Some(OpenMenu::Oblivion(OblivionChargenMenu::open(kind, &game)));
        let before = actor_value(&mut game, FormId::PLAYER_REF, HEALTH).unwrap();
        frame(&mut app, &mut game);
        assert_eq!(
            actor_value(&mut game, FormId::PLAYER_REF, HEALTH).unwrap(),
            before
        );
        assert!(!game.is_dead(FormId::PLAYER_REF));
    }
    assert!(race_open(app.world()));
    let Some(OpenMenu::Oblivion(mut m)) =
        app.world_mut().resource_mut::<ChargenMenus>().open.take()
    else {
        unreachable!()
    };
    let race = m.races[m.selected_race].form_id;
    assert!(commit_race(&mut m, &mut game, None).unwrap());
    assert_eq!(game.actor_race(FormId::PLAYER_REF), Some(race));
    frame(&mut app, &mut game);
    assert!(game.is_dead(FormId::PLAYER_REF));
}

#[cfg(test)]
#[test]
fn close_all_menus_clears_every_blocking_menu() {
    let mut world = World::new();
    world.insert_resource(nvf_play::menu::ActiveMenu::default());
    world.insert_resource(
        crate::oblivion_menu::live_submenus::OblivionSubmenuOverlay::default(),
    );
    let opts = crate::oblivion_options::OblivionOptionsState { open: true, ..Default::default() };
    world.insert_resource(opts);
    world.insert_resource(nvf_play::pause::Page::Settings { selected: None });
    world.insert_resource(nvf_play::pause::PageRequest(Some(
        nvf_play::pause::Page::Settings { selected: None },
    )));
    world.insert_resource(nvf_play::pause::Paused(true));
    world.insert_resource(nvf_play::wait::WaitMenu::default());
    world.insert_resource(nvf_play::levelup::LevelUpMenu::default());
    world.insert_resource(nvf_play::lockpick::LockpickScreen::default());
    let mut chargen = nvf_play::chargen::ChargenMenus::default();
    chargen.answered = true;
    world.insert_resource(chargen);
    let mut main = nvf_play::main_menu::MainMenu::default();
    main.open = true;
    world.insert_resource(main);
    world.init_resource::<Messages<nvf_play::menu::MenuInput>>();
    world.insert_resource(NextState::Pending(nvf_play::PlayState::Menu));

    close_all_menus(&mut world);

    assert!(
        !world
            .resource::<crate::oblivion_options::OblivionOptionsState>()
            .open
    );
    assert!(!world.resource::<nvf_play::pause::Paused>().0);
    assert!(matches!(
        *world.resource::<nvf_play::pause::Page>(),
        nvf_play::pause::Page::Main
    ));
    assert!(world.resource::<nvf_play::pause::PageRequest>().0.is_none());
    assert!(!world.resource::<nvf_play::main_menu::MainMenu>().open);
    assert!(!world.resource::<nvf_play::chargen::ChargenMenus>().answered);
    assert!(world.resource::<nvf_play::menu::ActiveMenu>().0.is_none());
}

#[test]
fn t141_save_resolution_uses_save_config_or_tes4forever_home_only() {
    use std::ffi::OsStr;
    let base = std::env::temp_dir().join(format!("tes4_t141_home_test_{}", std::process::id()));
    let tmp_a = base.join("tes4_home");
    let tmp_b = base.join("legacy_nvf_home");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(tmp_a.join("saves")).unwrap();
    std::fs::create_dir_all(tmp_b.join("saves")).unwrap();
    let save_a = tmp_a.join("saves").join("t141.nvfsave");
    let save_b = tmp_b.join("saves").join("t141.nvfsave");
    std::fs::write(&save_a, b"tes4-save-bytes").unwrap();
    std::fs::write(&save_b, b"stale-nvf-save-bytes").unwrap();

    // Explicit SaveConfig::dir wins over any env var.
    let explicit = find_t141_save_sha256_in(Some(&tmp_a.join("saves")), Some(OsStr::new(&tmp_b)));
    assert_eq!(explicit, sha256_file(&save_a));

    // When SaveConfig::dir is absent, TES4FOREVER_HOME is used (never NVFOREVER_HOME).
    let env_only = find_t141_save_sha256_in(None, Some(tmp_a.as_os_str()));
    assert_eq!(env_only, sha256_file(&save_a));
    assert_ne!(env_only, sha256_file(&save_b));

    // Missing both returns None (never falls back to NVFOREVER_HOME).
    assert_eq!(find_t141_save_sha256_in(None, None), None);

    let _ = std::fs::remove_dir_all(&base);
}

/// Picks the heading with the greatest strictly positive uphill rise (`rise > 1.0` unit),
/// returning `None` if no probed direction leads uphill.
fn choose_uphill_heading(samples: &[(f32, f32)]) -> Option<f32> {
    samples
        .iter()
        .copied()
        .filter(|&(_, rise)| rise.is_finite() && rise > 1.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(angle, _)| angle)
}

#[test]
fn w6_drive_tick_one_resnapshots_before_for_wait_sleep_travel_and_movement() {
    for id in [
        "walk", "run", "jump", "stairs", "swim", "breath", "wall", "wait", "sleep", "travel",
    ] {
        assert!(should_resnapshot_before_on_drive_tick_one(id), "{id}");
    }
    for id in ["plaza", "water", "drop", "journal", "save", "reload"] {
        assert!(!should_resnapshot_before_on_drive_tick_one(id), "{id}");
    }
}

#[test]
fn w7_write_captured_png_rejects_tiny_minimized_captures_and_accepts_valid_sizes() {
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
    let dir = std::env::temp_dir().join(format!("tes4_w7_png_guard_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let make_img = |w: u32, h: u32| {
        let mut img = Image::new_fill(
            Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            &[12, 34, 56, 255],
            TextureFormat::Rgba8UnormSrgb,
            default(),
        );
        img.texture_descriptor.size.width = w;
        img.texture_descriptor.size.height = h;
        img
    };

    // 1x1 minimized placeholder and 63x64 sub-threshold images must be rejected with no file written.
    let p_1x1 = dir.join("tiny_1x1.png");
    assert_eq!(write_captured_png(&make_img(1, 1), &p_1x1), None);
    assert!(!p_1x1.exists(), "1x1 capture must not be written to disk");

    let p_63x64 = dir.join("tiny_63x64.png");
    assert_eq!(write_captured_png(&make_img(63, 64), &p_63x64), None);
    assert!(!p_63x64.exists(), "63x64 capture must not be written to disk");

    // 64x64 boundary and 1280x720 standard frame must succeed and write valid PNGs.
    let p_64 = dir.join("ok_64x64.png");
    let sha_64 = write_captured_png(&make_img(64, 64), &p_64);
    assert!(sha_64.is_some());
    assert_eq!(sha_64, sha256_file(&p_64));

    let p_hd = dir.join("ok_1280x720.png");
    let sha_hd = write_captured_png(&make_img(1280, 720), &p_hd);
    assert!(sha_hd.is_some());
    assert_eq!(sha_hd, sha256_file(&p_hd));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn w7_choose_uphill_heading_picks_steepest_positive_rise_and_rejects_downhill_only() {
    let crest = [(0.0, -4.0), (std::f32::consts::PI, 8.5), (1.57, 0.2)];
    assert_eq!(choose_uphill_heading(&crest), Some(std::f32::consts::PI));
    let flat_or_down = [(0.0, -4.0), (std::f32::consts::PI, 0.5), (1.57, f32::NAN)];
    assert_eq!(choose_uphill_heading(&flat_or_down), None);
}

#[test]
fn w9_generic_item_discovery_uses_signatures_and_handles_absent_records() {
    use crate::test_fixtures::{base, item};
    use fnv_sim::forms::{FormStore, ItemKind};

    let mut forms = FormStore::default();
    // Negative control: empty store returns None without panic or fabricated IDs.
    assert_eq!(discover_generic_item(&forms, *b"WEAP", |_| true), None);
    assert_eq!(discover_generic_item(&forms, *b"ARMO", |_| true), None);

    // Add a synthetic quest item (must be skipped) and a normal synthetic weapon.
    let quest_weap = FormId(0x0088_0001);
    let normal_weap = FormId(0x0088_0002);
    let mut qb = base(quest_weap.0, Some("Quest Blade"), item(ItemKind::Weapon));
    qb.sig = *b"WEAP";
    if let fnv_sim::forms::BaseData::Item(ref mut it) = qb.data {
        it.quest_item = true;
    }
    let mut nb = base(normal_weap.0, Some("Synth Iron Edge"), item(ItemKind::Weapon));
    nb.sig = *b"WEAP";
    forms.bases.insert(quest_weap, qb);
    forms.sigs.insert(quest_weap, *b"WEAP");
    forms.bases.insert(normal_weap, nb);
    forms.sigs.insert(normal_weap, *b"WEAP");
    assert_eq!(
        discover_generic_item(&forms, *b"WEAP", |_| true),
        Some(normal_weap)
    );
    // Absent record type still returns None.
    assert_eq!(discover_generic_item(&forms, *b"ARMO", |_| true), None);
}

#[test]
fn w9_wait_transitions_immediately_to_observe_when_menu_closes() {
    assert!(!should_transition_wait_to_observe(false, false));
    assert!(!should_transition_wait_to_observe(false, true));
    assert!(!should_transition_wait_to_observe(true, true));
    assert!(should_transition_wait_to_observe(true, false));
}

#[test]
fn w9_unchanged_state_groups_reports_exact_unmodified_digests() {
    let initial = BTreeMap::from([
        ("ai", "a1".to_string()),
        ("combat", "c1".to_string()),
        ("inventory", "i1".to_string()),
        ("magic", "m1".to_string()),
        ("quest", "q1".to_string()),
        ("world", "w1".to_string()),
    ]);
    let mut state = Map::new();
    state.insert("ai".into(), json!("a2"));
    state.insert("combat".into(), json!("c1"));
    state.insert("inventory".into(), json!("i2"));
    state.insert("magic".into(), json!("m2"));
    state.insert("quest".into(), json!("q2"));
    state.insert("world".into(), json!("w2"));
    assert_eq!(unchanged_state_groups(&initial, &state), vec!["combat"]);
}

#[test]
fn w9_display_confirm_and_opt_after_capture_preserve_main_menu_open() {
    let mut world = World::new();
    let mut main = nvf_play::main_menu::MainMenu::default();
    main.open = true;
    world.insert_resource(main);
    world.insert_resource(crate::oblivion_options::OblivionOptionsState::default());
    world.insert_resource(nvf_play::pause::Page::Settings { selected: None });
    let req = ProofRequest {
        version: 1,
        run: "w9".into(),
        phase: "story".into(),
        steps: vec![ProofStep {
            id: "display_confirm".into(),
            action: "display_confirm".into(),
            after: None,
        }],
    };
    let mut interventions = Vec::new();
    let next = after_capture(&mut world, &req, 0, &mut interventions);
    assert_eq!(next, StepStage::Prepare);
    assert!(
        world.resource::<nvf_play::main_menu::MainMenu>().open,
        "display_confirm finishing on title screen must preserve MainMenu.open=true"
    );
    assert!(
        interventions.is_empty(),
        "preserving MainMenu must not stamp probe_repaired"
    );
}

#[cfg(test)]
pub(super) fn minimal_tes4_script_state() -> nvf_play::script::ScriptState {
    let mut hpay = Vec::with_capacity(18);
    hpay.extend_from_slice(b"HEDR");
    hpay.extend_from_slice(&12u16.to_le_bytes());
    hpay.extend_from_slice(&1.0f32.to_le_bytes());
    hpay.extend_from_slice(&0i32.to_le_bytes());
    hpay.extend_from_slice(&0x800u32.to_le_bytes());
    let mut bytes = Vec::with_capacity(20 + hpay.len());
    bytes.extend_from_slice(b"TES4");
    bytes.extend_from_slice(&(hpay.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&hpay);
    let plugin = fnv_esm::Plugin::parse(&bytes, "SynthTest.esm".to_string())
        .expect("parse minimal synthetic TES4 plugin");
    let ss = nvf_play::script::ScriptState::over_plugins(&[plugin]);
    assert!(
        ss.rt.as_ref().is_some_and(|rt| rt.game.is_oblivion()),
        "synthetic TES4 ScriptState must expose a live Oblivion runtime"
    );
    ss
}

#[test]
fn w9_r2_cast_prepare_restores_skills_and_resources_between_consecutive_and_final_steps() {
    use crate::test_fixtures::base;
    use fnv_game::oblivion_rpg::{OblivionCharacterState, OblivionSkill};
    use fnv_sim::forms::{ActorBase, BaseData};

    let mut forms = fnv_sim::forms::FormStore::default();
    forms.bases.insert(
        FormId::PLAYER_BASE,
        base(
            FormId::PLAYER_BASE.0,
            Some("Hero"),
            BaseData::Actor(ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        ),
    );
    let forms: &'static fnv_sim::forms::FormStore = Box::leak(Box::new(forms));
    let refs: &'static fnv_sim::refs::RefTable =
        Box::leak(Box::new(fnv_sim::refs::RefTable::default()));

    let mut world = World::new();
    world.insert_resource(nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
    });
    let mut ss = minimal_tes4_script_state();
    {
        let rt = ss.rt.as_mut().expect("live TES4 runtime");
        let mut ch = OblivionCharacterState::default();
        ch.skills[OblivionSkill::Alteration.index()] = 12;
        ch.skills[OblivionSkill::Conjuration.index()] = 14;
        ch.magicka_bonus = 0.0;
        ch.magicka = 20.0;
        ch.max_health = 100.0;
        ch.health = 100.0;
        rt.game.player.oblivion = Some(ch);
    }
    world.insert_resource(ss);

    // Step 1 (`cast_Alteration`): snapshot & elevate Alteration + magicka.
    let mut snap = FixtureRestoreSnapshot::default();
    interactions::live(&mut world, |g| {
        let o = g.player.oblivion.as_mut().expect("player.oblivion");
        snap.record_skill(OblivionSkill::Alteration, o.skill(OblivionSkill::Alteration));
        o.skills[OblivionSkill::Alteration.index()] = 50;
        snap.record_magicka_bonus(o.magicka_bonus);
        o.magicka_bonus += 60.0;
        snap.record_magicka(o.magicka);
        o.magicka = 80.0;
    })
    .expect("live TES4 runtime for step 1");
    // Teardown between consecutive steps restores Alteration and magicka before Step 2.
    assert_eq!(restore_fixture_overrides(&mut world, &mut snap), Ok(true));
    assert!(snap.is_empty());
    interactions::live(&mut world, |g| {
        let o = g.player.oblivion.as_ref().unwrap();
        assert_eq!(o.skill(OblivionSkill::Alteration), 12);
        assert!((o.magicka_bonus - 0.0).abs() < 1e-4);
        assert!((o.magicka - 20.0).abs() < 1e-4);
    })
    .expect("live TES4 runtime after step 1 restore");

    // Step 2 (final `cast_Conjuration`): snapshot & elevate Conjuration + health, then restore on end.
    interactions::live(&mut world, |g| {
        let o = g.player.oblivion.as_mut().expect("player.oblivion");
        snap.record_skill(OblivionSkill::Conjuration, o.skill(OblivionSkill::Conjuration));
        o.skills[OblivionSkill::Conjuration.index()] = 75;
        snap.record_health(o.health);
        o.health = 50.0;
    })
    .expect("live TES4 runtime for step 2");
    assert_eq!(restore_fixture_overrides(&mut world, &mut snap), Ok(true));
    assert!(snap.is_empty());
    interactions::live(&mut world, |g| {
        let o = g.player.oblivion.as_ref().unwrap();
        assert_eq!(o.skill(OblivionSkill::Conjuration), 14);
        assert!((o.health - 100.0).abs() < 1e-4);
    })
    .expect("live TES4 runtime after step 2 restore");
}

#[test]
fn w9_r2_single_step_repair_expert_restores_armorer_on_final_step_completion() {
    use crate::test_fixtures::base;
    use fnv_game::oblivion_rpg::{OblivionCharacterState, OblivionSkill};
    use fnv_sim::forms::{ActorBase, BaseData};

    let mut forms = fnv_sim::forms::FormStore::default();
    forms.bases.insert(
        FormId::PLAYER_BASE,
        base(
            FormId::PLAYER_BASE.0,
            Some("Hero"),
            BaseData::Actor(ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        ),
    );
    let forms: &'static fnv_sim::forms::FormStore = Box::leak(Box::new(forms));
    let refs: &'static fnv_sim::refs::RefTable =
        Box::leak(Box::new(fnv_sim::refs::RefTable::default()));

    let mut world = World::new();
    world.insert_resource(nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
    });
    let mut ss = minimal_tes4_script_state();
    {
        let rt = ss.rt.as_mut().expect("live TES4 runtime");
        let mut ch = OblivionCharacterState::default();
        ch.skills[OblivionSkill::Armorer.index()] = 15;
        rt.game.player.oblivion = Some(ch);
    }
    world.insert_resource(ss);

    let mut runner = ProbeRunner::new(ProofRequest {
        version: 1,
        run: "w9_r2".into(),
        phase: "story".into(),
        steps: vec![ProofStep {
            id: "repair_expert".into(),
            action: "repair_expert".into(),
            after: None,
        }],
    });
    runner.fixture_restore.record_skill(OblivionSkill::Armorer, 15);
    interactions::live(&mut world, |g| {
        let o = g.player.oblivion.as_mut().expect("player.oblivion");
        o.skills[OblivionSkill::Armorer.index()] = 75;
    })
    .expect("live TES4 runtime for Armorer override");
    // Simulate probe reaching cursor == steps.len() (final step finished).
    runner.cursor = runner.request.steps.len();
    world.insert_resource(runner);
    step_probe_world(&mut world);

    interactions::live(&mut world, |g| {
        let o = g.player.oblivion.as_ref().unwrap();
        assert_eq!(
            o.skill(OblivionSkill::Armorer),
            15,
            "final repair_expert step must restore Armorer back to 15"
        );
    })
    .expect("live TES4 runtime after final repair_expert restore");
}

#[test]
fn w9_r2_sword_discovery_rejects_non_1h_weapon_and_records_unavailable_prerequisite() {
    use crate::test_fixtures::{base, item};
    use fnv_sim::forms::{ActorBase, BaseData, ItemKind};

    let mut forms = fnv_sim::forms::FormStore::default();
    forms.bases.insert(
        FormId::PLAYER_BASE,
        base(
            FormId::PLAYER_BASE.0,
            Some("Hero"),
            BaseData::Actor(ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        ),
    );
    let bow_id = FormId(0x0088_9001);
    forms.bases.insert(
        bow_id,
        base(bow_id.0, Some("Synth Hunting Bow"), item(ItemKind::Weapon)),
    );
    let forms: &'static fnv_sim::forms::FormStore = Box::leak(Box::new(forms));
    let refs: &'static fnv_sim::refs::RefTable =
        Box::leak(Box::new(fnv_sim::refs::RefTable::default()));

    let mut world = World::new();
    world.insert_resource(nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
    });
    let mut snap = FixtureRestoreSnapshot::default();
    let outcome = provision_step_prerequisites(&mut world, "sword", &mut snap);
    assert!(
        !outcome.provisioned,
        "sword provisioning without a qualifying 1H blade must NOT fall back to unrelated WEAP"
    );
    assert!(
        outcome
            .errors
            .iter()
            .any(|e| e.contains("unavailable_prerequisite") && e.contains("1H blade")),
        "expected unavailable_prerequisite diagnostic, got {:?}",
        outcome.errors
    );
}

#[test]
fn w9_r2_failed_fixture_mutation_does_not_mark_provisioned_and_records_error() {
    use crate::test_fixtures::base;
    use fnv_sim::forms::{ActorBase, BaseData};

    let mut forms = fnv_sim::forms::FormStore::default();
    forms.bases.insert(
        FormId::PLAYER_BASE,
        base(
            FormId::PLAYER_BASE.0,
            Some("Hero"),
            BaseData::Actor(ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        ),
    );
    let forms: &'static fnv_sim::forms::FormStore = Box::leak(Box::new(forms));
    let refs: &'static fnv_sim::refs::RefTable =
        Box::leak(Box::new(fnv_sim::refs::RefTable::default()));

    let mut world = World::new();
    world.insert_resource(nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
    });
    let ss = minimal_tes4_script_state();
    world.insert_resource(ss);

    // Negative control: adding an unregistered/invalid item FormId fails add_item,
    // returns false (does NOT mark provisioned), and appends a clear diagnostic error.
    let mut errors = Vec::new();
    let ok = interactions::live(&mut world, |g| {
        add_and_verify_item(
            g,
            FormId::PLAYER_REF,
            FormId(0x00DE_AD01),
            1,
            "lock",
            &mut errors,
        )
    })
    .expect("live TES4 runtime for failed mutation test");
    assert!(!ok, "failed add_item must NOT report provisioned=true");
    assert!(
        !errors.is_empty(),
        "failed add_item must record a diagnostic error"
    );
}

#[test]
fn w9_r3_restore_fixture_overrides_preserves_snapshot_on_missing_runtime_and_retries_cleanly() {
    use crate::test_fixtures::base;
    use fnv_game::oblivion_rpg::{OblivionCharacterState, OblivionSkill};
    use fnv_sim::forms::{ActorBase, BaseData};

    let mut snap = FixtureRestoreSnapshot::default();
    snap.record_skill(OblivionSkill::Armorer, 18);
    snap.record_skill(OblivionSkill::Alteration, 11);
    snap.record_magicka_bonus(5.0);
    snap.record_magicka(22.0);
    snap.record_health(95.0);

    // (1) Missing ScriptState/SimState: must return Err AND keep snapshot intact for retry.
    let mut world = World::new();
    assert!(
        restore_fixture_overrides(&mut world, &mut snap).is_err(),
        "missing ScriptState/SimState must return Err"
    );
    assert!(
        !snap.is_empty(),
        "failed restore must NOT discard snapshot before live write succeeds"
    );

    // (2) Runtime present but player.oblivion is None: must return Err AND keep snapshot intact.
    let mut forms = fnv_sim::forms::FormStore::default();
    forms.bases.insert(
        FormId::PLAYER_BASE,
        base(
            FormId::PLAYER_BASE.0,
            Some("Hero"),
            BaseData::Actor(ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        ),
    );
    let forms: &'static fnv_sim::forms::FormStore = Box::leak(Box::new(forms));
    let refs: &'static fnv_sim::refs::RefTable =
        Box::leak(Box::new(fnv_sim::refs::RefTable::default()));
    world.insert_resource(nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
    });
    let mut ss = minimal_tes4_script_state();
    ss.rt.as_mut().expect("live TES4 runtime").game.player.oblivion = None;
    world.insert_resource(ss);
    assert_eq!(
        restore_fixture_overrides(&mut world, &mut snap),
        Err("player.oblivion unavailable during fixture restore"),
        "missing player.oblivion must return specific Err"
    );
    assert!(
        !snap.is_empty(),
        "snapshot must stay intact when player.oblivion is None"
    );

    // (3) Once player.oblivion is available, retry succeeds, restores every field, and clears snap.
    interactions::live(&mut world, |g| {
        let mut ch = OblivionCharacterState::default();
        ch.skills[OblivionSkill::Armorer.index()] = 75;
        ch.skills[OblivionSkill::Alteration.index()] = 50;
        ch.magicka_bonus = 65.0;
        ch.magicka = 90.0;
        ch.health = 40.0;
        g.player.oblivion = Some(ch);
    })
    .expect("live TES4 runtime to install player.oblivion");
    assert_eq!(restore_fixture_overrides(&mut world, &mut snap), Ok(true));
    assert!(snap.is_empty(), "snapshot must clear after confirmed live restore");
    interactions::live(&mut world, |g| {
        let o = g.player.oblivion.as_ref().unwrap();
        assert_eq!(o.skill(OblivionSkill::Armorer), 18);
        assert_eq!(o.skill(OblivionSkill::Alteration), 11);
        assert!((o.magicka_bonus - 5.0).abs() < 1e-4);
        assert!((o.magicka - 22.0).abs() < 1e-4);
        assert!((o.health - 95.0).abs() < 1e-4);
    })
    .expect("live TES4 runtime to verify restored fields");
    // Subsequent call on empty snapshot is a clean no-op Ok(false).
    assert_eq!(restore_fixture_overrides(&mut world, &mut snap), Ok(false));
}

#[cfg(test)]
#[test]
fn w10_set_condition_and_verify_handles_non_default_extra_after_expert_repair() {
    use crate::test_fixtures::{base, item};
    use fnv_sim::forms::{ActorBase, BaseData, FormStore, ItemKind};
    use fnv_sim::refs::RefTable;

    let sword = FormId(0x0010_C00C);
    let absent = FormId(0x0010_DEAD);
    let mut forms = FormStore::default();
    forms.bases.insert(
        FormId::PLAYER_BASE,
        base(
            FormId::PLAYER_BASE.0,
            Some("Hero"),
            BaseData::Actor(ActorBase {
                entries: Vec::new(),
                attributes: None,
            }),
        ),
    );
    let mut sword_form = base(sword.0, Some("SynthBlade"), item(ItemKind::Weapon));
    sword_form.sig = *b"WEAP";
    forms.bases.insert(sword, sword_form);
    let mut absent_form = base(absent.0, Some("SynthAbsent"), item(ItemKind::Weapon));
    absent_form.sig = *b"WEAP";
    forms.bases.insert(absent, absent_form);
    let forms: &'static FormStore = Box::leak(Box::new(forms));
    let refs: &'static RefTable = Box::leak(Box::new(RefTable::default()));

    let mut world = World::new();
    world.insert_resource(nvf_play::sim::SimState {
        forms,
        refs,
        world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
    });
    world.insert_resource(minimal_tes4_script_state());

    interactions::live(&mut world, |g| {
        let player = FormId::PLAYER_REF;
        g.world
            .add_item(player, sword, 1)
            .expect("add synth blade");
        // Simulate `repair_expert` raising condition to 1.25 (non-default Extra key).
        assert!(
            g.world
                .inventory_mut(player)
                .expect("player inv")
                .set_condition_one(sword, default(), 1.25),
            "initial over-repair to 1.25 must succeed"
        );

        // Positive control: `set_condition_and_verify` locates the existing non-default
        // Extra { condition: Some(1.25) } and updates it to 0.50 cleanly.
        let mut errors = Vec::new();
        assert!(
            set_condition_and_verify(g, player, sword, 0.50, "repair", &mut errors),
            "non-default Extra (1.25 -> 0.50) must succeed; errors={errors:?}"
        );
        assert!(errors.is_empty(), "expected zero errors, got {errors:?}");
        let cond = g
            .world
            .peek(player)
            .and_then(|p| p.inventory.as_ref())
            .and_then(|inv| inv.groups().find(|&(k, _, c)| k == sword && c > 0))
            .and_then(|(_, ex, _)| ex.condition)
            .expect("updated condition present");
        assert!((cond - 0.50).abs() <= 0.02, "expected ~0.50, got {cond}");

        // Negative control: absent item fails closed and records an explicit diagnostic.
        let mut neg_errors = Vec::new();
        assert!(
            !set_condition_and_verify(g, player, absent, 0.50, "repair", &mut neg_errors),
            "absent item must return false"
        );
        assert!(
            !neg_errors.is_empty(),
            "absent item failure must record an explicit diagnostic error"
        );
    })
    .expect("live TES4 runtime");
}

#[test]
fn w9_r4_failed_restore_blocks_next_prepare_until_runtime_returns_and_bounds_persistent_failure() {
    use crate::test_fixtures::base;
    use fnv_game::oblivion_rpg::{OblivionCharacterState, OblivionSkill};
    use fnv_sim::forms::{ActorBase, BaseData};

    let make_world = || {
        let mut forms = fnv_sim::forms::FormStore::default();
        forms.bases.insert(
            FormId::PLAYER_BASE,
            base(
                FormId::PLAYER_BASE.0,
                Some("Hero"),
                BaseData::Actor(ActorBase {
                    entries: Vec::new(),
                    attributes: None,
                }),
            ),
        );
        let forms: &'static fnv_sim::forms::FormStore = Box::leak(Box::new(forms));
        let refs: &'static fnv_sim::refs::RefTable =
            Box::leak(Box::new(fnv_sim::refs::RefTable::default()));
        let mut world = World::new();
        world.init_resource::<nvf_play::console::ConsoleAid>();
        world.insert_resource(nvf_play::sim::SimState {
            forms,
            refs,
            world: fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default()),
        });
        world
    };

    // (1) Two-step runner: Step 0 (`repair_expert`) ended with pending Armorer restore (15 -> 75),
    //     cursor is at Step 1 (`walk`) in Prepare, and ScriptState is temporarily missing.
    //     Prepare must NOT advance to Drive or start Step 1 until ScriptState returns and restores 15.
    let mut world = make_world();
    let mut runner = ProbeRunner::new(ProofRequest {
        version: 1,
        run: "w9_r4".into(),
        phase: "story".into(),
        steps: vec![
            ProofStep {
                id: "repair_expert".into(),
                action: "repair_expert".into(),
                after: None,
            },
            ProofStep {
                id: "walk".into(),
                action: "walk".into(),
                after: None,
            },
        ],
    });
    runner.cursor = 1;
    runner.stage = StepStage::Prepare;
    runner.fixture_restore.record_skill(OblivionSkill::Armorer, 15);
    world.insert_resource(runner);

    for attempt in 1..=3u16 {
        step_probe_world(&mut world);
        let r = world.resource::<ProbeRunner>();
        assert_eq!(r.cursor, 1, "blocked Prepare must stay on step 1");
        assert_eq!(
            r.stage,
            StepStage::Prepare,
            "failed restore must prevent step 1 from leaving Prepare"
        );
        assert_eq!(r.restore_retry_frames, attempt);
        assert!(!r.fixture_restore.is_empty());
        assert!(r.restore_failed_fatal.is_none());
    }

    // Re-insert live TES4 ScriptState with polluted Armorer=75: next tick restores 15 and only then starts step 1.
    let mut ss = minimal_tes4_script_state();
    {
        let mut ch = OblivionCharacterState::default();
        ch.skills[OblivionSkill::Armorer.index()] = 75;
        ss.rt.as_mut().expect("live TES4 runtime").game.player.oblivion = Some(ch);
    }
    world.insert_resource(ss);
    step_probe_world(&mut world);
    {
        let r = world.resource::<ProbeRunner>();
        assert!(r.fixture_restore.is_empty(), "snapshot must clear once restored");
        assert_eq!(r.restore_retry_frames, 0);
        assert!(r.restore_failed_fatal.is_none());
        assert_ne!(
            r.stage,
            StepStage::Prepare,
            "step 1 must proceed out of Prepare only after restore succeeds"
        );
    }
    interactions::live(&mut world, |g| {
        assert_eq!(
            g.player.oblivion.as_ref().unwrap().skill(OblivionSkill::Armorer),
            15,
            "Armorer must be restored to 15 before step 1 begins"
        );
    })
    .expect("live TES4 runtime after restore");

    // (2) Persistent failure across MAX_FIXTURE_RESTORE_RETRIES frames terminates unsuccessfully
    //     without ever advancing step 1 into Drive.
    let mut bad_world = make_world();
    let mut bad_runner = ProbeRunner::new(ProofRequest {
        version: 1,
        run: "w9_r4_bound".into(),
        phase: "story".into(),
        steps: vec![
            ProofStep {
                id: "repair_expert".into(),
                action: "repair_expert".into(),
                after: None,
            },
            ProofStep {
                id: "walk".into(),
                action: "walk".into(),
                after: None,
            },
        ],
    });
    bad_runner.cursor = 1;
    bad_runner.stage = StepStage::Prepare;
    bad_runner.fixture_restore.record_skill(OblivionSkill::Armorer, 15);
    bad_world.insert_resource(bad_runner);
    for _ in 0..MAX_FIXTURE_RESTORE_RETRIES {
        step_probe_world(&mut bad_world);
    }
    let r = bad_world.resource::<ProbeRunner>();
    assert!(
        r.restore_failed_fatal.is_some(),
        "persistent restore failure must terminate with explicit fatal error"
    );
    assert_eq!(
        r.cursor,
        r.request.steps.len(),
        "fatal restore failure must end the probe without running step 1"
    );
    assert_eq!(
        r.stage,
        StepStage::Prepare,
        "step 1 must never enter Drive under persistent restore failure"
    );
}
