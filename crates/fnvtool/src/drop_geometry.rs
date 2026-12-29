//! Isolated drop queries. Assets live with the winning load order; scene
//! state and moving bodies never live in the model catalog.
use super::*;
use fnv_game::ai::headless::{DropGeometry, DropPose, DropRefusal};
use fnv_phys::world::settlement::{self, Refusal};
use DropRefusal::*;

pub(super) const MAX_DROPS: usize = 32;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_BLOCKS: usize = 4096;

pub(super) struct Catalog {
    paths: HashMap<FormId, String>,
    vfs: Vfs,
    schema: fnv_nif::Schema,
    cache: Mutex<BTreeMap<FormId, Option<Arc<CollisionObject>>>>,
}
impl Catalog {
    pub(super) fn new(lo: &LoadOrder, schema: &Schema, vfs: Vfs, nif: fnv_nif::Schema) -> Self {
        let paths = lo
            .index
            .keys()
            .filter_map(|&id| {
                let (_, record) = lo.winner(id)?;
                if record.header.flags & fnv_world::placed::ref_flags::DELETED != 0 {
                    return None;
                }
                fnv_sim::forms::ItemKind::from_sig(&record.header.sig)?;
                let path = fnv_world::placed::base_object(lo, schema, id)?.world_model_path()?;
                Some((FormId(id), path))
            })
            .collect();
        Self {
            paths,
            vfs,
            schema: nif,
            cache: Mutex::new(BTreeMap::new()),
        }
    }
    #[cfg(test)]
    pub(super) fn from_cache(entries: Vec<(FormId, Option<Arc<CollisionObject>>)>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let vfs = Vfs::open(dir.path(), &[]).unwrap();
        let schema = fnv_nif::Schema::load_dir(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/nif"),
        )
        .unwrap();
        Self {
            paths: HashMap::new(),
            vfs,
            schema,
            cache: Mutex::new(entries.into_iter().collect()),
        }
    }
    fn decode(&self, id: FormId) -> Option<Arc<CollisionObject>> {
        let bytes = self
            .vfs
            .read_at_most(self.paths.get(&id)?, MAX_BYTES, MAX_BYTES)?
            .ok()?;
        let file = NifFile::parse(&bytes, Some(&self.schema)).ok()?;
        if file.blocks.is_empty() || file.blocks.len() > MAX_BLOCKS {
            return None;
        }
        let decoded = Decoded::new(&file, &bytes, &self.schema);
        if decoded.blocks.iter().any(Result::is_err) {
            return None;
        }
        let (mut objects, phantoms, issues) =
            fnv_collide::nif::collision_and_phantoms(&file, &decoded);
        if !issues.is_empty() || !phantoms.is_empty() || objects.len() != 1 {
            return None;
        }
        let obj = objects.pop()?;
        settlement::supported_body(&obj).then(|| Arc::new(obj))
    }
    pub(super) fn stamp(&self, g: &Game<'_>, id: FormId) -> Option<Stamp> {
        let s = g.world.peek(id)?;
        if !g.is_oblivion()
            || !s.player_drop
            || s.dropped_by.is_some()
            || s.count <= 0
            || g.world.placed.get(id).is_some()
            || !g.present(id)
            || g.culled(id)
            || g.world.forms.item(s.base).is_none()
            || !s.pos.iter().chain(&s.rot).all(|x| x.is_finite())
        {
            return None;
        }
        let scale = s.scale.unwrap_or(1.);
        if !scale.is_finite() || scale <= 0. {
            return None;
        }
        let object = self
            .cache
            .lock()
            .ok()?
            .entry(s.base)
            .or_insert_with(|| self.decode(s.base))
            .clone()?;
        Some(Stamp {
            id,
            dropped: Some((s.base, object)),
            pos: s.pos,
            rot: s.rot,
            scale,
            open: false,
        })
    }
}

struct Local {
    pose: RefPose,
    body: Arc<CollisionObject>,
    allowed: BTreeSet<u32>,
    world: PhysWorld,
    cell: FormId,
}

// The whole mass-centered sphere stays in one cell and clear of water.
// Subspace volumes are conservative exclusion zones in this increment.
fn clear_box(a: Pos, b: Pos, r: f32, c: Pos, half: Pos) -> bool {
    (0..3).any(|i| a[i].min(b[i]) - r > c[i] + half[i] || a[i].max(b[i]) + r < c[i] - half[i])
}

impl Case {
    fn local_drop(&self, g: &Game<'_>, id: FormId) -> Result<Local, DropRefusal> {
        let (cell, position) = live(g, id).ok_or(Changed)?;
        if !g.is_oblivion() || !g.loaded_cells.contains(&cell) || g.cell_of(id) != Some(cell) {
            return Err(Coverage);
        }
        let data = self.assets.cells.get(&cell).ok_or(Coverage)?;
        let item = data
            .drops
            .as_ref()
            .and_then(|c| c.stamp(g, id))
            .ok_or(Asset)?;
        let pose = RefPose {
            form_id: id.0,
            position,
            rotation: fnv_world::transform::ref_rotation(item.rot),
            scale: item.scale,
        };
        let (_, body) = item.dropped.ok_or(Asset)?;
        let volumes = self.local_volumes(g, cell, id).ok_or(Coverage)?;
        let stamp = data
            .stamp_with_volumes(g, cell, |k| {
                k == id || (volumes.contains_key(&k.0) && g.spell_actor_base(k).is_some())
            })
            .ok_or(Coverage)?;
        let mut allowed = BTreeSet::new();
        for s in &stamp {
            if s.dropped.is_some() {
                continue;
            }
            let entry = &data.entries[data
                .entries
                .binary_search_by_key(&s.id, |e| e.id)
                .map_err(|_| Coverage)?];
            let rc = entry.geometry.as_ref().ok_or(Coverage)?;
            if rc.base_sig == Some(*b"STAT")
                && rc.objects.iter().all(|o| {
                    o.motion == fnv_collide::Motion::Static && matches!(o.layer, layers::STATIC | layers::GROUND)
                })
            {
                allowed.insert(s.id.0);
            }
        }
        let mut world = data.build(&stamp).ok_or(Coverage)?;
        for (key, v) in volumes {
            world.set_actor_volume(key, v);
        }
        world.update_queries();
        Ok(Local {
            pose,
            body,
            world,
            allowed,
            cell,
        })
    }

