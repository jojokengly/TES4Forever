//! Shared live physics steering, capsule-width obstacle avoidance whiskers, persistent
//! wall-following (`AvoidState`), crowd separation, and capsule-consistent line-of-sight
//! string-pulling consumed by BOTH Oblivion NPCs (`ai.rs`) and the Oblivion Quest Pilot (`pilot.rs`).

use fnv_phys::{Filter, Key};
use nvf_play::phys::PhysState;

/// Horizontal distance (game units) below which whisker obstacle deflection and
/// crowd-separation repulsion smoothly ramp down toward zero so actors approaching a
/// final destination, target NPC, or doorway never oscillate around it.
pub const NEAR_GOAL_RAMP_DIST: f32 = 96.0;
/// Horizontal distance (game units) within which crowd repulsion is fully disabled and
/// whisker deflection is suppressed unless a solid static wall directly blocks the
/// center chest ray strictly before the goal.
pub const NEAR_GOAL_DIRECT_DIST: f32 = 48.0;

/// Minimum commit duration (seconds) after engaging wall-follow obstacle avoidance,
/// preventing alternating-frame `+90° / -90°` jitter [design].
const AVOID_COMMIT_SECS: f32 = 0.55;

/// Sustained dead-end duration (seconds) required before flipping wall-follow side [design].
const AVOID_DEAD_END_FLIP_SECS: f32 = 0.45;

/// Tuning parameters for width-aware multi-whisker physics obstacle avoidance.
#[derive(Clone, Debug)]
pub struct WhiskerParams {
    /// Forward whisker probe length (game units).
    pub reach: f32,
    /// Knee-height ray origin offset above actor feet (catches low tables, rocks, curbs).
    pub knee_z: f32,
    /// Chest-height ray origin offset above actor feet (catches walls, pillars, doorframes).
    pub chest_z: f32,
    /// Maximum vertical step height considered climbable without swerving away (stairs).
    pub max_step_up: f32,
    /// Minimum walkable surface normal Z when confirming a stair/step ahead.
    pub min_walkable_normal_z: f32,
    /// Horizontal distance within which nearby actors exert soft separation steering.
    pub crowd_radius: f32,
    /// Actor capsule radius (game units, default `22.0`) used for dual-shoulder whisker
    /// probing so angled steering never picks gaps narrower than the actor's body [design].
    pub agent_radius: f32,
    /// Optional horizontal distance to the final destination / target NPC / target door.
    /// When `< NEAR_GOAL_RAMP_DIST` (`96.0u`), whisker deflection and crowd separation
    /// smoothly attenuate to prevent near-goal oscillation.
    pub goal_dist: Option<f32>,
    /// Entities excluded from whisker ray hits (typically self + authorized openable doors).
    pub exclude: Vec<Key>,
}

impl Default for WhiskerParams {
    fn default() -> Self {
        Self {
            reach: 68.0,
            knee_z: 26.0,
            chest_z: 74.0,
            max_step_up: 34.0,
            min_walkable_normal_z: 0.62,
            crowd_radius: 56.0,
            agent_radius: 22.0,
            goal_dist: None,
            exclude: Vec::new(),
        }
    }
}

/// Persistent Bug-2-style obstacle wall-following state preventing frame-to-frame
/// side oscillation and counter-edge re-pinning [design].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AvoidState {
    /// Committed lateral flank side (`+1.0` left/CCW or `-1.0` right/CW).
    pub side: f32,
    /// Seconds remaining before an active wall-follow commitment may disengage early.
    pub commit_timer: f32,
    /// Goal distance captured when avoidance engaged (exits cleanly once closer than this).
    pub anchor_goal_dist: f32,
    /// Consecutive seconds boxed in on the committed side before flipping `side`.
    pub dead_end_timer: f32,
    /// `true` while actively flanking an obstacle.
    pub active: bool,
}

impl Default for AvoidState {
    fn default() -> Self {
        Self {
            side: 1.0,
            commit_timer: 0.0,
            anchor_goal_dist: f32::INFINITY,
            dead_end_timer: 0.0,
            active: false,
        }
    }
}

impl AvoidState {
    pub fn reset(&mut self) {
        self.commit_timer = 0.0;
        self.anchor_goal_dist = f32::INFINITY;
        self.dead_end_timer = 0.0;
        self.active = false;
    }
}

/// Steering recommendation produced by [`steer_around_obstacles`] and
/// [`steer_around_obstacles_persistent`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SteerDecision {
    /// Unit horizontal steering direction `[dx, dy]`.
    pub dir: [f32; 2],
    /// `true` when an obstacle or crowd forced deflection away from `desired_dir`.
    pub deflected: bool,
    /// `true` when a low climbable ledge/step was detected ahead and a jump helps clear it.
    pub suggest_jump: bool,
    /// Updated lateral side commitment (`+1.0` left/CCW or `-1.0` right/CW) for hysteresis.
    pub side_bias: f32,
}

#[inline]
fn normalize2(v: [f32; 2]) -> Option<[f32; 2]> {
    let len = v[0].hypot(v[1]);
    (len.is_finite() && len > 1e-4).then(|| [v[0] / len, v[1] / len])
}

#[inline]
fn rotate2(dir: [f32; 2], angle_rad: f32) -> [f32; 2] {
    let (s, c) = angle_rad.sin_cos();
    [dir[0] * c - dir[1] * s, dir[0] * s + dir[1] * c]
}

pub(crate) fn static_nav_filter(exclude: &[Key], exclude_refs: &[u32]) -> Filter {
    let mut exclude_layers = fnv_phys::layers::character_ignores()
        .union(fnv_phys::layers::actor_volumes());
    exclude_layers.insert(fnv_phys::layers::TRIGGER);
    let mut filter = Filter {
        no_actors: true,
        no_dynamic: true,
        exclude: exclude.to_vec(),
        exclude_layers,
        ..Default::default()
    };
    for &id in exclude_refs {
        filter.exclude.push(Key::Ref(id));
    }
    filter
}

/// Gentle actor-only lateral sidestep (~42u clearance) for `ClassicPgrd` mode so NPCs
/// walking along shared pathgrid edges smoothly step around stationary players or
/// oncoming actors without departing from `PGRD` for static walls [observed: 2006
/// `market_cross` trace; design].
pub fn steer_crowd_only(
    phys: &mut PhysState,
    feet: [f32; 3],
    desired_dir: [f32; 2],
    nearby_actors: &[[f32; 3]],
    crowd_radius: f32,
    goal_dist: Option<f32>,
    exclude_refs: &[u32],
) -> SteerDecision {
    let Some(base) = normalize2(desired_dir) else {
        return SteerDecision {
            dir: [0.0, 0.0],
            deflected: false,
            suggest_jump: false,
            side_bias: 1.0,
        };
    };
    if nearby_actors.is_empty() || crowd_radius <= 1.0 {
        return SteerDecision {
            dir: base,
            deflected: false,
            suggest_jump: false,
            side_bias: 1.0,
        };
    }
    let near_goal_weight = match goal_dist.filter(|d| d.is_finite() && *d >= 0.0) {
        Some(gd) => {
            ((gd - NEAR_GOAL_DIRECT_DIST) / (NEAR_GOAL_RAMP_DIST - NEAR_GOAL_DIRECT_DIST))
                .clamp(0.0, 1.0)
        }
        None => 1.0,
    };
    if near_goal_weight <= 0.0 {
        return SteerDecision {
            dir: base,
            deflected: false,
            suggest_jump: false,
            side_bias: 1.0,
        };
    }
    let mut sep = [0.0f32; 2];
    for &other in nearby_actors {
        if (other[2] - feet[2]).abs() > 88.0 {
            continue;
        }
        let rx = feet[0] - other[0];
        let ry = feet[1] - other[1];
        let d = rx.hypot(ry);
        if d > 1e-3 && d < crowd_radius {
            let toward_other = (-rx * base[0] - ry * base[1]) / d;
            if toward_other > 0.1 {
                // Prefer perpendicular sidestep around blocking actor so head-on actors pass!
                let cross = base[0] * (-ry) - base[1] * (-rx);
                let side = if cross >= 0.0 { -1.0 } else { 1.0 };
                let perp = [-base[1] * side, base[0] * side];
                let w = (1.0 - d / crowd_radius) * 0.9 * near_goal_weight;
                sep[0] += (perp[0] * 0.75 + (rx / d) * 0.25) * w;
                sep[1] += (perp[1] * 0.75 + (ry / d) * 0.25) * w;
            }
        }
    }
    if sep[0].hypot(sep[1]) <= 0.08 {
        return SteerDecision {
            dir: base,
            deflected: false,
            suggest_jump: false,
            side_bias: 1.0,
        };
    }
    let blended = normalize2([base[0] + sep[0], base[1] + sep[1]]).unwrap_or(base);
    if phys.world.fixed_bounds().is_some() {
        let filter = static_nav_filter(&[], exclude_refs);
        let q = phys.world.queries_no_hitvol();
        let chest = [feet[0], feet[1], feet[2] + 68.0];
        if q.ray(chest, [blended[0], blended[1], 0.0], 36.0, &filter).is_some() {
            return SteerDecision {
                dir: base,
                deflected: false,
                suggest_jump: false,
                side_bias: 1.0,
            };
        }
    }
    SteerDecision {
        dir: blended,
        deflected: true,
        suggest_jump: false,
        side_bias: 1.0,
    }
}

