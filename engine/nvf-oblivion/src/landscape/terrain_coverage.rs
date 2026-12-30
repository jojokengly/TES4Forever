use super::{distant_static_admits, far_mesh, lod_tile_mesh};

/// The bit layout is the bake's row-major 4x4 LAND grid. Only positions
/// emitted by a published mesh may claim coverage from its coarse neighbour.
pub fn generated_mask(drawn: impl Iterator<Item = bool>) -> u16 {
    drawn
        .take(16)
        .enumerate()
        .fold(0, |mask, (i, present)| mask | (u16::from(present) << i))
}

pub fn generated_cells((x, y): (i32, i32), mask: u16) -> impl Iterator<Item = (i32, i32)> {
    (0..16)
        .filter(move |i| mask & (1 << i) != 0)
        .map(move |i| (x + i % 4, y + i / 4))
}

/// Only borrow the parent horizon outside a child world's own authored grid.
/// The caller supplies a parent only when the world inherits its LOD.
pub fn inherited_lod_grid(parent: Option<u32>, local_cell: bool) -> Option<u32> {
    parent.filter(|_| !local_cell)
}

/// Cells with the same eligibility threshold can keep their current entities.
pub fn distant_band(distance: i32) -> i32 {
    match distance {
        1..=3 => 1,
        4 => 2,
        5 => 3,
        _ => 0,
    }
}

/// A flagged static remains visible even when its author supplies only
/// the original mesh. Unflagged objects still obey the near size budget.
pub fn distant_model(
    raw: String,
    vwd: bool,
    static_mesh: bool,
    distance: i32,
    radius: f32,
    scale: f32,
    mut exists: impl FnMut(&str) -> bool,
) -> Option<String> {
    if vwd {
        if let Some(far) = far_mesh(&raw).filter(|p| exists(p)) {
            return Some(far);
        }
    }
    (static_mesh && (vwd || distant_static_admits(distance, radius, scale)) && exists(&raw))
        .then_some(raw)
}

/// Include coast and horizon tiles without a CELL, and probe grid origins
/// directly as well (hash-only archives need not list their file names).
pub fn lod_tile_origins(
    world_id: u32,
    cells: impl Iterator<Item = (i32, i32)>,
    vfs: &fnv_vfs::Vfs,
) -> Vec<(i32, i32)> {
    let mut origins: std::collections::BTreeSet<_> = cells
        .map(|(x, y)| (x.div_euclid(32) * 32, y.div_euclid(32) * 32))
        .collect();
    let prefix = format!(r"meshes\landscape\lod\{world_id}.");
    for path in vfs.paths(|p| p.starts_with(&prefix) && p.ends_with(".32.nif")) {
        if let Some((x, y)) = path
            .strip_prefix(&prefix)
            .and_then(|p| p.strip_suffix(".32.nif"))
            .and_then(|p| p.split_once('.'))
            .and_then(|(x, y)| Some((x.parse::<i32>().ok()?, y.parse::<i32>().ok()?)))
        {
            if x % 32 == 0
                && y % 32 == 0
                && x.checked_add(32).is_some()
                && y.checked_add(32).is_some()
            {
                origins.insert((x, y));
            }
        }
    }
    origins
        .into_iter()
        .filter(|&(x, y)| vfs.exists(&lod_tile_mesh(world_id, x, y)))
        .collect()
}

/// Check the actual old cells against this overlapping tile's published cut.
/// A fully clipped tile may have no mesh, but a full-detail replacement still counts.
pub fn tile_restored(
    origin: (i32, i32),
    mask: u16,
    tile: (i32, i32),
    drawn: bool,
    cut: &[(i32, i32)],
    full: &std::collections::HashSet<(i32, i32)>,
) -> bool {
    generated_cells(origin, mask)
        .filter(|&(x, y)| (tile.0..tile.0 + 32).contains(&x) && (tile.1..tile.1 + 32).contains(&y))
        .all(|cell| full.contains(&cell) || (drawn && !cut.contains(&cell)))
}

/// Prepared distant-static cell waiting on background worker-pool preparation.
/// Retains completed `Handle`s (`Arc<PreparedModel>` in `nvforever`) while remaining
/// keys finish so cache eviction cannot evict partially prepared cells or force
/// synchronous main-thread reloads.
pub struct WaitingDistantCell<Items, Key, Handle> {
    pub grid: (i32, i32),
    pub band: i32,
    pub items: Items,
    pub pending_keys: Vec<Key>,
    pub reserved: Vec<Handle>,
}

