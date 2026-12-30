//! Physics-backed iterative collide-and-slide NPC locomotion, stair stepping,
//! progress-based stall tracking, and standing-NPC push-aside for Native Oblivion (`B86`).
//!
//! Replaces single-sweep rollback-and-wipe movement with multi-iteration capsule
//! slide-and-step locomotion aligned to `fnv_phys::character::CharacterParams`
//! (`step_height`, `stair_step_height`, `ACTOR_MAX_SLOPE_DEG`, `no_dynamic`, and
//! `TRIGGER` / `actor_volumes` layer exclusions).

use fnv_phys::{Filter, Key, Owner};
use nvf_play::phys::PhysState;

/// Minimum upward normal Z for NPC walkable floor support, aligned to
/// `fnv_phys::character::ACTOR_MAX_SLOPE_DEG` (`56°`, `cos(56°) ≈ 0.559`) [design].
pub const NPC_MIN_WALKABLE_NORMAL_Z: f32 = 0.56;

/// Maximum downward step per single walking tick without `ALLOW_FALLS` [design].
pub const NPC_MAX_STEP_DOWN: f32 = 64.0;

/// Maximum collide-and-slide iterations per tick [design].
const MAX_SLIDE_ITERS: usize = 3;

/// Skin separation pushed along horizontal wall normals during sliding [design].
const SLIDE_SKIN: f32 = 0.5;

/// Rolling window duration (seconds) for [`StallTracker`] progress evaluation [design].
pub const STALL_WINDOW_SECS: f32 = 0.55;

/// Minimum accumulated desired horizontal travel (game units) before evaluating a stall [design].
const STALL_MIN_DESIRED_UNITS: f32 = 18.0;

/// Minimum `moved / desired` ratio required to treat sliding motion as making progress [design].
const STALL_MIN_PROGRESS_RATIO: f32 = 0.18;

/// Builds the canonical Oblivion NPC movement/grounding physics filter:
/// - Excludes actors (`no_actors: true`),
/// - Excludes loose dynamic clutter (`no_dynamic: true`, so apples/bowls never trap NPCs),
/// - Excludes `character_ignores`, `actor_volumes`, and `TRIGGER` volumes (so NPC feet
///   never snap onto trigger boxes or invisible collision shells),
/// - Excludes caller-specified `exclude_refs` (e.g. authorized openable doors).
pub fn npc_movement_filter(exclude_refs: &[u32]) -> Filter {
    let mut exclude_layers = fnv_phys::layers::character_ignores()
        .union(fnv_phys::layers::actor_volumes());
    exclude_layers.insert(fnv_phys::layers::TRIGGER);
    let exclude = if exclude_refs.is_empty() {
        Vec::new()
    } else {
        exclude_refs.iter().copied().map(Key::Ref).collect()
    };
    Filter {
        no_actors: true,
        no_dynamic: true,
        exclude,
        exclude_layers,
        ..Default::default()
    }
}

/// Computes `(step_lift, body_height)` for a step-lifted NPC body capsule aligned to
/// `nvf_play::phys::npc_params`.
pub fn npc_body_envelope(radius: f32, height: f32) -> (f32, f32) {
    let params = nvf_play::phys::npc_params(Some(height));
    let step_lift = params
        .stair_step_height
        .max(params.step_height)
        .min(height * 0.28)
        .max(1.0);
    let body_height = (height - step_lift).max(radius * 2.0);
    (step_lift, body_height)
}