/// Persistent wall-following version of [`steer_around_obstacles`] using width-aware
/// dual-shoulder whisker probes and committed side hysteresis (`AvoidState`) so wide
/// shop counters, pillars, and walls are circumnavigated smoothly without alternating
/// `+90° / -90°` oscillation [design].
pub fn steer_around_obstacles_persistent(
    phys: &mut PhysState,
    feet: [f32; 3],
    desired_dir: [f32; 2],
    avoid: &mut AvoidState,
    dt: f32,
    nearby_actors: &[[f32; 3]],
    params: &WhiskerParams,
) -> SteerDecision {
    let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    if avoid.side >= 0.0 {
        avoid.side = 1.0;
    } else {
        avoid.side = -1.0;
    }
    if avoid.commit_timer > 0.0 {
        avoid.commit_timer = (avoid.commit_timer - dt).max(0.0);
    }

    let Some(base) = normalize2(desired_dir) else {
        avoid.reset();
        return SteerDecision {
            dir: [0.0, 0.0],
            deflected: false,
            suggest_jump: false,
            side_bias: avoid.side,
        };
    };

    let goal_dist = params.goal_dist.filter(|d| d.is_finite() && *d >= 0.0);
    let near_goal_weight = match goal_dist {
        Some(gd) => {
            ((gd - NEAR_GOAL_DIRECT_DIST) / (NEAR_GOAL_RAMP_DIST - NEAR_GOAL_DIRECT_DIST))
                .clamp(0.0, 1.0)
        }
        None => 1.0,
    };
    let within_direct_zone = goal_dist.is_some_and(|gd| gd <= NEAR_GOAL_DIRECT_DIST);

    let effective_reach = match goal_dist {
        Some(gd) => {
            let max_goal_reach = (gd - 8.0).max(0.0);
            if max_goal_reach < 8.0 {
                avoid.reset();
                return SteerDecision {
                    dir: base,
                    deflected: false,
                    suggest_jump: false,
                    side_bias: avoid.side,
                };
            }
            params.reach.min(max_goal_reach)
        }
        None => params.reach,
    };

    // 1. Soft horizontal separation from crowding actors on the same vertical level.
    let mut sep = [0.0f32; 2];
    if params.crowd_radius > 1.0 && near_goal_weight > 0.0 {
        for &other in nearby_actors {
            if (other[2] - feet[2]).abs() > 88.0 {
                continue;
            }
            let rx = feet[0] - other[0];
            let ry = feet[1] - other[1];
            let d = rx.hypot(ry);
            if d > 1e-3 && d < params.crowd_radius {
                let toward_other_dot = (-rx * base[0] - ry * base[1]) / d;
                if toward_other_dot > -0.25 {
                    let w = (1.0 - d / params.crowd_radius) * 0.85 * near_goal_weight;
                    sep[0] += (rx / d) * w;
                    sep[1] += (ry / d) * w;
                }
            }
        }
    }

    let filter = static_nav_filter(&params.exclude, &[]);
    let shoulder = (params.agent_radius - 4.0).clamp(10.0, 20.0);
    let q = phys.world.queries_no_hitvol();

    // Width-aware probe: checks center + left/right shoulder rays at knee & chest height
    // so an angled corridor narrower than the actor's capsule is never picked!
    let probe_corridor = |d: [f32; 2], reach: f32, use_shoulders: bool| -> (Option<f32>, Option<f32>) {
        let dir3 = [d[0], d[1], 0.0];
        let right = [d[1], -d[0]];
        let offsets: &[f32] = if use_shoulders {
            &[0.0, -shoulder, shoulder]
        } else {
            &[0.0]
        };
        let mut best_knee: Option<f32> = None;
        let mut best_chest: Option<f32> = None;
        for &lat in offsets {
            let ox = feet[0] + right[0] * lat;
            let oy = feet[1] + right[1] * lat;
            if let Some(h) = q.ray([ox, oy, feet[2] + params.knee_z], dir3, reach, &filter) {
                best_knee = Some(best_knee.map_or(h.distance, |prev| prev.min(h.distance)));
            }
            if let Some(h) = q.ray([ox, oy, feet[2] + params.chest_z], dir3, reach, &filter) {
                best_chest = Some(best_chest.map_or(h.distance, |prev| prev.min(h.distance)));
            }
        }
        (best_knee, best_chest)
    };

    // Inside direct zone (<= 48u), check strict center ray only so doorframe jambs beside
    // the goal never repel an actor entering a doorway.
    let (center_knee, center_chest) = probe_corridor(base, effective_reach, !within_direct_zone);

    if within_direct_zone && center_chest.is_none() {
        avoid.reset();
        return SteerDecision {
            dir: base,
            deflected: false,
            suggest_jump: false,
            side_bias: avoid.side,
        };
    }

    let knee_ignored_near_goal = center_chest.is_none()
        && near_goal_weight < 1.0
        && center_knee.is_some_and(|kd| kd > effective_reach * near_goal_weight.max(0.25));

    let forward_clear = (center_knee.is_none() || knee_ignored_near_goal) && center_chest.is_none();
    let made_anchor_progress = goal_dist.is_some_and(|gd| gd + 16.0 < avoid.anchor_goal_dist);
    // While actively flanking an obstacle (`avoid.active`), do not release back into a narrow
    // gap between rubble/furniture chunks simply because `commit_timer` ticked down without
    // improving `goal_dist`: require either genuine goal progress or deeper full-width clearance.
    let release_avoid = if !avoid.active || made_anchor_progress {
        forward_clear
    } else if avoid.commit_timer <= 0.0 && forward_clear {
        let deep_reach = (effective_reach * 1.35).min(128.0);
        let (dk, dc) = probe_corridor(base, deep_reach, true);
        dk.is_none() && dc.is_none()
    } else {
        false
    };

    if release_avoid {
        avoid.reset();
        let blended = normalize2([base[0] + sep[0], base[1] + sep[1]]).unwrap_or(base);
        let deflected = sep[0].hypot(sep[1]) > 0.08;
        if deflected {
            let (bk, bc) = probe_corridor(blended, effective_reach * 0.85, true);
            if bk.is_none() && bc.is_none() {
                return SteerDecision {
                    dir: blended,
                    deflected: true,
                    suggest_jump: false,
                    side_bias: avoid.side,
                };
            }
        }
        return SteerDecision {
            dir: base,
            deflected: false,
            suggest_jump: false,
            side_bias: avoid.side,
        };
    }

    // Progressive staircase / ascending ramp check:
    // Walk `cur_z` forward along `base` in `16u` horizontal strides past whichever of
    // `center_knee` / `center_chest` hit. A genuine climbable staircase or curb advances
    // step-by-step within `params.max_step_up` per stride with walkable normals and open
    // headroom above each elevated tread; walls, pillars, and `42u` tables/counters fail
    // immediately because their surface jumps above `max_step_up`!
    if center_knee.is_some() || center_chest.is_some() {
        let hit_dist = match (center_knee, center_chest) {
            (Some(k), Some(c)) => k.max(c),
            (Some(k), None) => k,
            (None, Some(c)) => c,
            (None, None) => 0.0,
        };
        let probe_end = (hit_dist + 16.0).min(effective_reach + 16.0);
        let steps = (probe_end / 16.0).ceil().clamp(1.0, 8.0) as usize;
        let stride = probe_end / steps as f32;
        let mut cur_z = feet[2];
        let mut max_single_rise = 0.0_f32;
        let mut stair_walkable = true;
        for i in 1..=steps {
            let d = stride * i as f32;
            let sx = feet[0] + base[0] * d;
            let sy = feet[1] + base[1] * d;
            let down_origin = [sx, sy, cur_z + params.max_step_up + 12.0];
            let Some(ground) = q.ray(
                down_origin,
                [0.0, 0.0, -1.0],
                params.max_step_up + 36.0,
                &filter,
            ) else {
                stair_walkable = false;
                break;
            };
            let dz = ground.point[2] - cur_z;
            if ground.normal[2] < params.min_walkable_normal_z
                || dz < -16.0
                || dz > params.max_step_up
            {
                stair_walkable = false;
                break;
            }
            // Verify headroom above this tread so low overhangs/walls still deflect.
            let prev_d = stride * (i - 1) as f32;
            let head_z = cur_z.max(ground.point[2]) + params.chest_z;
            if q.ray(
                [feet[0] + base[0] * prev_d, feet[1] + base[1] * prev_d, head_z],
                [base[0], base[1], 0.0],
                stride + 4.0,
                &filter,
            )
            .is_some()
            {
                stair_walkable = false;
                break;
            }
            max_single_rise = max_single_rise.max(dz);
            cur_z = ground.point[2];
        }
        if stair_walkable && cur_z > feet[2] + 2.0 {
            avoid.reset();
            return SteerDecision {
                dir: base,
                deflected: false,
                suggest_jump: center_chest.is_none() && max_single_rise > 24.0,
                side_bias: avoid.side,
            };
        }
    }

    // Center blocked (or wall-follow commitment still active) -> evaluate angled width-aware
    // whiskers with strong commitment to `avoid.side` so wide counters/pillars never re-pin!
    let angles_deg: &[f32] = if near_goal_weight < 0.5 && !within_direct_zone {
        &[28.0, -28.0, 58.0, -58.0]
    } else if avoid.active {
        &[25.0, -25.0, 52.0, -52.0, 82.0, -82.0, 110.0, -110.0]
    } else {
        &[28.0, -28.0, 58.0, -58.0, 88.0, -88.0]
    };
    let mut best: Option<(f32, [f32; 2], f32)> = None;
    let mut committed_side_clear = false;

    let near_wall_flank = within_direct_zone
        || center_chest.is_some_and(|d| d <= shoulder + 4.0)
        || center_knee.is_some_and(|d| d <= shoulder + 4.0);
    for &deg in angles_deg {
        let cand = rotate2(base, deg.to_radians());
        let reach = if deg.abs() >= 80.0 {
            effective_reach * 0.82
        } else {
            effective_reach
        };
        let (kh, ch) = probe_corridor(cand, reach, !near_wall_flank);
        let clear_dist = match (kh, ch) {
            (None, None) => reach,
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (Some(a), Some(b)) => a.min(b),
        };
        let min_clear = if near_goal_weight < 1.0 { 16.0 } else { 22.0 };
        if clear_dist < min_clear {
            continue;
        }
        let probe_step = (clear_dist * 0.7).clamp(18.0, 48.0);
        let floor_ok = q
            .ray(
                [
                    feet[0] + cand[0] * probe_step,
                    feet[1] + cand[1] * probe_step,
                    feet[2] + 48.0,
                ],
                [0.0, 0.0, -1.0],
                128.0,
                &filter,
            )
            .is_some_and(|h| h.normal[2] >= params.min_walkable_normal_z);
        if !floor_ok {
            continue;
        }

        let align = cand[0] * base[0] + cand[1] * base[1];
        let cand_side = if deg > 0.0 { 1.0 } else { -1.0 };
        let same_side = (cand_side - avoid.side).abs() < 0.5;
        if same_side && clear_dist >= reach * 0.65 {
            committed_side_clear = true;
        }
        // Strong wall-follow hysteresis while actively flanking an obstacle.
        let hysteresis = if same_side {
            if avoid.active { 44.0 } else { 10.0 }
        } else {
            0.0
        };
        let fully_clear_bonus = if kh.is_none() && ch.is_none() { 32.0 } else { 0.0 };
        let align_weight = 24.0 + 28.0 * (1.0 - near_goal_weight);
        let score = clear_dist + align * align_weight + hysteresis + fully_clear_bonus;
        if best.is_none_or(|(bs, _, _)| score > bs) {
            best = Some((score, cand, cand_side));
        }
    }

    if let Some((_, dir, chosen_side)) = best {
        if !avoid.active {
            avoid.active = true;
            avoid.side = chosen_side;
            avoid.commit_timer = AVOID_COMMIT_SECS;
            avoid.anchor_goal_dist = goal_dist.unwrap_or(f32::INFINITY);
            avoid.dead_end_timer = 0.0;
        } else if (chosen_side - avoid.side).abs() < 0.5 {
            avoid.dead_end_timer = 0.0;
            if !forward_clear {
                avoid.commit_timer = avoid.commit_timer.max(0.25);
            }
        } else if !committed_side_clear {
            // Committed side genuinely ran into a dead end: allow clean switch.
            avoid.side = chosen_side;
            avoid.commit_timer = AVOID_COMMIT_SECS;
            avoid.dead_end_timer = 0.0;
        }
        SteerDecision {
            dir,
            deflected: true,
            suggest_jump: false,
            side_bias: avoid.side,
        }
    } else if near_goal_weight < 1.0 {
        avoid.dead_end_timer = 0.0;
        SteerDecision {
            dir: base,
            deflected: false,
            suggest_jump: false,
            side_bias: avoid.side,
        }
    } else {
        // Boxed in on all forward angles: NEVER flip side on alternating frames!
        // Hold committed flank direction and only flip after sustained dead-end duration.
        let chosen_side = avoid.side;
        avoid.active = true;
        avoid.dead_end_timer += dt;
        if avoid.dead_end_timer >= AVOID_DEAD_END_FLIP_SECS {
            avoid.side = -avoid.side;
            avoid.commit_timer = AVOID_COMMIT_SECS;
            avoid.dead_end_timer = 0.0;
        }
        SteerDecision {
            dir: rotate2(base, (chosen_side * 90.0_f32).to_radians()),
            deflected: true,
            suggest_jump: false,
            side_bias: avoid.side,
        }
    }
}

