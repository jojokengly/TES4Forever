//! Opt-in collision queries for TES4 headless runs. Build one immutable catalog
//! per load order and one provider per simulation (also after restoring a save).
use fnv_collide::{anim::ModelAnim, CollisionObject, Iso, Motion, Shape};
use fnv_esm::{LoadOrder, Schema};
use fnv_game::{ai::headless::Navigation, game::Game};
use fnv_nav::{PathGrids, Space, SubSpaceVolume};
use fnv_nif::{file::NifFile, scene::Decoded};
use fnv_phys::{
    layers, ref_collision_with, CharacterParams, Filter, ModelCollision, PhysWorld,
    RefCollisionOptions, RefPose,
};
use fnv_sim::FormId;
use fnv_vfs::Vfs;
use fnv_world::{
    cell_of,
    land::{load_land, LandParts},
    pathgrid::PathGrid,
    placed::placement,
    reach::ReachIndex,
    WorldIndex,
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
};

#[path = "spell_geometry.rs"]
mod spell_geometry;
#[path = "creature_bounds.rs"]
mod creature_bounds;
#[path = "drop_geometry.rs"]
mod drops;
#[path = "bed_geometry.rs"]
mod beds;
pub use spell_geometry::ResolveEye;

type Pos = [f32; 3];

/// Host-provided walking controller measurements in game units. Return None
/// from the resolver for unknown actors and unsupported locomotion regimes.
#[derive(Clone, Copy)]
pub struct Body {
    pub radius: f32,
    pub height: f32,
    pub speed: f32,
}
impl Body {
    pub fn walker(speed: f32, scale: f32) -> Self {
        let p = CharacterParams::default();
        Self {
            radius: p.radius * scale,
            height: p.height * scale,
            speed,
        }
    }
    fn valid(self) -> bool {
        self.speed.is_finite()
            && self.speed > 0.
            && self.radius.is_finite()
            && self.radius > 0.
            && self.height.is_finite()
            && self.height >= 2. * self.radius
    }
}
pub type ResolveBody = fn(&Game<'_>, FormId) -> Option<Body>;

/// Typed reason a requested cell or placed reference could not be certified (#94D1 Slice 0).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoverageReason {
    MissingCellRecord,
    MissingLandOrWorld,
    PersistentWorldCell,
    InvalidLandHeights,
    TooManyRefs { count: usize },
    MissingPlacement,
    MissingBaseObject,
    VfsReadFailed(String),
    NifDecodeFailed(String),
    IncompleteCollision { detail: String },
    EmptyDoor,
    EmptyCollisionMarker,
    SpeedTreeUnsupported,
    MissingModelCache,
}

/// Typed coverage diagnostic entry preserving the winning ref, base, sig,
/// mesh path, and exact failure reason without weakening fail-closed rejection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefDiagnostic {
    pub reference: FormId,
    pub base: Option<FormId>,
    pub sig: Option<[u8; 4]>,
    pub mesh_path: Option<String>,
    pub reason: CoverageReason,
}

fn is_visual_only_static_nif(
    file: &NifFile,
    decoded: &Decoded,
    solid: &[CollisionObject],
    phantoms: &[CollisionObject],
    issues: &[String],
) -> bool {
    !file.blocks.is_empty()
        && solid.is_empty()
        && phantoms.is_empty()
        && issues.is_empty()
        && decoded.blocks.iter().all(Result::is_ok)
        && file.blocks.iter().all(|b| {
            matches!(
                b.type_name.as_str(),
                "NiNode"
                    | "NiTriStrips"
                    | "NiTriStripsData"
                    | "NiTriShape"
                    | "NiTriShapeData"
                    | "NiMaterialProperty"
            )
        })
}

struct Models<'a> {
    vfs: &'a Vfs,
    schema: &'a fnv_nif::Schema,
    doors: HashMap<String, Arc<ModelAnim>>,
    cache: HashMap<String, Arc<Vec<CollisionObject>>>,
    water: HashMap<String, Arc<Vec<CollisionObject>>>,
    visual_only_static: HashSet<String>,
    errors: HashMap<String, CoverageReason>,
}
impl ModelCollision for Models<'_> {
    fn objects(&mut self, path: &str) -> Result<Arc<Vec<CollisionObject>>, String> {
        if let Some(v) = self.cache.get(path) {
            return Ok(v.clone());
        }
        let bytes = match self.vfs.read(path) {
            Some(Ok(b)) => b,
            Some(Err(e)) => {
                let msg = e.to_string();
                self.errors
                    .insert(path.into(), CoverageReason::VfsReadFailed(msg.clone()));
                return Err(msg);
            }
            None => {
                self.errors
                    .insert(path.into(), CoverageReason::VfsReadFailed("missing asset".into()));
                return Err(path.to_owned());
            }
        };
        let file = match NifFile::parse(&bytes, Some(self.schema)) {
            Ok(f) => f,
            Err(e) => {
                let msg = e.to_string();
                self.errors
                    .insert(path.into(), CoverageReason::NifDecodeFailed(msg.clone()));
                return Err(msg);
            }
        };
        let decoded = Decoded::new(&file, &bytes, self.schema);
        let (solid, phantoms, issues) = fnv_collide::nif::collision_and_phantoms(&file, &decoded);
        if file.blocks.is_empty() {
            let msg = format!("empty NIF: {path}");
            self.errors
                .insert(path.into(), CoverageReason::NifDecodeFailed(msg.clone()));
            return Err(msg);
        }
        if !issues.is_empty() || decoded.blocks.iter().any(Result::is_err) {
            let detail = if !issues.is_empty() {
                issues
                    .iter()
                    .map(|i| format!("{i:?}"))
                    .collect::<Vec<_>>()
                    .join("; ")
            } else {
                "decoded block error".into()
            };
            self.errors
                .insert(path.into(), CoverageReason::IncompleteCollision { detail });
            return Err(format!("incomplete collision: {path}"));
        }
        if is_visual_only_static_nif(&file, &decoded, &solid, &phantoms, &issues) {
            self.visual_only_static.insert(path.into());
        }
        if solid.iter().any(|o| o.motion == Motion::Keyframed) {
            let anim = ModelAnim::new(&file, &decoded);
            if anim.door().is_some() {
                self.doors.insert(path.into(), Arc::new(anim));
            }
        }
        self.water.insert(
            path.into(),
            Arc::new(
                phantoms
                    .into_iter()
                    .filter(|o| o.layer == layers::WATER)
                    .collect(),
            ),
        );
        let solid = Arc::new(solid);
        self.cache.insert(path.into(), solid.clone());
        Ok(solid)
    }
    fn water(&mut self, path: &str) -> Arc<Vec<CollisionObject>> {
        self.water.get(path).cloned().unwrap_or_default()
    }
}
struct Entry {
    id: FormId,
    base: FormId,
    pose: RefPose,
    door: Option<Arc<ModelAnim>>,
    speedtree: Option<Arc<fnv_spt::Tree>>,
    geometry: Option<fnv_phys::RefCollision>,
}