/// Samples walkable static/terrain floor beneath `pos`, tolerating vertical stair risers
/// via `±10u` tread offset along `chord_dir_xy` and strictly ignoring `TRIGGER` volumes
/// and dynamic clutter.
pub fn ground_feet(
    phys: &mut PhysState,
    pos: [f32; 3],
    up: f32,
    down: f32,
    chord_dir_xy: [f32; 2],
    exclude_refs: &[u32],
) -> Option<fnv_phys::RayHit> {
    if phys.world.fixed_bounds().is_none() || !pos.iter().all(|v| v.is_finite()) {
        return None;
    }
    let filter = npc_movement_filter(exclude_refs);
    let q = phys.world.queries_no_hitvol();
    let probe_z = pos[2] + up;
    let max_dist = (up + down).max(1.0);
    let center = q.ray([pos[0], pos[1], probe_z], [0.0, 0.0, -1.0], max_dist, &filter)?;
    if center.normal[2] >= NPC_MIN_WALKABLE_NORMAL_Z {
        return Some(center);
    }
    // Riser/bevel fallback: probe ±10u along travel direction to catch adjacent stair tread.
    let dir_len = chord_dir_xy[0].hypot(chord_dir_xy[1]);
    let offsets: [[f32; 2]; 4] = if dir_len > 1e-3 {
        let ux = chord_dir_xy[0] / dir_len;
        let uy = chord_dir_xy[1] / dir_len;
        [[ux * 10.0, uy * 10.0], [-ux * 10.0, -uy * 10.0], [-uy * 10.0, ux * 10.0], [uy * 10.0, -ux * 10.0]]
    } else {
        [[10.0, 0.0], [-10.0, 0.0], [0.0, 10.0], [0.0, -10.0]]
    };
    let mut best: Option<fnv_phys::RayHit> = None;
    for [ox, oy] in offsets {
        if let Some(cand) = q.ray([pos[0] + ox, pos[1] + oy, probe_z], [0.0, 0.0, -1.0], max_dist, &filter) {
            let dz = cand.point[2] - pos[2];
            if cand.normal[2] >= NPC_MIN_WALKABLE_NORMAL_Z && dz >= -down && dz <= up {
                let better = best.as_ref().is_none_or(|b| {
                    (cand.point[2] - pos[2]).abs() < (b.point[2] - pos[2]).abs()
                });
                if better {
                    best = Some(cand);
                }
            }
        }
    }
    best
}

