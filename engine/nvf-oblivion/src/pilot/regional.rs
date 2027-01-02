//! Request-local Hybrid portal selection. Scores only order attempts.
//! Only a validated local walk and an observed XTEL can advance the player.
use super::{PlannedPortalStep, RouteFailure};
use crate::navmesh::{
    portal_locked,
    terrain::{Heights, Reader},
    MAX_RUNTIME_EXTERIOR_RANGE,
};
use fnv_nav::{
    pathgrid::{PortalArc, PortalTopology},
    terrain_corridor::{node, Outcome, Search, STEP},
    NavGraph, PathGrids, PathParams, Place, Space,
};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, HashSet, VecDeque},
    time::{Duration, Instant},
};

type Access<'a> = Option<&'a dyn Fn(&PortalArc) -> bool>;

struct OnActivateScan<'a, 'w> {
    table: &'a fnv_script::FunctionTable,
    world: &'a fnv_sim::World<'w>,
    unit: &'a fnv_script::unit::ScriptUnit,
    door: fnv_sim::FormId,
    unlock_op: Option<u16>,
    moveto_op: Option<u16>,
    get_item_op: Option<u16>,
    unlocks_door: bool,
    missing_key: bool,
}

impl OnActivateScan<'_, '_> {
    fn resolve_ref(&self, r: fnv_script::ir::RefIndex) -> Option<fnv_sim::FormId> {
        match self.unit.slot(r)? {
            fnv_script::unit::RefSlot::Form(f) => Some(fnv_sim::FormId(f)),
            _ => None,
        }
    }

    fn player_has_item(&self, item: fnv_sim::FormId) -> bool {
        self.world
            .peek(fnv_sim::FormId::PLAYER_REF)
            .and_then(|s| s.inventory.as_ref())
            .is_some_and(|inv| inv.count(item) > 0)
    }

    fn block_matches_player(&self, block: &fnv_script::ir::Block) -> bool {
        match block.params.as_deref() {
            None | Some([]) => true,
            Some([fnv_script::ir::Arg::Ref(r), ..]) => {
                self.resolve_ref(*r) == Some(fnv_sim::FormId::PLAYER_REF)
            }
            Some(_) => false,
        }
    }

    fn check_get_item_operand(&mut self, item: Option<fnv_sim::FormId>) {
        match item {
            None => self.missing_key = true,
            Some(form) => match self.world.forms.sig(form) {
                None => self.missing_key = true,
                Some(sig) if sig == *b"KEYM" && !self.player_has_item(form) => {
                    self.missing_key = true;
                }
                Some(_) => {}
            },
        }
    }

    fn inspect_call(&mut self, call: &fnv_script::ir::Call) {
        if Some(call.opcode) == self.unlock_op {
            let targets_door = match call.on {
                None => true,
                Some(r) => self.resolve_ref(r) == Some(self.door),
            };
            if targets_door {
                self.unlocks_door = true;
            }
        }
        if Some(call.opcode) == self.moveto_op
            && call.on.and_then(|r| self.resolve_ref(r)) == Some(fnv_sim::FormId::PLAYER_REF)
        {
            self.unlocks_door = true;
        }
        if Some(call.opcode) == self.get_item_op {
            let operand = match call.args.first() {
                Some(fnv_script::ir::Arg::Ref(r)) => self.resolve_ref(*r),
                _ => None,
            };
            self.check_get_item_operand(operand);
        }
    }

    fn inspect_xcall(&mut self, call: &fnv_script::ir::XCall) {
        let opcode = match &call.func {
            fnv_script::ir::FuncId::Opcode(op) => Some(*op),
            fnv_script::ir::FuncId::Name(name) => self.table.by_name(name),
        };
        let Some(opcode) = opcode else {
            return;
        };
        if Some(opcode) == self.unlock_op {
            let targets_door = match call.on.as_deref() {
                None => true,
                Some(fnv_script::ir::XExpr::Ref { r }) => self.resolve_ref(*r) == Some(self.door),
                Some(_) => false,
            };
            if targets_door {
                self.unlocks_door = true;
            }
        }
        if Some(opcode) == self.moveto_op
            && matches!(
                call.on.as_deref(),
                Some(fnv_script::ir::XExpr::Ref { r })
                    if self.resolve_ref(*r) == Some(fnv_sim::FormId::PLAYER_REF)
            )
        {
            self.unlocks_door = true;
        }
        if Some(opcode) == self.get_item_op {
            let operand = match call.args.first() {
                Some(fnv_script::ir::XExpr::Ref { r }) => self.resolve_ref(*r),
                _ => None,
            };
            self.check_get_item_operand(operand);
        }
    }

