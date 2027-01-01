//! Probe-only observations. A missing source stays missing. Zero is a measured
//! value, not a substitute for an unavailable counter.
use super::*;
use crate::oblivion_magic::OblivionMagicRuntime;
use crate::oblivion_menu::{
    live_submenus::{ActiveOblivionSubmenu as Modal, OblivionSubmenuOverlay},
    OblivionMenuState,
};
use nvf_play::{player::Player, script::ScriptState, sim::SimState};

#[derive(Default, Clone)]
pub(super) struct Sample {
    quests: BTreeMap<FormId, (bool, i32)>,
    tomes: std::collections::BTreeSet<FormId>,
    pub(super) spells: Vec<FormId>,
    gate: Option<FormId>,
    render: Option<(u64, u64, u64)>,
    created: Option<i64>,
    reverb: Option<u32>,
    air: Option<f32>,
    disposition: Option<i32>,
    hp: Option<f64>,
    pub(super) mp: Option<f64>,
    hours: Option<f64>,
    gold: Option<i32>,
    counts: BTreeMap<[u8; 4], i32>,
    total: Option<i32>,
    level: Option<i64>,
    skills: Option<[u8; 21]>,
    attributes: Option<[u8; 8]>,
    bow: Option<(u64, u64)>,
    charges: BTreeMap<(FormId, u32), f32>,
    selected: Option<(FormId, u32)>,
    conditions: BTreeMap<FormId, Vec<f32>>,
    pub(super) feet: Option<[f32; 3]>,
}

/// Exact monotonic game-hours computed from the Gregorian calendar `(year, month, day, hour)`
/// using `fnv_sim::clock::days_in_month`, avoiding midnight/day-rollover jumps when `days_passed`
/// and `hour` advance independently.
fn monotonic_calendar_hours(c: fnv_sim::clock::Calendar) -> f64 {
    let year = c.year.floor() as i64;
    let month = (c.month.floor() as i64).clamp(0, 11);
    let day = c.day.floor() as i64;
    let mut days = year * 365 + (day - 1);
    for m in 0..month {
        days += fnv_sim::clock::days_in_month(year, m);
    }
    days as f64 * 24.0 + f64::from(c.hour)
}

/// Captured destination identity and baseline completion sequence for the `travel` step.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SelectedTravelDestination {
    pub(super) marker_ref: FormId,
    /// Raw destination cell recorded by `travel::depart` (may be a worldspace persistent
    /// cell for persistent exterior map markers or an interior cell).
    pub(super) dest_cell: Option<u32>,
    /// Exterior grid cell at `dest_feet` when `dest_world` is `Some(...)`, matching
    /// `oblivion_telemetry::resolve_exterior_cell_form_id`.
    pub(super) dest_grid_cell: Option<u32>,
    pub(super) dest_world: Option<u32>,
    pub(super) dest_feet: [f32; 3],
    pub(super) baseline_seq: u64,
}

/// Independently observed live player location after a fast-travel transition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ObservedTravelLocation {
    pub(super) world: Option<u32>,
    pub(super) interior: Option<u32>,
    /// `Location.interior` when inside an interior, or the exterior grid cell resolved
    /// from `PlayWorld` + `Player::feet` via `oblivion_telemetry::resolve_exterior_cell_form_id`.
    pub(super) cell: Option<u32>,
}

/// Independently resolves live `(world, interior, cell)` from `Location`, live
/// `Player::feet`, and (for exteriors where `Location.interior == None`) the worldspace
/// grid lookup in `oblivion_telemetry::resolve_exterior_cell_form_id`.
pub(super) fn observe_live_travel_location(
    loc: Option<&nvf_play::Location>,
    feet: Option<[f32; 3]>,
    exterior_grid: Option<&std::collections::BTreeMap<(i32, i32), u32>>,
) -> ObservedTravelLocation {
    let Some(loc) = loc else {
        return ObservedTravelLocation::default();
    };
    let cell = match loc.interior {
        Some(interior_cell) => Some(interior_cell),
        None => exterior_grid
            .zip(feet)
            .and_then(|(grid, f)| crate::oblivion_telemetry::resolve_exterior_cell_form_id(grid, f)),
    };
    ObservedTravelLocation {
        world: Some(loc.world),
        interior: loc.interior,
        cell,
    }
}

/// Returns `true` iff:
/// 1. The transition has finished (`!loading_active`),
/// 2. A NEW `FastTravelArrivalRecord` completed strictly after `selected.baseline_seq` and
///    matches `selected` (`dest_world`, `dest_cell`, and `dest_feet` within 256u), AND
/// 3. The independently observed loaded location (`observed`) and live player feet
///    (`observed_feet`) actually arrived at `selected` (within 1024u) — rejecting stuck
///    interiors, wrong worldspaces, wrong cells, and origin coordinates.
pub(super) fn travel_arrival_confirmed(
    selected: Option<&SelectedTravelDestination>,
    completed: Option<&nvf_play::pipboy::data::travel::FastTravelArrivalRecord>,
    observed: ObservedTravelLocation,
    observed_feet: Option<[f32; 3]>,
    loading_active: bool,
) -> bool {
    if loading_active {
        return false;
    }
    let (Some(sel), Some(rec), Some(live_feet)) = (selected, completed, observed_feet) else {
        return false;
    };
    if rec.seq <= sel.baseline_seq {
        return false;
    }
    if sel.dest_world != rec.dest_world || sel.dest_cell != rec.dest_cell {
        return false;
    }
    let rec_dx = rec.dest_feet[0] - sel.dest_feet[0];
    let rec_dy = rec.dest_feet[1] - sel.dest_feet[1];
    if rec_dx.hypot(rec_dy) > 256.0 {
        return false;
    }
    // Independently verify loaded worldspace / interior / grid cell and live player position.
    if let Some(want_world) = sel.dest_world {
        if observed.interior.is_some() || observed.world != Some(want_world) {
            return false;
        }
        if let Some(want_ext_cell) = sel.dest_grid_cell.or(sel.dest_cell) {
            let Some(obs_cell) = observed.cell else {
                return false;
            };
            let same_grid = fnv_world::cell_of(live_feet[0], live_feet[1])
                == fnv_world::cell_of(sel.dest_feet[0], sel.dest_feet[1]);
            if same_grid && obs_cell != want_ext_cell {
                return false;
            }
        }
    } else {
        let Some(want_interior) = sel.dest_cell else {
            return false;
        };
        if observed.interior != Some(want_interior) || observed.cell != Some(want_interior) {
            return false;
        }
    }
    let live_dx = live_feet[0] - sel.dest_feet[0];
    let live_dy = live_feet[1] - sel.dest_feet[1];
    live_dx.hypot(live_dy) <= 1024.0
}

/// Computes the observed `magicka_delta` for `cast_*` steps: when the cast-tick observer
/// recorded a genuine magicka spend (`observed_magicka_spent > 0.0`) before passive
/// Willpower regeneration refilled magicka, preserve `-observed_magicka_spent`; otherwise
/// fall back to the end-to-end difference `mp_after - mp_before` (returns `0.0` for an
/// uncast spell).
pub(super) fn effective_cast_magicka_delta(
    observed_magicka_spent: Option<f64>,
    mp_before: Option<f64>,
    mp_after: Option<f64>,
) -> Option<f64> {
    if let Some(spent) = observed_magicka_spent.filter(|&s| s > 0.0) {
        return Some(-spent);
    }
    mp_before.zip(mp_after).map(|(a, b)| b - a)
}

