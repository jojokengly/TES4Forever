//! TES4 record-driven portal traversal and legacy save state.
//! Strictly gated on `Game::is_oblivion()` (`HeaderFormat::Tes4`) so Fallout: New Vegas
//! and TTW games are completely unaffected.

use crate::game::Game;
pub(crate) mod ordinary;
use fnv_sim::FormId;

pub use fnv_oblivion::dlc_gates_state::{
    AdoringFanState, ArenaRank, ArenaState, ArenaTeam, DarkBrotherhoodState, GateReturnAnchor,
    GrayCowlState, OblivionGateState, PlayerHouseId, PlayerHousingState, SigilCollapseOutcome,
    SpectatorBet,
};

// ============================================================================
// 1. Generic Oblivion Gate Portals & Plane Worldspace Detection
// ============================================================================

/// Bit 0 (`0x01`) in `DOOR.FNAM` marks a door as an Oblivion Gate portal
/// [documented: UESP TES4 Mod Format DOOR FNAM; observed: 2006 GOG GOTY Oblivion.esm v1.2.0416, 24 DOOR FNAM&0x01].
pub const DOOR_FNAM_OBLIVION_GATE: u8 = 0x01;

/// Bit 2 (`0x04`) in `WRLD.DATA` marks a worldspace as an Oblivion plane
/// [documented: UESP TES4 Mod Format WRLD DATA; observed: 2006 GOG GOTY Oblivion.esm v1.2.0416, 14 WRLD DATA&0x04].
pub const WRLD_DATA_OBLIVION_PLANE: u8 = 0x04;

/// Winning TES4 random teleport contracts. Only doors supplying TNAM
/// need a placement lookup. Keep repeated world links in authored order.
#[derive(Default, Debug)]
pub(crate) struct RandomPortals {
    ordinary: ordinary::Index,
    worlds: std::collections::HashMap<FormId, Vec<FormId>>,
    markers: std::collections::BTreeMap<FormId, FormId>,
}

impl RandomPortals {
    pub(crate) fn build(
        lo: &fnv_esm::LoadOrder,
        winners: &[(u32, usize, &fnv_esm::raw::Record)],
        refs: &fnv_sim::RefTable,
    ) -> Self {
        use fnv_esm::raw::record_flags::DELETED;
        let mut out = Self::default();
        let resolve = |pi, bytes: &[u8]| {
            let id = u32::from_le_bytes(bytes.try_into().ok()?);
            lo.to_global(pi, id).filter(|&i| i != 0).map(FormId)
        };
        // [observed: GOG Oblivion.esm 1.2.0416, repeated DOOR.TNAM
        // world links and REFR.XRTM local arrival markers]
        for &(id, pi, rec) in winners {
            if &rec.header.sig != b"DOOR" || rec.header.flags & DELETED != 0 {
                continue;
            }
            let mut targets = Vec::new();
            let mut gate = false;
            let mut random = false;
            let mut flags = None;
            let ok = rec.visit_subrecords(|sig, bytes| match sig {
                b"FNAM" => {
                    gate = matches!(bytes, [flags] if flags & DOOR_FNAM_OBLIVION_GATE != 0);
                    flags = Some(matches!(bytes, [0]));
                }
                b"TNAM" => {
                    random = true;
                    targets.extend(resolve(pi, bytes));
                }
                _ => {}
            });
            if ok.is_ok() && gate && random {
                out.worlds.insert(FormId(id), targets);
            } else if random && !gate {
                // Preserve intent even if every target is missing or malformed.
                if ok.is_err() || flags == Some(false) {
                    targets.clear();
                }
                out.ordinary.targets.insert(FormId(id), targets);
            }
        }
        if out.worlds.is_empty() && out.ordinary.targets.is_empty() {
            return out;
        }
        for r in refs.refs.values() {
            let ordinary = out.ordinary.targets.contains_key(&r.base);
            if r.teleport.is_some() || (!ordinary && !out.worlds.contains_key(&r.base)) {
                continue;
            }
            let Some(def) = lo.index.get(&r.id.0).and_then(|v| v.last()) else {
                continue;
            };
            let pi = def.plugin as usize;
            let rec = lo.records[pi][def.ordinal as usize];
            if rec.header.flags & DELETED != 0 || &rec.header.sig != b"REFR" {
                continue;
            }
            let mut marker = None;
            let mut fixed = false;
            let mut markers = 0;
            let ok = rec.visit_subrecords(|sig, bytes| match sig {
                b"XRTM" => {
                    markers += 1;
                    marker = resolve(pi, bytes);
                }
                b"XTEL" => fixed = true,
                _ => {}
            });
            let Some(marker) = marker.filter(|_| ok.is_ok() && !fixed && (!ordinary || markers == 1)) else {
                continue;
            };
            // PlacedRef tolerates missing DATA by filling zeros. That is
            // not a valid authored arrival, even in a loaded origin cell.
            let Some(owner) = lo.index.get(&marker.0).and_then(|v| v.last()) else {
                continue;
            };
            let record = lo.records[owner.plugin as usize][owner.ordinal as usize];
            let mut pose = false;
            let mut poses = 0;
            if record.header.flags & DELETED == 0
                && record
                    .visit_subrecords(|sig, bytes| {
                        if sig == b"DATA" {
                            poses += 1;
                            pose = bytes.len() == 24
                                && bytes
                                    .as_chunks::<4>()
                                    .0
                                    .iter()
                                    .all(|&b| f32::from_le_bytes(b).is_finite());
                        }
                    })
                    .is_ok()
                && pose && (!ordinary || poses == 1)
            {
                if ordinary {
                    out.ordinary.insert(refs, r.id, marker);
                } else {
                    out.markers.insert(r.id, marker);
                }
            }
        }
        out.ordinary.sort(lo);
        out
    }
}