/// Builds a closed 8-sided solid convex-hull frustum/cone for each axial trunk
/// segment (`[design: 8 sides]` matching `levels[0]` core trunk geometry in
/// already-scaled game units from `fnv_spt::tes4::tes4_trunk_collision`).
fn speedtree_trunk_object(trunk: &fnv_spt::tes4::TrunkCollision) -> Option<CollisionObject> {
    const SIDES: usize = 8;
    let mut children = Vec::with_capacity(trunk.segments.len());
    for seg in &trunk.segments {
        let d = [seg.b[0] - seg.a[0], seg.b[1] - seg.a[1], seg.b[2] - seg.a[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if !len.is_finite() || len < 0.05 || seg.r_a.max(seg.r_b) < 0.05 {
            continue;
        }
        let axis = [d[0] / len, d[1] / len, d[2] / len];
        let other = if axis[0].abs() < 0.9 {
            [1.0f32, 0.0, 0.0]
        } else {
            [0.0f32, 1.0, 0.0]
        };
        let cx = [
            axis[1] * other[2] - axis[2] * other[1],
            axis[2] * other[0] - axis[0] * other[2],
            axis[0] * other[1] - axis[1] * other[0],
        ];
        let cl = (cx[0] * cx[0] + cx[1] * cx[1] + cx[2] * cx[2]).sqrt();
        if !cl.is_finite() || cl < 1e-6 {
            continue;
        }
        let u = [cx[0] / cl, cx[1] / cl, cx[2] / cl];
        let v = [
            axis[1] * u[2] - axis[2] * u[1],
            axis[2] * u[0] - axis[0] * u[2],
            axis[0] * u[1] - axis[1] * u[0],
        ];
        let mut pts = Vec::with_capacity(SIDES * 2);
        for &(center, r) in &[(seg.a, seg.r_a), (seg.b, seg.r_b)] {
            if r >= 0.05 {
                for k in 0..SIDES {
                    let ang = std::f32::consts::TAU * k as f32 / SIDES as f32;
                    let (sa, ca) = ang.sin_cos();
                    pts.push([
                        center[0] + r * (u[0] * ca + v[0] * sa),
                        center[1] + r * (u[1] * ca + v[1] * sa),
                        center[2] + r * (u[2] * ca + v[2] * sa),
                    ]);
                }
            } else {
                pts.push(center);
            }
        }
        children.push((Iso::IDENTITY, Shape::ConvexHull { points: pts }));
    }
    let shape = match children.len() {
        0 => return None,
        1 => children.pop()?.1,
        _ => Shape::Compound { children },
    };
    Some(CollisionObject {
        node: None,
        node_block: 0,
        node_transform: Iso::IDENTITY,
        body_transform: Iso::IDENTITY,
        motion: Motion::Static,
        layer: layers::TREES,
        mass: 0.0,
        friction: 0.5,
        restitution: 0.0,
        shape: Arc::new(shape),
        shell: 0.0,
        material: None,
        wind: false,
    })
}
struct Cell {
    drops: Option<Arc<drops::Catalog>>,
    space: Space,
    land: Option<((i32, i32), Vec<f32>)>,
    water: Option<f32>,
    entries: Vec<Entry>,
}
pub struct Assets {
    beds: beds::Catalog,
    grids: BTreeMap<u32, PathGrid>,
    cells: BTreeMap<FormId, Cell>,
    spaces: HashMap<Space, Vec<SubSpaceVolume>>,
    /// Immutable per-load-order TES4 creature `BSBound` `"BBX"` metadata (#130 Stage A).
    creatures: BTreeMap<FormId, creature_bounds::CreatureEntry>,
    /// Unresolved winning placements by requested cell. Inactive objects
    /// are rechecked on each query, including when enabled by an XESP parent.
    pub unknown: BTreeMap<FormId, Vec<FormId>>,
    /// Typed coverage diagnostics for every unresolved cell or placement (#94D1 Slice 0).
    pub diagnostics: BTreeMap<FormId, Vec<RefDiagnostic>>,
}

// PGRP counts raw PGRR slots. The shared decoder drops deleted slots and
// invalid indices alike, so validate the winning bytes before retaining a grid.
fn valid_edge_slots(record: &fnv_esm::raw::Record, grid: &PathGrid) -> bool {
    let Ok(subs) = record.subrecords() else {
        return false;
    };
    // Decoding may skip an invalid PGRI slot. Such a winner cannot
    // authorize a partial border stitch through its remaining slots.
    let mut links = subs.iter().filter(|s| &s.sig == b"PGRI");
    let bytes = links.next().map_or(0, |s| s.data.len());
    if links.next().is_some() || bytes != grid.inter_cell.len() * 16
        || grid.inter_cell.iter().any(|link| !link.target_pos.into_iter().all(f32::is_finite))
    {
        return false;
    }
    let mut fields = subs.iter().filter(|s| &s.sig == b"PGRR");
    let raw: &[u8] = fields.next().map_or(&[], |s| &s.data);
    let slots: usize = grid
        .points
        .iter()
        .map(|p| usize::from(p.connection_count))
        .sum();
    let (edges, trailing) = raw.as_chunks::<2>();
    fields.next().is_none()
        && trailing.is_empty()
        && edges.len() == slots
        && edges.iter().all(|&bytes| {
            let edge = u16::from_le_bytes(bytes);
            edge == fnv_world::pathgrid::INVALID_EDGE_INDEX || usize::from(edge) < grid.len()
        })
}

impl Assets {
    /// Use the same plugin order for archive resolution as for records.
    /// `data` is the actual Data directory, `nif` the schema directory.
    pub fn open(
        lo: &LoadOrder,
        schema: &Schema,
        data: &std::path::Path,
        nif: &std::path::Path,
        cells: impl IntoIterator<Item = FormId>,
    ) -> anyhow::Result<Arc<Self>> {
        let plugins: Vec<_> = lo.plugins.iter().map(|p| p.name.as_str()).collect();
        let vfs = Vfs::open_for_plugins(data, &plugins)?;
        let schema_nif = fnv_nif::Schema::load_dir(nif)?;
        let mut assets = Self::load(lo, schema, &vfs, &schema_nif, cells);
        let catalog = Arc::new(drops::Catalog::new(lo, schema, vfs, schema_nif));
        if let Some(data) = Arc::get_mut(&mut assets) {
            for cell in data.cells.values_mut() {
                cell.drops = Some(catalog.clone());
            }
        }
        Ok(assets)
    }

    /// Prepare only requested cells; unknown cells have no clearance.
    pub fn load(
        lo: &LoadOrder,
        schema: &Schema,
        vfs: &Vfs,
        nif: &fnv_nif::Schema,
        cells: impl IntoIterator<Item = FormId>,
    ) -> Arc<Self> {
        let cell_list: Vec<FormId> = cells.into_iter().collect();
        let ix = WorldIndex::build(lo, schema);
        let creatures = creature_bounds::load_creatures(lo, schema, vfs, nif, &cell_list, &ix);
        let mut assets = Self {
            grids: PathGrid::from_load_order(lo),
            cells: BTreeMap::new(),
            spaces: PathGrids::load_subspaces(lo, schema, &ix),
            creatures,
            beds: Default::default(),
            unknown: BTreeMap::new(),
            diagnostics: BTreeMap::new(),
        };
        // A corrupt winning override must not resurrect a predecessor that
        // the permissive pathgrid loader decoded earlier.
        assets.grids.retain(|&cell, g| {
            fnv_world::fields::winner(lo, g.form_id).is_some_and(|(pi, r)| {
                r.header.flags & fnv_world::placed::ref_flags::DELETED == 0
                    && PathGrid::from_record(g.form_id, cell, r, |local| lo.to_global(pi, local))
                        .is_ok_and(|winner| winner == *g && valid_edge_slots(r, g))
            })
        });
        let mut models = Models {
            vfs,
            schema: nif,
            doors: HashMap::new(),
            cache: HashMap::new(),
            water: HashMap::new(),
            visual_only_static: HashSet::new(),
            errors: HashMap::new(),
        };
        let mut reaches = HashMap::new();
        // No blocking asset loads during a package tick. All preparation is per
        // opted-in region and immutable once this function returns.
        for id in cell_list {
            let Some(c) = ix.cells.get(&id.0) else {
                assets.unknown.entry(id).or_default();
                assets.diagnostics.entry(id).or_default().push(RefDiagnostic {
                    reference: id,
                    base: None,
                    sig: Some(*b"CELL"),
                    mesh_path: None,
                    reason: CoverageReason::MissingCellRecord,
                });
                continue;
            };
            let mut ids: BTreeSet<_> = c.refs.iter().copied().collect();
            let space = c.world.map_or(Space::Interior(id.0), Space::World);
            let mut scene = Cell {
                drops: None,
                space,
                land: None,
                water: None,
                entries: vec![],
            };
            if let Some(world) = c.world {
                if ix
                    .worldspaces
                    .get(&world)
                    .and_then(|ws| ws.persistent_cell)
                    == Some(id.0)
                    && c.land.is_none()
                {
                    // Non-spatial WRLD persistent container (#151B Option 1): record typed
                    // diagnostic, keep strictly absent from `assets.cells` (direct queries
                    // fail closed), and omit from `assets.unknown` (its refs are already
                    // pulled into real exterior grid cells below).
                    assets.diagnostics.entry(id).or_default().push(RefDiagnostic {
                        reference: id,
                        base: None,
                        sig: Some(*b"CELL"),
                        mesh_path: None,
                        reason: CoverageReason::PersistentWorldCell,
                    });
                    continue;
                }
                let (Some(grid), Some(ws), Some(heights)) = (
                    c.grid,
                    ix.worldspaces.get(&world),
                    c.land
                        .and_then(|l| load_land(lo, schema, l, LandParts::HEIGHTS))
                        .and_then(|l| l.heights),
                ) else {
                    assets.unknown.entry(id).or_default();
                    assets.diagnostics.entry(id).or_default().push(RefDiagnostic {
                        reference: id,
                        base: None,
                        sig: Some(*b"CELL"),
                        mesh_path: None,
                        reason: CoverageReason::MissingLandOrWorld,
                    });
                    continue;
                };
                // Do not accept the renderer's default-height fallback as an
                // authored walking surface.
                if !c
                    .land
                    .and_then(|l| fnv_world::fields::winner(lo, l))
                    .is_some_and(|(_, r)| {
                        r.header.flags & fnv_world::placed::ref_flags::DELETED == 0
                            && r.subrecords()
                                .is_ok_and(|subs| subs.iter().any(|s| &s.sig == b"VHGT"))
                    })
                    || heights.iter().any(|z| !z.is_finite())
                {
                    assets.unknown.entry(id).or_default();
                    assets.diagnostics.entry(id).or_default().push(RefDiagnostic {
                        reference: id,
                        base: None,
                        sig: Some(*b"LAND"),
                        mesh_path: None,
                        reason: CoverageReason::InvalidLandHeights,
                    });
                    continue;
                }
                scene.land = Some((grid, heights));
                scene.water = c.water_surface(ws.default_water_height);
                ids.extend(
                    reaches
                        .entry(world)
                        .or_insert_with(|| ReachIndex::build(lo, schema, &ix, world))
                        .reaching(grid),
                );
                if let Some(p) = ws.persistent_cell.and_then(|p| ix.cells.get(&p)) {
                    for &r in &p.refs {
                        if placement(lo, schema, r)
                            .is_some_and(|p| cell_of(p.position[0], p.position[1]) == grid)
                        {
                            ids.insert(r);
                        }
                    }
                }
            } else {
                scene.water = c.water_surface(None);
            }
            // Bound worst-case per-query reconciliation for pathological cells.
            if ids.len() > 4096 {
                assets.unknown.entry(id).or_default();
                assets.diagnostics.entry(id).or_default().push(RefDiagnostic {
                    reference: id,
                    base: None,
                    sig: Some(*b"CELL"),
                    mesh_path: None,
                    reason: CoverageReason::TooManyRefs { count: ids.len() },
                });
                continue;
            }
            let mut complete = true;
            for r in ids {
                let Some(pl) = placement(lo, schema, r) else {
                    assets.unknown.entry(id).or_default().push(FormId(r));
                    assets.diagnostics.entry(id).or_default().push(RefDiagnostic {
                        reference: FormId(r),
                        base: None,
                        sig: None,
                        mesh_path: None,
                        reason: CoverageReason::MissingPlacement,
                    });
                    complete = false;
                    continue;
                };
                if !fnv_sim::refs::REF_SIGS.contains(&&pl.sig) || pl.deleted() {
                    continue;
                }
                let rc = ref_collision_with(
                    lo,
                    schema,
                    &pl,
                    Some(&mut models),
                    &mut |_| {},
                    RefCollisionOptions {
                        posed_doors: true,
                        model: None,
                    },
                );
                if rc
                    .base_sig
                    .as_ref()
                    .is_some_and(fnv_phys::placed::is_actor_base)
                {
                    continue;
                }
                // The diagnostic loader permits partial scenes. Require a successful
                // cache entry even for a model that contributed no solid bodies.
                let base = pl
                    .base
                    .and_then(|b| fnv_world::placed::base_object(lo, schema, b));
                let model = base.as_ref().and_then(|b| b.world_model_path());
                let tree = base.as_ref().is_some_and(|b| b.is_speedtree());
                let is_door = rc.base_sig == Some(*b"DOOR");
                let door = model
                    .as_ref()
                    .and_then(|path| models.doors.get(path).cloned());
                // Slice M: a purely visual-only static marker DOOR classified via the
                // shared engine marker classifier (`oblivion_systems::is_prison_marker_base`),
                // with zero collision, zero animation, zero script, zero XPRM primitive, and
                // strictly static visual-only NIF blocks. Ordinary empty doors remain refused.
                let visual_marker_door = is_door
                    && rc.objects.is_empty()
                    && rc.water.is_empty()
                    && door.is_none()
                    && !pl.primitive
                    && pl.draws_base_model()
                    && !tree
                    && pl.base.is_some_and(|b| {
                        fnv_game::oblivion_systems::is_prison_marker_base(FormId(b))
                            && fnv_world::fields::winner(lo, b).is_some_and(|(_, rec)| {
                                rec.subrecords()
                                    .is_ok_and(|subs| !subs.iter().any(|s| &s.sig == b"SCRI"))
                            })
                    })
                    && model
                        .as_ref()
                        .is_some_and(|path| models.visual_only_static.contains(path));
                let mut speedtree = None;
                let reason = if base.is_none() {
                    Some(CoverageReason::MissingBaseObject)
                } else if is_door && rc.objects.is_empty() && !visual_marker_door {
                    Some(
                        model
                            .as_ref()
                            .and_then(|p| models.errors.get(p).cloned())
                            .unwrap_or(CoverageReason::EmptyDoor),
                    )
                } else if pl.base == Some(fnv_phys::primitive::COLLISION_MARKER)
                    && rc.objects.is_empty()
                {
                    Some(CoverageReason::EmptyCollisionMarker)
                } else if tree {
                    // #94D1-S2 [observed, P7v11-P7v13]: build core-trunk collision from
                    // `levels[0]` ignoring `12002`/`12003` and `16003..=16012` flare, with
                    // NO zero-tag exemption. Keep missing/corrupt/unknown tags (`12004`),
                    // `< 2` levels, and non-finite/non-positive `XSCL`/`2006`/`6004`/`6005`
                    // fail-closed as `SpeedTreeUnsupported`.
                    let decoded = pl
                        .base
                        .and_then(|id| fnv_world::placed::tree_record(lo, schema, id))
                        .and_then(|t| vfs.read(&t.model)?.ok())
                        .and_then(|bytes| fnv_spt::Tree::parse(&bytes).ok())
                        .filter(|spt| fnv_spt::tes4::tes4_trunk_collision(spt, pl.scale).is_ok());
                    let ok = decoded.is_some();
                    speedtree = decoded.map(Arc::new);
                    (!ok).then_some(CoverageReason::SpeedTreeUnsupported)
                } else if pl.draws_base_model()
                    && model
                        .as_ref()
                        .is_some_and(|path| !models.cache.contains_key(path))
                {
                    Some(
                        model
                            .as_ref()
                            .and_then(|p| models.errors.get(p).cloned())
                            .unwrap_or(CoverageReason::MissingModelCache),
                    )
                } else {
                    None
                };
                let bad = reason.is_some();
                if let Some(reason) = reason {
                    assets.unknown.entry(id).or_default().push(FormId(r));
                    assets.diagnostics.entry(id).or_default().push(RefDiagnostic {
                        reference: FormId(r),
                        base: pl.base.map(FormId),
                        sig: rc.base_sig,
                        mesh_path: model.clone(),
                        reason,
                    });
                }
                scene.entries.push(Entry {
                    door,
                    speedtree,
                    id: FormId(r),
                    base: FormId(pl.base.unwrap_or_default()),
                    pose: RefPose::from_placement(&pl),
                    geometry: (!bad).then_some(rc),
                });
            }
            if complete {
                assets.cells.insert(id, scene);
            }
        }
        assets.beds = beds::Catalog::load(lo, schema, vfs, nif, &assets.cells);
        Arc::new(assets)
    }
    /// Install the result in GameData.headless_navigation for one case.
    /// Supply the live walker profile. A missing profile refuses movement.
    pub fn new_case(self: &Arc<Self>, body: ResolveBody) -> Arc<dyn Navigation> {
        Arc::new(Case {
            assets: self.clone(),
            body,
            scene: Mutex::new(SceneCache::default()),
            stair_cache: Mutex::new(StairCache::default()),
            spells: None,
        })
    }
}
#[derive(Clone, PartialEq)]
struct Stamp {
    dropped: Option<(FormId, Arc<CollisionObject>)>,
    id: FormId,
    pos: Pos,
    rot: Pos,
    scale: f32,
    open: bool,
}
const STAIR_CACHE_CAP: usize = 64;

#[derive(Clone)]
struct StampBits {
    dropped: Option<(FormId, Arc<CollisionObject>)>,
    id: FormId,
    pos: [u32; 3],
    rot: [u32; 3],
    scale: u32,
    open: bool,
}
impl PartialEq for StampBits {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
            && self.pos == o.pos
            && self.rot == o.rot
            && self.scale == o.scale
            && self.open == o.open
            && match (&self.dropped, &o.dropped) {
                (None, None) => true,
                (Some((fa, a)), Some((fb, b))) => fa == fb && Arc::ptr_eq(a, b),
                _ => false,
            }
    }
}
impl Eq for StampBits {}
fn pos_bits(p: Pos) -> [u32; 3] {
    [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()]
}
fn body_bits(b: Body) -> [u32; 3] {
    [b.radius.to_bits(), b.height.to_bits(), b.speed.to_bits()]
}
fn stamp_bits(stamps: &[Stamp]) -> Vec<StampBits> {
    stamps
        .iter()
        .map(|s| StampBits {
            dropped: s.dropped.clone(),
            id: s.id,
            pos: pos_bits(s.pos),
            rot: pos_bits(s.rot),
            scale: s.scale.to_bits(),
            open: s.open,
        })
        .collect()
}
fn stamps_bits_eq(a: &[Stamp], b: &[StampBits]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(s, sb)| {
            s.id == sb.id
                && pos_bits(s.pos) == sb.pos
                && pos_bits(s.rot) == sb.rot
                && s.scale.to_bits() == sb.scale
                && s.open == sb.open
                && match (&s.dropped, &sb.dropped) {
                    (None, None) => true,
                    (Some((fa, oa)), Some((fb, ob))) => fa == fb && Arc::ptr_eq(oa, ob),
                    _ => false,
                }
        })
}
#[derive(Clone, PartialEq, Eq)]
struct VolumeBits {
    id: u32,
    feet: [u32; 3],
    radius: u32,
    height: u32,
    dead: bool,
}
#[derive(Clone, PartialEq, Eq)]
struct EdgeClearKey {
    cell: FormId,
    edge_start: [u32; 3],
    edge_end: [u32; 3],
    body: [u32; 3],
    water: Option<u32>,
    stamp: Vec<StampBits>,
}
#[derive(Clone, PartialEq, Eq)]
struct StairRefusalKey {
    cell: FormId,
    actor: FormId,
    from: [u32; 3],
    edge_start: [u32; 3],
    edge_end: [u32; 3],
    dt: u32,
    body: [u32; 3],
    water: Option<u32>,
    stamp: Vec<StampBits>,
    volumes: Vec<VolumeBits>,
}
#[derive(Clone, PartialEq, Eq)]
struct DialogueClearKey {
    cell: FormId,
    speaker: FormId,
    listener: FormId,
    a: [u32; 3],
    b: [u32; 3],
    body_a: [u32; 3],
    body_b: [u32; 3],
    water: Option<u32>,
    stamp: Vec<StampBits>,
    volumes: Vec<VolumeBits>,
}
#[derive(Default)]
pub(super) struct StairCache {
    epoch: u64,
    refusals: std::collections::VecDeque<StairRefusalKey>,
    edge_clears: std::collections::VecDeque<(EdgeClearKey, bool)>,
    dialogue_clears: std::collections::VecDeque<(DialogueClearKey, bool)>,
}
impl StairCache {
    fn sync_epoch(&mut self, epoch: u64) {
        if self.epoch != epoch {
            self.epoch = epoch;
            self.refusals.clear();
            self.edge_clears.clear();
            self.dialogue_clears.clear();
        }
    }
    fn push_dialogue_clear(&mut self, key: DialogueClearKey, value: bool) {
        if let Some(pos) = self.dialogue_clears.iter().position(|(k, _)| k == &key) {
            self.dialogue_clears[pos].1 = value;
            return;
        }
        if self.dialogue_clears.len() >= STAIR_CACHE_CAP {
            self.dialogue_clears.pop_front();
        }
        self.dialogue_clears.push_back((key, value));
    }
    fn push_refusal(&mut self, key: StairRefusalKey) {
        if !self.refusals.contains(&key) {
            if self.refusals.len() >= STAIR_CACHE_CAP {
                self.refusals.pop_front();
            }
            self.refusals.push_back(key);
        }
    }
    fn push_edge_clear(&mut self, key: EdgeClearKey, value: bool) {
        if let Some(pos) = self.edge_clears.iter().position(|(k, _)| k == &key) {
            self.edge_clears[pos].1 = value;
            return;
        }
        if self.edge_clears.len() >= STAIR_CACHE_CAP {
            self.edge_clears.pop_front();
        }
        self.edge_clears.push_back((key, value));
    }
}
struct Scene {
    epoch: u64,
    cell: FormId,
    stamp: Vec<Stamp>,
    physics: PhysWorld,
}
struct WalkingScene {
    epoch: u64,
    cells: Vec<(FormId, Vec<Stamp>)>,
    physics: PhysWorld,
}

