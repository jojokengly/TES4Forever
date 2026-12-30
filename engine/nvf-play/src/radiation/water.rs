//! Read-only view of the same effective water types used by player exposure.
//! Bound to a single TES4 player walk. The shared tile cache remains neutral.
use crate::phys::{cells::Space, PhysState};
use fnv_sim::FormId;
use fnv_world::{cell_of, WorldIndex, CELL_SIZE};

pub(super) fn effective_water(
    index: &WorldIndex,
    world: u32,
    space: Space,
    x: f32,
    y: f32,
) -> Option<FormId> {
    let ws = index.worldspaces.get(&world);
    let cell = match space {
        Space::Interior(id) => Some(id),
        Space::Exterior => ws.and_then(|w| w.grid.get(&cell_of(x, y)).copied()),
    };
    cell.and_then(|id| index.cells.get(&id))
        .and_then(|c| c.water_type)
        .or_else(|| ws.and_then(|w| w.water))
        .map(FormId)
}

#[derive(Clone, Copy)]
pub struct WaterPolicy {
    index: &'static WorldIndex,
    data: &'static fnv_game::GameData,
    epoch: u64,
    world: u32,
    space: Space,
}

impl PartialEq for WaterPolicy {
    fn eq(&self, other: &Self) -> bool {
        self.epoch == other.epoch
            && self.world == other.world
            && self.space == other.space
            && std::ptr::eq(self.data, other.data)
            && std::ptr::eq(self.index, other.index)
    }
}

impl WaterPolicy {
    pub fn for_player(
        index: &'static WorldIndex,
        game: &fnv_game::Game<'static>,
        epoch: u64,
        phys: &PhysState,
    ) -> Option<Self> {
        (game.is_oblivion() && !game.data.water_damage.is_empty()).then_some(Self {
            index,
            data: game.data,
            epoch,
            world: phys.worldspace,
            space: phys.space,
        })
    }

    pub fn damaging(&self, world: u32, space: Space, x: f32, y: f32) -> bool {
        effective_water(self.index, world, space, x, y).is_some_and(|water| {
            self.data
                .water_damage
                .get(&water)
                .is_some_and(|rate| *rate > 0.)
        })
    }

    fn harmful(&self, p: [f32; 3]) -> bool {
        self.damaging(self.world, self.space, p[0], p[1])
    }

    /// Split at grid seams and exact placed-box footprint boundaries.
    /// Within each interval the selected surface is constant and linear
    /// feet are lowest at one of its ends. Even ankle-deep contact counts.
    pub fn safe<'a>(
        &self,
        volumes: impl Iterator<Item = &'a fnv_phys::PlacedWater>,
        surface: impl Fn(f32, f32) -> Option<f32>,
        a: [f32; 3],
        b: [f32; 3],
    ) -> bool {
        if !a.iter().chain(&b).all(|v| v.is_finite()) {
            return false;
        }
        let start = cell_of(a[0], a[1]);
        let end = cell_of(b[0], b[1]);
        if (self.space != Space::Exterior || start == end) && !self.harmful(a) {
            return true;
        }
        let point = |t: f32| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
        let clear = |p: [f32; 3], low: f32| {
            !self.harmful(p) || surface(p[0], p[1]).is_none_or(|z| low >= z)
        };
        if !clear(a, a[2]) || !clear(b, b[2]) {
            return false;
        }
        if a == b {
            return true;
        }
        let mut cuts = Vec::new();
        if self.space == Space::Exterior {
            for (axis, (u, v)) in [(start.0, end.0), (start.1, end.1)].into_iter().enumerate() {
                if u.abs_diff(v) > 256 {
                    return false;
                }
                for k in u.min(v)..u.max(v) {
                    cuts.push(
                        (((k + 1) as f32 * CELL_SIZE - a[axis]) / (b[axis] - a[axis]))
                            .clamp(0., 1.),
                    );
                }
            }
        }
        for volume in volumes {
            let (mut enter, mut leave) = (0f32, 1f32);
            for axis in 0..2 {
                let x = volume.rotation[axis];
                let y = volume.rotation[axis + 3];
                let base = (a[0] - volume.centre[0]) * x + (a[1] - volume.centre[1]) * y;
                let delta = (b[0] - a[0]) * x + (b[1] - a[1]) * y;
                let h = volume.half[axis];
                if delta == 0. {
                    if base.abs() > h {
                        leave = -1.;
                        break;
                    }
                } else {
                    let lo = (-h - base) / delta;
                    let hi = (h - base) / delta;
                    enter = enter.max(lo.min(hi));
                    leave = leave.min(lo.max(hi));
                }
            }
            if enter <= leave {
                cuts.extend([enter, leave]);
            }
        }
        cuts.sort_unstable_by(f32::total_cmp);
        let mut prev = 0.;
        for t in cuts.into_iter().chain([1.]) {
            let p = point(t);
            if !clear(p, p[2]) || !clear(point((prev + t) * 0.5), point(prev)[2].min(p[2])) {
                return false;
            }
            prev = t;
        }
        true
    }
}

impl PhysState {
    pub fn water_safe(&self, a: [f32; 3], b: [f32; 3]) -> bool {
        self.route_water.is_none_or(|w| {
            w.safe(
                self.world.placed_water(),
                |x, y| self.world.water_surface_at(x, y),
                a,
                b,
            )
        })
    }
}
