//! Ordinary reciprocal TES4 random load doors. These are not plane gates.
//! Only immutable winning relationships are indexed. Resolve both current
//! markers again for every attempt, including cached and reverse crossings.
use super::{live_record, Game};
use fnv_oblivion::script_state::RandomDoorPair;
use fnv_sim::{refs::Teleport, world::DoorDestination, FormId};
use rand_core::RngCore;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Debug)]
pub(super) struct Index {
    pub(super) targets: BTreeMap<FormId, Vec<FormId>>,
    markers: BTreeMap<FormId, FormId>,
    by_space: BTreeMap<FormId, Vec<FormId>>,
}

impl Index {
    pub(super) fn insert(&mut self, refs: &fnv_sim::RefTable, door: FormId, marker: FormId) {
        if let Some(cell) = refs.get(door).and_then(|p| p.cell) {
            self.markers.insert(door, marker);
            self.by_space
                .entry(refs.world_of(cell).unwrap_or(cell))
                .or_default()
                .push(door);
        }
    }

    pub(super) fn sort(&mut self, lo: &fnv_esm::LoadOrder) {
        for peers in self.by_space.values_mut() {
            peers.sort_by_cached_key(|id| {
                (
                    lo.plugins
                        .get((id.0 >> 24) as usize)
                        .map(|p| p.name.to_ascii_lowercase()),
                    id.0 & 0x00ff_ffff,
                )
            });
        }
    }
}

pub(crate) fn recognizes(g: &Game<'_>, door: FormId, base: FormId) -> bool {
    g.data.random_portals.ordinary.targets.contains_key(&base)
        && !g
            .world
            .placed
            .get(door)
            .is_some_and(|r| r.teleport.is_some())
}

struct Leaf<'a> {
    space: FormId,
    exterior: bool,
    targets: &'a [FormId],
    landing: Teleport,
}

fn leaf<'a>(g: &'a Game<'_>, door: FormId) -> Option<Leaf<'a>> {
    let refs = g.world.placed;
    let index = &g.data.random_portals.ordinary;
    let r = refs.get(door)?;
    let marker = *index.markers.get(&door)?;
    let m = refs.get(marker)?;
    let cell = r.cell?;
    let world = refs.world_of(cell);
    let space = world.unwrap_or(cell);
    if marker == door
        || r.teleport.is_some()
        || g.activation_refused(door)
        || g.data.sig(r.base) != Some(*b"DOOR")
        || &m.sig != b"REFR"
        || g.data.sig(m.base) != Some(*b"STAT")
        || g.data.sig(space) != Some(if world.is_some() { *b"WRLD" } else { *b"CELL" })
        || !live_record(g.data, space)
    {
        return None;
    }
    for (id, p) in [(door, r), (marker, m)] {
        let authored = p.cell?;
        let current = g.cell_of(id)?;
        if !g.present(id)
            || !live_record(g.data, id)
            || !live_record(g.data, p.base)
            || !live_record(g.data, authored)
            || !live_record(g.data, current)
            || refs.world_of(authored).unwrap_or(authored) != space
            || refs.world_of(current).unwrap_or(current) != space
            || g.world.peek(id).is_some_and(|s| s.base != p.base)
        {
            return None;
        }
    }
    let (pos, rot) = g
        .world
        .peek(marker)
        .map_or((m.pos, m.rot), |s| (s.pos, s.rot));
    if !pos.iter().chain(&rot).all(|v| v.is_finite()) {
        return None;
    }
    if let Some(w) = world {
        let grid = refs.world_cell_at(w, pos)?;
        if !live_record(g.data, grid) || refs.world_of(grid) != Some(w) {
            return None;
        }
    }
    Some(Leaf {
        space,
        exterior: world.is_some(),
        targets: index.targets.get(&r.base)?,
        landing: Teleport {
            door,
            pos,
            rot,
            no_alarm: false,
        },
    })
}

fn reciprocal(a: &Leaf<'_>, b: &Leaf<'_>) -> bool {
    a.exterior != b.exterior && a.targets.contains(&b.space) && b.targets.contains(&a.space)
}

pub(crate) fn preview(g: &Game<'_>, door: FormId) -> DoorDestination {
    use DoorDestination::{Link, Unavailable};
    let Some(source) = leaf(g, door) else {
        return Unavailable;
    };
    let Some(cell) = g.cell_of(FormId::PLAYER_REF) else {
        return Unavailable;
    };
    if g.world.placed.world_of(cell).unwrap_or(cell) != source.space {
        return Unavailable;
    }
    let eligible = |other: FormId| {
        let b = leaf(g, other)?;
        let world = if source.exterior {
            source.space
        } else {
            b.space
        };
        (reciprocal(&source, &b)
            && g.oblivion_world
                .gates
                .active_world
                .is_none_or(|id| id == world))
        .then_some(b.landing)
    };
    let mut taken = BTreeSet::new();
    for pair in &g.oblivion_scripts.random_doors {
        if door == pair.exterior || door == pair.interior {
            let other = if source.exterior {
                pair.interior
            } else {
                pair.exterior
            };
            return eligible(other).map_or(Unavailable, Link);
        }
        taken.extend([pair.exterior, pair.interior]);
    }
    let index = &g.data.random_portals.ordinary;
    // Preserve repeated TNAM weights without multiplying the peer arrays.
    let mut groups = BTreeMap::new();
    for &space in source.targets {
        groups.entry(space).or_insert_with(|| {
            index
                .by_space
                .get(&space)
                .into_iter()
                .flatten()
                .filter(|id| !taken.contains(*id))
                .filter_map(|&id| eligible(id))
                .collect::<Vec<_>>()
        });
    }
    let choices: Vec<_> = source
        .targets
        .iter()
        .filter_map(|s| groups.get(s).filter(|v| !v.is_empty()))
        .collect();
    if choices.is_empty() {
        return Unavailable;
    }
    let mut rng = g.rng.clone();
    let mut pick = |n: usize| ((u64::from(rng.next_u32()) * n as u64) >> 32) as usize;
    let peers = choices[pick(choices.len())];
    Link(peers[pick(peers.len())])
}

pub(crate) fn commit(g: &mut Game<'_>, door: FormId, peer: FormId, cell: FormId) {
    if g.cell_of(FormId::PLAYER_REF) != Some(cell)
        || g.oblivion_scripts.random_doors.iter().any(|p| {
            [p.exterior, p.interior]
                .iter()
                .any(|id| *id == door || *id == peer)
        })
    {
        return;
    }
    let (exterior, interior) = if g.world.placed.world_of(cell).is_some() {
        (peer, door)
    } else {
        (door, peer)
    };
    g.oblivion_scripts
        .random_doors
        .push(RandomDoorPair { exterior, interior });
    g.rng.next_u32();
    g.rng.next_u32();
}

pub(crate) fn restore(g: &mut Game<'_>) {
    if !g.is_oblivion() || g.oblivion_scripts.random_doors.is_empty() {
        return;
    }
    let mut pairs = std::mem::take(&mut g.oblivion_scripts.random_doors);
    let mut seen = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for p in &pairs {
        for id in [p.exterior, p.interior] {
            if !seen.insert(id) {
                duplicates.insert(id);
            }
        }
    }
    pairs.retain(|p| {
        !duplicates.contains(&p.exterior)
            && !duplicates.contains(&p.interior)
            && leaf(g, p.exterior)
                .zip(leaf(g, p.interior))
                .is_some_and(|(a, b)| a.exterior && reciprocal(&a, &b))
    });
    g.oblivion_scripts.random_doors = pairs;
}