// A bounded conservative envelope covers the entire swept capsule, including
// its other two corners when the endpoints lie on opposite diagonals.
fn envelope(a: Pos, b: Pos, radius: f32) -> Option<[(i32, i32); 2]> {
    if !a.into_iter().chain(b).all(f32::is_finite) || !radius.is_finite() || radius <= 0. {
        return None;
    }
    let lo = cell_of(a[0].min(b[0]) - radius, a[1].min(b[1]) - radius);
    let hi = cell_of(a[0].max(b[0]) + radius, a[1].max(b[1]) + radius);
    (lo.0.abs_diff(hi.0) <= 1 && lo.1.abs_diff(hi.1) <= 1).then_some([lo, hi])
}

const SCENE_CACHE_CAP: usize = 8;

#[derive(Default)]
struct SceneCache {
    /// Bounded LRU queue; `back` is most recently used, `front` is least recently used.
    entries: VecDeque<WalkingScene>,
    #[cfg(test)]
    builds: usize,
}

impl SceneCache {
    fn clear(&mut self) {
        self.entries.clear();
    }

    /// Exact `(epoch, cells)` LRU lookup/insert. Pure deterministic cache: keys never
    /// conflate single-cell and multi-cell scenes, keeping ray/overlap output bit-identical
    /// to uncached `build`.
    fn get_or_insert(
        &mut self,
        epoch: u64,
        cells: Vec<(FormId, Vec<Stamp>)>,
        matches: impl Fn(&WalkingScene, &[(FormId, Vec<Stamp>)]) -> bool,
        build: impl FnOnce(&[(FormId, Vec<Stamp>)]) -> Option<PhysWorld>,
    ) -> Option<&mut WalkingScene> {
        if let Some(pos) = self.entries.iter().position(|s| matches(s, &cells)) {
            let entry = self.entries.remove(pos)?;
            self.entries.push_back(entry);
            return self.entries.back_mut();
        }
        let physics = build(&cells)?;
        #[cfg(test)]
        {
            self.builds += 1;
        }
        if self.entries.len() >= SCENE_CACHE_CAP {
            self.entries.pop_front();
        }
        self.entries.push_back(WalkingScene { epoch, cells, physics });
        self.entries.back_mut()
    }
}

struct Case {
    assets: Arc<Assets>,
    body: ResolveBody,
    spells: Option<spell_geometry::Spells>,
    scene: Mutex<SceneCache>,
    stair_cache: Mutex<StairCache>,
}

fn live(g: &Game<'_>, id: FormId) -> Option<(FormId, Pos)> {
    let cell = g.cell_of(id)?;
    let pos = g
        .world
        .peek(id)
        .map(|r| r.pos)
        .or_else(|| g.world.placed.get(id).map(|r| r.pos))?;
    let cell = if g.world.placed.world_of(cell).is_some() {
        g.world.placed.exterior_cell_at(cell, pos)?
    } else {
        cell
    };
    Some((cell, pos))
}
impl Cell {
    fn stamp(&self, g: &Game<'_>, cell: FormId) -> Option<Vec<Stamp>> {
        self.stamp_with_volumes(g, cell, |_| false)
    }

