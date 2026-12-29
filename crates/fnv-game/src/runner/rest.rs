//! Headless TES4 rest. The UI owns live confirmations. Only the runner
//! carries a pending bed across an adjacent activation and confirmation.
use super::{frame, menus, EventKind, FormId, Game, Json, Map};
use crate::awareness::position;
use crate::rest::{bed_owned_by_another, hostile_to_player, RestRequest};
use serde_json::json;

const PLAYER: FormId = FormId::PLAYER_REF;
const MENU: u16 = menus::SLEEP_WAIT;
// nvf-play wait/model.rs and activate/pick.rs. Use reference origins for
// the headless reach check, which has no crosshair or animation controller.
const MAX_HOURS: u32 = 24;
const REACH: f32 = 150.0;

pub(super) struct Bed {
    reference: FormId,
    cell: FormId,
    player_pos: [f32; 3],
    bed_pos: [f32; 3],
    opened: usize,
}

fn near(a: [f32; 3], b: [f32; 3], reach: f32) -> bool {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>() <= reach * reach
}

pub(super) fn is_bed(g: &Game<'_>, id: FormId) -> bool {
    crate::functions::base_of(g, id)
        .and_then(|base| g.data.furniture.get(&base))
        .is_some_and(|flags| flags & (1 << 31) != 0 && flags & 0x1ff != 0)
}

fn check_bed(g: &Game<'_>, bed: &Bed) -> Result<(), String> {
    let id = bed.reference;
    if !is_bed(g, id) {
        return Err("activated furniture has no sleep marker".into());
    }
    if !g.present(id)
        || g.activation_refused(id)
        || !g.loaded_cells.contains(&bed.cell)
        || g.cell_of(PLAYER) != Some(bed.cell)
        || g.cell_of(id) != Some(bed.cell)
        || position(g, PLAYER) != Some(bed.player_pos)
        || position(g, id) != Some(bed.bed_pos)
        || !near(bed.player_pos, bed.bed_pos, REACH)
    {
        return Err("bed is unavailable or out of reach".into());
    }
    if g.furniture_used_by_other(PLAYER, id) {
        return Err("bed is occupied".into());
    }
    Ok(())
}

fn available(g: &Game<'_>) -> Result<(), String> {
    if g.loading
        || g.dialogue.is_some()
        || g.is_dead(PLAYER)
        || g.gaps.jip3.time_frozen
        || g.player.fast_travel.wait_disabled
        || g.rest.time_passing()
    {
        return Err("rest is unavailable".into());
    }
    Ok(())
}

fn eligible(g: &mut Game<'_>, bed: Option<&Bed>) -> Result<(), String> {
    available(g)?;
    if let Some(b) = bed {
        check_bed(g, b)?;
    } else if g.tweaks.wait_only_seated && !g.furniture_use(PLAYER).is_some_and(|u| u.state == 3) {
        return Err("waiting requires a seat".into());
    }
    if g.tweaks.wait_anywhere {
        return Ok(());
    }
    if g.senses.motion.get(&PLAYER).is_some_and(|m| m.swimming || m.in_air)
        || g.player_in_combat()
        || g.radiation().rate > 0.0
        || g.cant_wait_here().is_some()
        || g.trespass_cell().is_some()
    {
        return Err("cannot rest here or in the current player state".into());
    }
    if let Some(b) = bed {
        if !g.tweaks.sleep_in_owned_beds && bed_owned_by_another(g, b.reference).is_some() {
            return Err("bed belongs to another".into());
        }
    }
    // Same setting pair and defaults as nvf-play's wait refusal.
    if let (Some(cell), Some(pos)) = (g.cell_of(PLAYER), position(g, PLAYER)) {
        // These are the live host's engineering defaults, not stock values.
        let reach = if g.world.placed.world_of(cell).is_some() {
            g.world.setting_f32("fHostileActorExteriorDistance").unwrap_or(2048.0)
        } else {
            g.world.setting_f32("fHostileActorInteriorDistance").unwrap_or(1024.0)
        };
        if !reach.is_finite() || reach < 0.0 {
            return Err("invalid hostility range".into());
        }
        for actor in g.package_actors() {
            if actor != PLAYER
                && g.present(actor)
                && !g.is_dead(actor)
                && !g.starts_dead(actor)
                && g.space_of(actor) == g.space_of(PLAYER)
                && position(g, actor).is_some_and(|p| near(p, pos, reach))
                && hostile_to_player(g, actor)
            {
                return Err("hostile actor nearby".into());
            }
        }
    }
    Ok(())
}

