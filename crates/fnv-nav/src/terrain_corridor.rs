//! Resumable long-range guidance. A coarse edge is never permission to move.
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, HashSet},
};

/// Signed coordinates on the fine lattice. Coarse vertices are even.
pub type Node = [i32; 2];
pub const STEP: f32 = 128.;
const LIMIT: usize = 65_536;
const DIR: [Node; 8] = [
    [1, 0],
    [0, 1],
    [-1, 0],
    [0, -1],
    [1, 1],
    [-1, 1],
    [-1, -1],
    [1, -1],
];

pub fn node(p: [f32; 3]) -> Node {
    [p[0], p[1]].map(|v| ((v / (STEP * 2.)).round() as i32).clamp(-1_000_000, 1_000_000) * 2)
}

#[derive(Clone, Copy, Debug)]
pub enum Surface {
    Dry(f32),
    Water(f32),
    Uncertain(f32),
    /// Contact with this surface is unsafe. Only a separate dry layer
    /// verified by the local controller can justify this crossing.
    Hazard(f32),
    Missing,
}

impl Surface {
    pub fn z(self) -> Option<f32> {
        match self {
            Self::Dry(z) | Self::Water(z) | Self::Uncertain(z) | Self::Hazard(z) if z.is_finite() => Some(z),
            _ => None,
        }
    }
}

fn octile(a: Node, b: Node) -> u64 {
    let x = u64::from(a[0].abs_diff(b[0]));
    let y = u64::from(a[1].abs_diff(b[1]));
    x.max(y) * 1000 + x.min(y) * 414
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Pending,
    Found(Vec<Node>),
    Exhausted,
}

type Entry = Reverse<(u64, u64, Node)>;
#[derive(Debug)]
pub struct Search {
    goal: Node,
    bounds: [Node; 2],
    grade: f32,
    heap: BinaryHeap<Entry>,
    best: HashMap<Node, (u64, Node)>,
    active: Option<(Node, u64, usize, bool)>,
    samples: HashMap<Node, Surface>,
    // Split coarse crossings into directed fine steps so a retry at a
    // different resolution cannot walk through the same blocked face.
    blocked: HashSet<(Node, Node)>,
    refined: HashSet<Node>,
}

impl Search {
    pub fn new(start: Node, goal: Node, slope_deg: f32, rejected: &[(Node, Node)]) -> Self {
        let h = octile(start, goal);
        let mut blocked = HashSet::new();
        for &(a, b) in rejected {
            if a[0].abs_diff(b[0]).max(a[1].abs_diff(b[1])) == 2 {
                let mid = [a[0] + (b[0] - a[0]) / 2, a[1] + (b[1] - a[1]) / 2];
                blocked.extend([(a, mid), (mid, b)]);
            } else {
                blocked.insert((a, b));
            }
        }
        let bounds = std::array::from_fn(|i| {
            [
                start[i].min(goal[i]).saturating_sub(64),
                start[i].max(goal[i]).saturating_add(64),
            ]
        });
        Self {
            goal,
            bounds,
            grade: slope_deg.to_radians().tan(),
            heap: BinaryHeap::from([Reverse((h, h, start))]),
            best: HashMap::from([(start, (0, start))]),
            active: None,
            samples: HashMap::new(),
            blocked,
            refined: HashSet::new(),
        }
    }
    pub fn surface(&self, n: Node) -> Surface {
        self.samples.get(&n).copied().unwrap_or(Surface::Missing)
    }
    fn edge(&self, a: Node, b: Node) -> Option<u64> {
        if self.blocked.contains(&(a, b)) {
            return None;
        }
        let (u, v) = (self.samples[&a], self.samples[&b]);
        let dz = (u.z()? - v.z()?).abs();
        let length = octile(a, b);
        if dz
            > self.grade
                * STEP
                * if length > 1000 {
                    std::f32::consts::SQRT_2
                } else {
                    1.
                }
        {
            return None;
        }
        let penalty = match (u, v) {
            // Prefer even a long detour, but retain a possible overhead bridge.
            (Surface::Hazard(_), _) | (_, Surface::Hazard(_)) => 10_000,
            (Surface::Dry(_), Surface::Dry(_)) => 0,
            (Surface::Uncertain(_), _) | (_, Surface::Uncertain(_)) => 350,
            _ => 120,
        };
        Some(length + penalty + (dz * 2.) as u64)
    }
    fn cost(
        &mut self,
        a: Node,
        b: Node,
        read: &mut impl FnMut(Node) -> Option<Surface>,
    ) -> Option<Option<u64>> {
        let step = [(b[0] - a[0]).signum(), (b[1] - a[1]).signum()];
        let mut u = a;
        let mut total = 0;
        while u != b {
            let v = [u[0] + step[0], u[1] + step[1]];
            let sides = [[u[0], v[1]], [v[0], u[1]]];
            for n in [u, v, sides[0], sides[1]] {
                if let std::collections::hash_map::Entry::Vacant(e) = self.samples.entry(n) {
                    e.insert(read(n)?);
                }
            }
            if step[0] != 0
                && step[1] != 0
                && sides
                    .iter()
                    .any(|&q| self.edge(u, q).is_none() || self.edge(q, v).is_none())
            {
                return Some(None);
            }
            let Some(w) = self.edge(u, v) else {
                return Some(None);
            };
            total += w;
            u = v;
        }
        Some(Some(total))
    }