/// If an actor is suspended in mid-air (no walkable floor within `48u` beneath its feet)
/// above a walkable floor within `max_drop` inside the same `SBSP` SubSpace with an
/// unobstructed vertical capsule shaft, returns the verified landing floor Z [design].
///
/// Strictly returns `None` for grounded actors (`floor_z >= pos[2] - 48.0`), across
/// isolated `SBSP` SubSpace boundaries, or when any solid floor/ceiling blocks the shaft.
pub fn find_airborne_landing_z(
    phys: &mut PhysState,
    pos: [f32; 3],
    radius: f32,
    height: f32,
    max_drop: f32,
    exclude_refs: &[u32],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<f32> {
    airborne_landing_z_inner(phys, pos, radius, height, 48.0, max_drop, exclude_refs, subspaces)
}

/// Continues an already-active airborne recovery descent down to actual ground support
/// (`dz >= -0.5`), rechecking floor support, `SBSP` isolation, and the remaining vertical
/// capsule shaft every tick [design].
pub fn continue_airborne_landing_z(
    phys: &mut PhysState,
    pos: [f32; 3],
    radius: f32,
    height: f32,
    max_drop: f32,
    exclude_refs: &[u32],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<f32> {
    airborne_landing_z_inner(phys, pos, radius, height, -0.5, max_drop, exclude_refs, subspaces)
}

#[allow(clippy::too_many_arguments)]
fn airborne_landing_z_inner(
    phys: &mut PhysState,
    pos: [f32; 3],
    radius: f32,
    height: f32,
    min_drop: f32,
    max_drop: f32,
    exclude_refs: &[u32],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<f32> {
    if phys.world.fixed_bounds().is_none()
        || !pos.iter().all(|v| v.is_finite())
        || !radius.is_finite()
        || !height.is_finite()
        || !max_drop.is_finite()
        || radius <= 0.0
        || height <= 0.0
        || max_drop <= min_drop.max(0.0)
    {
        return None;
    }
    let ray_lift = if min_drop > 0.0 { min_drop } else { 8.0 };
    let filter = npc_movement_filter(exclude_refs);
    let q = phys.world.queries_no_hitvol();
    let hit = q.ray(
        [pos[0], pos[1], pos[2] + ray_lift],
        [0.0, 0.0, -1.0],
        max_drop + ray_lift,
        &filter,
    )?;
    if hit.normal[2] < NPC_MIN_WALKABLE_NORMAL_Z {
        return None;
    }
    let dz = pos[2] - hit.point[2];
    let below_min = if min_drop > 0.0 { dz <= min_drop } else { dz < min_drop };
    if below_min || dz > max_drop {
        return None;
    }
    let landing = [pos[0], pos[1], hit.point[2]];
    if !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, pos, landing) {
        return None;
    }
    if (pos[2] - landing[2]).abs() > 0.5 {
        let shaft_filter = crate::steering::static_nav_filter(&[], &[]);
        if q.sweep_capsule(
            [pos[0], pos[1], pos[2] + 1.0],
            [pos[0], pos[1], landing[2] + 1.0],
            radius,
            height,
            &shaft_filter,
        )
        .is_some()
        {
            return None;
        }
    }
    Some(landing[2])
}

/// Verifies continuous walkable floor support from `from` to horizontal target `(to_x, to_y)`,
/// returning the resolved landing Z when safe and `None` over a cliff, sheer drop, or void.
pub fn verify_step_floor(
    phys: &mut PhysState,
    from: [f32; 3],
    to_xy: [f32; 2],
    step_lift: f32,
    exclude_refs: &[u32],
) -> Option<f32> {
    if phys.world.fixed_bounds().is_none() {
        return Some(from[2]);
    }
    let filter = npc_movement_filter(exclude_refs);
    verify_step_floor_with_filter(phys, from, to_xy, step_lift, &filter)
}

pub(crate) fn verify_step_floor_with_filter(
    phys: &mut PhysState,
    from: [f32; 3],
    to_xy: [f32; 2],
    step_lift: f32,
    filter: &Filter,
) -> Option<f32> {
    if phys.world.fixed_bounds().is_none() {
        return Some(from[2]);
    }
    let dx = to_xy[0] - from[0];
    let dy = to_xy[1] - from[1];
    let length = dx.hypot(dy);
    if !length.is_finite() || length > 4096.0 {
        return None;
    }
    let q = phys.world.queries_no_hitvol();
    let samples = (length / 12.0).ceil().clamp(1.0, 64.0) as usize;
    let chord_dir = if length > 1e-3 { [dx / length, dy / length] } else { [0.0, 0.0] };
    // Separate downward probe start height (`probe_up`) from maximum accepted single-step rise
    // (`max_step_rise = step_lift`) so probes cleanly detect a 42u table/ledge above `cur_z`
    // and strictly reject it for both tall and small actors!
    let probe_up = step_lift + 24.0;
    let max_step_rise = step_lift;
    let mut cur_z = from[2];

    for i in 1..=samples {
        let t = i as f32 / samples as f32;
        let px = from[0] + dx * t;
        let py = from[1] + dy * t;
        let probe_z = cur_z + probe_up;
        let hit = crate::steering::sample_walkable_floor(&q, px, py, probe_z, chord_dir, cur_z, filter)?;
        let dz = hit.point[2] - cur_z;
        if hit.normal[2] < NPC_MIN_WALKABLE_NORMAL_Z || dz < -NPC_MAX_STEP_DOWN || dz > max_step_rise {
            return None;
        }
        cur_z = hit.point[2];
    }
    Some(cur_z)
}

/// Outcome of one physics-backed swept NPC locomotion step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SweptStepOutcome {
    /// Final accepted world feet pose.
    pub pos: [f32; 3],
    /// Actual horizontal distance moved from `from`.
    pub moved_dist: f32,
    /// Requested horizontal distance from `from` to `desired_to`.
    pub desired_dist: f32,
    /// `true` when collide-and-slide redirected the step smoothly around a wall/corner.
    pub slid: bool,
    /// `true` when solid obstacles prevented meaningful advance (`moved < 15% desired`).
    pub blocked: bool,
    /// First blocking collider owner encountered during the sweep (e.g. a closed door).
    pub hit_owner: Option<Owner>,
    /// Horizontal surface normal of the first blocking obstacle (for persistent wall-follow).
    pub hit_normal: Option<[f32; 2]>,
    /// `Some(door_ref)` if the step stopped specifically at an authorized door in `stop_on_doors`.
    pub hit_authorized_door: Option<u32>,
}

/// Steps an Oblivion NPC capsule from `from` toward `desired_to` using iterative
/// collide-and-slide + automatic `stair_step_height` climbing + walkable ground grounding.
///
/// - `exclude_refs`: refs ignored completely during sweeping (e.g., already-swinging doors).
/// - `stop_on_doors`: closed authorized doors where the NPC should halt cleanly in front of
///   the door and emit `hit_authorized_door` instead of sliding sideways into the doorframe.
#[allow(clippy::too_many_arguments)]
pub fn step_npc_swept(
    phys: &mut PhysState,
    from: [f32; 3],
    desired_to: [f32; 3],
    radius: f32,
    height: f32,
    exclude_refs: &[u32],
    stop_on_doors: &[u32],
) -> SweptStepOutcome {
    let dx = desired_to[0] - from[0];
    let dy = desired_to[1] - from[1];
    let desired_dist = dx.hypot(dy);
    if !desired_dist.is_finite() || desired_dist <= 1e-4 {
        return SweptStepOutcome {
            pos: desired_to,
            moved_dist: 0.0,
            desired_dist: 0.0,
            slid: false,
            blocked: false,
            hit_owner: None,
            hit_normal: None,
            hit_authorized_door: None,
        };
    }
    if phys.world.fixed_bounds().is_none() {
        return SweptStepOutcome {
            pos: desired_to,
            moved_dist: desired_dist,
            desired_dist,
            slid: false,
            blocked: false,
            hit_owner: None,
            hit_normal: None,
            hit_authorized_door: None,
        };
    }

    let (step_lift, body_height) = npc_body_envelope(radius, height);
    // Keep `stop_on_doors` SOLID in the sweep filter so we detect them cleanly!
    let sweep_exclude: std::borrow::Cow<'_, [u32]> = if exclude_refs.is_empty()
        || stop_on_doors.is_empty()
        || !exclude_refs.iter().any(|id| stop_on_doors.contains(id))
    {
        std::borrow::Cow::Borrowed(exclude_refs)
    } else {
        std::borrow::Cow::Owned(
            exclude_refs
                .iter()
                .copied()
                .filter(|id| !stop_on_doors.contains(id))
                .collect(),
        )
    };
    let filter = npc_movement_filter(&sweep_exclude);

    let interior = matches!(phys.space, nvf_play::phys::cells::Space::Interior(_));
    let mut cur = from;
    let mut rem = [dx, dy];
    let mut slid = false;
    let mut first_owner: Option<Owner> = None;
    let mut first_normal: Option<[f32; 2]> = None;

    for _iter in 0..MAX_SLIDE_ITERS {
        let rem_len = rem[0].hypot(rem[1]);
        if !rem_len.is_finite() || rem_len <= 0.05 {
            break;
        }
        let target_xy = [cur[0] + rem[0], cur[1] + rem[1]];
        let sweep_from = [cur[0], cur[1], cur[2] + step_lift];
        let sweep_to = [target_xy[0], target_xy[1], cur[2] + step_lift];
        let hit_opt = {
            let q = phys.world.queries_no_hitvol();
            q.sweep_capsule(sweep_from, sweep_to, radius, body_height, &filter).filter(|hit| {
                // [design] A sloped supporting mesh may touch the lifted
                // hemisphere at time zero. Permit only shallow separation
                // from a walkable face. The reverse cast starts beyond the
                // overlap even for sub-unit ticks, without extending motion.
                let Owner::Ref { form_id, layer: fnv_phys::layers::STATIC | fnv_phys::layers::TERRAIN, .. } = hit.owner else {
                    return true;
                };
                // A rig can start a tick already touching a vertical building
                // face. Permit shallow separation only, never travel into it.
                let lateral = interior && hit.normal[2].abs() < NPC_MIN_WALKABLE_NORMAL_Z
                    && rem[0] * hit.normal[0] + rem[1] * hit.normal[1] > 0.8 * rem_len;
                if hit.fraction > 0. || (!lateral && hit.normal[2] < NPC_MIN_WALKABLE_NORMAL_Z)
                    || rem[0] * hit.normal[0] + rem[1] * hit.normal[1] <= 0.
                    || stop_on_doors.contains(&form_id)
                {
                    return true;
                }
                let span = rem_len.max(radius * 0.5);
                let probe = [
                    cur[0] + rem[0] * (span / rem_len),
                    cur[1] + rem[1] * (span / rem_len),
                    sweep_from[2],
                ];
                let Some(back) = q.sweep_capsule(probe, sweep_from, radius, body_height, &filter) else {
                    return true;
                };
                if back.owner != hit.owner || span * (1. - back.fraction) > radius * 0.25
                    || (!lateral && back.normal[2] < NPC_MIN_WALKABLE_NORMAL_Z)
                    || (lateral && (back.normal[2].abs() >= NPC_MIN_WALKABLE_NORMAL_Z
                        || rem[0] * back.normal[0] + rem[1] * back.normal[1] <= 0.8 * rem_len
                        // A single static can own multiple walls. Require a
                        // clear inner sweep even against that same owner.
                        || q.sweep_capsule(sweep_from, probe, radius * 0.75, body_height, &filter).is_some()))
                    || rem[0] * back.normal[0] + rem[1] * back.normal[1] <= 0.
                {
                    return true;
                }
                // The initial contact must not hide a different solid.
                let mut others = npc_movement_filter(&sweep_exclude);
                others.exclude.push(Key::Ref(form_id));
                q.sweep_capsule(sweep_from, sweep_to, radius, body_height, &others).is_some()
            })
        };

        let Some(hit) = hit_opt else {
            // Unobstructed horizontally — confirm continuous walkable floor!
            if let Some(floor_z) = verify_step_floor_with_filter(phys, cur, target_xy, step_lift, &filter) {
                cur = [target_xy[0], target_xy[1], floor_z];
                break;
            }
            // Cliff / parapet drop ahead: reject step safely at `from` without edging off a ledge.
            return SweptStepOutcome {
                pos: from,
                moved_dist: 0.0,
                desired_dist,
                slid: false,
                blocked: true,
                hit_owner: None,
                hit_normal: None,
                hit_authorized_door: None,
            };
        };

        // Check authorized closed door FIRST: halt cleanly before the door without sliding into jambs.
        if let Owner::Ref { form_id, .. } = hit.owner {
            if stop_on_doors.contains(&form_id) {
                let moved = (cur[0] - from[0]).hypot(cur[1] - from[1]);
                return SweptStepOutcome {
                    pos: cur,
                    moved_dist: moved,
                    desired_dist,
                    slid,
                    blocked: true,
                    hit_owner: Some(hit.owner),
                    hit_normal: Some([hit.normal[0], hit.normal[1]]),
                    hit_authorized_door: Some(form_id),
                };
            }
        }

        if first_owner.is_none() {
            first_owner = Some(hit.owner);
        }

        let n_len = hit.normal[0].hypot(hit.normal[1]);
        if n_len <= 0.1 {
            // Nearly vertical/ceiling contact — try stepping slightly lower or abort slide.
            break;
        }
        let nx = hit.normal[0] / n_len;
        let ny = hit.normal[1] / n_len;
        if first_normal.is_none() {
            first_normal = Some([nx, ny]);
        }

        // Advance safely up to contact minus numerical skin.
        let safe_frac = (hit.fraction - (SLIDE_SKIN / rem_len)).clamp(0.0, 1.0);
        if safe_frac * rem_len > 0.1 {
            let adv_xy = [cur[0] + rem[0] * safe_frac, cur[1] + rem[1] * safe_frac];
            if let Some(floor_z) = verify_step_floor(phys, cur, adv_xy, step_lift, &sweep_exclude) {
                cur = [adv_xy[0], adv_xy[1], floor_z];
            }
        }

        // Autostep check for low obstacles slightly above `step_lift` (e.g., irregular stair nosing):
        // ONLY up to `step_lift + 4.0` (strictly rejecting 42u tables!).
        let leftover = [rem[0] * (1.0 - safe_frac), rem[1] * (1.0 - safe_frac)];
        let leftover_len = leftover[0].hypot(leftover[1]);
        if hit.point[2] - cur[2] <= step_lift + 4.0 && leftover_len > 0.1 {
            let high_lift = (step_lift + 6.0).min(height * 0.30);
            let high_body = (height - high_lift).max(radius * 2.0);
            let step_cand_xy = [cur[0] + leftover[0], cur[1] + leftover[1]];
            let high_clear = {
                let q = phys.world.queries_no_hitvol();
                q.sweep_capsule(
                    [cur[0], cur[1], cur[2] + high_lift],
                    [step_cand_xy[0], step_cand_xy[1], cur[2] + high_lift],
                    radius,
                    high_body,
                    &filter,
                )
                .is_none()
            };
            if high_clear {
                if let Some(floor_z) = verify_step_floor(phys, cur, step_cand_xy, step_lift, &sweep_exclude) {
                    if floor_z - cur[2] <= step_lift {
                        cur = [step_cand_xy[0], step_cand_xy[1], floor_z];
                        break;
                    }
                }
            }
        }

        // Project leftover horizontal velocity onto the obstacle's horizontal tangent plane.
        // Reject perpendicular head-on wall hits (`dot_n <= -0.80`) cleanly instead of advancing
        // partway into a flat barrier; only genuine glancing scrapes slide along walls/doorframes.
        let dot_n = (rem[0] * nx + rem[1] * ny) / rem_len;
        if dot_n <= -0.80 {
            return SweptStepOutcome {
                pos: from,
                moved_dist: 0.0,
                desired_dist,
                slid: false,
                blocked: true,
                hit_owner: first_owner,
                hit_normal: first_normal,
                hit_authorized_door: None,
            };
        }
        let into = leftover[0] * nx + leftover[1] * ny;
        let slide_x = leftover[0] - into.min(0.0) * nx + nx * SLIDE_SKIN;
        let slide_y = leftover[1] - into.min(0.0) * ny + ny * SLIDE_SKIN;
        let slide_len = slide_x.hypot(slide_y);
        if slide_len <= 1.0 {
            break;
        }
        // Cap slide magnitude so skin nudge never injects artificial speed.
        let scale = (leftover_len / slide_len).min(1.0);
        rem = [slide_x * scale, slide_y * scale];
        slid = true;
    }

    let moved_dist = (cur[0] - from[0]).hypot(cur[1] - from[1]);
    let blocked = moved_dist < desired_dist * 0.20;
    if blocked {
        return SweptStepOutcome {
            pos: from,
            moved_dist: 0.0,
            desired_dist,
            slid: false,
            blocked: true,
            hit_owner: first_owner,
            hit_normal: first_normal,
            hit_authorized_door: None,
        };
    }
    SweptStepOutcome {
        pos: cur,
        moved_dist,
        desired_dist,
        slid,
        blocked: false,
        hit_owner: first_owner,
        hit_normal: first_normal,
        hit_authorized_door: None,
    }
}

/// Progress-based rolling stall detector replacing brittle single-frame path wiping [design].
///
/// Allows smooth collide-and-slide along furniture, walls, and doorframes without clearing
/// `path_waypoints`, triggering a replan / detour ONLY when actual forward displacement
/// drops below `18%` of requested travel over a sustained `0.55s` window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StallTracker {
    pub window_elapsed: f32,
    pub desired_accum: f32,
    pub moved_accum: f32,
}

