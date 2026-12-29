use super::*;
use nvf_assets::model::ReadyKey;
use nvf_oblivion::landscape::{
    distant_model, inherited_lod_grid, tile_cut_cells, DistantHost, DistantQueue,
    DISTANT_STATIC_RADIUS,
};
use std::sync::Arc;

/// Main-thread time budget per frame for Oblivion distant VWD/static planning and spawning
/// (paced by `StreamPace`, matching `full_detail::SPAWN_BUDGET` [design]).
pub(super) const VWD_BUDGET_MS: f32 = 1.5;
/// Maximum cells planned/committed per frame even when models are already cached.
const MAX_CELLS_PER_FRAME: usize = 12;
/// Maximum planned cells concurrently waiting on background worker model preparation.
const MAX_WAITING_CELLS: usize = 16;

pub(super) fn tiles(p: Vec2, reach: f32, o: Grid, gen_radius: i32, origins: &[Grid]) -> Vec<Chunk> {
    let mut tiles = Vec::new();
    // Schedule generated level-4 chunks around the camera so `lodgen` renders crisp
    // multi-texture near/mid terrain on Cyrodiil while level-32 tiles cover far horizons.
    if gen_radius >= 0 {
        let c = cell_of(p.x, p.y);
        let cc = ((c.0 - o.0).div_euclid(LEVEL), (c.1 - o.1).div_euclid(LEVEL));
        for dx in -gen_radius..=gen_radius {
            for dy in -gen_radius..=gen_radius {
                let x = o.0 + (cc.0 + dx) * LEVEL;
                let y = o.1 + (cc.1 + dy) * LEVEL;
                if square_distance(p, (x, y), LEVEL) < reach.max(DEFAULT_FAR) {
                    tiles.push((LEVEL, x, y));
                }
            }
        }
    }
    for &(x, y) in origins {
        if square_distance(p, (x, y), 32) < reach.max(DEFAULT_FAR) {
            tiles.push((32, x, y));
        }
    }
    tiles.sort_by(|&(la, x, y), &(lb, u, v)| {
        square_distance(p, (x, y), la).total_cmp(&square_distance(p, (u, v), lb))
    });
    tiles
}

/// Only published fine meshes own coverage. Cached, pending and outgoing
/// chunks cannot punch holes in the replacement surface.
pub(super) fn tile_cut(chunk: Chunk, full: &HashSet<Grid>, terrain: &HashMap<Chunk, TerrainEntities>) -> Option<HashSet<Grid>> {
    if chunk.0 != 32 { return None; }
    let mut merged = None;
    for (&(level, x, y), fine) in terrain {
        if level != LEVEL || fine.generated_mask == 0 || !chunks_overlap((level, x, y), chunk) {
            continue;
        }
        for cell in nvf_oblivion::landscape::generated_cells((x, y), fine.generated_mask) {
            if in_chunk(cell, chunk) {
                merged.get_or_insert_with(|| full.clone()).insert(cell);
            }
        }
    }
    merged
}

/// Builds the sorted `TerrainKey::full` cut list for `chunk` directly without cloning the
/// entire `full` `HashSet` on steady-state frames where `chunk`'s key is unchanged.
pub(super) fn tile_cut_vec(
    chunk: Chunk,
    full: &HashSet<Grid>,
    terrain: &HashMap<Chunk, TerrainEntities>,
) -> Vec<Grid> {
    tile_cut_cells(
        chunk,
        full,
        terrain
            .iter()
            .filter(|&(&(level, x, y), fine)| {
                level == LEVEL && fine.generated_mask != 0 && chunks_overlap((level, x, y), chunk)
            })
            .map(|(&(_, x, y), fine)| ((x, y), fine.generated_mask)),
    )
}

/// A coarse entity may still carry the old cut while waiting for its rebuild
/// budget. Keep the last fine mesh until every former cut has a replacement.
pub(super) fn restored(
    (_, x, y): Chunk, mask: u16, tile: Chunk, coarse: &TerrainEntities, full: &HashSet<Grid>,
) -> bool {
    nvf_oblivion::landscape::tile_restored(
        (x, y), mask, (tile.1, tile.2), !coarse.entities.is_empty(), &coarse.key.full, full,
    )
}