    // A selected leveled actor can retain a list as its placed base.
    // Only the spell scene supplies verified, current actor geometry.
    fn stamp_with_volumes(&self, g: &Game<'_>, cell: FormId, covered: impl Fn(FormId) -> bool) -> Option<Vec<Stamp>> {
        let mut out = Vec::new();
        for e in &self.entries {
            let placed = g.world.placed.get(e.id)?;
            if !g.present(e.id) || g.culled(e.id) || covered(e.id) {
                continue;
            }
            e.geometry.as_ref()?;
            let s = g.world.peek(e.id);
            if s.is_some_and(|s| s.base != e.base) {
                return None;
            }
            let pos = s.map_or(e.pose.position, |s| s.pos);
            let rot = s.map_or(placed.rot, |s| s.rot);
            let scale = s.and_then(|s| s.scale).unwrap_or(e.pose.scale);
            if !pos.into_iter().chain(rot).all(f32::is_finite) || !scale.is_finite() || scale <= 0.
            {
                return None;
            }
            if g.cell_of(e.id) != placed.cell && live(g, e.id)?.0 != cell {
                continue;
            }
            out.push(Stamp {
                dropped: None,
                id: e.id,
                pos,
                rot,
                scale,
                open: s.map_or_else(|| g.world.default_open(e.id), |s| s.open),
            });
        }
        // Never ignore an unrepresented obstacle. A detached item must
        // supply actual geometry, including after a cold restore.
        let mut dynamic = 0;
        for (id, s) in g.world.changed() {
            if !matches!(g.world.forms.sig(s.base).as_ref(), Some(b"NPC_" | b"CREA"))
                && g.present(id)
                && live(g, id).is_some_and(|p| p.0 == cell)
                && !covered(id)
                && self.entries.binary_search_by_key(&id, |e| e.id).is_err()
            {
                dynamic += 1;
                if dynamic > drops::MAX_DROPS {
                    return None;
                }
                out.push(self.drops.as_ref()?.stamp(g, id)?);
            }
        }
        Some(out)
    }
    fn build(&self, stamp: &[Stamp]) -> Option<PhysWorld> {
        let mut world = PhysWorld::new(Default::default());
        self.insert(&mut world, stamp, |_| true)?;
        world.update_queries();
        Some(world)
    }

    fn insert(&self, world: &mut PhysWorld, stamp: &[Stamp], mut include: impl FnMut(FormId) -> bool) -> Option<()> {
        if let Some((grid, h)) = &self.land {
            world.add_terrain(*grid, h)
        }
        for s in stamp {
            if !include(s.id) {
                continue;
            }
            let pose = RefPose {
                form_id: s.id.0,
                position: s.pos,
                rotation: fnv_world::transform::ref_rotation(s.rot),
                scale: s.scale,
            };

            if let Some((_, object)) = &s.dropped {
                let report = world.add_ref(&pose, std::slice::from_ref(object.as_ref()));
                if !report.errors.is_empty() || report.colliders != 1 {
                    return None;
                }
                continue;
            }
            let entry = &self.entries[self.entries.binary_search_by_key(&s.id, |e| e.id).ok()?];
            let rc = entry.geometry.as_ref()?;
            if let Some(spt) = &entry.speedtree {
                // Single-application `xscl.min(2.0)` [observed, P7v11-P7v13]: geometry is
                // returned already scaled in game units, so pass `scale: 1.0` to `add_ref`.
                if let Some(trunk) = fnv_spt::tes4::tes4_trunk_collision(spt, s.scale).ok()? {
                    if let Some(obj) = speedtree_trunk_object(&trunk) {
                        let tree_pose = RefPose { scale: 1.0, ..pose };
                        let report = world.add_ref(&tree_pose, &[obj]);
                        if !report.errors.is_empty() || report.colliders == 0 {
                            return None;
                        }
                    }
                }
                continue;
            }
            if !rc.water.is_empty() {
                world.add_placed_water(&pose, &rc.water);
            }
            if !rc.objects.is_empty() {
                let report = world.add_ref(&pose, &rc.objects);
                if !report.errors.is_empty() || report.colliders == 0 {
                    return None;
                }
                // Only an actual evaluated open sequence can move a door's leaf.
                if s.open && rc.base_sig == Some(*b"DOOR") {
                    let anim = entry.door.as_ref()?;
                    let (open, _) = anim.door()?;
                    for (i, object) in rc
                        .objects
                        .iter()
                        .enumerate()
                        .filter(|(_, o)| o.motion == Motion::Keyframed)
                    {
                        let node =
                            anim.node_to_root(Some(open), open.length(), object.node_block)?;
                        if !world.pose_ref_object(
                            &pose,
                            i.try_into().ok()?,
                            &node.iso,
                            &object.body_transform,
                        ) {
                            return None;
                        }
                    }
                }
            }
        }
        Some(())
    }
}
impl Case {
    /// Unified locomotion `Body` resolver (#146): resolves TES4 `CREA` from `#130` `BSBound`
    /// `"BBX"` metadata (`CreatureEntry::Invalid` fails closed with zero `NPC_` fallback),
    /// and delegates humans (or synthetic tests without `load_creatures`) to `self.body`.
    pub(super) fn actor_body(&self, g: &Game<'_>, actor: FormId) -> Option<Body> {
        if actor != FormId::PLAYER_REF {
            if let Some(sel) = g.spell_actor_base(actor) {
                if g.world.forms.sig(sel) == Some(*b"CREA") {
                    return match self.assets.creatures.get(&sel) {
                        Some(creature_bounds::CreatureEntry::Valid(bounds)) => {
                            creature_bounds::world_body(bounds, g, actor)
                        }
                        Some(creature_bounds::CreatureEntry::Invalid) => None,
                        None => (self.body)(g, actor),
                    };
                }
            }
        }
        (self.body)(g, actor)
    }

    fn check(&self, g: &Game<'_>, actor: FormId, a: Pos, b: Pos) -> Option<bool> {
        if !g.is_oblivion() {
            return None;
        }
        let (cell, feet) = live(g, actor)?;
        if feet != a || !g.loaded_cells.contains(&cell) || !g.present(actor) {
            return None;
        }
        self.covered_segment(g, actor, cell, a, b)
    }

    fn covered_segment(&self, g: &Game<'_>, actor: FormId, cell: FormId, a: Pos, b: Pos) -> Option<bool> {
        let body = self.actor_body(g, actor)?;
        if !body.valid() {
            return None;
        }
        let data = self.assets.cells.get(&cell)?;
        let mut cells = Vec::new();
        let mut water = data.water;
        if let Some((grid, _)) = &data.land {
            let world = g.world.placed.world_of(cell)?;
            if data.space != Space::World(world.0) || cell_of(a[0], a[1]) != *grid {
                return None;
            }
            let [lo, hi] = envelope(a, b, body.radius)?;
            let index = g.world.placed.world_grid.get(&world)?;
            for x in lo.0..=hi.0 {
                for y in lo.1..=hi.1 {
                    let id = *index.get(&(x, y))?;
                    let peer = self.assets.cells.get(&id)?;
                    if !g.loaded_cells.contains(&id)
                        || g.world.placed.world_of(id) != Some(world)
                        || peer.space != data.space
                        || peer.land.as_ref()?.0 != (x, y)
                    {
                        return None;
                    }
                    if let Some(h) = peer.water {
                        if !h.is_finite() {
                            return None;
                        }
                        water = Some(water.map_or(h, |old| old.max(h)));
                    }
                    cells.push((id, peer.stamp(g, id)?));
                }
            }
        } else {
            cells.push((cell, data.stamp(g, cell)?));
        }
        if self
            .assets
            .spaces
            .get(&data.space)
            .is_some_and(|vols| !PathGrids::segment_respects_subspaces(vols, a, b))
        {
            return None;
        }
        let epoch = g.world.presence_epoch();
        let mut state = self.scene.lock().ok()?;
        let entry = state.get_or_insert(
            epoch,
            cells,
            |s, want| s.epoch == epoch && s.cells == want,
            |want| {
                if want.len() == 1 {
                    data.build(&want[0].1)
                } else {
                    let mut physics = PhysWorld::new(Default::default());
                    // ReachIndex can place the same collision in multiple cells.
                    let mut seen = BTreeSet::new();
                    for (id, stamp) in want {
                        self.assets.cells.get(id)?.insert(&mut physics, stamp, |r| seen.insert(r))?;
                    }
                    physics.update_queries();
                    Some(physics)
                }
            },
        )?;
        Some(clear(&mut entry.physics, a, b, body, water))
    }
}
impl Case {
    // Portal queries use an owned local scene. Never insert actor volumes
    // into the shared walking cache or call back into the VM under its lock.
    fn portal_contact(&self, g: &Game<'_>, actor: FormId, door: FormId) -> Option<bool> {
        let (cell, feet) = live(g, actor)?;
        if !self.check(g, actor, feet, feet)? { return None; }
        self.first_hit_from(g, actor, door, cell, feet)
    }

    fn first_hit_from(&self, g: &Game<'_>, actor: FormId, door: FormId, cell: FormId, feet: Pos) -> Option<bool> {
        let (target_cell, target) = live(g, door)?;
        if cell != target_cell
            || !self.portal_envelope(g, cell, feet, 128.)
            || self.assets.spaces.get(&self.assets.cells.get(&cell)?.space)
                .is_some_and(|v| !PathGrids::segment_respects_subspaces(v, feet, target))
        {
            return None;
        }
        let data = self.assets.cells.get(&cell)?;
        let volumes = self.local_volumes(g, cell, actor)?;
        let stamp = data.stamp(g, cell)?;
        let epoch = g.world.presence_epoch();
        let mut world = {
            let mut state = self.scene.lock().ok()?;
            state
                .get_or_insert(
                    epoch,
                    vec![(cell, stamp)],
                    |s, want| s.epoch == epoch && s.cells == want,
                    |want| data.build(&want[0].1),
                )?
                .physics
                .snapshot()
        };
        for (id, volume) in volumes {
            world.set_actor_volume(id, volume);
        }
        let mut eye = feet;
        eye[2] += self.actor_body(g, actor)?.height * 0.75;
        Some(spell_geometry::direction_to(&mut world, eye, door, 128.).is_some())
    }

    // Adjacent walking can join terrain. Portal actor coverage is local,
    // so never certify a clearance or contact query straddling that boundary.
    fn portal_envelope(&self, g: &Game<'_>, cell: FormId, feet: Pos, radius: f32) -> bool {
        g.world.placed.world_of(cell).is_none() ||
            envelope(feet, feet, radius).is_some_and(|[lo, hi]| lo == hi && lo == cell_of(feet[0], feet[1]))
    }

