//! Per-instance TES4 `NiFlipController` playback driven by live `NiControllerSequence`
//! bindings (`nvf_assets::anim_play::Playing` ancestors and [`OblivionFlipSequenceEvent`])
//! with sequence-local elapsed time and per-instance mutable `NifMaterial` isolation.

use bevy::asset::AssetEvent;
use bevy::prelude::*;
use nvf_assets::anim_play::Playing;
use nvf_assets::nif_material::NifMaterial;
use nvf_assets::nif_spawn::oblivion_nif::FlipClock;
use std::collections::{HashMap, HashSet};

/// Live controller sequence switch targeting a spawned flip-animated mesh entity or any
/// ancestor rig root. Resets sequence-local elapsed time to `0.0` so late `CYCLE_CLAMP`
/// transitions always start on frame `0` rather than jumping to the final frame.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct OblivionFlipSequenceEvent {
    pub entity: Entity,
    pub sequence: String,
}

/// Per-instance live flipbook state attached automatically to spawned mesh entities whose
/// `NifMaterial` carries `extension.oblivion_flip`.
#[derive(Component, Clone, Debug, Default)]
pub struct OblivionFlipInstance {
    pub sequence: Option<String>,
    /// Wall-clock seconds since the active sequence (or standalone flipbook) started.
    pub elapsed: f32,
    /// Continuous wall-clock seconds since spawn for direct non-sequenced flip controllers
    /// (unaffected by unrelated `Playing` ancestors).
    pub wall_elapsed: f32,
    pub isolated: bool,
    /// Last `NifMaterial` asset ID observed by this instance so external material rebinds
    /// reinitialize cleanly rather than inheriting stale clocks or isolation flags.
    pub(crate) last_handle: Option<AssetId<NifMaterial>>,
}

pub struct OblivionFlipAnimPlugin;

impl Plugin for OblivionFlipAnimPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<OblivionFlipSequenceEvent>();
        app.add_systems(
            Update,
            advance_oblivion_flip_instances.run_if(nvf_assets::data::oblivion_game),
        );
    }
}

/// Resolves whether `entity` or any of its `ChildOf` ancestors appears in `targets`, returning
/// the first matching target entity.
fn find_matching_ancestor<T>(
    mut cur: Entity,
    parents: &Query<&ChildOf>,
    lookup: impl Fn(Entity) -> Option<T>,
) -> Option<T> {
    for _ in 0..32 {
        if let Some(found) = lookup(cur) {
            return Some(found);
        }
        let Ok(parent) = parents.get(cur) else {
            break;
        };
        cur = parent.parent();
    }
    None
}

