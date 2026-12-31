//! [design] Narrow hooks for the supervised TES4 pilot. No pose writes here.
use super::{Place, PlannedPortalQueue, Space};
use fnv_nav::{Follower, PathParams};
use nvf_play::{control::Crosshair, phys::PhysState};

/// The graph endpoint is a verified stance, not the raised door pivot.
/// Walk closer if the generic follower would consume the endpoint too early.
/// The normal first-hit check still owns activation on arrival.
pub fn approach_threshold(
    f: &mut Follower,
    phys: &mut PhysState,
    feet: [f32; 3],
    threshold: Option<(u32, [f32; 3])>,
) {
    let Some((id, pivot)) = threshold else { return };
    let Some(leg) = f.path.legs.get(f.leg) else {
        return;
    };
    let Some(end) = leg.points.last() else { return };
    let distance = (feet[0] - end[0]).hypot(feet[1] - end[1]);
    if distance <= f.door_radius + 1.0
        && distance > 6.
        && !crate::navmesh::first_hit_door(phys, feet, pivot, fnv_sim::FormId(id))
    {
        f.door_radius = f.door_radius.min(6.);
    }
}

/// Probe only the interior of the proposed line. No budget, authorization
/// or receipt is issued until the caller submits the single selected witness.
/// Missing geometry and protected boundaries are terminal.
pub fn preflight<T>(
    from: Place,
    to: Place,
    mut probe: impl FnMut(Place) -> T,
    shorten: impl Fn(&T) -> bool,
) -> (Place, T) {
    let original = probe(to);
    if from.space == to.space && shorten(&original) {
        let [x, y, z] = from.pos;
        let [dx, dy, dz] = [to.pos[0] - x, to.pos[1] - y, to.pos[2] - z];
        let length = dx.hypot(dy);
        if length.is_finite() && dz.is_finite() {
            for t in [0.75, 0.5, 0.25] {
                if length * t <= 24. {
                    break;
                }
                let candidate = Place {
                    pos: [x + dx * t, y + dy * t, z + dz * t],
                    ..from
                };
                let witness = probe(candidate);
                if !shorten(&witness) {
                    return (candidate, witness);
                }
            }
        }
    }
    (to, original)
}

/// Record the ray Activation will publish. PickWindow still checks the exact
/// frame, current origin and direction, and its original two-second deadline.
pub fn issue_direction(eye: [f32; 3], look: [f32; 3], cross: Option<&Crosshair>) -> [f32; 3] {
    Crosshair::ray(cross, eye, look).1
}

#[derive(Default, Debug, Clone)]
pub(super) struct BypassHistory {
    recent: Vec<super::PlannedPortalStep>,
    returned: Vec<(Space, u32)>,
}

impl PlannedPortalQueue {
    /// A legitimate bypass can return to the original world at a different
    /// door. Reject only a repeated pair of identical directed transitions,
    /// including their landing data. The existing transition cap bounds history.
    pub(super) fn remember_bypass(&mut self, door: Option<u32>, landed: Space) {
        let Some(step) = self.remaining.front().filter(|s| {
            self.bypass_active
                && door == Some(s.door.door)
                && landed == s.to_space
                && s.from_space != landed
        }) else {
            self.history.recent.clear();
            return;
        };
        self.history.recent.push(*step);
        if let [.., a, b, c, d] = self.history.recent.as_slice() {
            if a == c && b == d && a.from_space == landed && a.to_space == b.from_space {
                self.history.returned.push((landed, a.door.door));
            }
        }
    }

    pub fn exclude_returned_sources(&self, here: Space, params: &mut PathParams) {
        for &(space, source) in &self.history.returned {
            if space == here && !params.refused_doors.contains(&source) {
                params.refused_doors.push(source);
            }
        }
    }
}

/// Never interpret localized button text or an arbitrary script box as a journal update.
pub fn journal_notice(game: &fnv_game::Game<'_>) -> bool {
    game.is_oblivion()
        && game.activate_menu.is_none()
        && game
            .front_box()
            .is_some_and(|q| q.quest_update.is_some() && q.buttons == Some(1))
        && game
            .front_box_state()
            .is_some_and(|b| b.waiting() && b.buttons == 1 && b.hidden.is_empty())
}

/// A bounds hint is not a pick. Request one controller-driven adjustment
/// and re-run the live stance and aim checks after movement.
pub fn door_retry(
    phys: &mut PhysState,
    grid: &fnv_nav::PathGrids,
    here: Place,
    id: fnv_sim::FormId,
    eye: [f32; 3],
    cross: Option<&Crosshair>,
    now: f64,
) -> Option<([f32; 3], f64)> {
    if !phys
        .player
        .as_ref()
        .is_some_and(|p| p.grounded && !p.swimming)
    {
        return None;
    }
    let at = super::object_view_step(phys, grid, here, id, eye, cross)?;
    phys.water_safe(here.pos, at).then_some((at, now + 2.))
}

pub struct SegmentWitness {
    pub geometry_loaded: bool,
    pub geometry_revision_matches: bool,
    pub sweep_and_landing_safe: bool,
    pub crosses_door_or_portal: bool,
    pub crosses_protected_boundary: bool,
    pub crosses_final_interaction_stance: bool,
    pub dangerous_water_or_hazard: bool,
    pub landing: Place,
}

impl SegmentWitness {
    pub fn probe_shorter(&self) -> bool {
        self.geometry_loaded
            && self.geometry_revision_matches
            && !self.sweep_and_landing_safe
            && !self.crosses_door_or_portal
            && !self.crosses_protected_boundary
            && !self.crosses_final_interaction_stance
            && !self.dangerous_water_or_hazard
    }
}