    fn inspect_xexpr(&mut self, root: &fnv_script::ir::XExpr) {
        use fnv_script::ir::XExpr;
        let mut stack = vec![root];
        while let Some(expr) = stack.pop() {
            match expr {
                XExpr::Call { call } => {
                    self.inspect_xcall(call);
                    if let Some(on) = call.on.as_deref() {
                        stack.push(on);
                    }
                    for arg in &call.args {
                        stack.push(arg);
                    }
                }
                XExpr::Unary { e, .. } => stack.push(e),
                XExpr::Binary { l, r, .. } => {
                    stack.push(l);
                    stack.push(r);
                }
                XExpr::Member { l, .. } => stack.push(l),
                XExpr::Assign { target, value, .. } => {
                    stack.push(target);
                    stack.push(value);
                }
                XExpr::Num { .. }
                | XExpr::Str { .. }
                | XExpr::Var { .. }
                | XExpr::Ref { .. }
                | XExpr::Enum { .. }
                | XExpr::Axis { .. }
                | XExpr::Lambda { .. } => {}
            }
        }
    }

    fn inspect_expr(&mut self, expr: &fnv_script::ir::Expr) {
        for token in &expr.0 {
            match token {
                fnv_script::ir::Token::Call { call } => self.inspect_call(call),
                fnv_script::ir::Token::X { e } => self.inspect_xexpr(e),
                _ => {}
            }
        }
    }

    fn walk_stmts(&mut self, stmts: &[fnv_script::ir::Stmt]) {
        use fnv_script::ir::Stmt;
        for stmt in stmts {
            match stmt {
                Stmt::Set { expr, .. } => self.inspect_expr(expr),
                Stmt::If { arms, otherwise } => {
                    for arm in arms {
                        self.inspect_expr(&arm.cond);
                        self.walk_stmts(&arm.body);
                    }
                    if let Some(body) = otherwise {
                        self.walk_stmts(body);
                    }
                }
                Stmt::Call { call } => self.inspect_call(call),
                Stmt::Unmatched { cond: Some(c), .. } => self.inspect_expr(c),
                Stmt::Let { expr } | Stmt::Eval { expr } | Stmt::GoToExpr { expr } => {
                    self.inspect_xexpr(expr);
                }
                Stmt::While { cond, body } => {
                    self.inspect_xexpr(cond);
                    self.walk_stmts(body);
                }
                Stmt::ForEach { head, body } => {
                    self.inspect_xexpr(&head.var);
                    self.inspect_xexpr(&head.source);
                    self.walk_stmts(body);
                }
                Stmt::Return
                | Stmt::Unmatched { cond: None, .. }
                | Stmt::Label { .. }
                | Stmt::GoTo { .. }
                | Stmt::Break
                | Stmt::Continue
                | Stmt::Raw { .. } => {}
            }
        }
    }
}

/// Returns `true` when an Oblivion `DOOR` reference has an enabled `OnActivate`
/// block (eligible for the player) that unlocks THIS door (`Unlock` with implicit
/// self receiver or explicit receiver resolving to `id`) or moves the player
/// (`MoveTo` with receiver resolving to `FormId::PLAYER_REF`), without any
/// `GetItemCount` check in `OnActivate` requiring an uncarried `KEYM` or an
/// unresolved item operand.
///
/// Inspects the decoded `ON_ACTIVATE` IR directly so unrelated command receivers
/// cannot admit `id` and unrelated `KEYM` references outside `GetItemCount`
/// operands cannot falsely reject `id` [design].
pub fn script_may_unlock_on_activate(
    g: &fnv_game::Game<'_>,
    world: &fnv_sim::World<'_>,
    id: fnv_sim::FormId,
) -> bool {
    if !g.is_oblivion() {
        return false;
    }
    let Some(placed) = world.placed.get(id) else {
        return false;
    };
    if world.forms.sig(placed.base) != Some(*b"DOOR") {
        return false;
    }
    let Some(script) = g.ref_script(id) else {
        return false;
    };
    let Some(unit) = g.data.enabled_script(script) else {
        return false;
    };
    if !unit.has_block(fnv_game::game::event::ON_ACTIVATE) {
        return false;
    }
    let mut scan = OnActivateScan {
        table: &g.data.table,
        world,
        unit: &unit.unit,
        door: id,
        unlock_op: g.data.table.by_name("Unlock"),
        moveto_op: g.data.table.by_name("MoveTo"),
        get_item_op: g.data.table.by_name("GetItemCount"),
        unlocks_door: false,
        missing_key: false,
    };
    for block in &unit.program.blocks {
        if block.event == fnv_game::game::event::ON_ACTIVATE && scan.block_matches_player(block) {
            scan.walk_stmts(&block.body);
        }
    }
    scan.unlocks_door && !scan.missing_key
}