/// Resolve a placed gate's own landing. XRTM names the marker in
/// *this* world, so crossing uses the other gate's marker.
fn landing(game: &Game<'_>, gate: FormId) -> Option<(FormId, fnv_sim::refs::Teleport)> {
    let refs = game.world.placed;
    let placed = refs.get(gate)?;
    let world = game.world.worldspace_of(gate)?;
    let marker = *game.data.random_portals.markers.get(&gate)?;
    let m = refs.get(marker)?;
    if !game.world.present(gate)
        || !game.world.present(marker)
        || !live_record(game.data, marker)
        || game.activation_refused(gate)
        || !gate_ref_is_flagged_door(game, gate)
        || placed.teleport.is_some()
        || game.world.worldspace_of(marker) != Some(world)
        || refs.world_of(placed.cell?) != Some(world)
        || &m.sig != b"REFR"
        || !live_record(game.data, world)
        || !live_record(game.data, m.base)
        || game.data.sig(world) != Some(*b"WRLD")
        || marker == gate
    {
        return None;
    }
    let (pos, rot) = game
        .world
        .peek(marker)
        .map_or((m.pos, m.rot), |r| (r.pos, r.rot));
    if !pos.iter().chain(&rot).all(|x| x.is_finite()) {
        return None;
    }
    let cell = refs.world_cell_at(world, pos)?;
    if !live_record(game.data, cell) {
        return None;
    }
    Some((
        world,
        fnv_sim::refs::Teleport {
            door: gate,
            pos,
            rot,
            no_alarm: false,
        },
    ))
}

fn live_record(data: &crate::data::GameData, id: FormId) -> bool {
    data.sig(id).is_some()
        && data.form_flags.get(&id).copied().unwrap_or_default()
            & fnv_esm::raw::record_flags::DELETED
            == 0
}

