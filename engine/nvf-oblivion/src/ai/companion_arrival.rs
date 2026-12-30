//! Validate pending TES4 load-door arrivals in the destination physics world.
use super::{capsule_clear_with_exclude, floor_clear_excluding, portal_floor};
use fnv_nav::{pathgrid::PathGrids, Place, Space};
use fnv_sim::FormId;
use nvf_play::phys::{cells::Space as PhysSpace, npc_params, PhysState};

type Point = [f32; 3];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArrivalReport {
    pub placed: usize,
    pub deferred: usize,
    pub blocked: usize,
    pub cancelled: usize,
}

struct Landing<'a> {
    grid: &'a PathGrids,
    space: Space,
    radius: f32,
    height: f32,
    lift: f32,
    actor: FormId,
}

impl Landing<'_> {
    fn span(&self, ph: &mut PhysState, a: Point, b: Point) -> bool {
        let exclude = &[self.actor.0];
        ph.ready_near(b, self.radius)
            && PathGrids::segment_respects_subspaces(self.grid.subspaces_in(self.space), a, b)
            && floor_clear_excluding(ph, a, b, self.lift, exclude)
            && capsule_clear_with_exclude(ph, a, b, self.radius, self.height, exclude)
    }

    fn candidate(
        &self,
        ph: &mut PhysState,
        anchor: Point,
        at: Point,
        taken: &[(Point, f32)],
    ) -> Option<Point> {
        if !ph.ready_near(at, self.radius) {
            return None;
        }
        let at = portal_floor(ph, at, self.lift, &[self.actor.0])?;
        if (at[2] - anchor[2]).abs() > self.lift
            || taken.iter().any(|(other, radius)| {
                (at[0] - other[0]).hypot(at[1] - other[1]) < self.radius + radius
                    && (at[2] - other[2]).abs() < self.height
            })
            || ph
                .world
                .water_surface_for(at)
                .is_some_and(|z| z - at[2] >= npc_params(Some(self.height)).swim_depth)
            || !crate::steering::portal_landing_clear(
                ph,
                at,
                self.radius,
                self.height,
                self.lift,
                &[self.actor.0],
            )
            || !self.span(ph, anchor, at)
        {
            return None;
        }
        // Require a way out as well as an empty endpoint. A nearby enabled
        // path point is a hint, never authority to cross a wall or a floor.
        let q = Place {
            space: self.space,
            pos: at,
        };
        let toward = self
            .grid
            .nearest_connected_in_space(q, fnv_game::followers::BESIDE * 2.)
            .map_or(anchor, |p| p.pos);
        let mut dir = bevy::prelude::Vec2::new(toward[0] - at[0], toward[1] - at[1]);
        if dir.length() < self.radius {
            dir = bevy::prelude::Vec2::new(anchor[0] - at[0], anchor[1] - at[1]);
        }
        let exit = dir.try_normalize()? * self.radius;
        let next = [at[0] + exit.x, at[1] + exit.y, at[2]];
        self.span(ph, at, next).then_some(at)
    }
}

