//! Scene evidence comes from mesh visibility and loaded references, never from
//! the requested destination. Visibility is a CPU observation, not pixel proof.
use super::*;
use nvf_play::{
    player::Player,
    script::{Capture, ScriptState},
    sim::SimState,
    RefVisual,
};
use std::collections::BTreeSet;

#[derive(Resource)]
struct Materials {
    scene: Box<SceneReader>,
    pending: Box<dyn Fn(&World) -> usize + Send + Sync>,
    water: fn(&mut World) -> usize,
    trees: fn(&mut World) -> usize,
    grass: fn(&mut World) -> usize,
}

pub(super) fn terrain_pending(world: &World) -> usize {
    world
        .get_resource::<Materials>()
        .map_or(0, |m| (m.pending)(world))
}

fn seen<M: Material>(world: &mut World) -> usize {
    world
        .query_filtered::<&ViewVisibility, (With<Mesh3d>, With<MeshMaterial3d<M>>)>()
        .iter(world)
        .filter(|v| v.get())
        .count()
}

type SceneReader = dyn Fn(&mut World, &mut Map<String, Value>) + Send + Sync;
pub fn install_materials<
    W: Material,
    T: Material,
    G: Material,
    I: Material,
    S: Component,
    M: Component,
    A: Material,
    L: Resource,
    P: Resource,
    F: Message,
>(
    app: &mut App,
    layers: fn(&A) -> u32,
    lod: fn(&L) -> (usize, usize),
    drops: fn(&P) -> usize,
) {
    if std::env::var_os("NVF_PLAY_TEST_FUNCTIONS").is_some() && nvf_assets::data::oblivion_game() {
        app.add_systems(Last, footfalls::<F>)
            .insert_resource(Materials {
                scene: Box::new(move |world, out| {
                    if let Some(l) = world.get_resource::<L>() {
                        let (chunks, pending) = lod(l);
                        out.insert("lod_chunks".into(), json!(chunks));
                        out.insert("pending".into(), json!(pending));
                    }
                    if let Some(p) = world.get_resource::<P>() {
                        let count = drops(p);
                        out.insert("precipitation".into(), json!(count));
                        out.insert("rain_draws".into(), json!(count));
                    }
                    let mut q = world.query_filtered::<&ViewVisibility, With<M>>();
                    out.insert("moons".into(), json!(q.iter(world).count()));
                    out.insert(
                        "visible".into(),
                        json!(q.iter(world).filter(|v| v.get()).count()),
                    );
                    out.insert(
                        "sky".into(),
                        json!(world
                            .query_filtered::<&ViewVisibility, With<S>>()
                            .iter(world)
                            .any(|v| v.get())),
                    );
                    let mut terrain = world.query::<(&ViewVisibility, &MeshMaterial3d<A>)>();
                    if let Some(mats) = world.get_resource::<Assets<A>>() {
                        let max = terrain
                            .iter(world)
                            .filter(|(v, _)| v.get())
                            .filter_map(|(_, m)| mats.get(&m.0))
                            .map(layers)
                            .max();
                        if let Some(n) = max {
                            out.insert("splat_layers".into(), json!(n));
                        }
                    }
                }),
                pending: Box::new(move |world| world.get_resource::<L>().map_or(0, |l| lod(l).1)),
                water: seen::<W>,
                trees: seen::<T>,
                grass: |w| seen::<G>(w) + seen::<I>(w),
            });
    }
}

/// Generically discovers an interior cell EDID containing a living `ACHR` offering
/// the requested TES4 service capability `mask` (`TRAINING`, `RECHARGE`, etc.).
fn find_service_cell_edid(world: &World, mask: u32) -> Option<String> {
    let sim = world.get_resource::<SimState>()?;
    let pw = world.get_resource::<nvf_play::PlayWorld>()?;
    let rt = world.get_resource::<ScriptState>()?.rt.as_ref()?;
    let mut cell_ids: Vec<FormId> = sim.refs.by_cell.keys().copied().collect();
    cell_ids.sort_unstable();
    for cid in cell_ids {
        let Some(cell) = pw.0.index.cells.get(&cid.0) else { continue };
        let Some(edid) = cell.edid.as_deref().filter(|e| !e.is_empty()) else {
            continue;
        };
        if sim.refs.world_of(cid).is_some() {
            continue;
        }
        let has_provider = sim
            .refs
            .by_cell
            .get(&cid)
            .into_iter()
            .flatten()
            .any(|&rid| {
                sim.refs.get(rid).is_some_and(|r| r.sig == *b"ACHR")
                    && sim.world.is_enabled(rid).unwrap_or(true)
                    && !rt.game.is_dead(rid)
                    && (rt.game.services(rid) & mask) != 0
            });
        if has_provider {
            return Some(edid.to_string());
        }
    }
    None
}

/// Generically discovers an exterior cell EDID in `LoadOrder` containing a `DOOR`
/// reference whose base record carries `DOOR_FNAM_OBLIVION_GATE`.
fn find_oblivion_gate_cell_edid(world: &World) -> Option<String> {
    let sim = world.get_resource::<SimState>()?;
    let pw = world.get_resource::<nvf_play::PlayWorld>()?;
    let lo = pw.0.lo;
    let is_gate_base = |base: FormId| -> bool {
        let Some(def) = lo.index.get(&base.0).and_then(|v| v.last()) else {
            return false;
        };
        let rec = lo.records[def.plugin as usize][def.ordinal as usize];
        if &rec.header.sig != b"DOOR" {
            return false;
        }
        let mut is_gate = false;
        let _ = rec.visit_subrecords(|sig, data| {
            if sig == b"FNAM"
                && data
                    .first()
                    .is_some_and(|&f| (f & fnv_game::oblivion_gates::DOOR_FNAM_OBLIVION_GATE) != 0)
            {
                is_gate = true;
            }
        });
        is_gate
    };
    let mut cell_ids: Vec<FormId> = sim.refs.by_cell.keys().copied().collect();
    cell_ids.sort_unstable();
    for cid in cell_ids {
        if sim.refs.world_of(cid).is_none() {
            continue;
        }
        let Some(edid) = pw
            .0
            .index
            .cells
            .get(&cid.0)
            .and_then(|c| c.edid.as_deref())
            .filter(|e| !e.is_empty())
        else {
            continue;
        };
        let has_gate = sim
            .refs
            .by_cell
            .get(&cid)
            .into_iter()
            .flatten()
            .any(|&rid| {
                sim.refs.get(rid).is_some_and(|r| {
                    sim.world.is_enabled(rid).unwrap_or(true) && is_gate_base(r.base)
                })
            });
        if has_gate {
            return Some(edid.to_string());
        }
    }
    None
}

/// Generically discovers an interior cell EDID containing an enabled, unlocked,
/// non-teleport swing `DOOR` reference (for paired `closed -> opened -> door_collision`
/// physics checks). Prefers `ImperialDungeon01` when it contains a qualifying door.
fn find_unlocked_swing_door_cell_edid(world: &World) -> Option<String> {
    let sim = world.get_resource::<SimState>()?;
    let pw = world.get_resource::<nvf_play::PlayWorld>()?;
    let mut fallback: Option<String> = None;
    let mut cell_ids: Vec<FormId> = sim.refs.by_cell.keys().copied().collect();
    cell_ids.sort_unstable();
    for cid in cell_ids {
        if sim.refs.world_of(cid).is_some() {
            continue;
        }
        let Some(edid) = pw
            .0
            .index
            .cells
            .get(&cid.0)
            .and_then(|c| c.edid.as_deref())
            .filter(|e| !e.is_empty())
        else {
            continue;
        };
        let has_unlocked_swing_door = sim
            .refs
            .by_cell
            .get(&cid)
            .into_iter()
            .flatten()
            .any(|&rid| {
                sim.refs.get(rid).is_some_and(|r| {
                    sim.forms.sig(r.base) == Some(*b"DOOR")
                        && r.teleport.is_none()
                        && r.lock.is_none()
                        && sim.world.is_enabled(rid).unwrap_or(true)
                        && !sim.world.lock_of(rid).is_some_and(|l| l.locked)
                })
            });
        if has_unlocked_swing_door {
            if edid.eq_ignore_ascii_case("ImperialDungeon01") {
                return Some(edid.to_string());
            }
            if fallback.is_none() {
                fallback = Some(edid.to_string());
            }
        }
    }
    fallback
}

pub(super) fn prepare(world: &mut World, id: &str) {
    use crate::oblivion_test_aid::dispatch_capture;
    let dynamic_cell = match id {
        "train" => find_service_cell_edid(world, fnv_game::services::TRAINING)
            .or_else(|| Some("ChorrolMagesGuild".to_string())),
        "recharge" => find_service_cell_edid(world, fnv_game::services::RECHARGE)
            .or_else(|| Some("ChorrolMagesGuild".to_string())),
        "gate" => find_oblivion_gate_cell_edid(world)
            .or_else(|| Some("KvatchExterior01".to_string())),
        "closed" => find_unlocked_swing_door_cell_edid(world)
            .or_else(|| Some("WeynonPrioryHouse".to_string())),
        _ => None,
    };
    if let Some(cell) = dynamic_cell {
        super::close_all_menus(world);
        dispatch_capture(world, Capture::Console(format!("coc {cell}")));
        return;
    }
    let cell = match id {
        "population_ICMarketDistrict" | "theft" => Some("ICMarketDistrict03"),
        "plaza" => Some("ICMarketDistrict02"),
        "water" => Some("ICMarketDistrict04"),
        "population_WeynonPrioryHouse"
        | "wait"
        | "sleep"
        | "greeting"
        | "detected"
        | "repair"
        | "repair_enchanted"
        | "repair_expert"
        | "lock" => Some("WeynonPrioryHouse"),
        "portrait" | "bribe" | "daily" => Some("ICMarketDistrictTheMerchantsInn"),
        "buy" | "sell" => Some("ICMarketDistrictSlashNSmash"),
        "alchemy" | "ingredient_scroll" => Some("ICMarketDistrictTheGildedCarafe"),
        "enchant" | "spellmake" | "effect_scroll" => Some("ICMarketDistrictMysticEmporium"),
        "population_WeynonPrioryExterior"
        | "population_Tamriel"
        | "terrain"
        | "night"
        | "rain"
        | "audio"
        | "travel" => Some("WeynonPrioryExterior"),
        "fire" => Some("ImperialDungeon01"),
        "door_collision" => {
            // Preserve the live paired-door cell when already loaded; only `coc` if
            // no interior cell is currently loaded.
            if world
                .get_resource::<nvf_play::Location>()
                .is_some_and(|l| l.interior.is_some())
            {
                None
            } else {
                Some("WeynonPrioryHouse")
            }
        }
        "sewer" | "swim" => Some("ImperialSewerSystemTempleDistrict"),
        "aim_BOOK" => Some("ICMarketDistrictFirstEdition"),
        "aim_FLOR" => Some("ImperialDungeon04"),
        "walk" | "aim_MISC" | "aim_CONT" | "aim_DOOR" | "aim_NPC_" | "sack" | "grab" => {
            Some("ImperialDungeon01")
        }
        "draw" | "release" | "npc_bow" => Some("ImperialDungeon02"),
        _ => None,
    };
    if let Some(cell) = cell {
        // Always close any lingering dialogue or menu overlay before `coc` so an open
        // menu (such as `2/greeting`'s dialogue) can never block cell teleportation.
        super::close_all_menus(world);
        dispatch_capture(world, Capture::Console(format!("coc {cell}")));
    }
}

/// Checks whether the resolved exterior grid cell at `feet` in `world_id` has an exact
/// (case-insensitive) EDID match for `expected_cell` — never accepting a worldspace prefix.
fn exterior_grid_cell_matches(
    index: &fnv_world::WorldIndex,
    world_id: u32,
    feet: [f32; 3],
    expected_cell: &str,
) -> bool {
    let Some(ws) = index.worldspaces.get(&world_id) else {
        return false;
    };
    let side = nvf_play::pipboy::data::model::CELL;
    let gx = (feet[0] / side).floor() as i32;
    let gy = (feet[1] / side).floor() as i32;
    ws.grid
        .get(&(gx, gy))
        .and_then(|cell_id| index.cells.get(cell_id))
        .and_then(|c| c.edid.as_deref())
        .is_some_and(|edid| edid.eq_ignore_ascii_case(expected_cell))
}

