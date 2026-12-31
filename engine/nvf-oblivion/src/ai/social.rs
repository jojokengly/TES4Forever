//! Native TES4 Oblivion ambient NPC-to-NPC conversations, player-proximity `HELLO`
//! greetings, and optional `IdleChatter` barks.
//!
//! All dialogue lines, conditions (`CTDA`), `TCLT`/`TCLF` conversation chains, voice
//! paths, subtitles, and `fAISocial*` / `fIdleChatter*` GMST timers come strictly from
//! the loaded plugins via [`fnv_game::Game`].
//!
//! Unlike Fallout: New Vegas, TES4 `PACK.PKDT` has no `fallout_behavior_flags` field
//! and bit 12 (`0x1000`) means `CONTINUE_IF_PC_NEAR` rather than
//! `SKIP_FALLOUT_BEHAVIOR` [documented: UESP Tes4Mod:Mod_File_Format/PACK; observed:
//! `Oblivion.esm`, 1,665/6,648 packages set `0x1000`]. Eligibility therefore checks
//! universal actor/package state instead of FNV's `fallout_flags`.

use super::{same_nav_space, OblivionAiSystemState, OblivionCombatDisposition, OblivionNpcAiState};
use fnv_game::game::Game;
use fnv_game::oblivion_systems::OblivionPackageType;
use fnv_sim::FormId;
use std::collections::{BTreeMap, BTreeSet};

/// Distance (game units) at which an awake NPC greets the passing player with `HELLO`
/// [design: aligned with `fnv_ai::social::HELLO_DISTANCE` (200) and
/// `OBLIVION_DIALOG_MIN_DISTANCE` (250)].
pub const HELLO_DISTANCE: f32 = 220.0;
/// Multiplier beyond [`HELLO_DISTANCE`] the player must leave before the same NPC
/// re-arms its proximity `HELLO` [design: matches `fnv_ai::social::HELLO_REARM`].
pub const HELLO_REARM: f32 = 3.0;
/// Minimum seconds of play between two ambient idle lines (`HELLO` / `IdleChatter`)
/// in the loaded area so crowds never talk over each other [design].
pub const IDLE_LINE_GAP: f64 = 16.0;
/// Minimum seconds of play before the same actor speaks another ambient idle line [design].
pub const IDLE_LINE_AGAIN: f64 = 60.0;
/// Maximum distance (game units) from the player to either participant for an ambient
/// NPC-to-NPC conversation to start so the player can actually overhear it [design:
/// aligned with voice falloff].
pub const CHAT_NEAR_PLAYER: f32 = 1200.0;
/// Maximum vertical separation (game units) between participants sharing a floor [design].
pub const SOCIAL_MAX_Z_DELTA: f32 = 260.0;

/// Fallback `fAISocialTimerForConversationsMin` / `Max` when absent from load order
/// [observed: absent in `Oblivion.esm`; design defaults keep cities lively without spam].
pub const DEFAULT_CHAT_TIMER_MIN: f32 = 18.0;
pub const DEFAULT_CHAT_TIMER_MAX: f32 = 36.0;
/// Fallback `fAISocialchanceForConversation` when absent from load order
/// (`Oblivion.esm` explicitly sets `100.0`) [observed: `Oblivion.esm` GMST;
/// matches `fnv_ai::social::CHANCE` fallback when omitted].
pub const DEFAULT_CHAT_CHANCE: f32 = 25.0;
/// Fallback `fAISocialRadiusToTriggerConversation` when absent from load order
/// (`Oblivion.esm` explicitly sets `1800.0`) [observed: `Oblivion.esm` GMST].
pub const DEFAULT_CHAT_RADIUS: f32 = 1800.0;
/// Fallback `fAISocialRadiusToTriggerConversationInterior` when both interior and
/// exterior GMSTs are absent from load order [design].
pub const DEFAULT_CHAT_RADIUS_INTERIOR: f32 = 1000.0;
/// Fallback `fIdleChatterCommentTimer` when absent from load order
/// (`Oblivion.esm` explicitly sets `100.0`) [observed: `Oblivion.esm` GMST].
pub const DEFAULT_IDLE_CHATTER_TIMER: f32 = 100.0;