/// Stateless convenience wrapper over [`steer_around_obstacles_persistent`] preserving
/// full backwards compatibility for existing callers and tests.
pub fn steer_around_obstacles(
    phys: &mut PhysState,
    feet: [f32; 3],
    desired_dir: [f32; 2],
    preferred_side: f32,
    nearby_actors: &[[f32; 3]],
    params: &WhiskerParams,
) -> SteerDecision {
    let mut avoid = AvoidState {
        side: if preferred_side < 0.0 { -1.0 } else { 1.0 },
        ..Default::default()
    };
    steer_around_obstacles_persistent(phys, feet, desired_dir, &mut avoid, 0.016, nearby_actors, params)
}

/// Probes downward for walkable floor support at `(px, py)` from `probe_z`.
///
/// If the center ray misses completely (void/cliff), returns `None` immediately.
/// If the center ray strikes a steep vertical face (`normal.z < 0.62`) such as a
/// discrete stair riser seam, probes `±10u` along `chord_dir_xy` (half a stair tread)
/// for an adjacent horizontal tread within step height of `prev_z`.
pub(crate) fn sample_walkable_floor(
    q: &fnv_phys::Queries<'_>,
    px: f32,
    py: f32,
    probe_z: f32,
    chord_dir_xy: [f32; 2],
    prev_z: f32,
    filter: &fnv_phys::Filter,
) -> Option<fnv_phys::RayHit> {
    let center = q.ray([px, py, probe_z], [0.0, 0.0, -1.0], 144.0, filter)?;
    if center.normal[2] >= 0.62 {
        return Some(center);
    }
    let dir_len = chord_dir_xy[0].hypot(chord_dir_xy[1]);
    if dir_len > 1e-3 {
        let ux = chord_dir_xy[0] / dir_len;
        let uy = chord_dir_xy[1] / dir_len;
        let mut best: Option<fnv_phys::RayHit> = None;
        for offset in [10.0_f32, -10.0_f32] {
            if let Some(cand) = q.ray(
                [px + ux * offset, py + uy * offset, probe_z],
                [0.0, 0.0, -1.0],
                144.0,
                filter,
            ) {
                let step = cand.point[2] - prev_z;
                if cand.normal[2] >= 0.62 && (-36.0..=36.0).contains(&step) {
                    let replace = best.as_ref().is_none_or(|b| {
                        (cand.point[2] - prev_z).abs() < (b.point[2] - prev_z).abs()
                    });
                    if replace {
                        best = Some(cand);
                    }
                }
            }
        }
        if let Some(tread) = best {
            return Some(tread);
        }
    }
    Some(center)
}

/// [design] Maximum perpendicular recess (game units) behind a zero-thickness
/// single-sided vertical mounting face tolerated for a flush wall-mounted activator
/// pivot. Set to `2.5u`: above the `~2.2u` measured for an authored wall switch behind
/// its face, and below the `3u` of the nearest separate partition that must stay rejected.
const SINGLE_SIDED_MOUNT_FLUSH_DEPTH: f32 = 2.5;

/// [design] Torso/hand height above actor feet for primary interaction line-of-reach
/// checks (`z + 48u`), clearing low floor curbs/plinths under elevated wall switches.
const INTERACTION_TORSO_Z: f32 = 48.0;

/// [design] Threshold above actor feet below which a target is treated as floor-level
/// (`<= z + 24u`) and also checked from knee/waist height (`z + 24u`).
const INTERACTION_LOW_TARGET_THRESHOLD_Z: f32 = 24.0;
const INTERACTION_LOW_TARGET_Z: f32 = 24.0;

/// [design] A nearby obstruction is a mounting face only when:
/// 1. The pivot sits on or inside that same solid collider (`back.distance <= 0.01`), OR
/// 2. The forward and reverse rays hit the exact same zero-thickness single-sided vertical
///    surface (`hit.point ~= back.point`, rejecting two-faced thin barriers and closed doors)
///    and the pivot is recessed by at most `SINGLE_SIDED_MOUNT_FLUSH_DEPTH` behind that face.
///
/// Never reinterpret a horizontal floor/ceiling slab (`|normal.z| >= 0.62`) as a switch face.
fn reaches_surface(
    q: &fnv_phys::Queries<'_>,
    from: [f32; 3],
    target: [f32; 3],
    reference: Option<fnv_sim::FormId>,
    filter: &Filter,
) -> bool {
    let delta = bevy::math::Vec3::from(target) - bevy::math::Vec3::from(from);
    let len = delta.length();
    if !len.is_finite() { return false; }
    if len <= f32::EPSILON { return true; }
    let dir = delta / len;
    let Some(hit) = q.ray(from, dir.to_array(), len, filter) else { return true };
    if matches!(hit.owner, fnv_phys::Owner::Ref { form_id, .. } if reference == Some(fnv_sim::FormId(form_id))) {
        return true;
    }
    if len - hit.distance > 12.0 || hit.normal[2].abs() >= 0.62 {
        return false;
    }
    let Some(back) = q.ray(target, (-dir).to_array(), len, filter) else {
        return false;
    };
    if back.owner != hit.owner {
        return false;
    }
    if back.distance <= 0.01 {
        return true;
    }
    let hit_pt = bevy::math::Vec3::from(hit.point);
    let same_surface = hit_pt.distance(back.point.into()) <= 0.25;
    let hit_n = bevy::math::Vec3::from(hit.normal);
    let outward = if hit_n.dot(dir) <= 0.0 { hit_n } else { -hit_n };
    let recess_depth = (bevy::math::Vec3::from(target) - hit_pt).dot(-outward);
    same_surface && (-0.05..=SINGLE_SIDED_MOUNT_FLUSH_DEPTH).contains(&recess_depth)
}