/// Checks whether the live `Location` + `PlayWorld` resolved cell matches `expected_cell`
/// (case-insensitive) so `Capture::Goto` never teleports `feet` inside an unrelated cell
/// or merely matching worldspace prefix.
fn expected_cell_loaded(world: &World, expected_cell: &str) -> bool {
    let (Some(loc), Some(pw)) = (
        world.get_resource::<nvf_play::Location>(),
        world.get_resource::<nvf_play::PlayWorld>(),
    ) else {
        return false;
    };
    if let Some(cell_id) = loc.interior {
        return pw
            .0
            .index
            .cells
            .get(&cell_id)
            .and_then(|c| c.edid.as_deref())
            .is_some_and(|edid| edid.eq_ignore_ascii_case(expected_cell));
    }
    let Some(feet) = world.get_resource::<Player>().map(|p| p.feet) else {
        return false;
    };
    exterior_grid_cell_matches(pw.0.index, loc.world, feet, expected_cell)
}

/// Explicit 3-state paired-door lifecycle across `closed -> opened -> door_collision`:
/// distinguishes a fresh sequence from an invalidated pair so invalidation persists
/// through all remaining paired steps and never silently substitutes a different door.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum PairedDoorState {
    #[default]
    Fresh,
    Active { space: u32, door_id: u32 },
    Invalidated,
}

/// TES4 `CloseCurrentOblivionGate` opcode (`0x10C0`), used to identify real Sigil Stone
/// gate-closing activators generically by compiled script behavior instead of EditorID text.
const OPCODE_CLOSE_CURRENT_OBLIVION_GATE: u16 = 0x10C0;

fn stmts_call_opcode(stmts: &[fnv_script::ir::Stmt], opcode: u16) -> bool {
    use fnv_script::ir::Stmt;
    stmts.iter().any(|s| match s {
        Stmt::Call { call } => call.opcode == opcode,
        Stmt::If { arms, otherwise } => {
            arms.iter().any(|a| stmts_call_opcode(&a.body, opcode))
                || otherwise
                    .as_deref()
                    .is_some_and(|body| stmts_call_opcode(body, opcode))
        }
        _ => false,
    })
}

fn program_calls_opcode(program: &fnv_script::ir::Program, opcode: u16) -> bool {
    program
        .blocks
        .iter()
        .any(|b| stmts_call_opcode(&b.body, opcode))
}

/// Identifies a real Sigil Stone / gate-closing `ACTI` record generically by checking
/// that its base signature is `ACTI` and its enabled attached `SCPT` calls
/// `CloseCurrentOblivionGate` (`0x10C0`) — works across renamed EditorIDs and rejects
/// decoy activators whose EditorID merely mentions "sigil".
fn is_gate_closing_activator(data: &fnv_game::data::GameData, base: FormId) -> bool {
    if data.sig(base) != Some(*b"ACTI") {
        return false;
    }
    let Some(script_id) = data.script_of_base(base) else {
        return false;
    };
    data.enabled_script(script_id)
        .is_some_and(|compiled| program_calls_opcode(&compiled.program, OPCODE_CLOSE_CURRENT_OBLIVION_GATE))
}

#[derive(Default)]
pub(super) struct Survey {
    visible: BTreeSet<FormId>,
    heading: Option<f32>,
    steps: usize,
    surfaces: BTreeSet<u32>,
    paired_state: PairedDoorState,
    door: Option<Passage>,
    closed: Option<bool>,
    opened: Option<bool>,
    rain_unavailable: bool,
    rain_form_id: Option<u32>,
    rain_token: Option<String>,
    flame: BTreeMap<Entity, f32>,
    changes: usize,
    movement: BTreeMap<FormId, (Vec3, usize)>,
    actors: BTreeMap<FormId, (Vec3, Option<FormId>)>,
    goto_done: bool,
    daily_subject: Option<(FormId, FormId)>,
    daily_initial_day: Option<i64>,
    daily_rollover_observed: bool,
    daily_same_day_repeat: Option<bool>,
    daily_next_day_eligible: Option<bool>,
}
impl Survey {
    pub(super) fn set_paired_state(&mut self, state: PairedDoorState) {
        self.paired_state = state;
    }

    pub(super) fn paired_state(&self) -> PairedDoorState {
        self.paired_state
    }

    pub(super) fn door_subject_invalidated(&self) -> bool {
        self.paired_state == PairedDoorState::Invalidated
    }

    pub(super) fn has_active_door(&self) -> bool {
        matches!(self.paired_state, PairedDoorState::Active { .. }) && self.door.is_some()
    }

    fn revalidate_active_door(&mut self, world: &World) -> bool {
        let PairedDoorState::Active { space: saved_space, door_id } = self.paired_state else {
            return false;
        };
        let space_id = world
            .get_resource::<nvf_play::Location>()
            .map(|l| l.interior.unwrap_or(l.world));
        let still_valid = space_id == Some(saved_space)
            && world
                .get_resource::<SimState>()
                .zip(world.get_resource::<PhysState>())
                .zip(world.get_resource::<Player>())
                .is_some_and(|((sim, phys), player)| {
                    matches!(
                        select_door_id(phys, sim, Vec3::from(player.feet), Some(door_id)),
                        (Some(k), false) if k == door_id
                    )
                });
        if !still_valid {
            self.paired_state = PairedDoorState::Invalidated;
            self.door = None;
        }
        still_valid
    }

    /// Steps the `daily` package rollover observation against an observed calendar day
    /// (`current_day`) and NPC snapshot `(actor_id, authoritative_package_id, completed_daily_packages)`.
    /// Returns `true` when the caller should advance the calendar across midnight (`tick == 31`).
    /// Never manufactures `same_day_repeat == Some(false)` or `next_day_eligible == Some(true)`
    /// without a genuinely observed actor + completed daily package AND a strictly forward
    /// observed calendar rollover (`current_day > initial_day`).
    fn step_daily_with_snapshot(
        &mut self,
        tick: u16,
        current_day: Option<i64>,
        npcs: &[(FormId, Option<FormId>, &BTreeSet<FormId>)],
    ) -> bool {
        if tick <= 30 {
            if self.daily_subject.is_none() {
                let Some(day) = current_day else {
                    return false;
                };
                for &(aid, _, completed) in npcs {
                    if let Some(&pkg) = completed.iter().next() {
                        self.daily_subject = Some((aid, pkg));
                        self.daily_initial_day = Some(day);
                        self.daily_same_day_repeat = Some(false);
                        break;
                    }
                }
            } else if let Some((aid, pkg)) = self.daily_subject {
                if current_day == self.daily_initial_day {
                    if let Some(&(_, auth_pkg, completed)) =
                        npcs.iter().find(|(id, _, _)| *id == aid)
                    {
                        if auth_pkg == Some(pkg) && !completed.contains(&pkg) {
                            self.daily_same_day_repeat = Some(true);
                        }
                    }
                }
            }
            false
        } else if tick == 31 {
            self.daily_subject.is_some() && self.daily_initial_day.is_some()
        } else if tick >= 35 {
            if let (Some((aid, pkg)), Some(init_day), Some(cur_day)) =
                (self.daily_subject, self.daily_initial_day, current_day)
            {
                if cur_day > init_day {
                    self.daily_rollover_observed = true;
                    if npcs
                        .iter()
                        .find(|(id, _, _)| *id == aid)
                        .is_some_and(|(_, _, completed)| !completed.contains(&pkg))
                    {
                        self.daily_next_day_eligible = Some(true);
                    }
                }
            }
            false
        } else {
            false
        }
    }