/// [design] Sample a TNAM occurrence, then an eligible return in that
/// world. Order by FormID, never by hash iteration. Peek at the saved
/// stream so a locked or otherwise refused door consumes no randomness.
pub(crate) fn destination(
    game: &Game<'_>,
    actor: FormId,
    gate: FormId,
    base: FormId,
) -> fnv_sim::world::DoorDestination {
    use fnv_sim::world::DoorDestination::{Link, Placed, Unavailable};
    use rand_core::RngCore;
    let index = &game.data.random_portals;
    let Some(worlds) = index.worlds.get(&base) else {
        return Placed;
    };
    if game
        .world
        .placed
        .get(gate)
        .is_some_and(|p| p.teleport.is_some())
    {
        return Placed;
    }
    let state = &game.oblivion_world.gates;
    if actor != FormId::PLAYER_REF || state.crisis_ended {
        return Unavailable;
    }
    if !departure(game).is_some_and(|a| a.pos.iter().all(|x| x.is_finite()) && a.rot_z.is_finite())
    {
        return Unavailable;
    }
    let Some((origin, _)) = landing(game, gate) else {
        return Unavailable;
    };
    if game.world.worldspace_of(actor) != Some(origin) {
        return Unavailable;
    }
    let reverse = is_oblivion_plane_world_in(game.data, origin);
    let bound = if reverse {
        let Some(entry) = state.active_gate_ref else {
            return Unavailable;
        };
        if state.random_links.get(&entry) != Some(&gate) || state.active_world != Some(origin) {
            return Unavailable;
        }
        Some(entry)
    } else {
        if state.active_gate_ref.is_some() {
            return Unavailable;
        }
        state.random_links.get(&gate).copied()
    };
    let mut choices = std::collections::BTreeMap::<_, Vec<_>>::new();
    for &peer in index.markers.keys() {
        if bound.is_some_and(|id| id != peer) {
            continue;
        }
        let Some(dest) = game.world.worldspace_of(peer) else {
            continue;
        };
        if !worlds.contains(&dest) || reverse == is_oblivion_plane_world_in(game.data, dest) {
            continue;
        }
        let reciprocal = game
            .world
            .placed
            .get(peer)
            .and_then(|p| index.worlds.get(&p.base))
            .is_some_and(|targets| targets.contains(&origin));
        if !reciprocal {
            continue;
        }
        if let Some((_, tp)) = landing(game, peer) {
            choices.entry(dest).or_default().push(tp);
        }
    }
    let eligible: Vec<_> = worlds.iter().filter_map(|id| choices.get(id)).collect();
    if eligible.is_empty() {
        return Unavailable;
    }
    let mut rng = game.rng.clone();
    let mut pick = |n: usize| ((u64::from(rng.next_u32()) * n as u64) >> 32) as usize;
    let peers = eligible[pick(eligible.len())];
    Link(peers[pick(peers.len())])
}

/// Capture before the default action. Commit only after the consumer
/// accepts a real exterior transfer (including a script's Activate).
pub fn departure(game: &Game<'_>) -> Option<GateReturnAnchor> {
    let player = FormId::PLAYER_REF;
    let world = game.world.worldspace_of(player)?;
    let (cell, pos, rot) = game
        .world
        .peek(player)
        .map(|p| (p.cell, p.pos, p.rot))
        .or_else(|| {
            game.world
                .placed
                .get(player)
                .map(|p| (p.cell, p.pos, p.rot))
        })?;
    Some(GateReturnAnchor {
        world: Some(world),
        cell,
        pos,
        rot_z: rot[2],
    })
}

pub fn commit_crossing(
    game: &mut Game<'_>,
    door: FormId,
    peer: FormId,
    destination: FormId,
    anchor: GateReturnAnchor,
) -> bool {
    if !game.is_oblivion()
        || game.world.worldspace_of(FormId::PLAYER_REF) != Some(destination)
        || !game
            .world
            .peek(FormId::PLAYER_REF)
            .is_some_and(|p| p.pos.iter().chain(&p.rot).all(|x| x.is_finite()))
    {
        return false;
    }
    if !is_oblivion_plane_world_in(game.data, destination) {
        // Ordinary departure leaves the portal open and preserves its pair.
        let gates = &mut game.oblivion_world.gates;
        if gates.active_world.is_some() && gates.active_world == anchor.world {
            gates.clear_visit();
        }
        return false;
    }
    if anchor.world.is_none()
        || anchor.world != game.world.worldspace_of(door)
        || !record_gate_entry_anchor_on_game(game, door, destination, anchor)
    {
        return false;
    }
    if game.data.random_portals.markers.contains_key(&door)
        && game
            .oblivion_world
            .gates
            .random_links
            .insert(door, peer)
            .is_none()
    {
        use rand_core::RngCore;
        // Consume exactly the two words previewed for world and peer.
        game.rng.next_u64();
    }
    true
}

