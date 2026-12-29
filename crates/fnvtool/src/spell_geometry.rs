//! Spell queries use a separate scene so transient hit volumes never
//! participate in walking. No effect or script can run under its lock.
use super::*;
use fnv_game::ai::headless::{SpellAim, SpellGeometry, SpellHit, SpellOwner};
use fnv_phys::{HitBox, HitVolume, Owner};

enum SpellActorVolume {
    Capsule(HitVolume),
    Box(HitBox),
}

/// World-space eye at the current player pose. No fallback to feet.
pub type ResolveEye = fn(&Game<'_>) -> Option<[f32; 3]>;

pub(super) struct Spells {
    pub(super) eye: ResolveEye,
    pub(super) scene: Mutex<Option<Scene>>,
}

impl Assets {
    /// The body resolver must cover all interposing actors in the cell.
    /// Missing volume data refuses the shot, even for an object target.
    pub fn new_spell_case(self: &Arc<Self>, body: ResolveBody, eye: ResolveEye) -> Arc<dyn Navigation> {
        Arc::new(Case {
            assets: self.clone(),
            body,
            scene: Mutex::new(SceneCache::default()),
            stair_cache: Mutex::new(StairCache::default()),
            spells: Some(Spells {
                eye,
                scene: Mutex::new(None),
            }),
        })
    }
}
const PLAYER: FormId = FormId::PLAYER_REF;

fn inside(g: &Game<'_>, cell: FormId, p: Pos) -> bool {
    p.into_iter().all(f32::is_finite)
        && (g.world.placed.world_of(cell).is_none() || g.world.placed.exterior_cell_at(cell, p) == Some(cell))
}

impl Case {
    pub(super) fn local_volumes(&self, g: &Game<'_>, cell: FormId, except: FormId) -> Option<BTreeMap<u32, HitVolume>> {
        // A stale placement index cannot establish complete ray coverage.
        // Include moved-in leveled references as well as created actors.
        let placed = g.world.placed;
        let actors = placed.actor_refs()?;
        let mut ids: BTreeSet<_> = placed.actors_in_cell(cell)?.iter().copied().collect();
        for (id, state) in g.world.changed() {
            if actors.binary_search(&id).is_ok()
                || g.world
                    .forms
                    .sig(state.base)
                    .as_ref()
                    .is_some_and(fnv_phys::placed::is_actor_base)
            {
                ids.insert(id);
            }
        }
        if except != PLAYER && g.cell_of(PLAYER).is_some() {
            ids.insert(PLAYER);
        }
        let mut volumes = BTreeMap::new();
        for id in ids {
            if id == except || !g.present(id) || g.culled(id) {
                continue;
            }
            let (c, feet) = live(g, id)?;
            if c != cell {
                continue;
            }
            let body = self.actor_body(g, id)?;
            if !body.valid() || !inside(g, cell, feet) {
                return None;
            }
            volumes.insert(
                id.0,
                HitVolume {
                    feet,
                    radius: body.radius,
                    height: body.height,
                    dead: g.is_dead(id) || g.starts_dead(id),
                },
            );
        }
        Some(volumes)
    }

    /// Strictly scoped to `spell_query` (#130 Stage B): resolves `CREA` through authored
    /// `BSBound` `"BBX"` oriented boxes (`HitBox`) with zero `NPC_` fallback, while leaving
    /// `local_volumes` completely unchanged for all other consumers.
    fn spell_volumes(&self, g: &Game<'_>, cell: FormId, except: FormId) -> Option<BTreeMap<u32, SpellActorVolume>> {
        let placed = g.world.placed;
        let actors = placed.actor_refs()?;
        let mut ids: BTreeSet<_> = placed.actors_in_cell(cell)?.iter().copied().collect();
        for (id, state) in g.world.changed() {
            if actors.binary_search(&id).is_ok()
                || g.world
                    .forms
                    .sig(state.base)
                    .as_ref()
                    .is_some_and(fnv_phys::placed::is_actor_base)
            {
                ids.insert(id);
            }
        }
        if except != PLAYER && g.cell_of(PLAYER).is_some() {
            ids.insert(PLAYER);
        }
        let mut volumes = BTreeMap::new();
        for id in ids {
            if id == except || !g.present(id) || g.culled(id) {
                continue;
            }
            let (c, feet) = live(g, id)?;
            if c != cell {
                continue;
            }
            if id != PLAYER {
                if let Some(sel) = g.spell_actor_base(id) {
                    if g.world.forms.sig(sel) == Some(*b"CREA") {
                        match self.assets.creatures.get(&sel) {
                            Some(creature_bounds::CreatureEntry::Valid(bounds)) => {
                                if !inside(g, cell, feet) {
                                    return None;
                                }
                                let hb = creature_bounds::world_box(bounds, g, id, feet)?;
                                volumes.insert(id.0, SpellActorVolume::Box(hb));
                                continue;
                            }
                            Some(creature_bounds::CreatureEntry::Invalid) => return None,
                            // Absent only when caller constructed `Assets` without `load_creatures`
                            // (e.g. synthetic command tests with an explicit body callback).
                            None => {}
                        }
                    }
                }
            }
            let body = (self.body)(g, id)?;
            if !body.valid() || !inside(g, cell, feet) {
                return None;
            }
            volumes.insert(
                id.0,
                SpellActorVolume::Capsule(HitVolume {
                    feet,
                    radius: body.radius,
                    height: body.height,
                    dead: g.is_dead(id) || g.starts_dead(id),
                }),
            );
        }
        Some(volumes)
    }

    fn spell_query<T>(&self, g: &Game<'_>, cell: FormId, query: impl FnOnce(&mut PhysWorld) -> T) -> Option<T> {
        let spells = self.spells.as_ref()?;
        if !g.is_oblivion() || !g.loaded_cells.contains(&cell) || live(g, PLAYER)?.0 != cell {
            return None;
        }
        let data = self.assets.cells.get(&cell)?;
        let epoch = g.world.presence_epoch();
        let volumes = self.spell_volumes(g, cell, PLAYER)?;
        let stamp =
            data.stamp_with_volumes(g, cell, |id| volumes.contains_key(&id.0) && g.spell_actor_base(id).is_some())?;
        let mut cache = spells.scene.lock().ok()?;
        if cache
            .as_ref()
            .is_none_or(|s| s.epoch != epoch || s.cell != cell || s.stamp != stamp)
        {
            *cache = Some(Scene {
                epoch,
                cell,
                physics: data.build(&stamp)?,
                stamp,
            });
        }
        let world = &mut cache.as_mut()?.physics;
        let stale: Vec<_> = world.actor_volumes().filter(|id| !volumes.contains_key(id)).collect();
        for id in stale {
            world.remove_actor_volume(id);
        }
        for (id, volume) in volumes {
            match volume {
                SpellActorVolume::Capsule(v) => world.set_actor_volume(id, v),
                SpellActorVolume::Box(b) => {
                    if !world.set_actor_box(id, b) {
                        return None;
                    }
                }
            }
        }
        Some(query(world))
    }
}

pub(super) fn first(world: &mut PhysWorld, from: Pos, dir: Pos, length: f32) -> Option<SpellHit> {
    let hit = world.queries().ray(from, dir, length, &Filter::default())?;
    let owner = match hit.owner {
        Owner::Ref { form_id, .. } => SpellOwner::Object(FormId(form_id)),
        Owner::Actor { form_id, .. } => SpellOwner::Actor(FormId(form_id)),
        _ => SpellOwner::Other,
    };
    Some(SpellHit {
        owner,
        normal: hit.normal,
        point: hit.point,
    })
}

const MAX_AIM_COLLIDERS: usize = 64;

pub(super) fn direction_to(world: &mut PhysWorld, eye: Pos, target: FormId, reach: f32) -> Option<Pos> {
    if !eye.into_iter().all(f32::is_finite) || !reach.is_finite() || reach <= 0. {
        return None;
    }
    let actor = world.actor_aim_point(target.0);
    let centre = actor.or_else(|| world.ref_collision_middle(target.0))?;
    let mut level = centre;
    let mut near = centre;
    if actor.is_none() {
        let (lo, hi) = world.ref_collision_box(target.0)?;
        for i in 0..3 {
            near[i] = eye[i].clamp(lo[i], hi[i]);
        }
        level[2] = near[2];
    }
    let try_point = |world: &mut PhysWorld, point: Pos| -> Option<Pos> {
        let delta: Pos = std::array::from_fn(|i| point[i] - eye[i]);
        let distance = delta[0].hypot(delta[1]).hypot(delta[2]);
        if !distance.is_finite() || distance <= f32::EPSILON {
            return None;
        }
        let dir = delta.map(|x| x / distance);
        first(world, eye, dir, reach.min(distance))
            .is_some_and(|hit| matches!(hit.owner, SpellOwner::Object(id) | SpellOwner::Actor(id) if id == target))
            .then_some(dir)
    };
    for point in [level, centre, near] {
        if let Some(dir) = try_point(world, point) {
            return Some(dir);
        }
    }
    if actor.is_none() {
        for point in world.ref_collider_aim_points(target.0, eye, MAX_AIM_COLLIDERS) {
            if let Some(dir) = try_point(world, point) {
                return Some(dir);
            }
        }
    }
    None
}

impl SpellGeometry for Case {
    fn extended_splash(
        &self,
        g: &Game<'_>,
        cell: FormId,
        hit: SpellHit,
        radius: f32,
        ignore_los: bool,
    ) -> Result<Vec<SpellOwner>, String> {
        use fnv_game::ai::headless::MAX_EXTENDED_RECIPIENTS;
        // [design] Bound the inputs as well as the result. Nothing is
        // truncated: an incomplete sphere is not evidence of a clear shot.
        let data = self.assets.cells.get(&cell).ok_or("missing area cell")?;
        if data.space != Space::Interior(cell.0)
            || data.land.is_some()
            || g.world.placed.world_of(cell).is_some()
            || self.assets.unknown.contains_key(&cell)
            || !hit.point.into_iter().all(f32::is_finite)
            || !radius.is_finite() || radius <= 0. || !(radius * radius).is_finite()
        {
            return Err("uncovered interior area".into());
        }
        let [x, y, z] = hit.normal;
        let length = x.hypot(y).hypot(z);
        if !length.is_finite() || length <= f32::EPSILON {
            return Err("invalid area normal".into());
        }
        if data.entries.len() > 4096 || g.world.changed().len() > 16384
            || g.world.placed.actors_in_cell(cell).is_none_or(|ids| ids.len() > 512)
        {
            return Err("area scene budget exceeded".into());
        }
        let eye = std::array::from_fn(|i| hit.point[i] + hit.normal[i] / length * 0.25);
        self.spell_query(g, cell, |world| {
            // The overlap API collects every collider before deduplication.
            if world.stats().colliders.values().sum::<usize>() > 8192 {
                return Err("area collider budget exceeded");
            }
            let pose = Iso { translation: hit.point, ..Iso::IDENTITY };
            let overlaps = world.queries().overlap(&Shape::Sphere { radius }, &pose, &Filter::default())
                .map_err(|_| "area overlap unavailable")?;
            if overlaps.len() > 512 {
                return Err("area overlap budget exceeded");
            }
            let mut owners = BTreeSet::new();
            for owner in overlaps {
                if let Owner::Ref { form_id, .. } = owner {
                    let id = FormId(form_id);
                    // [design] Non-actor splash candidates must hear OnMagicEffectHit (or
                    // have global event handlers installed); inert/non-listening clutter
                    // remains in PhysWorld for LOS occlusion without exhausting the budget.
                    // Open 2006 check: whether TES4 SEFF ScriptEffectStart ever fires on
                    // non-actor splash REFRs lacking OnMagicEffectHit.
                    if hit.owner != SpellOwner::Object(id) && g.ref_hears_magic_effect_hit(id) {
                        owners.insert(id);
                    }
                }
            }
            let mut candidates: Vec<_> = owners.into_iter().map(SpellOwner::Object).collect();
            let actors: BTreeSet<_> = world.actor_volumes().collect();
            if actors.len() > 512 {
                return Err("area actor budget exceeded");
            }
            for id in actors {
                let owner = SpellOwner::Actor(FormId(id));
                let (dead, point) = if let Some(b) = world.actor_box(id) {
                    if !b.is_finite() {
                        return Err("invalid area actor");
                    }
                    (b.dead, b.center)
                } else {
                    let v = world.actor_volume(id).ok_or("missing area actor")?;
                    if !v.is_finite() {
                        return Err("invalid area actor");
                    }
                    (v.dead, [v.feet[0], v.feet[1], v.feet[2] + 64.])
                };
                if dead || owner == hit.owner {
                    continue;
                }
                if (0..3).map(|i| (point[i] - hit.point[i]).powi(2)).sum::<f32>() <= radius * radius {
                    candidates.push(owner);
                }
            }
            // Count even hidden candidates before visibility. direction_to
            // tries at most three rays per candidate, even on a miss.
            if candidates.len() >= MAX_EXTENDED_RECIPIENTS {
                return Err("area recipient budget exceeded");
            }
            if !ignore_los {
                candidates.retain(|owner| match *owner {
                    SpellOwner::Actor(id) | SpellOwner::Object(id) => direction_to(world, eye, id, radius).is_some(),
                    SpellOwner::Other => false,
                });
            }
            Ok(candidates)
        }).ok_or("incomplete area geometry")?.map_err(String::from)
    }

    fn splash(&self, g: &Game<'_>, cell: FormId, hit: SpellHit, radius: f32) -> Result<Vec<SpellOwner>, String> {
        // The provider builds one cell. A sphere crossing a grid seam
        // cannot be certified by a ray that only visited its centre.
        if !radius.is_finite()
            || radius <= 0.
            || !hit.normal.into_iter().all(f32::is_finite)
            || [-radius, radius]
                .into_iter()
                .any(|d| !inside(g, cell, hit.point.map(|x| x + d)))
        {
            return Err("area crosses spell coverage".into());
        }
        self.spell_query(g, cell, |world| {
            let shape = Shape::Sphere { radius };
            let pose = Iso {
                translation: hit.point,
                ..Iso::IDENTITY
            };
            let overlaps = world.queries().overlap(&shape, &pose, &Filter::default()).ok()?;
            let eye = std::array::from_fn(|i| hit.point[i] + hit.normal[i] * 0.25);
            let refs: BTreeSet<_> = overlaps
                .into_iter()
                .filter_map(|o| match o {
                    Owner::Ref { form_id, .. } => Some(FormId(form_id)),
                    _ => None,
                })
                .collect();
            let mut owners = Vec::new();
            for id in refs {
                if hit.owner != SpellOwner::Object(id) && direction_to(world, eye, id, radius).is_some() {
                    owners.push(SpellOwner::Object(id));
                }
            }
            // Live projectile splash uses the living target point, not
            // the actor capsule's nearest surface or the object LOS test.
            let actors: BTreeSet<_> = world.actor_volumes().collect();
            for id in actors {
                let (dead, p) = if let Some(b) = world.actor_box(id) {
                    if !b.is_finite() {
                        return None;
                    }
                    (b.dead, b.center)
                } else {
                    let v = world.actor_volume(id)?;
                    if !v.is_finite() {
                        return None;
                    }
                    (v.dead, [v.feet[0], v.feet[1], v.feet[2] + 64.])
                };
                if !dead
                    && hit.owner != SpellOwner::Actor(FormId(id))
                    && (0..3).map(|i| (p[i] - hit.point[i]).powi(2)).sum::<f32>() <= radius * radius
                {
                    owners.push(SpellOwner::Actor(FormId(id)));
                }
            }
            Some(owners)
        })
        .flatten()
        .ok_or_else(|| "incomplete area geometry".into())
    }

    fn aim(&self, g: &Game<'_>, target: FormId, reach: f32) -> Result<SpellAim, String> {
        let cell = live(g, PLAYER).ok_or("missing caster pose")?.0;
        let eye = self.spells.as_ref().and_then(|s| (s.eye)(g)).ok_or("missing caster eye")?;
        if !inside(g, cell, eye) || !reach.is_finite() || reach <= 0. || live(g, target).map(|p| p.0) != Some(cell) {
            return Err("unsupported spell space or range".into());
        }
        self.spell_query(g, cell, |world| {
            direction_to(world, eye, target, reach).map(|direction| SpellAim { cell, eye, direction })
        })
        .ok_or("spell scene or actor coverage unavailable")?
        .ok_or_else(|| "no unobstructed object within spell range".into())
    }
    fn ray(&self, g: &Game<'_>, aim: SpellAim, from: Pos, length: f32) -> Result<Option<SpellHit>, String> {
        let end = std::array::from_fn(|i| from[i] + aim.direction[i] * length);
        if !length.is_finite() || length <= 0. || !inside(g, aim.cell, from) || !inside(g, aim.cell, end) {
            return Err("segment outside spell coverage".into());
        }
        self.spell_query(g, aim.cell, |w| first(w, from, aim.direction, length))
            .ok_or_else(|| "spell scene or actor coverage unavailable".into())
    }
}
