//! Audited, opt-in movement supervisor for pilot-only assisted and strict runs.
//!
//! Operates strictly on generic navigation spaces, poses, safety predicates,
//! and per-leg/per-route budgets. Contains zero content-specific branches.
use fnv_nav::{Place, Space};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

/// Opt-in, pilot-only movement policy (`--pilot-navigation-policy assisted|strict`).
/// `None` at CLI/Pilot level retains legacy behavior unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PilotNavigationPolicy {
    Assisted,
    Strict,
}

impl PilotNavigationPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assisted => "assisted",
            Self::Strict => "strict",
        }
    }

    pub fn allows_assistance(self) -> bool {
        matches!(self, Self::Assisted)
    }

    pub fn prohibits_legacy_bypasses(self) -> bool {
        true
    }
}

pub fn parse_cli_navigation_policy(raw: &str) -> Result<PilotNavigationPolicy, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "assisted" => Ok(PilotNavigationPolicy::Assisted),
        "strict" => Ok(PilotNavigationPolicy::Strict),
        other => Err(format!(
            "unknown --pilot-navigation-policy {other:?}: expected 'assisted' or 'strict'"
        )),
    }
}

/// Resolve the effective TES4-only navigation policy. Non-TES4 (FNV / sibling) games
/// always evaluate to `None` so `--pilot-navigation-policy` never alters sibling-game pilots.
pub fn effective_tes4_navigation_policy(
    is_oblivion: bool,
    requested: Option<PilotNavigationPolicy>,
) -> Option<PilotNavigationPolicy> {
    if is_oblivion { requested } else { None }
}

/// Opening-hours locked-door wait recovery is gated strictly to TES4 runs with an active
/// navigation policy; omitted-policy (`None`) and sibling-game runs preserve the original
/// door-blacklist fallback unchanged.
pub fn opening_hours_wait_allowed(
    is_oblivion: bool,
    policy: Option<PilotNavigationPolicy>,
) -> bool {
    is_oblivion && policy.is_some()
}

/// Redirecting a bounded interior `SearchLimited` failure toward an exterior exit for
/// outdoor fast travel requires TES4, an active navigation policy, and `--pilot-fast-travel`;
/// omitted-policy (`None`) runs preserve the original `Walked::No` failure unchanged.
pub fn exterior_exit_redirect_allowed(
    is_oblivion: bool,
    policy: Option<PilotNavigationPolicy>,
    fast_travel_enabled: bool,
) -> bool {
    is_oblivion && policy.is_some() && fast_travel_enabled
}

/// Configurable pilot assistance defaults measured in game units.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AssistanceConfig {
    pub stall_seconds: f64,
    pub stall_min_progress: f32,
    pub min_physical_recoveries: u8,
    pub return_to_support_max_dist: f32,
    pub return_to_support_per_leg: u8,
    pub short_recovery_max_step: f32,
    pub short_recovery_per_leg: u8,
    pub short_recovery_max_leg_dist: f32,
    pub long_cut_min_route_len: f32,
    pub long_cut_preserve_tail: f32,
    pub long_cut_per_request: u8,
    pub route_max_short_relocations: u16,
    pub route_max_exterior_cuts: u16,
    pub max_layer_delta_z: f32,
}