    pub(super) fn tick(&mut self, world: &mut World, id: &str, tick: u16) {
        if id == "fire" {
            let mut q = world.query::<(Entity, &PointLight, &GlobalTransform)>();
            if let Some(torch) = world
                .get_resource::<SimState>()
                .and_then(|s| s.refs.get(FormId(0x387d3)))
            {
                let at = nvf_play::space::to_bevy(torch.pos);
                let changed = q
                    .iter(world)
                    .filter(|(_, _, t)| t.translation().distance(at) < 150.)
                    .any(|(e, l, _)| {
                        self.flame
                            .insert(e, l.intensity)
                            .is_some_and(|v| v != l.intensity)
                    });
                self.changes += usize::from(changed);
            }
        }
        if matches!(id, "closed" | "opened" | "door_collision") {
            let allow_fresh_retry = id == "closed"
                && self.paired_state == PairedDoorState::Fresh
                && (1..=45).contains(&tick);
            if tick == 1 || allow_fresh_retry {
                let space_id = world
                    .get_resource::<nvf_play::Location>()
                    .map(|l| l.interior.unwrap_or(l.world));
                match self.paired_state {
                    PairedDoorState::Invalidated => {
                        // Invalidation persists through all remaining paired steps:
                        // never re-survey, substitute, or queue activation.
                        self.door = None;
                    }
                    PairedDoorState::Active { space: saved_space, door_id } => {
                        // Re-validate live loaded space after staging and settling.
                        if space_id != Some(saved_space) {
                            self.paired_state = PairedDoorState::Invalidated;
                            self.door = None;
                        } else {
                            let (door, invalidated) = passage(world, id, Some(door_id));
                            if invalidated || door.is_none() {
                                self.paired_state = PairedDoorState::Invalidated;
                                self.door = None;
                            } else if let Some(d) = door {
                                self.paired_state = PairedDoorState::Active {
                                    space: saved_space,
                                    door_id: d.id,
                                };
                                if id != "closed" && !d.open(world) {
                                    if let Some(mut act) =
                                        world.get_resource_mut::<nvf_play::activate::ActivateNext>()
                                    {
                                        act.0 = Some(d.id);
                                    }
                                }
                                self.door = Some(d);
                            }
                        }
                    }
                    PairedDoorState::Fresh => {
                        let (door, _) = passage(world, id, None);
                        if let (Some(d), Some(space)) = (door, space_id) {
                            self.paired_state = PairedDoorState::Active { space, door_id: d.id };
                            if id != "closed" && !d.open(world) {
                                if let Some(mut act) =
                                    world.get_resource_mut::<nvf_play::activate::ActivateNext>()
                                {
                                    act.0 = Some(d.id);
                                }
                            }
                            self.door = Some(d);
                        } else if id != "closed" || tick >= 45 {
                            // Failed initial selection after cell settle window:
                            // invalidate immediately so paired follow-up steps cannot pair with
                            // a late-streaming door or drive forward traversal without a subject.
                            self.paired_state = PairedDoorState::Invalidated;
                            self.door = None;
                        }
                    }
                }
            } else if matches!(self.paired_state, PairedDoorState::Active { .. }) {
                self.revalidate_active_door(world);
            }
            if let Some(d) = &self.door {
                if self.closed.is_none() || (id == "closed" && self.closed != Some(true)) {
                    self.closed = Some(!d.open(world) && d.blocked(world));
                }
                if tick == 70 {
                    self.opened = Some(d.open(world) && !d.blocked(world));
                }
                if id == "door_collision" && tick == 110 && d.open(world) {
                    if let Some(mut act) =
                        world.get_resource_mut::<nvf_play::activate::ActivateNext>()
                    {
                        act.0 = Some(d.id);
                    }
                }
            }
        }
        if id == "night" && tick == 1 {
            crate::oblivion_test_aid::dispatch_capture(
                world,
                Capture::Console("set GameHour to 22".to_string()),
            );
            if let Some((_, wthr)) = world
                .get_resource::<nvf_play::PlayWorld>()
                .and_then(|pw| find_weather(pw.0.lo, pw.0.schema, false))
            {
                crate::oblivion_test_aid::dispatch_capture(
                    world,
                    Capture::Console(format!("ForceWeather {wthr} 1")),
                );
            }
        }
        if id == "night" && tick == 5 {
            if let Some((feet, angles)) = world
                .get_resource::<nvf_play::player::Player>()
                .map(|p| p.feet)
                .zip(Some(world_moon_aim(world, 22.0)))
            {
                crate::oblivion_test_aid::dispatch_capture(
                    world,
                    Capture::Goto(feet, Some(angles)),
                );
            }
        }
        if id == "rain" && tick == 1 {
            match world
                .get_resource::<nvf_play::PlayWorld>()
                .and_then(|pw| find_weather(pw.0.lo, pw.0.schema, true))
            {
                Some((fid, wthr)) => {
                    self.rain_unavailable = false;
                    self.rain_form_id = Some(fid);
                    self.rain_token = Some(wthr.clone());
                    crate::oblivion_test_aid::dispatch_capture(
                        world,
                        Capture::Console(format!("ForceWeather {wthr} 1")),
                    );
                }
                None => {
                    self.rain_unavailable = true;
                    self.rain_form_id = None;
                    self.rain_token = None;
                }
            }
        }
        if id == "plaza" && tick >= 10 && !self.goto_done && expected_cell_loaded(world, "ICMarketDistrict02") {
            // `ICMarketStreet01` center in `ICMarketDistrict02` (verified in Oblivion.esm:
            // [32960, 70784, 3584]), framed north along the paved central street.
            self.goto_done = true;
            crate::oblivion_test_aid::dispatch_capture(
                world,
                Capture::Goto(
                    [32960., 70350., 3680.],
                    Some((0f32.to_radians(), -18f32.to_radians())),
                ),
            );
        }
        if id == "water" && tick >= 10 && !self.goto_done && expected_cell_loaded(world, "ICMarketDistrict04") {
            // Unobstructed promenade edge in `ICMarketDistrict04` overlooking the 77-lilypad
            // pool (`water_height = 3450.0`, lily centroid around [30100, 68300, 3450]).
            self.goto_done = true;
            crate::oblivion_test_aid::dispatch_capture(
                world,
                Capture::Goto(
                    [30700., 68300., 3600.],
                    Some((-90f32.to_radians(), -14f32.to_radians())),
                ),
            );
        }
        if id == "audio" && tick == 50 {
            crate::oblivion_test_aid::dispatch_capture(
                world,
                Capture::Console("coc WeynonPrioryHouse".to_string()),
            );
        }
        if id == "audio" && tick == 110 {
            crate::oblivion_test_aid::dispatch_capture(
                world,
                Capture::Console("coc ImperialDungeon01".to_string()),
            );
        }
        if id == "sewer" && tick == 1 {
            if let Some(z) = world
                .get_resource::<nvf_play::Location>()
                .and_then(|l| l.interior)
                .and_then(|k| {
                    world
                        .get_resource::<nvf_play::PlayWorld>()?
                        .0
                        .index
                        .cells
                        .get(&k)?
                        .water_height
                })
            {
                if let Some(feet) = world.get_resource::<Player>().map(|p| p.feet) {
                    crate::oblivion_test_aid::dispatch_capture(
                        world,
                        Capture::Goto([feet[0], feet[1], z + 24.0], Some((0.0, -0.45))),
                    );
                }
            }
        }
        if id == "swim" && tick == 1 {
            if let Some(z) = world
                .get_resource::<nvf_play::Location>()
                .and_then(|l| l.interior)
                .and_then(|k| {
                    world
                        .get_resource::<nvf_play::PlayWorld>()?
                        .0
                        .index
                        .cells
                        .get(&k)?
                        .water_height
                })
            {
                if let Some(feet) = world.get_resource::<Player>().map(|p| p.feet) {
                    crate::oblivion_test_aid::dispatch_capture(
                        world,
                        Capture::Goto([feet[0], feet[1], z - 140.0], Some((0.0, 0.0))),
                    );
                }
            }
        }
        if id == "schedule" && tick == 30 {
            let next_hour = world
                .get_resource::<ScriptState>()
                .and_then(|s| s.rt.as_ref())
                .and_then(|rt| {
                    let (gid, _) = rt.game.world.forms.global_by_edid("GameHour")?;
                    rt.game.world.global(gid).ok()
                })
                .map_or(14.0, |h| (h + 6.0).rem_euclid(24.0));
            crate::oblivion_test_aid::dispatch_capture(
                world,
                Capture::Console(format!("set GameHour to {next_hour:.2}")),
            );
        }
        if id == "schedule" && tick == 1 {
            if let Some(ai) = world.get_resource::<crate::ai::OblivionAiSystemState>() {
                for (&key, npc) in &ai.npcs {
                    if npc.cell_id == ai.player_cell_id && !npc.is_dead {
                        self.actors
                            .insert(key, (npc.pos.into(), npc.authoritative_package_id));
                    }
                }
            }
        }
        if id == "schedule" {
            if let Some(ai) = world.get_resource::<crate::ai::OblivionAiSystemState>() {
                for &key in self.actors.keys() {
                    if let Some(n) = ai.npcs.get(&key) {
                        let pos = Vec3::from(n.pos);
                        let (last, count) = self.movement.entry(key).or_insert((pos, 0));
                        if *last != pos && n.authoritative_package_id.is_some() {
                            *count += 1;
                        }
                        *last = pos;
                    }
                }
            }
        }
        if id == "daily" {
            let should_advance_day = world
                .get_resource::<crate::ai::OblivionAiSystemState>()
                .is_some_and(|ai| {
                    let cur_day = ai.current_calendar_day.or(ai.completed_daily_day);
                    let snap: Vec<(FormId, Option<FormId>, &BTreeSet<FormId>)> = ai
                        .npcs
                        .iter()
                        .map(|(&aid, npc)| {
                            (
                                aid,
                                npc.authoritative_package_id,
                                &npc.completed_daily_packages,
                            )
                        })
                        .collect();
                    self.step_daily_with_snapshot(tick, cur_day, &snap)
                });
            if should_advance_day {
                let next_days = world
                    .get_resource::<ScriptState>()
                    .and_then(|s| s.rt.as_ref())
                    .and_then(|rt| {
                        let (gid, _) = rt.game.world.forms.global_by_edid("GameDaysPassed")?;
                        rt.game.world.global(gid).ok()
                    })
                    .map_or(2.0, |d| d.floor() + 1.0);
                crate::oblivion_test_aid::dispatch_capture(
                    world,
                    Capture::Console(format!("set GameDaysPassed to {next_days:.2}")),
                );
            }
        }
        if id == "gate" && (tick == 1 || tick == 20 || tick == 40) {
            let gate_ref = world
                .get_resource::<SimState>()
                .zip(world.get_resource::<nvf_play::PlayWorld>())
                .zip(world.get_resource::<ScriptState>())
                .and_then(|((sim, pw), script)| {
                    let rt = script.rt.as_ref()?;
                    let lo = pw.0.lo;
                    let feet = Vec3::from(world.get_resource::<Player>()?.feet);
                    rt.game
                        .loaded_cells
                        .iter()
                        .flat_map(|cell| sim.refs.by_cell.get(cell).into_iter().flatten())
                        .filter_map(|&rid| {
                            let r = sim.refs.get(rid)?;
                            if !rt.game.present(rid) {
                                return None;
                            }
                            let def = lo.index.get(&r.base.0)?.last()?;
                            let rec = lo.records[def.plugin as usize][def.ordinal as usize];
                            if &rec.header.sig != b"DOOR" {
                                return None;
                            }
                            let mut is_gate = false;
                            let _ = rec.visit_subrecords(|sig, data| {
                                if sig == b"FNAM"
                                    && data.first().is_some_and(|&f| {
                                        (f & fnv_game::oblivion_gates::DOOR_FNAM_OBLIVION_GATE) != 0
                                    })
                                {
                                    is_gate = true;
                                }
                            });
                            is_gate.then(|| (feet.distance_squared(r.pos.into()), rid, r.pos))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, rid, pos)| (rid, pos))
                });
            if let Some((rid, pos)) = gate_ref {
                if tick == 1 {
                    let at = Vec3::from(pos);
                    crate::oblivion_test_aid::dispatch_capture(
                        world,
                        Capture::Goto([at.x, at.y - 90.0, at.z], Some((0.0, 0.0))),
                    );
                } else {
                    if let Some(mut act) =
                        world.get_resource_mut::<nvf_play::activate::ActivateNext>()
                    {
                        act.0 = Some(rid.0);
                    }
                }
            }
        }
        if id == "sigil" && (tick == 1 || tick == 20 || tick == 40) {
            let sigil_ref = world
                .get_resource::<SimState>()
                .zip(world.get_resource::<ScriptState>())
                .and_then(|(sim, script)| {
                    let rt = script.rt.as_ref()?;
                    let feet = Vec3::from(world.get_resource::<Player>()?.feet);
                    rt.game
                        .loaded_cells
                        .iter()
                        .flat_map(|cell| sim.refs.by_cell.get(cell).into_iter().flatten())
                        .filter_map(|&rid| {
                            let r = sim.refs.get(rid)?;
                            if !rt.game.present(rid)
                                || !is_gate_closing_activator(rt.game.data, r.base)
                            {
                                return None;
                            }
                            Some((feet.distance_squared(r.pos.into()), rid, r.pos))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, rid, pos)| (rid, pos))
                });
            if let Some((rid, pos)) = sigil_ref {
                if tick == 1 {
                    let at = Vec3::from(pos);
                    crate::oblivion_test_aid::dispatch_capture(
                        world,
                        Capture::Goto([at.x, at.y - 80.0, at.z], Some((0.0, 0.0))),
                    );
                } else {
                    if let Some(mut act) =
                        world.get_resource_mut::<nvf_play::activate::ActivateNext>()
                    {
                        act.0 = Some(rid.0);
                    }
                }
            }
        }
        if id == "population_ImperialDungeon01" && tick == 28 && !self.goto_done {
            let acre_pos = world
                .get_resource::<SimState>()
                .zip(world.get_resource::<ScriptState>())
                .and_then(|(sim, script)| {
                    let rt = script.rt.as_ref()?;
                    let feet = Vec3::from(world.get_resource::<Player>()?.feet);
                    rt.game
                        .loaded_cells
                        .iter()
                        .flat_map(|cell| sim.refs.by_cell.get(cell).into_iter().flatten())
                        .filter_map(|&key| {
                            let r = sim.refs.get(key)?;
                            if r.sig != *b"ACRE" || rt.game.is_dead(key) || !rt.game.present(key) {
                                return None;
                            }
                            let pos = Vec3::from(sim.world.peek(key).map_or(r.pos, |v| v.pos));
                            Some((feet.distance_squared(pos), pos))
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, pos)| pos)
                });
            if let Some(pos) = acre_pos {
                self.goto_done = true;
                crate::oblivion_test_aid::dispatch_capture(
                    world,
                    Capture::Goto([pos.x, pos.y - 120.0, pos.z], Some((0.0, 0.0))),
                );
            }
        }
        if !id.starts_with("population_") || tick < 8 {
            return;
        }
        if let Some(mut player) = world.get_resource_mut::<Player>() {
            let start = *self.heading.get_or_insert(player.heading);
            player.heading = start + std::f32::consts::TAU * f32::from((tick - 8) % 40) / 40.;
        }
        let mut query = world.query_filtered::<(&RefVisual, &ViewVisibility), With<Mesh3d>>();
        for (r, v) in query.iter(world) {
            if v.get() {
                self.visible.insert(FormId(r.0));
            }
        }
    }