    // Verify every present non-culled ref in `cell` (static placement + changed refs)
    // is accounted for before trusting an isolated read-only stamp.
    fn accounted_cell_stamp(
        &self,
        g: &Game<'_>,
        cell: FormId,
        data: &Cell,
        is_ext: bool,
        except: Option<FormId>,
        covered: impl Fn(FormId) -> bool,
    ) -> Option<Vec<Stamp>> {
        let placed = g.world.placed;
        let is_self_actor = |id: FormId| {
            except == Some(id)
                && fnv_game::functions::base_of(g, id)
                    .and_then(|b| g.world.forms.sig(b))
                    .is_some_and(|sig| fnv_phys::placed::is_actor_base(&sig))
        };
        for &id in placed.by_cell.get(&cell)? {
            if g.present(id) && !g.culled(id) && live(g, id)?.0 == cell
                && !covered(id) && !is_self_actor(id)
                && data.entries.binary_search_by_key(&id, |e| e.id).is_err()
            {
                return None;
            }
        }
        for (id, state) in g.world.changed() {
            if !g.present(id) || g.culled(id) {
                continue;
            }
            let in_cell = if is_ext {
                live(g, id).is_some_and(|p| p.0 == cell)
            } else {
                g.cell_of(id) == Some(cell)
            };
            if !in_cell {
                continue;
            }
            let is_covered = covered(id);
            if (!is_covered && !is_self_actor(id)
                && data.entries.binary_search_by_key(&id, |e| e.id).is_err())
                || (is_covered && !fnv_phys::placed::is_actor_base(&g.world.forms.sig(state.base)?))
            {
                return None;
            }
        }
        data.stamp_with_volumes(g, cell, |id| covered(id) || is_self_actor(id))
    }

    // A covered peer is a read-only collision query, never a loaded cell.
    // Prove that every present entry is accounted for before using the
    // interior stamp. In particular, changed persistent or spawned blockers
    // cannot be dismissed just because their original cell differs.
    fn remote_interior_segment(&self, g: &Game<'_>, actor: FormId, cell: FormId, a: Pos, b: Pos) -> Option<bool> {
        let placed = g.world.placed;
        let data = self.assets.cells.get(&cell)?;
        if !g.is_oblivion() || g.loaded_cells.contains(&cell) || !g.present(actor)
            || placed.world_of(cell).is_some() || data.space != Space::Interior(cell.0)
            || data.land.is_some() || data.water.is_some_and(|z| !z.is_finite())
            || !a.into_iter().chain(b).all(f32::is_finite)
        {
            return None;
        }
        let body = self.actor_body(g, actor)?;
        let volumes = self.local_volumes(g, cell, actor)?;
        let stamp = self.accounted_cell_stamp(g, cell, data, false, None, |id| volumes.contains_key(&id.0))?;
        if self.assets.spaces.get(&data.space)
            .is_some_and(|s| !PathGrids::segment_respects_subspaces(s, a, b))
            || !clear(&mut data.build(&stamp)?, a, b, body, data.water)
        {
            return None;
        }
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len_sq = dx * dx + dy * dy;
        let z_lo = a[2].min(b[2]);
        let z_hi = a[2].max(b[2]) + body.height;
        Some(volumes.values().all(|v| {
            if v.feet[2] >= z_hi || z_lo >= v.feet[2] + v.height {
                return true;
            }
            let t = if len_sq > 0. {
                (((v.feet[0] - a[0]) * dx + (v.feet[1] - a[1]) * dy) / len_sq).clamp(0., 1.)
            } else {
                0.
            };
            (a[0] + t * dx - v.feet[0]).hypot(a[1] + t * dy - v.feet[1]) > body.radius + v.radius
        }))
    }

    // Isolated read-only detached source scene (#95B.2d Stage 1) and remote
    // exterior landing scene (#154A). Never mutates `Game.loaded_cells` and
    // never shares or holds `self.scene`'s mutex.
    fn detached_world(
        &self,
        g: &Game<'_>,
        actor: FormId,
        cell: FormId,
        a: Pos,
        b: Pos,
        with_volumes: bool,
    ) -> Option<(PhysWorld, Body, Option<f32>, Space)> {
        self.isolated_world(g, actor, cell, a, b, with_volumes, true)
            .map(|(w, body, water, space, _)| (w, body, water, space))
    }

    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn isolated_world(
        &self,
        g: &Game<'_>,
        actor: FormId,
        cell: FormId,
        a: Pos,
        b: Pos,
        with_volumes: bool,
        require_actor_in_cell: bool,
    ) -> Option<(PhysWorld, Body, Option<f32>, Space, Vec<fnv_phys::actors::HitVolume>)> {
        let placed = g.world.placed;
        let data = self.assets.cells.get(&cell)?;
        if !g.is_oblivion()
            || g.loaded_cells.contains(&cell)
            || !g.present(actor)
            || !a.into_iter().chain(b).all(f32::is_finite)
            || data.water.is_some_and(|h| !h.is_finite())
            || (require_actor_in_cell && live(g, actor)?.0 != cell)
        {
            return None;
        }
        let body = self.actor_body(g, actor)?;
        if !body.valid() {
            return None;
        }
        let except = require_actor_in_cell.then_some(actor);
        let mut water = data.water;
        let mut checked_volumes = Vec::new();
        let mut world = if let Some((grid, _)) = &data.land {
            let world_id = placed.world_of(cell)?;
            if data.space != Space::World(world_id.0) || cell_of(a[0], a[1]) != *grid {
                return None;
            }
            let [lo, hi] = envelope(a, b, body.radius)?;
            let index = placed.world_grid.get(&world_id)?;
            let mut physics = PhysWorld::new(Default::default());
            let mut seen = BTreeSet::new();
            for x in lo.0..=hi.0 {
                for y in lo.1..=hi.1 {
                    let id = *index.get(&(x, y))?;
                    let peer = self.assets.cells.get(&id)?;
                    if placed.world_of(id) != Some(world_id)
                        || peer.space != data.space
                        || peer.land.as_ref()?.0 != (x, y)
                    {
                        return None;
                    }
                    if let Some(h) = peer.water {
                        if !h.is_finite() {
                            return None;
                        }
                        water = Some(water.map_or(h, |old| old.max(h)));
                    }
                    let volumes = self.local_volumes(g, id, actor)?;
                    let stamp = self.accounted_cell_stamp(g, id, peer, true, except, |r| {
                        volumes.contains_key(&r.0)
                    })?;
                    peer.insert(&mut physics, &stamp, |r| seen.insert(r))?;
                    if with_volumes {
                        for (vid, volume) in volumes {
                            checked_volumes.push(volume);
                            physics.set_actor_volume(vid, volume);
                        }
                    }
                }
            }
            physics
        } else {
            if !require_actor_in_cell
                || placed.world_of(cell).is_some()
                || data.space != Space::Interior(cell.0)
                || water.is_some_and(|z| !z.is_finite())
            {
                return None;
            }
            let volumes = self.local_volumes(g, cell, actor)?;
            let stamp = self.accounted_cell_stamp(g, cell, data, false, except, |id| {
                volumes.contains_key(&id.0)
            })?;
            let mut physics = data.build(&stamp)?;
            if with_volumes {
                for (vid, volume) in volumes {
                    checked_volumes.push(volume);
                    physics.set_actor_volume(vid, volume);
                }
            }
            physics
        };
        if self
            .assets
            .spaces
            .get(&data.space)
            .is_some_and(|s| !PathGrids::segment_respects_subspaces(s, a, b))
        {
            return None;
        }
        world.update_queries();
        Some((world, body, water, data.space, checked_volumes))
    }

    // Isolated read-only landing proof for an unloaded exterior cell (#154A).
    // Fails closed on missing LAND, missing neighbor cell inside body.radius,
    // unaccounted static/changed ref, non-finite water/coords, subspace mismatch,
    // terrain/obstacle blockage, or overlapping actor volume. Never mutates
    // `Game.loaded_cells`.
    fn remote_exterior_landing(&self, g: &Game<'_>, actor: FormId, cell: FormId, feet: Pos) -> Option<bool> {
        let placed = g.world.placed;
        if placed.world_of(cell).is_none() || self.assets.cells.get(&cell)?.land.is_none() {
            return None;
        }
        let (mut world, body, water, _, volumes) =
            self.isolated_world(g, actor, cell, feet, feet, true, false)?;
        if !clear(&mut world, feet, feet, body, water) {
            return Some(false);
        }
        let z_lo = feet[2];
        let z_hi = feet[2] + body.height;
        Some(volumes.iter().all(|v| {
            v.feet[2] >= z_hi
                || z_lo >= v.feet[2] + v.height
                || (feet[0] - v.feet[0]).hypot(feet[1] - v.feet[1]) > body.radius + v.radius
        }))
    }

    fn detached_walk_check(&self, g: &Game<'_>, actor: FormId, cell: FormId, a: Pos, b: Pos) -> Option<bool> {
        let (mut world, body, water, _) = self.detached_world(g, actor, cell, a, b, false)?;
        Some(clear(&mut world, a, b, body, water))
    }

    fn detached_door_check(
        &self,
        g: &Game<'_>,
        actor: FormId,
        cell: FormId,
        feet: Pos,
        door: FormId,
    ) -> Option<bool> {
        let (target_cell, target) = live(g, door)?;
        if cell != target_cell || !self.portal_envelope(g, cell, feet, 128.) {
            return None;
        }
        let (mut world, body, water, space) = self.detached_world(g, actor, cell, feet, feet, true)?;
        if !clear(&mut world, feet, feet, body, water)
            || self
                .assets
                .spaces
                .get(&space)
                .is_some_and(|v| !PathGrids::segment_respects_subspaces(v, feet, target))
        {
            return None;
        }
        let mut eye = feet;
        eye[2] += body.height * 0.75;
        Some(spell_geometry::direction_to(&mut world, eye, door, 128.).is_some())
    }

    fn landing(&self, g: &Game<'_>, actor: FormId, cell: FormId, feet: Pos) -> Option<bool> {
        if !g.is_oblivion() || !g.loaded_cells.contains(&cell) || !g.present(actor)
            || !self.covered_segment(g, actor, cell, feet, feet)? { return None; }
        let body = self.actor_body(g, actor)?;
        if !self.portal_envelope(g, cell, feet, body.radius) { return None; }
        Some(self.local_volumes(g, cell, actor)?.values().all(|v| {
            v.feet[2] >= feet[2] + body.height || feet[2] >= v.feet[2] + v.height
                || (feet[0] - v.feet[0]).hypot(feet[1] - v.feet[1]) > body.radius + v.radius
        }))
    }
}

impl Navigation for Case {
    fn bed_plan(&self, g: &Game<'_>, actor: FormId, bed: FormId) -> Option<fnv_game::ai::headless::BedPlan> {
        self.assets.beds.plan(g, actor, bed)
    }