/// Telemetry returned by [`DistantQueue::step`] for diagnostics and deterministic tests.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DistantStepStats {
    pub horizon_rebuilt: bool,
    pub retired_drawn: usize,
    pub cancelled_waiting: usize,
    pub enqueued_freed: usize,
    pub polled_waiting: usize,
    pub committed: usize,
    pub planned: usize,
    pub queued_waiting: usize,
}

/// Generic Oblivion distant-static (VWD) streaming queue shared directly by
/// `nvforever::oblivion_lod::Distant` and headless unit tests.
///
/// Invariants & progress guarantees:
/// - Main-thread time budget (`budget_ms`) starts BEFORE any `centre` or `full` diff work,
///   so diff, polling, committing, and planning overhead all count toward the frame budget.
/// - Incremental `full`-set changes at unchanged `centre` operate strictly on the symmetric
///   delta in `O(|Δfull|)` using direct `drawn_bands`, `waiting_set`, and `pending_set`
///   membership lookups (zero horizon rescans, zero full `drawn_bands` rebuilds, zero
///   per-cell `pending` linear scans).
/// - Waiting cells retain completed asset handles (`reserved`) so cache sweeps cannot evict
///   partially loaded cells. Forward progress on waiting cells is conditional on worker-pool
///   readiness: when all `max_waiting_cells` slots are occupied by unready worker tasks,
///   each frame polls/pins newly ready handles across the bounded waiting queue while
///   pausing new planning (backpressure) until a slot commits or is cancelled.
pub struct DistantQueue<Items, Key, Handle> {
    centre: Option<(i32, i32)>,
    full: std::collections::HashSet<(i32, i32)>,
    pending: std::collections::VecDeque<(i32, i32)>,
    pending_set: std::collections::HashSet<(i32, i32)>,
    waiting: std::collections::VecDeque<WaitingDistantCell<Items, Key, Handle>>,
    waiting_set: std::collections::HashSet<(i32, i32)>,
    drawn_bands: std::collections::HashMap<(i32, i32), i32>,
    max_cells_per_frame: usize,
    max_waiting_cells: usize,
}

impl<Items, Key, Handle> Default for DistantQueue<Items, Key, Handle> {
    fn default() -> Self {
        Self::new(12, 16)
    }
}

/// Host callbacks used by [`DistantQueue::step`] so production (`nvforever::oblivion_lod`)
/// and headless unit tests share one borrow-clean state machine with zero duplicate code.
pub trait DistantHost<Items, Key, Handle> {
    fn horizon_cells(&mut self, centre: (i32, i32), far_radius: f32) -> Vec<(i32, i32)>;
    fn retire_drawn(&mut self, grid: (i32, i32));
    fn plan_cell(&mut self, grid: (i32, i32), band: i32) -> (Items, Vec<Key>);
    fn reserve_models(&mut self, pending_keys: &mut Vec<Key>, reserved: &mut Vec<Handle>) -> bool;
    fn commit_cell(&mut self, grid: (i32, i32), band: i32, items: Items, reserved: Vec<Handle>);
}

impl<Items, Key, Handle> DistantQueue<Items, Key, Handle> {
    pub fn new(max_cells_per_frame: usize, max_waiting_cells: usize) -> Self {
        Self {
            centre: None,
            full: std::collections::HashSet::new(),
            pending: std::collections::VecDeque::new(),
            pending_set: std::collections::HashSet::new(),
            waiting: std::collections::VecDeque::new(),
            waiting_set: std::collections::HashSet::new(),
            drawn_bands: std::collections::HashMap::new(),
            max_cells_per_frame: max_cells_per_frame.max(1),
            max_waiting_cells: max_waiting_cells.max(1),
        }
    }

    pub fn centre(&self) -> Option<(i32, i32)> {
        self.centre
    }

    pub fn drawn_band(&self, g: (i32, i32)) -> Option<i32> {
        self.drawn_bands.get(&g).copied()
    }

    pub fn drawn_len(&self) -> usize {
        self.drawn_bands.len()
    }