// TES4 ships bare NiTriStrips with separate per-tile diffuse and `_fn.dds` normal maps.
pub(super) fn texture(models: &mut ModelCtx, handle: &Handle<NifMaterial>, world_id: u32, x: i32, y: i32) {
    let (diffuse_path, normal_path) = nvf_oblivion::landscape::lod_tile_textures(world_id, x, y);
    let formats = models.formats.as_deref();
    let diffuse = models
        .textures
        .get(&diffuse_path, true, &models.data, &mut models.images, formats);
    let normal = models
        .textures
        .normal(&normal_path, &models.data, &mut models.images, formats)
        .map(|(img, _)| img);
    if let Some(mut m) = models.materials.get_mut(handle) {
        if let Some(image) = diffuse {
            m.base.base_color_texture = Some(image);
        }
        if let Some(norm) = normal {
            m.base.normal_map_texture = Some(norm);
            m.base.flip_normal_map_y = false;
        }
    }
}

type CellItems = Vec<(String, bevy::math::Affine3A)>;

pub(super) struct Distant {
    queue: DistantQueue<CellItems, ReadyKey, Arc<nvf_assets::PreparedModel>>,
    drawn: HashMap<Grid, Vec<Entity>>,
    parent: Option<u32>,
    parent_persistent: HashMap<Grid, Vec<u32>>,
}

impl Default for Distant {
    fn default() -> Self {
        Self {
            queue: DistantQueue::new(MAX_CELLS_PER_FRAME, MAX_WAITING_CELLS),
            drawn: HashMap::new(),
            parent: None,
            parent_persistent: HashMap::new(),
        }
    }
}