/// Telemetry counters for ambient TES4 social behavior.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OblivionSocialStats {
    pub hellos_spoken: u64,
    pub conversations_started: u64,
    pub idle_chatter_spoken: u64,
    pub conversation_attempts: u64,
    pub conversations_blocked_chance: u64,
    pub conversations_no_opener: u64,
}

/// Event emitted by [`tick_oblivion_social`] for logging and diagnostics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OblivionSocialEvent {
    Hello {
        speaker: FormId,
        line: FormId,
        distance: f32,
    },
    ConversationStarted {
        speaker: FormId,
        listener: FormId,
        line: FormId,
        distance: f32,
    },
    IdleChatter {
        speaker: FormId,
        line: FormId,
        distance: f32,
    },
}

/// Transient runtime state for TES4 ambient greetings, idle chatter, and NPC-to-NPC
/// conversations. Never persisted in save files; resets cleanly on session changes or
/// backwards clock jumps (e.g. loading an earlier save).
#[derive(Debug, Clone, PartialEq)]
pub struct OblivionSocialState {
    pub greeted: BTreeSet<FormId>,
    pub next_idle_line: f64,
    pub quiet: BTreeMap<FormId, f64>,
    pub next_conversation_try: Option<f64>,
    pub next_chatter: Option<f64>,
    pub actor_chat_cooldown: BTreeMap<FormId, f64>,
    pub last_game_time: f64,
    pub last_session_epoch: Option<u64>,
    rng_state: u64,
    pub stats: OblivionSocialStats,
}

impl Default for OblivionSocialState {
    fn default() -> Self {
        Self {
            greeted: BTreeSet::new(),
            next_idle_line: 0.0,
            quiet: BTreeMap::new(),
            next_conversation_try: None,
            next_chatter: None,
            actor_chat_cooldown: BTreeMap::new(),
            last_game_time: 0.0,
            last_session_epoch: None,
            rng_state: 0x5EED_C0DE_1234_5678,
            stats: OblivionSocialStats::default(),
        }
    }
}

impl OblivionSocialState {
    /// Clears all transient timers and per-actor cooldowns (e.g. on save load / new game).
    pub fn reset(&mut self) {
        let stats = self.stats;
        *self = Self::default();
        self.stats = stats;
    }

    fn next_f32(&mut self) -> f32 {
        // Simple deterministic xorshift64* (no external crate dependency).
        let mut x = self.rng_state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng_state = x;
        let bits = (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as u32;
        (bits as f32) / ((1u32 << 24) as f32)
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        let lo = if lo.is_finite() { lo.max(0.0) } else { 0.0 };
        let hi = if hi.is_finite() { hi.max(lo) } else { lo };
        lo + (hi - lo) * self.next_f32()
    }

    fn may_say_idle_line(&self, actor: FormId, now: f64) -> bool {
        now >= self.next_idle_line && self.quiet.get(&actor).is_none_or(|&t| now >= t)
    }

    fn record_idle_line(&mut self, actor: FormId, now: f64) {
        self.quiet.retain(|_, until| now < *until);
        self.next_idle_line = now + IDLE_LINE_GAP;
        self.quiet.insert(actor, now + IDLE_LINE_AGAIN);
    }
}

/// Resolved ambient social settings read directly from winning GMSTs in the load order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SocialGmstSettings {
    pub timer_min: f32,
    pub timer_max: f32,
    pub chance: f32,
    pub radius: f32,
    pub chatter_min: f32,
    pub chatter_max: f32,
}

