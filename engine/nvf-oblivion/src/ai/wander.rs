//! Transient rests between local TES4 Wander legs. The resident furniture
//! controller owns marker, entry clip, occupied seat and get-up transitions.
use super::*;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WanderRest {
    remaining: f32,
    visits: u32,
    choose_seat: bool,
    seat: Option<FormId>,
    anchor: Option<([f32; 3], f32)>,
    held: bool,
}

impl WanderRest {
    pub fn seat(&self) -> Option<FormId> {
        self.seat
    }
    pub(super) fn interrupt(&mut self) {
        self.remaining = 0.;
        self.choose_seat = false;
        self.seat = None;
    }
    pub(super) fn arrive(&mut self, actor: FormId) {
        // [design] Stable variation per visit, independent of frame rate and
        // of other actors' iteration order. Not a claim about retail timings.
        self.visits = self.visits.wrapping_add(1);
        let seed = actor.0.wrapping_mul(0x9e3779b9) ^ self.visits.wrapping_mul(0x85ebca6b);
        self.remaining = 4. + ((seed >> 16) % 501) as f32 * 0.01;
        self.choose_seat = true;
    }
    pub(super) fn waiting(&mut self, dt: f32) -> bool {
        if self.remaining > 0. && dt.is_finite() && dt > 0. {
            self.remaining = (self.remaining - dt).max(0.);
            if self.remaining == 0. {
                self.interrupt();
            }
        }
        self.remaining > 0. || self.held
    }
    pub(super) fn contains(&self, p: [f32; 3]) -> bool {
        self.anchor
            .is_none_or(|(center, r)| Vec3::from(center).distance(p.into()) <= r)
    }
}

pub(super) fn sync(game: &fnv_game::Game<'_>, npc: &mut OblivionNpcAiState) {
    use fnv_game::package::{LocationKind, PackageType};
    let id = npc.form_id;
    let interrupted = game.is_talking(id)
        || game.talks_with_player(id)
        || game.walk_up_greets.contains_key(&id)
        || game.combat_target_of(id).is_some();
    npc.wander.held =
        game.furniture_use(id).is_some() || game.is_talking(id) || game.talks_with_player(id);
    let Some(def) = npc
        .authoritative_package_id
        .and_then(|p| game.package_def(&p))
        .filter(|p| p.ty == PackageType::Wander)
    else {
        if npc.current_package != Some(OblivionPackageType::Wander) {
            npc.wander = Default::default();
        }
        return;
    };
    if interrupted {
        npc.wander.interrupt();
    }
    if let Some(loc) = def.location {
        let center = match loc.kind {
            LocationKind::NearCurrent => Some(npc.wander.anchor.map_or(npc.pos, |a| a.0)),
            LocationKind::NearReference(_) | LocationKind::NearEditor => npc.package_target_pos,
            _ => None,
        };
        npc.wander.anchor = center.map(|p| (p, loc.radius.max(0) as f32));
    }
}

fn permitted(game: &fnv_game::Game<'_>, npc: &OblivionNpcAiState, id: FormId) -> Option<[f32; 3]> {
    use fnv_game::package::furniture;
    let r = game.world.placed.get(id)?;
    let flags = *game.data.furniture.get(&r.base)?;
    let pos = game.world.peek(id).map_or(r.pos, |s| s.pos);
    let compatible = if npc.current_package == Some(OblivionPackageType::Sleep) {
        flags & furniture::SLEEP != 0
    } else {
        flags & furniture::SIT != 0 && flags & furniture::SLEEP == 0
    };
    if !compatible
        || flags & 0x3fff_ffff == 0
        || game.cell_of(id) != Some(FormId(npc.cell_id))
        || (pos[2] - npc.pos[2]).abs() > 48.
        || Vec3::from(pos).distance(npc.pos.into()) > 128.
        || !npc.wander.contains(pos)
        || !game.present(id)
        || game.activation_refused(id)
        || game.parent_activate_only(id)
        || game.data.script_of_base(r.base).is_some()
        || game.ownership(id).is_some_and(|owner| {
            // An explicitly assigned bed authorizes this sleep even
            // inside another faction's cell. A bed's own owner wins.
            let assigned = npc.current_package == Some(OblivionPackageType::Sleep)
                && npc.package_target_ref == Some(id)
                && owner.from_cell;
            !assigned && !game.counts_as_owner(npc.form_id, &owner)
        })
        || game.furniture_used_by_other(npc.form_id, id)
    {
        return None;
    }
    Some(pos)
}