/// Final reach is independent of navigation exclusions. Even a door that the
/// actor can open is an obstacle until the animation actually clears it.
pub(crate) fn interaction_clear(
    phys: &mut PhysState, from: [f32; 3], target: [f32; 3], reference: Option<fnv_sim::FormId>,
) -> bool {
    let mut filter = static_nav_filter(&[], &[]);
    filter.no_dynamic = false;
    let q = phys.world.queries_no_hitvol();
    if q.ray(
        [from[0], from[1], from[2] + 1.0],
        [0.0, 0.0, 1.0],
        INTERACTION_TORSO_Z - 1.0,
        &filter,
    )
    .is_some_and(|h| h.normal[2].abs() >= 0.62)
    {
        return false;
    }
    let aim = [target[0], target[1], target[2] + 1.0];
    if !reaches_surface(
        &q,
        [from[0], from[1], from[2] + INTERACTION_TORSO_Z],
        aim,
        reference,
        &filter,
    ) {
        return false;
    }
    if target[2] <= from[2] + INTERACTION_LOW_TARGET_THRESHOLD_Z {
        return reaches_surface(
            &q,
            [from[0], from[1], from[2] + INTERACTION_LOW_TARGET_Z],
            aim,
            reference,
            &filter,
        );
    }
    true
}

/// Projects an elevated or wall-mounted interaction target (such as a wall switch whose
/// pivot sits flush against or slightly inside a wall collider above the floor) to a
/// walkable floor stand point immediately in front of it.
///
/// Strictly refuses targets hidden behind a separate wall (> 12u behind the hit surface).
pub(crate) fn resolve_walkable_target_pos(
    phys: &mut PhysState,
    from: [f32; 3],
    target: [f32; 3],
    exclude_refs: &[u32],
) -> [f32; 3] {
    if phys.world.fixed_bounds().is_none() {
        return target;
    }
    let filter = static_nav_filter(&[], exclude_refs);
    let q = phys.world.queries_no_hitvol();

    if target[2] > from[2] + 40.0 {
        if let Some(hit) = q.ray(
            [target[0], target[1], target[2] - 4.0],
            [0.0, 0.0, -1.0],
            144.0,
            &filter,
        ) {
            if hit.normal[2] >= 0.62 && (hit.point[2] - from[2]).abs() <= 56.0 {
                let dx = from[0] - target[0];
                let dy = from[1] - target[1];
                let hd = dx.hypot(dy);
                if hd < 8.0
                    || q.ray(
                        [target[0], target[1], hit.point[2] + 48.0],
                        [dx / hd, dy / hd, 0.0],
                        14.0,
                        &filter,
                    )
                    .is_none()
                {
                    return [target[0], target[1], hit.point[2]];
                }
            }
        }
    }

    let dx = from[0] - target[0];
    let dy = from[1] - target[1];
    let hd = dx.hypot(dy);
    let probe_dirs: [[f32; 2]; 5] = if hd > 1e-3 {
        [
            [dx / hd, dy / hd],
            [1.0, 0.0],
            [-1.0, 0.0],
            [0.0, 1.0],
            [0.0, -1.0],
        ]
    } else {
        [[1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0], [0.0, 0.0]]
    };
    let check_z = target[2].max(from[2] + 32.0);
    for dir in probe_dirs {
        if dir[0] == 0.0 && dir[1] == 0.0 {
            continue;
        }
        let pivot = [target[0], target[1], check_z];
        let Some(exit_hit) = q.ray(pivot, [dir[0], dir[1], 0.0], 12.0, &filter) else {
            continue;
        };
        if exit_hit.distance > SINGLE_SIDED_MOUNT_FLUSH_DEPTH { continue; }
        let stand_x = target[0] + dir[0] * 28.0;
        let stand_y = target[1] + dir[1] * 28.0;
        if !reaches_surface(&q, [stand_x, stand_y, check_z], pivot, None, &filter) {
            continue;
        }
        let floor_probe_z = target[2].max(from[2]) + 48.0;
        if let Some(floor_hit) = q.ray([stand_x, stand_y, floor_probe_z], [0.0, 0.0, -1.0], 192.0, &filter) {
            if floor_hit.normal[2] >= 0.62 && (floor_hit.point[2] - from[2]).abs() <= 64.0 {
                return [stand_x, stand_y, floor_hit.point[2]];
            }
        }
    }
    target
}

/// Snaps a `PGRD` vertex or actor coordinate onto the actual walkable physics floor
/// surface within `[-48, +48]` vertical units without snapping onto walls or upper floors.
fn snap_los_endpoint_to_floor(
    q: &fnv_phys::Queries<'_>,
    p: [f32; 3],
    filter: &fnv_phys::Filter,
) -> [f32; 3] {
    if let Some(hit) = q.ray([p[0], p[1], p[2] + 56.0], [0.0, 0.0, -1.0], 112.0, filter) {
        if hit.normal[2] >= 0.62 && (hit.point[2] - p[2]).abs() <= 48.0 {
            return [p[0], p[1], hit.point[2]];
        }
    }
    p
}

/// Maximum vertical drop (game units) permitted for an actor whose active package
/// sets `ALLOW_FALLS` (`PKDT 1 << 19`) when traversing a verified one-way ledge drop `[design]`.
pub const MAX_SAFE_DROP_HEIGHT: f32 = 320.0;
/// Minimum vertical drop (game units) distinguishing a deliberate ledge drop from an
/// ordinary step down handled by [`los_walkable_clear`] (`56.0u`) `[design]`.
pub const MIN_DROP_HEIGHT: f32 = 56.0;
/// Maximum horizontal reach (game units) from a takeoff ledge point to a landing point `[design]`.
pub const MAX_DROP_HORIZ_DIST: f32 = 220.0;

/// Confirm via live Rapier capsule sweeps and landing floor ray that a one-way downward
/// ledge drop `from -> to` is unobstructed and within `ALLOW_FALLS` limits.
pub fn is_safe_ledge_drop(
    phys: &mut PhysState,
    from: [f32; 3],
    to: [f32; 3],
    radius: f32,
    height: f32,
    exclude_refs: &[u32],
) -> bool {
    verified_ledge_drop(phys, from, to, radius, height, exclude_refs).is_some()
}

fn drop_body(radius: f32, height: f32) -> (f32, f32) {
    crate::locomotion::npc_body_envelope(radius, height)
}

pub(crate) fn verified_ledge_drop(
    phys: &mut PhysState,
    from: [f32; 3],
    to: [f32; 3],
    radius: f32,
    height: f32,
    exclude_refs: &[u32],
) -> Option<([f32; 3], [f32; 3])> {
    phys.world.fixed_bounds()?;
    if !radius.is_finite() || !height.is_finite() || radius <= 0.0 || height <= 0.0 {
        return None;
    }
    let static_filter = static_nav_filter(&[], exclude_refs);
    let sweep_filter = crate::locomotion::npc_movement_filter(exclude_refs);
    let (a, b) = {
        let q = phys.world.queries_no_hitvol();
        let ground = |p: [f32; 3]| {
            let hit = q.ray([p[0], p[1], p[2] + 56.], [0., 0., -1.], 112., &static_filter)?;
            (hit.normal[2] >= 0.62 && (hit.point[2] - p[2]).abs() <= 48.)
                .then_some([p[0], p[1], hit.point[2]])
        };
        let a = ground(from)?;
        let b = ground(to)?;
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let dz = b[2] - a[2];
        let hd = dx.hypot(dy);
        if !hd.is_finite() || !dz.is_finite() {
            return None;
        }
        if hd > MAX_DROP_HORIZ_DIST || dz >= -MIN_DROP_HEIGHT || dz < -MAX_SAFE_DROP_HEIGHT {
            return None;
        }
        let (step_lift, body_height) = drop_body(radius, height);
        if hd >= 1.0
            && q.sweep_capsule(
                [a[0], a[1], a[2] + step_lift],
                [b[0], b[1], a[2] + step_lift],
                radius,
                body_height,
                &sweep_filter,
            )
            .is_some()
        {
            return None;
        }
        if q.sweep_capsule(
            [b[0], b[1], a[2] + 1.],
            [b[0], b[1], b[2] + 1.],
            radius,
            height,
            &static_nav_filter(&[], &[]),
        )
        .is_some()
        {
            return None;
        }
        (a, b)
    };
    landing_clear(phys, b, radius, height, &[]).then_some((a, b))
}