pub(super) fn open_bed(g: &mut Game<'_>, id: FormId, from: usize, jail: Option<FormId>) -> Result<Option<Bed>, String> {
    let delegated = g.events[from..].iter().any(|e| {
        matches!(&e.kind, EventKind::Activated { reference, by, outcome: Some(v), .. }
            if *reference == id && *by == PLAYER && v["result"] == "activated")
    });
    if !delegated || g.in_menu() || !g.rest.requests.is_empty() {
        return Ok(None);
    }
    let bed = Bed {
        reference: id,
        cell: g.cell_of(PLAYER).ok_or("no player cell")?,
        player_pos: position(g, PLAYER).ok_or("missing player position")?,
        bed_pos: position(g, id).ok_or("missing bed position")?,
        opened: g.events.len(),
    };
    if let Some(cell) = jail {
        // A sentence is served on hand activation, without staging ordinary sleep.
        available(g)?;
        check_bed(g, &bed)?;
        if !g.oblivion_scripts.player_in_jail || bed.cell != cell {
            return Err("imprisonment changed during activation".into());
        }
        let (exit, pos, yaw) = crate::oblivion_systems::occupied_prison_exit(g)
            .ok_or("no paired prison exit")?;
        if !crate::oblivion_systems::release_player_from_jail(g)
            || !g.world.peek(PLAYER).is_some_and(|p| p.cell == Some(exit) && p.pos == pos && p.rot[2] == yaw)
        {
            return Err("sentence release did not reach the paired exit".into());
        }
        return Ok(None);
    }
    eligible(g, Some(&bed))?;
    g.other.jg8.sleep_menu = true;
    g.open_menu(MENU);
    Ok(Some(bed))
}

fn owns(g: &Game<'_>, from: usize) -> bool {
    !g.events[from..]
        .iter()
        .any(|e| matches!(e.kind, EventKind::MenuClosed { menu: MENU }))
}

pub(super) fn accept(g: &mut Game<'_>, bed: Option<Bed>, hours: u32, obs: &mut Map<String, Json>) -> Result<(), String> {
    let opened = if let Some(b) = &bed {
        b.opened
    } else {
        if g.in_menu() || !g.rest.requests.is_empty() {
            return Err("wait requires active play".into());
        }
        eligible(g, None)?;
        validate(g, hours)?;
        let start = g.events.len();
        g.other.jg8.sleep_menu = false;
        g.open_menu(MENU);
        start
    };
    let result = pass(g, bed.as_ref(), opened, hours, obs);
    if owns(g, opened) {
        g.engine_menu_closed(MENU);
    }
    g.rest.end();
    g.other.jg8.sleep_menu = false;
    g.advance_sleepers(0.);
    result
}

fn validate(g: &Game<'_>, hours: u32) -> Result<(), String> {
    if !(1..=MAX_HOURS).contains(&hours) {
        return Err("rest hours must be 1 through 24".into());
    }
    if !g.cfg.frame_seconds.is_finite() || g.cfg.frame_seconds < 0.0001 {
        return Err("unsupported rest frame duration".into());
    }
    clock(g).map(|_| ())
}

fn clock(g: &Game<'_>) -> Result<Json, String> {
    let c = g.world.calendar().map_err(|e| e.to_string())?;
    if ![c.hour, c.day, c.month, c.year, c.days_passed].iter().all(|x| x.is_finite()) {
        return Err("invalid rest calendar".into());
    }
    Ok(json!({"hour":c.hour,"day":c.day,"month":c.month,"year":c.year,"days_passed":c.days_passed}))
}