const INSPECTIONS: usize = 16_384;
const LABELS: usize = 4096;
const RELAX: usize = 8192;
const REFINES: usize = 64;
const SHORTLIST: usize = 4;

#[derive(Default)]
pub(crate) struct Regional {
    pub(crate) secondary: Vec<u32>,
    state: Option<Box<Request>>,
}

#[derive(PartialEq)]
pub(super) struct Policy {
    epoch: u64,
    generation: u64,
    serial: u64,
    keys: Vec<u32>,
    owned: Vec<u32>,
    refused: Vec<u32>,
    secondary: Vec<u32>,
    disabled: Vec<u32>,
    locks: Vec<(u32, u8, Option<u32>)>,
    doors: bool,
    open_locked: bool,
    water: bool,
    max_expanded: usize,
    open: Vec<u32>,
    profile: [u32; 2],
}

fn sorted(mut ids: Vec<u32>) -> Vec<u32> {
    ids.sort_unstable();
    ids.dedup();
    ids
}

impl Policy {
    pub(super) fn new(
        grid: &PathGrids,
        nav: &NavGraph,
        p: &PathParams,
        serial: u64,
        secondary: &[u32],
        body: fnv_phys::CharacterParams,
    ) -> Self {
        let mut locks: Vec<_> = nav
            .door_locks
            .iter()
            .map(|(&id, l)| (id, l.level, l.key))
            .collect();
        locks.sort_unstable();
        Self {
            epoch: grid.portal_topology().epoch,
            generation: grid.toggle_generation(),
            serial,
            locks,
            disabled: sorted(nav.disabled_doors.iter().copied().collect()),
            keys: sorted(p.keys.clone()),
            owned: sorted(p.owned_doors.clone()),
            refused: sorted(p.refused_doors.clone()),
            secondary: sorted(secondary.to_vec()),
            doors: p.doors && p.opens_doors,
            open_locked: p.open_locked,
            water: p.water,
            max_expanded: p.max_expanded,
            open: sorted(p.open_doors.clone()),
            profile: [body.max_slope_deg.to_bits(), body.swim_depth.to_bits()],
        }
    }
}

// Number of locks, preference exceptions and hops. An arrival is not
// interchangeable with another entrance into the same space.
type Rank = (usize, usize, usize);
fn add(a: Rank, b: Rank) -> Rank {
    (a.0 + b.0, a.1 + b.1, a.2 + b.2)
}

struct Label {
    at: Place,
    via: Option<usize>,
    first: Option<usize>,
    parent: Option<usize>,
    cost: u64,
    rank: Rank,
}
struct Candidate {
    edges: Vec<usize>,
    rank: Rank,
    rough: u64,
    price: u64,
}
#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct LegKey(Space, [u32; 3], [u32; 3]);

type Priority = Reverse<(usize, usize, usize, u64, usize)>;
struct Request {
    policy: Policy,
    start: Place,
    goal: Place,
    reverse: HashMap<Space, Rank>,
    back: BinaryHeap<Reverse<(Rank, Space)>>,
    scanning: Option<(Space, Rank, usize)>,
    structural: bool,
    forward: BinaryHeap<Priority>,
    labels: Vec<Label>,
    seen: HashSet<(Option<usize>, Option<usize>, usize)>,
    expanding: Option<(usize, usize)>,
    choices: Vec<Candidate>,
    reserve: Vec<Candidate>,
    inspected: usize,
    relaxed: usize,
    refined: usize,
    costs: VecDeque<(LegKey, u64)>,
    heights: Heights,
    land: Option<Search>,
    slice_count: usize,
    pricing: Option<(usize, usize)>,
    selected: bool,
    rejected: HashSet<usize>,
}