    /// None from the reader means budget yield. Missing is a known hole.
    /// Even stale heap pops consume work. Resume at the unfinished edge.
    pub fn advance(
        &mut self,
        budget: usize,
        mut read: impl FnMut(Node) -> Option<Surface>,
    ) -> Outcome {
        for _ in 0..budget {
            let (a, g, mut next, mut refine) = if let Some(state) = self.active.take() {
                state
            } else {
                let Some(Reverse((f, h, a))) = self.heap.pop() else {
                    return Outcome::Exhausted;
                };
                if self.best[&a].0 != f - h {
                    continue;
                }
                if a == self.goal {
                    if let std::collections::hash_map::Entry::Vacant(e) = self.samples.entry(a) {
                        let Some(s) = read(a) else {
                            self.heap.push(Reverse((f, h, a)));
                            return Outcome::Pending;
                        };
                        e.insert(s);
                    }
                    if self.samples[&a].z().is_none() {
                        return Outcome::Exhausted;
                    }
                    let mut path = vec![a];
                    let mut n = a;
                    while self.best[&n].1 != n {
                        n = self.best[&n].1;
                        path.push(n);
                    }
                    path.reverse();
                    return Outcome::Found(path);
                }
                (a, f - h, if (a[0] | a[1]) & 1 == 0 { 0 } else { 8 }, true)
            };
            if next == 0 {
                refine = false;
            }
            while next < 8 || (refine && next < 16) {
                let d = DIR[next % 8];
                let scale = if next < 8 { 2 } else { 1 };
                let b = [
                    a[0].saturating_add(d[0] * scale),
                    a[1].saturating_add(d[1] * scale),
                ];
                if (0..2).any(|i| b[i] < self.bounds[i][0] || b[i] > self.bounds[i][1]) {
                    next += 1;
                    continue;
                }
                // A half-step detour must rejoin the coarse lattice.
                // Never flood the whole world at the finer resolution.
                let fine = |n: Node| (n[0] | n[1]) & 1 != 0;
                if fine(a) && fine(b) && !self.refined.contains(&b) {
                    next += 1;
                    continue;
                }
                let Some(edge) = self.cost(a, b, &mut read) else {
                    self.active = Some((a, g, next, refine));
                    return Outcome::Pending;
                };
                next += 1;
                let Some(cost) = edge else {
                    if scale == 2 && !refine {
                        for x in -2..=2 {
                            for y in -2..=2 {
                                self.refined
                                    .insert([a[0].saturating_add(x), a[1].saturating_add(y)]);
                            }
                        }
                    }
                    refine = true;
                    continue;
                };
                let score = g + cost;
                if self.best.get(&b).is_some_and(|old| old.0 <= score) {
                    continue;
                }
                if self.best.len() >= LIMIT || self.heap.len() >= LIMIT {
                    return Outcome::Exhausted;
                }
                self.best.insert(b, (score, a));
                let h = octile(b, self.goal);
                self.heap.push(Reverse((score + h, h, b)));
            }
        }
        Outcome::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NavGraph, PathGrids, Place, Space};
    #[test]
    fn nav3_empty_world_needs_independent_guidance() {
        let start = Place {
            space: Space::World(11),
            pos: [-2048., 0., 12.],
        };
        let goal = Place {
            pos: [91052., 0., 12.],
            ..start
        };
        let raw =
            PathGrids::default().route(start, goal, &Default::default(), &NavGraph::default());
        assert!(raw.is_err());
        let mut search = Search::new(node(start.pos), node(goal.pos), 47., &[]);
        assert_eq!(search.advance(0, |_| panic!()), Outcome::Pending);
        let mut frames = 0;
        let path = loop {
            frames += 1;
            let mut remaining = 2;
            match search.advance(3, |_| {
                if remaining == 0 {
                    return None;
                }
                remaining -= 1;
                Some(Surface::Dry(12.))
            }) {
                Outcome::Found(path) => break path,
                Outcome::Pending => assert!(frames < 10000),
                Outcome::Exhausted => panic!(),
            }
        };
        assert!(frames > 32);
        assert_eq!(path.len(), 365);
        assert!(search.refined.is_empty());
        let mut full = Search::new(node(start.pos), node(goal.pos), 47., &[]);
        assert_eq!(
            full.advance(1000, |_| Some(Surface::Dry(12.))),
            Outcome::Found(path)
        );
    }

