//! Presentation only. Travel eligibility and local projection use the real Location.
use super::*;
use fnv_sim::RefTable;
use journal_map::{JournalMapSnapshot, WorldMapCrop};

/// TES4 child worlds share exterior coordinates. Prefer the highest ancestor
/// with actual map bounds, without relying on Fallout's parent flag encoding.
pub(super) fn parent(refs: &RefTable, mut id: u32, has_map: impl Fn(u32) -> bool) -> u32 {
    let mut result = id;
    let mut seen = std::collections::HashSet::from([id]);
    while let Some(&FormId(next)) = refs.world_parents.get(&FormId(id)) {
        if !seen.insert(next) {
            break;
        }
        if has_map(next) {
            result = next;
        }
        id = next;
    }
    result
}

/// Prefer the recorded entrance if connected, otherwise use a shortest
/// outbound XTEL chain (including cold starts inside nested interiors).
pub(super) fn exit(refs: &RefTable, cell: FormId, last: Option<FormId>) -> Option<(u32, [f32; 3])> {
    use std::collections::{HashSet, VecDeque};
    // One-way entrances may have no reciprocal exit.
    if let Some(door) = last.and_then(|id| refs.get(id)) {
        if door
            .teleport
            .as_ref()
            .and_then(|tp| refs.get(tp.door))
            .and_then(|r| r.cell)
            == Some(cell)
        {
            if let Some(world) = door.cell.and_then(|id| refs.world_of(id)) {
                return Some((world.0, door.pos));
            }
        }
    }
    let mut todo = VecDeque::from([cell]);
    let mut seen = HashSet::from([cell]);
    let mut first = None;
    while let Some(c) = todo.pop_front() {
        for &id in refs.by_cell.get(&c).into_iter().flatten() {
            let Some(tp) = refs.get(id).and_then(|r| r.teleport.as_ref()) else {
                continue;
            };
            let Some(dest) = refs.get(tp.door) else { continue };
            let Some(next) = dest.cell else { continue };
            if let Some(world) = refs.world_of(next) {
                if last == Some(tp.door) {
                    return Some((world.0, dest.pos));
                }
                first.get_or_insert((world.0, tp.pos));
                if last.is_none() {
                    return first;
                }
            } else if seen.insert(next) {
                todo.push_back(next);
            }
        }
    }
    first
}

#[derive(Component)]
pub(super) struct Layer {
    local: bool,
    player: [f32; 2],
    content: f32,
    bounds: Option<([i32; 2], [i32; 2])>,
}
impl Layer {
    pub(super) fn local(player: [f32; 2]) -> Self {
        Self { local: true, player, content: 1., bounds: None }
    }

    pub(super) fn new(s: &JournalMapSnapshot) -> Self {
        Self {
            local: false,
            player: [s.player_u, s.player_v],
            content: s.world_map_content_v,
            bounds: s.world_map_bounds,
        }
    }
}
#[derive(Component)]
pub(super) struct Anchor(pub f32, pub f32, pub bool);
#[derive(Component)]
pub(super) struct Zoom(pub String);
impl Zoom {
    pub(super) fn new(label: &str, value: i32) -> Self {
        Self(label.replacen(&format!("{value}%"), "{}%", 1))
    }
}

pub(super) fn refresh(
    mut state: ResMut<OblivionMenuState>,
    mut layers: Query<(Entity, &Layer, &mut Node)>,
    mut pins: Query<(&Anchor, &mut Node), Without<Layer>>,
    mut labels: Query<(&Zoom, &mut style::SerifLabel)>,
    mut last: Local<Option<(Entity, f32, [f32; 2])>>,
) {
    let Ok((id, layer, mut node)) = layers.single_mut() else {
        return;
    };
    let (zoom, pan) = if layer.local {
        (state.local_map_zoom, state.local_map_pan)
    } else {
        (state.world_map_zoom, state.world_map_pan)
    };
    let key = (id, zoom, pan);
    if *last == Some(key) {
        return;
    }
    *last = Some(key);
    let crop = if layer.local {
        let local = journal_map::LocalMapCrop::with_view(layer.player[0], layer.player[1], zoom, pan);
        // Do not accumulate invisible drag beyond an edge. Reversing the
        // pointer must move the floorplan immediately, even near a corner.
        let base = journal_map::LocalMapCrop::with_view(layer.player[0], layer.player[1], zoom, [0.; 2]);
        let offset = [local.crop_u0 - base.crop_u0, local.crop_v0 - base.crop_v0];
        if offset != pan {
            state.local_map_pan = offset;
        }
        local.into()
    } else {
        WorldMapCrop::from_map_metadata(
            layer.player[0],
            layer.player[1],
            layer.content,
            layer.bounds,
            zoom,
            pan,
        )
    };
    let (x, y, w, h) = crop.bg_rect_pct();
    node.left = Val::Percent(x);
    node.top = Val::Percent(y);
    node.width = Val::Percent(w);
    node.height = Val::Percent(h);
    for (&Anchor(u, v, player), mut pin) in &mut pins {
        let (x, y) = crop.remap(u, v);
        pin.display = if player || ((0.0..=1.).contains(&x) && (0.0..=1.).contains(&y)) {
            Display::Flex
        } else {
            Display::None
        };
        pin.left = Val::Percent((x * 100.).clamp(2., 98.));
        pin.top = Val::Percent((y * 100.).clamp(2., 98.));
    }
    for (template, mut label) in &mut labels {
        let text = template
            .0
            .replace("{}", &((zoom * 100.).round() as i32).to_string());
        if label.text != text {
            label.text = text;
        }
    }
}