fn limited(budget: usize) -> RouteFailure {
    RouteFailure::SearchLimited {
        expanded: budget,
        budget,
    }
}
fn estimate(a: Place, b: Place) -> u64 {
    // Only compare coordinates in the same space. Slant distance is a
    // ranking hint, not an admissible bound across a transfer.
    debug_assert_eq!(a.space, b.space);
    (super::separation(a, b) * 16.) as u64
}
fn landing(arc: &PortalArc) -> Place {
    Place {
        space: arc.destination,
        pos: arc.door.arrival,
    }
}

impl Request {
    fn new(policy: Policy, start: Place, goal: Place) -> Self {
        Self {
            policy,
            start,
            goal,
            reverse: HashMap::from([(goal.space, (0, 0, 0))]),
            back: BinaryHeap::from([Reverse(((0, 0, 0), goal.space))]),
            scanning: None,
            structural: false,
            forward: Default::default(),
            labels: vec![],
            seen: Default::default(),
            expanding: None,
            choices: vec![],
            reserve: vec![],
            inspected: 0,
            relaxed: 0,
            refined: 0,
            costs: Default::default(),
            heights: Default::default(),
            land: None,
            slice_count: 0,
            pricing: None,
            selected: false,
            rejected: Default::default(),
        }
    }

    fn rank(
        &self,
        a: &PortalArc,
        p: &PathParams,
        nav: &NavGraph,
        access: Access<'_>,
    ) -> Option<Rank> {
        if self.structural {
            return Some((0, 0, 1));
        }
        if let Some(allow) = access {
            return allow(a).then_some((0, 0, 1));
        }
        a.allowed(p, nav).then(|| {
            (
                usize::from(portal_locked(nav, p, a.door)),
                usize::from(self.policy.secondary.binary_search(&a.door.door).is_ok()),
                1,
            )
        })
    }

    // The strict pass admits a lock only as a diagnostic cost. A second,
    // structural-only pass is needed solely when no policy route exists.
    fn reverse_step(
        &mut self,
        t: &PortalTopology,
        p: &PathParams,
        nav: &NavGraph,
        access: Access<'_>,
    ) -> Result<(), RouteFailure> {
        let Some((s, rank, i)) = self.scanning.take() else {
            if let Some(Reverse((r, v))) = self.back.pop() {
                if self.reverse[&v] == r {
                    self.scanning = Some((v, r, 0));
                }
            } else if let Some(&r) = self.reverse.get(&self.start.space) {
                if self.structural {
                    return Err(RouteFailure::blocked("portal policy cut", &[]));
                }
                self.labels.push(Label {
                    at: self.start,
                    via: None,
                    parent: None,
                    first: None,
                    cost: 0,
                    rank: (0, 0, 0),
                });
                self.forward.push(Reverse((r.0, r.1, r.2, 0, 0)));
            } else if !self.structural {
                self.structural = true;
                self.reverse.insert(self.goal.space, (0, 0, 0));
                self.reverse.retain(|&s, _| s == self.goal.space);
                self.back.push(Reverse(((0, 0, 0), self.goal.space)));
            } else {
                return Err(RouteFailure::NoTransition {
                    from: self.start.space,
                    to: self.goal.space,
                });
            }
            return Ok(());
        };
        let Some(&id) = t.incoming(s).get(i) else {
            return Ok(());
        };
        self.scanning = Some((s, rank, i + 1));
        self.inspected += 1;
        let a = &t.arcs[id];
        if let Some(step) = self.rank(a, p, nav, access) {
            let cost = add(rank, step);
            if self.reverse.get(&a.source.space).is_none_or(|&r| cost < r) {
                if self.reverse.len() >= LABELS && !self.reverse.contains_key(&a.source.space) {
                    return Err(limited(LABELS));
                }
                self.reverse.insert(a.source.space, cost);
                self.back.push(Reverse((cost, a.source.space)));
            }
        }
        Ok(())
    }

    fn dominated_by_choices(&self, t: &PortalTopology, r: Rank) -> bool {
        let Some(best) = self.choices.first().map(|c| c.rank) else {
            return false;
        };
        (r.0, r.1) > (best.0, best.1)
            || ((r.0, r.1) == (best.0, best.1)
                && t.arcs.len() > 64
                && (self.choices.len() == SHORTLIST || r.2 > best.2 + 1))
    }

