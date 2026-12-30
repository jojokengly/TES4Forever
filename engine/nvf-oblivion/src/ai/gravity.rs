//! Physical ownership of unsupported loaded TES4 actors. Navigation never
//! chooses these drops. Only the ordinary NPC step can report a landing.
use super::{OblivionAiSystemState, OblivionNpcAiState};
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_play::{
    falls::Falls,
    phys::{cells::Space, PhysState},
    sim::SimState,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Flight {
    cell: u32,
    feet: [f32; 3],
    apex: f32,
    seconds: f32,
    velocity: f32,
    #[serde(skip)]
    live: bool,
}

type SupportStamp = (u32, [u32; 3], u64, u64, u64, (u64, u64), usize);

#[derive(Resource, Default)]
pub struct Gravity {
    actors: BTreeMap<u32, Flight>,
    // Hold touchdown or streaming pauses through the AI tick.
    held: BTreeSet<u32>,
    // Transient cache of stationary actors proven `Support::Near` at the exact
    // same position and physics world state (never saved; cleared on load/stream).
    support_cache: BTreeMap<u32, SupportStamp>,
}

pub const SAVE: nvf_play::save::SaveHook = nvf_play::save::SaveHook {
    key: "tes4_actor_falls",
    save: |w| {
        let g = w.get_resource::<Gravity>()?;
        (!g.actors.is_empty())
            .then(|| serde_json::to_value(&g.actors).ok())
            .flatten()
    },
    load: |w, v| {
        if let Some(mut g) = w.get_resource_mut::<Gravity>() {
            g.actors = serde_json::from_value(v.clone()).unwrap_or_default();
            g.held.clear();
            g.support_cache.clear();
        }
    },
    remap: Some(|v, order| {
        let Ok(old) = serde_json::from_value::<BTreeMap<u32, Flight>>(v.clone()) else {
            return;
        };
        let new: BTreeMap<_, _> = old
            .into_iter()
            .filter_map(|(id, mut f)| {
                f.cell = order.map(f.cell)?;
                Some((order.map(id)?, f))
            })
            .collect();
        *v = serde_json::to_value(new).unwrap_or_default();
    }),
};

#[derive(PartialEq, Eq, Debug)]
enum Support {
    Near,
    Shaft,
    Unknown,
}

fn support(p: &mut PhysState, id: u32, at: [f32; 3], floor: &mut Option<f32>) -> Support {
    let cap = nvf_play::phys::npc_params(p.actor_heights.get(&id).copied());
    if !at.iter().all(|x| x.is_finite()) || !p.ready_near(at, cap.radius) {
        return Support::Unknown;
    }
    let filter = crate::locomotion::npc_movement_filter(&[]);
    let mut down = at;
    down[2] -= cap.stair_step_height.max(cap.step_height);
    if p.world
        .queries_no_hitvol()
        .sweep_capsule(at, down, cap.radius, cap.height, &filter)
        .is_some()
    {
        return Support::Near;
    }
    // A missing floor is not permission to drop. Use the actual extent
    // of loaded collision, independent of any pathfinding probe budget.
    let z = p
        .terrain_z(at[0], at[1])
        .map(|z| z - cap.height)
        .unwrap_or_else(|| {
            *floor.get_or_insert_with(|| {
                p.world
                    .fixed_bounds()
                    .map_or(f32::INFINITY, |(lo, _)| lo[2])
            })
        });
    if at[2] > z
        && p.ray(at, [0., 0., -1.], at[2] - z + cap.skin, filter)
            .is_some()
    {
        Support::Shaft
    } else {
        Support::Unknown
    }
}

fn eligible(g: &fnv_game::Game<'_>, npc: &OblivionNpcAiState) -> bool {
    let id = npc.form_id;
    let e = g.extra.get(&id);
    g.is_oblivion()
        && id != FormId::PLAYER_REF
        && !npc.is_dead
        && npc.unconscious_timer <= 0.
        && npc.active_drop.is_none()
        && npc.guided_by.is_none()
        && g.present(id)
        && !g.is_dead(id)
        && !g.culled(id)
        && !g.is_out_cold(id)
        && !g.ai_off(id)
        && !g.is_immobile(id)
        && !g.flies(id)
        && !g.aquatic_actor(id)
        && (!npc.is_creature || g.keeps_out_of_water(id))
        && !g.motion(id).swimming
        && g.furniture_use(id).is_none()
        && !e.is_some_and(|x| x.restrained)
        && !g.oblivion_world.dlc.staff.frozen_actors.contains(&id)
        && !g.oblivion_scripts.companion_arrivals.contains_key(&id)
}

impl Gravity {
    pub fn owns(&self, id: FormId) -> bool {
        self.actors.get(&id.0).is_some_and(|f| f.live) || self.held.contains(&id.0)
    }

    fn attach(p: &mut PhysState, falls: &mut Falls, id: u32, f: &mut Flight) -> bool {
        if !p.add_npc_in_air(id, f.feet) {
            return false;
        }
        let c = &mut p.npcs.get_mut(&id).unwrap().ch;
        c.vertical_speed = f.velocity;
        c.air_time = f.seconds;
        c.air_top_z = Some(f.apex);
        falls.resume_interval(id, f.feet[2], f.apex, f.seconds);
        f.live = true;
        true
    }

    pub fn prepare(
        &mut self,
        g: &fnv_game::Game<'_>,
        state: &OblivionAiSystemState,
        drawn: &BTreeSet<FormId>,
        p: &mut PhysState,
        falls: &mut Falls,
    ) {
        self.held.clear();
        self.support_cache.retain(|id, _| drawn.contains(&FormId(*id)));
        let phys_rev = (
            p.travel_serial,
            p.ref_cell_or_created_rev(),
            p.refs_built,
            p.collision_rev(),
            p.cells.len(),
        );
        let no_animated = p.animated.is_empty();
        let mut floor = None;
        let mut prior = std::mem::take(&mut self.actors);
        for &id in drawn {
            let Some(npc) = state.npcs.get(&id) else {
                continue;
            };
            let Some(cell) = g.cell_of(id) else { continue };
            let active = match p.space {
                Space::Interior(c) => fnv_nav::Space::Interior(c),
                Space::Exterior => fnv_nav::Space::World(p.worldspace),
            };
            if npc.space.is_some_and(|s| s != active) || super::cell_space(g, cell.0) != active {
                continue;
            }
            let Some((base, at)) = g
                .world
                .peek(id)
                .map(|s| (s.base, s.pos))
                .or_else(|| g.world.placed.get(id).map(|r| (r.base, r.pos)))
            else {
                continue;
            };
            if !fnv_game::ai::is_actor_base(g.world.forms, base) {
                continue;
            }
            let previous = prior.remove(&id.0);
            if let Some(old) =
                previous.filter(|f| f.cell != cell.0 || f.feet != at || !eligible(g, npc))
            {
                if old.live {
                    p.remove_npc(id.0);
                    falls.forget(id.0);
                }
                continue;
            }
            // A restored interval may precede the AI profile and controller.
            // Do not seize another system's body or restart its airtime.
            if previous.is_none()
                && (p.npcs.contains_key(&id.0)
                    || g.motion(id).in_air
                    || p.world
                        .water_surface_for(at)
                        .is_some_and(|z| z - at[2] >= nvf_play::phys::npc_params(None).swim_depth))
            {
                continue;
            }
            let stamp: SupportStamp = (
                cell.0,
                [at[0].to_bits(), at[1].to_bits(), at[2].to_bits()],
                phys_rev.0,
                phys_rev.1,
                phys_rev.2,
                phys_rev.3,
                phys_rev.4,
            );
            if previous.is_none()
                && no_animated
                && self.support_cache.get(&id.0) == Some(&stamp)
            {
                continue;
            }
            let check = support(p, id.0, at, &mut floor);
            if previous.is_none() && no_animated && check == Support::Near {
                self.support_cache.insert(id.0, stamp);
            } else {
                self.support_cache.remove(&id.0);
            }
            if previous.is_none()
                && (check != Support::Shaft
                    || !eligible(g, npc)
                    || g.template_source(base, id, |d| d.template_model).is_none())
            {
                continue;
            }
            let mut f = previous.unwrap_or(Flight {
                cell: cell.0,
                feet: at,
                apex: at[2],
                velocity: 0.,
                seconds: 0.,
                live: false,
            });
            if check == Support::Unknown {
                self.held.insert(id.0);
                if f.live {
                    p.remove_npc(id.0);
                    falls.forget(id.0);
                    f.live = false;
                }
            } else if (!f.live || !p.npcs.contains_key(&id.0))
                && !Self::attach(p, falls, id.0, &mut f)
            {
                continue;
            }
            self.actors.insert(id.0, f);
        }
        for (id, f) in prior {
            if f.live {
                p.remove_npc(id);
                falls.forget(id);
            } else if !drawn.contains(&FormId(id)) || !state.npcs.contains_key(&FormId(id)) {
                // A cold restore can precede rig creation by several frames.
                let actor = FormId(id);
                if g.present(actor)
                    && !g.is_dead(actor)
                    && g.cell_of(actor) == Some(FormId(f.cell))
                    && g.world.peek(actor).is_some_and(|s| s.pos == f.feet)
                {
                    self.actors.insert(id, f);
                }
            }
        }
    }

    pub fn publish(
        &mut self,
        p: &mut PhysState,
        falls: &mut Falls,
        sim: &mut SimState,
        state: &mut OblivionAiSystemState,
    ) {
        self.actors.retain(|&id, f| {
            if !f.live {
                return true;
            }
            let Some(b) = p.npcs.get(&id) else {
                falls.forget(id);
                return false;
            };
            let fid = FormId(id);
            let c = &b.ch;
            let landed = c.grounded || c.swimming;
            f.feet = c.feet;
            f.velocity = c.vertical_speed;
            if let Some((top, time)) = falls.interval(id) {
                f.apex = top;
                f.seconds = time;
            }
            if let Ok(s) = sim.world.get(fid) {
                s.pos = f.feet;
            }
            if let Some(npc) = state.npcs.get_mut(&fid) {
                npc.pos = f.feet;
                npc.last_imported_sim_pose = Some((f.cell, npc.space, f.feet));
                npc.airborne_recovery_active = false;
            }
            if landed {
                self.held.insert(id);
                p.remove_npc(id);
                falls.forget(id);
            }
            !landed
        });
    }
}