impl Sample {
    pub(super) fn read(world: &mut World) -> Self {
        let mut s = Self {
            feet: world.get_resource::<Player>().map(|p| p.feet),
            ..default()
        };
        s.render = world
            .get_resource::<crate::magic_render::OblivionMagicRenderStats>()
            .map(|v| (v.efsh_applied, v.impact_material_updates, v.summons_spawned));
        s.air = world
            .get_resource::<nvf_play::drowning::PlayerBreath>()
            .map(|b| b.share());
        if let Some(Modal::Persuasion(p)) = modal(world) {
            s.disposition = Some(i32::from(p.wheel.disposition));
        }
        if let Some(sim) = world.get_resource::<SimState>() {
            s.created = Some(sim.world.non_actor_created().count() as i64);
            s.reverb = world
                .get_resource::<nvf_play::reverb::RoomReverb>()
                .map(|r| r.changes);
            s.hours = sim.world.calendar().ok().map(monotonic_calendar_hours);
            if let Some(inv) = sim
                .world
                .peek(FormId::PLAYER_REF)
                .and_then(|r| r.inventory.as_ref())
            {
                s.gold = Some(inv.count(FormId(15)));
                let mut total = 0;
                for (id, ex, count) in inv.groups().filter(|(_, _, c)| *c > 0) {
                    if id != FormId(15) {
                        total += count;
                    }
                    if world
                        .get_resource::<OblivionMagicRuntime>()
                        .is_some_and(|m| m.custom_potions.contains_key(&id))
                    {
                        *s.counts.entry(*b"ALCH").or_default() += count;
                    } else if let Some(sig) = sim.forms.sig(id) {
                        *s.counts.entry(sig).or_default() += count;
                    }
                    if let Some(c) = ex.condition {
                        s.conditions.entry(id).or_default().push(c);
                    }
                }
                s.total = Some(total);
            }
        }
        if let Some(rt) = world
            .get_resource::<ScriptState>()
            .and_then(|v| v.rt.as_ref())
        {
            s.quests = rt
                .game
                .quests
                .iter()
                .map(|(id, q)| (*id, (q.running, q.stage())))
                .collect();
            s.tomes
                .clone_from(&rt.game.oblivion_world.dlc.spell_tomes.used_tomes);
            s.gate = rt.game.oblivion_world.gates.active_gate_ref;
            if let Some(o) = &rt.game.player.oblivion {
                s.spells.clone_from(&o.known_spells);
                s.level = Some(i64::from(o.level));
                s.skills = Some(o.skills);
                s.attributes = Some(o.attributes);
            }
        }
        if let Some(stats) =
            world.get_resource::<crate::oblivion_actor_fire::OblivionActorFireStats>()
        {
            s.bow = Some((stats.launched, stats.npc_hits_player));
        }
        if let Some(rt) = world.get_resource::<OblivionMagicRuntime>() {
            s.charges.clone_from(&rt.item_instance_charges);
        }
        if let Some(Modal::Recharge(r)) = modal(world) {
            s.selected = r.selected_key.map(|k| (k.form_id, k.instance_key));
        }
        if let Some((hp, mp)) = interactions::live(world, |g| {
            use fnv_game::{actor_values as av, functions::actor_value};
            (
                actor_value(g, FormId::PLAYER_REF, av::HEALTH).ok(),
                g.player.oblivion.as_ref().map(|o| f64::from(o.magicka)),
            )
        }) {
            s.hp = hp;
            s.mp = mp;
        }
        s
    }
    pub(super) fn deltas(&self, now: &Self, id: &str, out: &mut Map<String, Value>) {
        macro_rules! delta {
            ($key:expr,$field:ident) => {
                if let Some((a, b)) = self.$field.zip(now.$field) {
                    out.insert($key.into(), json!(b - a));
                }
            };
        }
        let mut count = |key: &str, sig: &[u8; 4]| {
            if self.total.is_some() && now.total.is_some() {
                let get = |s: &Self| s.counts.get(sig).copied().unwrap_or_default();
                out.insert(key.into(), json!(get(now) - get(self)));
            }
        };
        match id {
            "take_all" => {
                delta!("player_delta", total);
            }
            "audio" => {
                if let Some((a, b)) = self.reverb.zip(now.reverb) {
                    out.insert("reverb_changed".into(), json!(b > a));
                }
            }
            "breath" => {
                delta!("air_delta", air);
            }
            "alchemy" => {
                count("ingredients_delta", b"INGR");
                count("potions_delta", b"ALCH");
            }
            "enchant" => count("gem_delta", b"SLGM"),
            "sigil" => count("sigils_delta", b"SGST"),
            "release" => count("arrows_delta", b"AMMO"),
            "buy" | "sell" | "bribe" | "train" | "spellmake" | "drop" => {
                delta!("gold_delta", gold);
                delta!("disposition_delta", disposition);
                delta!("inventory_delta", total);
                delta!("world_delta", created);
                if id == "spellmake" {
                    let learned = now.spells.iter().any(|k| !self.spells.contains(k));
                    out.insert("learned".into(), json!(learned));
                }
                if let Some((a, b)) = self.skills.zip(now.skills) {
                    out.insert(
                        "skill_delta".into(),
                        json!(a
                            .iter()
                            .zip(b)
                            .map(|(x, y)| i32::from(y) - i32::from(*x))
                            .sum::<i32>()),
                    );
                }
            }
            "level" => {
                delta!("level_delta", level);
                if let Some((a, b)) = self.attributes.zip(now.attributes) {
                    out.insert(
                        "attributes".into(),
                        json!(a.iter().zip(b).filter(|(x, y)| **x < *y).count()),
                    );
                }
            }
            "wait" | "sleep" | "travel" => {
                if let Some((a, b)) = self.hours.zip(now.hours) {
                    out.insert(
                        if id == "travel" {
                            "time_delta"
                        } else {
                            "hours"
                        }
                        .into(),
                        json!(((b - a) * 1000.).round() / 1000.),
                    );
                }
            }
            "npc_bow" => {
                delta!("hp_delta", hp);
                if let Some(((a, b), (c, d))) = self.bow.zip(now.bow) {
                    out.insert("npc_fire".into(), json!(c.saturating_sub(a)));
                    out.insert("incoming".into(), json!(d.saturating_sub(b)));
                }
            }
            "recharge" => {
                if let Some(k) = self.selected {
                    if let Some((a, b)) = self.charges.get(&k).zip(now.charges.get(&k)) {
                        out.insert("selected_delta".into(), json!(b - a));
                        if self.charges.len() > 1 && self.charges.keys().eq(now.charges.keys()) {
                            let other = self
                                .charges
                                .iter()
                                .filter(|(key, _)| **key != k)
                                .map(|(key, v)| (now.charges[key] - v).abs())
                                .sum::<f32>();
                            out.insert("other_delta".into(), json!(other));
                        }
                    }
                }
            }
            "repair" | "repair_expert" | "repair_enchanted" => {
                let mut changes = self.conditions.iter().filter_map(|(key, a)| {
                    let b = now.conditions.get(key)?;
                    (a.len() == 1 && b.len() == 1 && a != b).then(|| (a[0], b[0]))
                });
                if let Some((a, b)) = changes.next().filter(|_| changes.next().is_none()) {
                    out.insert("condition_before".into(), json!(a));
                    out.insert("condition_after".into(), json!(b));
                    out.insert("condition_delta".into(), json!(b - a));
                } else if id == "repair_enchanted"
                    && !self.conditions.is_empty()
                    && self.conditions == now.conditions
                {
                    out.insert("condition_delta".into(), json!(0.));
                }
            }
            name if name.starts_with("cast_") => {
                delta!("magicka_delta", mp);
                if name == "cast_Restoration"
                    && out
                        .get("hp_delta")
                        .and_then(Value::as_f64)
                        .is_none_or(|d| d <= 0.0)
                {
                    if let Some((a, b)) = self.hp.zip(now.hp).filter(|(a, b)| *b > *a) {
                        out.insert("hp_delta".into(), json!(b - a));
                    }
                }
                if let Some(((a, b, c), (x, y, z))) = self.render.zip(now.render) {
                    out.insert("shader_requests".into(), json!(x.saturating_sub(a)));
                    out.insert("shader_draws".into(), json!(y.saturating_sub(b)));
                    out.insert("summons".into(), json!(z.saturating_sub(c)));
                }
            }
            _ => {}
        }
    }
}