    fn forward_step(
        &mut self,
        t: &PortalTopology,
        p: &PathParams,
        nav: &NavGraph,
        access: Access<'_>,
    ) -> Result<(), RouteFailure> {
        let Some((k, i)) = self.expanding.take() else {
            let next = self
                .forward
                .peek()
                .map(|Reverse((a, b, c, _, _))| (*a, *b, *c));
            if !self.choices.is_empty() && next.is_none_or(|r| self.dominated_by_choices(t, r)) {
                self.pricing = Some((0, 0));
                return Ok(());
            }
            let Some(Reverse((_, _, _, _, id))) = self.forward.pop() else {
                return Err(RouteFailure::blocked("no remaining portal approach", &[]));
            };
            self.expanding = Some((id, 0));
            return Ok(());
        };
        let current = &self.labels[k];
        let Some(&id) = t.outgoing(current.at.space).get(i) else {
            return Ok(());
        };
        self.expanding = Some((k, i + 1));
        self.inspected += 1;
        let arc = &t.arcs[id];
        let Some(&tail) = self.reverse.get(&arc.destination) else {
            return Ok(());
        };
        let Some(step) = self.rank(arc, p, nav, access) else {
            return Ok(());
        };
        // Bound cycles by directed arrivals, not by worldspace. Distinct
        // landing layers must remain separate even at identical XY.
        if current.via.is_some_and(|v| {
            t.arcs[v].door.to_door == arc.door.door
                && t.arcs[v].source.space == arc.destination
                && t.arcs[v].source.pos == arc.door.arrival
        }) || !self.seen.insert((current.first, current.via, id))
        {
            return Ok(());
        }
        self.relaxed += 1;
        let rank = add(current.rank, step);
        let first = current.first.unwrap_or(id);
        let cost = current
            .cost
            .saturating_add(estimate(current.at, arc.source));
        let at = landing(arc);
        if at.space == self.goal.space {
            let rough = cost.saturating_add(estimate(at, self.goal));
            let mut edges = vec![id];
            let mut cursor = Some(k);
            while let Some(idx) = cursor {
                let label = &self.labels[idx];
                if let Some(via) = label.via {
                    edges.push(via);
                }
                cursor = label.parent;
            }
            edges.reverse();
            // Only the next crossing is executed. Price one suffix per
            // competing first exit and retain alternatives for a local veto.
            if let Some(at) = self.choices.iter().position(|c| c.edges[0] == first) {
                let old = &self.choices[at];
                if (old.rank.0, old.rank.1, old.rough) <= (rank.0, rank.1, rough) {
                    return Ok(());
                }
                self.choices.remove(at);
            }
            self.choices.push(Candidate {
                rank,
                rough,
                edges,
                price: 0,
            });
            self.choices
                .sort_by_key(|c| (c.rank.0, c.rank.1, c.rough, c.rank.2));
            if self.choices.len() > SHORTLIST {
                self.reserve.push(self.choices.pop().unwrap());
                self.reserve.sort_by_key(|a| (a.rank.0, a.rank.1, a.rough));
                self.reserve.truncate(REFINES);
            }
        } else {
            let r = add(rank, tail);
            // Only `(best.0, best.1)` is monotonically non-increasing as new
            // choices arrive (`choices` sorts by `(locks, secondary, rough, hops)`).
            // Keep hop-count (`best.2 + 1`) and `SHORTLIST` cutoffs at pop time
            // (`dominated_by_choices`) so a cheaper-rough choice with more hops
            // widening `best.2 + 1` never loses previously enqueued continuations.
            if self
                .choices
                .first()
                .is_some_and(|best| (r.0, r.1) > (best.rank.0, best.rank.1))
            {
                return Ok(());
            }
            // Lossless dead-end pruning: if no outgoing arc from this non-goal
            // space can legally continue (every exit is an immediate U-turn,
            // lacks reverse reachability, fails access/policy rank, or was
            // already seen for this `(first, via)`), skip pushing a label.
            let can_continue = t.outgoing(at.space).iter().any(|&out_id| {
                let out_arc = &t.arcs[out_id];
                let u_turn = arc.door.to_door == out_arc.door.door
                    && arc.source.space == out_arc.destination
                    && arc.source.pos == out_arc.door.arrival;
                !u_turn
                    && self.reverse.contains_key(&out_arc.destination)
                    && !self.seen.contains(&(Some(first), Some(id), out_id))
                    && self.rank(out_arc, p, nav, access).is_some()
            });
            if !can_continue {
                return Ok(());
            }
            let idx = self.labels.len();
            if idx >= LABELS {
                if self.choices.is_empty()
                    || self.choices[0].rank.0 > self.reverse[&self.start.space].0
                {
                    return Err(limited(LABELS));
                }
                self.pricing = Some((0, 0));
                return Ok(());
            }
            self.labels.push(Label {
                at,
                via: Some(id),
                first: Some(first),
                parent: Some(k),
                cost,
                rank,
            });
            self.forward.push(Reverse((r.0, r.1, r.2, cost, idx)));
        }
        Ok(())
    }