    fn bed_clear(&self, g: &Game<'_>, actor: FormId, bed: FormId, plan: fnv_game::ai::headless::BedPlan) -> bool {
        self.check_bed(g, actor, bed, plan) == Some(true)
    }

    fn door_contact(&self, g: &Game<'_>, actor: FormId, door: FormId) -> bool {
        self.portal_contact(g, actor, door) == Some(true)
    }

    fn detached_walkable(&self, g: &Game<'_>, actor: FormId, cell: FormId, from: Pos, to: Pos) -> bool {
        self.detached_walk_check(g, actor, cell, from, to) == Some(true)
    }

    fn detached_door_contact(&self, g: &Game<'_>, actor: FormId, cell: FormId, feet: Pos, door: FormId) -> bool {
        self.detached_door_check(g, actor, cell, feet, door) == Some(true)
    }

    fn remote_landing_clear(&self, g: &Game<'_>, actor: FormId, cell: FormId, feet: Pos) -> bool {
        if g.world.placed.world_of(cell).is_some() {
            self.remote_exterior_landing(g, actor, cell, feet) == Some(true)
        } else {
            self.remote_interior_segment(g, actor, cell, feet, feet) == Some(true)
        }
    }

    fn remote_segment_clear(&self, g: &Game<'_>, actor: FormId, cell: FormId, from: Pos, to: Pos) -> bool {
        self.remote_interior_segment(g, actor, cell, from, to) == Some(true)
    }

    fn landing_clear(&self, g: &Game<'_>, actor: FormId, cell: FormId, feet: Pos) -> bool {
        self.landing(g, actor, cell, feet) == Some(true)
    }

    fn covers_seams(&self) -> bool {
        true
    }

    fn drop_geometry(&self) -> Option<&dyn fnv_game::ai::headless::DropGeometry> {
        self.assets.cells.values().next()?.drops.as_ref()?;
        Some(self)
    }

    fn surface_below(
        &self,
        g: &Game<'_>,
        actor: FormId,
        cell: FormId,
        feet: Pos,
    ) -> fnv_game::ai::headless::Surface {
        use fnv_game::ai::headless::Surface;
        const GROUNDED_EPS: f32 = 2.0;
        const MAX_SURFACE_RAY: f32 = 65_536.0;

        if !g.is_oblivion()
            || !g.loaded_cells.contains(&cell)
            || !g.present(actor)
            || !feet.into_iter().all(f32::is_finite)
            || self.assets.unknown.contains_key(&cell)
        {
            return Surface::Uncovered;
        }
        let Some(data) = self.assets.cells.get(&cell) else {
            return Surface::Uncovered;
        };
        if data.water.is_some_and(|z| !z.is_finite()) {
            return Surface::Uncovered;
        }
        if let Some((grid, _)) = &data.land {
            if cell_of(feet[0], feet[1]) != *grid {
                return Surface::Uncovered;
            }
        }
        let Some(stamp) = data.stamp(g, cell) else {
            return Surface::Uncovered;
        };
        let epoch = g.world.presence_epoch();
        let Ok(mut state) = self.scene.lock() else {
            return Surface::Uncovered;
        };
        // Exact `(epoch, vec![(cell, stamp)])` lookup keeps single-cell and multi-cell
        // scenes distinct inside the bounded LRU cache so queries stay bit-identical.
        let Some(physics) = state
            .get_or_insert(
                epoch,
                vec![(cell, stamp)],
                |s, want| s.epoch == epoch && s.cells == want,
                |want| data.build(&want[0].1),
            )
            .map(|s| &mut s.physics)
        else {
            return Surface::Uncovered;
        };
        let filter = Filter {
            exclude_layers: layers::character_ignores(),
            ..Default::default()
        };
        let q = physics.queries();
        let origin = [feet[0], feet[1], feet[2] + GROUNDED_EPS];
        let solid_z = q
            .ray(origin, [0.0, 0.0, -1.0], MAX_SURFACE_RAY, &filter)
            .map(|h| h.point[2])
            .filter(|z| z.is_finite());

        let mut water_z = data.water.filter(|z| z.is_finite());
        for probe in [Some(feet), solid_z.map(|sz| [feet[0], feet[1], sz])]
            .into_iter()
            .flatten()
        {
            if let Some(wz) = q.water_surface_for(probe).filter(|z| z.is_finite()) {
                water_z = Some(water_z.map_or(wz, |old| old.max(wz)));
            }
        }

        if let Some(wz) = water_z {
            // Submerged actor -> Uncovered so fall.rs never applies air gravity underwater.
            if wz > feet[2] + GROUNDED_EPS {
                return Surface::Uncovered;
            }
            if solid_z.is_none_or(|sz| wz >= sz) {
                return Surface::Water { z: wz };
            }
        }
        match solid_z {
            Some(z) => Surface::Solid { z },
            None => Surface::Uncovered,
        }
    }

    fn supports_smooth_slopes(&self) -> bool {
        true
    }

    fn spell_geometry(&self) -> Option<&dyn fnv_game::ai::headless::SpellGeometry> {
        self.spells.as_ref()?;
        Some(self)
    }

    fn grid(&self, cell: FormId) -> Option<&PathGrid> {
        self.assets.cells.get(&cell)?;
        self.assets.grids.get(&cell.0)
    }
    fn speed(&self, g: &Game<'_>, actor: FormId) -> f32 {
        self.actor_body(g, actor)
            .filter(|b| b.valid())
            .map_or(0., |b| b.speed)
    }
    fn walkable(&self, g: &Game<'_>, actor: FormId, from: Pos, to: Pos) -> bool {
        self.check(g, actor, from, to) == Some(true)
    }
    fn segment_walkable(&self, g: &Game<'_>, actor: FormId, cell: FormId, from: Pos, to: Pos) -> bool {
        if !g.is_oblivion() || !g.present(actor) || !g.loaded_cells.contains(&cell) {
            return false;
        }
        live(g, actor).is_some_and(|(c, _)| c == cell)
            && self.covered_segment(g, actor, cell, from, to) == Some(true)
    }
    fn stair_step(
        &self,
        g: &Game<'_>,
        actor: FormId,
        cell: FormId,
        from: Pos,
        edge_start: Pos,
        edge_end: Pos,
        dt: f32,
    ) -> Option<Pos> {
        if !g.is_oblivion()
            || !g.loaded_cells.contains(&cell)
            || !g.present(actor)
            || !self.portal_envelope(g, cell, from, 0.0)
            || self.assets.unknown.contains_key(&cell)
        {
            return None;
        }
        let body = self.actor_body(g, actor)?;
        if !body.valid() || !dt.is_finite() || dt <= 0.0 {
            return None;
        }
        if live(g, actor) != Some((cell, from)) {
            return None;
        }
        if (edge_end[2] - edge_start[2]).abs() <= 30.0 {
            return None;
        }
        let data = self.assets.cells.get(&cell)?;
        if self
            .assets
            .spaces
            .get(&data.space)
            .is_some_and(|s| !PathGrids::segment_respects_subspaces(s, from, edge_end))
        {
            return None;
        }
        let stamp = data.stamp(g, cell)?;
        let volumes = self.local_volumes(g, cell, actor)?;
        let epoch = g.world.presence_epoch();
        let s_bits = stamp_bits(&stamp);
        let v_bits: Vec<VolumeBits> = volumes
            .iter()
            .map(|(&id, v)| VolumeBits {
                id,
                feet: pos_bits(v.feet),
                radius: v.radius.to_bits(),
                height: v.height.to_bits(),
                dead: v.dead,
            })
            .collect();
        let water_bits = data.water.map(f32::to_bits);
        let b_bits = body_bits(body);
        let refusal_key = StairRefusalKey {
            cell,
            actor,
            from: pos_bits(from),
            edge_start: pos_bits(edge_start),
            edge_end: pos_bits(edge_end),
            dt: dt.to_bits(),
            body: b_bits,
            water: water_bits,
            stamp: s_bits.clone(),
            volumes: v_bits,
        };
        let edge_key = EdgeClearKey {
            cell,
            edge_start: pos_bits(edge_start),
            edge_end: pos_bits(edge_end),
            body: b_bits,
            water: water_bits,
            stamp: s_bits.clone(),
        };
        let cached_edge_clear = {
            let mut cache = self.stair_cache.lock().ok()?;
            cache.sync_epoch(epoch);
            if cache.refusals.contains(&refusal_key) {
                return None;
            }
            cache
                .edge_clears
                .iter()
                .find(|(k, _)| k == &edge_key)
                .map(|(_, v)| *v)
        };
        // Reuse the immutable shared walking scene (`WalkingScene::physics`).
        // Take an owned snapshot and release `self.scene` before mutating water,
        // adding actor volumes, or running `clear`/`verify_stair_edge` (#132C).
        let mut world = {
            let mut state = self.scene.lock().ok()?;
            state
                .get_or_insert(
                    epoch,
                    vec![(cell, stamp)],
                    |s, _| {
                        s.epoch == epoch
                            && s.cells.len() == 1
                            && s.cells[0].0 == cell
                            && stamps_bits_eq(&s.cells[0].1, &s_bits)
                    },
                    |want| data.build(&want[0].1),
                )?
                .physics
                .snapshot()
        };
        if let Some(h) = data.water {
            world.set_water(fnv_phys::WaterArea::Interior, Some(h));
        }
        // Never steal chord-supported smooth slopes (`#132 Stage A`). Check the full edge
        // (`edge_start -> edge_end`) so a grounded lower-tread suffix after clearing the
        // stair lips can still finish advancing to `edge_end`.
        let is_clear = match cached_edge_clear {
            Some(v) => v,
            None => {
                let v = clear(&mut world, edge_start, edge_end, body, data.water);
                if let Ok(mut cache) = self.stair_cache.lock() {
                    cache.sync_epoch(epoch);
                    cache.push_edge_clear(edge_key, v);
                }
                v
            }
        };
        if is_clear {
            if let Ok(mut cache) = self.stair_cache.lock() {
                cache.sync_epoch(epoch);
                cache.push_refusal(refusal_key);
            }
            return None;
        }
        let params = actor_stair_params(body);
        for (&id, v) in &volumes {
            let vp = CharacterParams {
                radius: v.radius,
                height: v.height,
                step_width: 22.0f32.min(v.radius),
                step_height: 24.0,
                stair_step_height: 24.0,
                max_slope_deg: fnv_phys::character::ACTOR_MAX_SLOPE_DEG,
                ..Default::default()
            };
            world.add_character(id, vp, v.feet);
        }
        let mut movers = Vec::new();
        let result = verify_stair_edge(
            &mut world,
            &mut movers,
            actor.0,
            body,
            params,
            dt,
            from,
            edge_start,
            edge_end,
            data.water,
        );
        if result.is_none() {
            if let Ok(mut cache) = self.stair_cache.lock() {
                cache.sync_epoch(epoch);
                cache.push_refusal(refusal_key);
            }
        }
        result
    }
    fn dialogue_clear(&self, g: &Game<'_>, speaker: FormId, listener: FormId) -> bool {
        if !g.is_oblivion()
            || speaker == listener
            || speaker == FormId::PLAYER_REF
            || listener == FormId::PLAYER_REF
            || !g.present(speaker)
            || !g.present(listener)
            || g.is_dead(speaker)
            || g.is_dead(listener)
        {
            return false;
        }
        let (Some((cell_a, a)), Some((cell_b, b))) = (live(g, speaker), live(g, listener)) else {
            return false;
        };
        if cell_a != cell_b
            || !g.loaded_cells.contains(&cell_a)
            || self.assets.unknown.contains_key(&cell_a)
            || !a.into_iter().chain(b).all(f32::is_finite)
            || !self.portal_envelope(g, cell_a, a, 0.0)
            || !self.portal_envelope(g, cell_a, b, 0.0)
        {
            return false;
        }
        let (Some(ba), Some(bb)) = ((self.body)(g, speaker), (self.body)(g, listener)) else {
            return false;
        };
        if !ba.valid() || !bb.valid() {
            return false;
        }
        let Some(data) = self.assets.cells.get(&cell_a) else {
            return false;
        };
        if self
            .assets
            .spaces
            .get(&data.space)
            .is_some_and(|s| !PathGrids::segment_respects_subspaces(s, a, b))
        {
            return false;
        }
        let Some(stamp) = data.stamp(g, cell_a) else {
            return false;
        };
        let Some(volumes) = self.local_volumes(g, cell_a, speaker) else {
            return false;
        };
        let epoch = g.world.presence_epoch();
        let s_bits = stamp_bits(&stamp);
        let v_bits: Vec<VolumeBits> = volumes
            .iter()
            .filter(|(&id, _)| id != speaker.0 && id != listener.0)
            .map(|(&id, v)| VolumeBits {
                id,
                feet: pos_bits(v.feet),
                radius: v.radius.to_bits(),
                height: v.height.to_bits(),
                dead: v.dead,
            })
            .collect();
        let d_key = DialogueClearKey {
            cell: cell_a,
            speaker,
            listener,
            a: pos_bits(a),
            b: pos_bits(b),
            body_a: body_bits(ba),
            body_b: body_bits(bb),
            water: data.water.map(f32::to_bits),
            stamp: s_bits.clone(),
            volumes: v_bits,
        };
        if let Ok(mut cache) = self.stair_cache.lock() {
            cache.sync_epoch(epoch);
            if let Some((_, v)) = cache.dialogue_clears.iter().find(|(k, _)| k == &d_key) {
                return *v;
            }
        }
        // Reuse the immutable walking scene via an owned snapshot; drop `self.scene`
        // before mutating water, adding third-party actor colliders, or casting rays.
        let Some(mut world) = (|| {
            let mut state = self.scene.lock().ok()?;
            Some(
                state
                    .get_or_insert(
                        epoch,
                        vec![(cell_a, stamp)],
                        |s, _| {
                            s.epoch == epoch
                                && s.cells.len() == 1
                                && s.cells[0].0 == cell_a
                                && stamps_bits_eq(&s.cells[0].1, &s_bits)
                        },
                        |want| data.build(&want[0].1),
                    )?
                    .physics
                    .snapshot(),
            )
        })() else {
            return false;
        };
        if let Some(h) = data.water {
            world.set_water(fnv_phys::WaterArea::Interior, Some(h));
        }
        // Include ALL third-party actors including PLAYER_REF; exclude ONLY speaker & listener.
        for (&id, v) in &volumes {
            if id == speaker.0 || id == listener.0 {
                continue;
            }
            let vp = CharacterParams {
                radius: v.radius,
                height: v.height,
                ..Default::default()
            };
            world.add_character(id, vp, v.feet);
        }
        world.update_queries();
        let ok = dialogue_clear_in_world(&mut world, a, b, ba, bb);
        if let Ok(mut cache) = self.stair_cache.lock() {
            cache.sync_epoch(epoch);
            cache.push_dialogue_clear(d_key, ok);
        }
        ok
    }
    fn contact(&self, g: &Game<'_>, actor: FormId, target: FormId) -> bool {
        if g.is_oblivion() && g.world.peek(target).is_some_and(|s| s.player_drop) {
            return self.drop_contact(g, actor, target).unwrap_or(false);
        }
        let (Some((c, a)), Some((d, b))) = (live(g, actor), live(g, target)) else {
            return false;
        };
        g.present(actor) && g.present(target)
            && (c == d || fnv_game::ai::headless::adjacent_waypoint(g, self, c, a, d, b).is_some())
            && self.walkable(g, actor, a, b)
    }
}