fn modal(world: &World) -> Option<&Modal> {
    world
        .get_resource::<OblivionSubmenuOverlay>()?
        .active
        .as_ref()
}

pub(super) fn place(world: &World) -> Option<String> {
    let l = world.get_resource::<nvf_play::Location>()?;
    let index = &world.get_resource::<nvf_play::PlayWorld>()?.0.index;
    if let Some(id) = l.interior {
        let c = index.cells.get(&id)?;
        return c.edid.clone().or_else(|| c.name.clone());
    }
    let ws = index.worldspaces.get(&l.world)?;
    let [x, y, _] = world.get_resource::<Player>()?.feet;
    let side = nvf_play::pipboy::data::model::CELL;
    let cell = ws
        .grid
        .get(&((x / side).floor() as i32, (y / side).floor() as i32))
        .and_then(|id| index.cells.get(id));
    cell.and_then(|c| c.name.clone().or_else(|| c.edid.clone()))
        .or_else(|| ws.edid.clone())
}

pub(super) fn observe(world: &mut World, id: &str, out: &mut Map<String, Value>) {
    macro_rules! put {
        ($key:expr,$val:expr) => {{
            out.insert($key.into(), json!($val));
        }};
    }
    if let Some(place) = place(world) {
        put!("place", place);
    }
    if let Some(c) = world
        .get_resource::<nvf_play::phys::PhysState>()
        .and_then(|p| p.player.as_ref())
    {
        put!("grounded", c.grounded);
        put!("swimming", c.swimming);
    }
    let sneaking = world
        .get_resource::<nvf_play::control::PlayerControl>()
        .map(|c| c.sneak)
        .or_else(|| {
            world
                .get_resource::<nvf_play::player::Controls>()
                .map(|c| c.sneaking)
        });
    if let Some(sneaking) = sneaking {
        put!("sneaking", sneaking);
    }
    if id == "goodsprings" {
        return;
    }
    if let Some(b) = world.get_resource::<nvf_play::drowning::PlayerBreath>() {
        put!("submerged", b.under());
    }
    if let Some(hud) = world.get_resource::<crate::oblivion_hud::OblivionHudState>() {
        if let Some(s) = hud.sneak {
            let hidden = matches!(s, nvf_play::hud::Sneak::Hidden);
            put!("detected", !hidden);
            if hud.shown {
                put!("eye", if hidden { "closed" } else { "open" });
            }
        }
        if let Some(a) = hud.activator.as_ref().filter(|_| hud.shown) {
            put!("label_chars", a.name.chars().count());
        }
    }
    if let Some(c) = world
        .get_resource::<crate::oblivion_combat::OblivionCombatState>()
        .filter(|_| matches!(id, "draw" | "sword" | "melee" | "release"))
    {
        use fnv_combat::oblivion::{
            bow_draw_tension, OblivionWeaponKind as Kind, BOW_FULL_DRAW_SECS,
        };
        put!("bow", c.active_weapon_kind() == Kind::Bow);
        put!("sword", is_sword_receipt_weapon(c.active_weapon_kind()));
        put!("shield", c.shield.is_some());
        if let Some(secs) = c.bow_draw_secs {
            put!("tension", bow_draw_tension(secs, BOW_FULL_DRAW_SECS));
        }
        if let Some(ctrl) = world.get_resource::<nvf_play::control::PlayerControl>() {
            put!(
                "pov",
                if ctrl.pov == nvf_play::control::Pov::First {
                    1
                } else {
                    3
                }
            );
        }
    }
    if id == "intro" {
        if let Some(intro) = world.get_resource::<nvf_play::intro::Intro>() {
            let decoded = intro.decoded_frames();
            let presented = intro.presented_frames();
            if decoded > 0 || presented > 0 || intro.was_skipped().is_some() {
                put!("decoded", decoded);
                put!("presented", presented);
                if let Some(skipped) = intro.was_skipped() {
                    put!("skipped", skipped);
                }
            }
        }
    }
    if id == "mq01_valen" {
        if let Some(g) = world
            .get_resource::<ScriptState>()
            .and_then(|s| s.rt.as_ref())
            .map(|rt| &rt.game)
        {
            if let Some(line) = g.speech.iter().find(|v| v.speaker == FormId(0x1fc43)) {
                put!("speaker", format!("{:08X}", line.speaker.0));
                if let Some(info) = g.data.infos.get(&line.info) {
                    put!("line_chars", info.response_chars.iter().sum::<usize>());
                }
            }
        }
    }
    if id == "mq01_uriel" {
        if let Some(ai) = world.get_resource::<crate::ai::OblivionAiSystemState>() {
            let in_cell = |key| {
                ai.npcs
                    .get(&FormId(key))
                    .filter(|n| !n.is_dead && n.cell_id == ai.player_cell_id)
            };
            put!(
                "blades",
                [0x32a15, 0x32a16, 0x32a17]
                    .iter()
                    .filter(|key| in_cell(**key).is_some())
                    .count()
            );
            if let Some(u) = in_cell(0x32a18) {
                put!("actor", format!("{:08X}", u.form_id.0));
                put!(
                    "arrival",
                    u.reported_goal_met_pkg.is_some()
                        && u.reported_goal_met_pkg == u.authoritative_package_id
                );
            }
        }
    }
    if race_open(world) {
        put!("screen", "RaceMenu");
    }
    let mut dlg_actor = None;
    if let Some(rt) = world
        .get_resource::<ScriptState>()
        .and_then(|s| s.rt.as_ref())
    {
        if id.starts_with("mq01_")
            && rt
                .game
                .quests
                .contains_key(&fnv_game::oblivion_chargen::QUEST_MQ01)
        {
            put!("quest", "MQ01");
        }
        if let Some(d) = &rt.game.dialogue {
            put!("topics", d.choices.len());
            put!("speaker", format!("{:08X}", d.actor.0));
            if let Some(line) = d
                .line
                .as_ref()
                .and_then(|l| rt.game.data.infos.get(&l.info))
            {
                put!("greeting_chars", line.response_chars.iter().sum::<usize>());
            }
            dlg_actor = Some(d.actor);
        }
    }
    if let Some(actor) = dlg_actor {
        let visible = world
            .query_filtered::<(&nvf_play::RefVisual, &ViewVisibility), With<Mesh3d>>()
            .iter(world)
            .any(|(r, v)| r.0 == actor.0 && v.get());
        if id == "greeting" {
            put!("speaker_visible", visible);
        }
        if id == "portrait" {
            put!("face_visible", visible);
            let eye = world.get_resource::<Player>().map(|p| Vec3::from(p.eye()));
            let npc_pos = world
                .get_resource::<SimState>()
                .and_then(|s| s.refs.get(actor))
                .map(|r| Vec3::from(r.pos));
            let occluded = match (
                eye,
                npc_pos,
                world.get_resource_mut::<nvf_play::phys::PhysState>(),
            ) {
                (Some(eye), Some(pos), Some(mut phys)) => {
                    let target = pos + Vec3::Z * 110.;
                    let delta = target - eye;
                    let dist = delta.length();
                    dist > 1.
                        && phys
                            .ray(
                                eye.into(),
                                (delta / dist).into(),
                                dist - 8.,
                                fnv_phys::Filter {
                                    no_actors: true,
                                    ..default()
                                },
                            )
                            .is_some()
                }
                _ => false,
            };
            put!("occluded", occluded);
        }
    }
    if let Some(t) = world
        .get_resource::<nvf_play::activate::Target>()
        .and_then(|t| t.0.as_ref())
    {
        put!("target", format!("{:08X}", t.form_id));

        if let Some(sim) = world.get_resource::<SimState>() {
            if let Some(sig) = sim
                .refs
                .get(FormId(t.form_id))
                .and_then(|r| sim.forms.sig(r.base))
            {
                put!("signature", String::from_utf8_lossy(&sig));
            }
        }
    }
    if let Some(m) = world.get_resource::<nvf_play::menu::ActiveMenu>() {
        use nvf_play::menu::model::{Mode, Side};
        if let Some(menu) = &m.0 {
            match menu.mode {
                Mode::Inventory => {
                    if world
                        .get_resource::<OblivionMenuState>()
                        .is_some_and(|s| s.tab == crate::oblivion_menu::OblivionTab::Inventory)
                    {
                        put!("screen", "inventory");
                        put!("rows", menu.list(Side::Player).rows.len());
                    }
                }
                Mode::Container(r) => {
                    put!("screen", "container");
                    put!("target", format!("{:08X}", r.0));
                    put!("remaining", menu.list(Side::Container).rows.len());
                }
                Mode::Barter(_) => put!("screen", "barter"),
            }
        }
        if id == "exit" {
            put!("closed", m.0.is_none());
        }
    }
    match modal(world) {
        Some(Modal::Persuasion(p)) => {
            put!("wedges", p.used_this_round.len());
            put!("action_disposition_delta", p.action_disposition_delta);
        }
        Some(Modal::Spellmaking(a)) => {
            put!("index", a.known_scroll);
            put!("selected", a.selected_known);
        }
        Some(Modal::Scroll(b)) | Some(Modal::Book(b)) => {
            put!(
                "text_chars",
                b.pages.iter().map(|p| p.chars().count()).sum::<usize>()
            );
        }
        Some(Modal::Alchemy(a)) => {
            put!("index", a.ing_scroll);
            put!("selected", a.selected_ing);
        }
        Some(Modal::Repair(r)) if id == "repair_enchanted" => {
            let refused = r.status.as_deref().is_some_and(|s| {
                s.contains("Journeyman Armorer") || s.contains("enchanted skipped")
            });
            put!("refused", refused);
        }
        Some(Modal::Enchanting(e)) if id == "enchant" => {
            let enchanted = e
                .status
                .as_deref()
                .is_some_and(|s| s.starts_with("Enchanted '"));
            put!("enchanted", enchanted);
            if enchanted {
                let prefix = format!("Enchanted '{}'", e.item_name);
                put!(
                    "name_equal",
                    e.status.as_deref().is_some_and(|s| s.starts_with(&prefix))
                );
            }
        }
        _ => {}
    }
    if id == "swim" {
        let fog = world
            .query::<&bevy::pbr::DistanceFog>()
            .iter(world)
            .next()
            .is_some();
        put!("fog", fog);
    }
    if id == "stairs" {
        if let (Some(feet), Some(mut phys)) = (
            world.get_resource::<Player>().map(|p| p.feet),
            world.get_resource_mut::<nvf_play::phys::PhysState>(),
        ) {
            if let Some(floor) = phys.ground_below(feet, 20., 100.) {
                put!("penetration", floor.point[2] - feet[2] > 8.0);
            }
        }
    }
    if id == "bindings" {
        if let Some(bindings) = world.get_resource::<nvf_play::bindings::Bindings>() {
            let defaults = nvf_play::bindings::Bindings::game_defaults();
            put!(
                "defaults",
                (bindings.mouse_sensitivity - defaults.mouse_sensitivity).abs() < 1e-4
                    && bindings.invert_y == defaults.invert_y
                    && bindings.always_run_by_default == defaults.always_run_by_default
            );
        }
    }
    if id == "spellmake" {
        if let (Some(magic), Some(actor)) = (
            world.get_resource::<OblivionMagicRuntime>(),
            world
                .get_resource::<ScriptState>()
                .and_then(|s| s.rt.as_ref())
                .and_then(|rt| rt.game.player.oblivion.as_ref()),
        ) {
            if let Some(spell) = magic
                .custom_spells
                .values()
                .find(|s| actor.known_spells.contains(&s.form_id))
            {
                let school = spell
                    .effects
                    .first()
                    .and_then(|e| magic.data.as_ref()?.effect_by_sig(e.effect_sig))
                    .map(|m| m.school);
                let req = match spell.mastery {
                    fnv_game::oblivion_rpg::MasteryTier::Novice => 0,
                    fnv_game::oblivion_rpg::MasteryTier::Apprentice => 25,
                    fnv_game::oblivion_rpg::MasteryTier::Journeyman => 50,
                    fnv_game::oblivion_rpg::MasteryTier::Expert => 75,
                    fnv_game::oblivion_rpg::MasteryTier::Master => 100,
                };
                let skilled = school.is_some_and(|sc| actor.skill(sc.as_skill()) >= req);
                let affordable = actor.max_magicka() >= spell.cost as f32;
                put!("castable", skilled && affordable);
            }
        }
    }
    if let Some(g) = world
        .get_resource::<nvf_play::grab::GrabState>()
        .filter(|_| id == "grab")
    {
        put!("held", g.held.is_some());
        if let Some(h) = &g.held {
            put!("distance", h.distance);
        }
    }
    if let Some(l) = world
        .get_resource::<nvf_play::lockpick::LockpickScreen>()
        .and_then(|l| l.0.as_ref())
    {
        put!("practice", l.practice);
        if let Some(t) = &l.oblivion {
            put!(
                "pinned",
                t.session.tumblers_set.iter().filter(|x| **x).count()
            );
        }
        if let Some(sim) = world.get_resource::<SimState>() {
            if let Some(lock) = sim.world.peek(l.reference).and_then(|r| r.lock.as_ref()) {
                put!("unlocked", !lock.locked);
            }
        }
    }
    if let Some(inv) = world
        .get_resource::<SimState>()
        .and_then(|s| s.world.peek(FormId::PLAYER_REF))
        .and_then(|p| p.inventory.as_ref())
    {
        put!(
            "hammer_present",
            inv.count(fnv_game::oblivion_chargen::MISC_REPAIR_HAMMER) > 0
        );
    }
    if let Some(wheel) = world
        .get_resource::<crate::oblivion_menu::hotkey_wheel::HotkeyWheelState>()
        .filter(|_| id.starts_with("hotkey"))
    {
        put!("slot", wheel.selected_slot + 1);
        put!("bound", wheel.selected_entry().is_some());
    }
    if matches!(id, "journal" | "local" | "world") {
        let local_cache =
            world.get_resource::<crate::oblivion_menu::journal_map::OblivionLocalMapCache>();
        let snap = crate::oblivion_menu::journal_map::read_snapshot_with_local(
            world.get_resource(),
            world.get_resource(),
            world.get_resource(),
            world.get_resource(),
            world.get_resource(),
            world.get_resource(),
            world
                .get_resource::<OblivionMenuState>()
                .and_then(|m| m.active_quest),
            local_cache,
        );
        put!("active", snap.quests.iter().any(|q| q.is_active));
        if let Some(q) = snap.quests.iter().find(|q| q.is_active) {
            put!("objective_chars", q.log_text.chars().count());
        }
        put!("markers", snap.markers.len());
        if id == "local" {
            let valid = snap.local_player_u.is_finite()
                && snap.local_player_v.is_finite()
                && (0.0..=1.0).contains(&snap.local_player_u)
                && (0.0..=1.0).contains(&snap.local_player_v);
            put!("player_marker", valid);
            let tiles = local_cache
                .map(crate::oblivion_menu::journal_map::OblivionLocalMapCache::tile_count)
                .unwrap_or_else(|| usize::from(snap.local_outline.is_some()));
            put!("tiles", tiles);
        } else if id == "world" {
            let valid = snap.player_u.is_finite()
                && snap.player_v.is_finite()
                && (0.0..=1.0).contains(&snap.player_u)
                && (0.0..=1.0).contains(&snap.player_v);
            put!("player_marker", valid);
        }
    }
}