    // Prices are directed and request local. Never use them as permission
    // or as an admissible lower bound across a teleport.
    fn price_step(
        &mut self,
        t: &PortalTopology,
        grid: &PathGrids,
        nav: &NavGraph,
        p: &PathParams,
        data: Option<&Reader<'_>>,
        body: fnv_phys::CharacterParams,
    ) -> Result<(), RouteFailure> {
        let (c, i) = self.pricing.unwrap();
        if c == self.choices.len() {
            self.choices
                .sort_by_key(|a| (a.rank.0, a.rank.1, a.price, a.rank.2, a.edges[0]));
            self.selected = true;
            return Ok(());
        }
        let chain = &self.choices[c].edges;
        let from = if i == 0 {
            self.start
        } else {
            landing(&t.arcs[chain[i - 1]])
        };
        let to = chain.get(i).map_or(self.goal, |&id| t.arcs[id].source);
        let key = LegKey(
            from.space,
            from.pos.map(f32::to_bits),
            to.pos.map(f32::to_bits),
        );
        let raw = estimate(from, to);
        let cost = if let Some(index) = self.costs.iter().position(|e| e.0 == key) {
            self.costs.remove(index).unwrap().1
        } else {
            if self.land.is_none() {
                if self.refined >= REFINES {
                    return Err(limited(REFINES));
                }
                self.refined += 1;
            }
            let mut value = raw;
            if let (Space::World(world), Some(reader), true) = (
                from.space,
                data,
                self.slice_count < 256
                    && super::distance(from.pos, to.pos) > MAX_RUNTIME_EXTERIOR_RANGE,
            ) {
                let search = self.land.get_or_insert_with(|| {
                    Search::new(node(from.pos), node(to.pos), body.max_slope_deg, &[])
                });
                let mut budget = 2;
                self.slice_count += 1;
                match search.advance(256, |n| {
                    self.heights
                        .sample(reader, world, n, body.swim_depth, p.water, &mut budget)
                }) {
                    Outcome::Pending if self.slice_count < 256 => return Ok(()),
                    Outcome::Found(path) => {
                        let length: f32 = path
                            .windows(2)
                            .map(|w| {
                                let a = w[0];
                                let b = w[1];
                                let flat =
                                    ((a[0] - b[0]) as f32).hypot((a[1] - b[1]) as f32) * STEP;
                                let dz =
                                    search.surface(a).z().unwrap() - search.surface(b).z().unwrap();
                                flat.hypot(dz)
                            })
                            .sum();
                        value = raw.max((length * 16.) as u64);
                    }
                    _ => value = raw.saturating_add(4096),
                }
                self.land = None;
            } else if raw > 16 && grid.has_space_pgrd(from.space) {
                let separated = match (grid.regional_hint(from), grid.regional_hint(to)) {
                    (Some((a, x)), Some((b, y))) => {
                        a != b || matches!((x,y),(Some(l),Some(r)) if l<r)
                    }
                    _ => false,
                };
                if separated || !grid.same_subspace_places(from, to) {
                    value = raw.saturating_add(32768);
                } else {
                    let local = PathParams {
                        doors: false,
                        opens_doors: false,
                        max_expanded: p.max_expanded.min(256),
                        ..p.clone()
                    };
                    match grid.route(from, to, &local, nav) {
                        Ok(path) => value = raw.max((path.length * 16.) as u64),
                        Err(_) => value = raw.saturating_add(4096),
                    }
                }
            }
            value
        };
        if self.costs.len() >= 512 {
            self.costs.pop_front();
        }
        self.costs.push_back((key, cost));
        let last = i == chain.len();
        self.choices[c].price = self.choices[c].price.saturating_add(cost);
        self.pricing = Some(if last { (c + 1, 0) } else { (c, i + 1) });
        Ok(())
    }
}