impl Distant {
    pub(super) fn clear(&mut self, commands: &mut Commands) {
        let _ = self.queue.clear();
        despawn_all(
            commands,
            self.drawn.drain().flat_map(|(_, entities)| entities),
        );
        *self = Self::default();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn update(
        &mut self,
        world: &WorldData,
        c: Grid,
        full: &HashSet<Grid>,
        commands: &mut Commands,
        root: Entity,
        models: &mut ModelCtx,
        budget_ms: f32,
    ) {
        if self.queue.centre().is_none() {
            let lod_world = world.index.lod_world(world.world);
            self.parent = (lod_world != world.world).then_some(lod_world);
            if let Some(cell) = self
                .parent
                .and_then(|id| world.index.worldspaces.get(&id))
                .and_then(|w| w.persistent_cell)
                .and_then(|id| world.index.cells.get(&id))
            {
                for &id in &cell.refs {
                    let Some((_, rec)) = fnv_world::fields::winner(world.lo, id) else {
                        continue;
                    };
                    if rec.header.flags & fnv_world::placed::ref_flags::VISIBLE_WHEN_DISTANT == 0 {
                        continue;
                    }
                    if let Some(p) = world.index.placement(world.lo, world.schema, id) {
                        self.parent_persistent
                            .entry(cell_of(p.position[0], p.position[1]))
                            .or_default()
                            .push(id);
                    }
                }
            }
        }

        struct LiveHost<'a, 'w, 's, 'm> {
            world: &'a WorldData,
            centre: Grid,
            parent: Option<u32>,
            parent_persistent: &'a HashMap<Grid, Vec<u32>>,
            drawn: &'a mut HashMap<Grid, Vec<Entity>>,
            commands: &'a mut Commands<'w, 's>,
            root: Entity,
            models: &'a mut ModelCtx<'m>,
            physical: bool,
            base_cache: HashMap<u32, Option<fnv_world::placed::BaseObject>>,
            vfs_cache: HashMap<String, bool>,
        }

        impl DistantHost<CellItems, ReadyKey, Arc<nvf_assets::PreparedModel>>
            for LiveHost<'_, '_, '_, '_>
        {
            fn horizon_cells(&mut self, centre: (i32, i32), far_radius: f32) -> Vec<(i32, i32)> {
                let p = Vec2::new(centre.0 as f32 + 0.5, centre.1 as f32 + 0.5) * CELL_SIZE;
                crate::treelod::cells_within(p, far_radius)
            }

            fn retire_drawn(&mut self, grid: (i32, i32)) {
                if let Some(entities) = self.drawn.remove(&grid) {
                    despawn_all(self.commands, entities);
                }
            }

            fn plan_cell(&mut self, g: (i32, i32), _band: i32) -> (CellItems, Vec<ReadyKey>) {
                let cell_dist = (g.0 - self.centre.0).abs().max((g.1 - self.centre.1).abs());
                let mut items: CellItems = Vec::new();
                let mut unique_paths: HashSet<String> = HashSet::new();
                let mut pending_keys: Vec<ReadyKey> = Vec::new();
                let active = self.world.grid_cell(g);
                let inherited = inherited_lod_grid(self.parent, active.is_some());
                let refs = active
                    .into_iter()
                    .flat_map(|cell| &cell.refs)
                    .chain(self.world.persistent_by_grid.get(&g).into_iter().flatten())
                    .map(|id| (id, false));
                let parent_refs = inherited
                    .and_then(|id| self.world.index.worldspaces.get(&id))
                    .and_then(|w| w.grid.get(&g))
                    .and_then(|id| self.world.index.cells.get(id))
                    .into_iter()
                    .flat_map(|cell| &cell.refs)
                    .chain(
                        inherited
                            .and_then(|_| self.parent_persistent.get(&g))
                            .into_iter()
                            .flatten(),
                    )
                    .map(|id| (id, true));
                for (&id, from_parent) in refs.chain(parent_refs) {
                    let Some((_, rec)) = fnv_world::fields::winner(self.world.lo, id) else {
                        continue;
                    };
                    if rec.header.sig != *b"REFR" {
                        continue;
                    }
                    let is_vwd =
                        rec.header.flags & fnv_world::placed::ref_flags::VISIBLE_WHEN_DISTANT != 0;
                    if !is_vwd && (from_parent || cell_dist > DISTANT_STATIC_RADIUS) {
                        continue;
                    }
                    let Some(p) = self.world.index.placement(self.world.lo, self.world.schema, id)
                    else {
                        continue;
                    };
                    if !self.world.enabled(&p, 0) || p.imposter || !p.draws_base_model() {
                        continue;
                    }
                    let Some(base_id) = p.base else {
                        continue;
                    };
                    let base_opt = self.base_cache.entry(base_id).or_insert_with(|| {
                        fnv_world::placed::base_object(self.world.lo, self.world.schema, base_id)
                    });
                    let Some(base) = base_opt.as_ref() else {
                        continue;
                    };
                    let Some(raw_model) = base.model_path() else {
                        continue;
                    };
                    let vfs = &self.models.data.vfs;
                    let vfs_cache = &mut self.vfs_cache;
                    let Some(path) = distant_model(
                        raw_model,
                        is_vwd,
                        &base.sig == b"STAT" && !base.is_speedtree(),
                        cell_dist,
                        base.bound_radius().unwrap_or(0.0),
                        p.scale,
                        |path| {
                            if let Some(&ok) = vfs_cache.get(path) {
                                ok
                            } else {
                                let ok = vfs.exists(path);
                                vfs_cache.insert(path.to_string(), ok);
                                ok
                            }
                        },
                    ) else {
                        continue;
                    };
                    if unique_paths.insert(path.clone()) {
                        pending_keys.push(ReadyKey::new(&path, Vec::new()));
                    }
                    items.push((path, crate::world::ref_affine(&p)));
                }
                (items, pending_keys)
            }

            fn reserve_models(
                &mut self,
                pending_keys: &mut Vec<ReadyKey>,
                reserved: &mut Vec<Arc<nvf_assets::PreparedModel>>,
            ) -> bool {
                self.models.reserve_models(pending_keys, reserved)
            }

            fn commit_cell(
                &mut self,
                g: (i32, i32),
                _band: i32,
                items: CellItems,
                _reserved: Vec<Arc<nvf_assets::PreparedModel>>,
            ) {
                // `_reserved` keeps every `Arc<PreparedModel>` pinned in `ModelCache`
                // throughout spawning so `models.model(path)` is guaranteed cache-resident
                // with zero synchronous BSA/NIF/DDS I/O; dropping `_reserved` releases pins
                // once the spawned entities hold their strong mesh/material handles.
                let entities = self.drawn.entry(g).or_default();
                despawn_all(self.commands, entities.drain(..));
                for (path, ref_affine) in &items {
                    let Some(model) = self.models.model(path) else {
                        continue;
                    };
                    for s in &model.shapes {
                        if self
                            .models
                            .materials
                            .get(&s.material)
                            .is_some_and(|m| lod_surface_needs_matte(m, self.physical))
                        {
                            if let Some(mut mat) = self.models.materials.get_mut(&s.material) {
                                apply_lod_matte_surface(&mut mat, self.physical);
                            }
                        }
                    }
                    let t = *ref_affine * model.root;
                    for s in &model.shapes {
                        entities.push(spawn_entity(
                            self.commands,
                            self.root,
                            s.mesh.clone(),
                            s.material.clone(),
                            Transform::from_matrix(Mat4::from(t * s.transform)),
                            None,
                        ));
                    }
                }
            }
        }

        let mut host = LiveHost {
            world,
            centre: c,
            parent: self.parent,
            parent_persistent: &self.parent_persistent,
            drawn: &mut self.drawn,
            commands,
            root,
            models,
            physical: nvf_assets::authored::physical_pbr(),
            base_cache: HashMap::new(),
            vfs_cache: HashMap::new(),
        };
        let _ = self.queue.step(c, DEFAULT_FAR, full, budget_ms, &mut host);
    }
}