    pub(super) fn report(&self, world: &mut World, id: &str, out: &mut Map<String, Value>) {
        macro_rules! put {
            ($k:expr,$v:expr) => {{
                out.insert($k.into(), json!($v));
            }};
        }
        if id == "audio" {
            put!("footsteps", self.steps);
            put!("materials", self.surfaces.len());
        }
        if matches!(id, "closed" | "opened" | "door_collision") && self.door_subject_invalidated() {
            put!("door_subject_invalidated", true);
        }
        if let Some(d) = &self.door {
            put!("door_id", format!("{:08X}", d.id));
            put!("open", d.open(world));
            put!("leaves", d.leaves);
            put!("blocked", d.blocked(world));
            if let Some(v) = self.closed {
                put!("closed_block", v);
            }
            if let Some(v) = self.opened {
                put!("opened_clear", v);
            }
            put!(
                "closed_again",
                self.opened == Some(true) && !d.open(world) && d.blocked(world)
            );
            if let Some(p) = world.get_resource::<Player>() {
                put!(
                    "traversed",
                    (Vec3::from(p.feet) - d.center).dot(d.direction) > 0.
                );
            }
        }
        if id == "fire" {
            put!("frames_changed", self.changes);
            put!(
                "lights",
                world
                    .query_filtered::<&ViewVisibility, With<PointLight>>()
                    .iter(world)
                    .filter(|v| v.get())
                    .count()
            );
        }
        if id == "sewer" {
            if let Some(z) = world
                .get_resource::<nvf_play::Location>()
                .and_then(|l| l.interior)
                .and_then(|k| {
                    world
                        .get_resource::<nvf_play::PlayWorld>()?
                        .0
                        .index
                        .cells
                        .get(&k)?
                        .water_height
                })
            {
                put!("water_level", z);
            }
        }
        if matches!(id, "water" | "terrain" | "sewer" | "rain" | "night") {
            if world.contains_resource::<Materials>() {
                world.resource_scope(|world, m: Mut<Materials>| (m.scene)(world, out));
            }
            if let Some(m) = world.get_resource::<Materials>() {
                let (water, trees, grass) = (m.water, m.trees, m.grass);
                let count = water(world);
                put!("drawn_water", count);
                put!("surface_visible", count > 0);
                put!("trees", trees(world));
                put!("grass", grass(world));
            }
        }
        if id == "rain" {
            put!("rain_unavailable", self.rain_unavailable);
            if let Some(fid) = self.rain_form_id {
                put!("rain_weather_form_id", format!("{fid:08X}"));
            }
            if let Some(tok) = &self.rain_token {
                put!("rain_weather_requested", tok);
            }
            let (shown, raining) = world
                .get_resource::<ScriptState>()
                .and_then(|s| s.rt.as_ref())
                .map_or((None, false), |rt| (rt.game.weather.shown, rt.game.weather.raining));
            if let Some(w) = shown {
                put!("weather_shown", format!("{:08X}", w.0));
            }
            put!("weather_raining", raining);
            // Keep measured precipitation/rain_draws intact (or absent if Materials is missing);
            // never overwrite live telemetry with fabricated zeroes when rain weather is absent.
            put!(
                "weather_verified",
                rain_weather_verified(self.rain_form_id, shown, raining, self.rain_unavailable)
            );
        }
        if id == "night" {
            let hour = world
                .get_resource::<ScriptState>()
                .and_then(|s| s.rt.as_ref())
                .and_then(|rt| {
                    let (gid, _) = rt.game.world.forms.global_by_edid("GameHour")?;
                    rt.game.world.global(gid).ok()
                });
            if let Some(h) = hour {
                put!("game_hour", h);
                let wrapped = h.rem_euclid(24.0);
                put!("night_hour_verified", !(6.0..20.0).contains(&wrapped));
                put!("night_target_hour_matched", night_target_hour_matched(h, 22.0, 0.5));
            } else {
                put!("night_hour_verified", false);
                put!("night_target_hour_matched", false);
            }
        }
        if id == "plaza" {
            // Mesh leaves can inherit their reference from a model holder.
            // STATs are render data and need not have a simulation form.
            let mut meshes = world.query_filtered::<(Entity, &ViewVisibility), With<Mesh3d>>();
            let mut visible = BTreeSet::new();
            for (entity, visibility) in meshes.iter(world) {
                if !visibility.get() {
                    continue;
                }
                let mut current = entity;
                loop {
                    if let Some(r) = world.get::<RefVisual>(current) {
                        visible.insert(r.0);
                        break;
                    }
                    let Some(parent) = world.get::<ChildOf>(current) else {
                        break;
                    };
                    current = parent.parent();
                }
            }
            if let Some(play) = world.get_resource::<nvf_play::PlayWorld>() {
                let (cobbles, slabs) = masonry(play.0.lo, play.0.schema, visible);
                put!("cobbles", cobbles);
                put!("slabs", slabs);
                put!("drawn", cobbles + slabs > 0);
            }
        }
        if id == "daily" {
            if self.daily_subject.is_none() {
                put!("daily_subject_unavailable", true);
            } else {
                if let Some(v) = self.daily_same_day_repeat {
                    put!("same_day_repeat", v);
                }
                if let Some(v) = self.daily_next_day_eligible {
                    put!("next_day_eligible", v);
                }
                if !self.daily_rollover_observed {
                    put!("daily_rollover_unobserved", true);
                }
            }
        }
        if id == "schedule" {
            if let Some(ai) = world.get_resource::<crate::ai::OblivionAiSystemState>() {
                let candidates: Vec<(FormId, f32, bool, usize)> = self
                    .actors
                    .iter()
                    .filter_map(|(&key, &(pos, pkg))| {
                        let npc = ai.npcs.get(&key)?;
                        let steps = self.movement.get(&key).map_or(0, |(_, s)| *s);
                        Some((
                            key,
                            pos.distance(npc.pos.into()),
                            pkg != npc.authoritative_package_id,
                            steps,
                        ))
                    })
                    .collect();
                if let Some((key, distance, changed, _)) = select_schedule_subject(&candidates) {
                    put!("actor", key.0);
                    if let Some((_, steps)) = self.movement.get(&key) {
                        put!("nav_steps", steps);
                    }
                    put!("distance", distance);
                    put!("package_changed", changed);
                }
            }
        }
        if !id.starts_with("population_") {
            return;
        }
        let Some(sim) = world.get_resource::<SimState>() else {
            return;
        };
        let Some(rt) = world
            .get_resource::<ScriptState>()
            .and_then(|s| s.rt.as_ref())
        else {
            return;
        };
        let mut eligible = BTreeSet::new();
        let mut achr = 0;
        let mut acre = 0;
        for cell in &rt.game.loaded_cells {
            for &key in sim.refs.by_cell.get(cell).into_iter().flatten() {
                let Some(r) = sim.refs.get(key) else { continue };
                if key == FormId::PLAYER_REF
                    || !matches!(&r.sig, b"ACHR" | b"ACRE")
                    || rt.game.is_dead(key)
                    || !nvf_play::activate::drawn(sim, world.get_resource(), key.0)
                    || !eligible.insert(key)
                {
                    continue;
                }
                if self.visible.contains(&key) {
                    if r.sig == *b"ACHR" {
                        achr += 1
                    } else {
                        acre += 1
                    }
                }
            }
        }
        put!("eligible", eligible.len());
        put!("achr", achr);
        put!("acre", acre);
        put!("missing", eligible.difference(&self.visible).count());
        if let (Some(l), Some(pw)) = (
            world.get_resource::<nvf_play::Location>(),
            world.get_resource::<nvf_play::PlayWorld>(),
        ) {
            if let Some(ws) =
                pw.0.index
                    .worldspaces
                    .get(&l.world)
                    .filter(|_| l.interior.is_none())
            {
                if let Some(edid) = &ws.edid {
                    put!("world", edid);
                    if id != "population_WeynonPrioryExterior" {
                        put!("place", edid);
                    }
                }
            }
        }
    }
}

/// Distinct surface material key for footfall material diversity tracking:
/// uses the hit's Havok material code when present, and distinguishes exterior terrain
/// (`Owner::Terrain`, whose material comes from `LTEX` / `"Dirt"` rather than a mesh
/// material code) from interior mesh surfaces.
const TERRAIN_SURFACE_KEY: u32 = u32::MAX;

fn surface_material_key(owner: fnv_phys::Owner, material: Option<u32>) -> Option<u32> {
    material.or_else(|| matches!(owner, fnv_phys::Owner::Terrain { .. }).then_some(TERRAIN_SURFACE_KEY))
}

use nvf_play::phys::PhysState;
fn footfalls<F: Message>(
    mut events: MessageReader<F>,
    runner: Option<ResMut<ProbeRunner>>,
    player: Option<Res<Player>>,
    phys: Option<ResMut<PhysState>>,
) {
    let count = events.read().count();
    let Some(mut r) = runner.filter(|r| {
        count > 0 && r.stage == StepStage::Drive && r.request.steps[r.cursor].id == "audio"
    }) else {
        return;
    };
    r.survey.steps += count;
    if let (Some(p), Some(mut phys)) = (player, phys) {
        if let Some(material) = phys
            .ground_below(p.feet, 20., 100.)
            .and_then(|h| surface_material_key(h.owner, h.material))
        {
            r.survey.surfaces.insert(material);
        }
    }
}

struct Passage {
    id: u32,
    center: Vec3,
    direction: Vec3,
    width: f32,
    leaves: usize,
}
impl Passage {
    fn open(&self, world: &World) -> bool {
        world
            .get_resource::<SimState>()
            .and_then(|s| s.world.peek(FormId(self.id)))
            .is_some_and(|r| r.open)
    }
    fn blocked(&self, world: &mut World) -> bool {
        let Some(mut phys) = world.get_resource_mut::<PhysState>() else {
            return false;
        };
        let tangent = Vec3::new(-self.direction.y, self.direction.x, 0.0);
        let offsets = [0.0, -0.25 * self.width, 0.25 * self.width];
        offsets.into_iter().any(|off| {
            let start = self.center + tangent * off - self.direction * 96.;
            phys.ray_all(
                start.into(),
                self.direction.into(),
                192.,
                fnv_phys::Filter {
                    no_actors: true,
                    ..default()
                },
            )
            .iter()
            .any(|h| matches!(h.owner, fnv_phys::Owner::Ref { form_id, .. } if form_id == self.id))
        })
    }
}

/// Derives a door's collision center, horizontal passage normal, horizontal width, and
/// collider base Z (for player feet placement) from its world-space collider AABB.
pub(super) fn door_plane_from_aabb(
    lo: [f32; 3],
    hi: [f32; 3],
    viewer_feet: [f32; 3],
) -> (Vec3, Vec3, f32, f32) {
    let center = (Vec3::from(lo) + Vec3::from(hi)) * 0.5;
    let span = Vec3::from(hi) - Vec3::from(lo);
    let (mut normal, width) = if span.x < span.y {
        (Vec3::X, span.y)
    } else {
        (Vec3::Y, span.x)
    };
    let to_viewer = Vec3::new(viewer_feet[0] - center.x, viewer_feet[1] - center.y, 0.0);
    if to_viewer.dot(normal) > 0.0 {
        normal = -normal;
    }
    (center, normal, width, lo[2])
}

/// [design] Matches `nvforever::sky::SUN_SOUTH` (9 deg) to aim the night probe camera
/// toward `-sun_direction` (primary moon direction).
fn moon_aim_angles(climate: &fnv_world::sky::Climate, hour: f32) -> (f32, f32) {
    let sun = fnv_world::sky::sun_direction(climate, hour, 9.0_f32.to_radians());
    let moon = Vec3::new(-sun[0], -sun[1], -sun[2]).normalize_or_zero();
    let heading = moon.x.atan2(moon.y);
    let pitch = moon.z.clamp(-1.0, 1.0).asin();
    (heading, pitch)
}

fn world_moon_aim(world: &World, hour: f32) -> (f32, f32) {
    let climate = world
        .get_resource::<nvf_play::PlayWorld>()
        .zip(world.get_resource::<nvf_play::Location>())
        .and_then(|(pw, loc)| {
            let ws = pw.0.index.worldspaces.get(&loc.world)?;
            let clmt = ws.climate?;
            fnv_world::sky::climate(pw.0.lo, pw.0.schema, clmt)
        })
        .unwrap_or(fnv_world::sky::Climate {
            sunrise: (6.0, 8.0),
            sunset: (18.0, 20.0),
            ..Default::default()
        });
    moon_aim_angles(&climate, hour)
}

/// Returns `true` only when rain weather discovery succeeded, the sky reports the exact
/// requested `WTHR` FormID as active, and the live rain flag is on.
fn rain_weather_verified(
    requested_fid: Option<u32>,
    shown_fid: Option<FormId>,
    raining: bool,
    unavailable: bool,
) -> bool {
    !unavailable && requested_fid.is_some() && shown_fid.map(|f| f.0) == requested_fid && raining
}

/// Wrap-aware comparison checking whether `game_hour` lies within `tolerance` hours of `target`.
fn night_target_hour_matched(game_hour: f32, target: f32, tolerance: f32) -> bool {
    let a = game_hour.rem_euclid(24.0);
    let b = target.rem_euclid(24.0);
    let d = (a - b).abs();
    d.min(24.0 - d) <= tolerance
}