fn record_flags_u8(data: &crate::data::GameData, form: FormId, sub_sig: &[u8; 4]) -> Option<u8> {
    if !live_record(data, form) {
        return None;
    }
    let fields = data.record_fields.get(&form)?;
    let (_, val) = fields.iter().find(|(s, _)| s == sub_sig)?;
    let raw = val
        .get("value")
        .and_then(serde_json::Value::as_u64)
        .or_else(|| val.as_u64())?;
    u8::try_from(raw).ok()
}

/// Returns `true` when the winning `DOOR` record at `form` carries `FNAM & 0x01`
/// [documented: UESP TES4 Mod Format DOOR FNAM; observed: 2006 GOG GOTY Oblivion.esm v1.2.0416, 24 DOOR FNAM&0x01].
pub fn is_oblivion_gate_door_in(data: &crate::data::GameData, form: FormId) -> bool {
    data.sig(form).as_ref() == Some(b"DOOR")
        && record_flags_u8(data, form, b"FNAM")
            .is_some_and(|flags| (flags & DOOR_FNAM_OBLIVION_GATE) != 0)
}

/// Returns `true` when the winning `WRLD` record at `world` carries `DATA & 0x04`
/// [documented: UESP TES4 Mod Format WRLD DATA; observed: 2006 GOG GOTY Oblivion.esm v1.2.0416, 14 WRLD DATA&0x04].
pub fn is_oblivion_plane_world_in(data: &crate::data::GameData, world: FormId) -> bool {
    data.sig(world).as_ref() == Some(b"WRLD")
        && record_flags_u8(data, world, b"DATA")
            .is_some_and(|flags| (flags & WRLD_DATA_OBLIVION_PLANE) != 0)
}

// GateReturnAnchor, OblivionGateState, SigilCollapseOutcome re-exported from fnv_oblivion::dlc_gates_state.

fn gate_ref_is_flagged_door(game: &Game<'_>, gate_ref: FormId) -> bool {
    let base = game
        .world
        .peek(gate_ref)
        .map(|s| s.base)
        .or_else(|| game.world.placed.get(gate_ref).map(|p| p.base));
    match base {
        Some(b) => is_oblivion_gate_door_in(game.data, b),
        None => false,
    }
}

/// Captures the player's return anchor and records an active portal transfer
/// when `target_world` carries `WRLD.DATA & 0x04` and `gate_ref` resolves to a
/// `DOOR` carrying `FNAM & 0x01`.
pub fn record_gate_entry_anchor_on_game(
    game: &mut Game<'_>,
    gate_ref: FormId,
    target_world: FormId,
    anchor: GateReturnAnchor,
) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    if !anchor.pos.iter().all(|v| v.is_finite())
        || !anchor.rot_z.is_finite()
        || anchor
            .world
            .is_some_and(|w| is_oblivion_plane_world_in(game.data, w))
    {
        return false;
    }
    if !is_oblivion_plane_world_in(game.data, target_world)
        || !gate_ref_is_flagged_door(game, gate_ref)
    {
        return false;
    }
    if game.oblivion_world.gates.crisis_ended
        || game.oblivion_world.gates.closed_gates.contains(&gate_ref)
        || game.oblivion_scripts.closed_gates.contains(&gate_ref)
    {
        return false;
    }
    if game.oblivion_world.gates.active_gate_ref.is_some() {
        return false;
    }
    game.oblivion_world.gates.active_gate_ref = Some(gate_ref);
    game.oblivion_world.gates.active_world = Some(target_world);
    game.oblivion_world.gates.return_anchor = Some(anchor);
    true
}