fn dialogue_clear_in_world(w: &mut PhysWorld, a: Pos, b: Pos, ba: Body, bb: Body) -> bool {
    if !ba.valid() || !bb.valid() || !a.into_iter().chain(b).all(f32::is_finite) {
        return false;
    }
    let min_nz = fnv_phys::character::ACTOR_MAX_SLOPE_DEG.to_radians().cos();
    let move_f = Filter {
        exclude_layers: layers::character_ignores(),
        ..Default::default()
    };
    let mut sight = layers::character_ignores().layers();
    sight.retain(|&v| v != layers::LINE_OF_SIGHT);
    let sight_f = Filter {
        exclude_layers: layers::LayerSet::from_layers(&sight),
        ..Default::default()
    };
    let q = w.queries();
    // Both participants must have live walkable non-actor floor support directly beneath feet
    // (no floating poses, no standing inside/on top of a third-party actor such as PLAYER_REF).
    for p in [a, b] {
        let Some(hit) = q.ray([p[0], p[1], p[2] + 12.0], [0.0, 0.0, -1.0], 24.0, &move_f) else {
            return false;
        };
        if matches!(
            hit.owner,
            fnv_phys::Owner::Character { .. } | fnv_phys::Owner::Actor { .. }
        ) || !hit.normal[2].is_finite()
            || hit.normal[2] < min_nz
            || !hit.point[2].is_finite()
        {
            return false;
        }
    }
    let z_off = ba.height.min(bb.height) * 0.75;
    let delta: Pos = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let dist = delta[0].hypot(delta[1]).hypot(delta[2]);
    if !dist.is_finite() {
        return false;
    }
    if dist > 1e-4 {
        let dir = delta.map(|x| x / dist);
        // Fresh torso/eye ray retaining LINE_OF_SIGHT, walls, closed doors, moving obstructions,
        // and all third-party actors including PLAYER_REF.
        if q.ray([a[0], a[1], a[2] + z_off], dir, dist, &sight_f).is_some() {
            return false;
        }
    }
    true
}

fn clear(w: &mut PhysWorld, a: Pos, b: Pos, body: Body, water: Option<f32>) -> bool {
    if !body.valid() || !a.into_iter().chain(b).all(f32::is_finite) {
        return false;
    }
    let params = CharacterParams::default();
    let filter = Filter {
        exclude_layers: layers::character_ignores(),
        ..Default::default()
    };
    let q = w.queries();
    let delta: Pos = std::array::from_fn(|i| b[i] - a[i]);
    let distance = delta[0].hypot(delta[1]).hypot(delta[2]);
    // An interaction must not pass through a sight-only barrier.
    // Retain those layers in a torso ray even when the movement filter
    // ignores them. Body sweep below remains mandatory.
    if distance > 0. {
        let mut sight = layers::character_ignores().layers();
        sight.retain(|&v| v != layers::LINE_OF_SIGHT);
        let f = Filter {
            exclude_layers: layers::LayerSet::from_layers(&sight),
            ..Default::default()
        };
        if q.ray(
            [a[0], a[1], a[2] + body.height * 0.75],
            delta.map(|x| x / distance),
            distance,
            &f,
        )
        .is_some()
        {
            return false;
        }
    }
    let steps = (distance / (body.radius * 0.25).min(4.)).ceil().max(1.) as usize;
    if !distance.is_finite() || steps > 256 {
        return false;
    }
    let half = body.height * 0.5 - body.radius;
    let shape = if half > 1e-4 {
        Shape::Capsule {
            a: [0., 0., -half],
            b: [0., 0., half],
            radius: body.radius,
        }
    } else {
        Shape::Sphere {
            radius: body.radius,
        }
    };
    // Sweep between consecutive supported positions. A ray miss alone
    // never establishes that a stand or its support exists.
    let mut prev: Option<Pos> = None;
    for i in 0..=steps {
        let [x, y, z] = std::array::from_fn(|j| a[j] + delta[j] * (i as f32 / steps as f32));
        // Resolve PGRD feet offsets only inside a local support band.
        let margin = (params.step_height * 0.5).min(body.radius);
        let Some(hit) = q.ray([x, y, z + margin], [0., 0., -1.], margin * 2., &filter) else {
            return false;
        };
        let floor = hit.point[2];
        if !floor.is_finite()
            || !hit.normal[2].is_finite()
            || hit.normal[2] < fnv_phys::character::ACTOR_MAX_SLOPE_DEG.to_radians().cos()
            || water.is_some_and(|h| h > floor)
            || q.water_surface_for([x, y, floor])
                .is_some_and(|h| h > floor)
        {
            return false;
        }
        let center = [x, y, floor + body.height * 0.5 + params.rest_gap(hit.shell)];
        let at = Iso {
            translation: center,
            ..Iso::IDENTITY
        };
        if !q
            .overlap(&shape, &at, &filter)
            .is_ok_and(|hits| hits.is_empty())
        {
            return false;
        }
        if let Some(p) = prev {
            let motion: Pos = std::array::from_fn(|k| p[k] - center[k]);
            let grade = fnv_phys::character::ACTOR_MAX_SLOPE_DEG.to_radians().tan();
            if motion[2].abs() > motion[0].hypot(motion[1]) * grade + params.skin
                || (motion != [0.; 3] && !matches!(q.sweep(&shape, &at, motion, &filter), Ok(None)))
            {
                return false;
            }
        }
        prev = Some(center);
    }
    true
}
const STAIR_MAX_AIR_TICKS: usize = 9;
const STAIR_MAX_SINGLE_DROP: f32 = 24.0;
const STAIR_ENDPOINT_XY_TOL: f32 = 4.0;
const STAIR_ENDPOINT_Z_TOL: f32 = 12.0;

fn actor_stair_params(body: Body) -> CharacterParams {
    CharacterParams {
        radius: body.radius,
        height: body.height,
        step_width: 22.0f32.min(body.radius),
        step_height: 24.0,
        stair_step_height: 24.0,
        max_slope_deg: fnv_phys::character::ACTOR_MAX_SLOPE_DEG,
        ..Default::default()
    }
}