/// Finds a winning `WTHR` record strictly matching the requested condition:
/// - `want_precip = true`: requires `precipitation_model.is_some()` AND rainy flag/class
///   (`w.rainy || w.classification & 0x04 != 0`). Never falls back to snow.
/// - `want_precip = false`: requires `precipitation_model.is_none()`, preferring clear (`0x01`).
///
/// Returns `(form_id, command_token)` so attribution checks compare exact FormIDs.
fn find_weather(
    lo: &fnv_esm::LoadOrder,
    schema: &fnv_esm::Schema,
    want_precip: bool,
) -> Option<(u32, String)> {
    let mut fallback = None;
    for (&fid, defs) in &lo.index {
        let Some(d) = defs.last() else { continue };
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        if &r.header.sig != b"WTHR"
            || r.header.flags & fnv_world::placed::ref_flags::DELETED != 0
        {
            continue;
        }
        let Some(w) = fnv_world::sky::weather(lo, schema, fid) else { continue };
        let has_precip = w.precipitation_model.is_some();
        if has_precip != want_precip {
            continue;
        }
        let token = w
            .edid
            .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or_else(|| format!("0x{fid:08X}"));
        if want_precip {
            if w.rainy || w.classification & 0x04 != 0 {
                return Some((fid, token));
            }
            continue;
        }
        if w.classification & 0x01 != 0 {
            return Some((fid, token));
        }
        if fallback.is_none() {
            fallback = Some((fid, token));
        }
    }
    fallback
}

/// Selects the door reference to observe, preserving `preferred_id` across paired
/// `closed -> opened -> door_collision` steps whenever still loaded and unlocked.
/// Returns `(selected_id, invalidated)`: if `preferred_id` vanished or became locked,
/// returns `(None, true)` instead of silently substituting a different door.
fn select_door_from(
    candidates: impl IntoIterator<Item = (u32, bool, usize, Vec3)>,
    feet_v: Vec3,
    preferred_id: Option<u32>,
) -> (Option<u32>, bool) {
    let mut best: Option<((bool, u32), u32)> = None;
    for (id, locked, leaves, pos) in candidates {
        if let Some(prev) = preferred_id {
            if id == prev {
                return if locked { (None, true) } else { (Some(id), false) };
            }
            continue;
        }
        if locked {
            continue;
        }
        let key = (leaves != 2, feet_v.distance_squared(pos) as u32);
        if best.is_none_or(|(best_key, _)| key < best_key) {
            best = Some((key, id));
        }
    }
    if preferred_id.is_some() {
        (None, true)
    } else {
        (best.map(|(_, id)| id), false)
    }
}

fn select_door_id(
    phys: &PhysState,
    sim: &SimState,
    feet_v: Vec3,
    preferred_id: Option<u32>,
) -> (Option<u32>, bool) {
    let candidates = phys.doors.iter().filter_map(|(&k, d)| {
        let r = sim.refs.get(FormId(k))?;
        // Never select a cell-transition load door (`XTEL` teleport) for paired
        // `closed -> opened -> door_collision` checks: activating a load door leaves
        // the cell and invalidates the paired door subject.
        if r.teleport.is_some() {
            return None;
        }
        let locked = sim.world.lock_of(FormId(k)).is_some_and(|l| l.locked);
        Some((k, locked, d.bodies.objects.len(), Vec3::from(r.pos)))
    });
    select_door_from(candidates, feet_v, preferred_id)
}

fn passage(world: &mut World, id: &str, preferred_id: Option<u32>) -> (Option<Passage>, bool) {
    let (Some(sim), Some(phys), Some(player)) = (
        world.get_resource::<SimState>(),
        world.get_resource::<PhysState>(),
        world.get_resource::<Player>(),
    ) else {
        return (None, preferred_id.is_some());
    };
    let feet = player.feet;
    let feet_v = Vec3::from(feet);
    let (Some(key), invalidated) = select_door_id(phys, sim, feet_v, preferred_id) else {
        return (None, preferred_id.is_some());
    };
    if invalidated {
        return (None, true);
    }
    let (Some(door), Some(placed)) = (phys.doors.get(&key), sim.refs.get(FormId(key))) else {
        return (None, preferred_id.is_some());
    };
    let (center, direction, width, base_z, heading) = if let Some((lo, hi)) = phys.world.ref_collision_box(key) {
        let (c, n, w, min_z) = door_plane_from_aabb(lo, hi, feet);
        (c, n, w, min_z, n.x.atan2(n.y))
    } else {
        let (sin, cos) = placed.rot[2].sin_cos();
        (Vec3::from(placed.pos) + Vec3::Z * 48., Vec3::new(sin, cos, 0.), 64.0, placed.pos[2], placed.rot[2])
    };
    let door = Passage {
        id: key,
        center,
        direction,
        width,
        leaves: door.bodies.objects.len(),
    };
    if id != "opened" {
        crate::oblivion_test_aid::dispatch_capture(
            world,
            Capture::Goto(
                [center.x - direction.x * 120., center.y - direction.y * 120., base_z],
                Some((heading, 0.)),
            ),
        );
    }
    (Some(door), false)
}

/// Count each visible reference once even when the NIF has multiple shapes.
pub(super) fn masonry(
    lo: &fnv_esm::LoadOrder,
    schema: &fnv_esm::Schema,
    visible: BTreeSet<u32>,
) -> (usize, usize) {
    let mut cobbles = 0;
    let mut slabs = 0;
    for r in visible {
        let Some(base) = fnv_world::placed::placement(lo, schema, r)
            .and_then(|p| p.base)
            .and_then(|b| fnv_world::placed::base_object(lo, schema, b))
        else {
            continue;
        };
        // [observed: Oblivion.esm STAT records by the market street]
        let name = base.edid.unwrap_or_default().to_ascii_lowercase();
        cobbles += usize::from(name.starts_with("icmarketstreet") || name.contains("cobble"));
        slabs += usize::from(
            [
                "icdoorsteps",
                "icstatuebase",
                "ichstonewallwell",
                "iccolarc",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix)),
        );
    }
    (cobbles, slabs)
}