/// Called before consuming relocation notices. Unloaded collision never
/// authorizes a move. Each committed companion reserves its standing space.
pub fn settle(
    game: &mut fnv_game::Game<'_>,
    ph: &mut PhysState,
    grid: &PathGrids,
) -> ArrivalReport {
    let mut report = ArrivalReport::default();
    if !game.is_oblivion() || game.oblivion_scripts.companion_arrivals.is_empty() {
        return report;
    }
    let mut taken = Vec::new();
    if let Some(player) = game.world.peek(FormId::PLAYER_REF) {
        taken.push((
            player.pos,
            ph.player
                .as_ref()
                .map_or_else(|| npc_params(None).radius, |c| c.params.radius),
        ));
    }
    for (&id, npc) in &ph.npcs {
        if !game
            .oblivion_scripts
            .companion_arrivals
            .contains_key(&FormId(id))
        {
            taken.push((npc.ch.feet, npc.ch.params.radius));
        }
    }
    // A previous batch can be committed before its rigs are spawned (or a
    // save can be restored between retries). Reserve those world poses too.
    let mut moved = Vec::new();
    if let Some(cell) = game.cell_of(FormId::PLAYER_REF) {
        game.world.changed_in_cell(cell, &mut moved);
        for id in moved {
            if id == FormId::PLAYER_REF
                || ph.npcs.contains_key(&id.0)
                || !super::actor_target(game, id)
                || !game.present(id)
                || game.is_dead(id)
            {
                continue;
            }
            if let Some(state) = game.world.peek(id) {
                let params = npc_params(ph.actor_heights.get(&id.0).copied());
                taken.push((
                    state.pos,
                    ph.actor_block_radii
                        .get(&id.0)
                        .copied()
                        .unwrap_or(params.radius),
                ));
            }
        }
    }
    let mut pending = std::mem::take(&mut game.oblivion_scripts.companion_arrivals)
        .into_iter()
        .collect::<Vec<_>>();
    pending.sort_by_key(|(_, a)| a.slot);
    for (id, a) in pending {
        if !game.companion_arrival_valid(id, &a) {
            report.cancelled += 1;
            continue;
        }
        let anchor = a.anchor_bits.map(f32::from_bits);
        game.oblivion_scripts.companion_arrivals.insert(id, a);
        let (space, ready) = match game.world.placed.world_of(a.destination) {
            Some(world) => (
                Space::World(world.0),
                ph.space == PhysSpace::Exterior && ph.worldspace == world.0,
            ),
            None => (
                Space::Interior(a.destination.0),
                ph.space == PhysSpace::Interior(a.destination.0),
            ),
        };
        if !ready || !ph.ready_at(anchor) {
            report.deferred += 1;
            continue;
        }
        if a.retry_ticks > 0 {
            game.oblivion_scripts
                .companion_arrivals
                .get_mut(&id)
                .unwrap()
                .retry_ticks -= 1;
            report.deferred += 1;
            continue;
        }
        let params = npc_params(ph.actor_heights.get(&id.0).copied());
        let radius = ph
            .actor_block_radii
            .get(&id.0)
            .copied()
            .unwrap_or(params.radius);
        let body = Landing {
            grid,
            space,
            actor: id,
            radius,
            height: params.height.max(2. * radius),
            lift: params.stair_step_height.max(params.step_height),
        };
        let yaw = f32::from_bits(a.yaw_bits);
        let (sin, cos) = yaw.sin_cos();
        let left = if a.slot % 2 == 0 { -1. } else { 1. };
        let default = fnv_game::followers::BESIDE;
        let radii = [default * (1 + a.slot / 2) as f32, default, 112., 64.];
        let offsets = [
            [left, 0.],
            [-left, 0.],
            [left, 1.],
            [-left, 1.],
            [0., 1.],
            [left, -1.],
            [-left, -1.],
            [0., -1.],
        ];
        let mut found = radii
            .into_iter()
            .enumerate()
            .flat_map(|(i, d)| {
                offsets
                    .into_iter()
                    .take(if i == 0 { 1 } else { offsets.len() })
                    .map(move |[x, y]| {
                        let d = d / f32::hypot(x, y);
                        [
                            anchor[0] + (x * cos + y * sin) * d,
                            anchor[1] + (y * cos - x * sin) * d,
                            anchor[2],
                        ]
                    })
            })
            .find_map(|at| body.candidate(ph, anchor, at, &taken));
        if found.is_none() {
            let origin = Place {
                space: body.space,
                pos: anchor,
            };
            found = grid
                .nearest_connected_in_space_matching(origin, default * 1.5, |p| {
                    (p[2] - anchor[2]).abs() <= body.lift
                        && (p[0] - anchor[0]).hypot(p[1] - anchor[1]) >= 2. * radius
                })
                .and_then(|p| body.candidate(ph, anchor, p.pos, &taken));
        }
        if let Some(at) = found {
            if game.commit_companion_arrival(id, at) {
                taken.push((at, radius));
                report.placed += 1;
            }
        } else {
            // Recheck a transient obstruction at a bounded cadence without
            // firing door scripts again or publishing an unchecked pose.
            game.oblivion_scripts
                .companion_arrivals
                .get_mut(&id)
                .unwrap()
                .retry_ticks = 60;
            bevy::log::warn!(
                "companion arrival blocked for {id} in {}, no supported exit",
                a.destination
            );
            report.blocked += 1;
        }
    }
    report
}
