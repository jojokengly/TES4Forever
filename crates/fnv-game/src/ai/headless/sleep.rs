//! Direct, loaded TES4 bed use. The claim exists only for the current
//! session. Script-visible ownership always lives in FurnitureUse.
use super::{distance, waypoint, Game, Navigation, PackageCheck, PackageType, Pos};
use crate::game::FurnitureUse;
use crate::package::{LocationKind, TargetKind};
use fnv_sim::FormId;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BedPlan {
    pub index: usize,
    pub marker: u8,
    pub entry: Pos,
    pub heading: f32,
    pub occupied: Pos,
    pub exit: Pos,
    pub enter_seconds: f32,
    pub exit_seconds: f32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Claim {
    package: FormId,
    generation: u64,
    bed: FormId,
    base: FormId,
    cell: FormId,
    plan: BedPlan,
    remaining: f32,
}

impl Claim {
    fn usage(self, state: u8) -> FurnitureUse {
        FurnitureUse {
            reference: self.bed,
            marker_id: self.plan.marker,
            state,
        }
    }
}

impl Game<'_> {
    fn sleep_claim(&self, actor: FormId, nav: &dyn Navigation) -> Option<Claim> {
        let extra = self.extra.get(&actor)?;
        let package = extra.current_package?;
        let def = self.package_def(&package)?;
        if def.ty != PackageType::Sleep
            || extra.package_goal_met
            || extra.package_invalidated
            || extra.low_trip.is_some()
            || self.travel_deleted(package)
        {
            return None;
        }
        let bed = match def.location {
            Some(loc) => match loc.kind {
                LocationKind::NearReference(Some(id)) if loc.radius >= 0 => id,
                _ => return None,
            },
            None => match def.target?.kind {
                TargetKind::Reference(Some(id)) => id,
                _ => return None,
            },
        };
        let base = self.world.placed.get(bed)?.base;
        let flags = *self.data.furniture.get(&base)?;
        let cell = self.loaded_pose(actor)?.cell;
        if self.loaded_pose(bed)?.cell != cell
            || flags & crate::package::furniture::SLEEP == 0
            || self.world.forms.sig(base) != Some(*b"FURN")
            || crate::functions::base_of(self, bed) != Some(base)
            || !self.present(bed)
            || self.travel_deleted(bed)
            || self.travel_deleted(base)
            || self.parent_activate_only(bed)
            || self.activation_refused(bed)
            || self.data.script_of_base(base).is_some()
            || self.ref_script(bed).is_some()
            || self
                .ownership(bed)
                .is_some_and(|o| !o.from_cell && !self.counts_as_owner(actor, &o))
            || self.furniture_used_by_other(actor, bed)
            || self.data.sig(self.spell_actor_base(actor)?) != Some(*b"NPC_")
        {
            return None;
        }
        let plan = nav.bed_plan(self, actor, bed)?;
        if plan.index >= 30
            || flags & (1 << plan.index) == 0
            || !(1..=9).contains(&plan.marker)
            || !plan
                .entry
                .into_iter()
                .chain(plan.occupied)
                .chain(plan.exit)
                .chain([plan.heading, plan.enter_seconds, plan.exit_seconds])
                .all(f32::is_finite)
            || plan.enter_seconds <= 0.
            || plan.exit_seconds <= 0.
        {
            return None;
        }
        Some(Claim {
            package,
            generation: extra.package_activation_gen,
            bed,
            base,
            cell,
            plan,
            remaining: plan.enter_seconds,
        })
    }

    fn sleep_fit(&self, actor: FormId, c: Claim) -> bool {
        let Some(at) = self.loaded_pose(actor) else {
            return false;
        };
        let Some(bed) = self.loaded_pose(c.bed) else {
            return false;
        };
        at.cell == c.cell
            && bed.cell == c.cell
            && distance(at.pos, bed.pos) <= 128.
            && (at.pos[2] - bed.pos[2]).abs() <= 48.
    }

    pub(super) fn approach_bed(&mut self, actor: FormId, nav: &dyn Navigation, dt: f32) {
        if self.furniture_use(actor).is_some()
            || !self.resident_can_walk(actor)
            || self.rest.time_passing()
        {
            return;
        }
        let Some(c) = self.sleep_claim(actor, nav) else {
            return;
        };
        if self.check_package(actor, c.package) != PackageCheck::Valid {
            return;
        }
        let Some(from) = self.loaded_pose(actor) else {
            return;
        };
        let Some(grid) = nav.grid(c.cell).filter(|g| g.cell == c.cell.0) else {
            return;
        };
        let Some(next) = waypoint(self, grid, from.pos, c.plan.entry) else {
            return;
        };
        if from.pos != c.plan.entry {
            let length = distance(from.pos, next);
            let step = nav.speed(self, actor) * dt;
            if !step.is_finite()
                || step <= 0.
                || !length.is_finite()
                || length <= 0.
                || (next[2] - from.pos[2]).abs() > 30.
                || !nav.walkable(self, actor, from.pos, next)
            {
                return;
            }
            let pos = if step >= length {
                next
            } else {
                std::array::from_fn(|i| from.pos[i] + (next[i] - from.pos[i]) * (step / length))
            };
            if self
                .loaded_physical_pose(super::Pose { pos, ..from })
                .is_none_or(|p| p.cell != c.cell)
                || !nav.walkable(self, actor, from.pos, pos)
            {
                return;
            }
            let heading = (next[0] - from.pos[0]).atan2(next[1] - from.pos[1]);
            let _ = self.set_actor_place(actor, Some(c.cell), pos, heading);
            return;
        }
        if !self.sleep_fit(actor, c)
            || !nav.walkable(self, actor, from.pos, from.pos)
            || !nav.bed_clear(self, actor, c.bed, c.plan)
        {
            return;
        }
        // Claim and publish together. No hidden reservation needs saving.
        self.sleepers.insert(actor, c);
        self.set_furniture_use(actor, Some(c.usage(2)));
    }

    fn sleeping_body(&self, actor: FormId) -> bool {
        actor != FormId::PLAYER_REF
            && !self.lets_go_of_furniture(actor)
            && !self.starts_dead(actor)
            && !self.travel_deleted(actor)
            && !self.ai_off(actor)
            && !self.in_actor_conversation(actor)
            && !self.awareness.state(actor).in_combat()
            && self.combat_target_of(actor).is_none()
            && self.dialogue_actor() != Some(actor)
            && !self.extra.get(&actor).is_some_and(|e| e.restrained)
    }

    // Only current users need cleanup, including those no longer on the walk roster.
    pub(crate) fn advance_sleepers(&mut self, dt: f32) {
        if self.sleepers.is_empty() {
            return;
        }
        let Some(nav) = self.data.headless_navigation.as_deref() else {
            return;
        };
        for (actor, mut c) in std::mem::take(&mut self.sleepers) {
            let Some(u) = self.furniture_use(actor) else {
                continue;
            };
            if u != c.usage(u.state) {
                continue;
            }
            let plan = c.plan;
            let at = self.loaded_pose(actor);
            let expected = match u.state {
                2 => plan.entry,
                3 => plan.occupied,
                4 => plan.exit,
                _ => continue,
            };
            if at.is_none_or(|p| p.cell != c.cell || p.pos != expected)
                || !self.sleeping_body(actor)
                || !self.present(c.bed)
                || self.travel_deleted(c.bed)
                || self.travel_deleted(c.base)
                || self.furniture_used_by_other(actor, c.bed)
            {
                self.set_furniture_use(actor, None);
                continue;
            }
            if u.state != 3 {
                c.remaining -= dt;
            }
            if u.state == 4 {
                if c.remaining <= 0. {
                    self.set_furniture_use(actor, None);
                    continue;
                }
            } else {
                let valid = self.sleep_claim(actor, nav).is_some_and(|now| {
                    now.package == c.package
                        && now.generation == c.generation
                        && now.bed == c.bed
                        && now.base == c.base
                        && now.plan == plan
                }) && self.check_package(actor, c.package) == PackageCheck::Valid;
                if !valid {
                    if u.state != 3
                        || nav.bed_plan(self, actor, c.bed) != Some(plan)
                        || !nav.bed_clear(self, actor, c.bed, plan)
                        || self
                            .set_actor_place(actor, Some(c.cell), plan.exit, plan.heading)
                            .is_err()
                    {
                        self.set_furniture_use(actor, None);
                        continue;
                    }
                    self.set_furniture_use(actor, Some(c.usage(4)));
                    c.remaining = plan.exit_seconds;
                } else if u.state == 2 && c.remaining <= 0. {
                    if !self.resident_can_walk(actor)
                        || !self.sleep_fit(actor, c)
                        || !nav.bed_clear(self, actor, c.bed, plan)
                        || self
                            .set_actor_place(actor, Some(c.cell), plan.occupied, plan.heading)
                            .is_err()
                    {
                        self.set_furniture_use(actor, None);
                        continue;
                    }
                    self.set_furniture_use(actor, Some(c.usage(3)));
                }
            }
            self.sleepers.insert(actor, c);
        }
    }

    pub(crate) fn restore_sleepers(&mut self, saved: &crate::game::GameSnapshot) {
        if !self.cfg.headless_packages
            || !self.is_oblivion()
            || !self
                .cfg
                .package_interval
                .is_some_and(|t| t.is_finite() && t > 0.)
        {
            return;
        }
        let Some(nav) = self.data.headless_navigation.as_deref() else {
            return;
        };
        let candidates: Vec<_> = self
            .saved_seats
            .keys()
            .copied()
            .filter(|a| {
                saved
                    .extra
                    .get(a)
                    .and_then(|e| e.furniture)
                    .is_some_and(|u| crate::functions::furniture::bed(&u))
            })
            .collect();
        for actor in candidates {
            // Leave non-package seats to the live host.
            if !self
                .extra
                .get(&actor)
                .and_then(|e| e.current_package)
                .and_then(|p| self.package_def(&p))
                .is_some_and(|d| d.ty == PackageType::Sleep)
            {
                continue;
            }
            self.saved_seats.remove(&actor);
            if !self.sleeping_body(actor) {
                continue;
            }
            let Some(c) = self.sleep_claim(actor, nav) else {
                continue;
            };
            if saved.extra[&actor].furniture != Some(c.usage(3))
                || self
                    .loaded_pose(actor)
                    .is_none_or(|p| p.pos != c.plan.occupied)
                || self.check_package(actor, c.package) != PackageCheck::Valid
                || !nav.bed_clear(self, actor, c.bed, c.plan)
            {
                continue;
            }
            self.set_furniture_use(actor, Some(c.usage(3)));
            self.sleepers.insert(actor, c);
        }
    }
}