impl Regional {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn select(
        &mut self,
        grid: &PathGrids,
        nav: &NavGraph,
        from: Place,
        goal: Place,
        p: &PathParams,
        data: Option<&Reader<'_>>,
        body: fnv_phys::CharacterParams,
        serial: u64,
    ) -> Result<Vec<PlannedPortalStep>, RouteFailure> {
        self.select_for(grid, nav, from, goal, p, data, body, serial, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn select_for(
        &mut self,
        grid: &PathGrids,
        nav: &NavGraph,
        from: Place,
        goal: Place,
        p: &PathParams,
        data: Option<&Reader<'_>>,
        body: fnv_phys::CharacterParams,
        serial: u64,
        access: Access<'_>,
    ) -> Result<Vec<PlannedPortalStep>, RouteFailure> {
        let t = grid.portal_topology();
        let policy = Policy::new(grid, nav, p, serial, &self.secondary, body);
        if self
            .state
            .as_ref()
            .is_none_or(|r| r.policy != policy || r.goal != goal || r.start.space != from.space)
        {
            self.state = Some(Box::new(Request::new(policy, from, goal)));
        }
        let req = self.state.as_mut().unwrap();
        let mut permitted = p.clone();
        permitted.open_locked = true;
        permitted.through_disabled = false;
        let deadline =
            Instant::now() + Duration::from_micros(if access.is_some() { 500 } else { 2000 });
        let (work_cap, pop_cap) = if access.is_some() { (32, 8) } else { (128, 32) };
        let mut pops = 0;
        let mut work = 0;
        while !req.selected {
            if work >= work_cap || pops >= pop_cap || (work > 0 && Instant::now() >= deadline) {
                return Err(RouteFailure::Pending("regional search"));
            }
            if req.inspected >= INSPECTIONS {
                return Err(limited(INSPECTIONS));
            }
            if req.relaxed >= RELAX {
                return Err(limited(RELAX));
            }
            work += 1;
            if req.labels.is_empty() {
                pops += usize::from(req.scanning.is_none());
                req.reverse_step(t, &permitted, nav, access)?;
            } else if req.pricing.is_none() {
                pops += usize::from(req.expanding.is_none());
                req.forward_step(t, &permitted, nav, access)?;
            } else {
                req.price_step(t, grid, nav, p, data, body)?;
                if !req.selected {
                    return Err(RouteFailure::Pending("regional price"));
                }
            }
        }
        let Some(c) = req
            .choices
            .iter()
            .find(|c| !req.rejected.contains(&c.edges[0]))
        else {
            return Err(RouteFailure::blocked("regional approaches exhausted", &[]));
        };
        if c.rank.0 > 0 && !p.open_locked {
            return Err(RouteFailure::blocked("locked portal chain", &[]));
        }
        Ok(c.edges
            .iter()
            .map(|&i| {
                let a = t.arcs[i];
                PlannedPortalStep {
                    from_space: a.source.space,
                    to_space: a.destination,
                    door: a.door,
                }
            })
            .collect())
    }

    pub(crate) fn reject(&mut self, door: u32, grid: &PathGrids) -> bool {
        let Some(req) = self.state.as_mut() else {
            return false;
        };
        let t = grid.portal_topology();
        if req.policy.epoch != t.epoch {
            return false;
        }
        for choice in &req.choices {
            if t.arcs[choice.edges[0]].door.door == door {
                req.rejected.insert(choice.edges[0]);
            }
        }
        if req
            .choices
            .iter()
            .any(|c| !req.rejected.contains(&c.edges[0]))
        {
            return true;
        }
        req.reserve.retain(|c| !req.rejected.contains(&c.edges[0]));
        if req.reserve.is_empty() {
            // Keep the final typed local failure observable to the
            // forced diagnostic pass, without inventing a door refusal.
            req.rejected.retain(|&i| t.arcs[i].door.door != door);
            return false;
        }
        req.choices = req
            .reserve
            .drain(..req.reserve.len().min(SHORTLIST))
            .collect();
        req.pricing = Some((0, 0));
        req.selected = false;
        true
    }
}