/// Fast center-line hard-blocker discriminator for `ClassicPgrd` soft edge classification:
/// returns `true` ONLY when a full-height solid wall / closed unauthorized door bisects
/// the centerline of `[a, b]` OR a deep void / sheer drop breaks the floor beneath `[a, b]`
/// (never rejecting cluttered passages where a sliding character controller can pass around
/// furniture or doorframe edges!) [design].
pub fn center_wall_blocked(
    phys: &mut PhysState,
    a: [f32; 3],
    b: [f32; 3],
    exclude_refs: &[u32],
) -> bool {
    if phys.world.fixed_bounds().is_none() {
        return false;
    }
    let filter = static_nav_filter(&[], exclude_refs);
    let q = phys.world.queries_no_hitvol();
    let a = snap_los_endpoint_to_floor(&q, a, &filter);
    let b = snap_los_endpoint_to_floor(&q, b, &filter);
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    let hd = dx.hypot(dy);
    if !hd.is_finite() || !dz.is_finite() {
        return true;
    }
    if hd < 8.0 {
        return dz.abs() > 48.0;
    }
    let seg_len = hd.hypot(dz);
    let dir = [dx / seg_len, dy / seg_len, dz / seg_len];
    let check_len = (seg_len - 8.0).max(1.0);
    // Chest-height center ray catches full walls, closed gates, and closed unauthorized doors.
    if q.ray([a[0], a[1], a[2] + 72.0], dir, check_len, &filter).is_some() {
        return true;
    }
    // Check floor continuity for deep pits/voids (tolerating stair risers and furniture clutter).
    let samples = ((hd / 72.0).ceil() as usize).clamp(1, 24);
    let chord_xy = [dx / hd, dy / hd];
    let mut prev_z = a[2];
    for i in 1..=samples {
        let t = i as f32 / (samples + 1) as f32;
        let px = a[0] + dx * t;
        let py = a[1] + dy * t;
        let expect_z = a[2] + dz * t;
        let probe_z = expect_z.max(prev_z) + 56.0;
        let Some(hit) = sample_walkable_floor(&q, px, py, probe_z, chord_xy, prev_z, &filter) else {
            return true;
        };
        let step = hit.point[2] - prev_z;
        if hit.normal[2] < 0.56 || step > 48.0 || step < -64.0 {
            return true;
        }
        prev_z = hit.point[2];
    }
    (b[2] - prev_z) > 48.0 || (prev_z - b[2]) > 72.0
}

pub(crate) const SHORTCUT_RANGE: f32 = 1024.0;
const CORRIDOR_SAMPLE_STEP: f32 = 24.0;
const CORRIDOR_CHUNK_SAMPLES: usize = 64;
const CORRIDOR_MAX_SAMPLES: usize = 512;

fn check_walkable_floor_samples(
    q: &fnv_phys::Queries<'_>,
    a: [f32; 3],
    b: [f32; 3],
    hd: f32,
    chord_xy: [f32; 2],
    filter: &fnv_phys::Filter,
) -> Result<(), String> {
    let raw_samples = (hd / CORRIDOR_SAMPLE_STEP).ceil();
    if !raw_samples.is_finite() || raw_samples > CORRIDOR_MAX_SAMPLES as f32 {
        return Err(format!("chord_over_budget hd={hd:.1}"));
    }
    let total_samples = (raw_samples as usize).max(1);
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    let mut prev_z = a[2];
    // Walk long chords in bounded chunks while carrying `prev_z` continuously so spacing
    // between consecutive probes never exceeds `CORRIDOR_SAMPLE_STEP` (`24u`).
    let mut start_i = 1usize;
    while start_i <= total_samples {
        let end_i = (start_i + CORRIDOR_CHUNK_SAMPLES - 1).min(total_samples);
        for i in start_i..=end_i {
            let t = i as f32 / (total_samples + 1) as f32;
            let px = a[0] + dx * t;
            let py = a[1] + dy * t;
            let expect_z = a[2] + dz * t;
            let probe_z = expect_z.max(prev_z) + 56.0;
            let Some(hit) = sample_walkable_floor(q, px, py, probe_z, chord_xy, prev_z, filter)
            else {
                return Err(format!(
                    "floor_miss i={i}/{total_samples} pt=[{px:.1},{py:.1},{probe_z:.1}] prev_z={prev_z:.1}"
                ));
            };
            if q.water_surface_for(hit.point).is_some_and(|z| z - hit.point[2] > fnv_phys::CharacterParams::default().wade_depth) {
                return Err("submerged floor".into());
            }
            if hit.normal[2] < 0.62 {
                return Err(format!(
                    "floor_steep i={i}/{total_samples} owner={:?} nz={:.2} pt=[{:.1},{:.1},{:.1}]",
                    hit.owner, hit.normal[2], hit.point[0], hit.point[1], hit.point[2]
                ));
            }
            let step = hit.point[2] - prev_z;
            if step > 36.0 || step < -36.0 {
                return Err(format!(
                    "floor_step i={i}/{total_samples} owner={:?} step={step:.1} prev_z={prev_z:.1} hit_z={:.1}",
                    hit.owner, hit.point[2]
                ));
            }
            prev_z = hit.point[2];
        }
        start_i = end_i + 1;
    }
    if (b[2] - prev_z) > 36.0 || (prev_z - b[2]) > 36.0 {
        return Err(format!("end_dz b_z={:.1} prev_z={prev_z:.1}", b[2]));
    }
    Ok(())
}

fn corridor_loaded(phys: &PhysState, a: [f32; 3], b: [f32; 3]) -> bool {
    if matches!(phys.space, nvf_play::phys::cells::Space::Exterior) && !phys.cells.is_empty() {
        let steps = ((a[0] - b[0]).hypot(a[1] - b[1]) / CORRIDOR_SAMPLE_STEP).ceil();
        if !steps.is_finite() || steps > CORRIDOR_MAX_SAMPLES as f32 {
            return false;
        }
        let steps = (steps as usize).max(1);
        if !(0..=steps).all(|i| {
            let t = i as f32 / steps as f32;
            phys.ready_at([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2]])
        }) {
            return false;
        }
    }
    true
}

/// Capsule-width-consistent corridor clearance test matching the live actor body (`radius`,
/// `height`, `stair_step_height`, `no_dynamic`) plus continuous walkable floor verification.
///
/// Guarantees that any shortcut accepted by `Hybrid` string-pulling or `RuntimeNavMesh`
/// smoothing is physically traversable by the live `22u` capsule without scraping corners!
pub fn capsule_corridor_clear(
    phys: &mut PhysState,
    a: [f32; 3],
    b: [f32; 3],
    radius: f32,
    height: f32,
    exclude_refs: &[u32],
) -> bool {
    if phys.world.fixed_bounds().is_none() {
        return true;
    }
    // Geometry can extend into a neighbouring unloaded cell. A floor hit
    // alone cannot vouch for the missing cell's obstacles.
    if !corridor_loaded(phys, a, b) {
        return false;
    }
    let filter = static_nav_filter(&[], exclude_refs);
    let q = phys.world.queries_no_hitvol();
    let a = snap_los_endpoint_to_floor(&q, a, &filter);
    let b = snap_los_endpoint_to_floor(&q, b, &filter);
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    let hd = dx.hypot(dy);
    if !hd.is_finite() || !dz.is_finite() {
        return false;
    }
    if hd < 0.5 {
        return dz.abs() <= 40.0;
    }
    if dz.abs() > hd * 0.90 + 32.0 {
        return false;
    }

    // 1. Step-lifted capsule sweep along the exact corridor width (`radius`), closing the
    //    old `±16u` ray vs `22u` capsule mismatch!
    let (step_lift, body_height) = crate::locomotion::npc_body_envelope(radius, height);
    let sweep_r = radius.clamp(8.0, 48.0);
    // Inset longer segments slightly by 4u so endpoints near wall-mounted switches/doors stay valid;
    // keep short segments (`< 10u`) full-length so thin sealed walls cannot slip past!
    let ux = dx / hd;
    let uy = dy / hd;
    let inset = if hd < 10.0 { 0.0 } else { 4.0_f32.min(hd * 0.25) };
    let s_from = [a[0] + ux * inset, a[1] + uy * inset, a[2] + step_lift];
    let s_to = [b[0] - ux * inset, b[1] - uy * inset, b[2] + step_lift];
    if q.sweep_capsule(s_from, s_to, sweep_r, body_height, &filter).is_some() {
        return false;
    }

    // 2. Continuous walkable floor support along the chord (no cliff/balcony/dais shortcutting).
    //    Sample every `<= 24u` with `±36u` single-step limits: a `42°–50°` staircase changes
    //    `21–29u` per `24u` stride and a `35u` open-passage threshold slab PASS, whereas a
    //    `55u` throne dais drop or `42u` table fails strictly (REJECT)!
    check_walkable_floor_samples(&q, a, b, hd, [ux, uy], &filter).is_ok()
}

/// Confirm via a step-lifted actor-width capsule sweep AND continuous walkable floor
/// support that straight travel `[a, b]` is physically clear without cliffs, walls, or
/// thin obstacles at any lateral offset inside the actor's `22u` capsule width.
pub fn los_walkable_clear(
    phys: &mut PhysState,
    a: [f32; 3],
    b: [f32; 3],
    exclude_refs: &[u32],
) -> bool {
    if phys.world.fixed_bounds().is_none() {
        return false;
    }
    capsule_corridor_clear(phys, a, b, 22.0, 128.0, exclude_refs)
}