impl StallTracker {
    pub fn reset(&mut self) {
        self.window_elapsed = 0.0;
        self.desired_accum = 0.0;
        self.moved_accum = 0.0;
    }

    /// Records one tick's requested and actual horizontal advance.
    /// Returns `true` when a sustained physical stall occurred across the rolling window.
    pub fn record_step(&mut self, dt: f32, desired: f32, moved: f32) -> bool {
        if !dt.is_finite() || dt <= 0.0 || !desired.is_finite() || desired <= 0.05 {
            return false;
        }
        self.window_elapsed += dt;
        self.desired_accum += desired;
        self.moved_accum += if moved.is_finite() && moved > 0.0 { moved } else { 0.0 };

        if self.window_elapsed >= STALL_WINDOW_SECS {
            let stalled = self.desired_accum >= STALL_MIN_DESIRED_UNITS
                && (self.moved_accum / self.desired_accum) < STALL_MIN_PROGRESS_RATIO;
            self.reset();
            return stalled;
        }
        false
    }
}

/// Nudges a standing Oblivion NPC smoothly out of a walker's way when pushed (e.g. player
/// bumping an NPC blocking a doorway), verifying collision and walkable floor via
/// [`step_npc_swept`]. Returns the accepted new position and actual distance moved.
pub fn nudge_pushed_oblivion_npc(
    phys: Option<&mut PhysState>,
    from: [f32; 3],
    push: [f32; 2],
    radius: f32,
    height: f32,
) -> ([f32; 3], f32) {
    let push_len = push[0].hypot(push[1]);
    if !push_len.is_finite() || push_len <= 1e-3 {
        return (from, 0.0);
    }
    let Some(p) = phys else {
        let to = [from[0] + push[0], from[1] + push[1], from[2]];
        return (to, push_len);
    };
    let candidates = [
        [push[0], push[1]],
        [-push[1], push[0]],
        [push[1], -push[0]],
    ];
    let mut best_pos = from;
    let mut best_moved = 0.0_f32;
    for cand in candidates {
        let target = [from[0] + cand[0], from[1] + cand[1], from[2]];
        let res = step_npc_swept(p, from, target, radius, height, &[], &[]);
        if res.moved_dist > best_moved {
            best_pos = res.pos;
            best_moved = res.moved_dist;
            if best_moved >= push_len * 0.5 {
                break;
            }
        }
    }
    (best_pos, best_moved)
}