/// Called with the authoritative simulation world after accepted movement.
/// Search only on arrival. Recheck a selected chair while it is requested.
pub fn update_wander_seats(
    game: &fnv_game::Game<'_>,
    state: &mut OblivionAiSystemState,
    phys: &mut nvf_play::phys::PhysState,
) {
    use fnv_game::package::{type_flags, PackageType};
    let mut reserved = BTreeSet::new();
    for (&id, npc) in &mut state.npcs {
        // Sleep uses the same physical entry, reservation and release path as
        // seats. Only the furniture driver reports GetSleeping after entry.
        if npc.current_package == Some(OblivionPackageType::Sleep) {
            npc.wander.seat = None;
            if !game.is_oblivion()
                || npc.is_dead
                || npc.is_creature
                || npc.walk_up_greet_active
                || state.combatants.contains(&id)
                || game.is_talking(id)
                || game.talks_with_player(id)
            {
                continue;
            }
            let Some(def) = npc
                .authoritative_package_id
                .and_then(|p| game.package_def(&p))
                .filter(|p| p.ty == PackageType::Sleep)
            else {
                continue;
            };
            use fnv_game::package::{LocationKind, TargetKind};
            let mut eligible = |r: FormId| {
                let pos = permitted(game, npc, r)?;
                (!reserved.contains(&r)
                    && crate::steering::interaction_clear(phys, npc.pos, pos, Some(r)))
                .then_some(Vec3::from(pos).distance_squared(npc.pos.into()))
            };
            let location = def
                .location
                .map(|l| l.kind)
                .or_else(|| match def.target?.kind {
                    TargetKind::Reference(r) => Some(LocationKind::NearReference(r)),
                    TargetKind::ObjectId(b) => Some(LocationKind::ObjectId(b)),
                    TargetKind::ObjectType(t) => Some(LocationKind::ObjectType(t)),
                    _ => None,
                });
            let bed = match location {
                Some(LocationKind::NearReference(Some(r))) => {
                    if npc.package_target_ref != Some(r) {
                        None
                    } else if eligible(r).is_some() {
                        Some(r)
                    } else if let Some(anchor) = game.world.placed.get(r).filter(|p| {
                        !game.data.furniture.contains_key(&p.base)
                            && game.present(r)
                            && game.cell_of(r) == Some(FormId(npc.cell_id))
                    }) {
                        // A Sleep package may target a placed marker reference (e.g. XMarker)
                        // near beds rather than a FURN directly. Missing targets and
                        // ineligible explicit FURN targets still return None.
                        let anchor_pos = game.world.peek(r).map_or(anchor.pos, |s| s.pos);
                        let radius = def
                            .location
                            .map_or(256.0, |l| (l.radius.max(0) as f32).max(256.0));
                        game.world
                            .placed
                            .by_cell
                            .get(&FormId(npc.cell_id))
                            .into_iter()
                            .flatten()
                            .copied()
                            .filter(|&cand| {
                                game.world
                                    .placed
                                    .get(cand)
                                    .map(|p| game.world.peek(cand).map_or(p.pos, |s| s.pos))
                                    .is_some_and(|p| Vec3::from(p).distance(anchor_pos.into()) <= radius)
                            })
                            .filter_map(|cand| eligible(cand).map(|d| (d, cand)))
                            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                            .map(|(_, cand)| cand)
                    } else {
                        None
                    }
                }
                // PACK object-type 11 is Furniture (package::object_type_name).
                Some(LocationKind::ObjectId(Some(_)) | LocationKind::ObjectType(11)) => game
                    .world
                    .placed
                    .by_cell
                    .get(&FormId(npc.cell_id))
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|&r| match location {
                        Some(LocationKind::ObjectId(base)) => {
                            game.world.placed.get(r).map(|p| p.base) == base
                        }
                        _ => true,
                    })
                    .filter_map(|r| eligible(r).map(|d| (d, r)))
                    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                    .map(|(_, r)| r),
                _ => None,
            };
            if let Some(r) = bed {
                reserved.insert(r);
            }
            npc.wander.seat = bed;
            continue;
        }
        // A Travel destination can itself be a seat. Request that exact
        // reference on arrival, never a neighbouring object or a marker.
        if npc.current_package == Some(OblivionPackageType::Travel) {
            let destination = npc
                .authoritative_package_id
                .and_then(|p| game.package_def(&p))
                .filter(|p| p.ty == PackageType::Travel)
                .and_then(|p| p.location)
                .and_then(|loc| match loc.kind {
                    fnv_game::package::LocationKind::NearReference(target) => target,
                    _ => None,
                });
            npc.wander.seat = destination.filter(|&r| {
                npc.package_target_ref == Some(r)
                    && !npc.is_dead
                    && !npc.is_creature
                    && !npc.walk_up_greet_active
                    && !state.combatants.contains(&id)
                    && !reserved.contains(&r)
                    && permitted(game, npc, r).is_some_and(|pos| {
                        crate::steering::interaction_clear(phys, npc.pos, pos, Some(r))
                    })
            });
            if let Some(r) = npc.wander.seat {
                reserved.insert(r);
            }
            continue;
        }
        if !npc.wander.choose_seat && npc.wander.seat.is_none() {
            continue;
        }
        let search = std::mem::take(&mut npc.wander.choose_seat);
        if npc.is_creature
            || npc.is_dead
            || npc.walk_up_greet_active
            || state.combatants.contains(&id)
            || npc
                .authoritative_package_id
                .and_then(|p| game.package_def(&p))
                .is_none_or(|p| {
                    p.ty != PackageType::Wander
                        || p.sandbox_flag(type_flags::NO_FURNITURE)
                        || p.location.is_none()
                })
        {
            npc.wander.seat = None;
            continue;
        }
        if search {
            npc.wander.seat = game
                .world
                .placed
                .by_cell
                .get(&FormId(npc.cell_id))
                .into_iter()
                .flatten()
                .copied()
                .filter(|r| !reserved.contains(r))
                .filter_map(|r| permitted(game, npc, r).map(|pos| (r, pos)))
                .filter(|&(r, pos)| crate::steering::interaction_clear(phys, npc.pos, pos, Some(r)))
                .min_by(|(_, a), (_, b)| {
                    Vec3::from(*a)
                        .distance_squared(npc.pos.into())
                        .total_cmp(&Vec3::from(*b).distance_squared(npc.pos.into()))
                })
                .map(|(r, _)| r);
            if npc.wander.seat.is_some() {
                npc.wander.remaining += 6.;
            }
        } else if npc
            .wander
            .seat
            .is_some_and(|r| reserved.contains(&r) || permitted(game, npc, r).is_none())
        {
            npc.wander.seat = None;
        }
        if let Some(r) = npc.wander.seat {
            reserved.insert(r);
        }
    }
}