// [observed: 2006 GOG GOTY Oblivion.esm v1.2.0416, 9/12 DOOR.FNAM&0x01 gate scripts
// early-return on `GetDisabled == 1` and advance quest stages on `GetDestroyed == 1`].
// [design] Mark a closed portal reference as destroyed (`GetDestroyed == 1`) without
// disabling it (`GetDisabled == 0`), so gate `GameMode` scripts observe closure while
// `Game::activation_refused` blocks hand/scripted re-entry and hides rollover prompts.
pub(crate) fn mark_closed_portal(game: &mut Game<'_>, gate: FormId) {
    game.extra.entry(gate).or_default().destroyed = true;
}

/// Only repair a still-disabled placed gate. On cold restore the session
/// override is gone and the original XESP (including inversion) already governs.
pub(crate) fn restore_legacy_enable(game: &mut Game<'_>, gate: FormId) {
    let Some(placed) = game.world.placed.get(gate) else {
        return;
    };
    if !gate_ref_is_flagged_door(game, gate)
        || !game
            .world
            .peek(gate)
            .is_some_and(|r| !r.enabled() && !r.deleted())
    {
        return;
    }
    if let Some(parent) = game.world.enable_parent(gate) {
        if game.world.keeps_own_enable(gate) && !parent.opposite {
            game.world.set_enable_parent(gate, Some(parent.reference));
        }
    } else if !placed.initially_disabled() {
        let _ = game.world.set_enabled(gate, true);
    }
}

/// Single generic, idempotent gate-collapse transaction for OBScript
/// `CloseCurrentOblivionGate [iNoResetFlag]` (`oblivion_scripts.rs`).
///
/// Marks the tracked portal reference destroyed (`GetDestroyed == 1`, keeping
/// `GetDisabled == 0`), records closure in BOTH `state.closed_gates` and
/// `game.oblivion_scripts.closed_gates`, increments `current_gate_closed_count`
/// exactly ONCE per unique gate, and ALWAYS returns the player to the saved
/// `return_anchor` (`_no_reset` controls Oblivion worldspace cell reset only,
/// never suppressing the player's return teleport)
/// `[documented: CS CloseCurrentOblivionGate syntax; observed: 2006 GOG GOTY Oblivion.esm v1.2.0416, 3 scripts call CloseCurrentOblivionGate 1]`.
///
/// Quest stages, rewards, items, and fame belong strictly to the loaded plugin's
/// scripts and are never synthesized here.
fn collapse_gate_transaction(
    game: &mut Game<'_>,
    state: &mut OblivionGateState,
    _no_reset: bool,
) -> SigilCollapseOutcome {
    if !game.is_oblivion() {
        return SigilCollapseOutcome::NotOblivion;
    }
    let Some(gate_ref) = state.active_gate_ref else {
        return SigilCollapseOutcome::NoActiveGate;
    };
    if state.closed_gates.contains(&gate_ref)
        || game.oblivion_scripts.closed_gates.contains(&gate_ref)
    {
        state.closed_gates.insert(gate_ref);
        game.oblivion_scripts.closed_gates.insert(gate_ref);
        mark_closed_portal(game, gate_ref);
        state.clear_visit();
        return SigilCollapseOutcome::AlreadyClosed(gate_ref);
    }

    let return_anchor = state.return_anchor;

    state.clear_visit();
    state.closed_gates.insert(gate_ref);
    game.oblivion_scripts.closed_gates.insert(gate_ref);

    game.oblivion_scripts.current_gate_closed_count = game
        .oblivion_scripts
        .current_gate_closed_count
        .saturating_add(1);
    mark_closed_portal(game, gate_ref);

    if let Some(anchor) = return_anchor {
        crate::functions::refs::put_ref(
            game,
            FormId::PLAYER_REF,
            anchor.cell,
            anchor.pos,
            Some([0.0, 0.0, anchor.rot_z]),
        );
    }

    SigilCollapseOutcome::Collapsed {
        gate_ref,
        fame_awarded: 0,
        return_anchor,
        total_closed: game.oblivion_scripts.current_gate_closed_count,
    }
}