/// Common-mode visual lift for a biped embedded in a run of stairs.
/// Demand two consecutive descending treads, so a table, flat overhead
/// floor, crate, or wall cannot be mistaken for stair support.
pub fn tread_lift(phys: &mut PhysState, feet: [f32; 3], actor: u32) -> f32 {
    let Some(hit) = ground_feet(phys, feet, 72., 0., [0.; 2], &[actor]) else {
        return 0.;
    };
    let lift = hit.point[2] - feet[2];
    if !(3.0..=64.).contains(&lift) || hit.normal[2] < 0.95 {
        return 0.;
    }
    for dir in [
        bevy::math::Vec2::X,
        -bevy::math::Vec2::X,
        bevy::math::Vec2::Y,
        -bevy::math::Vec2::Y,
    ] {
        let mut top = hit.point;
        let mut steps = 0;
        for _ in 0..2 {
            let at = [top[0] + dir.x * 24., top[1] + dir.y * 24., top[2]];
            let Some(next) = ground_feet(phys, at, 3., 32., [0.; 2], &[actor]) else {
                break;
            };
            if next.normal[2] < 0.95 || !(3.0..=30.).contains(&(top[2] - next.point[2])) {
                break;
            }
            top = next.point;
            steps += 1;
        }
        if steps == 2 {
            return lift;
        }
    }
    0.
}