#[test]
fn expense_and_projectile_receipts_use_differences() {
    let before = Sample {
        gold: Some(15),
        total: Some(4),
        bow: Some((9, 5)),
        hp: Some(80.),
        ..default()
    };
    let after = Sample {
        gold: Some(10),
        total: Some(6),
        bow: Some((10, 5)),
        hp: Some(80.),
        ..default()
    };
    let mut out = Map::new();
    before.deltas(&after, "buy", &mut out);
    assert_eq!(out["gold_delta"], -5);
    assert_eq!(out["inventory_delta"], 2);
    before.deltas(&after, "npc_bow", &mut out);
    assert_eq!(out["incoming"], 0);
    assert_eq!(out["npc_fire"], 1);
    assert_eq!(out["hp_delta"], 0.);
}

pub(super) fn saved(world: &World, prefix: &str) -> bool {
    world
        .get_resource::<nvf_play::save::SaveLog>()
        .is_some_and(|log| {
            log.0.iter().any(|s| {
                s.strip_prefix(prefix).is_some_and(|path| {
                    Path::new(path)
                        .file_name()
                        .is_some_and(|f| f == "t141.nvfsave")
                })
            })
        })
}

pub(super) fn movement(
    r: Option<Res<ProbeRunner>>,
    target: Option<Res<nvf_play::activate::Target>>,
    intent: Option<ResMut<nvf_play::player::MoveIntent>>,
) {
    let (Some(r), Some(mut intent)) = (r, intent) else {
        return;
    };
    if r.stage != StepStage::Drive {
        return;
    }
    match r.request.steps[r.cursor].id.as_str() {
        "opened" | "door_collision" if (70..105).contains(&r.ticks) => {
            if matches!(r.paired_door, scene::PairedDoorState::Active { .. })
                && r.survey.has_active_door()
                && !r.survey.door_subject_invalidated()
            {
                intent.forward = 1.;
                intent.walk = false;
            }
        }
        "goodsprings" => {
            let prompted = target
                .as_deref()
                .and_then(|t| t.0.as_ref())
                .is_some_and(nvf_play::activate::Targeted::prompted);
            if prompted && r.ticks >= 10 && !r.ticks.is_multiple_of(20) {
                intent.forward = 0.;
            } else {
                intent.forward = 1.;
                intent.walk = true;
            }
        }
        "walk" | "stairs" | "run" | "swim" | "audio" | "wall" => {
            intent.forward = 1.;
            intent.walk = !matches!(r.request.steps[r.cursor].id.as_str(), "run" | "audio" | "wall");
        }
        "jump" => intent.jump = r.ticks == 0,
        _ => {}
    }
}