/// Opt-in diagnostic breakdown explaining why [`los_walkable_clear`] returned `false`
/// on segment `[a, b]`, including the blocking collider owner when the swept capsule hits geometry.
pub fn diagnose_los_walkable_failure(
    phys: &mut PhysState,
    a: [f32; 3],
    b: [f32; 3],
    exclude_refs: &[u32],
) -> String {
    if phys.world.fixed_bounds().is_none() {
        return "no_fixed_bounds".to_string();
    }
    let filter = static_nav_filter(&[], exclude_refs);
    let q = phys.world.queries_no_hitvol();
    let a = snap_los_endpoint_to_floor(&q, a, &filter);
    let b = snap_los_endpoint_to_floor(&q, b, &filter);
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    let hd = dx.hypot(dy);
    if !hd.is_finite() || !dz.is_finite() {
        return "non_finite".to_string();
    }
    if hd < 0.5 {
        return if dz.abs() <= 40.0 {
            "clear".to_string()
        } else {
            format!("short_dz={dz:.1}")
        };
    }
    if dz.abs() > hd * 0.90 + 32.0 {
        return format!("steep_chord hd={hd:.1} dz={dz:.1}");
    }
    let (step_lift, body_height) = crate::locomotion::npc_body_envelope(22.0, 128.0);
    let ux = dx / hd;
    let uy = dy / hd;
    let inset = if hd < 10.0 { 0.0 } else { 4.0_f32.min(hd * 0.25) };
    let s_from = [a[0] + ux * inset, a[1] + uy * inset, a[2] + step_lift];
    let s_to = [b[0] - ux * inset, b[1] - uy * inset, b[2] + step_lift];
    if let Some(hit) = q.sweep_capsule(s_from, s_to, 22.0, body_height, &filter) {
        return format!(
            "capsule_hit owner={:?} frac={:.2} pt=[{:.1},{:.1},{:.1}] n=[{:.2},{:.2},{:.2}]",
            hit.owner, hit.fraction, hit.point[0], hit.point[1], hit.point[2],
            hit.normal[0], hit.normal[1], hit.normal[2]
        );
    }
    match check_walkable_floor_samples(&q, a, b, hd, [ux, uy], &filter) {
        Ok(()) => "clear".to_string(),
        Err(reason) => reason,
    }
}

/// Local PGRD searches can end on a disconnected island and append the
/// requested goal anyway. Treat oversized adjacent links — including vertical
/// balcony/cliff jumps exceeding single-step stair tolerance — as shortcuts too.
pub(crate) fn verified_exterior_links(
    mut phys: Option<&mut PhysState>,
    from: [f32; 3],
    points: &[[f32; 3]],
    goal: [f32; 3],
    exclude: &[u32],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
    graph: Option<(&fnv_nav::pathgrid::PathGrids, fnv_nav::Space)>,
) -> bool {
    let mut prev = from;
    // NPC packages may append their goal after receiving the grid points.
    points.iter().chain([&goal]).all(|&next| {
        let start = std::mem::replace(&mut prev, next);
        let run = (next[0] - start[0]).hypot(next[1] - start[1]);
        let rise = (next[2] - start[2]).abs();
        if run <= SHORTCUT_RANGE && rise <= 64.0 {
            return true;
        }
        if !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, start, next) {
            return false;
        }
        // A distant road can accumulate many steps of elevation. Only defer
        // collision checks for a real directed edge, never a goal snap or chord.
        let grade = run <= SHORTCUT_RANGE
            && rise.atan2(run).to_degrees() <= fnv_phys::CharacterParams::default().max_slope_deg
            && graph.is_some_and(|(g, space)| g.has_directed_edge(space, start, next));
        if grade && phys.as_deref().is_none_or(|p| !corridor_loaded(p, start, next))
        {
            return true;
        }
        phys.as_deref_mut().is_some_and(|p| {
            // A straight sweep may cut through the crest of a loaded road.
            // The profile checks support and capsule clearance every 20 units.
            los_walkable_clear(p, start, next, exclude)
                || grade && crate::navmesh::ramp_profile(
                    p, start, next, (22., 128.), exclude, subspaces, 64,
                ).is_some()
        })
    })
}

/// An unloaded distant exterior goal is not a `PGRD` node, so its final
/// terminal snap from the last grid anchor cannot carry a directed edge.
/// Defer collision only when the exterior goal cell is genuinely unloaded,
/// `SBSP`-clear, and either:
/// - a gentle same-layer hillside snap (`run <= SHORTCUT_RANGE`, `rise <= 128u`,
///   `slope <= max_slope_deg`), or
/// - an elevated exterior load-door pivot whose reciprocal `XTEL` landing lies
///   on `anchor`'s floor (`|dz| <= 64u`, `run <= 260u`, `pivot.z - anchor.z < 280u`).
pub(crate) fn deferred_unloaded_goal_snap(
    phys: &PhysState,
    grid: &fnv_nav::pathgrid::PathGrids,
    space: fnv_nav::Space,
    anchor: [f32; 3],
    goal: [f32; 3],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    if !matches!(phys.space, nvf_play::phys::cells::Space::Exterior)
        || phys.cells.is_empty()
        || phys.ready_at(goal)
    {
        return false;
    }
    let run = (goal[0] - anchor[0]).hypot(goal[1] - anchor[1]);
    let rise = (goal[2] - anchor[2]).abs();
    let is_door = grid.is_door_pivot(space, goal);
    let gentle = !is_door
        && run <= SHORTCUT_RANGE
        && rise <= 128.0
        && rise.atan2(run).to_degrees() <= fnv_phys::CharacterParams::default().max_slope_deg;
    let elevated_door = is_door
        && run <= 260.0
        && (64.0..280.0).contains(&(goal[2] - anchor[2]))
        && grid
            .door_landing_near(space, goal, anchor[2], 64.0)
            .is_some_and(|land| {
                fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, anchor, land)
            });
    (gentle || elevated_door)
        && fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, anchor, goal)
}

/// String-pull a waypoint polyline (such as a `PGRD` path leg) by removing redundant
/// intermediate corners whenever [`capsule_corridor_clear`] confirms full actor-width
/// clearance and walkable ground (never pulling paths within 16–21u of walls/pillars!).
pub fn shortcut_waypoints(
    phys: &mut PhysState,
    points: &[[f32; 3]],
    exclude_refs: &[u32],
) -> Vec<[f32; 3]> {
    shortcut_waypoints_in_subspaces(phys, points, exclude_refs, &[])
}