/// A wide creature can briefly lose capsule support at a terrain seam.
/// Keep a real upward impulse or an unsupported drop in the air.
pub fn supported_gait(phys: &mut PhysState, feet: [f32; 3], actor: u32) -> bool {
    ground_feet(phys, feet, 12., 24., [0.; 2], &[actor])
        .is_some_and(|h| h.normal[2] >= NPC_MIN_WALKABLE_NORMAL_Z)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_phys::{PhysParams, PhysWorld};

    fn test_phys() -> PhysState {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
        phys
    }

    #[test]
    fn t111_depart_slope_without_crossing_solids() {
        for id in [1500, 0x02001034] {
            let mut p = test_phys();
            assert!(p.world.add_static_box(id, [0., 0., -4.], [120., 120., 4.]));
            // Incline reaches just inside the step-lifted lower hemisphere.
            assert!(p.world.add_static_trimesh(
                id + 1,
                &[[6., -80., 33.], [50., -80., 77.], [50., 80., 77.], [6., 80., 33.]],
                &[[0, 1, 2], [0, 2, 3]],
            ));
            p.world.update_queries();
            let step = |p: &mut PhysState, x, doors: &[u32]| {
                step_npc_swept(p, [0.; 3], [x, 0., 0.], 22., 128., &[], doors)
            };
            assert!(step(&mut p, 4., &[]).blocked);
            assert_eq!(step(&mut p, -3., &[id + 1]).hit_authorized_door, Some(id + 1));
            for distance in [1., 3., 9.] {
                assert!((step(&mut p, -distance, &[]).pos[0] + distance).abs() < 0.01);
            }
            assert!(p.world.add_static_box(id + 2, [-25., 0., 64.], [2., 100., 64.]));
            p.world.update_queries();
            assert!(step(&mut p, -9., &[]).blocked);
        }
    }

    #[test]
    fn t91_stationary_stair() {
        let mut p = test_phys();
        for i in 0..5 {
            assert!(p
                .world
                .add_static_box(i + 1, [26. * i as f32, 0., i as f32 * 16. - 6.], [13., 50., 6.]));
        }
        p.world.update_queries();
        let feet = [78., 0., 0.];
        let mut drawn = p.standing_drawn_feet(77, feet, true);
        drawn[2] += tread_lift(&mut p, drawn, 77);
        assert!((drawn[2] - 48.).abs() < 0.1, "{drawn:?}");
        assert_eq!(tread_lift(&mut p, drawn, 77), 0.);
        assert!(p.world.add_static_box(81, [250., 0., 45.], [90., 90., 3.]));
        p.world.update_queries();
        assert_eq!(tread_lift(&mut p, [250., 0., 0.], 77), 0.);
    }

    #[test]
    fn t91_support_on_slopes_and_clear_drops() {
        for degrees in [0_f32, 10., 17., 25.] {
            let mut p = test_phys();
            let h = degrees.to_radians().tan() * 100.;
            assert!(p.world.add_static_trimesh(
                1,
                &[
                    [-100., -100., -h],
                    [100., -100., h],
                    [100., 100., h],
                    [-100., 100., -h]
                ],
                &[[0, 1, 2], [0, 2, 3]]
            ));
            p.world.update_queries();
            for x in [-25., 0., 25.] {
                assert!(supported_gait(&mut p, [x, 0., x * h / 100. + 4.], 77));
                assert!(!supported_gait(&mut p, [x, 0., x * h / 100. + 150.], 77));
            }
        }
    }

    #[test]
    fn swept_locomotion_slides_smoothly_along_angled_wall_and_climbs_stairs() {
        let mut phys = test_phys();
        // Ground floor x in [-100, 500], y in [-100, 300], top at z=0
        assert!(phys.world.add_static_box(1, [200.0, 100.0, -8.0], [300.0, 200.0, 8.0]));
        // Solid wall running along y = 40 (blocking +Y), leaving open corridor along +X!
        assert!(phys.world.add_static_box(2, [200.0, 56.0, 64.0], [200.0, 16.0, 64.0]));
        // 4 climbable stair treads along x = 220..364 rising 22u each (42 deg staircase)
        for i in 0..4u32 {
            let top = (i + 1) as f32 * 22.0;
            let cx = 240.0 + i as f32 * 26.0;
            assert!(phys.world.add_static_box(
                10 + i,
                [cx, -30.0, top * 0.5],
                [14.0, 40.0, top * 0.5],
            ));
        }
        phys.world.update_queries();

        // 1. Walk diagonally into wall at y=40 (dot_n ~ -0.71, AND steeper -0.90):
        //    must slide cleanly along +X instead of freezing at 0 progress!
        let start = [40.0, 16.0, 0.0];
        let desired = [56.0, 36.0, 0.0]; // steeply into y=40 wall
        let res = step_npc_swept(&mut phys, start, desired, 22.0, 128.0, &[], &[]);
        assert!(res.slid, "expected wall slide: {res:?}");
        assert!(res.pos[0] > start[0] + 5.0, "must slide forward along +X: {res:?}");
        assert!(res.pos[1] <= 19.0, "must not penetrate solid wall: {res:?}");

        // 2. Walk smoothly up the 4-tread staircase along y = -30!
        let mut cur = [205.0, -30.0, 0.0];
        for _ in 0..20 {
            let next = [cur[0] + 6.0, -30.0, cur[2]];
            let step = step_npc_swept(&mut phys, cur, next, 22.0, 128.0, &[], &[]);
            cur = step.pos;
        }
        assert!(
            cur[0] >= 310.0 && cur[2] >= 60.0,
            "NPC must smoothly climb 22u stair treads to upper landing, ended at {cur:?}"
        );
    }

    #[test]
    fn swept_locomotion_ignores_trigger_volumes_and_stops_cleanly_at_authorized_doors() {
        let mut phys = test_phys();
        assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [300.0, 200.0, 8.0]));
        // Closed local door collider (ref 77) at x = 100
        assert!(phys.world.add_static_box(77, [100.0, 0.0, 64.0], [8.0, 48.0, 64.0]));
        phys.world.update_queries();

        // Walking into authorized closed door 77 halts cleanly and reports hit_authorized_door = Some(77)
        // WITHOUT sliding sideways into the doorframe.
        let res = step_npc_swept(&mut phys, [60.0, 0.0, 0.0], [110.0, 5.0, 0.0], 22.0, 128.0, &[], &[77]);
        assert_eq!(res.hit_authorized_door, Some(77));
        assert!(res.blocked);
        assert!((res.pos[1] - 0.0).abs() < 2.0, "must not swerve sideways before door");

        // Once door 77 is excluded (swinging/open), NPC walks straight through!
        let open_res = step_npc_swept(&mut phys, [60.0, 0.0, 0.0], [120.0, 0.0, 0.0], 22.0, 128.0, &[77], &[]);
        assert!(!open_res.blocked && open_res.pos[0] >= 119.0, "must walk cleanly through open door: {open_res:?}");
    }

    #[test]
    fn stall_tracker_tolerates_sliding_progress_and_fires_on_sustained_deadlock() {
        let mut tracker = StallTracker::default();
        // Sliding at 40% progress for 1.0s must NEVER trigger a stall/path wipe!
        for _ in 0..10 {
            assert!(!tracker.record_step(0.1, 14.0, 5.6));
        }
        // Genuine deadlock (0% progress across a full 0.55s+ rolling window) triggers cleanly.
        let mut triggered = false;
        for _ in 0..9 {
            if tracker.record_step(0.1, 14.0, 0.0) {
                triggered = true;
            }
        }
        assert!(triggered, "sustained deadlock must trigger StallTracker");
    }

    #[test]
    fn verify_step_floor_and_swept_step_reject_42u_ledge_for_both_tall_and_small_actors() {
        let mut phys = test_phys();
        // Ground floor at z=0 and a 42u-tall table/ledge starting at x=100 (top z=42).
        assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [300.0, 200.0, 8.0]));
        assert!(phys.world.add_static_box(2, [160.0, 0.0, 21.0], [60.0, 80.0, 21.0]));
        phys.world.update_queries();

        for (label, radius, height) in [("tall_human", 22.0_f32, 128.0_f32), ("small_creature", 14.0_f32, 64.0_f32)] {
            let (step_lift, _) = npc_body_envelope(radius, height);
            assert!(
                step_lift < 42.0,
                "{label} step_lift ({step_lift}) must be strictly below 42u ledge"
            );
            assert!(
                verify_step_floor(&mut phys, [80.0, 0.0, 0.0], [120.0, 0.0], step_lift, &[]).is_none(),
                "{label} verify_step_floor must reject 42u ledge rise"
            );
            let step = step_npc_swept(&mut phys, [70.0, 0.0, 0.0], [130.0, 0.0, 0.0], radius, height, &[], &[]);
            assert!(
                step.blocked && step.pos[2] < 5.0,
                "{label} swept step must refuse climbing 42u ledge: {step:?}"
            );
        }
    }
}