impl Default for AssistanceConfig {
    fn default() -> Self {
        Self {
            stall_seconds: 4.0,
            stall_min_progress: 24.0,
            min_physical_recoveries: 2,
            return_to_support_max_dist: 256.0,
            return_to_support_per_leg: 1,
            short_recovery_max_step: 200.0,
            short_recovery_per_leg: 3,
            short_recovery_max_leg_dist: 600.0,
            long_cut_min_route_len: 12_000.0,
            long_cut_preserve_tail: 3_000.0,
            long_cut_per_request: 1,
            route_max_short_relocations: 12,
            route_max_exterior_cuts: 3,
            max_layer_delta_z: 96.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterventionKind {
    ReturnToSupport,
    ShortForwardRecovery,
    LocalMeshGap,
    LongExteriorShortcut,
    TravelCut,
    ApproachRelocation,
    StanceRetry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalReason {
    StrictPolicyProhibitsRelocation,
    ProhibitedBypass,
    InCombatOrPursuit,
    CriminalInteraction,
    ForcedMovementLocked,
    ActiveDialogue,
    ActiveMenu,
    RequiredEscortOrFollower,
    DangerousSwimOrHazard,
    TimedChallenge,
    InsufficientPhysicalRecoveries,
    LegBudgetExhausted,
    RouteBudgetExhausted,
    CrossSpaceForbidden,
    DoorOrBoundaryProtected,
    LayerMismatch,
    GeometryUnloadedOrStale,
    UnsupportedOrUnsafeLanding,
    DistanceOutOfBounds,
    UnvalidatedCorridor,
    InvalidPostCommitLanding,
    MissingInterventionLog,
    SafetyEvidenceUnavailable,
}

/// Snapshot of runtime safety predicates evaluated before every assisted placement.
#[derive(Debug, Clone, Copy, Default)]
pub struct SafetyContext {
    pub safety_evidence_complete: bool,
    pub in_combat: bool,
    pub in_pursuit: bool,
    pub criminal_interaction: bool,
    pub movement_locked: bool,
    pub active_dialogue: bool,
    pub in_menu: bool,
    pub active_escort_or_follower: bool,
    pub dangerous_water_or_hazard: bool,
    pub timed_challenge: bool,
    pub crosses_door_or_portal: bool,
    pub crosses_protected_boundary: bool,
    pub crosses_final_interaction_stance: bool,
    pub geometry_loaded: bool,
    pub geometry_revision_matches: bool,
    pub sweep_and_landing_safe: bool,
    pub corridor_previously_validated: bool,
    pub game_travel_refused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterventionIntent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obstacle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_revision: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_validation: Option<Value>,
    pub id: u64,
    pub step: usize,
    pub leg: usize,
    pub op: String,
    pub kind: InterventionKind,
    pub cause: String,
    pub elapsed_secs: f64,
    pub from_space: String,
    pub from_pos: [f32; 3],
    pub to_space: String,
    pub to_pos: [f32; 3],
    pub distance_skipped: f32,
    pub geometry_revision: u64,
    pub pre_health: Option<f32>,
    pub budget_snapshot: Value,
    pub witnesses: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitOutcome {
    PendingVerification,
    Committed,
    Invalidated,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterventionReceipt {
    pub intent: InterventionIntent,
    pub outcome: CommitOutcome,
    pub actual_after_space: Option<String>,
    pub actual_after_pos: Option<[f32; 3]>,
    pub actual_after_health: Option<f32>,
    pub grounded_after: Option<bool>,
    pub invalidation_reason: Option<String>,
    pub first_subsequent_interaction: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MovementDefect {
    pub step: usize,
    pub leg: usize,
    pub op: String,
    pub cause: String,
    pub classification: String,
    pub space: String,
    pub coordinates: [f32; 3],
    pub last_valid_stance: Option<[f32; 3]>,
    pub distance_skipped: f32,
    pub recovered: bool,
    pub intervention_id: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyRefusal {
    pub step: usize,
    pub leg: usize,
    pub op: String,
    pub reason: RefusalReason,
    pub detail: String,
}

/// Serializable snapshot of per-leg and per-route assistance budgets across save/reload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetCheckpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_two: Option<(u64, Vec<super::rev2::Landing>)>,
    pub ancestry_key: String,
    pub parent_save_digest: String,
    pub child_save_digest: Option<String>,
    pub saved_at_step: usize,
    pub save_generation: u64,
    pub prepared_state: bool,
    pub current_step: Option<usize>,
    pub current_leg: Option<usize>,
    pub physical_recoveries: u8,
    pub return_to_support_this_leg: u8,
    pub short_recoveries_this_leg: u8,
    pub short_dist_bits: u32,
    pub long_cuts_this_request: u8,
    pub route_short_relocations: u16,
    pub route_exterior_cuts: u16,
    pub unlogged_put_attempts: u64,
    pub any_invalidated: bool,
}

/// Sidecar lineage provenance written beside every pilot-generated save file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveProvenance {
    pub save_sha256: String,
    pub parent_save_sha256: String,
    pub policy: String,
    pub prepared_state: bool,
    pub ancestor_assisted: bool,
    pub interventions_count: usize,
    pub campaign_certification_eligible: bool,
}

/// Returns `<save_path>.provenance.json` without stripping existing extensions.
pub fn provenance_sidecar_path(save_path: &std::path::Path) -> PathBuf {
    let mut os = save_path.as_os_str().to_os_string();
    os.push(".provenance.json");
    PathBuf::from(os)
}

pub struct MovementSupervisor {
    pub(super) rev2: Option<super::rev2::State>,
    policy: Option<PilotNavigationPolicy>,
    config: AssistanceConfig,
    log_path: Option<PathBuf>,
    ancestry_key: String,
    save_generation: u64,
    prepared_state: bool,
    prepared_entries_applied: usize,
    ancestor_assisted: bool,
    ancestor_ineligible: bool,
    lineage_verified: bool,
    next_id: u64,
    current_step: Option<usize>,
    current_leg: Option<usize>,
    physical_recoveries: u8,
    return_to_support_this_leg: u8,
    short_recoveries_this_leg: u8,
    short_dist_this_leg: f32,
    long_cuts_this_request: u8,
    route_short_relocations: u16,
    route_exterior_cuts: u16,
    wait_seconds: f64,
    move_seconds: f64,
    last_valid_support: Option<(Place, u64)>,
    pending_receipt_idx: Option<usize>,
    unlogged_put_attempts: u64,
    any_invalidated: bool,
    receipts: Vec<InterventionReceipt>,
    defects: Vec<MovementDefect>,
    refusals: Vec<PolicyRefusal>,
}

const VERIFY_MAX_HORIZ_DRIFT: f32 = 96.0;
const VERIFY_MAX_HEALTH_DROP: f32 = 1.0;

pub(super) fn space_label(space: Space) -> String {
    match space {
        Space::World(id) => format!("world:{id:08X}"),
        Space::Interior(id) => format!("interior:{id:08X}"),
    }
}

fn witness_target_ref(witnesses: &Value) -> Option<u32> {
    witnesses
        .get("target_ref")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
}

fn finite_pos(pos: [f32; 3]) -> bool {
    pos.iter().all(|v| v.is_finite())
}

fn horiz_dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn dist_3d(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Pure-Rust FIPS 180-4 / RFC 6234 SHA-256 returning lowercase hex.
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
        0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
        0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
        0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
        0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
        0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
        0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
        0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() + 8) % 64 != 0 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (slot, word_bytes) in w[..16].iter_mut().zip(chunk.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*word_bytes);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for (&k_i, &w_i) in K.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(k_i).wrapping_add(w_i);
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

/// Computes a collision-resistant SHA-256 ancestry key binding route identity,
/// canonical action chain content, parent save digest, navigation policy, and config.
pub fn compute_route_ancestry_key(
    chain_name: &str,
    canonical_chain_json: &str,
    parent_save_digest: &str,
    policy: Option<PilotNavigationPolicy>,
    config: &AssistanceConfig,
) -> String {
    let payload = json!({
        "chain_name": chain_name,
        "canonical_chain_sha256": sha256_hex(canonical_chain_json.as_bytes()),
        "parent_save_digest": parent_save_digest,
        "policy": policy.map(PilotNavigationPolicy::as_str),
        "config": config,
    });
    let bytes = serde_json::to_vec(&payload).unwrap_or_default();
    sha256_hex(&bytes)
}

/// Returns every exterior 4096-unit cell `(gx, gy)` conservatively overlapped by
/// the segment `from..=to` inflated horizontally by `radius.max(0.0)`.
pub fn swept_exterior_cells(from: [f32; 2], to: [f32; 2], radius: f32) -> Vec<(i32, i32)> {
    const CELL_SIZE: f32 = 4096.0;
    if !from[0].is_finite() || !from[1].is_finite() || !to[0].is_finite() || !to[1].is_finite() {
        return Vec::new();
    }
    let r = if radius.is_finite() { radius.max(0.0) } else { 0.0 };
    let min_x = from[0].min(to[0]) - r;
    let max_x = from[0].max(to[0]) + r;
    let min_y = from[1].min(to[1]) - r;
    let max_y = from[1].max(to[1]) + r;
    let gx0 = (min_x / CELL_SIZE).floor() as i32;
    let gx1 = (max_x / CELL_SIZE).floor() as i32;
    let gy0 = (min_y / CELL_SIZE).floor() as i32;
    let gy1 = (max_y / CELL_SIZE).floor() as i32;
    let mut cells = Vec::new();
    for gx in gx0..=gx1 {
        for gy in gy0..=gy1 {
            cells.push((gx, gy));
        }
    }
    cells
}

/// Conservative continuous sweep test for a moving actor capsule against a placed
/// `TriggerShape` (box or sphere, arbitrary rotation and scale).
pub fn swept_trigger_intersects(
    shape: &nvf_play::script_events::TriggerShape,
    from: [f32; 3],
    to: [f32; 3],
    radius: f32,
    height: f32,
) -> bool {
    let r = radius.max(0.0);
    let h = height.max(0.0);
    let h_half = h * 0.5;
    let s = if shape.scale > 0.0 { shape.scale } else { 1.0 };
    let pad = r.hypot(h_half) / s;
    let kind = match shape.kind {
        nvf_play::script_events::TriggerKind::Box { half_extents } => {
            nvf_play::script_events::TriggerKind::Box {
                half_extents: [
                    half_extents[0] + pad,
                    half_extents[1] + pad,
                    half_extents[2] + pad,
                ],
            }
        }
        nvf_play::script_events::TriggerKind::Sphere { radius: sr } => {
            nvf_play::script_events::TriggerKind::Sphere { radius: sr + pad }
        }
    };
    let inflated = nvf_play::script_events::TriggerShape {
        pos: shape.pos,
        rot: shape.rot,
        scale: shape.scale,
        kind,
    };
    let from_mid = [from[0], from[1], from[2] + h_half];
    let to_mid = [to[0], to[1], to[2] + h_half];
    inflated.crossed_by(from_mid, to_mid)
}

/// Confirms a player-attributed hit strictly from monotonic hit serials.
#[allow(clippy::too_many_arguments)]
pub fn player_hit_confirmed(
    pre_player_hit_serial: u64,
    cur_player_hit_serial: u64,
    pre_obj_hits: u32,
    cur_obj_hits: u32,
    is_actor: bool,
    pre_health: f32,
    cur_health: f32,
    target_dead: bool,
) -> Option<(f32, bool)> {
    if is_actor {
        (cur_player_hit_serial > pre_player_hit_serial)
            .then(|| ((pre_health - cur_health).max(0.0), target_dead))
    } else {
        (cur_obj_hits > pre_obj_hits).then_some((0.0, false))
    }
}

fn persist_jsonl_line(log_path: Option<&PathBuf>, payload: &Value) -> Result<(), String> {
    let Some(path) = log_path else {
        return Err("durable intervention log path is required for assisted placement".into());
    };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create intervention log dir: {e}"))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("failed to open intervention log: {e}"))?;
    let line = serde_json::to_string(payload)
        .map_err(|e| format!("failed to serialize intervention log line: {e}"))?;
    writeln!(file, "{line}").map_err(|e| format!("failed to write intervention log line: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("failed to sync intervention log: {e}"))?;
    Ok(())
}

impl MovementSupervisor {
    pub fn new(
        policy: Option<PilotNavigationPolicy>,
        config: AssistanceConfig,
        log_path: Option<PathBuf>,
    ) -> Self {
        Self {
            rev2: None,
            policy,
            config,
            log_path,
            ancestry_key: String::new(),
            save_generation: 0,
            prepared_state: false,
            prepared_entries_applied: 0,
            ancestor_assisted: false,
            ancestor_ineligible: false,
            lineage_verified: true,
            next_id: 1,
            current_step: None,
            current_leg: None,
            physical_recoveries: 0,
            return_to_support_this_leg: 0,
            short_recoveries_this_leg: 0,
            short_dist_this_leg: 0.0,
            long_cuts_this_request: 0,
            route_short_relocations: 0,
            route_exterior_cuts: 0,
            wait_seconds: 0.0,
            move_seconds: 0.0,
            last_valid_support: None,
            pending_receipt_idx: None,
            unlogged_put_attempts: 0,
            any_invalidated: false,
            receipts: Vec::new(),
            defects: Vec::new(),
            refusals: Vec::new(),
        }
    }

    pub fn policy(&self) -> Option<PilotNavigationPolicy> {
        self.policy
    }

    pub fn enable_rev2(&mut self, tes4: bool) {
        if tes4 && self.is_assisted() && self.rev2.is_none() {
            let mut state = super::rev2::State::default();
            state.tuning.stall_seconds = self.config.stall_seconds;
            state.tuning.stall_min_progress = self.config.stall_min_progress;
            self.rev2 = Some(state);
        }
    }

    pub fn rev2_enabled(&self) -> bool {
        self.rev2.is_some() && self.is_assisted()
    }

    pub fn config(&self) -> &AssistanceConfig {
        &self.config
    }

    pub fn is_active(&self) -> bool {
        self.policy.is_some()
    }

    pub fn is_strict(&self) -> bool {
        self.policy == Some(PilotNavigationPolicy::Strict)
    }

    pub fn is_assisted(&self) -> bool {
        self.policy == Some(PilotNavigationPolicy::Assisted)
    }

    pub fn mark_prepared_state(&mut self, applied_entries: usize) {
        self.prepared_state = true;
        self.prepared_entries_applied = self.prepared_entries_applied.saturating_add(applied_entries);
    }

    pub fn is_prepared(&self) -> bool {
        self.prepared_state
    }

    pub fn campaign_certification_eligible(&self) -> bool {
        self.policy == Some(PilotNavigationPolicy::Strict)
            && !self.prepared_state
            && !self.ancestor_assisted
            && !self.ancestor_ineligible
            && self.lineage_verified
            && self.receipts.is_empty()
            && self.unlogged_put_attempts == 0
            && !self.any_invalidated
            && self.route_short_relocations == 0
            && self.route_exterior_cuts == 0
    }

    /// Atomically writes a [`SaveProvenance`] sidecar beside `save_path`.
    pub fn write_save_provenance(
        &self,
        save_path: &std::path::Path,
        save_sha256: &str,
        parent_save_sha256: &str,
    ) -> Result<PathBuf, String> {
        let sidecar = provenance_sidecar_path(save_path);
        let prov = SaveProvenance {
            save_sha256: save_sha256.to_string(),
            parent_save_sha256: parent_save_sha256.to_string(),
            policy: self
                .policy
                .map_or("legacy", PilotNavigationPolicy::as_str)
                .to_string(),
            prepared_state: self.prepared_state,
            ancestor_assisted: self.ancestor_assisted
                || self.is_assisted()
                || !self.receipts.is_empty()
                || self.route_short_relocations > 0
                || self.route_exterior_cuts > 0,
            interventions_count: self.receipts.len(),
            campaign_certification_eligible: self.campaign_certification_eligible(),
        };
        let bytes = serde_json::to_vec_pretty(&prov)
            .map_err(|e| format!("failed to serialize save provenance: {e}"))?;
        if let Some(parent) = sidecar.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create save provenance dir: {e}"))?;
        }
        let mut tmp_os = sidecar.as_os_str().to_os_string();
        tmp_os.push(".tmp");
        let tmp_path = PathBuf::from(tmp_os);
        {
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&tmp_path)
                .map_err(|e| format!("failed to open temp save provenance: {e}"))?;
            file.write_all(&bytes)
                .map_err(|e| format!("failed to write temp save provenance: {e}"))?;
            file.sync_all()
                .map_err(|e| format!("failed to sync temp save provenance: {e}"))?;
        }
        std::fs::rename(&tmp_path, &sidecar)
            .map_err(|e| format!("failed to commit save provenance: {e}"))?;
        Ok(sidecar)
    }

    /// Loads and verifies parent save lineage provenance. Missing, corrupt, or
    /// digest-mismatched sidecars fail closed (`lineage_verified = false`).
    pub fn inherit_parent_provenance(
        &mut self,
        parent_save_path: &std::path::Path,
        parent_save_sha256: &str,
    ) {
        let sidecar = provenance_sidecar_path(parent_save_path);
        let parsed = std::fs::read(&sidecar)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<SaveProvenance>(&bytes).ok());
        let Some(prov) = parsed.filter(|p| p.save_sha256 == parent_save_sha256) else {
            self.lineage_verified = false;
            return;
        };
        self.prepared_state |= prov.prepared_state;
        self.ancestor_assisted |=
            prov.ancestor_assisted || prov.policy == "assisted" || prov.interventions_count > 0;
        self.ancestor_ineligible |= !prov.campaign_certification_eligible;
    }

    fn reset_leg_counters(&mut self) {
        self.physical_recoveries = 0;
        self.return_to_support_this_leg = 0;
        self.short_recoveries_this_leg = 0;
        self.short_dist_this_leg = 0.0;
    }

    /// Resets per-request and per-leg counters for a new travel step while
    /// preserving route-wide counters and recorded evidence.
    pub fn begin_step(&mut self, step: usize, _op: &str) {
        if self.rev2_enabled() && self.current_step == Some(step) {
            return;
        }
        self.current_step = Some(step);
        self.current_leg = None;
        self.long_cuts_this_request = 0;
        self.reset_leg_counters();
    }

    /// Retain a confirmed logical leg when recreating a walk for the same step.
    pub fn active_leg(&self, step: usize) -> usize {
        if self.current_step == Some(step) {
            self.current_leg.unwrap_or(0)
        } else {
            0
        }
    }

    /// Resets per-leg counters when transitioning to a different leg.
    pub fn begin_leg(&mut self, leg: usize) {
        if self.current_leg != Some(leg) {
            self.current_leg = Some(leg);
            self.reset_leg_counters();
        }
    }

    /// Synchronizes step and leg tracking without clearing physical recoveries
    /// earned on the initial leg before the first intervention request.
    pub fn sync_leg(&mut self, step: usize, leg: usize) {
        if self.current_step != Some(step) {
            self.begin_step(step, "");
            self.current_leg = Some(leg);
        } else if self.current_leg.is_none() {
            self.current_leg = Some(leg);
        } else if self.current_leg != Some(leg) {
            self.begin_leg(leg);
        }
    }

    pub fn set_ancestry_key(&mut self, key: impl Into<String>) {
        self.ancestry_key = key.into();
    }

    pub fn snapshot_budgets(&self) -> BudgetCheckpoint {
        BudgetCheckpoint {
            revision_two: self
                .rev2
                .as_ref()
                .map(|r| (self.next_id, r.committed.clone())),
            ancestry_key: self.ancestry_key.clone(),
            parent_save_digest: String::new(),
            child_save_digest: None,
            saved_at_step: self.current_step.unwrap_or(0),
            save_generation: self.save_generation,
            prepared_state: self.prepared_state,
            current_step: self.current_step,
            current_leg: self.current_leg,
            physical_recoveries: self.physical_recoveries,
            return_to_support_this_leg: self.return_to_support_this_leg,
            short_recoveries_this_leg: self.short_recoveries_this_leg,
            short_dist_bits: self.short_dist_this_leg.to_bits(),
            long_cuts_this_request: self.long_cuts_this_request,
            route_short_relocations: self.route_short_relocations,
            route_exterior_cuts: self.route_exterior_cuts,
            unlogged_put_attempts: self.unlogged_put_attempts,
            any_invalidated: self.any_invalidated,
        }
    }

    pub fn restore_budgets(&mut self, ckpt: &BudgetCheckpoint) {
        self.ancestry_key = ckpt.ancestry_key.clone();
        self.save_generation = ckpt.save_generation;
        // Prepared provenance is monotonic: descendants stay ineligible.
        self.prepared_state |= ckpt.prepared_state;
        self.current_step = ckpt.current_step;
        self.current_leg = ckpt.current_leg;
        self.physical_recoveries = ckpt.physical_recoveries;
        self.return_to_support_this_leg = ckpt.return_to_support_this_leg;
        self.short_recoveries_this_leg = ckpt.short_recoveries_this_leg;
        let restored_dist = f32::from_bits(ckpt.short_dist_bits);
        self.short_dist_this_leg = if restored_dist.is_finite() && restored_dist >= 0.0 {
            restored_dist
        } else {
            0.0
        };
        self.long_cuts_this_request = ckpt.long_cuts_this_request;
        self.route_short_relocations = ckpt.route_short_relocations;
        self.route_exterior_cuts = ckpt.route_exterior_cuts;
        self.unlogged_put_attempts = ckpt.unlogged_put_attempts;
        self.any_invalidated = ckpt.any_invalidated || (self.rev2_enabled() && self.any_invalidated);
        if let (Some(state), Some((next, landed))) = (&mut self.rev2, &ckpt.revision_two) {
            self.next_id = self.next_id.max(*next);
            for x in landed {
                if !state.committed.contains(x) {
                    state.committed.push(x.clone());
                }
            }
        }
    }

    /// Writes a candidate checkpoint to `staging_path` with fsync without advancing
    /// `save_generation` or touching the authoritative checkpoint file.
    pub fn stage_budget_checkpoint(
        &self,
        staging_path: &std::path::Path,
        current_step: usize,
        parent_save_digest: &str,
        child_save_digest: Option<&str>,
    ) -> Result<u64, String> {
        let next_gen = self.save_generation.saturating_add(1);
        let mut ckpt = self.snapshot_budgets();
        ckpt.saved_at_step = current_step;
        ckpt.save_generation = next_gen;
        ckpt.parent_save_digest = parent_save_digest.to_string();
        ckpt.child_save_digest = child_save_digest.map(str::to_string);
        let bytes = serde_json::to_vec_pretty(&ckpt)
            .map_err(|e| format!("failed to serialize budget checkpoint: {e}"))?;
        if let Some(parent) = staging_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create budget checkpoint dir: {e}"))?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(staging_path)
            .map_err(|e| format!("failed to open staging budget checkpoint: {e}"))?;
        file.write_all(&bytes)
            .map_err(|e| format!("failed to write staging budget checkpoint: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("failed to sync staging budget checkpoint: {e}"))?;
        Ok(next_gen)
    }

    /// Atomically promotes a previously staged checkpoint into `final_path` and
    /// advances `save_generation` only after the rename succeeds.
    pub fn commit_staged_checkpoint(
        &mut self,
        staging_path: &std::path::Path,
        final_path: &std::path::Path,
        staged_gen: u64,
    ) -> Result<u64, String> {
        let bytes = std::fs::read(staging_path)
            .map_err(|e| format!("failed to read staging budget checkpoint: {e}"))?;
        let ckpt: BudgetCheckpoint = serde_json::from_slice(&bytes)
            .map_err(|e| format!("failed to parse staging budget checkpoint: {e}"))?;
        if ckpt.save_generation != staged_gen {
            return Err(format!(
                "staged checkpoint generation mismatch: expected {staged_gen}, found {}",
                ckpt.save_generation
            ));
        }
        if let Some(parent) = final_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create budget checkpoint dir: {e}"))?;
        }
        std::fs::rename(staging_path, final_path)
            .map_err(|e| format!("failed to commit budget checkpoint: {e}"))?;
        self.save_generation = self.save_generation.max(staged_gen);
        Ok(staged_gen)
    }

    /// Atomically persists the current budget checkpoint to `path` with fsync,
    /// advancing `save_generation` only after the commit succeeds.
    pub fn save_budget_checkpoint(
        &mut self,
        path: &std::path::Path,
        current_step: usize,
        parent_save_digest: &str,
        child_save_digest: Option<&str>,
    ) -> Result<u64, String> {
        let tmp_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .map_or_else(|| "budget.ckpt.tmp".to_string(), |n| format!("{n}.tmp"));
        let tmp_path = path.with_file_name(tmp_name);
        let next_gen = self.stage_budget_checkpoint(
            &tmp_path,
            current_step,
            parent_save_digest,
            child_save_digest,
        )?;
        self.commit_staged_checkpoint(&tmp_path, path, next_gen)
    }

    /// Loads and validates a budget checkpoint against ancestry, loaded save digest,
    /// optional resume step, and optional minimum generation. Fails closed without mutating budgets.
    pub fn load_budget_checkpoint(
        &mut self,
        path: &std::path::Path,
        expected_ancestry: &str,
        expected_loaded_save_digest: Option<&str>,
        expected_resume_step: Option<usize>,
        expected_min_generation: Option<u64>,
    ) -> Result<u64, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("failed to read budget checkpoint: {e}"))?;
        let ckpt: BudgetCheckpoint = serde_json::from_slice(&bytes)
            .map_err(|e| format!("failed to parse budget checkpoint: {e}"))?;
        if self.rev2_enabled() != ckpt.revision_two.is_some() {
            return Err("navigation policy revision mismatch".into());
        }
        if ckpt.ancestry_key != expected_ancestry {
            return Err(format!(
                "budget checkpoint ancestry mismatch: expected {expected_ancestry:?}, found {:?}",
                ckpt.ancestry_key
            ));
        }
        if let Some(digest) = expected_loaded_save_digest {
            let matches = match ckpt.child_save_digest.as_deref() {
                Some(child) => child == digest,
                None => ckpt.parent_save_digest == digest,
            };
            if !matches {
                return Err(format!(
                    "budget checkpoint save digest mismatch: loaded {digest:?}, checkpoint parent {:?} child {:?}",
                    ckpt.parent_save_digest, ckpt.child_save_digest
                ));
            }
        }
        if expected_resume_step.is_some_and(|step| ckpt.saved_at_step != step) {
            return Err(format!(
                "budget checkpoint resume step mismatch: expected {:?}, found {}",
                expected_resume_step, ckpt.saved_at_step
            ));
        }
        if expected_min_generation.is_some_and(|min_gen| ckpt.save_generation < min_gen) {
            return Err(format!(
                "budget checkpoint generation stale: expected >= {:?}, found {}",
                expected_min_generation, ckpt.save_generation
            ));
        }
        self.restore_budgets(&ckpt);
        Ok(ckpt.save_generation)
    }

    pub fn record_playable_frame(
        &mut self,
        dt: f64,
        paused_or_waiting: bool,
        locomotion_requested: bool,
        here: Place,
        grounded_safe: bool,
        geom_rev: u64,
    ) {
        let clamped_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        if !paused_or_waiting && locomotion_requested {
            self.move_seconds += clamped_dt;
        } else {
            self.wait_seconds += clamped_dt;
        }
        if !paused_or_waiting && grounded_safe && finite_pos(here.pos) {
            self.last_valid_support = Some((here, geom_rev));
        }
    }

    pub fn last_valid_support(&self) -> Option<(Place, u64)> {
        self.last_valid_support
    }

    pub fn note_physical_recovery(&mut self) -> u8 {
        self.physical_recoveries = self.physical_recoveries.saturating_add(1);
        self.physical_recoveries
    }

    pub fn physical_recoveries(&self) -> u8 {
        self.physical_recoveries
    }

    pub fn has_pending_verification(&self) -> bool {
        self.pending_receipt_idx.is_some()
    }

    pub fn has_unresolved_receipt(&self) -> bool {
        self.pending_receipt_idx.is_some()
    }

    pub fn attempt_invalidated(&self) -> bool {
        self.any_invalidated
    }

    fn consume_local_attempt(&mut self, kind: InterventionKind) {
        match kind {
            InterventionKind::TravelCut
            | InterventionKind::ApproachRelocation
            | InterventionKind::StanceRetry => {}
            InterventionKind::ReturnToSupport => {
                self.return_to_support_this_leg = self.return_to_support_this_leg.saturating_add(1);
            }
            InterventionKind::ShortForwardRecovery | InterventionKind::LocalMeshGap => {
                self.short_recoveries_this_leg = self.short_recoveries_this_leg.saturating_add(1);
            }
            InterventionKind::LongExteriorShortcut => {
                self.long_cuts_this_request = self.long_cuts_this_request.saturating_add(1);
            }
        }
    }

    fn refuse(
        &mut self,
        step: usize,
        leg: usize,
        op: &str,
        reason: RefusalReason,
        detail: impl Into<String>,
    ) -> Result<InterventionIntent, RefusalReason> {
        self.record_refusal(step, leg, op, reason, detail);
        Err(reason)
    }

    fn refuse_consuming_attempt(
        &mut self,
        step: usize,
        leg: usize,
        op: &str,
        kind: InterventionKind,
        reason: RefusalReason,
        detail: impl Into<String>,
    ) -> Result<InterventionIntent, RefusalReason> {
        self.consume_local_attempt(kind);
        self.refuse(step, leg, op, reason, detail)
    }

    fn budget_snapshot(&self) -> Value {
        if let Some(state) = &self.rev2 {
            return json!({"policy_revision":2, "ancestry":self.ancestry_key, "tuning":state.tuning,
                "step":self.current_step,"leg":self.current_leg, "next_id":self.next_id,
                "route_short_relocations":self.route_short_relocations, "route_exterior_cuts":self.route_exterior_cuts});
        }
        json!({
            "physical_recoveries": self.physical_recoveries,
            "return_to_support_this_leg": self.return_to_support_this_leg,
            "return_to_support_per_leg": self.config.return_to_support_per_leg,
            "short_recoveries_this_leg": self.short_recoveries_this_leg,
            "short_recovery_per_leg": self.config.short_recovery_per_leg,
            "short_dist_this_leg": self.short_dist_this_leg,
            "short_recovery_max_leg_dist": self.config.short_recovery_max_leg_dist,
            "long_cuts_this_request": self.long_cuts_this_request,
            "long_cut_per_request": self.config.long_cut_per_request,
            "route_short_relocations": self.route_short_relocations,
            "route_max_short_relocations": self.config.route_max_short_relocations,
            "route_exterior_cuts": self.route_exterior_cuts,
            "route_max_exterior_cuts": self.config.route_max_exterior_cuts,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn request_intervention(
        &mut self,
        step: usize,
        leg: usize,
        op: &str,
        kind: InterventionKind,
        cause: &str,
        elapsed_secs: f64,
        from: Place,
        to: Place,
        route_len: Option<f32>,
        geom_rev: u64,
        pre_health: Option<f32>,
        safety: &SafetyContext,
        witnesses: Value,
    ) -> Result<InterventionIntent, RefusalReason> {
        if !self.is_assisted() {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::StrictPolicyProhibitsRelocation,
                "movement assistance is only allowed under --pilot-navigation-policy assisted",
            );
        }
        if self.has_unresolved_receipt() {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::InvalidPostCommitLanding,
                "previous intervention has not been verified yet",
            );
        }
        if self.log_path.is_none() {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::MissingInterventionLog,
                "durable --pilot-intervention-log path is required for assisted placement",
            );
        }
        if !safety.safety_evidence_complete {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::SafetyEvidenceUnavailable,
                "incomplete runtime safety evidence prevents assisted placement",
            );
        }
        self.sync_leg(step, leg);

        // Pre-placement runtime state gates do not consume local placement attempts.
        if safety.in_combat || safety.in_pursuit {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::InCombatOrPursuit,
                "cannot relocate during active combat or pursuit",
            );
        }
        if safety.criminal_interaction {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::CriminalInteraction,
                "cannot relocate during active criminal interaction",
            );
        }
        if safety.movement_locked {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::ForcedMovementLocked,
                "cannot relocate while player movement is locked",
            );
        }
        if safety.active_dialogue {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::ActiveDialogue,
                "cannot relocate during active dialogue",
            );
        }
        if safety.in_menu {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::ActiveMenu,
                "cannot relocate while a menu is open",
            );
        }
        if safety.active_escort_or_follower {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::RequiredEscortOrFollower,
                "cannot relocate during an active escort or follower objective",
            );
        }
        if safety.dangerous_water_or_hazard {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::DangerousSwimOrHazard,
                "cannot relocate in dangerous water or hazardous terrain",
            );
        }
        if safety.timed_challenge {
            return self.refuse(
                step,
                leg,
                op,
                RefusalReason::TimedChallenge,
                "cannot relocate during a timed challenge",
            );
        }

        // Replans and step restarts do not create a new gameplay boundary.
        let rev2_target = witness_target_ref(&witnesses);
        if let Some(state) = &self.rev2 {
            let space = space_label(from.space);
            if self.any_invalidated
                || self.unlogged_put_attempts != 0
                || geom_rev == 0
                || !pre_health.is_some_and(|hp| hp.is_finite() && hp > 0.)
            {
                return self.refuse(
                    step,
                    leg,
                    op,
                    RefusalReason::SafetyEvidenceUnavailable,
                    "invalid attempt or missing pre-placement health/geometry",
                );
            }
            if state.obstacle_exhausted(step, leg, &space, rev2_target)
                || !state.distinct_for(step, leg, &space, rev2_target, to.pos)
            {
                return self.refuse(
                    step,
                    leg,
                    op,
                    RefusalReason::LegBudgetExhausted,
                    "unchanged obstacle exhausted or stance already committed",
                );
            }
        } else {
            match kind {
                InterventionKind::TravelCut
                | InterventionKind::ApproachRelocation
                | InterventionKind::StanceRetry => {
                    return self.refuse(
                        step,
                        leg,
                        op,
                        RefusalReason::ProhibitedBypass,
                        "destination assistance requires TES4 revision 2",
                    );
                }
                InterventionKind::ReturnToSupport => {
                    if self.return_to_support_this_leg >= self.config.return_to_support_per_leg {
                        return self.refuse(
                            step,
                            leg,
                            op,
                            RefusalReason::LegBudgetExhausted,
                            "return_to_support leg attempt budget exhausted",
                        );
                    }
                    if self.route_short_relocations >= self.config.route_max_short_relocations {
                        return self.refuse(
                            step,
                            leg,
                            op,
                            RefusalReason::RouteBudgetExhausted,
                            "route short relocation budget exhausted",
                        );
                    }
                }
                InterventionKind::ShortForwardRecovery | InterventionKind::LocalMeshGap => {
                    if self.physical_recoveries < self.config.min_physical_recoveries {
                        return self.refuse(
                            step,
                            leg,
                            op,
                            RefusalReason::InsufficientPhysicalRecoveries,
                            format!(
                                "requires {} physical recoveries before short assistance (have {})",
                                self.config.min_physical_recoveries, self.physical_recoveries
                            ),
                        );
                    }
                    if self.route_short_relocations >= self.config.route_max_short_relocations {
                        return self.refuse(
                            step,
                            leg,
                            op,
                            RefusalReason::RouteBudgetExhausted,
                            "route short relocation budget exhausted",
                        );
                    }
                    if self.short_recoveries_this_leg >= self.config.short_recovery_per_leg {
                        return self.refuse(
                            step,
                            leg,
                            op,
                            RefusalReason::LegBudgetExhausted,
                            "short recovery leg attempt budget exhausted",
                        );
                    }
                }
                InterventionKind::LongExteriorShortcut => {
                    if self.route_exterior_cuts >= self.config.route_max_exterior_cuts {
                        return self.refuse(
                            step,
                            leg,
                            op,
                            RefusalReason::RouteBudgetExhausted,
                            "route exterior shortcut budget exhausted",
                        );
                    }
                    if self.long_cuts_this_request >= self.config.long_cut_per_request {
                        return self.refuse(
                            step,
                            leg,
                            op,
                            RefusalReason::LegBudgetExhausted,
                            "long exterior shortcut per-request budget exhausted",
                        );
                    }
                }
            }
        }
        // Candidate checks only charge the old policy attempt counters.
        // Fast-travel refusal only blocks exterior shortcuts, never legal local recovery.
        if kind == InterventionKind::LongExteriorShortcut && safety.game_travel_refused {
            return self.refuse_consuming_attempt(
                step,
                leg,
                op,
                kind,
                RefusalReason::ProhibitedBypass,
                "game refused travel along this exterior corridor",
            );
        }
        if safety.crosses_door_or_portal
            || safety.crosses_protected_boundary
            || safety.crosses_final_interaction_stance
        {
            return self.refuse_consuming_attempt(
                step,
                leg,
                op,
                kind,
                RefusalReason::DoorOrBoundaryProtected,
                "candidate crosses a door, portal, protected boundary, or final interaction stance",
            );
        }
        if from.space != to.space {
            return self.refuse_consuming_attempt(
                step,
                leg,
                op,
                kind,
                RefusalReason::CrossSpaceForbidden,
                "assisted relocation cannot cross spaces",
            );
        }
        if !finite_pos(from.pos) || !finite_pos(to.pos) {
            return self.refuse_consuming_attempt(
                step,
                leg,
                op,
                kind,
                RefusalReason::DistanceOutOfBounds,
                "candidate coordinates must be finite",
            );
        }
        if !safety.geometry_loaded || !safety.geometry_revision_matches {
            return self.refuse_consuming_attempt(
                step,
                leg,
                op,
                kind,
                RefusalReason::GeometryUnloadedOrStale,
                "collision/navigation geometry is unloaded or revision changed",
            );
        }
        if !safety.sweep_and_landing_safe {
            return self.refuse_consuming_attempt(
                step,
                leg,
                op,
                kind,
                RefusalReason::UnsupportedOrUnsafeLanding,
                "body sweep or landing surface check failed",
            );
        }

        let dist = dist_3d(from.pos, to.pos);
        if !dist.is_finite() {
            return self.refuse_consuming_attempt(
                step,
                leg,
                op,
                kind,
                RefusalReason::DistanceOutOfBounds,
                "computed skip distance is not finite",
            );
        }

        match kind {
            InterventionKind::ReturnToSupport => {
                let dz = (to.pos[2] - from.pos[2]).abs();
                if dz > self.config.max_layer_delta_z {
                    return self.refuse_consuming_attempt(
                        step,
                        leg,
                        op,
                        kind,
                        RefusalReason::LayerMismatch,
                        format!(
                            "vertical delta {dz:.1} exceeds max_layer_delta_z {:.1}",
                            self.config.max_layer_delta_z
                        ),
                    );
                }
                if dist > self.config.return_to_support_max_dist {
                    return self.refuse_consuming_attempt(
                        step,
                        leg,
                        op,
                        kind,
                        RefusalReason::DistanceOutOfBounds,
                        format!(
                            "return_to_support distance {dist:.1} exceeds {:.1}",
                            self.config.return_to_support_max_dist
                        ),
                    );
                }
            }
            InterventionKind::ShortForwardRecovery | InterventionKind::LocalMeshGap => {
                if !safety.corridor_previously_validated {
                    return self.refuse_consuming_attempt(
                        step,
                        leg,
                        op,
                        kind,
                        RefusalReason::UnvalidatedCorridor,
                        "short recovery requires a previously validated corridor",
                    );
                }
                let dz = (to.pos[2] - from.pos[2]).abs();
                if dz > self.config.max_layer_delta_z {
                    return self.refuse_consuming_attempt(
                        step,
                        leg,
                        op,
                        kind,
                        RefusalReason::LayerMismatch,
                        format!(
                            "vertical delta {dz:.1} exceeds max_layer_delta_z {:.1}",
                            self.config.max_layer_delta_z
                        ),
                    );
                }
                if dist > self.config.short_recovery_max_step {
                    return self.refuse_consuming_attempt(
                        step,
                        leg,
                        op,
                        kind,
                        RefusalReason::DistanceOutOfBounds,
                        format!(
                            "short recovery step {dist:.1} exceeds {:.1}",
                            self.config.short_recovery_max_step
                        ),
                    );
                }
                if !self.rev2_enabled()
                    && self.short_dist_this_leg + dist > self.config.short_recovery_max_leg_dist
                {
                    return self.refuse_consuming_attempt(
                        step,
                        leg,
                        op,
                        kind,
                        RefusalReason::LegBudgetExhausted,
                        format!(
                            "short recovery leg total {:.1} + {dist:.1} exceeds {:.1}",
                            self.short_dist_this_leg, self.config.short_recovery_max_leg_dist
                        ),
                    );
                }
            }
            InterventionKind::ApproachRelocation | InterventionKind::StanceRetry => {}
            InterventionKind::TravelCut => {
                if !super::rev2::long_leg(from, to, route_len.unwrap_or_default(), &self.config) {
                    return self.refuse(
                        step,
                        leg,
                        op,
                        RefusalReason::DistanceOutOfBounds,
                        "travel cut needs a long exterior leg",
                    );
                }
            }
            InterventionKind::LongExteriorShortcut => {
                if !matches!(from.space, Space::World(_)) {
                    return self.refuse_consuming_attempt(
                        step,
                        leg,
                        op,
                        kind,
                        RefusalReason::CrossSpaceForbidden,
                        "long exterior shortcut is only permitted in exterior worldspaces",
                    );
                }
                if !safety.corridor_previously_validated {
                    return self.refuse_consuming_attempt(
                        step,
                        leg,
                        op,
                        kind,
                        RefusalReason::UnvalidatedCorridor,
                        "long exterior shortcut requires a previously validated continuous corridor",
                    );
                }
                let Some(len) = route_len.filter(|v| v.is_finite()) else {
                    return self.refuse_consuming_attempt(
                        step,
                        leg,
                        op,
                        kind,
                        RefusalReason::DistanceOutOfBounds,
                        "long exterior shortcut requires a finite route length",
                    );
                };
                if len <= self.config.long_cut_min_route_len {
                    return self.refuse_consuming_attempt(
                        step,
                        leg,
                        op,
                        kind,
                        RefusalReason::DistanceOutOfBounds,
                        format!(
                            "route length {len:.1} does not exceed {:.1}",
                            self.config.long_cut_min_route_len
                        ),
                    );
                }
                let max_cut = len - self.config.long_cut_preserve_tail;
                if dist > max_cut {
                    return self.refuse_consuming_attempt(
                        step,
                        leg,
                        op,
                        kind,
                        RefusalReason::DistanceOutOfBounds,
                        format!(
                            "long exterior cut {dist:.1} exceeds max {max_cut:.1} (preserve tail {:.1})",
                            self.config.long_cut_preserve_tail
                        ),
                    );
                }
            }
        }

        self.consume_local_attempt(kind);
        if matches!(
            kind,
            InterventionKind::ShortForwardRecovery | InterventionKind::LocalMeshGap
        ) {
            self.short_dist_this_leg += dist;
        }

        let id = self.next_id;
        let mut budget = self.budget_snapshot();
        let space_id = space_label(from.space);
        if let Some(state) = &self.rev2 {
            budget["committed_at_obstacle"] =
                json!(state.count_for(step, leg, &space_id, rev2_target));
            budget["obstacle"] = match rev2_target {
                Some(t) => json!([step, leg, &space_id, format!("ref:{t:08X}")]),
                None => json!([step, leg, &space_id]),
            };
        }
        let intent = InterventionIntent {
            obstacle_id: self.rev2.as_ref().map(|_| match rev2_target {
                Some(t) => format!("{}:{step}:{leg}:{space_id}:ref:{t:08X}", self.ancestry_key),
                None => format!("{}:{step}:{leg}:{space_id}", self.ancestry_key),
            }),
            policy_revision:self.rev2.as_ref().map(|_|2),
            local_validation:self.rev2.as_ref().map(|_|json!({"passed":safety.sweep_and_landing_safe,
                "loaded":safety.geometry_loaded,"fresh":safety.geometry_revision_matches,
                "protected":safety.crosses_protected_boundary,"hazard":safety.dangerous_water_or_hazard})) ,
            id,
            step,
            leg,
            op: op.to_string(),
            kind,
            cause: cause.to_string(),
            elapsed_secs,
            from_space: space_label(from.space),
            from_pos: from.pos,
            to_space: space_label(to.space),
            to_pos: to.pos,
            distance_skipped: dist,
            geometry_revision: geom_rev,
            pre_health,
            budget_snapshot: budget,
            witnesses,
        };

        // Fail closed before committing any player pose change if intent persistence fails.
        if let Err(err) = persist_jsonl_line(
            self.log_path.as_ref(),
            &json!({ "phase": "intent", "intent": &intent }),
        ) {
            self.record_refusal(step, leg, op, RefusalReason::MissingInterventionLog, err);
            return Err(RefusalReason::MissingInterventionLog);
        }

        self.next_id = self.next_id.saturating_add(1);
        let idx = self.receipts.len();
        self.receipts.push(InterventionReceipt {
            intent: intent.clone(),
            outcome: CommitOutcome::PendingVerification,
            actual_after_space: None,
            actual_after_pos: None,
            actual_after_health: None,
            grounded_after: None,
            invalidation_reason: None,
            first_subsequent_interaction: None,
        });
        self.pending_receipt_idx = Some(idx);

        self.defects.push(MovementDefect {
            step,
            leg,
            op: op.to_string(),
            cause: cause.to_string(),
            classification: format!("{kind:?}"),
            space: intent.from_space.clone(),
            coordinates: from.pos,
            last_valid_stance: self.last_valid_support.map(|(p, _)| p.pos),
            distance_skipped: dist,
            recovered: true,
            intervention_id: Some(id),
        });

        Ok(intent)
    }

    pub fn verify_next_frame(
        &mut self,
        actual_space: Space,
        actual_pos: [f32; 3],
        actual_health: Option<f32>,
        grounded_or_swimming: bool,
        unexpected_state_change: bool,
    ) -> Result<Option<u64>, String> {
        let Some(idx) = self.pending_receipt_idx.take() else {
            return Ok(None);
        };
        let actual_space_label = space_label(actual_space);
        let max_layer_delta_z = if self.rev2_enabled() { 12.0 } else { self.config.max_layer_delta_z };
        let receipt = &mut self.receipts[idx];
        let id = receipt.intent.id;
        let kind = receipt.intent.kind;

        let mut invalid_reason = None;
        if actual_space_label != receipt.intent.to_space {
            invalid_reason = Some(format!(
                "post-commit space mismatch: expected {}, got {actual_space_label}",
                receipt.intent.to_space
            ));
        } else if !finite_pos(actual_pos) {
            invalid_reason = Some("post-commit position contains non-finite coordinates".into());
        } else if horiz_dist(actual_pos, receipt.intent.to_pos) > VERIFY_MAX_HORIZ_DRIFT {
            let drift = horiz_dist(actual_pos, receipt.intent.to_pos);
            invalid_reason = Some(format!(
                "post-commit horizontal drift {drift:.1} exceeds {VERIFY_MAX_HORIZ_DRIFT:.1}"
            ));
        } else if (actual_pos[2] - receipt.intent.to_pos[2]).abs() > max_layer_delta_z {
            let dz = (actual_pos[2] - receipt.intent.to_pos[2]).abs();
            invalid_reason = Some(format!(
                "post-commit vertical delta {dz:.1} exceeds {max_layer_delta_z:.1}"
            ));
        } else if !grounded_or_swimming {
            invalid_reason =
                Some("post-commit landing is neither grounded nor safely swimming".into());
        } else {
            match actual_health {
                None => {
                    invalid_reason = Some("missing post-placement health evidence".into());
                }
                Some(hp) if !hp.is_finite() => {
                    invalid_reason = Some("post-commit health is non-finite".into());
                }
                Some(hp) if hp <= 0.0 => {
                    invalid_reason = Some("player died immediately after intervention".into());
                }
                Some(hp)
                    if receipt.intent.pre_health.is_some_and(|pre| {
                        pre.is_finite() && (pre - hp) > VERIFY_MAX_HEALTH_DROP
                    }) =>
                {
                    let pre = receipt.intent.pre_health.unwrap_or(hp);
                    invalid_reason = Some(format!(
                        "unexpected health drop after intervention ({pre:.1} -> {hp:.1})"
                    ));
                }
                Some(_) => {}
            }
        }
        if invalid_reason.is_none() && unexpected_state_change {
            invalid_reason = Some("unexpected state change observed after intervention".into());
        }

        receipt.actual_after_space = Some(actual_space_label);
        receipt.actual_after_pos = Some(actual_pos);
        receipt.actual_after_health = actual_health;
        receipt.grounded_after = Some(grounded_or_swimming);

        if let Some(mut reason) = invalid_reason {
            receipt.outcome = CommitOutcome::Invalidated;
            receipt.invalidation_reason = Some(reason.clone());
            if let Err(err) = persist_jsonl_line(
                self.log_path.as_ref(),
                &json!({ "phase": "verify", "receipt": &*receipt }),
            ) {
                reason = format!("{reason}; verification log failed: {err}");
                receipt.invalidation_reason = Some(reason.clone());
            }
            self.any_invalidated = true;
            if let Some(defect) = self
                .defects
                .iter_mut()
                .rev()
                .find(|d| d.intervention_id == Some(id))
            {
                defect.recovered = false;
            }
            return Err(reason);
        }

        receipt.outcome = CommitOutcome::Committed;
        if let Err(err) = persist_jsonl_line(
            self.log_path.as_ref(),
            &json!({ "phase": "verify", "receipt": &*receipt }),
        ) {
            receipt.outcome = CommitOutcome::Invalidated;
            receipt.invalidation_reason = Some(err.clone());
            self.any_invalidated = true;
            if let Some(defect) = self
                .defects
                .iter_mut()
                .rev()
                .find(|d| d.intervention_id == Some(id))
            {
                defect.recovered = false;
            }
            return Err(err);
        }

        if let Some(state) = &mut self.rev2 {
            let target = witness_target_ref(&receipt.intent.witnesses);
            state.record_obstacle(
                receipt.intent.step,
                receipt.intent.leg,
                receipt.intent.from_space.clone(),
                Some(receipt.intent.from_pos),
                receipt.intent.to_pos,
                target,
            );
        }
        match kind {
            InterventionKind::ApproachRelocation
            | InterventionKind::StanceRetry
            | InterventionKind::ReturnToSupport
            | InterventionKind::ShortForwardRecovery
            | InterventionKind::LocalMeshGap => {
                self.route_short_relocations = self.route_short_relocations.saturating_add(1);
            }
            InterventionKind::LongExteriorShortcut | InterventionKind::TravelCut => {
                self.route_exterior_cuts = self.route_exterior_cuts.saturating_add(1);
            }
        }
        Ok(Some(id))
    }

    pub fn note_subsequent_interaction(&mut self, description: &str) {
        if self.rev2_enabled() {
            for receipt in self.receipts.iter_mut().filter(|r| r.outcome==CommitOutcome::Committed && r.first_subsequent_interaction.is_none()) {
                let event=json!({"phase":"interaction","id":receipt.intent.id,"step":self.current_step,"action":description});
                if persist_jsonl_line(self.log_path.as_ref(), &event).is_err() {
                    self.any_invalidated=true;
                    return;
                }
                receipt.first_subsequent_interaction=Some(description.to_owned());
            }
            return;
        }
        if let Some(receipt) = self.receipts.iter_mut().rev().find(|r| {
            r.outcome == CommitOutcome::Committed && r.first_subsequent_interaction.is_none()
        }) {
            receipt.first_subsequent_interaction = Some(description.to_string());
        }
    }

    pub fn record_refusal(
        &mut self,
        step: usize,
        leg: usize,
        op: &str,
        reason: RefusalReason,
        detail: impl Into<String>,
    ) {
        self.refusals.push(PolicyRefusal {
            step,
            leg,
            op: op.to_string(),
            reason,
            detail: detail.into(),
        });
    }

    pub fn record_unresolved_defect(
        &mut self,
        step: usize,
        leg: usize,
        op: &str,
        cause: &str,
        classification: &str,
        here: Place,
    ) {
        self.defects.push(MovementDefect {
            step,
            leg,
            op: op.to_string(),
            cause: cause.to_string(),
            classification: classification.to_string(),
            space: space_label(here.space),
            coordinates: here.pos,
            last_valid_stance: self.last_valid_support.map(|(p, _)| p.pos),
            distance_skipped: 0.0,
            recovered: false,
            intervention_id: None,
        });
    }

    pub fn record_unlogged_put_attempt(&mut self, step: usize, op: &str, caller: &str) {
        self.unlogged_put_attempts = self.unlogged_put_attempts.saturating_add(1);
        self.record_refusal(
            step,
            self.current_leg.unwrap_or(0),
            op,
            RefusalReason::ProhibitedBypass,
            format!("unlogged position write attempted at {caller}"),
        );
    }

    pub fn authorize_legacy_put(
        &mut self,
        step: usize,
        leg: usize,
        op: &str,
        caller: &str,
    ) -> bool {
        if self.policy.is_none() {
            return true;
        }
        let reason = if self.is_strict() {
            RefusalReason::StrictPolicyProhibitsRelocation
        } else {
            RefusalReason::ProhibitedBypass
        };
        self.record_refusal(
            step,
            leg,
            op,
            reason,
            format!("legacy put refused at {caller}"),
        );
        false
    }

    pub fn allow_headless_fallback(
        &mut self,
        step: usize,
        leg: usize,
        op: &str,
        detail: &str,
    ) -> bool {
        if self.policy.is_none() {
            return true;
        }
        self.record_refusal(step, leg, op, RefusalReason::ProhibitedBypass, detail);
        false
    }

    pub fn allow_lock_skill_bypass(&mut self, step: usize, leg: usize, op: &str) -> bool {
        if self.policy.is_none() {
            return true;
        }
        self.record_refusal(
            step,
            leg,
            op,
            RefusalReason::ProhibitedBypass,
            "lock skill bypass prohibited under explicit navigation policy",
        );
        false
    }

    pub fn strict_replay_candidate(&self) -> bool {
        self.is_assisted()
            && self.receipts.is_empty()
            && self.route_short_relocations == 0
            && self.route_exterior_cuts == 0
            && self.unlogged_put_attempts == 0
            && !self.any_invalidated
    }

    pub fn summary_json(&self) -> Value {
        let committed = self
            .receipts
            .iter()
            .filter(|r| r.outcome == CommitOutcome::Committed)
            .count();
        let invalidated = self
            .receipts
            .iter()
            .filter(|r| r.outcome == CommitOutcome::Invalidated)
            .count();
        let pending = self
            .receipts
            .iter()
            .filter(|r| r.outcome == CommitOutcome::PendingVerification)
            .count();
        let mut summary = json!({
            "navigation_policy": self.policy.map(PilotNavigationPolicy::as_str),
            "config": self.config,
            "counts": {
                "short_relocations": self.route_short_relocations,
                "exterior_cuts": self.route_exterior_cuts,
                "total_interventions": self.receipts.len(),
                "committed": committed,
                "invalidated": invalidated,
                "pending": pending,
                "defects": self.defects.len(),
                "refusals": self.refusals.len(),
            },
            "wait_seconds": self.wait_seconds,
            "move_seconds": self.move_seconds,
            "unlogged_put_attempts": self.unlogged_put_attempts,
            "prepared_state": self.prepared_state,
            "prepared_entries_applied": self.prepared_entries_applied,
            "ancestor_assisted": self.ancestor_assisted,
            "lineage_verified": self.lineage_verified,
            "strict_replay_candidate": self.strict_replay_candidate(),
            "campaign_certification_eligible": self.campaign_certification_eligible(),
            "interventions": self.receipts,
            "defects": self.defects,
            "policy_refusals": self.refusals,
        });
        if let Some(state) = &self.rev2 {
            summary["policy_revision"] = json!(2);
            summary["any_invalidated"] = json!(self.any_invalidated);
            summary["config"] = json!({"tuning":state.tuning,
                "long_cut_min_route_len":self.config.long_cut_min_route_len,
                "long_cut_preserve_tail":self.config.long_cut_preserve_tail,
                "short_recovery_max_step":self.config.short_recovery_max_step,
                "max_layer_delta_z":self.config.max_layer_delta_z});
        }
        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("rev2_tests.rs");

    fn safe_ctx() -> SafetyContext {
        SafetyContext {
            safety_evidence_complete: true,
            geometry_loaded: true,
            geometry_revision_matches: true,
            sweep_and_landing_safe: true,
            corridor_previously_validated: true,
            ..Default::default()
        }
    }

    fn world_at(x: f32, y: f32, z: f32) -> Place {
        Place {
            space: Space::World(0x3C),
            pos: [x, y, z],
        }
    }

    fn interior_at(x: f32, y: f32, z: f32) -> Place {
        Place {
            space: Space::Interior(0x100),
            pos: [x, y, z],
        }
    }

    fn temp_log_path(tag: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("nvf-supervisor-{tag}-{unique}.jsonl"))
    }

    #[test]
    fn cli_policy_parser_accepts_only_assisted_or_strict() {
        assert_eq!(
            parse_cli_navigation_policy("assisted"),
            Ok(PilotNavigationPolicy::Assisted)
        );
        assert_eq!(
            parse_cli_navigation_policy(" STRICT "),
            Ok(PilotNavigationPolicy::Strict)
        );
        assert!(parse_cli_navigation_policy("legacy").is_err());
        assert!(parse_cli_navigation_policy("").is_err());
        assert!(PilotNavigationPolicy::Assisted.allows_assistance());
        assert!(!PilotNavigationPolicy::Strict.allows_assistance());
        assert!(PilotNavigationPolicy::Assisted.prohibits_legacy_bypasses());
        assert!(PilotNavigationPolicy::Strict.prohibits_legacy_bypasses());
    }

    #[test]
    fn strict_policy_refuses_relocation_and_all_legacy_bypasses() {
        let mut sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Strict),
            AssistanceConfig::default(),
            None,
        );
        assert!(sup.is_active());
        assert!(sup.is_strict());
        assert!(!sup.is_assisted());
        assert!(!sup.strict_replay_candidate());

        sup.begin_step(1, "move_player");
        sup.begin_leg(0);
        sup.note_physical_recovery();
        sup.note_physical_recovery();

        let err = sup
            .request_intervention(
                1,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                5.0,
                interior_at(0.0, 0.0, 0.0),
                interior_at(100.0, 0.0, 0.0),
                None,
                7,
                Some(100.0),
                &safe_ctx(),
                json!({}),
            )
            .unwrap_err();
        assert_eq!(err, RefusalReason::StrictPolicyProhibitsRelocation);
        assert!(!sup.authorize_legacy_put(1, 0, "move_player", "test_legacy_put"));
        assert!(!sup.allow_headless_fallback(1, 0, "hit", "headless forbidden"));
        assert!(!sup.allow_lock_skill_bypass(1, 0, "pick_lock"));
        assert_eq!(sup.summary_json()["counts"]["refusals"], 4);
    }

    #[test]
    fn isolated_assisted_recoveries_commit_and_record_subsequent_interaction() {
        let log_path = temp_log_path("isolated");
        let mut sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        let ctx = safe_ctx();

        sup.begin_step(0, "move_player");
        sup.begin_leg(0);
        sup.record_playable_frame(1.0, false, true, world_at(0.0, 0.0, 0.0), true, 1);
        assert_eq!(sup.last_valid_support(), Some((world_at(0.0, 0.0, 0.0), 1)));

        // ReturnToSupport
        let intent = sup
            .request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ReturnToSupport,
                "lost_support",
                4.5,
                world_at(100.0, 0.0, 0.0),
                world_at(0.0, 0.0, 0.0),
                None,
                1,
                Some(100.0),
                &ctx,
                json!({"reason": "off_mesh"}),
            )
            .unwrap();
        assert!(sup.has_pending_verification());
        assert_eq!(
            sup.verify_next_frame(Space::World(0x3C), [1.0, 0.0, 0.0], Some(100.0), true, false),
            Ok(Some(intent.id))
        );
        sup.note_subsequent_interaction("activate door");

        // ShortForwardRecovery & LocalMeshGap require 2 physical recoveries.
        assert_eq!(
            sup.request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                4.2,
                world_at(0.0, 0.0, 0.0),
                world_at(150.0, 0.0, 0.0),
                None,
                1,
                Some(100.0),
                &ctx,
                json!({}),
            )
            .unwrap_err(),
            RefusalReason::InsufficientPhysicalRecoveries
        );
        sup.note_physical_recovery();
        sup.note_physical_recovery();
        let short = sup
            .request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                5.0,
                world_at(0.0, 0.0, 0.0),
                world_at(150.0, 0.0, 0.0),
                None,
                1,
                Some(100.0),
                &ctx,
                json!({}),
            )
            .unwrap();
        assert_eq!(
            sup.verify_next_frame(Space::World(0x3C), [150.0, 0.0, 0.0], Some(99.5), true, false),
            Ok(Some(short.id))
        );

        let gap = sup
            .request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::LocalMeshGap,
                "mesh_gap",
                6.0,
                world_at(150.0, 0.0, 0.0),
                world_at(300.0, 0.0, 0.0),
                None,
                1,
                Some(99.5),
                &ctx,
                json!({}),
            )
            .unwrap();
        assert_eq!(
            sup.verify_next_frame(Space::World(0x3C), [300.0, 0.0, 0.0], Some(99.5), true, false),
            Ok(Some(gap.id))
        );

        // LongExteriorShortcut
        sup.begin_step(1, "move_player");
        sup.begin_leg(0);
        let cut = sup
            .request_intervention(
                1,
                0,
                "move_player",
                InterventionKind::LongExteriorShortcut,
                "long_exterior",
                0.5,
                world_at(0.0, 0.0, 0.0),
                world_at(11_000.0, 0.0, 400.0),
                Some(15_000.0),
                2,
                Some(99.5),
                &ctx,
                json!({}),
            )
            .unwrap();
        assert_eq!(
            sup.verify_next_frame(
                Space::World(0x3C),
                [11_000.0, 0.0, 400.0],
                Some(99.5),
                true,
                false
            ),
            Ok(Some(cut.id))
        );

        let summary = sup.summary_json();
        assert_eq!(summary["counts"]["short_relocations"], 3);
        assert_eq!(summary["counts"]["exterior_cuts"], 1);
        assert_eq!(summary["counts"]["committed"], 4);
        assert_eq!(summary["counts"]["invalidated"], 0);
        assert_eq!(
            summary["interventions"][0]["first_subsequent_interaction"],
            "activate door"
        );
        assert!(!sup.strict_replay_candidate());
        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn interrupted_recovery_persists_intent_and_invalidates_without_counting_route_success() {
        let log_path = temp_log_path("interrupt");
        let mut sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        sup.begin_step(2, "move_player");
        sup.begin_leg(0);
        sup.note_physical_recovery();
        sup.note_physical_recovery();
        sup.request_intervention(
            2,
            0,
            "move_player",
            InterventionKind::ShortForwardRecovery,
            "stall",
            4.5,
            world_at(0.0, 0.0, 0.0),
            world_at(150.0, 0.0, 0.0),
            None,
            10,
            Some(100.0),
            &safe_ctx(),
            json!({}),
        )
        .unwrap();

        // Intent line must already be on disk BEFORE commit verification runs.
        let before_verify = std::fs::read_to_string(&log_path).unwrap();
        let pre_lines: Vec<Value> = before_verify
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(pre_lines.len(), 1);
        assert_eq!(pre_lines[0]["phase"], "intent");

        // Invalid landing (health drop + unexpected state change) invalidates attempt.
        let err = sup
            .verify_next_frame(
                Space::World(0x3C),
                [150.0, 0.0, 0.0],
                Some(80.0),
                true,
                false,
            )
            .unwrap_err();
        assert!(err.contains("health drop"), "unexpected error: {err}");

        let summary = sup.summary_json();
        assert_eq!(summary["counts"]["short_relocations"], 0);
        assert_eq!(summary["counts"]["invalidated"], 1);
        assert_eq!(summary["defects"][0]["recovered"], false);
        assert!(!sup.strict_replay_candidate());

        // Second line is the verification receipt.
        let after_verify = std::fs::read_to_string(&log_path).unwrap();
        let all_lines: Vec<Value> = after_verify
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(all_lines.len(), 2);
        assert_eq!(all_lines[1]["phase"], "verify");
        assert_eq!(all_lines[1]["receipt"]["outcome"], "invalidated");

        // Pose drift and unexpected_state_change also invalidate.
        let _ = sup
            .request_intervention(
                2,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                5.5,
                world_at(0.0, 0.0, 0.0),
                world_at(150.0, 0.0, 0.0),
                None,
                10,
                Some(80.0),
                &safe_ctx(),
                json!({}),
            )
            .unwrap();
        assert!(sup
            .verify_next_frame(
                Space::World(0x3C),
                [400.0, 0.0, 0.0],
                Some(80.0),
                true,
                false
            )
            .is_err());
        let _ = sup
            .request_intervention(
                2,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                6.5,
                world_at(0.0, 0.0, 0.0),
                world_at(150.0, 0.0, 0.0),
                None,
                10,
                Some(80.0),
                &safe_ctx(),
                json!({}),
            )
            .unwrap();
        assert!(sup
            .verify_next_frame(
                Space::World(0x3C),
                [150.0, 0.0, 0.0],
                Some(80.0),
                true,
                true
            )
            .is_err());
        assert_eq!(sup.summary_json()["counts"]["short_relocations"], 0);
        assert_eq!(sup.summary_json()["counts"]["invalidated"], 3);

        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn exhausted_per_leg_and_per_route_budgets_and_failed_attempts_consume_local_budget() {
        let log_path = temp_log_path("budgets");
        let mut sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        let ctx = safe_ctx();

        // ReturnToSupport: 1 attempt per leg (even a failed placement attempt consumes it).
        sup.begin_step(0, "move_player");
        sup.begin_leg(0);
        let mut unsafe_ctx = ctx;
        unsafe_ctx.sweep_and_landing_safe = false;
        assert_eq!(
            sup.request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ReturnToSupport,
                "wedged",
                4.0,
                world_at(0.0, 0.0, 0.0),
                world_at(100.0, 0.0, 0.0),
                None,
                1,
                None,
                &unsafe_ctx,
                json!({}),
            )
            .unwrap_err(),
            RefusalReason::UnsupportedOrUnsafeLanding
        );
        assert_eq!(
            sup.request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ReturnToSupport,
                "wedged",
                4.5,
                world_at(0.0, 0.0, 0.0),
                world_at(100.0, 0.0, 0.0),
                None,
                1,
                None,
                &ctx,
                json!({}),
            )
            .unwrap_err(),
            RefusalReason::LegBudgetExhausted
        );

        // ShortForwardRecovery: 3 attempts / leg, failed attempt consumes 1 of 3.
        sup.note_physical_recovery();
        sup.note_physical_recovery();
        assert_eq!(
            sup.request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                5.0,
                world_at(0.0, 0.0, 0.0),
                world_at(150.0, 0.0, 0.0),
                None,
                1,
                None,
                &unsafe_ctx,
                json!({}),
            )
            .unwrap_err(),
            RefusalReason::UnsupportedOrUnsafeLanding
        );
        for i in 0..2 {
            let x = (i as f32) * 150.0;
            sup.request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                5.5 + i as f64,
                world_at(x, 0.0, 0.0),
                world_at(x + 150.0, 0.0, 0.0),
                None,
                1,
                None,
                &ctx,
                json!({}),
            )
            .unwrap();
            sup.verify_next_frame(Space::World(0x3C), [x + 150.0, 0.0, 0.0], Some(100.0), true, false)
                .unwrap();
        }
        assert_eq!(
            sup.request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                8.0,
                world_at(300.0, 0.0, 0.0),
                world_at(450.0, 0.0, 0.0),
                None,
                1,
                None,
                &ctx,
                json!({}),
            )
            .unwrap_err(),
            RefusalReason::LegBudgetExhausted
        );

        // ShortForwardRecovery leg total distance cap (600u default; tightened to 350u here).
        let cfg = AssistanceConfig {
            short_recovery_max_leg_dist: 350.0,
            ..AssistanceConfig::default()
        };
        let mut dist_sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            cfg,
            Some(log_path.clone()),
        );
        dist_sup.begin_step(0, "move_player");
        dist_sup.begin_leg(0);
        dist_sup.note_physical_recovery();
        dist_sup.note_physical_recovery();
        dist_sup
            .request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                4.0,
                world_at(0.0, 0.0, 0.0),
                world_at(200.0, 0.0, 0.0),
                None,
                1,
                None,
                &ctx,
                json!({}),
            )
            .unwrap();
        dist_sup
            .verify_next_frame(Space::World(0x3C), [200.0, 0.0, 0.0], Some(100.0), true, false)
            .unwrap();
        assert_eq!(
            dist_sup
                .request_intervention(
                    0,
                    0,
                    "move_player",
                    InterventionKind::ShortForwardRecovery,
                    "stall",
                    5.0,
                    world_at(200.0, 0.0, 0.0),
                    world_at(400.0, 0.0, 0.0),
                    None,
                    1,
                    None,
                    &ctx,
                    json!({}),
                )
                .unwrap_err(),
            RefusalReason::LegBudgetExhausted
        );

        // Route ceiling: 12 successful short relocations.
        let mut route_sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        for leg in 0..12 {
            route_sup.begin_step(leg, "move_player");
            route_sup.begin_leg(0);
            route_sup.note_physical_recovery();
            route_sup.note_physical_recovery();
            route_sup
                .request_intervention(
                    leg,
                    0,
                    "move_player",
                    InterventionKind::ShortForwardRecovery,
                    "stall",
                    4.0,
                    world_at(0.0, 0.0, 0.0),
                    world_at(100.0, 0.0, 0.0),
                    None,
                    1,
                    None,
                    &ctx,
                    json!({}),
                )
                .unwrap();
            route_sup
                .verify_next_frame(Space::World(0x3C), [100.0, 0.0, 0.0], Some(100.0), true, false)
                .unwrap();
        }
        route_sup.begin_step(12, "move_player");
        route_sup.begin_leg(0);
        route_sup.note_physical_recovery();
        route_sup.note_physical_recovery();
        assert_eq!(
            route_sup
                .request_intervention(
                    12,
                    0,
                    "move_player",
                    InterventionKind::ShortForwardRecovery,
                    "stall",
                    4.0,
                    world_at(0.0, 0.0, 0.0),
                    world_at(100.0, 0.0, 0.0),
                    None,
                    1,
                    None,
                    &ctx,
                    json!({}),
                )
                .unwrap_err(),
            RefusalReason::RouteBudgetExhausted
        );

        // Route ceiling: 3 exterior cuts.
        for req in 0..3 {
            route_sup.begin_step(20 + req, "move_player");
            route_sup.begin_leg(0);
            route_sup
                .request_intervention(
                    20 + req,
                    0,
                    "move_player",
                    InterventionKind::LongExteriorShortcut,
                    "long_cut",
                    1.0,
                    world_at(0.0, 0.0, 0.0),
                    world_at(10_000.0, 0.0, 0.0),
                    Some(15_000.0),
                    1,
                    None,
                    &ctx,
                    json!({}),
                )
                .unwrap();
            route_sup
                .verify_next_frame(Space::World(0x3C), [10_000.0, 0.0, 0.0], Some(100.0), true, false)
                .unwrap();
        }
        route_sup.begin_step(23, "move_player");
        route_sup.begin_leg(0);
        assert_eq!(
            route_sup
                .request_intervention(
                    23,
                    0,
                    "move_player",
                    InterventionKind::LongExteriorShortcut,
                    "long_cut",
                    1.0,
                    world_at(0.0, 0.0, 0.0),
                    world_at(10_000.0, 0.0, 0.0),
                    Some(15_000.0),
                    1,
                    None,
                    &ctx,
                    json!({}),
                )
                .unwrap_err(),
            RefusalReason::RouteBudgetExhausted
        );
        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn safety_gates_reject_stale_geom_doors_triggers_floors_water_followers_and_locks() {
        let cases: Vec<(fn(&mut SafetyContext), [f32; 3], RefusalReason)> = vec![
            (
                |c| c.geometry_revision_matches = false,
                [100.0, 0.0, 0.0],
                RefusalReason::GeometryUnloadedOrStale,
            ),
            (
                |c| c.crosses_door_or_portal = true,
                [100.0, 0.0, 0.0],
                RefusalReason::DoorOrBoundaryProtected,
            ),
            (
                |c| c.crosses_protected_boundary = true,
                [100.0, 0.0, 0.0],
                RefusalReason::DoorOrBoundaryProtected,
            ),
            (
                |c| c.crosses_final_interaction_stance = true,
                [100.0, 0.0, 0.0],
                RefusalReason::DoorOrBoundaryProtected,
            ),
            (
                |_| {},
                [100.0, 0.0, 120.0],
                RefusalReason::LayerMismatch,
            ),
            (
                |c| c.dangerous_water_or_hazard = true,
                [100.0, 0.0, 0.0],
                RefusalReason::DangerousSwimOrHazard,
            ),
            (
                |c| c.active_escort_or_follower = true,
                [100.0, 0.0, 0.0],
                RefusalReason::RequiredEscortOrFollower,
            ),
            (
                |c| c.in_combat = true,
                [100.0, 0.0, 0.0],
                RefusalReason::InCombatOrPursuit,
            ),
            (
                |c| c.in_pursuit = true,
                [100.0, 0.0, 0.0],
                RefusalReason::InCombatOrPursuit,
            ),
            (
                |c| c.criminal_interaction = true,
                [100.0, 0.0, 0.0],
                RefusalReason::CriminalInteraction,
            ),
            (
                |c| c.active_dialogue = true,
                [100.0, 0.0, 0.0],
                RefusalReason::ActiveDialogue,
            ),
            (
                |c| c.movement_locked = true,
                [100.0, 0.0, 0.0],
                RefusalReason::ForcedMovementLocked,
            ),
            (
                |c| c.in_menu = true,
                [100.0, 0.0, 0.0],
                RefusalReason::ActiveMenu,
            ),
            (
                |c| c.timed_challenge = true,
                [100.0, 0.0, 0.0],
                RefusalReason::TimedChallenge,
            ),
            (
                |c| c.corridor_previously_validated = false,
                [100.0, 0.0, 0.0],
                RefusalReason::UnvalidatedCorridor,
            ),
        ];

        let log_path = temp_log_path("safety-gates");
        for (idx, (mutate, to_pos, expected)) in cases.into_iter().enumerate() {
            let mut sup = MovementSupervisor::new(
                Some(PilotNavigationPolicy::Assisted),
                AssistanceConfig::default(),
                Some(log_path.clone()),
            );
            sup.begin_step(idx, "move_player");
            sup.begin_leg(0);
            sup.note_physical_recovery();
            sup.note_physical_recovery();
            let mut ctx = safe_ctx();
            mutate(&mut ctx);
            let actual = sup
                .request_intervention(
                    idx,
                    0,
                    "move_player",
                    InterventionKind::ShortForwardRecovery,
                    "stall",
                    4.5,
                    world_at(0.0, 0.0, 0.0),
                    world_at(to_pos[0], to_pos[1], to_pos[2]),
                    None,
                    1,
                    Some(100.0),
                    &ctx,
                    json!({}),
                )
                .unwrap_err();
            assert_eq!(actual, expected, "case {idx} failed");
        }
        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn assisted_without_log_path_or_complete_safety_evidence_fails_closed() {
        let mut no_log = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            None,
        );
        no_log.begin_step(0, "move_player");
        no_log.note_physical_recovery();
        no_log.note_physical_recovery();
        assert_eq!(
            no_log
                .request_intervention(
                    0,
                    0,
                    "move_player",
                    InterventionKind::ShortForwardRecovery,
                    "stall",
                    4.5,
                    world_at(0.0, 0.0, 0.0),
                    world_at(100.0, 0.0, 0.0),
                    None,
                    1,
                    Some(100.0),
                    &safe_ctx(),
                    json!({}),
                )
                .unwrap_err(),
            RefusalReason::MissingInterventionLog
        );
        assert!(!no_log.has_unresolved_receipt());

        let log_path = temp_log_path("incomplete-safety");
        let mut sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        sup.begin_step(0, "move_player");
        sup.note_physical_recovery();
        sup.note_physical_recovery();
        assert_eq!(
            sup.request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                4.5,
                world_at(0.0, 0.0, 0.0),
                world_at(100.0, 0.0, 0.0),
                None,
                1,
                Some(100.0),
                &SafetyContext::default(),
                json!({}),
            )
            .unwrap_err(),
            RefusalReason::SafetyEvidenceUnavailable
        );
        assert!(!sup.has_unresolved_receipt());
        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn sync_leg_preserves_pre_request_physical_recoveries_and_budget_checkpoint_roundtrips() {
        let log_path = temp_log_path("sync-leg-ckpt");
        let mut sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );

        // Live caller sequence: begin_step -> physical recoveries -> request_intervention without prior begin_leg.
        sup.begin_step(0, "move_player");
        assert_eq!(sup.note_physical_recovery(), 1);
        assert_eq!(sup.note_physical_recovery(), 2);
        let intent = sup
            .request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                4.5,
                world_at(0.0, 0.0, 0.0),
                world_at(120.0, 0.0, 0.0),
                None,
                1,
                Some(100.0),
                &safe_ctx(),
                json!({}),
            )
            .unwrap();
        assert!(sup.has_unresolved_receipt());
        assert_eq!(
            sup.verify_next_frame(Space::World(0x3C), [120.0, 0.0, 0.0], Some(100.0), true, false),
            Ok(Some(intent.id))
        );
        assert!(!sup.has_unresolved_receipt());

        // Switching to leg 1 resets leg counters while keeping route counts.
        sup.sync_leg(0, 1);
        assert_eq!(sup.physical_recoveries(), 0);
        assert_eq!(sup.summary_json()["counts"]["short_relocations"], 1);

        // Save/restore budgets across reload.
        let ckpt = sup.snapshot_budgets();
        let json_ckpt = serde_json::to_string(&ckpt).unwrap();
        let decoded: BudgetCheckpoint = serde_json::from_str(&json_ckpt).unwrap();
        assert_eq!(decoded, ckpt);

        let mut reloaded = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        reloaded.restore_budgets(&decoded);
        assert_eq!(reloaded.summary_json()["counts"]["short_relocations"], 1);
        assert!(!reloaded.strict_replay_candidate());
        assert_eq!(reloaded.snapshot_budgets(), ckpt);

        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn game_travel_refused_blocks_exterior_shortcut_but_allows_interior_local_recovery() {
        let log_path = temp_log_path("travel-refused");
        let mut sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        let mut ctx = safe_ctx();
        ctx.game_travel_refused = true;

        sup.begin_step(0, "move_player");
        sup.note_physical_recovery();
        sup.note_physical_recovery();
        let interior = sup
            .request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "interior_stall",
                4.5,
                interior_at(0.0, 0.0, 0.0),
                interior_at(100.0, 0.0, 0.0),
                None,
                1,
                Some(100.0),
                &ctx,
                json!({}),
            )
            .unwrap();
        assert_eq!(
            sup.verify_next_frame(Space::Interior(0x100), [100.0, 0.0, 0.0], Some(100.0), true, false),
            Ok(Some(interior.id))
        );

        sup.begin_step(1, "move_player");
        assert_eq!(
            sup.request_intervention(
                1,
                0,
                "move_player",
                InterventionKind::LongExteriorShortcut,
                "long_cut",
                1.0,
                world_at(0.0, 0.0, 0.0),
                world_at(10_000.0, 0.0, 0.0),
                Some(15_000.0),
                1,
                Some(100.0),
                &ctx,
                json!({}),
            )
            .unwrap_err(),
            RefusalReason::ProhibitedBypass
        );
        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn missing_post_placement_health_invalidates_receipt_and_marks_attempt_invalidated() {
        let log_path = temp_log_path("missing-health");
        let mut sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        sup.begin_step(0, "move_player");
        sup.note_physical_recovery();
        sup.note_physical_recovery();
        sup.request_intervention(
            0,
            0,
            "move_player",
            InterventionKind::ShortForwardRecovery,
            "stall",
            4.5,
            world_at(0.0, 0.0, 0.0),
            world_at(100.0, 0.0, 0.0),
            None,
            1,
            Some(100.0),
            &safe_ctx(),
            json!({}),
        )
        .unwrap();
        assert!(!sup.attempt_invalidated());
        let err = sup
            .verify_next_frame(Space::World(0x3C), [100.0, 0.0, 0.0], None, true, false)
            .unwrap_err();
        assert!(err.contains("missing post-placement health evidence"), "{err}");
        assert!(sup.attempt_invalidated());
        assert_eq!(sup.summary_json()["counts"]["short_relocations"], 0);
        assert_eq!(sup.summary_json()["counts"]["invalidated"], 1);
        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn budget_checkpoint_file_roundtrip_and_ancestry_mismatch_fails_closed() {
        let log_path = temp_log_path("ckpt-file");
        let ckpt_path = log_path.with_extension("ckpt.json");
        let cfg = AssistanceConfig {
            route_max_short_relocations: 1,
            ..AssistanceConfig::default()
        };
        let mut sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            cfg,
            Some(log_path.clone()),
        );
        sup.set_ancestry_key("route-abc:parent-123");
        sup.begin_step(0, "move_player");
        sup.note_physical_recovery();
        sup.note_physical_recovery();
        let intent = sup
            .request_intervention(
                0,
                0,
                "move_player",
                InterventionKind::ShortForwardRecovery,
                "stall",
                4.5,
                world_at(0.0, 0.0, 0.0),
                world_at(100.0, 0.0, 0.0),
                None,
                1,
                Some(100.0),
                &safe_ctx(),
                json!({}),
            )
            .unwrap();
        sup.verify_next_frame(Space::World(0x3C), [100.0, 0.0, 0.0], Some(100.0), true, false)
            .unwrap();
        assert_eq!(intent.id, 1);
        let gen1 = sup
            .save_budget_checkpoint(&ckpt_path, 0, "parent-digest-1", Some("child-digest-1"))
            .unwrap();
        assert_eq!(gen1, 1);

        // Failed save (parent is an existing regular file) does NOT advance generation.
        let bad_path = log_path.join("nested").join("ckpt.json");
        assert!(sup
            .save_budget_checkpoint(&bad_path, 1, "parent-digest-1", Some("child-digest-2"))
            .is_err());
        assert_eq!(sup.snapshot_budgets().save_generation, 1);

        // Corrupt / missing / wrong ancestry / wrong child digest / wrong step / stale gen fail closed.
        let mut wrong = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            cfg,
            Some(log_path.clone()),
        );
        assert!(wrong
            .load_budget_checkpoint(
                &log_path.with_extension("missing.json"),
                "route-abc:parent-123",
                Some("child-digest-1"),
                Some(0),
                Some(1),
            )
            .is_err());
        let corrupt_path = log_path.with_extension("corrupt.json");
        std::fs::write(&corrupt_path, b"{not valid json").unwrap();
        assert!(wrong
            .load_budget_checkpoint(
                &corrupt_path,
                "route-abc:parent-123",
                Some("child-digest-1"),
                Some(0),
                Some(1),
            )
            .is_err());
        let _ = std::fs::remove_file(&corrupt_path);
        assert!(wrong
            .load_budget_checkpoint(
                &ckpt_path,
                "route-xyz:parent-999",
                Some("child-digest-1"),
                Some(0),
                Some(1),
            )
            .unwrap_err()
            .contains("ancestry mismatch"));
        assert!(wrong
            .load_budget_checkpoint(
                &ckpt_path,
                "route-abc:parent-123",
                Some("parent-digest-1"),
                Some(0),
                Some(1),
            )
            .unwrap_err()
            .contains("save digest mismatch"));
        assert!(wrong
            .load_budget_checkpoint(
                &ckpt_path,
                "route-abc:parent-123",
                Some("wrong-child"),
                Some(0),
                Some(1),
            )
            .unwrap_err()
            .contains("save digest mismatch"));
        assert!(wrong
            .load_budget_checkpoint(
                &ckpt_path,
                "route-abc:parent-123",
                Some("child-digest-1"),
                Some(9),
                Some(1),
            )
            .unwrap_err()
            .contains("resume step mismatch"));
        assert!(wrong
            .load_budget_checkpoint(
                &ckpt_path,
                "route-abc:parent-123",
                Some("child-digest-1"),
                Some(0),
                Some(2),
            )
            .unwrap_err()
            .contains("generation stale"));
        assert_eq!(wrong.summary_json()["counts"]["short_relocations"], 0);

        // Matching ancestry, child save digest, step, and generation restores consumed route budget.
        let mut reloaded = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            cfg,
            Some(log_path.clone()),
        );
        let loaded_gen = reloaded
            .load_budget_checkpoint(
                &ckpt_path,
                "route-abc:parent-123",
                Some("child-digest-1"),
                Some(0),
                Some(1),
            )
            .unwrap();
        assert_eq!(loaded_gen, 1);
        assert_eq!(reloaded.summary_json()["counts"]["short_relocations"], 1);
        reloaded.begin_step(1, "move_player");
        reloaded.note_physical_recovery();
        reloaded.note_physical_recovery();
        assert_eq!(
            reloaded
                .request_intervention(
                    1,
                    0,
                    "move_player",
                    InterventionKind::ShortForwardRecovery,
                    "stall",
                    4.5,
                    world_at(0.0, 0.0, 0.0),
                    world_at(100.0, 0.0, 0.0),
                    None,
                    1,
                    Some(100.0),
                    &safe_ctx(),
                    json!({}),
                )
                .unwrap_err(),
            RefusalReason::RouteBudgetExhausted
        );

        let _ = std::fs::remove_file(&ckpt_path);
        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn staged_transactional_checkpoint_preserves_authoritative_file_until_commit() {
        let log_path = temp_log_path("staged-ckpt");
        let auth_path = log_path.with_extension("auth.json");
        let stage_path = log_path.with_extension("stage.json");
        let mut sup = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        sup.set_ancestry_key("route-stage");
        let gen1 = sup
            .save_budget_checkpoint(&auth_path, 0, "parent-0", Some("child-0"))
            .unwrap();
        assert_eq!(gen1, 1);

        // Stage gen2, simulate game SaveLoad failure -> discard staging file.
        let staged_gen = sup
            .stage_budget_checkpoint(&stage_path, 2, "parent-0", Some("child-1"))
            .unwrap();
        assert_eq!(staged_gen, 2);
        assert_eq!(sup.snapshot_budgets().save_generation, 1);
        let _ = std::fs::remove_file(&stage_path);

        let mut check = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        assert_eq!(
            check
                .load_budget_checkpoint(&auth_path, "route-stage", Some("child-0"), Some(0), Some(1))
                .unwrap(),
            1
        );

        // Stage gen2 again and commit on simulated SaveLoad success.
        let staged_gen2 = sup
            .stage_budget_checkpoint(&stage_path, 2, "parent-0", Some("child-2"))
            .unwrap();
        assert_eq!(
            sup.commit_staged_checkpoint(&stage_path, &auth_path, staged_gen2)
                .unwrap(),
            2
        );
        assert_eq!(sup.snapshot_budgets().save_generation, 2);
        assert_eq!(
            check
                .load_budget_checkpoint(&auth_path, "route-stage", Some("child-2"), Some(2), Some(2))
                .unwrap(),
            2
        );

        let _ = std::fs::remove_file(&stage_path);
        let _ = std::fs::remove_file(&auth_path);
        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn prepared_state_and_assisted_sessions_are_never_campaign_certification_eligible() {
        let log_path = temp_log_path("prepared-cert");
        let ckpt_path = log_path.with_extension("ckpt.json");

        let strict_clean = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Strict),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        assert!(strict_clean.campaign_certification_eligible());
        assert_eq!(strict_clean.summary_json()["campaign_certification_eligible"], true);

        let mut strict_prepared = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Strict),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        strict_prepared.set_ancestry_key("route-prep");
        strict_prepared.mark_prepared_state(2);
        assert!(strict_prepared.is_prepared());
        assert!(!strict_prepared.campaign_certification_eligible());
        assert_eq!(strict_prepared.summary_json()["prepared_state"], true);
        assert_eq!(strict_prepared.summary_json()["prepared_entries_applied"], 2);
        assert_eq!(
            strict_prepared.summary_json()["campaign_certification_eligible"],
            false
        );

        // Descendant loaded from a prepared checkpoint remains prepared and ineligible.
        strict_prepared
            .save_budget_checkpoint(&ckpt_path, 0, "prep-parent", Some("prep-child"))
            .unwrap();
        let mut descendant = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Strict),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        descendant
            .load_budget_checkpoint(&ckpt_path, "route-prep", Some("prep-child"), Some(0), Some(1))
            .unwrap();
        assert!(descendant.is_prepared());
        assert!(!descendant.campaign_certification_eligible());

        // Zero-assist Assisted session is still NOT campaign certification eligible.
        let assisted_zero = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        assert!(assisted_zero.strict_replay_candidate());
        assert!(!assisted_zero.campaign_certification_eligible());

        let _ = std::fs::remove_file(&ckpt_path);
        let _ = std::fs::remove_file(&log_path);
    }

    #[test]
    fn sha256_and_route_ancestry_key_match_vectors_and_distinguish_all_inputs() {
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

        let base_cfg = AssistanceConfig::default();
        let k0 = compute_route_ancestry_key(
            "route",
            r#"[{"op":"move"}]"#,
            "save-a",
            Some(PilotNavigationPolicy::Assisted),
            &base_cfg,
        );
        // Same name and length, different action JSON.
        let k_action = compute_route_ancestry_key(
            "route",
            r#"[{"op":"wait"}]"#,
            "save-a",
            Some(PilotNavigationPolicy::Assisted),
            &base_cfg,
        );
        let k_save = compute_route_ancestry_key(
            "route",
            r#"[{"op":"move"}]"#,
            "save-b",
            Some(PilotNavigationPolicy::Assisted),
            &base_cfg,
        );
        let k_policy = compute_route_ancestry_key(
            "route",
            r#"[{"op":"move"}]"#,
            "save-a",
            Some(PilotNavigationPolicy::Strict),
            &base_cfg,
        );
        let k_cfg = compute_route_ancestry_key(
            "route",
            r#"[{"op":"move"}]"#,
            "save-a",
            Some(PilotNavigationPolicy::Assisted),
            &AssistanceConfig {
                short_recovery_max_step: 150.0,
                ..base_cfg
            },
        );
        for other in [&k_action, &k_save, &k_policy, &k_cfg] {
            assert_ne!(&k0, other);
        }
    }

    #[test]
    fn swept_cells_and_trigger_intersection_catch_corner_and_grazing_paths() {
        let cells = swept_exterior_cells([4090.0, 4090.0], [4102.0, 4102.0], 22.0);
        assert_eq!(cells, vec![(0, 0), (0, 1), (1, 0), (1, 1)]);

        // Thin box trigger placed midway between two points; capsule radius grazes it.
        let shape = nvf_play::script_events::TriggerShape {
            pos: [12.0, 20.0, 64.0],
            rot: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            scale: 1.0,
            kind: nvf_play::script_events::TriggerKind::Box {
                half_extents: [2.0, 2.0, 32.0],
            },
        };
        assert!(swept_trigger_intersects(
            &shape,
            [0.0, 0.0, 0.0],
            [24.0, 0.0, 0.0],
            22.0,
            128.0
        ));
        assert!(!swept_trigger_intersects(
            &shape,
            [0.0, 200.0, 0.0],
            [24.0, 200.0, 0.0],
            22.0,
            128.0
        ));
    }

    #[test]
    fn player_hit_confirmed_rejects_unattributed_or_npc_damage() {
        // NPC hit + health drop without player_hit_serial advance -> None.
        assert_eq!(
            player_hit_confirmed(3, 3, 0, 0, true, 100.0, 80.0, false),
            None
        );
        // Unattributed OnHit without serial or object hit advance -> None.
        assert_eq!(
            player_hit_confirmed(5, 5, 2, 2, true, 100.0, 100.0, false),
            None
        );
        // Unrelated damage between press and release -> None.
        assert_eq!(
            player_hit_confirmed(5, 5, 0, 0, true, 100.0, 10.0, true),
            None
        );
        // Non-lethal player hit.
        assert_eq!(
            player_hit_confirmed(5, 6, 0, 0, true, 100.0, 95.0, false),
            Some((5.0, false))
        );
        // Lethal player hit.
        assert_eq!(
            player_hit_confirmed(5, 6, 0, 0, true, 100.0, 0.0, true),
            Some((100.0, true))
        );
        // Non-actor object hit.
        assert_eq!(
            player_hit_confirmed(0, 0, 1, 2, false, 0.0, 0.0, false),
            Some((0.0, false))
        );
    }

    #[test]
    fn omitted_legacy_policy_preserves_existing_fallbacks_and_zero_assist_is_strict_candidate() {
        let mut legacy = MovementSupervisor::new(None, AssistanceConfig::default(), None);
        assert!(!legacy.is_active());
        assert!(!legacy.is_strict());
        assert!(!legacy.is_assisted());
        assert!(legacy.authorize_legacy_put(0, 0, "move_player", "legacy_site"));
        assert!(legacy.allow_headless_fallback(0, 0, "hit", "legacy"));
        assert!(legacy.allow_lock_skill_bypass(0, 0, "pick_lock"));
        assert!(!legacy.strict_replay_candidate());

        let mut clean_assisted = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            None,
        );
        clean_assisted.record_playable_frame(2.0, false, true, world_at(0.0, 0.0, 0.0), true, 1);
        clean_assisted.record_playable_frame(1.5, true, false, world_at(0.0, 0.0, 0.0), true, 1);
        assert!(clean_assisted.strict_replay_candidate());
        let summary = clean_assisted.summary_json();
        assert_eq!(summary["move_seconds"], 2.0);
        assert_eq!(summary["wait_seconds"], 1.5);
        assert_eq!(summary["strict_replay_candidate"], true);

        // Recording an unlogged put attempt disqualifies strict replay candidacy.
        clean_assisted.record_unlogged_put_attempt(3, "move_player", "sneaky_put");
        assert!(!clean_assisted.strict_replay_candidate());
        assert_eq!(clean_assisted.summary_json()["unlogged_put_attempts"], 1);
    }

    #[test]
    fn prepared_strict_and_assisted_to_strict_descendants_remain_ineligible_and_unknown_lineage_fails_closed() {
        let log_path = temp_log_path("lineage");
        let assisted_save = log_path.with_extension("assisted.nvfsave");
        let prepared_save = log_path.with_extension("prepared.nvfsave");
        let clean_save = log_path.with_extension("clean.nvfsave");
        let missing_save = log_path.with_extension("missing.nvfsave");

        // 1. Assisted (zero interventions) -> Strict descendant stays ineligible.
        let assisted = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Assisted),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        let assisted_sidecar = assisted
            .write_save_provenance(&assisted_save, "sha-assisted", "sha-root")
            .unwrap();
        assert_eq!(
            assisted_sidecar,
            provenance_sidecar_path(&assisted_save)
        );
        let mut from_assisted = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Strict),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        from_assisted.inherit_parent_provenance(&assisted_save, "sha-assisted");
        assert_eq!(from_assisted.summary_json()["lineage_verified"], true);
        assert_eq!(from_assisted.summary_json()["ancestor_assisted"], true);
        assert!(!from_assisted.campaign_certification_eligible());

        // 2. Strict + prepared -> Strict descendant inherits prepared taint & stays ineligible.
        let mut prepared = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Strict),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        prepared.mark_prepared_state(1);
        let prepared_sidecar = prepared
            .write_save_provenance(&prepared_save, "sha-prepared", "sha-root")
            .unwrap();
        let mut from_prepared = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Strict),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        from_prepared.inherit_parent_provenance(&prepared_save, "sha-prepared");
        assert!(from_prepared.is_prepared());
        assert!(!from_prepared.campaign_certification_eligible());

        // 3. Unknown lineage (no sidecar) or mismatched digest fails closed.
        let mut unknown = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Strict),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        unknown.inherit_parent_provenance(&missing_save, "sha-unknown");
        assert_eq!(unknown.summary_json()["lineage_verified"], false);
        assert!(!unknown.campaign_certification_eligible());

        let mut mismatch = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Strict),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        mismatch.inherit_parent_provenance(&prepared_save, "sha-wrong");
        assert_eq!(mismatch.summary_json()["lineage_verified"], false);
        assert!(!mismatch.campaign_certification_eligible());

        // 4. Clean Strict -> Strict descendant remains verified and eligible.
        let clean = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Strict),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        let clean_sidecar = clean
            .write_save_provenance(&clean_save, "sha-clean", "sha-root")
            .unwrap();
        let mut from_clean = MovementSupervisor::new(
            Some(PilotNavigationPolicy::Strict),
            AssistanceConfig::default(),
            Some(log_path.clone()),
        );
        from_clean.inherit_parent_provenance(&clean_save, "sha-clean");
        assert_eq!(from_clean.summary_json()["lineage_verified"], true);
        assert_eq!(from_clean.summary_json()["ancestor_assisted"], false);
        assert!(from_clean.campaign_certification_eligible());

        for p in [assisted_sidecar, prepared_sidecar, clean_sidecar, log_path] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn effective_tes4_navigation_policy_ignores_policy_for_sibling_games() {
        for req in [
            None,
            Some(PilotNavigationPolicy::Assisted),
            Some(PilotNavigationPolicy::Strict),
        ] {
            assert_eq!(
                effective_tes4_navigation_policy(false, req),
                None,
                "sibling-game pilots must ignore navigation policy {req:?}"
            );
            assert_eq!(
                effective_tes4_navigation_policy(true, req),
                req,
                "TES4 pilots must preserve requested policy {req:?}"
            );
        }
    }

    #[test]
    fn opening_hours_wait_requires_oblivion_and_active_policy() {
        assert!(
            !opening_hours_wait_allowed(true, None),
            "omitted-policy TES4 run must retain legacy door-blacklist fallback"
        );
        assert!(!opening_hours_wait_allowed(
            false,
            Some(PilotNavigationPolicy::Assisted)
        ));
        assert!(!opening_hours_wait_allowed(
            false,
            Some(PilotNavigationPolicy::Strict)
        ));
        assert!(opening_hours_wait_allowed(
            true,
            Some(PilotNavigationPolicy::Assisted)
        ));
        assert!(opening_hours_wait_allowed(
            true,
            Some(PilotNavigationPolicy::Strict)
        ));
    }

    #[test]
    fn exterior_exit_redirect_requires_oblivion_active_policy_and_fast_travel() {
        // Legacy TES4 fast-travel pilot with omitted navigation policy must retain Walked::No
        // on interior SearchLimited even when an exterior exit is available.
        assert!(
            !exterior_exit_redirect_allowed(true, None, true),
            "omitted-policy TES4 fast-travel run must not enter exterior-exit redirect"
        );
        assert!(!exterior_exit_redirect_allowed(
            false,
            Some(PilotNavigationPolicy::Assisted),
            true
        ));
        assert!(!exterior_exit_redirect_allowed(
            false,
            Some(PilotNavigationPolicy::Strict),
            true
        ));
        assert!(!exterior_exit_redirect_allowed(
            true,
            Some(PilotNavigationPolicy::Assisted),
            false
        ));
        assert!(exterior_exit_redirect_allowed(
            true,
            Some(PilotNavigationPolicy::Assisted),
            true
        ));
        assert!(exterior_exit_redirect_allowed(
            true,
            Some(PilotNavigationPolicy::Strict),
            true
        ));
    }

    #[test]
    fn wait_quest_stage_matched_preserves_exact_equality_when_policy_omitted() {
        // Under omitted policy (None), a same-frame intermediate stage transition (exact=false,
        // stage_done_now=false -> true) must NOT advance; under active TES4 Assisted or Strict
        // policies, the newly completed intermediate stage is accepted.
        for (policy, expected_second_tick) in [
            (None, false),
            (Some(PilotNavigationPolicy::Assisted), true),
            (Some(PilotNavigationPolicy::Strict), true),
        ] {
            let tes4_policy = effective_tes4_navigation_policy(true, policy).is_some();
            let mut part = 0usize;
            assert!(!crate::pilot::wait_quest_stage_matched(
                tes4_policy,
                false,
                false,
                &mut part
            ));
            assert_eq!(
                crate::pilot::wait_quest_stage_matched(tes4_policy, false, true, &mut part),
                expected_second_tick,
                "policy {policy:?} intermediate-stage transition verdict mismatch"
            );
            // Exact equality always matches regardless of policy.
            assert!(crate::pilot::wait_quest_stage_matched(
                tes4_policy,
                true,
                false,
                &mut part
            ));
        }
    }

    #[test]
    fn wait_step_budget_exhausted_preserves_legacy_deadline_when_policy_omitted() {
        // Elapsed 25s > base_limit (1200/60 = 20s) with only 200 frames (< 1200):
        // omitted-policy TES4 must exhaust at the legacy wall-time deadline (true), while
        // active TES4 policies (Assisted / Strict) keep waiting for frame budget (false)
        // until step_frames >= max_frames or elapsed_secs > cap_secs.
        for (policy, expected_at_25s_200f) in [
            (None, true),
            (Some(PilotNavigationPolicy::Assisted), false),
            (Some(PilotNavigationPolicy::Strict), false),
        ] {
            let tes4_policy = effective_tes4_navigation_policy(true, policy).is_some();
            assert_eq!(
                crate::pilot::wait_step_budget_exhausted(tes4_policy, 25.0, 200, 1200, 5.0, 120.0),
                expected_at_25s_200f,
                "policy {policy:?} deadline mismatch at 25s / 200 frames"
            );
            assert!(
                crate::pilot::wait_step_budget_exhausted(tes4_policy, 25.0, 1200, 1200, 5.0, 120.0),
                "all policies must exhaust once both wall-time and frame budget are reached"
            );
        }
    }
}