/// Keep walking until the real activation picker reports a usable prompt.
/// Scans all loaded exterior cells (3x3) or current interior, prefers clear
/// line-of-sight non-hostile interactables within reach, and cycles aim
/// heights calmly so the crosshair settles on the target.
pub(super) fn aim_nearest_activatable(world: &mut World, tick: u16) {
    let Some((eye, feet)) = world
        .get_resource::<Player>()
        .map(|p| (Vec3::from(p.eye()), Vec3::from(p.feet)))
    else {
        return;
    };

    let (Some(sim), Some(play), Some(loc)) = (
        world.get_resource::<SimState>(),
        world.get_resource::<nvf_play::PlayWorld>(),
        world.get_resource::<nvf_play::Location>(),
    ) else {
        return;
    };
    let mut cells = Vec::new();
    if let Some(id) = loc.interior {
        cells.push(FormId(id));
    } else {
        let side = nvf_play::pipboy::data::model::CELL;
        let cx = (feet.x / side).floor() as i32;
        let cy = (feet.y / side).floor() as i32;
        if let Some(ws) = play.0.index.worldspaces.get(&loc.world) {
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if let Some(&cid) = ws.grid.get(&(cx + dx, cy + dy)) {
                        cells.push(FormId(cid));
                    }
                }
            }
        }
    }
    let script = world.get_resource::<ScriptState>();
    let mut candidates = cells
        .into_iter()
        .flat_map(|cell| sim.refs.by_cell.get(&cell).into_iter().flatten())
        .filter_map(|&id| {
            let r = sim.refs.get(id)?;
            let pos = Vec3::from(sim.world.peek(id).map_or(r.pos, |s| s.pos));
            let hdist = (pos.x - feet.x).hypot(pos.y - feet.y);
            let dz = (pos.z - feet.z).abs();
            if id == FormId::PLAYER_REF
                || !(8.0..=900.0).contains(&hdist)
                || dz > 160.0
                || matches!(sim.forms.sig(r.base).as_ref(), Some(b"STAT" | b"MSTT"))
                || sim.world.lock_of(id).is_some_and(|l| l.locked)
                || !nvf_play::activate::drawn(sim, script, id.0)
            {
                return None;
            }
            let (_, action) = nvf_play::activate::describe(sim, play.0.index, id.0)?;
            if matches!(
                action,
                nvf_play::activate::Action::Hostile
                    | nvf_play::activate::Action::Inaccessible
                    | nvf_play::activate::Action::Locked { .. }
            ) {
                return None;
            }
            let kind_bias = match sim.forms.sig(r.base).as_ref() {
                Some(b"CONT" | b"DOOR") => 0,
                _ => 1,
            };
            Some((id.0, kind_bias, hdist, pos))
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.2.total_cmp(&b.2)));
    let chosen = {
        let mut chosen = candidates.first().map(|c| (c.0, c.3));
        if let Some(mut phys) = world.get_resource_mut::<nvf_play::phys::PhysState>() {
            let skip = usize::from(tick / 60) % candidates.len().clamp(1, 6);
            if let Some(clear) = candidates.iter().skip(skip).find(|(_, _, _, pos)| {
                let target = Vec3::new(pos.x, pos.y, pos.z + 36.);
                let delta = target - eye;
                let dist = delta.length();
                dist <= 16.
                    || phys
                        .ray(
                            eye.into(),
                            (delta / dist).into(),
                            (dist - 36.).max(1.),
                            fnv_phys::Filter {
                                no_actors: true,
                                ..default()
                            },
                        )
                        .is_none()
            }) {
                chosen = Some((clear.0, clear.3));
            } else if let Some(fb) = candidates.get(skip) {
                chosen = Some((fb.0, fb.3));
            }
        }
        chosen
    };
    if let Some((_, pos)) = chosen {
        let z = [36., 18., 56., 4.][usize::from(tick / 20) % 4];
        let (heading, pitch) =
            nvf_play::dialogue_look::aim(eye.to_array(), [pos.x, pos.y, pos.z + z]);
        if tick >= 60 && tick.is_multiple_of(30) {
            super::play::stage_view(world, pos, z, (tick / 30) * 6);
            return;
        }
        let mut player = world.resource_mut::<Player>();
        player.heading = heading;
        player.pitch = pitch;
    }
}