/// Like [`shortcut_waypoints`], also refusing any direct shortcut chord that crosses an
/// `SBSP` SubSpace boundary without preserving authored crossing nodes.
pub fn shortcut_waypoints_in_subspaces(
    phys: &mut PhysState,
    points: &[[f32; 3]],
    exclude_refs: &[u32],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Vec<[f32; 3]> {
    if points.len() <= 2 || phys.world.fixed_bounds().is_none() {
        return points.to_vec();
    }
    let mut out = Vec::with_capacity(points.len());
    let mut anchor = 0usize;
    out.push(points[anchor]);
    while anchor + 1 < points.len() {
        let mut farthest = anchor + 1;
        let max_j = (anchor + 10).min(points.len() - 1);
        for j in (anchor + 2..=max_j).rev() {
            let hd = (points[j][0] - points[anchor][0]).hypot(points[j][1] - points[anchor][1]);
            // A sloped chord can clear the lifted body while cutting off
            // the inside treads of a curved staircase. Keep bends wider
            // than the walking footprint on multi-step climbs.
            let stair_bend = matches!(phys.space, nvf_play::phys::cells::Space::Interior(_))
                && (points[j][2] - points[anchor][2] > fnv_phys::CharacterParams::default().step_height
                    || out.len() >= 2 && points[anchor][2] - out[out.len()-2][2] > fnv_phys::CharacterParams::default().step_height)
                && points[anchor+1..j].iter().any(|p| {
                    let dx = points[j][0] - points[anchor][0];
                    let dy = points[j][1] - points[anchor][1];
                    ((p[0]-points[anchor][0])*dy - (p[1]-points[anchor][1])*dx).abs() > hd * 22.
                });
            if !stair_bend && hd <= SHORTCUT_RANGE
                && fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(
                    subspaces,
                    points[anchor],
                    points[j],
                )
                && capsule_corridor_clear(phys, points[anchor], points[j], 22.0, 128.0, exclude_refs)
            {
                farthest = j;
                break;
            }
        }
        out.push(points[farthest]);
        anchor = farthest;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_phys::{PhysParams, PhysWorld};

    fn make_phys_with_floor_and_pillar() -> PhysState {
        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
        assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [600.0, 400.0, 8.0]));
        assert!(phys.world.add_static_box(2, [160.0, 0.0, 120.0], [28.0, 28.0, 120.0]));
        phys.world.update_queries();
        phys
    }

    #[test]
    fn whiskers_steer_around_pillar_and_stairs_stay_straight() {
        let mut phys = make_phys_with_floor_and_pillar();
        let params = WhiskerParams::default();

        let decision = steer_around_obstacles(&mut phys, [100.0, 0.0, 0.0], [1.0, 0.0], 1.0, &[], &params);
        assert!(decision.deflected, "expected whisker deflection around pillar: {decision:?}");
        assert!(
            decision.dir[1].abs() > 0.3,
            "expected lateral steer around pillar, got {:?}",
            decision.dir
        );

        let open = steer_around_obstacles(&mut phys, [100.0, 140.0, 0.0], [1.0, 0.0], 1.0, &[], &params);
        assert!(!open.deflected);
        assert!((open.dir[0] - 1.0).abs() < 1e-3);

        assert!(phys.world.add_static_box(3, [220.0, 240.0, 10.0], [40.0, 60.0, 10.0]));
        phys.world.update_queries();
        let stair = steer_around_obstacles(&mut phys, [155.0, 240.0, 0.0], [1.0, 0.0], 1.0, &[], &params);
        assert!(!stair.deflected, "climbable stair must not cause lateral swerve: {stair:?}");
        assert!((stair.dir[0] - 1.0).abs() < 1e-3);
    }

    #[test]
    fn persistent_avoid_state_clears_wide_shop_counter_without_oscillating() {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
        // Floor + wide shop counter spanning y in [-90, 90] at x in [160, 200], height 54u.
        assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [400.0, 300.0, 8.0]));
        assert!(phys.world.add_static_box(2, [180.0, 0.0, 27.0], [20.0, 90.0, 27.0]));
        phys.world.update_queries();

        let goal = [320.0_f32, 0.0, 0.0];
        let mut pos = [80.0_f32, 0.0, 0.0];
        let mut avoid = AvoidState::default();
        let mut side_flips = 0usize;
        let mut prev_side = avoid.side;

        for _ in 0..80 {
            let dx = goal[0] - pos[0];
            let dy = goal[1] - pos[1];
            let dist = dx.hypot(dy);
            if dist <= 24.0 {
                break;
            }
            let params = WhiskerParams {
                reach: 68.0,
                goal_dist: Some(dist),
                ..Default::default()
            };
            let decision = steer_around_obstacles_persistent(
                &mut phys,
                pos,
                [dx / dist, dy / dist],
                &mut avoid,
                0.05,
                &[],
                &params,
            );
            if (decision.side_bias - prev_side).abs() > 0.5 {
                side_flips += 1;
                prev_side = decision.side_bias;
            }
            let target = [pos[0] + decision.dir[0] * 10.0, pos[1] + decision.dir[1] * 10.0, pos[2]];
            let step = crate::locomotion::step_npc_swept(&mut phys, pos, target, 22.0, 128.0, &[], &[]);
            pos = step.pos;
        }

        let rem = (goal[0] - pos[0]).hypot(goal[1] - pos[1]);
        assert!(
            rem <= 32.0,
            "persistent wall-follow must walk cleanly around wide shop counter to goal, rem={rem:.1} pos={pos:?}"
        );
        assert!(
            side_flips <= 1,
            "must never alternate-frame flip side_bias against a counter, flips={side_flips}"
        );
    }

    #[test]
    fn shortcut_waypoints_removes_open_zigzag_and_respects_pillar() {
        let mut phys = make_phys_with_floor_and_pillar();

        let open_zigzag = [
            [0.0, 180.0, 0.0],
            [120.0, 220.0, 0.0],
            [240.0, 160.0, 0.0],
            [360.0, 180.0, 0.0],
        ];
        let smoothed = shortcut_waypoints(&mut phys, &open_zigzag, &[]);
        assert_eq!(
            smoothed,
            vec![[0.0, 180.0, 0.0], [360.0, 180.0, 0.0]],
            "open PGRD zig-zag should string-pull to direct segment"
        );

        let around_pillar = [
            [40.0, 0.0, 0.0],
            [160.0, 96.0, 0.0],
            [280.0, 0.0, 0.0],
        ];
        let kept = shortcut_waypoints(&mut phys, &around_pillar, &[]);
        assert_eq!(
            kept.len(),
            3,
            "string-pulling must keep the pillar detour waypoint: {kept:?}"
        );
    }

    #[test]
    fn near_goal_converges_to_target_npc_or_door_without_oscillating() {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
        assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [500.0, 300.0, 8.0]));
        assert!(phys.world.add_static_box(2, [330.0, 0.0, 96.0], [14.0, 200.0, 96.0]));
        phys.world.update_queries();

        let target = [300.0_f32, 0.0, 0.0];
        let crowd = [target, [300.0, 26.0, 0.0]];

        let mut pos = [140.0_f32, 0.0, 0.0];
        let mut side = 1.0_f32;
        let step_size = 12.0_f32;
        let mut prev_dist = (target[0] - pos[0]).hypot(target[1] - pos[1]);
        let mut reversals = 0usize;

        for _ in 0..32 {
            let dx = target[0] - pos[0];
            let dy = target[1] - pos[1];
            let dist = dx.hypot(dy);
            if dist < 12.0 {
                break;
            }
            let params = WhiskerParams {
                reach: 72.0,
                crowd_radius: 56.0,
                goal_dist: Some(dist),
                ..Default::default()
            };
            let decision = steer_around_obstacles(
                &mut phys,
                pos,
                [dx / dist, dy / dist],
                side,
                &crowd,
                &params,
            );
            side = decision.side_bias;
            pos[0] += decision.dir[0] * step_size;
            pos[1] += decision.dir[1] * step_size;
            let next_dist = (target[0] - pos[0]).hypot(target[1] - pos[1]);
            if next_dist > prev_dist + 0.5 {
                reversals += 1;
            }
            prev_dist = next_dist;
        }

        let final_dist = (target[0] - pos[0]).hypot(target[1] - pos[1]);
        assert!(
            final_dist < 16.0,
            "actor must converge cleanly within < 16u of wall-backed target NPC/door, ended at {final_dist:.1}u ({pos:?})"
        );
        assert_eq!(
            reversals, 0,
            "actor must approach target NPC/door monotonically without oscillating"
        );
    }

    #[test]
    fn within_48u_suppresses_crowd_and_back_wall_but_still_deflects_solid_front_wall() {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
        assert!(phys.world.add_static_box(1, [200.0, 0.0, -8.0], [500.0, 300.0, 8.0]));
        assert!(phys.world.add_static_box(2, [220.0, 0.0, 96.0], [8.0, 28.0, 96.0]));
        phys.world.update_queries();

        let params_clear = WhiskerParams {
            reach: 72.0,
            crowd_radius: 56.0,
            goal_dist: Some(40.0),
            ..Default::default()
        };
        let d_clear = steer_around_obstacles(
            &mut phys,
            [164.0, 0.0, 0.0],
            [1.0, 0.0],
            1.0,
            &[[200.0, 4.0, 0.0]],
            &params_clear,
        );
        assert!(
            !d_clear.deflected,
            "within 48u with wall behind target and crowding NPC, must walk straight: {d_clear:?}"
        );

        let params_blocked = WhiskerParams {
            reach: 72.0,
            crowd_radius: 56.0,
            goal_dist: Some(44.0),
            ..Default::default()
        };
        let d_blocked = steer_around_obstacles(
            &mut phys,
            [194.0, 0.0, 0.0],
            [1.0, 0.0],
            1.0,
            &[],
            &params_blocked,
        );
        assert!(
            d_blocked.deflected && d_blocked.dir[1].abs() > 0.3,
            "solid static wall strictly blocking center ray within 48u must still deflect: {d_blocked:?}"
        );
    }

    #[test]
    fn los_walkable_clear_rejects_thin_post_between_rays_and_short_sealed_segment() {
        // 1. Test a 6u-wide thin vertical post (`half_y = 3.0`) across multiple shifted lateral
        //    offsets (including +5u spanning [2, 8] between the old 0 and +10 rays, -5u, +10u,
        //    +15u, -18u): the step-lifted 22u capsule sweep MUST reject EVERY offset inside the
        //    actor's capsule width, while allowing an open corridor well outside the post!
        for offset_y in [0.0_f32, 5.0, -5.0, 10.0, 15.0, -18.0] {
            let mut phys = PhysState::default();
            phys.world = nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(
                PhysParams::default(),
            ));
            assert!(phys.world.add_static_box(1, [100.0, 0.0, -8.0], [300.0, 200.0, 8.0]));
            assert!(phys.world.add_static_box(
                2,
                [80.0, offset_y, 64.0],
                [3.0, 3.0, 64.0],
            ));
            phys.world.update_queries();

            assert!(
                !los_walkable_clear(&mut phys, [20.0, 0.0, 0.0], [140.0, 0.0, 0.0], &[]),
                "thin 6u post at shifted lateral offset y={offset_y} must be rejected by swept capsule LOS"
            );
            assert!(
                los_walkable_clear(&mut phys, [20.0, -50.0, 0.0], [140.0, -50.0, 0.0], &[]),
                "unobstructed parallel control corridor must remain clear (offset_y={offset_y})"
            );
        }

        // 2. Thin sealed glass/wall partition (2u thick) at x = 200 separating a short 5u segment
        //    [197.5, 202.5]: must NEVER bypass collision checks!
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(PhysWorld::new(PhysParams::default()));
        assert!(phys.world.add_static_box(1, [100.0, 0.0, -8.0], [300.0, 200.0, 8.0]));
        assert!(phys.world.add_static_box(3, [200.0, -80.0, 64.0], [1.0, 40.0, 64.0]));
        phys.world.update_queries();

        assert!(
            !los_walkable_clear(&mut phys, [197.5, -80.0, 0.0], [202.5, -80.0, 0.0], &[]),
            "short 5u sealed segment across thin wall must NOT bypass swept capsule checks"
        );
        // Short 5u open segment well clear of the barrier (`y in [-120, -40]`) passes cleanly!
        assert!(
            los_walkable_clear(&mut phys, [197.5, -155.0, 0.0], [202.5, -155.0, 0.0], &[]),
            "short 5u unobstructed segment must remain clear"
        );
    }
}