    pub fn waiting_len(&self) -> usize {
        self.waiting.len()
    }

    pub fn pending_len(&self) -> usize {
        self.pending_set.len()
    }

    /// Clears all state, drops all waiting cells (releasing every reserved handle), and
    /// returns every previously drawn grid cell so the caller can despawn its entities.
    pub fn clear(&mut self) -> Vec<(i32, i32)> {
        self.centre = None;
        self.full.clear();
        self.pending.clear();
        self.pending_set.clear();
        self.waiting.clear();
        self.waiting_set.clear();
        self.drawn_bands.drain().map(|(g, _)| g).collect()
    }

    pub fn step(
        &mut self,
        centre: (i32, i32),
        far_radius: f32,
        full: &std::collections::HashSet<(i32, i32)>,
        budget_ms: f32,
        host: &mut impl DistantHost<Items, Key, Handle>,
    ) -> DistantStepStats {
        let started = std::time::Instant::now();
        let mut stats = DistantStepStats::default();
        let cell_size = fnv_world::CELL_SIZE;
        let px = (centre.0 as f32 + 0.5) * cell_size;
        let py = (centre.1 as f32 + 0.5) * cell_size;
        let square_dist = |(x, y): (i32, i32)| {
            let x0 = x as f32 * cell_size;
            let y0 = y as f32 * cell_size;
            let dx = (x0 - px).max(px - (x0 + cell_size)).max(0.0);
            let dy = (y0 - py).max(py - (y0 + cell_size)).max(0.0);
            (dx * dx + dy * dy).sqrt()
        };
        let chebyshev = |g: (i32, i32)| (g.0 - centre.0).abs().max((g.1 - centre.1).abs());

        if self.centre != Some(centre) {
            stats.horizon_rebuilt = true;
            self.centre = Some(centre);
            self.full.clone_from(full);
            self.drawn_bands.retain(|&g, _| {
                if full.contains(&g) || square_dist(g) >= far_radius {
                    host.retire_drawn(g);
                    stats.retired_drawn += 1;
                    return false;
                }
                true
            });
            self.waiting.retain(|plan| {
                let keep = !full.contains(&plan.grid)
                    && square_dist(plan.grid) < far_radius
                    && plan.band == distant_band(chebyshev(plan.grid));
                if !keep {
                    self.waiting_set.remove(&plan.grid);
                    stats.cancelled_waiting += 1;
                }
                keep
            });
            self.pending.clear();
            self.pending_set.clear();
            for g in host.horizon_cells(centre, far_radius) {
                if !full.contains(&g)
                    && !self.waiting_set.contains(&g)
                    && self
                        .drawn_bands
                        .get(&g)
                        .is_none_or(|&band| band != distant_band(chebyshev(g)))
                    && self.pending_set.insert(g)
                {
                    self.pending.push_back(g);
                }
            }
        } else if &self.full != full {
            // Strict `O(|Δfull|)` incremental update: consult `drawn_bands`, `waiting_set`,
            // and `pending_set` directly with zero full-horizon or full-drawn scans.
            let mut removed_waiting = false;
            for &g in full {
                if !self.full.contains(&g) {
                    if self.drawn_bands.remove(&g).is_some() {
                        host.retire_drawn(g);
                        stats.retired_drawn += 1;
                    }
                    self.pending_set.remove(&g);
                    if self.waiting_set.remove(&g) {
                        removed_waiting = true;
                    }
                }
            }
            if removed_waiting {
                self.waiting.retain(|plan| {
                    let keep = self.waiting_set.contains(&plan.grid);
                    if !keep {
                        stats.cancelled_waiting += 1;
                    }
                    keep
                });
            }
            let mut freed: Vec<(i32, i32)> = self
                .full
                .iter()
                .copied()
                .filter(|&g| {
                    !full.contains(&g)
                        && square_dist(g) < far_radius
                        && self
                            .drawn_bands
                            .get(&g)
                            .is_none_or(|&band| band != distant_band(chebyshev(g)))
                        && !self.waiting_set.contains(&g)
                        && !self.pending_set.contains(&g)
                })
                .collect();
            freed.sort_by_key(|&g| {
                let dx = i64::from(g.0 - centre.0);
                let dy = i64::from(g.1 - centre.1);
                (dx * dx + dy * dy, g)
            });
            stats.enqueued_freed = freed.len();
            for g in freed.into_iter().rev() {
                if self.pending_set.insert(g) {
                    self.pending.push_front(g);
                }
            }
            // Amortized O(1) compaction so lazy-cancelled `pending` entries never accumulate.
            if self.pending.len() > self.pending_set.len().saturating_mul(2) + 64 {
                self.pending.retain(|g| self.pending_set.contains(g));
            }
            self.full.clone_from(full);
        }

        if self.waiting.is_empty() && self.pending_set.is_empty() {
            return stats;
        }

        let over_budget =
            |done: usize| done > 0 && started.elapsed().as_secs_f32() * 1000.0 >= budget_ms;
        let mut done = 0usize;

        // Step 1: Poll waiting cells, retaining any newly completed handles immediately
        // and committing atomically once every key for a cell is ready.
        let waiting_len = self.waiting.len();
        for _ in 0..waiting_len {
            if done >= self.max_cells_per_frame || over_budget(done) {
                break;
            }
            let Some(mut plan) = self.waiting.pop_front() else {
                break;
            };
            self.waiting_set.remove(&plan.grid);
            if self.full.contains(&plan.grid)
                || plan.band != distant_band(chebyshev(plan.grid))
            {
                stats.cancelled_waiting += 1;
                continue;
            }
            stats.polled_waiting += 1;
            if plan.pending_keys.is_empty()
                || host.reserve_models(&mut plan.pending_keys, &mut plan.reserved)
            {
                self.drawn_bands.insert(plan.grid, plan.band);
                host.commit_cell(plan.grid, plan.band, plan.items, plan.reserved);
                stats.committed += 1;
                done += 1;
            } else {
                self.waiting_set.insert(plan.grid);
                self.waiting.push_back(plan);
            }
        }

        // Step 2: Plan new cells from `self.pending` within the main-thread budget and
        // `max_waiting_cells` backpressure cap.
        while done < self.max_cells_per_frame
            && self.waiting.len() < self.max_waiting_cells
            && !over_budget(done)
        {
            let Some(g) = self.pending.pop_front() else {
                break;
            };
            if !self.pending_set.remove(&g) {
                continue;
            }
            let cell_dist = chebyshev(g);
            let band = distant_band(cell_dist);
            if self.full.contains(&g)
                || self.drawn_bands.get(&g) == Some(&band)
                || self.waiting_set.contains(&g)
            {
                continue;
            }
            let (items, mut pending_keys) = host.plan_cell(g, band);
            let mut reserved = Vec::new();
            stats.planned += 1;
            if pending_keys.is_empty() || host.reserve_models(&mut pending_keys, &mut reserved) {
                self.drawn_bands.insert(g, band);
                host.commit_cell(g, band, items, reserved);
                stats.committed += 1;
            } else {
                self.waiting_set.insert(g);
                self.waiting.push_back(WaitingDistantCell {
                    grid: g,
                    band,
                    items,
                    pending_keys,
                    reserved,
                });
                stats.queued_waiting += 1;
            }
            done += 1;
        }
        stats
    }
}

/// Builds the sorted, deduplicated cut-cell list for a coarse LOD chunk `(level, x, y)`
/// from the full-detail cell set and overlapping generated fine-mesh `(origin, mask)` pairs
/// without cloning the `full` `HashSet`.
pub fn tile_cut_cells(
    chunk: (i32, i32, i32),
    full: &std::collections::HashSet<(i32, i32)>,
    generated_fine: impl IntoIterator<Item = ((i32, i32), u16)>,
) -> Vec<(i32, i32)> {
    let (level, cx, cy) = chunk;
    let in_chunk = |c: (i32, i32)| {
        c.0 >= cx && c.0 < cx + level && c.1 >= cy && c.1 < cy + level
    };
    let mut cut: Vec<(i32, i32)> = full.iter().copied().filter(|&c| in_chunk(c)).collect();
    if level == 32 {
        for (origin, mask) in generated_fine {
            if mask == 0 {
                continue;
            }
            for cell in generated_cells(origin, mask) {
                if in_chunk(cell) {
                    cut.push(cell);
                }
            }
        }
    }
    cut.sort_unstable();
    cut.dedup();
    cut
}