fn pass(g: &mut Game<'_>, bed: Option<&Bed>, opened: usize, hours: u32, obs: &mut Map<String, Json>) -> Result<(), String> {
    if g.menu != Some(MENU) || !owns(g, opened) {
        return Err("rest menu was replaced".into());
    }
    if bed.is_some() {
        eligible(g, bed)?;
        validate(g, hours)?;
    }
    let mut sleep = bed.is_some();
    let mut remaining = hours;
    let mut elapsed = 0;
    let mut current = 0;
    let mut countdown: f64 = 0.0;
    let mut ticked = false;
    // A script may reset the counter on every MenuMode pass. Bound
    // restarts separately from elapsed hours, including callback requests.
    let mut replacements = 0;
    let mut cursor = opened;
    let period = if g.tweaks.faster_sleep_wait { 0.15 } else { 0.5 };
    let before = clock(g)?;
    g.begin_rest(sleep, hours);
    let reason = loop {
        // Re-evaluate requests before another frame or calendar step, even
        // after the last hour. A replacement sleep resets its own countdown.
        let mut stop = None;
        for request in g.rest.take_requests() {
            match request {
                RestRequest::Wake if sleep => stop = Some("wake"),
                RestRequest::Wake => {}
                RestRequest::Menu { sleep, check } => {
                    // Expose the replacement prompt to the driver. Never
                    // treat a script menu request as the player's consent.
                    obs.insert("menu_request".into(), json!({"sleep": sleep, "check": check}));
                    stop = Some("menu_requested");
                }
                RestRequest::Sleep { hours: 0 } => stop = Some("cancelled"),
                RestRequest::Sleep { hours: n } => {
                    replacements += 1;
                    if replacements > MAX_HOURS {
                        stop = Some("replacement_limit");
                        continue;
                    }
                    sleep = true;
                    remaining = n.min(MAX_HOURS);
                    current = 0;
                    countdown = 0.0;
                    ticked = false;
                    g.other.jg8.sleep_menu = true;
                    g.begin_rest(true, remaining);
                }
            }
        }
        if let Some(stop) = stop {
            break stop;
        }
        if g.menu != Some(MENU)
            || !owns(g, cursor)
            || g.loading
            || g.dialogue.is_some()
            || g.gaps.jip3.time_frozen
            || g.is_dead(PLAYER)
        {
            break "interrupted";
        }
        cursor = g.events.len();
        if !g.rest.requests.is_empty() {
            continue;
        }
        if remaining == 0 {
            break "complete";
        }
        if elapsed == MAX_HOURS {
            break "limit";
        }
        if !ticked || countdown < period {
            ticked = true;
            frame(g);
            countdown += g.cfg.frame_seconds;
            continue;
        }
        ticked = false;
        countdown = (countdown - period).min(period);
        g.world.advance_hours(1.0).map_err(|e| e.to_string())?;
        elapsed += 1;
        current += 1;
        remaining -= 1;
        let heal = current >= g.tweaks.sleep_heal_min_hours;
        let passed = g.pass_hours_healing(1., sleep, heal);
        if g.data.headless_magic.is_some() {
            g.tick_headless_magic(passed.seconds as f32);
        }
        g.run_quests_for_waited_hour(passed.seconds);
        if g.runs_packages() {
            g.choose_packages_now();
        }
        super::settle_crime_notes(g);
    };
    obs.insert("requested".into(), json!(hours));
    obs.insert("completed_hours".into(), json!(elapsed));
    obs.insert("sleep".into(), json!(sleep));
    obs.insert("reason".into(), json!(reason));
    obs.insert("before".into(), before);
    obs.insert("after".into(), clock(g)?);
    Ok(())
}

#[cfg(test)]
mod jail_tests;