fn gmst_f32(game: &Game, name: &str, default: f32) -> f32 {
    game.world
        .forms
        .setting_f32(name)
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

/// Reads the winning TES4 social GMSTs from `game.world.forms` for the current space.
pub fn read_social_settings(game: &Game, is_interior: bool) -> SocialGmstSettings {
    let timer_min = gmst_f32(game, "fAISocialTimerForConversationsMin", DEFAULT_CHAT_TIMER_MIN).max(0.0);
    let timer_max = gmst_f32(game, "fAISocialTimerForConversationsMax", DEFAULT_CHAT_TIMER_MAX.max(timer_min)).max(timer_min);
    let ext_chance = gmst_f32(game, "fAISocialchanceForConversation", DEFAULT_CHAT_CHANCE);
    let chance = if is_interior {
        gmst_f32(game, "fAISocialchanceForConversationInterior", ext_chance)
    } else {
        ext_chance
    }
    .clamp(0.0, 100.0);
    let ext_radius = gmst_f32(game, "fAISocialRadiusToTriggerConversation", DEFAULT_CHAT_RADIUS);
    let radius = if is_interior {
        gmst_f32(
            game,
            "fAISocialRadiusToTriggerConversationInterior",
            if game.world.forms.setting_f32("fAISocialRadiusToTriggerConversation").is_some() {
                ext_radius
            } else {
                DEFAULT_CHAT_RADIUS_INTERIOR
            },
        )
    } else {
        ext_radius
    }
    .max(0.0);
    let chatter_min = gmst_f32(game, "fIdleChatterCommentTimer", DEFAULT_IDLE_CHATTER_TIMER).max(0.0);
    let chatter_max = gmst_f32(game, "fIdleChatterCommentTimerMax", chatter_min).max(chatter_min);
    SocialGmstSettings {
        timer_min,
        timer_max,
        chance,
        radius,
        chatter_min,
        chatter_max,
    }
}

fn package_allows_social(pkg: Option<OblivionPackageType>) -> bool {
    matches!(
        pkg,
        Some(OblivionPackageType::Wander | OblivionPackageType::Eat)
    )
}

const BLOCKING_SOCIAL_PKDT_FLAGS: u32 = fnv_game::package::flags::MUST_COMPLETE
    | fnv_game::package::flags::MUST_REACH_LOCATION
    | fnv_game::package::flags::NO_IDLE_ANIMS
    | fnv_game::package::flags::WEAPON_DRAWN
    | fnv_game::package::flags::PRETEND_IN_COMBAT
    | fnv_game::package::flags::NO_COMBAT_ALERT
    | fnv_game::package::flags::ALWAYS_RUN
    | fnv_game::package::flags::ALWAYS_SNEAK;

fn actor_distance_3d(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn same_social_space(state: &OblivionAiSystemState, npc: &OblivionNpcAiState) -> bool {
    same_nav_space(npc.space, npc.cell_id, state.player_space, state.player_cell_id)
        || (state.player_in_exterior && state.loaded_exterior_cells.contains(&npc.cell_id))
}

fn eligible_for_social(
    state: &OblivionAiSystemState,
    game: &Game,
    npc: &OblivionNpcAiState,
) -> bool {
    let id = npc.form_id;
    if id == FormId::PLAYER_REF
        || npc.cell_id == 0
        || npc.is_dead
        || npc.is_creature
        || npc.unconscious_timer > 0.0
        || npc.energy == 0
        || npc.walk_up_greet_active
        || npc.combat_target_player
        || !npc.path_waypoints.is_empty()
        || npc.waiting_door.is_some()
        || npc.escort_target.is_some()
        || npc.guided_by.is_some()
        || npc.current_disposition != OblivionCombatDisposition::Neutral
        || (npc.package_flags & BLOCKING_SOCIAL_PKDT_FLAGS != 0)
        || state.combatants.contains(&id)
        || !package_allows_social(npc.current_package)
    {
        return false;
    }
    if let Some(def) = game
        .extra
        .get(&id)
        .and_then(|e| e.current_package)
        .and_then(|pid| game.package_def(&pid))
    {
        if def.flags & BLOCKING_SOCIAL_PKDT_FLAGS != 0
            || def.sandbox_flag(fnv_game::package::type_flags::NO_CONVERSATION)
        {
            return false;
        }
    }
    if game.ai_off(id)
        || !game.present(id)
        || game.asleep(id)
        || game.awareness.state(id).in_combat()
        || game.is_talking(id)
        || game.talks_with_player(id)
        || game.in_actor_conversation(id)
        || game.in_package_talk(id)
        || game.in_say_to_between_actors(id)
        || game.oblivion_world.dlc.staff.frozen_actors.contains(&id)
        || game
            .extra
            .get(&id)
            .is_some_and(|e| e.dead || e.restrained || e.out_cold())
    {
        return false;
    }
    true
}

/// Runs one frame of TES4 ambient `HELLO` greetings, optional `IdleChatter` barks, and
/// ambient NPC-to-NPC conversations (`HELLO` -> `TCLT`/`TCLF`/`GOODBYE` chains).
///
/// `los_ok(a_pos, b_pos)` must return `true` when no solid geometry or closed door blocks
/// line of sight between the two world positions (in headless tests without physics, pass
/// `|_, _| true`).
pub fn tick_oblivion_social(
    state: &mut OblivionAiSystemState,
    game: &mut Game,
    is_interior: bool,
    session_epoch: Option<u64>,
    mut los_ok: impl FnMut([f32; 3], [f32; 3]) -> bool,
) -> Vec<OblivionSocialEvent> {
    let mut events = Vec::new();
    if let Some(epoch) = session_epoch {
        if state.social.last_session_epoch != Some(epoch) {
            state.social.reset();
            state.social.last_session_epoch = Some(epoch);
        }
    }
    if game.time_held() || game.loading || game.in_menu() || game.dialogue.is_some() {
        return events;
    }
    let now = game.time;
    if !now.is_finite() {
        return events;
    }
    if now + 1e-3 < state.social.last_game_time {
        let epoch = state.social.last_session_epoch;
        state.social.reset();
        state.social.last_session_epoch = epoch;
    }
    state.social.last_game_time = now;

    // Collect eligible, awake, non-combat NPCs in the player's loaded space.
    let candidates: Vec<(FormId, Option<fnv_nav::Space>, u32, [f32; 3])> = state
        .npcs
        .values()
        .filter(|npc| same_social_space(state, npc) && eligible_for_social(state, game, npc))
        .map(|npc| (npc.form_id, npc.space, npc.cell_id, npc.pos))
        .collect();

    let player_pos = state.player_pos;
    // Prune greeted actors who left or moved beyond re-arm distance.
    let rearm_dist = HELLO_DISTANCE * HELLO_REARM;
    let player_space = state.player_space;
    let player_cell_id = state.player_cell_id;
    let player_in_exterior = state.player_in_exterior;
    let loaded_exterior_cells = &state.loaded_exterior_cells;
    let npcs = &state.npcs;
    state.social.greeted.retain(|id| {
        npcs.get(id).is_some_and(|npc| {
            (same_nav_space(npc.space, npc.cell_id, player_space, player_cell_id)
                || (player_in_exterior && loaded_exterior_cells.contains(&npc.cell_id)))
                && actor_distance_3d(npc.pos, player_pos) <= rearm_dist
        })
    });

    // 1. Proximity `HELLO` greetings to the player.
    let hello_busy = game.speech.iter().any(|s| s.hello);
    for &(actor, _, _, pos) in &candidates {
        let dz = (pos[2] - player_pos[2]).abs();
        let dist = actor_distance_3d(pos, player_pos);
        if !dist.is_finite() || dist > HELLO_DISTANCE || dz > SOCIAL_MAX_Z_DELTA {
            continue;
        }
        if state.social.greeted.contains(&actor) || game.is_talking(actor) {
            continue;
        }
        if !los_ok(pos, player_pos) {
            continue;
        }
        // Mark greeted even if the area is cooling down so a crowd never cascades once the gap ends.
        state.social.greeted.insert(actor);
        if hello_busy || !state.social.may_say_idle_line(actor, now) {
            continue;
        }
        if let Some(line) = game.say_hello_fresh(actor) {
            state.social.record_idle_line(actor, now);
            state.social.stats.hellos_spoken = state.social.stats.hellos_spoken.saturating_add(1);
            events.push(OblivionSocialEvent::Hello {
                speaker: actor,
                line,
                distance: dist,
            });
            break;
        }
    }

    let settings = read_social_settings(game, is_interior);

    // 2. Optional `IdleChatter` barks (when the load order defines & populates the engine
    // Conversation-tab `IdleChatter` topic via `Game::idle_chatter_topic`).
    if let Some(topic) = game.idle_chatter_topic() {
        let due = match state.social.next_chatter {
            Some(t) => t,
            None => {
                let t = now + f64::from(state.social.range(settings.chatter_min, settings.chatter_max));
                state.social.next_chatter = Some(t);
                t
            }
        };
        if now >= due
            && now >= state.social.next_idle_line
            && !game.speech.iter().any(|s| s.hello)
        {
            let mut pool: Vec<(FormId, [f32; 3], f32)> = candidates
                .iter()
                .filter_map(|&(actor, _, _, pos)| {
                    let dist = actor_distance_3d(pos, player_pos);
                    let dz = (pos[2] - player_pos[2]).abs();
                    (dist.is_finite()
                        && dist <= HELLO_DISTANCE
                        && dz <= SOCIAL_MAX_Z_DELTA
                        && state.social.may_say_idle_line(actor, now)
                        && !game.is_talking(actor))
                    .then_some((actor, pos, dist))
                })
                .collect();
            if !pool.is_empty() {
                state.social.next_chatter = Some(
                    now + f64::from(state.social.range(settings.chatter_min, settings.chatter_max)),
                );
                while !pool.is_empty() {
                    let idx = ((state.social.next_f32() * pool.len() as f32) as usize)
                        .min(pool.len() - 1);
                    let (actor, pos, dist) = pool.swap_remove(idx);
                    if !los_ok(pos, player_pos) {
                        continue;
                    }
                    if let Some(line) = game.say_chatter(actor, topic) {
                        state.social.record_idle_line(actor, now);
                        state.social.stats.idle_chatter_spoken =
                            state.social.stats.idle_chatter_spoken.saturating_add(1);
                        events.push(OblivionSocialEvent::IdleChatter {
                            speaker: actor,
                            line,
                            distance: dist,
                        });
                        break;
                    }
                }
            }
        }
    }

    // 3. Ambient NPC-to-NPC conversations (`HELLO` -> `TCLT`/`TCLF`/`GOODBYE` chains).
    state.social.actor_chat_cooldown.retain(|_, until| now < *until);
    if game.hello_topic().is_none() || settings.radius <= 0.0 {
        return events;
    }
    let due = match state.social.next_conversation_try {
        Some(t) => t,
        None => {
            let t = now + f64::from(state.social.range(settings.timer_min, settings.timer_max));
            state.social.next_conversation_try = Some(t);
            t
        }
    };
    if now < due {
        return events;
    }

    type SocialPartner = (f32, FormId, [f32; 3]);
    type SocialStarterCandidates = (FormId, [f32; 3], Vec<SocialPartner>);
    let mut pairs: Vec<SocialStarterCandidates> = Vec::new();
    for i in 0..candidates.len() {
        let (a_id, a_space, a_cell, a_pos) = candidates[i];
        if state.social.actor_chat_cooldown.contains_key(&a_id) || game.is_talking(a_id) {
            continue;
        }
        let a_near_player = actor_distance_3d(a_pos, player_pos) <= CHAT_NEAR_PLAYER;
        let mut partners = Vec::new();
        for &(b_id, b_space, b_cell, b_pos) in &candidates {
            if b_id == a_id
                || state.social.actor_chat_cooldown.contains_key(&b_id)
                || game.is_talking(b_id)
                || !same_nav_space(a_space, a_cell, b_space, b_cell)
            {
                continue;
            }
            let b_near_player = actor_distance_3d(b_pos, player_pos) <= CHAT_NEAR_PLAYER;
            if !a_near_player && !b_near_player {
                continue;
            }
            if (a_pos[2] - b_pos[2]).abs() > SOCIAL_MAX_Z_DELTA {
                continue;
            }
            let dist = actor_distance_3d(a_pos, b_pos);
            if dist.is_finite() && dist <= settings.radius {
                partners.push((dist, b_id, b_pos));
            }
        }
        partners.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
        if !partners.is_empty() {
            pairs.push((a_id, a_pos, partners));
        }
    }
    // Keep the timer due when nobody eligible is near the player so the first pair heard
    // after walking into a crowded district speaks promptly.
    if pairs.is_empty() {
        return events;
    }

    state.social.next_conversation_try =
        Some(now + f64::from(state.social.range(settings.timer_min, settings.timer_max)));
    state.social.stats.conversation_attempts =
        state.social.stats.conversation_attempts.saturating_add(1);
    if state.social.next_f32() * 100.0 >= settings.chance {
        state.social.stats.conversations_blocked_chance =
            state.social.stats.conversations_blocked_chance.saturating_add(1);
        return events;
    }

    while !pairs.is_empty() {
        let idx = ((state.social.next_f32() * pairs.len() as f32) as usize).min(pairs.len() - 1);
        let (speaker, s_pos, partners) = pairs.swap_remove(idx);
        for (dist, listener, l_pos) in partners {
            if !los_ok(s_pos, l_pos) {
                continue;
            }
            if game.conversation_opener(speaker, listener).is_none() {
                state.social.stats.conversations_no_opener =
                    state.social.stats.conversations_no_opener.saturating_add(1);
                continue;
            }
            if let Ok(line) = game.start_ai_conversation(speaker, listener, None) {
                let rest = f64::from(state.social.range(settings.timer_min, settings.timer_max));
                state.social.actor_chat_cooldown.insert(speaker, now + rest);
                state.social.actor_chat_cooldown.insert(listener, now + rest);
                state.social.stats.conversations_started =
                    state.social.stats.conversations_started.saturating_add(1);
                events.push(OblivionSocialEvent::ConversationStarted {
                    speaker,
                    listener,
                    line,
                    distance: dist,
                });
                return events;
            }
        }
    }
    events
}

#[cfg(test)]
mod w2_bug7_tests {
    use super::*;

    #[test]
    fn w2_bug7_package_allows_social_only_wander_and_eat() {
        assert!(package_allows_social(Some(OblivionPackageType::Wander)));
        assert!(package_allows_social(Some(OblivionPackageType::Eat)));
        assert!(!package_allows_social(None));
        assert!(!package_allows_social(Some(OblivionPackageType::Escort)));
        assert!(!package_allows_social(Some(OblivionPackageType::Follow)));
        assert!(!package_allows_social(Some(OblivionPackageType::Travel)));
        assert!(!package_allows_social(Some(OblivionPackageType::Find)));
        assert!(!package_allows_social(Some(OblivionPackageType::UseItemAt)));
        assert!(!package_allows_social(Some(OblivionPackageType::Accompany)));
        assert!(!package_allows_social(Some(OblivionPackageType::CastMagic)));
        assert!(!package_allows_social(Some(OblivionPackageType::Ambush)));
        assert!(!package_allows_social(Some(OblivionPackageType::Sleep)));
    }
}