/// Selects the subject NPC for the `schedule` step: prefers an NPC that genuinely changed
/// package and walked (`changed && distance > 0 && nav_steps > 0`), then any NPC that
/// changed package, and falls back to the farthest-moving NPC so `package_changed` stays
/// honestly `false` when no actor in the cell transitioned packages.
fn select_schedule_subject(candidates: &[(FormId, f32, bool, usize)]) -> Option<(FormId, f32, bool, usize)> {
    candidates
        .iter()
        .copied()
        .max_by(|a, b| {
            let rank = |c: &(FormId, f32, bool, usize)| -> u8 {
                if c.2 && c.1 > 0.0 && c.3 > 0 {
                    2
                } else if c.2 {
                    1
                } else {
                    0
                }
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| a.1.total_cmp(&b.1))
                .then_with(|| a.3.cmp(&b.3))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tes4_wthr_plugin(name: &str, recs: &[(u32, &str, Option<&str>, u8)]) -> fnv_esm::Plugin {
        use fnv_esm::raw::Subrecord;
        let hdr_payload = fnv_esm::raw::write_subrecords(&[Subrecord {
            sig: *b"HEDR",
            data: {
                let mut d = Vec::with_capacity(12);
                d.extend_from_slice(&0.8f32.to_le_bytes());
                d.extend_from_slice(&(recs.len() as u32).to_le_bytes());
                d.extend_from_slice(&0x0000_2000u32.to_le_bytes());
                d
            },
            extended: false,
        }]);
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"TES4");
        bytes.extend_from_slice(&(hdr_payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&hdr_payload);

        let mut grup_body = Vec::new();
        for &(fid, edid, model, classification) in recs {
            let mut e = edid.as_bytes().to_vec();
            e.push(0);
            let mut subs = vec![Subrecord { sig: *b"EDID", data: e, extended: false }];
            if let Some(m) = model {
                let mut mb = m.as_bytes().to_vec();
                mb.push(0);
                subs.push(Subrecord { sig: *b"MODL", data: mb, extended: false });
            }
            // DATA (TES4 WTHR, 15 bytes): flags/classification sits at byte 11.
            let mut data = vec![0u8; 15];
            data[11] = classification;
            subs.push(Subrecord { sig: *b"DATA", data, extended: false });
            let payload = fnv_esm::raw::write_subrecords(&subs);
            grup_body.extend_from_slice(b"WTHR");
            grup_body.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            grup_body.extend_from_slice(&0u32.to_le_bytes());
            grup_body.extend_from_slice(&fid.to_le_bytes());
            grup_body.extend_from_slice(&0u32.to_le_bytes());
            grup_body.extend_from_slice(&payload);
        }
        bytes.extend_from_slice(b"GRUP");
        bytes.extend_from_slice(&((20 + grup_body.len()) as u32).to_le_bytes());
        bytes.extend_from_slice(b"WTHR");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&grup_body);
        fnv_esm::Plugin::parse(&bytes, name.to_string()).expect("synthetic WTHR plugin parses")
    }

    #[test]
    fn door_plane_passage_blocked_and_capsule_sweep_on_synthetic_double_door() {
        // Independently invented synthetic 2-leaf keyframed gate (offset +35 along local X,
        // rotated +90 deg CW around Z, with a 2.0-unit center seam between leaves) over a floor.
        let door_id = 0x0099_1001u32;
        let floor_id = 0x0099_1002u32;
        let mut phys = PhysState::default();
        let floor_pose = fnv_phys::RefPose {
            form_id: floor_id,
            position: [400.0, -285.0, 110.0],
            rotation: fnv_world::transform::IDENTITY,
            scale: 1.0,
        };
        let floor_obj = fnv_collide::CollisionObject {
            node: None,
            node_block: 0,
            node_transform: fnv_collide::Iso::IDENTITY,
            body_transform: fnv_collide::Iso::IDENTITY,
            motion: fnv_collide::Motion::Static,
            layer: fnv_phys::layers::STATIC,
            mass: 0.0,
            friction: 0.5,
            restitution: 0.0,
            shell: 0.1,
            shape: std::sync::Arc::new(fnv_collide::Shape::Box { half_extents: [300.0, 300.0, 10.0] }),
            material: None,
            wind: false,
        };
        phys.world.add_ref(&floor_pose, &[floor_obj]);

        let gate_pose = fnv_phys::RefPose {
            form_id: door_id,
            position: [400.0, -250.0, 120.0],
            rotation: fnv_world::transform::ref_rotation([0.0, 0.0, std::f32::consts::FRAC_PI_2]),
            scale: 1.0,
        };
        let leaf_a = fnv_collide::CollisionObject {
            node: None,
            node_block: 1,
            node_transform: fnv_collide::Iso {
                translation: [35.0, 41.0, 90.0],
                rotation: fnv_world::transform::IDENTITY,
            },
            body_transform: fnv_collide::Iso::IDENTITY,
            motion: fnv_collide::Motion::Keyframed,
            layer: fnv_phys::layers::ANIM_STATIC,
            mass: 0.0,
            friction: 0.3,
            restitution: 0.3,
            shell: 0.1,
            shape: std::sync::Arc::new(fnv_collide::Shape::Box { half_extents: [3.0, 40.0, 90.0] }),
            material: None,
            wind: false,
        };
        let leaf_b = fnv_collide::CollisionObject {
            node_transform: fnv_collide::Iso {
                translation: [35.0, -41.0, 90.0],
                rotation: fnv_world::transform::IDENTITY,
            },
            ..leaf_a.clone()
        };
        phys.world.add_ref(&gate_pose, &[leaf_a, leaf_b]);

        let (lo, hi) = phys.world.ref_collision_box(door_id).expect("gate AABB");
        // Under CW +90 deg around Z, local (+35, 0) lands at world (0, -35) -> Y = -285.
        let (center, dir, width, base_z) = door_plane_from_aabb(lo, hi, [400.0, -360.0, 120.0]);
        assert!((center.x - 400.0).abs() < 1.0, "center={center:?}");
        assert!((center.y + 285.0).abs() < 1.0, "center={center:?}");
        assert!((base_z - 120.0).abs() < 1.0, "feet Z must use collider bottom, got {base_z}");
        assert!(dir.y > 0.99 && dir.x.abs() < 0.01, "expected +Y normal, got {dir:?}");
        assert!((width - 162.0).abs() < 1.0, "width={width}");

        let start_feet = [center.x - dir.x * 75.0, center.y - dir.y * 75.0, base_z];
        let mut ch = phys.world.add_character(1, fnv_phys::CharacterParams::default(), start_feet);
        let push_capsule = |pw: &mut fnv_phys::PhysWorld, c: &mut fnv_phys::Character, start: [f32; 3]| -> f32 {
            pw.place_character(c, start);
            let mut y = start[1];
            for _ in 0..45 {
                let step = pw.move_character(
                    c,
                    fnv_phys::CharacterInput {
                        velocity: [0.0, 220.0],
                        ..Default::default()
                    },
                );
                y = step.feet[1];
            }
            y
        };
        let closed_y = push_capsule(&mut phys.world, &mut ch, start_feet);
        assert!(closed_y < center.y - 5.0, "closed gate must stop capsule before Y={}, got {closed_y}", center.y);

        // Exercise the real Passage::blocked consumer through a Bevy World.
        let mut world = World::new();
        world.insert_resource(phys);
        let passage = Passage {
            id: door_id,
            center,
            direction: dir,
            width,
            leaves: 2,
        };
        assert!(passage.blocked(&mut world), "Passage::blocked must report true when closed (even with 2u center seam)");

        // Opened state clears both Passage::blocked and capsule traversal.
        assert!(world.resource_mut::<PhysState>().world.set_ref_keyframed_solid(door_id, false) > 0);
        assert!(!passage.blocked(&mut world), "Passage::blocked must report false when opened");
        let open_y = push_capsule(&mut world.resource_mut::<PhysState>().world, &mut ch, start_feet);
        assert!(open_y > center.y + 40.0, "opened gate must let capsule pass Y={}, got {open_y}", center.y);

        // Re-closed state blocks both Passage::blocked and capsule traversal again.
        assert!(world.resource_mut::<PhysState>().world.set_ref_keyframed_solid(door_id, true) > 0);
        assert!(passage.blocked(&mut world), "Passage::blocked must report true after re-closing");
        let reclosed_y = push_capsule(&mut world.resource_mut::<PhysState>().world, &mut ch, start_feet);
        assert!(reclosed_y < center.y - 5.0, "re-closed gate must stop capsule again before Y={}, got {reclosed_y}", center.y);
    }

    #[test]
    fn select_door_from_skips_locked_doors_on_initial_selection() {
        let locked_near = (0x0003_F1B0, true, 2, Vec3::new(10.0, 0.0, 0.0));
        let unlocked_far = (0x0003_F1B1, false, 2, Vec3::new(200.0, 0.0, 0.0));
        assert_eq!(
            select_door_from([locked_near, unlocked_far], Vec3::ZERO, None),
            (Some(0x0003_F1B1), false),
            "must skip locked door even when closer so revalidate_active_door does not self-invalidate"
        );
        assert_eq!(
            select_door_from([locked_near], Vec3::ZERO, None),
            (None, false),
            "when only locked doors exist, initial selection returns None cleanly"
        );
    }

    #[test]
    fn door_plane_handles_standard_y_thin_or_x_thin_doors() {
        let (c, d, w, min_z) = door_plane_from_aabb([98.0, 200.0, 12.0], [102.0, 320.0, 172.0], [20.0, 260.0, 12.0]);
        assert!((c.x - 100.0).abs() < 1e-3);
        assert!(d.x > 0.99 && d.y.abs() < 1e-3);
        assert!((w - 120.0).abs() < 1e-3);
        assert!((min_z - 12.0).abs() < 1e-3);
    }

    #[test]
    fn rain_weather_filter_selects_rain_rejects_snow_and_handles_absent() {
        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .expect("oblivion schema loads");

        let rain_p = tes4_wthr_plugin(
            "SynthRain.esm",
            &[
                (0x0000_3001, "SynthSnow", Some("Sky\\SynthSnow.nif"), 0x08),
                (0x0000_3002, "SynthRain", Some("Sky\\SynthRain.nif"), 0x04),
            ],
        );
        let rain_plugins = [rain_p];
        let lo_rain = fnv_esm::LoadOrder::new(&rain_plugins).expect("load order");
        assert_eq!(find_weather(&lo_rain, &schema, true), Some((0x0000_3002, "SynthRain".to_string())));

        let snow_only_p = tes4_wthr_plugin(
            "SynthSnowOnly.esm",
            &[(0x0000_3003, "SynthSnowOnly", Some("Sky\\SynthSnow.nif"), 0x08)],
        );
        let snow_plugins = [snow_only_p];
        let lo_snow = fnv_esm::LoadOrder::new(&snow_plugins).expect("load order");
        assert_eq!(find_weather(&lo_snow, &schema, true), None, "snow must never satisfy rain probe");

        let empty_p = tes4_wthr_plugin("SynthClearOnly.esm", &[(0x0000_3004, "SynthClear", None, 0x01)]);
        let empty_plugins = [empty_p];
        let lo_empty = fnv_esm::LoadOrder::new(&empty_plugins).expect("load order");
        assert_eq!(find_weather(&lo_empty, &schema, true), None);
        assert_eq!(find_weather(&lo_empty, &schema, false), Some((0x0000_3004, "SynthClear".to_string())));
    }

    #[test]
    fn paired_door_runner_tracks_original_and_persists_invalidation_across_all_steps() {
        use nvf_play::activate::ActivateNext;
        use nvf_play::phys::PosedDoor;
        use nvf_play::player::MoveIntent;
        use nvf_play::Location;

        const DOOR_BASE: u32 = 0x0099_1F01;
        const CELL_A: u32 = 0x0099_5001;
        const CELL_B: u32 = 0x0099_5002;
        const DOOR_A: u32 = 0x0099_2002;
        const DOOR_B: u32 = 0x0099_2003;

        fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(6 + data.len());
            out.extend_from_slice(sig);
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
            out
        }
        fn rec(sig: &[u8; 4], fid: u32, body: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(20 + body.len());
            out.extend_from_slice(sig);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&fid.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(body);
            out
        }
        fn grup(label: [u8; 4], gtype: u32, body: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(20 + body.len());
            out.extend_from_slice(b"GRUP");
            out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            out.extend_from_slice(&label);
            out.extend_from_slice(&gtype.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(body);
            out
        }
        fn door_refr(fid: u32, pos: [f32; 3]) -> Vec<u8> {
            let mut data = Vec::with_capacity(24);
            for v in [pos[0], pos[1], pos[2], 0.0, 0.0, 0.0] {
                data.extend_from_slice(&v.to_le_bytes());
            }
            let body = [sub(b"NAME", &DOOR_BASE.to_le_bytes()), sub(b"DATA", &data)].concat();
            rec(b"REFR", fid, &body)
        }
        fn make_posed_door(fid: u32, pos: [f32; 3]) -> PosedDoor {
            PosedDoor {
                pose: fnv_phys::RefPose {
                    form_id: fid,
                    position: pos,
                    rotation: fnv_world::transform::IDENTITY,
                    scale: 1.0,
                },
                bodies: nvf_play::phys::prepare::DoorBodies {
                    anim: Arc::new(fnv_collide::anim::ModelAnim::default()),
                    objects: vec![
                        (0, 1, fnv_collide::Iso::IDENTITY),
                        (1, 2, fnv_collide::Iso::IDENTITY),
                    ],
                },
                open_by_default: false,
                shown: None,
                solid: None,
            }
        }
        fn make_step(id: &str) -> ProofStep {
            ProofStep {
                id: id.into(),
                action: String::new(),
                after: None,
            }
        }

        let schema = fnv_esm::Schema::load_dir(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
        )
        .expect("oblivion schema");

        let build_app = |step_ids: &[&str]| -> App {
            let mut hedr = Vec::new();
            hedr.extend_from_slice(&1.0f32.to_le_bytes());
            hedr.extend_from_slice(&0u32.to_le_bytes());
            hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
            let door_rec = rec(b"DOOR", DOOR_BASE, &sub(b"EDID", b"SynthDoor\0"));
            let cell_rec = rec(b"CELL", CELL_A, &sub(b"EDID", b"SynthCellA\0"));
            let temp_children = [
                door_refr(DOOR_A, [50.0, 0.0, 0.0]),
                door_refr(DOOR_B, [90.0, 0.0, 0.0]),
            ]
            .concat();
            let cell_children = grup(
                CELL_A.to_le_bytes(),
                6,
                &grup(CELL_A.to_le_bytes(), 9, &temp_children),
            );
            let subblock = grup(0u32.to_le_bytes(), 3, &[cell_rec, cell_children].concat());
            let block = grup(0u32.to_le_bytes(), 2, &subblock);
            let mut raw = rec(b"TES4", 0, &sub(b"HEDR", &hedr));
            raw.extend_from_slice(&grup(*b"DOOR", 0, &door_rec));
            raw.extend_from_slice(&grup(*b"CELL", 0, &block));

            let plugin = fnv_esm::Plugin::parse(&raw, "SynthDoors.esm".into()).expect("parse");
            let plugins: &'static [fnv_esm::Plugin] = Box::leak(Box::new([plugin]));
            let lo: &'static fnv_esm::LoadOrder<'static> =
                Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).expect("lo")));
            let forms: &'static fnv_sim::FormStore =
                Box::leak(Box::new(fnv_sim::FormStore::build(lo, &schema)));
            let refs: &'static fnv_sim::RefTable =
                Box::leak(Box::new(fnv_sim::RefTable::build(lo, &schema)));
            let world = fnv_sim::World::new(forms, refs, fnv_sim::SimConfig::default());

            let mut phys = PhysState::default();
            phys.doors.insert(DOOR_A, make_posed_door(DOOR_A, [50.0, 0.0, 0.0]));
            phys.doors.insert(DOOR_B, make_posed_door(DOOR_B, [90.0, 0.0, 0.0]));

            let mut app = App::new();
            app.insert_resource(SimState { forms, refs, world })
                .insert_resource(phys)
                .insert_resource(Player {
                    heading: 0.0,
                    pitch: 0.0,
                    eye_height: 120.0,
                    feet: [0.0; 3],
                    body_eye: None,
                    body_view: None,
                    placed: None,
                })
                .insert_resource(Location { world: 0, interior: Some(CELL_A) })
                .insert_resource(ActivateNext::default())
                .insert_resource(MoveIntent::default())
                .init_resource::<nvf_play::console::ConsoleAid>()
                .init_resource::<nvf_play::free_cam::FreeCam>()
                .insert_resource(ProbeRunner::new(ProofRequest {
                    version: 1,
                    run: "synth-paired".into(),
                    phase: "story".into(),
                    steps: step_ids.iter().map(|s| make_step(s)).collect(),
                }))
                .add_systems(Update, (step_probe_world, receipts::movement).chain());
            app
        };

        struct StepResult {
            fields: Map<String, Value>,
            activated_ids: Vec<u32>,
            forward_ticks: usize,
            paired_after: PairedDoorState,
        }

        let run_one_step = |app: &mut App, mut on_settle: Option<&mut dyn FnMut(&mut World)>| -> StepResult {
            let mut activated_ids = Vec::new();
            let mut forward_ticks = 0usize;
            let mut settle_hook_fired = false;
            loop {
                app.world_mut().resource_mut::<MoveIntent>().forward = 0.0;
                app.world_mut().resource_mut::<ActivateNext>().0 = None;
                app.update();

                if let Some(id) = app.world().resource::<ActivateNext>().0 {
                    activated_ids.push(id);
                }
                if app.world().resource::<MoveIntent>().forward > 0.0 {
                    forward_ticks += 1;
                }

                let stage = app.world().resource::<ProbeRunner>().stage;
                if matches!(stage, StepStage::Settle(1)) && !settle_hook_fired {
                    if let Some(hook) = on_settle.as_mut() {
                        hook(app.world_mut());
                        settle_hook_fired = true;
                    }
                }
                if stage == StepStage::AwaitScreenshot {
                    let (fields, paired_after, step_id, slot) = {
                        let r = app.world().resource::<ProbeRunner>();
                        (
                            r.step_fields.clone(),
                            r.paired_door,
                            r.request.steps[r.cursor].id.clone(),
                            Arc::clone(&r.pending_receipt),
                        )
                    };
                    *slot.lock().unwrap() = Some(CapturedPngReceipt {
                        step_id,
                        file_name: "synth.png".into(),
                        sha256: "00".into(),
                    });
                    // Complete AwaitScreenshot so step_probe_world advances cursor -> next Prepare.
                    app.update();
                    return StepResult {
                        fields,
                        activated_ids,
                        forward_ticks,
                        paired_after,
                    };
                }
            }
        };

        // 1. Valid paired sequence: closed -> opened -> door_collision keeps DOOR_A even after
        //    player moves right next to competing unlocked DOOR_B (x=88).
        {
            let mut app = build_app(&["closed", "opened", "door_collision"]);
            let s1 = run_one_step(&mut app, None);
            assert_eq!(s1.fields.get("door_id"), Some(&json!(format!("{DOOR_A:08X}"))));
            assert!(s1.fields.get("door_subject_invalidated").is_none());
            assert!(s1.activated_ids.is_empty());
            assert_eq!(s1.paired_after, PairedDoorState::Active { space: CELL_A, door_id: DOOR_A });

            app.world_mut().resource_mut::<Player>().feet = [88.0, 0.0, 0.0];
            let s2 = run_one_step(&mut app, None);
            assert_eq!(s2.fields.get("door_id"), Some(&json!(format!("{DOOR_A:08X}"))));
            assert!(s2.fields.get("door_subject_invalidated").is_none());
            assert_eq!(s2.activated_ids, vec![DOOR_A], "must activate original DOOR_A, never DOOR_B");
            assert!(s2.forward_ticks > 0, "valid opened step drives forward traversal");

            app.world_mut().resource_mut::<Player>().feet = [88.0, 0.0, 0.0];
            let s3 = run_one_step(&mut app, None);
            assert_eq!(s3.fields.get("door_id"), Some(&json!(format!("{DOOR_A:08X}"))));
            assert!(s3.fields.get("door_subject_invalidated").is_none());
            assert_eq!(s3.activated_ids, vec![DOOR_A]);
        }

        // 2a. Space change before Prepare (`CELL_A -> CELL_B`) transitions to Invalidated and
        //     persists across both `opened` and `door_collision`, then resets on a fresh `closed`.
        {
            let mut app = build_app(&["closed", "opened", "door_collision", "closed"]);
            let s1 = run_one_step(&mut app, None);
            assert_eq!(s1.paired_after, PairedDoorState::Active { space: CELL_A, door_id: DOOR_A });

            app.world_mut().resource_mut::<Location>().interior = Some(CELL_B);
            app.world_mut().resource_mut::<PhysState>().doors.remove(&DOOR_A);

            let s2 = run_one_step(&mut app, None);
            assert_eq!(s2.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s2.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s2.fields.get("door_id").is_none(), "must never substitute DOOR_B");
            assert!(s2.activated_ids.is_empty(), "must never activate DOOR_B on invalidation");
            assert_eq!(s2.forward_ticks, 0, "must suppress traversal when invalidated");

            let s3 = run_one_step(&mut app, None);
            assert_eq!(s3.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s3.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s3.fields.get("door_id").is_none(), "invalidation must persist into door_collision");
            assert!(s3.activated_ids.is_empty());
            assert_eq!(s3.forward_ticks, 0);

            // Explicit fresh sequence (`closed`) resets cleanly and selects DOOR_B in CELL_B.
            let s4 = run_one_step(&mut app, None);
            assert_eq!(s4.paired_after, PairedDoorState::Active { space: CELL_B, door_id: DOOR_B });
            assert_eq!(s4.fields.get("door_id"), Some(&json!(format!("{DOOR_B:08X}"))));
            assert!(s4.fields.get("door_subject_invalidated").is_none());
        }

        // 2b. Space change occurring AFTER Prepare (during Settle) is caught at Drive tick 1.
        {
            let mut app = build_app(&["closed", "opened", "door_collision"]);
            let _ = run_one_step(&mut app, None);
            let mut switch_during_settle = |w: &mut World| {
                w.resource_mut::<Location>().interior = Some(CELL_B);
            };
            let s2 = run_one_step(&mut app, Some(&mut switch_during_settle));
            assert_eq!(s2.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s2.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s2.fields.get("door_id").is_none());
            assert!(s2.activated_ids.is_empty());
            assert_eq!(s2.forward_ticks, 0);

            let s3 = run_one_step(&mut app, None);
            assert_eq!(s3.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s3.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s3.fields.get("door_id").is_none());
            assert!(s3.activated_ids.is_empty());
            assert_eq!(s3.forward_ticks, 0);
        }

        // 3. Disappearing door mid-sequence (`DOOR_A` removed in same space while `DOOR_B` remains).
        {
            let mut app = build_app(&["closed", "opened", "door_collision"]);
            let _ = run_one_step(&mut app, None);
            app.world_mut().resource_mut::<PhysState>().doors.remove(&DOOR_A);

            let s2 = run_one_step(&mut app, None);
            assert_eq!(s2.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s2.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s2.fields.get("door_id").is_none());
            assert!(s2.activated_ids.is_empty());
            assert_eq!(s2.forward_ticks, 0);

            let s3 = run_one_step(&mut app, None);
            assert_eq!(s3.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s3.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s3.fields.get("door_id").is_none(), "door_collision must not substitute DOOR_B");
            assert!(s3.activated_ids.is_empty());
            assert_eq!(s3.forward_ticks, 0);
        }

        // 4. Relocked door mid-sequence (`DOOR_A` locks in same space while `DOOR_B` stays unlocked).
        {
            let mut app = build_app(&["closed", "opened", "door_collision"]);
            let _ = run_one_step(&mut app, None);
            app.world_mut()
                .resource_mut::<SimState>()
                .world
                .lock(FormId(DOOR_A), Some(50))
                .expect("relock DOOR_A");

            let s2 = run_one_step(&mut app, None);
            assert_eq!(s2.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s2.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s2.fields.get("door_id").is_none());
            assert!(s2.activated_ids.is_empty());
            assert_eq!(s2.forward_ticks, 0);

            let s3 = run_one_step(&mut app, None);
            assert_eq!(s3.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s3.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s3.fields.get("door_id").is_none(), "door_collision must not substitute DOOR_B");
            assert!(s3.activated_ids.is_empty());
            assert_eq!(s3.forward_ticks, 0);
        }

        // 5a. Failed initial selection at `closed` (no doors at all) transitions immediately to
        //     Invalidated and keeps zero activation / zero forward ticks through `opened` and
        //     `door_collision` when still no doors exist.
        {
            let mut app = build_app(&["closed", "opened", "door_collision"]);
            app.world_mut().resource_mut::<PhysState>().doors.clear();

            let s1 = run_one_step(&mut app, None);
            assert_eq!(s1.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s1.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s1.fields.get("door_id").is_none());
            assert!(s1.activated_ids.is_empty());
            assert_eq!(s1.forward_ticks, 0);

            let s2 = run_one_step(&mut app, None);
            assert_eq!(s2.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s2.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s2.fields.get("door_id").is_none());
            assert!(s2.activated_ids.is_empty());
            assert_eq!(s2.forward_ticks, 0, "unpaired opened with zero doors must not walk forward");

            let s3 = run_one_step(&mut app, None);
            assert_eq!(s3.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s3.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s3.fields.get("door_id").is_none());
            assert!(s3.activated_ids.is_empty());
            assert_eq!(s3.forward_ticks, 0);
        }

        // 5b. Failed initial selection at `closed`, followed by a late-streaming door before
        //     `opened`: invalidation MUST persist (zero activation, zero forward ticks) until
        //     an explicit new `closed` sequence starts.
        {
            let mut app = build_app(&["closed", "opened", "door_collision", "closed"]);
            app.world_mut().resource_mut::<PhysState>().doors.clear();

            let s1 = run_one_step(&mut app, None);
            assert_eq!(s1.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s1.fields.get("door_subject_invalidated"), Some(&json!(true)));

            // Late-streaming door arrives after `closed` already failed!
            app.world_mut()
                .resource_mut::<PhysState>()
                .doors
                .insert(DOOR_A, make_posed_door(DOOR_A, [50.0, 0.0, 0.0]));

            let s2 = run_one_step(&mut app, None);
            assert_eq!(s2.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s2.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s2.fields.get("door_id").is_none(), "must not adopt late-streaming door");
            assert!(s2.activated_ids.is_empty(), "must not activate late-streaming door");
            assert_eq!(s2.forward_ticks, 0, "must not drive forward ticks after failed closed");

            let s3 = run_one_step(&mut app, None);
            assert_eq!(s3.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s3.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s3.fields.get("door_id").is_none());
            assert!(s3.activated_ids.is_empty());
            assert_eq!(s3.forward_ticks, 0);

            // Explicit fresh `closed` resets and acquires the now-loaded DOOR_A.
            let s4 = run_one_step(&mut app, None);
            assert_eq!(s4.paired_after, PairedDoorState::Active { space: CELL_A, door_id: DOOR_A });
            assert_eq!(s4.fields.get("door_id"), Some(&json!(format!("{DOOR_A:08X}"))));
            assert!(s4.fields.get("door_subject_invalidated").is_none());
        }

        // 5c. Independent standalone `opened` probe (never preceded by `closed`) still works
        //     when a door is present, and invalidates cleanly with zero forward ticks when absent.
        {
            let mut app = build_app(&["opened"]);
            let s1 = run_one_step(&mut app, None);
            assert_eq!(s1.paired_after, PairedDoorState::Active { space: CELL_A, door_id: DOOR_A });
            assert_eq!(s1.activated_ids, vec![DOOR_A]);
            assert!(s1.forward_ticks > 0);
        }
        {
            let mut app = build_app(&["opened"]);
            app.world_mut().resource_mut::<PhysState>().doors.clear();
            let s1 = run_one_step(&mut app, None);
            assert_eq!(s1.paired_after, PairedDoorState::Invalidated);
            assert_eq!(s1.fields.get("door_subject_invalidated"), Some(&json!(true)));
            assert!(s1.activated_ids.is_empty());
            assert_eq!(s1.forward_ticks, 0);
        }

        // 5d. Post-tick-1 invalidation during Drive (before delayed traversal at tick 70 and
        //     before tick 110 reactivation) immediately stops forward movement and reactivation.
        {
            let mut app = build_app(&["closed", "door_collision"]);
            let _ = run_one_step(&mut app, None);
            let mut activated_ids = Vec::new();
            let mut forward_ticks = 0usize;
            let mut removed_after_tick1 = false;
            loop {
                app.world_mut().resource_mut::<MoveIntent>().forward = 0.0;
                app.world_mut().resource_mut::<ActivateNext>().0 = None;
                app.update();

                if let Some(id) = app.world().resource::<ActivateNext>().0 {
                    activated_ids.push(id);
                }
                if app.world().resource::<MoveIntent>().forward > 0.0 {
                    forward_ticks += 1;
                }
                let (stage, ticks) = {
                    let r = app.world().resource::<ProbeRunner>();
                    (r.stage, r.ticks)
                };
                if stage == StepStage::Drive && ticks == 5 && !removed_after_tick1 {
                    app.world_mut().resource_mut::<PhysState>().doors.remove(&DOOR_A);
                    removed_after_tick1 = true;
                }
                if stage == StepStage::AwaitScreenshot {
                    let r = app.world().resource::<ProbeRunner>();
                    assert_eq!(r.paired_door, PairedDoorState::Invalidated);
                    assert_eq!(r.step_fields.get("door_subject_invalidated"), Some(&json!(true)));
                    assert!(r.step_fields.get("door_id").is_none());
                    assert_eq!(
                        activated_ids,
                        vec![DOOR_A],
                        "tick 110 reactivation must NOT fire after post-tick-1 invalidation"
                    );
                    assert_eq!(forward_ticks, 0, "delayed traversal ticks 70..105 must NOT fire");
                    break;
                }
            }
        }
    }

    #[test]
    fn rain_unavailable_preserves_nonzero_measurements_and_omits_when_materials_absent() {
        // Control A: Materials reports nonzero drops/precip while rain weather is unavailable.
        let mut world = World::new();
        world.insert_resource(Materials {
            scene: Box::new(|_w, out| {
                out.insert("precipitation".into(), json!(7));
                out.insert("rain_draws".into(), json!(7));
            }),
            pending: Box::new(|_| 0),
            water: |_| 0,
            trees: |_| 0,
            grass: |_| 0,
        });
        let mut survey = Survey::default();
        survey.rain_unavailable = true;
        let mut out = Map::new();
        survey.report(&mut world, "rain", &mut out);
        assert_eq!(out.get("precipitation"), Some(&json!(7)));
        assert_eq!(out.get("rain_draws"), Some(&json!(7)));
        assert_eq!(out.get("rain_unavailable"), Some(&json!(true)));
        assert_eq!(out.get("weather_verified"), Some(&json!(false)));

        // Control B: Materials resource absent -> neither key fabricated as 0.
        let mut empty_world = World::new();
        let mut out_empty = Map::new();
        survey.report(&mut empty_world, "rain", &mut out_empty);
        assert!(!out_empty.contains_key("precipitation"), "must not fabricate precipitation=0");
        assert!(!out_empty.contains_key("rain_draws"), "must not fabricate rain_draws=0");
        assert_eq!(out_empty.get("rain_unavailable"), Some(&json!(true)));
        assert_eq!(out_empty.get("weather_verified"), Some(&json!(false)));
    }

    #[test]
    fn weather_verified_requires_matching_form_id_and_night_target_hour() {
        let req_a = 0x0000_3101u32;
        let stale_b = 0x0000_3102u32;
        assert!(!rain_weather_verified(Some(req_a), Some(FormId(stale_b)), true, false));
        assert!(!rain_weather_verified(Some(req_a), Some(FormId(req_a)), false, false));
        assert!(!rain_weather_verified(Some(req_a), Some(FormId(req_a)), true, true));
        assert!(rain_weather_verified(Some(req_a), Some(FormId(req_a)), true, false));

        assert!(night_target_hour_matched(22.1, 22.0, 0.5));
        assert!(night_target_hour_matched(23.8, 0.0, 0.5));
        assert!(!night_target_hour_matched(3.0, 22.0, 0.5));
    }

    #[test]
    fn night_aim_points_above_horizon_toward_visible_moon() {
        let mut climate = fnv_world::sky::Climate::default();
        climate.sunrise = (6.0, 8.0);
        climate.sunset = (18.0, 20.0);
        let (heading, pitch) = moon_aim_angles(&climate, 22.0);
        assert!(pitch > 0.25 && pitch < 1.3, "expected moon pitch above horizon, got {pitch}");
        assert!(heading.is_finite());
    }

    #[test]
    fn w6_surface_material_key_distinguishes_terrain_from_mesh_materials() {
        let terrain_key = surface_material_key(fnv_phys::Owner::Terrain { x: 0, y: 0 }, None);
        let wood_key = surface_material_key(
            fnv_phys::Owner::Ref {
                form_id: 0x1001,
                object: 0,
                layer: 0,
            },
            Some(3),
        );
        let missing_mesh = surface_material_key(
            fnv_phys::Owner::Ref {
                form_id: 0x1002,
                object: 0,
                layer: 0,
            },
            None,
        );
        assert_eq!(terrain_key, Some(TERRAIN_SURFACE_KEY));
        assert_eq!(wood_key, Some(3));
        assert_ne!(terrain_key, wood_key);
        assert_eq!(missing_mesh, None);
    }

    #[test]
    fn w6_plaza_goto_does_not_fire_when_location_missing_or_wrong_cell() {
        let mut world = World::new();
        world.init_resource::<nvf_play::console::ConsoleAid>();
        world.init_resource::<nvf_play::free_cam::FreeCam>();
        let mut survey = Survey::default();
        // Without PlayWorld/Location matching ICMarketDistrict02, Goto must NOT fire.
        survey.tick(&mut world, "plaza", 10);
        assert!(!survey.goto_done, "plaza Goto must stay gated until destination cell loads");
    }

    #[test]
    fn w6_r2_exterior_grid_cell_matches_rejects_sibling_cell_in_same_worldspace() {
        let mut index = fnv_world::WorldIndex::default();
        let ws_id = 0x0099_6000u32;
        let cell_01 = 0x0099_6001u32;
        let cell_02 = 0x0099_6002u32;
        let mut ws = fnv_world::Worldspace::default();
        ws.form_id = ws_id;
        ws.edid = Some("SynthDistrict".into());
        ws.grid.insert((0, 0), cell_01);
        ws.grid.insert((1, 0), cell_02);
        index.worldspaces.insert(ws_id, ws);
        index.cells.insert(
            cell_01,
            fnv_world::Cell {
                form_id: cell_01,
                edid: Some("SynthDistrict01".into()),
                ..Default::default()
            },
        );
        index.cells.insert(
            cell_02,
            fnv_world::Cell {
                form_id: cell_02,
                edid: Some("SynthDistrict02".into()),
                ..Default::default()
            },
        );
        let side = nvf_play::pipboy::data::model::CELL;
        // Standing in SynthDistrict01 (0, 0) must NOT satisfy SynthDistrict02 despite sharing
        // the `SynthDistrict` worldspace prefix.
        assert!(!exterior_grid_cell_matches(
            &index,
            ws_id,
            [side * 0.5, side * 0.5, 0.0],
            "SynthDistrict02"
        ));
        // Standing in SynthDistrict02 (1, 0) satisfies SynthDistrict02 cleanly.
        assert!(exterior_grid_cell_matches(
            &index,
            ws_id,
            [side * 1.5, side * 0.5, 0.0],
            "SynthDistrict02"
        ));
    }

    #[test]
    fn w7_select_schedule_subject_prefers_package_changed_walker_and_stays_false_when_none_changed() {
        let mixed = [
            (FormId(1), 220.0, false, 40),
            (FormId(2), 95.0, true, 12),
            (FormId(3), 0.0, true, 0),
        ];
        let picked = select_schedule_subject(&mixed).expect("subject");
        assert_eq!(picked.0, FormId(2));
        assert!(picked.2);

        let unchanged = [
            (FormId(1), 113.0, false, 19),
            (FormId(4), 45.0, false, 8),
        ];
        let fallback = select_schedule_subject(&unchanged).expect("fallback");
        assert_eq!(fallback.0, FormId(1));
        assert!(!fallback.2);
    }

    #[test]
    fn w9_r2_daily_empty_npcs_never_manufactures_success() {
        let mut survey = Survey::default();
        let empty: &[(FormId, Option<FormId>, &BTreeSet<FormId>)] = &[];
        assert!(!survey.step_daily_with_snapshot(1, Some(1), empty));
        assert!(!survey.step_daily_with_snapshot(31, Some(1), empty));
        assert!(!survey.step_daily_with_snapshot(40, Some(2), empty));
        assert!(survey.daily_subject.is_none());
        assert_eq!(survey.daily_same_day_repeat, None);
        assert_eq!(survey.daily_next_day_eligible, None);

        let mut world = World::new();
        let mut out = Map::new();
        survey.report(&mut world, "daily", &mut out);
        assert_eq!(out.get("daily_subject_unavailable"), Some(&json!(true)));
        assert!(!out.contains_key("same_day_repeat"));
        assert!(!out.contains_key("next_day_eligible"));
    }

    #[test]
    fn w9_r2_daily_no_completed_package_never_manufactures_success() {
        let mut survey = Survey::default();
        let empty_set = BTreeSet::new();
        let npcs = [(FormId(0x1001), Some(FormId(0x2001)), &empty_set)];
        assert!(!survey.step_daily_with_snapshot(5, Some(1), &npcs));
        assert!(!survey.step_daily_with_snapshot(31, Some(1), &npcs));
        assert!(!survey.step_daily_with_snapshot(40, Some(2), &npcs));
        assert!(survey.daily_subject.is_none());
        assert_eq!(survey.daily_same_day_repeat, None);
        assert_eq!(survey.daily_next_day_eligible, None);
    }

    #[test]
    fn w9_r2_daily_observed_subject_tracks_same_day_and_next_day_rollover() {
        let mut survey = Survey::default();
        let pkg = FormId(0x3001);
        let completed_day_d = BTreeSet::from([pkg]);
        let day_d = [(FormId(0x1001), Some(FormId(0x3002)), &completed_day_d)];
        assert!(!survey.step_daily_with_snapshot(5, Some(1), &day_d));
        assert_eq!(survey.daily_subject, Some((FormId(0x1001), pkg)));
        assert_eq!(survey.daily_initial_day, Some(1));
        assert_eq!(survey.daily_same_day_repeat, Some(false));
        // On tick 31 with an observed subject & initial day, requests midnight calendar rollover.
        assert!(survey.step_daily_with_snapshot(31, Some(1), &day_d));
        // After strictly forward midnight rollover (day 1 -> day 2) clears completed_daily_packages,
        // next_day_eligible becomes true.
        let cleared_day_d1 = BTreeSet::new();
        let day_d1 = [(FormId(0x1001), Some(pkg), &cleared_day_d1)];
        assert!(!survey.step_daily_with_snapshot(40, Some(2), &day_d1));
        assert!(survey.daily_rollover_observed);
        assert_eq!(survey.daily_next_day_eligible, Some(true));
    }

    #[test]
    fn w9_r3_daily_unchanged_missing_and_backward_calendar_day_never_report_next_day_eligible() {
        let pkg = FormId(0x3001);
        let completed = BTreeSet::from([pkg]);
        let empty = BTreeSet::new();
        let day_d = [(FormId(0x1001), Some(FormId(0x3002)), &completed)];
        let cleared = [(FormId(0x1001), Some(pkg), &empty)];

        // (1) Negative control: unchanged calendar day (cur_day == init_day) with cleared set.
        let mut s_same = Survey::default();
        assert!(!s_same.step_daily_with_snapshot(5, Some(4), &day_d));
        assert!(s_same.step_daily_with_snapshot(31, Some(4), &day_d));
        assert!(!s_same.step_daily_with_snapshot(40, Some(4), &cleared));
        assert!(!s_same.daily_rollover_observed);
        assert_eq!(s_same.daily_next_day_eligible, None);
        let mut world = World::new();
        let mut out = Map::new();
        s_same.report(&mut world, "daily", &mut out);
        assert_eq!(out.get("daily_rollover_unobserved"), Some(&json!(true)));
        assert!(!out.contains_key("next_day_eligible"));

        // (2) Negative control: missing calendar day (None / failed calendar dispatch).
        let mut s_none = Survey::default();
        assert!(!s_none.step_daily_with_snapshot(5, Some(4), &day_d));
        assert!(!s_none.step_daily_with_snapshot(40, None, &cleared));
        assert!(!s_none.daily_rollover_observed);
        assert_eq!(s_none.daily_next_day_eligible, None);

        // (3) Negative control: backward calendar day (cur_day < init_day).
        let mut s_back = Survey::default();
        assert!(!s_back.step_daily_with_snapshot(5, Some(4), &day_d));
        assert!(!s_back.step_daily_with_snapshot(40, Some(3), &cleared));
        assert!(!s_back.daily_rollover_observed);
        assert_eq!(s_back.daily_next_day_eligible, None);
    }

    #[test]
    fn w9_r2_sigil_activator_matches_renamed_edid_and_rejects_decoy_without_gate_close_opcode() {
        use fnv_script::ir::{Block, Call, Program, Stmt};

        // Positive control: program containing TES4 CloseCurrentOblivionGate (0x10C0) inside an
        // OnActivate block matches regardless of EditorID.
        let real_prog = Program {
            script_name: true,
            blocks: vec![Block {
                event: 0x0004, // OnActivate
                params: None,
                body: vec![Stmt::Call {
                    call: Call {
                        on: None,
                        opcode: OPCODE_CLOSE_CURRENT_OBLIVION_GATE,
                        args: Vec::new(),
                        has_params: false,
                    },
                }],
            }],
            top: Vec::new(),
        };
        assert!(
            program_calls_opcode(&real_prog, OPCODE_CLOSE_CURRENT_OBLIVION_GATE),
            "activator script calling CloseCurrentOblivionGate (0x10C0) must match"
        );

        // Negative control: decoy activator script calling a different opcode must NOT match.
        let decoy_prog = Program {
            script_name: true,
            blocks: vec![Block {
                event: 0x0004,
                params: None,
                body: vec![Stmt::Call {
                    call: Call {
                        on: None,
                        opcode: 0x1001,
                        args: Vec::new(),
                        has_params: false,
                    },
                }],
            }],
            top: Vec::new(),
        };
        assert!(
            !program_calls_opcode(&decoy_prog, OPCODE_CLOSE_CURRENT_OBLIVION_GATE),
            "decoy activator script without 0x10C0 must NOT match"
        );

        // Verify GameData check rejects an activator lacking a gate-closing script.
        let ss = ScriptState::over_plugins(&[]);
        if let Some(rt) = ss.rt.as_ref() {
            assert!(
                !is_gate_closing_activator(rt.game.data, FormId(0x0099_7701)),
                "decoy ACTI without 0x10C0 script must NOT match"
            );
        }
    }
}