/// Core per-instance flipbook update:
/// 1. Discovers newly spawned `MeshMaterial3d<NifMaterial>` entities with `oblivion_flip`
///    and attaches per-instance [`OblivionFlipInstance`] state.
/// 2. Applies incoming [`OblivionFlipSequenceEvent`] messages to the target entity and its
///    descendants, resetting sequence-local time to `0.0` on switch.
/// 3. Mirrors live ancestor [`Playing`] sequence name & sequence-local time when present.
/// 4. Clones and isolates the `NifMaterial` handle per instance before mutating texture slots
///    so entities sharing a source NIF advance and switch sequences independently.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn advance_oblivion_flip_instances(
    mut commands: Commands,
    time: Res<Time>,
    mut events: MessageReader<OblivionFlipSequenceEvent>,
    mut asset_events: Option<MessageReader<AssetEvent<NifMaterial>>>,
    parents: Query<&ChildOf>,
    playing_q: Query<&Playing>,
    mut materials: ResMut<Assets<NifMaterial>>,
    mut untracked: ParamSet<(
        Query<
            (Entity, &MeshMaterial3d<NifMaterial>),
            (Changed<MeshMaterial3d<NifMaterial>>, Without<OblivionFlipInstance>),
        >,
        Query<(Entity, &mut MeshMaterial3d<NifMaterial>), Without<OblivionFlipInstance>>,
    )>,
    mut active_flips: Query<
        (Entity, &mut MeshMaterial3d<NifMaterial>, &mut OblivionFlipInstance),
        With<OblivionFlipInstance>,
    >,
    mut pending_unloaded: Local<HashSet<Entity>>,
    mut self_mutated_assets: Local<HashSet<AssetId<NifMaterial>>>,
) {
    let mut seq_events: HashMap<Entity, String> = HashMap::new();
    for ev in events.read() {
        seq_events.insert(ev.entity, ev.sequence.clone());
    }

    // Collect externally added/modified flip materials from AssetEvent (when AssetPlugin /
    // Messages<AssetEvent<NifMaterial>> is present) so late-loaded or in-place-edited
    // materials are discovered without scanning thousands of static meshes on steady frames.
    let mut flip_asset_changed: HashSet<AssetId<NifMaterial>> = HashSet::new();
    let has_asset_events = asset_events.is_some();
    if let Some(reader) = asset_events.as_mut() {
        for ev in reader.read() {
            let id = match *ev {
                AssetEvent::Added { id }
                | AssetEvent::Modified { id }
                | AssetEvent::LoadedWithDependencies { id } => id,
                _ => continue,
            };
            if self_mutated_assets.remove(&id) {
                continue;
            }
            if materials
                .get(id)
                .is_some_and(|m| m.extension.oblivion_flip.is_some())
            {
                flip_asset_changed.insert(id);
            }
        }
    }
    let fallback_material_scan = !has_asset_events && materials.is_changed();

    let mut newly_discovered_set: HashSet<Entity> = HashSet::new();
    let mut newly_discovered: Vec<Entity> = Vec::new();
    let mut record_discovered = |entity: Entity| {
        if newly_discovered_set.insert(entity) {
            newly_discovered.push(entity);
        }
    };

    // 1. Inspect newly spawned / changed untracked mesh materials (O(changed)).
    for (entity, mat_handle) in &untracked.p0() {
        match materials.get(&mat_handle.0) {
            None => {
                pending_unloaded.insert(entity);
            }
            Some(m) if m.extension.oblivion_flip.is_some() => {
                pending_unloaded.remove(&entity);
                record_discovered(entity);
            }
            Some(_) => {
                pending_unloaded.remove(&entity);
            }
        }
    }

    // 2. Retry previously unloaded handles once their NifMaterial asset becomes ready.
    if !pending_unloaded.is_empty() {
        let mut resolved = Vec::new();
        let all_untracked = untracked.p1();
        for &entity in pending_unloaded.iter() {
            match all_untracked.get(entity) {
                Err(_) => resolved.push(entity),
                Ok((_, mat_handle)) => match materials.get(&mat_handle.0) {
                    None => {}
                    Some(m) if m.extension.oblivion_flip.is_some() => {
                        resolved.push(entity);
                        record_discovered(entity);
                    }
                    Some(_) => resolved.push(entity),
                },
            }
        }
        for e in resolved {
            pending_unloaded.remove(&e);
        }
    }

    // 3. Only when an external asset event (or standalone-test Assets mutation) added/edited
    //    a flip-bearing NifMaterial, scan untracked meshes to pick up newly eligible entities.
    if !flip_asset_changed.is_empty() || fallback_material_scan {
        for (entity, mat_handle) in &untracked.p1() {
            let id = mat_handle.0.id();
            let matches_event = flip_asset_changed.contains(&id);
            let matches_fallback = fallback_material_scan
                && !self_mutated_assets.contains(&id)
                && materials
                    .get(id)
                    .is_some_and(|m| m.extension.oblivion_flip.is_some());
            if matches_event || matches_fallback {
                pending_unloaded.remove(&entity);
                record_discovered(entity);
            }
        }
        if fallback_material_scan {
            self_mutated_assets.clear();
        }
    }

    if newly_discovered.is_empty() && active_flips.is_empty() {
        return;
    }

    let dt = time.delta_secs().max(0.0);

    // Track whether each flip material asset is shared across multiple flip entities so we
    // always isolate before mutating a shared source handle.
    let mut handle_counts: HashMap<AssetId<NifMaterial>, usize> = HashMap::new();
    {
        let all_untracked = untracked.p1();
        for &entity in &newly_discovered {
            if let Ok((_, mat_handle)) = all_untracked.get(entity) {
                *handle_counts.entry(mat_handle.0.id()).or_insert(0) += 1;
            }
        }
    }
    for (_, mat_handle, _) in &active_flips {
        *handle_counts.entry(mat_handle.0.id()).or_insert(0) += 1;
    }

    let mut retired: Vec<Entity> = Vec::new();
    let mut mutated_ids: Vec<AssetId<NifMaterial>> = Vec::new();

    let mut step_entity = |entity: Entity,
                           mat_handle: &mut MeshMaterial3d<NifMaterial>,
                           local_inst: &mut OblivionFlipInstance,
                           mut is_new: bool|
     -> bool {
        let cur_id = mat_handle.0.id();
        // Verify material presence and flip track BEFORE advancing clocks or mutating state.
        let Some(mat_ref) = materials.get(cur_id) else {
            return true;
        };
        if mat_ref.extension.oblivion_flip.is_none() {
            // Rebound to a non-flip material: retire without advancing clocks.
            return false;
        }
        if !is_new && local_inst.last_handle.is_some_and(|prev| prev != cur_id) {
            // External rebind to a different flip material: reinitialize cleanly.
            *local_inst = OblivionFlipInstance::default();
            is_new = true;
        }
        local_inst.last_handle = Some(cur_id);

        // 1. Apply explicit live controller sequence events (target entity or ancestor rig).
        let event_seq = if seq_events.is_empty() {
            None
        } else {
            find_matching_ancestor(entity, &parents, |e| seq_events.get(&e).cloned())
        };
        let mut just_switched = false;
        if let Some(seq) = event_seq {
            local_inst.sequence = Some(seq);
            local_inst.elapsed = 0.0;
            just_switched = true;
        }

        if !is_new {
            local_inst.wall_elapsed += dt;
        }

        // 2. Sync live `Playing` manager state from self or ancestor rig when present.
        let playing_state = find_matching_ancestor(entity, &parents, |e| {
            playing_q
                .get(e)
                .ok()
                .map(|p| (p.name.clone(), (p.time - p.start).max(0.0)))
        });
        let clock = if let Some((pname, ptime)) = playing_state {
            if !just_switched {
                local_inst.sequence = Some(pname);
                local_inst.elapsed = ptime;
                FlipClock::SequenceTime(ptime)
            } else {
                FlipClock::WallSeconds(local_inst.elapsed)
            }
        } else {
            if !just_switched && !is_new {
                let can_tick = local_inst.sequence.is_some()
                    || materials
                        .get(&mat_handle.0)
                        .and_then(|m| m.extension.oblivion_flip.as_ref())
                        .is_some_and(|a| a.has_unambiguous_default());
                if can_tick {
                    local_inst.elapsed += dt;
                }
            }
            FlipClock::WallSeconds(local_inst.elapsed)
        };

        // 3. Evaluate desired frame using this instance's own sequence, clock domain, and
        //    wall-clock time for direct non-sequenced controllers.
        let changes = {
            let Some(mat) = materials.get(&mat_handle.0) else {
                return true;
            };
            let Some(anim) = &mat.extension.oblivion_flip else {
                return false;
            };
            anim.changes_with_clock(
                &mat.base,
                local_inst.sequence.as_deref(),
                clock,
                local_inst.wall_elapsed,
            )
        };
        let [color, glow] = changes;
        if color.is_some() || glow.is_some() {
            let shared = handle_counts.get(&mat_handle.0.id()).copied().unwrap_or(0) > 1;
            if !local_inst.isolated || shared {
                if let Some(mut cloned) = materials.get(&mat_handle.0).cloned() {
                    if let Some(c) = color {
                        cloned.base.base_color_texture = Some(c);
                    }
                    if let Some(g) = glow {
                        cloned.base.emissive_texture = Some(g);
                    }
                    let new_handle = materials.add(cloned);
                    let new_id = new_handle.id();
                    mat_handle.0 = new_handle;
                    local_inst.isolated = true;
                    local_inst.last_handle = Some(new_id);
                    mutated_ids.push(new_id);
                }
            } else if let Some(mut m) = materials.get_mut(&mat_handle.0) {
                if let Some(c) = color {
                    m.base.base_color_texture = Some(c);
                }
                if let Some(g) = glow {
                    m.base.emissive_texture = Some(g);
                }
                mutated_ids.push(mat_handle.0.id());
            }
        }
        true
    };

    {
        let mut all_untracked = untracked.p1();
        for entity in newly_discovered {
            if let Ok((_, mut mat_handle)) = all_untracked.get_mut(entity) {
                let mut local_inst = OblivionFlipInstance::default();
                if step_entity(entity, &mut mat_handle, &mut local_inst, true) {
                    commands.entity(entity).insert(local_inst);
                }
            }
        }
    }

    for (entity, mut mat_handle, mut inst) in &mut active_flips {
        if !step_entity(entity, &mut mat_handle, &mut inst, false) {
            retired.push(entity);
        }
    }

    for entity in retired {
        commands.entity(entity).remove::<OblivionFlipInstance>();
    }
    for id in mutated_ids {
        self_mutated_assets.insert(id);
    }
}