pub(super) fn activate(world: &mut World) -> bool {
    use fnv_sim::world::Outcome;
    use nvf_play::script::{activate_by_hand, ByHand};
    let Some(id) = world
        .get_resource::<nvf_play::activate::Target>()
        .and_then(|t| t.0.as_ref())
        .filter(|t| t.prompted())
        .map(|t| t.form_id)
    else {
        return false;
    };
    if !world.contains_resource::<ScriptState>() {
        return false;
    }
    world.resource_scope(|world, mut script: Mut<ScriptState>| {
        let Some(mut sim) = world.get_resource_mut::<SimState>() else {
            return false;
        };
        match activate_by_hand(Some(&mut script), &mut sim, id) {
            Ok(ByHand::Default(a)) => !matches!(
                a.outcome,
                Outcome::Disabled | Outcome::Locked { .. } | Outcome::NoDefault { .. }
            ),
            Ok(ByHand::Refused) | Err(_) => false,
            Ok(_) => true,
        }
    })
}

/// Returns `true` only when an attributable DLC quest state transition occurred between
/// `initial` and `current` (newly started/progressed, `running` flipped `false -> true`,
/// or `stage` changed). An unchanged already-running quest with a positive stage returns `false`.
fn dlc_quest_event_observed(
    initial: Option<&(bool, i32)>,
    current: Option<&(bool, i32)>,
) -> bool {
    let Some(&(now_running, now_stage)) = current else {
        return false;
    };
    match initial {
        None => now_running || now_stage > 0,
        Some(&(init_running, init_stage)) => {
            (!init_running && now_running) || now_stage != init_stage
        }
    }
}

pub(super) fn quest_events(
    world: &World,
    id: &str,
    initial: &Sample,
    now: &Sample,
    gate: &mut Option<FormId>,
    out: &mut Map<String, Value>,
) {
    use fnv_game::oblivion_dlc::*;
    let Some(rt) = world
        .get_resource::<ScriptState>()
        .and_then(|s| s.rt.as_ref())
    else {
        return;
    };
    let game = &rt.game;
    let gates = &game.oblivion_world.gates;
    if id == "gate" {
        *gate = now.gate;
        let plane = world
            .get_resource::<nvf_play::Location>()
            .is_some_and(|l| gates.active_world == Some(FormId(l.world)));
        out.insert("plane".into(), json!(plane));
        out.insert(
            "entered".into(),
            json!(plane && now.gate.is_some() && initial.gate != now.gate),
        );
    }
    if id == "return" {
        if let Some(loc) = world.get_resource::<nvf_play::Location>() {
            if let Some(ws) = world
                .get_resource::<nvf_play::PlayWorld>()
                .and_then(|p| p.0.index.worldspaces.get(&loc.world))
            {
                out.insert("world".into(), json!(ws.edid));
            }
        }
        out.insert(
            "gate_closed".into(),
            json!(gate.is_some_and(|key| gates.closed_gates.contains(&key))),
        );
    }
    let Some(stem) = id.strip_prefix("dlc_") else {
        return;
    };
    let Some(i) = dlc_mod_index(game.data, &format!("{stem}.esp")) else {
        return;
    };
    let plugin = &game.data.load_order[usize::from(i)];
    out.insert("plugin".into(), json!(plugin));
    if plugin.eq_ignore_ascii_case(PLUGIN_SPELL_TOMES) {
        let used = now.tomes.difference(&initial.tomes).next().is_some();
        out.insert("event_observed".into(), json!(used));
        out.insert(
            "tome_learned".into(),
            json!(used && now.spells.iter().any(|s| !initial.spells.contains(s))),
        );
        return;
    }
    let quest = if plugin.eq_ignore_ascii_case("DLCShiveringIsles.esp") {
        Some(QUST_SE01_DOOR)
    } else {
        [
            QUST_ND_PILGRIM,
            QUST_BATTLEHORN,
            QUST_FROSTCRAG,
            QUST_HORSE_ARMOR,
            QUST_MEHRUNES_RAZOR,
            QUST_ORRERY,
            QUST_THIEVES_DEN,
            QUST_VILE_LAIR,
        ]
        .into_iter()
        .find(|q| q.plugin.eq_ignore_ascii_case(plugin))
        .and_then(|q| q.resolve_in(game.data))
    };
    if let Some(key) = quest {
        let initial_q = initial.quests.get(&key);
        let active = now.quests.get(&key);
        let is_running = active.is_some_and(|v| v.0);
        out.insert("quest_active".into(), json!(is_running));
        out.insert(
            "event_observed".into(),
            json!(dlc_quest_event_observed(initial_q, active)),
        );
    }
}

#[test]
fn dlc_quest_event_observed_rejects_unchanged_running_quest() {
    // Negative control: an already-running quest with positive stage whose before and after
    // snapshots are identical must NOT report event_observed = true.
    assert!(!dlc_quest_event_observed(Some(&(true, 10)), Some(&(true, 10))));
    assert!(!dlc_quest_event_observed(Some(&(false, 0)), Some(&(false, 0))));
    assert!(!dlc_quest_event_observed(None, Some(&(false, 0))));
    assert!(!dlc_quest_event_observed(Some(&(true, 10)), None));

    // Positive controls: attributable transitions between before and after snapshots.
    assert!(dlc_quest_event_observed(Some(&(false, 0)), Some(&(true, 0))));
    assert!(dlc_quest_event_observed(Some(&(true, 10)), Some(&(true, 20))));
    assert!(dlc_quest_event_observed(None, Some(&(true, 0))));
    assert!(dlc_quest_event_observed(None, Some(&(false, 10))));
}

#[test]
fn saving_and_loading_require_distinct_confirmations() {
    let mut world = World::new();
    assert!(!saved(&world, "Saved "));
    world.insert_resource(nvf_play::save::SaveLog(vec![
        "Saved another.nvfsave".into(),
        "Loaded t141.nvfsave".into(),
    ]));
    assert!(saved(&world, "Loaded "));
    assert!(!saved(&world, "Saved "));
    world
        .resource_mut::<nvf_play::save::SaveLog>()
        .0
        .push("Saved t141.nvfsave".into());
    assert!(saved(&world, "Saved "));
}

#[test]
fn recharge_tracks_same_base_different_instances() {
    let first = (FormId(7), 1);
    let second = (FormId(7), 2);
    let a = Sample {
        selected: Some(second),
        charges: BTreeMap::from([(first, 4.), (second, 1.)]),
        ..default()
    };
    let b = Sample {
        charges: BTreeMap::from([(first, 4.), (second, 6.)]),
        ..default()
    };
    let mut out = Map::new();
    a.deltas(&b, "recharge", &mut out);
    assert_eq!(out["selected_delta"], 5.);
    assert_eq!(out["other_delta"], 0.);
    out.clear();
    a.deltas(&Sample::default(), "recharge", &mut out);
    assert!(out.is_empty());
}