/// Enters an Oblivion Gate portal, saving the player's Cyrodiil return anchor and moving
/// the player into `target_world` / `entry_cell` at `entry_pos`.
///
/// Strictly gated on `Game::is_oblivion()` (returns `false` for FNV/TTW).
pub fn enter_oblivion_gate(
    game: &mut Game<'_>,
    state: &mut OblivionGateState,
    gate_ref: FormId,
    target_world: FormId,
    entry_cell: Option<FormId>,
    entry_pos: [f32; 3],
) -> bool {
    if !game.is_oblivion() {
        return false;
    }
    if !is_oblivion_plane_world_in(game.data, target_world)
        || !gate_ref_is_flagged_door(game, gate_ref)
    {
        return false;
    }
    if state.crisis_ended
        || state.closed_gates.contains(&gate_ref)
        || game.oblivion_scripts.closed_gates.contains(&gate_ref)
    {
        return false;
    }
    let prev_world = game.world.worldspace_of(FormId::PLAYER_REF);
    let Ok(player) = game.world.get(FormId::PLAYER_REF) else {
        return false;
    };
    let anchor = GateReturnAnchor {
        world: prev_world,
        cell: player.cell,
        pos: player.pos,
        rot_z: player.rot[2],
    };
    crate::functions::refs::put_ref(game, FormId::PLAYER_REF, entry_cell, entry_pos, None);
    state.active_gate_ref = Some(gate_ref);
    state.active_world = Some(target_world);
    state.return_anchor = Some(anchor);
    true
}

/// Retired hardcoded sigil-activator shortcut. Activator rewards, fame, quest
/// stages, and gate closure belong strictly to the loaded plugin's `OnActivate`
/// script calling `AddItem`, `ModPCFame`, `SetStage`, and `CloseCurrentOblivionGate`.
pub fn activate_sigil_stone(
    game: &mut Game<'_>,
    _state: &mut OblivionGateState,
    _sigil_activator_base: FormId,
    _awarded_stone: Option<FormId>,
) -> SigilCollapseOutcome {
    if !game.is_oblivion() {
        SigilCollapseOutcome::NotOblivion
    } else {
        SigilCollapseOutcome::NoActiveGate
    }
}

fn valid_session(game: &Game<'_>) -> bool {
    let gates = &game.oblivion_world.gates;
    // A tower interior has no worldspace. A different exterior cannot
    // still be part of the saved visit.
    gates.return_anchor.is_some_and(|anchor| {
        anchor
            .cell
            .is_some_and(|id| live_record(game.data, id) && game.data.sig(id) == Some(*b"CELL"))
            && anchor.pos.iter().all(|v| v.is_finite())
            && anchor.rot_z.is_finite()
            && anchor
                .cell
                .and_then(|cell| game.world.placed.world_of(cell))
                == anchor.world
    }) && game
        .world
        .worldspace_of(FormId::PLAYER_REF)
        .is_none_or(|w| Some(w) == gates.active_world)
}

/// Scripted `CloseCurrentOblivionGate` entry point sharing the single idempotent
/// collapse transaction without doubling scripted quest rewards.
///
/// Only closes the currently tracked active gate (`state.active_gate_ref`).
/// If no gate is active, returns `AlreadyClosed(subject)` when `subject` was already
/// closed (preserving idempotent repeat reporting), or `NoActiveGate` for any other
/// reference so an unrelated script subject is never disabled or counted.
pub fn close_current_gate_scripted_on_game(
    game: &mut Game<'_>,
    subject_hint: Option<FormId>,
) -> SigilCollapseOutcome {
    close_current_gate_scripted_with_flags_on_game(game, subject_hint, false)
}