    #[test]
    fn nav3_slope_water_void_and_half_step() {
        let walk = |f: fn(Node) -> Surface| {
            Search::new([0, 0], [4, 0], 47., &[]).advance(1000, |n| {
                Some(if (0..=4).contains(&n[0]) && n[1].abs() < 2 {
                    f(n)
                } else {
                    Surface::Missing
                })
            })
        };
        assert!(matches!(
            walk(|n| Surface::Dry(n[0] as f32 * 132.)),
            Outcome::Found(_)
        ));
        assert_eq!(
            walk(|n| Surface::Dry(n[0] as f32 * 140.)),
            Outcome::Exhausted
        );
        assert_eq!(
            walk(|n| if n[0] == 1 {
                Surface::Missing
            } else {
                Surface::Dry(0.)
            }),
            Outcome::Exhausted
        );
        let Outcome::Found(p) = walk(|n| {
            if n == [1, 0] {
                Surface::Dry(300.)
            } else {
                Surface::Uncertain(1.)
            }
        }) else {
            panic!()
        };
        assert!(p.iter().any(|n| n[1].abs() == 1));
        assert!(matches!(walk(|_| Surface::Water(12.)), Outcome::Found(_)));
    }

    #[test]
    fn nav3_directed_detour_and_corner() {
        let mut search = Search::new([0, 0], [4, 0], 47., &[([0, 0], [2, 0])]);
        let Outcome::Found(p) = search.advance(500, |_| Some(Surface::Dry(0.))) else {
            panic!()
        };
        assert_ne!(p[1][1], 0);
        assert_eq!(
            Search::new([2, 0], [0, 0], 47., &[([0, 0], [2, 0])])
                .advance(10, |_| Some(Surface::Dry(0.))),
            Outcome::Found(vec![[2, 0], [0, 0]])
        );
        assert_eq!(
            Search::new([0, 0], [2, 2], 47., &[]).advance(30, |n| Some(if n[0] == n[1] {
                Surface::Dry(0.)
            } else {
                Surface::Missing
            })),
            Outcome::Exhausted
        );
    }
}

#[cfg(test)]
#[test]
fn nav3_refinement_remains_local_after_a_single_obstacle() {
    let mut search = Search::new([0, 0], [300, 0], 47., &[]);
    let out = search.advance(10000, |n| {
        Some(if n == [1, 0] {
            Surface::Missing
        } else {
            Surface::Dry(0.)
        })
    });
    assert!(matches!(out, Outcome::Found(_)));
    assert!(!search.refined.is_empty());
    assert!(search
        .best
        .keys()
        .all(|p| p[0] <= 6 || (p[0] | p[1]) & 1 == 0));
}

#[cfg(test)]
#[test]
fn t152a_prefer_dry_detour_but_allow_bridge_probe() {
    for narrow in [false, true] {
        let mut search = Search::new([0, 0], [8, 0], 47., &[]);
        let Outcome::Found(path) = search.advance(1000, |[x, y]| {
            Some(if narrow && y != 0 {
                Surface::Missing
            } else if x == 4 && y.abs() <= 1 {
                Surface::Hazard(0.)
            } else {
                Surface::Dry(0.)
            })
        }) else {
            panic!("missing corridor")
        };
        assert_eq!(path.contains(&[4, 0]), narrow);
    }
}