#[test]
fn movement_does_not_claim_activation_with_no_target() {
    let mut world = World::new();
    world.insert_resource(nvf_play::activate::Target(None));
    assert!(!activate(&mut world));
}

#[test]
fn repair_enchanted_emits_zero_delta_when_conditions_unchanged() {
    let before = Sample {
        conditions: BTreeMap::from([(FormId(0x1234), vec![0.5])]),
        ..default()
    };
    let after = before.clone();
    let mut out = Map::new();
    before.deltas(&after, "repair_enchanted", &mut out);
    assert_eq!(out["condition_delta"], 0.);
}

#[test]
fn w8_monotonic_calendar_hours_handles_midnight_month_and_year_rollovers() {
    use fnv_sim::clock::Calendar;
    let before_midnight = Calendar {
        year: 433.0,
        month: 7.0,
        day: 27.0,
        hour: 23.5,
        days_passed: 1.0,
    };
    let after_midnight = Calendar {
        year: 433.0,
        month: 7.0,
        day: 28.0,
        hour: 0.5,
        days_passed: 2.0,
    };
    let delta = monotonic_calendar_hours(after_midnight) - monotonic_calendar_hours(before_midnight);
    assert!((delta - 1.0).abs() < 1e-6, "1h wait across midnight got {delta}");

    // Month rollover (Feb 28 23:00 -> Mar 1 00:00).
    let feb28 = Calendar {
        year: 433.0,
        month: 1.0,
        day: 28.0,
        hour: 23.0,
        days_passed: 10.0,
    };
    let mar1 = Calendar {
        year: 433.0,
        month: 2.0,
        day: 1.0,
        hour: 0.0,
        days_passed: 11.0,
    };
    assert!((monotonic_calendar_hours(mar1) - monotonic_calendar_hours(feb28) - 1.0).abs() < 1e-6);

    // Year rollover (Dec 31 23:00 -> Jan 1 00:00).
    let dec31 = Calendar {
        year: 433.0,
        month: 11.0,
        day: 31.0,
        hour: 23.0,
        days_passed: 50.0,
    };
    let jan1 = Calendar {
        year: 434.0,
        month: 0.0,
        day: 1.0,
        hour: 0.0,
        days_passed: 51.0,
    };
    assert!((monotonic_calendar_hours(jan1) - monotonic_calendar_hours(dec31) - 1.0).abs() < 1e-6);
}

/// Strict 1H blade sword receipt predicate: accepts `OblivionWeaponKind::Blade1H` only
/// (never `Blade2H`, `Bow`, `Blunt1H`, or `HandToHand`).
fn is_sword_receipt_weapon(kind: fnv_combat::oblivion::OblivionWeaponKind) -> bool {
    kind == fnv_combat::oblivion::OblivionWeaponKind::Blade1H
}

#[cfg(test)]
#[test]
fn w9_r3_sword_receipt_accepts_only_blade1h_and_rejects_blade2h_and_bow() {
    use fnv_combat::oblivion::OblivionWeaponKind as Kind;
    assert!(is_sword_receipt_weapon(Kind::Blade1H));
    assert!(!is_sword_receipt_weapon(Kind::Blade2H));
    assert!(!is_sword_receipt_weapon(Kind::Bow));
    assert!(!is_sword_receipt_weapon(Kind::Blunt1H));
    assert!(!is_sword_receipt_weapon(Kind::HandToHand));
}

#[cfg(test)]
#[test]
fn w10_magicka_delta_captures_cast_cost_before_regen() {
    // Positive control: cast cost (11.5) observed on the cast tick is preserved as -11.5
    // even when Willpower regen later refills magicka back to 100.0 (or higher).
    let delta = effective_cast_magicka_delta(Some(11.5), Some(100.0), Some(100.0));
    assert_eq!(delta, Some(-11.5));
    let delta_over = effective_cast_magicka_delta(Some(14.0), Some(90.0), Some(95.0));
    assert_eq!(delta_over, Some(-14.0));

    // Negative control: uncast spell (no observed spend) reports 0.0 when magicka is unchanged.
    let uncast = effective_cast_magicka_delta(None, Some(100.0), Some(100.0));
    assert_eq!(uncast, Some(0.0));
    let zero_spend = effective_cast_magicka_delta(Some(0.0), Some(100.0), Some(100.0));
    assert_eq!(zero_spend, Some(0.0));
}