/// Closes the active Oblivion Gate from OBScript `CloseCurrentOblivionGate [iNoResetFlag]`
/// `[documented: CS CloseCurrentOblivionGate syntax]`.
pub fn close_current_gate_scripted_with_flags_on_game(
    game: &mut Game<'_>,
    subject_hint: Option<FormId>,
    no_reset: bool,
) -> SigilCollapseOutcome {
    if !game.is_oblivion() {
        return SigilCollapseOutcome::NotOblivion;
    }
    let Some(active_ref) = game.oblivion_world.gates.active_gate_ref else {
        if let Some(sub) = subject_hint {
            if game.oblivion_world.gates.closed_gates.contains(&sub)
                || game.oblivion_scripts.closed_gates.contains(&sub)
            {
                return SigilCollapseOutcome::AlreadyClosed(sub);
            }
        }
        return SigilCollapseOutcome::NoActiveGate;
    };
    let valid_world = game
        .oblivion_world
        .gates
        .active_world
        .is_some_and(|w| is_oblivion_plane_world_in(game.data, w));
    if !valid_world || !gate_ref_is_flagged_door(game, active_ref) || !valid_session(game) {
        return SigilCollapseOutcome::NoActiveGate;
    }
    let mut gates = std::mem::take(&mut game.oblivion_world.gates);
    let outcome = collapse_gate_transaction(game, &mut gates, no_reset);
    game.oblivion_world.gates = gates;
    outcome
}

/// Idempotently closes and marks destroyed a specific gate reference (for
/// `CloseOblivionGate` / `ForceCloseOblivionGate`). Returns `true` if newly closed.
pub fn close_specific_gate_idempotent_on_game(game: &mut Game<'_>, gate_ref: FormId) -> bool {
    if !game.is_oblivion() || !gate_ref_is_flagged_door(game, gate_ref) {
        return false;
    }
    if game.oblivion_world.gates.active_gate_ref == Some(gate_ref) && valid_session(game) {
        return matches!(
            close_current_gate_scripted_on_game(game, Some(gate_ref)),
            SigilCollapseOutcome::Collapsed { .. }
        );
    }
    let a = game.oblivion_world.gates.closed_gates.insert(gate_ref);
    let b = game.oblivion_scripts.closed_gates.insert(gate_ref);
    mark_closed_portal(game, gate_ref);
    if game.oblivion_world.gates.active_gate_ref == Some(gate_ref) {
        game.oblivion_world.gates.clear_visit();
    }
    // Either legacy set alone already accounts for this gate.
    if a && b {
        game.oblivion_scripts.current_gate_closed_count = game
            .oblivion_scripts
            .current_gate_closed_count
            .saturating_add(1);
    }
    a && b
}

/// Canonical `Game`-attached Oblivion Gate entry operating on `game.oblivion_world.gates`.
pub fn enter_oblivion_gate_on_game(
    game: &mut Game<'_>,
    gate_ref: FormId,
    target_world: FormId,
    entry_cell: Option<FormId>,
    entry_pos: [f32; 3],
) -> bool {
    let mut gates = std::mem::take(&mut game.oblivion_world.gates);
    let ok = enter_oblivion_gate(
        game,
        &mut gates,
        gate_ref,
        target_world,
        entry_cell,
        entry_pos,
    );
    game.oblivion_world.gates = gates;
    ok
}

/// Canonical `Game`-attached Sigil Stone activation operating on `game.oblivion_world.gates`.
pub fn activate_sigil_stone_on_game(
    game: &mut Game<'_>,
    sigil_activator_base: FormId,
    awarded_stone: Option<FormId>,
) -> SigilCollapseOutcome {
    let mut gates = std::mem::take(&mut game.oblivion_world.gates);
    let outcome = activate_sigil_stone(game, &mut gates, sigil_activator_base, awarded_stone);
    game.oblivion_world.gates = gates;
    outcome
}

// Arena, Housing, Dark Brotherhood, and Gray Cowl state types re-exported from fnv_oblivion::dlc_gates_state.
