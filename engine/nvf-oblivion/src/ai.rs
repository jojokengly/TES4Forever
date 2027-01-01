//! Native Oblivion Radiant AI state, PGRD A* pathfinding, faction hostility,
//! shop hours, essential knockout recovery, NPC chatter, and unit tests.

pub mod exterior;

use bevy::prelude::*;
use fnv_game::oblivion_systems::{select_radiant_package, OblivionPackageType, RadiantPackageEntry};
use fnv_game::package::{Clock, Schedule};
use fnv_sim::FormId;
use fnv_world::pathgrid::PathGrid;
use std::collections::{BTreeMap, BTreeSet};

pub mod companion_arrival;
pub mod social;

/// Default Oblivion shop opening hour (`08:00`).
pub const SHOP_OPEN_HOUR: f64 = 8.0;
/// Default Oblivion shop closing hour (`20:00`).
pub const SHOP_CLOSE_HOUR: f64 = 20.0;
/// Seconds an Essential NPC remains unconscious before recovering.
#[allow(dead_code)]
/// Default unconscious duration for knocked-out essential NPCs [design].
pub const ESSENTIAL_UNCONSCIOUS_SECS: f32 = 10.0;
/// Cooldown between ambient NPC-to-NPC chatter exchanges in seconds [design].
pub const DEFAULT_CHATTER_COOLDOWN_SECS: f32 = 18.0;
/// Maximum distance (game units) between two NPCs starting ambient chatter [design].
pub const CHATTER_MAX_DISTANCE: f32 = 384.0;
/// Default arrival distance (game units) when advancing along `PGRD` waypoints [design].
pub const WAYPOINT_ARRIVAL_RADIUS: f32 = 48.0;
/// Minimum bounty at which guards treat the player as hostile on sight
/// (`iCrimeGoldAttackMin`, `0x000C4A27`) [observed: `Oblivion.esm` GMST].
pub const GUARD_BOUNTY_HOSTILE_THRESHOLD: i32 = 500;



/// Shop operating hours window in game hours (`0.0..24.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OblivionShopHours {
    pub open_hour: f64,
    pub close_hour: f64,
}

impl Default for OblivionShopHours {
    fn default() -> Self {
        Self { open_hour: SHOP_OPEN_HOUR, close_hour: SHOP_CLOSE_HOUR }
    }
}

impl OblivionShopHours {
    /// Returns `true` when `hour` falls inside `[open_hour, close_hour]`, handling
    /// both daytime windows (`8.0..=20.0`) and overnight wrap-around windows.
    pub fn is_open(self, hour: f64) -> bool {
        if !hour.is_finite() || !self.open_hour.is_finite() || !self.close_hour.is_finite() {
            return false;
        }
        let h = hour.rem_euclid(24.0);
        let open = self.open_hour.rem_euclid(24.0);
        let close = self.close_hour.rem_euclid(24.0);
        if open <= close {
            h >= open && h <= close
        } else {
            h >= open || h <= close
        }
    }
}

/// Combat/hostility disposition derived purely from `FACT`, `AIDT`, bounty, and state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OblivionCombatDisposition {
    Neutral,
    Alert,
    Hostile,
    Flee,
    Unconscious,
}

/// Pending ambient NPC-to-NPC conversation request emitted by [`select_npc_chatter_pairs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionChatterIntent {
    pub speaker: FormId,
    pub listener: FormId,
}

/// Pending melee attack swing emitted by a hostile Oblivion NPC or creature in strike range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OblivionNpcMeleeAttack {
    pub attacker: FormId,
    pub damage: f32,
    pub is_creature: bool,
}

/// Pending melee attack wind-up telegraph emitted when a hostile Oblivion NPC or creature
/// starts an attack swing (plays attack clip at wind-up onset before impact lands).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OblivionNpcMeleeWindup {
    pub attacker: FormId,
    pub is_creature: bool,
}

/// Detection range (game units) for hostile NPCs/creatures against a standing player.
pub const HOSTILE_DETECT_RANGE: f32 = 1400.0;
/// Detection range (game units) against a sneaking player.
pub const HOSTILE_SNEAK_DETECT_RANGE: f32 = 520.0;
/// Detection/pursuit range (game units) once provoked or already engaged.
pub const HOSTILE_PROVOKED_RANGE: f32 = 2400.0;
/// Melee strike range (game units) at which a pursuing enemy swings at the player.
pub const HOSTILE_MELEE_STRIKE_RANGE: f32 = 128.0;
/// Cooldown (seconds) between hostile enemy melee swings (fallback / creature baseline).
pub const HOSTILE_ATTACK_COOLDOWN_SECS: f32 = 1.25;
/// Unarmed humanoid opening wind-up (seconds) [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270, median 0.355s].
pub const UNARMED_ATTACK_WINDUP_SECS: f32 = 0.355;
/// Unarmed within-burst swing gap (seconds) [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270, median 0.403s].
pub const UNARMED_BURST_INTERVAL_SECS: f32 = 0.403;
/// Armed melee weapon opening wind-up (seconds) [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270, median 0.447s].
pub const ARMED_ATTACK_WINDUP_SECS: f32 = 0.447;
/// Armed within-burst swing gap (seconds) [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270, median 0.494s].
pub const ARMED_BURST_INTERVAL_SECS: f32 = 0.494;
/// Creature opening wind-up (seconds) [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270, median 0.770s].
pub const CREATURE_ATTACK_WINDUP_SECS: f32 = 0.770;
/// Creature swing interval (seconds) [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270, median 1.129s].
pub const CREATURE_ATTACK_INTERVAL_SECS: f32 = 1.129;
/// Recovery pause (seconds) between humanoid attack bursts, calibrated to ~5.86-6.02 swings/10s [design] [hypothesis].
pub const NPC_BURST_RECOVERY_PAUSE_SECS: f32 = 1.05;
/// Swings per humanoid melee attack burst before taking a recovery pause [design] [hypothesis].
pub const NPC_MELEE_BURST_SWINGS: u8 = 2;
/// Stagger/recoil duration (seconds) when an unarmed humanoid melee strike is blocked [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270, 0.85s].
pub const BLOCK_RECOIL_STAGGER_SECS: f32 = 0.85;
/// Stagger/recoil duration (seconds) when an armed melee strike or creature attack is blocked [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270, 1.53s].
pub const BLOCK_RECOIL_ARMED_SECS: f32 = 1.53;
/// Knockdown stagger duration (seconds) on Master Block knockdown perk (`B23`).
pub const BLOCK_KNOCKDOWN_STAGGER_SECS: f32 = 2.0;
/// Interval (seconds) between combat pursuit path replans.
pub const HOSTILE_REPATH_INTERVAL_SECS: f32 = 0.45;

mod wander;
pub use wander::{update_wander_seats, WanderRest};

/// Per-NPC Oblivion AI runtime state tracked on entities and in [`OblivionAiSystemState`].
#[derive(Component, Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub struct OblivionNpcAiState {
    pub form_id: FormId,
    pub cell_id: u32,
    pub pos: [f32; 3],
    pub path_waypoints: Vec<[f32; 3]>,
    pub waypoint_idx: usize,
    pub wander: WanderRest,
    pub aggression: u8,
    pub confidence: u8,
    pub energy: u8,
    pub responsibility: u8,
    pub factions: Vec<(FormId, i32)>,
    pub essential: bool,
    pub unconscious_timer: f32,
    pub escort_target: Option<FormId>,
    pub chatter_cooldown: f32,
    pub current_package: Option<OblivionPackageType>,
    pub is_guard: bool,
    pub authored_defaults_loaded: bool,
    pub guard_arrest_cooldown: f32,
    pub provoked: bool,
    pub hp_ratio: f32,
    pub move_speed: f32,
    pub packages: Vec<RadiantPackageEntry>,
    pub completed_daily_packages: BTreeSet<FormId>,
    pub last_escort_cell: Option<u32>,
    pub needs_door_follow: bool,
    /// `true` once packages/targets have been populated from authoritative `Game`
    /// `PACK` records rather than the synthetic fallback schedule.
    pub has_authored_packages: bool,
    /// Active `PACK` FormID owned by `Game::extra[actor].current_package`.
    pub authoritative_package_id: Option<FormId>,
    /// Target actor/object reference resolved from the active `Game` `PACK`.
    pub package_target_ref: Option<FormId>,
    /// True strictly when the active authoritative package is a TES4 `PackageType::Find`
    /// targeting a `CREA`/`NPC_` `ObjectId` with a live resolved actor target.
    pub find_object_actor_active: bool,
    /// Destination cell resolved from the active `Game` `PACK`.
    pub package_target_cell: Option<u32>,
    /// Concrete destination coordinates resolved from the active `Game` `PACK`
    /// so `Travel`/`Escort`/`Follow`/`Eat`/`UseItemAt`/`CastMagic` move to their
    /// authored goal instead of picking random wander waypoints.
    pub package_target_pos: Option<[f32; 3]>,
    /// Optional authored `PLDT` approach position (e.g. stand marker in a dual-reference
    /// `UseItemAt` package whose `PTDT` is a wall-mounted or counter-mounted activator).
    /// Used strictly as a walk-approach waypoint; never widens final activation reach
    /// or replaces `package_target_ref`/`package_target_pos`.
    pub package_approach_pos: Option<[f32; 3]>,
    /// Bounded history of stand poses where `interaction_clear` failed for the current
    /// `UseItemAt`/`Find` package, preventing zero-waypoint spin and `A <-> B` oscillation.
    pub rejected_interaction_stands: Vec<[f32; 3]>,
    /// True strictly while following a recovery path generated by `find_clear_interaction_stand`
    /// so the tight `INTERACTION_RECOVERY_ARRIVAL_RADIUS` never leaks to unrelated routes.
    pub interaction_recovery_active: bool,
    pub follow_radius: Option<f32>,
    /// Refreshed from the winning reference-bound Escort each sync:
    /// (maximum companion separation, marker arrival radius).
    pub escort_limits: Option<(f32, f32)>,
    /// Transient local guide and leash for a stationary NPC being escorted.
    pub guided_by: Option<(FormId, f32)>,
    /// Object delivery has a placement radius, not a follower leash.
    pub delivery_radius: Option<f32>,
    /// Only a static, point-bound Travel has a precise final radius.
    pub travel_radius: Option<f32>,
    pub travel_support: TravelSupport,
    /// Latest consumed combat disposition produced by `evaluate_npc_combat_disposition`.
    pub current_disposition: OblivionCombatDisposition,
    /// Count of consumed ambient chatter exchanges involving this NPC.
    pub chatter_events_consumed: u32,
    /// Count of completed authored/scheduled packages consumed by the host.
    pub packages_completed: u32,
    /// Authoritative dead flag synced from `Game::is_dead`.
    pub is_dead: bool,
    /// True for `CREA` / `creatures\*` rigs.
    pub is_creature: bool,
    /// True while this hostile NPC/creature is actively pursuing/engaging the player.
    pub combat_target_player: bool,
    /// True when the active `path_waypoints` / `planned_drops` / `same_cell_door` were
    /// planned specifically for combat pursuit (as opposed to independent package travel),
    /// so ending combat retires grounded chase routes without cancelling package routes.
    pub combat_route_active: bool,
    /// Remaining seconds before this enemy may launch its next melee swing.
    pub combat_attack_cooldown: f32,
    /// Remaining wind-up seconds before the currently telegraphed melee swing impacts.
    pub attack_windup_remaining: f32,
    /// `true` while an attack wind-up is in flight and waiting to deliver impact.
    pub attack_windup_active: bool,
    /// `true` when this NPC currently has a melee weapon equipped (selects armed vs unarmed cadence).
    pub has_equipped_weapon: bool,
    /// Swings remaining in the current attack burst before a recovery pause.
    pub burst_swings_left: u8,
    /// Remaining stagger/recoil seconds after an attack was blocked.
    pub recoil_timer: f32,
    /// Remaining seconds before this pursuing enemy replans its path toward the player.
    pub combat_repath_cooldown: f32,
    /// Base melee damage dealt when this enemy strikes the player.
    pub attack_damage: f32,
    /// Last authoritative `PACK` FormID for which goal completion was already reported
    /// (prevents double-firing `OnPackageDone` while allowing repeatable packages after reset).
    pub reported_goal_met_pkg: Option<FormId>,
    /// Smoothed yaw heading (radians) to prevent violent frame-to-frame rotation jitter on stairs.
    pub heading: f32,
    pub has_heading: bool,
    /// When the active package targets another cell, the in-cell `XTEL` load door position
    /// to walk toward, the destination `(cell_id, pos)` on the other side, and its `door_ref`.
    pub cross_cell_door_pos: Option<[f32; 3]>,
    pub target_in_current_world: bool,
    pub cross_cell_dest: Option<(u32, [f32; 3])>,
    pub cross_cell_door_ref: Option<FormId>,
    /// True when the actor's active `PACK` record sets `ALLOW_FALLS` (`PKDT 1 << 19`).
    pub allow_falls: bool,
    /// Full `PKDT` flags bitfield synced from the actor's active `PACK` record.
    pub package_flags: u32,
    /// Elapsed seconds without line of sight while actively pursuing the player.
    pub lost_sight_timer: f32,
    /// Last player position observed with clear line of sight during active pursuit.
    pub last_known_player_pos: Option<[f32; 3]>,
    /// Visibility-aware player target position produced by the latest AI tick
    /// (`Some(live_player_pos)` when visible/detected, `last_known_player_pos` during
    /// lost-contact decay, or `None` when undetected without a last-known position).
    pub visible_or_last_player_target_pos: Option<[f32; 3]>,
    /// Transient active verified one-way drop-down segment `(takeoff, landing)` being traversed.
    pub active_drop: Option<([f32; 3], [f32; 3])>,
    /// Transient planned verified one-way drop-down segments along `path_waypoints`.
    pub planned_drops: Vec<([f32; 3], [f32; 3])>,
    /// Transient cooldown (seconds) after crossing a same-cell `XTEL` load door (prevents ping-pong).
    pub same_cell_door_cooldown: f32,
    pub portal_history: Option<PortalHistory>,
    /// Seconds left in which the load door a crossing just arrived by must not be taken back
    /// whatever the package or goal now say (arrival hysteresis for any paired door).
    pub reverse_door_dwell: f32,
    /// Consecutive crossings that went straight back through the door just used; each one
    /// doubles the next dwell so an unstable route cannot ping-pong between two cells.
    pub reversal_streak: u8,
    /// A swept drop or revalidated portal pose must not be floor-snapped again.
    pub verified_vertical_pose: bool,
    /// True while an unplanned airborne recovery descent (`> 48u` entry threshold)
    /// is still descending toward verified ground support.
    pub airborne_recovery_active: bool,
    /// Transient active directed same-cell `XTEL` load door ending the current route leg.
    pub same_cell_door: Option<AccessiblePortal>,
    /// Persistent lateral obstacle-avoidance commitment (`+1.0` / `-1.0`) for `Hybrid` steering.
    pub nav_steer_side: f32,
    /// Telemetry tag of the navigation backend that produced the active route
    /// (`"classic_pgrd"`, `"hybrid"`, or `"runtime_navmesh"`).
    pub last_route_source: &'static str,
    /// True while a script `StartConversation` walk-up greet is pending for this NPC
    /// (`Game::walk_up_greets`), overriding passive Sleep/Sandbox schedules until arrival.
    pub walk_up_greet_active: bool,
    /// Elapsed seconds this NPC has spent walking up to the player for a pending
    /// `StartConversation` greet (caps furniture/door traps so `DisablePlayerControls`
    /// force-greets such as `Dark08Whodunit` stage 15 never softlock).
    pub walk_up_greet_elapsed: f32,
    /// Transient bounded memory of recently blocked edge segments `(from, to, ttl_secs)`
    /// avoided during subsequent retries (never persisted across saves).
    pub blocked_edges: Vec<([f32; 3], [f32; 3], f32)>,
    /// Transient per-door activation cooldowns so an actor requests normal activation
    /// once and waits for physical clearance (never persisted across saves).
    pub door_activate_cooldowns: BTreeMap<FormId, f32>,
    /// Transient elapsed seconds without meaningful horizontal progress while holding an
    /// active route, used to trigger a clean replan from the accepted pose.
    pub nav_stall_timer: f32,
    /// Transient anchor position for `nav_stall_timer`.
    pub nav_stall_anchor: [f32; 3],
    /// Transient flag set when live steering rejected this tick's proposed motion.
    pub last_step_rejected: bool,
    /// Transient tentative completion `(active_pkg, follow_done)` deferred until after
    /// live physics steering accepts the actor's final pose.
    pub tentative_arrival: Option<(Option<OblivionPackageType>, bool)>,
    /// Continuous navigation space (`Interior(cell)` or `World(worldspace)`) so exterior
    /// actors share proximity, separation, and `PGRI` routing across `4096x4096` cell seams.
    pub space: Option<fnv_nav::Space>,
    /// Persistent obstacle-avoidance wall-follow state (eliminates alternating `+-90°` flipping).
    pub avoid_state: crate::steering::AvoidState,
    /// Progress-based rolling stall tracker (allows smooth wall/furniture sliding without
    /// wiping `path_waypoints` on glancing contact).
    pub stall_tracker: crate::locomotion::StallTracker,
    /// Unified `DoorWait` state `(door_ref, elapsed_secs)` while waiting for an activated
    /// closed local door to swing clear without wiping waypoints or polluting `blocked_edges`.
    pub waiting_door: Option<(FormId, f32)>,
    /// Last continuous space observed for `escort_target` so exterior cell-seam crossings
    /// within the same `Space::World` never trigger false cross-door teleports.
    pub last_escort_space: Option<fnv_nav::Space>,
    /// Per-`(actor, door)` local door refusals (script refusal or `DoorWait` timeout),
    /// kept until THAT door changes state or the actor reloads/changes space [design].
    pub refused_doors: BTreeSet<FormId>,
    /// Transient cooldown (seconds) suppressing repeated full-cost pathfinding retries
    /// when `plan_route` returned `None` for the exact same `(cell_id, quantized_dest)`
    /// (cleared immediately on door changes, route invalidation, pushes, or target moves).
    pub failed_replan_cooldown: f32,
    /// Quantized `(cell_id, [x/16, y/16, z/16])` key for `failed_replan_cooldown`.
    pub failed_replan_key: Option<(u32, [i32; 3])>,
    /// Consecutive host ticks this NPC had no live `ActorRig` in the active scene
    /// (transient; used to park despawned non-escort NPCs into `dormant_npcs`).
    pub missing_rig_ticks: u8,
    /// Authoritative stamp `(pos_bits, cell_id, travel_serial, ref_cell_or_created_rev,
    /// refs_built, collision_rev, subspaces_len, swinging_hash)` proving a stationary NPC
    /// is already grounded so steady frames skip redundant `find_airborne_landing_z`
    /// physics raycasts (transient) (`H6`).
    pub grounded_stamp: Option<GroundedStamp>,
    /// Transient last authoritative simulation pose `(cell_id, space, pos)` imported from
    /// or written back to `SimState` (never persisted). Distinguishes a genuinely changed
    /// external `SimState` pose (including sub-128u moves) from an unchanged world pose so
    /// rigless followers retain their own accepted AI walking steps across ticks (`M1b`).
    pub last_imported_sim_pose: Option<(u32, Option<fnv_nav::Space>, [f32; 3])>,
    /// Transient flag set while this NPC is stepped without a live `ActorRig` so its first
    /// drawn tick distinguishes rigless-to-drawn handoff from continuing drawn ticks and
    /// publishes accepted rigless walking progress (even `> 128u`) before drawn sync (`M1c`).
    pub rigless_pose_pending_handoff: bool,
}

impl Default for OblivionNpcAiState {
    fn default() -> Self {
        Self {
            form_id: FormId(0),
            cell_id: 0,
            pos: [0.0; 3],
            path_waypoints: Vec::new(),
            waypoint_idx: 0,
            wander: Default::default(),
            aggression: 5,
            confidence: 50,
            energy: 50,
            responsibility: 50,
            factions: Vec::new(),
            essential: false,
            unconscious_timer: 0.0,
            escort_target: None,
            chatter_cooldown: 0.0,
            current_package: None,
            is_guard: false,
            authored_defaults_loaded: false,
            guard_arrest_cooldown: 0.0,
            provoked: false,
            hp_ratio: 1.0,
            move_speed: 140.0,
            packages: Vec::new(),
            completed_daily_packages: BTreeSet::new(),
            last_escort_cell: None,
            needs_door_follow: false,
            has_authored_packages: false,
            authoritative_package_id: None,
            package_target_ref: None,
            find_object_actor_active: false,
            package_target_cell: None,
            package_target_pos: None,
            package_approach_pos: None,
            rejected_interaction_stands: Vec::new(),
            interaction_recovery_active: false,
            follow_radius: None,
            escort_limits: None,
            guided_by: None,
            delivery_radius: None,
            travel_radius: None,
            travel_support: TravelSupport::Ordinary,
            current_disposition: OblivionCombatDisposition::Neutral,
            chatter_events_consumed: 0,
            packages_completed: 0,
            is_dead: false,
            is_creature: false,
            combat_target_player: false,
            combat_route_active: false,
            combat_attack_cooldown: 0.0,
            attack_windup_remaining: 0.0,
            attack_windup_active: false,
            has_equipped_weapon: false,
            burst_swings_left: 0,
            recoil_timer: 0.0,
            combat_repath_cooldown: 0.0,
            attack_damage: 8.0,
            reported_goal_met_pkg: None,
            heading: 0.0,
            has_heading: false,
            cross_cell_door_pos: None,
            target_in_current_world: false,
            cross_cell_dest: None,
            cross_cell_door_ref: None,
            allow_falls: false,
            package_flags: 0,
            lost_sight_timer: 0.0,
            last_known_player_pos: None,
            visible_or_last_player_target_pos: None,
            active_drop: None,
            planned_drops: Vec::new(),
            same_cell_door_cooldown: 0.0,
            portal_history: None,
            reverse_door_dwell: 0.0,
            reversal_streak: 0,
            verified_vertical_pose: false,
            airborne_recovery_active: false,
            same_cell_door: None,
            nav_steer_side: 1.0,
            last_route_source: "classic_pgrd",
            walk_up_greet_active: false,
            walk_up_greet_elapsed: 0.0,
            blocked_edges: Vec::new(),
            door_activate_cooldowns: BTreeMap::new(),
            nav_stall_timer: 0.0,
            nav_stall_anchor: [0.0; 3],
            last_step_rejected: false,
            tentative_arrival: None,
            space: None,
            avoid_state: crate::steering::AvoidState::default(),
            stall_tracker: crate::locomotion::StallTracker::default(),
            waiting_door: None,
            last_escort_space: None,
            refused_doors: BTreeSet::new(),
            failed_replan_cooldown: 0.0,
            failed_replan_key: None,
            missing_rig_ticks: 0,
            grounded_stamp: None,
            last_imported_sim_pose: None,
            rigless_pose_pending_handoff: false,
        }
    }
}

/// Drained per-tick AI outputs returned by [`consume_pending_ai_outputs`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConsumedAiOutputs {
    pub escort_transitions: Vec<(FormId, u32, u32)>,
    pub dispositions: BTreeMap<FormId, OblivionCombatDisposition>,
    pub chatter: Vec<OblivionChatterIntent>,
    pub completed_packages: Vec<(FormId, FormId)>,
    pub guard_arrests: Vec<FormId>,
    pub melee_attacks: Vec<OblivionNpcMeleeAttack>,
    pub melee_windups: Vec<OblivionNpcMeleeWindup>,
    pub package_activations: Vec<(FormId, FormId, FormId)>,
    pub door_transitions: Vec<(FormId, u32, [f32; 3])>,
    /// Maps each actor in `door_transitions` to the originating `XTEL` `door_ref` for live revalidation.
    pub door_transition_refs: BTreeMap<FormId, FormId>,
    pub door_activations: Vec<(FormId, FormId)>,
    pub walk_up_arrivals: Vec<FormId>,
}

/// Maps `fnv_game::package::PackageType` to `OblivionPackageType`.
pub fn map_package_type(ty: fnv_game::package::PackageType) -> Option<OblivionPackageType> {
    use fnv_game::package::PackageType as P;
    match ty {
        P::Find => Some(OblivionPackageType::Find),
        P::Follow => Some(OblivionPackageType::Follow),
        P::Escort => Some(OblivionPackageType::Escort),
        P::Eat => Some(OblivionPackageType::Eat),
        P::Sleep => Some(OblivionPackageType::Sleep),
        P::Wander => Some(OblivionPackageType::Wander),
        P::Travel => Some(OblivionPackageType::Travel),
        P::Accompany => Some(OblivionPackageType::Accompany),
        P::UseItemAt => Some(OblivionPackageType::UseItemAt),
        P::Ambush => Some(OblivionPackageType::Ambush),
        P::FleeNotCombat => Some(OblivionPackageType::FleeNonCombat),
        P::CastMagic => Some(OblivionPackageType::CastMagic),
        P::Dialogue => Some(OblivionPackageType::Dialogue),
        P::Sandbox | P::Patrol | P::Guard | P::UseWeapon | P::Other(_) => None,
    }
}

/// The verified trajectory starts horizontally. Replanning before the
/// vertical leg strands the actor beyond the lip at takeoff height.
fn is_airborne_drop(npc: &OblivionNpcAiState) -> bool {
    npc.active_drop.is_some_and(|(a, b)| npc.pos != a && npc.pos != b)
}

/// Synchronizes authoritative `Game` package ownership, target, and optional
/// authored schedule entries onto an [`OblivionNpcAiState`].
pub fn apply_authoritative_game_sync(
    npc: &mut OblivionNpcAiState,
    package_id: Option<FormId>,
    package_type: Option<OblivionPackageType>,
    target_ref: Option<FormId>,
    target_cell: Option<u32>,
    target_pos: Option<[f32; 3]>,
    authored_schedule: Option<Vec<RadiantPackageEntry>>,
) {
    if npc.authoritative_package_id != package_id {
        npc.guided_by = None;
        npc.wander = Default::default();
    }
    if let Some(schedule) = authored_schedule {
        if !schedule.is_empty() {
            npc.packages = schedule;
            npc.has_authored_packages = true;
        }
    }
    if let Some(pid) = package_id {
        if npc.authoritative_package_id != Some(pid)
            || (package_type == Some(OblivionPackageType::UseItemAt)
                && (npc.package_target_ref != target_ref || npc.package_target_cell != target_cell
                    || npc.package_target_pos != target_pos))
        {
            if is_airborne_drop(npc) {
                let (a, b) = npc.active_drop.expect("checked airborne");
                // Never orphan an already-airborne vertical drop mid-flight on package change;
                // finish only the active drop onto `b`, then replan on solid ground.
                npc.path_waypoints = vec![a, b];
                npc.waypoint_idx = 1;
                npc.planned_drops = vec![(a, b)];
            } else {
                npc.path_waypoints.clear();
                npc.waypoint_idx = 0;
                npc.combat_route_active = false;
            }
            npc.blocked_edges.clear();
            npc.nav_stall_timer = 0.0;
            npc.tentative_arrival = None;
            npc.avoid_state.reset();
            npc.stall_tracker.reset();
            npc.waiting_door = None;
            npc.escort_target = None;
            npc.last_escort_cell = None;
            npc.last_escort_space = None;
            npc.needs_door_follow = false;
            npc.reported_goal_met_pkg = None;
            npc.package_approach_pos = None;
            npc.rejected_interaction_stands.clear();
            npc.interaction_recovery_active = false;
        }
        npc.authoritative_package_id = Some(pid);
        npc.has_authored_packages = true;
    } else if npc.has_authored_packages {
        npc.authoritative_package_id = None;
        npc.current_package = None;
        npc.escort_target = None;
        npc.last_escort_cell = None;
        npc.last_escort_space = None;
        npc.needs_door_follow = false;
        if is_airborne_drop(npc) {
            let (a, b) = npc.active_drop.expect("checked airborne");
            npc.path_waypoints = vec![a, b];
            npc.waypoint_idx = 1;
            npc.planned_drops = vec![(a, b)];
        } else {
            npc.path_waypoints.clear();
            npc.waypoint_idx = 0;
            npc.combat_route_active = false;
        }
        npc.blocked_edges.clear();
        npc.nav_stall_timer = 0.0;
        npc.tentative_arrival = None;
        npc.avoid_state.reset();
        npc.stall_tracker.reset();
        npc.waiting_door = None;
        npc.reported_goal_met_pkg = None;
        npc.package_approach_pos = None;
        npc.rejected_interaction_stands.clear();
        npc.interaction_recovery_active = false;
    }
    if let Some(pt) = package_type {
        npc.current_package = Some(pt);
        if matches!(pt, OblivionPackageType::Escort | OblivionPackageType::Follow | OblivionPackageType::Accompany) {
            if npc.escort_target != target_ref {
                npc.last_escort_cell = None;
                npc.needs_door_follow = false;
            }
            npc.escort_target = target_ref;
        } else {
            npc.escort_target = None;
            npc.last_escort_cell = None;
            npc.needs_door_follow = false;
        }
    } else if package_id.is_none() || target_ref.is_none() {
        npc.escort_target = None;
        npc.last_escort_cell = None;
        npc.needs_door_follow = false;
    }
    npc.escort_limits = None;
    npc.delivery_radius = None;
    npc.travel_radius = None;
    npc.travel_support = TravelSupport::Ordinary;
    npc.package_target_ref = if package_id.is_some() { target_ref } else { None };
    npc.package_target_cell = if package_id.is_some() { target_cell } else { None };
    npc.package_target_pos = if package_id.is_some() { target_pos } else { None };
    if package_id.is_none() {
        npc.package_approach_pos = None;
        npc.rejected_interaction_stands.clear();
        npc.interaction_recovery_active = false;
    }
}

/// Synchronizes `reported_goal_met_pkg` strictly AFTER [`apply_authoritative_game_sync`]
/// so rehydration or cold restore of an already-met package never replays completion
/// effects (`H5`), while clearing the sentinel if `Game` legitimately re-arms the same
/// package (`package_goal_met == false`).
pub fn sync_reported_goal_met(
    npc: &mut OblivionNpcAiState,
    package_id: Option<FormId>,
    package_goal_met: bool,
) {
    if let Some(pid) = package_id {
        if package_goal_met {
            npc.reported_goal_met_pkg = Some(pid);
        } else if npc.reported_goal_met_pkg == Some(pid) {
            npc.reported_goal_met_pkg = None;
        }
    }
}

/// [design] Maximum horizontal and vertical separation (game units) for admitting an
/// authored `PLDT` marker as a walk-approach waypoint toward a `UseItemAt` `PTDT` target.
/// Final activation always enforces the target-tied `WAYPOINT_ARRIVAL_RADIUS` (`48h / 96v`)
/// hand-reach gate — `PLDT` never grants automatic activation permission.
pub const USE_ITEM_AT_APPROACH_REACH: f32 = 112.0;
pub const USE_ITEM_AT_VERTICAL_REACH: f32 = 128.0;

/// [design] Maximum distinct stand poses remembered per package when `interaction_clear`
/// fails, bounding recovery retries and preventing `A <-> B` oscillation.
pub const MAX_REJECTED_INTERACTION_STANDS: usize = 4;

/// [design] Tight waypoint arrival radius scoped strictly to active recovery stands
/// returned by `find_clear_interaction_stand` so the actor reaches the verified clear pose.
const INTERACTION_RECOVERY_ARRIVAL_RADIUS: f32 = 4.0;

/// Classifies `(chosen_ref, dest_ref, approach_ref)` from a `PackageDef`'s `PTDT`/`PLDT`
/// references so `UseItemAt` preserves its authored `PLDT` stand marker separately from
/// its `PTDT` interaction target and never activates `PLDT` when `PTDT` is absent.
pub fn classify_package_refs(
    ty: fnv_game::package::PackageType,
    follow_radius: Option<f32>,
    target_ref: Option<FormId>,
    loc_ref: Option<FormId>,
) -> (Option<FormId>, Option<FormId>, Option<FormId>) {
    use fnv_game::package::PackageType;
    let dest_ref = match ty {
        PackageType::Follow if follow_radius.is_some() => loc_ref,
        PackageType::Escort
        | PackageType::Travel
        | PackageType::Ambush
        | PackageType::Sleep
        | PackageType::Eat
        | PackageType::Wander => loc_ref.or(target_ref),
        _ => target_ref.or(loc_ref),
    };
    let chosen_ref = match ty {
        PackageType::Escort | PackageType::Follow | PackageType::Accompany => target_ref.or(loc_ref),
        PackageType::UseItemAt => target_ref,
        _ => dest_ref,
    };
    let approach_ref = match ty {
        PackageType::UseItemAt => match (target_ref, loc_ref) {
            (Some(t), Some(l)) if t != l => Some(l),
            _ => None,
        },
        _ => None,
    };
    (chosen_ref, dest_ref, approach_ref)
}

fn use_item_at_approach_valid(approach: [f32; 3], target: [f32; 3]) -> bool {
    let horiz = (approach[0] - target[0]).hypot(approach[1] - target[1]);
    let dz = (approach[2] - target[2]).abs();
    horiz.is_finite()
        && dz.is_finite()
        && horiz <= USE_ITEM_AT_APPROACH_REACH
        && dz <= USE_ITEM_AT_VERTICAL_REACH
}

/// Target-tied hand-reach acceptance for `UseItemAt`: strictly requires the actor to be
/// within `WAYPOINT_ARRIVAL_RADIUS` (`48h`) and `96v` of the `PTDT` target itself.
fn use_item_at_target_reached(pos: [f32; 3], target: [f32; 3]) -> bool {
    let horiz = (target[0] - pos[0]).hypot(target[1] - pos[1]);
    let dz = (target[2] - pos[2]).abs();
    horiz.is_finite() && dz.is_finite() && horiz <= WAYPOINT_ARRIVAL_RADIUS && dz <= 96.0
}

/// Finds a bounded walkable near-face stand path (1 or 2 verified segments) to a pose
/// within `WAYPOINT_ARRIVAL_RADIUS` of `target` that has unobstructed `interaction_clear`
/// reach to `target` and avoids any previously rejected stand poses. Returns `None` when
/// no clear stand is walkably reachable (e.g. target sealed behind a full wall or closed door).
fn find_clear_interaction_stand(
    phys: &mut nvf_play::phys::PhysState,
    from: [f32; 3],
    target: [f32; 3],
    target_ref: Option<FormId>,
    exclude_doors: &[u32],
    rejected: &[[f32; 3]],
) -> Option<Vec<[f32; 3]>> {
    phys.world.fixed_bounds()?;
    let floor_at = |phys: &mut nvf_play::phys::PhysState, x: f32, y: f32| -> Option<f32> {
        let mut filter = fnv_phys::Filter {
            no_actors: true,
            exclude_layers: fnv_phys::layers::character_ignores()
                .union(fnv_phys::layers::actor_volumes()),
            ..Default::default()
        };
        filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
        filter.exclude.extend(exclude_doors.iter().copied().map(fnv_phys::Key::Ref));
        let q = phys.world.queries_no_hitvol();
        q.ray([x, y, from[2] + 64.0], [0.0, 0.0, -1.0], 144.0, &filter)
            .filter(|h| h.normal[2] >= 0.62 && (h.point[2] - from[2]).abs() <= 64.0)
            .map(|h| h.point[2])
    };
    let mut raw = Vec::with_capacity(25);
    let projected = crate::steering::resolve_walkable_target_pos(phys, from, target, exclude_doors);
    raw.push(projected);
    for radius in [28.0_f32, 42.0] {
        for i in 0..12 {
            let ang = (i as f32) * (std::f32::consts::TAU / 12.0);
            let (s, c) = ang.sin_cos();
            let x = target[0] + c * radius;
            let y = target[1] + s * radius;
            if let Some(z) = floor_at(phys, x, y) {
                raw.push([x, y, z]);
            }
        }
    }
    raw.sort_by(|a, b| {
        let da = (a[0] - from[0]).hypot(a[1] - from[1]);
        let db = (b[0] - from[0]).hypot(b[1] - from[1]);
        da.total_cmp(&db)
    });
    let mut clear_stands = Vec::new();
    for cand in raw {
        let move_h = (cand[0] - from[0]).hypot(cand[1] - from[1]);
        let tgt_h = (cand[0] - target[0]).hypot(cand[1] - target[1]);
        let tgt_dz = (cand[2] - target[2]).abs();
        let was_rejected = rejected
            .iter()
            .any(|&r| Vec3::from(r).distance(cand.into()) <= 8.0);
        if !move_h.is_finite()
            || move_h <= INTERACTION_RECOVERY_ARRIVAL_RADIUS
            || tgt_h > WAYPOINT_ARRIVAL_RADIUS
            || tgt_dz > 96.0
            || was_rejected
        {
            continue;
        }
        if !crate::steering::interaction_clear(phys, cand, target, target_ref) {
            continue;
        }
        if crate::steering::los_walkable_clear(phys, from, cand, exclude_doors) {
            return Some(vec![cand]);
        }
        clear_stands.push(cand);
    }
    // Bounded 2-segment sidestep around a narrow local obstacle (e.g. a column).
    let dx = target[0] - from[0];
    let dy = target[1] - from[1];
    let hd = dx.hypot(dy);
    if hd > 1e-3 && !clear_stands.is_empty() {
        let px = -dy / hd;
        let py = dx / hd;
        for offset in [44.0_f32, -44.0, 64.0, -64.0] {
            let sx = from[0] + px * offset;
            let sy = from[1] + py * offset;
            let Some(sz) = floor_at(phys, sx, sy) else {
                continue;
            };
            let side = [sx, sy, sz];
            if !crate::steering::los_walkable_clear(phys, from, side, exclude_doors) {
                continue;
            }
            let step_len = (sx - from[0]).hypot(sy - from[1]).max(1.0);
            let cut = ((step_len - INTERACTION_RECOVERY_ARRIVAL_RADIUS).max(0.0)) / step_len;
            let corner = [
                from[0] + (sx - from[0]) * cut,
                from[1] + (sy - from[1]) * cut,
                sz,
            ];
            for &cand in &clear_stands {
                if crate::steering::los_walkable_clear(phys, side, cand, exclude_doors)
                    && crate::steering::los_walkable_clear(phys, corner, cand, exclude_doors)
                {
                    return Some(vec![side, cand]);
                }
            }
        }
    }
    None
}

/// Drains and consumes all pending escort cross-door transitions, combat
/// dispositions (updating `npc.current_disposition`), chatter intents, and
/// completed package notifications.
pub fn consume_pending_ai_outputs(state: &mut OblivionAiSystemState) -> ConsumedAiOutputs {
    let escort_transitions = std::mem::take(&mut state.pending_escort_transitions);
    let dispositions = std::mem::take(&mut state.pending_dispositions);
    let chatter = std::mem::take(&mut state.pending_chatter);
    let completed_packages = std::mem::take(&mut state.pending_completed_packages);
    let guard_arrests = std::mem::take(&mut state.pending_guard_arrests);
    let melee_attacks = std::mem::take(&mut state.pending_melee_attacks);
    let melee_windups = std::mem::take(&mut state.pending_melee_windups);
    let package_activations = std::mem::take(&mut state.pending_package_activations);
    let door_transitions = std::mem::take(&mut state.pending_door_transitions);
    let door_transition_refs = std::mem::take(&mut state.pending_door_transition_refs);
    let door_activations = std::mem::take(&mut state.pending_door_activations);
    let walk_up_arrivals = std::mem::take(&mut state.pending_walk_up_arrivals);
    for (&id, &disp) in &dispositions {
        if let Some(npc) = state.npcs.get_mut(&id) {
            npc.current_disposition = disp;
        }
    }
    for intent in &chatter {
        if let Some(npc) = state.npcs.get_mut(&intent.speaker) {
            npc.chatter_events_consumed = npc.chatter_events_consumed.saturating_add(1);
        }
        if let Some(npc) = state.npcs.get_mut(&intent.listener) {
            npc.chatter_events_consumed = npc.chatter_events_consumed.saturating_add(1);
        }
    }
    for &(npc_id, _pkg_id) in &completed_packages {
        if let Some(npc) = state.npcs.get_mut(&npc_id) {
            npc.packages_completed = npc.packages_completed.saturating_add(1);
        }
    }
    ConsumedAiOutputs {
        escort_transitions,
        dispositions,
        chatter,
        completed_packages,
        guard_arrests,
        melee_attacks,
        melee_windups,
        package_activations,
        door_transitions,
        door_transition_refs,
        door_activations,
        walk_up_arrivals,
    }
}

static NEXT_PATHGRID_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_pathgrid_gen() -> u64 {
    NEXT_PATHGRID_GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Generation-tracked cell `PathGrid` table so [`sync_linked_pathpoints`] detects every
/// insert, same-ID/same-shape in-place replacement, removal, mutation, or bulk reload
/// in O(1) and invalidates cached baselines and linked-cell membership cleanly.
#[derive(Debug, Clone)]
pub struct TrackedPathGrids {
    inner: BTreeMap<u32, PathGrid>,
    generation: u64,
    all_dirty: bool,
    /// Cells whose `PathGrid` was inserted/replaced/removed (clears stale `linked_baseline`).
    replaced_cells: BTreeSet<u32>,
    /// Cells mutated in-place via `get_mut` (refreshes `linked_pathpoints_cells` without
    /// discarding existing point baselines).
    mutated_cells: BTreeSet<u32>,
}

impl Default for TrackedPathGrids {
    fn default() -> Self {
        Self {
            inner: BTreeMap::new(),
            generation: next_pathgrid_gen(),
            all_dirty: false,
            replaced_cells: BTreeSet::new(),
            mutated_cells: BTreeSet::new(),
        }
    }
}

impl From<BTreeMap<u32, PathGrid>> for TrackedPathGrids {
    fn from(inner: BTreeMap<u32, PathGrid>) -> Self {
        Self {
            inner,
            generation: next_pathgrid_gen(),
            all_dirty: true,
            replaced_cells: BTreeSet::new(),
            mutated_cells: BTreeSet::new(),
        }
    }
}

impl std::ops::Deref for TrackedPathGrids {
    type Target = BTreeMap<u32, PathGrid>;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl std::ops::Index<&u32> for TrackedPathGrids {
    type Output = PathGrid;
    fn index(&self, key: &u32) -> &Self::Output {
        &self.inner[key]
    }
}

impl TrackedPathGrids {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn insert(&mut self, cell: u32, grid: PathGrid) -> Option<PathGrid> {
        self.generation = next_pathgrid_gen();
        self.replaced_cells.insert(cell);
        self.inner.insert(cell, grid)
    }

    pub fn remove(&mut self, cell: &u32) -> Option<PathGrid> {
        self.generation = next_pathgrid_gen();
        self.replaced_cells.insert(*cell);
        self.inner.remove(cell)
    }

    pub fn clear(&mut self) {
        self.generation = next_pathgrid_gen();
        self.all_dirty = true;
        self.replaced_cells.clear();
        self.mutated_cells.clear();
        self.inner.clear();
    }

    pub fn get_mut(&mut self, cell: &u32) -> Option<&mut PathGrid> {
        self.generation = next_pathgrid_gen();
        self.mutated_cells.insert(*cell);
        self.inner.get_mut(cell)
    }

    pub fn replace_all(&mut self, map: BTreeMap<u32, PathGrid>) {
        self.generation = next_pathgrid_gen();
        self.all_dirty = true;
        self.replaced_cells.clear();
        self.mutated_cells.clear();
        self.inner = map;
    }

    fn get_mut_for_toggle(&mut self, cell: &u32) -> Option<&mut PathGrid> {
        self.inner.get_mut(cell)
    }

    fn take_dirty(&mut self) -> (bool, BTreeSet<u32>, BTreeSet<u32>) {
        let all = std::mem::take(&mut self.all_dirty);
        let replaced = std::mem::take(&mut self.replaced_cells);
        let mutated = std::mem::take(&mut self.mutated_cells);
        (all, replaced, mutated)
    }
}

/// Resource owning active Oblivion `PGRD` graphs, NPC AI states, faction relations,
/// shop operating hours, and pending intents produced each frame.
#[derive(Resource, Debug, Clone, Default)]
pub struct OblivionAiSystemState {
    pub exterior: exterior::Fleet,
    /// Unresolved initial strokes only. Not saved or shared between actors.
    pub refused_starts: BTreeMap<FormId, RefusedStart>,
    pub pathgrids: TrackedPathGrids,
    pub npcs: BTreeMap<FormId, OblivionNpcAiState>,
    /// Lightweight persistent progress for despawned non-escort NPCs parked out of the
    /// active per-frame `npcs` map (preserves save/reload & daily rollover without
    /// stepping stale off-scene actors or causing stale package-completion loops).
    pub dormant_npcs: BTreeMap<FormId, crate::oblivion_ai_save::NpcProgress>,
    /// Current non-player melee targets and stopping distances from the combat system.
    pub melee_pursuit: BTreeMap<FormId, (FormId, f32)>,
    /// Actors authoritatively in `State::Combat` against `PLAYER_REF` in `Game::awareness`
    /// on the current tick (rebuilt every frame in `sync_actor_packages`, never sticky).
    pub awareness_player_combat: BTreeSet<FormId>,
    /// When `true` (set by `sync_actor_packages` during live play), unprovoked hostile
    /// acquisition requires `detection_player_detected` (from `Game::detection`, which
    /// evaluates FOV, light, Sneak, sound, and LOS) rather than an omnidirectional sphere.
    pub use_game_detection: bool,
    /// Actors whose latest `Game::detection` measurement against `PLAYER_REF` is
    /// `Band::Detected` (rebuilt every tick in `sync_actor_packages`).
    pub detection_player_detected: BTreeSet<FormId>,
    /// Lost-sight decay duration in seconds (synced from GMST `fCombatDetectionLostTime`;
    /// `None` distinguishes an unset value from an explicit `Some(0.0)` override).
    pub combat_detection_lost_secs: Option<f32>,
    /// Fair-share round-robin cursor for exterior `RuntimeNavMesh` portal & route budgeting.
    pub runtime_nav_rr_cursor: usize,
    /// Fallback frame counter for single-scope navmesh bake budgeting when Bevy `FrameCount`
    /// is not present (e.g. headless tests).
    pub nav_budget_frame_seq: u64,
    /// Actors whose live `Game::awareness.engage` specifies a ranged engagement band
    /// (`>= MELEE_PURSUIT_STOP_MAX`), uniformly across creatures and humanoids and across
    /// both NPC and player targets (rebuilt every tick in `sync_actor_packages`).
    pub ranged_combatants: BTreeSet<FormId>,
    /// Actors currently in tactical flight (`Game::awareness.tactics.flights`, rebuilt
    /// every tick in `sync_actor_packages`) so high-aggression actors never immediately
    /// reacquire or drop onto their opponent while fleeing.
    pub tactical_flights: BTreeSet<FormId>,
    /// Actors currently suppressed from attacking `PLAYER_REF` by active
    /// `Game::awareness.calm_to_player` (rebuilt every tick in `sync_actor_packages`;
    /// never populated from historical forgiveness timestamps).
    pub calm_to_player_active: BTreeSet<FormId>,
    /// Equipped bows with ammunition. Value indicates a clear shot at the player.
    pub loaded_bows: BTreeMap<FormId, bool>,
    /// Rebuilt from live awareness, including fighters still drawing a weapon.
    pub combatants: BTreeSet<FormId>,
    /// Current package targets can include actors outside the local simulation.
    pub loaded_actor_refs: BTreeMap<FormId, Vec<FormId>>,
    pub enabled_package_actors: BTreeSet<FormId>,
    pub package_actor_targets: BTreeSet<FormId>,
    pub mandatory_interactions: BTreeSet<(FormId, FormId)>,
    pub faction_reactions: BTreeMap<(FormId, FormId), i32>,
    /// Static winning ESM reaction values saved before applying runtime `Game::forms`
    /// faction overrides (`SetFactionReaction`, `ModFactionReaction`, `SetEnemy`, `SetAlly`)
    /// so cleared overrides cleanly restore static ESM baselines without touching manual writes.
    pub faction_reaction_baselines: BTreeMap<(FormId, FormId), Option<i32>>,
    #[allow(dead_code)]
    pub shop_hours: BTreeMap<FormId, OblivionShopHours>,
    pub player_factions: Vec<(FormId, i32)>,
    pub player_bounty: i32,
    /// Guards still in real combat after the player chose to resist.
    pub resisting_guards: BTreeSet<FormId>,
    /// Global cooldown (seconds) before any guard may open another arrest prompt `[design]`.
    pub guard_arrest_global_cooldown: f32,
    pub last_synced_bounty: i32,
    pub player_cell_id: u32,
    /// True when the player currently occupies a loaded exterior worldspace.
    pub player_in_exterior: bool,
    /// Exterior cell FormIDs (and active worldspace/persistent IDs) currently loaded around
    /// the player; empty inside interiors so separate interior cells never bleed together.
    pub loaded_exterior_cells: BTreeSet<u32>,
    pub player_pos: [f32; 3],
    pub player_sneaking: bool,
    /// True strictly when player movement (`group::MOVEMENT = 0`) is locked via
    /// `DisablePlayerControls` / `DisablePlayerControlsAlt`, gating the same-cell
    /// walk-up greet anti-softlock timeout.
    pub player_movement_locked: bool,
    pub world_initialized: bool,
    pub wander_tick_counter: u64,
    pub clock: Clock,
    /// Calendar day identity (`days_passed.floor()`) for `completed_daily_packages` (`P2-A2`).
    pub completed_daily_day: Option<i64>,
    /// Live authoritative calendar day synced from the world clock each frame.
    pub current_calendar_day: Option<i64>,
    pub pending_chatter: Vec<OblivionChatterIntent>,
    pub pending_dispositions: BTreeMap<FormId, OblivionCombatDisposition>,
    pub pending_escort_transitions: Vec<(FormId, u32, u32)>,
    pub pending_completed_packages: Vec<(FormId, FormId)>,
    pub pending_guard_arrests: Vec<FormId>,
    pub pending_melee_attacks: Vec<OblivionNpcMeleeAttack>,
    pub pending_melee_windups: Vec<OblivionNpcMeleeWindup>,
    pub pending_package_activations: Vec<(FormId, FormId, FormId)>,
    pub pending_door_transitions: Vec<(FormId, u32, [f32; 3])>,
    pub pending_door_transition_refs: BTreeMap<FormId, FormId>,
    pub pending_door_activations: Vec<(FormId, FormId)>,
    pub pending_walk_up_arrivals: Vec<FormId>,
    pub linked_baseline: BTreeMap<(u32, u32, usize), bool>,
    /// Delayed interior crime alarm `(interior_cell_id, remaining_secs)` so guards never
    /// teleport-pop instantaneously on the theft frame.
    pub pending_crime_alarm: Option<(u32, f32)>,
    /// Active player navigation space (`Interior(cell)` or `World(worldspace)`).
    pub player_space: Option<fnv_nav::Space>,
    /// Placed TES4 `SBSP` SubSpace volumes per [`fnv_nav::Space`], enforcing strict SubSpace
    /// isolation in both shared multi-cell and cell-local pathing.
    pub subspaces: BTreeMap<fnv_nav::Space, Vec<fnv_nav::pathgrid::SubSpaceVolume>>,
    /// Live GMST `fAutoDoorActivateDistance` synced from the load order (`None` falls back
    /// to [`DEFAULT_AUTO_DOOR_ACTIVATE_DISTANCE`]; explicit winning values including `0.0`,
    /// short, or long overrides are honored verbatim up to [`MAX_AUTO_DOOR_ACTIVATE_DISTANCE`]).
    pub auto_door_activate_distance: Option<f32>,
    /// Transient per-session static `DOOR -> DOOR` `XTEL` index cache key
    /// `(placed_ptr, forms_ptr, by_cell_len, session_epoch)`.
    pub portal_index_key: Option<(usize, usize, usize, u64)>,
    /// Transient per-session static `DOOR -> DOOR` `XTEL` adjacency index.
    pub portal_index: Option<std::sync::Arc<SpacePortalIndex>>,
    /// Cached `(pathgrids_generation, linked_pathpoints_enabled)` snapshot so steady frames
    /// skip scanning all ~10,000 cell `PathGrid`s when no grid or `PGRL` toggle changed.
    pub linked_pathpoints_cache: Option<(u64, BTreeMap<FormId, bool>)>,
    /// Cached list of `state.pathgrids` cells that actually have non-empty `ref_links`.
    pub linked_pathpoints_cells: Vec<u32>,
    /// Tracks whether any NPC currently holds conjured bound gear (`extra.conjured_bound_items`)
    /// so steady gameplay frames avoid scanning all `game.extra` entries.
    pub has_armed_bound_gear: bool,
    /// Session epoch when `has_armed_bound_gear` was last synchronized from `game.extra`.
    pub last_bound_gear_epoch: u64,
    /// Authoritative cache key `(travel_serial, ref_cell_or_created_rev, ref_cell_len, placed_ptr, forms_ptr, session_epoch)`
    /// for loaded non-XTEL local `DOOR` FormIDs in `phys.ref_cell`.
    pub local_door_cache_key: Option<(u64, u64, usize, usize, usize, u64)>,
    /// Cached sorted list of non-XTEL `DOOR` FormIDs present in `phys.ref_cell`.
    pub local_door_candidates: Vec<u32>,
    /// Authoritative cache key `(space, travel_serial, ref_cell_or_created_rev, refs_built,
    /// collision_rev, cells_len)` for static `portal_floor` Rapier raycast results (`H6`).
    pub portal_floor_cache_key: Option<PortalFloorCacheKey>,
    /// Cached `portal_floor(phys, pos, down, pivot)` outcomes keyed by `(pivot_or_0, pos_bits, down_bits)`.
    pub portal_floor_cache: PortalFloorCache,
    /// Transient ambient greeting, idle chatter, and NPC-to-NPC conversation state.
    pub social: social::OblivionSocialState,
}

/// Authoritative stamp for stationary `find_airborne_landing_z` caching (`H6`):
/// `(pos_bits, cell_id, travel_serial, ref_cell_or_created_rev, refs_built, collision_rev,
/// subspaces_len, swinging_hash)`.
pub type GroundedStamp = ([u32; 3], u32, u64, u64, u64, (u64, u64), usize, u64);

/// Authoritative cache key for static `portal_floor` Rapier raycasts (`H6`):
/// `(space, travel_serial, ref_cell_or_created_rev, refs_built, collision_rev, cells_len)`.
pub type PortalFloorCacheKey = (fnv_nav::Space, u64, u64, u64, (u64, u64), usize);

/// Cached `portal_floor(phys, pos, down, pivot)` outcomes keyed by
/// `(pivot_or_0, pos_bits, down_bits)`.
pub type PortalFloorCache = std::collections::HashMap<(u32, [u32; 3], u32), Option<[f32; 3]>>;

/// Default distance (game units) at which an approaching NPC opens a closed local door
/// (`fAutoDoorActivateDistance` default `150.0`) [documented: CS Wiki GMST `fAutoDoorActivateDistance`].
pub const DEFAULT_AUTO_DOOR_ACTIVATE_DISTANCE: f32 = 150.0;

/// Non-negative finite safety bound (one exterior cell width `4096u`) for `fAutoDoorActivateDistance`
/// preventing malformed or unbounded GMST overrides from sweeping across unloaded cells [design].
pub const MAX_AUTO_DOOR_ACTIVATE_DISTANCE: f32 = 4096.0;

/// Maximum seconds an NPC holds in `DoorWait` before treating an unopened door as blocked [design].
pub const LOCAL_DOOR_WAIT_TIMEOUT_SECS: f32 = 2.8;

impl OblivionAiSystemState {
    /// Returns the active local-door auto-activation reach, honoring winning GMST overrides
    /// (including `0.0`, short, and long distances) up to [`MAX_AUTO_DOOR_ACTIVATE_DISTANCE`] [design].
    pub fn auto_door_activate_distance(&self) -> f32 {
        match self.auto_door_activate_distance {
            Some(v) if v.is_finite() => v.clamp(0.0, MAX_AUTO_DOOR_ACTIVATE_DISTANCE),
            _ => DEFAULT_AUTO_DOOR_ACTIVATE_DISTANCE,
        }
    }

    /// Returns a cached per-session [`SpacePortalIndex`] for `game`, rebuilding
    /// automatically whenever `placed`, `forms`, cell count, or `session_epoch` changes.
    pub fn ensure_portal_index(
        &mut self,
        game: &fnv_game::Game<'_>,
        session_epoch: u64,
    ) -> std::sync::Arc<SpacePortalIndex> {
        let key = (
            game.world.placed as *const _ as usize,
            game.world.forms as *const _ as usize,
            game.world.placed.by_cell.len(),
            session_epoch,
        );
        if self.portal_index_key != Some(key) || self.portal_index.is_none() {
            self.portal_index = Some(std::sync::Arc::new(SpacePortalIndex::build(game)));
            self.portal_index_key = Some(key);
        }
        std::sync::Arc::clone(self.portal_index.as_ref().expect("populated above"))
    }

    /// Returns a cached sorted list of loaded non-XTEL local `DOOR` FormIDs present in
    /// `phys.ref_cell`, rebuilding automatically whenever `travel_serial`,
    /// `ref_cell_or_created_rev`, `ref_cell.len()`, world tables, or `session_epoch` changes.
    pub fn ensure_local_door_candidates(
        &mut self,
        game: &fnv_game::Game<'_>,
        phys: &nvf_play::phys::PhysState,
        session_epoch: u64,
    ) -> &[u32] {
        if !game.is_oblivion() {
            self.local_door_candidates.clear();
            return &self.local_door_candidates;
        }
        let key = (
            phys.travel_serial,
            phys.ref_cell_or_created_rev(),
            phys.ref_cell.len(),
            game.world.placed as *const _ as usize,
            game.world.forms as *const _ as usize,
            session_epoch,
        );
        if self.local_door_cache_key != Some(key) {
            self.local_door_candidates.clear();
            self.local_door_candidates.extend(phys.ref_cell.keys().copied().filter(|&id| {
                game.world.placed.get(FormId(id)).is_some_and(|r| {
                    r.teleport.is_none() && game.world.forms.sig(r.base) == Some(*b"DOOR")
                })
            }));
            self.local_door_candidates.sort_unstable();
            self.local_door_cache_key = Some(key);
        }
        &self.local_door_candidates
    }

    /// Returns the persistent static `portal_floor` Rapier raycast cache for `(space, phys)`,
    /// clearing automatically whenever physics geometry or space changes.
    pub fn take_portal_floor_cache(
        &mut self,
        space: fnv_nav::Space,
        phys: &nvf_play::phys::PhysState,
    ) -> PortalFloorCache {
        let key = (
            space,
            phys.travel_serial,
            phys.ref_cell_or_created_rev(),
            phys.refs_built,
            phys.collision_rev(),
            phys.cells.len(),
        );
        if self.portal_floor_cache_key != Some(key) {
            self.portal_floor_cache.clear();
            self.portal_floor_cache_key = Some(key);
        }
        std::mem::take(&mut self.portal_floor_cache)
    }

    /// Restores the persistent `portal_floor` cache after an [`ActorDoorFrame`] finishes.
    pub fn restore_portal_floor_cache(&mut self, cache: PortalFloorCache) {
        self.portal_floor_cache = cache;
    }
}

/// Propagates an accepted small physics push delta (e.g. player nudging a standing NPC in
/// `residents.rs`, even when displacement is `<= 128u`) into the authoritative AI pose so
/// the next walking tick resumes smoothly from `accepted_pos` instead of snapping back [design].
pub fn apply_accepted_push(
    state: &mut OblivionAiSystemState,
    actor: FormId,
    accepted_pos: [f32; 3],
) -> bool {
    let Some(npc) = state.npcs.get_mut(&actor) else {
        return false;
    };
    if !accepted_pos.iter().all(|v| v.is_finite()) {
        return false;
    }
    npc.pos = accepted_pos;
    npc.nav_stall_anchor = accepted_pos;
    npc.stall_tracker.reset();
    npc.avoid_state.reset();
    npc.failed_replan_cooldown = 0.0;
    npc.failed_replan_key = None;
    true
}

/// Returns `true` when two actors occupy the same continuous navigation space.
/// In exterior worldspaces (`Space::World`), adjacent `4096x4096` cells share one space;
/// when space metadata is absent (`None`), falls back to exact `cell_id` equality.
pub fn same_nav_space(
    a_space: Option<fnv_nav::Space>,
    a_cell: u32,
    b_space: Option<fnv_nav::Space>,
    b_cell: u32,
) -> bool {
    match (a_space, b_space) {
        (Some(sa), Some(sb)) => sa == sb,
        _ => a_cell == b_cell,
    }
}

/// Returns `true` when `cell_id` shares the player's current physical space: exact cell
/// equality in interiors, or any currently loaded cell of the player's exterior worldspace.
pub fn same_space_as_player(state: &OblivionAiSystemState, cell_id: u32) -> bool {
    cell_id == state.player_cell_id
        || (state.player_in_exterior && state.loaded_exterior_cells.contains(&cell_id))
}

/// Returns `true` for TES4 placed actor record signatures (`ACHR` NPCs and `ACRE` creatures).
pub fn is_tes4_resident_sig(sig: &[u8; 4]) -> bool {
    matches!(sig, b"ACHR" | b"ACRE")
}

/// Synchronizes external cell changes or large position teleports (e.g., script `MoveTo` or
/// knockback) from `Game::world` into an [`OblivionNpcAiState`] without disturbing smooth
/// frame-to-frame PGRD walks.
pub fn sync_external_pose(npc: &mut OblivionNpcAiState, cell_id: u32, auth_pos: [f32; 3]) -> bool {
    sync_external_pose_in_space(npc, None, cell_id, auth_pos)
}

/// Space-aware variant of [`sync_external_pose`] that preserves active routes across
/// seamless `4096x4096` exterior cell boundaries within the same `Space::World`.
pub fn sync_external_pose_in_space(
    npc: &mut OblivionNpcAiState,
    space: Option<fnv_nav::Space>,
    cell_id: u32,
    auth_pos: [f32; 3],
) -> bool {
    let cell_changed = npc.cell_id != cell_id;
    let space_changed = match (npc.space, space) {
        (Some(old), Some(new)) => old != new,
        _ => cell_changed,
    };
    let dx = auth_pos[0] - npc.pos[0];
    let dy = auth_pos[1] - npc.pos[1];
    let dz = auth_pos[2] - npc.pos[2];
    let jumped = dx * dx + dy * dy + dz * dz > 128.0 * 128.0;
    npc.cell_id = cell_id;
    match space {
        Some(s) => npc.space = Some(s),
        None if cell_changed => npc.space = None,
        None => {}
    }
    if space_changed || jumped {
        npc.blocked_edges.clear();
        npc.pos = auth_pos;
        npc.portal_history = None;
        npc.path_waypoints.clear();
        npc.waypoint_idx = 0;
        npc.same_cell_door = None;
        npc.active_drop = None;
        npc.planned_drops.clear();
        npc.interaction_recovery_active = false;
        npc.rejected_interaction_stands.clear();
        npc.waiting_door = None;
        npc.avoid_state.reset();
        npc.stall_tracker.reset();
        if space_changed {
            npc.refused_doors.clear();
        }
        return true;
    }
    false
}

/// Maximum distance (game units) at which a pursuing guard triggers arrest dialogue `[design]`.
pub const GUARD_ARREST_TRIGGER_DISTANCE: f32 = 155.0;
/// Delay (seconds) after an interior crime before a guard arrives at the entrance door.
pub const INTERIOR_CRIME_ALARM_DELAY_SECS: f32 = 2.2;

/// Resolves an Oblivion NPC's active combat target position (`Some(pos)` whether fighting
/// the player or another NPC), so fighting NPCs turn to face and retaliate against
/// non-player adversaries (`B52`) while player-targeting paths strictly respect the
/// planner's visibility-aware `visible_player_pos` (`Some(live)` when detected,
/// `last_known_player_pos` during lost-contact decay, or `None` when undetected with no
/// known position).
pub fn resolve_npc_combat_target_pos(
    npc_id: FormId,
    npc_combat_target_player: bool,
    visible_player_pos: Option<[f32; 3]>,
    game: Option<&fnv_game::Game>,
    live_actor_poses: &[(FormId, u32, [f32; 3])],
    npc_cell_id: u32,
) -> Option<[f32; 3]> {
    if let Some(g) = game {
        let target = g
            .awareness
            .get(npc_id)
            .filter(|a| a.state.in_combat())
            .and_then(|a| a.combat_target())
            .map(|(t, _)| t)
            .or_else(|| g.combat_target_of(npc_id));
        if let Some(tid) = target {
            if tid == FormId::PLAYER_REF {
                return visible_player_pos;
            }
            if !g.is_dead(tid) {
                if let Some(&(_, _, pos)) = live_actor_poses
                    .iter()
                    .find(|&&(oid, cid, _)| oid == tid && cid == npc_cell_id)
                {
                    return Some(pos);
                }
                if let Some(p) = g.world.peek(tid).map(|r| r.pos) {
                    return Some(p);
                }
            }
        }
    }
    if npc_combat_target_player {
        return visible_player_pos;
    }
    None
}

/// Inputs for applying the final post-planner combat facing, Bevy `Transform`, and
/// `SimState` yaw rotation (`rot[2]`).
pub struct PostPlannerPoseInput {
    pub fid: FormId,
    pub prev_pos: [f32; 3],
    pub dt: f32,
    pub was_pushed: bool,
    pub combat_target_pos: Option<[f32; 3]>,
    pub placed_pos: Option<[f32; 3]>,
}

/// Outcome of [`apply_post_planner_combat_pose`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PostPlannerPoseOutcome {
    /// Moving branch executed (`horiz > 0.05 || verified_vertical_pose || was_pushed`).
    Moved { speed: f32 },
    /// Stationary combat-facing branch executed (`combat_target_pos.is_some()`).
    StationaryCombat,
    /// Neither moving nor stationary combat-facing applied.
    Unchanged,
}

/// Production final pose consumer shared between `oblivion_ai` and unit regressions:
/// computes moving (`horiz < 12.0` combat-facing vs travel heading) or stationary
/// combat-facing heading from the visibility-aware `combat_target_pos`, writes the
/// resulting cell-local Bevy `Transform`, and persists `rot[2]` (and `pos`/`cell` when
/// moved) into `sim_world`.
pub fn apply_post_planner_combat_pose(
    npc: &mut OblivionNpcAiState,
    input: PostPlannerPoseInput,
    cell: &bevy::prelude::GlobalTransform,
    transform: &mut bevy::prelude::Transform,
    sim_world: Option<&mut fnv_sim::World<'_>>,
) -> PostPlannerPoseOutcome {
    let dx = npc.pos[0] - input.prev_pos[0];
    let dy = npc.pos[1] - input.prev_pos[1];
    let horiz = dx.hypot(dy);
    if (horiz > 0.05 || npc.verified_vertical_pose || input.was_pushed)
        && input.dt.is_finite()
        && input.dt > 1e-4
        && npc.unconscious_timer <= 0.0
    {
        let want_heading = if horiz <= 0.05 {
            npc.heading
        } else if let Some(tpos) = input.combat_target_pos.filter(|_| horiz < 12.0) {
            (tpos[0] - npc.pos[0]).atan2(tpos[1] - npc.pos[1])
        } else {
            dx.atan2(dy)
        };
        npc.heading = step_heading(npc.heading, npc.has_heading, want_heading, input.dt);
        npc.has_heading = true;
        crate::world::set_cell_actor_pose(transform, cell, npc.pos, npc.heading);
        if let Some(world) = sim_world {
            let poisoned = input
                .placed_pos
                .is_some_and(|p| crate::pilot::is_corrupted_origin_pose(npc.pos, p));
            if !poisoned {
                if let Ok(npc_world) = world.get(input.fid) {
                    npc_world.pos = npc.pos;
                    npc_world.rot[2] = npc.heading;
                    if matches!(npc.space, Some(fnv_nav::Space::World(_))) {
                        npc_world.cell = Some(FormId(npc.cell_id));
                    }
                    npc.last_imported_sim_pose = Some((npc.cell_id, npc.space, npc.pos));
                }
            }
        }
        let speed = (horiz / input.dt).clamp(0.0, npc.move_speed.max(1.0) * 2.5);
        PostPlannerPoseOutcome::Moved { speed }
    } else if let Some(tpos) = input.combat_target_pos.filter(|_| npc.unconscious_timer <= 0.0) {
        let want_heading = (tpos[0] - npc.pos[0]).atan2(tpos[1] - npc.pos[1]);
        npc.heading = step_heading(npc.heading, npc.has_heading, want_heading, input.dt);
        npc.has_heading = true;
        crate::world::set_cell_actor_pose(transform, cell, npc.pos, npc.heading);
        if let Some(world) = sim_world {
            if let Ok(npc_world) = world.get(input.fid) {
                npc_world.rot[2] = npc.heading;
            }
        }
        PostPlannerPoseOutcome::StationaryCombat
    } else {
        PostPlannerPoseOutcome::Unchanged
    }
}

/// Smoothly interpolates an NPC's yaw heading toward `target` (bounded turn rate so narrow
/// stair/corner PGRD segments never snap or oscillate).
pub fn step_heading(current: f32, has_current: bool, target: f32, dt: f32) -> f32 {
    if !has_current || !current.is_finite() || !dt.is_finite() || dt <= 0.0 {
        return target;
    }
    let pi = std::f32::consts::PI;
    let tau = std::f32::consts::TAU;
    let diff = (target - current + pi).rem_euclid(tau) - pi;
    let max_step = (9.0 * dt).min(pi);
    current + diff.clamp(-max_step, max_step)
}

/// Returns `true` for package types that have a finite goal completion state (fire `OnPackageDone`).
/// Continuous packages (`Follow`, `Accompany`, `Sleep`, `Eat`, `Wander`) run until scheduled end.
pub const fn package_has_done_state(pkg: OblivionPackageType) -> bool {
    matches!(
        pkg,
        OblivionPackageType::Travel
            | OblivionPackageType::Escort
            | OblivionPackageType::Find
            | OblivionPackageType::UseItemAt
            | OblivionPackageType::Ambush
            | OblivionPackageType::FleeNonCombat
            | OblivionPackageType::CastMagic
            | OblivionPackageType::Dialogue
    )
}
/// Maximum distance (game units) at which an awake guard in the same cell pursues a wanted player `[design]`.
pub const GUARD_ARREST_PURSUIT_DISTANCE: f32 = 2048.0;
/// Cooldown (seconds) between guard arrest prompts from the same guard `[design]`.
pub const GUARD_ARREST_COOLDOWN_SECS: f32 = 15.0;
/// Global cooldown (seconds) suppressing new guard arrest prompts after the player chooses Resist Arrest `[design]`.
pub const GUARD_ARREST_RESIST_COOLDOWN_SECS: f32 = 45.0;

/// Returns all loaded living guards in the same navigation space/cell as the player
/// within [`GUARD_ARREST_PURSUIT_DISTANCE`], so resisting arrest alerts nearby guards
/// instead of letting each guard open a separate arrest dialog.
pub fn nearby_guards_for_arrest(state: &OblivionAiSystemState, primary_guard: FormId) -> Vec<FormId> {
    let max_d2 = GUARD_ARREST_PURSUIT_DISTANCE * GUARD_ARREST_PURSUIT_DISTANCE;
    let mut guards: Vec<FormId> = state
        .npcs
        .iter()
        .filter_map(|(&id, npc)| {
            if !npc.is_guard || npc.is_dead || npc.unconscious_timer > 0.0 {
                return None;
            }
            let same_space = if state.player_in_exterior {
                state.loaded_exterior_cells.contains(&npc.cell_id) || npc.cell_id == state.player_cell_id
            } else {
                npc.cell_id == state.player_cell_id
            };
            if !same_space {
                return None;
            }
            let dx = npc.pos[0] - state.player_pos[0];
            let dy = npc.pos[1] - state.player_pos[1];
            let dz = npc.pos[2] - state.player_pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            (id == primary_guard || (d2.is_finite() && d2 <= max_d2)).then_some(id)
        })
        .collect();
    if !guards.contains(&primary_guard) {
        guards.push(primary_guard);
    }
    guards.sort_unstable();
    guards
}

/// Records that the player resisted arrest: marks all alerted guards resisting/hostile
/// immediately, clears queued arrest prompts, and starts the global arrest cooldown timer.
pub fn record_guard_arrest_resisted(state: &mut OblivionAiSystemState, hostile_guards: &[FormId]) {
    state.guard_arrest_global_cooldown = state
        .guard_arrest_global_cooldown
        .max(GUARD_ARREST_RESIST_COOLDOWN_SECS);
    state.pending_guard_arrests.clear();
    for &g in hostile_guards {
        state.resisting_guards.insert(g);
        if let Some(npc) = state.npcs.get_mut(&g) {
            npc.guard_arrest_cooldown = npc
                .guard_arrest_cooldown
                .max(GUARD_ARREST_RESIST_COOLDOWN_SECS);
        }
    }
}

/// Clears active guard arrest suppression after the player pays a fine or goes to jail.
pub fn clear_guard_arrest_on_resolution(state: &mut OblivionAiSystemState) {
    state.pending_guard_arrests.clear();
    state.resisting_guards.clear();
    state.guard_arrest_global_cooldown = 0.0;
}

fn clear_melee_windup(npc: &mut OblivionNpcAiState) {
    npc.attack_windup_active = false;
    npc.attack_windup_remaining = 0.0;
    npc.burst_swings_left = 0;
}

/// Synchronizes live equipped-weapon flags onto Oblivion NPCs (always `false` for creatures)
/// so wind-up and recoil durations reflect current equipment before recoil and AI stepping run.
pub fn sync_npc_equipped_weapons(
    state: &mut OblivionAiSystemState,
    mut has_weapon: impl FnMut(FormId) -> bool,
) {
    for (&id, npc) in state.npcs.iter_mut() {
        npc.has_equipped_weapon = !npc.is_creature && has_weapon(id);
    }
}

impl OblivionAiSystemState {
    /// Synchronizes the authoritative calendar day before schedule evaluation (`P2-A2`).
    ///
    /// - If `completed_daily_day` is `None` (fresh world or legacy save without day identity),
    ///   adopts `calendar_day` without clearing existing completions (backward-compatible restore).
    /// - If `calendar_day` differs from `completed_daily_day` (midnight rollover, wait, or
    ///   multi-day fast-travel jump), clears `completed_daily_packages` for every NPC and
    ///   returns `true`.
    /// - On the same calendar day (including cold reload), preserves completions and returns `false`.
    pub fn sync_calendar_day(&mut self, calendar_day: i64) -> bool {
        self.current_calendar_day = Some(calendar_day);
        match self.completed_daily_day {
            None => {
                self.completed_daily_day = Some(calendar_day);
                false
            }
            Some(prev) if prev == calendar_day => false,
            Some(_) => {
                self.completed_daily_day = Some(calendar_day);
                for npc in self.npcs.values_mut() {
                    npc.completed_daily_packages.clear();
                }
                for dormant in self.dormant_npcs.values_mut() {
                    dormant.completed.clear();
                }
                true
            }
        }
    }

    /// Returns the live [`OblivionNpcAiState`] for `id`, hydrating any persisted
    /// [`crate::oblivion_ai_save::NpcProgress`] from [`Self::dormant_npcs`] when the
    /// actor re-enters the active scene, and resetting `missing_rig_ticks` to `0`.
    pub fn hydrate_or_insert_npc(
        &mut self,
        id: FormId,
        init: impl FnOnce() -> OblivionNpcAiState,
    ) -> &mut OblivionNpcAiState {
        if !self.npcs.contains_key(&id) {
            let mut npc = init();
            if let Some(saved) = self.dormant_npcs.remove(&id) {
                npc.completed_daily_packages = saved.completed.into_iter().collect();
                npc.packages_completed = saved.count;
                npc.unconscious_timer = saved.unconscious;
                npc.chatter_cooldown = saved.chatter;
                npc.provoked = saved.provoked;
            }
            npc.missing_rig_ticks = 0;
            self.npcs.insert(id, npc);
        }
        let entry = self.npcs.get_mut(&id).expect("inserted above");
        entry.missing_rig_ticks = 0;
        entry
    }

    /// Returns `true` when `id` is not blocked by any active or dormant AI eligibility
    /// state (not dead and `unconscious_timer <= 0.0` in BOTH `npcs` and `dormant_npcs`),
    /// enforcing a single unified predicate across active and fallback guard scans (`M3a`).
    pub fn alarm_guard_state_eligible(&self, id: FormId) -> bool {
        if let Some(active) = self.npcs.get(&id) {
            if active.is_dead || active.unconscious_timer > 0.0 {
                return false;
            }
        }
        if let Some(dormant) = self.dormant_npcs.get(&id) {
            if dormant.unconscious > 0.0 {
                return false;
            }
        }
        true
    }

    /// Returns `true` when `id` is authoritatively present in the simulation AND not
    /// blocked by any active or dormant death/unconsciousness state (`M3a` / `M2`).
    pub fn alarm_guard_eligible(
        &self,
        id: FormId,
        is_present: impl Fn(FormId) -> bool,
    ) -> bool {
        is_present(id) && self.alarm_guard_state_eligible(id)
    }

    /// Returns `true` when an awake, authoritatively present guard is already inside
    /// `interior_cell` so no delayed interior crime alarm needs to be queued (`M2`).
    pub fn has_awake_alarm_guard_in_cell(
        &self,
        interior_cell: u32,
        is_present: impl Fn(FormId) -> bool,
    ) -> bool {
        self.npcs.values().any(|n| {
            n.is_guard
                && n.cell_id == interior_cell
                && self.alarm_guard_eligible(n.form_id, &is_present)
        })
    }

    /// Selects an eligible, authoritatively present guard for an interior crime alarm —
    /// consulting ONE unified predicate (`is_present(id) && alarm_guard_state_eligible(id)`)
    /// across BOTH active `npcs` and `SimState`/dormant fallback candidates so disabled
    /// (direct or `XESP` enable-parent) and unconscious guards are always skipped cleanly —
    /// and hydrates the selected guard through [`Self::hydrate_or_insert_npc`] so strictly
    /// one owner exists across alarm, save, and re-park (`M3` / `M3a` / `M2`).
    pub fn select_and_hydrate_alarm_guard_with_presence(
        &mut self,
        interior_cell: u32,
        spawn_pos: [f32; 3],
        is_present: impl Fn(FormId) -> bool,
        fallback_candidate: impl FnOnce(&dyn Fn(FormId) -> bool) -> Option<FormId>,
    ) -> Option<FormId> {
        if self.has_awake_alarm_guard_in_cell(interior_cell, &is_present) {
            return None;
        }
        let candidate_guard = self
            .npcs
            .values()
            .find(|n| n.is_guard && self.alarm_guard_eligible(n.form_id, &is_present))
            .map(|n| n.form_id)
            .or_else(|| {
                let eligible = |id: FormId| self.alarm_guard_eligible(id, &is_present);
                fallback_candidate(&eligible).filter(|&id| eligible(id))
            })?;
        // Re-verify authoritative presence & eligibility immediately before hydration (`M2`).
        if !self.alarm_guard_eligible(candidate_guard, &is_present) {
            return None;
        }
        let player_pos = self.player_pos;
        let planned = self
            .pathgrids
            .get(&interior_cell)
            .and_then(|grid| plan_pgrd_route(grid, spawn_pos, player_pos));
        let entry = self.hydrate_or_insert_npc(candidate_guard, || OblivionNpcAiState {
            form_id: candidate_guard,
            is_guard: true,
            ..Default::default()
        });
        entry.is_guard = true;
        entry.cell_id = interior_cell;
        entry.space = Some(fnv_nav::Space::Interior(interior_cell));
        entry.pos = spawn_pos;
        entry.last_imported_sim_pose =
            Some((interior_cell, Some(fnv_nav::Space::Interior(interior_cell)), spawn_pos));
        entry.rigless_pose_pending_handoff = false;
        entry.guard_arrest_cooldown = 0.8;
        entry.path_waypoints = planned.unwrap_or_else(|| vec![player_pos]);
        entry.waypoint_idx = 0;
        Some(candidate_guard)
    }

    /// Pure-state wrapper around [`Self::select_and_hydrate_alarm_guard_with_presence`]
    /// for callers without a live simulation presence source.
    pub fn select_and_hydrate_alarm_guard(
        &mut self,
        interior_cell: u32,
        spawn_pos: [f32; 3],
        fallback_candidate: impl FnOnce(&dyn Fn(FormId) -> bool) -> Option<FormId>,
    ) -> Option<FormId> {
        self.select_and_hydrate_alarm_guard_with_presence(
            interior_cell,
            spawn_pos,
            |_| true,
            fallback_candidate,
        )
    }

    /// Hydrates or refreshes an unspawned live follower `fid` from authoritative simulation
    /// cell/space/pose/flags even when `fid` is already present in `self.npcs` (such as
    /// after cold `AiPersistence` save restore with default `cell_id == 0` / `space == None`
    /// or after an external move of any distance, including sub-128u same-space moves)
    /// without overwriting valid persisted progress OR erasing accepted rigless AI walking
    /// progress when `SimState` has not changed since `last_imported_sim_pose` (`H3a`/`M1`/`M1b`).
    pub fn hydrate_or_refresh_unspawned_follower(
        &mut self,
        fid: FormId,
        resolved_cell: Option<u32>,
        npc_space: Option<fnv_nav::Space>,
        auth_pos: [f32; 3],
        is_essential: bool,
        is_guard: bool,
    ) -> &mut OblivionNpcAiState {
        let entry = self.hydrate_or_insert_npc(fid, || OblivionNpcAiState {
            form_id: fid,
            cell_id: resolved_cell.unwrap_or(0),
            space: npc_space,
            pos: auth_pos,
            essential: is_essential,
            is_guard,
            last_imported_sim_pose: resolved_cell.map(|cid| (cid, npc_space, auth_pos)),
            ..Default::default()
        });
        if let Some(cid) = resolved_cell {
            let needs_init = entry.cell_id == 0 || entry.space.is_none();
            let sim_changed =
                !sim_pose_unchanged(entry.last_imported_sim_pose, cid, npc_space, auth_pos);
            if needs_init || sim_changed {
                sync_external_pose_in_space(entry, npc_space, cid, auth_pos);
                // Unspawned/rigless actors have no rendered ActorRig to smooth; when the
                // authoritative SimState pose genuinely changed (or on initial/cold load),
                // import finite coordinates even for sub-128u same-space moves (`M1`/`M1b`).
                if auth_pos.iter().all(|v| v.is_finite()) {
                    entry.pos = auth_pos;
                }
                entry.last_imported_sim_pose = Some((cid, npc_space, auth_pos));
            }
            entry.rigless_pose_pending_handoff = true;
        } else {
            entry.space = None;
            entry.last_imported_sim_pose = None;
            entry.rigless_pose_pending_handoff = false;
        }
        entry.essential = is_essential;
        entry.is_guard = is_guard;
        entry
    }

    /// Computes all living, authoritatively present (`game.present`) actors whose live
    /// `Game::extra` package is currently a `Follow`, `Escort` (excluding item-cargo
    /// escorts), or `Accompany` transitively targeting `PLAYER_REF` or a present actor in
    /// `spawned` (up to 8 hops, with every intermediate leader also present and alive).
    /// Called BEFORE parking so newly assigned, cold-restored, off-space, and nested
    /// followers wake cleanly while disabled actors or broken chains never move (`H3a`/`H3b`).
    pub fn live_active_follower_ids(
        game: &fnv_game::Game<'_>,
        spawned: &BTreeSet<FormId>,
    ) -> BTreeSet<FormId> {
        use fnv_game::package::{PackageType, TargetKind};
        let mut follow_links: std::collections::HashMap<FormId, FormId> =
            std::collections::HashMap::new();
        for actor in game.packaged_actors() {
            if actor == FormId::PLAYER_REF || game.is_dead(actor) || !game.present(actor) {
                continue;
            }
            let Some(pkg) = game.extra.get(&actor).and_then(|e| e.current_package) else {
                continue;
            };
            let Some(def) = game.package_def(&pkg) else {
                continue;
            };
            if !matches!(
                def.ty,
                PackageType::Follow | PackageType::Escort | PackageType::Accompany
            ) {
                continue;
            }
            if def.ty == PackageType::Escort {
                if let Some(TargetKind::ObjectId(Some(base))) = def.target.map(|t| t.kind) {
                    if game.world.forms.item(base).is_some() {
                        continue;
                    }
                }
            }
            if let Some(target) = game.package_target(actor, def) {
                if target != actor
                    && !game.is_dead(target)
                    && (target == FormId::PLAYER_REF || game.present(target))
                {
                    follow_links.insert(actor, target);
                }
            }
        }
        let mut active = BTreeSet::new();
        for &cand in follow_links.keys() {
            let mut cur = cand;
            for _ in 0..8 {
                let Some(&target) = follow_links.get(&cur) else {
                    break;
                };
                if target == FormId::PLAYER_REF
                    || (spawned.contains(&target) && game.present(target) && !game.is_dead(target))
                {
                    active.insert(cand);
                    break;
                }
                if target == cand {
                    break;
                }
                cur = target;
            }
        }
        active
    }

    /// Parks despawned non-escort NPCs out of the active per-frame `npcs` map into
    /// [`Self::dormant_npcs`] (assuming all entries are present; live hosts with access to
    /// `Game` should prefer [`Self::park_unspawned_npcs_with_presence`]).
    pub fn park_unspawned_npcs(
        &mut self,
        spawned: &BTreeSet<FormId>,
        active_space: fnv_nav::Space,
    ) -> usize {
        self.park_unspawned_npcs_with_presence(spawned, active_space, |_| true)
    }

    /// Parks despawned non-escort NPCs AND any disabled (`!is_present`) unspawned actors
    /// out of `npcs` into [`Self::dormant_npcs`], verifying authoritative presence on every
    /// follower and intermediate chain leader so a disabled actor or follower of a disabled
    /// leader is never kept active or stepped through a cross-door transition (`H3b`).
    pub fn park_unspawned_npcs_with_presence(
        &mut self,
        spawned: &BTreeSet<FormId>,
        active_space: fnv_nav::Space,
        is_present: impl Fn(FormId) -> bool,
    ) -> usize {
        if self.npcs.is_empty() {
            return 0;
        }
        // Protect active present followers/escorts of `PLAYER_REF` or any present spawned
        // actor so cross-door escort follow (`commit_escort_space_transition`) remains seamless.
        let mut protected: BTreeSet<FormId> = BTreeSet::new();
        for (&id, npc) in &self.npcs {
            if spawned.contains(&id) || npc.is_dead || !is_present(id) {
                continue;
            }
            let Some(mut target) = npc.escort_target else {
                continue;
            };
            if !matches!(
                npc.current_package,
                Some(
                    OblivionPackageType::Escort
                        | OblivionPackageType::Follow
                        | OblivionPackageType::Accompany
                )
            ) {
                continue;
            }
            for _ in 0..8 {
                if target == FormId::PLAYER_REF {
                    protected.insert(id);
                    break;
                }
                if !is_present(target) {
                    break;
                }
                if spawned.contains(&target) {
                    if self.npcs.get(&target).is_none_or(|n| !n.is_dead) {
                        protected.insert(id);
                    }
                    break;
                }
                let Some(leader) = self.npcs.get(&target) else {
                    break;
                };
                if leader.is_dead {
                    break;
                }
                let Some(next) = leader.escort_target else {
                    break;
                };
                target = next;
            }
        }

        let mut to_park: Vec<FormId> = Vec::new();
        for (&id, npc) in &mut self.npcs {
            if spawned.contains(&id) || protected.contains(&id) {
                npc.missing_rig_ticks = 0;
                continue;
            }
            if !is_present(id) {
                to_park.push(id);
                continue;
            }
            npc.missing_rig_ticks = npc.missing_rig_ticks.saturating_add(1);
            let off_space = npc.space.is_some_and(|s| s != active_space);
            if off_space || npc.missing_rig_ticks >= 4 {
                to_park.push(id);
            }
        }
        let parked = to_park.len();
        for id in to_park {
            if let Some(npc) = self.npcs.remove(&id) {
                self.melee_pursuit.remove(&id);
                self.awareness_player_combat.remove(&id);
                self.ranged_combatants.remove(&id);
                self.tactical_flights.remove(&id);
                self.calm_to_player_active.remove(&id);
                self.combatants.remove(&id);
                self.dormant_npcs.insert(
                    id,
                    crate::oblivion_ai_save::NpcProgress {
                        id: id.0,
                        pos: npc.pos,
                        completed: npc.completed_daily_packages.into_iter().collect(),
                        count: npc.packages_completed,
                        unconscious: npc.unconscious_timer,
                        chatter: npc.chatter_cooldown,
                        provoked: npc.provoked,
                    },
                );
            }
        }
        parked
    }

    /// Applies a block recoil, stagger, or knockdown interruption onto `actor`, halting
    /// movement, cancelling any in-flight wind-up, and delaying its next melee attack.
    ///
    /// Recoil durations [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270]:
    /// - `"recoil_armed"` -> `1.53s` (armed weapons & creatures)
    /// - `"recoil_unarmed"` -> `0.85s` (unarmed humanoids)
    /// - `"recoil"` / `"stagger"` -> `1.53s` if armed or creature, else `0.85s`
    /// - `"knockdown"` -> `2.0s`
    pub fn apply_npc_recoil(&mut self, actor: FormId, reaction: &str) -> bool {
        let Some(npc) = self.npcs.get_mut(&actor) else {
            return false;
        };
        if npc.is_dead {
            return false;
        }
        let duration = match reaction {
            "knockdown" => BLOCK_KNOCKDOWN_STAGGER_SECS,
            "recoil_armed" => BLOCK_RECOIL_ARMED_SECS,
            "recoil_unarmed" => BLOCK_RECOIL_STAGGER_SECS,
            "recoil" | "stagger" => {
                if npc.has_equipped_weapon || npc.is_creature {
                    BLOCK_RECOIL_ARMED_SECS
                } else {
                    BLOCK_RECOIL_STAGGER_SECS
                }
            }
            _ => return false,
        };
        npc.recoil_timer = npc.recoil_timer.max(duration);
        npc.combat_attack_cooldown = npc.combat_attack_cooldown.max(duration);
        clear_melee_windup(npc);
        npc.path_waypoints.clear();
        npc.waypoint_idx = 0;
        true
    }
}

/// Applies authored `NPC_`/`CREA` faction and `AIDT` defaults onto `npc` before dynamic overrides,
/// refreshing `is_guard` and faction lists while preserving magic overrides on `aggression`/`confidence`.
pub fn sync_actor_authored_ai_profile(
    npc: &mut OblivionNpcAiState,
    is_guard: bool,
    authored_factions: &[(FormId, i8)],
    dynamic_factions: Option<&BTreeMap<FormId, i8>>,
    authored_aidt: (Option<i64>, Option<i64>, Option<u8>, Option<i64>),
    preserve_magic_combat_overrides: bool,
) {
    npc.is_guard = is_guard;
    let already_loaded = npc.authored_defaults_loaded;
    if !already_loaded {
        let (agg, conf, energy, resp) = authored_aidt;
        if !preserve_magic_combat_overrides {
            if let Some(a) = agg {
                npc.aggression = a.clamp(0, 100) as u8;
            }
            if let Some(c) = conf {
                npc.confidence = c.clamp(0, 100) as u8;
            }
        }
        if let Some(e) = energy {
            npc.energy = e.min(100);
        }
        if let Some(r) = resp {
            npc.responsibility = r.clamp(0, 100) as u8;
        }
        npc.authored_defaults_loaded = true;
    }

    // Merge authored SNAM factions with dynamic `Game::extra.factions` overrides.
    if dynamic_factions.is_none_or(|d| d.is_empty()) {
        let authored = authored_factions.iter()
            .filter(|(_, rank)| *rank >= 0)
            .map(|&(id, rank)| (id, i32::from(rank)));
        if !npc.factions.iter().copied().eq(authored.clone()) {
            npc.factions.clear();
            npc.factions.extend(authored);
        }
        return;
    }
    let mut merged: BTreeMap<FormId, i32> = BTreeMap::new();
    for &(fid, rank) in authored_factions {
        if rank >= 0 {
            merged.insert(fid, i32::from(rank));
        }
    }
    if let Some(dyn_f) = dynamic_factions {
        for (&fid, &rank) in dyn_f {
            if rank < 0 {
                merged.remove(&fid);
            } else {
                merged.insert(fid, i32::from(rank));
            }
        }
    }
    npc.factions = merged.into_iter().collect();
}

/// Opt-in rate-limited AI navigation stall/transition tracing via `NVF_OBLIVION_AI_STALL_TRACE=1`.
pub fn ai_stall_trace_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("NVF_OBLIVION_AI_STALL_TRACE")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
    })
}

/// Evaluates whether `actor` is eligible to **attempt** opening local non-teleport `DOOR`
/// `door_ref` at reach (distinct from confirmed traversal for scripted doors):
/// - Checks winning record and simulation state (`DOOR` record, non-teleport, present,
///   actor can open doors, not globally refused, unlocked or `actor` carries key/ownership).
/// - For doors carrying an `OnActivate` script block: permits the actor's FIRST `Hand`
///   activation attempt when `game.door_gates` has no unexpired `Refused` verdict so the
///   authored script runs once and decides solidity; blocks subsequent retries once refused!
pub fn actor_can_attempt_local_door(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    door_ref: FormId,
) -> bool {
    if !game.is_oblivion() || game.cant_open_doors(actor) || !game.present(door_ref) {
        return false;
    }
    let Some(placed) = game.world.placed.get(door_ref) else {
        return false;
    };
    if placed.teleport.is_some() || game.world.forms.sig(placed.base) != Some(*b"DOOR") {
        return false;
    }
    if game.activation_refused(door_ref) {
        return false;
    }
    if game.world.peek(door_ref).map_or(placed.open_by_default, |s| s.open) {
        return true;
    }
    if game.npc_door_locked_against(actor, door_ref) {
        return false;
    }
    if !game.door_has_activate_block(door_ref) {
        return true;
    }
    !game.door_gates.get(&(actor, door_ref)).is_some_and(|g| {
        g.answer == fnv_game::npc_doors::DoorAnswer::Refused && game.time < g.until
    })
}

/// Returns `true` when `door_ref` is currently CLOSED and `actor` is eligible to attempt
/// activating it via [`actor_can_attempt_local_door`].
pub fn actor_can_attempt_closed_local_door(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    door_ref: FormId,
) -> bool {
    if !actor_can_attempt_local_door(game, actor, door_ref) {
        return false;
    }
    let open_default = game
        .world
        .placed
        .get(door_ref)
        .is_some_and(|r| r.open_by_default);
    !game.world.peek(door_ref).map_or(open_default, |s| s.open)
}

/// Evaluates whether `actor` has confirmed permission to traverse ordinary local non-teleport
/// `DOOR` `door_ref` (for scripted `OnActivate` doors, requires an active `Let` verdict in
/// `game.door_gates`; use [`actor_can_attempt_local_door`] for first-contact activation).
pub fn actor_can_open_local_door(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    door_ref: FormId,
) -> bool {
    if !actor_can_attempt_local_door(game, actor, door_ref) {
        return false;
    }
    let open_default = game
        .world
        .placed
        .get(door_ref)
        .is_some_and(|r| r.open_by_default);
    if game.world.peek(door_ref).map_or(open_default, |s| s.open) {
        return true;
    }
    if !game.door_has_activate_block(door_ref) {
        return true;
    }
    game.door_gates
        .get(&(actor, door_ref))
        .is_some_and(|g| g.answer == fnv_game::npc_doors::DoorAnswer::Let && game.time < g.until)
}

/// Returns `true` when `door_ref` is currently CLOSED and `actor` is authorized to open it
/// via [`actor_can_open_local_door`]. Used so actors request one-shot activation only on
/// closed doors and never toggle an already-open door shut.
pub fn actor_can_open_closed_local_door(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    door_ref: FormId,
) -> bool {
    if !actor_can_open_local_door(game, actor, door_ref) {
        return false;
    }
    let open_default = game
        .world
        .placed
        .get(door_ref)
        .is_some_and(|r| r.open_by_default);
    !game.world.peek(door_ref).map_or(open_default, |s| s.open)
}

/// Collects sorted loaded non-teleport `DOOR` refs that `actor` is authorized to open.
pub fn collect_actor_accessible_local_doors(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    loaded_refs: impl IntoIterator<Item = u32>,
) -> Vec<u32> {
    if !game.is_oblivion() {
        return Vec::new();
    }
    let mut out: Vec<u32> = loaded_refs
        .into_iter()
        .filter(|&r| actor_can_open_local_door(game, actor, FormId(r)))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Collects sorted loaded currently-CLOSED non-teleport `DOOR` refs that `actor` is
/// authorized to open (excluding already-open doors so they are never toggled shut).
pub fn collect_actor_closed_accessible_local_doors(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    loaded_refs: impl IntoIterator<Item = u32>,
) -> Vec<u32> {
    if !game.is_oblivion() {
        return Vec::new();
    }
    let mut out: Vec<u32> = loaded_refs
        .into_iter()
        .filter(|&r| actor_can_open_closed_local_door(game, actor, FormId(r)))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Partition of loaded local non-teleport doors in `phys` for unified `DoorWait` + steering:
/// - `closed_authorized`: closed, physically solid doors that `actor` is eligible to attempt
///   opening (including first-contact scripted `OnActivate` doors not refused for `actor`).
/// - `physically_clear`: local doors whose collider is physically non-solid (`solid == Some(false)`).
///   A door visually opening (`shown == Some((true, _))`) while still physically solid
///   (`solid == Some(true)`) is NEVER excluded from sweeps until physical clearance arrives!
pub fn collect_actor_nav_local_doors(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    phys: &nvf_play::phys::PhysState,
) -> (Vec<u32>, Vec<u32>) {
    collect_actor_nav_local_doors_with_refusals(game, actor, phys, &BTreeSet::new())
}

/// Like [`collect_actor_nav_local_doors`], also filtering out doors recorded in `actor`'s
/// per-`(actor, door)` `refused_doors` set.
pub fn collect_actor_nav_local_doors_with_refusals(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    phys: &nvf_play::phys::PhysState,
    refused_doors: &BTreeSet<FormId>,
) -> (Vec<u32>, Vec<u32>) {
    let (local, clear) = local_candidates(game, phys);
    (authorized_doors(game, actor, refused_doors, &local), clear)
}

/// Static per-session index of placed `DOOR -> DOOR` `XTEL` teleport links so
/// multi-hop cross-space portal search and local load-door lookup avoid rescanning
/// `refs.world_grid` (~300k+ refs in exterior worldspaces) every frame.
/// Live authorization (`present`, `activation_refused`, `parent_activate_only`,
/// `cant_open_doors`, `portal_locked`) is still evaluated fresh on every candidate edge.
#[derive(Debug, Default)]
pub struct SpacePortalIndex {
    by_space_dest: std::collections::HashMap<(fnv_nav::Space, fnv_nav::Space), Vec<FormId>>,
    out_neighbors: std::collections::HashMap<fnv_nav::Space, Vec<fnv_nav::Space>>,
    reverse_by_dest: std::collections::HashMap<fnv_nav::Space, Vec<fnv_nav::Space>>,
    /// Static teleport doors grouped by receiving partner door (`tp.door -> Vec<source_door>`),
    /// used to build a lightweight per-frame overlay if any receiving door moves at runtime.
    by_partner: std::collections::HashMap<FormId, Vec<FormId>>,
    by_cell_doors: std::collections::HashMap<FormId, Vec<FormId>>,
}

/// Lightweight per-frame overlay for teleport doors whose receiving partner moved to a
/// different runtime cell (`game.cell_of(tp.door) != placed.get(tp.door).cell`). Empty on
/// normal frames (zero overhead), guaranteeing exact parity with unindexed `first_portal`.
#[derive(Debug, Default)]
struct DynamicPortalOverlay {
    by_space_dest: std::collections::HashMap<(fnv_nav::Space, fnv_nav::Space), Vec<FormId>>,
    out_neighbors: std::collections::HashMap<fnv_nav::Space, Vec<fnv_nav::Space>>,
    reverse_by_dest: std::collections::HashMap<fnv_nav::Space, Vec<fnv_nav::Space>>,
}

impl DynamicPortalOverlay {
    fn from_game(game: &fnv_game::Game<'_>, index: &SpacePortalIndex) -> Self {
        use std::collections::{BTreeSet, HashMap};
        let refs = game.world.placed;
        let mut by_space_dest: HashMap<(fnv_nav::Space, fnv_nav::Space), Vec<FormId>> =
            HashMap::new();
        for (partner_id, st) in game.world.changed() {
            let Some(sources) = index.by_partner.get(&partner_id) else {
                continue;
            };
            let authored_cell = refs.get(partner_id).and_then(|p| p.cell);
            if st.cell == authored_cell {
                continue;
            }
            let Some(live_peer_cell) = st.cell else {
                continue;
            };
            for &src_id in sources {
                let Some(source) = refs.get(src_id) else {
                    continue;
                };
                let Some(tp) = source.teleport else {
                    continue;
                };
                let Some(src_cell) = source.cell else {
                    continue;
                };
                let dest_cell = refs
                    .exterior_cell_at(live_peer_cell, tp.pos)
                    .unwrap_or(live_peer_cell);
                let src_space = cell_space(game, src_cell.0);
                let dst_space = cell_space(game, dest_cell.0);
                by_space_dest.entry((src_space, dst_space)).or_default().push(src_id);
            }
        }
        if by_space_dest.is_empty() {
            return Self::default();
        }
        let mut out_sets: HashMap<fnv_nav::Space, BTreeSet<fnv_nav::Space>> = HashMap::new();
        let mut rev_sets: HashMap<fnv_nav::Space, BTreeSet<fnv_nav::Space>> = HashMap::new();
        for (&(src, dst), doors) in &mut by_space_dest {
            doors.sort_unstable();
            doors.dedup();
            out_sets.entry(src).or_default().insert(dst);
            rev_sets.entry(dst).or_default().insert(src);
        }
        Self {
            by_space_dest,
            out_neighbors: out_sets
                .into_iter()
                .map(|(k, v)| (k, v.into_iter().collect()))
                .collect(),
            reverse_by_dest: rev_sets
                .into_iter()
                .map(|(k, v)| (k, v.into_iter().collect()))
                .collect(),
        }
    }

    fn is_empty(&self) -> bool {
        self.by_space_dest.is_empty()
    }
}

impl SpacePortalIndex {
    pub fn build(game: &fnv_game::Game<'_>) -> Self {
        use std::collections::{BTreeSet, HashMap};
        let mut by_space_dest: HashMap<(fnv_nav::Space, fnv_nav::Space), Vec<FormId>> =
            HashMap::new();
        let mut by_partner: HashMap<FormId, Vec<FormId>> = HashMap::new();
        let mut by_cell_doors: HashMap<FormId, Vec<FormId>> = HashMap::new();
        if !game.is_oblivion() {
            return Self::default();
        }
        let refs = game.world.placed;
        let forms = game.world.forms;
        let space_of = |cell: FormId| {
            refs.world_of(cell)
                .map_or(fnv_nav::Space::Interior(cell.0), |w| fnv_nav::Space::World(w.0))
        };
        let mut index_cell = |cell: FormId, ids: &[FormId]| {
            let mut cell_doors = Vec::new();
            for &id in ids {
                let Some(source) = refs.get(id) else {
                    continue;
                };
                let Some(tp) = source.teleport else {
                    continue;
                };
                cell_doors.push(id);
                if forms.sig(source.base) != Some(*b"DOOR")
                    || !tp.pos.iter().all(|v| v.is_finite())
                {
                    continue;
                }
                let Some(dest) = refs.get(tp.door) else {
                    continue;
                };
                if forms.sig(dest.base) != Some(*b"DOOR") {
                    continue;
                }
                by_partner.entry(tp.door).or_default().push(id);
                let src_cell = source.cell.unwrap_or(cell);
                let Some(peer_cell) = dest.cell else {
                    continue;
                };
                let dest_cell = refs.exterior_cell_at(peer_cell, tp.pos).unwrap_or(peer_cell);
                let src_space = space_of(src_cell);
                let dest_space = space_of(dest_cell);
                by_space_dest.entry((src_space, dest_space)).or_default().push(id);
            }
            if !cell_doors.is_empty() {
                by_cell_doors.insert(cell, cell_doors);
            }
        };
        if let Some(teleport_refs) = refs.indexed_teleport_refs() {
            for (&cell, ids) in teleport_refs {
                if refs.by_cell.contains_key(&cell) {
                    index_cell(cell, ids);
                }
            }
        } else {
            for (&cell, ids) in &refs.by_cell {
                index_cell(cell, ids);
            }
        }
        for doors in by_partner.values_mut() {
            doors.sort_unstable();
            doors.dedup();
        }
        let mut out_sets: HashMap<fnv_nav::Space, BTreeSet<fnv_nav::Space>> = HashMap::new();
        let mut rev_sets: HashMap<fnv_nav::Space, BTreeSet<fnv_nav::Space>> = HashMap::new();
        for (&(src, dst), doors) in &mut by_space_dest {
            doors.sort_unstable();
            doors.dedup();
            out_sets.entry(src).or_default().insert(dst);
            rev_sets.entry(dst).or_default().insert(src);
        }
        let out_neighbors = out_sets
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect();
        let reverse_by_dest = rev_sets
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect();
        Self {
            by_space_dest,
            out_neighbors,
            reverse_by_dest,
            by_partner,
            by_cell_doors,
        }
    }

    fn goal_dists(&self, goal: fnv_nav::Space, overlay: &DynamicPortalOverlay) -> GoalDists {
        let mut dists = std::collections::HashMap::new();
        dists.insert(goal, 0u8);
        let mut dist1 = Vec::new();
        let rev_iter = |target: fnv_nav::Space| {
            self.reverse_by_dest
                .get(&target)
                .into_iter()
                .flatten()
                .chain(overlay.reverse_by_dest.get(&target).into_iter().flatten())
                .copied()
        };
        for s in rev_iter(goal) {
            if let std::collections::hash_map::Entry::Vacant(v) = dists.entry(s) {
                v.insert(1);
                dist1.push(s);
            }
        }
        let mut dist2 = Vec::new();
        for &u in &dist1 {
            for s in rev_iter(u) {
                if let std::collections::hash_map::Entry::Vacant(v) = dists.entry(s) {
                    v.insert(2);
                    dist2.push(s);
                }
            }
        }
        GoalDists { dists, dist1, dist2 }
    }
}

#[derive(Debug, Default)]
struct GoalDists {
    dists: std::collections::HashMap<fnv_nav::Space, u8>,
    dist1: Vec<fnv_nav::Space>,
    dist2: Vec<fnv_nav::Space>,
}

impl GoalDists {
    fn within(&self, space: fnv_nav::Space, max_dist: u8) -> bool {
        self.dists.get(&space).is_some_and(|&d| d <= max_dist)
    }
}

/// One immutable game snapshot and one physics query phase. Drop this before
/// moving an actor or activating a door. No permissions survive the tick.
pub struct ActorDoorFrame<'a, 'data> {
    game: &'a fnv_game::Game<'data>,
    phys: &'a mut nvf_play::phys::PhysState,
    space: fnv_nav::Space,
    local: Vec<u32>,
    clear: Vec<u32>,
    by_cell: std::collections::BTreeMap<u32, Vec<AccessiblePortal>>,
    portal_index: Option<std::sync::Arc<SpacePortalIndex>>,
    dynamic_overlay: DynamicPortalOverlay,
    portal_geom_cache: std::collections::HashMap<FormId, Option<(FormId, bool, AccessiblePortal)>>,
    portal_floor_cache: PortalFloorCache,
    goal_dists_cache: std::collections::HashMap<fnv_nav::Space, GoalDists>,
}

impl<'a, 'data> ActorDoorFrame<'a, 'data> {
    pub fn new(
        game: &'a fnv_game::Game<'data>,
        phys: &'a mut nvf_play::phys::PhysState,
        space: fnv_nav::Space,
    ) -> Self {
        let (local, clear) = local_candidates(game, phys);
        Self {
            game,
            phys,
            space,
            local,
            clear,
            by_cell: Default::default(),
            portal_index: None,
            dynamic_overlay: Default::default(),
            portal_geom_cache: Default::default(),
            portal_floor_cache: Default::default(),
            goal_dists_cache: Default::default(),
        }
    }

    pub fn new_with_index(
        game: &'a fnv_game::Game<'data>,
        phys: &'a mut nvf_play::phys::PhysState,
        space: fnv_nav::Space,
        portal_index: std::sync::Arc<SpacePortalIndex>,
    ) -> Self {
        let (local, clear) = local_candidates(game, phys);
        let dynamic_overlay = DynamicPortalOverlay::from_game(game, &portal_index);
        Self {
            game,
            phys,
            space,
            local,
            clear,
            by_cell: Default::default(),
            portal_index: Some(portal_index),
            dynamic_overlay,
            portal_geom_cache: Default::default(),
            portal_floor_cache: Default::default(),
            goal_dists_cache: Default::default(),
        }
    }

    /// Cached host constructor avoiding per-frame full `phys.ref_cell` scans and redundant
    /// `portal_floor` physics raycasts while preserving exact live authorization & door state.
    pub fn new_with_caches(
        game: &'a fnv_game::Game<'data>,
        phys: &'a mut nvf_play::phys::PhysState,
        space: fnv_nav::Space,
        portal_index: std::sync::Arc<SpacePortalIndex>,
        cached_local_doors: &[u32],
        portal_floor_cache: PortalFloorCache,
    ) -> Self {
        let (local, clear) = local_candidates_from_cached(game, phys, cached_local_doors);
        let dynamic_overlay = DynamicPortalOverlay::from_game(game, &portal_index);
        Self {
            game,
            phys,
            space,
            local,
            clear,
            by_cell: Default::default(),
            portal_index: Some(portal_index),
            dynamic_overlay,
            portal_geom_cache: Default::default(),
            portal_floor_cache,
            goal_dists_cache: Default::default(),
        }
    }

    /// Returns the persistent `portal_floor` cache for storage on [`OblivionAiSystemState`].
    pub fn into_portal_floor_cache(self) -> PortalFloorCache {
        self.portal_floor_cache
    }

    /// Shared slice of currently passable/swinging local doors (identical for every actor).
    pub fn swinging_doors(&self) -> &[u32] {
        &self.clear
    }

    /// Closed local doors `actor` is authorized to attempt opening (without cloning `clear`).
    pub fn closed_local_doors(&self, actor: FormId, refused: &BTreeSet<FormId>) -> Vec<u32> {
        authorized_doors(self.game, actor, refused, &self.local)
    }

    pub fn local_doors(&self, actor: FormId, refused: &BTreeSet<FormId>) -> (Vec<u32>, Vec<u32>) {
        (
            authorized_doors(self.game, actor, refused, &self.local),
            self.clear.clone(),
        )
    }

    pub fn load_doors(&mut self, actor: FormId, cell: u32) -> Vec<AccessiblePortal> {
        let game = self.game;
        if !game.is_oblivion() || game.cant_open_doors(actor) {
            return Vec::new();
        }
        let phys = &mut *self.phys;
        let space = self.space;
        let index = self.portal_index.as_deref();
        let geom_cache = &mut self.portal_geom_cache;
        let floor_cache = &mut self.portal_floor_cache;
        let candidates = self
            .by_cell
            .entry(cell)
            .or_insert_with(|| {
                load_door_geometry_cached(game, cell, phys, space, index, geom_cache, floor_cache)
            });
        candidates
            .iter()
            .copied()
            .filter(|p| !portal_locked(game, actor, p.door_ref))
            .collect()
    }

    /// Clears cross-cell portal state and refreshes `target_in_current_world` when an NPC
    /// has no cross-cell target or active portal route (matches `select_package_portal(npc, &[])`).
    pub fn clear_package_portal(&self, npc: &mut OblivionNpcAiState) {
        if !self.game.is_oblivion() {
            return;
        }
        apply_selected_package_portal(self.game, npc, None);
    }

    /// Indexed equivalent of [`select_package_portal`] sharing per-frame goal-distance
    /// pruning and static `XTEL` adjacency while preserving identical live authorization.
    pub fn select_package_portal(
        &mut self,
        npc: &mut OblivionNpcAiState,
        portals: &[AccessiblePortal],
    ) {
        self.select_package_portal_with_grids(npc, portals, None, &[], None);
    }

    /// Indexed [`select_package_portal`] that also evaluates local approach reachability
    /// against `world_grids`, live `phys`, and optional `nav_cache` so vertically stacked
    /// unreachable exterior balcony doors are skipped in favor of reachable ground portals
    /// (while genuinely stair-connected upper doors remain selectable when lower doors are
    /// locked or removed) [design].
    pub fn select_package_portal_with_grids(
        &mut self,
        npc: &mut OblivionNpcAiState,
        portals: &[AccessiblePortal],
        world_grids: Option<&fnv_nav::pathgrid::PathGrids>,
        exclude_doors: &[u32],
        nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    ) {
        self.select_portal_for_mode(npc, portals, world_grids, exclude_doors, nav_cache, true);
    }

    pub fn select_portal_for_mode(
        &mut self,
        npc: &mut OblivionNpcAiState,
        portals: &[AccessiblePortal],
        world_grids: Option<&fnv_nav::pathgrid::PathGrids>,
        exclude_doors: &[u32],
        mut nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
        preserve_pending: bool,
    ) {
        if !self.game.is_oblivion() {
            return;
        }
        // Cached-portal early-return: when the NPC already holds a valid, unlocked
        // cross-cell door matching its current destination and has an active path (or is
        // already at the door), skip redundant per-frame portal scans and corridor sweeps.
        if let Some(old) = npc.cross_cell_door_ref {
            let still_cross_cell = npc.guided_by.is_some()
                || npc.package_target_cell.is_some_and(|t| t != npc.cell_id);
            if still_cross_cell
                && !npc.refused_doors.contains(&old)
                && !reverse_for_same_goal(npc, old)
                && !self.game.cant_open_doors(npc.form_id)
                && !self.game.refused_doors(npc.form_id).contains(&old.0)
            {
                if let Some(&edge) = portals.iter().find(|p| {
                    p.door_ref == old
                        && Some(p.from_pos) == npc.cross_cell_door_pos
                        && Some((p.dest_cell, p.to_pos)) == npc.cross_cell_dest
                }) {
                    if !npc.path_waypoints.is_empty()
                        || Vec3::from(npc.pos).distance(edge.from_pos.into()) <= 72.0
                    {
                        return;
                    }
                }
            }
        }
        let game = self.game;
        let phys = &mut *self.phys;
        let space = self.space;
        let npc_pos = npc.pos;
        let actor_id = npc.form_id;
        let mut pending = false;
        let mut reachable = |edge: &AccessiblePortal| -> bool {
            if pending {
                return false;
            }
            let before = nav_cache.as_deref().map(|c| c.total_budget_deferrals);
            let reached = portal_approach_locally_reachable(
                phys,
                world_grids,
                nav_cache.as_deref_mut(),
                space,
                actor_id,
                npc_pos,
                *edge,
                exclude_doors,
                preserve_pending,
            );
            pending = preserve_pending
                && !reached
                && before != nav_cache.as_deref().map(|c| c.total_budget_deferrals);
            reached
        };
        let cross = if let Some(index) = self.portal_index.as_deref() {
            first_portal_indexed_checked(
                game,
                npc,
                portals,
                index,
                &self.dynamic_overlay,
                &mut self.goal_dists_cache,
                &mut reachable,
            )
        } else {
            first_portal_checked(game, npc, portals, &mut reachable)
        };
        if pending {
            return;
        }
        apply_selected_package_portal(game, npc, cross);
    }
}

fn local_candidates_from_cached(
    game: &fnv_game::Game<'_>,
    phys: &nvf_play::phys::PhysState,
    cached_local_doors: &[u32],
) -> (Vec<u32>, Vec<u32>) {
    let mut local = Vec::new();
    let mut clear = Vec::new();
    if game.is_oblivion() {
        clear.extend(
            phys.doors
                .iter()
                .filter_map(|(&id, d)| crate::navmesh::posed_door_is_passable(d).then_some(id)),
        );
        clear.sort_unstable();
        local.extend(
            cached_local_doors
                .iter()
                .copied()
                .filter(|id| clear.binary_search(id).is_err()),
        );
    }
    (local, clear)
}

fn local_candidates(
    game: &fnv_game::Game<'_>,
    phys: &nvf_play::phys::PhysState,
) -> (Vec<u32>, Vec<u32>) {
    let mut local = Vec::new();
    let mut clear = Vec::new();
    if game.is_oblivion() {
        clear.extend(
            phys.doors
                .iter()
                .filter_map(|(&id, d)| crate::navmesh::posed_door_is_passable(d).then_some(id)),
        );
        clear.sort_unstable();
        local.extend(phys.ref_cell.keys().copied().filter(|&id| {
            game.world.placed.get(FormId(id)).is_some_and(|r| {
                r.teleport.is_none() && game.world.forms.sig(r.base) == Some(*b"DOOR")
            }) && clear.binary_search(&id).is_err()
        }));
        local.sort_unstable();
    }
    (local, clear)
}
fn authorized_doors(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    refused: &BTreeSet<FormId>,
    local: &[u32],
) -> Vec<u32> {
    local
        .iter()
        .copied()
        .filter(|&id| {
            !refused.contains(&FormId(id))
                && actor_can_attempt_closed_local_door(game, actor, FormId(id))
        })
        .collect()
}

/// Returns `true` when `candidate` is transitively following `leader` (via active
/// `Follow`, `Escort`, or `Accompany` `escort_target` links in the same space/cell).
pub fn is_transitive_follower_of(
    npcs: &BTreeMap<FormId, OblivionNpcAiState>,
    candidate: FormId,
    leader: FormId,
) -> bool {
    if candidate == leader {
        return false;
    }
    let Some((leader_space, leader_cell)) = npcs.get(&leader).map(|n| (n.space, n.cell_id)) else {
        return false;
    };
    let mut cur = candidate;
    for _ in 0..8 {
        let Some(npc) = npcs.get(&cur) else {
            return false;
        };
        if !same_nav_space(npc.space, npc.cell_id, leader_space, leader_cell) {
            return false;
        }
        if !matches!(
            npc.current_package,
            Some(
                OblivionPackageType::Follow
                    | OblivionPackageType::Escort
                    | OblivionPackageType::Accompany
            )
        ) {
            return false;
        }
        let Some(target) = npc.escort_target else {
            return false;
        };
        if target == leader {
            return true;
        }
        cur = target;
    }
    false
}

/// Computes `(follower -> leaders, leader -> followers)` maps matching
/// [`is_transitive_follower_of`] exactly in `O(num_escorts * 8)` instead of `O(N^2 * 8)`.
fn compute_follower_maps(
    npcs: &BTreeMap<FormId, OblivionNpcAiState>,
) -> (BTreeMap<FormId, Vec<FormId>>, BTreeMap<FormId, Vec<FormId>>) {
    let mut cand_to_leaders: BTreeMap<FormId, Vec<FormId>> = BTreeMap::new();
    let mut leader_to_followers: BTreeMap<FormId, Vec<FormId>> = BTreeMap::new();
    for (&cand, first_npc) in npcs {
        if first_npc.escort_target.is_none()
            || !matches!(
                first_npc.current_package,
                Some(
                    OblivionPackageType::Follow
                        | OblivionPackageType::Escort
                        | OblivionPackageType::Accompany
                )
            )
        {
            continue;
        }
        let mut path_spaces: [(Option<fnv_nav::Space>, u32); 8] = [(None, 0); 8];
        let mut cur = cand;
        for hop in 0..8 {
            let Some(npc) = npcs.get(&cur) else {
                break;
            };
            if !matches!(
                npc.current_package,
                Some(
                    OblivionPackageType::Follow
                        | OblivionPackageType::Escort
                        | OblivionPackageType::Accompany
                )
            ) {
                break;
            }
            let Some(target) = npc.escort_target else {
                break;
            };
            path_spaces[hop] = (npc.space, npc.cell_id);
            let path_len = hop + 1;
            if target != cand {
                if let Some(leader) = npcs.get(&target) {
                    if path_spaces[..path_len]
                        .iter()
                        .all(|&(sp, cid)| same_nav_space(sp, cid, leader.space, leader.cell_id))
                    {
                        let leaders = cand_to_leaders.entry(cand).or_default();
                        if !leaders.contains(&target) {
                            leaders.push(target);
                            leader_to_followers.entry(target).or_default().push(cand);
                        }
                    }
                }
            }
            cur = target;
        }
    }
    (cand_to_leaders, leader_to_followers)
}

/// Directed, currently accessible TES4 `XTEL` load door link originating in `from_cell`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccessiblePortal {
    pub pivot_approach: bool,
    pub landing_loaded: bool,
    pub door_ref: FormId,
    /// Floor-level approach coordinate inside `from_cell` (prefers reverse `XTEL` landing
    /// position when linked back to `door_ref`, else `floor_snap(placed.pos)`).
    pub from_pos: [f32; 3],
    pub dest_cell: u32,
    /// Floor-level landing coordinate inside `dest_cell` (snapped when same-cell).
    pub to_pos: [f32; 3],
}

/// Interior route plan that may traverse a directed same-cell `XTEL` load door and/or
/// physics-verified one-way `ALLOW_FALLS` ledge drops.
#[derive(Debug, Clone, PartialEq)]
pub struct PortalRoute {
    pub waypoints: Vec<[f32; 3]>,
    pub exit_door: Option<AccessiblePortal>,
    pub drops: Vec<([f32; 3], [f32; 3])>,
}

/// [design: unified effective lock check shared with activation and unloaded low-process travel;
/// observed: 2006 GOG GOTY Oblivion.esm v1.2.0416, 4/4 holding-room XTEL pairs carry direct XOWN
/// on door or reciprocal partner matching actor SNAM]
pub fn portal_locked(game: &fnv_game::Game<'_>, actor: FormId, door: FormId) -> bool {
    game.npc_door_locked_against(actor, door)
}

pub(crate) fn cell_space(game: &fnv_game::Game<'_>, cell: u32) -> fnv_nav::Space {
    game.world
        .placed
        .world_of(FormId(cell))
        .map_or(fnv_nav::Space::Interior(cell), |w| fnv_nav::Space::World(w.0))
}

fn portal_floor(phys: &mut nvf_play::phys::PhysState, at: [f32; 3], down: f32, exclude: &[u32]) -> Option<[f32; 3]> {
    if !at.iter().all(|v| v.is_finite()) {
        return None;
    }
    let filter = crate::steering::static_nav_filter(&[], exclude);
    let hit = phys
        .world
        .queries_no_hitvol()
        .ray([at[0], at[1], at[2] + 32.], [0., 0., -1.], 32. + down, &filter)?;
    (hit.normal[2] >= 0.62).then_some([at[0], at[1], hit.point[2]])
}

pub fn sync_loaded_actor_profile(
    game: &fnv_game::Game<'_>,
    entry: &mut OblivionNpcAiState,
    base_id: FormId,
    is_guard: bool,
) {
    let fid = entry.form_id;
    if !game.is_oblivion() {
        return;
    }
    let authored_def = game.template_source(base_id, fid, |_| false).map(|(_, d)| d);
    // Placement and leveled carriers remain typed even when no template resolves.
    let placed = game.world.placed.get(fid);
    // Use the last authoritative yaw on first movement, including reload.
    if !entry.has_heading {
        if let Some(yaw) = game.world.peek(fid).map(|r| r.rot[2]).or_else(|| placed.map(|r| r.rot[2])).filter(|v| v.is_finite()) {
            entry.heading = yaw;
            entry.has_heading = true;
        }
    }
    entry.is_creature = placed.is_some_and(|r| &r.sig == b"ACRE")
        || [Some(base_id), placed.map(|r| r.base)].into_iter().flatten()
            .any(|id| matches!(game.world.forms.sig(id).as_ref(), Some(b"CREA" | b"LVLC")))
        || authored_def.is_some_and(|def| def.sig == *b"CREA");
    if let Some(def) = authored_def {
        if let Some(dmg) = def.attack_damage {
            entry.attack_damage = dmg.max(2) as f32;
        }
    }
    let authored_factions: &[(FormId, i8)] = game
        .template_source(base_id, fid, |d| d.template_factions)
        .map(|(_, d)| d.factions.as_slice())
        .unwrap_or(&[]);
    let authored_aidt = game
        .template_source(base_id, fid, |d| d.template_ai)
        .map(|(_, d)| (d.aggression, d.confidence, d.energy, d.responsibility))
        .unwrap_or((None, None, None, None));
    let extra = game.extra.get(&fid);
    // Preserve magic combat overrides (e.g. Frenzy/Calm/Demoralize/Rally) applied via
    // actor value modifiers on Aggression/Confidence.
    let has_magic_override = extra.is_some_and(|e| !e.av_permanent.is_empty() || !e.actor_values.is_empty());
    sync_actor_authored_ai_profile(
        entry,
        is_guard,
        authored_factions,
        extra.map(|e| &e.factions),
        authored_aidt,
        has_magic_override,
    );
}

fn persistent_cell(game: &fnv_game::Game<'_>, space: fnv_nav::Space) -> Option<FormId> {
    let fnv_nav::Space::World(world) = space else {
        return None;
    };
    game.world.placed.world_persistent.get(&FormId(world)).copied()
}

pub(crate) fn accessible_exit(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    door_ref: FormId,
    space: fnv_nav::Space,
) -> Option<u32> {
    let dest = exit_cell(game, door_ref, space)?;
    (!game.cant_open_doors(actor) && !portal_locked(game, actor, door_ref)).then_some(dest)
}

fn exit_cell(game: &fnv_game::Game<'_>, door_ref: FormId, space: fnv_nav::Space) -> Option<u32> {
    let source = game.world.placed.get(door_ref)?;
    let tp = source.teleport?;
    let dest = game.world.placed.get(tp.door)?;
    // A load door's pivot and its landing can straddle an exterior grid seam.
    let peer_cell = game.cell_of(tp.door)?;
    let dest_cell = game.world.placed.exterior_cell_at(peer_cell, tp.pos).unwrap_or(peer_cell).0;
    if !game.is_oblivion()
        || cell_space(game, game.cell_of(door_ref)?.0) != space
        || game.world.forms.sig(source.base) != Some(*b"DOOR")
        || game.world.forms.sig(dest.base) != Some(*b"DOOR")
        || !game.present(door_ref)
        || !game.present(tp.door)
        || game.parent_activate_only(door_ref)
        || game.activation_refused(door_ref)
        || game.activation_refused(tp.door)
        || !tp.pos.iter().all(|v| v.is_finite())
    {
        return None;
    }

    Some(dest_cell)
}

/// Checks whether `portal.from_pos` is locally reachable from `npc_pos` inside `space`,
/// distinguishing reachable ground doors and stair-connected upper doors from isolated
/// vertically stacked balcony doors [design].
#[allow(clippy::too_many_arguments)]
fn portal_approach_locally_reachable(
    phys: &mut nvf_play::phys::PhysState,
    world_grids: Option<&fnv_nav::pathgrid::PathGrids>,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    space: fnv_nav::Space,
    actor_id: FormId,
    npc_pos: [f32; 3],
    portal: AccessiblePortal,
    exclude_doors: &[u32],
    bounded: bool,
) -> bool {
    let has_phys = phys.world.fixed_bounds().is_some();
    if !has_phys && world_grids.is_none() {
        return true;
    }
    let mut exclude: Vec<u32> = Vec::with_capacity(exclude_doors.len() + 1);
    exclude.extend_from_slice(exclude_doors);
    if portal.pivot_approach && !exclude.contains(&portal.door_ref.0) {
        exclude.push(portal.door_ref.0);
    }
    let goal = portal.from_pos;
    let params = nvf_play::phys::npc_params(phys.actor_heights.get(&actor_id.0).copied());
    let radius = phys
        .actor_block_radii
        .get(&actor_id.0)
        .copied()
        .unwrap_or(params.radius);
    let height = params.height.max(2.0 * radius);
    let subspaces = world_grids.map_or(&[][..], |wg| wg.subspaces_in(space));
    let same_sub = fnv_nav::pathgrid::PathGrids::same_subspace(subspaces, npc_pos, goal);
    if has_phys
        && same_sub
        && fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, npc_pos, goal)
        && (!bounded || ((npc_pos[0]-goal[0]).hypot(npc_pos[1]-goal[1]) <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE
            && crate::steering::capsule_corridor_clear(phys,npc_pos,goal,radius,height,&exclude)))
        && crate::steering::los_walkable_clear(phys, npc_pos, goal, &exclude)
    {
        return true;
    }
    let mut pgrd_last_grounded: Option<[f32; 3]> = None;
    if let Some(wg) = world_grids {
        if wg.has_space_pgrd(space) {
            let bridge_ok = |phys: &mut nvf_play::phys::PhysState, a: [f32; 3], b: [f32; 3]| -> bool {
                if !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, a, b) {
                    return false;
                }
                let d2 = (b[0] - a[0]).hypot(b[1] - a[1]);
                let dz = (b[2] - a[2]).abs();
                if d2 <= 1.0 && dz <= 4.0 {
                    return true;
                }
                if !has_phys {
                    return d2 <= 256.0 && dz <= 64.0;
                }
                if crate::steering::los_walkable_clear(phys, a, b, &exclude) {
                    return true;
                }
                if d2 > 256.0 || dz > 64.0 {
                    return false;
                }
                // Only allow the geometric fallback when the straight capsule is unobstructed
                // AND at least one endpoint lies outside loaded floor collision (e.g. a distant
                // exterior approach); a wall or gap between loaded floors always fails.
                if capsule_sweep_hit_with_exclude(phys, a, b, radius, height, &exclude).is_some() {
                    return false;
                }
                let filter = crate::steering::static_nav_filter(&[], &exclude);
                let mut has_floor = |p: [f32; 3]| {
                    phys.world
                        .queries_no_hitvol()
                        .ray([p[0], p[1], p[2] + 64.0], [0.0, 0.0, -1.0], 192.0, &filter)
                        .is_some()
                };
                !(has_floor(a) && has_floor(b))
            };
            let mut params = fnv_nav::PathParams {
                doors: false,
                ..Default::default()
            };
            if bounded { params.max_expanded = 1024; }
            let start_place = fnv_nav::Place { space, pos: npc_pos };
            let goal_place = fnv_nav::Place { space, pos: goal };
            let empty_nav = fnv_nav::NavGraph::default();
            let allow_all = |_: fnv_nav::Place, _: fnv_nav::Place| fnv_nav::pathgrid::EdgePolicy::Allow;
            // Query exact PGRD connectivity first (`find_path_with_policy`), preserving the
            // ACTUAL reached PGRD endpoints (`pts[1]` and `pts[pts.len() - 2]`) rather than
            // inspecting unrelated nearby nodes at `goal`. If no complete PGRD path reaches
            // `goal`, fall back to `local_approach_with_policy` ONLY for its actual reached
            // closest PGRD node (`pts[pts.len() - 2]`) and ONLY when the initial bridge passes.
            let pgrd_route = wg
                .find_path_with_policy(start_place, goal_place, &params, &empty_nav, allow_all)
                .or_else(|_| {
                    wg.local_approach_with_policy(
                        start_place,
                        goal_place,
                        &params,
                        &empty_nav,
                        allow_all,
                    )
                })
                .ok();
            if let Some(leg) = pgrd_route
                .as_ref()
                .and_then(|p| p.legs.first())
                .filter(|l| l.space == space && l.points.len() >= 3)
            {
                let first_node = leg.points[1];
                let reached_node = leg.points[leg.points.len() - 2];
                if bridge_ok(phys, npc_pos, first_node) {
                    if bridge_ok(phys, reached_node, goal) {
                        return true;
                    }
                    // Initial bridge succeeded: `npc_pos` genuinely reached `reached_node`,
                    // so `nav_cache` may probe a local ramp/stair from `reached_node` to `goal`.
                    pgrd_last_grounded = Some(reached_node);
                }
            }
        }
    }
    // Without a multi-segment pathfinder (legacy no-grid callers), allow same-level
    // corner corridors while rejecting unverified vertical balcony jumps (> 64u).
    if world_grids.is_none() && nav_cache.is_none() {
        return (goal[2] - npc_pos[2]).abs() <= 64.0;
    }
    if has_phys {
        if let Some(cache) = nav_cache {
            let probe_from = pgrd_last_grounded.unwrap_or(npc_pos);
            let horiz = (goal[0] - probe_from[0]).hypot(goal[1] - probe_from[1]);
            let allow_mesh = matches!(space, fnv_nav::Space::Interior(_))
                || horiz <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE;
            if allow_mesh
                && matches!(
                    cache.route_for_body_checked(
                        space,
                        probe_from,
                        goal,
                        phys,
                        &exclude,
                        &[],
                        6_000,
                        subspaces,
                        Some((radius, height)),
                    ),
                    crate::navmesh::NavRouteOutcome::Found(_)
                )
            {
                return true;
            }
            if bounded && allow_mesh && cache.last_query_bake_deferred() { return false; }
            if pgrd_last_grounded.is_some() {
                let direct_horiz = (goal[0] - npc_pos[0]).hypot(goal[1] - npc_pos[1]);
                let allow_direct = matches!(space, fnv_nav::Space::Interior(_))
                    || direct_horiz <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE;
                if allow_direct
                    && matches!(
                        cache.route_for_body_checked(
                            space,
                            npc_pos,
                            goal,
                            phys,
                            &exclude,
                            &[],
                            6_000,
                            subspaces,
                            Some((radius, height)),
                        ),
                        crate::navmesh::NavRouteOutcome::Found(_)
                    )
                {
                    return true;
                }
            }
        }
    }
    false
}

/// [design] Breadth-first across at most four XTEL links. Remote records establish
/// connectivity only. Each crossing still requires fresh, local physics and authorization.
fn first_portal(
    game: &fnv_game::Game<'_>,
    npc: &OblivionNpcAiState,
    portals: &[AccessiblePortal],
) -> Option<AccessiblePortal> {
    first_portal_checked(game, npc, portals, &mut |_| true)
}

fn first_portal_checked(
    game: &fnv_game::Game<'_>,
    npc: &OblivionNpcAiState,
    portals: &[AccessiblePortal],
    is_reachable: &mut dyn FnMut(&AccessiblePortal) -> bool,
) -> Option<AccessiblePortal> {
    use fnv_nav::Space;
    use std::collections::{BTreeSet, VecDeque};
    let target = npc.package_target_cell?;
    let origin = cell_space(game, npc.cell_id);
    let goal = cell_space(game, target);
    if target == npc.cell_id || portals.is_empty() {
        return None;
    }
    let dist = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]);
    let mut choices: Vec<_> = portals
        .iter()
        .copied()
        .filter(|p| p.dest_cell != npc.cell_id && !reverse_for_same_goal(npc, p.door_ref))
        .collect();
    let score = |p: &AccessiblePortal| {
        dist(npc.pos, p.from_pos)
            + if cell_space(game, p.dest_cell) == goal {
                npc.package_target_pos.map_or(0., |t| dist(p.to_pos, t))
            } else {
                0.
            }
    };
    choices.sort_by(|a, b| score(a).total_cmp(&score(b)).then(a.door_ref.cmp(&b.door_ref)));
    let mut seen = BTreeSet::from([origin]);
    let mut queue = VecDeque::new();
    for edge in choices {
        let space = cell_space(game, edge.dest_cell);
        if edge.dest_cell == target || (space == goal && goal != origin) {
            if is_reachable(&edge) {
                return Some(edge);
            }
            continue;
        }
        if !seen.contains(&space) && is_reachable(&edge) && seen.insert(space) {
            queue.push_back((space, edge, 1));
        }
    }
    if origin == goal {
        return None;
    }
    if game.cant_open_doors(npc.form_id) {
        return None;
    }
    let refs = game.world.placed;
    while let Some((space, first, hops)) = queue.pop_front() {
        let scope = match space {
            Space::Interior(id) | Space::World(id) => FormId(id),
        };
        for &id in refs.teleport_refs.get(&scope).into_iter().flatten() {
            let Some(dest) = accessible_exit(game, npc.form_id, id, space) else {
                continue;
            };
            let next = cell_space(game, dest);
            if next == goal {
                return Some(first);
            }
            if hops < 3 && seen.insert(next) {
                queue.push_back((next, first, hops + 1));
            }
        }
    }
    None
}

fn first_portal_indexed_checked(
    game: &fnv_game::Game<'_>,
    npc: &OblivionNpcAiState,
    portals: &[AccessiblePortal],
    index: &SpacePortalIndex,
    overlay: &DynamicPortalOverlay,
    goal_dists_cache: &mut std::collections::HashMap<fnv_nav::Space, GoalDists>,
    is_reachable: &mut dyn FnMut(&AccessiblePortal) -> bool,
) -> Option<AccessiblePortal> {
    use std::collections::{BTreeSet, VecDeque};
    let target = npc.package_target_cell?;
    let origin = cell_space(game, npc.cell_id);
    let goal = cell_space(game, target);
    if target == npc.cell_id || portals.is_empty() {
        return None;
    }
    let dist = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2]);
    let mut choices: Vec<_> = portals
        .iter()
        .copied()
        .filter(|p| p.dest_cell != npc.cell_id && !reverse_for_same_goal(npc, p.door_ref))
        .collect();
    let score = |p: &AccessiblePortal| {
        dist(npc.pos, p.from_pos)
            + if cell_space(game, p.dest_cell) == goal {
                npc.package_target_pos.map_or(0., |t| dist(p.to_pos, t))
            } else {
                0.
            }
    };
    choices.sort_by(|a, b| score(a).total_cmp(&score(b)).then(a.door_ref.cmp(&b.door_ref)));
    let mut seen = BTreeSet::from([origin]);
    let mut queue = VecDeque::new();
    for edge in choices {
        let space = cell_space(game, edge.dest_cell);
        if edge.dest_cell == target || (space == goal && goal != origin) {
            if is_reachable(&edge) {
                return Some(edge);
            }
            continue;
        }
        if !seen.contains(&space) && is_reachable(&edge) && seen.insert(space) {
            queue.push_back((space, edge, 1u8));
        }
    }
    if origin == goal || queue.is_empty() || game.cant_open_doors(npc.form_id) {
        return None;
    }
    let goal_dists = goal_dists_cache
        .entry(goal)
        .or_insert_with(|| index.goal_dists(goal, overlay));
    let has_accessible_edge = |space: fnv_nav::Space, next: fnv_nav::Space| -> bool {
        let check = |doors: &[FormId]| {
            doors.iter().any(|&id| {
                accessible_exit(game, npc.form_id, id, space)
                    .is_some_and(|dest| cell_space(game, dest) == next)
            })
        };
        index.by_space_dest.get(&(space, next)).is_some_and(|d| check(d))
            || (!overlay.is_empty()
                && overlay
                    .by_space_dest
                    .get(&(space, next))
                    .is_some_and(|d| check(d)))
    };
    while let Some((space, first, hops)) = queue.pop_front() {
        if has_accessible_edge(space, goal) {
            return Some(first);
        }
        if hops >= 3 {
            continue;
        }
        let max_next_dist = 3 - hops;
        let static_out = index.out_neighbors.get(&space).map_or(&[][..], Vec::as_slice);
        let dynamic_out = if overlay.is_empty() {
            &[][..]
        } else {
            overlay.out_neighbors.get(&space).map_or(&[][..], Vec::as_slice)
        };
        let out_len = static_out.len() + dynamic_out.len();
        if out_len == 0 {
            continue;
        }
        let cand_count = if max_next_dist == 1 {
            goal_dists.dist1.len()
        } else {
            goal_dists.dist1.len() + goal_dists.dist2.len()
        };
        if out_len <= cand_count {
            for &next in static_out.iter().chain(dynamic_out.iter()) {
                if next == goal || seen.contains(&next) || !goal_dists.within(next, max_next_dist) {
                    continue;
                }
                if has_accessible_edge(space, next) && seen.insert(next) {
                    queue.push_back((next, first, hops + 1));
                }
            }
        } else {
            let iter = goal_dists
                .dist1
                .iter()
                .chain(if max_next_dist >= 2 {
                    goal_dists.dist2.iter()
                } else {
                    [].iter()
                });
            for &next in iter {
                if seen.contains(&next) {
                    continue;
                }
                if has_accessible_edge(space, next) && seen.insert(next) {
                    queue.push_back((next, first, hops + 1));
                }
            }
        }
    }
    None
}

fn apply_selected_package_portal(
    game: &fnv_game::Game<'_>,
    npc: &mut OblivionNpcAiState,
    cross: Option<AccessiblePortal>,
) {
    if npc.cross_cell_door_ref.is_some() && npc.cross_cell_door_ref != cross.map(|p| p.door_ref) {
        reset_portal_route(npc);
    }
    npc.cross_cell_door_pos = cross.map(|edge| edge.from_pos);
    npc.cross_cell_dest = cross.map(|edge| (edge.dest_cell, edge.to_pos));
    npc.cross_cell_door_ref = cross.map(|edge| edge.door_ref);
    npc.target_in_current_world = cross.is_none()
        && npc.package_target_cell.is_some_and(|target| {
            let here = cell_space(game, npc.cell_id);
            matches!(here, fnv_nav::Space::World(_)) && here == cell_space(game, target)
        });
}

pub fn select_package_portal(
    game: &fnv_game::Game<'_>,
    npc: &mut OblivionNpcAiState,
    portals: &[AccessiblePortal],
) {
    if !game.is_oblivion() {
        return;
    }
    let cross = first_portal(game, npc, portals);
    apply_selected_package_portal(game, npc, cross);
}

fn checked_portal(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    from_cell: u32,
    door_ref: FormId,
    phys: &mut nvf_play::phys::PhysState,
    space: fnv_nav::Space,
) -> Option<AccessiblePortal> {
    if game.cant_open_doors(actor) || portal_locked(game, actor, door_ref) {
        return None;
    }
    portal_geometry(game, from_cell, door_ref, phys, space)
}

fn portal_geometry(
    game: &fnv_game::Game<'_>,
    from_cell: u32,
    door_ref: FormId,
    phys: &mut nvf_play::phys::PhysState,
    space: fnv_nav::Space,
) -> Option<AccessiblePortal> {
    let persistent = persistent_cell(game, space);
    let live = |c: FormId| game.loaded_cells.contains(&c) || Some(c) == persistent;
    let source = game.world.placed.get(door_ref)?;
    let source_cell = game.cell_of(door_ref)?;
    if cell_space(game, from_cell) != space || !live(FormId(from_cell)) || !live(source_cell) {
        return None;
    }
    let dest_cell = exit_cell(game, door_ref, space)?;
    // [design] Share persistent exits across the exterior only for a change
    // of space. A local link's opposite end is not another outbound exit.
    if source_cell.0 != from_cell {
        let shared = Some(source_cell) == persistent
            || source.in_persistent_group
            || source.flags & fnv_sim::refs::FLAG_PERSISTENT != 0;
        if !shared || cell_space(game, dest_cell) == space {
            return None;
        }
    }
    let tp = source.teleport?;
    let dest = game.world.placed.get(tp.door)?;
    // [design] A reciprocal landing describes feet. A model pivot without
    // a reciprocal landing may be overhead. Never snap a landing down a story.
    let reverse = dest.teleport.filter(|reverse| reverse.door == door_ref);
    let (approach, down) = reverse.map_or_else(
        || (game.world.peek(door_ref).map_or(source.pos, |s| s.pos), 256.),
        |reverse| (reverse.pos, 32.),
    );
    // [design] Only loaded geometry can validate a landing. Else retain the authored XTEL.
    let landing_loaded = cell_space(game, dest_cell) == space && live(FormId(dest_cell));
    let pivot = reverse.is_none().then_some(door_ref.0);
    Some(AccessiblePortal {
        pivot_approach: reverse.is_none(),
        landing_loaded,
        door_ref,
        from_pos: portal_floor(phys, approach, down, pivot.as_slice())?,
        dest_cell,
        to_pos: if landing_loaded { portal_floor(phys, tp.pos, 32., &[])? } else { tp.pos },
    })
}

pub fn collect_accessible_load_doors(
    game: &fnv_game::Game<'_>,
    actor: FormId,
    from_cell: u32,
    phys: &mut nvf_play::phys::PhysState,
    space: fnv_nav::Space,
) -> Vec<AccessiblePortal> {
    if !game.is_oblivion() || game.cant_open_doors(actor) {
        return Vec::new();
    }
    let mut portals = load_door_geometry(game, from_cell, phys, space);
    portals.retain(|p| !portal_locked(game, actor, p.door_ref));
    portals
}

fn portal_floor_cached(
    phys: &mut nvf_play::phys::PhysState,
    at: [f32; 3],
    down: f32,
    exclude: &[u32],
    cache: &mut PortalFloorCache,
) -> Option<[f32; 3]> {
    if !at.iter().all(|v| v.is_finite()) {
        return None;
    }
    let key = (
        exclude.first().copied().unwrap_or(0),
        [at[0].to_bits(), at[1].to_bits(), at[2].to_bits()],
        down.to_bits(),
    );
    if let Some(&hit) = cache.get(&key) {
        return hit;
    }
    let hit = portal_floor(phys, at, down, exclude);
    cache.insert(key, hit);
    hit
}

fn load_door_geometry_cached(
    game: &fnv_game::Game<'_>,
    from_cell: u32,
    phys: &mut nvf_play::phys::PhysState,
    space: fnv_nav::Space,
    index: Option<&SpacePortalIndex>,
    geom_cache: &mut std::collections::HashMap<FormId, Option<(FormId, bool, AccessiblePortal)>>,
    floor_cache: &mut PortalFloorCache,
) -> Vec<AccessiblePortal> {
    let persistent = persistent_cell(game, space);
    let live = |c: FormId| game.loaded_cells.contains(&c) || Some(c) == persistent;
    if cell_space(game, from_cell) != space || !live(FormId(from_cell)) {
        return Vec::new();
    }
    let cells = std::iter::once(FormId(from_cell))
        .chain(persistent.filter(|id| id.0 != from_cell))
        .chain(game.loaded_cells.iter().copied().filter(|&id| {
            id.0 != from_cell && Some(id) != persistent && cell_space(game, id.0) == space
        }));
    let mut out = Vec::new();
    for cell_id in cells {
        let door_refs: &[FormId] = if let Some(idx) = index {
            idx.by_cell_doors.get(&cell_id).map_or(&[], Vec::as_slice)
        } else {
            game.world.placed.teleport_refs.get(&cell_id).map_or(&[], Vec::as_slice)
        };
        for &door in door_refs {
            let cached = *geom_cache.entry(door).or_insert_with(|| {
                let source = game.world.placed.get(door)?;
                let source_cell = game.cell_of(door)?;
                if !live(source_cell) {
                    return None;
                }
                let dest_cell = exit_cell(game, door, space)?;
                let shared = (Some(source_cell) == persistent
                    || source.in_persistent_group
                    || source.flags & fnv_sim::refs::FLAG_PERSISTENT != 0)
                    && cell_space(game, dest_cell) != space;
                let tp = source.teleport?;
                let dest = game.world.placed.get(tp.door)?;
                let reverse = dest.teleport.filter(|reverse| reverse.door == door);
                let (approach, down) = reverse.map_or_else(
                    || (game.world.peek(door).map_or(source.pos, |s| s.pos), 256.),
                    |reverse| (reverse.pos, 32.),
                );
                let landing_loaded = cell_space(game, dest_cell) == space && live(FormId(dest_cell));
                let pivot = reverse.is_none().then_some(door.0);
                let portal = AccessiblePortal {
                    pivot_approach: reverse.is_none(),
                    landing_loaded,
                    door_ref: door,
                    from_pos: portal_floor_cached(phys, approach, down, pivot.as_slice(), floor_cache)?,
                    dest_cell,
                    to_pos: if landing_loaded {
                        portal_floor_cached(phys, tp.pos, 32., &[], floor_cache)?
                    } else {
                        tp.pos
                    },
                };
                Some((source_cell, shared, portal))
            });
            if let Some((source_cell, shared, portal)) = cached {
                if source_cell.0 == from_cell || shared {
                    out.push(portal);
                }
            }
        }
    }
    out.sort_by_key(|p| p.door_ref);
    out
}

fn load_door_geometry(
    game: &fnv_game::Game<'_>,
    from_cell: u32,
    phys: &mut nvf_play::phys::PhysState,
    space: fnv_nav::Space,
) -> Vec<AccessiblePortal> {
    let mut cache = std::collections::HashMap::new();
    let mut floor_cache = std::collections::HashMap::new();
    load_door_geometry_cached(game, from_cell, phys, space, None, &mut cache, &mut floor_cache)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PortalHistory {
    reverse: FormId,
    package: Option<FormId>,
    goal: Option<[f32; 3]>,
}
/// Shortest hold (seconds) on the door an actor arrived by after a crossing [design].
pub const PORTAL_REVERSE_DWELL_SECS: f32 = 6.0;
/// Longest hold, reached after repeated immediate reversals [design].
pub const PORTAL_REVERSE_DWELL_MAX_SECS: f32 = 96.0;

/// Remember the crossing about to be committed through the door whose far side is `reverse`:
/// a crossing that goes straight back through the door the last one arrived by doubles the
/// hold on that door, anything else restarts it. Call before `portal_history` is replaced.
pub fn note_portal_crossing(npc: &mut OblivionNpcAiState, door: FormId, reverse: FormId) {
    let reversal = npc.portal_history.is_some_and(|last| last.reverse == door);
    npc.reversal_streak = if reversal { npc.reversal_streak.saturating_add(1).min(8) } else { 0 };
    let dwell = PORTAL_REVERSE_DWELL_SECS * f32::from(1u16 << npc.reversal_streak);
    npc.reverse_door_dwell = dwell.min(PORTAL_REVERSE_DWELL_MAX_SECS);
    let _ = reverse;
}

fn reverse_for_same_goal(npc: &OblivionNpcAiState, door: FormId) -> bool {
    // The door just arrived by is not taken back inside the dwell, even when the package
    // or its goal read differently on this side (a goal re-resolved to the next door, a
    // package choice that differs between the two cells): that was a ping-pong every 1-2 s.
    if npc.reverse_door_dwell > 0.0 && npc.portal_history.is_some_and(|last| last.reverse == door) {
        return true;
    }
    npc.portal_history.is_some_and(|last| {
        last.reverse == door
            && last.package == npc.authoritative_package_id
            && match (last.goal, npc.package_target_pos) {
                (Some(a), Some(b)) => Vec3::from(a).distance(b.into()) <= WAYPOINT_ARRIVAL_RADIUS,
                _ => true,
            }
    })
}
pub fn reset_portal_route(npc: &mut OblivionNpcAiState) {
    npc.path_waypoints.clear();
    npc.waypoint_idx = 0;
    npc.same_cell_door = None;
    npc.active_drop = None;
    npc.airborne_recovery_active = false;
    npc.planned_drops.clear();
    npc.combat_route_active = false;
    npc.target_in_current_world = false;
    npc.cross_cell_door_ref = None;
    npc.cross_cell_dest = None;
    npc.cross_cell_door_pos = None;
    npc.combat_repath_cooldown = 0.;
    npc.failed_replan_cooldown = 0.;
    npc.failed_replan_key = None;
    npc.tentative_arrival = None;
    npc.interaction_recovery_active = false;
    npc.rejected_interaction_stands.clear();
}
fn portal_reachable(
    npc: &OblivionNpcAiState,
    portal: AccessiblePortal,
    phys: &mut nvf_play::phys::PhysState,
) -> bool {
    let from = npc.pos;
    let to = portal.from_pos;
    let params = nvf_play::phys::npc_params(phys.actor_heights.get(&npc.form_id.0).copied());
    let r = phys
        .actor_block_radii
        .get(&npc.form_id.0)
        .copied()
        .unwrap_or(params.radius);
    let h = params.height.max(2. * r);
    let lift = params.stair_step_height.max(params.step_height);
    let pivot = portal.pivot_approach.then_some(portal.door_ref.0);
    let exclude = pivot.as_slice();
    !npc.last_step_rejected
        && !npc.is_dead
        && !reverse_for_same_goal(npc, portal.door_ref)
        && (from[0] - to[0]).hypot(from[1] - to[1]) <= WAYPOINT_ARRIVAL_RADIUS * 1.5
        && (from[2] - to[2]).abs() <= lift
        && floor_clear_excluding(phys, from, to, lift, exclude)
        && capsule_clear_with_exclude(phys, from, to, r, h, exclude)
        && crate::steering::portal_landing_clear(phys, to, r, h, lift, exclude)
        && (!portal.landing_loaded
            || crate::steering::portal_landing_clear(phys, portal.to_pos, r, h, lift, &[]))
}

/// Resolves an authorized, unlocked/keyed/owned, script-permitted exit door out of an
/// unspawned Player-targeted `Escort` leader's unloaded cell directly into `active_space`
/// when the player is waiting within live `leash` of the door's landing. All candidate
/// discovery and distance/lock checks are 100% pure; `OnActivate` scripts run ONLY on the
/// selected best reachable crossing, with post-script revalidation of live escort
/// eligibility and door authority [design].
pub fn find_unspawned_escort_exit_to_target(
    game: &mut fnv_game::Game<'_>,
    npc: &OblivionNpcAiState,
    active_space: fnv_nav::Space,
    target_pos: [f32; 3],
    leash: f32,
) -> Option<(FormId, u32, [f32; 3])> {
    if npc.is_dead
        || npc.unconscious_timer > 0.0
        || npc.cell_id == 0
        || !leash.is_finite()
        || leash <= 0.0
        || !target_pos.iter().all(|v| v.is_finite())
        || game.cant_open_doors(npc.form_id)
    {
        return None;
    }
    let live_leash = game.oblivion_live_escort_player_leash(npc.form_id)?;
    let effective_leash = leash.min(live_leash);
    let from_cell = game.cell_of(npc.form_id).map_or(npc.cell_id, |c| c.0);
    if from_cell == 0 {
        return None;
    }
    let from_space = cell_space(game, from_cell);
    if from_space == active_space {
        return None;
    }
    let actor_pos = game
        .world
        .peek(npc.form_id)
        .map(|s| s.pos)
        .or_else(|| game.world.placed.get(npc.form_id).map(|p| p.pos))
        .unwrap_or(npc.pos);
    let _ = game.world.inventory_mut(npc.form_id);
    let scope = match from_space {
        fnv_nav::Space::Interior(id) | fnv_nav::Space::World(id) => FormId(id),
    };
    let mut doors: Vec<FormId> = if let Some(indexed) = game.world.placed.indexed_teleport_refs() {
        indexed.get(&scope).cloned().unwrap_or_default()
    } else {
        game.world
            .placed
            .iter()
            .filter_map(|(&id, r)| {
                r.teleport?;
                let c = game.cell_of(id)?;
                (cell_space(game, c.0) == from_space).then_some(id)
            })
            .collect()
    };
    for (id, st) in game.world.changed() {
        if !st.deleted()
            && game.world.placed.get(id).is_some_and(|r| r.teleport.is_some())
            && st.cell.is_some_and(|c| cell_space(game, c.0) == from_space)
            && !doors.contains(&id)
        {
            doors.push(id);
        }
    }
    let pre_player_pose = game.world.peek(FormId::PLAYER_REF).map(|s| (s.cell, s.pos));
    let live_door_pivot =
        |game: &fnv_game::Game<'_>, door: FormId, tp_door: FormId| -> Option<[f32; 3]> {
            game.world
                .placed
                .get(tp_door)
                .and_then(|p| p.teleport.filter(|rev| rev.door == door).map(|rev| rev.pos))
                .or_else(|| {
                    game.world
                        .peek(door)
                        .map(|s| s.pos)
                        .or_else(|| game.world.placed.get(door).map(|p| p.pos))
                })
                .filter(|p| p.iter().all(|v| v.is_finite()))
        };
    let actor_moved_by_script = |game: &fnv_game::Game<'_>| -> bool {
        let Some(live_cell) = game.cell_of(npc.form_id).map(|c| c.0) else {
            return true;
        };
        let Some(live_pos) = game
            .world
            .peek(npc.form_id)
            .map(|s| s.pos)
            .or_else(|| game.world.placed.get(npc.form_id).map(|p| p.pos))
        else {
            return true;
        };
        let dist = (live_pos[0] - actor_pos[0])
            .hypot(live_pos[1] - actor_pos[1])
            .hypot(live_pos[2] - actor_pos[2]);
        live_cell != from_cell || !dist.is_finite() || dist > 1e-3
    };
    struct UnspawnedEscortDoor {
        score: f32,
        scripted: bool,
        door: FormId,
        dest_cell: u32,
        dest_pos: [f32; 3],
        tp_door: FormId,
    }
    // Pass 1 (100% pure): collect and rank every purely eligible candidate door before
    // running any `OnActivate` script.
    let mut candidates: Vec<UnspawnedEscortDoor> = Vec::new();
    for door in doors {
        if reverse_for_same_goal(npc, door) {
            continue;
        }
        let Some(dest_cell) = accessible_exit(game, npc.form_id, door, from_space) else {
            continue;
        };
        if cell_space(game, dest_cell) != active_space {
            continue;
        }
        let Some(tp) = game.world.placed.get(door).and_then(|r| r.teleport) else {
            continue;
        };
        if game.parent_activate_only(tp.door) {
            continue;
        }
        let landing_dist = (tp.pos[0] - target_pos[0])
            .hypot(tp.pos[1] - target_pos[1])
            .hypot(tp.pos[2] - target_pos[2]);
        if !landing_dist.is_finite() || landing_dist > effective_leash {
            continue;
        }
        let Some(door_pos) = live_door_pivot(game, door, tp.door) else {
            continue;
        };
        let door_dist = (actor_pos[0] - door_pos[0])
            .hypot(actor_pos[1] - door_pos[1])
            .hypot(actor_pos[2] - door_pos[2]);
        if !door_dist.is_finite() || door_dist > effective_leash {
            continue;
        }
        let score = door_dist + landing_dist;
        candidates.push(UnspawnedEscortDoor {
            score,
            scripted: game.door_has_activate_block(door),
            door,
            dest_cell,
            dest_pos: tp.pos,
            tp_door: tp.door,
        });
    }
    candidates.sort_by(|a, b| {
        a.score
            .total_cmp(&b.score)
            .then(a.scripted.cmp(&b.scripted))
            .then(a.door.cmp(&b.door))
    });

    // Shared live post-script revalidation helper: re-reads live actor cell/pos (rejecting
    // any script relocation even within leash), live player cell/pos (if mutated), live
    // escort leash, live one-way door pivot, and live door authority before dispatching or
    // committing any candidate, including unscripted alternate exits (`H2a` + `H2b` + `H3`).
    let revalidate_live = |game: &mut fnv_game::Game<'_>,
                           cand: &UnspawnedEscortDoor|
     -> Option<(FormId, u32, [f32; 3])> {
        if actor_moved_by_script(game) {
            return None;
        }
        let post_leash = game.oblivion_live_escort_player_leash(npc.form_id)?;
        let post_limit = leash.min(post_leash);
        if game.cant_open_doors(npc.form_id) {
            return None;
        }
        let live_cell = game.cell_of(npc.form_id)?.0;
        if cell_space(game, live_cell) != from_space {
            return None;
        }
        let live_actor_pos = game
            .world
            .peek(npc.form_id)
            .map(|s| s.pos)
            .or_else(|| game.world.placed.get(npc.form_id).map(|p| p.pos))?;
        if !live_actor_pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        let post_player_pose = game.world.peek(FormId::PLAYER_REF).map(|s| (s.cell, s.pos));
        let live_target_pos = if post_player_pose != pre_player_pose {
            let (p_cell, p_pos) = post_player_pose?;
            if cell_space(game, p_cell?.0) != active_space {
                return None;
            }
            p_pos
        } else {
            target_pos
        };
        if !live_target_pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        let live_dest_cell = accessible_exit(game, npc.form_id, cand.door, from_space)?;
        if live_dest_cell != cand.dest_cell || cell_space(game, live_dest_cell) != active_space {
            return None;
        }
        let tp = game.world.placed.get(cand.door).and_then(|r| r.teleport)?;
        if tp.door != cand.tp_door || game.parent_activate_only(tp.door) {
            return None;
        }
        let live_door_pos = live_door_pivot(game, cand.door, tp.door)?;
        let live_door_dist = (live_actor_pos[0] - live_door_pos[0])
            .hypot(live_actor_pos[1] - live_door_pos[1])
            .hypot(live_actor_pos[2] - live_door_pos[2]);
        let live_landing_dist = (tp.pos[0] - live_target_pos[0])
            .hypot(tp.pos[1] - live_target_pos[1])
            .hypot(tp.pos[2] - live_target_pos[2]);
        if !live_door_dist.is_finite()
            || live_door_dist > post_limit
            || !live_landing_dist.is_finite()
            || live_landing_dist > post_limit
        {
            return None;
        }
        Some((cand.door, live_dest_cell, tp.pos))
    };

    // Pass 2: evaluate `OnActivate` strictly on the selected best candidate, revalidating
    // every remaining candidate (including unscripted alternates) and live positions after
    // any script executes.
    let mut any_script_ran = false;
    for cand in candidates {
        if any_script_ran {
            let Some(validated) = revalidate_live(game, &cand) else {
                continue;
            };
            if !game.door_has_activate_block(cand.door) {
                return Some(validated);
            }
        }
        if game.door_has_activate_block(cand.door) {
            any_script_ran = true;
            let allowed = matches!(
                game.npc_door(npc.form_id, cand.door),
                fnv_game::npc_doors::DoorAnswer::NoBlock | fnv_game::npc_doors::DoorAnswer::Let
            );
            // H2b: if ANY script (permitted or refusing) moved the actor's cell or position,
            // abort immediately and preserve the script's placement instead of overwriting
            // it or trying another exit.
            if actor_moved_by_script(game) {
                return None;
            }
            if !allowed {
                game.oblivion_live_escort_player_leash(npc.form_id)?;
                continue;
            }
            return revalidate_live(game, &cand);
        }
        return Some((cand.door, cand.dest_cell, cand.dest_pos));
    }
    None
}

/// Atomically commits an unspawned `Escort` leader across an authorized, unlocked exit
/// door into `active_space` when its escorted target is waiting within `leash` of the
/// door's landing. Updates both authoritative `Game::world` and `OblivionNpcAiState`
/// identically to [`confirm_portal_transition`] [design].
pub fn advance_unspawned_escort_through_exit(
    game: &mut fnv_game::Game<'_>,
    npc: &mut OblivionNpcAiState,
    active_space: fnv_nav::Space,
    target_pos: [f32; 3],
    leash: f32,
) -> Option<(FormId, u32, [f32; 3])> {
    let (door, dest_cell, dest_pos) =
        find_unspawned_escort_exit_to_target(game, npc, active_space, target_pos, leash)?;
    let reverse = game
        .world
        .placed
        .get(door)
        .and_then(|r| r.teleport)
        .map(|tp| tp.door)?;
    let actor = npc.form_id;
    let Ok(sim) = game.world.get(actor) else {
        return None;
    };
    sim.cell = Some(FormId(dest_cell));
    sim.pos = dest_pos;
    game.moved.insert(actor);
    game.teleported.insert(actor);
    note_portal_crossing(npc, door, reverse);
    npc.portal_history = Some(PortalHistory {
        reverse,
        package: npc.authoritative_package_id,
        goal: npc.package_target_pos,
    });
    npc.cell_id = dest_cell;
    npc.space = Some(active_space);
    npc.pos = dest_pos;
    npc.last_imported_sim_pose = Some((dest_cell, Some(active_space), dest_pos));
    npc.rigless_pose_pending_handoff = false;
    npc.verified_vertical_pose = true;
    npc.blocked_edges.clear();
    reset_portal_route(npc);
    npc.same_cell_door_cooldown = 1.0;
    crate::resident_schedule::arrived_in_cell(game, actor);
    Some((door, dest_cell, dest_pos))
}

/// Re-resolve the whole edge inside the host's live world binding. No
/// destination pose is installed until both the simulation and AI can commit.
pub fn confirm_portal_transition(
    game: Option<&mut fnv_game::Game<'_>>,
    phys: Option<&mut nvf_play::phys::PhysState>,
    space: Option<fnv_nav::Space>,
    npc: &mut OblivionNpcAiState,
    door: FormId,
    cell: u32,
    pos: [f32; 3],
) -> bool {
    commit_crossing(
        game,
        phys,
        space,
        npc,
        door,
        cell,
        pos,
        crate::nav::current_oblivion_nav_mode(),
    )
}

#[allow(clippy::too_many_arguments)]
fn commit_crossing(
    game: Option<&mut fnv_game::Game<'_>>,
    phys: Option<&mut nvf_play::phys::PhysState>,
    space: Option<fnv_nav::Space>,
    npc: &mut OblivionNpcAiState,
    door: FormId,
    cell: u32,
    pos: [f32; 3],
    mode: crate::nav::OblivionNavMode,
) -> bool {
    let Some((game, phys)) = game.zip(phys) else {
        return false;
    };
    let Some(space) = space else { return false };
    let actor = npc.form_id;
    if !game.present(actor)
        || game.is_dead(actor)
        || game.cell_of(actor) != Some(FormId(npc.cell_id))
    {
        return false;
    }
    let Some(portal) = checked_portal(game, actor, npc.cell_id, door, phys, space) else {
        return false;
    };
    // [design] Tolerate only sub-centimeter raycast noise. Always commit the new sample.
    if cell != portal.dest_cell
        || !pos.iter().all(|x| x.is_finite())
        || Vec3::from(pos).distance(portal.to_pos.into()) > 0.01
        || !portal_reachable(npc, portal, phys)
    {
        return false;
    }
    let Some(reverse) = game
        .world
        .placed
        .get(door)
        .and_then(|r| r.teleport)
        .map(|t| t.door)
    else {
        return false;
    };
    if mode == crate::nav::OblivionNavMode::Hybrid
        && matches!(space, fnv_nav::Space::World(_))
        && game.is_oblivion()
    {
        if npc.refused_doors.contains(&door)
            || game.refused_doors(actor).contains(&door.0)
            || game.waits(actor)
        {
            return false;
        }
        if game.door_has_activate_block(door) {
            let before = game.world.peek(actor).map(|r| (r.cell, r.pos));
            let package = game.current_package(actor);
            let answer = game.npc_door(actor, door);
            if before != game.world.peek(actor).map(|r| (r.cell, r.pos)) {
                if let Some(r) = game.world.peek(actor) {
                    npc.pos = r.pos;
                    if let Some(c) = r.cell {
                        npc.cell_id = c.0;
                        npc.space = Some(cell_space(game, c.0));
                    }
                }
                return false;
            }
            if !matches!(
                answer,
                fnv_game::npc_doors::DoorAnswer::NoBlock | fnv_game::npc_doors::DoorAnswer::Let
            ) || !game.present(actor)
                || game.is_dead(actor)
                || game.waits(actor)
                || game.current_package(actor) != package
                || checked_portal(game, actor, npc.cell_id, door, phys, space).is_none_or(|p| {
                    p.dest_cell != cell
                        || p.to_pos != portal.to_pos
                        || p.from_pos != portal.from_pos
                        || !portal_reachable(npc, p, phys)
                })
            {
                return false;
            }
        }
    }
    // Commit the space before arrival scripts or the host can interpret the
    // landing as ordinary movement across an exterior grid seam.
    let destination = cell_space(game, cell);
    let Ok(sim) = game.world.get(actor) else { return false };
    sim.cell = Some(FormId(cell));
    sim.pos = portal.to_pos;
    note_portal_crossing(npc, door, reverse);
    npc.portal_history = Some(PortalHistory {
        reverse,
        package: npc.authoritative_package_id,
        goal: npc.package_target_pos,
    });
    npc.cell_id = cell;
    npc.space = Some(destination);
    npc.pos = portal.to_pos;
    npc.verified_vertical_pose = true;
    npc.blocked_edges.clear();
    reset_portal_route(npc);
    npc.same_cell_door_cooldown = 1.;
    crate::resident_schedule::arrived_in_cell(game, actor);
    true
}

/// [design] Disable wins among conflicting linked references. Resolve the
/// final value once per node, including when a save removes the last toggle.
pub fn sync_linked_pathpoints(
    game: &fnv_game::Game<'_>,
    state: &mut OblivionAiSystemState,
) -> BTreeSet<fnv_nav::Space> {
    let mut spaces = BTreeSet::new();
    if !game.is_oblivion() {
        return spaces;
    }
    let toggles = &game.oblivion_scripts.linked_pathpoints_enabled;
    let cur_gen = state.pathgrids.generation();
    if let Some((cached_gen, cached_toggles)) = state.linked_pathpoints_cache.as_ref() {
        if *cached_gen == cur_gen && cached_toggles == toggles {
            return spaces;
        }
    }
    let gen_changed = state
        .linked_pathpoints_cache
        .as_ref()
        .is_none_or(|(g, _)| *g != cur_gen);
    if gen_changed {
        let (all_dirty, replaced_cells, mutated_cells) = state.pathgrids.take_dirty();
        if all_dirty || state.linked_pathpoints_cache.is_none() {
            state.linked_baseline.clear();
            state.linked_pathpoints_cells = state
                .pathgrids
                .iter()
                .filter_map(|(&cell, grid)| (!grid.ref_links.is_empty()).then_some(cell))
                .collect();
        } else {
            for &cell in &replaced_cells {
                state.linked_baseline.retain(|&(c, _, _), _| c != cell);
            }
            for cell in replaced_cells.into_iter().chain(mutated_cells) {
                let has_links = state
                    .pathgrids
                    .get(&cell)
                    .is_some_and(|g| !g.ref_links.is_empty());
                if has_links {
                    if !state.linked_pathpoints_cells.contains(&cell) {
                        state.linked_pathpoints_cells.push(cell);
                    }
                } else {
                    state.linked_pathpoints_cells.retain(|&c| c != cell);
                }
            }
        }
    }
    if toggles.is_empty() && state.linked_baseline.is_empty() {
        state.linked_pathpoints_cache = Some((cur_gen, toggles.clone()));
        return spaces;
    }
    let mut changed = BTreeSet::new();
    for &cell in &state.linked_pathpoints_cells {
        let Some(grid) = state.pathgrids.get_mut_for_toggle(&cell) else {
            continue;
        };
        if grid.ref_links.is_empty() {
            continue;
        }
        let mut desired = BTreeMap::<usize, Option<bool>>::new();
        for link in &grid.ref_links {
            let toggle = toggles.get(&FormId(link.reference));
            for &idx in &link.points {
                let value = desired.entry(idx as usize).or_default();
                if let Some(&enabled) = toggle {
                    *value = Some(value.unwrap_or(true) && enabled);
                }
            }
        }
        for (idx, value) in desired {
            let Some(node) = grid.points.get_mut(idx) else { continue };
            let baseline = *state
                .linked_baseline
                .entry((cell, grid.form_id, idx))
                .or_insert(node.enabled);
            let enabled = value.unwrap_or(baseline);
            if enabled != node.enabled {
                node.enabled = enabled;
                changed.insert(cell);
            }
        }
    }
    state.linked_pathpoints_cache = Some((cur_gen, toggles.clone()));
    for cell in changed {
        let space = cell_space(game, cell);
        invalidate_cell_actor_routes(state, Some(space));
        spaces.insert(space);
    }
    spaces
}

/// Reconciles the complete active runtime `PGRL` linked-pathpoint toggle map across BOTH
/// cell-local `state.pathgrids` AND the shared multi-cell `world_grids` (`PathGrids`, used
/// by Pilot and exterior NPC routing) so insert, flip, and snapshot-removal transitions stay
/// 100% consistent and invalidate affected routes in both `Interior` and `World` spaces!
pub fn sync_linked_pathpoints_with_world_grids(
    game: &fnv_game::Game<'_>,
    state: &mut OblivionAiSystemState,
    world_grids: Option<&mut fnv_nav::pathgrid::PathGrids>,
) -> BTreeSet<fnv_nav::Space> {
    let mut spaces = sync_linked_pathpoints(game, state);
    if !game.is_oblivion() {
        return spaces;
    }
    if let Some(wg) = world_grids {
        let desired: BTreeMap<u32, bool> = game
            .oblivion_scripts
            .linked_pathpoints_enabled
            .iter()
            .map(|(&k, &v)| (k.0, v))
            .collect();
        let wg_changed = wg.sync_linked_point_toggles(&desired);
        for space in wg_changed {
            invalidate_cell_actor_routes(state, Some(space));
            spaces.insert(space);
        }
    }
    spaces
}

/// Invalidates cached active actor routes and temporary blocked-edge memory for
/// actors in `space` (or all actors when `space` is `None`) after a collision/passage change.
pub fn invalidate_cell_actor_routes(
    state: &mut OblivionAiSystemState,
    space: Option<fnv_nav::Space>,
) {
    for npc in state.npcs.values_mut() {
        let affected = match space {
            Some(fnv_nav::Space::Interior(cell)) => npc.cell_id == cell,
            Some(fnv_nav::Space::World(w)) => npc.space.is_none_or(|s| s == fnv_nav::Space::World(w)),
            None => true,
        };
        if affected {
            npc.path_waypoints.clear();
            npc.waypoint_idx = 0;
            npc.blocked_edges.clear();
            npc.nav_stall_timer = 0.0;
            npc.combat_repath_cooldown = 0.0;
            npc.failed_replan_cooldown = 0.0;
            npc.failed_replan_key = None;
            npc.same_cell_door = None;
            npc.active_drop = None;
            npc.planned_drops.clear();
            npc.avoid_state.reset();
            npc.stall_tracker.reset();
        }
    }
}

fn recovering_connector(from: [f32; 3], edges: &[([f32; 3], [f32; 3], f32)]) -> bool {
    edges.iter().any(|&(a, _, ttl)| ttl > 0. && Vec3::from(a).distance(from.into()) <= 36.)
}

fn edge_matches_blocked_memory(
    a: [f32; 3],
    b: [f32; 3],
    blocked_edges: &[([f32; 3], [f32; 3], f32)],
) -> bool {
    const TOL_SQ: f32 = 36.0 * 36.0;
    let close = |p: [f32; 3], q: [f32; 3]| {
        (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2) <= TOL_SQ
    };
    blocked_edges.iter().any(|&(ba, bb, ttl)| {
        ttl > 0.0 && ((close(a, ba) && close(b, bb)) || (close(a, bb) && close(b, ba)))
    })
}

/// Drops a behind-start `w0` when `from` is already ahead of `w0` toward `w1`, `w1` is
/// floor-compatible, shares the same `SBSP` SubSpace ownership, and the direct segment
/// `from -> w1` is physically verified clear. Never drops the final waypoint.
fn trim_behind_start_waypoint(
    from: [f32; 3],
    mut waypoints: Vec<[f32; 3]>,
    phys: Option<&mut nvf_play::phys::PhysState>,
    exclude: &[u32],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Vec<[f32; 3]> {
    if waypoints.len() < 2 {
        return waypoints;
    }
    let w0 = waypoints[0];
    let w1 = waypoints[1];
    if !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, from, w1) {
        return waypoints;
    }
    let v0x = w0[0] - from[0];
    let v0y = w0[1] - from[1];
    let v1x = w1[0] - from[0];
    let v1y = w1[1] - from[1];
    let seg_x = w1[0] - w0[0];
    let seg_y = w1[1] - w0[1];
    let dot_at_from = v0x * v1x + v0y * v1y;
    let progress_along_seg = (from[0] - w0[0]) * seg_x + (from[1] - w0[1]) * seg_y;
    let d_from_w1_sq = v1x * v1x + v1y * v1y;
    let d_w0_w1_sq = seg_x * seg_x + seg_y * seg_y;
    let is_behind = dot_at_from <= 0.0 || (progress_along_seg > 0.0 && d_from_w1_sq < d_w0_w1_sq);
    if !is_behind || (w1[2] - from[2]).abs() > 64.0 {
        return waypoints;
    }
    let clear = match phys {
        Some(p) if p.world.fixed_bounds().is_some() => {
            crate::steering::los_walkable_clear(p, from, w1, exclude)
                && capsule_clear_with_exclude(p, from, w1, 22.0, 128.0, exclude)
        }
        _ => true,
    };
    if clear {
        waypoints.remove(0);
    }
    waypoints
}

/// Plans an A* route across enabled nodes of a TES4 `PGRD` pathgrid.
pub fn plan_pgrd_route(grid: &PathGrid, from: [f32; 3], to: [f32; 3]) -> Option<Vec<[f32; 3]>> {
    grid.find_path(from, to)
}

#[derive(Debug, Clone)]
pub struct RefusedStart {
    origin: [f32; 3],
    objective: [f32; 3],
    stamp: (PortalFloorCacheKey, u64),
    edge: ([f32; 3], [f32; 3], f32),
}

impl RefusedStart {
    fn current(&self, from: [f32; 3], goal: [f32; 3], stamp: (PortalFloorCacheKey, u64)) -> bool {
        self.objective == goal && self.stamp == stamp && Vec3::from(self.origin).distance(from.into()) <= 1.
    }
}

/// Test an ordinary stroke first. An existing overlap with a walkable
/// static tread can reject every horizontal direction at fraction zero.
/// In that case prove a supported stair lift, headroom and separation,
/// then sweep the very same body from the tread plane. No owner is omitted.
fn connector_step(
    phys: &mut nvf_play::phys::PhysState,
    from: [f32; 3],
    to: [f32; 3],
    (r, h): (f32, f32),
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<crate::locomotion::SweptStepOutcome> {
    use crate::locomotion::{npc_body_envelope, npc_movement_filter, step_npc_swept, verify_step_floor};
    use fnv_nav::PathGrids;
    let ordinary = step_npc_swept(phys, from, to, r, h, &[], &[]);
    let legal = |s: &crate::locomotion::SweptStepOutcome| {
        !s.blocked
            && !s.slid
            && s.moved_dist > 0.05
            && PathGrids::segment_respects_subspaces(subs, from, s.pos)
    };
    if legal(&ordinary) {
        return Some(ordinary);
    }
    let (lift, body) = npc_body_envelope(r, h);
    let dir = (Vec3::from(to) - Vec3::from(from)).truncate().try_normalize()?;
    let base = crate::locomotion::ground_feet(phys, from, 4., 8., [0.; 2], &[])?;
    if (base.point[2] - from[2]).abs() > 4. {
        return None;
    }
    let probe = Vec3::from(from) + dir.extend(0.) * (r * 0.45);
    let z = verify_step_floor(phys, from, [probe.x, probe.y], lift, &[])?;
    let rise = z - from[2];
    if rise <= 0. || rise > lift {
        return None;
    }
    let filter = npc_movement_filter(&[]);
    let q = phys.world.queries_no_hitvol();
    let up = |dz| [from[0], from[1], from[2] + dz];
    let hit = q.sweep_capsule(up(lift), [to[0], to[1], from[2] + lift], r, body, &filter)?;
    let fnv_phys::Owner::Ref {
        form_id,
        layer: fnv_phys::layers::STATIC,
        ..
    } = hit.owner
    else {
        return None;
    };
    if hit.fraction > 0.
        || hit.normal[2] < crate::locomotion::NPC_MIN_WALKABLE_NORMAL_Z
        || dir.dot(Vec3::from(hit.normal).truncate()) <= 0.
        || phys.doors.contains_key(&form_id)
        || phys.animated.contains_key(&form_id)
        || !PathGrids::segment_respects_subspaces(subs, from, up(rise))
        || q.sweep_capsule(up(h - 2. * r), up(h - 2. * r + rise), r, 2. * r, &filter)
            .is_some()
    {
        return None;
    }
    let back = q.sweep_capsule(up(lift + rise), up(lift), r, body, &filter)?;
    if back.owner != hit.owner
        || back.fraction <= 0.
        || back.normal[2] < crate::locomotion::NPC_MIN_WALKABLE_NORMAL_Z
    {
        return None;
    }
    let accepted = step_npc_swept(phys, up(rise), to, r, h, &[], &[]);
    let ground = verify_step_floor(phys, from, [to[0], to[1]], lift, &[])?;
    (legal(&accepted) && (accepted.pos[2] - ground).abs() < 1.).then_some(accepted)
}

#[allow(clippy::too_many_arguments)]
fn escape_connector(
    grid: &PathGrid,
    from: [f32; 3],
    to: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    exclude: &[u32],
    blocked: &[([f32; 3], [f32; 3], f32)],
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
    body: (f32, f32),
) -> Option<Vec<[f32; 3]>> {
    if phys.space != nvf_play::phys::cells::Space::Interior(grid.cell) || !phys.ready_at(from) {
        return None;
    }
    let origin = Vec3::from(from);
    let mut pts: Vec<_> = grid
        .points
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            p.enabled
                && grid.is_node_connected(*i)
                && origin.distance(p.pos.into()) <= 512.
                && (from[2] - p.pos[2]).abs() <= 96.
        })
        .collect();
    pts.sort_by(|a, b| {
        origin
            .distance_squared(a.1.pos.into())
            .total_cmp(&origin.distance_squared(b.1.pos.into()))
    });
    pts.truncate(12);
    if pts.is_empty() {
        return None;
    }
    let mut tried = BTreeSet::new();
    let stride = (body.0 * 0.4).min(10.);
    // First exhaust direct joins. For a bend, spend at most six
    // supported strokes per direction and one suffix search per anchor.
    for ray in 0..=16 {
        let mut at = from;
        let d = Vec2::from_angle(std::f32::consts::TAU * ray as f32 / 16.);
        for _ in 0..if ray == 0 { 1 } else { 6 } {
            if ray != 0 {
                let next = (Vec3::from(at) + d.extend(0.) * stride).to_array();
                let Some(step) = connector_step(phys, at, next, body, subs) else {
                    break;
                };
                at = step.pos;
            }
            for &(idx, p) in &pts {
                if tried.contains(&idx)
                    || edge_matches_blocked_memory(at, p.pos, blocked)
                    || !fnv_nav::PathGrids::segment_respects_subspaces(subs, at, p.pos)
                    || !crate::steering::los_walkable_clear(phys, at, p.pos, &[])
                    || !crate::steering::capsule_corridor_clear(phys, at, p.pos, body.0, body.1, &[])
                {
                    continue;
                }
                let Some(dir) = (Vec3::from(p.pos) - Vec3::from(at)).truncate().try_normalize() else {
                    continue;
                };
                if connector_step(
                    phys,
                    at,
                    (Vec3::from(at) + dir.extend(0.) * stride).into(),
                    body,
                    subs,
                )
                .is_none()
                {
                    continue;
                }
                tried.insert(idx);
                if let Some(mut route) =
                    interior_route_from_anchor(grid, from, to, phys, exclude, blocked, subs, body, Some(idx))
                {
                    if ray != 0 {
                        route.insert(0, at);
                    }
                    return Some(route);
                }
            }
        }
    }
    None
}

// [design] 3-tier lazy edge classification for `ClassicPgrd` / `Hybrid` interior routing:
// - `Clear`: full capsule corridor clear (`1.0x` cost),
// - `Tight`: centerline unblocked and core `16u` capsule corridor clear (`1.65x` soft penalty,
//   preserving narrow furniture-flanked hallways & slightly off-center doorway edges instead of
//   destructively deleting them from the graph!),
// - `Blocked`: blocked-edge memory match, solid wall/door at centerline, or void/chasm drop.
#[allow(clippy::too_many_arguments)]
fn interior_route_in_subspaces(
    grid: &PathGrid,
    from: [f32; 3],
    to: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    exclude: &[u32],
    blocked_edges: &[([f32; 3], [f32; 3], f32)],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
    body: (f32, f32),
) -> Option<Vec<[f32; 3]>> {
    interior_route_from_anchor(grid, from, to, phys, exclude, blocked_edges, subspaces, body, None)
}

#[allow(clippy::too_many_arguments)]
fn interior_route_from_anchor(
    grid: &PathGrid,
    from: [f32; 3],
    to: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    exclude: &[u32],
    blocked_edges: &[([f32; 3], [f32; 3], f32)],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
    body: (f32, f32),
    anchor: Option<usize>,
) -> Option<Vec<[f32; 3]>> {
    use std::cmp::Ordering;
    use std::collections::{BinaryHeap, HashMap};

    let n = grid.points.len();
    if n == 0 {
        return None;
    }
    let trace = ai_stall_trace_enabled();
    // A failed connector begins at the actual feet, which need not
    // correspond to a graph node. Do not immediately snap back to it,
    // even via the centre-ray fallback.
    let recovering = recovering_connector(from, blocked_edges);
    let mut reachable = |label: &str, pos: [f32; 3]| -> Option<usize> {
        let mut points: Vec<_> = grid
            .points
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.enabled
                    && !(pos == from && edge_matches_blocked_memory(from, p.pos, blocked_edges))
                    && fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(
                        subspaces, pos, p.pos,
                    )
            })
            .collect();
        // Prefer connected PGRD nodes over isolated 0-degree scraps, then nearest 3D distance.
        points.sort_unstable_by(|(ia, a), (ib, b)| {
            let ca = grid.is_node_connected(*ia);
            let cb = grid.is_node_connected(*ib);
            cb.cmp(&ca).then_with(|| {
                let dist = |p| bevy::math::Vec3::from(pos).distance_squared(p);
                dist(a.pos.into()).total_cmp(&dist(b.pos.into()))
            })
        });
        // Tier 1: clean walkable LOS to an enabled (preferring connected) node.
        if let Some((i, _)) = points
            .iter()
            .find(|(_, p)| {
                crate::steering::los_walkable_clear(phys, pos, p.pos, exclude)
                    && (!recovering || pos != from || crate::steering::capsule_corridor_clear(
                        phys, pos, p.pos, body.0, body.1, exclude,
                    ))
            })
        {
            return Some(*i);
        }
        // Tier 2 (off-grid furniture recovery): actor tucked beside a chair/bed/counter
        // where shoulder rays clip furniture, while centerline to a nearby connected
        // same-floor node is open (`!center_wall_blocked`). Still strictly rejects solid walls!
        if recovering && pos == from {
            return None;
        }
        let found = points
            .iter()
            .find(|(i, p)| {
                grid.is_node_connected(*i)
                    && (p.pos[0] - pos[0]).hypot(p.pos[1] - pos[1]) <= 512.0
                    && (p.pos[2] - pos[2]).abs() <= 96.0
                    && !crate::steering::center_wall_blocked(phys, pos, p.pos, exclude)
            })
            .map(|(i, _)| *i);
        if trace && found.is_none() {
            let nearest = points.first().map(|(i, p)| {
                let reason = crate::steering::diagnose_los_walkable_failure(phys, pos, p.pos, exclude);
                format!("nearest=#{i}@{:?} ({reason})", p.pos)
            });
            bevy::log::info!(
                "ai_stall_trace: interior_route {label}_unreachable pos=[{:.1},{:.1},{:.1}] enabled={} {:?}",
                pos[0], pos[1], pos[2], points.len(), nearest
            );
        }
        found
    };
    let start = anchor.or_else(|| reachable("from", from))?;
    let goal = reachable("to", to)?;
    if start == goal {
        return Some(vec![grid.points[start].pos]);
    }

    #[derive(Clone, Copy)]
    enum EdgeTier {
        Clear,
        Tight,
        Blocked,
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct NodeEntry {
        f_bits: u32,
        g_bits: u32,
        node: usize,
    }
    impl Ord for NodeEntry {
        fn cmp(&self, other: &Self) -> Ordering {
            other
                .f_bits
                .cmp(&self.f_bits)
                .then_with(|| other.g_bits.cmp(&self.g_bits))
                .then_with(|| other.node.cmp(&self.node))
        }
    }
    impl PartialOrd for NodeEntry {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }

    let goal_pos = bevy::math::Vec3::from(grid.points[goal].pos);
    let heuristic = |idx: usize| -> f32 {
        // Admissible lower bound under minimum 0.85x PGAG hand-placed road preference.
        bevy::math::Vec3::from(grid.points[idx].pos).distance(goal_pos) * 0.85
    };

    let mut g_score = vec![f32::INFINITY; n];
    let mut came_from = vec![usize::MAX; n];
    let mut closed = vec![false; n];
    let mut edge_cache: HashMap<(usize, usize), EdgeTier> = HashMap::new();
    let mut open = BinaryHeap::new();
    let mut blocked_count = 0usize;

    g_score[start] = 0.0;
    open.push(NodeEntry {
        f_bits: heuristic(start).max(0.0).to_bits(),
        g_bits: 0.0_f32.to_bits(),
        node: start,
    });

    while let Some(NodeEntry { node: u, .. }) = open.pop() {
        if closed[u] {
            continue;
        }
        closed[u] = true;
        if u == goal {
            let mut path_idx = Vec::new();
            let mut cur = goal;
            while cur != usize::MAX {
                path_idx.push(cur);
                if cur == start {
                    break;
                }
                cur = came_from[cur];
            }
            path_idx.reverse();
            let pts: Vec<[f32; 3]> = path_idx.into_iter().map(|i| grid.points[i].pos).collect();
            if recovering {
                // Keep the verified first corner. Trimming can put the failed
                // off-graph connector back in front of the actor.
                return Some(pts);
            }
            return Some(trim_behind_start_waypoint(
                from,
                pts,
                Some(phys),
                exclude,
                subspaces,
            ));
        }

        let pu = grid.points[u].pos;
        let base_g = g_score[u];
        let u_auto = grid.is_auto_generated(u);

        for &raw_v in &grid.adjacency[u] {
            let v = usize::from(raw_v);
            if v >= n || closed[v] || !grid.points[v].enabled {
                continue;
            }
            let pv = grid.points[v].pos;
            if anchor.is_some() && !fnv_nav::PathGrids::segment_respects_subspaces(subspaces, pu, pv) {
                continue;
            }
            let raw_dist = bevy::math::Vec3::from(pu).distance(pv.into());
            let v_auto = grid.is_auto_generated(v);
            let pgag_mult = if !u_auto && !v_auto {
                0.85
            } else if u_auto && v_auto {
                1.18
            } else {
                1.0
            };
            // Cheap lower-bound prune before running Rapier physics sweeps on this edge.
            if base_g + raw_dist * pgag_mult >= g_score[v] {
                continue;
            }
            let key = if u < v { (u, v) } else { (v, u) };
            let tier = *edge_cache.entry(key).or_insert_with(|| {
                if edge_matches_blocked_memory(pu, pv, blocked_edges) {
                    blocked_count += 1;
                    EdgeTier::Blocked
                } else if crate::steering::capsule_corridor_clear(phys, pu, pv, 22.0, 128.0, exclude) {
                    EdgeTier::Clear
                } else if !crate::steering::center_wall_blocked(phys, pu, pv, exclude)
                    && crate::steering::capsule_corridor_clear(phys, pu, pv, 16.0, 128.0, exclude)
                {
                    EdgeTier::Tight
                } else {
                    blocked_count += 1;
                    EdgeTier::Blocked
                }
            });
            let penalty = match tier {
                EdgeTier::Clear => 1.0,
                EdgeTier::Tight => 1.65,
                EdgeTier::Blocked => continue,
            };
            let next_g = base_g + raw_dist * pgag_mult * penalty;
            if next_g < g_score[v] {
                g_score[v] = next_g;
                came_from[v] = u;
                let f = (next_g + heuristic(v)).max(0.0);
                open.push(NodeEntry {
                    f_bits: f.to_bits(),
                    g_bits: next_g.max(0.0).to_bits(),
                    node: v,
                });
            }
        }
    }

    if trace {
        bevy::log::info!(
            "ai_stall_trace: interior_route no_path start=#{start}@{:?} goal=#{goal}@{:?} blocked_edges={blocked_count}",
            grid.points[start].pos, grid.points[goal].pos
        );
    }
    None
}

/// Unified interior fallback route planner searching `PGRR` walkable edges together with
/// directed accessible same-cell `XTEL` load doors and (only when `allow_falls` is `true`)
/// physics-verified one-way balcony drop-downs.
///
/// Always tries the fast-path [`interior_route`] first so ordinary connected rooms incur
/// zero extra overhead. Returns only the first leg up to the first same-cell door crossed.
#[allow(clippy::too_many_arguments)]
pub fn interior_route_with_portals(
    grid: &PathGrid,
    from: [f32; 3],
    to: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    exclude: &[u32],
    blocked_edges: &[([f32; 3], [f32; 3], f32)],
    same_cell_doors: &[AccessiblePortal],
    allow_falls: bool,
    actor_radius: f32,
    actor_height: f32,
) -> Option<PortalRoute> {
    interior_route_with_portals_in_subspaces(
        grid,
        from,
        to,
        phys,
        exclude,
        blocked_edges,
        same_cell_doors,
        allow_falls,
        actor_radius,
        actor_height,
        &[],
    )
}

pub(crate) fn verified_ledge_drop_in_subspaces(
    phys: &mut nvf_play::phys::PhysState,
    from: [f32; 3],
    to: [f32; 3],
    radius: f32,
    height: f32,
    exclude_refs: &[u32],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<([f32; 3], [f32; 3])> {
    let (a, b) = crate::steering::verified_ledge_drop(
        phys,
        from,
        to,
        radius,
        height,
        exclude_refs,
    )?;
    // Actual drop trajectory is horizontal `[a -> (b.x, b.y, a.z)]` then vertical
    // `[(b.x, b.y, a.z) -> b]` after ground snapping: validate the snap-from leg,
    // both trajectory legs, and the direct endpoint chord against isolated `SBSP` volumes.
    let corner = [b[0], b[1], a[2]];
    if !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, from, a)
        || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, a, corner)
        || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, corner, b)
        || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, a, b)
    {
        return None;
    }
    Some((a, b))
}

#[allow(clippy::too_many_arguments)]
fn interior_route_with_portals_in_subspaces(
    grid: &PathGrid,
    from: [f32; 3],
    to: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    exclude: &[u32],
    blocked_edges: &[([f32; 3], [f32; 3], f32)],
    same_cell_doors: &[AccessiblePortal],
    allow_falls: bool,
    actor_radius: f32,
    actor_height: f32,
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<PortalRoute> {
    if let Some(pts) =
        interior_route_in_subspaces(grid, from, to, phys, exclude, blocked_edges, subspaces, (actor_radius, actor_height))
    {
        return Some(PortalRoute {
            waypoints: pts,
            exit_door: None,
            drops: Vec::new(),
        });
    }
    if same_cell_doors.is_empty() && !allow_falls {
        return None;
    }

    let n = grid.points.len();
    if n == 0 {
        return None;
    }
    let nearest_reachable = |phys: &mut nvf_play::phys::PhysState, pos: [f32; 3]| -> Option<usize> {
        let mut points: Vec<_> = grid
            .points
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.enabled
                    && !(pos == from && edge_matches_blocked_memory(from, p.pos, blocked_edges))
                    && fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(
                        subspaces, pos, p.pos,
                    )
            })
            .collect();
        points.sort_unstable_by(|(_, a), (_, b)| {
            let d = |p: [f32; 3]| bevy::math::Vec3::from(pos).distance_squared(p.into());
            d(a.pos).total_cmp(&d(b.pos))
        });
        points
            .into_iter()
            .find(|(_, p)| {
                crate::steering::los_walkable_clear(phys, pos, p.pos, exclude)
                    && (pos != from || !recovering_connector(from, blocked_edges)
                        || crate::steering::capsule_corridor_clear(
                            phys, pos, p.pos, actor_radius, actor_height, exclude,
                        ))
            })
            .map(|(i, _)| i)
    };
    let mut initial_drop: Option<([f32; 3], [f32; 3])> = None;
    let start = if let Some(s) = nearest_reachable(phys, from) {
        s
    } else if allow_falls {
        // Actor sits on an ungridded elevated ledge/balcony above the floor PGRD:
        // allow a verified one-way `ALLOW_FALLS` drop directly onto a lower enabled
        // PGRD node strictly within the same `SBSP` SubSpace.
        let mut drop_cands: Vec<(usize, f32)> = grid
            .points
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                if !p.enabled
                    || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(
                        subspaces, from, p.pos,
                    )
                {
                    return None;
                }
                let hd = (p.pos[0] - from[0]).hypot(p.pos[1] - from[1]);
                let dz = p.pos[2] - from[2];
                if !hd.is_finite()
                    || !dz.is_finite()
                    || hd > crate::steering::MAX_DROP_HORIZ_DIST
                    || dz >= -crate::steering::MIN_DROP_HEIGHT
                    || dz < -crate::steering::MAX_SAFE_DROP_HEIGHT
                    || edge_matches_blocked_memory(from, p.pos, blocked_edges)
                {
                    return None;
                }
                Some((i, hd.hypot(dz)))
            })
            .collect();
        drop_cands.sort_unstable_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let (landing_node, drop_edge) = drop_cands.into_iter().find_map(|(i, _)| {
            verified_ledge_drop_in_subspaces(
                phys,
                from,
                grid.points[i].pos,
                actor_radius,
                actor_height,
                exclude,
                subspaces,
            )
            .map(|edge| (i, edge))
        })?;
        initial_drop = Some(drop_edge);
        landing_node
    } else {
        return None;
    };
    let goal = nearest_reachable(phys, to)?;
    if start == goal {
        if let Some((a, b)) = initial_drop {
            return Some(PortalRoute {
                waypoints: vec![a, b],
                exit_door: None,
                drops: vec![(a, b)],
            });
        }
        return Some(PortalRoute {
            waypoints: vec![grid.points[start].pos],
            exit_door: None,
            drops: Vec::new(),
        });
    }

    // Precompute directed same-cell `XTEL` door attachments `(entry_node, exit_node, portal_idx, extra_cost)`.
    let mut door_edges: Vec<Vec<(usize, usize, f32)>> = vec![Vec::new(); n];
    for (p_idx, portal) in same_cell_doors.iter().enumerate() {
        let Some(entry_node) = nearest_reachable(phys, portal.from_pos) else {
            continue;
        };
        let Some(exit_node) = nearest_reachable(phys, portal.to_pos) else {
            continue;
        };
        if entry_node == exit_node {
            continue;
        }
        let d_in = bevy::math::Vec3::from(grid.points[entry_node].pos).distance(portal.from_pos.into());
        let d_out = bevy::math::Vec3::from(portal.to_pos).distance(grid.points[exit_node].pos.into());
        door_edges[entry_node].push((exit_node, p_idx, d_in + 50.0 + d_out));
    }

    #[derive(Clone, Copy)]
    enum EdgeKind {
        Walk,
        Drop(([f32; 3], [f32; 3])),
        Door(usize),
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct QEntry {
        cost_bits: u32,
        node: usize,
    }
    impl Ord for QEntry {
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            other
                .cost_bits
                .cmp(&self.cost_bits)
                .then_with(|| other.node.cmp(&self.node))
        }
    }
    impl PartialOrd for QEntry {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }

    let mut dist = vec![f32::INFINITY; n];
    let mut settled = vec![false; n];
    let mut prev: Vec<Option<(usize, EdgeKind)>> = vec![None; n];
    let mut heap = std::collections::BinaryHeap::new();
    dist[start] = 0.0;
    heap.push(QEntry { cost_bits: 0.0_f32.to_bits(), node: start });

    while let Some(QEntry { node: u, .. }) = heap.pop() {
        if settled[u] {
            continue;
        }
        settled[u] = true;
        if u == goal {
            break;
        }
        let pu = grid.points[u].pos;
        let base_cost = dist[u];

        // 1. Ordinary `PGRR` walkable edges (validated lazily).
        for &raw_v in &grid.adjacency[u] {
            let v = usize::from(raw_v);
            if v >= n || settled[v] || !grid.points[v].enabled {
                continue;
            }
            let pv = grid.points[v].pos;
            let step_cost = bevy::math::Vec3::from(pu).distance(pv.into());
            let next_cost = base_cost + step_cost;
            if next_cost >= dist[v] {
                continue;
            }
            if edge_matches_blocked_memory(pu, pv, blocked_edges)
                || !crate::steering::los_walkable_clear(phys, pu, pv, exclude)
            {
                continue;
            }
            dist[v] = next_cost;
            prev[v] = Some((u, EdgeKind::Walk));
            heap.push(QEntry {
                cost_bits: next_cost.max(0.0).to_bits(),
                node: v,
            });
        }

        // 2. Directed accessible same-cell `XTEL` load door transitions.
        for &(v, p_idx, edge_cost) in &door_edges[u] {
            if settled[v] || !grid.points[v].enabled {
                continue;
            }
            let next_cost = base_cost + edge_cost;
            if next_cost < dist[v] {
                dist[v] = next_cost;
                prev[v] = Some((u, EdgeKind::Door(p_idx)));
                heap.push(QEntry {
                    cost_bits: next_cost.max(0.0).to_bits(),
                    node: v,
                });
            }
        }

        // 3. Physics-verified one-way `ALLOW_FALLS` balcony drop-downs.
        if allow_falls {
            for v in 0..n {
                if v == u || settled[v] || !grid.points[v].enabled {
                    continue;
                }
                let pv = grid.points[v].pos;
                let hd = (pv[0] - pu[0]).hypot(pv[1] - pu[1]);
                let dz = pv[2] - pu[2];
                if !hd.is_finite()
                    || !dz.is_finite()
                    || hd > crate::steering::MAX_DROP_HORIZ_DIST
                    || dz >= -crate::steering::MIN_DROP_HEIGHT
                    || dz < -crate::steering::MAX_SAFE_DROP_HEIGHT
                {
                    continue;
                }
                if !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, pu, pv) {
                    continue;
                }
                if edge_matches_blocked_memory(pu, pv, blocked_edges) { continue; }
                // Small penalty so ordinary walkable stairs/ramps are preferred over jumping down.
                let next_cost = base_cost + hd.hypot(dz) + 25.0;
                if next_cost >= dist[v] {
                    continue;
                }
                let Some(edge) = verified_ledge_drop_in_subspaces(
                    phys, pu, pv, actor_radius, actor_height, exclude, subspaces,
                ) else { continue };
                dist[v] = next_cost;
                prev[v] = Some((u, EdgeKind::Drop(edge)));
                heap.push(QEntry {
                    cost_bits: next_cost.max(0.0).to_bits(),
                    node: v,
                });
            }
        }
    }

    if !settled[goal] {
        return None;
    }

    let mut edges = Vec::new();
    let mut cur = goal;
    while cur != start {
        let (p, kind) = prev[cur]?;
        edges.push((p, cur, kind));
        cur = p;
    }
    edges.reverse();

    let mut waypoints = if let Some((a, b)) = initial_drop {
        vec![a, b]
    } else {
        vec![grid.points[start].pos]
    };
    let mut drops = if let Some(edge) = initial_drop {
        vec![edge]
    } else {
        Vec::new()
    };
    let mut exit_door = None;
    for (_, v, kind) in edges {
        match kind {
            EdgeKind::Walk => waypoints.push(grid.points[v].pos),
            EdgeKind::Drop((a, b)) => {
                *waypoints.last_mut()? = a;
                drops.push((a, b));
                waypoints.push(b);
            }
            EdgeKind::Door(p_idx) => {
                let portal = same_cell_doors[p_idx];
                if waypoints.last().is_none_or(|w| {
                    (w[0] - portal.from_pos[0]).hypot(w[1] - portal.from_pos[1]) > 8.0
                        || (w[2] - portal.from_pos[2]).abs() > 32.0
                }) {
                    waypoints.push(portal.from_pos);
                }
                exit_door = Some(portal);
                break;
            }
        }
    }
    // Never trim behind-start across a drop segment.
    let first_is_drop = waypoints.len() >= 2
        && drops.first().is_some_and(|&(df, dt)| df == waypoints[0] && dt == waypoints[1]);
    if !first_is_drop {
        waypoints = trim_behind_start_waypoint(from, waypoints, Some(phys), exclude, subspaces);
    }
    Some(PortalRoute {
        waypoints,
        exit_door,
        drops,
    })
}

/// Plans an NPC route across the shared multi-cell `PGRI`-stitched [`fnv_nav::pathgrid::PathGrids`]
/// graph while honoring `blocked_edges` without mutating the shared graph.
fn plan_world_pgrd_route(
    world_grids: &fnv_nav::pathgrid::PathGrids,
    space: fnv_nav::Space,
    from: [f32; 3],
    to: [f32; 3],
    blocked_edges: &[([f32; 3], [f32; 3], f32)],
    bounded: bool,
) -> Option<Vec<[f32; 3]>> {
    use fnv_nav::pathgrid::EdgePolicy;
    let mut params = fnv_nav::PathParams::default();
    if bounded {
        params.max_expanded = params.max_expanded.min(1024);
        params.doors = false;
    }
    let policy = |a: fnv_nav::Place, b: fnv_nav::Place| -> EdgePolicy {
        if edge_matches_blocked_memory(a.pos, b.pos, blocked_edges) {
            EdgePolicy::Block
        } else {
            EdgePolicy::Allow
        }
    };
    let start_place = fnv_nav::Place { space, pos: from };
    let goal_place = fnv_nav::Place { space, pos: to };
    let empty_nav = fnv_nav::NavGraph::default();
    let path = world_grids
        .find_path_with_policy(start_place, goal_place, &params, &empty_nav, policy)
        .or_else(|_| world_grids.local_approach_with_policy(start_place, goal_place, &params, &empty_nav, policy))
        .ok()?;
    let leg = path.legs.first()?;
    if leg.space != space || leg.points.is_empty() {
        return None;
    }
    let mut pts = leg.points.clone();
    if pts.len() > 1 {
        let d0 = (pts[0][0] - from[0]).hypot(pts[0][1] - from[1]);
        if d0 <= 4.0 && (pts[0][2] - from[2]).abs() <= 24.0 {
            pts.remove(0);
        }
    }
    (!pts.is_empty()).then_some(pts)
}

/// Like [`plan_world_pgrd_route`], for a loaded ungridded interior (`grid == None` with live
/// physics bounds): enforces full actor-width swept capsule clearance (`los_walkable_clear`)
/// on both graph edges during search AND every generated first-leg segment (including
/// synthetic `XTEL` virtual-anchor start/goal snaps), so a virtual exit can never route
/// straight back through a blocked corridor while genuinely clear detours remain usable.
fn plan_world_pgrd_route_in_loaded_interior(
    world_grids: &fnv_nav::pathgrid::PathGrids,
    space: fnv_nav::Space,
    from: [f32; 3],
    to: [f32; 3],
    blocked_edges: &[([f32; 3], [f32; 3], f32)],
    phys: &mut nvf_play::phys::PhysState,
    exclude_refs: &[u32],
) -> Option<Vec<[f32; 3]>> {
    use fnv_nav::pathgrid::EdgePolicy;
    let params = fnv_nav::PathParams::default();
    let phys_cell = std::cell::RefCell::new(phys);
    let policy = |a: fnv_nav::Place, b: fnv_nav::Place| -> EdgePolicy {
        if edge_matches_blocked_memory(a.pos, b.pos, blocked_edges) {
            return EdgePolicy::Block;
        }
        let mut p = phys_cell.borrow_mut();
        if crate::steering::los_walkable_clear(&mut p, a.pos, b.pos, exclude_refs) {
            EdgePolicy::Allow
        } else {
            EdgePolicy::Block
        }
    };
    let start_place = fnv_nav::Place { space, pos: from };
    let goal_place = fnv_nav::Place { space, pos: to };
    let empty_nav = fnv_nav::NavGraph::default();
    let path = world_grids
        .find_path_with_policy(start_place, goal_place, &params, &empty_nav, policy)
        .or_else(|_| {
            world_grids.local_approach_with_policy(
                start_place,
                goal_place,
                &params,
                &empty_nav,
                policy,
            )
        })
        .ok()?;
    let leg = path.legs.first()?;
    if leg.space != space || leg.points.is_empty() {
        return None;
    }
    let mut pts = leg.points.clone();
    if pts.len() > 1 {
        let d0 = (pts[0][0] - from[0]).hypot(pts[0][1] - from[1]);
        if d0 <= 4.0 && (pts[0][2] - from[2]).abs() <= 24.0 {
            pts.remove(0);
        }
    }
    if pts.is_empty() {
        return None;
    }
    let mut p = phys_cell.borrow_mut();
    let mut prev = from;
    for &wp in &pts {
        if edge_matches_blocked_memory(prev, wp, blocked_edges)
            || !crate::steering::los_walkable_clear(&mut p, prev, wp, exclude_refs)
        {
            return None;
        }
        prev = wp;
    }
    Some(pts)
}

/// Plans an NPC route in `cell_id`/`space` using the selected [`crate::nav::OblivionNavMode`].
///
/// Returns `(waypoints, route_source_tag)` where `route_source_tag` is `"classic_pgrd"`,
/// `"hybrid"`, or `"runtime_navmesh"` for live telemetry and tests.
#[allow(clippy::too_many_arguments)]
pub fn plan_npc_route_with_mode(
    mode: crate::nav::OblivionNavMode,
    grid: Option<&PathGrid>,
    space: fnv_nav::Space,
    from: [f32; 3],
    to: [f32; 3],
    phys: Option<&mut nvf_play::phys::PhysState>,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
) -> (Option<Vec<[f32; 3]>>, &'static str) {
    let (route, src, _) = plan_npc_route_with_memory(
        mode,
        grid,
        None,
        space,
        from,
        to,
        phys,
        nav_cache,
        exclude_refs,
        &[],
        &[],
        false,
        22.0,
        128.0,
        &[],
    );
    (route.map(|r| r.waypoints), src)
}

#[allow(clippy::too_many_arguments)]
fn plan_npc_route_with_memory(
    mode: crate::nav::OblivionNavMode,
    grid: Option<&PathGrid>,
    world_grids: Option<&fnv_nav::pathgrid::PathGrids>,
    space: fnv_nav::Space,
    from: [f32; 3],
    to: [f32; 3],
    phys: Option<&mut nvf_play::phys::PhysState>,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
    blocked_edges: &[([f32; 3], [f32; 3], f32)],
    same_cell_doors: &[AccessiblePortal],
    allow_falls: bool,
    actor_radius: f32,
    actor_height: f32,
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> (Option<PortalRoute>, &'static str, bool) {
    use crate::nav::OblivionNavMode;
    let plain = |waypoints: Vec<[f32; 3]>| PortalRoute {
        waypoints,
        exit_door: None,
        drops: Vec::new(),
    };
    let same_sub = fnv_nav::pathgrid::PathGrids::same_subspace(subspaces, from, to);
    let direct_sub_ok =
        fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, from, to);
    let world_route = || {
        let bounded = mode == OblivionNavMode::Hybrid && matches!(space, fnv_nav::Space::World(_));
        world_grids.and_then(|wg| plan_world_pgrd_route(wg, space, from, to, blocked_edges, bounded))
    };
    let exterior_or_fallback_pgrd = |g: Option<&PathGrid>| -> Option<Vec<[f32; 3]>> {
        if matches!(space, fnv_nav::Space::World(_)) {
            if let Some(pts) = world_route() {
                return Some(pts);
            }
        }
        if subspaces.is_empty() {
            g.and_then(|single| plan_pgrd_route(single, from, to)).or_else(world_route)
        } else {
            world_route()
        }
    };
    match mode {
        OblivionNavMode::ClassicPgrd => {
            let planned = match (space, phys) {
                (fnv_nav::Space::Interior(_), Some(p)) if p.world.fixed_bounds().is_some() => {
                    if let Some(g) = grid {
                        if direct_sub_ok
                            && bevy::math::Vec3::from(from).distance(to.into()) <= 220.0
                            && !edge_matches_blocked_memory(from, to, blocked_edges)
                            && crate::steering::los_walkable_clear(p, from, to, exclude_refs)
                        {
                            Some(plain(vec![to]))
                        } else {
                            interior_route_with_portals_in_subspaces(
                                g,
                                from,
                                to,
                                p,
                                exclude_refs,
                                blocked_edges,
                                same_cell_doors,
                                allow_falls,
                                actor_radius,
                                actor_height,
                                subspaces,
                            )
                        }
                    } else if direct_sub_ok
                        && !edge_matches_blocked_memory(from, to, blocked_edges)
                        && crate::steering::los_walkable_clear(p, from, to, exclude_refs)
                    {
                        // PGRD-less interior fallback (`213` Oblivion interiors carry no PGRD):
                        // require full actor-width step-lifted capsule LOS and walkable floor.
                        Some(plain(vec![to]))
                    } else {
                        world_grids
                            .and_then(|wg| {
                                plan_world_pgrd_route_in_loaded_interior(
                                    wg,
                                    space,
                                    from,
                                    to,
                                    blocked_edges,
                                    p,
                                    exclude_refs,
                                )
                            })
                            .map(plain)
                    }
                }
                _ => exterior_or_fallback_pgrd(grid).map(plain),
            };
            (planned, "classic_pgrd", false)
        }
        OblivionNavMode::Hybrid => {
            let Some(phys) = phys else {
                let path = exterior_or_fallback_pgrd(grid).filter(|pts| {
                    !matches!(space, fnv_nav::Space::World(_))
                        || crate::steering::verified_exterior_links(
                            None, from, pts, to, exclude_refs, subspaces, world_grids.map(|g| (g, space)),
                        )
                });
                return (path.map(plain), "hybrid", false);
            };
            let has_phys = phys.world.fixed_bounds().is_some();
            if has_phys && matches!(space, fnv_nav::Space::Interior(_)) {
                if let Some(path) = grid.filter(|_| recovering_connector(from, blocked_edges))
                    .and_then(|g| escape_connector(g, from, to, phys, exclude_refs, blocked_edges, subspaces, (actor_radius, actor_height)))
                {
                    return (Some(plain(path)), "hybrid_escape", false);
                }
                // Validate adjacent PGRD edges against live interior collision first so
                // closed walls/doors are never traversed blindly in Hybrid mode.
                if let Some(pts) = grid.and_then(|g| {
                    interior_route_in_subspaces(
                        g,
                        from,
                        to,
                        phys,
                        exclude_refs,
                        blocked_edges,
                        subspaces,
                        (actor_radius, actor_height),
                    )
                }) {
                    if recovering_connector(from, blocked_edges) {
                        return (Some(plain(pts)), "hybrid", false);
                    }
                    let smoothed = crate::steering::shortcut_waypoints_in_subspaces(
                        phys,
                        &pts,
                        exclude_refs,
                        subspaces,
                    );
                    let trimmed =
                        trim_behind_start_waypoint(from, smoothed, Some(phys), exclude_refs, subspaces);
                    return (Some(plain(trimmed)), "hybrid", false);
                }
                if !same_cell_doors.is_empty() || allow_falls {
                    if let Some(pr) = grid.and_then(|g| {
                        interior_route_with_portals_in_subspaces(
                            g,
                            from,
                            to,
                            phys,
                            exclude_refs,
                            blocked_edges,
                            same_cell_doors,
                            allow_falls,
                            actor_radius,
                            actor_height,
                            subspaces,
                        )
                    }) {
                        return (Some(pr), "hybrid", false);
                    }
                }
            } else if let Some(pts) = exterior_or_fallback_pgrd(grid) {
                let valid = |phys: &mut _, points: &[_]| {
                    !matches!(space, fnv_nav::Space::World(_))
                        || crate::steering::verified_exterior_links(
                            Some(phys), from, points, to, exclude_refs, subspaces,
                            world_grids.map(|g| (g, space)),
                        )
                };
                if has_phys {
                    let s = crate::steering::shortcut_waypoints_in_subspaces(
                        phys, &pts, exclude_refs, subspaces,
                    );
                    let smoothed = trim_behind_start_waypoint(from, s, Some(phys), exclude_refs, subspaces);
                    if valid(phys, &smoothed) {
                        return (Some(plain(smoothed)), "hybrid", false);
                    }
                }
                // Smoothing can discard the intermediate nodes proving a grade.
                if valid(phys, &pts) {
                    return (Some(plain(pts)), "hybrid", false);
                }
                // A rejected partial route may still have a verified local
                // mesh detour within the normal exterior planning horizon.
            }
            let horiz = (to[0] - from[0]).hypot(to[1] - from[1]);
            let allow_local_phys = matches!(space, fnv_nav::Space::Interior(_))
                || horiz <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE;
            if has_phys && allow_local_phys && same_sub {
                // Off-grid or blocked-PGRD local bridge: verified direct walkable LOS or RuntimeNavMesh.
                if direct_sub_ok
                    && !edge_matches_blocked_memory(from, to, blocked_edges)
                    && crate::steering::los_walkable_clear(phys, from, to, exclude_refs)
                {
                    return (Some(plain(vec![to])), "hybrid", false);
                }
                if let Some(cache) = nav_cache {
                    match cache.route_for_body_checked(
                        space,
                        from,
                        to,
                        phys,
                        exclude_refs,
                        blocked_edges,
                        18_000,
                        subspaces,
                        allow_falls.then_some((actor_radius, actor_height)),
                    ) {
                        crate::navmesh::NavRouteOutcome::Found(res) => {
                            if !res.descents.is_empty() {
                                return (
                                    Some(PortalRoute {
                                        waypoints: res.points,
                                        exit_door: None,
                                        drops: res.descents,
                                    }),
                                    "hybrid",
                                    false,
                                );
                            }
                            let trimmed = trim_behind_start_waypoint(
                                from,
                                res.points,
                                Some(phys),
                                exclude_refs,
                                subspaces,
                            );
                            return (Some(plain(trimmed)), "hybrid", false);
                        }
                        crate::navmesh::NavRouteOutcome::BakeDeferred => {
                            return (None, "hybrid_deferred", true);
                        }
                        crate::navmesh::NavRouteOutcome::Failed(_) => {}
                    }
                }
            }
            // No distant height or graph proof. A short loaded dry span is
            // still useful, but must never acquire terminal authority.
            if has_phys && !allow_local_phys && same_sub && horiz.is_finite() && world_grids.is_none_or(|g| !g.has_space_pgrd(space)) {
                let at = Vec3::from(from).lerp(to.into(), 600. / horiz);
                if let Some(end) = portal_floor(phys, at.to_array(), 96., &[]) {
                    if space == fnv_nav::Space::World(phys.worldspace)
                        && crate::navmesh::terrain::ready_for(phys,from,end,actor_radius)
                        && fnv_nav::PathGrids::segment_respects_subspaces(subspaces, from, end)
                        && !edge_matches_blocked_memory(from,end,blocked_edges)
                        && crate::steering::los_walkable_clear(phys,from,end,&[])
                        && crate::steering::capsule_corridor_clear(phys,from,end,actor_radius,actor_height,&[])
                        && crate::steering::landing_clear(phys,end,actor_radius,actor_height,&[])
                        && (0..=12).all(|i| {
                            let feet = Vec3::from(from).lerp(end.into(),i as f32/12.).to_array();
                            phys.world.water_surface_for(feet).is_none_or(|z|z<=feet[2])
                        })
                    {
                        return (Some(plain(vec![end])), "hybrid_frontier", false);
                    }
                }
            }
            (None, "hybrid", false)
        }
        OblivionNavMode::RuntimeNavMesh => {
            let horiz = (to[0] - from[0]).hypot(to[1] - from[1]);
            let allow_local_phys = matches!(space, fnv_nav::Space::Interior(_))
                || horiz <= crate::navmesh::MAX_RUNTIME_EXTERIOR_RANGE;
            let mut phys_mut = phys;
            let has_loaded_phys = phys_mut
                .as_deref()
                .is_some_and(|p| p.world.fixed_bounds().is_some());
            if allow_local_phys && has_loaded_phys {
                if same_sub {
                    if let (Some(p), Some(cache)) = (phys_mut.as_deref_mut(), nav_cache) {
                        match cache.route_in_space_outcome(
                            space,
                            from,
                            to,
                            p,
                            exclude_refs,
                            blocked_edges,
                            24_000,
                            subspaces,
                        ) {
                            crate::navmesh::NavRouteOutcome::Found(res) => {
                                let trimmed = trim_behind_start_waypoint(
                                    from,
                                    res.points,
                                    Some(p),
                                    exclude_refs,
                                    subspaces,
                                );
                                return (Some(plain(trimmed)), "runtime_navmesh", false);
                            }
                            crate::navmesh::NavRouteOutcome::BakeDeferred => {
                                // Per-call bake deferral (`M1`): do not fall through to
                                // coarse exterior PGRD and do not bleed into other callers.
                                return (None, "runtime_navmesh_deferred", true);
                            }
                            crate::navmesh::NavRouteOutcome::Failed(_) => {}
                        }
                    }
                }
                if matches!(space, fnv_nav::Space::Interior(_))
                    && (!same_cell_doors.is_empty() || allow_falls || !same_sub)
                {
                    if let (Some(g), Some(p)) = (grid, phys_mut) {
                        if let Some(pr) = interior_route_with_portals_in_subspaces(
                            g,
                            from,
                            to,
                            p,
                            exclude_refs,
                            blocked_edges,
                            same_cell_doors,
                            allow_falls,
                            actor_radius,
                            actor_height,
                            subspaces,
                        ) {
                            return (Some(pr), "classic_pgrd", false);
                        }
                    }
                }
                // Live interior collision is loaded and RuntimeNavMesh proved no passable path
                // exists (e.g. sealed wall or locked door): NEVER bypass collision with raw PGRD!
                if matches!(space, fnv_nav::Space::Interior(_)) {
                    return (None, "runtime_navmesh", false);
                }
            }
            // Fallback ONLY when live physics collision isn't streamed in yet or route is macro-exterior.
            (exterior_or_fallback_pgrd(grid).map(plain), "classic_pgrd", false)
        }
    }
}

fn record_blocked_edge(npc: &mut OblivionNpcAiState, from: [f32; 3], to: [f32; 3]) {
    if edge_matches_blocked_memory(from, to, &npc.blocked_edges) {
        return;
    }
    if npc.blocked_edges.len() >= 8 {
        npc.blocked_edges.remove(0);
    }
    npc.blocked_edges.push((from, to, 3.0));
}

fn floor_clear_excluding(
    phys: &mut nvf_play::phys::PhysState,
    from: [f32; 3], to: [f32; 3], step_lift: f32, exclude: &[u32],
) -> bool {
    if phys.world.fixed_bounds().is_none() {
        return false;
    }
    let filter = crate::steering::static_nav_filter(&[], exclude);
    let q = phys.world.queries_no_hitvol();
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let length = dx.hypot(dy);
    if !length.is_finite() || !to[2].is_finite() || length > 4096.0 {
        return false;
    }
    // [design] Check the intervening treads, not just a landing across a void.
    let samples = (length / 8.0).ceil().max(1.0) as usize;
    let mut z = from[2];
    for i in 1..=samples {
        let t = i as f32 / samples as f32;
        let Some(hit) = crate::steering::sample_walkable_floor(
            &q, from[0] + dx * t, from[1] + dy * t, z + step_lift + 16.0, [dx, dy], z, &filter,
        ) else {
            return false;
        };
        if hit.normal[2] < 0.62 || !(-64.0..=(step_lift + 16.0)).contains(&(hit.point[2] - z)) {
            return false;
        }
        z = hit.point[2];
    }
    (to[2] - z).abs() <= 64.0
}

/// Attempts a local tiled `RuntimeNavMesh` micro-detour splice in `Hybrid` mode around an
/// obstructed `PGRD` leg so the NPC smoothly skirts counters/clutter without discarding its
/// macro multi-room route, while strictly respecting `SBSP` SubSpace boundaries [design].
#[allow(clippy::too_many_arguments)]
fn splice_npc_hybrid_detour(
    npc: &mut OblivionNpcAiState,
    active_space: fnv_nav::Space,
    phys: &mut nvf_play::phys::PhysState,
    nav_cache: &mut crate::navmesh::OblivionRuntimeNavCache,
    door_excludes: &[u32],
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    if npc.path_waypoints.is_empty() || npc.waypoint_idx >= npc.path_waypoints.len() {
        return false;
    }
    let from = npc.pos;
    let mut rejoin_idx = npc.waypoint_idx;
    while rejoin_idx + 1 < npc.path_waypoints.len() {
        let wp = npc.path_waypoints[rejoin_idx];
        let d = (wp[0] - from[0]).hypot(wp[1] - from[1]);
        if d >= 96.0
            || !fnv_nav::pathgrid::PathGrids::same_subspace(
                subspaces,
                from,
                npc.path_waypoints[rejoin_idx + 1],
            )
        {
            break;
        }
        rejoin_idx += 1;
    }
    let rejoin_target = npc.path_waypoints[rejoin_idx];
    if !fnv_nav::pathgrid::PathGrids::same_subspace(subspaces, from, rejoin_target) {
        return false;
    }
    let dist = (rejoin_target[0] - from[0]).hypot(rejoin_target[1] - from[1]);
    if !dist.is_finite() || dist < 24.0 || dist > 1_200.0 {
        return false;
    }
    let detour = match nav_cache.route_in_space_outcome(
        active_space,
        from,
        rejoin_target,
        phys,
        door_excludes,
        &npc.blocked_edges,
        12_000,
        subspaces,
    ) {
        crate::navmesh::NavRouteOutcome::Found(path) => path,
        crate::navmesh::NavRouteOutcome::BakeDeferred => {
            // Let the next tick try a different verified join with the
            // original blocked-edge TTL. No negative cache or retry loop.
            npc.last_route_source = "hybrid_deferred";
            return false;
        }
        crate::navmesh::NavRouteOutcome::Failed(_) => return false,
    };
    if detour.points.is_empty() {
        return false;
    }
    let mut spliced = detour.points;
    if rejoin_idx + 1 < npc.path_waypoints.len() {
        spliced.extend_from_slice(&npc.path_waypoints[rejoin_idx + 1..]);
    }
    npc.path_waypoints = spliced;
    npc.waypoint_idx = 0;
    npc.stall_tracker.reset();
    npc.avoid_state.reset();
    npc.nav_stall_timer = 0.0;
    npc.last_route_source = "hybrid";
    true
}

/// Applies live physics steering, swept collide-and-slide locomotion, and crowd separation to
/// an NPC's stepped horizontal motion `prev_pos -> npc.pos` under [`crate::nav::OblivionNavMode`].
pub fn apply_npc_live_steering(
    mode: crate::nav::OblivionNavMode,
    npc: &mut OblivionNpcAiState,
    prev_pos: [f32; 3],
    phys: &mut nvf_play::phys::PhysState,
    nearby_actors: &[[f32; 3]],
) -> bool {
    let step_dist = (npc.pos[0] - prev_pos[0]).hypot(npc.pos[1] - prev_pos[1]);
    let implied_dt = (step_dist / npc.move_speed.max(1.0)).clamp(0.05, 1.5);
    apply_npc_live_steering_with_doors(
        mode,
        npc,
        prev_pos,
        implied_dt,
        phys,
        nearby_actors,
        &[],
        &[],
        DEFAULT_AUTO_DOOR_ACTIVATE_DISTANCE,
        None,
        fnv_nav::Space::Interior(npc.cell_id),
        &[],
    )
    .0
}

/// Try a short detour around a gap or obstruction on an exterior package route.
/// Validate all three segments with the actor's own sweep and floor limits.
/// Only queue waypoints: normal movement still validates every live step.
fn exterior_floor_detour(
    npc: &mut OblivionNpcAiState,
    phys: &mut nvf_play::phys::PhysState,
    radius: f32,
    height: f32,
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> bool {
    let Some(&goal) = npc.path_waypoints.get(npc.waypoint_idx) else {
        return false;
    };
    let start = Vec3::from_array(npc.pos);
    let delta = Vec3::from_array(goal) - start;
    let len = delta.truncate().length();
    if !(WAYPOINT_ARRIVAL_RADIUS..=768.).contains(&len) || !npc.planned_drops.is_empty() {
        return false;
    }
    let side = delta.truncate().perp() / len * (3. * WAYPOINT_ARRIVAL_RADIUS);
    // Leave room to move away from a flush corner if a purely lateral
    // chord keeps contacting it on every swept sample.
    let back = delta.truncate() / len * radius;
    for (offset, retreat) in [(side, 0.), (-side, 0.), (side, 1.), (-side, 1.)] {
        let mut at = npc.pos;
        let mut corners = [
            (start + (offset - back * retreat).extend(0.)).to_array(),
            (Vec3::from_array(goal) + offset.extend(0.)).to_array(),
            goal,
        ];
        let clear = corners.iter_mut().all(|corner| {
            let origin = Vec3::from_array(at);
            let segment = Vec3::from_array(*corner) - origin;
            let steps = (segment.truncate().length() / 8.).ceil() as usize;
            for n in 1..=steps {
                let mut next = (origin + segment * (n as f32 / steps as f32)).to_array();
                next[2] = at[2];
                let step =
                    crate::locomotion::step_npc_swept(phys, at, next, radius, height, &[], &[]);
                // Starting flush against a corner can produce a skin-width
                // tangent slide even when stepping away. Accept only that
                // first, swept contact and validate the rest from its result.
                let leaving_edge = at == npc.pos && step.slid
                    && (step.pos[0] - next[0]).hypot(step.pos[1] - next[1]) <= 1.
                    && matches!(step.hit_owner, Some(fnv_phys::Owner::Ref { form_id, layer: fnv_phys::layers::STATIC, .. })
                        if !phys.doors.contains_key(&form_id) && !phys.animated.contains_key(&form_id));
                if step.blocked
                    || (!leaving_edge && (step.slid || step.hit_owner.is_some()))
                    || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(
                        subspaces, at, step.pos,
                    )
                {
                    return false;
                }
                at = step.pos;
            }
            *corner = at;
            true
        });
        if clear && (at[2] - goal[2]).abs() <= crate::locomotion::NPC_MAX_STEP_DOWN {
            npc.path_waypoints
                .splice(npc.waypoint_idx..npc.waypoint_idx, [corners[0], corners[1]]);
            npc.nav_stall_timer = 0.;
            npc.nav_stall_anchor = npc.pos;
            npc.avoid_state.reset();
            return true;
        }
    }
    false
}

/// Lowest clear descent before normal step-down can resume. Stop at the
/// lifted body envelope so a sloped landing cannot clip the lower capsule.
fn unsupported_exterior_step(
    phys: &mut nvf_play::phys::PhysState,
    from: [f32; 3],
    radius: f32,
    height: f32,
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<f32> {
    use crate::locomotion::{npc_body_envelope, npc_movement_filter, NPC_MAX_STEP_DOWN, NPC_MIN_WALKABLE_NORMAL_Z};
    let filter = npc_movement_filter(&[]);
    let q = phys.world.queries_no_hitvol();
    let top = [from[0], from[1], from[2] + 1.];
    let hit = q.ray(top, [0., 0., -1.], crate::steering::MAX_SAFE_DROP_HEIGHT, &filter)?;
    let mut end = hit.point;
    end[2] += npc_body_envelope(radius, height).0;
    (from[2] - hit.point[2] > NPC_MAX_STEP_DOWN
        && end[2] < from[2]
        && hit.normal[2] >= NPC_MIN_WALKABLE_NORMAL_Z
        && fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, from, hit.point)
        && q.sweep_capsule(top, end, radius, height, &filter).is_none())
        .then_some(end[2])
}

// A terrain-grounded capsule can already overlap the upper tread at a
// sidewalk seam. A zero-time floor contact has no wall tangent. Only
// retry over a supported, shallow lip, keeping the original XY budget.
fn sidewalk_step(
    phys: &mut nvf_play::phys::PhysState,
    from: [f32; 3],
    to: [f32; 3],
    radius: f32,
    height: f32,
    doors: &[u32],
) -> Option<crate::locomotion::SweptStepOutcome> {
    use crate::locomotion::{npc_body_envelope, npc_movement_filter};
    use fnv_phys::Owner;
    let (lift, body) = npc_body_envelope(radius, height);
    let filter = npc_movement_filter(&[]);
    let q = phys.world.queries_no_hitvol();
    let raised = |at: [f32; 3], dz| [at[0], at[1], from[2] + dz];
    let hit = q.sweep_capsule(raised(from, lift), raised(to, lift), radius, body, &filter)?;
    let Owner::Ref {
        form_id,
        layer: fnv_phys::layers::STATIC,
        ..
    } = hit.owner
    else {
        return None;
    };
    if hit.fraction > 0.
        || hit.normal[2] < 0.9
        || phys.doors.contains_key(&form_id)
        || phys.animated.contains_key(&form_id)
        || doors.contains(&form_id)
    {
        return None;
    }
    let down = [0., 0., -1.];
    let ground = q.ray(raised(from, 4.), down, 8., &filter)?;
    if !matches!(ground.owner, Owner::Terrain { .. }) {
        return None;
    }
    let floor = q.ray(raised(to, lift + 12.), down, lift + 12., &filter)?;
    let rise = floor.point[2] - from[2];
    if floor.normal[2] < 0.9
        || rise <= lift
        || rise > lift + 6.
        || (floor.point[2] - hit.point[2]).abs() > 2.
    {
        return None;
    }
    // A thin rail has no continuing tread beyond its contact face.
    let forward = (Vec3::from(to) - Vec3::from(from))
        .truncate()
        .try_normalize()?;
    let beyond = Vec3::from(raised(to, lift + 12.)) + (forward * radius).extend(0.);
    let support = q.ray(beyond.into(), down, lift + 12., &filter)?;
    if support.normal[2] < 0.9 || (support.point[2] - floor.point[2]).abs() > 4. {
        return None;
    }
    let up = raised(from, rise + 0.5);
    // Check the rising crown and the full forward capsule. No door
    // exclusions: a second collider must remain solid during the retry.
    let crown = height - 2. * radius;
    if q.sweep_capsule(
        raised(from, crown),
        raised(from, crown + rise + 0.5),
        radius,
        2. * radius,
        &filter,
    )
    .is_some()
        || q.sweep_capsule(up, raised(to, rise + 0.5), radius, height, &filter)
            .is_some()
    {
        return None;
    }
    let step = crate::locomotion::step_npc_swept(phys, up, to, radius, height, &[], doors);
    (!step.blocked && !step.slid && (step.pos[2] - floor.point[2]).abs() < 1.).then_some(step)
}

/// Recover a lost drop only when the feet are unsupported and a short
/// outward sweep from a static lip leads to a clear, supported shaft.
fn clear_drop_lip(
    phys: &mut nvf_play::phys::PhysState,
    pos: [f32; 3],
    radius: f32,
    height: f32,
    travel: f32,
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<[f32; 3]> {
    use crate::steering::MAX_SAFE_DROP_HEIGHT;
    use fnv_nav::pathgrid::PathGrids;
    let mut filter = crate::locomotion::npc_movement_filter(&[]);
    filter.no_dynamic = false;
    let above = |p: [f32; 3]| [p[0], p[1], p[2] + 1.];
    let q = phys.world.queries_no_hitvol();
    let floor = q.ray(above(pos), [0., 0., -1.], MAX_SAFE_DROP_HEIGHT + 1., &filter)?;
    if floor.distance <= 49. || floor.normal[2] < crate::locomotion::NPC_MIN_WALKABLE_NORMAL_Z {
        return None;
    }
    let hit = q.sweep_capsule(above(pos), above(floor.point), radius, height, &filter)?;
    let fnv_phys::Owner::Ref { form_id, layer: fnv_phys::layers::STATIC, .. } = hit.owner else {
        return None;
    };
    if hit.distance > radius || hit.normal[2] <= 0.
        || phys.doors.contains_key(&form_id) || phys.animated.contains_key(&form_id)
    {
        return None;
    }
    let dir = Vec3::from(hit.normal).truncate().try_normalize()?.extend(0.);
    let clear = (Vec3::from(pos) + dir * radius).to_array();
    if !PathGrids::segment_respects_subspaces(subspaces, pos, clear)
        || q.sweep_capsule(above(pos), above(clear), radius, height, &filter).is_some()
    {
        return None;
    }
    let z = crate::locomotion::find_airborne_landing_z(
        phys, clear, radius, height, MAX_SAFE_DROP_HEIGHT, &[], subspaces,
    )?;
    crate::steering::landing_clear(phys, [clear[0], clear[1], z], radius, height, &[])
        .then(|| (Vec3::from(pos) + dir * travel.min(radius)).to_array())
}

/// An exterior actor may have settled on bare LAND before the adjacent
/// cell supplying the street streamed in. Only repair an invalid capsule
/// embedded in the very static supporting the next grid point.
fn embedded_street_support(
    phys: &mut nvf_play::phys::PhysState,
    feet: [f32; 3],
    wp: [f32; 3],
    radius: f32,
    height: f32,
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<[f32; 3]> {
    let filter = crate::locomotion::npc_movement_filter(&[]);
    let q = phys.world.queries_no_hitvol();
    let down = [0., 0., -1.];
    let ground = q.ray([feet[0], feet[1], feet[2] + 4.], down, 8., &filter)?;
    if !matches!(ground.owner, fnv_phys::Owner::Terrain { .. }) {
        return None;
    }
    let top = q.ray([feet[0], feet[1], wp[2] + 8.], down, 16., &filter)?;
    let fnv_phys::Owner::Ref {
        form_id,
        layer: fnv_phys::layers::STATIC,
        ..
    } = top.owner
    else {
        return None;
    };
    if top.normal[2] < crate::locomotion::NPC_MIN_WALKABLE_NORMAL_Z
        || phys.doors.contains_key(&form_id)
        || phys.animated.contains_key(&form_id)
        || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, feet, top.point)
    {
        return None;
    }
    let under = q.ray(
        [feet[0], feet[1], feet[2] + 4.],
        [0., 0., 1.],
        wp[2] - feet[2] + 8.,
        &filter,
    )?;
    if under.owner != top.owner || under.point[2] >= feet[2] + height
        || top.point[2] - feet[2] > height
    {
        return None;
    }
    // The vertical sweep must not pass any other object, including a
    // closed door. Never lift a valid actor through a separate storey.
    let mut others = filter;
    others.exclude.push(fnv_phys::Key::Ref(form_id));
    if q.sweep_capsule(
        [feet[0], feet[1], feet[2] + 5.],
        [feet[0], feet[1], top.point[2] + 2.],
        radius,
        height,
        &others,
    )
    .is_some()
    {
        return None;
    }
    (!crate::steering::landing_clear(phys, feet, radius, height, &[])
        && crate::steering::landing_clear(phys, top.point, radius, height, &[]))
    .then_some(top.point)
}

/// Live steering + unified `DoorWait` + iterative swept collide-and-slide locomotion +
/// progress-based stall recovery + `Hybrid` local `RuntimeNavMesh` micro-detour splicing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_npc_live_steering_with_doors(
    mode: crate::nav::OblivionNavMode,
    npc: &mut OblivionNpcAiState,
    prev_pos: [f32; 3],
    dt: f32,
    phys: &mut nvf_play::phys::PhysState,
    nearby_actors: &[[f32; 3]],
    authorized_doors: &[u32],
    swinging_doors: &[u32],
    auto_door_dist: f32,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    active_space: fnv_nav::Space,
    subspaces: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> (bool, Option<FormId>) {
    use crate::nav::OblivionNavMode;
    npc.last_step_rejected = false;
    let params = nvf_play::phys::npc_params(phys.actor_heights.get(&npc.form_id.0).copied());
    let radius = phys.actor_block_radii.get(&npc.form_id.0).copied().unwrap_or(params.radius);
    let height = params.height.max(radius * 2.);

    if let Some(edge) = npc.active_drop {
        npc.airborne_recovery_active = false;
        let already_airborne = prev_pos[2] < edge.0[2] - 4.0;
        if (!npc.allow_falls && !already_airborne) || !npc.planned_drops.contains(&edge)
            || !crate::steering::checked_drop_step(phys, edge, prev_pos, npc.pos, radius, height, authorized_doors)
        {
            record_blocked_edge(npc, edge.0, edge.1);
            npc.pos = prev_pos;
            reset_portal_route(npc);
            npc.last_step_rejected = true;
            return (true, None);
        }
        npc.verified_vertical_pose = true;
        if npc.pos == edge.1 {
            npc.waypoint_idx += 1;
            npc.planned_drops.retain(|&other| other != edge);
            npc.active_drop = None;
            if npc.waypoint_idx == npc.path_waypoints.len() {
                npc.path_waypoints.clear();
                npc.waypoint_idx = 0;
                npc.combat_route_active = false;
            }
        }
        return (false, None);
    }

    // Airborne gravity descent recovery: if an actor ever ends up suspended in mid-air
    // (e.g. from a script MoveTo, knockback, or interrupted drop) above a clear walkable
    // floor in the same `SBSP` SubSpace, smoothly descend all the way onto solid ground
    // instead of hovering forever [design]. Entry requires `> 48u` clearance; once active,
    // `airborne_recovery_active` keeps descending down to `<= 0.5u` while rechecking the
    // remaining shaft, floor support, and `SBSP` isolation every tick.
    if dt.is_finite() && dt > 0.0 {
        let move_h = (npc.pos[0] - prev_pos[0]).hypot(npc.pos[1] - prev_pos[1]);
        if npc.airborne_recovery_active || move_h <= 0.5 || npc.path_waypoints.is_empty() {
            let mut swinging_hash: u64 = 0xcbf2_9ce4_8422_2325;
            for &d in swinging_doors {
                swinging_hash ^= u64::from(d);
                swinging_hash = swinging_hash.wrapping_mul(0x0100_0000_01b3);
            }
            let stamp: GroundedStamp = (
                [prev_pos[0].to_bits(), prev_pos[1].to_bits(), prev_pos[2].to_bits()],
                npc.cell_id,
                phys.travel_serial,
                phys.ref_cell_or_created_rev(),
                phys.refs_built,
                phys.collision_rev(),
                subspaces.len(),
                swinging_hash,
            );
            let skip_stationary_check = !npc.airborne_recovery_active
                && move_h <= 0.5
                && phys.animated.is_empty()
                && npc.grounded_stamp == Some(stamp);
            let landing = if skip_stationary_check {
                None
            } else if npc.airborne_recovery_active {
                npc.grounded_stamp = None;
                crate::locomotion::continue_airborne_landing_z(
                    phys,
                    prev_pos,
                    radius,
                    height,
                    crate::steering::MAX_SAFE_DROP_HEIGHT,
                    swinging_doors,
                    subspaces,
                )
            } else {
                let res = crate::locomotion::find_airborne_landing_z(
                    phys,
                    prev_pos,
                    radius,
                    height,
                    crate::steering::MAX_SAFE_DROP_HEIGHT,
                    swinging_doors,
                    subspaces,
                );
                if res.is_none()
                    && move_h <= 0.5
                    && phys.animated.is_empty()
                    && phys.world.fixed_bounds().is_some()
                {
                    npc.grounded_stamp = Some(stamp);
                } else {
                    npc.grounded_stamp = None;
                }
                res
            };
            if let Some(landing_z) = landing {
                npc.grounded_stamp = None;
                let fall_speed = (npc.move_speed.max(180.0) * 1.5).max(240.0);
                let next_z = (prev_pos[2] - fall_speed * dt).max(landing_z);
                npc.pos = [prev_pos[0], prev_pos[1], next_z];
                npc.verified_vertical_pose = true;
                if (next_z - landing_z).abs() <= 0.5 {
                    npc.pos[2] = landing_z;
                    npc.airborne_recovery_active = false;
                    npc.path_waypoints.clear();
                    npc.waypoint_idx = 0;
                    npc.combat_repath_cooldown = 0.0;
                    npc.nav_stall_timer = 0.0;
                    npc.nav_stall_anchor = npc.pos;
                } else {
                    npc.airborne_recovery_active = true;
                }
                return (false, None);
            } else if npc.airborne_recovery_active {
                // Keep recovery eligible across transient clearance/support failures while
                // holding safely at `prev_pos` (never snapping through a blocker or caching
                // an unverified landing). Cleared on supported landing or authoritative reset.
                npc.pos = prev_pos;
                return (false, None);
            }
        } else {
            npc.airborne_recovery_active = false;
            npc.grounded_stamp = None;
        }
    }

    // 1. Unified `DoorWait` state machine: hold cleanly while an activated closed local door
    //    is STILL physically solid (including while mid-swing after sim `open` flips true!),
    //    without wiping `path_waypoints` or polluting `blocked_edges`.
    let mut proactive_door_activation: Option<FormId> = None;
    if let Some((door_id, mut elapsed)) = npc.waiting_door {
        if npc.refused_doors.contains(&door_id) {
            let attempted_target = npc
                .path_waypoints
                .get(npc.waypoint_idx)
                .copied()
                .unwrap_or(npc.pos);
            npc.waiting_door = None;
            record_blocked_edge(npc, prev_pos, attempted_target);
            npc.pos = prev_pos;
            npc.path_waypoints.clear();
            npc.waypoint_idx = 0;
            npc.combat_repath_cooldown = 0.0;
            npc.last_step_rejected = true;
            npc.tentative_arrival = None;
            return (true, None);
        }
        // Require physical clearance (`swinging_doors` contains ONLY `solid == Some(false)` doors).
        // Even if the door's sim `open` flag flipped true (dropping it from `authorized_doors`),
        // keep verifying against live physics so we NEVER walk through a still-solid mid-swing panel!
        let mut still_closed_solid = !swinging_doors.contains(&door_id.0);
        if still_closed_solid && phys.world.fixed_bounds().is_some() {
            let probe_target = npc.path_waypoints.get(npc.waypoint_idx).copied().unwrap_or(npc.pos);
            let pdx = probe_target[0] - prev_pos[0];
            let pdy = probe_target[1] - prev_pos[1];
            let plen = pdx.hypot(pdy);
            if plen > 0.05 {
                let reach = plen.min(auto_door_dist.max(radius + 24.0));
                let (step_lift, body_height) = crate::locomotion::npc_body_envelope(radius, height);
                let filter = crate::locomotion::npc_movement_filter(swinging_doors);
                let hit = phys.world.queries_no_hitvol().sweep_capsule(
                    [prev_pos[0], prev_pos[1], prev_pos[2] + step_lift],
                    [
                        prev_pos[0] + pdx / plen * reach,
                        prev_pos[1] + pdy / plen * reach,
                        prev_pos[2] + step_lift,
                    ],
                    radius,
                    body_height,
                    &filter,
                );
                still_closed_solid = hit.is_some_and(|h| {
                    matches!(h.owner, fnv_phys::Owner::Ref { form_id, .. } if form_id == door_id.0)
                });
            } else {
                still_closed_solid = false;
            }
        }
        if !still_closed_solid {
            // Door physics turned non-solid or cleared: resume route immediately!
            npc.waiting_door = None;
            npc.stall_tracker.reset();
        } else {
            if dt.is_finite() && dt > 0.0 {
                elapsed += dt;
            }
            if elapsed >= LOCAL_DOOR_WAIT_TIMEOUT_SECS {
                // Script refused to open or jammed: persist per-(actor, door) refusal until
                // this door changes state or the space reloads, mark edge blocked, and replan!
                let attempted_target = npc.path_waypoints.get(npc.waypoint_idx).copied().unwrap_or(npc.pos);
                npc.waiting_door = None;
                npc.refused_doors.insert(door_id);
                record_blocked_edge(npc, prev_pos, attempted_target);
                npc.pos = prev_pos;
                npc.path_waypoints.clear();
                npc.waypoint_idx = 0;
                npc.combat_repath_cooldown = 0.0;
                npc.last_step_rejected = true;
                npc.tentative_arrival = None;
                return (true, None);
            }
            npc.waiting_door = Some((door_id, elapsed));
            npc.pos = prev_pos;
            npc.tentative_arrival = None;
            return (false, None);
        }
    }

    if mode == OblivionNavMode::Hybrid
        && matches!(active_space, fnv_nav::Space::World(w) if w == phys.worldspace)
        && matches!(phys.space, nvf_play::phys::cells::Space::Exterior)
        && npc.planned_drops.is_empty() && npc.waypoint_idx.saturating_add(1) < npc.path_waypoints.len()
        && npc.pos[2] > prev_pos[2]
    {
        let wp = npc.path_waypoints[npc.waypoint_idx];
        // A resident can be drawn beyond the player's collision ring.
        // The ordinary horizontal stream request below excludes vertical
        // steps and Wander. Retain the waypoint until the slab can be tested.
        let rise = wp[2] - prev_pos[2];
        let overhead = (32.0..=nvf_play::phys::npc_params(None).height * 0.65).contains(&rise)
            && (wp[0] - prev_pos[0]).hypot(wp[1] - prev_pos[1]) <= radius.min(16.);
        if overhead {
            if phys.ready_at(prev_pos) && phys.ready_at(wp) {
                if let Some(at) = embedded_street_support(phys, prev_pos, wp, radius, height, subspaces) {
                    npc.pos = at;
                    npc.verified_vertical_pose = true;
                    npc.tentative_arrival = None;
                    npc.waypoint_idx += 1;
                    npc.stall_tracker.reset();
                    return (true, None);
                }
            }
            if !phys.request_actor_neighborhood(phys.worldspace, prev_pos) {
                npc.pos = prev_pos;
                npc.last_step_rejected = true;
                npc.tentative_arrival = None;
                npc.nav_stall_timer = 0.;
                npc.stall_tracker.reset();
                return (true, None);
            }
        }
    }

    // [design] A grid point can float above LAND. Consume only an intermediate
    // walking point over the actor's own ground, never the package destination
    // or a planned drop. Keep the feet in place until the next swept step.
    if mode == OblivionNavMode::ClassicPgrd && matches!(active_space, fnv_nav::Space::World(_))
        && npc.pos[2] > prev_pos[2] && npc.planned_drops.is_empty()
        && npc.waypoint_idx.saturating_add(1) < npc.path_waypoints.len()
    {
        let wp = npc.path_waypoints[npc.waypoint_idx];
        let rise = wp[2] - prev_pos[2];
        if rise > 64. && (wp[0] - prev_pos[0]).hypot(wp[1] - prev_pos[1]) <= radius.min(16.)
        {
            let filter = crate::locomotion::npc_movement_filter(&[]);
            let q = phys.world.queries_no_hitvol();
            let supported = |at: [f32; 3]| {
                q.ray([at[0], at[1], wp[2] + 2.], [0., 0., -1.], rise + 10., &filter)
                    .is_some_and(|hit| matches!(hit.owner, fnv_phys::Owner::Terrain { .. })
                        && hit.normal[2] >= crate::locomotion::NPC_MIN_WALKABLE_NORMAL_Z
                        && (hit.point[2] - prev_pos[2]).abs() <= 8.)
            };
            if rise <= height && supported(prev_pos) && supported(wp)
                && fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, prev_pos, wp)
            {
                npc.pos = prev_pos;
                npc.waypoint_idx += 1;
                npc.stall_tracker.reset();
                return (false, None);
            }
            // Zero horizontal travel bypasses the sweep. Never let a vertical
            // proposal alone lift the actor through an unverified level.
            if (npc.pos[0] - prev_pos[0]).hypot(npc.pos[1] - prev_pos[1]) <= 1e-4 {
                npc.pos = prev_pos;
                npc.last_step_rejected = true;
                npc.tentative_arrival = None;
                return (true, None);
            }
        }
    }

    let dx = npc.pos[0] - prev_pos[0];
    let dy = npc.pos[1] - prev_pos[1];
    let horiz = dx.hypot(dy);
    let takeoff = npc.planned_drops.iter().any(|&(a, _)| npc.pos == a);

    // 2. Proactive `fAutoDoorActivateDistance` check along the actor's upcoming direction
    //    so closed authorized doors begin swinging open as the actor approaches (honoring
    //    winning GMST overrides verbatim, including short and long distances).
    if !authorized_doors.is_empty()
        && auto_door_dist > 0.0
        && horiz.is_finite()
        && horiz > 0.05
        && phys.world.fixed_bounds().is_some()
    {
        let dir_x = dx / horiz;
        let dir_y = dy / horiz;
        let next_wp_dist = npc
            .path_waypoints
            .get(npc.waypoint_idx)
            .map_or(horiz, |w| (w[0] - prev_pos[0]).hypot(w[1] - prev_pos[1]))
            .max(horiz);
        let probe_dist = next_wp_dist.min(auto_door_dist);
        let (step_lift, body_height) = crate::locomotion::npc_body_envelope(radius, height);
        let filter = crate::locomotion::npc_movement_filter(swinging_doors);
        let ahead_hit = phys.world.queries_no_hitvol().sweep_capsule(
            [prev_pos[0], prev_pos[1], prev_pos[2] + step_lift],
            [prev_pos[0] + dir_x * probe_dist, prev_pos[1] + dir_y * probe_dist, prev_pos[2] + step_lift],
            radius,
            body_height,
            &filter,
        );
        if let Some(hit) = ahead_hit {
            if let fnv_phys::Owner::Ref { form_id, .. } = hit.owner {
                if authorized_doors.contains(&form_id) {
                    let door_id = FormId(form_id);
                    let trigger = !npc.door_activate_cooldowns.contains_key(&door_id);
                    if trigger {
                        npc.door_activate_cooldowns.insert(door_id, 3.2);
                        proactive_door_activation = Some(door_id);
                    }
                    if hit.distance <= horiz + 4.0 {
                        npc.waiting_door = Some((door_id, 0.0));
                        npc.pos = prev_pos;
                        npc.last_step_rejected = true;
                        npc.tentative_arrival = None;
                        return (true, proactive_door_activation);
                    }
                }
            }
        }
    }

    // 3. Mode-aware local steering (persistent `AvoidState` wall-following in Hybrid/RuntimeNavMesh,
    //    gentle `~42u` crowd sidestep in `ClassicPgrd`). Exclude authorized & swinging doors so
    //    whiskers NEVER deflect an NPC away from a door it is walking up to open!
    let mut deflected = false;
    let door_excludes_owned: Vec<u32>;
    let door_excludes: &[u32] = if authorized_doors.is_empty() {
        swinging_doors
    } else if swinging_doors.is_empty() {
        authorized_doors
    } else {
        let mut v = Vec::with_capacity(authorized_doors.len() + swinging_doors.len());
        v.extend_from_slice(authorized_doors);
        for &d in swinging_doors {
            if !v.contains(&d) {
                v.push(d);
            }
        }
        door_excludes_owned = v;
        &door_excludes_owned
    };

    let escaping = mode == OblivionNavMode::Hybrid
        && matches!(active_space, fnv_nav::Space::Interior(_))
        && npc.last_route_source == "hybrid_escape"
        && npc.waypoint_idx == 0;
    if !escaping && !takeoff && horiz.is_finite() && horiz > 0.05 {
        let goal_pos = npc
            .path_waypoints
            .last()
            .copied()
            .or_else(|| npc.local_package_goal());
        let goal_dist = goal_pos.map(|g| (g[0] - prev_pos[0]).hypot(g[1] - prev_pos[1]));
        if mode == OblivionNavMode::ClassicPgrd {
            if !nearby_actors.is_empty() {
                let decision = crate::steering::steer_crowd_only(
                    phys,
                    prev_pos,
                    [dx / horiz, dy / horiz],
                    nearby_actors,
                    42.0,
                    goal_dist,
                    door_excludes,
                );
                if decision.deflected {
                    npc.pos[0] = prev_pos[0] + decision.dir[0] * horiz;
                    npc.pos[1] = prev_pos[1] + decision.dir[1] * horiz;
                    deflected = true;
                }
            }
        } else {
            let whisker_params = crate::steering::WhiskerParams {
                reach: if mode == OblivionNavMode::Hybrid { 64.0 } else { 44.0 },
                crowd_radius: 56.0,
                agent_radius: radius,
                goal_dist,
                exclude: if door_excludes.is_empty() {
                    Vec::new()
                } else {
                    door_excludes.iter().copied().map(fnv_phys::Key::Ref).collect()
                },
                ..Default::default()
            };
            if !npc.avoid_state.active {
                npc.avoid_state.side = if npc.nav_steer_side < 0.0 { -1.0 } else { 1.0 };
            }
            let decision = crate::steering::steer_around_obstacles_persistent(
                phys,
                prev_pos,
                [dx / horiz, dy / horiz],
                &mut npc.avoid_state,
                dt,
                nearby_actors,
                &whisker_params,
            );
            npc.nav_steer_side = decision.side_bias;
            if decision.deflected {
                npc.pos[0] = prev_pos[0] + decision.dir[0] * horiz;
                npc.pos[1] = prev_pos[1] + decision.dir[1] * horiz;
                deflected = true;
            }
        }
    }

    // Exterior AI can outlive the player's physics ring. An absent
    // terrain cell is not a blocked edge. Keep the route while the real
    // collision streams in and validate the same step on the next tick.
    let outdoor_route = matches!(npc.current_package, Some(
        OblivionPackageType::Follow | OblivionPackageType::Escort
            | OblivionPackageType::Accompany | OblivionPackageType::Travel
    ));
    if let fnv_nav::Space::World(world) = active_space {
        if !takeoff && horiz > 0.05 && (phys.player.is_some() || !phys.cells.is_empty())
            && outdoor_route
            && (!phys.request_actor_collision(world, prev_pos, radius)
                || !phys.request_actor_collision(world, npc.pos, radius))
        {
            npc.pos = prev_pos;
            npc.last_step_rejected = true;
            npc.tentative_arrival = None;
            npc.nav_stall_timer = 0.;
            npc.stall_tracker.reset();
            return (true, proactive_door_activation);
        }
    }

    // 4. Iterative swept physics-backed collide-and-slide locomotion (`locomotion::step_npc_swept`).
    if prev_pos != npc.pos && !takeoff {
        let attempted_target = npc.path_waypoints.get(npc.waypoint_idx).copied().unwrap_or(npc.pos);
        let outcome = crate::locomotion::step_npc_swept(
            phys,
            prev_pos,
            npc.pos,
            radius,
            height,
            swinging_doors,
            authorized_doors,
        );
        let outcome = if escaping && outcome.blocked && outcome.hit_authorized_door.is_none() {
            connector_step(phys, prev_pos, npc.pos, (radius, height), subspaces).unwrap_or(outcome)
        } else {
            outcome
        };
        let outside = matches!(active_space, fnv_nav::Space::World(_));
        if !outside && npc.allow_falls && outcome.blocked && outcome.hit_owner.is_none() {
            // A horizontal proposal skipped the idle gravity check. Retry
            // gravity at the actual feet, never at the requested waypoint.
            if crate::locomotion::find_airborne_landing_z(
                phys, prev_pos, radius, height, crate::steering::MAX_SAFE_DROP_HEIGHT, &[], subspaces,
            ).is_some() {
                npc.pos = prev_pos;
                npc.airborne_recovery_active = true;
                return (true, None);
            }
            if let Some(next) = clear_drop_lip(phys, prev_pos, radius, height, horiz, subspaces) {
                npc.pos = next;
                npc.verified_vertical_pose = true;
                return (true, None);
            }
        }
        let outcome = if outside && outcome.blocked && outcome.hit_authorized_door.is_none()
            && outcome.hit_normal.is_none() && horiz > 0.05 && horiz <= radius
            && fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, prev_pos, npc.pos)
        {
            sidewalk_step(phys, prev_pos, npc.pos, radius, height, authorized_doors)
                .filter(|step| fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, prev_pos, step.pos))
                .unwrap_or(outcome)
        } else {
            outcome
        };
        let mut outcome = outcome;
        // Whisker avoidance can steer directly into a wall beside a stair.
        // Retry the waypoint heading, then a short separating step if the
        // capsule is already embedded. Never steer through a door or skip a drop.
        if !outside && mode == OblivionNavMode::Hybrid && outcome.blocked
            && outcome.hit_authorized_door.is_none() && horiz > 0.05 && horiz <= radius
            // A future descent is not the step currently being swept.
            // Keep the takeoff and every planned drop intact.
            && npc.active_drop.is_none()
            && matches!(outcome.hit_owner, Some(fnv_phys::Owner::Ref { form_id, layer: fnv_phys::layers::STATIC, .. })
                if !phys.doors.contains_key(&form_id) && !phys.animated.contains_key(&form_id))
        {
            if let Some(&wp) = npc.path_waypoints.get(npc.waypoint_idx) {
                let origin = Vec3::from(prev_pos);
                let heading = (Vec3::from(wp) - origin).truncate().normalize_or_zero();
                let turn = Vec2::from_angle(std::f32::consts::FRAC_PI_4);
                let forward = [heading, turn.rotate(heading), Vec2::new(turn.x, -turn.y).rotate(heading)];
                for dir in forward.into_iter().chain(outcome.hit_normal.map(Vec2::from)) {
                    let to = (origin + (dir * horiz).extend(0.)).to_array();
                    let alt = crate::locomotion::step_npc_swept(
                        phys, prev_pos, to, radius, height, swinging_doors, authorized_doors,
                    );
                    if alt.blocked || alt.hit_owner.is_some() || alt.moved_dist <= 0.05
                        || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, prev_pos, alt.pos)
                    {
                        continue;
                    }
                    // A retreat must actually resolve an overlap. Otherwise
                    // repeated steps toward a sealed wall would oscillate.
                    if dir.dot(heading) <= 0.0 {
                        let (lift, body) = crate::locomotion::npc_body_envelope(radius, height);
                        let base = (origin + Vec3::Z * lift).to_array();
                        let filter = crate::locomotion::npc_movement_filter(swinging_doors);
                        if !phys.world.queries_no_hitvol().sweep_capsule(base,
                            (Vec3::from(base) - dir.extend(0.) * horiz).to_array(), radius, body, &filter)
                            .is_some_and(|hit| hit.fraction == 0.) {
                            continue;
                        }
                    }
                    outcome = alt;
                    deflected = true;
                    break;
                }
            }
        }
        if outside && mode == OblivionNavMode::Hybrid && outcome.blocked
            && outcome.hit_owner.is_none() && horiz > 0.05 && horiz <= radius
            && npc.planned_drops.is_empty() && dt.is_finite() && dt > 0.
            && (phys.cells.is_empty() || phys.ready_at(prev_pos))
        {
            // The body sweep cleared but the floor rejected the proposed step.
            // A moving package skips idle gravity. Descend only under the
            // current feet, never toward a lower waypoint across a ledge.
            if let Some(z) = unsupported_exterior_step(phys, prev_pos, radius, height, subspaces) {
                npc.pos = prev_pos;
                npc.pos[2] = (prev_pos[2] - dt * (npc.move_speed.max(180.) * 1.5)).max(z);
                npc.verified_vertical_pose = true;
                npc.tentative_arrival = None;
                return (true, None);
            }
            // Whiskers can keep steering onto a steep facet. Retry the
            // original heading and nearby forward steps at the same speed.
            let dir = bevy::math::Vec2::new(dx, dy);
            for angle in [0_f32, 30., -30., 60., -60., 80., -80.] {
                let delta = bevy::math::Vec2::from_angle(angle.to_radians()).rotate(dir);
                let to = [prev_pos[0] + delta.x, prev_pos[1] + delta.y, prev_pos[2]];
                if !phys.cells.is_empty() && !phys.ready_at(to) {
                    continue;
                }
                let alt = crate::locomotion::step_npc_swept(
                    phys, prev_pos, to, radius, height, &[], authorized_doors,
                );
                if !alt.blocked && alt.hit_owner.is_none()
                    && fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subspaces, prev_pos, alt.pos)
                {
                    outcome = alt;
                    deflected = true;
                    break;
                }
            }
        }
        if let Some(door_ref) = outcome.hit_authorized_door {
            let door_id = FormId(door_ref);
            let trigger = proactive_door_activation.is_none()
                && !npc.door_activate_cooldowns.contains_key(&door_id);
            if trigger {
                npc.door_activate_cooldowns.insert(door_id, 3.2);
            }
            npc.waiting_door = Some((door_id, 0.0));
            npc.pos = if outcome.moved_dist > 1.0 { outcome.pos } else { prev_pos };
            npc.last_step_rejected = true;
            npc.tentative_arrival = None;
            return (true, proactive_door_activation.or_else(|| trigger.then_some(door_id)));
        }

        npc.pos = outcome.pos;
        let sustained_stall = npc
            .stall_tracker
            .record_step(dt, outcome.desired_dist, outcome.moved_dist);

        if sustained_stall {
            if ai_stall_trace_enabled() {
                bevy::log::info!(
                    "ai_stall_trace: swept_stall actor=0x{:08X} pkg={:?} from=[{:.1},{:.1},{:.1}] moved={:.2}/{:.2} slid={} blocked={} owner={:?}",
                    npc.form_id.0,
                    npc.authoritative_package_id.map(|p| format!("0x{:08X}", p.0)),
                    prev_pos[0], prev_pos[1], prev_pos[2],
                    outcome.moved_dist, outcome.desired_dist,
                    outcome.slid, outcome.blocked, outcome.hit_owner,
                );
            }
            record_blocked_edge(npc, prev_pos, attempted_target);
            npc.last_step_rejected = true;
            npc.tentative_arrival = None;
            if matches!(active_space, fnv_nav::Space::World(_))
                && (outdoor_route || matches!(npc.current_package, Some(OblivionPackageType::Wander | OblivionPackageType::Eat)))
                && outcome.blocked
                && !matches!(outcome.hit_owner, Some(fnv_phys::Owner::Ref { form_id, .. })
                    if phys.doors.contains_key(&form_id) || phys.animated.contains_key(&form_id))
                && npc.blocked_edges.len() == 1
                && exterior_floor_detour(npc, phys, radius, height, subspaces)
            {
                return (true, proactive_door_activation);
            }
            if mode == OblivionNavMode::Hybrid {
                if let Some(cache) = nav_cache {
                    if splice_npc_hybrid_detour(
                        npc,
                        active_space,
                        phys,
                        cache,
                        door_excludes,
                        subspaces,
                    ) {
                        return (true, proactive_door_activation);
                    }
                }
            }
            npc.path_waypoints.clear();
            npc.waypoint_idx = 0;
            npc.combat_repath_cooldown = 0.0;
            npc.stall_tracker.reset();
            return (true, proactive_door_activation);
        }
        // Single-frame or transient contact: safely hold `prev_pos` and reject unsafe motion,
        // while preserving `path_waypoints` and empty `blocked_edges` until `StallTracker`
        // confirms a genuine sustained stall!
        if outcome.blocked {
            npc.last_step_rejected = true;
            npc.tentative_arrival = None;
            return (true, proactive_door_activation);
        }
        // Smooth wall/table/doorframe slide made meaningful progress: KEEP `path_waypoints` intact!
        if outcome.slid {
            deflected = true;
        }
    }
    if takeoff && npc.planned_drops.iter().any(|&(a, _)| npc.pos == a) {
        npc.verified_vertical_pose = true;
    }
    (deflected, proactive_door_activation)
}

/// Enables or disables all `PGRD` pathgrid points linked to `reference` via `PGRL`.
#[allow(dead_code)]
pub fn toggle_linked_pathpoints(grid: &mut PathGrid, reference: u32, enabled: bool) -> usize {
    grid.set_linked_points_enabled(reference, enabled)
}

/// Advances `pos` along `waypoints` at `speed` units/second for `dt` seconds.
///
/// Returns `true` when there are no remaining waypoints to traverse.
pub fn step_along_waypoints(
    pos: &mut [f32; 3],
    waypoints: &[[f32; 3]],
    waypoint_idx: &mut usize,
    speed: f32,
    dt: f32,
    arrival_radius: f32,
) -> bool {
    step_along_waypoints_inner(pos, waypoints, waypoint_idx, speed, dt, arrival_radius, FinalArrival::Ordinary)
}

#[derive(Clone, Copy)]
enum FinalArrival {
    Ordinary,
    Portal { max_z: f32 },
    TravelPoint { radius: f32, marker: [f32; 3] },
    EscortPoint { radius: f32, marker: [f32; 3] },
}

fn step_along_waypoints_inner(
    pos: &mut [f32; 3],
    waypoints: &[[f32; 3]],
    waypoint_idx: &mut usize,
    speed: f32,
    dt: f32,
    arrival_radius: f32,
    final_arrival: FinalArrival,
) -> bool {
    if *waypoint_idx >= waypoints.len() {
        return true;
    }
    if !dt.is_finite() || dt <= 0.0 || !speed.is_finite() || speed <= 0.0 {
        return false;
    }
    let radius = if arrival_radius.is_finite() { arrival_radius.max(0.0) } else { 0.0 };
    let mut budget = speed * dt;

    while let Some(&target) = waypoints.get(*waypoint_idx) {
        let dx = target[0] - pos[0];
        let dy = target[1] - pos[1];
        let dz = target[2] - pos[2];
        let dist_sq = dx * dx + dy * dy + dz * dz;
        if !dist_sq.is_finite() {
            return true;
        }
        let dist = dist_sq.sqrt();
        let horiz = dx.hypot(dy);
        // Stairway PGRD nodes can sit vertically offset from an actor's floor Z.
        // Recheck the last point inside the loop: a single tick can also
        // consume the preceding coarse nodes. Doors retain the actor's lift
        // limit, while a precise Travel marker requires full 3D proximity.
        let is_final = *waypoint_idx + 1 == waypoints.len();
        let arrived = match final_arrival {
            FinalArrival::Portal { max_z } if is_final => dz.abs() <= max_z && (dist <= radius || horiz <= radius),
            // The planner may omit a short final snap. Testing the node instead
            // of the authored point would spend the arrival tolerance twice.
            FinalArrival::TravelPoint { radius, marker } if is_final => {
                Vec3::from(*pos).distance(marker.into()) <= radius
            }
            FinalArrival::EscortPoint { radius, marker } if is_final => {
                escort_marker_reached(*pos, marker, radius)
            }
            _ => dist <= radius || (horiz <= radius && dz.abs() <= radius.max(64.0)),
        };
        if arrived {
            *waypoint_idx = waypoint_idx.saturating_add(1);
            continue;
        }
        if budget >= dist {
            *pos = target;
            budget -= dist;
            *waypoint_idx = waypoint_idx.saturating_add(1);
            continue;
        }
        let inv = budget / dist;
        pos[0] += dx * inv;
        pos[1] += dy * inv;
        pos[2] += dz * inv;
        return false;
    }
    true
}


fn flight_destination(pos: [f32; 3], threat: [f32; 3]) -> [f32; 3] {
    let away = bevy::math::Vec2::new(pos[0] - threat[0], pos[1] - threat[1])
        .normalize_or(bevy::math::Vec2::X);
    [pos[0] + away.x * 384., pos[1] + away.y * 384., pos[2]]
}

fn capsule_sweep_hit_with_exclude(
    phys: &mut nvf_play::phys::PhysState,
    mut from: [f32; 3],
    mut to: [f32; 3],
    radius: f32,
    height: f32,
    exclude_refs: &[u32],
) -> Option<fnv_phys::CapsuleSweepHit> {
    // [design] Lift the swept body capsule by stair_step_height (matching character stair
    // clearance in `fnv_phys::character::CharacterParams`, 34u for 128u humans) while
    // preserving top head height `z + height`, so stair treads/ramps do not pin actors at
    // frac=0 while full walls, pillars, and closed doors still block.
    let npc_p = nvf_play::phys::npc_params(Some(height));
    let step_lift = npc_p
        .stair_step_height
        .max(npc_p.step_height)
        .min(height * 0.28)
        .max(1.0);
    from[2] += step_lift;
    to[2] += step_lift;
    let body_height = (height - step_lift).max(radius * 2.0);
    let filter = fnv_phys::Filter {
        no_actors: true,
        exclude: exclude_refs.iter().copied().map(fnv_phys::Key::Ref).collect(),
        exclude_layers: fnv_phys::layers::character_ignores().union(fnv_phys::layers::actor_volumes()),
        ..Default::default()
    };
    phys.world
        .queries_no_hitvol()
        .sweep_capsule(from, to, radius, body_height, &filter)
}

fn capsule_sweep_hit(
    phys: &mut nvf_play::phys::PhysState,
    from: [f32; 3],
    to: [f32; 3],
    radius: f32,
    height: f32,
) -> Option<fnv_phys::CapsuleSweepHit> {
    capsule_sweep_hit_with_exclude(phys, from, to, radius, height, &[])
}

fn capsule_clear_with_exclude(
    phys: &mut nvf_play::phys::PhysState,
    from: [f32; 3],
    to: [f32; 3],
    radius: f32,
    height: f32,
    exclude_refs: &[u32],
) -> bool {
    capsule_sweep_hit_with_exclude(phys, from, to, radius, height, exclude_refs).is_none()
}

fn capsule_clear(
    phys: &mut nvf_play::phys::PhysState, from: [f32; 3], to: [f32; 3],
    radius: f32, height: f32,
) -> bool {
    capsule_sweep_hit(phys, from, to, radius, height).is_none()
}

/// Only the winning FACT contributes links, including when an override clears XNAM.
pub fn winning_faction_reactions(lo: &fnv_esm::LoadOrder<'_>) -> BTreeMap<(FormId, FormId), i32> {
    use fnv_esm::raw::record_flags::DELETED;
    let mut links = BTreeMap::new();
    for defs in lo.index.values() {
        let Some(def) = defs.last() else { continue };
        let pi = def.plugin as usize;
        let rec = lo.records[pi][def.ordinal as usize];
        if rec.header.sig != *b"FACT" || rec.header.flags & DELETED != 0 {
            continue;
        }
        if let Some(fac) = fnv_game::oblivion_living_world::decode_faction_with_plugin_index(
            rec, Some(lo), Some(pi),
        ) {
            for rel in fac.reactions {
                if lo.winner(rel.target_faction.0).is_some_and(|(_, target)| {
                    target.header.sig == *b"FACT" && target.header.flags & DELETED == 0
                }) {
                    links.insert((fac.form_id, rel.target_faction), rel.modifier);
                }
            }
        }
    }
    links
}

fn faction_link(
    source: &[(FormId, i32)], target: &[(FormId, i32)],
    reactions: &BTreeMap<(FormId, FormId), i32>,
) -> Option<i32> {
    let mut worst: Option<i32> = None;
    for &(a, rank) in source {
        for &(b, other_rank) in target {
            if rank < 0 || other_rank < 0 {
                continue;
            }
            if let Some(value) = reactions.get(&(a, b)).copied().or_else(|| (a == b).then_some(0)) {
                worst = Some(worst.map_or(value, |old| old.min(value)));
            }
        }
    }
    worst
}

/// [design] A fleeing actor's travel heading takes precedence over incidental gaze.
pub fn faces_travel(npc: &OblivionNpcAiState) -> bool {
    npc.current_disposition == OblivionCombatDisposition::Flee
        || npc.current_package == Some(OblivionPackageType::FleeNonCombat)
        || (npc.is_creature && !npc.combat_target_player
            && npc.current_disposition == OblivionCombatDisposition::Neutral
            && npc.waypoint_idx < npc.path_waypoints.len())
}

/// Computes the lowest (most hostile) `FACT` reaction modifier between two faction lists.
///
/// Uses strictly numeric `FormId` pairs — zero name/keyword matching.
pub fn faction_reaction_modifier(
    npc_factions: &[(FormId, i32)],
    target_factions: &[(FormId, i32)],
    reactions: &BTreeMap<(FormId, FormId), i32>,
) -> i32 {
    faction_link(npc_factions, target_factions, reactions).unwrap_or(0)
}

/// Evaluates whether `npc` is neutral, alert, hostile, fleeing, or unconscious against
/// `target_factions` using `FACT` reaction modifiers, `AIDT` aggression/confidence, HP ratio,
/// provocation state, and guard bounty thresholds.
#[derive(Default, Clone, Copy)]
struct CombatDispositionFlags {
    resisting: bool,
    awareness_combat: bool,
    tactical_flee: bool,
    calm_to_player: bool,
}

pub fn evaluate_npc_combat_disposition(
    npc: &OblivionNpcAiState,
    target_factions: &[(FormId, i32)],
    reactions: &BTreeMap<(FormId, FormId), i32>,
    player_bounty: i32,
) -> OblivionCombatDisposition {
    combat_disposition(
        npc,
        target_factions,
        reactions,
        player_bounty,
        CombatDispositionFlags::default(),
    )
}

// Match fnv_game::awareness::hostility_wearing. A negative FACT modifier
// cannot make a passive actor initiate combat, even at zero disposition.
const PASSIVE_AGGRESSION_MAX: u8 = 5;

/// Upper bound (game units) on `Game::awareness.engage` stop distance admitted for
/// melee pursuit (`< GUN_ENGAGE_MIN = 400.0`), applied uniformly across creatures
/// and humanoids and across both NPC and player targets `[design]`.
const MELEE_PURSUIT_STOP_MAX: f32 = 300.0;

/// Returns `true` when `engage` carries a ranged or invalid stop band (`>= 300u`,
/// non-positive, or non-finite), excluding ranged fighters uniformly across actor
/// and target kinds `[design]`.
fn is_ranged_engage(engage: Option<&(f32, f32)>) -> bool {
    engage.is_some_and(|&(stop, _)| !stop.is_finite() || stop <= 0.0 || stop >= MELEE_PURSUIT_STOP_MAX)
}

/// Retires grounded combat-pursuit waypoints, doors, and planned drops without
/// disturbing independent package routes or stranding an already-airborne drop.
fn clear_grounded_combat_route(npc: &mut OblivionNpcAiState) {
    if npc.combat_route_active && !is_airborne_drop(npc) {
        npc.path_waypoints.clear();
        npc.waypoint_idx = 0;
        npc.same_cell_door = None;
        npc.planned_drops.clear();
        npc.active_drop = None;
        npc.combat_repath_cooldown = 0.0;
        npc.combat_route_active = false;
    }
}

fn combat_disposition(
    npc: &OblivionNpcAiState,
    target_factions: &[(FormId, i32)],
    reactions: &BTreeMap<(FormId, FormId), i32>,
    player_bounty: i32,
    flags: CombatDispositionFlags,
) -> OblivionCombatDisposition {
    if npc.essential && (npc.unconscious_timer > 0.0 || npc.hp_ratio <= 0.0) {
        return OblivionCombatDisposition::Unconscious;
    }
    if flags.tactical_flee {
        return OblivionCombatDisposition::Flee;
    }
    if flags.calm_to_player {
        return OblivionCombatDisposition::Neutral;
    }

    let link = faction_link(&npc.factions, target_factions, reactions);
    let min_reaction = link.unwrap_or(0);
    let effective_aggression = i32::from(npc.aggression).saturating_sub(min_reaction);
    let guard_hostile =
        npc.is_guard && (flags.resisting || player_bounty >= GUARD_BOUNTY_HOSTILE_THRESHOLD);
    let provoked = npc.provoked || flags.awareness_combat;
    // Match `fnv_game::awareness` (`aggression > 50`) so hostile creatures and NPCs
    // with no negative faction link still engage on sight instead of wandering past
    // the player until struck (`B119`). Explicit neutral/friendly links still block aggro.
    let hostile = provoked || guard_hostile
        || (link.is_none_or(|r| r < 0) && npc.aggression > PASSIVE_AGGRESSION_MAX
            && (npc.aggression > 50 || effective_aggression >= 75));

    let hp = if npc.hp_ratio.is_finite() { npc.hp_ratio.clamp(0.0, 1.0) } else { 1.0 };
    let conf = f32::from(npc.confidence.min(100));
    // Aligned with `fnv_game::oblivion_living_world::evaluate_hostility` [documented: CS Wiki].
    let flee_threshold = (1.0 - conf / 100.0).clamp(0.0, 1.0);

    if npc.confidence == 0 && (provoked || min_reaction < 0 || guard_hostile) {
        return OblivionCombatDisposition::Flee;
    }
    if hostile && npc.confidence < 100 && hp <= flee_threshold {
        return OblivionCombatDisposition::Flee;
    }
    if hostile {
        return OblivionCombatDisposition::Hostile;
    }
    if npc.aggression >= 30 && min_reaction < 0 {
        return OblivionCombatDisposition::Alert;
    }
    OblivionCombatDisposition::Neutral
}

/// Knocks an Essential NPC unconscious for [`ESSENTIAL_UNCONSCIOUS_SECS`].
/// Returns `false` if the NPC is not Essential.
#[allow(dead_code)]
pub fn knock_out_essential(npc: &mut OblivionNpcAiState) -> bool {
    if !npc.essential {
        return false;
    }
    npc.unconscious_timer = ESSENTIAL_UNCONSCIOUS_SECS;
    npc.hp_ratio = 0.0;
    true
}

/// Ticks Essential knockout recovery. Returns `true` on the frame the NPC wakes up.
pub fn tick_essential_recovery(npc: &mut OblivionNpcAiState, dt: f32) -> bool {
    if !npc.essential || npc.unconscious_timer <= 0.0 {
        return false;
    }
    if !dt.is_finite() || dt <= 0.0 {
        return false;
    }
    npc.unconscious_timer = (npc.unconscious_timer - dt).max(0.0);
    if npc.unconscious_timer <= 0.0 {
        npc.hp_ratio = npc.hp_ratio.max(0.5);
        return true;
    }
    false
}

/// Returns `true` when `hour` lies within `shop_hours` (defaults to `08:00..=20:00`).
pub fn is_shop_open_at(shop_hours: Option<&OblivionShopHours>, hour: f64) -> bool {
    shop_hours.copied().unwrap_or_default().is_open(hour)
}

/// Selects and stores the active Radiant AI package for `npc` at `clock`.
pub fn update_npc_radiant_schedule(
    npc: &mut OblivionNpcAiState,
    clock: &Clock,
) -> Option<OblivionPackageType> {
    let selected = select_radiant_package(&npc.packages, clock, &npc.completed_daily_packages)
        .map(|entry| entry.package_type);
    npc.current_package = selected;
    selected
}

/// Returns `true` if `npc` can offer merchant/service interaction right now.
#[allow(dead_code)]
pub fn can_offer_services_now(
    npc: &OblivionNpcAiState,
    clock: &Clock,
    shop_hours: Option<&OblivionShopHours>,
) -> bool {
    if npc.essential && npc.unconscious_timer > 0.0 {
        return false;
    }
    let package_ok = npc.current_package.is_some_and(OblivionPackageType::allows_services);
    package_ok && is_shop_open_at(shop_hours, clock.hour)
}

/// Ticks ambient chatter cooldowns and pairs nearby awake NPCs in the same cell.
pub fn select_npc_chatter_pairs(
    npcs: &mut BTreeMap<FormId, OblivionNpcAiState>,
    dt: f32,
) -> Vec<OblivionChatterIntent> {
    select_enabled_chatter(npcs, dt, |_| true)
}

fn select_enabled_chatter(
    npcs: &mut BTreeMap<FormId, OblivionNpcAiState>,
    dt: f32,
    enabled: impl Fn(FormId) -> bool,
) -> Vec<OblivionChatterIntent> {
    let step = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
    for npc in npcs.values_mut().filter(|n| enabled(n.form_id)) {
        if npc.chatter_cooldown > 0.0 {
            npc.chatter_cooldown = (npc.chatter_cooldown - step).max(0.0);
        }
    }

    let candidates: Vec<(FormId, Option<fnv_nav::Space>, u32, [f32; 3])> = npcs
        .values()
        // Restored progress has neither a cell nor a rig profile yet. Two
        // unknown locations must not constitute a shared conversation space.
        .filter(|n| n.cell_id != 0 && !n.is_creature)
        .filter(|n| {
            enabled(n.form_id)
                && !n.is_dead
                && n.chatter_cooldown <= 0.0
                && n.energy > 0
                && !(n.essential && n.unconscious_timer > 0.0)
                && !matches!(n.current_package, Some(OblivionPackageType::Sleep))
        })
        .map(|n| (n.form_id, n.space, n.cell_id, n.pos))
        .collect();

    let max_dist_sq = CHATTER_MAX_DISTANCE * CHATTER_MAX_DISTANCE;
    let mut paired = BTreeSet::new();
    let mut intents = Vec::new();

    for i in 0..candidates.len() {
        let (a_id, a_space, a_cell, a_pos) = candidates[i];
        if paired.contains(&a_id) {
            continue;
        }
        for &(b_id, b_space, b_cell, b_pos) in candidates.iter().skip(i + 1) {
            if paired.contains(&b_id) || !same_nav_space(a_space, a_cell, b_space, b_cell) {
                continue;
            }
            let dx = a_pos[0] - b_pos[0];
            let dy = a_pos[1] - b_pos[1];
            let dz = a_pos[2] - b_pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2.is_finite() && d2 <= max_dist_sq {
                paired.insert(a_id);
                paired.insert(b_id);
                intents.push(OblivionChatterIntent { speaker: a_id, listener: b_id });
                if let Some(a) = npcs.get_mut(&a_id) {
                    a.chatter_cooldown = DEFAULT_CHATTER_COOLDOWN_SECS;
                }
                if let Some(b) = npcs.get_mut(&b_id) {
                    b.chatter_cooldown = DEFAULT_CHATTER_COOLDOWN_SECS;
                }
                break;
            }
        }
    }
    intents
}

/// Detects when an escorted target has changed cells across a load door.
pub fn update_escort_cross_door(
    npc: &mut OblivionNpcAiState,
    target_cell: u32,
) -> Option<(u32, u32)> {
    npc.escort_target?;
    let prev = npc.last_escort_cell.replace(target_cell);
    match prev {
        Some(old_cell) if old_cell != target_cell => {
            npc.needs_door_follow = true;
            Some((old_cell, target_cell))
        }
        _ => None,
    }
}

/// Space-aware escort cross-door staging check: proposes a transition ONLY when BOTH
/// source and destination [`fnv_nav::Space`] metadata are confirmed and distinct
/// (`Interior <-> World` or `Interior A <-> Interior B`).
///
/// - NEVER infers a cross-door transition from cell ID alone when either or both spaces are
///   unknown (preventing false exterior world-seam teleports when metadata is missing).
/// - NEVER mutates `npc.cell_id`, `npc.space`, `npc.last_escort_cell`, `npc.last_escort_space`,
///   or `npc.path_waypoints` before host confirmation via [`commit_escort_space_transition`];
///   only marks `npc.needs_door_follow = true` and returns the staged `(from_cell, to_cell)`
///   proposal so failed/deferred host commits retry cleanly without corrupting state!
pub fn update_escort_cross_door_in_space(
    npc: &mut OblivionNpcAiState,
    target_space: Option<fnv_nav::Space>,
    target_cell: u32,
) -> Option<(u32, u32)> {
    npc.escort_target?;
    // Essential recovery runs on the movement clock independently of
    // script unconsciousness. Defer the crossing until both permit it.
    if npc.is_dead || npc.unconscious_timer > 0.0 {
        return None;
    }
    let new_s = target_space?;
    // Always prefer the escort's confirmed current `npc.space` over stale history!
    // When the escort's own source space is unknown (`None`), NEVER pollute
    // `last_escort_space` with `target_space` — defer cleanly until actual source
    // metadata arrives so a later confirmed distinct-space transition is never suppressed.
    let actual_src = npc.space?;
    if actual_src != new_s {
        npc.needs_door_follow = true;
        let from_cell = npc
            .last_escort_cell
            .filter(|_| npc.last_escort_space == Some(actual_src))
            .unwrap_or(npc.cell_id);
        return Some((from_cell, target_cell));
    }
    // Same continuous space (e.g. seamless exterior 4096x4096 cell crossing):
    // track target cell/space cleanly without triggering a cross-door transition.
    npc.last_escort_space = Some(new_s);
    npc.last_escort_cell = Some(target_cell);
    None
}

/// Outcome of synchronizing a live drawn `ActorRig` against authoritative `SimState` (`M1c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawnPoseSyncOutcome {
    /// Continuing drawn sync (standard `128u` smoothing policy applied) or blocked/absent.
    Normal,
    /// First drawn tick after rigless walking with unchanged `SimState`: accepted walked
    /// pose was published to `SimState` and must be pushed to the rig transform.
    PublishedRiglessWalk,
    /// First drawn tick after rigless state where `SimState` genuinely changed externally:
    /// adopted the authoritative `SimState` pose directly (even if `< 128u` from walked pos).
    AdoptedExternalMove,
}

/// Synchronizes a live drawn `ActorRig`'s AI state against authoritative `SimState`,
/// distinguishing the first rigless-to-drawn handoff from continuing drawn ticks (`M1c`):
/// - When `entry.rigless_pose_pending_handoff` is set and `resolved_cell` is `Some(cid)`:
///   - If `!is_present`: clears the flag and performs zero `SimState` or pose writes (`H3b`).
///   - If `SimState` still matches `entry.last_imported_sim_pose` (unchanged externally)
///     and `entry.pos` is finite & non-poisoned: preserves accepted rigless walking
///     progress (even when `> 128u` from stale `auth_pos`), writes it to `SimState` via
///     `write_sim`, updates `last_imported_sim_pose`, and returns [`DrawnPoseSyncOutcome::PublishedRiglessWalk`].
///   - If `SimState` genuinely changed externally: adopts `auth_pos` directly (even if
///     `< 128u` from walked `entry.pos`), updates `last_imported_sim_pose`, and returns
///     [`DrawnPoseSyncOutcome::AdoptedExternalMove`].
/// - On continuing drawn ticks (`!was_rigless`), runs ordinary [`sync_external_pose_in_space`]
///   preserving the `128u` drawn smoothing policy.
#[allow(clippy::too_many_arguments)]
pub fn sync_drawn_actor_pose(
    entry: &mut OblivionNpcAiState,
    resolved_cell: Option<u32>,
    npc_space: Option<fnv_nav::Space>,
    auth_pos: [f32; 3],
    is_present: bool,
    is_poisoned: bool,
    write_sim: impl FnOnce(u32, Option<fnv_nav::Space>, [f32; 3]) -> Option<u32>,
) -> DrawnPoseSyncOutcome {
    let was_rigless = std::mem::take(&mut entry.rigless_pose_pending_handoff);
    if let Some(cid) = resolved_cell {
        if was_rigless {
            if !is_present {
                return DrawnPoseSyncOutcome::Normal;
            }
            if !is_poisoned
                && entry.pos.iter().all(|v| v.is_finite())
                && sim_pose_unchanged(entry.last_imported_sim_pose, cid, npc_space, auth_pos)
            {
                let walked_cell = if entry.cell_id != 0 { entry.cell_id } else { cid };
                let walked_space = entry.space.or(npc_space);
                let walked_pos = entry.pos;
                if let Some(committed_cell) = write_sim(walked_cell, walked_space, walked_pos) {
                    entry.cell_id = committed_cell;
                    entry.space = walked_space;
                    entry.last_imported_sim_pose =
                        Some((committed_cell, walked_space, walked_pos));
                    return DrawnPoseSyncOutcome::PublishedRiglessWalk;
                }
            } else {
                sync_external_pose_in_space(entry, npc_space, cid, auth_pos);
                if auth_pos.iter().all(|v| v.is_finite()) {
                    entry.pos = auth_pos;
                }
                entry.last_imported_sim_pose = Some((cid, npc_space, auth_pos));
                return DrawnPoseSyncOutcome::AdoptedExternalMove;
            }
        }
        sync_external_pose_in_space(entry, npc_space, cid, auth_pos);
        entry.last_imported_sim_pose = Some((cid, npc_space, auth_pos));
    } else {
        // Preserve unknown ownership (`None`) when authoritative cell/pose is absent
        // rather than substituting `player_cell_id` and fabricating a fake `npc_space`.
        entry.space = None;
        let dx = auth_pos[0] - entry.pos[0];
        let dy = auth_pos[1] - entry.pos[1];
        let dz = auth_pos[2] - entry.pos[2];
        if dx * dx + dy * dy + dz * dz > 128.0 * 128.0 {
            entry.pos = auth_pos;
        }
    }
    DrawnPoseSyncOutcome::Normal
}

/// Returns `true` when `recorded` matches `(cell_id, space, pos)` within float noise
/// (`1e-4`), meaning no external simulation move occurred since the last import/writeback (`M1b`).
pub fn sim_pose_unchanged(
    recorded: Option<(u32, Option<fnv_nav::Space>, [f32; 3])>,
    cell_id: u32,
    space: Option<fnv_nav::Space>,
    pos: [f32; 3],
) -> bool {
    let Some((rc, rs, rp)) = recorded else {
        return false;
    };
    rc == cell_id
        && rs == space
        && pos.iter().all(|v| v.is_finite())
        && (rp[0] - pos[0]).abs() <= 1e-4
        && (rp[1] - pos[1]).abs() <= 1e-4
        && (rp[2] - pos[2]).abs() <= 1e-4
}

/// Resolves the destination position for a cross-door escort targeting non-player `other`:
/// - For a drawn/rigged target (`is_spawned == true`), prefers its stepped `state.npcs`
///   position (falling back to authoritative simulation pose).
/// - For a rigless target (`is_spawned == false`), uses the authoritative simulation pose
///   whenever `(cell_id, space, pos)` changed since `npc.last_imported_sim_pose`, and
///   preserves the target's accumulated rigless AI `npc.pos` when `SimState` is unchanged (`M1b`).
pub fn resolve_nonplayer_escort_target_pos(
    state: &OblivionAiSystemState,
    other: FormId,
    is_spawned: bool,
    sim_pose: Option<(Option<u32>, Option<fnv_nav::Space>, [f32; 3])>,
) -> Option<[f32; 3]> {
    if is_spawned {
        return state
            .npcs
            .get(&other)
            .map(|n| n.pos)
            .or_else(|| sim_pose.map(|(_, _, pos)| pos));
    }
    match (state.npcs.get(&other), sim_pose) {
        (Some(npc), Some((Some(cid), space, pos))) => {
            if sim_pose_unchanged(npc.last_imported_sim_pose, cid, space, pos) {
                Some(npc.pos)
            } else {
                Some(pos)
            }
        }
        (Some(npc), _) => Some(npc.pos),
        (None, Some((_, _, pos))) => Some(pos),
        (None, None) => None,
    }
}

/// Selects, hydrates, and relocates an eligible, authoritatively present guard for
/// an interior crime alarm using one shared presence + death + unconsciousness predicate
/// across active `state.npcs` and placed fallback scans, rechecking `game.present`
/// immediately before writing `game.world` so direct-disabled and `XESP` enable-parent
/// disabled guards are skipped cleanly with zero world materialization (`M3a` / `M2`).
pub fn commit_interior_crime_alarm_guard(
    game: &mut fnv_game::Game<'_>,
    state: &mut OblivionAiSystemState,
    interior_cell: u32,
    spawn_pos: [f32; 3],
) -> Option<FormId> {
    let cell = FormId(interior_cell);
    if !game.is_oblivion()
        || state.has_awake_alarm_guard_in_cell(interior_cell, |id| {
            game.present(id) && !game.is_dead(id)
        })
    {
        return None;
    }
    let anchor = fnv_game::oblivion_systems::crime_exterior(game, cell, spawn_pos);
    let refs = game.world.placed;
    if anchor.is_none() && !refs.cell_world.is_empty() {
        return None;
    }
    let owner = game.cell_ownership(cell);
    // Rank the awake and parked populations together. A low ID or a
    // currently drawn rig is not evidence that a guard serves this area.
    let candidate = refs
        .iter()
        .filter_map(|(&id, r)| {
            if r.sig != *b"ACHR" || id == FormId::PLAYER_REF {
                return None;
            }
            let current = game.cell_of(id)?;
            let distance = if let Some((world, at)) = anchor {
                if refs.world_of(current) != Some(world) {
                    return None;
                }
                let pos = game.world.peek(id).map_or(r.pos, |s| s.pos);
                let dist = (pos[0] - at[0]).hypot(pos[1] - at[1]);
                // Keep the alarm local even in a province-wide worldspace.
                if !dist.is_finite() || dist > 2. * fnv_world::CELL_SIZE {
                    return None;
                }
                dist
            } else {
                0.
            };
            if !fnv_game::oblivion_systems::is_guard_actor(game, id)
                || !state.alarm_guard_eligible(id, |id| game.present(id) && !game.is_dead(id))
            {
                return None;
            }
            let local = owner.as_ref().is_some_and(|o| game.counts_as_owner(id, o));
            Some((!local, distance, id))
        })
        .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)))?
        .2;
    let guard_id = state.select_and_hydrate_alarm_guard_with_presence(
        interior_cell,
        spawn_pos,
        |id| id == candidate && game.present(id) && !game.is_dead(id),
        |_| Some(candidate),
    )?;
    if !game.present(guard_id) || game.is_dead(guard_id) {
        return None;
    }
    if let Ok(gw) = game.world.get(guard_id) {
        gw.cell = Some(FormId(interior_cell));
        gw.pos = spawn_pos;
    }
    Some(guard_id)
}

/// Atomically commits a staged escort space transition ONLY after:
/// 1. Both source and destination [`fnv_nav::Space`] metadata are confirmed and distinct,
/// 2. The escorted target's destination position is loaded and finite, and
/// 3. The authoritative simulation mutation (`write_sim(npc_id, to_cell, dest_pos)`) succeeds.
///
/// On missing space metadata, same-space seam, unavailable destination position, or failed
/// simulation write, leaves `npc.cell_id`, `npc.space`, `npc.pos`, `npc.last_escort_*`, and
/// `npc.path_waypoints` completely unchanged so a later tick can retry cleanly!
#[allow(clippy::too_many_arguments)]
pub fn commit_escort_space_transition(
    state: &mut OblivionAiSystemState,
    npc_id: FormId,
    from_cell: u32,
    to_cell: u32,
    from_space: Option<fnv_nav::Space>,
    to_space: Option<fnv_nav::Space>,
    dest_pos: Option<[f32; 3]>,
    write_sim: impl FnOnce(FormId, u32, [f32; 3]) -> bool,
) -> bool {
    let Some(npc_ro) = state.npcs.get(&npc_id) else {
        return false;
    };
    let Some(src_s) = from_space.or(npc_ro.space) else {
        return false;
    };
    let Some(dst_s) = to_space else {
        return false;
    };
    if src_s == dst_s {
        return false;
    }
    let Some(pos) = dest_pos.filter(|p| p.iter().all(|v| v.is_finite())) else {
        return false;
    };
    if !write_sim(npc_id, to_cell, pos) {
        return false;
    }
    let _ = from_cell;
    if let Some(npc) = state.npcs.get_mut(&npc_id) {
        npc.cell_id = to_cell;
        npc.space = Some(dst_s);
        npc.last_escort_cell = Some(to_cell);
        npc.last_escort_space = Some(dst_s);
        npc.pos = pos;
        npc.last_imported_sim_pose = Some((to_cell, Some(dst_s), pos));
        npc.rigless_pose_pending_handoff = false;
        npc.needs_door_follow = false;
        npc.path_waypoints.clear();
        npc.waypoint_idx = 0;
        npc.blocked_edges.clear();
        npc.same_cell_door = None;
        npc.active_drop = None;
        npc.planned_drops.clear();
        npc.waiting_door = None;
        npc.avoid_state.reset();
        npc.stall_tracker.reset();
        npc.nav_stall_timer = 0.0;
        npc.nav_stall_anchor = pos;
        npc.refused_doors.clear();
        npc.combat_repath_cooldown = 0.0;
    }
    true
}

/// Returns `true` when `pkg` should cause the NPC to patrol or travel along `PGRD` nodes.
pub(crate) const fn package_wants_movement(pkg: OblivionPackageType) -> bool {
    matches!(
        pkg,
        OblivionPackageType::Find
            | OblivionPackageType::Follow
            | OblivionPackageType::Escort
            | OblivionPackageType::Eat
            | OblivionPackageType::Sleep
            | OblivionPackageType::Wander
            | OblivionPackageType::Travel
            | OblivionPackageType::Accompany
            | OblivionPackageType::UseItemAt
            | OblivionPackageType::Ambush
            | OblivionPackageType::FleeNonCombat
            | OblivionPackageType::CastMagic
            | OblivionPackageType::Dialogue
    )
}

/// Selects a deterministic enabled `PGRD` wander destination in `grid` distinct from `from`.
fn pick_pgrd_wander_destination(grid: &PathGrid, from: [f32; 3], seed: u64, rest: &WanderRest) -> Option<[f32; 3]> {
    let enabled: Vec<[f32; 3]> = grid
        .points
        .iter()
        .filter(|p| p.enabled)
        .map(|p| p.pos)
        .collect();
    if enabled.len() < 2 {
        return None;
    }
    let start_idx = (seed as usize) % enabled.len();
    for offset in 0..enabled.len() {
        let cand = enabled[(start_idx + offset) % enabled.len()];
        let dx = cand[0] - from[0];
        let dy = cand[1] - from[1];
        let dz = cand[2] - from[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if rest.contains(cand) && d2.is_finite() && d2 > (WAYPOINT_ARRIVAL_RADIUS * 2.5).powi(2) {
            return Some(cand);
        }
    }
    None
}

/// Pure simulation tick driving all Oblivion AI subsystems on [`OblivionAiSystemState`].
pub fn step_oblivion_ai_state(state: &mut OblivionAiSystemState, dt: f32) {
    step_scripted_ai(state, dt, |_| (false, false));
}

/// Paused actors remain available as targets. Run overrides only the current step.
pub fn step_scripted_ai(
    state: &mut OblivionAiSystemState,
    dt: f32,
    controls: impl Fn(FormId) -> (bool, bool),
) {
    let no_los_blocks = BTreeSet::new();
    let empty_portal_dz = std::collections::HashMap::new();
    step_scripted_ai_with_planner(
        state,
        dt,
        &controls,
        false,
        false,
        &no_los_blocks,
        &no_los_blocks,
        96.0,
        &empty_portal_dz,
        &BTreeMap::new(),
        |grids, _id, cell_id, from, to, _blocked, _allow_falls| {
            (
                grids.get(&cell_id).and_then(|g| plan_pgrd_route(g, from, to)).map(|waypoints| PortalRoute {
                    waypoints,
                    exit_door: None,
                    drops: Vec::new(),
                }),
                "classic_pgrd",
                to,
                false,
            )
        },
    );
    separate_overlapping_npcs(state, dt, |id| controls(id).0);
}

/// Steps Oblivion Radiant AI using the active [`crate::nav::OblivionNavMode`] (`ClassicPgrd`,
/// `Hybrid`, or `RuntimeNavMesh`), sharing live physics & Runtime NavMesh cache with the host.
#[allow(clippy::too_many_arguments)]
pub fn step_scripted_ai_with_nav(
    state: &mut OblivionAiSystemState,
    dt: f32,
    controls: impl Fn(FormId) -> (bool, bool),
    mode: crate::nav::OblivionNavMode,
    active_space: fnv_nav::Space,
    phys: Option<&mut nvf_play::phys::PhysState>,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    exclude_refs: &[u32],
) {
    step_scripted_ai_with_nav_and_doors(
        state,
        dt,
        controls,
        mode,
        active_space,
        phys,
        nav_cache,
        |_| exclude_refs,
    );
}

/// Steps Oblivion Radiant AI with per-actor authorized local door exclusions for planning,
/// leader-priority physical separation, live physics steering (blocking on closed doors and
/// requesting one-shot activation), and post-motion package completion revalidation.
#[allow(clippy::too_many_arguments)]
pub fn step_scripted_ai_with_nav_and_doors<'a>(
    state: &mut OblivionAiSystemState,
    dt: f32,
    controls: impl Fn(FormId) -> (bool, bool),
    mode: crate::nav::OblivionNavMode,
    active_space: fnv_nav::Space,
    phys: Option<&mut nvf_play::phys::PhysState>,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    actor_doors: impl Fn(FormId) -> &'a [u32],
) {
    step_scripted_ai_with_nav_doors_and_portals(
        state,
        dt,
        controls,
        mode,
        active_space,
        phys,
        nav_cache,
        actor_doors,
        |_| &[],
    );
}

/// Steps Oblivion Radiant AI with per-actor authorized local doors AND directed accessible
/// same-cell `XTEL` load-door portals (plus `ALLOW_FALLS` ledge drops).
#[allow(clippy::too_many_arguments)]
pub fn step_scripted_ai_with_nav_doors_and_portals<'a>(
    state: &mut OblivionAiSystemState,
    dt: f32,
    controls: impl Fn(FormId) -> (bool, bool),
    mode: crate::nav::OblivionNavMode,
    active_space: fnv_nav::Space,
    phys: Option<&mut nvf_play::phys::PhysState>,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    actor_doors: impl Fn(FormId) -> &'a [u32],
    actor_portals: impl Fn(FormId) -> &'a [AccessiblePortal],
) {
    step_scripted_ai_with_world_nav(
        state,
        dt,
        controls,
        mode,
        active_space,
        None,
        phys,
        nav_cache,
        actor_doors,
        |_| &[],
        actor_portals,
    );
}

/// Full multi-cell, 3-mode Oblivion AI step wiring shared `PGRI`-stitched `PathGrids`,
/// door-neutral tiled `RuntimeNavMesh`, unified `DoorWait` (closed vs swinging doors),
/// swept physics collide-and-slide locomotion, and `Hybrid` local micro-detour splicing.
#[allow(clippy::too_many_arguments)]
pub fn step_scripted_ai_with_world_nav<'a>(
    state: &mut OblivionAiSystemState,
    dt: f32,
    controls: impl Fn(FormId) -> (bool, bool),
    mode: crate::nav::OblivionNavMode,
    active_space: fnv_nav::Space,
    world_grids: Option<&fnv_nav::pathgrid::PathGrids>,
    mut phys: Option<&mut nvf_play::phys::PhysState>,
    mut nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    actor_doors: impl Fn(FormId) -> &'a [u32],
    actor_swinging_doors: impl Fn(FormId) -> &'a [u32],
    actor_portals: impl Fn(FormId) -> &'a [AccessiblePortal],
) {
    let prev_positions: BTreeMap<FormId, [f32; 3]> =
        state.npcs.iter().map(|(&id, n)| (id, n.pos)).collect();
    let has_loaded_interior_phys = matches!(active_space, fnv_nav::Space::Interior(_))
        && phys.as_deref().is_some_and(|p| p.world.fixed_bounds().is_some());
    // Verify line of sight against loaded world geometry so solid dungeon walls,
    // closed doors, and hills block unprovoked aggro both across exterior grid seams
    // and between separate interior rooms (`B127`), and require an unobstructed
    // physical strike line before releasing melee damage against the player (`H2`).
    let mut cross_cell_los_blocked: BTreeSet<FormId> = BTreeSet::new();
    let mut strike_los_blocked: BTreeSet<FormId> = BTreeSet::new();
    let in_exterior = state.player_in_exterior
        || matches!(state.player_space, Some(fnv_nav::Space::World(_)));
    if in_exterior || has_loaded_interior_phys {
        if let Some(p) = phys.as_deref_mut() {
            let player_height = p.player.as_ref().map_or(128.0, |pl| pl.params.height);
            let player_eye_z = if state.player_sneaking {
                64.0
            } else {
                (player_height * 0.85).clamp(48.0, 112.0)
            };
            let player_torso_z = if state.player_sneaking {
                36.0
            } else {
                (player_height * 0.55).clamp(24.0, 72.0)
            };
            let player_eye = [
                state.player_pos[0],
                state.player_pos[1],
                state.player_pos[2] + player_eye_z,
            ];
            let player_torso = [
                state.player_pos[0],
                state.player_pos[1],
                state.player_pos[2] + player_torso_z,
            ];
            let strike_phys_ready = p.world.fixed_bounds().is_some();
            for (&id, npc) in &state.npcs {
                let in_same_space = if in_exterior {
                    state.loaded_exterior_cells.contains(&npc.cell_id)
                        || same_nav_space(npc.space, npc.cell_id, state.player_space, state.player_cell_id)
                } else {
                    npc.cell_id == state.player_cell_id
                };
                if npc.is_dead || npc.unconscious_timer > 0.0 || !in_same_space {
                    continue;
                }
                let npc_height = nvf_play::phys::npc_params(p.actor_heights.get(&id.0).copied()).height;
                if strike_phys_ready {
                    let sdx = state.player_pos[0] - npc.pos[0];
                    let sdy = state.player_pos[1] - npc.pos[1];
                    let sdz = state.player_pos[2] - npc.pos[2];
                    if sdx.hypot(sdy) <= HOSTILE_MELEE_STRIKE_RANGE + 16.0
                        && sdz.abs() <= WAYPOINT_ARRIVAL_RADIUS + 16.0
                    {
                        let npc_torso = [
                            npc.pos[0],
                            npc.pos[1],
                            npc.pos[2] + (npc_height * 0.55).clamp(16.0, 72.0),
                        ];
                        let sdelta = [
                            player_torso[0] - npc_torso[0],
                            player_torso[1] - npc_torso[1],
                            player_torso[2] - npc_torso[2],
                        ];
                        let sdist = (sdelta[0] * sdelta[0] + sdelta[1] * sdelta[1] + sdelta[2] * sdelta[2]).sqrt();
                        if sdist.is_finite() && sdist > 1.0 {
                            let sunit = [sdelta[0] / sdist, sdelta[1] / sdist, sdelta[2] / sdist];
                            let filter = fnv_phys::Filter { no_actors: true, ..Default::default() };
                            if p.ray(npc_torso, sunit, sdist, filter)
                                .is_some_and(|hit| hit.distance + 1.0 < sdist)
                            {
                                strike_los_blocked.insert(id);
                            }
                        }
                    }
                }
                if state.tactical_flights.contains(&id)
                    || state.calm_to_player_active.contains(&id)
                {
                    continue;
                }
                // `cross_cell_los_blocked` gates unprovoked `Hostile` acquisition and
                // drives lost-sight decay while engaged; skip raycasts for Neutral/Fleeing actors.
                let resisting = npc.is_guard && state.resisting_guards.contains(&id);
                if combat_disposition(
                    npc,
                    &state.player_factions,
                    &state.faction_reactions,
                    state.player_bounty,
                    CombatDispositionFlags {
                        resisting,
                        awareness_combat: state.awareness_player_combat.contains(&id),
                        ..Default::default()
                    },
                ) != OblivionCombatDisposition::Hostile
                {
                    continue;
                }
                let max_los_dist = if npc.provoked
                    || npc.combat_target_player
                    || state.awareness_player_combat.contains(&id)
                {
                    HOSTILE_PROVOKED_RANGE
                } else {
                    HOSTILE_DETECT_RANGE
                };
                let npc_eye_z = (npc_height * 0.85).clamp(24.0, 112.0);
                let npc_eye = [npc.pos[0], npc.pos[1], npc.pos[2] + npc_eye_z];
                let delta = [
                    player_eye[0] - npc_eye[0],
                    player_eye[1] - npc_eye[1],
                    player_eye[2] - npc_eye[2],
                ];
                let dist = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
                if !dist.is_finite() || dist <= 8.0 || dist > max_los_dist {
                    continue;
                }
                let unit = [delta[0] / dist, delta[1] / dist, delta[2] / dist];
                let filter = fnv_phys::Filter { no_actors: true, ..Default::default() };
                if p.ray(npc_eye, unit, dist, filter)
                    .is_some_and(|hit| hit.distance + 8.0 < dist)
                {
                    cross_cell_los_blocked.insert(id);
                }
            }
        }
    }
    let auto_door_dist = state.auto_door_activate_distance();
    // Before the route closure borrows physics, prove nearby stands for
    // this planning pass only. Accepted motion gets a fresh query below.
    let mut stands = BTreeMap::new();
    if let Some(p) = phys.as_deref_mut() {
        let subs = world_grids.map(|g| g.subspaces_in(active_space)).filter(|s| !s.is_empty())
            .or_else(|| state.subspaces.get(&active_space).map(Vec::as_slice)).unwrap_or_default();
        for (&id, npc) in &state.npcs {
            if let Some(point) = supported_travel_point(npc, p, active_space, subs) {
                stands.insert(id,point);
            }
        }
    }
    let state_subspaces = std::mem::take(&mut state.subspaces);

    let default_portal_dz = if phys.is_some() {
        let p = nvf_play::phys::npc_params(None);
        p.stair_step_height.max(p.step_height)
    } else {
        96.0
    };
    let actor_portal_dz: std::collections::HashMap<FormId, f32> = phys
        .as_deref()
        .filter(|p| !p.actor_heights.is_empty())
        .map(|p| {
            state
                .npcs
                .keys()
                .filter_map(|&id| {
                    let h = p.actor_heights.get(&id.0).copied()?;
                    let params = nvf_play::phys::npc_params(Some(h));
                    Some((id, params.stair_step_height.max(params.step_height)))
                })
                .collect()
        })
        .unwrap_or_default();

    // The live Hybrid host relinquishes the shared tile mutex before this
    // call. A caller already lending a cache must never acquire it again.
    let can_schedule = nav_cache.is_none() && mode == crate::nav::OblivionNavMode::Hybrid
        && matches!(active_space, fnv_nav::Space::World(_)) && state.exterior.enabled();
    let mut refused = std::mem::take(&mut state.refused_starts);
    let stamp = phys
        .as_deref()
        .filter(|_| has_loaded_interior_phys && mode == crate::nav::OblivionNavMode::Hybrid)
        .map(|p| {
            (
                (
                    active_space,
                    p.travel_serial,
                    p.ref_cell_or_created_rev(),
                    p.refs_built,
                    p.collision_rev(),
                    p.cells.len(),
                ),
                state.pathgrids.generation(),
            )
        });
    refused.retain(|id, r| {
        stamp == Some(r.stamp)
            && state
                .npcs
                .get(id)
                .is_some_and(|npc| !npc.is_dead && Vec3::from(npc.pos).distance(r.origin.into()) <= 1.)
    });
    let mut fleet = std::mem::take(&mut state.exterior);
    let runtime_ext_budgeted = mode == crate::nav::OblivionNavMode::RuntimeNavMesh
        && matches!(active_space, fnv_nav::Space::World(_));
    let runtime_plan_budget_start = std::time::Instant::now();
    let mut runtime_plans_this_frame: usize = 0;
    const RUNTIME_EXT_MAX_PLANS_PER_FRAME: usize = 2;
    const RUNTIME_EXT_PLAN_BUDGET_MS: f32 = 2.0;
    step_scripted_ai_with_planner(
        state,
        dt,
        &controls,
        true,
        // Hybrid and RuntimeNavMesh exterior planning already consider verified
        // routes; enable `failed_replan_cooldown` so unreachable/deferred actors
        // never hammer A* every frame.
        has_loaded_interior_phys
            || (matches!(
                mode,
                crate::nav::OblivionNavMode::Hybrid | crate::nav::OblivionNavMode::RuntimeNavMesh
            ) && matches!(active_space, fnv_nav::Space::World(_))),
        &cross_cell_los_blocked,
        &strike_los_blocked,
        default_portal_dz,
        &actor_portal_dz,
        &stands,
        |grids, actor_id, cell_id, from, to, blocked_edges, allow_falls| {
            if runtime_ext_budgeted
                && (runtime_plans_this_frame >= RUNTIME_EXT_MAX_PLANS_PER_FRAME
                    || (runtime_plans_this_frame > 0
                        && runtime_plan_budget_start.elapsed().as_secs_f32() * 1000.0
                            >= RUNTIME_EXT_PLAN_BUDGET_MS))
            {
                return (None, "runtime_navmesh", to, true);
            }
            if runtime_ext_budgeted {
                runtime_plans_this_frame += 1;
            }
            let grid = grids.get(&cell_id);
            let (space, in_loaded_space) = match active_space {
                fnv_nav::Space::Interior(c) if c == cell_id => (active_space, true),
                fnv_nav::Space::World(_) => (active_space, true),
                _ => (fnv_nav::Space::Interior(cell_id), false),
            };
            let subspaces: &[fnv_nav::pathgrid::SubSpaceVolume] = world_grids
                .map(|wg| wg.subspaces_in(space))
                .filter(|s| !s.is_empty())
                .or_else(|| state_subspaces.get(&space).map(Vec::as_slice))
                .unwrap_or(&[]);
            let closed_doors = actor_doors(actor_id);
            let swinging = actor_swinging_doors(actor_id);
            let mut exclude_buf = Vec::new();
            let exclude: &[u32] = if swinging.is_empty() {
                closed_doors
            } else {
                exclude_buf.extend_from_slice(closed_doors);
                for &d in swinging {
                    if !exclude_buf.contains(&d) {
                        exclude_buf.push(d);
                    }
                }
                &exclude_buf
            };
            let portals: Vec<_> = actor_portals(actor_id).iter().copied()
                .filter(|p| p.dest_cell == cell_id).collect();
            let (actor_radius, actor_height) = match phys.as_deref() {
                Some(p) => {
                    let params = nvf_play::phys::npc_params(p.actor_heights.get(&actor_id.0).copied());
                    let r = p.actor_block_radii.get(&actor_id.0).copied().unwrap_or(params.radius);
                    let h = params.height.max(r * 2.0);
                    (r, h)
                }
                None => (22.0, 128.0),
            };
            let walk_to = if in_loaded_space {
                if let Some(p) = phys.as_deref_mut() {
                    crate::steering::resolve_walkable_target_pos(p, from, to, exclude)
                } else {
                    to
                }
            } else {
                to
            };
            if let (true, Some(p), Some(wg)) = (can_schedule, phys.as_deref_mut(), world_grids) {
                return fleet.plan(
                    actor_id, grid, wg, space, from, walk_to, p, exclude, blocked_edges,
                    &portals, allow_falls, actor_radius, actor_height, subspaces,
                );
            }
            // The short edge TTL suppresses transient contacts. After a failed
            // search, retain only this actor's stationary start refusal, never a
            // whole anchor or a downstream edge. Recheck routes on normal cadence.
            let context = stamp.filter(|_| in_loaded_space && grid.is_some());
            let saved = refused
                .remove(&actor_id)
                .filter(|r| context.is_some_and(|k| r.current(from, to, k)));
            let mut retained;
            let blocked_edges = if let Some(old) = &saved {
                retained = blocked_edges.to_vec();
                if !edge_matches_blocked_memory(old.edge.0, old.edge.1, &retained) {
                    retained.push(old.edge);
                }
                &retained[..]
            } else {
                blocked_edges
            };
            let (route, src, bake_deferred) = plan_npc_route_with_memory(
                mode,
                grid,
                world_grids,
                space,
                from,
                walk_to,
                if in_loaded_space { phys.as_deref_mut() } else { None },
                if in_loaded_space { nav_cache.as_deref_mut() } else { None },
                exclude,
                blocked_edges,
                &portals,
                allow_falls,
                actor_radius,
                actor_height,
                subspaces,
            );
            if let Some((key, &edge)) = context.zip(
                blocked_edges
                    .iter()
                    .rev()
                    .find(|&&(a, _, ttl)| ttl > 0. && Vec3::from(a).distance(from.into()) <= 1.),
            ) {
                let repeats = route
                    .as_ref()
                    .and_then(|r| r.waypoints.first())
                    .is_some_and(|&wp| edge_matches_blocked_memory(from, wp, blocked_edges));
                if route.is_none() || repeats {
                    refused.insert(
                        actor_id,
                        RefusedStart {
                            origin: saved.map_or(from, |s| s.origin),
                            objective: to,
                            stamp: key,
                            edge,
                        },
                    );
                    return (None, src, walk_to, bake_deferred);
                }
            }
            (route, src, walk_to, bake_deferred)
        },
    );
    state.exterior = fleet;
    state.refused_starts = refused;
    state.subspaces = state_subspaces;

    separate_with_physics(state, dt, |id| controls(id).0, phys.as_deref_mut());

    // A streamed-out landing cannot authorize an airborne step.
    for (&id, npc) in &mut state.npcs {
        if npc.active_drop.is_some() && (phys.is_none() || matches!(active_space, fnv_nav::Space::Interior(c) if c != npc.cell_id)) {
            npc.pos = prev_positions[&id];
            reset_portal_route(npc);
            npc.last_step_rejected = true;
        }
    }
    // Validate/steer live motion with physics BEFORE finalizing tentative package completions,
    // so rejected steps across walls or closed doors never emit premature `Done` or activation.
    if let Some(p) = phys.as_deref_mut() {
        let live_poses: Vec<(FormId, Option<fnv_nav::Space>, u32, [f32; 3])> = state
            .npcs
            .values()
            .filter(|n| !n.is_dead && n.unconscious_timer <= 0.0)
            .map(|n| (n.form_id, n.space, n.cell_id, n.pos))
            .collect();
        // Spatial hash grid for O(N) `nearby_actors` lookup (bucket = 128u > max crowd_radius 56u).
        const NEARBY_BUCKET: f32 = 128.0;
        let bucket_of = |pos: [f32; 3]| -> (i32, i32) {
            (
                (pos[0] / NEARBY_BUCKET).floor() as i32,
                (pos[1] / NEARBY_BUCKET).floor() as i32,
            )
        };
        let mut nearby_grid: std::collections::HashMap<(i32, i32), Vec<usize>> =
            std::collections::HashMap::with_capacity(live_poses.len());
        for (idx, &(_, _, _, pos)) in live_poses.iter().enumerate() {
            if pos[0].is_finite() && pos[1].is_finite() {
                nearby_grid.entry(bucket_of(pos)).or_default().push(idx);
            }
        }
        // Precompute leader -> transitive followers in O(escorts) instead of O(N^2).
        let (_, follower_map) = compute_follower_maps(&state.npcs);
        let ids: Vec<FormId> = state.npcs.keys().copied().collect();
        let mut nearby: Vec<[f32; 3]> = Vec::new();
        for id in ids {
            let (off, _) = controls(id);
            if off {
                continue;
            }
            let Some(&prev_pos) = prev_positions.get(&id) else {
                continue;
            };
            let Some(npc) = state.npcs.get_mut(&id) else {
                continue;
            };
            if npc.is_dead || npc.unconscious_timer > 0.0 || npc.recoil_timer > 0.0 {
                continue;
            }
            let in_active_space = match active_space {
                fnv_nav::Space::Interior(c) => npc.cell_id == c,
                fnv_nav::Space::World(w) => npc.space.is_none_or(|s| s == fnv_nav::Space::World(w)),
            };
            if !in_active_space {
                continue;
            }
            let my_followers = follower_map.get(&id);
            let is_moving_leader = !npc.path_waypoints.is_empty()
                || npc.local_package_goal().is_some_and(|t| {
                    (t[0] - npc.pos[0]).hypot(t[1] - npc.pos[1]) > WAYPOINT_ARRIVAL_RADIUS
                });
            let npc_ext_loaded = state.player_in_exterior
                && state.loaded_exterior_cells.contains(&npc.cell_id);
            nearby.clear();
            if npc.pos[0].is_finite() && npc.pos[1].is_finite() {
                let (bx, by) = bucket_of(npc.pos);
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        let Some(indices) = nearby_grid.get(&(bx + dx, by + dy)) else {
                            continue;
                        };
                        for &idx in indices {
                            let (oid, ospace, cid, pos) = live_poses[idx];
                            if oid == id {
                                continue;
                            }
                            let same_space = same_nav_space(ospace, cid, npc.space, npc.cell_id)
                                || (npc_ext_loaded && state.loaded_exterior_cells.contains(&cid));
                            if same_space
                                && !(is_moving_leader
                                    && my_followers.is_some_and(|fs| fs.contains(&oid)))
                            {
                                nearby.push(pos);
                            }
                        }
                    }
                }
            }
            let doors = actor_doors(id);
            let swinging = actor_swinging_doors(id);
            let active_subs = state
                .subspaces
                .get(&active_space)
                .map_or(&[][..], Vec::as_slice);
            let (_steered, door_to_open) = apply_npc_live_steering_with_doors(
                mode,
                npc,
                prev_pos,
                dt,
                p,
                &nearby,
                doors,
                swinging,
                auto_door_dist,
                nav_cache.as_deref_mut(),
                active_space,
                active_subs,
            );
            if let Some(door_id) = door_to_open {
                state.pending_door_activations.push((id, door_id));
            }
            // Sustained stall recovery on active routes (never ticking while cleanly holding in `DoorWait`).
            if !npc.path_waypoints.is_empty() && npc.waiting_door.is_none() && dt.is_finite() && dt > 0.0 {
                // A vertical descent is progress even when the horizontal position is fixed.
                let moved = Vec3::from(npc.pos).distance(npc.nav_stall_anchor.into());
                if moved >= 16.0 || (npc.nav_stall_anchor == [0.0; 3] && npc.nav_stall_timer == 0.0) {
                    npc.nav_stall_anchor = npc.pos;
                    npc.nav_stall_timer = 0.0;
                } else {
                    npc.nav_stall_timer += dt;
                    if npc.nav_stall_timer >= 1.5 {
                        if let Some(&stuck_wp) = npc.path_waypoints.get(npc.waypoint_idx) {
                            record_blocked_edge(npc, npc.pos, stuck_wp);
                        }
                        let mut spliced = false;
                        if mode == crate::nav::OblivionNavMode::Hybrid {
                            if let Some(cache) = nav_cache.as_deref_mut() {
                                let mut excludes = doors.to_vec();
                                for &d in swinging {
                                    if !excludes.contains(&d) {
                                        excludes.push(d);
                                    }
                                }
                                let subs = state
                                    .subspaces
                                    .get(&active_space)
                                    .map_or(&[][..], Vec::as_slice);
                                spliced = splice_npc_hybrid_detour(
                                    npc,
                                    active_space,
                                    p,
                                    cache,
                                    &excludes,
                                    subs,
                                );
                            }
                        }
                        if !spliced {
                            npc.path_waypoints.clear();
                            npc.waypoint_idx = 0;
                            npc.interaction_recovery_active = false;
                            npc.combat_repath_cooldown = 0.0;
                        }
                        npc.nav_stall_timer = 0.0;
                        npc.nav_stall_anchor = npc.pos;
                    }
                }
            } else {
                npc.nav_stall_timer = 0.0;
                npc.nav_stall_anchor = npc.pos;
            }
        }
    }

    // Requests are speculative until the host validates against the live world.
    // Do not let a rejected approach report completion or request a crossing.
    let mut passengers = Vec::new();
    state.pending_door_transitions.retain(|(id, cell, pos)| {
        let Some(npc) = state.npcs.get_mut(id) else { return false };
        npc.tentative_arrival = None;
        let source = state.pending_door_transition_refs.get(id).copied();
        let portal = source.and_then(|door_ref| {
            actor_portals(*id).iter().find(|p| {
                p.door_ref == door_ref && p.dest_cell == *cell && p.to_pos == *pos
            }).copied()
        });
        let Some(edge) = portal.filter(|&p| phys.as_deref_mut().is_some_and(|world| portal_reachable(npc, p, world))) else {
            reset_portal_route(npc);
            state.pending_door_transition_refs.remove(id);
            return false;
        };
        // Both actors must physically reach the same authorized load
        // door. Each request is revalidated independently by the host.
        if let Some(target) = npc.escort_target.filter(|_| npc.escort_limits.is_some()) {
            if let Some(other) = state.npcs.get(&target).filter(|n| n.guided_by.is_some_and(|(guide, _)| guide == *id)) {
                let access = actor_portals(target).iter().copied().find(|p| {
                    Some(p.door_ref) == source && p.dest_cell == *cell && p.to_pos == *pos
                });
                if !access.zip(phys.as_deref_mut()).is_some_and(|(edge, world)| portal_reachable(other, edge, world)) {
                    state.pending_door_transition_refs.remove(id);
                    return false;
                }
                passengers.push((target, *cell, *pos));
                state.pending_door_transition_refs.insert(target, edge.door_ref);
            }
        }
        true
    });
    state.pending_door_transitions.extend(passengers);
    finalize_loaded_completions(state, phys, active_space, world_grids);
}

fn companion_near(
    npc: &OblivionNpcAiState,
    companion: Option<(Option<fnv_nav::Space>, u32, [f32; 3])>,
    distance: f32,
) -> bool {
    companion.is_some_and(|(space, cell, pos)| {
        same_nav_space(npc.space, npc.cell_id, space, cell)
            && Vec3::from(npc.pos).distance(pos.into()) <= distance
    })
}

impl OblivionNpcAiState {
    /// The leg in this space ends at the authorized departure, never at
    /// the coordinates of a marker on the far side of a load door.
    pub fn local_package_goal(&self) -> Option<[f32; 3]> {
        if self.target_in_current_world || self.package_target_cell.is_none_or(|c| c == self.cell_id) {
            self.package_target_pos
        } else {
            self.cross_cell_door_pos
        }
    }
}

/// Distinguish a point destination from a broad location, actor, or
/// furniture approach. Keep a small physical tolerance at zero radius.
pub(crate) fn travel_point_radius(
    game: &fnv_game::Game<'_>,
    def: &fnv_game::package::PackageDef,
) -> Option<f32> {
    if def.ty != fnv_game::package::PackageType::Travel {
        return None;
    }
    marker_arrival_radius(game, def)
}

fn marker_arrival_radius(
    game: &fnv_game::Game<'_>,
    def: &fnv_game::package::PackageDef,
) -> Option<f32> {
    use fnv_game::package::LocationKind;
    if !game.is_oblivion() {
        return None;
    }
    let loc = def.location?;
    let LocationKind::NearReference(Some(target)) = loc.kind else {
        return None;
    };
    let placed = game.world.placed.get(target)?;
    (game.present(target)
        && game.world.forms.sig(placed.base) == Some(*b"STAT")
        && (0..WAYPOINT_ARRIVAL_RADIUS as i32).contains(&loc.radius))
    .then_some((loc.radius as f32).max(8.))
}

/// Live package eligibility only. Never store a snapped destination in AI state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TravelSupport {
    #[default]
    Ordinary,
    Unavailable,
    Walker,
}

fn travel_support(game: &fnv_game::Game<'_>, npc: &OblivionNpcAiState) -> TravelSupport {
    use fnv_game::package::{LocationKind, PackageType};
    if !game.is_oblivion() || npc.current_package != Some(OblivionPackageType::Travel) {
        return TravelSupport::Ordinary;
    }
    let Some(def) = npc
        .authoritative_package_id
        .and_then(|p| game.package_def(&p))
    else {
        return TravelSupport::Ordinary;
    };
    let Some(loc) = def.location.filter(|l| {
        def.ty == PackageType::Travel && (0..WAYPOINT_ARRIVAL_RADIUS as i32).contains(&l.radius)
    }) else {
        return TravelSupport::Ordinary;
    };
    let LocationKind::NearReference(Some(id)) = loc.kind else {
        return TravelSupport::Ordinary;
    };
    let Some(r) = game.world.placed.get(id) else {
        // A valid runtime-created target is not a placed point marker.
        return if id.is_dynamic() && game.present(id) {
            TravelSupport::Ordinary
        } else {
            TravelSupport::Unavailable
        };
    };
    let Some(sig) = game.world.forms.sig(r.base) else {
        return TravelSupport::Unavailable;
    };
    if sig != *b"STAT" {
        return TravelSupport::Ordinary;
    }
    let Some(cell) = game.cell_of(id) else {
        return TravelSupport::Unavailable;
    };
    if !game.present(id) {
        return TravelSupport::Unavailable;
    }
    let motion = game.motion(npc.form_id);
    if !motion.swimming
        && !motion.in_air
        && !game.is_dead(npc.form_id)
        && npc.package_target_ref == Some(id)
        && npc.package_target_pos == Some(game.world.peek(id).map_or(r.pos, |s| s.pos))
        && npc.package_target_cell == Some(cell.0)
        && npc.space == Some(cell_space(game, cell.0))
        && game.present(npc.form_id)
        && !game.flies(npc.form_id)
        && !game.aquatic_actor(npc.form_id)
        && (!npc.is_creature || game.keeps_out_of_water(npc.form_id))
    {
        TravelSupport::Walker
    } else {
        TravelSupport::Ordinary
    }
}

/// Reconcile a nearby raised marker with walking feet only on a single
/// continuous floor. No steering offsets, ignored doors or stair-edge snaps.
fn supported_travel_point(
    npc: &OblivionNpcAiState,
    phys: &mut nvf_play::phys::PhysState,
    space: fnv_nav::Space,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<[f32; 3]> {
    let radius = npc.travel_radius?;
    let marker = npc.package_target_pos?;
    let feet = npc.pos;
    let xy = (feet[0] - marker[0]).hypot(feet[1] - marker[1]);
    let rise = marker[2] - feet[2];
    if npc.travel_support != TravelSupport::Walker
        || npc.current_package != Some(OblivionPackageType::Travel)
        || npc.space != Some(space)
        || npc.is_dead
        || npc.unconscious_timer > 0.
        || npc.guided_by.is_some()
        || npc.active_drop.is_some()
        || !npc.planned_drops.is_empty()
        || npc.airborne_recovery_active
        || npc.same_cell_door.is_some()
        || npc.waiting_door.is_some()
        || npc.cross_cell_door_ref.is_some()
        || npc.cross_cell_door_pos.is_some()
        || npc.cross_cell_dest.is_some()
        || npc.combat_route_active
        || !(npc.target_in_current_world || npc.package_target_cell == Some(npc.cell_id))
        || !xy.is_finite()
        || !radius.is_finite()
        || radius >= WAYPOINT_ARRIVAL_RADIUS
        || xy > radius
        || !rise.is_finite()
        || rise <= 0.
        || xy.hypot(rise) <= radius
    {
        return None;
    }
    use nvf_play::phys::cells::Space as Loaded;
    match (space, phys.space) {
        (fnv_nav::Space::Interior(c), Loaded::Interior(i)) if c == i && i == npc.cell_id => {}
        (fnv_nav::Space::World(w), Loaded::Exterior) if w == phys.worldspace => {}
        _ => return None,
    }
    let id = npc.form_id.0;
    let params = nvf_play::phys::npc_params(phys.actor_heights.get(&id).copied());
    let width = phys
        .actor_block_radii
        .get(&id)
        .copied()
        .unwrap_or(params.radius);
    let height = params.height.max(width * 2.);
    let step = params.stair_step_height.max(params.step_height);
    let skin = params.skin;
    if rise > step
        || !phys.ready_at(feet)
        || !phys.ready_at(marker)
        || phys.world.fixed_bounds().is_none()
        || phys.npcs.get(&id).is_some_and(|n| {
            !n.ch.grounded || n.ch.swimming || n.jump || n.ch.vertical_speed.abs() > skin
        })
        || phys
            .world
            .water_surface_for(feet)
            .is_some_and(|z| z - feet[2] >= params.swim_depth)
        || !fnv_nav::PathGrids::segment_respects_subspaces(subs, feet, marker)
    {
        return None;
    }

    let mut filter = crate::locomotion::npc_movement_filter(&[]);
    filter.no_dynamic = false;
    let q = phys.world.queries_no_hitvol();
    let floor = q.ray(marker, [0., 0., -1.], step + skin, &filter)?;
    let normal = crate::locomotion::NPC_MIN_WALKABLE_NORMAL_Z;
    if floor.normal[2] < normal || (floor.point[2] - feet[2]).abs() > skin {
        return None;
    }
    let stand = [marker[0], marker[1], floor.point[2]];
    if !fnv_nav::PathGrids::segment_respects_subspaces(subs, feet, stand) {
        return None;
    }
    // Confirm support under the accepted actor and across the short join.
    // Start each ray at marker height so a thin second layer vetoes the join.
    let steps = xy.ceil().max(1.) as usize;
    for i in 0..steps {
        let at = Vec3::from(feet).lerp(stand.into(), i as f32 / steps as f32);
        let hit = q.ray([at.x, at.y, marker[2]], [0., 0., -1.], step + skin, &filter)?;
        if hit.normal[2] < normal || (hit.point[2] - at.z).abs() > skin {
            return None;
        }
    }
    // The vertical sweep starts at the marker. Also check the head
    // column from the floor, including solids enclosing the marker.
    if q.ray(
        [stand[0], stand[1], stand[2] + skin],
        [0., 0., 1.],
        height - skin,
        &filter,
    )
    .is_some()
    {
        return None;
    }
    let raised = |p: [f32; 3]| [p[0], p[1], p[2] + skin];
    if q.sweep_capsule(marker, raised(stand), width, height, &filter)
        .is_some()
        || q.sweep_capsule(raised(feet), raised(stand), width, height, &filter)
            .is_some()
    {
        return None;
    }
    (Vec3::from(feet).distance(stand.into()) <= radius).then_some(stand)
}

fn travel_at_goal(npc: &OblivionNpcAiState, radius: f32) -> bool {
    (npc.target_in_current_world || npc.package_target_cell == Some(npc.cell_id))
        && npc
            .package_target_pos
            .is_some_and(|p| Vec3::from(npc.pos).distance(p.into()) <= radius)
}

fn escort_marker_reached(pos: [f32; 3], dest: [f32; 3], radius: f32) -> bool {
    (dest[0] - pos[0]).hypot(dest[1] - pos[1]) <= radius
        && (dest[2] - pos[2]).abs() <= radius.max(96.)
}

fn escort_at_goal(npc: &OblivionNpcAiState, radius: f32) -> bool {
    (npc.target_in_current_world || npc.package_target_cell == Some(npc.cell_id))
        && npc.package_target_pos.is_some_and(|dest| escort_marker_reached(npc.pos, dest, radius))
}

/// A tabletop can obscure the low torso ray even at an otherwise valid
/// stand. Require the elevated cast to hit the actual reference first,
/// including clearance up the actor's body. Never accept a miss.
fn raised_hand_clear(
    phys: &mut nvf_play::phys::PhysState,
    feet: [f32; 3],
    target: [f32; 3],
    id: FormId,
    height: f32,
) -> bool {
    if !use_item_at_target_reached(feet, target) || target[2] <= feet[2] + 48. {
        return false;
    }
    let mut filter = crate::steering::static_nav_filter(&[], &[]);
    filter.no_dynamic = false;
    let q = phys.world.queries_no_hitvol();
    let lift = height * 0.7;
    let origin = Vec3::from(feet) + Vec3::Z * lift;
    let delta = Vec3::from(target) + Vec3::Z - origin;
    lift > 48.
        && q.ray(
            [feet[0], feet[1], feet[2] + 1.],
            [0., 0., 1.],
            lift - 1.,
            &filter,
        )
        .is_none()
        && q.ray(
            origin.into(),
            delta.normalize_or_zero().into(),
            delta.length(),
            &filter,
        )
        .is_some_and(|h| matches!(h.owner,fnv_phys::Owner::Ref{form_id,..} if form_id==id.0))
}

/// Finish a nearby interaction from supported ground, not the surface
/// underneath the object's pivot. Preview the same swept body used live.
fn hand_approach(
    phys: &mut nvf_play::phys::PhysState,
    npc: &OblivionNpcAiState,
    subs: &[fnv_nav::pathgrid::SubSpaceVolume],
) -> Option<[f32; 3]> {
    let id = npc.package_target_ref?;
    let target = npc.package_target_pos?;
    if !use_item_at_approach_valid(npc.pos, target)
        || target[2] <= npc.pos[2] + 48.
        || target[2] - npc.pos[2] > 96.
    {
        return None;
    }
    let body = nvf_play::phys::npc_params(phys.actor_heights.get(&npc.form_id.0).copied());
    let radius = phys
        .actor_block_radii
        .get(&npc.form_id.0)
        .copied()
        .unwrap_or(body.radius);
    let height = body.height.max(radius * 2.);
    let dir = (Vec3::from(target) - Vec3::from(npc.pos))
        .truncate()
        .try_normalize()?;
    let mut pos = npc.pos;
    for _ in 0..20 {
        let to = (Vec3::from(pos) + (dir * 4.).extend(0.)).into();
        let step = crate::locomotion::step_npc_swept(phys, pos, to, radius, height, &[], &[]);
        if step.blocked
            || step.hit_owner.is_some()
            || !fnv_nav::pathgrid::PathGrids::segment_respects_subspaces(subs, pos, step.pos)
        {
            return None;
        }
        pos = step.pos;
        if (target[0] - pos[0]).hypot(target[1] - pos[1])
            <= WAYPOINT_ARRIVAL_RADIUS - INTERACTION_RECOVERY_ARRIVAL_RADIUS
        {
            return raised_hand_clear(phys, pos, target, id, height).then_some(pos);
        }
    }
    None
}

#[cfg(test)]
fn finalize_package_completions(
    state: &mut OblivionAiSystemState,
    phys: Option<&mut nvf_play::phys::PhysState>,
    active_space: fnv_nav::Space,
) {
    finalize_loaded_completions(state, phys, active_space, None);
}

fn finalize_loaded_completions(
    state: &mut OblivionAiSystemState,
    mut phys: Option<&mut nvf_play::phys::PhysState>,
    active_space: fnv_nav::Space,
    grids: Option<&fnv_nav::PathGrids>,
) {
    let subs = grids.map(|g| g.subspaces_in(active_space)).filter(|s| !s.is_empty())
        .or_else(|| state.subspaces.get(&active_space).map(Vec::as_slice)).unwrap_or_default();
    let actor_ids: BTreeSet<FormId> = state
        .npcs
        .keys()
        .copied()
        .chain(std::iter::once(FormId::PLAYER_REF))
        .collect();
    let ids: Vec<FormId> = state.npcs.keys().copied().collect();
    for id in ids {
        // Check both accepted poses after collision resolution, not just the
        // positions the planner predicted at the beginning of the frame.
        let companion = state.npcs[&id].escort_target.and_then(|target| {
            if target == FormId::PLAYER_REF {
                Some((state.player_space, state.player_cell_id, state.player_pos))
            } else {
                state.npcs.get(&target).filter(|n| !n.is_dead).map(|n| (n.space, n.cell_id, n.pos))
            }
        });
        let Some(npc) = state.npcs.get_mut(&id) else {
            continue;
        };
        let Some((active_pkg, mut follow_done)) = npc.tentative_arrival.take() else {
            continue;
        };
        if npc.last_step_rejected || npc.is_dead || npc.unconscious_timer > 0.0 {
            continue;
        }
        // A local Wander leg ends at its chosen waypoint, not at the
        // package centre. It never completes the continuous package.
        if active_pkg == Some(OblivionPackageType::Wander) && npc.cross_cell_door_ref.is_none() {
            npc.wander.arrive(id);
            continue;
        }
        // Revalidate final accepted position against current destination so rejected or
        // deflected motion cannot fire `OnPackageDone` or `activate_package`.
        let arrived_valid = if npc.travel_support == TravelSupport::Unavailable {
            false
        } else if let Some(radius) = npc.travel_radius {
            travel_at_goal(npc, radius) || phys.as_deref_mut().is_some_and(|p|
                supported_travel_point(npc, p, active_space, subs).is_some())
        } else if let Some(radius) = npc.delivery_radius {
            escort_at_goal(npc, radius)
        } else if let Some((distance, radius)) = npc.escort_limits {
            companion_near(npc, companion, distance) && escort_at_goal(npc, radius)
                && (npc.escort_target == Some(FormId::PLAYER_REF)
                    || companion.zip(phys.as_deref_mut()).is_none_or(|((_, _, pos), world)| {
                        crate::steering::capsule_corridor_clear(world, npc.pos, pos, 16., 96., &[])
                    }))
        } else if active_pkg == Some(OblivionPackageType::Follow) {
            follow_done = (npc.target_in_current_world || npc.package_target_cell == Some(npc.cell_id))
                && npc
                    .follow_radius
                    .zip(npc.package_target_pos)
                    .is_some_and(|(radius, pos)| {
                        bevy::math::Vec3::from(npc.pos).distance(pos.into())
                            <= radius.max(WAYPOINT_ARRIVAL_RADIUS)
                    });
            follow_done
        } else if active_pkg == Some(OblivionPackageType::Ambush) {
            let at_spot = npc.package_target_pos.is_none_or(|dest| {
                let horiz = (dest[0] - npc.pos[0]).hypot(dest[1] - npc.pos[1]);
                let dz = (dest[2] - npc.pos[2]).abs();
                horiz <= WAYPOINT_ARRIVAL_RADIUS && dz <= 96.0
            });
            let near_player = (same_nav_space(npc.space, npc.cell_id, state.player_space, state.player_cell_id)
                || (state.player_in_exterior && state.loaded_exterior_cells.contains(&npc.cell_id)))
                && {
                let d2 = (state.player_pos[0] - npc.pos[0]).powi(2)
                    + (state.player_pos[1] - npc.pos[1]).powi(2)
                    + (state.player_pos[2] - npc.pos[2]).powi(2);
                d2.is_finite() && d2 <= 320.0 * 320.0
            };
            at_spot && near_player
        } else if let Some(dest) = npc.package_target_pos {
            let same_cell = npc.target_in_current_world || npc.package_target_cell.is_none_or(|c| c == npc.cell_id);
            if active_pkg == Some(OblivionPackageType::UseItemAt) {
                same_cell && use_item_at_target_reached(npc.pos, dest)
            } else {
                let horiz = (dest[0] - npc.pos[0]).hypot(dest[1] - npc.pos[1]);
                let dz = (dest[2] - npc.pos[2]).abs();
                same_cell && horiz <= WAYPOINT_ARRIVAL_RADIUS && dz <= 96.0
            }
        } else {
            true
        };
        if !arrived_valid {
            if active_pkg == Some(OblivionPackageType::UseItemAt)
                && active_space == fnv_nav::Space::Interior(npc.cell_id)
                && npc.package_target_cell == Some(npc.cell_id)
                && npc.same_cell_door.is_none()
                && npc.planned_drops.is_empty()
                && npc.path_waypoints.is_empty()
            {
                let subs = state
                    .subspaces
                    .get(&active_space)
                    .map_or(&[][..], Vec::as_slice);
                if let Some(stand) = phys
                    .as_deref_mut()
                    .and_then(|p| hand_approach(p, npc, subs))
                {
                    npc.path_waypoints.push(stand);
                    npc.waypoint_idx = 0;
                    npc.interaction_recovery_active = true;
                }
            }
            continue;
        }
        // [design] Do not fabricate OnPackageDone for UseItemAt when PTDT target ref is absent.
        if active_pkg == Some(OblivionPackageType::UseItemAt) && npc.package_target_ref.is_none() {
            continue;
        }
        if holds_open_find_object_actor(active_pkg, npc) {
            continue;
        }
        if matches!(
            active_pkg,
            Some(OblivionPackageType::UseItemAt | OblivionPackageType::Find)
        ) {
            let reachable = !matches!(active_space, fnv_nav::Space::Interior(cell) if cell != npc.cell_id)
                && npc
                    .package_target_pos
                    .zip(phys.as_deref_mut())
                    .is_some_and(|(target, p)| {
                        crate::steering::interaction_clear(
                            p,
                            npc.pos,
                            target,
                            npc.package_target_ref,
                        ) || active_pkg == Some(OblivionPackageType::UseItemAt)
                            && active_space == fnv_nav::Space::Interior(npc.cell_id)
                            && npc.package_target_ref.is_some_and(|id| {
                                let height = nvf_play::phys::npc_params(
                                    p.actor_heights.get(&npc.form_id.0).copied(),
                                )
                                .height;
                                raised_hand_clear(p, npc.pos, target, id, height)
                            })
                    });
            if !reachable {
                npc.path_waypoints.clear();
                npc.waypoint_idx = 0;
                npc.interaction_recovery_active = false;
                if let Some((target, p)) = npc.package_target_pos.zip(phys.as_deref_mut()) {
                    let already_rejected = npc
                        .rejected_interaction_stands
                        .iter()
                        .any(|&r| Vec3::from(r).distance(npc.pos.into()) <= INTERACTION_RECOVERY_ARRIVAL_RADIUS);
                    if !already_rejected
                        && npc.rejected_interaction_stands.len() < MAX_REJECTED_INTERACTION_STANDS
                    {
                        npc.rejected_interaction_stands.push(npc.pos);
                        if let Some(waypoints) = find_clear_interaction_stand(
                            p,
                            npc.pos,
                            target,
                            npc.package_target_ref,
                            &[],
                            &npc.rejected_interaction_stands,
                        ) {
                            npc.path_waypoints = waypoints;
                            npc.waypoint_idx = 0;
                            npc.interaction_recovery_active = true;
                        }
                    }
                }
                continue;
            }
            npc.rejected_interaction_stands.clear();
            npc.interaction_recovery_active = false;
        }
        if let Some(pkg_id) = npc.authoritative_package_id {
            if (follow_done || active_pkg.is_some_and(package_has_done_state))
                && npc.reported_goal_met_pkg != Some(pkg_id)
            {
                npc.reported_goal_met_pkg = Some(pkg_id);
                if state.completed_daily_day.is_none() {
                    state.completed_daily_day = state.current_calendar_day;
                }
                if matches!(
                    active_pkg,
                    Some(OblivionPackageType::UseItemAt | OblivionPackageType::Find)
                ) {
                    if let Some(target_ref) = npc.package_target_ref.filter(|target| {
                        !actor_ids.contains(target)
                            && !state.package_actor_targets.contains(target)
                    }) {
                        state.pending_package_activations.push((id, target_ref, pkg_id));
                    }
                }
                state.pending_completed_packages.push((id, pkg_id));
            }
        } else if let Some(entry) = npc
            .packages
            .iter()
            .find(|p| Some(p.package_type) == active_pkg && p.once_per_day)
        {
            if npc.completed_daily_packages.insert(entry.form_id) {
                if state.completed_daily_day.is_none() {
                    state.completed_daily_day = state.current_calendar_day;
                }
                state.pending_completed_packages.push((id, entry.form_id));
            }
        }
    }
}

fn failed_replan_key(cell_id: u32, dest: [f32; 3]) -> (u32, [i32; 3]) {
    (
        cell_id,
        [
            (dest[0] / 16.0).round() as i32,
            (dest[1] / 16.0).round() as i32,
            (dest[2] / 16.0).round() as i32,
        ],
    )
}

fn record_replan_outcome(
    npc: &mut OblivionNpcAiState,
    found_route: bool,
    require_planned_route: bool,
    key: (u32, [i32; 3]),
    bake_deferred: bool,
) {
    if found_route {
        npc.failed_replan_cooldown = 0.0;
        npc.failed_replan_key = None;
    } else if bake_deferred {
        // Short backoff on budget/bake deferral so deferred actors do not hammer
        // route planning on every consecutive frame.
        npc.failed_replan_cooldown = 0.2;
        npc.failed_replan_key = Some(key);
    } else if require_planned_route {
        npc.failed_replan_cooldown = 0.5;
        npc.failed_replan_key = Some(key);
    }
}

fn apply_planned_portal_route(
    npc: &mut OblivionNpcAiState,
    planned: Option<PortalRoute>,
    src: &'static str,
    walk_to: [f32; 3],
    append_goal: bool,
    goal_append_dist: f32,
    require_planned_route: bool,
) {
    if src == "hybrid_hold" {
        return;
    }
    npc.last_route_source = src;
    npc.active_drop = None;
    npc.combat_route_active = false;
    if let Some(pr) = planned {
        let mut waypoints = pr.waypoints;
        if append_goal && src != "hybrid_frontier"
            && pr.exit_door.is_none()
            && waypoints
                .last()
                .is_some_and(|w| (w[0] - walk_to[0]).hypot(w[1] - walk_to[1]) > goal_append_dist)
        {
            waypoints.push(walk_to);
        }
        npc.same_cell_door = pr.exit_door;
        npc.planned_drops = pr.drops;
        npc.path_waypoints = waypoints;
        npc.waypoint_idx = 0;
    } else if !require_planned_route {
        npc.same_cell_door = None;
        npc.planned_drops.clear();
        npc.path_waypoints = vec![walk_to];
        npc.waypoint_idx = 0;
    } else {
        npc.same_cell_door = None;
        npc.planned_drops.clear();
    }
}

fn maybe_transition_same_cell_door(
    npc: &mut OblivionNpcAiState,
    id: FormId,
    pending_transitions: &mut Vec<(FormId, u32, [f32; 3])>,
    pending_refs: &mut BTreeMap<FormId, FormId>,
) -> bool {
    let Some(door) = npc.same_cell_door else {
        return false;
    };
    if npc.same_cell_door_cooldown > 0.0 {
        return false;
    }
    let horiz = (door.from_pos[0] - npc.pos[0]).hypot(door.from_pos[1] - npc.pos[1]);
    let dz = (door.from_pos[2] - npc.pos[2]).abs();
    if horiz <= WAYPOINT_ARRIVAL_RADIUS * 1.5 && dz <= 96.0 {
        if reverse_for_same_goal(npc, door.door_ref) {
            reset_portal_route(npc);
            return false;
        }
        pending_transitions.push((id, door.dest_cell, door.to_pos));
        pending_refs.insert(id, door.door_ref);
        return true;
    }
    false
}

/// [design] Stop at each takeoff, shaft and landing even with a large time
/// budget. Each individual displacement must pass live validation first.
fn step_route(npc: &mut OblivionNpcAiState, speed: f32, dt: f32, arrival: f32) -> bool {
    step_route_with_final_arrival(npc, speed, dt, arrival, FinalArrival::Ordinary)
}

fn step_route_with_final_arrival(
    npc: &mut OblivionNpcAiState,
    speed: f32,
    dt: f32,
    arrival: f32,
    final_arrival: FinalArrival,
) -> bool {
    // Preserve the sub-radius bend for a full live sweep. An attempted
    // displacement is not a receipt: advance only from accepted feet.
    if npc.last_route_source == "hybrid_escape" && npc.waypoint_idx == 0 && npc.path_waypoints.len() > 1 {
        let delta = (Vec3::from(npc.path_waypoints[0]) - Vec3::from(npc.pos)).truncate();
        if delta.length() > 1. {
            let advance = delta.clamp_length_max((speed * dt).max(0.));
            npc.pos[0] += advance.x;
            npc.pos[1] += advance.y;
            return false;
        }
        npc.waypoint_idx = 1;
    }
    if npc.planned_drops.is_empty() {
        return step_along_waypoints_inner(
            &mut npc.pos,
            &npc.path_waypoints,
            &mut npc.waypoint_idx,
            speed,
            dt,
            arrival,
            final_arrival,
        );
    }
    let Some(&waypoint) = npc.path_waypoints.get(npc.waypoint_idx) else {
        return true;
    };
    let mut target = waypoint;
    if let Some(&(a, b)) = npc.planned_drops.iter().find(|(_, b)| *b == waypoint) {
        let already_airborne = npc.active_drop == Some((a, b)) && npc.pos[2] < a[2] - 4.0;
        if (!npc.allow_falls && !already_airborne)
            || npc.waypoint_idx == 0
            || npc.path_waypoints[npc.waypoint_idx - 1] != a
        {
            reset_portal_route(npc);
            return false;
        }
        if npc.active_drop != Some((a, b)) && npc.pos != a {
            // [design] Revisit the exact takeoff through ordinary motion validation
            // for sub-unit floor smoothing only. Never join an edge mid-flight.
            if Vec3::from(npc.pos).distance(a.into()) <= 0.5 {
                npc.pos = a;
            } else {
                reset_portal_route(npc);
            }
            return false;
        }
        npc.active_drop = Some((a, b));
        if npc.pos[0] != b[0] || npc.pos[1] != b[1] {
            target = [b[0], b[1], a[2]];
        }
    }
    if !dt.is_finite() || dt <= 0. || !speed.is_finite() || speed <= 0. {
        return false;
    }
    let delta = Vec3::from(target) - Vec3::from(npc.pos);
    let distance = delta.length();
    if distance > speed * dt {
        npc.pos = (Vec3::from(npc.pos) + delta * (speed * dt / distance)).to_array();
        return false;
    }
    npc.pos = target;
    if target == waypoint && npc.active_drop.is_none() {
        npc.waypoint_idx += 1;
    }
    npc.waypoint_idx >= npc.path_waypoints.len()
}


/// Resolves `fCombatDetectionLostTime` through shared `fnv_game::awareness::Timers::sanitize_lost`
/// so explicit `Some(0.0)` and all finite positive overrides match `awareness` verbatim while
/// `None` and negative/non-finite inputs fall back to `Timers::default().lost` (`15.0` s).
pub(crate) fn resolve_combat_detection_lost_secs(configured: Option<f32>) -> f32 {
    match configured {
        Some(v) => fnv_game::awareness::Timers::sanitize_lost(f64::from(v)) as f32,
        None => fnv_game::awareness::Timers::default().lost as f32,
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn step_scripted_ai_with_planner(
    state: &mut OblivionAiSystemState,
    dt: f32,
    controls: impl Fn(FormId) -> (bool, bool),
    defer_completion: bool,
    require_planned_route: bool,
    cross_cell_los_blocked: &BTreeSet<FormId>,
    strike_los_blocked: &BTreeSet<FormId>,
    default_portal_dz: f32,
    actor_portal_dz: &std::collections::HashMap<FormId, f32>,
    stands: &BTreeMap<FormId, [f32; 3]>,
    mut plan_route: impl FnMut(
        &BTreeMap<u32, PathGrid>,
        FormId,
        u32,
        [f32; 3],
        [f32; 3],
        &[([f32; 3], [f32; 3], f32)],
        bool,
    ) -> (Option<PortalRoute>, &'static str, [f32; 3], bool),
) {
    state.pending_dispositions.clear();
    state.pending_escort_transitions.clear();
    state.pending_completed_packages.clear();
    state.pending_guard_arrests.clear();
    state.pending_melee_attacks.clear();
    state.pending_melee_windups.clear();
    state.pending_package_activations.clear();
    state.pending_door_transitions.clear();
    state.pending_door_transition_refs.clear();
    state.pending_door_activations.clear();
    state.pending_walk_up_arrivals.clear();
    if let Some(day) = state.current_calendar_day {
        state.sync_calendar_day(day);
    }
    if dt.is_finite() && dt > 0.0 && state.guard_arrest_global_cooldown > 0.0 {
        state.guard_arrest_global_cooldown = (state.guard_arrest_global_cooldown - dt).max(0.0);
    }
    state.wander_tick_counter = state.wander_tick_counter.wrapping_add(1);
    let any_guard_fighting_player = !state.resisting_guards.is_empty()
        || state
            .npcs
            .values()
            .any(|n| n.is_guard && !n.is_dead && n.combat_target_player);
    let mut closest_arrest_guard: Option<(FormId, f32)> = None;

    let mut actor_lookup: BTreeMap<FormId, (Option<fnv_nav::Space>, u32, [f32; 3])> = state
        .npcs
        .iter()
        .map(|(&id, npc)| (id, (npc.space, npc.cell_id, npc.pos)))
        .collect();
    // Always include PLAYER_REF (0x14) so player-escort & follow packages transition cleanly across load doors.
    actor_lookup.insert(
        FormId::PLAYER_REF,
        (state.player_space, state.player_cell_id, state.player_pos),
    );

    let meeting_doors: BTreeMap<_, _> = state.npcs.iter().filter_map(|(&id, leader)| {
        let (leash, _) = leader.escort_limits?;
        let door = leader.cross_cell_door_pos?;
        (Vec3::from(door).distance(leader.pos.into()) <= leash).then_some((id, door))
    }).collect();
    let unavailable: BTreeSet<_> = state.npcs.values()
        .filter_map(|n| n.escort_limits.and(n.escort_target))
        .filter(|id| *id != FormId::PLAYER_REF && (state.combatants.contains(id)
            || state.npcs.get(id).is_none_or(|n| n.is_dead || n.unconscious_timer > 0.)
            || controls(*id).0))
        .collect();
    for (&id, npc) in state.npcs.iter_mut() {
        let (off, run) = controls(id);
        if off || npc.is_dead || npc.walk_up_greet_active || npc.unconscious_timer > 0.
            || npc.recoil_timer > 0. || state.combatants.contains(&id)
        {
            npc.wander.interrupt();
        }
        if off || npc.is_dead {
            npc.combat_target_player = false;
            clear_melee_windup(npc);
            continue;
        }
        let _ = tick_essential_recovery(npc, dt);
        if dt.is_finite() && dt > 0.0 {
            if npc.guard_arrest_cooldown > 0.0 {
                npc.guard_arrest_cooldown = (npc.guard_arrest_cooldown - dt).max(0.0);
            }
            if npc.combat_attack_cooldown > 0.0 {
                npc.combat_attack_cooldown = (npc.combat_attack_cooldown - dt).max(0.0);
            }
            if npc.recoil_timer > 0.0 {
                npc.recoil_timer = (npc.recoil_timer - dt).max(0.0);
            }
            if npc.combat_repath_cooldown > 0.0 {
                npc.combat_repath_cooldown = (npc.combat_repath_cooldown - dt).max(0.0);
            }
            if npc.failed_replan_cooldown > 0.0 {
                npc.failed_replan_cooldown = (npc.failed_replan_cooldown - dt).max(0.0);
            }
            if npc.same_cell_door_cooldown > 0.0 {
                npc.same_cell_door_cooldown = (npc.same_cell_door_cooldown - dt).max(0.0);
            }
            if npc.reverse_door_dwell > 0.0 {
                npc.reverse_door_dwell = (npc.reverse_door_dwell - dt).max(0.0);
            }
            npc.blocked_edges.retain_mut(|e| {
                e.2 -= dt;
                e.2 > 0.0
            });
            npc.door_activate_cooldowns.retain(|_, rem| {
                *rem -= dt;
                *rem > 0.0
            });
        }
        npc.last_step_rejected = false;
        npc.verified_vertical_pose = false;
        npc.tentative_arrival = None;
        npc.visible_or_last_player_target_pos = None;
        if is_airborne_drop(npc) {
            let (a, b) = npc.active_drop.expect("checked airborne");
            if npc.path_waypoints.get(npc.waypoint_idx) != Some(&b) {
                npc.path_waypoints = vec![a, b];
                npc.waypoint_idx = 1;
                npc.planned_drops = vec![(a, b)];
            }
            // Finish an ALREADY-AIRBORNE verified ledge drop onto solid ground BEFORE combat/
            // flee/guard/package repaths can interrupt and strand the actor in mid-air!
            let drop_speed = if run { (npc.move_speed * 1.4).max(185.0) } else { npc.move_speed.max(140.0) };
            let _ = step_route(npc, drop_speed, dt, WAYPOINT_ARRIVAL_RADIUS);
            continue;
        } else if npc.active_drop.is_some_and(|(_, to)| npc.path_waypoints.get(npc.waypoint_idx) != Some(&to)) {
            npc.active_drop = None;
            npc.planned_drops.clear();
        } else if !npc.planned_drops.is_empty()
            && (!npc.allow_falls
                || (npc.combat_route_active
                    && (state.loaded_bows.contains_key(&id)
                        || state.ranged_combatants.contains(&id))))
        {
            // Recheck fall permission always, and recheck ranged capability for
            // combat-owned grounded drops BEFORE takeoff (preserving both independent
            // Travel drops for peaceful bow carriers and already-airborne drops above).
            reset_portal_route(npc);
        }
        if npc.recoil_timer > 0.0 {
            npc.path_waypoints.clear();
            npc.waypoint_idx = 0;
            continue;
        }

        // Evaluate combat disposition FIRST so hostile detection and dynamic pursuit
        // break off passive patrol/wander schedules immediately.
        let resisting = npc.is_guard && state.resisting_guards.contains(&id);
        let in_awareness_player_combat = state.awareness_player_combat.contains(&id);
        let tactical_flee = state.tactical_flights.contains(&id);
        let calm_to_player = state.calm_to_player_active.contains(&id);
        let disp = combat_disposition(
            npc,
            &state.player_factions,
            &state.faction_reactions,
            state.player_bounty,
            CombatDispositionFlags {
                resisting,
                awareness_combat: in_awareness_player_combat,
                tactical_flee,
                calm_to_player,
            },
        );
        let was_fleeing = npc.current_disposition == OblivionCombatDisposition::Flee;
        if disp != OblivionCombatDisposition::Neutral || (npc.is_guard && state.player_bounty > 0) {
            npc.wander.interrupt();
        }
        npc.current_disposition = disp;
        state.pending_dispositions.insert(id, disp);

        let same_cell_as_player =
            same_nav_space(npc.space, npc.cell_id, state.player_space, state.player_cell_id)
                || (state.player_in_exterior && state.loaded_exterior_cells.contains(&npc.cell_id));
        let pdx = state.player_pos[0] - npc.pos[0];
        let pdy = state.player_pos[1] - npc.pos[1];
        let pdz = state.player_pos[2] - npc.pos[2];
        let p_horiz = pdx.hypot(pdy);
        let p_dist_sq = pdx * pdx + pdy * pdy + pdz * pdz;

        // Script `StartConversation` walk-up greet (`Game::walk_up_greets`): briskly
        // walk the speaker to the player regardless of passive Sleep/Sandbox packages,
        // and fire `walk_up_arrivals` once within `WALK_UP_REACH` (300u). Only when
        // player controls are locked (`DisablePlayerControls`) does the 6s same-cell
        // fail-safe fire so scripted cutscenes never softlock while free-roam speakers
        // never trigger conversation remotely from across a dungeon.
        if npc.walk_up_greet_active && same_cell_as_player && npc.unconscious_timer <= 0.0 {
            clear_melee_windup(npc);
            if dt.is_finite() && dt > 0.0 {
                npc.walk_up_greet_elapsed += dt;
            }
            const WALK_UP_REACH_SQ: f32 = 300.0 * 300.0;
            const WALK_UP_FALLBACK_SECS: f32 = 6.0;
            if npc.active_drop.is_none()
                && ((p_dist_sq.is_finite() && p_dist_sq <= WALK_UP_REACH_SQ)
                    || (state.player_movement_locked
                        && npc.walk_up_greet_elapsed >= WALK_UP_FALLBACK_SECS))
            {
                npc.walk_up_greet_active = false;
                npc.walk_up_greet_elapsed = 0.0;
                npc.path_waypoints.clear();
                npc.waypoint_idx = 0;
                state.pending_walk_up_arrivals.push(id);
                continue;
            }
            if npc.active_drop.is_none() && (npc.path_waypoints.is_empty() || npc.combat_repath_cooldown <= 0.0) {
                let (planned, src, walk_to, bake_deferred) = plan_route(
                    &state.pathgrids,
                    id,
                    npc.cell_id,
                    npc.pos,
                    state.player_pos,
                    &npc.blocked_edges,
                    npc.allow_falls,
                );
                apply_planned_portal_route(
                    npc,
                    planned,
                    src,
                    walk_to,
                    true,
                    72.0,
                    require_planned_route || bake_deferred,
                );
                npc.combat_repath_cooldown = if bake_deferred { 0.0 } else { 0.75 };
            }
            let walk_up_speed = (npc.move_speed * 1.25).max(160.0);
            if step_route(npc, walk_up_speed, dt, WAYPOINT_ARRIVAL_RADIUS) {
                maybe_transition_same_cell_door(
                    npc, id, &mut state.pending_door_transitions, &mut state.pending_door_transition_refs,
                );
            }
            continue;
        } else if !npc.walk_up_greet_active {
            npc.walk_up_greet_elapsed = 0.0;
        }

        if disp == OblivionCombatDisposition::Flee && same_cell_as_player
            && !npc.authoritative_package_id.is_some_and(|pkg| state.mandatory_interactions.contains(&(id, pkg)))
        {
            clear_melee_windup(npc);
            npc.combat_target_player = false;
            clear_grounded_combat_route(npc);
            if npc.active_drop.is_none() && (!was_fleeing || npc.waypoint_idx >= npc.path_waypoints.len() || npc.combat_repath_cooldown <= 0.0) {
                let dest = flight_destination(npc.pos, state.player_pos);
                let (planned, src, walk_to, bake_deferred) = plan_route(
                    &state.pathgrids,
                    id,
                    npc.cell_id,
                    npc.pos,
                    dest,
                    &npc.blocked_edges,
                    npc.allow_falls,
                );
                apply_planned_portal_route(
                    npc,
                    planned,
                    src,
                    walk_to,
                    false,
                    8.0,
                    require_planned_route || bake_deferred,
                );
                npc.combat_repath_cooldown = if bake_deferred { 0.0 } else { 0.75 };
            }
            if step_route(npc, npc.move_speed, dt, WAYPOINT_ARRIVAL_RADIUS) {
                maybe_transition_same_cell_door(
                    npc, id, &mut state.pending_door_transitions, &mut state.pending_door_transition_refs,
                );
            }
            continue;
        }
        if was_fleeing && disp != OblivionCombatDisposition::Flee {
            npc.path_waypoints.clear();
            npc.waypoint_idx = 0;
        }

        // Follow only the detected opponent in the current navigation space.
        // The shared fighter remains the sole source of non-player strikes.
        let is_ranged_actor =
            state.loaded_bows.contains_key(&id) || state.ranged_combatants.contains(&id);
        let pursuit = (!is_ranged_actor)
            .then(|| state.melee_pursuit.get(&id))
            .flatten()
            .and_then(|&(target, stop)| {
                let &(space, cell, pos) = actor_lookup.get(&target)?;
                (same_nav_space(npc.space, npc.cell_id, space, cell)
                    && npc.unconscious_timer <= 0.0
                    && !npc.authoritative_package_id.is_some_and(|pkg| state.mandatory_interactions.contains(&(id, pkg))))
                    .then_some((pos, stop))
            });
        if let Some((pos, stop)) = pursuit {
            npc.combat_target_player = false;
            clear_melee_windup(npc);
            let distance = (pos[0] - npc.pos[0]).hypot(pos[1] - npc.pos[1]);
            if distance <= stop && (pos[2] - npc.pos[2]).abs() < crate::steering::MIN_DROP_HEIGHT {
                npc.path_waypoints.clear();
                npc.waypoint_idx = 0;
                npc.planned_drops.clear();
                npc.same_cell_door = None;
                npc.combat_route_active = false;
                continue;
            }
            if npc.combat_repath_cooldown <= 0.0 || npc.waypoint_idx >= npc.path_waypoints.len() {
                let (route, src, goal, bake_deferred) = plan_route(
                    &state.pathgrids, id, npc.cell_id, npc.pos, pos, &npc.blocked_edges, npc.allow_falls,
                );
                apply_planned_portal_route(
                    npc,
                    route,
                    src,
                    goal,
                    true,
                    0.0,
                    require_planned_route || bake_deferred,
                );
                npc.combat_route_active = true;
                npc.combat_repath_cooldown = if bake_deferred { 0.0 } else { HOSTILE_REPATH_INTERVAL_SECS };
            }
            let speed = (npc.move_speed * 1.55).max(185.0);
            if step_route(npc, speed, dt, WAYPOINT_ARRIVAL_RADIUS * 0.75) && npc.same_cell_door.is_some() {
                let _ = maybe_transition_same_cell_door(
                    npc, id, &mut state.pending_door_transitions, &mut state.pending_door_transition_refs,
                );
            }
            continue;
        }

        // Evaluate Ambush and PKDT package hold flags BEFORE hostile pursuit so
        // ambushers, defensive guards, and CONTINUE_DURING_COMBAT / MUST_REACH_LOCATION
        // actors honor their authored packages instead of rushing out unconditionally.
        let los_blocked = cross_cell_los_blocked.contains(&id);
        let pkdt_flags = npc.package_flags;
        let continue_during_combat =
            pkdt_flags & fnv_game::package::flags::CONTINUE_DURING_COMBAT != 0;
        let must_reach_location =
            pkdt_flags & fnv_game::package::flags::MUST_REACH_LOCATION != 0
                && npc.package_target_pos.is_some()
                && !npc
                    .reported_goal_met_pkg
                    .is_some_and(|p| Some(p) == npc.authoritative_package_id);
        let defensive_combat = pkdt_flags & fnv_game::package::flags::DEFENSIVE_COMBAT != 0;
        let no_combat_alert = pkdt_flags & fnv_game::package::flags::NO_COMBAT_ALERT != 0;
        let is_ambush = npc.current_package == Some(OblivionPackageType::Ambush);
        let ambush_triggered = same_cell_as_player
            && !los_blocked
            && p_dist_sq.is_finite()
            && p_dist_sq <= 320.0 * 320.0;
        let hold_for_package = (is_ambush
            && !npc.provoked
            && !in_awareness_player_combat
            && !ambush_triggered)
            || (defensive_combat && !npc.provoked && !in_awareness_player_combat)
            || (no_combat_alert && !npc.provoked && !in_awareness_player_combat)
            || continue_during_combat
            || (must_reach_location && !npc.provoked);

        // Hostile combat detection, dynamic pursuit, and melee swing emission.
        if !hold_for_package
            && disp == OblivionCombatDisposition::Hostile
            && !calm_to_player
            && !npc.authoritative_package_id.is_some_and(|pkg| state.mandatory_interactions.contains(&(id, pkg)))
            && same_cell_as_player
            && npc.unconscious_timer <= 0.0
            && p_dist_sq.is_finite()
        {
            let already_engaged = npc.provoked || npc.combat_target_player || in_awareness_player_combat;
            let detect_range = if already_engaged {
                HOSTILE_PROVOKED_RANGE
            } else if state.player_sneaking {
                HOSTILE_SNEAK_DETECT_RANGE
            } else {
                HOSTILE_DETECT_RANGE
            };
            let acquired_or_engaged = if already_engaged {
                p_dist_sq <= detect_range * detect_range
            } else if los_blocked {
                false
            } else if state.use_game_detection {
                state.detection_player_detected.contains(&id)
                    && p_dist_sq <= HOSTILE_PROVOKED_RANGE * HOSTILE_PROVOKED_RANGE
            } else {
                p_dist_sq <= detect_range * detect_range
            };
            let lost_limit = resolve_combat_detection_lost_secs(state.combat_detection_lost_secs);
            let mut lost_sight_expired = false;
            let sees_player = !los_blocked
                && (!state.use_game_detection
                    || state.detection_player_detected.contains(&id));
            if acquired_or_engaged {
                if sees_player {
                    npc.lost_sight_timer = 0.0;
                    npc.last_known_player_pos = Some(state.player_pos);
                } else {
                    if dt.is_finite() && dt > 0.0 {
                        npc.lost_sight_timer += dt;
                    }
                    if npc.lost_sight_timer >= lost_limit {
                        lost_sight_expired = true;
                    }
                }
            }
            if acquired_or_engaged && !lost_sight_expired {
                npc.combat_target_player = true;
                // One visibility-aware target decision for pursuit, facing, and attack initiation:
                // undetected actors never read live `state.player_pos`, even when `last_known_player_pos`
                // is absent.
                let target_pos: Option<[f32; 3]> = if sees_player {
                    Some(state.player_pos)
                } else {
                    npc.last_known_player_pos
                };
                npc.visible_or_last_player_target_pos = target_pos;
                // ActorFire / npc_combat owns ranged projectile release. Never independently
                // wind up a melee strike or trigger vertical drops for ranged combatants.
                let shot = state.loaded_bows.get(&id);
                if let Some(&clear) = shot {
                    clear_melee_windup(npc);
                    if sees_player && clear && p_dist_sq <= crate::oblivion_actor_fire::TES4_BOW_RANGE.powi(2) {
                        npc.path_waypoints.clear();
                        npc.waypoint_idx = 0;
                        npc.planned_drops.clear();
                        npc.combat_route_active = false;
                        if p_horiz > 0.01 {
                            npc.heading = step_heading(npc.heading, npc.has_heading, pdx.atan2(pdy), dt);
                            npc.has_heading = true;
                        }
                        continue;
                    }
                } else if state.ranged_combatants.contains(&id) {
                    clear_melee_windup(npc);
                    clear_grounded_combat_route(npc);
                    if let Some(look_at) = target_pos {
                        let (tdx, tdy) = (look_at[0] - npc.pos[0], look_at[1] - npc.pos[1]);
                        if tdx.hypot(tdy) > 0.01 {
                            npc.heading = step_heading(npc.heading, npc.has_heading, tdx.atan2(tdy), dt);
                            npc.has_heading = true;
                        }
                    }
                    continue;
                }
                // [design] Spend the reach budget on the vertical separation too, and require
                // active visibility + an unobstructed physical strike line so walls, closed doors,
                // and stealth prevent undetected melee strikes.
                let in_melee_range = sees_player
                    && !is_ranged_actor
                    && !strike_los_blocked.contains(&id)
                    && p_horiz.hypot(pdz) <= HOSTILE_MELEE_STRIKE_RANGE
                    && pdz.abs() <= WAYPOINT_ARRIVAL_RADIUS;
                // Commit started melee wind-ups through completion so backing out of reach
                // produces a clean whiff + recovery pause instead of instant cancel-spam (`B120`).
                if npc.attack_windup_active || in_melee_range {
                    if in_melee_range {
                        npc.path_waypoints.clear();
                        npc.waypoint_idx = 0;
                    }
                    // Melee wind-up + burst cadence [observed: 2006 GOG GOTY v1.2.0416 combat/block oracle T270]:
                    // unarmed 0.355s / 0.403s, armed 0.447s / 0.494s, creature 0.770s / 1.129s.
                    // Burst count (2) and recovery pause (1.05s) are [design] [hypothesis].
                    if npc.attack_windup_active {
                        if dt.is_finite() && dt > 0.0 {
                            npc.attack_windup_remaining = (npc.attack_windup_remaining - dt).max(0.0);
                        }
                        if npc.attack_windup_remaining <= 0.0 {
                            npc.attack_windup_active = false;
                            if in_melee_range {
                                state.pending_melee_attacks.push(OblivionNpcMeleeAttack {
                                    attacker: id,
                                    damage: npc.attack_damage.max(2.0),
                                    is_creature: npc.is_creature,
                                });
                            }
                            if npc.is_creature {
                                npc.combat_attack_cooldown =
                                    (CREATURE_ATTACK_INTERVAL_SECS - CREATURE_ATTACK_WINDUP_SECS).max(0.2);
                            } else if in_melee_range && npc.burst_swings_left > 1 {
                                npc.burst_swings_left -= 1;
                                let gap = if npc.has_equipped_weapon {
                                    ARMED_BURST_INTERVAL_SECS
                                } else {
                                    UNARMED_BURST_INTERVAL_SECS
                                };
                                npc.attack_windup_active = true;
                                npc.attack_windup_remaining = gap;
                                state.pending_melee_windups.push(OblivionNpcMeleeWindup {
                                    attacker: id,
                                    is_creature: false,
                                });
                            } else {
                                npc.burst_swings_left = 0;
                                npc.combat_attack_cooldown = NPC_BURST_RECOVERY_PAUSE_SECS;
                            }
                        }
                    } else if npc.combat_attack_cooldown <= 0.0 {
                        let windup = if npc.is_creature {
                            CREATURE_ATTACK_WINDUP_SECS
                        } else if npc.has_equipped_weapon {
                            ARMED_ATTACK_WINDUP_SECS
                        } else {
                            UNARMED_ATTACK_WINDUP_SECS
                        };
                        npc.attack_windup_active = true;
                        npc.attack_windup_remaining = windup;
                        npc.burst_swings_left = if npc.is_creature { 1 } else { NPC_MELEE_BURST_SWINGS };
                        state.pending_melee_windups.push(OblivionNpcMeleeWindup {
                            attacker: id,
                            is_creature: npc.is_creature,
                        });
                    }
                } else if let Some(chase_target_pos) = target_pos {
                    if maybe_transition_same_cell_door(
                        npc,
                        id,
                        &mut state.pending_door_transitions,
                        &mut state.pending_door_transition_refs,
                    ) {
                        continue;
                    }
                    let chase_horiz = (chase_target_pos[0] - npc.pos[0]).hypot(chase_target_pos[1] - npc.pos[1]);
                    if npc.combat_repath_cooldown <= 0.0 || npc.path_waypoints.is_empty() {
                        let (route, src, walk_to, bake_deferred) = if chase_horiz > 220.0 || state.pathgrids.contains_key(&npc.cell_id) {
                            plan_route(
                                &state.pathgrids,
                                id,
                                npc.cell_id,
                                npc.pos,
                                chase_target_pos,
                                &npc.blocked_edges,
                                npc.allow_falls && !is_ranged_actor,
                            )
                        } else {
                            (None, npc.last_route_source, chase_target_pos, false)
                        };
                        apply_planned_portal_route(
                            npc,
                            route,
                            src,
                            walk_to,
                            true,
                            72.0,
                            require_planned_route || bake_deferred,
                        );
                        npc.combat_route_active = true;
                        npc.combat_repath_cooldown = if bake_deferred { 0.0 } else { HOSTILE_REPATH_INTERVAL_SECS };
                    }
                    let combat_speed = (npc.move_speed * 1.55).max(185.0);
                    let done = step_route(npc, combat_speed, dt, WAYPOINT_ARRIVAL_RADIUS * 0.75);
                    if done && npc.same_cell_door.is_some() {
                        let _ = maybe_transition_same_cell_door(
                            npc,
                            id,
                            &mut state.pending_door_transitions,
                            &mut state.pending_door_transition_refs,
                        );
                    }
                } else {
                    clear_grounded_combat_route(npc);
                }
                continue;
            }
        }
        if npc.combat_target_player || npc.combat_route_active {
            npc.combat_target_player = false;
            npc.lost_sight_timer = 0.0;
            npc.last_known_player_pos = None;
            npc.visible_or_last_player_target_pos = None;
            clear_melee_windup(npc);
            clear_grounded_combat_route(npc);
        } else {
            npc.lost_sight_timer = 0.0;
            clear_melee_windup(npc);
        }

        // P1-A1: Only classified guards (`is_guard == true`) pursue and initiate bounty arrest
        // when the player carries an active bounty in the same cell; civilians never arrest.
        // Only one guard may initiate arrest at a time, suppressed while resisting/fighting
        // or while the global arrest cooldown timer is active.
        if npc.is_guard
            && !resisting
            && !any_guard_fighting_player
            && state.guard_arrest_global_cooldown <= 0.0
            && state.player_bounty > 0
            && same_cell_as_player
            && npc.unconscious_timer <= 0.0
            && npc.guard_arrest_cooldown <= 0.0
        {
            if p_dist_sq.is_finite() && p_dist_sq <= GUARD_ARREST_TRIGGER_DISTANCE * GUARD_ARREST_TRIGGER_DISTANCE {
                let better = closest_arrest_guard.is_none_or(|(best_id, best_d2)| {
                    p_dist_sq < best_d2 || ((p_dist_sq - best_d2).abs() <= f32::EPSILON && id < best_id)
                });
                if better {
                    closest_arrest_guard = Some((id, p_dist_sq));
                }
            } else if p_dist_sq.is_finite()
                && p_dist_sq <= GUARD_ARREST_PURSUIT_DISTANCE * GUARD_ARREST_PURSUIT_DISTANCE
                && (npc.path_waypoints.is_empty() || npc.combat_repath_cooldown <= 0.0)
            {
                let (planned, src, walk_to, bake_deferred) = plan_route(
                    &state.pathgrids,
                    id,
                    npc.cell_id,
                    npc.pos,
                    state.player_pos,
                    &npc.blocked_edges,
                    npc.allow_falls,
                );
                apply_planned_portal_route(
                    npc,
                    planned,
                    src,
                    walk_to,
                    true,
                    96.0,
                    require_planned_route || bake_deferred,
                );
                npc.combat_repath_cooldown = if bake_deferred { 0.0 } else { 0.75 };
            }
        }
        // Reconcile absent/completed authored packages without losing unloaded endpoints:
        // only fall back to local schedule selection when no authoritative package is active,
        // and only clear `escort_target` when a non-escort package actually replaces it (or
        // an authored package was explicitly removed via `apply_authoritative_game_sync`).
        // A guided passenger borrows only a walking goal. Do not advance its
        // own wander clock, switch its PACK, or report the guide as its goal.
        let guided = npc.guided_by.and_then(|(id, leash)| {
            let &(space, cell, pos) = actor_lookup.get(&id)?;
            if !same_nav_space(npc.space, npc.cell_id, space, cell) {
                return None;
            }
            Some(
                meeting_doors
                    .get(&id)
                    .map_or((pos, leash, false), |&door| (door, WAYPOINT_ARRIVAL_RADIUS * 2., true)),
            )
        });
        let active_pkg = if guided.is_some() {
            Some(OblivionPackageType::Travel)
        } else if npc.authoritative_package_id.is_some() && npc.current_package.is_some() {
            npc.current_package
        } else {
            let selected = update_npc_radiant_schedule(npc, &state.clock);
            if matches!(
                selected,
                Some(pkg)
                    if !matches!(
                        pkg,
                        OblivionPackageType::Escort
                            | OblivionPackageType::Follow
                            | OblivionPackageType::Accompany
                    )
            ) && npc.authoritative_package_id.is_none()
            {
                npc.escort_target = None;
                npc.last_escort_cell = None;
                npc.needs_door_follow = false;
            }
            selected
        };

        if active_pkg != Some(OblivionPackageType::Wander) || npc.cross_cell_door_ref.is_some() {
            npc.wander.interrupt();
        } else if npc.wander.waiting(dt) {
            continue;
        }
        let escort_info = npc
            .escort_target
            .and_then(|target_id| actor_lookup.get(&target_id).copied());
        // A destination-bound Escort leads its PTDT actor to PLDT. The
        // follower branch would instead continually repath back to PTDT.
        let lead = npc.escort_limits.filter(|_| active_pkg == Some(OblivionPackageType::Escort));
        if let Some((leash, _)) = lead {
            if npc.escort_target.is_none_or(|t| unavailable.contains(&t)) {
                continue;
            }
            // The follower can enter the authorized door first. Measure
            // their leash from its landing, never between unrelated cells.
            let waiting_at_exit = npc.cross_cell_dest.zip(escort_info).is_some_and(
                |((dest, landing), (_, cell, pos))| {
                    npc.cross_cell_door_ref.is_some() && dest != npc.cell_id && dest == cell
                        && Vec3::from(pos).distance(landing.into()) <= leash
                },
            );
            // The companion may already be waiting at the final marker.
            // Keep walking the route; the actual arrival still requires
            // proximity to the companion and the authored destination.
            let waiting_at_goal = escort_info.is_some_and(|(space, cell, pos)| {
                same_nav_space(npc.space, npc.cell_id, space, cell)
                    && (npc.target_in_current_world || npc.package_target_cell == Some(npc.cell_id))
                    && npc.package_target_pos.is_some_and(|goal| Vec3::from(goal).distance(pos.into()) <= leash)
            });
            if !waiting_at_exit && !waiting_at_goal && !companion_near(npc, escort_info, leash) {
                continue;
            }
        } else if let Some((target_space, target_cell, target_pos)) = escort_info {
            if let Some((from_cell, to_cell)) =
                update_escort_cross_door_in_space(npc, target_space, target_cell)
            {
                // Stage the cross-space proposal WITHOUT prematurely mutating `npc.cell_id`,
                // `npc.space`, `npc.last_escort_*`, or `npc.path_waypoints`! The host commits
                // atomically via `commit_escort_space_transition` only after confirming distinct
                // spaces, loaded destination pose, and successful simulation write.
                state.pending_escort_transitions.push((id, from_cell, to_cell));
            } else if npc.unconscious_timer <= 0.0
                && same_nav_space(npc.space, npc.cell_id, target_space, target_cell)
                && npc.path_waypoints.is_empty()
            {
                let dx = target_pos[0] - npc.pos[0];
                let dy = target_pos[1] - npc.pos[1];
                let dz = target_pos[2] - npc.pos[2];
                let dist_sq = dx * dx + dy * dy + dz * dz;
                if dist_sq.is_finite() && dist_sq > 160.0 * 160.0 {
                    let (planned, src, walk_to, bake_deferred) = plan_route(
                        &state.pathgrids,
                        id,
                        npc.cell_id,
                        npc.pos,
                        target_pos,
                        &npc.blocked_edges,
                        npc.allow_falls,
                    );
                    apply_planned_portal_route(
                        npc,
                        planned,
                        src,
                        walk_to,
                        false,
                        8.0,
                        require_planned_route || bake_deferred,
                    );
                }
            }
        }

        if npc.unconscious_timer <= 0.0 {
            if npc.waypoint_idx >= npc.path_waypoints.len() && !npc.path_waypoints.is_empty() {
                npc.path_waypoints.clear();
                npc.waypoint_idx = 0;
            }
            let mut arrived_now = false;
            // Route authored non-wander packages (`Eat`, `Travel`, `Escort`, `Follow`,
            // `UseItemAt`, `CastMagic`, etc.) toward their resolved `Game` destination
            // rather than a random wander waypoint.
            if npc.path_waypoints.is_empty()
                && active_pkg.is_some_and(package_wants_movement)
            {
                if active_pkg == Some(OblivionPackageType::FleeNonCombat) {
                    // FleeNonCombat: steer AWAY from `package_target_pos` (or player).
                    let threat = npc.package_target_pos.unwrap_or(state.player_pos);
                    let dest = flight_destination(npc.pos, threat);
                    let (planned, src, walk_to, bake_deferred) =
                        plan_route(&state.pathgrids, id, npc.cell_id, npc.pos, dest, &npc.blocked_edges, npc.allow_falls);
                    apply_planned_portal_route(
                        npc,
                        planned,
                        src,
                        walk_to,
                        false,
                        8.0,
                        require_planned_route || bake_deferred,
                    );
                } else if active_pkg == Some(OblivionPackageType::Ambush)
                    && (npc.target_in_current_world || npc.package_target_cell.is_none_or(|c| c == npc.cell_id))
                {
                    // Ambush: move to ambush hold spot (`package_target_pos`); once there, wait
                    // until the player or ambush target approaches within 320 units before completing.
                    if maybe_transition_same_cell_door(
                        npc,
                        id,
                        &mut state.pending_door_transitions,
                        &mut state.pending_door_transition_refs,
                    ) {
                        continue;
                    }
                    if let Some(dest) = npc.package_target_pos {
                        let same_cell = npc.target_in_current_world || npc.package_target_cell.is_none_or(|c| c == npc.cell_id);
                        if same_cell {
                            let horiz = (dest[0] - npc.pos[0]).hypot(dest[1] - npc.pos[1]);
                            let dz = (dest[2] - npc.pos[2]).abs();
                            if horiz > WAYPOINT_ARRIVAL_RADIUS || dz > 96.0 {
                                let key = failed_replan_key(npc.cell_id, dest);
                                if !(require_planned_route
                                    && npc.failed_replan_cooldown > 0.0
                                    && npc.failed_replan_key == Some(key))
                                {
                                    let (planned, src, walk_to, bake_deferred) = plan_route(
                                        &state.pathgrids,
                                        id,
                                        npc.cell_id,
                                        npc.pos,
                                        dest,
                                        &npc.blocked_edges,
                                        npc.allow_falls,
                                    );
                                    record_replan_outcome(
                                        npc,
                                        planned.is_some(),
                                        require_planned_route,
                                        key,
                                        bake_deferred,
                                    );
                                    apply_planned_portal_route(
                                        npc,
                                        planned,
                                        src,
                                        walk_to,
                                        true,
                                        8.0,
                                        require_planned_route || bake_deferred,
                                    );
                                }
                            } else if same_cell_as_player && p_dist_sq.is_finite() && p_dist_sq <= 320.0 * 320.0 {
                                arrived_now = true;
                            }
                        }
                    } else if same_cell_as_player && p_dist_sq.is_finite() && p_dist_sq <= 320.0 * 320.0 {
                        arrived_now = true;
                    }
                } else if active_pkg != Some(OblivionPackageType::Wander)
                    || (npc.package_target_cell.is_some_and(|cell| cell != npc.cell_id)
                        && !npc.target_in_current_world)
                {
                    if maybe_transition_same_cell_door(
                        npc,
                        id,
                        &mut state.pending_door_transitions,
                        &mut state.pending_door_transition_refs,
                    ) {
                        continue;
                    }
                    // InCell has no point. Use only the locally authorized XTEL
                    // approach while travelling to another cell.
                    if let Some(dest) = guided.map(|g| g.0).or_else(|| npc.local_package_goal()) {
                        let same_cell = guided.is_some() || npc.target_in_current_world || npc.package_target_cell.is_none_or(|c| c == npc.cell_id);
                        if same_cell {
                            let dx = dest[0] - npc.pos[0];
                            let dy = dest[1] - npc.pos[1];
                            let dz = dest[2] - npc.pos[2];
                            let dist_sq = dx * dx + dy * dy + dz * dz;
                            let horiz = dx.hypot(dy);
                            // Trailing followers without an explicit completion destination stop at a
                            // natural stand-off instead of crowding onto their leader's feet.
                            let trailing_actor = matches!(
                                active_pkg,
                                Some(
                                    OblivionPackageType::Follow
                                        | OblivionPackageType::Escort
                                        | OblivionPackageType::Accompany
                                )
                            ) && npc.escort_target.is_some()
                                && npc.follow_radius.is_none()
                                && lead.is_none();
                            let guided_meeting_door = guided.is_some_and(|(_, _, is_door)| is_door);
                            let approach_radius = if let Some((_, leash, _)) = guided {
                                (leash * 0.5).min(96.)
                            } else if let Some(radius) = npc.delivery_radius {
                                radius
                            } else if let Some((_, radius)) = lead {
                                radius
                            } else if trailing_actor {
                                96.0_f32
                            } else {
                                WAYPOINT_ARRIVAL_RADIUS
                            };
                            let stand_reached = if guided_meeting_door {
                                let portal_dz_limit =
                                    actor_portal_dz.get(&id).copied().unwrap_or(default_portal_dz);
                                dist_sq.is_finite()
                                    && horiz <= approach_radius
                                    && dz.abs() <= portal_dz_limit
                            } else if let Some(radius) = npc.travel_radius.filter(|_| guided.is_none()) {
                                dist_sq <= radius * radius || stands.contains_key(&id)
                            } else if active_pkg == Some(OblivionPackageType::UseItemAt) {
                                use_item_at_target_reached(npc.pos, dest)
                            } else {
                                dist_sq.is_finite()
                                    && (dist_sq <= approach_radius.powi(2)
                                        || (horiz <= approach_radius
                                            && dz.abs() <= approach_radius.max(128.0)))
                            };
                            let walk_dest = if active_pkg == Some(OblivionPackageType::UseItemAt) {
                                // Use PLDT strictly as an initial walk-approach waypoint when
                                // approaching from afar; once at PLDT, always close into
                                // target-tied hand reach (`48h / 96v`).
                                npc.package_approach_pos
                                    .filter(|&a| {
                                        let to_approach = (a[0] - npc.pos[0]).hypot(a[1] - npc.pos[1]);
                                        let approach_to_target = (a[0] - dest[0]).hypot(a[1] - dest[1]);
                                        use_item_at_approach_valid(a, dest)
                                            && to_approach > WAYPOINT_ARRIVAL_RADIUS
                                            && horiz > approach_to_target + 16.0
                                    })
                                    .unwrap_or(dest)
                            } else {
                                dest
                            };
                            if dist_sq.is_finite() && !stand_reached {
                                let key = failed_replan_key(npc.cell_id, walk_dest);
                                if !(require_planned_route
                                    && npc.failed_replan_cooldown > 0.0
                                    && npc.failed_replan_key == Some(key))
                                {
                                    let (planned, src, walk_to, bake_deferred) = plan_route(
                                        &state.pathgrids,
                                        id,
                                        npc.cell_id,
                                        npc.pos,
                                        walk_dest,
                                        &npc.blocked_edges,
                                        npc.allow_falls,
                                    );
                                    record_replan_outcome(
                                        npc,
                                        planned.is_some(),
                                        require_planned_route,
                                        key,
                                        bake_deferred,
                                    );
                                    apply_planned_portal_route(
                                        npc,
                                        planned,
                                        src,
                                        walk_to,
                                        true,
                                        8.0,
                                        require_planned_route || bake_deferred,
                                    );
                                }
                            } else if dist_sq.is_finite() && !trailing_actor {
                                arrived_now = true;
                            }
                        } else if let Some(door_pos) = npc.cross_cell_door_pos {
                            // Cross-cell travel: walk to the in-cell `XTEL` load door leading to
                            // `package_target_cell`, then transition cleanly across the door.
                            // Match `portal_reachable`'s vertical `lift` limit whenever live
                            // physics is active so actors on sloped staircases finish walking
                            // down to the door instead of looping on `reset_portal_route`.
                            let horiz = (door_pos[0] - npc.pos[0]).hypot(door_pos[1] - npc.pos[1]);
                            let dz = (door_pos[2] - npc.pos[2]).abs();
                            let portal_dz_limit =
                                actor_portal_dz.get(&id).copied().unwrap_or(default_portal_dz);
                            if horiz <= WAYPOINT_ARRIVAL_RADIUS * 1.5 && dz <= portal_dz_limit {
                                if let Some((dest_cell, dest_pos)) = npc.cross_cell_dest {
                                    if let Some(door_ref) = npc.cross_cell_door_ref {
                                        state.pending_door_transition_refs.insert(id, door_ref);
                                    }
                                    state.pending_door_transitions.push((id, dest_cell, dest_pos));
                                }
                            } else {
                                let key = failed_replan_key(npc.cell_id, door_pos);
                                if !(require_planned_route
                                    && npc.failed_replan_cooldown > 0.0
                                    && npc.failed_replan_key == Some(key))
                                {
                                    let (planned, src, walk_to, bake_deferred) = plan_route(
                                        &state.pathgrids,
                                        id,
                                        npc.cell_id,
                                        npc.pos,
                                        door_pos,
                                        &npc.blocked_edges,
                                        npc.allow_falls,
                                    );
                                    record_replan_outcome(
                                        npc,
                                        planned.is_some(),
                                        require_planned_route,
                                        key,
                                        bake_deferred,
                                    );
                                    apply_planned_portal_route(
                                        npc,
                                        planned,
                                        src,
                                        walk_to,
                                        true,
                                        8.0,
                                        require_planned_route || bake_deferred,
                                    );
                                }
                            }
                        }
                    }
                } else if let Some(grid) = state.pathgrids.get(&npc.cell_id) {
                    if npc.failed_replan_cooldown <= 0.0 {
                        let seed = state
                            .wander_tick_counter
                            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                            ^ u64::from(id.0);
                        if let Some(dest) = pick_pgrd_wander_destination(grid, npc.pos, seed, &npc.wander) {
                            let key = failed_replan_key(npc.cell_id, dest);
                            let (planned, src, walk_to, bake_deferred) = plan_route(
                                &state.pathgrids,
                                id,
                                npc.cell_id,
                                npc.pos,
                                dest,
                                &npc.blocked_edges,
                                false,
                            );
                            record_replan_outcome(
                                npc,
                                planned.is_some(),
                                require_planned_route,
                                key,
                                bake_deferred,
                            );
                            if planned.is_some() {
                                apply_planned_portal_route(npc, planned, src, walk_to, false, 8.0, true);
                            } else {
                                npc.last_route_source = src;
                            }
                        }
                    }
                }
            }
            if npc.path_waypoints.len() > npc.waypoint_idx {
                // A guide must walk the final few units to its PLDT marker.
                // Corridor and portal waypoints keep their ordinary tolerance.
                let point_radius = npc.travel_radius.or_else(|| {
                    lead.map(|(_, radius)| radius).filter(|&r| r < WAYPOINT_ARRIVAL_RADIUS)
                });
                let final_radius = point_radius.filter(|_| guided.is_none()).filter(|_| {
                    npc.waypoint_idx + 1 == npc.path_waypoints.len()
                        && npc.local_package_goal() == npc.package_target_pos
                        && npc.same_cell_door.is_none()
                });
                let wp_arrival = if let Some(radius) = npc.delivery_radius.or(final_radius) {
                    radius.min(WAYPOINT_ARRIVAL_RADIUS)
                } else if npc.interaction_recovery_active {
                    INTERACTION_RECOVERY_ARRIVAL_RADIUS
                } else if npc.same_cell_door.is_some()
                    || npc.active_drop.is_some()
                    || npc
                        .path_waypoints
                        .last()
                        .zip(npc.local_package_goal())
                        .is_some_and(|(w, d)| (w[0] - d[0]).hypot(w[1] - d[1]) > 8.0)
                {
                    16.0
                } else {
                    WAYPOINT_ARRIVAL_RADIUS
                };
                let final_z_tol = if npc.cross_cell_door_pos.is_some()
                    || guided.is_some_and(|(_, _, is_door)| is_door)
                {
                    Some(actor_portal_dz.get(&id).copied().unwrap_or(default_portal_dz))
                } else {
                    None
                };
                let speed = if run { npc.move_speed * 2.0 } else { npc.move_speed };
                let final_arrival = if let Some(max_z) = final_z_tol {
                    FinalArrival::Portal { max_z }
                } else if let Some((radius, marker)) = npc.travel_radius.zip(npc.package_target_pos).filter(|&(radius, marker)| {
                    guided.is_none()
                        && npc.same_cell_door.is_none()
                        && npc.planned_drops.is_empty()
                        && npc.local_package_goal() == npc.package_target_pos
                        && npc.path_waypoints.last().is_some_and(|&end|
                            Vec3::from(end).distance(marker.into()) <= radius
                            || stands.get(&id).is_some_and(|&point| Vec3::from(end).distance(point.into()) <= radius))
                }) {
                    FinalArrival::TravelPoint { radius, marker: stands.get(&id).copied().unwrap_or(marker) }
                } else if let Some(((_, radius), marker)) = lead.zip(npc.package_target_pos)
                    .filter(|&((_, radius), marker)| {
                        radius < WAYPOINT_ARRIVAL_RADIUS && guided.is_none()
                            && npc.same_cell_door.is_none() && npc.planned_drops.is_empty()
                            && npc.local_package_goal() == Some(marker)
                            && npc.path_waypoints.last().is_some_and(|&end| escort_marker_reached(end, marker, radius))
                    })
                {
                    // One tick can consume the penultimate point as well.
                    // Keep the leash and post-sweep checks in the completion path.
                    FinalArrival::EscortPoint { radius, marker }
                } else {
                    FinalArrival::Ordinary
                };
                let done = step_route_with_final_arrival(npc, speed, dt, wp_arrival, final_arrival);
                if done {
                    npc.path_waypoints.clear();
                    npc.waypoint_idx = 0;
                    npc.interaction_recovery_active = false;
                    if npc.same_cell_door.is_some() {
                        let _ = maybe_transition_same_cell_door(
                            npc,
                            id,
                            &mut state.pending_door_transitions,
                            &mut state.pending_door_transition_refs,
                        );
                    } else {
                        npc.planned_drops.clear();
                        arrived_now = npc.last_route_source != "hybrid_frontier";
                    }
                }
            }
            let follow_done = active_pkg == Some(OblivionPackageType::Follow)
                && (npc.target_in_current_world || npc.package_target_cell == Some(npc.cell_id))
                && npc.follow_radius.zip(npc.package_target_pos).is_some_and(|(radius,pos)| {
                    bevy::math::Vec3::from(npc.pos).distance(pos.into()) <= radius.max(WAYPOINT_ARRIVAL_RADIUS)
                });
            if let Some((leash, radius)) = lead {
                arrived_now = companion_near(npc, escort_info, leash) && escort_at_goal(npc, radius);
            }
            if let Some(radius) = npc.travel_radius {
                arrived_now = travel_at_goal(npc, radius) || stands.contains_key(&id);
            } else if let Some(radius) = npc.delivery_radius {
                arrived_now = escort_at_goal(npc, radius);
            }
            // Reaching the guide is a walking subgoal, not a package event.
            if guided.is_none() && (arrived_now || follow_done) {
                if !defer_completion && active_pkg == Some(OblivionPackageType::Wander) {
                    npc.wander.arrive(id);
                } else if defer_completion {
                    npc.tentative_arrival = Some((active_pkg, follow_done));
                } else if active_pkg == Some(OblivionPackageType::UseItemAt)
                    && npc.package_target_ref.is_none()
                {
                    // [design] Do not fabricate OnPackageDone when UseItemAt has no PTDT ref.
                } else if holds_open_find_object_actor(active_pkg, npc) {
                    // [design] Non-mandatory TES4 `Find` targeting a `CREA`/`NPC_` ObjectId
                    // with a live resolved actor target stays active until combat/scripts
                    // resolve the target or no living matching actors remain.
                } else if let Some(pkg_id) = npc.authoritative_package_id {
                    if (follow_done || active_pkg.is_some_and(package_has_done_state))
                        && npc.reported_goal_met_pkg != Some(pkg_id)
                    {
                        npc.reported_goal_met_pkg = Some(pkg_id);
                        if state.completed_daily_day.is_none() {
                            state.completed_daily_day = state.current_calendar_day;
                        }
                        if matches!(
                            active_pkg,
                            Some(OblivionPackageType::UseItemAt | OblivionPackageType::Find)
                        ) {
                            if let Some(target_ref) = npc.package_target_ref.filter(|target|
                                !actor_lookup.contains_key(target) && !state.package_actor_targets.contains(target)
                            ) {
                                state.pending_package_activations.push((id, target_ref, pkg_id));
                            }
                        }
                        state.pending_completed_packages.push((id, pkg_id));
                    }
                } else if let Some(entry) = npc
                    .packages
                    .iter()
                    .find(|p| Some(p.package_type) == active_pkg && p.once_per_day)
                {
                    if npc.completed_daily_packages.insert(entry.form_id) {
                        if state.completed_daily_day.is_none() {
                            state.completed_daily_day = state.current_calendar_day;
                        }
                        state.pending_completed_packages.push((id, entry.form_id));
                    }
                }
            }
        }
    }

    if let Some((arrest_id, _)) = closest_arrest_guard {
        state.pending_guard_arrests.push(arrest_id);
        if let Some(npc) = state.npcs.get_mut(&arrest_id) {
            npc.guard_arrest_cooldown = GUARD_ARREST_COOLDOWN_SECS;
        }
        state.guard_arrest_global_cooldown = GUARD_ARREST_COOLDOWN_SECS;
    }

    state.pending_chatter = select_enabled_chatter(&mut state.npcs, dt, |id| {
        !controls(id).0 && !state.combatants.contains(&id)
    });
}

/// [design] Headless human diameter matches the default character capsule.
/// Live actors use the model bounds learned by the physics system.
pub const NPC_MIN_SEPARATION: f32 = 44.0;
pub fn separate_overlapping_npcs(
    state: &mut OblivionAiSystemState,
    dt: f32,
    is_frozen: impl FnMut(FormId) -> bool,
) {
    separate_with_physics(state, dt, is_frozen, None);
}

fn separate_with_physics(
    state: &mut OblivionAiSystemState,
    dt: f32,
    mut frozen: impl FnMut(FormId) -> bool,
    mut phys: Option<&mut nvf_play::phys::PhysState>,
) {
    use bevy::math::Vec2;
    if !dt.is_finite() || dt <= 0. {
        return;
    }
    struct Body {
        id: FormId,
        center: Vec2,
        feet: f32,
        top: f32,
        radius: f32,
        travel_dir: Option<Vec2>,
    }
    // Precompute active leader/follower relationships in O(escorts) instead of O(N^2).
    let (follower_links, _) = compute_follower_maps(&state.npcs);
    let active_moving_leaders: BTreeSet<FormId> = state
        .npcs
        .iter()
        .filter(|(&id, n)| {
            !n.is_dead
                && n.unconscious_timer <= 0.0
                && !matches!(
                    n.current_package,
                    Some(
                        OblivionPackageType::Follow
                            | OblivionPackageType::Escort
                            | OblivionPackageType::Accompany
                    )
                )
                && (!n.path_waypoints.is_empty()
                    || n.package_target_pos.is_some_and(|g| {
                        (g[0] - n.pos[0]).hypot(g[1] - n.pos[1]) > WAYPOINT_ARRIVAL_RADIUS
                    }))
                && follower_links.get(&id).is_none_or(|ls| ls.is_empty())
        })
        .map(|(&id, _)| id)
        .collect();

    let mut actors: Vec<_> = state
        .npcs
        .iter_mut()
        .filter(|(_, n)| !n.is_dead && n.unconscious_timer <= 0.)
        .map(|(&id, n)| {
            let is_fixed = frozen(id) || n.active_drop.is_some() || n.verified_vertical_pose;
            let pos = Vec2::new(n.pos[0], n.pos[1]);
            let goal = n.package_target_pos.map(|g| Vec2::new(g[0], g[1]));
            let next_wp = n
                .path_waypoints
                .get(n.waypoint_idx)
                .map(|w| Vec2::new(w[0], w[1]))
                .or(goal);
            let travel_dir = next_wp.and_then(|t| (t - pos).try_normalize());
            // [design] Priority tiers (lower reserves space first):
            // 0 = fixed/frozen bodies, 1 = actively moving leaders,
            // 2 = other actors (idle / followers yielding to moving leaders).
            let tier: u8 = if is_fixed {
                0
            } else if active_moving_leaders.contains(&id) {
                1
            } else {
                2
            };
            (
                tier,
                goal.map_or(f32::INFINITY, |g| g.distance_squared(pos)),
                id,
                is_fixed,
                pos,
                goal,
                travel_dir,
                n,
            )
        })
        .collect();
    actors.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.total_cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    const SEP_BUCKET: f32 = 192.0;
    let sep_bucket = |p: Vec2| -> (i32, i32) {
        ((p.x / SEP_BUCKET).floor() as i32, (p.y / SEP_BUCKET).floor() as i32)
    };
    let mut occupied: BTreeMap<(u8, u32), Vec<Body>> = BTreeMap::new();
    let mut occupied_grid: std::collections::HashMap<((u8, u32), i32, i32), Vec<usize>> =
        std::collections::HashMap::new();
    let mut candidate_indices: Vec<usize> = Vec::new();
    for (_tier, _, id, fixed, pos, goal, travel_dir, n) in actors {
        let bounds = phys.as_deref();
        let height = bounds
            .and_then(|p| p.actor_heights.get(&id.0).copied())
            .filter(|h| h.is_finite() && *h > 0.);
        let capsule = nvf_play::phys::npc_params(height);
        let radius = bounds
            .and_then(|p| p.actor_block_radii.get(&id.0).copied())
            .filter(|r| r.is_finite() && *r > 0.)
            .unwrap_or(capsule.radius);
        let height = height.unwrap_or(capsule.height).max(2. * radius);
        let space_key = match n.space {
            Some(fnv_nav::Space::World(w)) => (1u8, w),
            Some(fnv_nav::Space::Interior(c)) => (0u8, c),
            None => (0u8, n.cell_id),
        };
        let cell = occupied.entry(space_key).or_default();
        let feet = n.pos[2];
        let mut center = pos;
        let mut budget = if fixed { 0. } else { n.move_speed.max(0.) * dt };
        let my_leaders = follower_links.get(&id);
        candidate_indices.clear();
        if budget > 0. && pos.x.is_finite() && pos.y.is_finite() {
            let (bx, by) = sep_bucket(center);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if let Some(bucket) = occupied_grid.get(&(space_key, bx + dx, by + dy)) {
                        candidate_indices.extend_from_slice(bucket);
                    }
                }
            }
            candidate_indices.sort_unstable();
        }
        for &other_idx in &candidate_indices {
            let other = &cell[other_idx];
            if budget <= 0. || feet >= other.top || feet + height <= other.feet {
                continue;
            }
            let offset = center - other.center;
            let overlap = radius + other.radius - offset.length();
            if overlap <= 0. {
                continue;
            }
            // Only coincident centers have no separation normal.
            let dir = offset
                .try_normalize()
                .or_else(|| goal.and_then(|g| (pos - g).perp().try_normalize()))
                .unwrap_or(Vec2::X);
            let step = overlap.min(budget);
            // If this actor is a follower standing ahead of their moving leader in a narrow
            // corridor, try stepping aside laterally (`±perp`) first so the leader can pass cleanly!
            let yielding_ahead_of_leader = my_leaders.is_some_and(|ls| ls.contains(&other.id))
                && other.travel_dir.is_some_and(|ld| dir.dot(ld) > 0.35);
            let axes = if yielding_ahead_of_leader {
                [dir.perp(), -dir.perp(), dir]
            } else {
                [dir, dir.perp(), -dir.perp()]
            };
            for axis in axes {
                let next = center + axis * step;
                if phys.as_deref_mut().is_some_and(|p| {
                    !capsule_clear(p, [center.x, center.y, feet], [next.x, next.y, feet], radius, height)
                }) {
                    continue;
                }
                center = next;
                budget -= step;
                break;
            }
        }
        n.pos = [center.x, center.y, feet];
        let body_idx = cell.len();
        cell.push(Body {
            id,
            center,
            feet,
            top: feet + height,
            radius,
            travel_dir,
        });
        if center.x.is_finite() && center.y.is_finite() {
            let (bx, by) = sep_bucket(center);
            occupied_grid
                .entry((space_key, bx, by))
                .or_default()
                .push(body_idx);
        }
    }
}

/// Resolves all bound weapon and bound armor `FormId`s granted by an Oblivion NPC's
/// authored spells using the loaded magic effect records.
pub fn bound_combat_items_for_spells(
    spells: &[FormId],
    magic: &fnv_game::oblivion_magic::OblivionMagicData,
) -> Vec<FormId> {
    let mut items = Vec::new();
    for spell_id in spells {
        let Some(spell) = magic.spells.get(spell_id) else {
            continue;
        };
        for eff in &spell.effects {
            let Some(mgef_id) = magic.magic_effects_by_sig.get(&eff.effect_sig) else {
                continue;
            };
            let Some(mgef) = magic.magic_effects.get(mgef_id) else {
                continue;
            };
            let item = mgef.associated_item;
            if item.0 != 0 && magic.bound_items.contains_key(&item) && !items.contains(&item) {
                items.push(item);
            }
        }
    }
    items
}

/// Conjures and equips any bound weapons/armor from an Oblivion NPC's `SPLO` spells
/// when the NPC enters combat, returning the list of bound items newly added to the
/// actor's inventory so they can be stripped cleanly upon death.
pub fn equip_npc_bound_combat_gear_tracked(
    actor: FormId,
    base_spells: &[FormId],
    extra_spells: &[FormId],
    magic: &fnv_game::oblivion_magic::OblivionMagicData,
    sim: &mut nvf_play::sim::SimState,
) -> Vec<FormId> {
    let mut all_spells = Vec::with_capacity(base_spells.len() + extra_spells.len());
    all_spells.extend_from_slice(base_spells);
    all_spells.extend_from_slice(extra_spells);
    let bound_items = bound_combat_items_for_spells(&all_spells, magic);
    if bound_items.is_empty() {
        return Vec::new();
    }
    let equipped = sim.world.equipment(actor).unwrap_or_default();
    let mut added = Vec::new();
    for item in bound_items {
        if equipped.contains(&item) {
            continue;
        }
        let has_item = sim.world.item_count(actor, item).unwrap_or(0) > 0;
        if !has_item && sim.world.add_item(actor, item, 1).is_ok() {
            added.push(item);
        }
        let _ = sim.world.equip(actor, item);
    }
    added
}

/// The host holds the active inventory in SimState, while Game owns the
/// actor's lifetime bookkeeping. Remember only garments actually displaced.
pub fn arm_bound_gear(
    game: &mut fnv_game::Game<'_>,
    actor: FormId,
    base_spells: &[FormId],
    extra_spells: &[FormId],
    magic: &fnv_game::oblivion_magic::OblivionMagicData,
    sim: &mut nvf_play::sim::SimState,
) -> usize {
    let before = sim.world.equipment(actor).unwrap_or_default();
    let added = equip_npc_bound_combat_gear_tracked(actor, base_spells, extra_spells, magic, sim);
    game.record_conjured_bound_items(actor, &added);
    if actor != FormId::PLAYER_REF && !added.is_empty() {
        let after = sim.world.equipment(actor).unwrap_or_default();
        game.extra
            .entry(actor)
            .or_default()
            .displaced_apparel
            .extend(before.into_iter().filter(|item| {
                !after.contains(item)
                    && !magic.bound_items.contains_key(item)
                    && sim
                        .world
                        .effective_slots(*item)
                        .is_some_and(|slots| slots != 0)
            }));
    }
    added.len()
}

/// Conjures and equips any bound weapons/armor from an Oblivion NPC's `SPLO` spells
/// when the NPC enters combat.
pub fn equip_npc_bound_combat_gear(
    actor: FormId,
    base_spells: &[FormId],
    extra_spells: &[FormId],
    magic: &fnv_game::oblivion_magic::OblivionMagicData,
    sim: &mut nvf_play::sim::SimState,
) -> usize {
    equip_npc_bound_combat_gear_tracked(actor, base_spells, extra_spells, magic, sim).len()
}

/// Unequips and removes tracked conjured bound items from a dead actor's inventory so
/// players cannot loot expired bound weapons or armor while leaving ordinary items intact.
pub fn strip_npc_bound_combat_gear(
    actor: FormId,
    conjured_items: &[FormId],
    sim: &mut nvf_play::sim::SimState,
) -> usize {
    let mut removed = 0usize;
    for &item in conjured_items {
        let count = sim.world.item_count(actor, item).unwrap_or(0);
        if count > 0 {
            let _ = sim.world.unequip(actor, item);
            if sim.world.remove_item(actor, item, 1).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

pub fn default_radiant_schedule(seed_id: u32) -> Vec<RadiantPackageEntry> {
    vec![
        RadiantPackageEntry {
            form_id: FormId(seed_id.wrapping_mul(2) | 1),
            package_type: OblivionPackageType::Wander,
            schedule: Schedule {
                month: -1,
                day_of_week: -1,
                date: 0,
                hour: 8,
                duration: 12,
            },
            priority: 5,
            must_complete: false,
            once_per_day: false,
            offers_services: true,
            conditions_pass: true,
        },
        RadiantPackageEntry {
            form_id: FormId(seed_id.wrapping_mul(2).wrapping_add(2)),
            package_type: OblivionPackageType::Sleep,
            schedule: Schedule {
                month: -1,
                day_of_week: -1,
                date: 0,
                hour: 20,
                duration: 12,
            },
            priority: 5,
            must_complete: false,
            once_per_day: false,
            offers_services: false,
            conditions_pass: true,
        },
    ]
}


#[cfg(test)]
mod portal_dwell_tests {
    use super::*;

    fn crossed(npc: &mut OblivionNpcAiState, door: u32, reverse: u32) {
        note_portal_crossing(npc, FormId(door), FormId(reverse));
        npc.portal_history = Some(PortalHistory {
            reverse: FormId(reverse),
            package: npc.authoritative_package_id,
            goal: npc.package_target_pos,
        });
    }

    #[test]
    fn arrival_door_is_held_even_when_package_and_goal_change() {
        let mut npc = OblivionNpcAiState::default();
        npc.authoritative_package_id = Some(FormId(0x10));
        npc.package_target_pos = Some([0.0, 0.0, 0.0]);
        crossed(&mut npc, 0xA, 0xB);
        // Same package and a far-moved goal: the old test alone let the actor go back.
        npc.package_target_pos = Some([9000.0, 0.0, 0.0]);
        assert!(reverse_for_same_goal(&npc, FormId(0xB)));
        // A different package on this side: still held for the dwell.
        npc.authoritative_package_id = Some(FormId(0x11));
        assert!(reverse_for_same_goal(&npc, FormId(0xB)));
        // An unrelated door is never held.
        assert!(!reverse_for_same_goal(&npc, FormId(0xC)));
        // Once the dwell has run out a changed package may go back.
        npc.reverse_door_dwell = 0.0;
        assert!(!reverse_for_same_goal(&npc, FormId(0xB)));
    }

    #[test]
    fn repeated_reversals_back_off_and_a_fresh_door_resets() {
        let mut npc = OblivionNpcAiState::default();
        crossed(&mut npc, 0xA, 0xB);
        assert_eq!(npc.reverse_door_dwell, PORTAL_REVERSE_DWELL_SECS);
        crossed(&mut npc, 0xB, 0xA);
        assert_eq!(npc.reverse_door_dwell, PORTAL_REVERSE_DWELL_SECS * 2.0);
        crossed(&mut npc, 0xA, 0xB);
        assert_eq!(npc.reverse_door_dwell, PORTAL_REVERSE_DWELL_SECS * 4.0);
        for _ in 0..12 {
            let (d, r) = if npc.portal_history.unwrap().reverse == FormId(0xA) { (0xA, 0xB) } else { (0xB, 0xA) };
            crossed(&mut npc, d, r);
        }
        assert_eq!(npc.reverse_door_dwell, PORTAL_REVERSE_DWELL_MAX_SECS);
        crossed(&mut npc, 0xD, 0xE);
        assert_eq!(npc.reversal_streak, 0);
        assert_eq!(npc.reverse_door_dwell, PORTAL_REVERSE_DWELL_SECS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_game::package::{Day, Schedule};
    use fnv_world::pathgrid::PathGridPoint;

    fn sample_pathgrid() -> PathGrid {
        PathGrid {
            form_id: 0x1001,
            cell: 0x2001,
            points: vec![
                PathGridPoint { pos: [0.0, 0.0, 0.0], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [100.0, 0.0, 0.0], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [100.0, 200.0, 0.0], connection_count: 2, auto_generated: false, enabled: true },
                PathGridPoint { pos: [200.0, 0.0, 0.0], connection_count: 2, auto_generated: false, enabled: true },
            ],
            adjacency: vec![vec![1, 2], vec![0, 3], vec![0, 3], vec![1, 2]],
            inter_cell: Vec::new(),
            ref_links: vec![fnv_world::pathgrid::PathGridRefLink {
                reference: 0x5555,
                points: vec![1],
            }],
        }
    }

    #[test]
    fn pgrd_route_step_and_linked_toggle() {
        let mut grid = sample_pathgrid();
        let route = plan_pgrd_route(&grid, [0.0, 0.0, 0.0], [200.0, 0.0, 0.0]);
        assert_eq!(route, Some(vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [200.0, 0.0, 0.0]]));

        let waypoints = route.unwrap_or_default();
        let mut pos = [0.0, 0.0, 0.0];
        let mut idx = 0usize;
        assert!(!step_along_waypoints(&mut pos, &waypoints, &mut idx, 100.0, 0.5, 10.0));
        assert!(pos[0] > 40.0 && pos[0] < 60.0);
        assert!(step_along_waypoints(&mut pos, &waypoints, &mut idx, 200.0, 2.0, 10.0));
        assert_eq!(idx, waypoints.len());

        assert_eq!(toggle_linked_pathpoints(&mut grid, 0x5555, false), 1);
        let rerouted = plan_pgrd_route(&grid, [0.0, 0.0, 0.0], [200.0, 0.0, 0.0]);
        assert_eq!(
            rerouted,
            Some(vec![[0.0, 0.0, 0.0], [100.0, 200.0, 0.0], [200.0, 0.0, 0.0]])
        );
    }

    #[test]
    fn faction_and_aidt_hostility_without_keywords() {
        let f_npc = FormId(0x0100);
        let f_player = FormId(0x0200);
        let mut reactions = BTreeMap::new();
        reactions.insert((f_npc, f_player), -50);

        let mut npc = OblivionNpcAiState {
            form_id: FormId(0x0010),
            aggression: 35,
            confidence: 40,
            factions: vec![(f_npc, 0)],
            hp_ratio: 1.0,
            ..Default::default()
        };

        // Hostile purely through FACT reaction modifier + AIDT aggression (35 - (-50) = 85).
        assert_eq!(
            evaluate_npc_combat_disposition(&npc, &[(f_player, 0)], &reactions, 0),
            OblivionCombatDisposition::Hostile
        );

        // Low HP relative to confidence triggers flee.
        npc.hp_ratio = 0.2;
        assert_eq!(
            evaluate_npc_combat_disposition(&npc, &[(f_player, 0)], &reactions, 0),
            OblivionCombatDisposition::Flee
        );

        // Guard bounty threshold triggers hostility only at >= 500.
        let guard = OblivionNpcAiState {
            form_id: FormId(0x0011),
            is_guard: true,
            aggression: 5,
            confidence: 100,
            ..Default::default()
        };
        assert_eq!(
            evaluate_npc_combat_disposition(&guard, &[], &reactions, 499),
            OblivionCombatDisposition::Neutral
        );
        assert_eq!(
            evaluate_npc_combat_disposition(&guard, &[], &reactions, 500),
            OblivionCombatDisposition::Hostile
        );
    }

    #[test]
    fn shop_hours_and_radiant_schedule() {
        let hours = OblivionShopHours::default();
        assert!(!is_shop_open_at(Some(&hours), 7.99));
        assert!(is_shop_open_at(Some(&hours), 8.0));
        assert!(is_shop_open_at(Some(&hours), 14.5));
        assert!(is_shop_open_at(Some(&hours), 20.0));
        assert!(!is_shop_open_at(Some(&hours), 20.01));

        let overnight = OblivionShopHours { open_hour: 22.0, close_hour: 4.0 };
        assert!(overnight.is_open(23.5));
        assert!(overnight.is_open(2.0));
        assert!(!overnight.is_open(12.0));

        let mut npc = OblivionNpcAiState {
            packages: vec![
                RadiantPackageEntry {
                    form_id: FormId(1),
                    package_type: OblivionPackageType::Wander,
                    schedule: Schedule { month: -1, day_of_week: -1, date: 0, hour: 8, duration: 12 },
                    priority: 10,
                    must_complete: false,
                    once_per_day: false,
                    offers_services: true,
                    conditions_pass: true,
                },
                RadiantPackageEntry {
                    form_id: FormId(2),
                    package_type: OblivionPackageType::Sleep,
                    schedule: Schedule { month: -1, day_of_week: -1, date: 0, hour: 20, duration: 12 },
                    priority: 10,
                    must_complete: false,
                    once_per_day: false,
                    offers_services: false,
                    conditions_pass: true,
                },
            ],
            ..Default::default()
        };

        let noon = Clock { hour: 12.0, today: Day::default(), yesterday: Day::default() };
        assert_eq!(update_npc_radiant_schedule(&mut npc, &noon), Some(OblivionPackageType::Wander));
        assert!(can_offer_services_now(&npc, &noon, Some(&hours)));

        let midnight = Clock { hour: 23.0, today: Day::default(), yesterday: Day::default() };
        assert_eq!(update_npc_radiant_schedule(&mut npc, &midnight), Some(OblivionPackageType::Sleep));
        assert!(!can_offer_services_now(&npc, &midnight, Some(&hours)));
    }

    #[test]
    fn essential_recovery_and_chatter_cooldown() {
        let mut npc = OblivionNpcAiState {
            form_id: FormId(0x10),
            essential: true,
            hp_ratio: 0.0,
            ..Default::default()
        };
        assert!(knock_out_essential(&mut npc));
        assert_eq!(
            evaluate_npc_combat_disposition(&npc, &[], &BTreeMap::new(), 0),
            OblivionCombatDisposition::Unconscious
        );
        assert!(!tick_essential_recovery(&mut npc, 4.0));
        assert!(tick_essential_recovery(&mut npc, 6.5));
        assert!(npc.hp_ratio >= 0.5);

        let mut map = BTreeMap::new();
        map.insert(
            FormId(1),
            OblivionNpcAiState { form_id: FormId(1), cell_id: 10, pos: [0.0, 0.0, 0.0], ..Default::default() },
        );
        map.insert(
            FormId(2),
            OblivionNpcAiState { form_id: FormId(2), cell_id: 10, pos: [120.0, 0.0, 0.0], ..Default::default() },
        );
        let first = select_npc_chatter_pairs(&mut map, 0.016);
        assert_eq!(first.len(), 1);
        assert!(select_npc_chatter_pairs(&mut map, 1.0).is_empty());
        let after_cd = select_npc_chatter_pairs(&mut map, DEFAULT_CHATTER_COOLDOWN_SECS);
        assert_eq!(after_cd.len(), 1);
    }

    #[test]
    fn escort_cross_door_and_fnv_gate() {
        let mut npc = OblivionNpcAiState {
            form_id: FormId(7),
            escort_target: Some(FormId(9)),
            last_escort_cell: Some(100),
            ..Default::default()
        };
        assert_eq!(update_escort_cross_door(&mut npc, 100), None);
        assert_eq!(update_escort_cross_door(&mut npc, 200), Some((100, 200)));
        assert!(npc.needs_door_follow);

        // PLAYER_REF (0x14) must be in actor_lookup so confirmed player-escort space
        // transitions stage cleanly and commit atomically once the host confirms!
        let mut sys = OblivionAiSystemState {
            player_cell_id: 100,
            player_space: Some(fnv_nav::Space::Interior(100)),
            player_pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        let mut grid200 = sample_pathgrid();
        grid200.cell = 200;
        sys.pathgrids.insert(200, grid200);
        sys.npcs.insert(
            FormId(0x23999),
            OblivionNpcAiState {
                form_id: FormId(0x23999),
                cell_id: 100,
                space: Some(fnv_nav::Space::Interior(100)),
                pos: [0.0, 0.0, 0.0],
                escort_target: Some(FormId::PLAYER_REF),
                last_escort_cell: Some(100),
                last_escort_space: Some(fnv_nav::Space::Interior(100)),
                ..Default::default()
            },
        );
        sys.player_cell_id = 200;
        sys.player_space = Some(fnv_nav::Space::Interior(200));
        sys.player_pos = [200.0, 0.0, 0.0];
        step_oblivion_ai_state(&mut sys, 0.1);
        assert_eq!(sys.pending_escort_transitions, vec![(FormId(0x23999), 100, 200)]);
        // Staging must NOT mutate ownership before host confirmation:
        let staged = sys.npcs.get(&FormId(0x23999)).unwrap();
        assert_eq!(staged.cell_id, 100);
        assert!(staged.needs_door_follow);
        assert!(commit_escort_space_transition(
            &mut sys,
            FormId(0x23999),
            100,
            200,
            Some(fnv_nav::Space::Interior(100)),
            Some(fnv_nav::Space::Interior(200)),
            Some([200.0, 0.0, 0.0]),
            |_, _, _| true,
        ));
        let escort = sys.npcs.get(&FormId(0x23999)).unwrap();
        assert_eq!(escort.cell_id, 200);
        assert_eq!(escort.space, Some(fnv_nav::Space::Interior(200)));
        assert!(!escort.needs_door_follow);

        // Radiant AI Wander schedule plans a PGRD route automatically.
        let mut wander_sys = OblivionAiSystemState::default();
        wander_sys.clock.hour = 12.0;
        wander_sys.pathgrids.insert(0x2001, sample_pathgrid());
        wander_sys.npcs.insert(
            FormId(0x3001),
            OblivionNpcAiState {
                form_id: FormId(0x3001),
                cell_id: 0x2001,
                pos: [0.0, 0.0, 0.0],
                packages: default_radiant_schedule(0x3001),
                ..Default::default()
            },
        );
        step_oblivion_ai_state(&mut wander_sys, 0.25);
        let walker = wander_sys.npcs.get(&FormId(0x3001)).unwrap();
        assert_eq!(walker.current_package, Some(OblivionPackageType::Wander));
        assert!(walker.pos[0].abs() + walker.pos[1].abs() > 1.0);

        // FNV default must leave oblivion_game() false so Bevy Update system stays idle.
        assert!(!nvf_assets::data::oblivion_game());
    }

    #[test]
    fn p0_2_authored_pack_navigation_and_pending_output_consumption() {
        let mut sys = OblivionAiSystemState::default();
        sys.clock.hour = 12.0;
        sys.player_cell_id = 0x200;
        sys.player_space = Some(fnv_nav::Space::Interior(0x200));
        sys.player_pos = [320.0, 0.0, 0.0];
        sys.pathgrids.insert(0x200, sample_pathgrid());

        // Baurus starts with an authored Escort package targeting PLAYER_REF in cell 0x100,
        // NOT the synthetic Wander+Sleep schedule.
        let baurus = FormId(0x0002_3999);
        let mut npc = OblivionNpcAiState {
            form_id: baurus,
            cell_id: 0x100,
            space: Some(fnv_nav::Space::Interior(0x100)),
            pos: [0.0, 0.0, 0.0],
            is_guard: true,
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(0x000A_0001)),
            map_package_type(fnv_game::package::PackageType::Escort),
            Some(FormId::PLAYER_REF),
            Some(0x100),
            Some([200.0, 0.0, 0.0]),
            None,
        );
        npc.last_escort_cell = Some(0x100);
        npc.last_escort_space = Some(fnv_nav::Space::Interior(0x100));
        sys.npcs.insert(baurus, npc);

        // Travel NPC with authored destination must steer toward destination even without Wander.
        let traveler = FormId(0x000A_0002);
        let mut t_npc = OblivionNpcAiState {
            form_id: traveler,
            cell_id: 0x200,
            space: Some(fnv_nav::Space::Interior(0x200)),
            pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut t_npc,
            Some(FormId(0x000A_0003)),
            map_package_type(fnv_game::package::PackageType::Travel),
            None,
            Some(0x200),
            Some([200.0, 0.0, 0.0]),
            None,
        );
        sys.npcs.insert(traveler, t_npc);

        // Step 1: Escort crosses 0x100 -> 0x200; guard bounty triggers Hostile disposition.
        sys.player_bounty = GUARD_BOUNTY_HOSTILE_THRESHOLD;
        step_oblivion_ai_state(&mut sys, 0.25);

        assert_eq!(sys.pending_escort_transitions, vec![(baurus, 0x100, 0x200)]);
        assert_eq!(sys.pending_dispositions.get(&baurus), Some(&OblivionCombatDisposition::Hostile));
        assert_eq!(sys.npcs[&traveler].current_package, Some(OblivionPackageType::Travel));
        assert!(sys.npcs[&traveler].pos[0] > 1.0, "authored Travel must move toward destination");

        // Consume pending outputs and confirm queues are drained and NPC state updated.
        let consumed = consume_pending_ai_outputs(&mut sys);
        assert_eq!(consumed.escort_transitions, vec![(baurus, 0x100, 0x200)]);
        assert_eq!(consumed.dispositions.get(&baurus), Some(&OblivionCombatDisposition::Hostile));
        assert!(sys.pending_escort_transitions.is_empty());
        assert!(sys.pending_dispositions.is_empty());
        assert!(sys.pending_chatter.is_empty());
        assert_eq!(sys.npcs[&baurus].current_disposition, OblivionCombatDisposition::Hostile);
        assert_eq!(sys.npcs[&baurus].current_package, Some(OblivionPackageType::Escort));

        // Verify all required package types map cleanly.
        for ty in [
            fnv_game::package::PackageType::Eat,
            fnv_game::package::PackageType::Travel,
            fnv_game::package::PackageType::Escort,
            fnv_game::package::PackageType::Follow,
            fnv_game::package::PackageType::UseItemAt,
            fnv_game::package::PackageType::CastMagic,
        ] {
            assert!(map_package_type(ty).is_some(), "expected mapping for {ty:?}");
        }
    }
}

#[cfg(test)]
#[test]
fn script_pause_and_run_restore_package_speed() {
    let mut state = OblivionAiSystemState::default();
    let id = FormId(42);
    state.npcs.insert(
        id,
        OblivionNpcAiState {
            essential: true,
            unconscious_timer: 2.0,
            move_speed: 125.0,
            ..Default::default()
        },
    );
    step_scripted_ai(&mut state, 0.5, |_| (true, true));
    assert_eq!(state.npcs[&id].unconscious_timer, 2.0);
    step_scripted_ai(&mut state, 0.5, |_| (false, true));
    assert_eq!(state.npcs[&id].move_speed, 125.0);
    assert!(state.npcs[&id].unconscious_timer < 2.0);
    if let Some(npc) = state.npcs.get_mut(&id) {
        npc.unconscious_timer = 0.0;
        npc.authoritative_package_id = Some(FormId(123));
        npc.current_package = Some(OblivionPackageType::Wander);
        npc.path_waypoints.push([1000., 0., 0.]);
    }
    step_scripted_ai(&mut state, 0.5, |_| (false, true));
    assert_eq!(state.npcs[&id].pos[0], 125.);
    step_scripted_ai(&mut state, 0.5, |_| (false, false));
    assert_eq!(state.npcs[&id].pos[0], 187.5);
}

#[cfg(test)]
#[test]
fn tes4_resident_sigs_and_external_pose_sync() {
    assert!(is_tes4_resident_sig(b"ACHR"));
    assert!(is_tes4_resident_sig(b"ACRE"));
    assert!(!is_tes4_resident_sig(b"REFR"));

    let mut npc = OblivionNpcAiState {
        form_id: FormId(0x0001_FC43), // Valen Dreth
        cell_id: 0x0002_1F25,
        pos: [100.0, 200.0, 0.0],
        path_waypoints: vec![[150.0, 200.0, 0.0]],
        waypoint_idx: 0,
        ..Default::default()
    };
    // Small drift during normal PGRD walk does not wipe waypoints.
    assert!(!sync_external_pose(&mut npc, 0x0002_1F25, [112.0, 200.0, 0.0]));
    assert_eq!(npc.pos, [100.0, 200.0, 0.0]);
    assert_eq!(npc.path_waypoints.len(), 1);

    // Script MoveTo teleport adopts new pose and clears stale waypoints.
    assert!(sync_external_pose(&mut npc, 0x0002_1F25, [600.0, 200.0, 0.0]));
    assert_eq!(npc.pos, [600.0, 200.0, 0.0]);
    assert!(npc.path_waypoints.is_empty());

    // Cell change adopts new cell + pose.
    assert!(sync_external_pose(&mut npc, 0x0002_C108, [605.0, 200.0, 0.0]));
    assert_eq!(npc.cell_id, 0x0002_C108);
    assert_eq!(npc.pos, [605.0, 200.0, 0.0]);
}

#[cfg(test)]
#[test]
fn guard_vs_civilian_arrest_and_authored_profile_sync() {
    let mut state = OblivionAiSystemState { player_cell_id: 0x2001, player_pos: [100.0, 100.0, 0.0], player_bounty: 40, ..Default::default() };

    let guard_id = FormId(0x0001_1001);
    let civilian_id = FormId(0x0001_1002);
    let imperial_legion = FormId(0x0000_0034);
    let extra_fac = FormId(0x0000_0099);

    let mut guard = OblivionNpcAiState {
        form_id: guard_id,
        cell_id: 0x2001,
        pos: [160.0, 100.0, 0.0],
        ..Default::default()
    };
    let mut dyn_fac = BTreeMap::new();
    dyn_fac.insert(extra_fac, 1i8);
    sync_actor_authored_ai_profile(
        &mut guard,
        true,
        &[(imperial_legion, 2)],
        Some(&dyn_fac),
        (Some(15), Some(100), Some(60), Some(100)),
        false,
    );
    assert!(guard.is_guard);
    assert_eq!(guard.aggression, 15);
    assert_eq!(guard.confidence, 100);
    assert_eq!(guard.responsibility, 100);
    assert!(guard.factions.contains(&(imperial_legion, 2)));
    assert!(guard.factions.contains(&(extra_fac, 1)));

    // Magic combat override preserves modified aggression/confidence on initial load.
    let mut frenzied = OblivionNpcAiState {
        form_id: civilian_id,
        cell_id: 0x2001,
        pos: [140.0, 100.0, 0.0],
        aggression: 95,
        ..Default::default()
    };
    sync_actor_authored_ai_profile(
        &mut frenzied,
        false,
        &[],
        None,
        (Some(5), Some(50), Some(50), Some(50)),
        true,
    );
    assert!(!frenzied.is_guard);
    assert_eq!(frenzied.aggression, 95, "magic override must be preserved");

    state.npcs.insert(guard_id, guard);
    state.npcs.insert(civilian_id, frenzied);

    step_oblivion_ai_state(&mut state, 0.25);
    let out = consume_pending_ai_outputs(&mut state);
    assert_eq!(
        out.guard_arrests,
        vec![guard_id],
        "only classified guards initiate arrest for witnessed bounty"
    );
}

#[cfg(test)]
#[test]
fn single_guard_arrest_and_resist_cooldown_prevents_spam() {
    let mut state = OblivionAiSystemState {
        player_cell_id: 0x3001,
        player_pos: [0.0, 0.0, 0.0],
        player_bounty: 100,
        ..Default::default()
    };
    let g_far = FormId(0x0001_2001);
    let g_close = FormId(0x0001_2002);
    let g_mid = FormId(0x0001_2003);
    for (id, x) in [(g_far, 140.0), (g_close, 50.0), (g_mid, 95.0)] {
        let mut npc = OblivionNpcAiState {
            form_id: id,
            cell_id: 0x3001,
            pos: [x, 0.0, 0.0],
            is_guard: true,
            ..Default::default()
        };
        sync_actor_authored_ai_profile(&mut npc, true, &[], None, (Some(5), Some(100), Some(60), Some(100)), false);
        state.npcs.insert(id, npc);
    }

    // 1. Only the single closest guard opens an arrest prompt; nearby guards never pile on.
    step_oblivion_ai_state(&mut state, 0.25);
    let out1 = consume_pending_ai_outputs(&mut state);
    assert_eq!(out1.guard_arrests, vec![g_close]);
    assert!(state.guard_arrest_global_cooldown > 0.0);

    // 2. Immediate next frame produces zero additional prompts from the other two guards.
    step_oblivion_ai_state(&mut state, 0.25);
    assert!(consume_pending_ai_outputs(&mut state).guard_arrests.is_empty());

    // 3. Resisting arrest alerts all nearby guards and suppresses new arrest prompts for the resist cooldown.
    let nearby = nearby_guards_for_arrest(&state, g_close);
    assert_eq!(nearby, vec![g_far, g_close, g_mid]);
    record_guard_arrest_resisted(&mut state, &nearby);
    assert!(state.guard_arrest_global_cooldown >= GUARD_ARREST_RESIST_COOLDOWN_SECS);
    for g in &nearby {
        assert!(state.resisting_guards.contains(g));
    }
    for _ in 0..20 {
        step_oblivion_ai_state(&mut state, 1.0);
        assert!(consume_pending_ai_outputs(&mut state).guard_arrests.is_empty());
    }

    // 4. Advance real simulation time past the resist cooldown without manually zeroing timers.
    // While resisting guards are still actively hostile, arrest remains suppressed even after
    // the timer expires; once combat ends via clear_guard_arrest_on_resolution, arrest resumes.
    for _ in 0..30 {
        step_oblivion_ai_state(&mut state, 1.0);
        assert!(consume_pending_ai_outputs(&mut state).guard_arrests.is_empty());
    }
    assert_eq!(state.guard_arrest_global_cooldown, 0.0, "resist cooldown must expire through real dt stepping");
    for npc in state.npcs.values() {
        assert_eq!(npc.guard_arrest_cooldown, 0.0, "per-guard cooldown must also expire through real dt stepping");
    }
    // End active resistance combat (e.g. player yielded / combat disengaged); no manual cooldown reset!
    clear_guard_arrest_on_resolution(&mut state);
    for npc in state.npcs.values_mut() {
        npc.combat_target_player = false;
    }
    step_oblivion_ai_state(&mut state, 0.25);
    let out4 = consume_pending_ai_outputs(&mut state);
    assert_eq!(out4.guard_arrests.len(), 1);
    assert!(nearby.contains(&out4.guard_arrests[0]));
}

#[cfg(test)]
#[test]
fn daily_package_calendar_day_identity_and_rollover() {
    let mut state = OblivionAiSystemState::default();
    let npc_id = FormId(0x0002_2001);
    let daily_pkg = FormId(0x0002_2010);

    let mut npc = OblivionNpcAiState {
        form_id: npc_id,
        cell_id: 0x2001,
        pos: [0.0, 0.0, 0.0],
        packages: vec![RadiantPackageEntry {
            form_id: daily_pkg,
            package_type: OblivionPackageType::Travel,
            schedule: fnv_game::package::Schedule {
                month: -1,
                day_of_week: -1,
                date: 0,
                hour: 8,
                duration: 12,
            },
            priority: 10,
            must_complete: false,
            once_per_day: true,
            offers_services: false,
            conditions_pass: true,
        }],
        ..Default::default()
    };
    npc.completed_daily_packages.insert(daily_pkg);
    state.npcs.insert(npc_id, npc);
    state.clock.hour = 10.0;

    // 1. Legacy restore (completed_daily_day == None) adopts day 10 without wiping completions.
    assert!(!state.sync_calendar_day(10));
    assert_eq!(state.completed_daily_day, Some(10));
    assert!(state.npcs[&npc_id].completed_daily_packages.contains(&daily_pkg));

    // 2. Same-day tick/cold reload keeps once-per-day package rejected.
    step_oblivion_ai_state(&mut state, 0.1);
    assert_eq!(state.npcs[&npc_id].current_package, None);

    // 3. Midnight / Wait rollover to day 11 resets completions BEFORE schedule selection.
    state.current_calendar_day = Some(11);
    step_oblivion_ai_state(&mut state, 0.1);
    assert_eq!(state.completed_daily_day, Some(11));
    assert!(state.npcs[&npc_id].completed_daily_packages.is_empty());
    assert_eq!(
        state.npcs[&npc_id].current_package,
        Some(OblivionPackageType::Travel)
    );

    // 4. Multi-day fast travel jump (day 11 -> day 15) also resets completions.
    state.npcs.get_mut(&npc_id).unwrap().completed_daily_packages.insert(daily_pkg);
    assert!(state.sync_calendar_day(15));
    assert!(state.npcs[&npc_id].completed_daily_packages.is_empty());
}

#[test]
fn hostile_enemy_detects_pursues_and_emits_melee_attack() {
    let mut state = OblivionAiSystemState::default();
    let cell = 0x0001_FBB9;
    let bandit = FormId(0x0003_AA01);
    state.player_cell_id = cell;
    state.player_pos = [300.0, 0.0, 0.0];
    state.npcs.insert(
        bandit,
        OblivionNpcAiState {
            form_id: bandit,
            cell_id: cell,
            pos: [0.0, 0.0, 0.0],
            aggression: 90,
            confidence: 100,
            attack_damage: 14.0,
            ..Default::default()
        },
    );

    // Enemy starts 300u away: detects player and runs toward them instead of wandering.
    step_oblivion_ai_state(&mut state, 0.5);
    assert!(state.npcs[&bandit].combat_target_player);
    assert!(state.npcs[&bandit].pos[0] > 50.0, "hostile enemy should pursue player");
    assert!(state.pending_melee_attacks.is_empty(), "too far to swing on first step");

    // Advance until enemy closes into melee strike range (<= 128u) and swings.
    let mut swung = false;
    for _ in 0..8 {
        step_oblivion_ai_state(&mut state, 0.35);
        let out = consume_pending_ai_outputs(&mut state);
        if let Some(atk) = out.melee_attacks.first() {
            assert_eq!(atk.attacker, bandit);
            assert_eq!(atk.damage, 14.0);
            swung = true;
            break;
        }
    }
    assert!(swung, "hostile enemy must emit a melee attack once inside strike range");
}

#[test]
fn use_item_at_package_emits_target_activation_and_stair_z_arrival() {
    let mut state = OblivionAiSystemState::default();
    let cell = 0x0001_FBB9;
    let renote = FormId(0x0003_2A15);
    let pkg = FormId(0x0004_E90C);
    let switch_ref = FormId(0x0004_E90D);
    state.player_cell_id = cell;
    let mut npc = OblivionNpcAiState {
        form_id: renote,
        cell_id: cell,
        pos: [760.0, 128.0, -76.0], // 44u vertical stair offset from switch at z=-32
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(pkg),
        Some(OblivionPackageType::UseItemAt),
        Some(switch_ref),
        Some(cell),
        Some([800.0, 128.0, -32.0]),
        None,
    );
    state.npcs.insert(renote, npc);

    step_oblivion_ai_state(&mut state, 0.5);
    let out = consume_pending_ai_outputs(&mut state);
    assert_eq!(out.package_activations, vec![(renote, switch_ref, pkg)]);
    assert_eq!(out.completed_packages, vec![(renote, pkg)]);
}

#[test]
fn continuous_packages_do_not_complete_and_flee_ambush_door_work() {
    assert!(!package_has_done_state(OblivionPackageType::Follow));
    assert!(!package_has_done_state(OblivionPackageType::Accompany));
    assert!(!package_has_done_state(OblivionPackageType::Sleep));
    assert!(!package_has_done_state(OblivionPackageType::Eat));
    assert!(!package_has_done_state(OblivionPackageType::Wander));
    assert!(package_has_done_state(OblivionPackageType::Travel));
    assert!(package_has_done_state(OblivionPackageType::Escort));
    assert!(package_has_done_state(OblivionPackageType::Ambush));
    assert!(package_has_done_state(OblivionPackageType::FleeNonCombat));

    // Smooth yaw interpolation never snaps more than 9 rad/s * dt.
    let h = step_heading(0.0, true, std::f32::consts::PI * 0.9, 0.05);
    assert!(h > 0.0 && h <= 0.46, "expected bounded turn step, got {h}");

    // FleeNonCombat moves away from threat rather than toward it.
    let mut state = OblivionAiSystemState::default();
    let cell = 0x1001;
    let runner = FormId(0x2001);
    let mut npc = OblivionNpcAiState {
        form_id: runner,
        cell_id: cell,
        pos: [100.0, 0.0, 0.0],
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut npc,
        Some(FormId(0x3001)),
        Some(OblivionPackageType::FleeNonCombat),
        None,
        Some(cell),
        Some([0.0, 0.0, 0.0]),
        None,
    );
    state.npcs.insert(runner, npc);
    step_oblivion_ai_state(&mut state, 0.5);
    assert!(state.npcs[&runner].pos[0] > 120.0, "FleeNonCombat must move away from threat");

    // Cross-cell travel walks to the XTEL load door and emits a door transition.
    let mut state2 = OblivionAiSystemState::default();
    let traveler = FormId(0x2002);
    let mut npc2 = OblivionNpcAiState {
        form_id: traveler,
        cell_id: 0x1001,
        pos: [10.0, 0.0, 0.0],
        cross_cell_door_pos: Some([20.0, 0.0, 0.0]),
        cross_cell_dest: Some((0x1002, [500.0, 500.0, 0.0])),
        ..Default::default()
    };
    apply_authoritative_game_sync(
        &mut npc2,
        Some(FormId(0x3002)),
        Some(OblivionPackageType::Travel),
        None,
        Some(0x1002),
        Some([800.0, 500.0, 0.0]),
        None,
    );
    state2.npcs.insert(traveler, npc2);
    step_oblivion_ai_state(&mut state2, 0.5);
    let out2 = consume_pending_ai_outputs(&mut state2);
    assert_eq!(out2.door_transitions, vec![(traveler, 0x1002, [500.0, 500.0, 0.0])]);
}


/// Overlays runtime `Game::forms` faction reaction mutations (`SetFactionReaction`,
/// `ModFactionReaction`, `SetEnemy`, `SetAlly`) onto `state.faction_reactions` while
/// preserving static ESM baselines so cleared overrides restore cleanly and direct
/// non-overridden entries remain untouched.
fn sync_runtime_faction_reactions(
    game: &fnv_game::Game<'_>,
    state: &mut OblivionAiSystemState,
) {
    let mut overrides: BTreeMap<(FormId, FormId), i32> = BTreeMap::new();
    for (&a, map) in &game.forms.faction_reactions {
        for (&b, &rel) in map {
            let mapped = match rel {
                1 => -100,
                0 => 0,
                2 | 3 => 100,
                _ => continue,
            };
            overrides.insert((a, b), mapped);
        }
    }
    for (&a, map) in &game.forms.faction_modifiers {
        for (&b, &modifier) in map {
            let clamped = modifier.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            overrides.insert((a, b), clamped);
        }
    }
    if overrides.is_empty() && state.faction_reaction_baselines.is_empty() {
        return;
    }
    let stale: Vec<(FormId, FormId)> = state
        .faction_reaction_baselines
        .keys()
        .filter(|pair| !overrides.contains_key(pair))
        .copied()
        .collect();
    for pair in stale {
        if let Some(baseline) = state.faction_reaction_baselines.remove(&pair) {
            if let Some(old) = baseline {
                state.faction_reactions.insert(pair, old);
            } else {
                state.faction_reactions.remove(&pair);
            }
        }
    }
    for (pair, value) in overrides {
        state
            .faction_reaction_baselines
            .entry(pair)
            .or_insert_with(|| state.faction_reactions.get(&pair).copied());
        state.faction_reactions.insert(pair, value);
    }
}

/// Returns the live combat target of `actor` in `Game::awareness`, mirroring
/// `npc_combat` by retaining the most recently detected living target across
/// brief line-of-sight dips while `State::Combat` remains active.
fn active_combat_target(game: &fnv_game::Game<'_>, actor: FormId) -> Option<FormId> {
    let aw = game.awareness.get(actor)?;
    if aw.state != fnv_game::awareness::State::Combat {
        return None;
    }
    aw.combat_target()
        .map(|(target, _)| target)
        .filter(|&target| (target == FormId::PLAYER_REF || game.present(target)) && !game.is_dead(target))
        .or_else(|| {
            aw.targets
                .iter()
                .filter(|(&target, t)| {
                    t.detected.is_some()
                        && (target == FormId::PLAYER_REF || game.present(target))
                        && !game.is_dead(target)
                })
                .max_by(|x, y| {
                    x.1.detected
                        .unwrap_or(0.0)
                        .total_cmp(&y.1.detected.unwrap_or(0.0))
                })
                .map(|(&target, _)| target)
        })
}

/// Returns true when a non-mandatory TES4 `PackageType::Find` package targeting a
/// `CREA`/`NPC_` `ObjectId` currently tracks a live resolved actor target and must stay
/// open on arrival in both immediate and deferred completion paths.
fn holds_open_find_object_actor(
    active_pkg: Option<OblivionPackageType>,
    npc: &OblivionNpcAiState,
) -> bool {
    active_pkg == Some(OblivionPackageType::Find)
        && npc.find_object_actor_active
        && (npc.package_flags & fnv_game::package::flags::MUST_COMPLETE == 0)
}

/// Resolves the package interaction target plus whether it is a live TES4 `Find`
/// `ObjectId(CREA|NPC_)` actor target — strictly BEFORE `classify_package_refs` merges
/// any `PLDT` `NearReference` location anchor so absent actors never keep
/// `find_object_actor_active` set via a location fallback.
pub fn resolve_tes4_find_object_actor_state(
    game: &fnv_game::Game<'_>,
    world: &fnv_sim::World<'_>,
    actor_id: FormId,
    actor_cell: u32,
    actor_pos: [f32; 3],
    def: &fnv_game::package::PackageDef,
) -> (Option<FormId>, bool) {
    let find_actor_target =
        resolve_tes4_find_actor_target(game, world, actor_id, actor_cell, actor_pos, def);
    let find_object_actor_active = find_actor_target.is_some();
    let target_ref = game
        .package_interaction_target_in(world, actor_id, def)
        .or(find_actor_target);
    (target_ref, find_object_actor_active)
}

/// Returns true when `def` is a TES4 `PackageType::Find` package whose `PTDT` targets a
/// `CREA` or `NPC_` base form (`TargetKind::ObjectId(Some(base))`).
pub fn is_tes4_find_actor_object_package(
    game: &fnv_game::Game<'_>,
    world: &fnv_sim::World<'_>,
    def: &fnv_game::package::PackageDef,
) -> bool {
    use fnv_game::package::{PackageType, TargetKind};
    if !game.is_oblivion() || def.ty != PackageType::Find {
        return false;
    }
    let Some(TargetKind::ObjectId(Some(base))) = def.target.map(|t| t.kind) else {
        return false;
    };
    matches!(world.forms.sig(base).as_ref(), Some(b"CREA" | b"NPC_"))
}

/// Synchronizes whether player movement (`group::MOVEMENT = 0`) is locked by
/// `DisablePlayerControls` / `DisablePlayerControlsAlt` so partial locks (fighting, POV,
/// menus) do not allow distant free-roam `StartConversation` speakers to fire remotely.
pub fn sync_player_movement_locked(
    game: &fnv_game::Game<'_>,
    state: &mut OblivionAiSystemState,
) {
    state.player_movement_locked = game.controls_locked()[nvf_play::control::group::MOVEMENT];
}

/// Checks unobstructed eye-level LOS between two NPCs before NPC-vs-NPC combat acquisition
/// or non-self ally assist so actors behind solid dungeon walls, floors, or closed doors
/// do not omni-aggro. When `phys` is loaded, casts a 3D static geometry ray (`no_actors`);
/// headless callers without physics fall back to a same-room proximity check (`dz <= 260u`,
/// `dist <= 220u`).
pub fn npc_combat_has_clear_los(
    phys: Option<&mut nvf_play::phys::PhysState>,
    from_pos: [f32; 3],
    to_pos: [f32; 3],
) -> bool {
    if !(from_pos.iter().all(|v| v.is_finite()) && to_pos.iter().all(|v| v.is_finite())) {
        return false;
    }
    let from = [from_pos[0], from_pos[1], from_pos[2] + 48.0];
    let to = [to_pos[0], to_pos[1], to_pos[2] + 48.0];
    let delta = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let dist = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
    if !dist.is_finite() {
        return false;
    }
    if dist <= 8.0 {
        return true;
    }
    let Some(p) = phys else {
        let dz = (to_pos[2] - from_pos[2]).abs();
        return dz.is_finite() && dz <= 260.0 && dist <= 220.0;
    };
    let unit = [delta[0] / dist, delta[1] / dist, delta[2] / dist];
    let filter = fnv_phys::Filter { no_actors: true, ..Default::default() };
    p.ray(from, unit, dist, filter)
        .is_none_or(|hit| hit.distance + 8.0 >= dist)
}

/// Resolves a TES4 `PackageType::Find` package targeting a `CREA` or `NPC_` base
/// (`TargetKind::ObjectId(Some(base))`) to the nearest living, present, non-self
/// placed actor matching `base` within the package's authored location (honoring full
/// authored radii and strict `InCell` bounds, or the actor's current cell when `PLDT`
/// is absent).
pub fn resolve_tes4_find_actor_target(
    game: &fnv_game::Game<'_>,
    world: &fnv_sim::World<'_>,
    actor_id: FormId,
    actor_cell: u32,
    actor_pos: [f32; 3],
    def: &fnv_game::package::PackageDef,
) -> Option<FormId> {
    use fnv_game::package::{LocationKind, TargetKind};
    if !is_tes4_find_actor_object_package(game, world, def) {
        return None;
    }
    let Some(TargetKind::ObjectId(Some(base))) = def.target.map(|t| t.kind) else {
        return None;
    };
    let pose = |r: FormId| match world.peek(r) {
        Some(s) => Some((s.cell?, s.pos, s.base)),
        None => world
            .placed
            .get(r)
            .and_then(|p| Some((p.cell?, p.pos, p.base))),
    };
    let actor_pose = || -> Option<(FormId, [f32; 3])> {
        let cell = if actor_cell != 0 {
            Some(FormId(actor_cell))
        } else {
            pose(actor_id).map(|(c, _, _)| c)
        }?;
        let pos = if actor_pos.iter().all(|v| v.is_finite()) {
            actor_pos
        } else {
            pose(actor_id)?.1
        };
        pos.iter().all(|v| v.is_finite()).then_some((cell, pos))
    };
    let (search_cell, anchor_pos, radius_limit, strict_cell) = match def.location {
        None => {
            let (cell, pos) = actor_pose()?;
            let limit = world.placed.world_of(cell).map(|_| fnv_world::CELL_SIZE);
            (cell, pos, limit, false)
        }
        Some(loc) => {
            let explicit_radius = (loc.radius > 0).then(|| loc.radius as f32);
            match loc.kind {
                LocationKind::InCell(Some(c)) => {
                    let pos = actor_pose().map_or([0.0; 3], |(_, p)| p);
                    (c, pos, explicit_radius, true)
                }
                LocationKind::NearReference(Some(r)) => {
                    if world.peek(r).is_some_and(|s| s.deleted()) {
                        return None;
                    }
                    let (c, p, _) = pose(r)?;
                    if !p.iter().all(|v| v.is_finite()) {
                        return None;
                    }
                    let limit = explicit_radius
                        .or_else(|| world.placed.world_of(c).map(|_| fnv_world::CELL_SIZE));
                    (c, p, limit, false)
                }
                LocationKind::NearLinked => {
                    let r = game.linked_ref(actor_id)?;
                    if world.peek(r).is_some_and(|s| s.deleted()) {
                        return None;
                    }
                    let (c, p, _) = pose(r)?;
                    if !p.iter().all(|v| v.is_finite()) {
                        return None;
                    }
                    let limit = explicit_radius
                        .or_else(|| world.placed.world_of(c).map(|_| fnv_world::CELL_SIZE));
                    (c, p, limit, false)
                }
                LocationKind::NearEditor => {
                    let placed = world.placed.get(actor_id)?;
                    let c = placed.cell?;
                    let p = placed.pos;
                    if !p.iter().all(|v| v.is_finite()) {
                        return None;
                    }
                    let limit = explicit_radius
                        .or_else(|| world.placed.world_of(c).map(|_| fnv_world::CELL_SIZE));
                    (c, p, limit, false)
                }
                LocationKind::NearCurrent => {
                    let (c, p) = actor_pose()?;
                    let limit = explicit_radius
                        .or_else(|| world.placed.world_of(c).map(|_| fnv_world::CELL_SIZE));
                    (c, p, limit, false)
                }
                _ => return None,
            }
        }
    };
    let space = world.placed.world_of(search_cell);
    let mut cells = vec![search_cell];
    if let Some(w) = space {
        if let Some(&persistent) = world.placed.world_persistent.get(&w) {
            cells.push(persistent);
        }
        if !strict_cell {
            if let Some(grid) = world.placed.world_grid.get(&w) {
                let max_r = radius_limit.unwrap_or(fnv_world::CELL_SIZE);
                let max_r_sq = f64::from(max_r) * f64::from(max_r);
                let ax = f64::from(anchor_pos[0]);
                let ay = f64::from(anchor_pos[1]);
                let cell_sz = f64::from(fnv_world::CELL_SIZE);
                for (&(gx, gy), &cid) in grid {
                    let min_x = f64::from(gx) * cell_sz;
                    let max_x = min_x + cell_sz;
                    let min_y = f64::from(gy) * cell_sz;
                    let max_y = min_y + cell_sz;
                    let dx = if ax < min_x {
                        min_x - ax
                    } else if ax > max_x {
                        ax - max_x
                    } else {
                        0.0
                    };
                    let dy = if ay < min_y {
                        min_y - ay
                    } else if ay > max_y {
                        ay - max_y
                    } else {
                        0.0
                    };
                    if dx * dx + dy * dy <= max_r_sq {
                        cells.push(cid);
                    }
                }
            }
        }
    }
    cells.sort_unstable();
    cells.dedup();
    let mut ids = Vec::new();
    for c in cells {
        if let Some(placed) = world.placed.by_cell.get(&c) {
            ids.extend(
                placed
                    .iter()
                    .copied()
                    .filter(|&r| world.placed.get(r).is_some_and(|p| p.base == base)),
            );
        }
        world.changed_in_cell(c, &mut ids);
    }
    ids.sort_unstable();
    ids.dedup();
    let anchor_vec = bevy::math::Vec3::from(anchor_pos);
    let radius_sq = radius_limit.map(|r| r * r);
    ids.into_iter()
        .filter_map(|cand| {
            if cand == actor_id || !world.present(cand) || game.is_dead(cand) {
                return None;
            }
            if world.peek(cand).is_some_and(|s| s.deleted()) {
                return None;
            }
            let (cand_cell, cand_pos, cand_base) = pose(cand)?;
            if cand_base != base || !cand_pos.iter().all(|v| v.is_finite()) {
                return None;
            }
            let same_space = if strict_cell {
                cand_cell == search_cell
            } else {
                cand_cell == search_cell
                    || (space.is_some() && world.placed.world_of(cand_cell) == space)
            };
            if !same_space {
                return None;
            }
            let dist_sq = anchor_vec.distance_squared(cand_pos.into());
            if !dist_sq.is_finite() || radius_sq.is_some_and(|max_sq| dist_sq > max_sq) {
                return None;
            }
            Some((dist_sq, cand))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)))
        .map(|(_, cand)| cand)
}

/// Synchronize live actor AI packages, faction hostility, and NPC-vs-NPC combat state
/// without physics LOS filtering (headless tests and non-physics callers).
pub fn sync_actor_packages(game: &mut fnv_game::Game<'_>, state: &mut OblivionAiSystemState) {
    sync_actor_packages_with_los(game, state, |_, _| true);
}

/// Synchronize live actor AI packages, faction hostility, and NPC-vs-NPC combat state,
/// consulting `los_clear(from, to)` before acquiring hostile targets or assisting a
/// non-self ally so NPCs do not aggro through solid dungeon walls or closed doors.
pub fn sync_actor_packages_with_los<F>(
    game: &mut fnv_game::Game<'_>,
    state: &mut OblivionAiSystemState,
    mut los_clear: F,
) where
    F: FnMut([f32; 3], [f32; 3]) -> bool,
{
    if !game.is_oblivion() {
        return;
    }
    sync_runtime_faction_reactions(game, state);
    let player = FormId::PLAYER_REF;
    state.resisting_guards.clear();
    state.resisting_guards.extend(game.oblivion_scripts.hostile_guards.iter().copied()
        .filter(|&guard| game.combat_target_of(guard) == Some(player)));
    state.player_factions = fnv_game::functions::factions_of(game, player).into_iter()
        .map(|f| (f, fnv_game::functions::faction_rank(game, player, f)))
        .filter(|&(_, rank)| rank >= 0)
        .collect();
    // A script can enable an actor between scheduler ticks. Select its
    // winning package on that edge, including before its first rendered frame.
    state.loaded_actor_refs.retain(|cell, _| game.loaded_cells.contains(cell));
    for &cell in &game.loaded_cells {
        state.loaded_actor_refs.entry(cell).or_insert_with(|| {
            game.world.placed.by_cell.get(&cell).into_iter().flatten().copied()
                .filter(|&id| id != FormId::PLAYER_REF && actor_target(game, id))
                .collect()
        });
    }
    let enabled: BTreeSet<_> = state.loaded_actor_refs.values().flatten().copied()
        .filter(|&id| game.present(id) && !game.ai_off(id) && !game.is_dead(id))
        .collect();
    for &id in enabled.difference(&state.enabled_package_actors) {
        if game.extra.get(&id).and_then(|e| e.current_package).is_none() {
            game.evaluate_package(id);
        }
    }
    state.enabled_package_actors = enabled;
    state.package_actor_targets.clear();
    state.mandatory_interactions.clear();
    for npc in state.npcs.values_mut() {
        npc.find_object_actor_active = false;
    }
    for actor in game.packaged_actors() {
        let Some(pkg) = game.extra.get(&actor).and_then(|e| e.current_package) else { continue };
        let Some(def) = game.package_def(&pkg) else { continue };
        let actor_pose = state
            .npcs
            .get(&actor)
            .map(|n| (n.cell_id, n.pos))
            .unwrap_or((0, [0.0; 3]));
        let find_actor_target = resolve_tes4_find_actor_target(
            game,
            &game.world,
            actor,
            actor_pose.0,
            actor_pose.1,
            def,
        );
        if let Some(npc) = state.npcs.get_mut(&actor) {
            npc.find_object_actor_active =
                is_tes4_find_actor_object_package(game, &game.world, def)
                    && find_actor_target.is_some();
        }
        let Some(target) = game
            .package_interaction_target_in(&game.world, actor, def)
            .or(find_actor_target)
        else {
            continue;
        };
        if actor_target(game, target) {
            state.package_actor_targets.insert(target);
        } else if def.has(fnv_game::package::flags::MUST_COMPLETE)
            && matches!(def.ty, fnv_game::package::PackageType::Find | fnv_game::package::PackageType::UseItemAt)
            && game.present(target)
        {
            state.mandatory_interactions.insert((actor, pkg));
        }
    }
    let active: Vec<_> = state
        .npcs
        .values()
        .filter(|n| {
            !n.is_dead
                && n.unconscious_timer <= 0.
                && n.hp_ratio > 0.
                && game.present(n.form_id)
                && !game.ai_off(n.form_id)
                && !game.extra.get(&n.form_id).is_some_and(|e|e.restrained || e.unconscious)
                && !game.oblivion_world.dlc.staff.frozen_actors.contains(&n.form_id)
                && !game.is_dead(n.form_id)
        })
        .collect();
    // TES4 skips the shared resident walker. Consume the combat system's live
    // engagement distance here uniformly across creatures and humanoids and
    // across both NPC and player targets, excluding ranged bands (`>= 300u`)
    // and loaded bows while leaving swing timing and damage in npc_combat.
    let previous = std::mem::take(&mut state.melee_pursuit);
    let previous_player = std::mem::take(&mut state.awareness_player_combat);
    state.use_game_detection = true;
    state.combat_detection_lost_secs =
        Some(fnv_game::awareness::Timers::read(game).lost as f32);
    state.detection_player_detected.clear();
    state.ranged_combatants.clear();
    state.tactical_flights.clear();
    state.calm_to_player_active.clear();
    let mut any_active_combat = active
        .iter()
        .any(|other| game.combat_target_of(other.form_id).is_some());
    for &n in &active {
        let id = n.form_id;
        if game
            .detection
            .get(id, player)
            .is_some_and(|d| d.band == fnv_game::detection::Band::Detected)
        {
            state.detection_player_detected.insert(id);
        }
        if game.awareness.calm_to_player.contains(&id) {
            state.calm_to_player_active.insert(id);
        }
        if game.awareness.tactics.flights.contains_key(&id) {
            state.tactical_flights.insert(id);
        } else {
            let engage = game.awareness.engage.get(&id);
            let ranged_engage = is_ranged_engage(engage);
            if ranged_engage {
                state.ranged_combatants.insert(id);
            }
            let ranged_actor = ranged_engage || state.loaded_bows.contains_key(&id);
            if let Some(target) = active_combat_target(game, id) {
                if target == player {
                    if !ranged_actor
                        && !game.is_dead(player)
                        && !game.awareness.calm_to_player.contains(&id)
                    {
                        state.awareness_player_combat.insert(id);
                    }
                } else if !ranged_actor {
                    if let Some(&(stop, _)) = engage {
                        if target != id
                            && game.present(target)
                            && !game.is_dead(target)
                            && state.npcs.get(&target).is_some_and(|other| {
                                !other.is_dead
                                    && same_nav_space(n.space, n.cell_id, other.space, other.cell_id)
                            })
                        {
                            state.melee_pursuit.insert(id, (target, stop));
                        }
                    }
                }
            }
        }
        if game.combat_target_of(id).is_none()
            && !n.combat_target_player
            && (n.aggression > PASSIVE_AGGRESSION_MAX || any_active_combat)
        {
            let target = active
                .iter()
                .filter_map(|other| {
                    if !same_nav_space(other.space, other.cell_id, n.space, n.cell_id)
                        || other.form_id == id
                    {
                        return None;
                    }
                    let other_target = game.combat_target_of(other.form_id);
                    if n.aggression <= PASSIVE_AGGRESSION_MAX && other_target.is_none() {
                        return None;
                    }
                    let distance = bevy::math::Vec3::from(n.pos).distance(other.pos.into());
                    // [design] Bound local threat acquisition to the detection range.
                    if distance > HOSTILE_DETECT_RANGE {
                        return None;
                    }
                    // [hypothesis] FACT hostility alone does not cause an attack.
                    // Compare AIDT aggression to effective disposition adjusted by FACT.
                    let link = faction_link(&n.factions, &other.factions, &state.faction_reactions);
                    // [design] Unknown attackers can threaten allies. A friendly or
                    // explicitly neutral actor fighting someone is not itself an enemy.
                    if link.is_some_and(|value| value >= 0) {
                        return None;
                    }
                    let hostile_candidate = n.aggression > PASSIVE_AGGRESSION_MAX && link.is_some_and(|reaction| {
                        let base = fnv_game::oblivion_scripts::effective_disposition(game, id, other.form_id);
                        f64::from(n.aggression) > (base + f64::from(reaction)).max(0.0)
                    });
                    let attacks_self = other_target == Some(id);
                    let attacked_ally_pos = other_target.filter(|&victim| victim != id).and_then(|victim| {
                        state.npcs.get(&victim).and_then(|ally| {
                            ally.factions
                                .iter()
                                .any(|(f, _)| {
                                    n.factions.iter().any(|(a, _)| {
                                        a == f
                                            || state
                                                .faction_reactions
                                                .get(&(*a, *f))
                                                .is_some_and(|v| *v > 0)
                                    })
                                })
                                .then_some(ally.pos)
                        })
                    });
                    let engage = if attacks_self {
                        true
                    } else if hostile_candidate {
                        los_clear(n.pos, other.pos)
                    } else if let Some(ally_pos) = attacked_ally_pos {
                        los_clear(n.pos, other.pos) || los_clear(n.pos, ally_pos)
                    } else {
                        false
                    };
                    engage.then_some((distance, other.form_id))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, target)) = target {
                game.start_combat(id, target);
                any_active_combat = true;
            }
        }
        if n.combat_target_player || game.combat_target_of(id).is_some() {
            let _ = game.world.inventory_mut(id);
            let weapon = game.world.inspect_inventory(id).ok().and_then(|inv| {
                let is_weapon = |item| game.world.forms.sig(item) == Some(*b"WEAP");
                if inv.equipped_iter().any(is_weapon) {
                    return None;
                }
                inv.iter()
                    .find(|&(item, count)| count > 0 && is_weapon(item))
                    .map(|(item, _)| item)
            });
            if let Some(item) = weapon {
                let _ = game.world.equip(id, item);
            }
        }
    }
    state.combatants.clear();
    state.combatants.extend(active.iter().filter_map(|n| {
        (n.combat_target_player || game.awareness.state(n.form_id).in_combat()).then_some(n.form_id)
    }));
    // Derive package-dependent Wander & Escort state and reset stale chase paths.
    derive_npc_package_state(game, state);
    for (id, npc) in &mut state.npcs {
        let npc_target_changed =
            previous.get(id).map(|p| p.0) != state.melee_pursuit.get(id).map(|p| p.0);
        let player_lost =
            previous_player.contains(id) && !state.awareness_player_combat.contains(id);
        let calm_active = state.calm_to_player_active.contains(id);
        let fleeing = state.tactical_flights.contains(id);
        let ranged_now =
            state.ranged_combatants.contains(id) || state.loaded_bows.contains_key(id);
        if player_lost || calm_active {
            if !game.provocations.holds(*id, player) {
                npc.provoked = false;
            }
            npc.combat_target_player = false;
            clear_melee_windup(npc);
            if !state.melee_pursuit.contains_key(id) {
                clear_grounded_combat_route(npc);
            }
        } else if fleeing {
            npc.combat_target_player = false;
            clear_melee_windup(npc);
            clear_grounded_combat_route(npc);
        } else if npc.combat_target_player && ranged_now {
            clear_melee_windup(npc);
            if npc.combat_route_active && !is_airborne_drop(npc) && !npc.planned_drops.is_empty() {
                reset_portal_route(npc);
            }
        }
        if npc_target_changed && !is_airborne_drop(npc) {
            npc.path_waypoints.clear();
            npc.waypoint_idx = 0;
            npc.same_cell_door = None;
            npc.planned_drops.clear();
            npc.active_drop = None;
            npc.combat_repath_cooldown = 0.0;
            npc.combat_route_active = false;
        }
    }
}

/// Derives package-dependent `Wander` state and `Escort` leash limits/target from each
/// NPC's reconciled `authoritative_package_id`. Must run AFTER any host reconciliation
/// that updates `authoritative_package_id` (and clears `escort_limits`) so a newly
/// evaluated `Escort` honors its leash on its very first step (`H4`).
pub fn derive_npc_package_state(
    game: &fnv_game::Game<'_>,
    state: &mut OblivionAiSystemState,
) {
    for (id, npc) in &mut state.npcs {
        wander::sync(game, npc);
        npc.delivery_radius = None;
        npc.travel_radius = npc.authoritative_package_id
            .filter(|_| npc.current_package == Some(OblivionPackageType::Travel))
            .and_then(|p| game.package_def(&p))
            .and_then(|def| travel_point_radius(game, def));
        npc.travel_support = travel_support(game, npc);
        npc.escort_limits = npc
            .authoritative_package_id
            .filter(|_| npc.current_package == Some(OblivionPackageType::Escort))
            .and_then(|pkg| {
                let def = game.package_def(&pkg)?;
                let loc = def.location?;
                if def.ty != fnv_game::package::PackageType::Escort
                    || !matches!(loc.kind, fnv_game::package::LocationKind::NearReference(Some(_)))
                {
                    return None;
                }
                // A PTDT inventory base with a count is cargo, not an actor
                // leash. Let the ordinary PLDT movement and accepted-position
                // checks finish it. Missing actor targets still wait below.
                if let Some(fnv_game::package::TargetKind::ObjectId(Some(base))) =
                    def.target.map(|t| t.kind)
                {
                    if game.is_oblivion() && game.world.forms.item(base).is_some() {
                        npc.delivery_radius = Some((loc.radius as f32).max(8.));
                        npc.escort_target = None;
                        return None;
                    }
                }
                npc.escort_target = game.package_target(*id, def).filter(|&target| {
                    target != *id
                        && !game.is_dead(target)
                        && (target == FormId::PLAYER_REF || game.present(target))
                });
                // TES4 PTDT Count/Distance governs how far behind the escorted
                // actor may fall. Use the shared escort default when unspecified.
                let distance = def.target.as_ref().map_or(0, |t| t.count_distance);
                let leash = if distance > 0 { distance as f32 } else { 200.0 };
                let radius = marker_arrival_radius(game, def)
                    .unwrap_or_else(|| (loc.radius as f32).max(WAYPOINT_ARRIVAL_RADIUS));
                Some((leash, radius))
            });
    }
    // Idle passengers, wanderers and actors already at a Travel station
    // need local steering to stay within the guide's leash. Never replace
    // a directed journey in progress or synthesize a reciprocal Follow.
    let mut guides = BTreeMap::new();
    for (&id, leader) in &state.npcs {
        let (Some((leash, _)), Some(other)) = (leader.escort_limits, leader.escort_target) else {
            continue;
        };
        if other == FormId::PLAYER_REF
            || leader.is_dead
            || leader.unconscious_timer > 0.
            || !game.present(id)
            || game.is_dead(id)
            || game.ai_off(id)
            || state.combatants.contains(&id)
            || state.combatants.contains(&other)
        {
            continue;
        }
        let Some(passenger) = state.npcs.get(&other) else {
            continue;
        };
        if !game.is_oblivion()
            || passenger.is_dead || passenger.unconscious_timer > 0.
            || game.ai_off(other)
            || game.extra.get(&id).is_some_and(|e| e.package_goal_met)
            || !same_nav_space(leader.space, leader.cell_id, passenger.space, passenger.cell_id)
        {
            continue;
        }
        match passenger.current_package {
            None | Some(OblivionPackageType::Wander) => {}
            Some(OblivionPackageType::Travel) => {
                let Some(def) = passenger.authoritative_package_id.and_then(|p| game.package_def(&p)) else { continue };
                let Some(loc) = def.location else { continue };
                if def.target.is_some() || loc.radius != 0 {
                    continue;
                }
                match loc.kind {
                    fnv_game::package::LocationKind::NearCurrent => {}
                    fnv_game::package::LocationKind::NearReference(Some(_))
                        if passenger.guided_by.is_some_and(|(guide, _)| guide == id)
                            || escort_at_goal(passenger, WAYPOINT_ARRIVAL_RADIUS) => {}
                    _ => continue,
                }
            }
            _ => continue,
        }
        guides.entry(other).or_insert((id, leash));
    }
    for (id, npc) in &mut state.npcs {
        let guide = guides.get(id).copied();
        if npc.guided_by != guide && !is_airborne_drop(npc) && !state.combatants.contains(id) {
            npc.path_waypoints.clear();
            npc.waypoint_idx = 0;
            npc.planned_drops.clear();
            npc.failed_replan_cooldown = 0.;
        }
        npc.guided_by = guide;
    }
}
#[cfg(test)]
#[path = "use_item_at_reach_tests.rs"]
mod use_item_at_reach_tests;

#[cfg(test)]
#[test]
fn prison_marker_travel_moves_the_emperor_and_blades_downstairs() {
    let mut state = OblivionAiSystemState::default();
    let cell = 0x1fbb9;
    state.player_cell_id = cell;
    for (actor, package) in [(0x32a18, 0x32ae8), (0x32a15, 0x32ae9), (0x32a16, 0x32aea), (0x32a17, 0x32aeb)] {
        let mut npc = OblivionNpcAiState {
            form_id: FormId(actor), cell_id: cell, pos: [-500., 1100., 480.], ..Default::default()
        };
        apply_authoritative_game_sync(&mut npc, Some(FormId(package)), Some(OblivionPackageType::Travel),
            None, Some(cell), Some([0., 400., 0.]), None);
        state.npcs.insert(npc.form_id, npc);
    }
    for _ in 0..60 {
        step_oblivion_ai_state(&mut state, 1.0 / 60.0);
    }
    for npc in state.npcs.values() {
        assert!(npc.pos[1] < 1100. && npc.pos[2] < 480., "{:?}", npc.pos);
    }
}

pub(crate) fn collapsed(game: &fnv_game::Game<'_>, id: FormId, _group: Option<&str>) -> bool {
    game.is_oblivion()
        && game.extra.get(&id).is_some_and(|e| e.destroyed)
        && game
            .world
            .placed
            .get(id)
            .is_some_and(|r| game.world.forms.sig(r.base) == Some(*b"ACTI"))
}

/// The physics system poses keyframed NIF bodies. A sequence name says
/// nothing about which part of a mesh moves. Only destroyed ACTIs lose
/// their entire collider, including static parts.
fn release_destroyed(game: &fnv_game::Game<'_>, world: &mut fnv_phys::PhysWorld, id: FormId) -> bool {
    collapsed(game, id, None) && world.set_ref_solid(id.0, false, false) > 0
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct NavigationPose {
    sequence: Option<usize>,
    passage_finished: bool,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct DoorNavPose {
    open: Option<bool>,
    solid: Option<bool>,
    passable: bool,
}

/// Shared runtime & test dynamic obstacle observer:
/// 1. Releases destroyed `ACTI` colliders and detects `phys.animated` sequence/completion changes,
/// 2. Tracks `phys.doors` removals and `open`/`solid` state transitions,
/// 3. Runs `collision_changed` route/navmesh invalidation AND per-door `changed_doors`
///    notifications **independently** (never suppressing door refusal/gate clearing when an
///    unrelated animated collision updates on the same tick!), and
/// 4. Passes `Some(game)` directly so live runtime clears the changed door's `game.door_gates`
///    entries identically to tests without touching unrelated doors or actors!
pub fn sync_dynamic_nav_obstacles_step(
    game: &mut fnv_game::Game<'_>,
    phys: &mut nvf_play::phys::PhysState,
    space: Option<fnv_nav::Space>,
    nav_cache: Option<&mut crate::navmesh::OblivionRuntimeNavCache>,
    mut ai_state: Option<&mut OblivionAiSystemState>,
    last_pose: &mut BTreeMap<u32, NavigationPose>,
    last_doors: &mut BTreeMap<u32, DoorNavPose>,
) {
    if !game.is_oblivion() {
        return;
    }
    let mut collision_changed = false;
    for (&id, extra) in game.extra.iter() {
        if extra.destroyed && phys.ref_cell.contains_key(&id.0) {
            collision_changed |= release_destroyed(game, &mut phys.world, id);
        }
    }
    // Invalidate routes on sequence transitions and animated entry removals, not every pose sample.
    let before_animated = last_pose.len();
    last_pose.retain(|id, _| phys.animated.contains_key(id));
    let released = collision_changed;
    let removed = last_pose.len() != before_animated;
    let mut sequence_changed = false;
    let mut endpoint_changed = false;
    collision_changed |= removed;
    for (&id, group) in &phys.animated {
        if let Some((sequence, elapsed)) = group.shown {
            // A passage may still obstruct the route when the clip starts.
            // Refresh once more at its endpoint without changing solidity.
            let passage_finished = sequence
                .and_then(|i| group.bodies.anim.sequences.get(i))
                .is_some_and(|clip| {
                    super::pilot::passage_open(&clip.name).is_some() && elapsed >= clip.length()
                });
            let pose = NavigationPose {
                sequence,
                passage_finished,
            };
            let prev = last_pose.insert(id, pose).unwrap_or_default();
            collision_changed |= prev != pose;
            sequence_changed |= prev.sequence != pose.sequence;
            endpoint_changed |= prev.passage_finished != pose.passage_finished;
        }
    }
    // Monitor local `phys.doors` state transitions (`closed <-> open` / `solid` toggle).
    // Because the Runtime NavMesh is door-neutral, door state changes clear ONLY the specific
    // changed door's per-`(actor, door)` refusal, `game.door_gates` entries, and nearby
    // `blocked_edges` — NEVER wiping unrelated doors' refusals or unrelated actors' memory!
    let mut changed_doors: Vec<(FormId, Option<[f32; 3]>)> = Vec::new();
    let removed_doors: Vec<u32> = last_doors
        .keys()
        .copied()
        .filter(|id| !phys.doors.contains_key(id))
        .collect();
    for id in removed_doors {
        last_doors.remove(&id);
        changed_doors.push((FormId(id), None));
    }
    for (&id, door) in &phys.doors {
        let dpose = DoorNavPose {
            open: door.shown.map(|(open, _)| open),
            solid: door.solid,
            passable: crate::navmesh::posed_door_is_passable(door),
        };
        if let Some(prev) = last_doors.insert(id, dpose) {
            if prev != dpose {
                changed_doors.push((FormId(id), Some(door.pose.position)));
            }
        }
    }
    if collision_changed {
        if crate::pilot::motion_trace::enabled() {
            bevy::log::info!(target: "nav_trace", ?space, released, removed, sequence_changed,
                endpoint_changed, doors = changed_doors.len(), resource = nav_cache.is_some(),
                "dynamic obstacle discard");
        }
        if let Some(cache) = nav_cache {
            if let Some(s) = space {
                cache.invalidate_space(s);
            } else {
                cache.clear();
            }
        }
        if let Some(s) = space {
            crate::navmesh::invalidate_shared_space(s);
        } else {
            crate::navmesh::clear_shared_nav_cache();
        }
        if let Some(ai) = ai_state.as_deref_mut() {
            invalidate_cell_actor_routes(ai, space);
        }
    }
    // Run door notifications INDEPENDENTLY of `collision_changed` so a simultaneous unrelated
    // animation update can never swallow a door transition and strand `refused_doors` or `door_gates`!
    if !changed_doors.is_empty() {
        for (door_id, door_pos) in changed_doors {
            if let Some(ai) = ai_state.as_deref_mut() {
                notify_door_state_changed(Some(game), ai, space, door_id, door_pos);
            } else {
                game.door_gates.retain(|&(_, d), _| d != door_id);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_prison_wall(
    play_state: Option<bevy::prelude::Res<bevy::prelude::State<nvf_play::PlayState>>>,
    paused: Option<bevy::prelude::Res<nvf_play::pause::Paused>>,
    menus: Option<bevy::prelude::Res<nvf_play::chargen::ChargenMenus>>,
    external_modal: Option<bevy::prelude::Res<nvf_play::ExternalModalOverlay>>,
    mut script: Option<bevy::prelude::ResMut<nvf_play::script::ScriptState>>,
    phys: Option<bevy::prelude::ResMut<nvf_play::phys::PhysState>>,
    location: Option<bevy::prelude::Res<nvf_play::Location>>,
    mut nav_cache: Option<bevy::prelude::ResMut<crate::navmesh::OblivionRuntimeNavCache>>,
    mut ai_state: Option<bevy::prelude::ResMut<OblivionAiSystemState>>,
    mut last_pose: bevy::prelude::Local<BTreeMap<u32, NavigationPose>>,
    mut last_doors: bevy::prelude::Local<BTreeMap<u32, DoorNavPose>>,
) {
    if play_state.is_some_and(|s| *s.get() != nvf_play::PlayState::Playing)
        || paused.is_some_and(|p| p.0)
        || !crate::world_unheld(menus, external_modal)
    {
        return;
    }
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
        return;
    };
    let Some(mut phys) = phys else { return };
    let space = location.as_deref().map(|loc| {
        loc.interior
            .map_or(fnv_nav::Space::World(loc.world), fnv_nav::Space::Interior)
    });
    sync_dynamic_nav_obstacles_step(
        &mut rt.game,
        &mut phys,
        space,
        nav_cache.as_deref_mut(),
        ai_state.as_deref_mut(),
        &mut last_pose,
        &mut last_doors,
    );
}

/// Selectively invalidates per-`(actor, door)` refusals, cooldowns, waiting-door locks,
/// and nearby `blocked_edges` for the specific `door_id` whose state changed — leaving
/// unrelated actors and unrelated refused doors completely untouched [design].
pub fn notify_door_state_changed(
    game: Option<&mut fnv_game::Game<'_>>,
    state: &mut OblivionAiSystemState,
    space: Option<fnv_nav::Space>,
    door_id: FormId,
    door_pos: Option<[f32; 3]>,
) {
    if let Some(g) = game {
        g.door_gates.retain(|&(_, d), _| d != door_id);
    }
    const NEAR_DOOR_SQ: f32 = 160.0 * 160.0;
    let edge_near_door = |a: [f32; 3], b: [f32; 3], p: [f32; 3]| -> bool {
        let da = (a[0] - p[0]).powi(2) + (a[1] - p[1]).powi(2) + (a[2] - p[2]).powi(2);
        let db = (b[0] - p[0]).powi(2) + (b[1] - p[1]).powi(2) + (b[2] - p[2]).powi(2);
        let mx = (a[0] + b[0]) * 0.5;
        let my = (a[1] + b[1]) * 0.5;
        let mz = (a[2] + b[2]) * 0.5;
        let dm = (mx - p[0]).powi(2) + (my - p[1]).powi(2) + (mz - p[2]).powi(2);
        da <= NEAR_DOOR_SQ || db <= NEAR_DOOR_SQ || dm <= NEAR_DOOR_SQ
    };
    for npc in state.npcs.values_mut() {
        let affected = match space {
            Some(fnv_nav::Space::Interior(cell)) => npc.cell_id == cell,
            Some(fnv_nav::Space::World(w)) => {
                npc.space.is_none_or(|s| s == fnv_nav::Space::World(w))
            }
            None => true,
        };
        if !affected {
            continue;
        }
        let had_refusal = npc.refused_doors.remove(&door_id);
        let had_cooldown = npc.door_activate_cooldowns.remove(&door_id).is_some();
        let was_waiting = npc.waiting_door.is_some_and(|(d, _)| d == door_id);
        let before_edges = npc.blocked_edges.len();
        if let Some(p) = door_pos {
            npc.blocked_edges.retain(|&(a, b, _)| !edge_near_door(a, b, p));
        } else if had_refusal || was_waiting {
            npc.blocked_edges.clear();
        }
        let cleared_edge = npc.blocked_edges.len() != before_edges;
        // Any door state change in the actor's space wakes cached failed replans immediately,
        // even when the prior route failed before reaching a refusal/waiting/blocked marker.
        npc.failed_replan_cooldown = 0.0;
        npc.failed_replan_key = None;
        if had_refusal || had_cooldown || was_waiting || cleared_edge {
            npc.combat_repath_cooldown = 0.0;
        }
    }
}

/// Collects `(actor, door)` local door activation requests for pure-simulation / headless
/// stepping (when no `PhysState` colliders are loaded) using the exact same authorization,
/// refusal, reach (`auto_door_activate_distance`), and script-respecting
/// [`dispatch_local_doors_with_state`] pipeline as live gameplay (never calling `set_ref_open`).
pub fn collect_headless_route_door_requests(
    game: &fnv_game::Game<'_>,
    state: &OblivionAiSystemState,
) -> Vec<(FormId, FormId)> {
    if !game.is_oblivion() {
        return Vec::new();
    }
    let reach = state.auto_door_activate_distance();
    if reach <= 0.0 {
        return Vec::new();
    }
    let capsule = nvf_play::phys::npc_params(None);
    let mut requests = Vec::new();
    for (&id, n) in &state.npcs {
        if n.is_dead
            || n.unconscious_timer > 0.0
            || n.hp_ratio <= 0.0
            || n.combat_target_player
            || !game.present(id)
            || game.ai_off(id)
            || game.is_dead(id)
            || game.combat_target_of(id).is_some()
            || game.extra.get(&id).is_some_and(|e| e.restrained || e.unconscious)
            || game.oblivion_world.dlc.staff.frozen_actors.contains(&id)
        {
            continue;
        }
        let Some(pkg) = n.authoritative_package_id else {
            continue;
        };
        if !n.current_package.is_some_and(package_wants_movement)
            || !game
                .extra
                .get(&id)
                .and_then(|e| e.current_package)
                .is_none_or(|p| p == pkg)
        {
            continue;
        }
        let Some(goal) = n
            .path_waypoints
            .get(n.waypoint_idx)
            .copied()
            .or(n.package_target_pos)
        else {
            continue;
        };
        let delta = bevy::math::Vec2::new(goal[0] - n.pos[0], goal[1] - n.pos[1]);
        let seg_len = delta.length();
        let Some(dir) = delta.try_normalize() else {
            continue;
        };
        let doors = game.world.placed.by_cell.get(&FormId(n.cell_id));
        let candidate = doors
            .into_iter()
            .flatten()
            .filter_map(|&door_id| {
                if n.refused_doors.contains(&door_id)
                    || n.door_activate_cooldowns.contains_key(&door_id)
                    || !actor_can_attempt_closed_local_door(game, id, door_id)
                {
                    return None;
                }
                let r = game.world.placed.get(door_id)?;
                let pos = game.world.peek(door_id).map_or(r.pos, |s| s.pos);
                let offset = bevy::math::Vec2::new(pos[0] - n.pos[0], pos[1] - n.pos[1]);
                let along = offset.dot(dir);
                let floor = n.pos[2] + (goal[2] - n.pos[2]) * (along / seg_len).clamp(0.0, 1.0);
                (pos[2] >= floor - capsule.step_height
                    && pos[2] <= floor + capsule.height
                    && along >= 0.0
                    && along <= seg_len.min(reach)
                    && (offset - dir * along).length() <= 48.0)
                    .then_some((along, door_id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, door)) = candidate {
            requests.push((id, door));
        }
    }
    requests
}

/// Consume one simulation tick of local door requests while the live world is bound.
/// An ineligible requester must not veto the next actor. Claim the door before
/// invoking its script, even if that script leaves the door closed.
///
/// For scripted `OnActivate` doors, checks script presence BEFORE mutating any lock state,
/// runs `ActMode::Hand` once so the door's script decides solidity, and records the resulting
/// `Let` or `Refused` verdict per `(actor, door)` in `game.door_gates`.
pub fn dispatch_local_doors(
    game: &mut fnv_game::Game<'_>,
    requests: impl IntoIterator<Item = (FormId, FormId)>,
) -> usize {
    dispatch_local_doors_inner(game, None, requests)
}

/// Like [`dispatch_local_doors`], also propagating scripted refusals directly onto each
/// actor's per-`(actor, door)` `refused_doors` set in `state` so refused doors are avoided
/// immediately without waiting out `LOCAL_DOOR_WAIT_TIMEOUT_SECS`.
pub fn dispatch_local_doors_with_state(
    game: &mut fnv_game::Game<'_>,
    state: &mut OblivionAiSystemState,
    requests: impl IntoIterator<Item = (FormId, FormId)>,
) -> usize {
    dispatch_local_doors_inner(game, Some(state), requests)
}

fn dispatch_local_doors_inner(
    game: &mut fnv_game::Game<'_>,
    mut state: Option<&mut OblivionAiSystemState>,
    requests: impl IntoIterator<Item = (FormId, FormId)>,
) -> usize {
    let mut dispatched = BTreeSet::new();
    for (actor, door) in requests {
        if dispatched.contains(&door)
            || !game.present(actor)
            || game.is_dead(actor)
            || !actor_can_attempt_closed_local_door(game, actor, door)
        {
            continue;
        }
        dispatched.insert(door);
        // Check scripted `OnActivate` presence BEFORE dispatching.
        // Default activation enforces the unified `faction_door_authorized` /
        // `npc_owned_door_authorized` policy via `bypass_lock: true`, preserving
        // lock state without mutating `st.lock`.
        let has_script = game.door_has_activate_block(door);
        let result = activate_package(game, actor, door);
        if has_script {
            let script_ran = result
                .as_ref()
                .ok()
                .and_then(|v| v.get("ran"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            let open_default = game.world.placed.get(door).is_some_and(|r| r.open_by_default);
            let now_open = game.world.peek(door).map_or(open_default, |s| s.open);
            if !script_ran && !now_open {
                // Player-only `Begin OnActivate player` block did not run for this NPC:
                // record `NoBlock` and let normal default activation open the authorized door
                // while preserving any active lock.
                game.door_gates.insert(
                    (actor, door),
                    fnv_game::npc_doors::Gate {
                        answer: fnv_game::npc_doors::DoorAnswer::NoBlock,
                        until: game.time + fnv_game::npc_doors::ASKED_SECONDS,
                    },
                );
                let _ = game.activate(actor, door, fnv_game::game::ActMode::Default);
            } else if now_open {
                game.door_gates.insert(
                    (actor, door),
                    fnv_game::npc_doors::Gate {
                        answer: fnv_game::npc_doors::DoorAnswer::Let,
                        until: game.time + fnv_game::npc_doors::ASKED_SECONDS,
                    },
                );
            } else {
                game.door_gates.insert(
                    (actor, door),
                    fnv_game::npc_doors::Gate {
                        answer: fnv_game::npc_doors::DoorAnswer::Refused,
                        until: game.time + fnv_game::npc_doors::REFUSED_SECONDS,
                    },
                );
                if let Some(ai_state) = state.as_deref_mut() {
                    if let Some(npc) = ai_state.npcs.get_mut(&actor) {
                        npc.refused_doors.insert(door);
                        if npc.waiting_door.is_some_and(|(d, _)| d == door) {
                            let attempted_target = npc
                                .path_waypoints
                                .get(npc.waypoint_idx)
                                .copied()
                                .unwrap_or(npc.pos);
                            let from = npc.pos;
                            npc.waiting_door = None;
                            record_blocked_edge(npc, from, attempted_target);
                            npc.path_waypoints.clear();
                            npc.waypoint_idx = 0;
                            npc.combat_repath_cooldown = 0.0;
                        }
                    }
                }
            }
        }
        bevy::log::info!("oblivion_ai: local door {door} requested by {actor}: {:?}", result.map(|_| ()));
    }
    dispatched.len()
}

pub fn activate_package(
    game: &mut fnv_game::Game<'_>,
    actor: FormId,
    target: FormId,
) -> Result<serde_json::Value, String> {
    game.activate(actor, target, fnv_game::game::ActMode::Hand)
}
#[cfg(test)]
const PRISON_WALL: FormId = FormId(0x1fc41);
#[cfg(test)]
const CRUMBLE_WALL: FormId = FormId(0x3e31c);
#[cfg(test)]
pub(crate) fn check_crumble_collision(game: &fnv_game::Game<'_>) {
    let Some(path) = std::env::var_os("NVF_TEST_CRUMBLE_NIF") else {
        return;
    };
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes.windows(7).any(|w| w == b"Unequip"));
    let schema = fnv_nif::Schema::load_dir(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let file = fnv_nif::NifFile::parse(&bytes, Some(&schema)).unwrap();
    let decoded = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
    let (objects, _) = fnv_collide::nif::collision_objects(&file, &decoded);
    let mut world = fnv_phys::PhysWorld::new(Default::default());
    let pose = fnv_phys::RefPose {
        form_id: CRUMBLE_WALL.0,
        position: [0.; 3],
        rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.,
    };
    world.add_ref(&pose, &objects);
    assert!(!world.ref_bodies(CRUMBLE_WALL.0).is_empty());
    assert!(collapsed(game, CRUMBLE_WALL, None));
    assert!(release_destroyed(game, &mut world, CRUMBLE_WALL));
    assert!(!release_destroyed(game, &mut world, CRUMBLE_WALL));
}
#[cfg(test)]
#[test]
fn prison_wall_nif_loses_its_real_collision_bodies_on_forward() {
    check_wall_collision(Some("Forward"));
}

#[cfg(test)]
#[test]
fn secret_wall_solid_again_after_reverse_animation() {
    let bytes = if let Some(path) = std::env::var_os("NVF_TEST_SECRET_WALL_NIF") {
        std::fs::read(path).unwrap()
    } else if let Some(root) = std::env::var_os("NVF_OBLIVION_DATA") {
        use std::path::Path;
        nvf_assets::data::set_oblivion_game(true);
        let assets = nvf_assets::data::GameData::open_for_plugins(
            &Path::new(&root).join("Data"), &["Oblivion.esm"],
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
        ).unwrap();
        // [observed: Oblivion.esm ACTI 00028BD7 MODL]
        assets.read(r"meshes\Architecture\Castle\kvatch\KvatchCastlePortcullis02.NIF").unwrap()
    } else {
        return;
    };
    let schema = fnv_nif::Schema::load_dir(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
    )
    .unwrap();
    let file = fnv_nif::NifFile::parse(&bytes, Some(&schema)).unwrap();
    let decoded = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
    let (objects, _) = fnv_collide::nif::collision_objects(&file, &decoded);
    let mut world = fnv_phys::PhysWorld::new(Default::default());
    let pose = fnv_phys::RefPose {
        form_id: 0x9382d,
        position: [0.; 3],
        rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.],
        scale: 1.,
    };
    world.add_ref(&pose, &objects);
    let model = fnv_collide::anim::ModelAnim::new(&file, &decoded);
    let mut moved = 0;
    for (index, object) in objects.iter().enumerate() {
        if !world.ref_object_keyframed(pose.form_id, index as u16) || !model.moves_block(object.node_block) {
            continue;
        }
        for name in ["Forward", "Backward"] {
            let sequence = model.sequence(name).expect("paired movement sequences");
            let node = model.node_to_root(Some(sequence), sequence.end(), object.node_block).unwrap();
            assert!(world.pose_ref_object(&pose, index as u16, &node.iso, &object.body_transform));
        }
        moved += 1;
    }
    assert!(moved > 0);
}

#[cfg(test)]
fn check_wall_collision(group: Option<&str>) {
    let Some(path) = std::env::var_os("NVF_TEST_PRISON_WALL_NIF") else { return };
    let bytes = std::fs::read(path).unwrap();
    let schema = fnv_nif::Schema::load_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif")).unwrap();
    let file = fnv_nif::NifFile::parse(&bytes, Some(&schema)).unwrap();
    let decoded = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
    let (objects, _) = fnv_collide::nif::collision_objects(&file, &decoded);
    let mut world = fnv_phys::PhysWorld::new(Default::default());
    let pose = fnv_phys::RefPose {
        form_id: PRISON_WALL.0, position: [0.; 3],
        rotation: [1., 0., 0., 0., 1., 0., 0., 0., 1.], scale: 1.,
    };
    world.add_ref(&pose, &objects);
    let model = fnv_collide::anim::ModelAnim::new(&file, &decoded);
    assert!(group.and_then(|name| model.sequence(name)).is_some());
    assert!(!world.ref_bodies(PRISON_WALL.0).is_empty());
}
#[cfg(test)]
#[test]
fn installed_prison_packages_select_real_marker_targets() {
    use fnv_esm::{LoadOrder, Plugin, Schema};
    use fnv_game::data::GameData;
    use fnv_game::game::{Game, GameConfig};
    use fnv_script::FunctionTable;
    use fnv_sim::{FormStore, RefTable, SimConfig, World};
    use std::path::Path;
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else { return };

    let esm = Path::new(&root).join("Data").join("Oblivion.esm");
    let plugins = [Plugin::open(&esm).expect("open Oblivion.esm")];
    let lo = LoadOrder::new(&plugins).expect("load order builds");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = Schema::load_dir(&schema_dir).expect("oblivion schema loads");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    assert!(data.is_oblivion());

    for id in [0x4ced1, 0x4ced3] {
        let placed = refs.get(FormId(id)).unwrap();
        eprintln!("chatter profile {:?} {:?}", placed.sig, forms.sig(placed.base));
        assert_eq!(placed.sig, *b"ACRE");
        assert_eq!(forms.sig(placed.base), Some(*b"CREA"));
    }
    super::pilot::installed_portals(&lo, &schema, &forms, &refs);
    super::pilot::installed_routes(&data,&forms,&refs);
    let chargen_quest = FormId(0x0002_466E);
    let chargen_script = FormId(0x0002_480B);
    assert!(data.quests.contains_key(&chargen_quest), "CharacterGen quest present");
    assert!(data.scripts.contains_key(&chargen_script), "CharGenQuest script present");

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    let cell = refs.get(FormId(0x32a15)).unwrap().cell.unwrap();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(cell);

    g.set_loaded([cell].into_iter().collect());
    g.start_chargen_quest(chargen_quest);
    g.start_quest(fnv_game::oblivion_chargen::QUEST_MQ01);
    g.cfg.frame_seconds = 0.1;
    g.cfg.package_interval = Some(1.);
    g.cfg.answer_ok_boxes = true;
    let mut state = OblivionAiSystemState::default();
    for _ in 0..300 {
        g.tick();
        if g.quest_state(chargen_quest).stage() == 6 { break; }
    }
    assert_eq!(g.quest_state(chargen_quest).stage(), 6);
    let marker = refs.get(FormId(0x4f702)).unwrap().pos;
    let retreat = refs.get(FormId(0x97a3b)).unwrap().pos;
    let feet = &mut g.world.get(FormId::PLAYER_REF).unwrap().pos;
    for _ in 0..30 {
        let [forward, right] = prison_input(6, *feet, 0., marker, retreat);
        feet[0] += right * 5.;
        feet[1] += forward * 5.;
    }
    assert!(prison_input(13, *feet, 0., marker, retreat)[1] > 0.);
    for _ in 0..600 {
        g.tick();
        sync_actor_packages(&mut g, &mut state);
        if g.quest_state(chargen_quest).stage() >= 10 { break; }
    }
    assert_eq!(g.quest_state(chargen_quest).stage(), 10);
    state.pathgrids.replace_all(PathGrid::from_load_order(&lo));
    for (stage, id, expected) in [(10, 0x32a18, 0x32ae8), (10, 0x32a15, 0x32ae9), (10, 0x32a16, 0x32aea), (14, 0x32a17, 0x32aeb)] {
        if g.quest_state(fnv_game::oblivion_chargen::QUEST_CHARACTERGEN).stage() != stage {
            if let Some(path) = std::env::var_os("NVF_TEST_ZONE") {
                let bytes = std::fs::read(path).unwrap();
                let schema = fnv_nif::Schema::load_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif")).unwrap();
                let file = fnv_nif::NifFile::parse(&bytes, Some(&schema)).unwrap();
                let decoded = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
                let (_, objects, problems) = fnv_collide::nif::collision_and_phantoms(&file, &decoded);
                let zone = FormId(0x97a3b);
                let placed = refs.get(zone).unwrap();
                let shapes = nvf_play::script_trigger::model_shapes(&objects, placed.pos, fnv_world::transform::ref_rotation(placed.rot), placed.scale.unwrap());
                assert!(problems.is_empty(), "{problems:?}");
                assert_eq!(objects[0].layer, fnv_phys::layers::TRIGGER);
                assert!(data.scripted_by_cell[&cell].contains(&zone));
                let shape = &shapes[0];
                assert!(g.set_stage(chargen_quest, 13));
                let feet = &mut g.world.get(FormId::PLAYER_REF).unwrap().pos;
                let inside = |feet| shape.touches(&nvf_play::script_events::Capsule { feet, radius: 16., height: 128.9 });
                assert!(!inside(*feet));
                for _ in 0..100 {
                    let goal = window_goal(shape, *feet);
                    let [forward, right] = prison_input(13, *feet, 0., marker, goal);
                    feet[0] += right * 5.;
                    feet[1] += forward * 5.;
                    if inside(*feet) { break; }
                }
                assert!(inside(*feet));
                g.trigger_frame(zone);
                g.ref_event(zone, fnv_game::game::event::ON_TRIGGER, Some(fnv_script::vm::Value::Ref(0x14)), Some(FormId::PLAYER_REF));
                assert_eq!(g.quest_state(chargen_quest).stage(),14);
            } else { assert!(g.set_stage(chargen_quest, stage)); }
            sync_actor_packages(&mut g, &mut state);
        }
        let actor = FormId(id);
        let package = g.extra.get(&actor).and_then(|e| e.current_package);
        assert_eq!(package, Some(FormId(expected)), "actor {id:x}, expected {:?}", g.package_def(&FormId(expected)));
        let def = g.package_def(&FormId(expected)).unwrap();
        let Some(fnv_game::package::LocationKind::NearReference(Some(marker))) = def.location.as_ref().map(|l| l.kind) else {
            panic!("missing marker {def:?}");
        };
        let start = refs.get(actor).unwrap();
        let dest = refs.get(marker).unwrap();
        assert_eq!(start.cell, dest.cell);
        let cell = start.cell.unwrap().0;
        state.player_cell_id = cell;
        let mut npc = OblivionNpcAiState { form_id: actor, cell_id: cell, pos: start.pos, ..Default::default() };
        apply_authoritative_game_sync(&mut npc, package, map_package_type(def.ty), Some(marker), Some(cell), Some(dest.pos), None);
        state.npcs.insert(actor, npc);
        for _ in 0..300 {
            step_oblivion_ai_state(&mut state, 1.0 / 60.0);
        }
        let pos = state.npcs[&actor].pos;
        assert!(pos[2] < start.pos[2] - 10., "{id:x} {:?} -> {pos:?}, target {:?}", start.pos, dest.pos);
    }

    // Feed actual package completion events to the installed actor scripts,
    // then the real Emperor dialogue result, without forcing stages 15..18.
    for (id, package, stage) in [(0x32a16, 0x32b16, 15), (0x32a18, 0x4d84e, 16)] {
        let actor = FormId(id);
        assert_eq!(g.extra[&actor].current_package, Some(FormId(package)));
        // Drive the actual travel leg, including the same live door checks
        // as the adapter, before delivering the arrival to its script.
        let def = g.package_def(&FormId(package)).unwrap();
        if def.ty == fnv_game::package::PackageType::Travel {
            let Some(fnv_game::package::LocationKind::NearReference(Some(goal))) =
                def.location.as_ref().map(|l| l.kind) else { panic!("expected travel destination") };
            let dest = g.world.get(goal).unwrap().pos;
            apply_authoritative_game_sync(state.npcs.get_mut(&actor).unwrap(), Some(FormId(package)),
                map_package_type(def.ty), Some(goal), Some(cell.0), Some(dest), None);
            for _ in 0..600 {
                sync_actor_packages(&mut g, &mut state);
                step_oblivion_ai_state(&mut state, 0.1);
                let door_reqs = collect_headless_route_door_requests(&g, &state);
                dispatch_local_doors_with_state(&mut g, &mut state, door_reqs);
                g.world.get(actor).unwrap().pos = state.npcs[&actor].pos;
                if consume_pending_ai_outputs(&mut state).completed_packages.contains(&(actor, FormId(package))) {
                    break;
                }
            }
            assert_eq!(state.npcs[&actor].reported_goal_met_pkg, Some(FormId(package)));
        }
        finish_tes4_package(&mut g, actor, FormId(package));
        assert_eq!(g.quest_state(chargen_quest).stage(), stage);
        sync_actor_packages(&mut g, &mut state);
    }
    for _ in 0..300 {
        g.tick();
        if g.quest_state(chargen_quest).stage() == 17 { break; }
    }
    assert_eq!(g.quest_state(chargen_quest).stage(), 17);
    sync_actor_packages(&mut g, &mut state);
    let emperor = FormId(0x32a18);
    let greet = g.extra[&emperor].current_package.unwrap();
    assert_eq!(greet, FormId(0x2c2f0));
    assert!(g.player.controls_disabled[0]);
    state.player_pos = g.world.get(FormId::PLAYER_REF).unwrap().pos;
    let def = g.package_def(&greet).unwrap();
    apply_authoritative_game_sync(state.npcs.get_mut(&emperor).unwrap(), Some(greet),
        map_package_type(def.ty), Some(FormId::PLAYER_REF), Some(cell.0), Some(state.player_pos), None);
    for _ in 0..600 {
        step_oblivion_ai_state(&mut state, 0.1);
        if consume_pending_ai_outputs(&mut state).completed_packages.contains(&(emperor, greet)) {
            finish_tes4_package(&mut g, emperor, greet);
            break;
        }
    }
    assert_eq!(g.dialogue_actor(), Some(emperor));
    for _ in 0..50 {
        if g.dialogue_actor().is_none() { break; }
        if !g.dialogue_choices().is_empty() {
            g.choose(0).unwrap();
        } else { g.skip_response(); }
        g.tick();
    }
    assert_eq!(g.quest_state(chargen_quest).stage(), 17);
    for _ in 0..300 {
        g.tick();
        if g.quest_state(chargen_quest).stage() >= 18 { break; }
    }
    assert_eq!(g.quest_state(chargen_quest).stage(), 18);
    sync_actor_packages(&mut g, &mut state);
    let renote = FormId(0x32a15);
    let switch = FormId(0x4e90d);
    assert_eq!(g.extra[&renote].current_package, Some(FormId(0x4d84d)));
    let pkg = FormId(0x4d84d);
    let npc = state.npcs.get_mut(&renote).unwrap();
    apply_authoritative_game_sync(npc, Some(pkg), map_package_type(g.package_def(&pkg).unwrap().ty),
        Some(switch), Some(cell.0), Some(refs.get(switch).unwrap().pos), None);
    let mut fired = false;
    for _ in 0..600 {
        step_oblivion_ai_state(&mut state, 0.1);
        if consume_pending_ai_outputs(&mut state).package_activations.contains(&(renote, switch, pkg)) {
            g.activate(renote, switch, fnv_game::game::ActMode::Hand).unwrap();
            fired = true;
            break;
        }
    }
    assert!(fired, "Renote did not reach the switch");
    check_wall_collision(g.anims.asked(PRISON_WALL).map(|(_, name)| name));
    for _ in 0..100 {
        g.tick();
        if g.quest_state(chargen_quest).stage() >= 19 { break; }
    }
    assert!(g.quest_state(chargen_quest).stage() >= 19);
    sync_actor_packages(&mut g, &mut state);
    let baurus = FormId(0x32a17);
    let follow = g.extra[&baurus].current_package.unwrap();
    assert_eq!(follow, FormId(0x32b17));
    let next = g.extra[&emperor].current_package.unwrap();
    let next_def = g.package_def(&next).unwrap();
    let lead = g.extra[&renote].current_package.unwrap();
    let lead_def = g.package_def(&lead).unwrap();
    let Some(fnv_game::package::LocationKind::NearReference(Some(dest))) =
        lead_def.location.as_ref().map(|l| l.kind) else { panic!("{lead_def:?}") };
    let pos = state.npcs[&emperor].pos;
    let leader_pos = state.npcs[&renote].pos;
    apply_authoritative_game_sync(state.npcs.get_mut(&emperor).unwrap(), Some(next),
        map_package_type(next_def.ty), Some(renote), Some(cell.0), Some(leader_pos), None);
    apply_authoritative_game_sync(state.npcs.get_mut(&renote).unwrap(), Some(lead),
        map_package_type(lead_def.ty), Some(dest), Some(cell.0), Some(refs.get(dest).unwrap().pos), None);
    apply_authoritative_game_sync(state.npcs.get_mut(&baurus).unwrap(), Some(follow),
        map_package_type(g.package_def(&follow).unwrap().ty), Some(emperor), Some(cell.0), Some(pos), None);
    for _ in 0..300 {
        step_oblivion_ai_state(&mut state, 0.1);
        for actor in [baurus, emperor] {
            g.world.get(actor).unwrap().pos = state.npcs[&actor].pos;
        }
        g.tick();
        if !g.player.controls_disabled[0] { break; }
    }
    assert!(!g.player.controls_disabled[0], "Baurus {:?}, Emperor {:?}, gate {}",
        state.npcs[&baurus].pos, state.npcs[&emperor].pos, g.world.get(FormId(0x1fc44)).unwrap().open);
    assert!(g.anims.asked(PRISON_WALL).and_then(|(_, name)| super::pilot::passage_open(name)) == Some(true));
}

/// The pilot owns its destination. Never substitute a quest-specific waypoint.
pub fn pilot_prison_approach(
    _to: &str,
    _script: &nvf_play::script::ScriptState,
    _sim: &nvf_play::sim::SimState,
    _player: &nvf_play::player::Player,
    _intent: &mut nvf_play::player::MoveIntent,
) -> bool {
    false
}

#[cfg(test)]
fn prison_input(stage: i32, feet: [f32; 3], heading: f32, marker: [f32; 3], retreat: [f32; 3]) -> [f32; 2] {
    // [design] Leave room inside the script's 610-unit radius, and stop
    // walking against the wall once inside the retreat trigger.
    let (goal, radius) = match stage {
        6 => (marker, 520.0),
        13 => (retreat, 8.0),
        _ => return [0.; 2],
    };
    let dx = goal[0] - feet[0];
    let dy = goal[1] - feet[1];
    if dx.hypot(dy) <= radius {
        return [0.; 2];
    }
    let bearing = dx.atan2(dy) - heading;
    [bearing.cos(), bearing.sin()]
}


#[cfg(test)]
// TrigZone02 is a long thin phantom. Project onto its long local X axis
// instead of steering diagonally into the furniture by its midpoint.
fn window_goal(zone: &nvf_play::script_events::TriggerShape, feet: [f32; 3]) -> [f32; 3] {
    use nvf_play::script_events::TriggerKind;
    let TriggerKind::Box { half_extents } = zone.kind else { return zone.pos };
    let axis = [zone.rot[0], zone.rot[3]];
    let along = (feet[0] - zone.pos[0]) * axis[0] + (feet[1] - zone.pos[1]) * axis[1];
    let limit = half_extents[0] * zone.scale * 0.8;
    let offset = along.clamp(-limit, limit);
    [zone.pos[0] + axis[0] * offset, zone.pos[1] + axis[1] * offset, zone.pos[2]]
}


// [documented: UESP CS Follow Package, Location] A follow with an explicit
// destination can finish there. The actor target is not the destination.
pub fn follow_radius(def: &fnv_game::package::PackageDef) -> Option<f32> {
    use fnv_game::package::{LocationKind, PackageType};
    let loc = def.location.as_ref()?;
    (def.ty == PackageType::Follow && matches!(loc.kind, LocationKind::NearReference(Some(_))))
        .then_some(loc.radius.max(0) as f32)
}

fn actor_target(game: &fnv_game::Game<'_>, target: FormId) -> bool {
    target == FormId::PLAYER_REF || game.world.placed.get(target).is_some_and(|r|
        is_tes4_resident_sig(&r.sig) || fnv_game::ai::is_actor_base(game.world.forms, r.base))
}

pub fn finish_tes4_package(game: &mut fnv_game::Game<'_>, actor: FormId, package: FormId) {
    let Some(extra) = game.extra.get(&actor) else { return; };
    if extra.current_package != Some(package) || extra.package_goal_met {
        return;
    }
    use fnv_game::package::{flags, PackageType};
    // [observed: TES4 PKDT type 9] The shared scheduler calls this Ambush.
    // TES4 uses it for a dialogue approach to the player.
    // [documented: UESP CS Find_Package; UESP CS Conversation_Tab] A mandatory
    // Find targeting another NPC initiates a conversation from an authored `HELLO`
    // opener (blank `Link From`), following authored `TCLT`/`TCLF` links rather
    // than jumping directly to `GOODBYE`.
    if game.is_oblivion() {
        let delivery = game.package_def(&package).and_then(|def| {
            use fnv_game::package::{LocationKind, TargetKind};
            let target = def.target?;
            match (def.ty, def.location?.kind, target.kind) {
                (PackageType::Escort, LocationKind::NearReference(Some(dest)), TargetKind::ObjectId(Some(item)))
                    if game.world.forms.item(item).is_some() =>
                    Some((dest, item, target.count_distance.max(1))),
                _ => None,
            }
        });
        if let Some((dest, item, count)) = delivery {
            // Never generate missing cargo. End an unfulfillable delivery via
            // the scheduler's invalidation path so it may be selected again.
            if !game.present(dest) || game.world.item_count(actor, item).unwrap_or(0) < count {
                game.finish_invalidated_package(actor, package);
                return;
            }
            if actor_target(game, dest)
                || game.world.placed.get(dest).is_some_and(|r| game.data.sig(r.base) == Some(*b"CONT"))
            {
                if actor == dest || portal_locked(game, actor, dest)
                    || game.world.transfer(actor, dest, item, count).ok() != Some(count)
                {
                    return;
                }
                game.transferred_item_events(actor, dest, item, count);
            } else if game.drop_inventory_stack(actor, item, count) != Ok(count) {
                return;
            }
        }
        let arrival = game.package_def(&package).and_then(|def| {
            let target = game.package_target(actor, def)?;
            (actor_target(game, target) && game.present(target) && !game.is_dead(target))
                .then_some((def.ty, target, def.has(flags::MUST_COMPLETE)))
        });
        match arrival {
            Some((PackageType::Ambush | PackageType::Dialogue, FormId::PLAYER_REF, _))
            | Some((PackageType::Find, FormId::PLAYER_REF, true)) => {
                // Defer while another menu owns input. The caller retries
                // uncompleted packages after the menu commits its selection.
                if game.in_menu() || game.force_greet(actor, None).is_err() {
                    return;
                }
            }
            Some((PackageType::Find, target, true)) => {
                if game.start_actor_conversation(actor, target, None).is_err() {
                    return;
                }
            }
            Some((PackageType::CastMagic, target, _)) => {
                let base = game.world.placed.get(actor).map(|p| p.base).unwrap_or(actor);
                let mut spells: Vec<FormId> = game
                    .data
                    .actors
                    .get(&base)
                    .map_or_else(Vec::new, |a| a.spells.clone());
                if let Some(ex) = game.extra.get(&actor) {
                    spells.extend(ex.spells.iter().copied());
                }
                // Require an actual resolved spell execution before marking CastMagic met (`B142`).
                let cast_ok = spells.into_iter().any(|spell| {
                    // The application owns indexed SCIT starts and hit notifications.
                    game.data.sig(spell) == Some(*b"SPEL")
                        && game.apply_magic_item_with(target, spell, Some(actor), false, &Default::default())
                            .iter().any(|effect| !effect.inactive)
                });
                if !cast_ok {
                    return;
                }
            }
            _ => {
                // CastMagic with missing/invalid/dead target must never claim completion (`B142`).
                if game
                    .package_def(&package)
                    .is_some_and(|def| def.ty == PackageType::CastMagic)
                {
                    return;
                }
            }
        }
    }
    if game.extra.get(&actor).and_then(|e| e.current_package) != Some(package) { return; }
    game.package_goal_met(actor);
    // The shared scheduler treats Follow as continuous, so dispatch the
    // authored OnPackageDone exactly once for a destination-bound follow.
    if game.package_def(&package).and_then(follow_radius).is_some() {
        if let Some(extra) = game.extra.get_mut(&actor) {
            if extra.package_goal_met { return; }
            extra.package_goal_met = true;
            extra.package_goal_met_at = Some(game.time);
        }
        game.package_event(actor, package, 1);
    }
}

/// Outcome of attempting a queued TES4 package activation (`UseItemAt` / non-actor `Find`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackageActivationOutcome {
    Accepted,
    RefusedDestroyed,
    RefusedPrevented,
    Failed(String),
}

impl PackageActivationOutcome {
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Accepted)
    }
}

/// Returns `true` when an NPC's motion and target-facing updates must pause because AI is
/// off, frozen, restrained, or unconscious.
pub const fn npc_ai_paused_for_motion(
    ai_off: bool,
    frozen: bool,
    restrained: bool,
    unconscious: bool,
) -> bool {
    ai_off || frozen || restrained || unconscious
}

/// Tracks `(actor, package, target)` activations refused specifically because `target` was
/// destroyed, suppressing duplicate retries only while the same actor remains on the same
/// package targeting that still-destroyed ref. Invalidated on target repair (`SetDestroyed
/// 0`), retargeting, package exit/reentry, and world replacement (`clear`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DestroyedPackageRefusals {
    entries: BTreeSet<(FormId, FormId, FormId)>,
}

impl DestroyedPackageRefusals {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn contains(&self, actor: FormId, pkg: FormId, target: FormId) -> bool {
        self.entries.contains(&(actor, pkg, target))
    }

    pub fn record_refused_destroyed(&mut self, actor: FormId, pkg: FormId, target: FormId) {
        self.entries.insert((actor, pkg, target));
    }

    /// Drop any entry whose actor left `state`, switched packages, changed target, or whose
    /// target is no longer destroyed. Call every tick (even when queues are empty) so
    /// package exit/reentry and repair invalidate immediately.
    pub fn retain_live(&mut self, state: &OblivionAiSystemState, game: &fnv_game::Game<'_>) {
        self.entries.retain(|(actor, pkg, target)| {
            let same_pkg_and_target = state.npcs.get(actor).is_some_and(|npc| {
                npc.authoritative_package_id == Some(*pkg) && npc.package_target_ref == Some(*target)
            });
            same_pkg_and_target && game.extra.get(target).is_some_and(|e| e.destroyed)
        });
    }

    /// Filters out queued activations/completions matching a still-live destroyed-target
    /// refusal and clears `reported_goal_met_pkg` without claiming completion so the
    /// producer re-arms cleanly once the target is repaired or changed.
    pub fn filter_queues(
        &self,
        activations: &mut Vec<(FormId, FormId, FormId)>,
        completions: &mut Vec<(FormId, FormId)>,
        state: &mut OblivionAiSystemState,
    ) {
        if self.entries.is_empty() {
            return;
        }
        let mut suppressed_pairs: BTreeSet<(FormId, FormId)> = BTreeSet::new();
        activations.retain(|(actor, target, pkg)| {
            if self.entries.contains(&(*actor, *pkg, *target)) {
                suppressed_pairs.insert((*actor, *pkg));
                false
            } else {
                true
            }
        });
        completions.retain(|(actor, pkg)| {
            let matching_live_target = state
                .npcs
                .get(actor)
                .and_then(|n| {
                    (n.authoritative_package_id == Some(*pkg))
                        .then_some(n.package_target_ref)
                        .flatten()
                })
                .is_some_and(|target| self.entries.contains(&(*actor, *pkg, target)));
            if suppressed_pairs.contains(&(*actor, *pkg)) || matching_live_target {
                suppressed_pairs.insert((*actor, *pkg));
                false
            } else {
                true
            }
        });
        for (actor, pkg) in suppressed_pairs {
            if let Some(npc) = state.npcs.get_mut(&actor) {
                if npc.reported_goal_met_pkg == Some(pkg) {
                    npc.reported_goal_met_pkg = None;
                }
            }
        }
    }
}

/// Dispatch queued `(actor, target, package)` activations (`UseItemAt` / non-actor `Find`)
/// before package completions, returning a typed [`PackageActivationOutcome`] for each
/// attempted activation and tying completion strictly to accepted dispatch so an error or
/// pre-dispatch refusal (`destroyed` / `prevented`) never marks the package done.
pub fn commit_tes4_package_activations_typed(
    game: &mut fnv_game::Game<'_>,
    state: &mut OblivionAiSystemState,
    activations: Vec<(FormId, FormId, FormId)>,
    completions: Vec<(FormId, FormId)>,
) -> Vec<(FormId, FormId, FormId, PackageActivationOutcome)> {
    let mut attempted = BTreeSet::new();
    let mut failed_pairs = BTreeSet::new();
    let mut results = Vec::with_capacity(activations.len());
    for (actor_id, target_ref, pkg_id) in activations {
        let extra = game.extra.get(&actor_id);
        let current = extra.and_then(|e| e.current_package);
        if current != Some(pkg_id) || !completions.contains(&(actor_id, pkg_id)) {
            continue;
        }
        if extra.is_some_and(|e| e.package_goal_met) {
            // Package goal was already met (e.g., restored from save); never duplicate dispatch.
            continue;
        }
        if !attempted.insert((actor_id, pkg_id)) {
            continue;
        }
        let target_mismatch = game.package_def(&pkg_id).is_some_and(|def| {
            let expected = game.package_interaction_target_in(&game.world, actor_id, def);
            if def.ty == fnv_game::package::PackageType::UseItemAt {
                // Earlier activations in this batch can move or disable the same
                // instance after the stand and line-of-reach checks.
                let stale = matches!(def.target.map(|t| t.kind), Some(fnv_game::package::TargetKind::ObjectId(_)))
                    && state.npcs.get(&actor_id).is_some_and(|npc| {
                        let live = game.world.peek(target_ref).map(|s| s.pos)
                            .or_else(|| game.world.placed.get(target_ref).map(|p| p.pos));
                        npc.package_target_ref != expected || npc.package_target_pos != live
                            || !live.is_some_and(|at| use_item_at_target_reached(npc.pos, at))
                    });
                stale || expected != Some(target_ref) || !game.present(target_ref)
            } else {
                expected.is_some_and(|r| r != target_ref)
            }
        });
        if target_mismatch {
            failed_pairs.insert((actor_id, pkg_id));
            if let Some(npc) = state.npcs.get_mut(&actor_id) {
                npc.reported_goal_met_pkg = None;
            }
            results.push((
                actor_id,
                target_ref,
                pkg_id,
                PackageActivationOutcome::Failed("package target mismatch".to_string()),
            ));
            continue;
        }
        // Materialize authored keys before the ordinary activation lock check.
        if game.world.lock_of(target_ref).is_some_and(|l| l.locked && l.key.is_some()) {
            let _ = game.world.inventory_mut(actor_id);
        }
        let outcome = match activate_package(game, actor_id, target_ref) {
            Ok(val) => match val.get("result").and_then(|v| v.as_str()) {
                Some("destroyed") => PackageActivationOutcome::RefusedDestroyed,
                Some("prevented" | "locked" | "disabled" | "no_default") => PackageActivationOutcome::RefusedPrevented,
                Some("script") if val.get("ran").and_then(|v| v.as_bool()) == Some(false) => PackageActivationOutcome::RefusedPrevented,
                _ => PackageActivationOutcome::Accepted,
            },
            Err(err) => PackageActivationOutcome::Failed(err),
        };
        if !outcome.is_ok() {
            failed_pairs.insert((actor_id, pkg_id));
            if let Some(npc) = state.npcs.get_mut(&actor_id) {
                npc.reported_goal_met_pkg = None;
            }
        }
        results.push((actor_id, target_ref, pkg_id, outcome));
    }
    for (npc_id, pkg_id) in completions {
        if !attempted.contains(&(npc_id, pkg_id))
            && game.package_def(&pkg_id).is_some_and(|def| def.ty == fnv_game::package::PackageType::UseItemAt)
        {
            if let Some(npc) = state.npcs.get_mut(&npc_id) {
                npc.reported_goal_met_pkg = None;
            }
            continue;
        }
        if failed_pairs.contains(&(npc_id, pkg_id)) {
            continue;
        }
        let live_pkg = game.extra.get(&npc_id).and_then(|e| e.current_package);
        if live_pkg != Some(pkg_id) {
            // Stale completion for a package no longer active in `Game`: clear the stale
            // authoritative package metadata instead of resetting `reported_goal_met_pkg`
            // alone (which would otherwise re-emit the same stale completion every frame).
            if let Some(npc) = state.npcs.get_mut(&npc_id) {
                if npc.authoritative_package_id == Some(pkg_id) {
                    apply_authoritative_game_sync(npc, None, None, None, None, None, None);
                } else if npc.reported_goal_met_pkg == Some(pkg_id) {
                    npc.reported_goal_met_pkg = None;
                }
            }
            continue;
        }
        if game.extra.get(&npc_id).is_some_and(|e| e.package_goal_met) {
            // Package goal was already met (e.g., rehydrated or restored from save); never
            // replay side effects (`force_greet`, `CastMagic`, `start_actor_conversation`) (`H5`).
            if let Some(npc) = state.npcs.get_mut(&npc_id) {
                npc.reported_goal_met_pkg = Some(pkg_id);
            }
            continue;
        }
        finish_tes4_package(game, npc_id, pkg_id);
        let met = game
            .extra
            .get(&npc_id)
            .is_some_and(|e| e.package_goal_met);
        if !met {
            if let Some(npc) = state.npcs.get_mut(&npc_id) {
                if npc.reported_goal_met_pkg == Some(pkg_id) {
                    npc.reported_goal_met_pkg = None;
                }
            }
        }
    }
    results
}

/// Dispatch queued `(actor, target, package)` activations (`UseItemAt` / non-actor `Find`)
/// before package completions, validating both current package and package target and
/// tying completion strictly to accepted activation dispatch so an error or pre-dispatch
/// refusal (`destroyed` / `prevented`) never marks the package done or persists completion.
pub fn commit_tes4_package_activations_and_completions(
    game: &mut fnv_game::Game<'_>,
    state: &mut OblivionAiSystemState,
    activations: Vec<(FormId, FormId, FormId)>,
    completions: Vec<(FormId, FormId)>,
) -> Vec<(FormId, FormId, Result<(), String>)> {
    commit_tes4_package_activations_typed(game, state, activations, completions)
        .into_iter()
        .map(|(actor_id, target_ref, _pkg_id, outcome)| {
            let res = match outcome {
                PackageActivationOutcome::Accepted => Ok(()),
                PackageActivationOutcome::RefusedDestroyed => {
                    Err("activation refused: destroyed".to_string())
                }
                PackageActivationOutcome::RefusedPrevented => {
                    Err("activation refused: prevented".to_string())
                }
                PackageActivationOutcome::Failed(err) => Err(err),
            };
            (actor_id, target_ref, res)
        })
        .collect()
}

#[cfg(test)]
#[path = "generic_ai_collision_tests.rs"]
pub(crate) mod generic_ai_collision_tests;

#[cfg(test)]
pub(crate) fn sync_prison_packages(game: &mut fnv_game::Game<'_>, state: &mut OblivionAiSystemState) {
    // The installed pilot runs headless. Acknowledge informational notices
    // like the CLI; still block on actual choices and dialogue.
    game.cfg.answer_ok_boxes = true;
    sync_actor_packages(game, state);
}

#[cfg(test)]
mod t288_ai_windup_tests {
    use super::*;

    fn synthetic_hostile(id: FormId, cell: u32, pos: [f32; 3], has_weapon: bool, is_creature: bool) -> OblivionNpcAiState {
        OblivionNpcAiState {
            form_id: id,
            cell_id: cell,
            pos,
            aggression: 100,
            confidence: 100,
            attack_damage: 12.0,
            has_equipped_weapon: has_weapon,
            is_creature,
            ..Default::default()
        }
    }

    #[test]
    fn frame_zero_emits_windup_only_without_instant_strike() {
        let cell = 0x7000_0001;
        for (id, has_weapon, is_creature, expected_windup) in [
            (FormId(0x7000_1001), false, false, UNARMED_ATTACK_WINDUP_SECS),
            (FormId(0x7000_1002), true, false, ARMED_ATTACK_WINDUP_SECS),
            (FormId(0x7000_1003), false, true, CREATURE_ATTACK_WINDUP_SECS),
        ] {
            let mut state = OblivionAiSystemState {
                player_cell_id: cell,
                player_pos: [0.0, 0.0, 0.0],
                ..Default::default()
            };
            state.npcs.insert(id, synthetic_hostile(id, cell, [64.0, 0.0, 0.0], has_weapon, is_creature));

            step_oblivion_ai_state(&mut state, 0.0);
            let out0 = consume_pending_ai_outputs(&mut state);
            assert_eq!(out0.melee_windups.len(), 1, "frame 0 must telegraph wind-up");
            assert_eq!(out0.melee_windups[0].attacker, id);
            assert_eq!(out0.melee_windups[0].is_creature, is_creature);
            assert!(out0.melee_attacks.is_empty(), "frame 0 must never emit instant melee strike");
            assert!(state.npcs[&id].attack_windup_active);
            assert!((state.npcs[&id].attack_windup_remaining - expected_windup).abs() < 1e-5);

            // Just before wind-up expires: still no strike.
            step_oblivion_ai_state(&mut state, expected_windup - 0.02);
            let out_pre = consume_pending_ai_outputs(&mut state);
            assert!(out_pre.melee_attacks.is_empty());

            // Completing wind-up emits the strike.
            step_oblivion_ai_state(&mut state, 0.03);
            let out_hit = consume_pending_ai_outputs(&mut state);
            assert_eq!(out_hit.melee_attacks.len(), 1);
            assert_eq!(out_hit.melee_attacks[0].attacker, id);
            assert_eq!(out_hit.melee_attacks[0].is_creature, is_creature);
        }
    }

    #[test]
    fn mid_windup_recoil_cancels_windup_and_burst_with_no_ghost_strike() {
        let cell = 0x7000_0002;
        let id = FormId(0x7000_2001);
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        state.npcs.insert(id, synthetic_hostile(id, cell, [64.0, 0.0, 0.0], true, false));

        step_oblivion_ai_state(&mut state, 0.0);
        let out0 = consume_pending_ai_outputs(&mut state);
        assert_eq!(out0.melee_windups.len(), 1);
        assert!(state.npcs[&id].attack_windup_active);
        assert_eq!(state.npcs[&id].burst_swings_left, NPC_MELEE_BURST_SWINGS);

        // Interrupt mid-windup via recoil.
        assert!(state.apply_npc_recoil(id, "recoil"));
        let npc = &state.npcs[&id];
        assert!(!npc.attack_windup_active);
        assert_eq!(npc.attack_windup_remaining, 0.0);
        assert_eq!(npc.burst_swings_left, 0);
        assert!((npc.recoil_timer - BLOCK_RECOIL_ARMED_SECS).abs() < 1e-5);

        // Advance past the original wind-up window while still recoiling: no ghost strike.
        for _ in 0..10 {
            step_oblivion_ai_state(&mut state, 0.1);
            let out = consume_pending_ai_outputs(&mut state);
            assert!(out.melee_attacks.is_empty(), "staggered NPC must not emit ghost strike");
            assert!(out.melee_windups.is_empty(), "staggered NPC must not restart wind-up");
        }
    }

    #[test]
    fn recoil_durations_distinguish_armed_creature_and_unarmed_humanoid() {
        let cell = 0x7000_0003;
        let armed = FormId(0x7000_3001);
        let creature = FormId(0x7000_3002);
        let unarmed = FormId(0x7000_3003);
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            ..Default::default()
        };
        state.npcs.insert(armed, synthetic_hostile(armed, cell, [0.0; 3], true, false));
        state.npcs.insert(creature, synthetic_hostile(creature, cell, [100.0, 0.0, 0.0], false, true));
        state.npcs.insert(unarmed, synthetic_hostile(unarmed, cell, [200.0, 0.0, 0.0], false, false));

        assert!(state.apply_npc_recoil(armed, "recoil"));
        assert!(state.apply_npc_recoil(creature, "recoil"));
        assert!(state.apply_npc_recoil(unarmed, "recoil"));

        assert!((state.npcs[&armed].recoil_timer - 1.53).abs() < 1e-5);
        assert!((state.npcs[&creature].recoil_timer - 1.53).abs() < 1e-5);
        assert!((state.npcs[&unarmed].recoil_timer - 0.85).abs() < 1e-5);

        // Explicit reaction overrides remain exact.
        let mut explicit = OblivionAiSystemState { player_cell_id: cell, ..Default::default() };
        explicit.npcs.insert(unarmed, synthetic_hostile(unarmed, cell, [0.0; 3], false, false));
        assert!(explicit.apply_npc_recoil(unarmed, "recoil_armed"));
        assert!((explicit.npcs[&unarmed].recoil_timer - 1.53).abs() < 1e-5);
        let mut explicit_u = OblivionAiSystemState { player_cell_id: cell, ..Default::default() };
        explicit_u.npcs.insert(armed, synthetic_hostile(armed, cell, [0.0; 3], true, false));
        assert!(explicit_u.apply_npc_recoil(armed, "recoil_unarmed"));
        assert!((explicit_u.npcs[&armed].recoil_timer - 0.85).abs() < 1e-5);
    }

    #[test]
    fn target_leaving_strike_range_commits_whiff_and_cooldown() {
        for (armed, windup_secs) in [
            (false, UNARMED_ATTACK_WINDUP_SECS),
            (true, ARMED_ATTACK_WINDUP_SECS),
        ] {
            let cell = if armed { 0x7000_0005 } else { 0x7000_0004 };
            let id = FormId(if armed { 0x7000_4002 } else { 0x7000_4001 });
            let mut state = OblivionAiSystemState {
                player_cell_id: cell,
                player_pos: [0.0, 0.0, 0.0],
                ..Default::default()
            };
            state.npcs.insert(id, synthetic_hostile(id, cell, [64.0, 0.0, 0.0], armed, false));

            step_oblivion_ai_state(&mut state, 0.0);
            let out0 = consume_pending_ai_outputs(&mut state);
            assert_eq!(out0.melee_windups.len(), 1);
            assert!(state.npcs[&id].attack_windup_active);

            // Move target beyond HOSTILE_MELEE_STRIKE_RANGE (128u) but still inside detect range.
            state.player_pos = [HOSTILE_MELEE_STRIKE_RANGE + 200.0, 0.0, 0.0];
            step_oblivion_ai_state(&mut state, 0.05);
            let out1 = consume_pending_ai_outputs(&mut state);
            assert!(out1.melee_attacks.is_empty(), "out-of-reach wind-up must not hit early");
            assert!(
                state.npcs[&id].attack_windup_active,
                "armed={armed}: leaving strike range must commit through wind-up (B120)"
            );

            // Complete the committed wind-up while target remains out of reach: clean whiff + cooldown.
            step_oblivion_ai_state(&mut state, windup_secs);
            let out_whiff = consume_pending_ai_outputs(&mut state);
            assert!(out_whiff.melee_attacks.is_empty(), "armed={armed}: whiffed swing must deal no damage");
            assert!(!state.npcs[&id].attack_windup_active);
            assert_eq!(state.npcs[&id].attack_windup_remaining, 0.0);
            assert_eq!(state.npcs[&id].burst_swings_left, 0);
            assert!(
                (state.npcs[&id].combat_attack_cooldown - NPC_BURST_RECOVERY_PAUSE_SECS).abs() < 1e-4,
                "armed={armed}: whiff must pay full burst recovery cooldown"
            );

            // Returning into strike range before cooldown expires must not start a swing immediately.
            state.player_pos = [64.0, 0.0, 0.0];
            step_oblivion_ai_state(&mut state, 0.1);
            let out_cd = consume_pending_ai_outputs(&mut state);
            assert!(out_cd.melee_windups.is_empty(), "armed={armed}: cooldown must gate reacquisition swing");
            assert!(out_cd.melee_attacks.is_empty());

            // Once recovery cooldown elapses, a fresh wind-up begins cleanly.
            step_oblivion_ai_state(&mut state, NPC_BURST_RECOVERY_PAUSE_SECS);
            let out_re = consume_pending_ai_outputs(&mut state);
            assert_eq!(out_re.melee_windups.len(), 1, "armed={armed}: fresh wind-up after cooldown");
            assert!(out_re.melee_attacks.is_empty(), "armed={armed}: no instant hit on reacquisition");
            assert!((state.npcs[&id].attack_windup_remaining - windup_secs).abs() < 1e-4);
        }
    }

    #[test]
    fn target_leaving_detect_range_cancels_windup_before_reacquisition() {
        let cell = 0x7000_0006;
        let id = FormId(0x7000_6001);
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        state.npcs.insert(id, synthetic_hostile(id, cell, [64.0, 0.0, 0.0], true, false));

        // Start wind-up and advance nearly to completion.
        step_oblivion_ai_state(&mut state, 0.0);
        let out0 = consume_pending_ai_outputs(&mut state);
        assert_eq!(out0.melee_windups.len(), 1);
        step_oblivion_ai_state(&mut state, ARMED_ATTACK_WINDUP_SECS - 0.05);
        assert!(consume_pending_ai_outputs(&mut state).melee_attacks.is_empty());
        assert!(state.npcs[&id].attack_windup_active);

        // Move target beyond HOSTILE_PROVOKED_RANGE (2400u): must cancel wind-up and burst.
        state.player_pos = [HOSTILE_PROVOKED_RANGE + 500.0, 0.0, 0.0];
        step_oblivion_ai_state(&mut state, 0.05);
        let out_far = consume_pending_ai_outputs(&mut state);
        assert!(out_far.melee_attacks.is_empty());
        assert!(!state.npcs[&id].combat_target_player);
        assert!(!state.npcs[&id].attack_windup_active);
        assert_eq!(state.npcs[&id].attack_windup_remaining, 0.0);
        assert_eq!(state.npcs[&id].burst_swings_left, 0);

        // Reacquire target back in melee range: must start a fresh full wind-up with zero instant strike.
        state.player_pos = [0.0, 0.0, 0.0];
        step_oblivion_ai_state(&mut state, 0.05);
        let out_re = consume_pending_ai_outputs(&mut state);
        assert!(out_re.melee_attacks.is_empty(), "reacquisition must not land stale instant strike");
        assert_eq!(out_re.melee_windups.len(), 1, "reacquisition must emit a fresh wind-up");
        assert!((state.npcs[&id].attack_windup_remaining - ARMED_ATTACK_WINDUP_SECS).abs() < 1e-5);
    }

    #[test]
    fn mandatory_interaction_mid_windup_cancels_and_restarts_fresh_windup() {
        let cell = 0x7000_0007;
        let id = FormId(0x7000_7001);
        let pkg = FormId(0x7000_7099);
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        let mut npc = synthetic_hostile(id, cell, [64.0, 0.0, 0.0], true, false);
        npc.authoritative_package_id = Some(pkg);
        state.npcs.insert(id, npc);

        // Start wind-up and advance nearly to impact.
        step_oblivion_ai_state(&mut state, 0.0);
        assert_eq!(consume_pending_ai_outputs(&mut state).melee_windups.len(), 1);
        step_oblivion_ai_state(&mut state, ARMED_ATTACK_WINDUP_SECS - 0.05);
        assert!(consume_pending_ai_outputs(&mut state).melee_attacks.is_empty());
        assert!(state.npcs[&id].attack_windup_active);

        // Trigger mandatory interaction mid-swing: must cancel wind-up and burst immediately.
        state.mandatory_interactions.insert((id, pkg));
        step_oblivion_ai_state(&mut state, 0.05);
        let out_pause = consume_pending_ai_outputs(&mut state);
        assert!(out_pause.melee_attacks.is_empty());
        assert!(!state.npcs[&id].combat_target_player);
        assert!(!state.npcs[&id].attack_windup_active);
        assert_eq!(state.npcs[&id].attack_windup_remaining, 0.0);
        assert_eq!(state.npcs[&id].burst_swings_left, 0);

        // Clear mandatory interaction: must begin a fresh full wind-up with zero instant strike.
        state.mandatory_interactions.remove(&(id, pkg));
        step_oblivion_ai_state(&mut state, 0.05);
        let out_resume = consume_pending_ai_outputs(&mut state);
        assert!(out_resume.melee_attacks.is_empty(), "resuming after mandatory pause must not land stale strike");
        assert_eq!(out_resume.melee_windups.len(), 1, "resuming must emit a fresh wind-up");
        assert!((state.npcs[&id].attack_windup_remaining - ARMED_ATTACK_WINDUP_SECS).abs() < 1e-5);
    }

    #[test]
    fn equipment_sync_transitions_immediately_update_windup_and_recoil() {
        let cell = 0x7000_0008;
        let actor = FormId(0x7000_8001);
        let creature = FormId(0x7000_8002);

        // Transition 1: unarmed -> armed before first recoil and first wind-up.
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        state.npcs.insert(actor, synthetic_hostile(actor, cell, [64.0, 0.0, 0.0], false, false));
        state.npcs.insert(creature, synthetic_hostile(creature, cell, [500.0, 0.0, 0.0], false, true));

        sync_npc_equipped_weapons(&mut state, |id| id == actor || id == creature);
        assert!(state.npcs[&actor].has_equipped_weapon);
        assert!(!state.npcs[&creature].has_equipped_weapon, "creatures must never be marked weapon-armed");

        step_oblivion_ai_state(&mut state, 0.0);
        let out_armed = consume_pending_ai_outputs(&mut state);
        assert_eq!(out_armed.melee_windups.len(), 1);
        assert!(
            (state.npcs[&actor].attack_windup_remaining - ARMED_ATTACK_WINDUP_SECS).abs() < 1e-5,
            "first wind-up after unarmed->armed must use armed timing"
        );
        assert!(state.apply_npc_recoil(actor, "recoil"));
        assert!(
            (state.npcs[&actor].recoil_timer - BLOCK_RECOIL_ARMED_SECS).abs() < 1e-5,
            "first recoil after unarmed->armed must use armed 1.53s duration"
        );

        // Transition 2: armed -> unarmed before first recoil and first wind-up.
        let mut state2 = OblivionAiSystemState {
            player_cell_id: cell,
            player_pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        state2.npcs.insert(actor, synthetic_hostile(actor, cell, [64.0, 0.0, 0.0], true, false));

        sync_npc_equipped_weapons(&mut state2, |_| false);
        assert!(!state2.npcs[&actor].has_equipped_weapon);

        step_oblivion_ai_state(&mut state2, 0.0);
        let out_unarmed = consume_pending_ai_outputs(&mut state2);
        assert_eq!(out_unarmed.melee_windups.len(), 1);
        assert!(
            (state2.npcs[&actor].attack_windup_remaining - UNARMED_ATTACK_WINDUP_SECS).abs() < 1e-5,
            "first wind-up after armed->unarmed must use unarmed timing"
        );
        assert!(state2.apply_npc_recoil(actor, "recoil"));
        assert!(
            (state2.npcs[&actor].recoil_timer - BLOCK_RECOIL_STAGGER_SECS).abs() < 1e-5,
            "first recoil after armed->unarmed must use unarmed 0.85s duration"
        );
    }

    #[test]
    fn mandatory_interaction_guard_and_separation_preserved() {
        let cell = 0x7000_0005;
        let id = FormId(0x7000_5001);
        let pkg = FormId(0x7000_5099);
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        let mut npc = synthetic_hostile(id, cell, [48.0, 0.0, 0.0], true, false);
        npc.authoritative_package_id = Some(pkg);
        state.npcs.insert(id, npc);
        state.mandatory_interactions.insert((id, pkg));

        step_oblivion_ai_state(&mut state, 0.2);
        let out = consume_pending_ai_outputs(&mut state);
        assert!(out.melee_windups.is_empty(), "mandatory_interactions must suppress hostile wind-up");
        assert!(out.melee_attacks.is_empty(), "mandatory_interactions must suppress hostile strike");
        assert!(!state.npcs[&id].combat_target_player);

        // Verify T284 separate_with_physics remains intact and separates overlapping actors without physics walls.
        let other = FormId(0x7000_5002);
        state.npcs.insert(other, synthetic_hostile(other, cell, [48.0, 0.0, 0.0], false, false));
        let before = (state.npcs[&id].pos[0] - state.npcs[&other].pos[0])
            .hypot(state.npcs[&id].pos[1] - state.npcs[&other].pos[1]);
        separate_with_physics(&mut state, 0.5, |_| false, None);
        let after = (state.npcs[&id].pos[0] - state.npcs[&other].pos[0])
            .hypot(state.npcs[&id].pos[1] - state.npcs[&other].pos[1]);
        assert!(after > before, "separate_with_physics must push overlapping actors apart");
    }
}

#[cfg(test)]
mod actor_behavior_tests {
    use super::*;
    use crate::nav::OblivionNavMode;
    use fnv_game::cond::{Cmp, Condition, Operand, RunOn};
    use fnv_script::vm::{ArgValue, Value};

    #[test]
    fn implicit_disposition_uses_dialogue_listener() {
        generic_ai_collision_tests::fixture(|game| {
            let speaker = FormId(152);
            let target = FormId::PLAYER_REF;
            let mut condition = Condition {
                cmp: Cmp::Ge,
                or: false,
                run_on: RunOn::Subject,
                function: 76,
                params: vec![ArgValue::Value(Value::NONE)],
                rhs: Operand::Value(35.),
            };
            let eval = |g: &mut fnv_game::Game<'_>, c: &Condition| {
                g.eval_conditions(std::slice::from_ref(c), Some(speaker), Some(target), "INFO")[0].value
            };
            let expected = fnv_game::oblivion_scripts::effective_disposition(game, speaker, target);
            assert!(expected >= 35.);
            assert_eq!(eval(game, &condition), expected);
            game.extra
                .entry(speaker)
                .or_default()
                .dispositions
                .insert(FormId(153), 13.);
            condition.params[0] = ArgValue::Value(Value::Ref(153));
            assert_eq!(eval(game, &condition), 13.);
        });
    }

    #[test]
    fn allies_do_not_pile_on_a_shared_faction_combatant() {
        generic_ai_collision_tests::fixture(|g| {
            let mut state = OblivionAiSystemState::default();
            for id in [152, 153, 154] {
                state.npcs.insert(
                    FormId(id),
                    OblivionNpcAiState {
                        form_id: FormId(id),
                        cell_id: 77,
                        factions: vec![(FormId(0x7130), 0)],
                        ..Default::default()
                    },
                );
            }
            assert!(g.start_combat(FormId(153), FormId(154)));
            sync_actor_packages(g, &mut state);
            assert_eq!(g.combat_target_of(FormId(152)), None);
            assert_eq!(g.combat_target_of(FormId(153)), Some(FormId(154)));
            let pair = (FormId(0x7130), FormId(0x7120));
            state.npcs.get_mut(&FormId(153)).unwrap().factions = vec![(pair.1, 1)];
            for value in [30, 0] {
                state.faction_reactions.insert(pair, value);
                sync_actor_packages(g, &mut state);
                assert_eq!(g.combat_target_of(FormId(152)), None);
            }
            state.faction_reactions.remove(&pair);
            sync_actor_packages(g, &mut state);
            assert_eq!(g.combat_target_of(FormId(152)), Some(FormId(153)));
        });
    }

    #[test]
    fn stationary_capsules_reserve_space() {
        let mut state = OblivionAiSystemState::default();
        let mut phys = nvf_play::phys::PhysState::default();
        for id in [31, 32] {
            phys.actor_block_radii.insert(id, 18.);
            state.npcs.insert(
                FormId(id),
                OblivionNpcAiState {
                    form_id: FormId(id),
                    cell_id: 7,
                    ..Default::default()
                },
            );
        }
        separate_with_physics(&mut state, 1., |id| id == FormId(32), Some(&mut phys));
        assert_eq!(state.npcs[&FormId(32)].pos, [0.; 3]);
        assert!(bevy::math::Vec3::from(state.npcs[&FormId(31)].pos).length() >= 36.);

        // A wall on the radial axis still leaves room along its tangent.
        state.npcs.get_mut(&FormId(31)).unwrap().pos = [0.; 3];
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
        assert!(phys.world.add_static_box(4, [35., 0., 80.], [5., 80., 80.]));
        phys.world.update_queries();
        separate_with_physics(&mut state, 1., |id| id == FormId(32), Some(&mut phys));
        let pos = state.npcs[&FormId(31)].pos;
        assert_eq!(pos[0], 0.);
        assert!(pos[1].abs() >= 36.);
    }

    #[test]
    fn interior_route_avoids_blocked_edge() {
        let mut phys = nvf_play::phys::PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
        assert!(phys.world.add_static_box(1, [180., 0., -8.], [600., 400., 8.]));
        assert!(phys.world.add_static_box(2, [160., 0., 100.], [25., 35., 100.]));
        phys.world.update_queries();
        let points = [[0., 0., 0.], [320., 0., 0.], [0., 140., 0.], [320., 140., 0.]]
            .into_iter()
            .map(|pos| fnv_world::pathgrid::PathGridPoint {
                pos,
                connection_count: 2,
                auto_generated: false,
                enabled: true,
            })
            .collect();
        let grid = PathGrid {
            form_id: 0x7123,
            cell: 73,
            points,
            adjacency: vec![vec![1, 2], vec![0, 3], vec![0, 3], vec![1, 2]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let (route, _) = plan_npc_route_with_mode(
            OblivionNavMode::ClassicPgrd,
            Some(&grid),
            fnv_nav::Space::Interior(73),
            [0.; 3],
            [320., 0., 0.],
            Some(&mut phys),
            None,
            &[],
        );
        assert!(route.unwrap().iter().any(|p| p[1] > 100.));
        let mut npc = OblivionNpcAiState {
            pos: [220., 0., 0.],
            path_waypoints: vec![[320., 0., 0.]],
            combat_repath_cooldown: 1.,
            ..Default::default()
        };
        assert!(apply_npc_live_steering(
            OblivionNavMode::ClassicPgrd,
            &mut npc,
            [70., 0., 0.],
            &mut phys,
            &[]
        ));
        assert_eq!(npc.pos, [70., 0., 0.]);
        assert!(npc.path_waypoints.is_empty());
        assert_eq!(npc.combat_repath_cooldown, 0.);
        let (plain, _) = plan_npc_route_with_mode(
            OblivionNavMode::ClassicPgrd,
            Some(&grid),
            fnv_nav::Space::Interior(73),
            [0.; 3],
            [320., 0., 0.],
            None,
            None,
            &[],
        );
        assert_eq!(plain, Some(vec![[0.; 3], [320., 0., 0.]]));
    }

    #[test]
    fn confidence_flight_moves_away_from_threat() {
        let mut state = OblivionAiSystemState {
            player_cell_id: 78,
            ..Default::default()
        };
        let id = FormId(0x7541);
        state.npcs.insert(
            id,
            OblivionNpcAiState {
                form_id: id,
                cell_id: 78,
                pos: [30., 0., 0.],
                is_creature: true,
                confidence: 0,
                provoked: true,
                ..Default::default()
            },
        );
        step_scripted_ai(&mut state, 0.1, |_| (false, false));
        let n = &state.npcs[&id];
        assert_eq!(n.current_disposition, OblivionCombatDisposition::Flee);
        assert!(n.pos[0] > 30.);
        assert!(!n.combat_target_player);
        assert!(faces_travel(n));
        let mut idle = OblivionNpcAiState {
            is_creature: true,
            ..Default::default()
        };
        assert!(!faces_travel(&idle));
        idle.path_waypoints.push([10.; 3]);
        assert!(faces_travel(&idle));
        idle.combat_target_player = true;
        assert!(!faces_travel(&idle));
    }

    #[test]
    fn winning_reactions_follow_masters_and_cleared_overrides() {
        fn sub(sig: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
            [sig.as_slice(), &(bytes.len() as u16).to_le_bytes(), bytes].concat()
        }
        fn rec(sig: &[u8; 4], id: u32, bytes: &[u8]) -> Vec<u8> {
            [
                sig.as_slice(),
                &(bytes.len() as u32).to_le_bytes(),
                &[0; 4],
                &id.to_le_bytes(),
                &[0; 4],
                bytes,
            ]
            .concat()
        }
        fn plugin(
            name: &str,
            master: bool,
            source: u32,
            target: u32,
            value: Option<i32>,
            with_target: bool,
        ) -> fnv_esm::Plugin {
            let mut header = sub(
                b"HEDR",
                &[1f32.to_le_bytes(), 2u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
            );
            if master {
                header.extend(sub(b"MAST", b"Sources.esm\0"));
                header.extend(sub(b"DATA", &[0; 8]));
            }
            let mut body = sub(b"FULL", if master { b"Cercle\0" } else { b"Circulo\0" });
            if let Some(v) = value {
                body.extend(sub(b"XNAM", &[target.to_le_bytes(), v.to_le_bytes()].concat()));
            }
            let mut bytes = rec(b"TES4", 0, &header);
            bytes.extend(rec(b"FACT", source, &body));
            if with_target {
                bytes.extend(rec(b"FACT", target, &sub(b"DATA", &[0])));
            }
            fnv_esm::Plugin::parse(&bytes, name.into()).unwrap()
        }
        for (a, b) in [(3521, 3522), (9462, 8741)] {
            let mut plugins = vec![
                plugin("Before.esm", false, 5000, 5001, None, false),
                plugin("Sources.esm", false, a, b, Some(-30), true),
            ];
            let links = |plugins: &[_]| winning_faction_reactions(&fnv_esm::LoadOrder::new(plugins).unwrap());
            let pair = (FormId(0x01000000 | a), FormId(0x01000000 | b));
            assert_eq!(links(&plugins), BTreeMap::from([(pair, -30)]));
            plugins.push(plugin("Winner.esp", true, a, b, Some(25), false));
            assert_eq!(links(&plugins), BTreeMap::from([(pair, 25)]));
            plugins.push(plugin("Clear.esp", true, a, b, None, false));
            assert!(links(&plugins).is_empty());
            assert!(links(&[plugin("Missing.esm", false, a, b, Some(-30), false)]).is_empty());
        }
    }

    #[test]
    fn explicit_neutral_protects_allies_but_negative_overrides_shared_rank() {
        let (a, b) = (FormId(7021), FormId(7039));
        let npc = OblivionNpcAiState {
            factions: vec![(a, 0)],
            aggression: 100,
            confidence: 100,
            ..Default::default()
        };
        for value in [0, 30] {
            assert_eq!(
                evaluate_npc_combat_disposition(&npc, &[(b, 1)], &BTreeMap::from([((a, b), value)]), 0),
                OblivionCombatDisposition::Neutral
            );
        }
        let links = BTreeMap::from([((a, b), -60)]);
        assert_eq!(
            evaluate_npc_combat_disposition(&npc, &[(a, 0), (b, 1)], &links, 0),
            OblivionCombatDisposition::Hostile
        );
        assert_eq!(faction_link(&[(b, 0)], &[(a, 0)], &links), None);
        assert_eq!(faction_link(&[(a, -1)], &[(a, 0)], &links), None);
    }

    #[test]
    fn fallout_does_not_supply_an_implicit_listener() {
        let mut script = nvf_play::script::ScriptState::over_plugins(&[]);
        let game = &mut script.rt.as_mut().unwrap().game;
        assert!(!game.is_oblivion());
        let c = Condition {
            cmp: Cmp::Ge,
            or: false,
            run_on: RunOn::Subject,
            function: 76,
            params: vec![ArgValue::Value(Value::NONE)],
            rhs: Operand::Value(35.),
        };
        let actor = FormId(7012);
        game.extra
            .entry(actor)
            .or_default()
            .dispositions
            .insert(FormId::PLAYER_REF, 72.);
        assert_eq!(
            game.eval_conditions(&[c], Some(actor), Some(FormId::PLAYER_REF), "INFO")[0].value,
            0.
        );
    }

    #[test]
    fn b113_destroyed_package_retry_suppression_keeps_unrelated_packages_live() {
        let a = FormId(0x0009_1001);
        let b = FormId(0x0009_1002);
        let target_1 = FormId(0x0009_2001);
        let target_2 = FormId(0x0009_2002);
        let pkg_a = FormId(0x0009_3001);
        let pkg_b = FormId(0x0009_3002);

        let mut state = OblivionAiSystemState::default();
        state.npcs.insert(
            a,
            OblivionNpcAiState {
                form_id: a,
                authoritative_package_id: Some(pkg_a),
                package_target_ref: Some(target_1),
                reported_goal_met_pkg: Some(pkg_a),
                ..Default::default()
            },
        );
        state.npcs.insert(
            b,
            OblivionNpcAiState {
                form_id: b,
                authoritative_package_id: Some(pkg_b),
                package_target_ref: Some(target_1),
                reported_goal_met_pkg: Some(pkg_b),
                ..Default::default()
            },
        );

        let mut refusals = DestroyedPackageRefusals::new();
        refusals.record_refused_destroyed(a, pkg_a, target_1);

        // Repeated frame for same (actor, pkg, target): suppressed & producer rearmed!
        let mut activations = vec![(a, target_1, pkg_a), (a, target_2, pkg_a), (b, target_1, pkg_b)];
        let mut completions = vec![(a, pkg_a), (b, pkg_b)];
        refusals.filter_queues(&mut activations, &mut completions, &mut state);
        assert_eq!(activations, vec![(a, target_2, pkg_a), (b, target_1, pkg_b)]);
        assert_eq!(completions, vec![(b, pkg_b)]);
        assert_eq!(
            state.npcs.get(&a).unwrap().reported_goal_met_pkg,
            None,
            "suppressed attempt must rearm producer without claiming completion"
        );
        assert_eq!(state.npcs.get(&b).unwrap().reported_goal_met_pkg, Some(pkg_b));

        // World replacement invalidates all refusals.
        refusals.clear();
        assert!(refusals.is_empty());
    }

    #[test]
    fn b113_destroyed_package_refusal_invalidates_on_repair_retarget_and_reentry() {
        use fnv_esm::{LoadOrder, Plugin, Schema};
        use fnv_game::data::GameData;
        use fnv_game::game::{Game, GameConfig};
        use fnv_sim::world::{SimConfig, World as SimWorld};
        use fnv_sim::FormStore;

        fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(6 + data.len());
            out.extend_from_slice(sig);
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
            out
        }
        fn rec(sig: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(20 + body.len());
            out.extend_from_slice(sig);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(body);
            out
        }
        fn grup(label: [u8; 4], kind: u32, payload: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(20 + payload.len());
            out.extend_from_slice(b"GRUP");
            out.extend_from_slice(&((20 + payload.len()) as u32).to_le_bytes());
            out.extend_from_slice(&label);
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(payload);
            out
        }

        let actor = 0x0009_6101;
        let actor_base = 0x0009_6102;
        let target_1 = 0x0009_6201;
        let target_2 = 0x0009_6202;
        let target_base = 0x0009_6203;
        let pkg = 0x0009_6301;
        let other_pkg = 0x0009_6302;
        let cell_id = 0x0009_6401;

        let mut hedr = [0u8; 12];
        hedr[..4].copy_from_slice(&1.0f32.to_le_bytes());
        let mut bytes = rec(b"TES4", 0, &sub(b"HEDR", &hedr));
        bytes.extend(grup(*b"ACTI", 0, &rec(b"ACTI", target_base, &sub(b"EDID", b"SynthTarget\0"))));
        bytes.extend(grup(*b"NPC_", 0, &rec(b"NPC_", actor_base, &sub(b"EDID", b"SynthActor\0"))));
        let refs_payload = [
            rec(b"ACHR", actor, &[sub(b"NAME", &actor_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
            rec(b"REFR", target_1, &[sub(b"NAME", &target_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
            rec(b"REFR", target_2, &[sub(b"NAME", &target_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat()),
        ]
        .concat();
        let mut cell = rec(b"CELL", cell_id, &sub(b"EDID", b"RefusalCell\0"));
        cell.extend(grup(cell_id.to_le_bytes(), 6, &grup(cell_id.to_le_bytes(), 8, &refs_payload)));
        bytes.extend(grup(*b"CELL", 0, &cell));

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap();
        let schema = Schema::load_dir(root.join("schemas/oblivion")).unwrap();
        let plugins = [Plugin::parse(&bytes, "Refusal.esm".into()).unwrap()];
        let lo = LoadOrder::new(&plugins).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let table_data = fnv_script::FunctionTable::builtin().unwrap();
        let functions: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let data = GameData::build(&lo, &schema, table_data, &functions, &refs);
        let mut game = Game::new(&data, SimWorld::new(&forms, &refs, SimConfig::default()), GameConfig::default());
        game.new_game();

        game.extra.entry(FormId(actor)).or_default().current_package = Some(FormId(pkg));
        game.extra.entry(FormId(target_1)).or_default().destroyed = true;

        let mut state = OblivionAiSystemState::default();
        state.npcs.insert(
            FormId(actor),
            OblivionNpcAiState {
                form_id: FormId(actor),
                authoritative_package_id: Some(FormId(pkg)),
                package_target_ref: Some(FormId(target_1)),
                reported_goal_met_pkg: Some(FormId(pkg)),
                ..Default::default()
            },
        );

        let mut refusals = DestroyedPackageRefusals::new();
        let res = commit_tes4_package_activations_typed(
            &mut game,
            &mut state,
            vec![(FormId(actor), FormId(target_1), FormId(pkg))],
            vec![(FormId(actor), FormId(pkg))],
        );
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].3, PackageActivationOutcome::RefusedDestroyed);
        assert_eq!(state.npcs.get(&FormId(actor)).unwrap().reported_goal_met_pkg, None);
        refusals.record_refused_destroyed(FormId(actor), FormId(pkg), FormId(target_1));

        // 1. Target still destroyed: stays live and suppresses retries.
        refusals.retain_live(&state, &game);
        assert!(refusals.contains(FormId(actor), FormId(pkg), FormId(target_1)));

        // 2. Repair (SetDestroyed 0): invalidated immediately, next activation succeeds once!
        game.extra.entry(FormId(target_1)).or_default().destroyed = false;
        refusals.retain_live(&state, &game);
        assert!(refusals.is_empty(), "SetDestroyed 0 must invalidate refusal immediately");
        let ok = commit_tes4_package_activations_typed(
            &mut game,
            &mut state,
            vec![(FormId(actor), FormId(target_1), FormId(pkg))],
            vec![(FormId(actor), FormId(pkg))],
        );
        assert_eq!(ok[0].3, PackageActivationOutcome::Accepted);
        assert!(game.extra.get(&FormId(actor)).unwrap().package_goal_met);

        // 3. Retargeting to target_2 under SAME (actor, pkg) invalidates target_1 refusal.
        game.extra.entry(FormId(target_1)).or_default().destroyed = true;
        refusals.record_refused_destroyed(FormId(actor), FormId(pkg), FormId(target_1));
        state.npcs.get_mut(&FormId(actor)).unwrap().package_target_ref = Some(FormId(target_2));
        refusals.retain_live(&state, &game);
        assert!(refusals.is_empty(), "retargeting under same (actor, pkg) must invalidate old refusal");

        // 4. Package exit (even with empty queue!) invalidates before reentry.
        state.npcs.get_mut(&FormId(actor)).unwrap().package_target_ref = Some(FormId(target_1));
        refusals.record_refused_destroyed(FormId(actor), FormId(pkg), FormId(target_1));
        state.npcs.get_mut(&FormId(actor)).unwrap().authoritative_package_id = Some(FormId(other_pkg));
        refusals.retain_live(&state, &game);
        assert!(refusals.is_empty(), "package exit must invalidate refusal even with empty queues");
        state.npcs.get_mut(&FormId(actor)).unwrap().authoritative_package_id = Some(FormId(pkg));
        refusals.retain_live(&state, &game);
        assert!(refusals.is_empty(), "reentering same package after exit must stay cleared");
    }

    #[test]
    fn b113_npc_ai_paused_for_motion_stops_restrained_and_unconscious_fighters() {
        assert!(!npc_ai_paused_for_motion(false, false, false, false));
        assert!(npc_ai_paused_for_motion(true, false, false, false));
        assert!(npc_ai_paused_for_motion(false, true, false, false));
        assert!(npc_ai_paused_for_motion(false, false, true, false));
        assert!(npc_ai_paused_for_motion(false, false, false, true));
    }

    #[test]
    fn b113_dead_actors_excluded_from_chatter_speaker_and_listener() {
        let mut npcs = BTreeMap::new();
        for (id, dead, x) in [
            (FormId(0x0009_4001), true, 0.0),
            (FormId(0x0009_4002), false, 40.0),
            (FormId(0x0009_4003), false, 80.0),
        ] {
            npcs.insert(
                id,
                OblivionNpcAiState {
                    form_id: id,
                    cell_id: 0x100,
                    pos: [x, 0.0, 0.0],
                    energy: 50,
                    is_dead: dead,
                    ..Default::default()
                },
            );
        }
        let intents = select_npc_chatter_pairs(&mut npcs, 1.0);
        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].speaker, FormId(0x0009_4002));
        assert_eq!(intents[0].listener, FormId(0x0009_4003));
    }

    #[test]
    fn b114_bound_combat_gear_stripped_on_death_keeping_normal_loot() {
        use fnv_esm::{LoadOrder, Plugin, Schema};
        use fnv_sim::world::{SimConfig, World as SimWorld};
        use fnv_sim::FormStore;

        fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(6 + data.len());
            out.extend_from_slice(sig);
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
            out
        }
        fn rec(sig: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(20 + body.len());
            out.extend_from_slice(sig);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(body);
            out
        }
        fn grup(label: [u8; 4], kind: u32, payload: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(20 + payload.len());
            out.extend_from_slice(b"GRUP");
            out.extend_from_slice(&((20 + payload.len()) as u32).to_le_bytes());
            out.extend_from_slice(&label);
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(payload);
            out
        }

        let actor_base = 0x0009_5101;
        let actor_ref = 0x0009_5201;
        let normal_weap = 0x0009_5301;
        let bound_weap = 0x0009_5302;
        let spell_id = 0x0009_5401;
        let mgef_id = 0x0009_5402;
        let cell_id = 0x0009_5501;

        let mut hedr = [0u8; 12];
        hedr[..4].copy_from_slice(&1.0f32.to_le_bytes());
        let mut bytes = rec(b"TES4", 0, &sub(b"HEDR", &hedr));
        bytes.extend(grup(
            *b"WEAP",
            0,
            &[
                rec(b"WEAP", normal_weap, &sub(b"EDID", b"RealSword\0")),
                rec(b"WEAP", bound_weap, &sub(b"EDID", b"SynthBoundMace\0")),
            ]
            .concat(),
        ));
        bytes.extend(grup(*b"NPC_", 0, &rec(b"NPC_", actor_base, &sub(b"EDID", b"SynthCaster\0"))));
        let achr = rec(
            b"ACHR",
            actor_ref,
            &[sub(b"NAME", &actor_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
        );
        let mut cell = rec(b"CELL", cell_id, &sub(b"EDID", b"BoundCell\0"));
        cell.extend(grup(cell_id.to_le_bytes(), 6, &grup(cell_id.to_le_bytes(), 8, &achr)));
        bytes.extend(grup(*b"CELL", 0, &cell));

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = Schema::load_dir(root.join("schemas/oblivion")).unwrap();
        let plugins = [Plugin::parse(&bytes, "BoundTest.esm".into()).unwrap()];
        let lo = LoadOrder::new(&plugins).unwrap();
        let forms = Box::leak(Box::new(FormStore::build(&lo, &schema)));
        let refs = Box::leak(Box::new(fnv_sim::RefTable::build(&lo, &schema)));
        let mut sim = nvf_play::sim::SimState {
            forms,
            refs,
            world: SimWorld::new(forms, refs, SimConfig::default()),
        };

        let mut magic = fnv_game::oblivion_magic::OblivionMagicData::default();
        magic.bound_items.insert(
            FormId(bound_weap),
            fnv_game::oblivion_magic::BoundItemDef {
                form_id: FormId(bound_weap),
                edid: "SynthBoundMace".into(),
                name: "Synth Bound Mace".into(),
                is_weapon: true,
                model_paths: Vec::new(),
            },
        );
        magic.magic_effects_by_sig.insert(*b"BW01", FormId(mgef_id));
        magic.magic_effects.insert(
            FormId(mgef_id),
            fnv_game::oblivion_magic::OblivionMagicEffectDef {
                form_id: FormId(mgef_id),
                edid: "SynthBoundEff".into(),
                sig: *b"BW01",
                name: "Synth Bound".into(),
                description: String::new(),
                model_path: String::new(),
                icon_path: String::new(),
                flags: 0,
                base_cost: 0.0,
                associated_item: FormId(bound_weap),
                school: fnv_game::oblivion_magic::MagicSchool::Conjuration,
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
                ce_enchant_factor: 0.0,
                ce_barter_factor: 0.0,
            },
        );
        magic.spells.insert(
            FormId(spell_id),
            fnv_game::oblivion_magic::SpellDef {
                form_id: FormId(spell_id),
                edid: "SynthBoundSpell".into(),
                name: "Synth Bound Spell".into(),
                spell_type: fnv_game::oblivion_magic::SpellType::Spell,
                cost: 10,
                mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
                flags: 0,
                effects: vec![fnv_game::oblivion_magic::EffectItemDef {
                    effect_sig: *b"BW01",
                    magnitude: 0,
                    area: 0,
                    duration: 60,
                    delivery: fnv_game::oblivion_magic::CastDelivery::OnSelf,
                    actor_value: 0,
                }],
            },
        );

        sim.world.add_item(FormId(actor_ref), FormId(normal_weap), 1).unwrap();
        let added = equip_npc_bound_combat_gear_tracked(
            FormId(actor_ref),
            &[FormId(spell_id)],
            &[],
            &magic,
            &mut sim,
        );
        assert_eq!(added, vec![FormId(bound_weap)]);
        assert_eq!(sim.world.item_count(FormId(actor_ref), FormId(bound_weap)).unwrap(), 1);
        assert_eq!(sim.world.item_count(FormId(actor_ref), FormId(normal_weap)).unwrap(), 1);

        let removed = strip_npc_bound_combat_gear(FormId(actor_ref), &added, &mut sim);
        assert_eq!(removed, 1);
        assert_eq!(
            sim.world.item_count(FormId(actor_ref), FormId(bound_weap)).unwrap(),
            0,
            "conjured bound item must be stripped on death"
        );
        assert_eq!(
            sim.world.item_count(FormId(actor_ref), FormId(normal_weap)).unwrap(),
            1,
            "ordinary non-bound lootable item must remain in corpse inventory"
        );
    }

    #[test]
    fn moderate_aggression_unlinked_creature_engages_while_neutral_link_stays_neutral() {
        let cell = 0x7000_0090;
        let mut creature = OblivionNpcAiState {
            form_id: FormId(0x7000_9001),
            cell_id: cell,
            pos: [120.0, 0.0, 0.0],
            aggression: 65,
            confidence: 100,
            hp_ratio: 1.0,
            is_creature: true,
            ..Default::default()
        };
        assert_eq!(
            evaluate_npc_combat_disposition(&creature, &[], &BTreeMap::new(), 0),
            OblivionCombatDisposition::Hostile,
            "AIDT aggression > 50 with no neutral/friendly link must engage on sight (B119)"
        );

        let f_a = FormId(0x0001_0001);
        let f_b = FormId(0x0001_0002);
        creature.factions = vec![(f_a, 0)];
        let links = BTreeMap::from([((f_a, f_b), 0)]);
        assert_eq!(
            evaluate_npc_combat_disposition(&creature, &[(f_b, 0)], &links, 0),
            OblivionCombatDisposition::Neutral,
            "explicit neutral faction link must still prevent aggro"
        );
    }

    #[test]
    fn backing_out_mid_windup_commits_swing_and_whiffs_with_recovery_cooldown() {
        let cell = 0x7000_0091;
        let id = FormId(0x7000_9101);
        let mut state = OblivionAiSystemState {
            player_cell_id: cell,
            player_pos: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        state.npcs.insert(
            id,
            OblivionNpcAiState {
                form_id: id,
                cell_id: cell,
                pos: [64.0, 0.0, 0.0],
                aggression: 95,
                confidence: 100,
                hp_ratio: 1.0,
                is_creature: true,
                attack_damage: 10.0,
                ..Default::default()
            },
        );

        step_oblivion_ai_state(&mut state, 0.0);
        let out0 = consume_pending_ai_outputs(&mut state);
        assert_eq!(out0.melee_windups.len(), 1);
        assert!(state.npcs[&id].attack_windup_active);

        // Player backs just outside melee reach while creature is mid-windup.
        state.player_pos = [-(HOSTILE_MELEE_STRIKE_RANGE + 40.0), 0.0, 0.0];
        step_oblivion_ai_state(&mut state, 0.25);
        assert!(
            state.npcs[&id].attack_windup_active,
            "creature must commit through wind-up instead of canceling (B120)"
        );

        // Wind-up completes while player is out of reach: clean whiff + recovery cooldown!
        step_oblivion_ai_state(&mut state, CREATURE_ATTACK_WINDUP_SECS);
        let out_whiff = consume_pending_ai_outputs(&mut state);
        assert!(out_whiff.melee_attacks.is_empty(), "whiffed swing must deal no hit");
        assert!(!state.npcs[&id].attack_windup_active);
        assert!(
            state.npcs[&id].combat_attack_cooldown > 0.0,
            "whiffed swing must still pay recovery cooldown"
        );
    }
}

#[cfg(test)]
mod t330_tests {
    use super::*;

    #[test]
    fn t14_restored_actors_wait_for_profiles() {
        use crate::oblivion_ai_save::{AiPayload, AiPersistence, NpcProgress};
        let mut state = OblivionAiSystemState::default();
        state.restore_payload(AiPayload {
            npcs: [71, 92].into_iter().map(|id| NpcProgress { id, ..Default::default() }).collect(),
            ..Default::default()
        });
        assert!(select_npc_chatter_pairs(&mut state.npcs, 0.1).is_empty());
    }

    #[test]
    fn t330_creatures_cannot_speak_or_listen() {
        for creature in [1, 2] {
            let mut actors = BTreeMap::new();
            for i in 1..=2 {
                actors.insert(FormId(i), OblivionNpcAiState {
                    form_id: FormId(i), cell_id: 7, is_creature: i == creature, ..Default::default()
                });
            }
            assert!(select_npc_chatter_pairs(&mut actors, 0.1).is_empty());
            actors.get_mut(&FormId(creature)).unwrap().is_creature = false;
            assert_eq!(select_npc_chatter_pairs(&mut actors, 0.1).len(), 1);
        }
    }

    #[test]
    fn t330_creature_closes_to_nonplayer_melee_range() {
        for creature in [true, false] {
            let mut state = OblivionAiSystemState::default();
            let (actor, target) = (FormId(77), FormId(88));
            for (id, x, is_creature) in [(actor, 0., true), (target, 480., creature)] {
                state.npcs.insert(id, OblivionNpcAiState {
                    form_id: id, cell_id: 7, pos: [x, 0., 0.], is_creature,
                    confidence: 100, aggression: 0, ..Default::default()
                });
            }
            state.melee_pursuit.insert(actor, (target, 80.));
            for _ in 0..180 {
                step_scripted_ai(&mut state, 1. / 60., |id| (id == target, false));
                assert!(state.pending_melee_attacks.is_empty());
            }
            let gap = state.npcs[&target].pos[0] - state.npcs[&actor].pos[0];
            assert!((70.0..=80.0).contains(&gap), "gap {gap}");
        }
    }
}

#[cfg(test)]
pub(crate) mod b192_tests;

#[cfg(test)]
pub(crate) mod portal_pose_tests;

#[cfg(test)]
mod t98_perf_sweep2_tests {
    use super::*;
    use crate::oblivion_ai_save::AiPersistence;

    fn make_synthetic_tes4_game(
        cell_id: u32,
        actor: u32,
        pkg_old: u32,
        pkg_new: u32,
        door_ids: &[u32],
    ) -> (
        Vec<u8>,
        fnv_esm::Schema,
        fnv_script::FunctionTable,
        serde_json::Value,
    ) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = fnv_esm::Schema::load_dir(root.join("schemas/oblivion")).unwrap();
        let table = fnv_script::FunctionTable::builtin().unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();

        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = Vec::with_capacity(6 + data.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(data.len() as u16).to_le_bytes());
            v.extend_from_slice(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(&id.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let grup = |label: [u8; 4], gtype: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(b"GRUP");
            v.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            v.extend_from_slice(&label);
            v.extend_from_slice(&gtype.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let mut hed = Vec::new();
        hed.extend_from_slice(&0.8f32.to_le_bytes());
        hed.extend_from_slice(&10u32.to_le_bytes());
        hed.extend_from_slice(&0x9000u32.to_le_bytes());
        let mut bytes = rec(b"TES4", 0, &sub(b"HEDR", &hed));
        let actor_base = 0x1001u32;
        let door_base = 0x1002u32;
        let mut pkdt = [0u8; 8];
        pkdt[0..4].copy_from_slice(&fnv_game::package::flags::MUST_REACH_LOCATION.to_le_bytes());
        pkdt[4] = 6; // Travel
        let packs = [
            rec(b"PACK", pkg_old, &[sub(b"EDID", b"SynthOldTravel\0"), sub(b"PKDT", &pkdt)].concat()),
            rec(b"PACK", pkg_new, &[sub(b"EDID", b"SynthNewTravel\0"), sub(b"PKDT", &pkdt)].concat()),
        ]
        .concat();
        bytes.extend(grup(*b"PACK", 0, &packs));
        bytes.extend(grup(*b"DOOR", 0, &rec(b"DOOR", door_base, &sub(b"EDID", b"SynthLocalDoor\0"))));
        bytes.extend(grup(*b"NPC_", 0, &rec(b"NPC_", actor_base, &sub(b"EDID", b"SynthPatrolNpc\0"))));
        let mut refs_payload = rec(
            b"ACHR",
            actor,
            &[sub(b"NAME", &actor_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
        );
        for &d in door_ids {
            refs_payload.extend(rec(
                b"REFR",
                d,
                &[sub(b"NAME", &door_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            ));
        }
        let mut cell = rec(b"CELL", cell_id, &sub(b"EDID", b"SynthCell\0"));
        cell.extend(grup(cell_id.to_le_bytes(), 6, &grup(cell_id.to_le_bytes(), 8, &refs_payload)));
        bytes.extend(grup(*b"CELL", 0, &cell));
        (bytes, schema, table, functions)
    }

    #[test]
    fn t98_stale_package_completion_never_loops_at_40hz() {
        let (cell_id, actor, pkg_old, pkg_new) = (0x2001, 0x3001, 0x4001, 0x4002);
        let (bytes, schema, table, functions) =
            make_synthetic_tes4_game(cell_id, actor, pkg_old, pkg_new, &[]);
        let plugins = [fnv_esm::Plugin::parse(&bytes, "T98Stale.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let data = fnv_game::GameData::build(&lo, &schema, table, &functions, &refs);
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(
            &data,
            fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default()),
            fnv_game::GameConfig::default(),
        );
        game.new_game();

        // Game has already advanced the NPC to `pkg_new` (`package_goal_met = false`),
        // while `state.npcs` still holds stale `authoritative_package_id = Some(pkg_old)`
        // parked right on top of `pkg_old`'s destination.
        {
            let e = game.extra.entry(FormId(actor)).or_default();
            e.current_package = Some(FormId(pkg_new));
            e.package_goal_met = false;
        }
        let mut state = OblivionAiSystemState {
            player_cell_id: cell_id,
            player_space: Some(fnv_nav::Space::Interior(cell_id)),
            ..Default::default()
        };
        state.npcs.insert(
            FormId(actor),
            OblivionNpcAiState {
                form_id: FormId(actor),
                cell_id,
                space: Some(fnv_nav::Space::Interior(cell_id)),
                pos: [100.0, 100.0, 0.0],
                has_authored_packages: true,
                authoritative_package_id: Some(FormId(pkg_old)),
                current_package: Some(OblivionPackageType::Travel),
                package_target_cell: Some(cell_id),
                package_target_pos: Some([100.0, 100.0, 0.0]),
                ..Default::default()
            },
        );

        let mut total_emitted = 0usize;
        for _ in 0..100 {
            step_scripted_ai(&mut state, 1.0 / 40.0, |_| (false, false));
            let consumed = consume_pending_ai_outputs(&mut state);
            total_emitted += consumed.completed_packages.len();
            let _ = commit_tes4_package_activations_typed(
                &mut game,
                &mut state,
                consumed.package_activations,
                consumed.completed_packages,
            );
        }
        assert!(
            total_emitted <= 1,
            "stale authoritative package must clear on first rejection instead of spinning 40 Hz (emitted {total_emitted})"
        );
        assert_eq!(state.npcs[&FormId(actor)].authoritative_package_id, None);
        assert!(!game.extra[&FormId(actor)].package_goal_met);
    }

    #[test]
    fn t98_park_unspawned_npcs_preserves_save_midnight_and_escorts() {
        let active_space = fnv_nav::Space::World(0x3C);
        let other_space = fnv_nav::Space::Interior(0x999);
        let (off_id, in_id, escort_id) = (FormId(0x5001), FormId(0x5002), FormId(0x5003));
        let mut state = OblivionAiSystemState {
            completed_daily_day: Some(10),
            ..Default::default()
        };
        state.npcs.insert(
            off_id,
            OblivionNpcAiState {
                form_id: off_id,
                cell_id: 0x999,
                space: Some(other_space),
                pos: [12.0, 34.0, 56.0],
                completed_daily_packages: BTreeSet::from([FormId(0x7001)]),
                packages_completed: 3,
                unconscious_timer: 4.5,
                provoked: true,
                ..Default::default()
            },
        );
        state.npcs.insert(
            in_id,
            OblivionNpcAiState {
                form_id: in_id,
                cell_id: 0x3C,
                space: Some(active_space),
                ..Default::default()
            },
        );
        state.npcs.insert(
            escort_id,
            OblivionNpcAiState {
                form_id: escort_id,
                cell_id: 0x999,
                space: Some(other_space),
                current_package: Some(OblivionPackageType::Escort),
                escort_target: Some(FormId::PLAYER_REF),
                ..Default::default()
            },
        );

        let spawned = BTreeSet::new();
        // Tick 1: off-space non-escort parks immediately; in-space gets 4-tick grace; player escort stays live.
        assert_eq!(state.park_unspawned_npcs(&spawned, active_space), 1);
        assert!(!state.npcs.contains_key(&off_id));
        assert!(state.dormant_npcs.contains_key(&off_id));
        assert!(state.npcs.contains_key(&in_id));
        assert!(state.npcs.contains_key(&escort_id));

        // Ticks 2–3: in-space unspawned NPC still within grace window.
        assert_eq!(state.park_unspawned_npcs(&spawned, active_space), 0);
        assert_eq!(state.park_unspawned_npcs(&spawned, active_space), 0);
        assert!(state.npcs.contains_key(&in_id));

        // Tick 4: in-space unspawned NPC parks; player escort remains active!
        assert_eq!(state.park_unspawned_npcs(&spawned, active_space), 1);
        assert!(!state.npcs.contains_key(&in_id));
        assert!(state.dormant_npcs.contains_key(&in_id));
        assert!(state.npcs.contains_key(&escort_id));

        // Save payload includes BOTH live and dormant NPCs cleanly.
        let payload = state.save_payload();
        let saved_ids: BTreeSet<u32> = payload.npcs.iter().map(|n| n.id).collect();
        assert!(saved_ids.contains(&off_id.0));
        assert!(saved_ids.contains(&in_id.0));
        assert!(saved_ids.contains(&escort_id.0));

        // Midnight rollover clears completed_daily_packages inside dormant_npcs too.
        assert!(state.sync_calendar_day(11));
        assert!(state.dormant_npcs[&off_id].completed.is_empty());

        // Re-spawning hydrates persistent progress cleanly.
        let hydrated = state.hydrate_or_insert_npc(off_id, || OblivionNpcAiState {
            form_id: off_id,
            ..Default::default()
        });
        assert!(hydrated.provoked);
        assert_eq!(hydrated.packages_completed, 3);
        assert_eq!(hydrated.unconscious_timer, 4.5);
        assert!(hydrated.completed_daily_packages.is_empty());
        assert!(!state.dormant_npcs.contains_key(&off_id));
    }

    #[test]
    fn t98_compute_follower_maps_matches_is_transitive_follower_of() {
        let space_a = Some(fnv_nav::Space::World(0x3C));
        let space_b = Some(fnv_nav::Space::Interior(0x77));
        let mut npcs = BTreeMap::new();
        let ids = [FormId(1), FormId(2), FormId(3), FormId(4), FormId(5), FormId(6)];
        // 1 -> 2 -> 3 in space_a; 4 -> 3 in space_b (cross-space break); 5 -> 6 -> 5 (cycle).
        npcs.insert(ids[0], OblivionNpcAiState { form_id: ids[0], space: space_a, cell_id: 1, current_package: Some(OblivionPackageType::Follow), escort_target: Some(ids[1]), ..Default::default() });
        npcs.insert(ids[1], OblivionNpcAiState { form_id: ids[1], space: space_a, cell_id: 1, current_package: Some(OblivionPackageType::Escort), escort_target: Some(ids[2]), ..Default::default() });
        npcs.insert(ids[2], OblivionNpcAiState { form_id: ids[2], space: space_a, cell_id: 1, current_package: Some(OblivionPackageType::Travel), ..Default::default() });
        npcs.insert(ids[3], OblivionNpcAiState { form_id: ids[3], space: space_b, cell_id: 2, current_package: Some(OblivionPackageType::Follow), escort_target: Some(ids[2]), ..Default::default() });
        npcs.insert(ids[4], OblivionNpcAiState { form_id: ids[4], space: space_a, cell_id: 1, current_package: Some(OblivionPackageType::Accompany), escort_target: Some(ids[5]), ..Default::default() });
        npcs.insert(ids[5], OblivionNpcAiState { form_id: ids[5], space: space_a, cell_id: 1, current_package: Some(OblivionPackageType::Follow), escort_target: Some(ids[4]), ..Default::default() });

        let (cand_to_leaders, leader_to_followers) = compute_follower_maps(&npcs);
        for &a in &ids {
            for &b in &ids {
                let expected = is_transitive_follower_of(&npcs, a, b);
                let got_c = cand_to_leaders.get(&a).is_some_and(|v| v.contains(&b));
                let got_l = leader_to_followers.get(&b).is_some_and(|v| v.contains(&a));
                assert_eq!(got_c, expected, "cand_to_leaders mismatch for ({a}, {b})");
                assert_eq!(got_l, expected, "leader_to_followers mismatch for ({a}, {b})");
            }
        }
    }

    #[test]
    fn t98_cached_actor_door_frame_matches_uncached_and_benchmarks_speedup() {
        let (cell_id, actor, pkg_old, pkg_new) = (0x2001, 0x3001, 0x4001, 0x4002);
        let doors = [0x6001u32, 0x6002, 0x6003];
        let (bytes, schema, table, functions) =
            make_synthetic_tes4_game(cell_id, actor, pkg_old, pkg_new, &doors);
        let plugins = [fnv_esm::Plugin::parse(&bytes, "T98Doors.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let data = fnv_game::GameData::build(&lo, &schema, table, &functions, &refs);
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(
            &data,
            fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default()),
            fnv_game::GameConfig::default(),
        );
        game.new_game();

        let mut phys = nvf_play::phys::PhysState::default();
        // Populate 4,000 non-door static refs + 3 local doors to simulate exterior `10540 shapes`.
        for i in 0..4_000u32 {
            phys.ref_cell.insert(0x8000_0000 + i, nvf_play::phys::cells::PhysCell::Interior(cell_id));
        }
        phys.ref_cell.insert(doors[0], nvf_play::phys::cells::PhysCell::Interior(cell_id));
        phys.ref_cell.insert(doors[1], nvf_play::phys::cells::PhysCell::Interior(cell_id));

        let mut state = OblivionAiSystemState::default();
        let space = fnv_nav::Space::Interior(cell_id);
        let idx = state.ensure_portal_index(&game, 1);

        // Verify exact parity before adding door 3.
        let uncached = ActorDoorFrame::new(&game, &mut phys, space);
        let (u_local, u_clear) = uncached.local_doors(FormId(actor), &BTreeSet::new());
        let cached_list = state.ensure_local_door_candidates(&game, &phys, 1).to_vec();
        let floor_cache = state.take_portal_floor_cache(space, &phys);
        let cached = ActorDoorFrame::new_with_caches(&game, &mut phys, space, idx.clone(), &cached_list, floor_cache);
        assert_eq!(cached.closed_local_doors(FormId(actor), &BTreeSet::new()), u_local);
        assert_eq!(cached.swinging_doors(), u_clear.as_slice());
        state.restore_portal_floor_cache(cached.into_portal_floor_cache());

        // Adding a new door into `phys.ref_cell` must invalidate cache immediately!
        phys.ref_cell.insert(doors[2], nvf_play::phys::cells::PhysCell::Interior(cell_id));
        let cached_list_after = state.ensure_local_door_candidates(&game, &phys, 1).to_vec();
        assert_eq!(cached_list_after, vec![doors[0], doors[1], doors[2]]);

        // Benchmark 200 frames uncached vs cached.
        let mut uncached_us = Vec::with_capacity(200);
        for _ in 0..200 {
            let t0 = std::time::Instant::now();
            let f = ActorDoorFrame::new(&game, &mut phys, space);
            std::hint::black_box(f.local_doors(FormId(actor), &BTreeSet::new()));
            uncached_us.push(t0.elapsed().as_secs_f64() * 1e6);
        }
        let mut cached_us = Vec::with_capacity(200);
        for _ in 0..200 {
            let t0 = std::time::Instant::now();
            let cl = state.ensure_local_door_candidates(&game, &phys, 1).to_vec();
            let fc = state.take_portal_floor_cache(space, &phys);
            let f = ActorDoorFrame::new_with_caches(&game, &mut phys, space, idx.clone(), &cl, fc);
            std::hint::black_box(f.closed_local_doors(FormId(actor), &BTreeSet::new()));
            state.restore_portal_floor_cache(f.into_portal_floor_cache());
            cached_us.push(t0.elapsed().as_secs_f64() * 1e6);
        }
        uncached_us.sort_by(f64::total_cmp);
        cached_us.sort_by(f64::total_cmp);
        let stats = |v: &[f64]| {
            let avg = v.iter().sum::<f64>() / v.len() as f64;
            let p50 = v[v.len() / 2];
            let p99 = v[(v.len() * 99) / 100];
            let max = *v.last().unwrap();
            (avg, p50, p99, max)
        };
        let (u_avg, u_p50, u_p99, u_max) = stats(&uncached_us);
        let (c_avg, c_p50, c_p99, c_max) = stats(&cached_us);
        eprintln!(
            "T98_BENCH ActorDoorFrame(4000 refs): uncached avg={u_avg:.1}us p50={u_p50:.1}us p99={u_p99:.1}us max={u_max:.1}us | cached avg={c_avg:.1}us p50={c_p50:.1}us p99={c_p99:.1}us max={c_max:.1}us | speedup={:.1}x",
            u_avg / c_avg.max(0.01)
        );
        assert!(c_avg < u_avg, "cached ActorDoorFrame must be faster than full ref_cell scan");
    }

    #[test]
    fn t98_stationary_ground_stamp_invalidates_on_floor_removal() {
        let mut phys = nvf_play::phys::PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            fnv_phys::PhysParams::default(),
        ));
        // Upper floor at z=120 and lower floor at z=0.
        assert!(phys.world.add_static_box(1, [0.0, 0.0, -8.0], [200.0, 200.0, 8.0]));
        assert!(phys.world.add_static_box(2, [0.0, 0.0, 112.0], [200.0, 200.0, 8.0]));
        phys.world.update_queries();
        phys.refs_built = 1;

        let mut npc = OblivionNpcAiState {
            form_id: FormId(0x9850),
            cell_id: 0x100,
            space: Some(fnv_nav::Space::Interior(0x100)),
            pos: [0.0, 0.0, 120.0],
            ..Default::default()
        };
        let prev = npc.pos;
        let _ = apply_npc_live_steering_with_doors(
            crate::nav::OblivionNavMode::Hybrid,
            &mut npc,
            prev,
            1.0 / 60.0,
            &mut phys,
            &[],
            &[],
            &[],
            DEFAULT_AUTO_DOOR_ACTIVATE_DISTANCE,
            None,
            fnv_nav::Space::Interior(0x100),
            &[],
        );
        assert!(npc.grounded_stamp.is_some(), "grounded stationary actor must cache ground stamp");
        assert!(!npc.airborne_recovery_active);

        // Remove upper floor collider WITHOUT touching `refs_built`: automatic `collision_rev()`
        // must invalidate the ground stamp immediately!
        assert!(phys.world.remove_ref(2));
        phys.world.update_queries();
        let _ = apply_npc_live_steering_with_doors(
            crate::nav::OblivionNavMode::Hybrid,
            &mut npc,
            prev,
            1.0 / 60.0,
            &mut phys,
            &[],
            &[],
            &[],
            DEFAULT_AUTO_DOOR_ACTIVATE_DISTANCE,
            None,
            fnv_nav::Space::Interior(0x100),
            &[],
        );
        assert!(npc.airborne_recovery_active, "removing floor must invalidate ground stamp and descend");
        assert!(npc.pos[2] < 120.0);
        assert!(npc.grounded_stamp.is_none());
    }

    #[test]
    fn t98_c2_h3_live_followers_and_nested_chain_wake_before_parking() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = fnv_esm::Schema::load_dir(root.join("schemas/oblivion")).unwrap();
        let table = fnv_script::FunctionTable::builtin().unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = Vec::with_capacity(6 + data.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(data.len() as u16).to_le_bytes());
            v.extend_from_slice(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(&id.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let grup = |label: [u8; 4], gtype: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(b"GRUP");
            v.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            v.extend_from_slice(&label);
            v.extend_from_slice(&gtype.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let mut hed = Vec::new();
        hed.extend_from_slice(&0.8f32.to_le_bytes());
        hed.extend_from_slice(&10u32.to_le_bytes());
        hed.extend_from_slice(&0x9000u32.to_le_bytes());
        let mut bytes = rec(b"TES4", 0, &sub(b"HEDR", &hed));
        let base = 0x1001u32;
        let cell_other = 0x0501u32;
        let cell_active = 0x0502u32;
        let actor_a = 0x2001u32;
        let actor_b = 0x2002u32;
        let pkg_follow_player = 0x3001u32;
        let pkg_follow_a = 0x3002u32;

        let make_follow_pack = |pid: u32, edid: &[u8], target: u32| {
            let mut pkdt = [0u8; 8];
            pkdt[4] = 1; // Follow (TES4 PKDT: 0=Find, 1=Follow, 2=Escort, 3=Eat, ...)
            let mut ptdt = [0u8; 12];
            ptdt[0..4].copy_from_slice(&0u32.to_le_bytes()); // TargetKind::Reference
            ptdt[4..8].copy_from_slice(&target.to_le_bytes());
            rec(
                b"PACK",
                pid,
                &[sub(b"EDID", edid), sub(b"PKDT", &pkdt), sub(b"PTDT", &ptdt)].concat(),
            )
        };
        bytes.extend(grup(
            *b"PACK",
            0,
            &[
                make_follow_pack(pkg_follow_player, b"SynthFollowPC\0", FormId::PLAYER_REF.0),
                make_follow_pack(pkg_follow_a, b"SynthFollowA\0", actor_a),
            ]
            .concat(),
        ));
        bytes.extend(grup(*b"NPC_", 0, &rec(b"NPC_", base, &sub(b"EDID", b"SynthFollower\0"))));
        let refs_payload = [
            rec(
                b"ACHR",
                actor_a,
                &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            ),
            rec(
                b"ACHR",
                actor_b,
                &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            ),
        ]
        .concat();
        let mut c1 = rec(b"CELL", cell_other, &sub(b"EDID", b"SynthOtherCell\0"));
        c1.extend(grup(cell_other.to_le_bytes(), 6, &grup(cell_other.to_le_bytes(), 8, &refs_payload)));
        let c2 = rec(b"CELL", cell_active, &sub(b"EDID", b"SynthActiveCell\0"));
        bytes.extend(grup(*b"CELL", 0, &[c1, c2].concat()));

        let plugins = [fnv_esm::Plugin::parse(&bytes, "H3Follow.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
        let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());

        // Actor A is already dormant in `dormant_npcs`; Actor B is active off-space with old Travel
        // package and 3 missing rig ticks. Script now assigns `Follow(PLAYER_REF)` to A and `Follow(A)` to B.
        game.extra.entry(FormId(actor_a)).or_default().current_package =
            Some(FormId(pkg_follow_player));
        game.extra.entry(FormId(actor_b)).or_default().current_package =
            Some(FormId(pkg_follow_a));

        let mut state = OblivionAiSystemState::default();
        state.player_cell_id = cell_active;
        state.player_space = Some(fnv_nav::Space::Interior(cell_active));
        state.dormant_npcs.insert(
            FormId(actor_a),
            crate::oblivion_ai_save::NpcProgress {
                id: actor_a,
                pos: [10.0, 20.0, 0.0],
                completed: vec![FormId(0x9901)],
                count: 5,
                unconscious: 0.0,
                chatter: 1.5,
                provoked: true,
            },
        );
        state.npcs.insert(
            FormId(actor_b),
            OblivionNpcAiState {
                form_id: FormId(actor_b),
                cell_id: cell_other,
                space: Some(fnv_nav::Space::Interior(cell_other)),
                current_package: Some(OblivionPackageType::Travel),
                missing_rig_ticks: 3,
                ..Default::default()
            },
        );

        // No rigs are spawned in `active_space`!
        let spawned = BTreeSet::new();
        let live_followers = OblivionAiSystemState::live_active_follower_ids(&game, &spawned);
        assert!(live_followers.contains(&FormId(actor_a)), "dormant new follower A must be detected");
        assert!(live_followers.contains(&FormId(actor_b)), "nested follower B must be detected");

        // Wake & reconcile BEFORE parking (matching `oblivion_ai.rs` host order).
        for fid in live_followers {
            state.hydrate_or_insert_npc(fid, || OblivionNpcAiState {
                form_id: fid,
                cell_id: cell_other,
                space: Some(fnv_nav::Space::Interior(cell_other)),
                ..Default::default()
            });
        }
        for (&fid, npc) in &mut state.npcs {
            if let Some(pid) = game.extra.get(&fid).and_then(|e| e.current_package) {
                let def = game.package_def(&pid).unwrap();
                let target = game.package_target(fid, def);
                apply_authoritative_game_sync(
                    npc,
                    Some(pid),
                    map_package_type(def.ty),
                    target,
                    None,
                    None,
                    None,
                );
                sync_reported_goal_met(npc, Some(pid), false);
            }
        }
        derive_npc_package_state(&game, &mut state);
        let parked = state.park_unspawned_npcs(&spawned, fnv_nav::Space::Interior(cell_active));
        assert_eq!(parked, 0, "newly assigned follower A and nested follower B must NOT be parked");
        assert!(state.dormant_npcs.is_empty());
        assert!(state.npcs[&FormId(actor_a)].completed_daily_packages.contains(&FormId(0x9901)));
        assert_eq!(state.npcs[&FormId(actor_a)].packages_completed, 5);
        assert!(state.npcs[&FormId(actor_a)].provoked);

        // Stepping AI stages cross-door escort transition for A toward player's cell without respawning rigs!
        step_oblivion_ai_state(&mut state, 1.0 / 60.0);
        assert!(
            state
                .pending_escort_transitions
                .iter()
                .any(|&(id, from, to)| id == FormId(actor_a) && from == cell_other && to == cell_active),
            "woken off-space follower A must stage cross-door escort transition: {:?}",
            state.pending_escort_transitions
        );
    }

    #[test]
    fn t98_c2_h4_newly_evaluated_escort_honors_leash_on_first_step() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = fnv_esm::Schema::load_dir(root.join("schemas/oblivion")).unwrap();
        let table = fnv_script::FunctionTable::builtin().unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = Vec::with_capacity(6 + data.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(data.len() as u16).to_le_bytes());
            v.extend_from_slice(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(&id.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let grup = |label: [u8; 4], gtype: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(b"GRUP");
            v.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            v.extend_from_slice(&label);
            v.extend_from_slice(&gtype.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let mut hed = Vec::new();
        hed.extend_from_slice(&0.8f32.to_le_bytes());
        hed.extend_from_slice(&10u32.to_le_bytes());
        hed.extend_from_slice(&0x9000u32.to_le_bytes());
        let mut bytes = rec(b"TES4", 0, &sub(b"HEDR", &hed));

        let cell_a = 0x0601u32;
        let cell_b = 0x0602u32;
        let guide_base = 0x1010u32;
        let comp_base = 0x1011u32;
        let marker_base = 0x1012u32;
        let guide_ref = 0x2010u32;
        let comp_ref = 0x2011u32;
        let dest_marker = 0x2012u32;
        let escort_pkg = 0x3010u32;

        // Escort package (ty=2): PLDT NearReference(dest_marker, radius=64), PTDT Reference(comp_ref, dist=200).
        let mut pkdt = [0u8; 8];
        pkdt[4] = 2; // Escort
        let mut pldt = [0u8; 12];
        pldt[0..4].copy_from_slice(&0u32.to_le_bytes()); // NearReference
        pldt[4..8].copy_from_slice(&dest_marker.to_le_bytes());
        pldt[8..12].copy_from_slice(&64i32.to_le_bytes());
        let mut ptdt = [0u8; 12];
        ptdt[0..4].copy_from_slice(&0u32.to_le_bytes()); // Reference
        ptdt[4..8].copy_from_slice(&comp_ref.to_le_bytes());
        ptdt[8..12].copy_from_slice(&200i32.to_le_bytes());
        bytes.extend(grup(
            *b"PACK",
            0,
            &rec(
                b"PACK",
                escort_pkg,
                &[
                    sub(b"EDID", b"SynthEscortPkg\0"),
                    sub(b"PKDT", &pkdt),
                    sub(b"PLDT", &pldt),
                    sub(b"PTDT", &ptdt),
                ]
                .concat(),
            ),
        ));
        bytes.extend(grup(*b"STAT", 0, &rec(b"STAT", marker_base, &sub(b"EDID", b"SynthMarker\0"))));
        bytes.extend(grup(
            *b"NPC_",
            0,
            &[
                rec(
                    b"NPC_",
                    guide_base,
                    &[sub(b"EDID", b"SynthGuide\0"), sub(b"PKID", &escort_pkg.to_le_bytes())].concat(),
                ),
                rec(b"NPC_", comp_base, &sub(b"EDID", b"SynthCompanion\0")),
            ]
            .concat(),
        ));
        let mut dest_data = [0u8; 24];
        dest_data[0..4].copy_from_slice(&1000.0f32.to_le_bytes());
        let refs_a = [
            rec(
                b"ACHR",
                guide_ref,
                &[sub(b"NAME", &guide_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            ),
            rec(
                b"REFR",
                dest_marker,
                &[sub(b"NAME", &marker_base.to_le_bytes()), sub(b"DATA", &dest_data)].concat(),
            ),
        ]
        .concat();
        let refs_b = rec(
            b"ACHR",
            comp_ref,
            &[sub(b"NAME", &comp_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
        );
        let mut ca = rec(b"CELL", cell_a, &sub(b"EDID", b"SynthEscortCellA\0"));
        ca.extend(grup(cell_a.to_le_bytes(), 6, &grup(cell_a.to_le_bytes(), 8, &refs_a)));
        let mut cb = rec(b"CELL", cell_b, &sub(b"EDID", b"SynthEscortCellB\0"));
        cb.extend(grup(cell_b.to_le_bytes(), 6, &grup(cell_b.to_le_bytes(), 8, &refs_b)));
        bytes.extend(grup(*b"CELL", 0, &[ca, cb].concat()));

        let plugins = [fnv_esm::Plugin::parse(&bytes, "H4Escort.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
        let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
        game.loaded_cells.insert(FormId(cell_a));
        game.loaded_cells.insert(FormId(cell_b));

        // Guide is newly enabled (authoritative_package_id = None); companion is in DIFFERENT cell B!
        let mut state = OblivionAiSystemState::default();
        state.player_cell_id = cell_a;
        state.player_space = Some(fnv_nav::Space::Interior(cell_a));
        state.npcs.insert(
            FormId(guide_ref),
            OblivionNpcAiState {
                form_id: FormId(guide_ref),
                cell_id: cell_a,
                space: Some(fnv_nav::Space::Interior(cell_a)),
                pos: [0.0, 0.0, 0.0],
                ..Default::default()
            },
        );
        state.npcs.insert(
            FormId(comp_ref),
            OblivionNpcAiState {
                form_id: FormId(comp_ref),
                cell_id: cell_b,
                space: Some(fnv_nav::Space::Interior(cell_b)),
                pos: [0.0, 0.0, 0.0],
                ..Default::default()
            },
        );

        // 1. sync_actor_packages evaluates the newly enabled guide's Escort package.
        sync_actor_packages(&mut game, &mut state);
        assert_eq!(
            game.extra.get(&FormId(guide_ref)).and_then(|e| e.current_package),
            Some(FormId(escort_pkg)),
            "sync_actor_packages must evaluate newly enabled actor's Escort package"
        );
        // 2. Host reconciles authoritative package ID (which clears escort_limits), then derives
        //    package-dependent state BEFORE movement runs!
        {
            let npc = state.npcs.get_mut(&FormId(guide_ref)).unwrap();
            apply_authoritative_game_sync(
                npc,
                Some(FormId(escort_pkg)),
                Some(OblivionPackageType::Escort),
                Some(FormId(comp_ref)),
                Some(cell_a),
                Some([1000.0, 0.0, 0.0]),
                None,
            );
            sync_reported_goal_met(npc, Some(FormId(escort_pkg)), false);
        }
        derive_npc_package_state(&game, &mut state);
        assert!(
            state.npcs[&FormId(guide_ref)].escort_limits.is_some(),
            "derive_npc_package_state must populate escort_limits before the first movement tick"
        );

        // 3. First movement step: guide must wait for distant companion in cell B instead of
        //    taking the companion-follow branch and staging a premature cross-space proposal!
        step_oblivion_ai_state(&mut state, 1.0 / 60.0);
        assert!(
            state.pending_escort_transitions.is_empty(),
            "first-tick Escort with distant companion in another cell must wait, not stage a cross-space proposal: {:?}",
            state.pending_escort_transitions
        );
        assert_eq!(state.npcs[&FormId(guide_ref)].pos, [0.0, 0.0, 0.0]);
    }

    #[test]
    fn t98_c2_h5_rehydration_and_cold_restore_never_replay_already_met_package() {
        let cell_id = 0x510u32;
        let actor = 0x9810u32;
        let pkg = 0x4201u32;
        let (bytes, schema, table, functions) =
            make_synthetic_tes4_game(cell_id, actor, pkg, 0x4202, &[]);
        let plugins = [fnv_esm::Plugin::parse(&bytes, "H5Replay.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
        let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
        game.extra.entry(FormId(actor)).or_default().current_package = Some(FormId(pkg));

        // 1. Unmet first completion at goal fires ONCE and marks `package_goal_met = true`.
        let mut state = OblivionAiSystemState::default();
        state.player_cell_id = cell_id;
        state.player_space = Some(fnv_nav::Space::Interior(cell_id));
        let mut npc = OblivionNpcAiState {
            form_id: FormId(actor),
            cell_id,
            space: Some(fnv_nav::Space::Interior(cell_id)),
            pos: [50.0, 50.0, 0.0],
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc,
            Some(FormId(pkg)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell_id),
            Some([50.0, 50.0, 0.0]),
            None,
        );
        sync_reported_goal_met(&mut npc, Some(FormId(pkg)), false);
        state.npcs.insert(FormId(actor), npc);
        step_oblivion_ai_state(&mut state, 1.0 / 60.0);
        let out1 = consume_pending_ai_outputs(&mut state);
        assert_eq!(out1.completed_packages, vec![(FormId(actor), FormId(pkg))]);
        commit_tes4_package_activations_typed(&mut game, &mut state, vec![], out1.completed_packages);
        assert!(game.extra.get(&FormId(actor)).unwrap().package_goal_met);

        // 2. Park -> re-enter at goal: `sync_reported_goal_met` AFTER `apply_authoritative_game_sync`
        //    must prevent any second completion emission!
        let parked = state.park_unspawned_npcs(&BTreeSet::new(), fnv_nav::Space::Interior(0x999));
        assert_eq!(parked, 1);
        let rehydrated = state.hydrate_or_insert_npc(FormId(actor), || OblivionNpcAiState {
            form_id: FormId(actor),
            cell_id,
            space: Some(fnv_nav::Space::Interior(cell_id)),
            pos: [50.0, 50.0, 0.0],
            ..Default::default()
        });
        apply_authoritative_game_sync(
            rehydrated,
            Some(FormId(pkg)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell_id),
            Some([50.0, 50.0, 0.0]),
            None,
        );
        sync_reported_goal_met(
            rehydrated,
            Some(FormId(pkg)),
            game.extra.get(&FormId(actor)).unwrap().package_goal_met,
        );
        assert_eq!(rehydrated.reported_goal_met_pkg, Some(FormId(pkg)));
        step_oblivion_ai_state(&mut state, 1.0 / 60.0);
        let out2 = consume_pending_ai_outputs(&mut state);
        assert!(out2.completed_packages.is_empty(), "rehydrated already-met package must not replay");

        // 3. Cold host restore at goal via `AiPersistence` + direct `commit_tes4_package_activations_typed`
        //    guard: zero completion emissions and zero replay!
        let payload = AiPersistence::save_payload(&state);
        let mut restored_state = OblivionAiSystemState::default();
        restored_state.player_cell_id = cell_id;
        restored_state.player_space = Some(fnv_nav::Space::Interior(cell_id));
        AiPersistence::restore_payload(&mut restored_state, payload);
        {
            let r = restored_state.npcs.get_mut(&FormId(actor)).unwrap();
            r.cell_id = cell_id;
            r.space = Some(fnv_nav::Space::Interior(cell_id));
            apply_authoritative_game_sync(
                r,
                Some(FormId(pkg)),
                Some(OblivionPackageType::Travel),
                None,
                Some(cell_id),
                Some([50.0, 50.0, 0.0]),
                None,
            );
            sync_reported_goal_met(
                r,
                Some(FormId(pkg)),
                game.extra.get(&FormId(actor)).unwrap().package_goal_met,
            );
        }
        step_oblivion_ai_state(&mut restored_state, 1.0 / 60.0);
        let out3 = consume_pending_ai_outputs(&mut restored_state);
        assert!(out3.completed_packages.is_empty(), "cold-restored already-met package must not replay");
        // Defense in depth: even if a duplicate completion reaches `commit_tes4_package_activations_typed`,
        // `package_goal_met` blocks `finish_tes4_package` effects and restores the sentinel.
        restored_state.npcs.get_mut(&FormId(actor)).unwrap().reported_goal_met_pkg = None;
        commit_tes4_package_activations_typed(
            &mut game,
            &mut restored_state,
            vec![],
            vec![(FormId(actor), FormId(pkg))],
        );
        assert_eq!(
            restored_state.npcs[&FormId(actor)].reported_goal_met_pkg,
            Some(FormId(pkg))
        );

        // 4. Legitimate re-arm (`Game` clears `package_goal_met = false`): clears sentinel and fires once!
        game.extra.entry(FormId(actor)).or_default().package_goal_met = false;
        sync_reported_goal_met(
            restored_state.npcs.get_mut(&FormId(actor)).unwrap(),
            Some(FormId(pkg)),
            false,
        );
        assert_eq!(restored_state.npcs[&FormId(actor)].reported_goal_met_pkg, None);
        step_oblivion_ai_state(&mut restored_state, 1.0 / 60.0);
        let out4 = consume_pending_ai_outputs(&mut restored_state);
        assert_eq!(out4.completed_packages, vec![(FormId(actor), FormId(pkg))]);
    }

    #[test]
    fn t98_c2_h6_sync_ref_invalidates_stationary_ground_and_portal_floor_cache() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = fnv_esm::Schema::load_dir(root.join("schemas/oblivion")).unwrap();
        let table = fnv_script::FunctionTable::builtin().unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = Vec::with_capacity(6 + data.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(data.len() as u16).to_le_bytes());
            v.extend_from_slice(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(&id.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let grup = |label: [u8; 4], gtype: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(b"GRUP");
            v.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            v.extend_from_slice(&label);
            v.extend_from_slice(&gtype.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let mut hed = Vec::new();
        hed.extend_from_slice(&0.8f32.to_le_bytes());
        hed.extend_from_slice(&10u32.to_le_bytes());
        hed.extend_from_slice(&0x9000u32.to_le_bytes());
        let mut bytes = rec(b"TES4", 0, &sub(b"HEDR", &hed));
        let cell_a = 0x0701u32;
        let cell_b = 0x0702u32;
        let floor_base = 0x1020u32;
        let door_base = 0x1021u32;
        let actor_base = 0x1022u32;
        let upper_floor_ref = 0x2020u32;
        let lower_floor_ref = 0x2021u32;
        let portal_door_a = 0x2022u32;
        let portal_door_b = 0x2023u32;
        let actor_ref = 0x2024u32;
        bytes.extend(grup(*b"STAT", 0, &rec(b"STAT", floor_base, &sub(b"EDID", b"SynthFloor\0"))));
        bytes.extend(grup(*b"DOOR", 0, &rec(b"DOOR", door_base, &sub(b"EDID", b"SynthLoadDoor\0"))));
        bytes.extend(grup(*b"NPC_", 0, &rec(b"NPC_", actor_base, &sub(b"EDID", b"SynthNpc\0"))));
        let mut xtel_a = [0u8; 32];
        xtel_a[0..4].copy_from_slice(&portal_door_b.to_le_bytes());
        let mut door_pos_data = [0u8; 24];
        door_pos_data[8..12].copy_from_slice(&120.0f32.to_le_bytes()); // z = 120 (upper floor)
        let refs_a = [
            rec(
                b"REFR",
                upper_floor_ref,
                &[sub(b"NAME", &floor_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            ),
            rec(
                b"REFR",
                lower_floor_ref,
                &[sub(b"NAME", &floor_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            ),
            rec(
                b"REFR",
                portal_door_a,
                &[
                    sub(b"NAME", &door_base.to_le_bytes()),
                    sub(b"XTEL", &xtel_a),
                    sub(b"DATA", &door_pos_data),
                ]
                .concat(),
            ),
            rec(
                b"ACHR",
                actor_ref,
                &[sub(b"NAME", &actor_base.to_le_bytes()), sub(b"DATA", &door_pos_data)].concat(),
            ),
        ]
        .concat();
        let mut xtel_b = [0u8; 32];
        xtel_b[0..4].copy_from_slice(&portal_door_a.to_le_bytes());
        // Reverse XTEL teleport marker inside cell_a sits at z=120 (on `upper_floor_ref`).
        xtel_b[12..16].copy_from_slice(&120.0f32.to_le_bytes());
        let refs_b = rec(
            b"REFR",
            portal_door_b,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"XTEL", &xtel_b),
                sub(b"DATA", &[0u8; 24]),
            ]
            .concat(),
        );
        let mut ca = rec(b"CELL", cell_a, &sub(b"EDID", b"SynthH6CellA\0"));
        ca.extend(grup(cell_a.to_le_bytes(), 6, &grup(cell_a.to_le_bytes(), 8, &refs_a)));
        let mut cb = rec(b"CELL", cell_b, &sub(b"EDID", b"SynthH6CellB\0"));
        cb.extend(grup(cell_b.to_le_bytes(), 6, &grup(cell_b.to_le_bytes(), 8, &refs_b)));
        bytes.extend(grup(*b"CELL", 0, &[ca, cb].concat()));

        let plugin_box: &'static [fnv_esm::Plugin] =
            Box::leak(Box::new([fnv_esm::Plugin::parse(&bytes, "H6SyncRef.esm".into()).unwrap()]));
        let lo: &'static fnv_esm::LoadOrder<'static> =
            Box::leak(Box::new(fnv_esm::LoadOrder::new(plugin_box).unwrap()));
        let schema_static: &'static fnv_esm::Schema = Box::leak(Box::new(schema));
        let index: &'static fnv_world::WorldIndex =
            Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema_static)));
        let play_data = nvf_play::PlayData {
            lo,
            schema: schema_static,
            index,
            world: 0,
            interior: Some(cell_a),
            eye: [0.0, 0.0, 120.0],
            heading_deg: 0.0,
            pitch_deg: 0.0,
            auto_walk: 0.0,
            start_at_cell_spot: false,
            packages: false,
        };
        let mut sim = nvf_play::sim::SimState::new(lo, schema_static, index);
        let game_data = fnv_game::data::GameData::build(lo, schema_static, table, &functions, sim.refs);
        let world = fnv_sim::World::new(sim.forms, sim.refs, fnv_sim::SimConfig::default());
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&game_data, world, fnv_game::game::GameConfig::default());
        game.loaded_cells.insert(FormId(cell_a));
        game.loaded_cells.insert(FormId(cell_b));

        let mut phys = nvf_play::phys::PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            fnv_phys::PhysParams::default(),
        ));
        assert!(phys.world.add_static_box(lower_floor_ref, [0.0, 0.0, -8.0], [300.0, 300.0, 8.0]));
        assert!(phys.world.add_static_box(upper_floor_ref, [0.0, 0.0, 112.0], [300.0, 300.0, 8.0]));
        phys.world.update_queries();
        phys.ref_cell.insert(upper_floor_ref, nvf_play::phys::cells::PhysCell::Interior(cell_a));
        phys.ref_cell.insert(lower_floor_ref, nvf_play::phys::cells::PhysCell::Interior(cell_a));
        phys.refs_built = 2;

        let space = fnv_nav::Space::Interior(cell_a);
        let mut state = OblivionAiSystemState::default();
        let portal_index = state.ensure_portal_index(&game, 1);
        let local_doors = state.ensure_local_door_candidates(&game, &phys, 1).to_vec();

        // Warm BOTH stationary `grounded_stamp` AND `portal_floor_cache` on the upper floor (z=120).
        let mut npc = OblivionNpcAiState {
            form_id: FormId(actor_ref),
            cell_id: cell_a,
            space: Some(space),
            pos: [0.0, 0.0, 120.0],
            ..Default::default()
        };
        let prev = npc.pos;
        let _ = apply_npc_live_steering_with_doors(
            crate::nav::OblivionNavMode::Hybrid,
            &mut npc,
            prev,
            1.0 / 60.0,
            &mut phys,
            &[],
            &[],
            &[],
            DEFAULT_AUTO_DOOR_ACTIVATE_DISTANCE,
            None,
            space,
            &[],
        );
        assert!(npc.grounded_stamp.is_some());
        assert!(!npc.airborne_recovery_active);

        let fc = state.take_portal_floor_cache(space, &phys);
        let mut cached_before = ActorDoorFrame::new_with_caches(
            &game,
            &mut phys,
            space,
            portal_index.clone(),
            &local_doors,
            fc,
        );
        let p_before = cached_before.load_doors(FormId(actor_ref), cell_a);
        assert_eq!(p_before.len(), 1);
        assert!((p_before[0].from_pos[2] - 120.0).abs() < 1.0);
        state.restore_portal_floor_cache(cached_before.into_portal_floor_cache());

        // Disable upper floor in SimState and invoke the REAL `PhysState::sync_ref` with ZERO manual
        // bumps to `refs_built`, `travel_serial`, `ref_cell`, or `cells`!
        let refs_built_before = phys.refs_built;
        let travel_before = phys.travel_serial;
        let ref_cell_len_before = phys.ref_cell.len();
        let rev_before = phys.collision_rev();
        sim.world.set_enabled(FormId(upper_floor_ref), false).unwrap();
        let ctx = nvf_play::phys::LoadCtx { d: &play_data, sim: &sim, data: None };
        phys.sync_ref(&ctx, upper_floor_ref);
        phys.world.update_queries();
        assert_eq!(phys.refs_built, refs_built_before, "sync_ref does not bump refs_built");
        assert_eq!(phys.travel_serial, travel_before);
        assert_eq!(phys.ref_cell.len(), ref_cell_len_before);
        assert_ne!(phys.collision_rev(), rev_before, "sync_ref collider removal must bump collision_rev");

        // 1. Stationary actor MUST invalidate grounded_stamp and begin descending toward z=0!
        let _ = apply_npc_live_steering_with_doors(
            crate::nav::OblivionNavMode::Hybrid,
            &mut npc,
            prev,
            1.0 / 60.0,
            &mut phys,
            &[],
            &[],
            &[],
            DEFAULT_AUTO_DOOR_ACTIVATE_DISTANCE,
            None,
            space,
            &[],
        );
        assert!(npc.airborne_recovery_active, "real sync_ref removal must invalidate grounded_stamp");
        assert!(npc.pos[2] < 120.0);

        // 2. Persistent portal_floor_cache MUST invalidate and match uncached `ActorDoorFrame::new`!
        let fc2 = state.take_portal_floor_cache(space, &phys);
        assert!(fc2.is_empty(), "collision_rev bump must clear stale portal_floor_cache");
        let mut cached_after = ActorDoorFrame::new_with_caches(
            &game,
            &mut phys,
            space,
            portal_index.clone(),
            &local_doors,
            fc2,
        );
        let p_cached = cached_after.load_doors(FormId(actor_ref), cell_a);
        state.restore_portal_floor_cache(cached_after.into_portal_floor_cache());

        let mut uncached_after = ActorDoorFrame::new(&game, &mut phys, space);
        let p_uncached = uncached_after.load_doors(FormId(actor_ref), cell_a);
        assert_eq!(p_cached.len(), p_uncached.len());
        assert_eq!(
            p_cached.first().map(|p| p.from_pos),
            p_uncached.first().map(|p| p.from_pos),
            "cached portal floor after real sync_ref must match uncached exactly"
        );
        assert!(
            p_cached.is_empty(),
            "removing the z=120 floor under the z=120 portal marker (next floor at z=0, >32u down) must invalidate the cached hit: {:?}",
            p_cached
        );

        // 3. Adding a replacement static floor at z=104 (within 32u probe) must invalidate the
        //    cached miss and match uncached at the new z=104 height!
        assert!(phys.world.add_static_box(0x2099, [0.0, 0.0, 96.0], [300.0, 300.0, 8.0]));
        phys.world.update_queries();
        let fc3 = state.take_portal_floor_cache(space, &phys);
        assert!(fc3.is_empty(), "replacement collider must invalidate cached miss");
        let mut cached_repl = ActorDoorFrame::new_with_caches(
            &game,
            &mut phys,
            space,
            portal_index,
            &local_doors,
            fc3,
        );
        let p_repl_cached = cached_repl.load_doors(FormId(actor_ref), cell_a);
        state.restore_portal_floor_cache(cached_repl.into_portal_floor_cache());
        let mut uncached_repl = ActorDoorFrame::new(&game, &mut phys, space);
        let p_repl_uncached = uncached_repl.load_doors(FormId(actor_ref), cell_a);
        assert_eq!(p_repl_cached.len(), 1);
        assert!((p_repl_cached[0].from_pos[2] - 104.0).abs() < 1.0);
        assert_eq!(p_repl_cached[0].from_pos, p_repl_uncached[0].from_pos);
    }

    #[test]
    fn t98_c2_m1_deferred_bake_never_bleeds_across_actors_or_falls_back_to_pgrd() {
        let mut phys = nvf_play::phys::PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            fnv_phys::PhysParams::default(),
        ));
        assert!(phys
            .world
            .add_static_box(1, [1536.0, 1536.0, -8.0], [2000.0, 2000.0, 8.0]));
        // Low obstacle across the direct chord from Actor A so Hybrid mode must consult the
        // tiled RuntimeNavMesh instead of accepting direct LOS.
        assert!(phys
            .world
            .add_static_box(2, [1550.0, 1550.0, 40.0], [16.0, 160.0, 60.0]));
        phys.world.update_queries();

        let space = fnv_nav::Space::World(0x3C);
        let cell_a = 0x8001u32;
        let cell_b = 0x8009u32;
        let actor_a = FormId(0x9861);
        let actor_b = FormId(0x9862);

        // Subtest 1 (Hybrid exterior, `require_planned_route == true`): Actor A defers on its
        // 4 cold tiles; Actor B (higher FormId, in `cell_b` with no PGRD and `horiz > 2400`)
        // skips the mesh and MUST receive its own real `failed_replan_cooldown`!
        {
            let mut state = OblivionAiSystemState::default();
            state.player_cell_id = cell_a;
            state.player_space = Some(space);
            let mut npc_a = OblivionNpcAiState {
                form_id: actor_a,
                cell_id: cell_a,
                space: Some(space),
                pos: [1100.0, 1100.0, 0.0],
                ..Default::default()
            };
            apply_authoritative_game_sync(
                &mut npc_a,
                Some(FormId(0x5001)),
                Some(OblivionPackageType::Travel),
                None,
                Some(cell_a),
                Some([2000.0, 2000.0, 0.0]),
                None,
            );
            state.npcs.insert(actor_a, npc_a);

            let mut npc_b = OblivionNpcAiState {
                form_id: actor_b,
                cell_id: cell_b,
                space: Some(space),
                pos: [1100.0, 1100.0, 0.0],
                ..Default::default()
            };
            apply_authoritative_game_sync(
                &mut npc_b,
                Some(FormId(0x5002)),
                Some(OblivionPackageType::Travel),
                None,
                Some(cell_b),
                Some([1100.0 + 4000.0, 1100.0, 0.0]),
                None,
            );
            state.npcs.insert(actor_b, npc_b);

            let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
            let mut budgeted = cache.scoped_frame_bake_budget(0.0);
            step_scripted_ai_with_world_nav(
                &mut state,
                1.0 / 60.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::Hybrid,
                space,
                None,
                Some(&mut phys),
                Some(&mut *budgeted),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            assert_eq!(
                state.npcs[&actor_a].last_route_source, "hybrid_deferred",
                "Actor A must report per-plan hybrid_deferred"
            );
            assert_eq!(
                state.npcs[&actor_a].failed_replan_cooldown, 0.0,
                "deferred Actor A must retry next frame without cooldown"
            );
            assert!(
                state.npcs[&actor_b].failed_replan_cooldown > 0.0,
                "Actor A's bake deferral must NEVER bleed into Actor B's real failure cooldown"
            );
        }

        // Subtest 2 (RuntimeNavMesh exterior with viable alternate PGRD): Actor A must NOT
        // silently fall through to `classic_pgrd` when deferred, and must finish its 4 tiles
        // across subsequent frames to yield a real `runtime_navmesh` route!
        let grid = fnv_world::pathgrid::PathGrid {
            form_id: 0x8002,
            cell: cell_a,
            points: vec![
                fnv_world::pathgrid::PathGridPoint {
                    pos: [1100.0, 1100.0, 0.0],
                    connection_count: 1,
                    auto_generated: false,
                    enabled: true,
                },
                fnv_world::pathgrid::PathGridPoint {
                    pos: [2000.0, 2000.0, 0.0],
                    connection_count: 1,
                    auto_generated: false,
                    enabled: true,
                },
            ],
            adjacency: vec![vec![1], vec![0]],
            inter_cell: vec![],
            ref_links: vec![],
        };
        let mut state = OblivionAiSystemState::default();
        state.player_cell_id = cell_a;
        state.player_space = Some(space);
        state.pathgrids.insert(cell_a, grid);
        let mut npc_a = OblivionNpcAiState {
            form_id: actor_a,
            cell_id: cell_a,
            space: Some(space),
            pos: [1100.0, 1100.0, 0.0],
            ..Default::default()
        };
        apply_authoritative_game_sync(
            &mut npc_a,
            Some(FormId(0x5001)),
            Some(OblivionPackageType::Travel),
            None,
            Some(cell_a),
            Some([2000.0, 2000.0, 0.0]),
            None,
        );
        state.npcs.insert(actor_a, npc_a);

        let mut cache = crate::navmesh::OblivionRuntimeNavCache::default();
        {
            let mut budgeted = cache.scoped_frame_bake_budget(0.0);
            step_scripted_ai_with_world_nav(
                &mut state,
                1.0 / 60.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::RuntimeNavMesh,
                space,
                None,
                Some(&mut phys),
                Some(&mut *budgeted),
                |_| &[],
                |_| &[],
                |_| &[],
            );
        }
        assert_eq!(
            state.npcs[&actor_a].last_route_source, "runtime_navmesh_deferred",
            "deferred Actor A must NOT fall through to viable exterior PGRD and lose retry"
        );
        assert_eq!(state.npcs[&actor_a].failed_replan_cooldown, 0.0);

        for _ in 0..5 {
            let mut budgeted = cache.scoped_frame_bake_budget(0.0);
            step_scripted_ai_with_world_nav(
                &mut state,
                1.0 / 60.0,
                |_| (false, false),
                crate::nav::OblivionNavMode::RuntimeNavMesh,
                space,
                None,
                Some(&mut phys),
                Some(&mut *budgeted),
                |_| &[],
                |_| &[],
                |_| &[],
            );
            if state.npcs[&actor_a].last_route_source == "runtime_navmesh" {
                break;
            }
        }
        assert_eq!(
            state.npcs[&actor_a].last_route_source, "runtime_navmesh",
            "Actor A must complete RuntimeNavMesh route once its 4 tiles finish baking"
        );
    }

    #[test]
    fn t98_c2_m3_alarm_guard_respects_dormant_unconscious_and_hydrates_single_owner() {
        let mut state = OblivionAiSystemState::default();
        let interior_cell = 0x0901u32;
        state.player_cell_id = interior_cell;
        state.player_pos = [100.0, 0.0, 0.0];

        let g_unconscious = FormId(0x9871);
        let g_ready = FormId(0x9872);
        state.dormant_npcs.insert(
            g_unconscious,
            crate::oblivion_ai_save::NpcProgress {
                id: g_unconscious.0,
                pos: [0.0, 0.0, 0.0],
                completed: vec![FormId(0xAA00)],
                count: 1,
                unconscious: 12.0,
                chatter: 0.0,
                provoked: false,
            },
        );
        state.dormant_npcs.insert(
            g_ready,
            crate::oblivion_ai_save::NpcProgress {
                id: g_ready.0,
                pos: [0.0, 0.0, 0.0],
                completed: vec![FormId(0xAA01)],
                count: 4,
                unconscious: 0.0,
                chatter: 3.5,
                provoked: true,
            },
        );

        let picked = state.select_and_hydrate_alarm_guard(interior_cell, [10.0, 20.0, 0.0], |state_eligible| {
            [g_unconscious, g_ready]
                .into_iter()
                .find(|&id| state_eligible(id))
        });
        assert_eq!(picked, Some(g_ready), "unconscious dormant guard must be skipped");
        assert!(state.npcs.contains_key(&g_ready), "chosen guard must be active in npcs");
        assert!(!state.dormant_npcs.contains_key(&g_ready), "chosen guard must be removed from dormant_npcs (single owner)");
        assert!(state.dormant_npcs.contains_key(&g_unconscious), "unconscious guard remains parked");

        let guard = &state.npcs[&g_ready];
        assert!(guard.completed_daily_packages.contains(&FormId(0xAA01)));
        assert_eq!(guard.packages_completed, 4);
        assert!(guard.provoked);
        assert!((guard.chatter_cooldown - 3.5).abs() < 1e-5);
        assert_eq!(guard.cell_id, interior_cell);

        // Save payload must contain exactly ONE entry for g_ready with preserved progress.
        let payload = AiPersistence::save_payload(&state);
        let g_entries: Vec<_> = payload.npcs.iter().filter(|n| n.id == g_ready.0).collect();
        assert_eq!(g_entries.len(), 1);
        assert_eq!(g_entries[0].count, 4);
        assert!(g_entries[0].provoked);

        // Re-parking off-space moves g_ready back to dormant_npcs with single ownership and preserved progress!
        let parked = state.park_unspawned_npcs(&BTreeSet::new(), fnv_nav::Space::Interior(0x0999));
        assert_eq!(parked, 1);
        assert!(!state.npcs.contains_key(&g_ready));
        let reparked = &state.dormant_npcs[&g_ready];
        assert_eq!(reparked.count, 4);
        assert!(reparked.provoked);
        assert_eq!(reparked.completed, vec![FormId(0xAA01)]);
    }

    #[test]
    fn t98_c3_m3a_alarm_guard_skips_active_unconscious_alone_and_before_dormant_including_after_restore() {
        let interior_cell = 0x0911u32;
        let orig_cell = 0x0910u32;
        let orig_pos = [33.0, 44.0, 0.0];
        let g_active_ko = FormId(0x9881);
        let g_dormant_ok = FormId(0x9882);

        // (a) Active unconscious guard ALONE in `npcs` (absent from `dormant_npcs`) must NEVER
        //     be selected by the fallback scan or have its cell/pose rewritten!
        let mut state_a = OblivionAiSystemState::default();
        state_a.player_cell_id = interior_cell;
        state_a.player_pos = [200.0, 0.0, 0.0];
        state_a.npcs.insert(
            g_active_ko,
            OblivionNpcAiState {
                form_id: g_active_ko,
                is_guard: true,
                cell_id: orig_cell,
                space: Some(fnv_nav::Space::Interior(orig_cell)),
                pos: orig_pos,
                unconscious_timer: 15.0,
                ..Default::default()
            },
        );
        let picked_a = state_a.select_and_hydrate_alarm_guard(interior_cell, [10.0, 20.0, 0.0], |state_eligible| {
            [g_active_ko].into_iter().find(|&id| state_eligible(id))
        });
        assert_eq!(picked_a, None, "active unconscious guard alone must never be selected by fallback");
        assert_eq!(state_a.npcs[&g_active_ko].cell_id, orig_cell);
        assert_eq!(state_a.npcs[&g_active_ko].pos, orig_pos);

        // (b) Active unconscious guard appearing BEFORE a valid dormant guard in fallback order:
        //     must skip the active unconscious guard and hydrate/select the valid dormant guard!
        state_a.dormant_npcs.insert(
            g_dormant_ok,
            crate::oblivion_ai_save::NpcProgress {
                id: g_dormant_ok.0,
                pos: [0.0, 0.0, 0.0],
                completed: vec![FormId(0xBB01)],
                count: 3,
                unconscious: 0.0,
                chatter: 2.0,
                provoked: true,
            },
        );
        let picked_b = state_a.select_and_hydrate_alarm_guard(interior_cell, [10.0, 20.0, 0.0], |state_eligible| {
            [g_active_ko, g_dormant_ok]
                .into_iter()
                .find(|&id| state_eligible(id))
        });
        assert_eq!(picked_b, Some(g_dormant_ok));
        assert_eq!(state_a.npcs[&g_active_ko].cell_id, orig_cell, "active KO guard must stay unmoved");
        assert!(!state_a.dormant_npcs.contains_key(&g_dormant_ok));
        assert_eq!(state_a.npcs[&g_dormant_ok].packages_completed, 3);
        assert!(state_a.npcs[&g_dormant_ok].completed_daily_packages.contains(&FormId(0xBB01)));

        // (c) After cold `AiPersistence` save/restore (which restores parked unconscious timers
        //     directly into `npcs`!), the restored unconscious guard appearing first in fallback
        //     order must still be skipped in favor of a valid guard!
        let g_saved_ko = FormId(0x9883);
        let g_fresh_ok = FormId(0x9884);
        let mut pre_save = OblivionAiSystemState::default();
        pre_save.dormant_npcs.insert(
            g_saved_ko,
            crate::oblivion_ai_save::NpcProgress {
                id: g_saved_ko.0,
                pos: orig_pos,
                completed: vec![],
                count: 0,
                unconscious: 9.0,
                chatter: 0.0,
                provoked: false,
            },
        );
        let payload = AiPersistence::save_payload(&pre_save);
        let mut restored = OblivionAiSystemState::default();
        restored.player_cell_id = interior_cell;
        restored.player_pos = [200.0, 0.0, 0.0];
        AiPersistence::restore_payload(&mut restored, payload);
        assert!(restored.npcs.contains_key(&g_saved_ko));
        assert!(restored.dormant_npcs.is_empty());

        let picked_c = restored.select_and_hydrate_alarm_guard(interior_cell, [10.0, 20.0, 0.0], |state_eligible| {
            [g_saved_ko, g_fresh_ok]
                .into_iter()
                .find(|&id| state_eligible(id))
        });
        assert_eq!(picked_c, Some(g_fresh_ok), "restored unconscious guard in npcs must be rejected by unified predicate");
        assert_eq!(restored.npcs[&g_saved_ko].pos, orig_pos);
    }

    fn build_c3_follower_plugin(
        cell_src: u32,
        cell_dst: u32,
        parent_ref: Option<u32>,
        actor_a: u32,
        actor_b: u32,
        pkg_follow_pc: u32,
        pkg_follow_a: u32,
    ) -> (
        Vec<u8>,
        fnv_esm::Schema,
        fnv_script::FunctionTable,
        serde_json::Value,
    ) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = fnv_esm::Schema::load_dir(root.join("schemas/oblivion")).unwrap();
        let table = fnv_script::FunctionTable::builtin().unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = Vec::with_capacity(6 + data.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(data.len() as u16).to_le_bytes());
            v.extend_from_slice(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(&id.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let grup = |label: [u8; 4], gtype: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(b"GRUP");
            v.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            v.extend_from_slice(&label);
            v.extend_from_slice(&gtype.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let mut hed = Vec::new();
        hed.extend_from_slice(&0.8f32.to_le_bytes());
        hed.extend_from_slice(&10u32.to_le_bytes());
        hed.extend_from_slice(&0x9000u32.to_le_bytes());
        let mut bytes = rec(b"TES4", 0, &sub(b"HEDR", &hed));
        let base_a = 0x1101u32;
        let base_b = 0x1102u32;
        let stat_base = 0x1103u32;

        let make_follow = |pid: u32, edid: &[u8], target: u32| {
            let mut pkdt = [0u8; 8];
            pkdt[4] = 1; // TES4 Follow
            let mut ptdt = [0u8; 12];
            ptdt[0..4].copy_from_slice(&0u32.to_le_bytes()); // Reference
            ptdt[4..8].copy_from_slice(&target.to_le_bytes());
            rec(
                b"PACK",
                pid,
                &[sub(b"EDID", edid), sub(b"PKDT", &pkdt), sub(b"PTDT", &ptdt)].concat(),
            )
        };
        bytes.extend(grup(
            *b"PACK",
            0,
            &[
                make_follow(pkg_follow_pc, b"SynthC3FollowPC\0", FormId::PLAYER_REF.0),
                make_follow(pkg_follow_a, b"SynthC3FollowA\0", actor_a),
            ]
            .concat(),
        ));
        bytes.extend(grup(*b"STAT", 0, &rec(b"STAT", stat_base, &sub(b"EDID", b"SynthEnableParent\0"))));
        bytes.extend(grup(
            *b"NPC_",
            0,
            &[
                rec(
                    b"NPC_",
                    base_a,
                    &[sub(b"EDID", b"SynthC3Leader\0"), sub(b"PKID", &pkg_follow_pc.to_le_bytes())].concat(),
                ),
                rec(
                    b"NPC_",
                    base_b,
                    &[sub(b"EDID", b"SynthC3Nested\0"), sub(b"PKID", &pkg_follow_a.to_le_bytes())].concat(),
                ),
            ]
            .concat(),
        ));
        let mut a_pos_data = [0u8; 24];
        a_pos_data[0..4].copy_from_slice(&12.0f32.to_le_bytes());
        a_pos_data[4..8].copy_from_slice(&34.0f32.to_le_bytes());
        let mut a_body = vec![
            sub(b"NAME", &base_a.to_le_bytes()),
            sub(b"DATA", &a_pos_data),
        ];
        if let Some(p_ref) = parent_ref {
            let mut xesp = [0u8; 8];
            xesp[0..4].copy_from_slice(&p_ref.to_le_bytes());
            a_body.push(sub(b"XESP", &xesp));
        }
        let mut refs_src = Vec::new();
        if let Some(p_ref) = parent_ref {
            refs_src.extend(rec(
                b"REFR",
                p_ref,
                &[sub(b"NAME", &stat_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
            ));
        }
        refs_src.extend(rec(b"ACHR", actor_a, &a_body.concat()));
        refs_src.extend(rec(
            b"ACHR",
            actor_b,
            &[sub(b"NAME", &base_b.to_le_bytes()), sub(b"DATA", &a_pos_data)].concat(),
        ));
        let mut c1 = rec(b"CELL", cell_src, &sub(b"EDID", b"SynthC3SrcCell\0"));
        c1.extend(grup(cell_src.to_le_bytes(), 6, &grup(cell_src.to_le_bytes(), 8, &refs_src)));
        let c2 = rec(b"CELL", cell_dst, &sub(b"EDID", b"SynthC3DstCell\0"));
        bytes.extend(grup(*b"CELL", 0, &[c1, c2].concat()));
        (bytes, schema, table, functions)
    }

    fn run_rigless_host_tick(
        game: &mut fnv_game::Game<'_>,
        state: &mut OblivionAiSystemState,
        active_space: fnv_nav::Space,
        space_of_cell: impl Fn(u32) -> Option<fnv_nav::Space>,
    ) -> Vec<(FormId, u32, u32)> {
        let spawned = BTreeSet::new();
        let live_followers = OblivionAiSystemState::live_active_follower_ids(game, &spawned);
        for fid in live_followers {
            let placed = game.world.placed.get(fid).map(|p| (p.cell, p.pos, p.base));
            let live = game.world.peek(fid).map(|st| (st.cell, st.pos));
            let teleported = game.teleported.contains(&fid);
            let (resolved_cell, auth_pos) = crate::pilot::resolve_actor_pos(
                live,
                placed.map(|(c, p, _)| (c, p)),
                teleported,
            )
            .map(|(c, p)| (c.map(|id| id.0), p))
            .unwrap_or((None, [0.0; 3]));
            let npc_space = resolved_cell.and_then(&space_of_cell);
            let base = placed.map(|(_, _, b)| b);
            let is_guard = fnv_game::oblivion_systems::is_guard_actor(game, fid)
                || base.is_some_and(|b| fnv_game::oblivion_systems::is_guard_actor(game, b));
            let entry = state.hydrate_or_refresh_unspawned_follower(
                fid,
                resolved_cell,
                npc_space,
                auth_pos,
                false,
                is_guard,
            );
            if let Some(b) = base {
                sync_loaded_actor_profile(game, entry, b, is_guard);
            }
        }
        for (&fid, entry) in state.npcs.iter_mut() {
            entry.is_dead = game.is_dead(fid);
            if let Some(pid) = game.extra.get(&fid).and_then(|e| e.current_package) {
                if let Some(def) = game.package_def(&pid) {
                    let target = game.package_target(fid, def);
                    apply_authoritative_game_sync(
                        entry,
                        Some(pid),
                        map_package_type(def.ty),
                        target,
                        None,
                        None,
                        None,
                    );
                    sync_reported_goal_met(
                        entry,
                        Some(pid),
                        game.extra.get(&fid).is_some_and(|e| e.package_goal_met),
                    );
                }
            }
        }
        derive_npc_package_state(game, state);
        state.park_unspawned_npcs_with_presence(&spawned, active_space, |id| game.present(id));
        step_oblivion_ai_state(state, 1.0 / 60.0);
        let consumed = consume_pending_ai_outputs(state);
        let player_pos = state.player_pos;
        let mut committed_list = Vec::new();
        for (npc_id, from_cell, to_cell) in consumed.escort_transitions {
            let target_ref = state.npcs.get(&npc_id).and_then(|n| n.escort_target);
            let resolved_target_pos = match target_ref {
                Some(FormId::PLAYER_REF) => Some(player_pos),
                Some(other) => {
                    let live = game.world.peek(other).map(|st| (st.cell, st.pos));
                    let placed = game.world.placed.get(other).map(|p| (p.cell, p.pos));
                    let teleported = game.teleported.contains(&other);
                    let sim_pose = crate::pilot::resolve_actor_pos(live, placed, teleported)
                        .map(|(c, pos)| {
                            let cid = c.map(|id| id.0);
                            (cid, cid.and_then(&space_of_cell), pos)
                        });
                    resolve_nonplayer_escort_target_pos(state, other, false, sim_pose)
                }
                None => None,
            };
            let actor_present = game.present(npc_id);
            let target_present = match target_ref {
                Some(FormId::PLAYER_REF) => true,
                Some(other) => game.present(other),
                None => false,
            };
            let committed = actor_present
                && target_present
                && commit_escort_space_transition(
                    state,
                    npc_id,
                    from_cell,
                    to_cell,
                    space_of_cell(from_cell),
                    space_of_cell(to_cell),
                    resolved_target_pos,
                    |id, cell, pos| {
                        if !game.present(id) {
                            return false;
                        }
                        game.world.get(id).ok().is_some_and(|w| {
                            w.cell = Some(FormId(cell));
                            w.pos = pos;
                            true
                        })
                    },
                );
            if committed {
                committed_list.push((npc_id, from_cell, to_cell));
            }
        }
        committed_list
    }

    #[test]
    fn t98_c3_h3a_cold_restored_followers_and_nested_chain_cross_without_rig_or_manual_patch() {
        let cell_src = 0x0A01u32;
        let cell_dst = 0x0A02u32;
        let actor_a = 0x2A01u32;
        let actor_b = 0x2A02u32;
        let pkg_pc = 0x3A01u32;
        let pkg_a = 0x3A02u32;
        let (bytes, schema, table, functions) =
            build_c3_follower_plugin(cell_src, cell_dst, None, actor_a, actor_b, pkg_pc, pkg_a);
        let plugins = [fnv_esm::Plugin::parse(&bytes, "H3aRestore.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
        let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());

        // Park BOTH actors with persisted progress, save via real `AiPersistence`, and cold-restore!
        let mut before = OblivionAiSystemState::default();
        before.dormant_npcs.insert(
            FormId(actor_a),
            crate::oblivion_ai_save::NpcProgress {
                id: actor_a,
                pos: [12.0, 34.0, 0.0],
                completed: vec![FormId(0xC301)],
                count: 7,
                unconscious: 0.0,
                chatter: 2.5,
                provoked: true,
            },
        );
        before.dormant_npcs.insert(
            FormId(actor_b),
            crate::oblivion_ai_save::NpcProgress {
                id: actor_b,
                pos: [12.0, 34.0, 0.0],
                completed: vec![FormId(0xC302)],
                count: 2,
                unconscious: 0.0,
                chatter: 1.0,
                provoked: false,
            },
        );
        let payload = AiPersistence::save_payload(&before);
        let mut state = OblivionAiSystemState::default();
        AiPersistence::restore_payload(&mut state, payload);
        state.player_cell_id = cell_dst;
        state.player_space = Some(fnv_nav::Space::Interior(cell_dst));
        state.player_pos = [300.0, 400.0, 0.0];

        // Verify cold restore leaves `cell_id == 0` and `space == None` (NO manual patching!).
        assert_eq!(state.npcs[&FormId(actor_a)].cell_id, 0);
        assert_eq!(state.npcs[&FormId(actor_a)].space, None);
        assert_eq!(state.npcs[&FormId(actor_b)].cell_id, 0);
        assert_eq!(state.npcs[&FormId(actor_b)].space, None);

        // Assign Follow packages via the real scheduler!
        game.evaluate_package(FormId(actor_a));
        game.evaluate_package(FormId(actor_b));
        assert_eq!(
            game.extra.get(&FormId(actor_a)).and_then(|e| e.current_package),
            Some(FormId(pkg_pc))
        );
        assert_eq!(
            game.extra.get(&FormId(actor_b)).and_then(|e| e.current_package),
            Some(FormId(pkg_a))
        );

        let space_of = |c: u32| (c != 0).then_some(fnv_nav::Space::Interior(c));
        let active_space = fnv_nav::Space::Interior(cell_dst);

        // Tick 1: Actor A refreshes pose/cell/space from SimState and commits EXACTLY 1 crossing!
        let c1 = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
        assert_eq!(c1, vec![(FormId(actor_a), cell_src, cell_dst)]);
        assert_eq!(game.world.peek(FormId(actor_a)).and_then(|s| s.cell), Some(FormId(cell_dst)));
        assert_eq!(state.npcs[&FormId(actor_a)].packages_completed, 7);
        assert!(state.npcs[&FormId(actor_a)].completed_daily_packages.contains(&FormId(0xC301)));
        assert!(state.npcs[&FormId(actor_a)].provoked);

        // Tick 2: Nested follower B commits EXACTLY 1 crossing (`cell_src -> cell_dst`), A does NOT re-cross!
        let c2 = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
        assert_eq!(c2, vec![(FormId(actor_b), cell_src, cell_dst)]);
        assert_eq!(game.world.peek(FormId(actor_b)).and_then(|s| s.cell), Some(FormId(cell_dst)));
        assert_eq!(state.npcs[&FormId(actor_b)].packages_completed, 2);
        assert!(state.npcs[&FormId(actor_b)].completed_daily_packages.contains(&FormId(0xC302)));

        // Tick 3: Both are in `cell_dst` -> zero further crossings!
        let c3 = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
        assert!(c3.is_empty(), "neither follower should cross more than once: {c3:?}");
    }

    #[test]
    fn t98_c3_h3b_disabled_actor_parent_and_intermediate_leader_never_cross_until_enabled() {
        let cell_src = 0x0B01u32;
        let cell_dst = 0x0B02u32;
        let actor_a = 0x2B01u32;
        let actor_b = 0x2B02u32;
        let pkg_pc = 0x3B01u32;
        let pkg_a = 0x3B02u32;
        let space_of = |c: u32| (c != 0).then_some(fnv_nav::Space::Interior(c));
        let active_space = fnv_nav::Space::Interior(cell_dst);

        // Case 1: Direct `Disable` on actor A (no enable parent) + disabled intermediate leader
        // for nested follower B, followed by subsequent `Enable`:
        {
            let (bytes, schema, table, functions) =
                build_c3_follower_plugin(cell_src, cell_dst, None, actor_a, actor_b, pkg_pc, pkg_a);
            let plugins = [fnv_esm::Plugin::parse(&bytes, "H3bDirect.esm".into()).unwrap()];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let forms = fnv_sim::FormStore::build(&lo, &schema);
            let refs = fnv_sim::RefTable::build(&lo, &schema);
            let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
            let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
            nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
            game.evaluate_package(FormId(actor_a));
            game.evaluate_package(FormId(actor_b));

            let mut state = OblivionAiSystemState::default();
            state.player_cell_id = cell_dst;
            state.player_space = Some(active_space);
            state.player_pos = [300.0, 400.0, 0.0];
            // Pre-seed both actors in `state.npcs` so existing unspawned entries are also tested.
            for fid in [actor_a, actor_b] {
                state.npcs.insert(
                    FormId(fid),
                    OblivionNpcAiState {
                        form_id: FormId(fid),
                        cell_id: cell_src,
                        space: Some(fnv_nav::Space::Interior(cell_src)),
                        pos: [12.0, 34.0, 0.0],
                        ..Default::default()
                    },
                );
            }

            game.world.set_enabled(FormId(actor_a), false).unwrap();
            assert!(!game.present(FormId(actor_a)));
            assert!(game.present(FormId(actor_b)));
            let c_direct = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
            assert!(c_direct.is_empty(), "direct Disable must block transitions for both A and nested B");
            assert!(state.npcs.is_empty(), "disabled A and unlinked B must be parked, not kept active");
            assert_eq!(game.cell_of(FormId(actor_a)), Some(FormId(cell_src)));
            assert_eq!(game.cell_of(FormId(actor_b)), Some(FormId(cell_src)));
            assert!(
                game.world.peek(FormId(actor_b)).is_none(),
                "nested follower B must receive zero world writes while intermediate leader A is disabled"
            );

            // Even if a stale pending transition reaches commit_escort_space_transition while
            // actor A is disabled, the authoritative presence write guard must reject it with
            // zero world writes!
            let stale_committed = game.present(FormId(actor_a))
                && commit_escort_space_transition(
                    &mut state,
                    FormId(actor_a),
                    cell_src,
                    cell_dst,
                    space_of(cell_src),
                    space_of(cell_dst),
                    Some([300.0, 400.0, 0.0]),
                    |id, cell, pos| {
                        if !game.present(id) {
                            return false;
                        }
                        game.world.get(id).ok().is_some_and(|w| {
                            w.cell = Some(FormId(cell));
                            w.pos = pos;
                            true
                        })
                    },
                );
            assert!(!stale_committed);
            assert_eq!(game.cell_of(FormId(actor_a)), Some(FormId(cell_src)));

            // Subsequent `Enable` restores both A and nested B cleanly!
            game.world.set_enabled(FormId(actor_a), true).unwrap();
            assert!(game.present(FormId(actor_a)));
            let c_en1 = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
            assert_eq!(c_en1, vec![(FormId(actor_a), cell_src, cell_dst)]);
            assert_eq!(game.world.peek(FormId(actor_a)).and_then(|s| s.cell), Some(FormId(cell_dst)));
            let c_en2 = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
            assert_eq!(c_en2, vec![(FormId(actor_b), cell_src, cell_dst)]);
            assert_eq!(game.world.peek(FormId(actor_b)).and_then(|s| s.cell), Some(FormId(cell_dst)));
        }

        // Case 2: Enable-parent (`XESP`) disable on actor A + nested follower B, followed by
        // subsequent enable-parent `Enable`:
        {
            let parent_ref = 0x2B00u32;
            let (bytes, schema, table, functions) = build_c3_follower_plugin(
                cell_src,
                cell_dst,
                Some(parent_ref),
                actor_a,
                actor_b,
                pkg_pc,
                pkg_a,
            );
            let plugins = [fnv_esm::Plugin::parse(&bytes, "H3bParent.esm".into()).unwrap()];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let forms = fnv_sim::FormStore::build(&lo, &schema);
            let refs = fnv_sim::RefTable::build(&lo, &schema);
            let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
            let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
            nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
            game.evaluate_package(FormId(actor_a));
            game.evaluate_package(FormId(actor_b));

            let mut state = OblivionAiSystemState::default();
            state.player_cell_id = cell_dst;
            state.player_space = Some(active_space);
            state.player_pos = [300.0, 400.0, 0.0];
            for fid in [actor_a, actor_b] {
                state.npcs.insert(
                    FormId(fid),
                    OblivionNpcAiState {
                        form_id: FormId(fid),
                        cell_id: cell_src,
                        space: Some(fnv_nav::Space::Interior(cell_src)),
                        pos: [12.0, 34.0, 0.0],
                        ..Default::default()
                    },
                );
            }

            game.world.set_enabled(FormId(parent_ref), false).unwrap();
            assert!(!game.present(FormId(actor_a)), "disabled enable parent must disable actor_a");
            let c_parent = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
            assert!(c_parent.is_empty(), "enable-parent disable must block transitions and world writes");
            assert!(state.npcs.is_empty());
            assert_eq!(game.cell_of(FormId(actor_a)), Some(FormId(cell_src)));
            assert_eq!(game.cell_of(FormId(actor_b)), Some(FormId(cell_src)));
            assert!(
                game.world.peek(FormId(actor_a)).is_none(),
                "enable-parent disabled actor A must receive zero world writes"
            );
            assert!(
                game.world.peek(FormId(actor_b)).is_none(),
                "nested follower B must receive zero world writes when leader A's parent is disabled"
            );

            // Subsequent `Enable` of enable parent -> both A and nested B wake and cross cleanly!
            game.world.set_enabled(FormId(parent_ref), true).unwrap();
            assert!(game.present(FormId(actor_a)));
            let c_en1 = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
            assert_eq!(c_en1, vec![(FormId(actor_a), cell_src, cell_dst)]);
            assert_eq!(game.world.peek(FormId(actor_a)).and_then(|s| s.cell), Some(FormId(cell_dst)));
            let c_en2 = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
            assert_eq!(c_en2, vec![(FormId(actor_b), cell_src, cell_dst)]);
            assert_eq!(game.world.peek(FormId(actor_b)).and_then(|s| s.cell), Some(FormId(cell_dst)));
        }
    }

    #[test]
    fn t98_c4_m1_rigless_sub_128u_move_commits_nested_follower_at_new_position() {
        let cell_src = 0x0C01u32;
        let cell_dst = 0x0C02u32;
        let actor_a = 0x2C01u32;
        let actor_b = 0x2C02u32;
        let pkg_pc = 0x3C01u32;
        let pkg_a = 0x3C02u32;
        let old_a_pos = [100.0f32, 200.0, 10.0];
        let new_a_pos = [164.0f32, 200.0, 10.0]; // 64u move (< 128u smoothing threshold!)
        let player_pos = [164.0f32, 220.0, 10.0]; // Within A's follow radius (stationary A), distinct from both old & new A pos
        let space_of = |c: u32| (c != 0).then_some(fnv_nav::Space::Interior(c));
        let active_space = fnv_nav::Space::Interior(cell_dst);

        let (bytes, schema, table, functions) =
            build_c3_follower_plugin(cell_src, cell_dst, None, actor_a, actor_b, pkg_pc, pkg_a);
        let plugins = [fnv_esm::Plugin::parse(&bytes, "M1Sub128.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
        let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
        game.evaluate_package(FormId(actor_a));
        game.evaluate_package(FormId(actor_b));

        // Leader A is already rigless in `cell_dst` at `old_a_pos`, while follower B is in
        // `cell_src` with persisted progress.
        let mut state = OblivionAiSystemState::default();
        state.player_cell_id = cell_dst;
        state.player_space = Some(active_space);
        state.player_pos = player_pos;
        state.npcs.insert(
            FormId(actor_a),
            OblivionNpcAiState {
                form_id: FormId(actor_a),
                cell_id: cell_dst,
                space: Some(active_space),
                pos: old_a_pos,
                packages_completed: 4,
                provoked: true,
                ..Default::default()
            },
        );
        state.npcs.insert(
            FormId(actor_b),
            OblivionNpcAiState {
                form_id: FormId(actor_b),
                cell_id: cell_src,
                space: Some(fnv_nav::Space::Interior(cell_src)),
                pos: [12.0, 34.0, 0.0],
                packages_completed: 5,
                completed_daily_packages: BTreeSet::from([FormId(0xC401)]),
                provoked: true,
                ..Default::default()
            },
        );

        // Move rigless leader A by 64 units (< 128u) inside `cell_dst` in SimState!
        {
            let wa = game.world.get(FormId(actor_a)).unwrap();
            wa.cell = Some(FormId(cell_dst));
            wa.pos = new_a_pos;
        }

        // Tick 1: A refreshes to `new_a_pos` without losing progress, and nested follower B
        // crosses ONCE (`cell_src -> cell_dst`) committing at A's NEW position (not `old_a_pos`)!
        let c1 = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
        assert_eq!(c1, vec![(FormId(actor_b), cell_src, cell_dst)], "exact crossing count == 1");
        assert_eq!(state.npcs[&FormId(actor_a)].pos, new_a_pos, "rigless A must refresh sub-128u move");
        assert_eq!(state.npcs[&FormId(actor_a)].packages_completed, 4);
        assert!(state.npcs[&FormId(actor_a)].provoked);
        assert_eq!(
            game.world.peek(FormId(actor_b)).map(|s| (s.cell, s.pos)),
            Some((Some(FormId(cell_dst)), new_a_pos)),
            "nested follower B must commit at leader A's new sub-128u position"
        );
        assert_eq!(state.npcs[&FormId(actor_b)].pos, new_a_pos);
        assert_eq!(state.npcs[&FormId(actor_b)].packages_completed, 5);
        assert!(state.npcs[&FormId(actor_b)].completed_daily_packages.contains(&FormId(0xC401)));
        assert!(state.npcs[&FormId(actor_b)].provoked);

        // Tick 2: zero further crossings!
        let c2 = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
        assert!(c2.is_empty(), "follower B must not cross a second time: {c2:?}");

        // Control: drawn/rigged smoothing via `sync_external_pose_in_space` still ignores a 64u delta!
        let mut drawn = OblivionNpcAiState {
            form_id: FormId(0x2C99),
            cell_id: cell_dst,
            space: Some(active_space),
            pos: old_a_pos,
            ..Default::default()
        };
        assert!(!sync_external_pose_in_space(&mut drawn, Some(active_space), cell_dst, new_a_pos));
        assert_eq!(drawn.pos, old_a_pos, "drawn actor must keep 128u smoothing policy");
    }

    fn build_c4_guard_alarm_plugin(
        cell_crime: u32,
        cell_other: u32,
        guards: &[(u32, Option<u32>)],
    ) -> (
        Vec<u8>,
        fnv_esm::Schema,
        fnv_script::FunctionTable,
        serde_json::Value,
    ) {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = fnv_esm::Schema::load_dir(root.join("schemas/oblivion")).unwrap();
        let table = fnv_script::FunctionTable::builtin().unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = Vec::with_capacity(6 + data.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(data.len() as u16).to_le_bytes());
            v.extend_from_slice(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(&id.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let grup = |label: [u8; 4], gtype: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(b"GRUP");
            v.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            v.extend_from_slice(&label);
            v.extend_from_slice(&gtype.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let mut hed = Vec::new();
        hed.extend_from_slice(&0.8f32.to_le_bytes());
        hed.extend_from_slice(&10u32.to_le_bytes());
        hed.extend_from_slice(&0x9000u32.to_le_bytes());
        let mut bytes = rec(b"TES4", 0, &sub(b"HEDR", &hed));

        let clas_id = 0x1D01u32;
        let guard_base = 0x1D02u32;
        let stat_base = 0x1D03u32;
        let mut clas_data = [0u8; 48];
        clas_data[40..44].copy_from_slice(&2u32.to_le_bytes()); // CLASS_FLAG_GUARD (bit 1)
        bytes.extend(grup(
            *b"CLAS",
            0,
            &rec(
                b"CLAS",
                clas_id,
                &[sub(b"EDID", b"SynthGuardClass\0"), sub(b"DATA", &clas_data)].concat(),
            ),
        ));
        bytes.extend(grup(
            *b"STAT",
            0,
            &rec(b"STAT", stat_base, &sub(b"EDID", b"SynthGuardParent\0")),
        ));
        bytes.extend(grup(
            *b"NPC_",
            0,
            &rec(
                b"NPC_",
                guard_base,
                &[sub(b"EDID", b"SynthGuardBase\0"), sub(b"CNAM", &clas_id.to_le_bytes())].concat(),
            ),
        ));

        let mut g_pos_data = [0u8; 24];
        g_pos_data[0..4].copy_from_slice(&77.0f32.to_le_bytes());
        g_pos_data[4..8].copy_from_slice(&88.0f32.to_le_bytes());
        let mut refs_other = Vec::new();
        for &(gid, parent) in guards {
            if let Some(p_ref) = parent {
                refs_other.extend(rec(
                    b"REFR",
                    p_ref,
                    &[sub(b"NAME", &stat_base.to_le_bytes()), sub(b"DATA", &[0u8; 24])].concat(),
                ));
            }
            let mut body = vec![
                sub(b"NAME", &guard_base.to_le_bytes()),
                sub(b"DATA", &g_pos_data),
            ];
            if let Some(p_ref) = parent {
                let mut xesp = [0u8; 8];
                xesp[0..4].copy_from_slice(&p_ref.to_le_bytes());
                body.push(sub(b"XESP", &xesp));
            }
            refs_other.extend(rec(b"ACHR", gid, &body.concat()));
        }

        let mut c_other = rec(b"CELL", cell_other, &sub(b"EDID", b"SynthGuardOtherCell\0"));
        c_other.extend(grup(
            cell_other.to_le_bytes(),
            6,
            &grup(cell_other.to_le_bytes(), 8, &refs_other),
        ));
        let c_crime = rec(b"CELL", cell_crime, &sub(b"EDID", b"SynthGuardCrimeCell\0"));
        bytes.extend(grup(*b"CELL", 0, &[c_other, c_crime].concat()));
        (bytes, schema, table, functions)
    }

    #[test]
    fn t119_alarm_ranks_live_guards_in_the_exterior_of_the_crime() {
        use crate::test_fixtures::placed;
        for base in [9200u32, 21000] {
            let home = base;
            let street = base + 1;
            let remote = base + 2;
            let first = FormId(base + 3);
            let second = FormId(base + 4);
            let (bytes, schema, table, functions) =
                build_c4_guard_alarm_plugin(home, street, &[(first.0, None), (second.0, None)]);
            let plugins = [fnv_esm::Plugin::parse(&bytes, "Postes.esm".into()).unwrap()];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut forms = fnv_sim::FormStore::build(&lo, &schema);
            let mut refs = fnv_sim::RefTable::build(&lo, &schema);
            let mut exit = placed(base + 5, base + 6, home);
            let partner = placed(base + 7, base + 6, street);
            forms.sigs.insert(exit.base, *b"DOOR");
            exit.teleport = Some(fnv_sim::refs::Teleport {
                door: partner.id, pos: [900., 0., 0.], rot: [0.; 3], no_alarm: false,
            });
            refs.by_cell.entry(FormId(home)).or_default().push(exit.id);
            refs.refs.insert(exit.id, exit);
            refs.refs.insert(partner.id, partner);
            refs.cell_world.insert(FormId(street), FormId(base + 8));
            refs.cell_world.insert(FormId(remote), FormId(base + 9));
            let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
            let world = fnv_sim::World::new(&forms, &refs, Default::default());
            let mut g = fnv_game::Game::new(&data, world, Default::default());
            let mut state = OblivionAiSystemState { player_cell_id: home, ..Default::default() };
            g.set_actor_place(first, Some(FormId(remote)), [900., 0., 0.], 0.).unwrap();
            g.set_actor_place(second, Some(FormId(street)), [50000., 0., 0.], 0.).unwrap();
            assert!(commit_interior_crime_alarm_guard(&mut g, &mut state, home, [0.; 3]).is_none());
            assert!(state.npcs.is_empty());
            g.set_actor_place(first, Some(FormId(street)), [200., 0., 0.], 0.).unwrap();
            g.set_actor_place(second, Some(FormId(street)), [990., 0., 0.], 0.).unwrap();
            assert_eq!(commit_interior_crime_alarm_guard(&mut g, &mut state, home, [0.; 3]), Some(second));
            assert_eq!(g.cell_of(first), Some(FormId(street)));
        }
    }

    #[test]
    fn t98_c4_m2_alarm_guard_skips_direct_and_xesp_disabled_guards_with_zero_materialization() {
        let cell_crime = 0x0D01u32;
        let cell_other = 0x0D02u32;
        let spawn_pos = [42.0f32, 99.0, 5.0];
        let g1 = 0x2D01u32;
        let g2 = 0x2D02u32;
        let parent_ref = 0x2D00u32;

        // Case 1: Direct `Disable` on lone guard (both active in-cell suppression check AND fallback).
        {
            let (bytes, schema, table, functions) =
                build_c4_guard_alarm_plugin(cell_crime, cell_other, &[(g1, None)]);
            let plugins = [fnv_esm::Plugin::parse(&bytes, "M2DirectAlone.esm".into()).unwrap()];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let forms = fnv_sim::FormStore::build(&lo, &schema);
            let refs = fnv_sim::RefTable::build(&lo, &schema);
            let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
            let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
            nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
            assert!(fnv_game::oblivion_systems::is_guard_actor(&game, FormId(g1)));
            game.world.set_enabled(FormId(g1), false).unwrap();
            assert!(!game.present(FormId(g1)));

            let mut state = OblivionAiSystemState::default();
            state.player_cell_id = cell_crime;
            state.player_pos = [300.0, 0.0, 0.0];
            // Even if the disabled guard has a stale entry in `state.npcs` inside `cell_crime`,
            // `has_awake_alarm_guard_in_cell` must NOT suppress the alarm!
            state.npcs.insert(
                FormId(g1),
                OblivionNpcAiState {
                    form_id: FormId(g1),
                    is_guard: true,
                    cell_id: cell_crime,
                    pos: [77.0, 88.0, 0.0],
                    ..Default::default()
                },
            );
            assert!(!state.has_awake_alarm_guard_in_cell(cell_crime, |id| game.present(id)));
            let picked = commit_interior_crime_alarm_guard(&mut game, &mut state, cell_crime, spawn_pos);
            assert_eq!(picked, None, "direct-disabled lone guard must never be selected");
            assert_eq!(game.cell_of(FormId(g1)), Some(FormId(cell_other)));
            assert_eq!(game.world.peek(FormId(g1)).map(|s| s.pos), Some([77.0, 88.0, 0.0]));
        }

        // Case 2: `XESP` enable-parent disable on lone guard -> ZERO pose change & ZERO materialization!
        {
            let (bytes, schema, table, functions) =
                build_c4_guard_alarm_plugin(cell_crime, cell_other, &[(g1, Some(parent_ref))]);
            let plugins = [fnv_esm::Plugin::parse(&bytes, "M2ParentAlone.esm".into()).unwrap()];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let forms = fnv_sim::FormStore::build(&lo, &schema);
            let refs = fnv_sim::RefTable::build(&lo, &schema);
            let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
            let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
            nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
            game.world.set_enabled(FormId(parent_ref), false).unwrap();
            assert!(!game.present(FormId(g1)));
            assert!(game.world.peek(FormId(g1)).is_none());

            let mut state = OblivionAiSystemState::default();
            state.player_cell_id = cell_crime;
            state.player_pos = [300.0, 0.0, 0.0];
            let picked = commit_interior_crime_alarm_guard(&mut game, &mut state, cell_crime, spawn_pos);
            assert_eq!(picked, None, "XESP-disabled lone guard must never be selected");
            assert!(
                game.world.peek(FormId(g1)).is_none(),
                "XESP-disabled guard must NOT be materialized in World"
            );
            assert!(!state.npcs.contains_key(&FormId(g1)));
            assert_eq!(game.cell_of(FormId(g1)), Some(FormId(cell_other)));
        }

        // Case 3: Direct `Disable` on guard 1 + valid guard 2 -> skips disabled guard 1 and selects guard 2!
        {
            let (bytes, schema, table, functions) =
                build_c4_guard_alarm_plugin(cell_crime, cell_other, &[(g1, None), (g2, None)]);
            let plugins = [fnv_esm::Plugin::parse(&bytes, "M2DirectSkip.esm".into()).unwrap()];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let forms = fnv_sim::FormStore::build(&lo, &schema);
            let refs = fnv_sim::RefTable::build(&lo, &schema);
            let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
            let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
            nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
            game.world.set_enabled(FormId(g1), false).unwrap();
            assert!(!game.present(FormId(g1)));
            assert!(game.present(FormId(g2)));

            let mut state = OblivionAiSystemState::default();
            state.player_cell_id = cell_crime;
            state.player_pos = [300.0, 0.0, 0.0];
            // Put disabled g1 in `state.npcs` too so BOTH active scan and fallback scan must skip it!
            state.npcs.insert(
                FormId(g1),
                OblivionNpcAiState {
                    form_id: FormId(g1),
                    is_guard: true,
                    cell_id: cell_other,
                    pos: [77.0, 88.0, 0.0],
                    ..Default::default()
                },
            );
            let picked = commit_interior_crime_alarm_guard(&mut game, &mut state, cell_crime, spawn_pos);
            assert_eq!(picked, Some(FormId(g2)), "must skip direct-disabled g1 and select valid g2");
            assert_eq!(game.cell_of(FormId(g1)), Some(FormId(cell_other)));
            assert_eq!(state.npcs[&FormId(g1)].cell_id, cell_other);
            assert_eq!(state.npcs[&FormId(g1)].pos, [77.0, 88.0, 0.0]);
            assert_eq!(
                game.world.peek(FormId(g2)).map(|s| (s.cell, s.pos)),
                Some((Some(FormId(cell_crime)), spawn_pos))
            );
            assert_eq!(state.npcs[&FormId(g2)].cell_id, cell_crime);
            assert_eq!(state.npcs[&FormId(g2)].pos, spawn_pos);
        }

        // Case 4: `XESP` enable-parent disable on guard 1 + valid guard 2 -> ZERO materialization on g1, selects g2!
        {
            let (bytes, schema, table, functions) = build_c4_guard_alarm_plugin(
                cell_crime,
                cell_other,
                &[(g1, Some(parent_ref)), (g2, None)],
            );
            let plugins = [fnv_esm::Plugin::parse(&bytes, "M2ParentSkip.esm".into()).unwrap()];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let forms = fnv_sim::FormStore::build(&lo, &schema);
            let refs = fnv_sim::RefTable::build(&lo, &schema);
            let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
            let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
            nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
            game.world.set_enabled(FormId(parent_ref), false).unwrap();
            assert!(!game.present(FormId(g1)));
            assert!(game.present(FormId(g2)));

            let mut state = OblivionAiSystemState::default();
            state.player_cell_id = cell_crime;
            state.player_pos = [300.0, 0.0, 0.0];
            let picked = commit_interior_crime_alarm_guard(&mut game, &mut state, cell_crime, spawn_pos);
            assert_eq!(picked, Some(FormId(g2)), "must skip XESP-disabled g1 and select valid g2");
            assert!(
                game.world.peek(FormId(g1)).is_none(),
                "XESP-disabled g1 must receive zero materialization"
            );
            assert!(!state.npcs.contains_key(&FormId(g1)));
            assert_eq!(
                game.world.peek(FormId(g2)).map(|s| (s.cell, s.pos)),
                Some((Some(FormId(cell_crime)), spawn_pos))
            );
            assert_eq!(state.npcs[&FormId(g2)].cell_id, cell_crime);
            assert_eq!(state.npcs[&FormId(g2)].pos, spawn_pos);
        }
    }

    #[test]
    fn t98_c5_m1b_rigless_same_space_follow_accumulates_progress_and_respects_64u_external_move() {
        let cell_src = 0x0E01u32;
        let cell_dst = 0x0E02u32;
        let actor_a = 0x2E01u32;
        let actor_b = 0x2E02u32;
        let pkg_pc = 0x3E01u32;
        let pkg_a = 0x3E02u32;
        let start_a = [100.0f32, 200.0, 10.0];
        let ext_a = [100.0f32, 264.0, 10.0]; // 64u external move (< 128u smoothing threshold!)
        let player_pos = [600.0f32, 200.0, 10.0]; // 500u east in same space -> clear walking route!
        let space_of = |c: u32| (c != 0).then_some(fnv_nav::Space::Interior(c));
        let active_space = fnv_nav::Space::Interior(cell_dst);

        let (bytes, schema, table, functions) =
            build_c3_follower_plugin(cell_src, cell_dst, None, actor_a, actor_b, pkg_pc, pkg_a);
        let plugins = [fnv_esm::Plugin::parse(&bytes, "M1bRiglessWalk.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
        let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
        game.evaluate_package(FormId(actor_a));
        game.evaluate_package(FormId(actor_b));

        // Authoritative SimState places rigless leader A in `cell_dst` at `start_a`, while
        // nested follower B starts in `cell_src` with persisted progress.
        {
            let wa = game.world.get(FormId(actor_a)).unwrap();
            wa.cell = Some(FormId(cell_dst));
            wa.pos = start_a;
        }
        let mut state = OblivionAiSystemState::default();
        state.player_cell_id = cell_dst;
        state.player_space = Some(active_space);
        state.player_pos = player_pos;
        state.npcs.insert(
            FormId(actor_b),
            OblivionNpcAiState {
                form_id: FormId(actor_b),
                cell_id: cell_src,
                space: Some(fnv_nav::Space::Interior(cell_src)),
                pos: [12.0, 34.0, 0.0],
                packages_completed: 6,
                completed_daily_packages: BTreeSet::from([FormId(0xC501)]),
                provoked: true,
                ..Default::default()
            },
        );

        // Run 8 consecutive rigless ticks with SimState UNCHANGED for A: A MUST accumulate
        // walking progress on every single tick rather than snapping back to `start_a`!
        let mut prev_x = start_a[0];
        let mut total_b_crossings = Vec::new();
        for tick in 0..8 {
            let crossings = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
            total_b_crossings.extend(crossings);
            let cur_x = state.npcs[&FormId(actor_a)].pos[0];
            assert!(
                cur_x > prev_x + 1.0,
                "tick {tick}: rigless same-space Follow must accumulate progress (prev_x={prev_x}, cur_x={cur_x})"
            );
            prev_x = cur_x;
        }
        let walked_dist = prev_x - start_a[0];
        assert!(
            walked_dist > 15.0,
            "8 consecutive rigless ticks must accumulate >15u forward progress, got {walked_dist}"
        );
        // Nested follower B must cross ONCE into `cell_dst` at A's real accumulated pose (> start_a.x)
        // with persisted progress intact!
        assert_eq!(total_b_crossings, vec![(FormId(actor_b), cell_src, cell_dst)]);
        let b_world_pos = game.world.peek(FormId(actor_b)).unwrap().pos;
        assert!(
            b_world_pos[0] > start_a[0],
            "nested follower B must land at leader A's walked pose, not stale start_a: {b_world_pos:?}"
        );
        assert_eq!(state.npcs[&FormId(actor_b)].packages_completed, 6);
        assert!(state.npcs[&FormId(actor_b)].completed_daily_packages.contains(&FormId(0xC501)));
        assert!(state.npcs[&FormId(actor_b)].provoked);

        // Now move leader A externally in SimState by 64u (< 128u threshold) along Y:
        // the genuinely changed SimState pose MUST be imported immediately on the next tick!
        {
            let wa = game.world.get(FormId(actor_a)).unwrap();
            wa.pos = ext_a;
        }
        let c_ext = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
        assert!(c_ext.is_empty());
        let after_ext = state.npcs[&FormId(actor_a)].pos;
        assert!(
            (after_ext[1] - ext_a[1]).abs() < 4.0 && after_ext[0] > ext_a[0],
            "external 64u SimState move must import immediately and then step forward: {after_ext:?}"
        );
        // Following tick with SimState still at `ext_a` continues accumulating from `after_ext`!
        let _ = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
        let after_ext2 = state.npcs[&FormId(actor_a)].pos;
        assert!(
            after_ext2[0] > after_ext[0] + 1.0,
            "walking must continue accumulating after external 64u move: {after_ext:?} -> {after_ext2:?}"
        );

        // Drawn/rigged 64u smoothing control remains intact!
        let mut drawn = OblivionNpcAiState {
            form_id: FormId(0x2E99),
            cell_id: cell_dst,
            space: Some(active_space),
            pos: start_a,
            ..Default::default()
        };
        assert!(!sync_external_pose_in_space(&mut drawn, Some(active_space), cell_dst, ext_a));
        assert_eq!(drawn.pos, start_a, "drawn actor must retain 128u smoothing policy");
    }

    #[test]
    fn t98_c6_m1c_rig_handoff_preserves_over_128u_walk_and_honors_external_move() {
        let cell_src = 0x0F01u32;
        let cell_dst = 0x0F02u32;
        let actor_a = 0x2F01u32;
        let actor_b = 0x2F02u32;
        let pkg_pc = 0x3F01u32;
        let pkg_a = 0x3F02u32;
        let start_a = [100.0f32, 200.0, 10.0];
        let player_pos = [600.0f32, 200.0, 10.0];
        let space_of = |c: u32| (c != 0).then_some(fnv_nav::Space::Interior(c));
        let active_space = fnv_nav::Space::Interior(cell_dst);

        // Helper exercising the EXACT shared drawn registration + writeback path used by
        // `oblivion_ai.rs` with zero further AI walking (`dt` movement = 0).
        let run_drawn_handoff_tick = |game: &mut fnv_game::Game<'_>,
                                      state: &mut OblivionAiSystemState,
                                      fid: FormId,
                                      rig_pos: &mut [f32; 3]|
         -> (DrawnPoseSyncOutcome, usize) {
            let live = game.world.peek(fid).map(|st| (st.cell, st.pos));
            let placed = game.world.placed.get(fid).map(|p| (p.cell, p.pos));
            let teleported = game.teleported.contains(&fid);
            let (resolved_cell, auth_pos) =
                crate::pilot::resolve_actor_pos(live, placed, teleported)
                    .map(|(c, pos)| (c.map(|id| id.0), pos))
                    .unwrap_or((None, *rig_pos));
            let npc_space = resolved_cell.and_then(&space_of);
            let is_present = game.present(fid);
            let entry = state.hydrate_or_insert_npc(fid, || OblivionNpcAiState {
                form_id: fid,
                cell_id: resolved_cell.unwrap_or(0),
                space: npc_space,
                pos: auth_pos,
                last_imported_sim_pose: resolved_cell.map(|cid| (cid, npc_space, auth_pos)),
                ..Default::default()
            });
            let is_poisoned = placed
                .map(|(_, p)| p)
                .is_some_and(|p| crate::pilot::is_corrupted_origin_pose(entry.pos, p));
            let mut writes = 0usize;
            let outcome = sync_drawn_actor_pose(
                entry,
                resolved_cell,
                npc_space,
                auth_pos,
                is_present,
                is_poisoned,
                |walked_cell, walked_space, walked_pos| {
                    if !game.present(fid) {
                        return None;
                    }
                    let Ok(nw) = game.world.get(fid) else {
                        return None;
                    };
                    nw.pos = walked_pos;
                    if matches!(walked_space, Some(fnv_nav::Space::World(_))) {
                        nw.cell = Some(FormId(walked_cell));
                    }
                    writes += 1;
                    Some(walked_cell)
                },
            );
            if matches!(
                outcome,
                DrawnPoseSyncOutcome::PublishedRiglessWalk | DrawnPoseSyncOutcome::AdoptedExternalMove
            ) {
                *rig_pos = entry.pos;
            }
            (outcome, writes)
        };

        // Case 1: Walk rigless > 150u (> 128u reset threshold!) with unchanged SimState,
        // then run the shared drawn handoff + sync path TWICE with NO new movement!
        {
            let (bytes, schema, table, functions) =
                build_c3_follower_plugin(cell_src, cell_dst, None, actor_a, actor_b, pkg_pc, pkg_a);
            let plugins = [fnv_esm::Plugin::parse(&bytes, "M1cHandoff.esm".into()).unwrap()];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let forms = fnv_sim::FormStore::build(&lo, &schema);
            let refs = fnv_sim::RefTable::build(&lo, &schema);
            let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
            let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
            nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
            game.evaluate_package(FormId(actor_a));
            game.evaluate_package(FormId(actor_b));
            {
                let wa = game.world.get(FormId(actor_a)).unwrap();
                wa.cell = Some(FormId(cell_dst));
                wa.pos = start_a;
            }
            let mut state = OblivionAiSystemState::default();
            state.player_cell_id = cell_dst;
            state.player_space = Some(active_space);
            state.player_pos = player_pos;

            for _ in 0..70 {
                let _ = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
            }
            let walked_pos = state.npcs[&FormId(actor_a)].pos;
            assert!(
                walked_pos[0] > start_a[0] + 150.0,
                "must walk > 150u (> 128u threshold) rigless before handoff: {walked_pos:?}"
            );
            assert_eq!(game.world.peek(FormId(actor_a)).unwrap().pos, start_a);
            assert!(state.npcs[&FormId(actor_a)].rigless_pose_pending_handoff);

            // Drawn Tick 1 (first rig handoff, rig initially spawned at stale `start_a`):
            let mut rig_pos = start_a;
            let (out1, writes1) =
                run_drawn_handoff_tick(&mut game, &mut state, FormId(actor_a), &mut rig_pos);
            assert_eq!(out1, DrawnPoseSyncOutcome::PublishedRiglessWalk);
            assert_eq!(writes1, 1);
            assert_eq!(state.npcs[&FormId(actor_a)].pos, walked_pos);
            assert_eq!(rig_pos, walked_pos, "rig transform must receive >150u walked pose");
            assert_eq!(
                game.world.peek(FormId(actor_a)).unwrap().pos,
                walked_pos,
                "SimState must receive >150u walked pose"
            );
            assert!(!state.npcs[&FormId(actor_a)].rigless_pose_pending_handoff);

            // Drawn Tick 2 (continuing drawn tick, still ZERO new movement -> NEVER snaps back!):
            let (out2, writes2) =
                run_drawn_handoff_tick(&mut game, &mut state, FormId(actor_a), &mut rig_pos);
            assert_eq!(out2, DrawnPoseSyncOutcome::Normal);
            assert_eq!(writes2, 0);
            assert_eq!(state.npcs[&FormId(actor_a)].pos, walked_pos);
            assert_eq!(rig_pos, walked_pos);
            assert_eq!(game.world.peek(FormId(actor_a)).unwrap().pos, walked_pos);

            // Continuing drawn smoothing control: a 64u SimState drift on a continuing drawn
            // tick still honors the 128u smoothing policy!
            let drifted = [walked_pos[0] + 64.0, walked_pos[1], walked_pos[2]];
            game.world.get(FormId(actor_a)).unwrap().pos = drifted;
            let (out3, writes3) =
                run_drawn_handoff_tick(&mut game, &mut state, FormId(actor_a), &mut rig_pos);
            assert_eq!(out3, DrawnPoseSyncOutcome::Normal);
            assert_eq!(writes3, 0);
            assert_eq!(
                state.npcs[&FormId(actor_a)].pos, walked_pos,
                "continuing drawn actor must preserve 128u smoothing policy"
            );
        }

        // Case 2: Genuinely changed SimState pose at handoff (even <128u from walked pose!)
        // is adopted cleanly instead of overwritten by stale walked pose!
        {
            let (bytes, schema, table, functions) =
                build_c3_follower_plugin(cell_src, cell_dst, None, actor_a, actor_b, pkg_pc, pkg_a);
            let plugins = [fnv_esm::Plugin::parse(&bytes, "M1cExtHandoff.esm".into()).unwrap()];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let forms = fnv_sim::FormStore::build(&lo, &schema);
            let refs = fnv_sim::RefTable::build(&lo, &schema);
            let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
            let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
            nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
            game.evaluate_package(FormId(actor_a));
            {
                let wa = game.world.get(FormId(actor_a)).unwrap();
                wa.cell = Some(FormId(cell_dst));
                wa.pos = start_a;
            }
            let mut state = OblivionAiSystemState::default();
            state.player_cell_id = cell_dst;
            state.player_space = Some(active_space);
            state.player_pos = player_pos;
            for _ in 0..70 {
                let _ = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
            }
            let walked_pos = state.npcs[&FormId(actor_a)].pos;
            assert!(walked_pos[0] > start_a[0] + 150.0);

            // External script moves SimState to `ext_pos` (within 64u of walked_pos, distinct from start_a)!
            let ext_pos = [walked_pos[0] - 40.0, walked_pos[1] + 48.0, walked_pos[2]];
            game.world.get(FormId(actor_a)).unwrap().pos = ext_pos;

            let mut rig_pos = start_a;
            let (out, writes) =
                run_drawn_handoff_tick(&mut game, &mut state, FormId(actor_a), &mut rig_pos);
            assert_eq!(out, DrawnPoseSyncOutcome::AdoptedExternalMove);
            assert_eq!(writes, 0);
            assert_eq!(state.npcs[&FormId(actor_a)].pos, ext_pos);
            assert_eq!(rig_pos, ext_pos);
            assert_eq!(game.world.peek(FormId(actor_a)).unwrap().pos, ext_pos);
        }

        // Case 3: Disabled actor (direct Disable AND XESP enable-parent) at handoff performs
        // ZERO SimState writes and ZERO rig updates!
        for use_parent in [false, true] {
            let parent_ref = use_parent.then_some(0x2F00u32);
            let (bytes, schema, table, functions) = build_c3_follower_plugin(
                cell_src,
                cell_dst,
                parent_ref,
                actor_a,
                actor_b,
                pkg_pc,
                pkg_a,
            );
            let plugins = [fnv_esm::Plugin::parse(&bytes, "M1cDisabled.esm".into()).unwrap()];
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let forms = fnv_sim::FormStore::build(&lo, &schema);
            let refs = fnv_sim::RefTable::build(&lo, &schema);
            let data = fnv_game::data::GameData::build(&lo, &schema, table, &functions, &refs);
            let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
            nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(&data, world, fnv_game::game::GameConfig::default());
            game.evaluate_package(FormId(actor_a));
            {
                let wa = game.world.get(FormId(actor_a)).unwrap();
                wa.cell = Some(FormId(cell_dst));
                wa.pos = start_a;
            }
            let mut state = OblivionAiSystemState::default();
            state.player_cell_id = cell_dst;
            state.player_space = Some(active_space);
            state.player_pos = player_pos;
            for _ in 0..70 {
                let _ = run_rigless_host_tick(&mut game, &mut state, active_space, space_of);
            }
            assert!(state.npcs[&FormId(actor_a)].pos[0] > start_a[0] + 150.0);

            if let Some(p_ref) = parent_ref {
                game.world.set_enabled(FormId(p_ref), false).unwrap();
            } else {
                game.world.set_enabled(FormId(actor_a), false).unwrap();
            }
            assert!(!game.present(FormId(actor_a)));

            let mut rig_pos = start_a;
            let (out, writes) =
                run_drawn_handoff_tick(&mut game, &mut state, FormId(actor_a), &mut rig_pos);
            assert_eq!(out, DrawnPoseSyncOutcome::Normal);
            assert_eq!(writes, 0, "disabled actor handoff must perform zero SimState writes");
            assert_eq!(rig_pos, start_a, "disabled actor handoff must not move rig");
            assert_eq!(game.world.peek(FormId(actor_a)).unwrap().pos, start_a);
        }
    }

    #[test]
    fn t131_space_portal_index_indexed_matches_unindexed_scan() {
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .unwrap();
        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((data.len() as u16).to_le_bytes());
            v.extend(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, body: &[u8]| {
            let mut v = sig.to_vec();
            v.extend((body.len() as u32).to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(id.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };
        let group = |label: [u8; 4], ty: u32, body: &[u8]| {
            let mut v = b"GRUP".to_vec();
            v.extend(((body.len() + 20) as u32).to_le_bytes());
            v.extend(label);
            v.extend(ty.to_le_bytes());
            v.extend([0u8; 4]);
            v.extend(body);
            v
        };
        let b = 0xD400u32;
        let door_base = b + 1;
        let cell_a = b + 2;
        let cell_b = b + 3;
        let door_ab = b + 4;
        let door_ba = b + 5;
        let h = sub(
            b"HEDR",
            &[1f32.to_le_bytes(), 1u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
        );
        let mut bytes = rec(b"TES4", 0, &h);
        bytes[8] = 1;
        bytes.extend(group(*b"DOOR", 0, &rec(b"DOOR", door_base, &sub(b"EDID", b"T131Door\0"))));
        let make_door = |id: u32, to: u32| {
            let body = [
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"DATA", &[0u8; 24]),
                sub(b"XTEL", &[&to.to_le_bytes()[..], &[0u8; 24]].concat()),
            ]
            .concat();
            rec(b"REFR", id, &body)
        };
        let make_cell = |cid: u32, child: &[u8]| {
            [
                rec(b"CELL", cid, &sub(b"DATA", &[1])),
                group(cid.to_le_bytes(), 6, &group(cid.to_le_bytes(), 9, child)),
            ]
            .concat()
        };
        bytes.extend(group(
            *b"CELL",
            0,
            &[make_cell(cell_a, &make_door(door_ab, door_ba)), make_cell(cell_b, &make_door(door_ba, door_ab))].concat(),
        ));

        let plugins = [fnv_esm::Plugin::parse(&bytes, "T131PortalIdx.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let mut refs_idx = fnv_sim::RefTable::build(&lo, &schema);
        assert!(
            refs_idx.indexes_current(),
            "RefTable::build must produce current derived indexes"
        );
        // Inject an aggregate worldspace key into `teleport_refs` (mimicking `from_index`
        // exterior world entries) to prove `SpacePortalIndex::build` ignores non-cell keys.
        refs_idx.teleport_refs.insert(FormId(0x3C), vec![FormId(door_ab)]);
        // Compare against a freshly built table whose `refs` was directly mutated (e.g. via
        // `get_mut`), which must automatically invalidate `indexes_current()` without any
        // manual boolean toggle and match the indexed build identically!
        let mut refs_raw = fnv_sim::RefTable::build(&lo, &schema);
        let _ = refs_raw.refs.get_mut(&FormId(door_ab));
        assert!(
            !refs_raw.indexes_current(),
            "direct RefTable.refs mutation must automatically invalidate derived indexes"
        );

        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let table1 = fnv_script::FunctionTable::oblivion_builtin().unwrap();
        let table2 = fnv_script::FunctionTable::oblivion_builtin().unwrap();
        let data_idx = fnv_game::data::GameData::build(&lo, &schema, table1, &functions, &refs_idx);
        let data_raw = fnv_game::data::GameData::build(&lo, &schema, table2, &functions, &refs_raw);
        let game_idx = fnv_game::Game::new(
            &data_idx,
            fnv_sim::World::new(&forms, &refs_idx, fnv_sim::SimConfig::default()),
            fnv_game::game::GameConfig::default(),
        );
        let game_raw = fnv_game::Game::new(
            &data_raw,
            fnv_sim::World::new(&forms, &refs_raw, fnv_sim::SimConfig::default()),
            fnv_game::game::GameConfig::default(),
        );

        let a = SpacePortalIndex::build(&game_idx);
        let b_idx = SpacePortalIndex::build(&game_raw);
        assert_eq!(a.by_space_dest, b_idx.by_space_dest);
        assert_eq!(a.out_neighbors, b_idx.out_neighbors);
        assert_eq!(a.reverse_by_dest, b_idx.reverse_by_dest);
        assert_eq!(a.by_partner, b_idx.by_partner);
        assert_eq!(a.by_cell_doors, b_idx.by_cell_doors);
        assert!(!a.by_cell_doors.contains_key(&FormId(0x3C)));
        assert_eq!(a.by_cell_doors.len(), 2);

        // Cycle-2 M2 regression: mutate a `from_index` RefTable directly (add a brand-new
        // actor ref + give a new REFR an XTEL teleport without manually clearing any flag)
        // and prove both `RefTable` queries and `SpacePortalIndex::build` observe it live!
        let mut refs_mut = fnv_sim::RefTable::build(&lo, &schema);
        assert!(refs_mut.indexes_current());
        let new_actor = FormId(b + 50);
        let mut actor_pr = refs_mut.refs.get(&FormId(door_ab)).unwrap().clone();
        actor_pr.id = new_actor;
        actor_pr.sig = *b"ACHR";
        actor_pr.teleport = None;
        actor_pr.cell = Some(FormId(cell_a));
        refs_mut.refs.insert(new_actor, actor_pr);
        refs_mut.by_cell.entry(FormId(cell_a)).or_default().push(new_actor);
        assert!(
            !refs_mut.indexes_current(),
            "inserting an actor into RefTable.refs must automatically invalidate derived indexes"
        );
        assert!(refs_mut.actor_refs().is_none());
        assert!(refs_mut.actors_in_cell(FormId(cell_a)).is_none());
        // Add a brand-new XTEL door pair directly via `refs.insert` + `by_cell` (not in `teleport_refs`)!
        let extra_door = FormId(b + 51);
        let mut door_pr = refs_mut.refs.get(&FormId(door_ab)).unwrap().clone();
        door_pr.id = extra_door;
        door_pr.cell = Some(FormId(cell_a));
        refs_mut.refs.insert(extra_door, door_pr);
        refs_mut.by_cell.entry(FormId(cell_a)).or_default().push(extra_door);
        let table3 = fnv_script::FunctionTable::oblivion_builtin().unwrap();
        let data_mut = fnv_game::data::GameData::build(&lo, &schema, table3, &functions, &refs_mut);
        let mut game_mut = fnv_game::Game::new(
            &data_mut,
            fnv_sim::World::new(&forms, &refs_mut, fnv_sim::SimConfig::default()),
            fnv_game::game::GameConfig::default(),
        );
        game_mut.set_loaded([FormId(cell_a)].into_iter().collect());
        let portal_mut = SpacePortalIndex::build(&game_mut);
        assert!(
            portal_mut.by_cell_doors[&FormId(cell_a)].contains(&extra_door),
            "SpacePortalIndex::build must immediately discover a post-build XTEL mutation"
        );
        // Also test giving an EXISTING REFR a brand-new XTEL via `refs.get_mut` alone!
        let mut refs_xtel = fnv_sim::RefTable::build(&lo, &schema);
        let mut dummy_ref = refs_xtel.refs.get(&FormId(door_ab)).unwrap().clone();
        let new_tp_door = FormId(b + 52);
        dummy_ref.id = new_tp_door;
        dummy_ref.teleport = None;
        refs_xtel.refs.insert(new_tp_door, dummy_ref);
        refs_xtel.by_cell.entry(FormId(cell_a)).or_default().push(new_tp_door);
        let tp_val = refs_xtel.refs.get(&FormId(door_ab)).unwrap().teleport;
        refs_xtel.refs.get_mut(&new_tp_door).unwrap().teleport = tp_val;
        assert!(!refs_xtel.indexes_current());
        let table4 = fnv_script::FunctionTable::oblivion_builtin().unwrap();
        let data_xtel = fnv_game::data::GameData::build(&lo, &schema, table4, &functions, &refs_xtel);
        let game_xtel = fnv_game::Game::new(
            &data_xtel,
            fnv_sim::World::new(&forms, &refs_xtel, fnv_sim::SimConfig::default()),
            fnv_game::game::GameConfig::default(),
        );
        let portal_xtel = SpacePortalIndex::build(&game_xtel);
        assert!(
            portal_xtel.by_cell_doors[&FormId(cell_a)].contains(&new_tp_door),
            "giving an existing REFR a new XTEL via get_mut must immediately appear in SpacePortalIndex"
        );
        // Cycle-3 M2 end-to-end check: equal-size `PlacedRefs` replacement (same `mutation_gen`
        // and `by_cell`) where `door_ab`'s partner is swapped MUST invalidate derived indexes
        // and rebuild `SpacePortalIndex` from the replacement table's live `refs`!
        let mut refs_swap_a = fnv_sim::RefTable::build(&lo, &schema);
        let mut refs_swap_b = fnv_sim::RefTable::build(&lo, &schema);
        assert_eq!(refs_swap_a.refs.mutation_gen(), refs_swap_b.refs.mutation_gen());
        refs_swap_b.refs.get_mut(&FormId(door_ab)).unwrap().teleport = None;
        // Make `refs_swap_a` have the same `mutation_gen`? Even with identical build-time
        // `mutation_gen` (using a fresh build with different content), `instance_id` differs:
        let refs_swap_b_fresh = fnv_sim::RefTable::build(&lo, &schema);
        assert_eq!(
            refs_swap_a.refs.mutation_gen(),
            refs_swap_b_fresh.refs.mutation_gen()
        );
        refs_swap_a.refs = refs_swap_b_fresh.refs;
        assert!(
            !refs_swap_a.indexes_current(),
            "equal-size PlacedRefs replacement with identical mutation_gen must invalidate indexes"
        );
        // And replacing with `refs_swap_b` (where `door_ab` lost its XTEL) must drop `door_ab`!
        refs_swap_a.refs = refs_swap_b.refs;
        let table5 = fnv_script::FunctionTable::oblivion_builtin().unwrap();
        let data_swap = fnv_game::data::GameData::build(&lo, &schema, table5, &functions, &refs_swap_a);
        let game_swap = fnv_game::Game::new(
            &data_swap,
            fnv_sim::World::new(&forms, &refs_swap_a, fnv_sim::SimConfig::default()),
            fnv_game::game::GameConfig::default(),
        );
        let portal_swap = SpacePortalIndex::build(&game_swap);
        assert!(
            !portal_swap
                .by_cell_doors
                .get(&FormId(cell_a))
                .is_some_and(|v| v.contains(&FormId(door_ab))),
            "SpacePortalIndex::build must read live replacement refs instead of stale teleport_refs"
        );
    }
}

#[cfg(test)]
mod t125_tests;
#[cfg(test)]
mod t141a_tests;
#[cfg(test)]
mod t135_tests;
#[cfg(test)]
mod t137b_tests;

#[cfg(test)]
#[test]
fn t143c_travel_snap_keeps_marker_precision_and_sealed_divider() {
    let marker = [210., 400., 0.];
    let tail = [204., 400., 0.];
    let step = |feet: &mut [f32; 3], dt| {
        step_along_waypoints_inner(
            feet,
            &[tail],
            &mut 0,
            100.,
            dt,
            8.,
            FinalArrival::TravelPoint { radius: 8., marker },
        )
    };
    assert!(step(&mut [210. - 7.99, 400., 0.], 0.001));
    assert!(!step(&mut [210. - 8.01, 400., 0.], 0.001));
    let mut feet = [197., 400., 0.];
    assert!(!step(&mut feet, 0.02));
    assert!(feet[0] > 197.);
    assert!(step(&mut feet, 0.1));
    assert!(Vec3::from(feet).distance(marker.into()) <= 8.);
    let mut phys = nvf_play::phys::PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
    phys.reset(nvf_play::phys::cells::Space::Interior(517));
    phys.world
        .add_static_box(818, [180., 400., -10.], [160., 150., 10.]);
    phys.world
        .add_static_box(819, [200., 400., 70.], [2., 100., 80.]);
    phys.world.update_queries();
    let hit =
        crate::locomotion::step_npc_swept(&mut phys, [150., 400., 0.], tail, 22., 128., &[], &[]);
    assert!(hit.pos[0] < 198.);
    assert!(Vec3::from(hit.pos).distance(marker.into()) > 8.);
}

#[cfg(test)]
mod t146a_tests;

#[cfg(test)]
mod t155b_tests;

pub mod gravity;
#[cfg(test)]
mod t156b_tests;

#[cfg(test)]
mod t158a_tests;

#[cfg(test)]
mod social_tests;

#[cfg(test)]
mod w2_lane_b_tests {
    use super::*;

    #[test]
    fn w2_bug4_game_detection_gates_acquisition_and_lost_sight_decays() {
        let mut state = OblivionAiSystemState::default();
        state.player_cell_id = 0x100;
        state.player_pos = [0.0, 0.0, 0.0];
        state.use_game_detection = true;
        state.combat_detection_lost_secs = Some(2.0);

        let foe = FormId(0x5001);
        let npc = OblivionNpcAiState {
            form_id: foe,
            cell_id: 0x100,
            pos: [250.0, 0.0, 0.0],
            aggression: 100,
            confidence: 100,
            is_creature: true,
            ..Default::default()
        };
        state.npcs.insert(foe, npc);

        let no_controls = |_id: FormId| (false, false);
        let empty_set = BTreeSet::new();
        let empty_dz = std::collections::HashMap::new();
        let empty_stands = BTreeMap::new();
        let mut dummy_plan = |_g: &BTreeMap<u32, PathGrid>, _id: FormId, _c: u32, _f: [f32; 3], to: [f32; 3], _b: &[([f32; 3], [f32; 3], f32)], _af: bool| {
            (None, "classic_pgrd", to, false)
        };

        // Undetected in Game::detection -> stays out of combat despite 250u proximity.
        step_scripted_ai_with_planner(
            &mut state,
            0.1,
            &no_controls,
            false,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut dummy_plan,
        );
        assert!(!state.npcs[&foe].combat_target_player);

        // Once Game::detection marks the player Detected -> engages.
        state.detection_player_detected.insert(foe);
        step_scripted_ai_with_planner(
            &mut state,
            0.1,
            &no_controls,
            false,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut dummy_plan,
        );
        assert!(state.npcs[&foe].combat_target_player);

        // Breaking LOS behind a wall decays combat_target_player after lost_secs.
        state.detection_player_detected.clear();
        let mut los_blocked = BTreeSet::new();
        los_blocked.insert(foe);
        for _ in 0..25 {
            step_scripted_ai_with_planner(
                &mut state,
                0.1,
                &no_controls,
                false,
                false,
                &los_blocked,
                &empty_set,
                96.0,
                &empty_dz,
                &empty_stands,
                &mut dummy_plan,
            );
        }
        assert!(!state.npcs[&foe].combat_target_player);
    }

    #[test]
    fn w2_bug4_clear_los_lost_detection_chases_last_known_pos_and_decays() {
        let mut state = OblivionAiSystemState::default();
        state.player_cell_id = 0x100;
        state.player_pos = [0.0, 0.0, 0.0];
        state.use_game_detection = true;
        state.combat_detection_lost_secs = Some(0.5); // subsecond override respected directly

        let foe = FormId(0x5011);
        state.npcs.insert(
            foe,
            OblivionNpcAiState {
                form_id: foe,
                cell_id: 0x100,
                pos: [600.0, 0.0, 0.0],
                aggression: 100,
                confidence: 100,
                is_creature: true,
                ..Default::default()
            },
        );
        state.detection_player_detected.insert(foe);

        let no_controls = |_id: FormId| (false, false);
        let empty_set = BTreeSet::new();
        let empty_dz = std::collections::HashMap::new();
        let empty_stands = BTreeMap::new();
        let recorded_goals = std::cell::RefCell::new(Vec::<[f32; 3]>::new());
        let mut record_plan = |_g: &BTreeMap<u32, PathGrid>, _id: FormId, _c: u32, _f: [f32; 3], to: [f32; 3], _b: &[([f32; 3], [f32; 3], f32)], _af: bool| {
            recorded_goals.borrow_mut().push(to);
            (None, "classic_pgrd", to, false)
        };

        // Step 1: Detected at [0, 0, 0] -> engages and records last_known_player_pos.
        step_scripted_ai_with_planner(
            &mut state,
            0.1,
            &no_controls,
            false,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut record_plan,
        );
        assert!(state.npcs[&foe].combat_target_player);
        assert_eq!(state.npcs[&foe].last_known_player_pos, Some([0.0, 0.0, 0.0]));

        // Step 2: Player moves to [0, 400, 0] and loses Game::detection WITH CLEAR LOS
        // (empty los_blocked). Expire repath cooldown so the planner must actually run
        // during lost-detection pursuit and prove it targets last_known_player_pos rather
        // than live player_pos.
        state.detection_player_detected.clear();
        state.player_pos = [0.0, 400.0, 0.0];
        state.npcs.get_mut(&foe).unwrap().combat_repath_cooldown = 0.0;
        recorded_goals.borrow_mut().clear();
        for _ in 0..3 {
            step_scripted_ai_with_planner(
                &mut state,
                0.1,
                &no_controls,
                false,
                false,
                &empty_set,
                &empty_set,
                96.0,
                &empty_dz,
                &empty_stands,
                &mut record_plan,
            );
        }
        assert!(state.npcs[&foe].combat_target_player);
        assert!(state.npcs[&foe].lost_sight_timer > 0.25);
        assert_eq!(state.npcs[&foe].last_known_player_pos, Some([0.0, 0.0, 0.0]));
        assert!(
            !recorded_goals.borrow().is_empty(),
            "planner must be invoked during lost-detection pursuit so goal assertions are non-vacuous"
        );
        assert!(
            recorded_goals.borrow().iter().all(|g| (g[1] - 0.0).abs() < 1e-3),
            "undetected clear-LOS actor must pursue last_known_player_pos, not live player_pos: {:?}",
            recorded_goals.borrow()
        );

        // Step 3: Remaining 0.3s exhausts the 0.5s subsecond timer and drops combat.
        for _ in 0..3 {
            step_scripted_ai_with_planner(
                &mut state,
                0.1,
                &no_controls,
                false,
                false,
                &empty_set,
                &empty_set,
                96.0,
                &empty_dz,
                &empty_stands,
                &mut record_plan,
            );
        }
        assert!(!state.npcs[&foe].combat_target_player);
    }

    #[test]
    fn w2_bug4_undetected_ranged_nearby_melee_and_missing_last_known_pos_do_not_track_live_player() {
        let no_controls = |_id: FormId| (false, false);
        let empty_set = BTreeSet::new();
        let empty_dz = std::collections::HashMap::new();
        let empty_stands = BTreeMap::new();

        // 1. Undetected ranged combatant & loaded bow: must NOT turn toward moved live player.
        let mut ranged_state = OblivionAiSystemState::default();
        ranged_state.player_cell_id = 0x100;
        ranged_state.player_pos = [0.0, 500.0, 0.0]; // moved to +Y
        ranged_state.use_game_detection = true;
        ranged_state.combat_detection_lost_secs = Some(5.0);
        let archer = FormId(0x5021);
        let mage = FormId(0x5022);
        ranged_state.npcs.insert(
            archer,
            OblivionNpcAiState {
                form_id: archer,
                cell_id: 0x100,
                pos: [0.0, 0.0, 0.0],
                heading: std::f32::consts::FRAC_PI_2, // facing +X
                has_heading: true,
                aggression: 100,
                confidence: 100,
                combat_target_player: true,
                last_known_player_pos: Some([500.0, 0.0, 0.0]), // last seen at +X
                ..Default::default()
            },
        );
        ranged_state.loaded_bows.insert(archer, true);
        ranged_state.npcs.insert(
            mage,
            OblivionNpcAiState {
                form_id: mage,
                cell_id: 0x100,
                pos: [0.0, 0.0, 0.0],
                heading: std::f32::consts::FRAC_PI_2, // facing +X
                has_heading: true,
                aggression: 100,
                confidence: 100,
                combat_target_player: true,
                last_known_player_pos: Some([500.0, 0.0, 0.0]), // last seen at +X
                ..Default::default()
            },
        );
        ranged_state.ranged_combatants.insert(mage);
        let ranged_goals = std::cell::RefCell::new(Vec::<[f32; 3]>::new());
        let mut ranged_plan = |_g: &BTreeMap<u32, PathGrid>, _id: FormId, _c: u32, _f: [f32; 3], to: [f32; 3], _b: &[([f32; 3], [f32; 3], f32)], _af: bool| {
            ranged_goals.borrow_mut().push(to);
            (None, "classic_pgrd", to, false)
        };
        step_scripted_ai_with_planner(
            &mut ranged_state,
            0.2,
            &no_controls,
            false,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut ranged_plan,
        );
        // Mage stays facing +X (~FRAC_PI_2), never turning toward live +Y (0.0 rad).
        assert!(
            (ranged_state.npcs[&mage].heading - std::f32::consts::FRAC_PI_2).abs() < 1e-3,
            "undetected ranged combatant turned toward live player: {}",
            ranged_state.npcs[&mage].heading
        );
        // Loaded bow does not hold a live-aim lock at +Y; any planned chase targets +X.
        assert!(
            !ranged_goals.borrow().is_empty()
                && ranged_goals.borrow().iter().all(|g| (g[0] - 500.0).abs() < 1e-3 && g[1].abs() < 1e-3),
            "undetected loaded-bow combatant chased live player instead of last_known_player_pos: {:?}",
            ranged_goals.borrow()
        );

        // 2. Undetected nearby melee: must NOT initiate a new melee windup, while an
        // already-committed windup completes cleanly into recovery without dealing damage.
        let mut melee_state = OblivionAiSystemState::default();
        melee_state.player_cell_id = 0x100;
        melee_state.player_pos = [40.0, 0.0, 0.0]; // well inside HOSTILE_MELEE_STRIKE_RANGE
        melee_state.use_game_detection = true;
        melee_state.combat_detection_lost_secs = Some(5.0);
        let idle_melee = FormId(0x5023);
        let committed_melee = FormId(0x5024);
        melee_state.npcs.insert(
            idle_melee,
            OblivionNpcAiState {
                form_id: idle_melee,
                cell_id: 0x100,
                pos: [0.0, 0.0, 0.0],
                aggression: 100,
                confidence: 100,
                combat_target_player: true,
                last_known_player_pos: Some([300.0, 0.0, 0.0]),
                ..Default::default()
            },
        );
        melee_state.npcs.insert(
            committed_melee,
            OblivionNpcAiState {
                form_id: committed_melee,
                cell_id: 0x100,
                pos: [0.0, 0.0, 0.0],
                aggression: 100,
                confidence: 100,
                combat_target_player: true,
                attack_windup_active: true,
                attack_windup_remaining: 0.05,
                burst_swings_left: 2,
                last_known_player_pos: Some([40.0, 0.0, 0.0]),
                ..Default::default()
            },
        );
        let mut noop_plan = |_g: &BTreeMap<u32, PathGrid>, _id: FormId, _c: u32, _f: [f32; 3], to: [f32; 3], _b: &[([f32; 3], [f32; 3], f32)], _af: bool| {
            (None, "classic_pgrd", to, false)
        };
        step_scripted_ai_with_planner(
            &mut melee_state,
            0.1,
            &no_controls,
            false,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut noop_plan,
        );
        assert!(
            melee_state.pending_melee_windups.is_empty(),
            "undetected nearby melee actor must not initiate a fresh windup"
        );
        assert!(
            melee_state.pending_melee_attacks.is_empty(),
            "committed swing completing after losing detection must whiff cleanly"
        );
        assert!(!melee_state.npcs[&committed_melee].attack_windup_active);
        assert!(melee_state.npcs[&committed_melee].combat_attack_cooldown > 0.0);

        // 3. Missing last_known_player_pos while undetected: must NOT chase or face live player.
        let mut blind_state = OblivionAiSystemState::default();
        blind_state.player_cell_id = 0x100;
        blind_state.player_pos = [0.0, 400.0, 0.0];
        blind_state.use_game_detection = true;
        blind_state.combat_detection_lost_secs = Some(0.0); // explicit 0.0 override drops immediately
        let blind = FormId(0x5025);
        blind_state.npcs.insert(
            blind,
            OblivionNpcAiState {
                form_id: blind,
                cell_id: 0x100,
                pos: [0.0, 0.0, 0.0],
                heading: std::f32::consts::FRAC_PI_2,
                has_heading: true,
                aggression: 100,
                confidence: 100,
                combat_target_player: true,
                last_known_player_pos: None,
                ..Default::default()
            },
        );
        let blind_goals = std::cell::RefCell::new(Vec::<[f32; 3]>::new());
        let mut blind_plan = |_g: &BTreeMap<u32, PathGrid>, _id: FormId, _c: u32, _f: [f32; 3], to: [f32; 3], _b: &[([f32; 3], [f32; 3], f32)], _af: bool| {
            blind_goals.borrow_mut().push(to);
            (None, "classic_pgrd", to, false)
        };
        // First verify with positive timer: stays at origin, no live-coordinate plan, no turn.
        blind_state.combat_detection_lost_secs = Some(2.0);
        step_scripted_ai_with_planner(
            &mut blind_state,
            0.1,
            &no_controls,
            false,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut blind_plan,
        );
        assert!(blind_goals.borrow().is_empty(), "missing last_known_player_pos must never plan toward live player");
        assert_eq!(blind_state.npcs[&blind].pos, [0.0, 0.0, 0.0]);
        assert!((blind_state.npcs[&blind].heading - std::f32::consts::FRAC_PI_2).abs() < 1e-3);

        // Now verify explicit 0.0 override expires immediately on next tick.
        blind_state.combat_detection_lost_secs = Some(0.0);
        step_scripted_ai_with_planner(
            &mut blind_state,
            0.1,
            &no_controls,
            false,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut blind_plan,
        );
        assert!(!blind_state.npcs[&blind].combat_target_player);
    }

    #[test]
    fn w2_bug4_post_planner_pose_and_sim_rotation_respect_visibility_for_stationary_and_slow_actors() {
        use fnv_esm::{LoadOrder, Plugin, Schema};
        use fnv_sim::{FormStore, RefTable, SimConfig, World};

        let sub = |tag: &[u8; 4], data: &[u8]| -> Vec<u8> {
            let mut out = Vec::with_capacity(6 + data.len());
            out.extend_from_slice(tag);
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
            out
        };
        let rec = |tag: &[u8; 4], id: u32, subs: &[Vec<u8>]| -> Vec<u8> {
            let body: Vec<u8> = subs.iter().flat_map(|s| s.iter().copied()).collect();
            let mut out = Vec::with_capacity(20 + body.len());
            out.extend_from_slice(tag);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&body);
            out
        };
        let grup = |label: &[u8; 4], gtype: u32, body: &[u8]| -> Vec<u8> {
            let mut out = Vec::with_capacity(20 + body.len());
            out.extend_from_slice(b"GRUP");
            out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            out.extend_from_slice(label);
            out.extend_from_slice(&gtype.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(body);
            out
        };
        let z = |s: &str| {
            let mut v = s.as_bytes().to_vec();
            v.push(0);
            v
        };

        let cell_id = 0x0000_0300u32;
        let base_id = 0x0000_0310u32;
        let foe_stationary = FormId(0x0000_0321);
        let foe_blind = FormId(0x0000_0322);
        let foe_slow = FormId(0x0000_0323);
        let foe_detected = FormId(0x0000_0324);

        let achr = |id: FormId| {
            rec(
                b"ACHR",
                id.0,
                &[sub(b"NAME", &base_id.to_le_bytes()), sub(b"DATA", &[0u8; 24])],
            )
        };
        let persistent = [
            achr(foe_stationary),
            achr(foe_blind),
            achr(foe_slow),
            achr(foe_detected),
        ]
        .concat();
        let mut cell_block = rec(b"CELL", cell_id, &[sub(b"EDID", &z("PoseCell"))]);
        cell_block.extend_from_slice(&grup(
            &cell_id.to_le_bytes(),
            6,
            &grup(&cell_id.to_le_bytes(), 8, &persistent),
        ));
        let mut hedr = vec![0u8; 12];
        hedr[0..4].copy_from_slice(&1.0f32.to_le_bytes());
        let bytes = [
            rec(b"TES4", 0, &[sub(b"HEDR", &hedr)]),
            grup(
                b"NPC_",
                0,
                &[
                    rec(b"NPC_", FormId::PLAYER_BASE.0, &[sub(b"EDID", &z("Player"))]),
                    rec(b"NPC_", base_id, &[sub(b"EDID", &z("PoseFoe"))]),
                ]
                .concat(),
            ),
            grup(
                b"CELL",
                0,
                &grup(&0u32.to_le_bytes(), 2, &grup(&0u32.to_le_bytes(), 3, &cell_block)),
            ),
        ]
        .concat();

        let plugins = [Plugin::parse(&bytes, "PoseVisibility.esm".into()).unwrap()];
        let lo = LoadOrder::new(&plugins).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        let schema = Schema::load_dir(root.join("oblivion")).unwrap();
        let fn_path = root.join("script/functions.json");
        let fn_json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&fn_path).unwrap()).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let gdata = fnv_game::GameData::build(
            &lo,
            &schema,
            fnv_script::FunctionTable::load(&fn_path).unwrap(),
            &fn_json,
            &refs,
        );
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(
            &gdata,
            World::new(&forms, &refs, SimConfig::default()),
            fnv_game::game::GameConfig::default(),
        );
        // Put foe_stationary and foe_blind in live Game::awareness combat against PLAYER_REF
        // to prove BOTH the awareness path AND the combat_target_player fallback obey visibility.
        let _ = game.start_combat(foe_stationary, FormId::PLAYER_REF);
        let _ = game.start_combat(foe_blind, FormId::PLAYER_REF);

        let mut sim_world = World::new(&forms, &refs, SimConfig::default());

        let face_x = std::f32::consts::FRAC_PI_2; // facing +X
        for &fid in &[foe_stationary, foe_blind, foe_slow, foe_detected] {
            sim_world.get(fid).unwrap().rot[2] = face_x;
        }

        let mut state = OblivionAiSystemState::default();
        state.player_cell_id = cell_id;
        state.player_pos = [0.0, 500.0, 0.0]; // live player moved to +Y (heading 0.0 rad)
        state.use_game_detection = true;
        state.combat_detection_lost_secs = Some(5.0);
        state.detection_player_detected.insert(foe_detected);
        state.awareness_player_combat.insert(foe_stationary);
        state.awareness_player_combat.insert(foe_blind);

        let make_npc = |fid: FormId, last_known: Option<[f32; 3]>| OblivionNpcAiState {
            form_id: fid,
            cell_id,
            pos: [0.0, 0.0, 0.0],
            heading: face_x,
            has_heading: true,
            aggression: 100,
            confidence: 100,
            combat_target_player: true,
            last_known_player_pos: last_known,
            ..Default::default()
        };
        state.npcs.insert(foe_stationary, make_npc(foe_stationary, Some([500.0, 0.0, 0.0])));
        state.npcs.insert(foe_blind, make_npc(foe_blind, None));
        state.npcs.insert(foe_slow, make_npc(foe_slow, Some([500.0, 0.0, 0.0])));
        state.npcs.insert(foe_detected, make_npc(foe_detected, Some([500.0, 0.0, 0.0])));
        // Keep stationary and detected actors in ranged stance so planner holds pos at [0,0,0].
        state.ranged_combatants.insert(foe_stationary);
        state.ranged_combatants.insert(foe_detected);

        let no_controls = |_id: FormId| (false, false);
        let empty_set = BTreeSet::new();
        let empty_dz = std::collections::HashMap::new();
        let empty_stands = BTreeMap::new();
        let mut noop_plan = |_g: &BTreeMap<u32, PathGrid>, _id: FormId, _c: u32, _f: [f32; 3], to: [f32; 3], _b: &[([f32; 3], [f32; 3], f32)], _af: bool| {
            (None, "classic_pgrd", to, false)
        };

        step_scripted_ai_with_planner(
            &mut state,
            0.05,
            &no_controls,
            false,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut noop_plan,
        );

        let cell_gt = bevy::prelude::GlobalTransform::IDENTITY;
        let expected_x_rot = {
            let mut t = bevy::prelude::Transform::IDENTITY;
            crate::world::set_cell_actor_pose(&mut t, &cell_gt, [0.0, 0.0, 0.0], face_x);
            t.rotation
        };

        // 1. Stationary undetected actor (live awareness combat against PLAYER_REF + last_known +X):
        //    pose consumer faces +X (never turning toward live +Y player).
        let npc_stat = state.npcs.get_mut(&foe_stationary).unwrap();
        let stat_target = resolve_npc_combat_target_pos(
            foe_stationary,
            npc_stat.combat_target_player,
            npc_stat.visible_or_last_player_target_pos,
            Some(&game),
            &[],
            cell_id,
        );
        assert_eq!(stat_target, Some([500.0, 0.0, 0.0]));
        let mut t_stat = bevy::prelude::Transform::IDENTITY;
        crate::world::set_cell_actor_pose(&mut t_stat, &cell_gt, npc_stat.pos, face_x);
        let outcome = apply_post_planner_combat_pose(
            npc_stat,
            PostPlannerPoseInput {
                fid: foe_stationary,
                prev_pos: npc_stat.pos,
                dt: 0.1,
                was_pushed: false,
                combat_target_pos: stat_target,
                placed_pos: None,
            },
            &cell_gt,
            &mut t_stat,
            Some(&mut sim_world),
        );
        assert_eq!(outcome, PostPlannerPoseOutcome::StationaryCombat);
        assert!((sim_world.get(foe_stationary).unwrap().rot[2] - face_x).abs() < 1e-3);
        assert!(t_stat.rotation.angle_between(expected_x_rot) < 1e-3);

        // 2. Stationary undetected actor (live awareness combat against PLAYER_REF + missing last_known):
        //    combat target is None, Transform and sim rot[2] stay completely unchanged.
        let npc_blind = state.npcs.get_mut(&foe_blind).unwrap();
        let blind_target = resolve_npc_combat_target_pos(
            foe_blind,
            npc_blind.combat_target_player,
            npc_blind.visible_or_last_player_target_pos,
            Some(&game),
            &[],
            cell_id,
        );
        assert_eq!(blind_target, None);
        let mut t_blind = bevy::prelude::Transform::IDENTITY;
        crate::world::set_cell_actor_pose(&mut t_blind, &cell_gt, npc_blind.pos, face_x);
        let outcome = apply_post_planner_combat_pose(
            npc_blind,
            PostPlannerPoseInput {
                fid: foe_blind,
                prev_pos: npc_blind.pos,
                dt: 0.1,
                was_pushed: false,
                combat_target_pos: blind_target,
                placed_pos: None,
            },
            &cell_gt,
            &mut t_blind,
            Some(&mut sim_world),
        );
        assert_eq!(outcome, PostPlannerPoseOutcome::Unchanged);
        assert!((sim_world.get(foe_blind).unwrap().rot[2] - face_x).abs() < 1e-3);
        assert!(t_blind.rotation.angle_between(expected_x_rot) < 1e-3);

        // 3. Slowly moving undetected actor (0.05 < horiz < 12.0 branch, combat_target_player fallback):
        //    simulates a slow step along +X (horiz = 4.0 < 12.0) while live player is at +Y.
        let npc_slow = state.npcs.get_mut(&foe_slow).unwrap();
        let prev_slow = [0.0, 0.0, 0.0];
        npc_slow.pos = [4.0, 0.0, 0.0];
        let slow_target = resolve_npc_combat_target_pos(
            foe_slow,
            npc_slow.combat_target_player,
            npc_slow.visible_or_last_player_target_pos,
            None,
            &[],
            cell_id,
        );
        assert_eq!(slow_target, Some([500.0, 0.0, 0.0]));
        let mut t_slow = bevy::prelude::Transform::IDENTITY;
        let outcome = apply_post_planner_combat_pose(
            npc_slow,
            PostPlannerPoseInput {
                fid: foe_slow,
                prev_pos: prev_slow,
                dt: 0.1,
                was_pushed: false,
                combat_target_pos: slow_target,
                placed_pos: None,
            },
            &cell_gt,
            &mut t_slow,
            Some(&mut sim_world),
        );
        assert!(matches!(outcome, PostPlannerPoseOutcome::Moved { .. }));
        assert!((sim_world.get(foe_slow).unwrap().rot[2] - face_x).abs() < 1e-3);
        assert!(t_slow.rotation.angle_between(expected_x_rot) < 1e-3);

        // 4. Detected actor: turns BOTH Transform and sim_world rot[2] toward live +Y player (0.0 rad).
        let npc_det = state.npcs.get_mut(&foe_detected).unwrap();
        let det_target = resolve_npc_combat_target_pos(
            foe_detected,
            npc_det.combat_target_player,
            npc_det.visible_or_last_player_target_pos,
            None,
            &[],
            cell_id,
        );
        assert_eq!(det_target, Some([0.0, 500.0, 0.0]));
        let mut t_det = bevy::prelude::Transform::IDENTITY;
        crate::world::set_cell_actor_pose(&mut t_det, &cell_gt, npc_det.pos, face_x);
        let outcome = apply_post_planner_combat_pose(
            npc_det,
            PostPlannerPoseInput {
                fid: foe_detected,
                prev_pos: npc_det.pos,
                dt: 0.1,
                was_pushed: false,
                combat_target_pos: det_target,
                placed_pos: None,
            },
            &cell_gt,
            &mut t_det,
            Some(&mut sim_world),
        );
        assert_eq!(outcome, PostPlannerPoseOutcome::StationaryCombat);
        assert!(
            sim_world.get(foe_detected).unwrap().rot[2] < face_x - 0.5,
            "detected actor must turn toward live +Y player (heading -> 0.0), got {}",
            sim_world.get(foe_detected).unwrap().rot[2]
        );
        assert!(t_det.rotation.angle_between(expected_x_rot) > 0.5);
    }

    #[test]
    fn w2_bug4_detection_lost_timer_matches_awareness_without_clamping() {
        let default_lost = fnv_game::awareness::Timers::default().lost as f32;
        // Explicit zero, subsecond, and long overrides match shared awareness verbatim.
        assert_eq!(resolve_combat_detection_lost_secs(Some(0.0)), 0.0);
        assert_eq!(resolve_combat_detection_lost_secs(Some(0.25)), 0.25);
        assert_eq!(resolve_combat_detection_lost_secs(Some(240.0)), 240.0);
        // Absent (None) and invalid (negative/NaN/infinite) fall back to shared default.
        assert_eq!(resolve_combat_detection_lost_secs(None), default_lost);
        assert_eq!(resolve_combat_detection_lost_secs(Some(-2.0)), default_lost);
        assert_eq!(resolve_combat_detection_lost_secs(Some(f32::NAN)), default_lost);
        assert_eq!(resolve_combat_detection_lost_secs(Some(f32::INFINITY)), default_lost);
    }

    #[test]
    fn w2_bug4_ambush_and_defensive_combat_hold_before_pursuit() {
        let mut state = OblivionAiSystemState::default();
        state.player_cell_id = 0x200;
        state.player_pos = [0.0, 0.0, 0.0];

        let ambusher = FormId(0x5002);
        let amb = OblivionNpcAiState {
            form_id: ambusher,
            cell_id: 0x200,
            pos: [800.0, 0.0, 0.0],
            aggression: 100,
            confidence: 100,
            is_creature: true,
            current_package: Some(OblivionPackageType::Ambush),
            package_target_pos: Some([800.0, 0.0, 0.0]),
            ..Default::default()
        };
        state.npcs.insert(ambusher, amb);

        let defender = FormId(0x5003);
        let def = OblivionNpcAiState {
            form_id: defender,
            cell_id: 0x200,
            pos: [400.0, 0.0, 0.0],
            aggression: 100,
            confidence: 100,
            package_flags: fnv_game::package::flags::DEFENSIVE_COMBAT,
            ..Default::default()
        };
        state.npcs.insert(defender, def);

        let no_controls = |_id: FormId| (false, false);
        let empty_set = BTreeSet::new();
        let empty_dz = std::collections::HashMap::new();
        let empty_stands = BTreeMap::new();
        let mut dummy_plan = |_g: &BTreeMap<u32, PathGrid>, _id: FormId, _c: u32, _f: [f32; 3], to: [f32; 3], _b: &[([f32; 3], [f32; 3], f32)], _af: bool| {
            (None, "classic_pgrd", to, false)
        };

        step_scripted_ai_with_planner(
            &mut state,
            0.1,
            &no_controls,
            false,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut dummy_plan,
        );
        // Both hold their authored packages out of trigger/provocation range.
        assert!(!state.npcs[&ambusher].combat_target_player);
        assert!(!state.npcs[&defender].combat_target_player);

        // Entering ambush trigger range (<= 320u) springs the ambush; provoking engages defender.
        state.player_pos = [600.0, 0.0, 0.0];
        state.npcs.get_mut(&defender).unwrap().provoked = true;
        step_scripted_ai_with_planner(
            &mut state,
            0.1,
            &no_controls,
            false,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut dummy_plan,
        );
        assert!(state.npcs[&ambusher].combat_target_player);
        assert!(state.npcs[&defender].combat_target_player);
    }

    #[test]
    fn w2_bug9_record_replan_outcome_sets_short_backoff_on_deferral() {
        let mut npc = OblivionNpcAiState {
            form_id: FormId(0x5010),
            cell_id: 0x300,
            pos: [0.0; 3],
            ..Default::default()
        };
        let key = failed_replan_key(0x300, [100.0, 200.0, 0.0]);
        record_replan_outcome(&mut npc, false, true, key, true);
        assert!(npc.failed_replan_cooldown >= 0.15 && npc.failed_replan_cooldown <= 0.25);
        assert_eq!(npc.failed_replan_key, Some(key));

        record_replan_outcome(&mut npc, true, true, key, false);
        assert_eq!(npc.failed_replan_cooldown, 0.0);
        assert_eq!(npc.failed_replan_key, None);
    }

    #[test]
    fn tes4_npc_vs_npc_combat_requires_los_except_direct_self_defense() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = fnv_esm::Schema::load_dir(root.join("schemas/oblivion")).unwrap();
        let table = fnv_script::FunctionTable::builtin().unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();

        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = Vec::with_capacity(6 + data.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(data.len() as u16).to_le_bytes());
            v.extend_from_slice(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, flags: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(&flags.to_le_bytes());
            v.extend_from_slice(&id.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let grup = |label: [u8; 4], gtype: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(b"GRUP");
            v.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            v.extend_from_slice(&label);
            v.extend_from_slice(&gtype.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let pos_data = |pos: [f32; 3]| {
            let mut d = [0u8; 24];
            for (i, v) in pos.iter().enumerate() {
                d[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
            }
            d
        };

        let cell = FormId(0x2001);
        let fac_guild = FormId(0x1001);
        let fac_hostile = FormId(0x1002);
        let base_npc = FormId(0x1010);
        let base_foe = FormId(0x1011);
        let npc_a = FormId(0x3001);
        let npc_b = FormId(0x3002);
        let foe = FormId(0x3003);

        let mut hed = Vec::new();
        hed.extend_from_slice(&0.8f32.to_le_bytes());
        hed.extend_from_slice(&10u32.to_le_bytes());
        hed.extend_from_slice(&0x9000u32.to_le_bytes());
        let mut bytes = rec(b"TES4", 0, 0, &sub(b"HEDR", &hed));
        bytes.extend(grup(
            *b"NPC_",
            0,
            &rec(b"NPC_", base_npc.0, 0, &sub(b"EDID", b"SynthGuildNpc\0")),
        ));
        bytes.extend(grup(
            *b"CREA",
            0,
            &rec(b"CREA", base_foe.0, 0, &sub(b"EDID", b"SynthCavernFoe\0")),
        ));
        let mut refs_payload = Vec::new();
        for (sig, id, base, pos) in [
            (b"ACHR", npc_a, base_npc, [0.0, 0.0, 0.0]),
            (b"ACHR", npc_b, base_npc, [120.0, 0.0, 0.0]),
            (b"ACRE", foe, base_foe, [1100.0, 0.0, -350.0]),
        ] {
            refs_payload.extend(rec(
                sig,
                id.0,
                0,
                &[sub(b"NAME", &base.0.to_le_bytes()), sub(b"DATA", &pos_data(pos))].concat(),
            ));
        }
        let mut cell_rec = rec(b"CELL", cell.0, 0, &sub(b"EDID", b"SynthCavern\0"));
        cell_rec.extend(grup(
            cell.0.to_le_bytes(),
            6,
            &grup(cell.0.to_le_bytes(), 8, &refs_payload),
        ));
        bytes.extend(grup(*b"CELL", 0, &cell_rec));

        let plugins = [fnv_esm::Plugin::parse(&bytes, "SynthLos.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let data = fnv_game::GameData::build(&lo, &schema, table, &functions, &refs);
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(
            &data,
            fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default()),
            fnv_game::GameConfig::default(),
        );
        game.new_game();

        let mut state = OblivionAiSystemState::default();
        state.faction_reactions.insert((fac_hostile, fac_guild), -100);
        state.faction_reactions.insert((fac_guild, fac_hostile), -100);
        let space = Some(fnv_nav::Space::Interior(cell.0));
        state.npcs.insert(
            npc_a,
            OblivionNpcAiState {
                form_id: npc_a,
                cell_id: cell.0,
                space,
                pos: [0.0, 0.0, 0.0],
                aggression: 5,
                hp_ratio: 1.0,
                factions: vec![(fac_guild, 0)],
                ..Default::default()
            },
        );
        state.npcs.insert(
            npc_b,
            OblivionNpcAiState {
                form_id: npc_b,
                cell_id: cell.0,
                space,
                pos: [120.0, 0.0, 0.0],
                aggression: 5,
                hp_ratio: 1.0,
                factions: vec![(fac_guild, 0)],
                ..Default::default()
            },
        );
        state.npcs.insert(
            foe,
            OblivionNpcAiState {
                form_id: foe,
                cell_id: cell.0,
                space,
                pos: [1100.0, 0.0, -350.0],
                aggression: 10,
                hp_ratio: 1.0,
                factions: vec![(fac_hostile, 0)],
                ..Default::default()
            },
        );

        // 1. Blocked LOS via real PhysState solid rock wall & cavern floor: neither
        // hostile acquisition nor ally-assist triggers within HOSTILE_DETECT_RANGE.
        let mut phys = nvf_play::phys::PhysState::default();
        assert!(phys.world.add_static_box(10, [500.0, 0.0, -100.0], [20.0, 400.0, 400.0]));
        assert!(phys.world.add_static_box(11, [0.0, 0.0, -150.0], [1500.0, 400.0, 16.0]));
        assert!(!npc_combat_has_clear_los(Some(&mut phys), [0.0, 0.0, 0.0], [1100.0, 0.0, -350.0]));
        assert!(!npc_combat_has_clear_los(Some(&mut phys), [0.0, 0.0, 0.0], [100.0, 0.0, -350.0]));
        assert!(npc_combat_has_clear_los(Some(&mut phys), [0.0, 0.0, 0.0], [300.0, 0.0, 350.0]));
        assert!(npc_combat_has_clear_los(None, [0.0, 0.0, 0.0], [100.0, 0.0, 0.0]));
        assert!(!npc_combat_has_clear_los(None, [0.0, 0.0, 0.0], [1100.0, 0.0, -350.0]));
        assert!(!npc_combat_has_clear_los(None, [f32::NAN, 0.0, 0.0], [100.0, 0.0, 0.0]));

        sync_actor_packages_with_los(&mut game, &mut state, |from, to| {
            npc_combat_has_clear_los(Some(&mut phys), from, to)
        });
        assert_eq!(game.combat_target_of(foe), None);
        assert_eq!(game.combat_target_of(npc_a), None);
        assert_eq!(game.combat_target_of(npc_b), None);

        // 2. Direct attacker targeting npc_a: npc_a must defend itself even while the wall
        // blocks LOS, while npc_b sees visible ally npc_a (clear of wall at x=0..120) and assists.
        // First test occluded ally (npc_b behind the wall at x=800): npc_b stays out of combat.
        state.npcs.get_mut(&npc_b).unwrap().pos = [800.0, 0.0, 0.0];
        game.start_combat(foe, npc_a);
        sync_actor_packages_with_los(&mut game, &mut state, |from, to| {
            npc_combat_has_clear_los(Some(&mut phys), from, to)
        });
        assert_eq!(game.combat_target_of(npc_a), Some(foe));
        assert_eq!(game.combat_target_of(npc_b), None);

        // 3. Move npc_b back onto npc_a's side of the wall: clear real-physics LOS to ally
        // npc_a triggers ally-assist even while foe remains behind the wall.
        state.npcs.get_mut(&npc_b).unwrap().pos = [120.0, 0.0, 0.0];
        sync_actor_packages_with_los(&mut game, &mut state, |from, to| {
            npc_combat_has_clear_los(Some(&mut phys), from, to)
        });
        assert_eq!(game.combat_target_of(npc_b), Some(foe));

        // 4. Fresh unobstructed real-physics encounter (foe on the same side of the wall):
        // hostile foe acquires closest visible target.
        let mut game2 = fnv_game::Game::new(
            &data,
            fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default()),
            fnv_game::GameConfig::default(),
        );
        game2.new_game();
        state.npcs.get_mut(&foe).unwrap().pos = [360.0, 0.0, 0.0];
        sync_actor_packages_with_los(&mut game2, &mut state, |from, to| {
            npc_combat_has_clear_los(Some(&mut phys), from, to)
        });
        assert_eq!(game2.combat_target_of(foe), Some(npc_b));

        // 5. Partial control locks (fighting/POV/cam/etc. locked while group::MOVEMENT is free)
        // must NOT arm player_movement_locked or permit remote StartConversation.
        game2.player.controls_disabled = [false, true, true, true, true, true, true];
        sync_player_movement_locked(&game2, &mut state);
        assert!(!state.player_movement_locked);

        let mut remote_state = OblivionAiSystemState::default();
        remote_state.player_cell_id = cell.0;
        remote_state.player_pos = [0.0, 0.0, 0.0];
        sync_player_movement_locked(&game2, &mut remote_state);
        remote_state.npcs.insert(
            npc_a,
            OblivionNpcAiState {
                form_id: npc_a,
                cell_id: cell.0,
                pos: [5000.0, 0.0, 0.0],
                walk_up_greet_active: true,
                ..Default::default()
            },
        );
        for _ in 0..140 {
            step_scripted_ai(&mut remote_state, 0.05, |_| (false, false));
            assert!(
                consume_pending_ai_outputs(&mut remote_state).walk_up_arrivals.is_empty(),
                "non-movement partial control lock must not trigger 6s remote StartConversation"
            );
        }
        // Locking group::MOVEMENT enables the cutscene fail-safe through the same sync helper.
        game2.player.controls_disabled[nvf_play::control::group::MOVEMENT] = true;
        sync_player_movement_locked(&game2, &mut remote_state);
        assert!(remote_state.player_movement_locked);
        step_scripted_ai(&mut remote_state, 0.05, |_| (false, false));
        assert!(
            consume_pending_ai_outputs(&mut remote_state)
                .walk_up_arrivals
                .contains(&npc_a),
            "movement-locked cutscene must still deliver the anti-softlock arrival"
        );
    }

    #[test]
    fn tes4_find_actor_object_id_selects_nearest_living_target_and_advances_on_death() {
        use fnv_game::package::{Location, LocationKind, PackageDef, PackageType, Target, TargetKind};

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        let schema = fnv_esm::Schema::load_dir(root.join("schemas/oblivion")).unwrap();
        let table = fnv_script::FunctionTable::builtin().unwrap();
        let functions: serde_json::Value =
            serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();

        let sub = |sig: &[u8; 4], data: &[u8]| {
            let mut v = Vec::with_capacity(6 + data.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(data.len() as u16).to_le_bytes());
            v.extend_from_slice(data);
            v
        };
        let rec = |sig: &[u8; 4], id: u32, flags: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(sig);
            v.extend_from_slice(&(body.len() as u32).to_le_bytes());
            v.extend_from_slice(&flags.to_le_bytes());
            v.extend_from_slice(&id.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let grup = |label: [u8; 4], gtype: u32, body: &[u8]| {
            let mut v = Vec::with_capacity(20 + body.len());
            v.extend_from_slice(b"GRUP");
            v.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            v.extend_from_slice(&label);
            v.extend_from_slice(&gtype.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes());
            v.extend_from_slice(body);
            v
        };
        let pos_data = |pos: [f32; 3]| {
            let mut d = [0u8; 24];
            for (i, v) in pos.iter().enumerate() {
                d[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
            }
            d
        };

        let cell_a = FormId(0x2100);
        let cell_b = FormId(0x2101);
        let world_id = FormId(0x2200);
        let ext_c0 = FormId(0x2201);
        let ext_c1 = FormId(0x2202);
        let ext_c2 = FormId(0x2203);
        let ext_c3 = FormId(0x2204);
        let base_hunter = FormId(0x1120);
        let base_prey = FormId(0x1121);
        let base_other = FormId(0x1122);
        let hunter = FormId(0x3110);
        let prey_near = FormId(0x3130);
        let prey_far = FormId(0x3131);
        let prey_disabled = FormId(0x3132);
        let prey_other_cell = FormId(0x3133);
        let wrong_base = FormId(0x3134);
        let prey_5000 = FormId(0x3135);
        let prey_ext_in_c0 = FormId(0x3136);
        let prey_ext_in_c1 = FormId(0x3137);
        let prey_ext_in_c2 = FormId(0x3138);
        let prey_ext_in_c3 = FormId(0x3139);
        let pkg_hunt = FormId(0x4140);
        let pkg_ref_find = FormId(0x4141);

        let mut hed = Vec::new();
        hed.extend_from_slice(&0.8f32.to_le_bytes());
        hed.extend_from_slice(&20u32.to_le_bytes());
        hed.extend_from_slice(&0x9000u32.to_le_bytes());
        let mut bytes = rec(b"TES4", 0, 0, &sub(b"HEDR", &hed));
        let mut pkdt_find = [0u8; 8];
        pkdt_find[0..4].copy_from_slice(&fnv_game::package::flags::ALWAYS_RUN.to_le_bytes());
        pkdt_find[4] = 0; // TES4 Find
        let mut ptdt_obj = [0u8; 12];
        ptdt_obj[0..4].copy_from_slice(&1i32.to_le_bytes()); // ObjectId
        ptdt_obj[4..8].copy_from_slice(&base_prey.0.to_le_bytes());
        ptdt_obj[8..12].copy_from_slice(&10i32.to_le_bytes());
        let mut ptdt_ref = [0u8; 12];
        ptdt_ref[0..4].copy_from_slice(&0i32.to_le_bytes()); // Specific Reference
        ptdt_ref[4..8].copy_from_slice(&prey_far.0.to_le_bytes());
        ptdt_ref[8..12].copy_from_slice(&1i32.to_le_bytes());
        let packs = [
            rec(
                b"PACK",
                pkg_hunt.0,
                0,
                &[
                    sub(b"EDID", b"SynthFindObj\0"),
                    sub(b"PKDT", &pkdt_find),
                    sub(b"PTDT", &ptdt_obj),
                ]
                .concat(),
            ),
            rec(
                b"PACK",
                pkg_ref_find.0,
                0,
                &[
                    sub(b"EDID", b"SynthFindRef\0"),
                    sub(b"PKDT", &pkdt_find),
                    sub(b"PTDT", &ptdt_ref),
                ]
                .concat(),
            ),
        ]
        .concat();
        bytes.extend(grup(*b"PACK", 0, &packs));
        bytes.extend(grup(
            *b"NPC_",
            0,
            &rec(b"NPC_", base_hunter.0, 0, &sub(b"EDID", b"SynthHunter\0")),
        ));
        let creas = [
            rec(b"CREA", base_prey.0, 0, &sub(b"EDID", b"SynthPrey\0")),
            rec(b"CREA", base_other.0, 0, &sub(b"EDID", b"SynthOtherCrea\0")),
        ]
        .concat();
        bytes.extend(grup(*b"CREA", 0, &creas));

        let mut refs_a = Vec::new();
        for (sig, id, base, pos, disabled) in [
            (b"ACHR", hunter, base_hunter, [0.0, 0.0, 0.0], false),
            (b"ACRE", prey_near, base_prey, [500.0, 0.0, 0.0], false),
            (b"ACRE", prey_far, base_prey, [1200.0, 0.0, 0.0], false),
            (b"ACRE", prey_5000, base_prey, [5000.0, 0.0, 0.0], false),
            (b"ACRE", prey_disabled, base_prey, [100.0, 0.0, 0.0], true),
            (b"ACRE", wrong_base, base_other, [60.0, 0.0, 0.0], false),
        ] {
            let flags = if disabled { 0x0000_0800 } else { 0 };
            refs_a.extend(rec(
                sig,
                id.0,
                flags,
                &[sub(b"NAME", &base.0.to_le_bytes()), sub(b"DATA", &pos_data(pos))].concat(),
            ));
        }
        let mut cell_a_rec = rec(b"CELL", cell_a.0, 0, &sub(b"EDID", b"SynthHuntCellA\0"));
        cell_a_rec.extend(grup(
            cell_a.0.to_le_bytes(),
            6,
            &grup(cell_a.0.to_le_bytes(), 8, &refs_a),
        ));

        let refs_b = rec(
            b"ACRE",
            prey_other_cell.0,
            0,
            &[
                sub(b"NAME", &base_prey.0.to_le_bytes()),
                sub(b"DATA", &pos_data([50.0, 0.0, 0.0])),
            ]
            .concat(),
        );
        let mut cell_b_rec = rec(b"CELL", cell_b.0, 0, &sub(b"EDID", b"SynthHuntCellB\0"));
        cell_b_rec.extend(grup(
            cell_b.0.to_le_bytes(),
            6,
            &grup(cell_b.0.to_le_bytes(), 8, &refs_b),
        ));
        bytes.extend(grup(*b"CELL", 0, &[cell_a_rec, cell_b_rec].concat()));

        // Exterior worldspace with 4 grid cells (0,0), (1,0), (2,0), (3,0) for strict
        // InCell vs multi-cell authored-radius tests.
        let ext_cell = |cid: FormId, gx: i32, gy: i32, actor_ref: FormId, pos: [f32; 3]| {
            let mut xclc = [0u8; 8];
            xclc[0..4].copy_from_slice(&gx.to_le_bytes());
            xclc[4..8].copy_from_slice(&gy.to_le_bytes());
            let mut c = rec(
                b"CELL",
                cid.0,
                0,
                &[sub(b"DATA", &[0u8]), sub(b"XCLC", &xclc)].concat(),
            );
            let r = rec(
                b"ACRE",
                actor_ref.0,
                0,
                &[sub(b"NAME", &base_prey.0.to_le_bytes()), sub(b"DATA", &pos_data(pos))].concat(),
            );
            c.extend(grup(cid.0.to_le_bytes(), 6, &grup(cid.0.to_le_bytes(), 8, &r)));
            c
        };
        let wrld_cells = [
            ext_cell(ext_c0, 0, 0, prey_ext_in_c0, [1000.0, 100.0, 0.0]),
            ext_cell(ext_c1, 1, 0, prey_ext_in_c1, [4200.0, 100.0, 0.0]),
            ext_cell(ext_c2, 2, 0, prey_ext_in_c2, [8500.0, 100.0, 0.0]),
            ext_cell(ext_c3, 3, 0, prey_ext_in_c3, [14000.0, 100.0, 0.0]),
        ]
        .concat();
        let mut wrld = rec(b"WRLD", world_id.0, 0, &sub(b"EDID", b"SynthExtWorld\0"));
        wrld.extend(grup(world_id.0.to_le_bytes(), 1, &wrld_cells));
        bytes.extend(grup(*b"WRLD", 0, &wrld));

        let plugins = [fnv_esm::Plugin::parse(&bytes, "SynthFind.esm".into()).unwrap()];
        let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let mut data = fnv_game::GameData::build(&lo, &schema, table, &functions, &refs);
        nvf_play::install_extender_for_test();
        let mut game = fnv_game::Game::new(
            &data,
            fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default()),
            fnv_game::GameConfig::default(),
        );
        game.new_game();

        let def = PackageDef {
            ty: PackageType::Find,
            flags: fnv_game::package::flags::ALWAYS_RUN,
            location: None,
            target: Some(Target {
                kind: TargetKind::ObjectId(Some(base_prey)),
                count_distance: 10,
            }),
            ..Default::default()
        };

        // 1. Selects nearest living, present matching CREA in current cell; skips disabled,
        // other-cell, and wrong-base actors.
        assert_eq!(
            resolve_tes4_find_actor_target(&game, &game.world, hunter, cell_a.0, [0.0; 3], &def),
            Some(prey_near)
        );

        // 2. After killing nearest target, advances cleanly to prey_far, then prey_5000.
        game.extra.entry(prey_near).or_default().dead = true;
        assert_eq!(
            resolve_tes4_find_actor_target(&game, &game.world, hunter, cell_a.0, [0.0; 3], &def),
            Some(prey_far)
        );

        // 3. Large authored interior radius (8192u > CELL_SIZE 4096u) is honored without
        // truncation, while an out-of-radius target (5000u > 3000u) is excluded.
        game.extra.entry(prey_far).or_default().dead = true;
        let interior_8192 = PackageDef {
            location: Some(Location {
                kind: LocationKind::NearCurrent,
                radius: 8192,
            }),
            ..def.clone()
        };
        assert_eq!(
            resolve_tes4_find_actor_target(&game, &game.world, hunter, cell_a.0, [0.0; 3], &interior_8192),
            Some(prey_5000)
        );
        let interior_3000 = PackageDef {
            location: Some(Location {
                kind: LocationKind::NearCurrent,
                radius: 3000,
            }),
            ..def.clone()
        };
        assert_eq!(
            resolve_tes4_find_actor_target(&game, &game.world, hunter, cell_a.0, [0.0; 3], &interior_3000),
            None
        );

        // 4. Exterior strict InCell(ext_c0): actor at x=3900 is much closer to prey_ext_in_c1
        // (x=4200, 300u away in adjacent cell ext_c1) than prey_ext_in_c0 (x=1000, 2900u away
        // inside ext_c0), yet strict InCell MUST select prey_ext_in_c0 only!
        let ext_in_cell_0 = PackageDef {
            location: Some(Location {
                kind: LocationKind::InCell(Some(ext_c0)),
                radius: 0,
            }),
            ..def.clone()
        };
        assert_eq!(
            resolve_tes4_find_actor_target(
                &game,
                &game.world,
                hunter,
                ext_c0.0,
                [3900.0, 100.0, 0.0],
                &ext_in_cell_0
            ),
            Some(prey_ext_in_c0)
        );

        // 5. Exterior large authored radius (10_000u across multiple cells): kill ext_c0 and
        // ext_c1 targets, confirm ext_c2 (x=8500, 2+ cells away) is found, and ext_c3 (14_000u)
        // is rejected when ext_c2 dies.
        game.extra.entry(prey_ext_in_c0).or_default().dead = true;
        game.extra.entry(prey_ext_in_c1).or_default().dead = true;
        let ext_10k = PackageDef {
            location: Some(Location {
                kind: LocationKind::NearCurrent,
                radius: 10_000,
            }),
            ..def.clone()
        };
        assert_eq!(
            resolve_tes4_find_actor_target(
                &game,
                &game.world,
                hunter,
                ext_c0.0,
                [100.0, 100.0, 0.0],
                &ext_10k
            ),
            Some(prey_ext_in_c2)
        );
        game.extra.entry(prey_ext_in_c2).or_default().dead = true;
        assert_eq!(
            resolve_tes4_find_actor_target(
                &game,
                &game.world,
                hunter,
                ext_c0.0,
                [100.0, 100.0, 0.0],
                &ext_10k
            ),
            None
        );

        // 6. Respects authored LocationKind::InCell(cell_b) interior override.
        let in_cell_b = PackageDef {
            location: Some(Location {
                kind: LocationKind::InCell(Some(cell_b)),
                radius: 0,
            }),
            ..def.clone()
        };
        assert_eq!(
            resolve_tes4_find_actor_target(&game, &game.world, hunter, cell_a.0, [0.0; 3], &in_cell_b),
            Some(prey_other_cell)
        );

        // 7. Production deferred-completion Find lifecycle via sync_actor_packages_with_los ->
        // step_scripted_ai_with_planner(defer_completion=true) -> finalize_loaded_completions
        // with reachable real PhysState geometry, plus immediate completion & NearReference controls:
        let mut phys = nvf_play::phys::PhysState::default();
        assert!(phys.world.add_static_box(1, [2500.0, 0.0, -8.0], [4000.0, 400.0, 8.0]));
        let no_controls = |_id: FormId| (false, false);
        let empty_set = BTreeSet::new();
        let empty_dz = std::collections::HashMap::new();
        let empty_stands = BTreeMap::new();
        let mut dummy_plan = |_g: &BTreeMap<u32, PathGrid>,
                              _id: FormId,
                              _c: u32,
                              _f: [f32; 3],
                              to: [f32; 3],
                              _b: &[([f32; 3], [f32; 3], f32)],
                              _af: bool| {
            (None, "classic_pgrd", to, false)
        };

        // (a) ObjectId Find with living prey_5000 sets find_object_actor_active=true and does
        //     NOT emit completed_packages in EITHER deferred (finalize_loaded_completions) OR
        //     immediate arrival paths.
        game.extra.entry(hunter).or_default().current_package = Some(pkg_hunt);
        let mut state = OblivionAiSystemState::default();
        state.player_cell_id = cell_a.0;
        let space_a = fnv_nav::Space::Interior(cell_a.0);
        state.player_space = Some(space_a);
        state.npcs.insert(
            hunter,
            OblivionNpcAiState {
                form_id: hunter,
                cell_id: cell_a.0,
                space: Some(space_a),
                pos: [5000.0, 0.0, 0.0],
                current_package: Some(OblivionPackageType::Find),
                authoritative_package_id: Some(pkg_hunt),
                package_target_ref: Some(prey_5000),
                package_target_cell: Some(cell_a.0),
                package_target_pos: Some([5000.0, 0.0, 0.0]),
                package_flags: fnv_game::package::flags::ALWAYS_RUN,
                path_waypoints: vec![[5000.0, 0.0, 0.0]],
                waypoint_idx: 0,
                ..Default::default()
            },
        );
        sync_actor_packages_with_los(&mut game, &mut state, |_, _| true);
        assert!(state.npcs[&hunter].find_object_actor_active);
        step_scripted_ai_with_planner(
            &mut state,
            0.1,
            &no_controls,
            true,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut dummy_plan,
        );
        assert!(state.npcs[&hunter].tentative_arrival.is_some());
        finalize_loaded_completions(&mut state, Some(&mut phys), space_a, None);
        assert!(
            consume_pending_ai_outputs(&mut state).completed_packages.is_empty(),
            "deferred finalize_loaded_completions must not complete living ObjectId Find"
        );
        assert_eq!(state.npcs[&hunter].reported_goal_met_pkg, None);

        // Immediate path check too.
        state.npcs.get_mut(&hunter).unwrap().path_waypoints = vec![[5000.0, 0.0, 0.0]];
        state.npcs.get_mut(&hunter).unwrap().waypoint_idx = 0;
        step_scripted_ai(&mut state, 0.1, |_| (false, false));
        assert!(
            consume_pending_ai_outputs(&mut state).completed_packages.is_empty(),
            "immediate path must not complete living ObjectId Find"
        );

        // (b) Once the final matching actor dies, resolver returns None and
        //     find_object_actor_active clears cleanly — INCLUDING when the Find package
        //     also carries a LocationKind::NearReference anchor (which classify_package_refs
        //     falls back to for chosen_ref).
        game.extra.entry(prey_5000).or_default().dead = true;
        let near_anchor_def = PackageDef {
            location: Some(Location {
                kind: LocationKind::NearReference(Some(hunter)),
                radius: 2048,
            }),
            ..def.clone()
        };
        let (resolved_target, find_active) = resolve_tes4_find_object_actor_state(
            &game,
            &game.world,
            hunter,
            cell_a.0,
            [0.0; 3],
            &near_anchor_def,
        );
        assert_eq!(resolved_target, None);
        assert!(
            !find_active,
            "absent matching actors must clear find_object_actor_active even with NearReference anchor"
        );
        let (chosen_after_fallback, _, _) =
            classify_package_refs(PackageType::Find, None, resolved_target, Some(hunter));
        assert_eq!(chosen_after_fallback, Some(hunter));
        sync_actor_packages_with_los(&mut game, &mut state, |_, _| true);
        assert!(!state.npcs[&hunter].find_object_actor_active);

        // (c) Control: an ordinary non-MUST_COMPLETE Find targeting a Specific Reference
        //     does NOT set find_object_actor_active and completes normally through the
        //     production deferred finalize_loaded_completions path with real physics.
        game.extra.entry(prey_far).or_default().dead = false;
        game.extra.entry(hunter).or_default().current_package = Some(pkg_ref_find);
        {
            let h = state.npcs.get_mut(&hunter).unwrap();
            h.authoritative_package_id = Some(pkg_ref_find);
            h.reported_goal_met_pkg = None;
            h.pos = [1180.0, 0.0, 0.0];
            h.package_target_ref = Some(prey_far);
            h.package_target_pos = Some([1200.0, 0.0, 0.0]);
            h.path_waypoints = vec![[1180.0, 0.0, 0.0]];
            h.waypoint_idx = 0;
        }
        sync_actor_packages_with_los(&mut game, &mut state, |_, _| true);
        assert!(!state.npcs[&hunter].find_object_actor_active);
        step_scripted_ai_with_planner(
            &mut state,
            0.1,
            &no_controls,
            true,
            false,
            &empty_set,
            &empty_set,
            96.0,
            &empty_dz,
            &empty_stands,
            &mut dummy_plan,
        );
        assert!(state.npcs[&hunter].tentative_arrival.is_some());
        finalize_loaded_completions(&mut state, Some(&mut phys), space_a, None);
        assert!(
            consume_pending_ai_outputs(&mut state)
                .completed_packages
                .contains(&(hunter, pkg_ref_find)),
            "ordinary Reference Find must retain normal deferred completion on arrival"
        );

        // 8. Non-Oblivion game returns None (zero sibling-game impact).
        drop(game);
        data.header_format = fnv_esm::raw::HeaderFormat::Fallout;
        let fnv_game = fnv_game::Game::new(
            &data,
            fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default()),
            fnv_game::GameConfig::default(),
        );
        assert_eq!(
            resolve_tes4_find_actor_target(&fnv_game, &fnv_game.world, hunter, cell_a.0, [0.0; 3], &def),
            None
        );
    }
}