#[cfg(test)]
#[test]
fn w10_r2_travel_arrival_requires_matching_completion_and_rejects_unrelated_movement_or_wrong_dest() {
    use nvf_play::pipboy::data::travel::FastTravelArrivalRecord;

    let selected = SelectedTravelDestination {
        marker_ref: FormId(0x0010_0050),
        dest_cell: Some(0x0000_9901),
        dest_grid_cell: Some(0x0000_9901),
        dest_world: Some(0x0000_003C),
        dest_feet: [150.0, 0.0, 10.0],
        baseline_seq: 4,
    };

    let ext_grid = std::collections::BTreeMap::from([
        ((0, 0), 0x0000_9901u32),
        ((-1, 0), 0x0000_9902u32),
        ((0, -1), 0x0000_9903u32),
    ]);
    let ext_loc = nvf_play::Location {
        world: 0x0000_003C,
        interior: None,
    };
    let obs_arrived_feet = Some([155.0, 4.0, 10.0]);
    let obs_border_feet = Some([155.0, -4.0, 10.0]);
    let obs_origin_feet = Some([-2500.0, 0.0, 10.0]);
    let obs_arrived =
        observe_live_travel_location(Some(&ext_loc), obs_arrived_feet, Some(&ext_grid));
    assert_eq!(obs_arrived.world, Some(0x0000_003C));
    assert_eq!(obs_arrived.interior, None);
    assert_eq!(obs_arrived.cell, Some(0x0000_9901));

    // Negative control 1: unrelated 2000u player movement with NO new fast-travel completion
    // (None or stale seq <= baseline_seq) MUST return false (and Sample::deltas must NOT
    // synthesize `arrived` from displacement!).
    assert!(
        !travel_arrival_confirmed(Some(&selected), None, obs_arrived, obs_arrived_feet, false),
        "missing fast-travel completion must never report arrived=true"
    );
    let stale_completion = FastTravelArrivalRecord {
        seq: 4,
        dest_cell: Some(0x0000_9901),
        dest_world: Some(0x0000_003C),
        dest_feet: [150.0, 0.0, 10.0],
        observed_hours_advanced: Some(1.0),
    };
    assert!(
        !travel_arrival_confirmed(
            Some(&selected),
            Some(&stale_completion),
            obs_arrived,
            obs_arrived_feet,
            false
        ),
        "stale completion seq <= baseline_seq must return false"
    );
    let before = Sample {
        feet: Some([0.0, 0.0, 0.0]),
        hours: Some(10.0),
        ..default()
    };
    let after = Sample {
        feet: Some([2000.0, 0.0, 0.0]),
        hours: Some(10.0),
        ..default()
    };
    let mut delta_out = Map::new();
    before.deltas(&after, "travel", &mut delta_out);
    assert!(
        !delta_out.contains_key("arrived"),
        "Sample::deltas must never infer travel arrival from raw displacement"
    );

    // Negative control 2: new completion to a WRONG destination (different cell or far pos)
    // MUST return false.
    let wrong_cell = FastTravelArrivalRecord {
        seq: 5,
        dest_cell: Some(0x0000_9999),
        dest_world: Some(0x0000_003C),
        dest_feet: [150.0, 0.0, 10.0],
        observed_hours_advanced: Some(2.0),
    };
    assert!(
        !travel_arrival_confirmed(
            Some(&selected),
            Some(&wrong_cell),
            obs_arrived,
            obs_arrived_feet,
            false
        ),
        "completion to a wrong destination cell must return false"
    );
    let wrong_coords = FastTravelArrivalRecord {
        seq: 5,
        dest_cell: Some(0x0000_9901),
        dest_world: Some(0x0000_003C),
        dest_feet: [1200.0, 0.0, 10.0],
        observed_hours_advanced: Some(2.0),
    };
    assert!(
        !travel_arrival_confirmed(
            Some(&selected),
            Some(&wrong_coords),
            obs_arrived,
            obs_arrived_feet,
            false
        ),
        "completion far from selected destination coordinates must return false"
    );

    // Negative control 3: matching dispatch record (`seq > baseline_seq`, matching destination),
    // BUT live player remained at origin (dispatched trip failed to move player!), stuck in
    // an interior, wrong exterior cell, or still loading -> MUST return false!
    let valid_nearby = FastTravelArrivalRecord {
        seq: 5,
        dest_cell: Some(0x0000_9901),
        dest_world: Some(0x0000_003C),
        dest_feet: [150.0, 0.0, 10.0],
        observed_hours_advanced: Some(0.25),
    };
    let obs_origin =
        observe_live_travel_location(Some(&ext_loc), obs_origin_feet, Some(&ext_grid));
    assert_eq!(obs_origin.cell, Some(0x0000_9902));
    assert!(
        !travel_arrival_confirmed(
            Some(&selected),
            Some(&valid_nearby),
            obs_origin,
            obs_origin_feet,
            false
        ),
        "matching dispatch record with unchanged origin player position must return false"
    );
    let stuck_in_interior = observe_live_travel_location(
        Some(&nvf_play::Location {
            world: 0x0000_003C,
            interior: Some(0x0000_1111),
        }),
        obs_arrived_feet,
        Some(&ext_grid),
    );
    assert!(
        !travel_arrival_confirmed(
            Some(&selected),
            Some(&valid_nearby),
            stuck_in_interior,
            obs_arrived_feet,
            false
        ),
        "exterior destination must fail when Location.interior is still Some(...)"
    );
    let wrong_ext_cell = ObservedTravelLocation {
        world: Some(0x0000_003C),
        interior: None,
        cell: Some(0x0000_8888),
    };
    assert!(
        !travel_arrival_confirmed(
            Some(&selected),
            Some(&valid_nearby),
            wrong_ext_cell,
            obs_arrived_feet,
            false
        ),
        "matching dispatch record with mismatched loaded cell must return false"
    );
    assert!(
        !travel_arrival_confirmed(
            Some(&selected),
            Some(&valid_nearby),
            obs_arrived,
            obs_arrived_feet,
            true
        ),
        "matching dispatch record while loading screen is still active must return false"
    );

    // Positive control 1: nearby valid exterior destination only 150.0u away (< 500u!) through
    // the real production exterior observation path (`Location.interior == None` + worldspace grid
    // lookup) WITH matching completion and observed live feet -> MUST return true!
    assert!(
        travel_arrival_confirmed(
            Some(&selected),
            Some(&valid_nearby),
            obs_arrived,
            obs_arrived_feet,
            false
        ),
        "valid exterior arrival with Location.interior=None must resolve grid CELL and return true"
    );

    // Positive control 1b: player settles 6.4u across an exterior cell boundary into adjacent
    // valid grid cell (0, -1) while staying within 1024u -> MUST return true (and missing cell
    // `None` MUST return false)!
    let obs_border =
        observe_live_travel_location(Some(&ext_loc), obs_border_feet, Some(&ext_grid));
    assert_eq!(obs_border.cell, Some(0x0000_9903));
    assert!(
        travel_arrival_confirmed(
            Some(&selected),
            Some(&valid_nearby),
            obs_border,
            obs_border_feet,
            false
        ),
        "valid exterior arrival nudged 6.4u across a cell boundary into adjacent grid cell must return true"
    );
    let obs_unloaded_cell = ObservedTravelLocation {
        world: Some(0x0000_003C),
        interior: None,
        cell: None,
    };
    assert!(
        !travel_arrival_confirmed(
            Some(&selected),
            Some(&valid_nearby),
            obs_unloaded_cell,
            obs_arrived_feet,
            false
        ),
        "exterior arrival without an observed grid cell must return false"
    );

    // Positive control 2: persistent exterior map marker whose `arrival.cell` (`dest_cell`) is
    // the worldspace persistent cell (0x0000_0D74) while live arrival resolves to the exterior
    // grid cell (`dest_grid_cell = Some(0x0000_9901)`) -> MUST return true!
    let persistent_selected = SelectedTravelDestination {
        marker_ref: FormId(0x0010_0051),
        dest_cell: Some(0x0000_0D74),
        dest_grid_cell: Some(0x0000_9901),
        dest_world: Some(0x0000_003C),
        dest_feet: [150.0, 0.0, 10.0],
        baseline_seq: 4,
    };
    let persistent_rec = FastTravelArrivalRecord {
        seq: 5,
        dest_cell: Some(0x0000_0D74),
        dest_world: Some(0x0000_003C),
        dest_feet: [150.0, 0.0, 10.0],
        observed_hours_advanced: Some(0.5),
    };
    assert!(
        travel_arrival_confirmed(
            Some(&persistent_selected),
            Some(&persistent_rec),
            obs_arrived,
            obs_arrived_feet,
            false
        ),
        "persistent exterior map marker must verify against resolved exterior grid cell"
    );

    // Negative control 4: wrong exterior worldspace fails even if grid cell ID happens to match!
    let wrong_world_loc = nvf_play::Location {
        world: 0x0000_0099,
        interior: None,
    };
    let obs_wrong_world =
        observe_live_travel_location(Some(&wrong_world_loc), obs_arrived_feet, Some(&ext_grid));
    assert!(
        !travel_arrival_confirmed(
            Some(&selected),
            Some(&valid_nearby),
            obs_wrong_world,
            obs_arrived_feet,
            false
        ),
        "mismatched exterior worldspace must return false even when cell ID matches"
    );

    // Positive & negative control 5: interior destination retains `Location.interior` matching
    // and rejects exterior (`interior: None`) or mismatched interior cells.
    let int_selected = SelectedTravelDestination {
        marker_ref: FormId(0x0010_0052),
        dest_cell: Some(0x0000_2222),
        dest_grid_cell: None,
        dest_world: None,
        dest_feet: [20.0, 30.0, 0.0],
        baseline_seq: 5,
    };
    let int_rec = FastTravelArrivalRecord {
        seq: 6,
        dest_cell: Some(0x0000_2222),
        dest_world: None,
        dest_feet: [20.0, 30.0, 0.0],
        observed_hours_advanced: Some(0.5),
    };
    let int_feet = Some([22.0, 31.0, 0.0]);
    let obs_in_int = observe_live_travel_location(
        Some(&nvf_play::Location {
            world: 0x0000_003C,
            interior: Some(0x0000_2222),
        }),
        int_feet,
        Some(&ext_grid),
    );
    assert!(
        travel_arrival_confirmed(Some(&int_selected), Some(&int_rec), obs_in_int, int_feet, false),
        "valid interior arrival must match Location.interior and return true"
    );
    assert!(
        !travel_arrival_confirmed(Some(&int_selected), Some(&int_rec), obs_arrived, int_feet, false),
        "interior destination must reject exterior Location.interior=None"
    );
}