fn walkable_ground_support(gi: fnv_phys::movement_mod::GroundInfo) -> bool {
    gi.grounded
        && gi.support_owner.is_some_and(|o| {
            !matches!(
                o,
                fnv_phys::Owner::Character { .. } | fnv_phys::Owner::Actor { .. }
            )
        })
        && gi.slope_angle_deg.is_finite()
        && gi.slope_angle_deg >= 0.0
        && gi.slope_angle_deg <= fnv_phys::character::ACTOR_MAX_SLOPE_DEG
}

#[allow(clippy::too_many_arguments)]
fn verify_stair_edge(
    w: &mut PhysWorld,
    movers: &mut [(fnv_phys::Character, [f32; 2], usize)],
    actor_id: u32,
    body: Body,
    params: CharacterParams,
    dt: f32,
    from: Pos,
    edge_start: Pos,
    edge_end: Pos,
    water: Option<f32>,
) -> Option<Pos> {
    if !body.valid()
        || !dt.is_finite()
        || dt <= 0.0
        || !from.into_iter().chain(edge_start).chain(edge_end).all(f32::is_finite)
    {
        return None;
    }
    let edx = edge_end[0] - edge_start[0];
    let edy = edge_end[1] - edge_start[1];
    let exy = edx.hypot(edy);
    if exy < 0.01 {
        return None;
    }
    let seg_dir = [edx / exy, edy / exy];
    let remain_len = (edge_end[0] - from[0])
        .hypot(edge_end[1] - from[1])
        .hypot(edge_end[2] - from[2]);
    let cap = 512usize.min((2.0 * remain_len / (body.speed * dt)).ceil() as usize + 16);
    if cap == 0 {
        return None;
    }
    let ignore = layers::character_ignores();
    let min_nz = fnv_phys::character::ACTOR_MAX_SLOPE_DEG.to_radians().cos();

    w.set_step(dt);
    w.update_queries();
    // Resolve local PGRD feet offset within the same support band as `clear()`, so an actor
    // placed slightly below the static floor surface spawns resting on it rather than
    // embedded inside it.
    let spawn_margin = (params.step_height * 0.5).min(body.radius);
    let init_filter = Filter {
        exclude_layers: ignore,
        ..Default::default()
    };
    let spawn = {
        let q = w.queries();
        match q.ray(
            [from[0], from[1], from[2] + spawn_margin],
            [0.0, 0.0, -1.0],
            spawn_margin * 2.0,
            &init_filter,
        ) {
            Some(hit) if hit.point[2].is_finite() && hit.normal[2].is_finite() => {
                if hit.normal[2] < min_nz
                    || water.is_some_and(|h| h > hit.point[2])
                    || q.water_surface_for([from[0], from[1], hit.point[2]])
                        .is_some_and(|h| h > hit.point[2])
                {
                    return None;
                }
                let rest_z = hit.point[2] + params.rest_gap(hit.shell);
                if rest_z > from[2] {
                    [from[0], from[1], rest_z]
                } else {
                    from
                }
            }
            // When perched on a stair lip, the center-line ray can miss past `spawn_margin`
            // even while the cone-bottom hull rests squarely on the tread edge behind center;
            // fall through to `from` and let the actual `Character` settle and audit fail closed.
            _ => from,
        }
    };
    let mut c = w.add_character(actor_id, params, spawn);
    // Enable read-only per-step `GroundInfo` publication from the controller's own
    // cone-bottom `settled_support` / walkable contact support (`#132D`).
    c.set_track_ground_info(true);
    assert!(!c.free_when_pinned && !c.grounded);
    let ray_filter = Filter {
        exclude: vec![c.key()],
        exclude_layers: ignore,
        ..Default::default()
    };
    let perp_dir = [-seg_dir[1], seg_dir[0]];
    let probe_r = 0.5 * body.radius;
    let has_walkable_support = |w: &mut PhysWorld, c: &fnv_phys::Character| -> bool {
        let gi = c.ground_info();
        if !gi.grounded {
            return false;
        }
        if gi.support_owner.is_some() {
            return walkable_ground_support(gi);
        }
        // Only when `cast_shape(..., stop_at_penetration: true)` dropped `support_owner`
        // to `None` on a sharp stair corner during an autostep (`#132D` Option A):
        // probe a bounded 5-ray footprint within `0.5 * body.radius`.
        let z = c.feet;
        let q = w.queries();
        let offsets = [
            [0.0, 0.0],
            [seg_dir[0] * probe_r, seg_dir[1] * probe_r],
            [-seg_dir[0] * probe_r, -seg_dir[1] * probe_r],
            [perp_dir[0] * probe_r, perp_dir[1] * probe_r],
            [-perp_dir[0] * probe_r, -perp_dir[1] * probe_r],
        ];
        offsets.into_iter().any(|[ox, oy]| {
            let Some(hit) = q.ray(
                [z[0] + ox, z[1] + oy, z[2] + 4.0],
                [0.0, 0.0, -1.0],
                params.step_height + 8.0,
                &ray_filter,
            ) else {
                return false;
            };
            !matches!(
                hit.owner,
                fnv_phys::Owner::Character { .. } | fnv_phys::Owner::Actor { .. }
            ) && hit.normal[2].is_finite()
                && hit.normal[2] >= min_nz
                && hit.point[2].is_finite()
                && hit.point[2] >= z[2] - params.step_height
                && hit.point[2] <= z[2] + 4.0
        })
    };

    let mut started = false;
    let mut settled_origin = spawn;
    let mut last_grounded_z = spawn[2];
    let mut air_ticks: usize = 0;
    let mut stopped: usize = 0;
    let mut done: usize = 0;
    let mut first_commit: Option<Pos> = None;
    let mut commit_steps: usize = 0;
    let mut reached = false;

    for i in 0..cap {
        let prev_feet = c.feet;
        let rx = edge_end[0] - prev_feet[0];
        let ry = edge_end[1] - prev_feet[1];
        let rxy = rx.hypot(ry);
        let velocity = if started && rxy > 1e-4 {
            let speed = body.speed.min(rxy / dt);
            [rx / rxy * speed, ry / rxy * speed]
        } else {
            [0.0, 0.0]
        };
        for (m, mvel, mlimit) in movers.iter_mut() {
            let v = if i < *mlimit { *mvel } else { [0.0, 0.0] };
            w.move_character(m, fnv_phys::CharacterInput { velocity: v, ..Default::default() });
        }
        let step = w.move_character(&mut c, fnv_phys::CharacterInput { velocity, ..Default::default() });
        // Mandatory: flush deferred kinematic body positions (`character.rs:1015,2153`).
        w.step();
        w.update_queries();

        let z = c.feet;
        if !z.into_iter().all(f32::is_finite) {
            return None;
        }
        // Reject water, swimming, tucked, or moving/static occupant contact on every tick
        // (including every intermediate airborne tick of an atomic lip micro-step).
        let q = w.queries();
        if step.swimming
            || c.is_tucked()
            || water.is_some_and(|h| h > z[2])
            || q.water_surface_for(z).is_some_and(|h| h > z[2])
            || step.touched.iter().any(|o| matches!(o, fnv_phys::Owner::Character { .. }))
        {
            return None;
        }
        let (clear_at, clear_sweep) = w.character_audit(&c, prev_feet, ignore);
        // Before settling completes (`!started`), audit standing clearance at `c.feet`.
        // Once settled and advancing (`started`), audit cone-bottom clearance AND the
        // inter-tick sweep (for ascending autostep lifts, `clear_at` audits final clearance).
        let ascending = z[2] > prev_feet[2] + params.skin * 0.5;
        if !clear_at || (started && !ascending && !clear_sweep) {
            return None;
        }

        let lateral = (z[0] - edge_start[0]) * seg_dir[1] - (z[1] - edge_start[1]) * seg_dir[0];
        if lateral.abs() > body.radius {
            return None;
        }

        if !started {
            if c.grounded {
                if !has_walkable_support(w, &c) {
                    return None;
                }
                started = true;
                settled_origin = z;
                last_grounded_z = z[2];
            } else if i >= 2 || (spawn[2] - z[2]).abs() > 4.0 {
                return None;
            }
            continue;
        }

        if first_commit.is_none() {
            commit_steps += 1;
        }

        if c.grounded {
            if !has_walkable_support(w, &c) {
                return None;
            }
            if air_ticks > 0 {
                let drop = last_grounded_z - z[2];
                if drop > STAIR_MAX_SINGLE_DROP {
                    return None;
                }
                air_ticks = 0;
            }
            let rise = z[2] - last_grounded_z;
            if rise > STAIR_MAX_SINGLE_DROP {
                return None;
            }
            last_grounded_z = z[2];
            if first_commit.is_none() {
                // Guardrail #1: bound horizontal displacement <= k * speed * dt (no speed boost).
                let horiz = (z[0] - settled_origin[0]).hypot(z[1] - settled_origin[1]);
                if horiz > commit_steps as f32 * body.speed * dt + 0.01 {
                    return None;
                }
                first_commit = Some(z);
            }
        } else {
            air_ticks += 1;
            if air_ticks > STAIR_MAX_AIR_TICKS || last_grounded_z - z[2] > STAIR_MAX_SINGLE_DROP + 8.0 {
                return None;
            }
        }

        let xy_err = (z[0] - edge_end[0]).hypot(z[1] - edge_end[1]);
        if xy_err <= STAIR_ENDPOINT_XY_TOL
            && c.grounded
            && (z[2] - edge_end[2]).abs() <= STAIR_ENDPOINT_Z_TOL
        {
            done += 1;
            if done >= 3 {
                reached = true;
                break;
            }
        } else {
            done = 0;
        }

        let step_xy = (z[0] - prev_feet[0]).hypot(z[1] - prev_feet[1]);
        if step_xy < 0.01 && c.grounded {
            stopped += 1;
            if stopped >= 16 {
                return None;
            }
        } else {
            stopped = 0;
        }
    }

    if !reached {
        return None;
    }
    first_commit
}

#[cfg(test)]
#[path = "headless_nav_geometry_tests.rs"]
mod geometry;
#[cfg(test)]
#[path = "headless_nav_stair_tests.rs"]
mod stair_tests;
#[cfg(test)]
#[path = "headless_stair_perf_132c_tests.rs"]
mod stair_perf_132c_tests;
#[cfg(test)]
#[path = "headless_nav_dialogue_clear_tests.rs"]
mod dialogue_clear_tests;
#[cfg(test)]
#[path = "crea_locomotion_146_tests.rs"]
mod crea_locomotion_146_tests;
#[cfg(test)]
#[path = "surface_below_135b_tests.rs"]
mod surface_below_135b_tests;
#[cfg(test)]
#[path = "persistent_world_cell_151b_tests.rs"]
mod persistent_world_cell_151b_tests;
#[cfg(test)]
#[path = "remote_exterior_landing_154a_tests.rs"]
mod remote_exterior_landing_154a_tests;
#[cfg(test)]
#[path = "scene_cache_157_tests.rs"]
mod scene_cache_157_tests;