    fn drop_region(
        &self,
        g: &Game<'_>,
        cell: FormId,
        world: &PhysWorld,
    ) -> Option<impl Fn(Pos, Pos, f32) -> bool> {
        let data = self.assets.cells.get(&cell)?;
        let grid = data.land.as_ref().map(|(xy, _)| *xy);
        if g.world.placed.world_of(cell).is_some() != grid.is_some() {
            return None;
        }
        let water = data.water;
        let boxes: Vec<_> = world
            .placed_water()
            .map(|p| (p.centre, p.half[0] + p.half[1] + p.half[2]))
            .chain(
                self.assets
                    .spaces
                    .get(&data.space)
                    .into_iter()
                    .flatten()
                    .map(|v| (v.center, v.half_extents.iter().sum::<f32>())),
            )
            .collect();
        Some(move |a: Pos, b: Pos, r: f32| {
            r.is_finite()
                && r > 0.
                && a.iter().chain(&b).all(|x| x.is_finite())
                && water.is_none_or(|h| h.is_finite() && a[2].min(b[2]) - r > h)
                && grid.is_none_or(|xy| envelope(a, b, r) == Some([xy, xy]))
                && boxes.iter().all(|&(c, extent)| {
                    extent.is_finite()
                        && extent >= 0.
                        && c.iter().all(|v| v.is_finite())
                        && clear_box(a, b, r, c, [extent; 3])
                })
        })
    }

    pub(super) fn drop_contact(&self, g: &Game<'_>, actor: FormId, id: FormId) -> Option<bool> {
        let (cell, feet) = live(g, actor)?;
        if !g.present(actor) || g.culled(actor) || g.is_dead(actor) {
            return None;
        }
        let Local {
            pose,
            body,
            mut world,
            allowed,
            cell: dest,
        } = self.local_drop(g, id).ok()?;
        if dest != cell {
            return None;
        }
        let local = settlement::body_offset(&body, pose.scale);
        let at = Iso {
            translation: pose.position,
            rotation: pose.rotation,
        }
        .compose(&local);
        let shape = body.shape.scaled(pose.scale);
        let mut radius = 0f32;
        shape.bound_points(&Iso::IDENTITY, &mut |p| {
            radius = radius.max(p[0].hypot(p[1]).hypot(p[2]))
        });
        if !self.drop_region(g, cell, &world)?(
            at.translation,
            at.translation,
            radius + body.shell * pose.scale,
        ) {
            return None;
        }
        world.drop_support(&shape, at, &allowed)?;
        let added = world.add_ref(&pose, std::slice::from_ref(body.as_ref()));
        if !added.errors.is_empty() || added.colliders != 1 {
            return None;
        }
        let profile = self.actor_body(g, actor)?;
        if !profile.valid() {
            return None;
        }
        let Some(fnv_sim::settings::Setting::Int(reach)) =
            g.world.setting_value("iActivatePickLength")
        else {
            return None;
        };
        if *reach <= 0
            || self
                .assets
                .spaces
                .get(&self.assets.cells.get(&cell)?.space)
                .is_some_and(|v| !PathGrids::segment_respects_subspaces(v, feet, at.translation))
        {
            return None;
        }
        world.remove_actor_volume(actor.0);
        let eye = [feet[0], feet[1], feet[2] + profile.height * 0.75];
        Some(spell_geometry::direction_to(&mut world, eye, id, *reach as f32).is_some())
    }
}
impl DropGeometry for Case {
    fn hand_contact(&self, g: &Game<'_>, actor: FormId, id: FormId) -> Option<bool> {
        self.drop_contact(g, actor, id)
    }
    fn invalidate(&self) {
        if let Ok(mut w) = self.scene.lock() {
            w.clear();
        }
        if let Ok(mut c) = self.stair_cache.lock() {
            *c = StairCache::default();
        }
        if let Some(s) = &self.spells {
            if let Ok(mut state) = s.scene.lock() {
                *state = None;
            }
        }
    }
    fn settle(&self, g: &Game<'_>, id: FormId) -> Result<DropPose, DropRefusal> {
        let Local {
            pose,
            body,
            mut world,
            allowed,
            cell,
        } = self.local_drop(g, id)?;
        let covered = self.drop_region(g, cell, &world).ok_or(Coverage)?;
        let result = world
            .settle_drop(pose, &body, &allowed, covered)
            .map_err(|r| match r {
                Refusal::Motion => Motion,
                Refusal::NotAtRest => NotAtRest,
                Refusal::InvalidBody => Unsupported,
                Refusal::Coverage => Coverage,
                Refusal::Obstruction => Obstruction,
                Refusal::NoSupport => NoSupport,
            })?;
        if g.world.placed.world_of(cell).is_some()
            && g.world.placed.exterior_cell_at(cell, result.translation) != Some(cell)
        {
            return Err(Coverage);
        }
        Ok(DropPose {
            position: result.translation,
            rotation: fnv_world::transform::ref_angles(&result.rotation),
        })
    }
}