pub(crate) fn landing_clear(phys: &mut PhysState, at: [f32; 3], radius: f32, height: f32, exclude: &[u32]) -> bool {
    let mut filter = static_nav_filter(&[], exclude);
    filter.no_dynamic = false;
    let q = phys.world.queries_no_hitvol();
    let Some(floor) = q.ray([at[0], at[1], at[2] + 4.], [0., 0., -1.], 8., &filter) else {
        return false;
    };
    if floor.normal[2] < 0.62 || (floor.point[2] - at[2]).abs() > 2. {
        return false;
    }
    let above = [at[0], at[1], at[2] + 2.];
    q.sweep_capsule(above, [at[0], at[1], at[2] + 1.], radius, height, &filter)
        .is_none()
}

/// Standing clearance for a load-door portal approach/landing: verifies a solid walkable
/// floor directly underfoot (`normal.z >= 0.62`) and sweeps the actor's step-lifted body
/// envelope (`[z + step_lift, z + height]`, matching `capsule_sweep_hit_with_exclude`) so
/// walkable sloped staircases (e.g. 35° dungeon stairs) do not self-intersect the lower
/// capsule hemisphere while walls, pillars, closed doors, low ceilings, and voids still
/// block [design].
pub(crate) fn portal_landing_clear(
    phys: &mut PhysState,
    at: [f32; 3],
    radius: f32,
    height: f32,
    step_lift: f32,
    exclude: &[u32],
) -> bool {
    let mut filter = static_nav_filter(&[], exclude);
    filter.no_dynamic = false;
    let q = phys.world.queries_no_hitvol();
    let Some(floor) = q.ray([at[0], at[1], at[2] + 4.], [0., 0., -1.], 8., &filter) else {
        return false;
    };
    if floor.normal[2] < 0.62 || (floor.point[2] - at[2]).abs() > 2. {
        return false;
    }
    let lift = step_lift.min(height * 0.28).max(1.0);
    let body_height = (height - lift).max(radius * 2.0);
    let above = [at[0], at[1], at[2] + lift + 1.0];
    let to = [at[0], at[1], at[2] + lift];
    q.sweep_capsule(above, to, radius, body_height, &filter)
        .is_none()
}

/// [design] Follow exactly the two segments checked at planning time. No
/// steering offset, corner cutting or reuse of a stale landing is allowed.
pub(crate) fn checked_drop_step(
    phys: &mut PhysState,
    edge: ([f32; 3], [f32; 3]),
    prev: [f32; 3],
    next: [f32; 3],
    radius: f32,
    height: f32,
    authorized: &[u32],
) -> bool {
    let (a, b) = edge;
    let Some((start, end)) = verified_ledge_drop(phys, a, b, radius, height, authorized) else { return false };
    if (start[2] - a[2]).abs() > 0.01 || (end[2] - b[2]).abs() > 0.01
        || !landing_clear(phys, b, radius, height, &[]) {
        return false;
    }
    let corner = [b[0], b[1], a[2]];
    let on_segment = |from: [f32; 3], to: [f32; 3]| {
        let start = bevy::math::Vec3::from(from);
        let axis = bevy::math::Vec3::from(to) - start;
        let len = axis.length();
        let dir = axis.normalize_or_zero();
        let progress = |p: [f32; 3]| {
            let displacement = bevy::math::Vec3::from(p) - start;
            let t = displacement.dot(dir);
            ((-0.01..=len + 0.01).contains(&t) && (displacement - dir * t).length() < 0.01).then_some(t)
        };
        progress(prev).zip(progress(next)).is_some_and(|(u, v)| v >= u)
    };
    let horizontal = on_segment(a, corner);
    if !horizontal && !on_segment(corner, b) {
        return false;
    }
    let (skin, height) = if horizontal { drop_body(radius, height) } else { (1., height) };
    let mut filter = static_nav_filter(&[], if horizontal { authorized } else { &[] });
    filter.no_dynamic = false;
    let lift = |v: [f32; 3]| [v[0], v[1], v[2] + skin];
    phys.world
        .queries_no_hitvol()
        .sweep_capsule(lift(prev), lift(next), radius, height, &filter)
        .is_none()
}

/// [design] A rounded foot can rest against a steep bevel with no surface
/// under its center. Admit an uphill recovery only along a continuous rise
/// to a walkable, body-wide landing. The controller still sweeps every tick.
pub(crate) fn rising_landing(
    q: &fnv_phys::Queries<'_>,
    filter: &Filter,
    feet: [f32; 3],
    dir: [f32; 2],
    p: fnv_phys::CharacterParams,
) -> bool {
    let step = p.step_height.max(p.stair_step_height) + p.skin;
    let lift = p.jump_height + step;
    let mut z = feet[2];
    let mut flat = 0;
    for i in 4..=24 {
        let d = p.radius * (i as f32 * 0.25);
        let at = [feet[0] + d * dir[0], feet[1] + d * dir[1], feet[2] + lift];
        let Some(floor) = q.ray(at, [0., 0., -1.], lift + p.skin, filter) else {
            return false;
        };
        if floor.normal[2] < 0.35 || floor.point[2] - z > step || floor.point[2] < z - p.radius * 0.25 {
            return false;
        }
        z = floor.point[2];
        if z > feet[2] + p.skin && floor.normal[2] >= p.max_slope_deg.to_radians().cos() {
            flat += 1;
            if flat >= 9 {
                let base = [at[0] - dir[0] * p.radius, at[1] - dir[1] * p.radius, z + p.skin];
                let top = [base[0], base[1], base[2] + p.skin];
                return q.sweep_capsule(base, top, p.radius, p.height, filter).is_none();
            }
        } else {
            flat = 0;
        }
    }
    false
}

/// A swimmer approaching a dry tread sees the bank at chest height.
/// Ground-level wall avoidance would continually steer away from it.
/// Jump only toward a nearby, supported shelf with clear overhead space.
pub(crate) fn swim_exit(phys: &mut PhysState, feet: [f32; 3], goal: [f32; 3]) -> Option<bool> {
    let c = phys.player.as_ref()?;
    let p = c.params;
    if !matches!(phys.space, nvf_play::phys::cells::Space::Interior(_)) {
        return None;
    }
    let water = phys.world.water_surface_for(feet)?;
    let span = (feet[0] - goal[0]).hypot(feet[1] - goal[1]);
    if feet[2] > water
        || goal[2] < water
        || goal[2] > water + p.stair_step_height
        || span > p.height * 1.5
    {
        return None;
    }
    let filter = static_nav_filter(&[c.key()], &[]);
    let q = phys.world.queries_no_hitvol();
    let tread = q.ray(
        [goal[0], goal[1], goal[2] + p.step_height],
        [0., 0., -1.],
        p.step_height * 2.,
        &filter,
    )?;
    let top = water - p.float_depth + p.jump_height * p.swim_jump_mult;
    let lift = p.stair_step_height;
    let contact = q.sweep_capsule(
        [feet[0], feet[1], top + lift],
        [goal[0], goal[1], top + lift],
        p.radius,
        p.height - lift,
        &filter,
    );
    if tread.normal[2] < p.max_slope_deg.to_radians().cos()
        || tread.point[2] < water
        || top < tread.point[2]
        || contact.is_some()
    {
        return None;
    }
    Some(c.swimming)
}

/// Interior support can change from a solid tread to deep water or an
/// adjacent higher tread. Do not treat either as a fall into empty space.
pub(crate) fn supported_transition(
    q: &fnv_phys::Queries<'_>,
    filter: &Filter,
    feet: [f32; 3],
    dir: [f32; 2],
    p: fnv_phys::CharacterParams,
    walking: bool,
) -> bool {
    let at = |d: f32| [feet[0] + dir[0] * d, feet[1] + dir[1] * d, feet[2]];
    let down = [0., 0., -1.];
    // At a wet edge leave buoyancy, sliding and collisions to the KCC.
    if q.water_surface_for(feet).is_some_and(|level| {
        feet[2] <= level + p.stair_step_height
            && feet[2] >= level - p.wade_depth
            && q.water_surface_for(at(p.radius)) == Some(level)
            && q.ray(
                [feet[0], feet[1], level + p.skin],
                down,
                p.wade_depth + p.skin,
                filter,
            )
            .is_none()
    }) {
        return true;
    }
    if !walking {
        return false;
    }
    // A ray can miss or graze a vertical join between tread meshes.
    // Require both treads inside one step, tolerate only one narrow seam
    // and require the entire forward half of the foot on the upper floor.
    let limit = p.stair_step_height.max(p.step_height) + p.skin;
    let cos = p.max_slope_deg.to_radians().cos();
    let surface = |d| {
        let [x, y, z] = at(d);
        q.ray([x, y, z + limit], down, 2. * limit, filter)
    };
    let stride = p.radius / 8.;
    let low = surface(0.)
        .filter(|h| h.normal[2] >= cos)
        .or_else(|| surface(-stride));
    let (Some(low), Some(high)) = (low, surface(p.radius)) else {
        return false;
    };
    let rise = high.point[2] - low.point[2];
    if rise <= p.skin || rise > limit || low.normal[2] < cos || high.normal[2] < cos {
        return false;
    }
    let mut seam = false;
    (1..=12).all(|i| {
        let d = p.radius * i as f32 / 8.;
        match surface(d) {
            Some(h) => {
                h.point[2] >= low.point[2] - p.skin
                    && h.point[2] <= high.point[2] + p.skin
                    && (d < p.radius || h.normal[2] >= cos)
            }
            None if !seam && d < p.radius && stride <= 3. => {
                seam = true;
                true
            }
            _ => false,
        }
    })
}
