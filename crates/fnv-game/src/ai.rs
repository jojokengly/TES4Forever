//! AI package choice (Layer 6): which package of its list an actor runs, and when it
//! chooses again. Facts and their sources: docs/spec-notes/packages.md §3 (documented)
//! and §4 (observed in the game); the design: docs/design/actor-behaviour.md.
//!
//! - An actor's packages are tried top to bottom; the first valid one runs
//!   ([`Game::select_package`], [`Game::check_package`]).
//! - A script choosing again (`EvaluatePackage`) is [`Game::evaluate_package`]; the
//!   game's own periodic choice is [`Game::update_package`], which lets a Must Complete
//!   package finish first ([`Game::package_goal_met`]).
//! - With [`crate::game::GameConfig::package_interval`] set, [`Game::tick`] makes the
//!   periodic choice for the actors around the player and runs the packages' begin,
//!   end and change scripts. What a package then does (travel, sandbox, …) is the next
//!   layer's work.

use crate::functions;
use crate::game::Game;
use crate::package::{flags, Clock, Day, LocationKind, PackageCheck, PackageDef, TargetKind};
use crate::trace::EventKind;
use fnv_sim::FormId;
use std::collections::BTreeSet;

/// A script's write that moves GameHour by more than this many game hours on the clock
/// face ([`clock_face_hours`]) is a jump of the clock: the engine has every actor choose
/// its package now and puts the actors the player cannot see where their packages have
/// them, as at the end of a wait ([`crate::game::Game::take_hour_jump`]) [design, #2353:
/// the original's handling of a script's GameHour write is not described by any source
/// read, docs/spec-notes/packages.md §9; one hour is more than the periodic choice's
/// ~10 s lag stands for at any TimeScale in use, and less than a schedule's shortest
/// window].
pub const SCRIPT_HOUR_JUMP: f32 = 1.0;

/// `GetRandomPercent`'s index in a condition (schemas/script/functions.json).
const GET_RANDOM_PERCENT: u16 = 77;

/// Seconds an actor waits before it greets again after the world cut its talk short
/// ([`Game::offer_cut_talk_again`]) [our choice: what cut it (a fight, the player down or
/// away) would otherwise cut the next one on its first frame].
pub const CUT_TALK_WAIT: f64 = 5.0;

/// How long, in seconds of [`Game::time`] (the clock GetSecondsPassed reads), a script
/// package whose goal was met stays the actor's current package (reading DONE) before a
/// choice lets it go: 14.4 s, 0.12 game hours at TimeScale 30 [observed: packages.md §4,
/// GoodspringsSettler04Ref's script-added Use Item At package read DONE for 0.12 game
/// hours, then his own package came back; od_06_reset_ai, owner-decision-captures.md §7,
/// RingoRef's finished DefaultStayAtEditorLocation read DONE for at least 600 game loops
/// (about 10 s at 60 frames a second) and his list package was back 1,500 loops after it
/// was given, walk included, which 14.4 s fits; neither package has a schedule duration.
/// design: counted on the running clock rather than the calendar, which only the engine
/// moves]. Dropping it at the very next choice (0 to 10 s after the goal) could undercut
/// Ringo's 600 loops (issue #5175). Not for a talk with the player whose end script asks for
/// a new choice (`Game::no_hold_for_asked_choice`, #8343).
pub const FINISHED_SCRIPT_PACKAGE_HOLD: f64 = 14.4;

/// How far apart two hours of the day are on the clock face, 0 to 12: 23:00 and 01:00
/// are two hours apart, whichever way the clock went.
pub fn clock_face_hours(from: f32, to: f32) -> f32 {
    let d = (to - from).rem_euclid(24.0);
    d.min(24.0 - d)
}

/// What the layer that carries packages out (`fnv_ai`) has an actor do within its
/// current package, as it last told ([`Game::set_ai_phase`]); GetCurrentAIProcedure reads
/// it (`functions::ai_state`). `None` (the field unset): that layer does not run the
/// actor now (an actor out of the high process, or no such layer, as headless). Not
/// saved: told again on the actor's next update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiPhase {
    /// On its way to the package's location.
    Travelling,
    /// At the package's location, or the package has none to go to.
    There,
    /// In the area of a Sandbox package: what it does there.
    Sandbox(SandboxPhase),
    /// A Flee Not Combat package has a threat within its distance: the actor runs from it,
    /// or stands at the package's location facing it. The original runs a flee package of
    /// its own then, read as IsFleeing 1, GetCurrentAIPackage 10 FLEE and
    /// GetCurrentAIProcedure 16 FLEE (`functions::ai_state`) [observed: issue #7392's
    /// capture, 2026-12-11, VMS49StaceyREF on VMS49ChaseePackage (0x0014EB37) fleeing
    /// VMS49MaxREF: runtime package 0xFF00130B, 10 / 16 / IsFleeing 1 on 160 of 160
    /// samples; docs/spec-notes/packages.md §4].
    Fleeing,
    /// A spectator of a fight nearby (Observe Combat) runs from it, or watches it from
    /// where it ran to, out of a combat state: GetCurrentAIProcedure reads 9
    /// OBSERVE_COMBAT (`functions::ai_state`) [observed: onlookers in procedure
    /// OBSERVE_COMBAT read IsInCombat 0, `hv_knights` and `geckos`, 606 samples,
    /// docs/spec-notes/npc-behaviour-compare.md; documented: GECK wiki
    /// GetCurrentAIProcedure, 9 OBSERVE_COMBAT]. Issue #7376.
    ObservingCombat,
}

/// What a sandboxing actor does ([`AiPhase::Sandbox`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxPhase {
    /// Standing with nothing in particular to do (between two things).
    Standing,
    /// Walking to a spot of the area, or standing at it.
    Wandering,
    /// Walking to something to use (furniture, an idle marker).
    ToObject,
    AtIdleMarker,
    Sitting,
    /// A meal (on a seat when one was free).
    Eating,
    Sleeping,
    /// Got up from furniture, until the next thing it does begins.
    GotUp,
}

/// The time between two scans of the actors the periodic choice covers, in seconds: how
/// long an actor new to the loaded area waits for its first package at most [design].
const NEWCOMER_SCAN: f64 = 1.0;

/// The most actors that take their turn of the periodic choice in one tick; the rest come
/// in the next ones [design: a full second of ticks still takes hundreds].
const MOST_CHOICES: usize = 8;

/// What the periodic package choice did, for the exit log ([`Game::package_stats`]).
#[derive(Debug, Clone, Copy, Default)]
pub struct PackageStats {
    /// Turns taken in all, and the most in one tick.
    pub turns: u64,
    pub most_turns: usize,
    /// The longest one tick's turns took, seconds.
    pub longest_turns: f64,
    /// The most first choices (actors just loaded or created) in one tick, and the longest
    /// scan with its first choices, seconds.
    pub most_first: usize,
    pub longest_scan: f64,
}

/// How often an actor in the loaded area chooses its package again, seconds of play, the
/// value of [`crate::game::GameConfig::package_interval`] for the game and the tools
/// [observed: jobs p150a_random_package_beside_10408 (a random condition was drawn again about
/// every 20 s) and p152a_fixed_condition_beside_10408 (a changed condition showed after 1.4
/// to 18.9 s); the GECK wiki has "seem to be re-evaluated every 10 seconds"].
pub const PACKAGE_INTERVAL: f64 = 20.0;

/// TES4 periodic package re-evaluation cadence (seconds of play) [documented: TES4
/// Construction Set wiki, ~10 s periodic re-evaluation].
pub const OBLIVION_PACKAGE_INTERVAL: f64 = 10.0;

/// How often one out of the loaded area does that the low process does not choose for
/// (`fnv_ai::process`), seconds [observed: a changed condition showed after 20 to 125 s, job
/// p152b_fixed_condition_away_10408; design: that it is the Low level's 120 s].
pub const UNLOADED_PACKAGE_INTERVAL: f64 = 120.0;

/// The least time between two scans for actors whose choice is due, in seconds.
pub(crate) const SCAN_STEP: f64 = 0.25;

pub mod headless;
pub mod low_travel;

impl<'a> Game<'a> {
    /// The AI package list of an actor reference: its base form's `PKID` list, or its
    /// template's when the template supplies the AI packages, followed through
    /// templates and leveled actor lists as the actor's factions are
    /// ([`GameData::base_package_list`]) [documented: xEdit template flags; hypothesis:
    /// which entry of a leveled list stands for the actor, `crate::templates::Picks`].
    ///
    /// [`GameData::base_package_list`]: crate::data::GameData::base_package_list
    /// Borrowed slice view of an actor's AI package list (zero allocation).
    pub(crate) fn package_list_slice(&self, actor: FormId) -> &[FormId] {
        match functions::base_of(self, actor) {
            Some(base) if self.other.package_lists.contains_key(&base) => {
                self.other.package_lists[&base].as_slice()
            }
            Some(base) => self
                .template_source(base, actor, |d| d.template_packages)
                .map_or(&[], |(_, d)| d.packages.as_slice()),
            None => &[],
        }
    }

    pub fn package_list(&self, actor: FormId) -> Vec<FormId> {
        self.package_list_slice(actor).to_vec()
    }

    /// A package's definition: a script's change of it, else the record's.
    pub fn package_def(&self, p: &FormId) -> Option<&'a PackageDef> {
        match self.package_overrides.get(p) {
            Some(d) => Some(*d),
            None => self.data.package_defs.get(p),
        }
    }

    /// The time schedules are checked against: GameHour and the calendar day (the
    /// weekday as GetDayOfWeek counts it). `None` when the load order has no time
    /// globals; schedules are then not applied.
    pub fn package_clock(&self) -> Option<Clock> {
        let c = self.world.calendar().ok()?;
        let (year, month, day) = (c.year as i64, (c.month as i64).clamp(0, 11), (c.day as i64).max(1));
        let dow = functions::misc::weekday(year, month + 1, day);
        let today = Day { day_of_week: dow as u8, month: month as u8, day: day as u8 };
        let (ym, yd) = if day > 1 {
            (month, day - 1)
        } else {
            let m = (month + 11) % 12;
            (m, fnv_sim::clock::days_in_month(if month == 0 { year - 1 } else { year }, m))
        };
        let yesterday = Day { day_of_week: ((dow + 6) % 7) as u8, month: ym as u8, day: yd as u8 };
        Some(Clock { hour: (c.hour as f64).rem_euclid(24.0), today, yesterday })
    }

    /// A reference's linked reference, SetLinkedReference's first [observed: jip-n7;
    /// no target puts back the record's].
    pub fn linked_ref(&self, actor: FormId) -> Option<FormId> {
        match self.jip2.links.get(&actor) {
            Some(l) => Some(*l),
            None => self.world.placed.get(actor).and_then(|p| p.linked),
        }
    }

    /// The reference a package's conditions run on with "Run on Target": the
    /// package's first target when it names a reference, or the actor's linked
    /// reference when the target is "linked reference" [documented: GECK wiki,
    /// Category:Packages; observed: the game reported exactly that reference as the
    /// package target, 21,704 samples, packages.md §4].
    pub fn package_target(&self, actor: FormId, def: &PackageDef) -> Option<FormId> {
        match def.target.map(|t| t.kind) {
            Some(TargetKind::Reference(f)) => f,
            Some(TargetKind::LinkedReference) => self.linked_ref(actor),
            // TES4 Follow may designate the singleton player by its base
            // instead of the placed actor. Other bases are not unique.
            Some(TargetKind::ObjectId(Some(FormId::PLAYER_BASE)))
                if self.is_oblivion() && def.ty == crate::package::PackageType::Follow
                    && self.world.forms.sig(FormId::PLAYER_BASE) == Some(*b"NPC_") =>
            {
                Some(FormId::PLAYER_REF)
            }
            _ => None,
        }
    }

    /// TES4 UseItemAt may name a container base rather than a reference.
    /// Search around the authored location, never around the actor in a different room.
    /// The host keeps the active world outside Game between script calls.
    pub fn package_interaction_target_in(
        &self,
        world: &fnv_sim::World<'_>,
        actor: FormId,
        def: &PackageDef,
    ) -> Option<FormId> {
        let Some(TargetKind::ObjectId(Some(base))) = def.target.map(|t| t.kind) else {
            return self.package_target(actor, def);
        };
        if !self.is_oblivion()
            || def.ty != crate::package::PackageType::UseItemAt
            || world.forms.sig(base) != Some(*b"CONT")
        {
            return self.package_target(actor, def);
        }
        let loc = def.location?;
        let anchor = match loc.kind {
            LocationKind::NearReference(Some(r)) => r,
            LocationKind::NearLinked => self.linked_ref(actor)?,
            _ => return None,
        };
        let pose = |r| match world.peek(r) {
            Some(s) => Some((s.cell?, s.pos, s.base)),
            None => world
                .placed
                .get(r)
                .and_then(|p| Some((p.cell?, p.pos, p.base))),
        };
        let (cell, pos, _) = pose(anchor)?;
        if world.peek(anchor).is_some_and(|s| s.deleted()) || !pos.iter().all(|x| x.is_finite()) {
            return None;
        }
        // Same zero-radius convention as fnv-ai::goal::place_and_area.
        let radius = if loc.radius > 0 {
            (loc.radius as f32).min(fnv_world::CELL_SIZE)
        } else {
            512.
        };
        let space = world.placed.world_of(cell);
        let mut cells = vec![cell];
        if let Some(w) = space {
            if let Some(&persistent) = world.placed.world_persistent.get(&w) {
                cells.push(persistent);
            }
            if let Some(grid) = world.placed.world_grid.get(&w) {
                let (x, y) = fnv_world::cell_of(pos[0], pos[1]);
                for i in x.saturating_sub(1)..=x.saturating_add(1) {
                    for j in y.saturating_sub(1)..=y.saturating_add(1) {
                        if let Some(&c) = grid.get(&(i, j)) {
                            cells.push(c);
                        }
                    }
                }
            }
        }
        cells.sort_unstable();
        cells.dedup();
        let mut ids = Vec::new();
        for c in cells {
            if let Some(placed) = world.placed.by_cell.get(&c) {
                ids.extend(
                    placed
                        .iter()
                        .copied()
                        .filter(|&r| world.placed.get(r).is_some_and(|p| p.base == base)),
                );
            }
            world.changed_in_cell(c, &mut ids);
        }
        ids.into_iter()
            .filter_map(|id| {
                let (c, p, b) = pose(id)?;
                if b != base
                    || (c != cell && (space.is_none() || world.placed.world_of(c) != space))
                    || !world.present(id)
                    || self.activation_refused(id)
                {
                    return None;
                }
                let d = (p[0] - pos[0]).hypot(p[1] - pos[1]).hypot(p[2] - pos[2]);
                (d <= radius).then_some((d, id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, id)| id)
    }

    /// Whether `actor` may choose `package` now, and if not, the first reason. Checked
    /// in this order:
    /// 1. the schedule (`Schedule::allows`) [documented: the schedule is an implicit
    ///    condition and the conditions count only while it holds; observed];
    /// 2. a package located at, or aimed at, the actor's linked reference needs one,
    ///    except a Follow ([`PackageDef::needs_linked_ref`]) [documented for Patrol and
    ///    Ambush; observed: two coyotes without one ran their sandbox past
    ///    DefaultPatrolCasual, 15,518 samples; observed: a Primm trooper without one ran
    ///    DefaultFollowLinkedClose, issue #6030; hypothesis for the other types];
    /// 3. a package whose location the actor found unreachable is left out for a while
    ///    ([`Game::block_package`]) [hypothesis: what the game does with a package it
    ///    cannot carry out is not documented];
    /// 4. a Once Per Day package is not chosen again within 24 game hours of the
    ///    moment the actor chose it [documented]; one that is still running may go on
    ///    [hypothesis] until its duration ends it ([`Game::end_timed_packages`]) or its
    ///    goal is met: a finished one is "not immediately selected again after being
    ///    completed" [documented: GECK wiki, Category:Packages], so the next valid
    ///    package takes over [observed: TTW's CG02AndyCutCake, Must Complete and Once
    ///    Per Day, sets the cake stage CG02 16 only from its change script, which
    ///    needs Andy to leave it once he has cut the cake; issue #2221];
    /// 5. the conditions, with the actor as the subject;
    /// 6. a Dialogue package whose conversation with the player is over is not chosen
    ///    again while its conditions pass ([`Game::let_go_talked_package`]).
    pub fn check_package(&mut self, actor: FormId, package: FormId) -> PackageCheck {
        let Some(def) = self.package_def(&package) else { return PackageCheck::Missing };
        if self.package_clock().is_some_and(|c| !def.schedule.allows_for(&c, self.is_oblivion())) {
            return PackageCheck::OutOfSchedule;
        }
        if def.needs_linked_ref() && self.linked_ref(actor).is_none() {
            return PackageCheck::NoLinkedRef;
        }
        let now = self.world.calendar().map(|c| c.days_passed).unwrap_or(0.0);
        if self.extra.get(&actor).and_then(|e| e.package_blocked.get(&package)).is_some_and(|until| now < *until) {
            return PackageCheck::Unreachable;
        }
        if def.has(flags::ONCE_PER_DAY) {
            let e = self.extra.get(&actor);
            // Finished, it still runs while its schedule duration holds it: the original's
            // Goodsprings geckos kept a FindFood that reached DONE until its 2 h were up
            // (owner-decision-captures.md §7; `Game::end_timed_packages`).
            let timed = e.is_some_and(|e| e.package_ends_by_schedule && e.package_ends.is_some_and(|(p, until)| p == package && (now as f64) < until));
            let running = e.is_some_and(|e| e.current_package == Some(package) && (!e.package_goal_met || timed));
            let chosen = e.and_then(|e| e.package_chosen_at.get(&package)).copied();
            if !running && chosen.is_some_and(|t| now - t < 1.0) {
                return PackageCheck::OncePerDay;
            }
        }
        let target = self.package_target(actor, def);
        // A list a script changed (One111's SetConditionFormOne…, `crate::nvse_one111`).
        let conds = self.condition_list(crate::ext_state::nvse_one111::ListKey::One(package), &def.conditions);
        let pass = if self.is_oblivion() { self.package_predicates(actor, package, def) } else { self.conditions_pass(&conds, Some(actor), target, &format!("PACK {package}")) };
        // 6. A Dialogue package whose conversation is over is not chosen again while its
        // conditions hold; once they fail it may be taken up afresh later
        // ([`Game::let_go_talked_package`], #6807).
        if let Some(e) = self.extra.get_mut(&actor).filter(|e| e.talked_package == Some(package)) {
            if pass {
                return PackageCheck::Talked;
            }
            e.talked_package = None;
        }
        if pass {
            PackageCheck::Valid
        } else {
            PackageCheck::ConditionsFail
        }
    }

    /// Whether `package`'s own conditions pass for `actor`, regardless of its schedule.
    pub fn package_conditions_pass(&mut self, actor: FormId, package: FormId) -> bool {
        let Some(def) = self.package_def(&package) else { return false };
        self.package_predicates(actor, package, def)
    }

    fn package_predicates(&mut self, actor: FormId, package: FormId, def: &PackageDef) -> bool {
        let label = format!("PACK {package}");
        if def.target.is_none() && def.target2.is_none() {
            return self.optional_target_conditions_pass(&def.conditions, actor, &label);
        }
        let target = self.package_target(actor, def);
        let conds = self.condition_list(crate::ext_state::nvse_one111::ListKey::One(package), &def.conditions);
        self.conditions_pass(&conds, Some(actor), target, &format!("PACK {package}"))
    }

    /// The package an actor runs when it evaluates its packages.
    ///
    /// - A script package (AddScriptPackage) overrides the list until its goal is met;
    ///   then this choice removes it [documented: catalogue summary of AddScriptPackage;
    ///   observed: RingoRef and SunnyRef ran packages that are in no list of theirs, and
    ///   od_06 (owner-decision-captures.md §7) saw a finished one let go].
    /// - Otherwise the first package of the list that is valid
    ///   ([`Game::check_package`]) [documented: GECK wiki, How Are Packages Evaluated;
    ///   observed: `L5.quest.condition_groups`, and 232,755 of 234,335 observer samples
    ///   show a package with no earlier unconditional package in its window; the rest
    ///   are the minutes a switch takes and the next rule, packages.md §4].
    /// - With no valid package the actor keeps the list package it runs [observed:
    ///   GoodspringsSettler01Ref kept GSSettlerAAMSandbox6x16 through the night, 1,466
    ///   samples outside its window, when no other package of its list applied;
    ///   hypothesis: that this is "keep the current one" rather than "the last of the
    ///   list", which are the same package there]; not when the current one's own
    ///   conditions fail: then the actor has no package and stands where it is, off any
    ///   furniture [hypothesis, from the data: Fallout 3's Mister Burke sits on his bar
    ///   chair under MS11BurkeBattle (MS11 battle 1); when the arrest talk sets battle 2
    ///   no package of his list applies, and Lucas Simms' script (Fallout 3's and TTW's
    ///   alike) has Burke shoot him only once Burke's GetSitting reads 0; issue #2235].
    pub fn select_package(&mut self, actor: FormId) -> Option<FormId> {
        self.select_package_with_refusals(actor).0
    }

    /// [`Game::select_package`], and the packages of the list it turned down before the
    /// chosen one, with why.
    fn select_package_with_refusals(&mut self, actor: FormId) -> (Option<FormId>, Vec<(FormId, PackageCheck)>) {
        let now = self.world.calendar().map(|c| c.days_passed as f64).unwrap_or(0.0);
        let clock = self.time;
        if let Some(e) = self.extra.get_mut(&actor) {
            // A script package whose goal was met is removed at the first choice once it
            // has stayed current, done, for `FINISHED_SCRIPT_PACKAGE_HOLD`
            // [documented: GECK wiki AddScriptPackage, "takes precedence over all other
            // packages until it is done"; observed: od_06_reset_ai 2026-10-19, RingoRef's
            // DefaultStayAtEditorLocation read DONE (17) for at least 600 game loops and
            // his list package by 900 loops later, with no ResetAI; see the constant for
            // the hold, issue #5175], unless it has a
            // schedule duration still running ([`Game::start_schedule_duration`]): then
            // it stays until that runs out [observed: the Strip's SS2 scene,
            // npc-behaviour-compare.md §10.1, the 3 h Must Complete travels
            // VStripSS2WallDrunk2 and VStripSS2WallDrunk3 stayed current after their
            // trooper arrived, 0.7 h for the latter until the next script package;
            // hypothesis: that the duration is what holds them].
            let timed = e.package_ends.is_some_and(|(p, until)| e.package_ends_by_schedule && Some(p) == e.script_package && now < until);
            let held = e.package_goal_met_at.is_some_and(|t| clock - t < FINISHED_SCRIPT_PACKAGE_HOLD);
            if e.script_package.is_some() && e.script_package == e.current_package && e.package_goal_met && !timed && !held {
                e.script_package = None;
            }
        }
        if let Some(p) = self.extra.get(&actor).and_then(|e| e.script_package) {
            return (Some(p), Vec::new());
        }
        let list = self.package_list(actor);
        // The conditions may ask for the actor's current package (GetIsCurrentPackage):
        // `current_package` answers with the one it had rather than choosing again.
        self.choosing_package.push(actor);
        let mut refused = Vec::new();
        let valid = list.iter().copied().find(|&p| {
            let check = self.check_package(actor, p);
            if check != PackageCheck::Valid {
                refused.push((p, check));
            }
            check == PackageCheck::Valid
        });
        let kept = match valid {
            Some(_) => None,
            // Keep the current list package when no other applies and its conditions
            // pass. Check them directly because a schedule or target problem can
            // short-circuit check_package before it reaches the conditions (#3041).
            //
            // Not an out-of-schedule package of an actor a script has put somewhere else
            // since it was chosen (`RefExtra::package_relocated`): the move ended the
            // errand, and the package's own hours are over (#3041: VERStalkersSouth01's
            // day branch moves the 18 night stalkers to their holding interior one at a
            // time and clears StalkersOn only after the last, so a stalker moved while
            // still on its 23:00 raid would keep it at 08:00 and look for a road from a
            // room with no door) [design].
            None => {
                let relocated = self.extra.get(&actor).is_some_and(|e| e.package_relocated);
                self.extra.get(&actor).and_then(|e| e.current_package).filter(|c| list.contains(c)).filter(|&c| {
                    let check = self.check_package(actor, c);
                    check != PackageCheck::ConditionsFail
                        && !(relocated && check == PackageCheck::OutOfSchedule)
                        && self.package_conditions_pass(actor, c)
                })
            }
        };
        self.choosing_package.pop();
        (valid.or(kept), refused)
    }

    /// Keep for the engine's log why a choice left `actor` without a package: `refused`,
    /// each package of its list with the reason ([`Game::package_none_notes`]); `None`
    /// when it chose one. Only for a choice that is carried out, not for one that asks
    /// what would be chosen ([`Game::would_choose`]). Noted again only once the reasons are others (#9863).
    fn note_no_package(&mut self, actor: FormId, refused: Option<Vec<(FormId, PackageCheck)>>) {
        match refused.filter(|r| !r.is_empty()) {
            Some(refused) => {
                if self.package_refusals.get(&actor) != Some(&refused) {
                    self.package_none_notes.insert(actor);
                    self.package_refusals.insert(actor, refused);
                }
            }
            None => {
                self.package_refusals.remove(&actor);
                self.package_none_notes.remove(&actor);
            }
        }
    }

    /// Whether the AI runs packages itself (their begin, end and change scripts and the
    /// periodic choice) rather than leaving them to the runner's inputs.
    pub fn runs_packages(&self) -> bool {
        self.cfg.package_interval.is_some()
    }

    /// Make `package` the actor's current package. A change is traced
    /// (`package_chosen`), starts the Once Per Day clock of the new package and, when
    /// the AI runs packages, runs the old package's change script and OnPackageChange
    /// and the new one's begin script and OnPackageStart [documented: GECK wiki,
    /// Category:Packages, Begin / End / Change]. The change script runs when the actor
    /// leaves a package for another, also one whose goal was met (its end script ran
    /// then) [hypothesis, from the data: TTW's CG02AndyCutCake (Must Complete, Once Per
    /// Day, nothing else ends it) has only its change script set the cake stage CG02 16
    /// the birthday party waits for; issue #2221. Most of the 99 packages of the TTW
    /// load order with both scripts give them the same lines].
    pub fn set_package(&mut self, actor: FormId, package: Option<FormId>) {
        let tes4 = self.is_oblivion();
        let e = self.extra.entry(actor).or_default();
        let old = e.current_package;
        if tes4 && old != package {
            e.low_trip = None;
        }
        if old == package {
            // Chosen again: what an earlier choice of the conversation asked for is no longer asked
            // ([`Game::asked_package`] reads the current package again). A package to begin
            // afresh once the conversation closes stays held for that (#7046).
            if package.is_none() || self.conversation_restarts.get(&actor) != package.as_ref() {
                self.conversation_held.remove(&actor);
                self.conversation_restarts.remove(&actor);
            }
            let e = self.extra.entry(actor).or_default();
            if e.package_invalidated && package.is_some_and(|p| self.package_conditions_pass(actor, p)) {
                if let Some(e) = self.extra.get_mut(&actor).filter(|e| e.current_package == package && e.package_invalidated) {
                    e.package_invalidated = false;
                    e.package_goal_met = false;
                    e.package_activation_gen = e.package_activation_gen.wrapping_add(1);
                    e.package_relocated = false;
                    e.package_reached = false;
                    e.ai_reset = true;
                    // Its end script ran as the errand was finished: taken up again it begins
                    // afresh, its duration, start doors and begin script too [hypothesis: as a
                    // completed re-add, #7046].
                    if let Some(p) = package {
                        self.restart_package_or_hold(actor, p);
                    }
                }
            } else if let Some(p) = package.filter(|&p| self.use_weapon_fires_again(actor, p)) {
                // A list Use Weapon package whose volleys are spent, chosen again: it fires
                // again, begun afresh (`Game::use_weapon_fires_again`, #5449).
                if let Some(e) = self.extra.get_mut(&actor) {
                    e.package_goal_met = false;
                    e.package_activation_gen = e.package_activation_gen.wrapping_add(1);
                    e.package_relocated = false;
                    e.package_reached = false;
                    e.ai_reset = true;
                }
                tracing::info!("use weapon: {} {actor} takes up {} again, its volleys spent", self.data.name(actor), self.data.name(p));
                self.restart_package_or_hold(actor, p);
            }
            return;
        }
        // A speaker the conversation holds keeps the package it talks under until the
        // conversation closes ([`Game::in_player_conversation`]).
        if self.in_player_conversation(actor) {
            self.conversation_held.insert(actor, package);
            return;
        }
        let now = self.world.calendar().ok().map(|c| c.days_passed);
        let e = self.extra.entry(actor).or_default();
        // When it began: now for a change of package; for the first one of an actor enabled in
        // play, no earlier than its enabling; not known for one there all along (#9505).
        e.package_since = if package.is_none() { None } else if old.is_some() { now } else { e.enabled_at };
        e.current_package = package;
        e.package_invalidated = false;
        e.package_goal_met = false;
        e.package_activation_gen = e.package_activation_gen.wrapping_add(1);
        e.package_relocated = false;
        e.package_reached = false;
        e.package_begun_past = false;
        e.continuing_pc_near = false;
        if let Some(p) = package.filter(|p| self.package_def(p).is_some_and(|d| d.has(flags::ONCE_PER_DAY))) {
            let now = self.world.calendar().map(|c| c.days_passed).unwrap_or(0.0);
            self.extra.entry(actor).or_default().package_chosen_at.insert(p, now);
        }
        // Before the begin script runs, so that a SetPackDuration there replaces it.
        self.start_schedule_duration(actor);
        self.emit(EventKind::PackageChosen { actor, package });
        if self.runs_packages() {
            // Doors the old package locks or unlocks as it ends, the new one as it starts.
            if let Some(o) = old {
                self.package_doors(actor, o, flags::LOCK_DOORS_AT_END, flags::UNLOCK_DOORS_AT_END);
            }
            if let Some(p) = package {
                self.package_doors(actor, p, flags::LOCK_DOORS_AT_START, flags::UNLOCK_DOORS_AT_START);
                self.package_location_doors(actor, p);
            }
            // Keep `current_package` at `package` while the outgoing package's Change
            // script and OnPackageChange run: if either calls EvaluatePackage,
            // `set_package` sees the new package instead of `old` and does not re-enter
            // `old`'s Change script recursively.
            if let Some(o) = old {
                self.run_package_event(actor, o, 2);
            }
            // Only run the new package's Begin script if the Change script did not
            // already switch the actor to another package.
            if let Some(p) = package {
                if self.extra.get(&actor).and_then(|e| e.current_package) == package {
                    self.begin_package(actor, p);
                }
            }
        }
    }

    /// `package`, the actor's current package, begins afresh as a newly chosen one does,
    /// for the script package added again after its goal was met (`AddScriptPackage`,
    /// #2424), which [`Game::set_package`] leaves alone as the package it already runs:
    /// its schedule duration counts again and, when the AI runs packages, its start doors
    /// and begin script and OnPackageStart run (#7046) [hypothesis, as the restart itself:
    /// `functions::actor::add_script_package`]; likewise a finished package chosen again
    /// after ResetAI or as an invalidated errand. Its Once Per Day clock and the
    /// trace of a change are left as they are: it is no change of package.
    pub(crate) fn restart_package(&mut self, actor: FormId, package: FormId) {
        if self.extra.get(&actor).and_then(|e| e.current_package) != Some(package) {
            return;
        }
        // Before the begin script runs, so that a SetPackDuration there replaces it.
        self.start_schedule_duration(actor);
        if self.runs_packages() {
            self.package_doors(actor, package, flags::LOCK_DOORS_AT_START, flags::UNLOCK_DOORS_AT_START);
            self.package_location_doors(actor, package);
            self.begin_package(actor, package);
        }
    }

    /// The begin script of `package`, `actor`'s current one, and OnPackageStart run; noted is
    /// whether the package's own conditions fail because of them
    /// (`RefExtra::package_begun_past`, #9863). Not looked at where nothing asks: without a
    /// begin script, for a type without a done state (nothing would end the hold), or with
    /// a random roll among the conditions, which would be drawn once more [design].
    fn begin_package(&mut self, actor: FormId, package: FormId) {
        self.run_package_event(actor, package, 0);
        let scripted = self.data.packages.get(&package).is_some_and(|p| p[0].is_some());
        let rolls = self.package_def(&package).is_some_and(|d| d.conditions.iter().any(|c| c.function == GET_RANDOM_PERCENT));
        let current = |g: &Game| g.extra.get(&actor).and_then(|e| e.current_package) == Some(package);
        let past = scripted && !rolls && current(self) && self.package_has_done_state(package) && !self.package_conditions_pass(actor, package);
        if let Some(e) = self.extra.get_mut(&actor).filter(|e| e.current_package == Some(package)) {
            e.package_begun_past = past;
        }
    }

    /// The periodic choice's own rule for a package under way whose begin script made its
    /// conditions fail: with nothing else valid it goes on until its goal is met, whatever
    /// its schedule says then. FalloutNV.esm's VChupacabraNightkinMoveToPen (0x000B9A27) is
    /// one: taken up at the start of its hour by an actor already loaded, it is walked to
    /// its end 19 game minutes later [observed: capture p53z_duration_zero_edges_9863].
    /// [hypothesis: that this holds for every such package, and that the periodic choice
    /// alone spares it. Taken up 32 and 54 minutes into the hour, just after the actor was
    /// enabled, the same package was dropped at once; here it is walked then too, as what
    /// tells the cases apart is not known.] Conditions that fail for another reason drop
    /// the package as before (Mister Burke, #2235), and so do EvaluatePackage and a script
    /// that moved the actor.
    fn begun_past_its_conditions(&self, actor: FormId) -> Option<FormId> {
        let e = self.extra.get(&actor)?;
        let p = e.current_package.filter(|_| e.package_begun_past && !e.package_goal_met && !e.package_relocated && e.script_package.is_none())?;
        self.package_list(actor).contains(&p).then_some(p)
    }

    /// [`Game::restart_package`], or, for a speaker a co-op conversation holds, once the
    /// conversation closes ([`Game::release_conversation_packages`]), as the package
    /// changes it asks for wait (#7046).
    pub(crate) fn restart_package_or_hold(&mut self, actor: FormId, package: FormId) {
        if self.in_player_conversation(actor) {
            self.conversation_held.entry(actor).or_insert(Some(package));
            self.conversation_restarts.insert(actor, package);
        } else {
            self.restart_package(actor, package);
        }
    }

    /// A resident may operate its faction's single, keyless entrance lock
    /// on a schedule transition. This never grants the player passage.
    fn faction_entrance(&self, actor: FormId, cell: FormId, door: FormId) -> bool {
        let refs = self.world.placed;
        let Some(inner) = refs.get(door) else { return false };
        let Some(exit) = inner.teleport.map(|tp| tp.door) else { return false };
        let Some(outer) = refs.get(exit) else { return false };
        let Some(owner) = self.ownership(door) else { return false };
        actor != FormId::PLAYER_REF
            && functions::base_of(self, actor).and_then(|id| self.data.sig(id)) == Some(*b"NPC_")
            && self.resident_can_walk(actor)
            && refs.world_of(cell).is_none()
            && self.cell_of(door) == Some(cell)
            && inner.lock.is_some_and(|l| l.level == 100 && l.key.is_none())
            && !owner.from_cell && inner.owner == Some(owner.owner)
            && self.door_faction_rank_allows(actor, &owner)
            && outer.teleport.is_some_and(|tp| tp.door == door)
            && outer.lock.is_none() && self.world.lock_source(exit) == door
            && self.cell_of(exit).and_then(|c| refs.world_of(c)).is_some()
            && self.present(exit) && !self.activation_refused(exit) && !self.parent_activate_only(exit)
            && [door, exit].into_iter().all(|id| {
                functions::base_of(self, id).and_then(|base| self.data.sig(base)) == Some(*b"DOOR")
                    && !self.script_locked(id) && !self.door_has_activate_block(id)
            })
    }

    /// A package's door flags (`flags::LOCK_DOORS_AT_START` … `UNLOCK_DOORS_AT_LOCATION`):
    /// "the actor will lock or unlock all the doors in the cell" when the package starts or
    /// ends, and "for the duration of the package … will keep all doors in the cell locked
    /// or unlocked" [documented: GECK wiki Packages, Door Flags]. The cell is the actor's
    /// (the "at location" flags go through [`Game::package_location_doors`], which first
    /// checks the actor is at the package's location);
    /// only doors with an applicable lock (`World::lock_of`) are changed [design,
    /// #2538]. Lock and Unlock both change the source lock (`World::lock_source`), so a load
    /// door locked from the side without its own XLOC keeps its partner's level and key
    /// instead of gaining a keyless level-0 lock of its own [hypothesis, #2538, #7050:
    /// capture run15b_a checked refusals and reads, not package locking]. Returns how many
    /// doors changed.
    pub(crate) fn package_doors(&mut self, actor: FormId, package: FormId, lock: u32, unlock: u32) -> usize {
        let data = self.data;
        let Some(def) = self.package_def(&package) else {
            return 0;
        };
        let (locks, unlocks) = (def.has(lock), def.has(unlock));
        if !locks && !unlocks {
            return 0;
        }
        let Some(cell) = self.cell_of(actor) else { return 0 };
        let placed = self.world.placed;
        let doors: Vec<FormId> = placed
            .by_cell
            .get(&cell)
            .into_iter()
            .flatten()
            .copied()
            .filter(|r| data.sig(placed.get(*r).map_or(FormId(0), |p| p.base)).as_ref() == Some(b"DOOR"))
            .collect();
        let mut changed = 0;
        // A reciprocal pair can have two independent XLOC leaves. A
        // one-sided lock already resolves through World::lock_source.
        let mut doors = doors;
        // A return-to-editor package that opens both leaves on arrival
        // must also consider both on departure. Each leaf still needs
        // its own live authorization below.
        let close_pair = locks && lock == flags::LOCK_DOORS_AT_END
            && def.ty == crate::package::PackageType::Travel
            && def.has(flags::UNLOCK_DOORS_AT_LOCATION)
            && matches!(def.location.map(|l| l.kind), Some(LocationKind::NearEditor))
            && placed.get(actor).and_then(|r| r.cell) == Some(cell);
        if self.is_oblivion() && ((unlocks && !locks) || close_pair) {
            let twins: Vec<_> = doors
                .iter()
                .filter_map(|&id| {
                    let twin = placed.get(id)?.teleport?.door;
                    let other = placed.get(twin)?;
                    (other.teleport?.door == id
                        && data.sig(other.base) == Some(*b"DOOR")
                        && self.present(id)
                        && !self.activation_refused(id)
                        && !self.parent_activate_only(id)
                        && !self.door_has_activate_block(id)
                        && self.world.lock_source(id) != self.world.lock_source(twin))
                    .then_some(twin)
                })
                .collect();
            doors.extend(twins);
        }
        for d in doors {
            let Some(l) = self.world.lock_of(d) else { continue };
            if self.is_oblivion() {
                // A PACK action is not permission to change every lock in the cell.
                let source = self.world.lock_source(d);
                if !self.present(d)
                    || !self.present(source)
                    || self.activation_refused(d)
                    || self.parent_activate_only(d)
                    || self.activation_refused(source)
                    || self.parent_activate_only(source)
                {
                    continue;
                }
                let keyed = l
                    .key
                    .is_some_and(|key| self.world.item_count(actor, key).unwrap_or(0) > 0);
                if crate::lockpick::Level::of_for_game(l.level, true) == crate::lockpick::Level::RequiresKey
                    && !keyed
                    && !(lock == flags::LOCK_DOORS_AT_START && unlock == flags::UNLOCK_DOORS_AT_START
                        && locks != unlocks && source == d && l.level == 100 && l.key.is_none()
                        && self.faction_entrance(actor, cell, d))
                {
                    continue;
                }
                let owner = self.ownership(source).or_else(|| self.ownership(d));
                let owns = owner.is_some_and(|o| self.counts_as_owner(actor, &o));
                if !owns && !keyed {
                    continue;
                }
                // A key holder can operate the lock on a paired load door
                // without activating it. Its OnActivate still gates traversal.
                if self.door_has_activate_block(d) || self.door_has_activate_block(source) {
                    let paired = placed.get(d).and_then(|r| r.teleport).is_some_and(|tp| {
                        self.present(tp.door)
                            && placed
                                .get(tp.door)
                                .and_then(|r| r.teleport)
                                .is_some_and(|back| back.door == d)
                    });
                    if !paired || !keyed || !unlocks || locks {
                        continue;
                    }
                }
            }
            if locks && !l.locked {
                // The source, as `World::unlock` does; `World::lock` itself writes the
                // reference's own lock, as script `Lock` wants (#7050).
                let source = self.world.lock_source(d);
                changed += usize::from(self.world.lock(source, None).is_ok());
            } else if unlocks && !locks && l.locked {
                changed += usize::from(self.world.unlock(d).is_ok());
            }
        }
        if changed > 0 {
            self.package_door_notes.push((actor, package, locks, changed));
        }
        changed
    }

    /// The "at location" door flags (`flags::LOCK_DOORS_AT_LOCATION`,
    /// `flags::UNLOCK_DOORS_AT_LOCATION`) of `package`, applied to the actor's cell only
    /// while the actor is at the package's location ([`Game::at_package_location`]): not
    /// in the cell it sets out from nor in the cells it walks through [observed:
    /// 2026-12-11, #7415: a settler in GSGeneralStore given VRRCPapaKhanSleep, Lock Doors
    /// At Location, location in Red Rock Canyon, left the store's front door unlocked on
    /// every sample]. Checked as the package starts, at each periodic choice
    /// ([`Game::tick_packages`]), and at once on arrival ([`Game::set_ai_phase`] leaving
    /// `AiPhase::Travelling`, [`Game::package_goal_met`]) [design: how often the original
    /// checks is not known]. Returns how many doors changed.
    pub(crate) fn package_location_doors(&mut self, actor: FormId, package: FormId) -> usize {
        if !self.package_def(&package).is_some_and(|d| d.has(flags::LOCK_DOORS_AT_LOCATION) || d.has(flags::UNLOCK_DOORS_AT_LOCATION)) {
            return 0;
        }
        if !self.at_package_location(actor, package) {
            return 0;
        }
        self.package_doors(actor, package, flags::LOCK_DOORS_AT_LOCATION, flags::UNLOCK_DOORS_AT_LOCATION)
    }

    /// Whether `actor` is at `package`'s location, for the door flags
    /// ([`Game::package_location_doors`]) [design, #7415]:
    /// - not while the layer that carries packages out reports it on its way
    ///   (`AiPhase::Travelling`);
    /// - when the location names a cell (In Cell), a reference (Near Reference, Near
    ///   Linked Reference) or the actor's editor place (Near Editor Location), only in
    ///   that cell (the reference's cell as it stands now);
    /// - Near Current Location is where the actor is; a package with no location, or one
    ///   whose place is a kind of object rather than a reference or whose form is not in
    ///   the load order, has no cell to compare, so the actor counts as there (a headless
    ///   game without the AI layer then keeps applying the flags in its cell, as before).
    pub fn at_package_location(&self, actor: FormId, package: FormId) -> bool {
        if self.extra.get(&actor).and_then(|e| e.ai_phase) == Some(AiPhase::Travelling) {
            return false;
        }
        let Some(loc) = self.package_def(&package).and_then(|d| d.location) else { return true };
        let cell = match loc.kind {
            LocationKind::InCell(Some(c)) => Some(c),
            LocationKind::NearReference(Some(r)) => self.cell_of(r),
            LocationKind::NearLinked => self.linked_ref(actor).and_then(|r| self.cell_of(r)),
            LocationKind::NearEditor => self.world.placed.get(actor).and_then(|p| p.cell),
            _ => None,
        };
        if self.is_oblivion() && cell.is_none() && !matches!(loc.kind, LocationKind::NearCurrent) {
            return false;
        }
        cell.is_none_or(|c| self.cell_of(actor) == Some(c))
    }

    /// `EvaluatePackage`: the actor picks its package again ([`Game::select_package`])
    /// and keeps it as its current package, whatever it was running: even a Must
    /// Complete package is dropped [documented: GECK wiki, EvaluatePackage]. Without
    /// [`crate::game::GameConfig::package_interval`] the package is not started (its
    /// begin result script, OnPackageStart); the runner's `package` input stands in.
    /// The next periodic choice counts from here [hypothesis: the observer's "seems to", job
    /// p152a_fixed_condition_beside_10408: in 5 of 9 cases the next change came 40 or 60 s
    /// after the last call, to within half a second].
    ///
    /// Asked for by the end script of the last line of the talk its Dialogue package
    /// carries, that package is done first, its end script run (`crate::package_talk`).
    pub fn evaluate_package(&mut self, actor: FormId) -> Option<FormId> {
        if self.last_line_ending {
            self.finish_package_talks();
        }
        let (p, refused) = self.select_package_with_refusals(actor);
        self.note_no_package(actor, p.is_none().then_some(refused));
        self.set_package(actor, p);
        self.package_chosen(actor);
        self.extra.get(&actor).and_then(|e| e.current_package)
    }

    /// The player's conversation with `actor` is over: a Dialogue package of its list
    /// that it runs is done, and the actor chooses again at once, leaving that package
    /// out while its conditions pass, until ResetAI (`Game::check_package` item 6).
    ///
    /// [hypothesis, from the data: a finished package is "not immediately selected
    /// again after being completed" (GECK wiki, Category:Packages); Camp McCarran's
    /// V22AngelaWilliamsTalkTrigger (SCPT 0x0017B776) turns the controls off every frame
    /// the player stands in it while Angela Williams's current package is
    /// V22WilliamsTalkToPlayerPackage, and only her greeting (INFO 0x000F1B05) gives
    /// them back, so the package must stop being current as her conversation ends or no
    /// player could leave; REPCONN's HarlandResetTrigger calls ResetAI to have Harland's
    /// Dialogue package greet again; SunnyRef ran another package after her
    /// conversation, packages.md §3] (#6807: four players held in Camp McCarran). A
    /// script package (AddScriptPackage) is left to its own rule (`select_package`).
    ///
    /// Not after a talk held `through` a talking activator: the package goes on, and its
    /// talk is still to come. Chris Haversam (0x000840C8) was still in
    /// REPCONIntercomDialogPackage (0x000CD681) after both his talks through the REPCONN
    /// intercoms, and opened a conversation as the player came in [observed:
    /// p146_chris_after_both_intercoms_10301, #10301]; as done, it never came again. He
    /// then chooses as an actor in any other package does, below.
    ///
    /// Running anything else, it makes its periodic choice now ([`Game::update_package`], so a
    /// Must Complete package still holds it) rather than up to an interval later
    /// [hypothesis, from the data: Doctor Lesko's line (Fallout 3's INFO 0x000C21CA) sets the
    /// variable that makes MS04DoctorLeskoInjects valid and calls no EvaluatePackage, and the
    /// quest script's timer leaves room for the injection only if he starts as the talk
    /// ends; he walked off for 6 s first (#9605)]. With no package valid it keeps the one it
    /// runs until that periodic choice, so a Find on its way to a greeting ends by its own rule
    /// (`fnv-ai`'s talk tests) [design].
    pub(crate) fn let_go_talked_package(&mut self, actor: FormId, through: Option<FormId>) {
        if !self.runs_packages() || self.is_dead(actor) {
            return;
        }
        let Some(e) = self.extra.get(&actor) else { return };
        let Some(p) = e.current_package.filter(|p| e.script_package != Some(*p)) else { return };
        if through.is_some() || !self.package_def(&p).is_some_and(|d| d.ty == crate::package::PackageType::Dialogue) {
            if self.present(actor) && !self.ai_off(actor) && self.would_choose(actor).is_some() {
                self.update_package(actor);
            }
            return;
        }
        self.package_goal_met(actor);
        self.extra.entry(actor).or_default().talked_package = Some(p);
        self.evaluate_package(actor);
    }

    /// The world, not the player or a last line, ended the player's conversation with
    /// `actor` ([`crate::dialogue::ended::BROKEN`], `COMBAT`, `ACTOR_GONE`): a Dialogue
    /// package of its list that it runs for the player has not had its talk. While the
    /// package's conditions pass it is begun afresh (its end script does not run, it is not
    /// marked as talked), and the actor greets again once [`CUT_TALK_WAIT`] is over. When
    /// they fail, because a line of the cut talk changed what they ask for, the data has
    /// taken the talk back and nothing is offered. Returns whether it is offered again
    /// [design, #10678: in the original the world stands still behind a conversation and
    /// cannot cut one; before, a talk cut before its line's script ran was marked as had, and
    /// its package was left out for as long as its conditions passed].
    pub(crate) fn offer_cut_talk_again(&mut self, actor: FormId, through: Option<FormId>) -> bool {
        if !self.runs_packages() || through.is_some() || self.is_dead(actor) {
            return false;
        }
        let Some(p) = self.extra.get(&actor).and_then(|e| e.current_package.filter(|p| e.script_package != Some(*p))) else { return false };
        let for_player = self.package_def(&p).is_some_and(|d| {
            d.ty == crate::package::PackageType::Dialogue && d.target.map(|t| t.kind) == Some(crate::package::TargetKind::Reference(Some(FormId::PLAYER_REF)))
        });
        if !for_player || self.check_package(actor, p) != PackageCheck::Valid {
            return false;
        }
        let now = self.time;
        let e = self.extra.entry(actor).or_default();
        (e.package_goal_met, e.package_goal_met_at, e.package_reached, e.ai_reset) = (false, None, false, true);
        self.cut_talks.insert(actor, now);
        tracing::info!("dialogue: {} {actor}'s talk was cut short: {} is offered again", self.data.name(actor), self.data.name(p));
        true
    }

    /// Whether `actor`'s talk was cut short less than [`CUT_TALK_WAIT`] ago
    /// ([`Game::offer_cut_talk_again`]): it does not greet the player yet.
    pub fn talk_just_cut(&self, actor: FormId) -> bool {
        self.cut_talks.get(&actor).is_some_and(|t| self.time - t < CUT_TALK_WAIT)
    }

    /// Whether `actor`'s cut talk ([`Game::offer_cut_talk_again`]) still waits for its package
    /// to begin afresh: another player's talk with the same actor holds the reset back
    /// ([`Game::take_ai_reset`]). The package has not had its talk meanwhile.
    pub fn cut_talk_waits(&self, actor: FormId) -> bool {
        self.cut_talks.contains_key(&actor) && self.extra.get(&actor).is_some_and(|e| e.ai_reset)
    }

    /// The actor's current package: the one last chosen, or chosen now when it never
    /// evaluated its packages (an actor always runs a package once loaded [hypothesis]).
    /// Asked while the actor chooses (a condition of one of its packages), it is the one
    /// the actor had, none on its first choice [hypothesis: choosing again from inside
    /// the choice would never end]; that case is traced as skipped, so that the sweep
    /// lists the packages whose conditions do it. An unloaded actor flagged No Low Level
    /// Processing chooses none ([`Game::unloaded_without_low_level`]).
    pub fn current_package(&mut self, actor: FormId) -> Option<FormId> {
        match self.extra.get(&actor).and_then(|e| e.current_package) {
            Some(p) => Some(p),
            None if self.choosing_package.contains(&actor) => {
                let what = format!("current package of {actor} asked by a package condition while it chooses its first one");
                self.emit(EventKind::Skipped { unit: "packages".into(), what });
                None
            }
            // An unloaded actor flagged No Low Level Processing does not choose (#7417).
            None if self.unloaded_without_low_level(actor) => None,
            None => self.evaluate_package(actor),
        }
    }

    /// Whether `actor` stands in a cell that is not loaded and its base is flagged No Low
    /// Level Processing (`ACBS` bit 9, [`Game::no_low_level_processing`]): such an actor
    /// neither chooses nor runs a scheduled package until its cell loads [documented: GECK
    /// wiki Category:NPC, "No Low Level Processing"; observed: 2026-12-11, Fallout: New
    /// Vegas 1.4.0.525 + xNVSE 6.4.9 + JIP LN 57.30, player in GSDocMitchellHouse at 07:00,
    /// the target cells never visited: NCRCFCarterREF (0x000CEF3C) and
    /// RSCharlieStepanicREF (0x001271D7), both flagged, read GetIsCurrentPackage 0 for their
    /// scheduled packages; the unflagged CliffBriscoeREF (0x0008CD28) read 1 for his,
    /// #7417]. An actor in no cell is not judged here [design].
    pub fn unloaded_without_low_level(&self, actor: FormId) -> bool {
        self.cell_of(actor).is_some_and(|c| !self.loaded_cells.contains(&c)) && self.no_low_level_processing(actor)
    }

    /// Whether `actor` (or the actor that speaks for it) is held by a conversation with a
    /// player in a co-op game, this game's own or another player's ([`Game::coop_talking`]).
    /// Single player is as before: game time stands still behind the conversation. The
    /// conversation holds the speaker where it stands while the world runs on behind it
    /// (`Game::world_runs_in_menu`): a package change a line's script asks for (EvaluatePackage,
    /// AddScriptPackage, ResetAI) takes effect once the conversation closes
    /// ([`Game::release_conversation_packages`]) [design: a speaker walking off in the middle
    /// of the line it is saying, a co-op host's world not being paused as a single-player
    /// one is; the stage that script belongs to then goes on as in single player].
    pub fn in_player_conversation(&self, actor: FormId) -> bool {
        if !self.coop_game {
            return false;
        }
        let who = self.talker(actor).0;
        self.dialogue.as_ref().is_some_and(|c| self.talker(c.actor).0 == who) || self.in_another_players_talk(actor)
    }

    /// Whether `trigger`'s OnTrigger block for the player waits for a co-op conversation to
    /// close, the player still standing in it. In single player no trigger block runs behind
    /// a conversation, the game standing still; in co-op the world runs on
    /// ([`Game::world_runs_in_menu`]), so what stands still then is
    /// - every trigger's per-frame block for the player while this player talks; and
    /// - while another player talks, the block of a trigger whose script names that speaker.
    ///
    /// [design: co-op only; observed: a co-op host's log, 0.10.0, issue #6807: Angela
    /// Williams's greeting (INFO 0x000F1B05) gave the controls back, and 18 ms later, the
    /// conversation still open, V22AngelaWilliamsTalkTrigger (SCPT 0x0017B776) took them
    /// again, her Dialogue package being current until the conversation closes
    /// ([`Game::let_go_talked_package`]); nothing gave them back after it.] The player
    /// entering or leaving a trigger still runs its blocks.
    pub fn trigger_waits_for_talk(&self, trigger: FormId) -> bool {
        if !self.coop_game {
            return false;
        }
        if self.dialogue.is_some() && self.party.guest.is_none() {
            return true;
        }
        if self.coop_talking.is_empty() && !self.party_talks_open() {
            return false;
        }
        let Some(unit) = self.ref_script(trigger).and_then(|s| self.data.enabled_script(s)) else { return false };
        unit.unit.refs.iter().any(|slot| match slot {
            fnv_script::unit::RefSlot::Form(f) => {
                let f = FormId(*f);
                f != FormId::PLAYER_REF && (self.in_player_conversation(f) || self.party_talks_with(f))
            }
            _ => false,
        })
    }

    /// A package change asked of `actor` while a co-op conversation holds it: noted, to be
    /// taken up by [`Game::release_conversation_packages`]. Returns whether it was held.
    pub(crate) fn hold_for_talk(&mut self, actor: FormId, asked: Option<FormId>) -> bool {
        let held = self.in_player_conversation(actor);
        if held {
            self.conversation_held.insert(actor, asked);
        }
        held
    }

    /// The package `actor` runs as a condition or script asks (GetIsCurrentPackage): the one a
    /// conversation holds back, if it holds one back, else the current package. A later line of
    /// the same conversation thus reads what an earlier line's script asked for, as in
    /// single player [design].
    pub fn asked_package(&mut self, actor: FormId) -> Option<FormId> {
        match self.conversation_held.get(&actor) {
            Some(p) => *p,
            None => self.current_package(actor),
        }
    }

    /// The actors held by a conversation whose conversation is over choose their package
    /// again, as EvaluatePackage makes them ([`Game::in_player_conversation`]).
    pub(crate) fn release_conversation_packages(&mut self) {
        if self.conversation_held.is_empty() {
            return;
        }
        let ready: Vec<FormId> = self.conversation_held.keys().copied().filter(|a| !self.in_player_conversation(*a)).collect();
        for a in ready {
            self.conversation_held.remove(&a);
            let restart = self.conversation_restarts.remove(&a);
            if self.present(a) && !self.extra.get(&a).is_some_and(|e| e.dead) && !self.ai_off(a) {
                self.evaluate_package(a);
                // A finished package taken up again meanwhile begins afresh now, as it does
                // outside a conversation, if it is still the one chosen (#7046).
                if let Some(p) = restart {
                    self.restart_package(a, p);
                }
            }
        }
    }

    /// The layer that carries packages out reports that the actor's current package
    /// reached its goal (the destination, the target found, the patrol's last point):
    /// a Must Complete or Must Reach Location package may now be replaced, and, when
    /// the AI runs packages, its end script and OnPackageDone run [documented: GECK
    /// wiki, Category:Packages].
    ///
    /// A package type with no done state (`PackageType::has_done_state`: Sandbox, Sleep,
    /// Eat, Guard, Wander, Follow, Accompany) never meets its goal: arriving changes
    /// nothing, a script package of that type stays until it is removed or replaced, and
    /// Must Complete keeps holding it (issue #2012). Must Reach Location lets it go
    /// once the actor is there (`package_reached`, issue #6045): the flag is about the
    /// location, not the goal [documented: GECK wiki, Category:Packages, "Must reach
    /// location"].
    pub fn package_goal_met(&mut self, actor: FormId) {
        self.package_settled(actor, true);
    }

    /// The actor uses the furniture its Use Item At package sent it to. The package is not
    /// done while it does: its end script and OnPackageDone do not run [observed:
    /// packages.md §4, actors on furniture read procedure 28 and never 17;
    /// p118a_montgomery_leaves_9793, an end script not run in the 61 s after its actor
    /// stopped at its furniture, nor once another package had followed]. What
    /// a met goal lets go (Must Complete, Must Reach Location, a script package's hold) it
    /// lets go too [design: not measured; else an actor with a Must Complete one would
    /// never leave its furniture].
    pub fn package_in_use(&mut self, actor: FormId) {
        self.package_settled(actor, false);
    }

    /// [`Game::package_goal_met`]; `done` false: without the package's end event.
    fn package_settled(&mut self, actor: FormId, done: bool) {
        let Some(p) = self.extra.get(&actor).and_then(|e| e.current_package.filter(|_| !e.package_goal_met)) else { return };
        if !self.package_has_done_state(p) {
            // The resident walker can report the same resting position on
            // every pass. A repeated report is maintenance, not re-entry.
            let reached = self.extra.get_mut(&actor)
                .is_some_and(|e| std::mem::replace(&mut e.package_reached, true));
            if self.runs_packages() {
                if reached {
                    self.refresh_location_doors(actor, p);
                } else {
                    self.package_location_doors(actor, p);
                }
            }
            return;
        }
        let now = self.time;
        let Some(e) = self.extra.get_mut(&actor) else { return };
        e.package_goal_met = true;
        e.package_goal_met_at = Some(now);
        if self.runs_packages() {
            // The goal met is the place reached: the "at location" doors now, before the
            // end script.
            self.package_location_doors(actor, p);
            if done {
                self.run_package_event(actor, p, 1);
            }
        }
    }

    /// Finish an invalidated errand and let a later evaluation restart it if selected again.
    pub fn finish_invalidated_package(&mut self, actor: FormId, package: FormId) {
        let Some(e) = self.extra.get_mut(&actor).filter(|e| e.current_package == Some(package)) else { return };
        e.package_invalidated = true;
        self.package_goal_met(actor);
        // Given up rather than done: no hold ([`FINISHED_SCRIPT_PACKAGE_HOLD`]) [design].
        if let Some(e) = self.extra.get_mut(&actor) {
            e.package_goal_met_at = None;
        }
    }

    /// Whether `package`'s type has a done state (`PackageType::has_done_state`); a
    /// package with no record counts as having one.
    pub fn package_has_done_state(&self, package: FormId) -> bool {
        self.package_def(&package).is_none_or(|d| d.ty.has_done_state())
    }

    /// For the layer that carries packages out: whether ResetAI or reevaluation of an
    /// invalidated errand asked for `actor`'s package to be taken up afresh
    /// (`RefExtra::ai_reset`). The request is cleared when read [design].
    pub fn take_ai_reset(&mut self, actor: FormId) -> bool {
        // Held with the package while the actor is in a conversation with a player.
        if self.in_player_conversation(actor) {
            return false;
        }
        self.extra.get_mut(&actor).is_some_and(|e| std::mem::take(&mut e.ai_reset))
    }

    /// `actor` runs from a threat under its Flee Not Combat package ([`AiPhase::Fleeing`]),
    /// out of combat: IsFleeing reads 1, and GetCurrentAIPackage and GetCurrentAIProcedure
    /// read FLEE (10 and 16) [observed: issue #7392's capture].
    pub fn flees_by_package(&self, actor: FormId) -> bool {
        self.extra.get(&actor).is_some_and(|e| {
            e.ai_phase == Some(AiPhase::Fleeing) && e.current_package.and_then(|p| self.package_def(&p)).is_some_and(|d| d.ty == crate::package::PackageType::FleeNotCombat)
        })
    }

    /// The layer that carries packages out tells what `actor` does within its package
    /// ([`AiPhase`]; `None`: it does not run the actor now).
    /// An actor that stops travelling (and is still run) has arrived: the package's "at
    /// location" door flags apply at once ([`Game::package_location_doors`]) rather than
    /// at its next periodic choice.
    pub fn set_ai_phase(&mut self, actor: FormId, phase: Option<AiPhase>) {
        let before = match self.extra.get_mut(&actor) {
            Some(e) => std::mem::replace(&mut e.ai_phase, phase),
            None if phase.is_some() => std::mem::replace(&mut self.extra.entry(actor).or_default().ai_phase, phase),
            None => None,
        };
        if before == Some(AiPhase::Travelling) && phase.is_some_and(|p| p != AiPhase::Travelling) && self.runs_packages() {
            if let Some(p) = self.extra.get(&actor).and_then(|e| e.current_package) {
                self.package_location_doors(actor, p);
            }
        }
    }

    /// Update `ai_phase` without firing the `Travelling -> !Travelling`
    /// location-door check so a caller invoking `package_goal_met` directly
    /// afterward triggers location doors exactly once (#129B).
    pub(crate) fn set_ai_phase_quiet(&mut self, actor: FormId, phase: Option<AiPhase>) {
        match self.extra.get_mut(&actor) {
            Some(e) => e.ai_phase = phase,
            None if phase.is_some() => {
                self.extra.entry(actor).or_default().ai_phase = phase;
            }
            None => {}
        }
    }

    /// The layer that carries packages out found no way to `package`'s location: the
    /// actor does not choose it for the next `hours` game hours, and chooses again now
    /// (the next valid package of its list) [hypothesis: the game's behaviour is not
    /// documented; an actor standing still for ever would be the alternative].
    pub fn block_package(&mut self, actor: FormId, package: FormId, hours: f32) -> Option<FormId> {
        let now = self.world.calendar().map(|c| c.days_passed).unwrap_or(0.0);
        let e = self.extra.entry(actor).or_default();
        e.package_blocked.retain(|_, until| *until > now);
        e.package_blocked.insert(package, now + hours / 24.0);
        // The blocked package must not be kept as "the current one" either.
        if e.current_package == Some(package) && e.script_package != Some(package) {
            self.set_package(actor, None);
        }
        self.evaluate_package(actor)
    }

    /// A door was unlocked (a script's Unlock, a key, a lock picked): every package set
    /// aside because its place could not be reached ([`Game::block_package`]) may be
    /// chosen again, and the actors that set one aside choose now. Returns those actors
    /// [hypothesis: the original's handling is not documented; the actor would otherwise
    /// wait out the hour with the way already open].
    pub fn unblock_packages(&mut self) -> Vec<FormId> {
        let actors: Vec<FormId> = self.extra.iter().filter(|(_, e)| !e.package_blocked.is_empty()).map(|(a, _)| *a).collect();
        for &a in &actors {
            if let Some(e) = self.extra.get_mut(&a) {
                e.package_blocked.clear();
            }
            // One in a package's talk chooses after it (`Game::in_package_talk`, #9508).
            if !self.in_package_talk(a) {
                self.evaluate_package(a);
            }
        }
        actors
    }

    /// `actor` was put somewhere else (a script's MoveTo, a door, brought along with the
    /// player): the packages it set aside because their place could not be reached
    /// ([`Game::block_package`]) may be chosen again, and it chooses now, as after an
    /// unlocked door ([`Game::unblock_packages`]). Returns whether it had any [hypothesis:
    /// the original's handling is not documented; #3472: Rex, his follow package set aside
    /// at the scrapyard, stood idle for half an hour next to the player in Jacobstown].
    pub fn unblock_packages_of(&mut self, actor: FormId) -> bool {
        let had = self.extra.get_mut(&actor).is_some_and(|e| {
            let had = !e.package_blocked.is_empty();
            e.package_blocked.clear();
            had
        });
        if had {
            self.evaluate_package(actor);
        }
        had
    }

    /// A list package with a schedule duration and no starting hour runs for that many
    /// game hours from the moment the actor chose it, then ends
    /// ([`Game::end_timed_packages`]) [documented: GECK wiki SetPackDuration "sets the
    /// duration of the actor's current package", the Schedule tab sets it in hours, and
    /// Continue If PC Near holds a package "even if the package should have expired";
    /// hypothesis: counted from the choice, as no starting hour gives another start;
    /// observed: such lists are built as chains, e.g. the Goodsprings geckos' Once Per
    /// Day VCrGeckoFindFood 2 h, VCrGeckoPatrolRunningLinkedRef 3 h, VCrGeckoFindFood02
    /// 2 h, VCrGeckoPatrolRunning02LinkedRef 3 h, then a sandbox with no duration].
    /// A package with a starting hour ends with its window instead (the schedule
    /// check). A script package (AddScriptPackage) with a duration and no starting hour
    /// is timed the same way: done before its time, it stays until the time is up
    /// ([`Game::select_package`]) [observed: the Strip's SS2 scene,
    /// npc-behaviour-compare.md §10.1; hypothesis: from the moment it was given, as for a
    /// list package from its choice].
    fn start_schedule_duration(&mut self, actor: FormId) {
        let Some(e) = self.extra.get(&actor) else { return };
        let Some(p) = e.current_package else { return };
        let Some(def) = self.package_def(&p) else { return };
        if def.schedule.hour >= 0 || def.schedule.duration == 0 {
            return;
        }
        let now = self.world.calendar().map(|c| c.days_passed as f64).unwrap_or(0.0);
        let e = self.extra.entry(actor).or_default();
        e.package_ends = Some((p, now + def.schedule.duration as f64 / 24.0));
        e.package_ends_by_schedule = true;
    }

    /// Packages whose time is up end (SetPackDuration's, or the schedule duration of
    /// [`Game::start_schedule_duration`] once the package's goal was met): the package counts as done (its end script
    /// and OnPackageDone run, as for a goal met), the actor lets it go and chooses again
    /// at once, by the usual rules [hypothesis: what "duration" ends into is not
    /// documented; choosing again may pick the same package, which then starts afresh
    /// with its begin script; a Once Per Day package is not chosen again, which is what
    /// the flag is for: "not immediately selected again after being completed",
    /// documented: GECK wiki, Category:Packages]. A schedule duration does not end a
    /// package that is held ([`Game::package_held`]: Must Complete or Must Reach
    /// Location before its goal, Continue If PC Near with the player in the cell)
    /// [documented: the flags "will not terminate" until then]. With no other valid
    /// package the actor keeps the ended one [hypothesis, as the keep rule of
    /// [`Game::select_package`]], as a package it never left: no end doors, change script
    /// or OnPackageChange (#7046); its goal is forgotten and the AI works it again
    /// (`ai_reset`) [design]. A package changed in the meantime drops the timer.
    /// A package whose talk with another actor still goes on ends after it
    /// ([`Game::in_package_talk`], #9508).
    pub fn end_timed_packages(&mut self) {
        self.finish_package_talks();
        self.extra.refresh_index();
        if self.extra.index.package_ends.is_empty() {
            return;
        }
        let now = self.world.calendar().map(|c| c.days_passed as f64).unwrap_or(0.0);
        let mut due = Vec::new();
        let mut stale = Vec::new();
        for &a in &self.extra.index.package_ends {
            match self.extra.get(&a).and_then(|e| e.package_ends.map(|(p, until)| (e.current_package, p, until))) {
                Some((curr, p, until)) if curr == Some(p) => {
                    if now >= until {
                        due.push(a);
                    }
                }
                _ => stale.push(a),
            }
        }
        for a in stale {
            if let Some(e) = self.extra.get_mut(&a) {
                e.package_ends = None;
            }
        }
        for a in due {
            if self.extra.get(&a).is_some_and(|e| e.dead) || self.ai_off(a) {
                self.extra.entry(a).or_default().package_ends = None;
                continue;
            }
            if self.in_package_talk(a) {
                continue;
            }
            if self.extra.get(&a).is_some_and(|e| e.package_ends_by_schedule) {
                match self.package_held(a) {
                    // Its time is up: the actor wants to end it (IsContinuingPackagePCNear).
                    Some("continue if PC near") => {
                        // Not a package that runs on past its time until its goal is met.
                        let p = self.extra.get(&a).and_then(|e| e.current_package);
                        let runs_on = p.is_none_or(|p| self.package_has_done_state(p)) && self.extra.get(&a).is_some_and(|e| !e.package_goal_met);
                        self.extra.entry(a).or_default().continuing_pc_near |= !runs_on;
                        continue;
                    }
                    Some(_) => continue,
                    None => {}
                }
            }
            // A schedule duration ends the package only once its goal was met; until then
            // it runs on past its time, and ends as soon as the goal is met [observed:
            // owner-decision-captures.md §4 and §7, the Goodsprings geckos' Once Per Day
            // FindFood (2 h) and patrol (3 h) ran 4.7 to 13 h when they never finished,
            // and a FindFood that reached DONE ended 2 h after it began].
            // A type with no done state never meets its goal: its schedule duration ends
            // it on time, with no end script, and a script package of that type is let
            // go then (issue #2012) [design].
            let p = self.extra.get(&a).and_then(|e| e.current_package);
            let done_state = p.is_none_or(|p| self.package_has_done_state(p));
            if done_state && self.extra.get(&a).is_some_and(|e| e.package_ends_by_schedule && !e.package_goal_met) {
                continue;
            }
            // #113 / #150 Stage-1 guardrail: admitted headless TES4 UseItemAt / Find-ACTI
            // packages must not report Done on explicit SetPackDuration expiry before verified use.
            if let Some(pkg) = p {
                if (self.is_headless_use_item_at_s1_shape(pkg)
                    || self.is_headless_find_acti_shape(pkg))
                    && self.extra.get(&a).is_some_and(|e| !e.package_goal_met)
                {
                    if let Some(e) = self.extra.get_mut(&a) {
                        e.package_ends = None;
                    }
                    continue;
                }
            }
            let e = self.extra.entry(a).or_default();
            e.package_ends = None;
            // Its time is up: the duration ends it, with no further hold
            // ([`FINISHED_SCRIPT_PACKAGE_HOLD`] is for one with no duration).
            e.package_goal_met_at = None;
            if !done_state && e.script_package == p {
                e.script_package = None;
            }
            self.package_goal_met(a);
            // The actor chooses before it leaves the ended package (not
            // `evaluate_package`, which leaves it as soon as the choice finds nothing):
            // kept for want of another, it never left, so no end doors, change script or
            // OnPackageChange run (#7046). An ended list package is set aside during the
            // choice, so that it is not kept by the keep rule and Once Per Day counts it
            // as done, as when the actor had let it go first.
            let list_package = p.filter(|p| self.extra.get(&a).is_some_and(|e| e.script_package != Some(*p)));
            if list_package.is_some() {
                self.extra.entry(a).or_default().current_package = None;
            }
            let next = self.select_package(a);
            if list_package.is_some() {
                self.extra.entry(a).or_default().current_package = p;
            }
            let Some(next) = next else {
                // Nothing else is valid: the ended package goes on (no begin script),
                // its goal forgotten as when it was let go and taken back. The AI takes it
                // up afresh (`ai_reset`), as the let-go and choice did: otherwise it would
                // stay done at the old goal, never report it met again, and a Must
                // Complete package would hold for good [design].
                let e = self.extra.entry(a).or_default();
                e.package_invalidated = false;
                e.package_goal_met = false;
                e.package_activation_gen = e.package_activation_gen.wrapping_add(1);
                e.package_relocated = false;
                e.package_reached = false;
                e.ai_reset = true;
                continue;
            };
            if list_package.is_some() {
                // Let go, then chosen: the same package chosen again starts afresh (its
                // begin script, its schedule duration counted again).
                self.set_package(a, None);
                // A change script that chose again (EvaluatePackage) has the last word. (A
                // speaker a conversation holds still has the ended package: it goes on
                // to hold the choice.)
                if !self.in_player_conversation(a) && self.extra.get(&a).is_some_and(|e| e.current_package.is_some()) {
                    continue;
                }
            }
            self.set_package(a, Some(next));
        }
    }

    /// Finish a discontinuous move after placement succeeded (MoveTo, a follower
    /// brought along, or a scripted door activation) [design: functions/refs.rs,
    /// followers.rs, game.rs]. Ordinary walking uses `set_actor_place` instead.
    pub(crate) fn note_relocated(&mut self, reference: FormId, cell: Option<FormId>, pos: [f32; 3]) {
        if self.is_oblivion() {
            if reference == FormId::PLAYER_REF {
                self.oblivion_scripts.companion_arrivals.clear();
            } else {
                self.oblivion_scripts.companion_arrivals.remove(&reference);
            }
            self.queue_travel_check(reference);
            if let Some(e) = self.extra.get_mut(&reference) {
                e.low_trip = None;
            }
        }
        if self.ref_script(reference).is_some() {
            self.moved.insert(reference);
        }
        if reference != FormId::PLAYER_REF {
            self.teleported.insert(reference);
            // Moved away by a script: no talk keeps either side in its package.
            self.package_talks.retain(|a, t| *a != reference && t.target != reference);
            // A script relocating an actor running a Must Complete / Must Reach Location
            // package lets the next choice drop it if it is no longer valid (issue #3041:
            // VERStalkersSouth01 moves the night stalkers to their holding interior and
            // clears StalkersOn without calling EvaluatePackage) [design].
            if let Some(e) = self.extra.get_mut(&reference).filter(|e| e.current_package.is_some()) {
                e.package_relocated = true;
            }
            // A drawn object is redrawn at its destination, as after SetPos.
            if !is_actor_base(self.world.forms, functions::base_of(self, reference).unwrap_or(FormId(0))) {
                self.turned.insert(reference);
            }
        }
        self.emit(EventKind::Moved { reference, cell, pos });
    }

    /// The references a script put somewhere since the last call (MoveTo or a door; see
    /// [`Game::teleported`]).
    pub fn take_teleported(&mut self) -> BTreeSet<FormId> {
        std::mem::take(&mut self.teleported)
    }

    /// Put an actor somewhere without a trace event: the layer that moves actors calls
    /// this as they walk (a script's MoveTo is traced; a step is not).
    pub fn set_actor_place(&mut self, actor: FormId, cell: Option<FormId>, pos: [f32; 3], heading: f32) -> Result<(), String> {
        let s = self.world.get(actor).map_err(|e| e.to_string())?;
        s.cell = cell;
        s.pos = pos;
        s.rot[2] = heading;
        if self.ref_script(actor).is_some() {
            self.moved.insert(actor);
        }
        Ok(())
    }

    /// Why the game's own periodic choice would leave the current package alone, if
    /// it would: the package is Must Complete and has not met its goal, or Must Reach
    /// Location and the actor has not got there (its goal met, or, for a type with no
    /// done state, its location reached: `package_reached`), or it is Continue If PC Near and the player is in the actor's cell
    /// [documented: GECK wiki, Category:Packages flags].
    pub fn package_held(&self, actor: FormId) -> Option<&'static str> {
        let e = self.extra.get(&actor)?;
        let def = self.package_def(&e.current_package?)?;
        if !e.package_goal_met && !e.package_relocated {
            if def.has(flags::MUST_COMPLETE) {
                return Some("must complete");
            }
            // Arriving ends Must Reach Location even for a type whose goal is never met
            // (a Guard package: TrudyRef's gunfight post, issue #6045).
            if def.has(flags::MUST_REACH_LOCATION) && !e.package_reached {
                return Some("must reach location");
            }
        }
        let cell = self.cell_of(actor);
        if def.has(flags::CONTINUE_IF_PC_NEAR) && cell.is_some() && cell == self.cell_of(FormId::PLAYER_REF) {
            return Some("continue if PC near");
        }
        None
    }

    /// [design] Let changes to a quest wake its loaded PACK consumers on
    /// the next normal AI tick. Do not re-enter scripts from SetStage.
    pub(crate) fn wake_stage_packages(&mut self, quest: FormId) {
        if !self.is_oblivion() || !self.runs_packages() || self.loaded_cells.is_empty() {
            return;
        }
        for actor in self.running_package_actors(|_| true) {
            if !self.cell_of(actor).is_some_and(|cell| self.loaded_cells.contains(&cell)) {
                continue;
            }
            let affected = self.package_list(actor).into_iter().any(|id| {
                self.package_def(&id).is_some_and(|def| def.conditions.iter().any(|c| {
                    // TES4 GetStage and GetStageDone, first argument is the quest.
                    matches!(c.function, 58 | 59)
                        && c.params.first().and_then(|arg| arg.value()).and_then(|v| v.as_form()) == Some(quest.0)
                }))
            });
            if affected {
                self.extra.entry(actor).or_default().package_due = Some(self.time);
                self.package_scan_due = self.time;
            }
        }
    }

    /// The periodic choice the game makes for an actor (about every 10 seconds
    /// [documented: "seem to be", GECK wiki; observed: actors switched 0.4 to 26 real
    /// seconds after a schedule boundary]): choose again unless the current package is
    /// held ([`Game::package_held`]).
    pub fn update_package(&mut self, actor: FormId) -> Option<FormId> {
        self.finish_package_talks();
        if self.in_package_talk(actor) {
            return self.extra.get(&actor).and_then(|e| e.current_package);
        }
        match self.package_held(actor) {
            // A TES4 Wander can have no completion event. Retain its travel
            // hold against lower priorities, but don't starve newly eligible
            // higher-ranked packages. Never displace a scripted order.
            Some("must reach location") if self.is_oblivion() => {
                if let Some(old) = self.extra.get(&actor)
                    .filter(|e| e.script_package.is_none())
                    .and_then(|e| e.current_package)
                    .filter(|id| self.package_def(id).is_some_and(|d| {
                        d.ty == crate::package::PackageType::Wander
                            && !(d.has(flags::CONTINUE_IF_PC_NEAR) && self.cell_of(actor).is_some()
                                && self.cell_of(actor) == self.cell_of(FormId::PLAYER_REF))
                    }))
                {
                    let list = self.package_list(actor);
                    if let Some(rank) = list.iter().position(|p| *p == old) {
                        if let Some(next) = self.select_package(actor).filter(|p| list[..rank].contains(p)) {
                            self.set_package(actor, Some(next));
                        }
                    }
                }
            }
            Some("continue if PC near") => {
                // Whether the choice wanted another package is what
                // IsContinuingPackagePCNear reads ([`Game::continuing_package_pc_near`]).
                let wants = self.would_choose_another(actor);
                if let Some(e) = self.extra.get_mut(&actor) {
                    e.continuing_pc_near = wants;
                }
            }
            Some(_) => {}
            None => {
                if let Some(e) = self.extra.get_mut(&actor) {
                    e.continuing_pc_near = false;
                }
                let (chosen, refused) = self.select_package_with_refusals(actor);
                if chosen.is_some() {
                    // Its conditions pass again (or it is replaced): failing later is not
                    // its begin script's doing.
                    if let Some(e) = self.extra.get_mut(&actor) {
                        e.package_begun_past = false;
                    }
                }
                let package = chosen.or_else(|| self.begun_past_its_conditions(actor));
                self.note_no_package(actor, package.is_none().then_some(refused));
                self.set_package(actor, package);
            }
        }
        self.extra.get(&actor).and_then(|e| e.current_package)
    }

    /// A TES4 location lock is an arrival action. Repeating it whenever
    /// a cell streams or an AI timer fires would undo a subsequent pick.
    /// Starts, actual arrivals and departures still run their own actions.
    fn refresh_location_doors(&mut self, actor: FormId, package: FormId) {
        if self.is_oblivion() && self.package_def(&package).is_some_and(|d| d.has(flags::LOCK_DOORS_AT_LOCATION)) {
            return;
        }
        self.package_location_doors(actor, package);
    }

    /// Reconcile a resident on arrival or cell entry without restarting an
    /// unchanged package. Start/end belong to set_package, while an at-location
    /// unlock also applies to a package already running when the cell loads.
    pub fn sync_resident_package(&mut self, actor: FormId) -> Option<FormId> {
        if !self.is_oblivion() || !self.runs_packages() {
            return None;
        }
        let before = self.extra.get(&actor).and_then(|e| e.current_package);
        let package = self.update_package(actor)?;
        if before == Some(package) {
            self.refresh_location_doors(actor, package);
        }
        self.package_chosen(actor);
        Some(package)
    }

    /// Reconcile a resident through the authoritative [`Self::sync_resident_package`] /
    /// [`Self::update_package`] path (preserving all mandatory package holds such as
    /// `Must Reach Location` and `Must Complete`) evaluated at a recorded `(calendar,
    /// game_time)` snapshot for chronological replay of deferred boundary refreshes.
    /// Restores the live simulation clock and any calendar globals not intentionally
    /// mutated by a package script during evaluation.
    pub fn sync_resident_package_at(
        &mut self,
        actor: FormId,
        calendar: Option<fnv_sim::clock::Calendar>,
        game_time: f64,
    ) -> Option<FormId> {
        if !self.is_oblivion() || !self.runs_packages() {
            return None;
        }
        let saved_time = self.time;
        let saved_cal = self.world.calendar().ok();
        let swap_cal = calendar.filter(|snap| saved_cal.as_ref() != Some(snap));
        if let Some(snap) = swap_cal {
            let _ = self.world.set_calendar(snap);
        }
        self.time = game_time;
        let package = self.sync_resident_package(actor);
        self.time = saved_time;
        if let (Some(snap), Some(saved)) = (swap_cal, saved_cal) {
            if let Ok(after) = self.world.calendar() {
                let merged = fnv_sim::clock::Calendar {
                    year: if after.year.to_bits() == snap.year.to_bits() {
                        saved.year
                    } else {
                        after.year
                    },
                    month: if after.month.to_bits() == snap.month.to_bits() {
                        saved.month
                    } else {
                        after.month
                    },
                    day: if after.day.to_bits() == snap.day.to_bits() {
                        saved.day
                    } else {
                        after.day
                    },
                    hour: if after.hour.to_bits() == snap.hour.to_bits() {
                        saved.hour
                    } else {
                        after.hour
                    },
                    days_passed: if after.days_passed.to_bits() == snap.days_passed.to_bits() {
                        saved.days_passed
                    } else {
                        after.days_passed
                    },
                };
                let _ = self.world.set_calendar(merged);
            }
        }
        package
    }

    /// Whether the package choice ([`Game::select_package`]) would now give `actor` a
    /// package other than its current one, without making the choice: the script
    /// package a finished choice would remove is kept.
    fn would_choose_another(&mut self, actor: FormId) -> bool {
        let Some(current) = self.extra.get(&actor).and_then(|e| e.current_package) else { return false };
        self.would_choose(actor) != Some(current)
    }

    /// What the package choice ([`Game::select_package`]) would now give `actor`, without
    /// making the choice: the script package a finished choice would remove is kept.
    fn would_choose(&mut self, actor: FormId) -> Option<FormId> {
        let script = self.extra.get(&actor).and_then(|e| e.script_package);
        let chosen = self.select_package(actor);
        if let Some(e) = self.extra.get_mut(&actor) {
            e.script_package = script;
        }
        chosen
    }

    /// `IsContinuingPackagePCNear`: the actor wants another package but its current
    /// one, flagged Continue If PC Near, holds it because the player is in its cell
    /// [documented: GECK wiki IsContinuingPackagePCNear, "the actor wants to switch to
    /// a new package but can't because the player is in the same cell"]. "Wants" is
    /// what the last periodic choice or schedule duration end found
    /// (`RefExtra::continuing_pc_near`), read with the hold as it is now, so the
    /// player leaving the cell reads 0 at once [hypothesis: whether the original
    /// latches the wish at its periodic choice or checks it at each call is not known;
    /// issue #7376].
    pub fn continuing_package_pc_near(&self, actor: FormId) -> bool {
        self.extra.get(&actor).is_some_and(|e| e.continuing_pc_near) && self.package_held(actor) == Some("continue if PC near")
    }

    /// The actors scripts created at run time (PlaceAtMe of an NPC_, CREA or leveled
    /// actor list) that are still in the world: they take part in the AI, detection and
    /// combat as placed actors do.
    pub fn created_actors(&self) -> Vec<FormId> {
        let forms = self.world.forms;
        self.world.created().filter(|(_, s)| !s.deleted() && is_actor_base(forms, s.base)).map(|(id, _)| id).collect()
    }

    /// Placed actors whose packages the periodic choice covers: those in loaded cells
    /// and those that already run a package, but for unloaded ones flagged No Low Level
    /// Processing [hypothesis: the game goes on choosing for
    /// actors it has started; observed: actors in unloaded interiors changed package at
    /// their schedule, together, ai-observer.md §7].
    fn loaded_actor_refs(&self) -> BTreeSet<FormId> {
        let placed = self.world.placed;
        let is_actor = |r: &FormId| placed.get(*r).is_some_and(|p| matches!(&p.sig, b"ACHR" | b"ACRE"));
        let mut out: BTreeSet<FormId> = BTreeSet::new();
        for c in &self.loaded_cells {
            if let Some(actors) = placed.actors_in_cell(*c) {
                out.extend(actors.iter().copied());
            } else {
                out.extend(placed.by_cell.get(c).into_iter().flatten().filter(|r| is_actor(r)));
            }
        }
        out.extend(self.moved_in(&self.loaded_cells).into_iter().filter(is_actor));
        // Actors scripts created (PlaceAtMe) choose packages as placed ones do: those
        // in the loaded cells, from the world's index by cell rather than every
        // reference ever created (`Game::created_actors`, deleted ones included; #1992).
        let forms = self.world.forms;
        let mut here = Vec::new();
        for &c in &self.loaded_cells {
            self.world.changed_in_cell(c, &mut here);
        }
        out.extend(here.into_iter().filter(|&r| {
            r >= FormId::FIRST_DYNAMIC && self.world.peek(r).is_some_and(|s| !s.deleted() && is_actor_base(forms, s.base))
        }));
        out.retain(|r| self.cell_of(*r).is_some_and(|c| self.loaded_cells.contains(&c)));
        out
    }

    fn enable_pkg_global_ready(&self) -> bool {
        self.is_oblivion()
            && self.cfg.headless_packages
            && self.runs_packages()
            && !self.world_logic_off
            && !self.loading
            && !self.in_menu()
            && !self.gaps.jip3.time_frozen
    }

    fn has_enable_ancestor(&self, id: FormId, root: FormId) -> bool {
        let mut cur = id;
        let mut seen = Vec::new();
        while !self.world.keeps_own_enable(cur) {
            let Some(ep) = self.world.enable_parent(cur) else { return false };
            if ep.reference == root {
                return true;
            }
            if seen.contains(&ep.reference) || ep.reference == id {
                return false;
            }
            seen.push(ep.reference);
            cur = ep.reference;
        }
        false
    }

    fn enable_pkg_actor_ready(&self, actor: FormId) -> bool {
        if actor == FormId::PLAYER_REF || !self.enable_pkg_global_ready() {
            return false;
        }
        if self.cell_of(actor).is_none_or(|c| !self.loaded_cells.contains(&c)) {
            return false;
        }
        if self.travel_deleted(actor) || self.in_actor_conversation(actor) {
            return false;
        }
        let Some(base) = functions::base_of(self, actor) else {
            return false;
        };
        if !is_actor_base(self.world.forms, base) || self.travel_deleted(base) {
            return false;
        }
        self.walker_ready(actor)
    }

    /// Loaded actors that are currently not present and are `root` itself or have
    /// `root` as a transitive enable parent, snapshotted immediately before `root`
    /// transitions to enabled so only genuine `!present -> present` edges trigger
    /// synchronous TES4 enable-time package evaluation (#121 Gate 2).
    pub(crate) fn snapshot_disabled_enable_targets(&self, root: FormId) -> Vec<FormId> {
        if !self.enable_pkg_global_ready() {
            return Vec::new();
        }
        let mut candidates = self.loaded_actor_refs();
        candidates.insert(root);
        candidates
            .into_iter()
            .filter(|&actor| {
                actor != FormId::PLAYER_REF
                    && !self.present(actor)
                    && (actor == root || self.has_enable_ancestor(actor, root))
            })
            .collect()
    }

    /// Synchronously evaluate packages for loaded actors that just transitioned from
    /// `!present` to `present` under TES4 headless scheduling, matching stock 2006
    /// Oblivion `1.2.0416` (`P3v2`/`P3v3` same-pass `Enable` proof) without resetting
    /// `package_scan_due` or per-actor `package_due` deadlines (#121 Gate 2).
    pub(crate) fn evaluate_newly_enabled_packages(&mut self, candidates: &[FormId]) {
        if candidates.is_empty() || !self.enable_pkg_global_ready() {
            return;
        }
        for &actor in candidates {
            if !self.enable_pkg_actor_ready(actor) {
                continue;
            }
            if !self.enable_pkg_active.insert(actor) {
                continue;
            }
            self.update_package(actor);
            self.enable_pkg_active.remove(&actor);
        }
    }

    pub fn package_actors(&self) -> BTreeSet<FormId> {
        let placed = self.world.placed;
        let is_actor = |r: &FormId| placed.get(*r).is_some_and(|p| matches!(&p.sig, b"ACHR" | b"ACRE"));
        let mut out = self.loaded_actor_refs();
        let forms = self.world.forms;
        // A created actor that runs a package stays covered once its cell unloads, as a
        // placed one does (#7046). Unloaded actors flagged No Low Level Processing are
        // left out until their cell loads (`Game::unloaded_without_low_level`, #7417).
        let runs = |r: &FormId| is_actor(r) || (*r >= FormId::FIRST_DYNAMIC && self.world.peek(*r).is_some_and(|s| !s.deleted() && is_actor_base(forms, s.base)));
        out.extend(self.running_package_actors(runs).into_iter().filter(|r| !self.unloaded_without_low_level(*r)));
        out
    }

    /// All references currently carrying a `RefExtra::current_package`, read from the
    /// lazy `ExtraIndex::packaged` set + pending dirty refs without scanning non-packaged
    /// containers, doors, or clutter in `Game::extra`.
    pub fn packaged_actors(&self) -> Vec<FormId> {
        self.running_package_actors(|_| true)
    }

    /// The placed actors running a package (`RefExtra::current_package`), loaded or not:
    /// from the lazy `ExtraIndex` and the writes it has not taken yet, not a walk over
    /// every reference a playthrough touched (#1992) [design].
    fn running_package_actors(&self, is_actor: impl Fn(&FormId) -> bool) -> Vec<FormId> {
        if self.extra.index.initialized {
            // The index is exact for every reference but those written since it was
            // last brought up to date: only those are read again.
            let dirty = self.extra.dirty_refs();
            let mut out: Vec<FormId> = self.extra.index.packaged.iter().copied().filter(|r| !dirty.contains(r) && is_actor(r)).collect();
            out.extend(dirty.iter().copied().filter(|r| is_actor(r) && self.extra.get(r).is_some_and(|e| e.current_package.is_some())));
            out
        } else {
            self.extra.iter().filter(|(r, e)| e.current_package.is_some() && is_actor(r)).map(|(r, _)| *r).collect()
        }
    }

    /// What bears on `actor`'s package choice besides its packages, in words for a log
    /// (#9863): what keeps it from choosing or from carrying its package out, and when the
    /// periodic choice has it next (a time past means that the choice passes it over).
    pub fn package_choice_state(&self, actor: FormId) -> String {
        let e = self.extra.get(&actor);
        let mut out: Vec<String> = [
            (!self.present(actor), "disabled or deleted"),
            (self.is_dead(actor), "dead"),
            (self.ai_off(actor), "its AI off"),
            (e.is_some_and(|e| e.out_cold()), "unconscious"),
            (e.is_some_and(|e| e.restrained), "restrained"),
            (self.awareness.state(actor).in_combat(), "in combat"),
            (!self.cell_of(actor).is_some_and(|c| self.loaded_cells.contains(&c)), "its cell not loaded"),
        ]
        .into_iter()
        .filter(|w| w.0)
        .map(|w| w.1.to_string())
        .collect();
        out.push(match e.and_then(|e| e.package_due) {
            Some(due) => format!("next choice in {:.0} s", due - self.time),
            None => "no periodic choice yet".into(),
        });
        out.join(", ")
    }

    /// [design] An occupied interior can affect a loaded doorway even before
    /// the player enters. Admit only door schedules, without loading the cell
    /// or starting unrelated low-process packages.
    fn adjacent_door_schedules(&mut self) {
        let placed = self.world.placed;
        let mut rooms = BTreeSet::new();
        for cell in &self.loaded_cells {
            for &id in placed.teleport_refs.get(cell).into_iter().flatten() {
                let Some(tp) = placed.get(id).and_then(|r| r.teleport) else {
                    continue;
                };
                let Some(room) = placed.teleport_cell(&tp) else {
                    continue;
                };
                if !self.loaded_cells.contains(&room)
                    && !placed.cell_world.contains_key(&room)
                    && self.present(id)
                    && self.present(tp.door)
                    && placed
                        .get(tp.door)
                        .and_then(|r| r.teleport)
                        .is_some_and(|back| back.door == id)
                    && (self.world.lock_of(id).is_some() || self.world.lock_of(tp.door).is_some())
                {
                    rooms.insert(room);
                }
            }
        }
        if rooms.is_empty() {
            return;
        }
        let mut candidates = self.moved_in(&rooms);
        for cell in &rooms {
            if let Some(actors) = placed.actors_in_cell(*cell) {
                candidates.extend(actors.iter().copied());
            } else {
                candidates.extend(placed.by_cell.get(cell).into_iter().flatten().copied());
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        for actor in candidates {
            if !placed
                .get(actor)
                .is_some_and(|r| is_actor_base(self.world.forms, r.base))
                || !self.cell_of(actor).is_some_and(|c| rooms.contains(&c))
                || self.extra.get(&actor).is_some_and(|e| e.current_package.is_some())
                || !self.low_resident(actor)
            {
                continue;
            }
            let door_flags = flags::UNLOCK_DOORS_AT_LOCATION
                | flags::UNLOCK_DOORS_AT_START
                | flags::UNLOCK_DOORS_AT_END
                | flags::LOCK_DOORS_AT_LOCATION
                | flags::LOCK_DOORS_AT_START
                | flags::LOCK_DOORS_AT_END;
            if !self
                .package_list(actor)
                .into_iter()
                .chain(self.extra.get(&actor).and_then(|e| e.script_package))
                .any(|p| self.package_def(&p).is_some_and(|def| def.flags & door_flags != 0))
            {
                continue;
            }
            let Some(p) = self.select_package(actor) else { continue };
            if self.package_def(&p).is_some_and(|def| def.flags & door_flags != 0) {
                self.set_package(actor, Some(p));
            }
        }
    }

    /// Every actor the periodic choice covers chooses now, as at its turn
    /// ([`Game::update_package`]), with the packages' begin, end and change scripts; its
    /// turns in the interval stay as they were. For game time that passes while a menu
    /// holds the game (an hour of a wait or a sleep): the periodic choice goes by
    /// [`Game::time`], which stands still there. [engineering choice: what the original's
    /// actors do while the player waits is not described by any source read;
    /// docs/spec-notes/wait-menu.md §7.]
    pub fn choose_packages_now(&mut self) {
        if !self.runs_packages() {
            return;
        }
        self.end_timed_packages();
        if self.is_oblivion() {
            self.low_travel_scan(true);
            self.adjacent_door_schedules();
        }
        for a in self.package_actors() {
            if self.owns_unloaded_trip(a) {
                continue;
            }
            if self.present(a) && !self.extra.get(&a).is_some_and(|e| e.dead) && !self.ai_off(a) {
                self.update_package(a);
            }
        }
    }

    /// Chronologically advance unloaded TES4 resident schedules across a fast-travel
    /// clock jump from `before` through the world's current calendar (up to `hours`),
    /// stepping in bounded hourly increments so multi-hop unloaded actors cross
    /// authorized doors and reach scheduled destinations during the journey rather than
    /// remaining parked in starting interiors until post-arrival ticks [design].
    ///
    /// Preserves any calendar globals intentionally written by package scripts during
    /// intermediate steps and leaves Fallout: New Vegas / Fallout 3 untouched (returns `0`).
    pub fn catch_up_fast_travel_schedules(
        &mut self,
        before: fnv_sim::clock::Calendar,
        hours: f64,
    ) -> usize {
        if !self.is_oblivion() || !self.runs_packages() {
            return 0;
        }
        if !hours.is_finite() || hours <= 0.0 {
            return 0;
        }
        if !before.year.is_finite()
            || !before.month.is_finite()
            || !before.day.is_finite()
            || !before.hour.is_finite()
            || !before.days_passed.is_finite()
        {
            return 0;
        }
        let Ok(final_cal) = self.world.calendar() else {
            return 0;
        };
        if !final_cal.hour.is_finite() || !final_cal.days_passed.is_finite() {
            return 0;
        }
        let elapsed_hours =
            (f64::from(final_cal.days_passed) - f64::from(before.days_passed)) * 24.0;
        if !elapsed_hours.is_finite() || elapsed_hours <= 1e-6 {
            return 0;
        }
        let clamped_hours = elapsed_hours.min(hours);
        let substeps = clamped_hours
            .ceil()
            .clamp(1.0, MAX_FAST_TRAVEL_CATCHUP_STEPS as f64) as usize;
        let step_hours = clamped_hours / (substeps as f64);
        let mut target_cal = final_cal;
        let mut steps = 0usize;

        for step_idx in 0..substeps {
            let step_cal = if step_idx == 0 {
                before
            } else {
                before.advance(step_hours * (step_idx as f64))
            };
            if step_idx > 0
                && f64::from(step_cal.days_passed) >= f64::from(target_cal.days_passed) - 1e-7
            {
                break;
            }
            if self.world.set_calendar(step_cal).is_err() {
                break;
            }
            self.end_timed_packages();
            self.low_travel_scan(true);
            steps += 1;
            if let Ok(after) = self.world.calendar() {
                let (merged, mutated) = merge_script_calendar_edits(step_cal, after, target_cal);
                if mutated {
                    target_cal = merged;
                    break;
                }
            }
        }

        if self
            .world
            .calendar()
            .ok()
            .is_none_or(|cur| !calendar_bits_eq(cur, target_cal))
        {
            let _ = self.world.set_calendar(target_cal);
        }
        self.end_timed_packages();
        self.low_travel_scan(true);
        self.adjacent_door_schedules();
        steps + 1
    }

    /// The periodic package choice, from [`Game::tick`]: every actor chooses when it is
    /// first seen and when its cell loads ([`Game::cells_loaded_choose`]); one in the loaded
    /// area then every `package_interval` seconds from its last choice, one out of it every
    /// [`UNLOADED_PACKAGE_INTERVAL`] unless its low process chooses for it first
    /// ([`Game::package_chosen`]). With no cells loaded (a headless run) every actor
    /// counts as in the loaded area.
    ///
    /// Actors loaded together have their turns together [observed: all within about 1 s,
    /// job p152a_fixed_condition_beside_10408], so they are dealt out over the ticks, at most
    /// [`MOST_CHOICES`] of them in one: a crowd choosing in one frame would be a hitch.
    pub(crate) fn tick_packages(&mut self) {
        let Some(interval) = self.cfg.package_interval.filter(|i| *i > 0.0) else { return };
        self.end_timed_packages();
        if self.time >= self.package_scan_due {
            self.scan_package_actors(interval);
        }
        self.take_package_turns();
    }

    /// Looks over the actors the periodic choice covers: one seen for the first time
    /// chooses now, and the turns before the next look are queued.
    fn scan_package_actors(&mut self, interval: f64) {
        let started = std::time::Instant::now();
        let (now, mut first) = (self.time, 0);
        // Not only when the next turn comes: an actor new here (enabled, created) would
        // stand without a package until then.
        let scan_step = if self.is_oblivion() {
            NEWCOMER_SCAN.min(interval.max(SCAN_STEP))
        } else {
            NEWCOMER_SCAN
        };
        self.package_scan_due = now + scan_step;
        self.package_queue.clear();
        if self.is_oblivion() {
            self.low_travel_scan(false);
            self.adjacent_door_schedules();
        }
        for a in self.package_actors() {
            if self.owns_unloaded_trip(a) || !self.may_choose_by_turn(a) {
                continue;
            }
            // An actor walking into a loaded cell for the first time dresses as one loaded
            // there (`Game::outfit_loaded_actors`).
            let _ = self.world.outfit(a);
            self.maybe_apply_npc_weapon_mods(a);
            let pace = self.package_pace(a, interval);
            let turn = self.time + pace;
            let had = self.extra.get(&a).and_then(|e| e.package_due);
            let due = match had {
                // One that walked into the loaded area goes by the pace there.
                Some(d) => d.min(turn),
                None => {
                    // First sight: choose now. TES4 staggers each actor's initial phase
                    // across the 10 s interval by FormID; FNV waits one full pace.
                    self.update_package(a);
                    first += 1;
                    if self.is_oblivion() {
                        let phase = (a.0.wrapping_mul(2_654_435_761) >> 22) as f64 / 1024.0;
                        now + pace * phase
                    } else {
                        turn
                    }
                }
            };
            if had != Some(due) {
                self.extra.entry(a).or_default().package_due = Some(due);
            }
            if due < self.package_scan_due {
                self.package_queue.insert((due.to_bits(), a));
            }
        }
        let stats = &mut self.package_stats;
        stats.most_first = stats.most_first.max(first);
        stats.longest_scan = stats.longest_scan.max(started.elapsed().as_secs_f64());
    }

    /// The queued turns that have come, the longest overdue first.
    fn take_package_turns(&mut self) {
        let now = self.time;
        // A run without loaded cells has no picture to hold up, and every actor of the
        // world in the queue.
        let most = if self.loaded_cells.is_empty() { usize::MAX } else { MOST_CHOICES };
        let (mut taken, mut started) = (0, None);
        while taken < most {
            let Some(&(bits, a)) = self.package_queue.first() else { break };
            let due = f64::from_bits(bits);
            if due > now {
                break;
            }
            self.package_queue.pop_first();
            // Put off or brought forward since, or no longer one to choose: the next scan
            // has it again.
            if self.extra.get(&a).and_then(|e| e.package_due) != Some(due) || !self.may_choose_by_turn(a) {
                continue;
            }
            started.get_or_insert_with(std::time::Instant::now);
            taken += 1;
            self.update_package(a);
            // Doors kept locked or unlocked while the actor is at the package's location.
            if let Some(p) = self.extra.get(&a).and_then(|e| e.current_package) {
                self.refresh_location_doors(a, p);
            }
            self.package_chosen(a);
        }
        if let Some(started) = started {
            let stats = &mut self.package_stats;
            stats.turns += taken as u64;
            stats.most_turns = stats.most_turns.max(taken);
            stats.longest_turns = stats.longest_turns.max(started.elapsed().as_secs_f64());
        }
    }

    fn may_choose_by_turn(&self, a: FormId) -> bool {
        self.present(a) && !self.extra.get(&a).is_some_and(|e| e.dead) && !self.ai_off(a)
    }

    /// How long after a choice of `a`'s the next one comes.
    fn package_pace(&self, a: FormId, interval: f64) -> f64 {
        if self.is_oblivion() {
            return interval.min(OBLIVION_PACKAGE_INTERVAL);
        }
        let loaded = self.loaded_cells.is_empty() || self.cell_of(a).is_some_and(|c| self.loaded_cells.contains(&c));
        if loaded { interval } else { UNLOADED_PACKAGE_INTERVAL + 2.0 * NEWCOMER_SCAN }
    }

    /// Sets `actor`'s next turn, queued when it comes before the next scan.
    fn set_package_due(&mut self, actor: FormId, due: f64) {
        self.extra.entry(actor).or_default().package_due = Some(due);
        if due < self.package_scan_due {
            self.package_queue.insert((due.to_bits(), actor));
        }
    }

    /// Game hours since `actor`'s current package began, when known (`Extra::package_since`):
    /// how long it has had for the package's walk, a fast travel's hours included (the
    /// arrival takes those out, `fnv_ai::Ai::arrive_after`). `None`:
    /// not known (its first package, chosen out of nowhere, or a save from before #9505).
    pub fn package_age_hours(&self, actor: FormId) -> Option<f64> {
        let since = self.extra.get(&actor)?.package_since?;
        let now = self.world.calendar().ok()?.days_passed;
        Some((f64::from(now) - f64::from(since)).max(0.0) * 24.0)
    }

    /// `actor` has just chosen its package: its next periodic choice counts from here. For
    /// one out of the loaded area that is a little longer than the slowest of its low-process
    /// updates (`fnv_ai::process`), which make the choice there.
    pub fn package_chosen(&mut self, actor: FormId) {
        let Some(interval) = self.cfg.package_interval.filter(|i| *i > 0.0) else { return };
        // One the periodic choice has not seen yet, or passes over (disabled), still gets
        // its first or overdue choice as soon as it does.
        if self.extra.get(&actor).is_some_and(|e| e.package_due.is_some()) && self.may_choose_by_turn(actor) {
            self.set_package_due(actor, self.time + self.package_pace(actor, interval));
        }
    }

    /// `actor`, out of the loaded area but on its way into it, has its periodic choice at
    /// the pace of those inside rather than of the unloaded.
    pub fn package_turn_with_loaded(&mut self, actor: FormId) {
        let Some(interval) = self.cfg.package_interval.filter(|i| *i > 0.0) else { return };
        let pace = if self.is_oblivion() { interval.min(OBLIVION_PACKAGE_INTERVAL) } else { interval };
        let turn = self.time + pace;
        if self.extra.get(&actor).is_some_and(|e| e.package_due.is_none_or(|d| d > turn)) {
            self.set_package_due(actor, turn);
        }
    }

    /// The actors in `cells`, just loaded, choose at once, and every interval from then on
    /// [observed: job p157_coming_back_random_package_10408, a random condition was drawn
    /// again as the player came back and about 19 and 38 s later]. One not seen before does
    /// so anyway.
    pub(crate) fn cells_loaded_choose(&mut self, cells: &[FormId]) {
        if cells.is_empty() || !self.runs_packages() {
            return;
        }
        for a in self.package_actors() {
            if self.cell_of(a).is_some_and(|c| cells.contains(&c)) && self.extra.get(&a).is_some_and(|e| e.package_due.is_some()) {
                self.set_package_due(a, self.time);
            }
        }
    }

    /// `actor`'s periodic choice comes at the next tick rather than at its turn: a
    /// conversation between actors it was in is over [observed: job p150a_random_package_beside_10408,
    /// a random condition was drawn again when a conversation ended].
    pub(crate) fn choose_package_next(&mut self, actor: FormId) {
        if self.runs_packages() && self.extra.get(&actor).is_some_and(|e| e.current_package.is_some()) {
            self.set_package_due(actor, self.time);
        }
    }
}

/// Maximum chronological intermediate catch-up steps performed across one fast-travel
/// clock jump so multi-day journeys stay O(1)-bounded while advancing multi-hop
/// unloaded TES4 schedules across intermediate hour boundaries [design].
const MAX_FAST_TRAVEL_CATCHUP_STEPS: usize = 24;

fn calendar_bits_eq(a: fnv_sim::clock::Calendar, b: fnv_sim::clock::Calendar) -> bool {
    a.year.to_bits() == b.year.to_bits()
        && a.month.to_bits() == b.month.to_bits()
        && a.day.to_bits() == b.day.to_bits()
        && a.hour.to_bits() == b.hour.to_bits()
        && a.days_passed.to_bits() == b.days_passed.to_bits()
}

fn merge_script_calendar_edits(
    snap: fnv_sim::clock::Calendar,
    after: fnv_sim::clock::Calendar,
    fallback: fnv_sim::clock::Calendar,
) -> (fnv_sim::clock::Calendar, bool) {
    let year_changed = after.year.to_bits() != snap.year.to_bits();
    let month_changed = after.month.to_bits() != snap.month.to_bits();
    let day_changed = after.day.to_bits() != snap.day.to_bits();
    let hour_changed = after.hour.to_bits() != snap.hour.to_bits();
    let days_changed = after.days_passed.to_bits() != snap.days_passed.to_bits();
    let any_changed = year_changed || month_changed || day_changed || hour_changed || days_changed;
    let merged = fnv_sim::clock::Calendar {
        year: if year_changed { after.year } else { fallback.year },
        month: if month_changed { after.month } else { fallback.month },
        day: if day_changed { after.day } else { fallback.day },
        hour: if hour_changed { after.hour } else { fallback.hour },
        days_passed: if days_changed { after.days_passed } else { fallback.days_passed },
    };
    (merged, any_changed)
}

/// Whether `base` is an actor base: an NPC_, a CREA, or a leveled list of them (LVLN,
/// LVLC), whose placed reference stands for one of its entries (`crate::templates`).
pub fn is_actor_base(forms: &fnv_sim::FormStore, base: FormId) -> bool {
    matches!(forms.sig(base), Some(s) if [b"NPC_", b"CREA", b"LVLN", b"LVLC"].contains(&&s))
}

#[cfg(test)]
#[path = "oblivion_enable_pkg_121_tests.rs"]
mod enable_pkg_121_tests;

#[cfg(test)]
mod oblivion_package_cadence_tests {
    use super::*;
    use crate::cond::{Cmp, Condition, Operand, RunOn};
    use crate::data::{ActorDef, GameData};
    use crate::game::{Game, GameConfig};
    use crate::package::PackageDef;
    use fnv_esm::{raw::HeaderFormat, LoadOrder, Schema};
    use fnv_script::FunctionTable;
    use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

    fn make_cadence_game(format: HeaderFormat) -> (GameData, FormStore, RefTable, FormId, FormId, FormId, FormId, FormId, FormId, FormId) {
        let plugins: &[fnv_esm::Plugin] = &[];
        let lo = LoadOrder::new(plugins).unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        let schema = Schema::load_dir(root.join("fnv")).unwrap();
        let path = root.join("script/functions.json");
        let catalog: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let mut forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let mut data = GameData::build(&lo, &schema, FunctionTable::load(&path).unwrap(), &catalog, &refs);
        data.header_format = format;

        let loaded_cell = FormId(0xB101);
        let far_cell = FormId(0xB102);
        let global = FormId(0xB103);
        let p1 = FormId(0xB110);
        let p2 = FormId(0xB111);
        let base = FormId(0xB120);

        forms.globals.insert(global, 0.0);
        forms.sigs.insert(global, *b"GLOB");
        data.sigs.insert(global, *b"GLOB");

        let cond_eq = |v: f64| {
            vec![Condition {
                function: 0x004A, // GetGlobalValue (condition index 74 -> opcode 0x104A)
                cmp: Cmp::Eq,
                rhs: Operand::Value(v),
                or: false,
                run_on: RunOn::Subject,
                params: vec![fnv_script::vm::ArgValue::Value(fnv_script::vm::Value::Ref(global.0))],
            }]
        };
        data.package_defs.insert(p1, PackageDef { conditions: cond_eq(0.0), ..Default::default() });
        data.package_defs.insert(p2, PackageDef { conditions: cond_eq(1.0), ..Default::default() });
        data.actors.insert(base, ActorDef { packages: vec![p1, p2], ..Default::default() });
        data.sigs.insert(base, *b"NPC_");
        forms.sigs.insert(base, *b"NPC_");

        (data, forms, refs, loaded_cell, far_cell, global, p1, p2, base, loaded_cell)
    }

    #[test]
    fn oblivion_uses_10s_cadence_everywhere_while_fnv_keeps_20s_and_120s() {
        let advance = |g: &mut Game, until: f64| {
            while g.time < until {
                g.time += 1.0 / 60.0;
                g.tick_packages();
            }
        };

        // TES4: both loaded and unloaded actors re-evaluate within 10 s.
        {
            let (data, forms, refs, loaded_cell, far_cell, global, p1, p2, base, _) = make_cadence_game(HeaderFormat::Tes4);
            let cfg = GameConfig { package_interval: Some(PACKAGE_INTERVAL), ..Default::default() };
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
            g.loaded_cells.insert(loaded_cell);
            let near = g.create_at(base, Some(loaded_cell), [0.0; 3], [0.0; 3]).unwrap();
            let far = g.create_at(base, Some(far_cell), [0.0; 3], [0.0; 3]).unwrap();
            g.evaluate_package(far);

            advance(&mut g, 1.0);
            assert_eq!(g.extra.get(&near).and_then(|e| e.current_package), Some(p1));
            assert_eq!(g.extra.get(&far).and_then(|e| e.current_package), Some(p1));

            g.world.set_global(global, 1.0).unwrap();
            advance(&mut g, 11.5);
            assert_eq!(g.extra.get(&near).and_then(|e| e.current_package), Some(p2), "TES4 loaded actor must switch within 10 s");
            assert_eq!(g.extra.get(&far).and_then(|e| e.current_package), Some(p2), "TES4 unloaded actor must switch within 10 s");
        }

        // FNV isolation: loaded waits ~20 s; unloaded stays on 120 s cadence.
        {
            let (data, forms, refs, loaded_cell, far_cell, global, p1, p2, base, _) = make_cadence_game(HeaderFormat::Fallout);
            let cfg = GameConfig { package_interval: Some(PACKAGE_INTERVAL), ..Default::default() };
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
            g.loaded_cells.insert(loaded_cell);
            let near = g.create_at(base, Some(loaded_cell), [0.0; 3], [0.0; 3]).unwrap();
            let far = g.create_at(base, Some(far_cell), [0.0; 3], [0.0; 3]).unwrap();
            g.evaluate_package(far);

            advance(&mut g, 1.0);
            assert_eq!(g.extra.get(&near).and_then(|e| e.current_package), Some(p1));
            assert_eq!(g.extra.get(&far).and_then(|e| e.current_package), Some(p1));

            g.world.set_global(global, 1.0).unwrap();
            advance(&mut g, 11.5);
            assert_eq!(g.extra.get(&near).and_then(|e| e.current_package), Some(p1), "FNV loaded actor must not switch before 20 s");
            assert_eq!(g.extra.get(&far).and_then(|e| e.current_package), Some(p1), "FNV unloaded actor must not switch before 120 s");

            advance(&mut g, 21.5);
            assert_eq!(g.extra.get(&near).and_then(|e| e.current_package), Some(p2), "FNV loaded actor must switch by 21.5 s");
            assert_eq!(g.extra.get(&far).and_then(|e| e.current_package), Some(p1), "FNV unloaded actor must remain on 120 s cadence");
        }
    }
}

#[cfg(test)]
mod t15_fast_travel_catchup_tests {
    use super::*;
    use crate::data::GameData;
    use crate::game::{Game, GameConfig};
    use crate::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    use fnv_esm::{raw::HeaderFormat, LoadOrder, Plugin, Schema};
    use fnv_script::FunctionTable;
    use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
    use std::path::Path;

    const TES4_ACBS_NO_LOW_LEVEL: u32 = 1 << 5;
    const PK_TRAVEL: u8 = 6;

    fn sub(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(6 + data.len());
        out.extend_from_slice(tag);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn cstr(s: &str) -> Vec<u8> {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        v
    }

    fn rec(sig: &[u8; 4], id: u32, flags: u32, body: &[u8], tes4: bool) -> Vec<u8> {
        let hdr = if tes4 { 20 } else { 24 };
        let mut out = Vec::with_capacity(hdr + body.len());
        out.extend_from_slice(sig);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            out.extend_from_slice(&15u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
        }
        out.extend_from_slice(body);
        out
    }

    fn grup(label: [u8; 4], kind: u32, body: &[u8], tes4: bool) -> Vec<u8> {
        let hdr = if tes4 { 20 } else { 24 };
        let mut out = Vec::with_capacity(hdr + body.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((hdr + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        out.extend_from_slice(body);
        out
    }

    fn pose(pos: [f32; 3]) -> [u8; 24] {
        let mut b = [0u8; 24];
        b[0..4].copy_from_slice(&pos[0].to_le_bytes());
        b[4..8].copy_from_slice(&pos[1].to_le_bytes());
        b[8..12].copy_from_slice(&pos[2].to_le_bytes());
        b
    }

    fn xtel(partner: u32, pos: [f32; 3], tes4: bool) -> Vec<u8> {
        let mut b = vec![0u8; if tes4 { 28 } else { 32 }];
        b[0..4].copy_from_slice(&partner.to_le_bytes());
        b[4..8].copy_from_slice(&pos[0].to_le_bytes());
        b[8..12].copy_from_slice(&pos[1].to_le_bytes());
        b[12..16].copy_from_slice(&pos[2].to_le_bytes());
        b
    }

    fn xloc_tes4(level: u8, key: u32) -> [u8; 12] {
        let mut b = [0u8; 12];
        b[0] = level;
        b[4..8].copy_from_slice(&key.to_le_bytes());
        b
    }

    fn glob(id: u32, edid: &str, val: f32, tes4: bool) -> Vec<u8> {
        rec(
            b"GLOB",
            id,
            0,
            &[sub(b"EDID", &cstr(edid)), sub(b"FNAM", b"f"), sub(b"FLTV", &val.to_le_bytes())].concat(),
            tes4,
        )
    }

    fn pack_travel(id: u32, edid: &str, target_ref: u32, start_hour: u8, dur: u8, tes4: bool) -> Vec<u8> {
        let mut pkdt = [0u8; 8];
        pkdt[4] = PK_TRAVEL;
        let mut pldt = [0u8; 12];
        pldt[4..8].copy_from_slice(&target_ref.to_le_bytes());
        let psdt = [255u8, 255, 0, start_hour, dur, 0, 0, 0];
        rec(
            b"PACK",
            id,
            0,
            &[
                sub(b"EDID", &cstr(edid)),
                sub(b"PKDT", &pkdt),
                sub(b"PLDT", &pldt),
                sub(b"PSDT", &psdt),
            ]
            .concat(),
            tes4,
        )
    }

    fn cell_block(cid: u32, edid: &str, refs: &[u8], tes4: bool) -> Vec<u8> {
        let c = rec(
            b"CELL",
            cid,
            0,
            &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &[1])].concat(),
            tes4,
        );
        let pers = grup(cid.to_le_bytes(), 8, refs, tes4);
        let kids = grup(cid.to_le_bytes(), 6, &pers, tes4);
        [c, kids].concat()
    }

    struct RigIds {
        actor: FormId,
        pkg_court: FormId,
        cell_private: FormId,
        cell_middle: FormId,
        cell_court: FormId,
        cell_alt: FormId,
        cell_outside: FormId,
        seat_alt: FormId,
    }

    fn build_multihop_plugins(
        base: u32,
        title: &str,
        tes4: bool,
        give_key: bool,
        lock_doors: bool,
        no_low_level: bool,
        override_to_alt: bool,
    ) -> (Vec<Plugin>, RigIds) {
        let key_base = base + 1;
        let door_base = base + 2;
        let furn_base = base + 3;
        let npc_base = base + 4;
        let pkg_court = base + 5;
        let actor_ref = base + 10;
        let cell_private = base + 20;
        let cell_middle = base + 21;
        let cell_court = base + 22;
        let cell_alt = base + 23;
        let cell_outside = base + 24;
        let door_pm = base + 30;
        let door_mp = base + 31;
        let door_mc = base + 32;
        let door_cm = base + 33;
        let door_ma = base + 34;
        let door_am = base + 35;
        let seat_court = base + 40;
        let seat_alt = base + 41;

        let make_header = |masters: &[&str]| {
            let mut hedr = Vec::new();
            hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
            hedr.extend_from_slice(&1u32.to_le_bytes());
            hedr.extend_from_slice(&0x800u32.to_le_bytes());
            let mut body = sub(b"HEDR", &hedr);
            for m in masters {
                body.extend_from_slice(&sub(b"MAST", &cstr(m)));
                body.extend_from_slice(&sub(b"DATA", &[0u8; 8]));
            }
            let flags = if masters.is_empty() { 1 } else { 0 };
            rec(b"TES4", 0, flags, &body, tes4)
        };

        let globs = [
            glob(base + 80, "GameYear", 433.0, tes4),
            glob(base + 81, "GameMonth", 7.0, tes4),
            glob(base + 82, "GameDay", 27.0, tes4),
            glob(base + 83, "GameDaysPassed", 1.0, tes4),
            glob(base + 84, "GameHour", 12.0, tes4),
            glob(base + 85, "TimeScale", 30.0, tes4),
        ]
        .concat();
        let key = rec(
            b"KEYM",
            key_base,
            0,
            &[sub(b"EDID", &cstr(&format!("{title}Key"))), sub(b"FULL", &cstr("Suite Key"))].concat(),
            tes4,
        );
        let door = rec(
            b"DOOR",
            door_base,
            0,
            &[sub(b"EDID", &cstr(&format!("{title}Door"))), sub(b"FULL", &cstr("Hall Door"))].concat(),
            tes4,
        );
        let furn = rec(
            b"FURN",
            furn_base,
            0,
            &[sub(b"EDID", &cstr(&format!("{title}Chair"))), sub(b"FULL", &cstr("High Seat"))].concat(),
            tes4,
        );
        let pack = pack_travel(pkg_court, &format!("{title}Audience"), seat_court, 8, 10, tes4);

        let mut npc_body = [
            sub(b"EDID", &cstr(&format!("{title}Npc"))),
            sub(b"FULL", &cstr(title)),
            sub(b"PKID", &pkg_court.to_le_bytes()),
        ]
        .concat();
        if tes4 {
            let mut acbs = [0u8; 16];
            if no_low_level {
                acbs[0..4].copy_from_slice(&TES4_ACBS_NO_LOW_LEVEL.to_le_bytes());
            }
            npc_body.extend_from_slice(&sub(b"ACBS", &acbs));
        }
        if give_key {
            let mut cnto = [0u8; 8];
            cnto[0..4].copy_from_slice(&key_base.to_le_bytes());
            cnto[4..8].copy_from_slice(&1i32.to_le_bytes());
            npc_body.extend_from_slice(&sub(b"CNTO", &cnto));
        }
        let npc = rec(b"NPC_", npc_base, 0, &npc_body, tes4);

        let make_door_ref = |id: u32, partner: u32, pos: [f32; 3], land: [f32; 3], locked: bool| {
            let mut body = [
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"XTEL", &xtel(partner, land, tes4)),
                sub(b"DATA", &pose(pos)),
            ]
            .concat();
            if locked && tes4 {
                body.extend_from_slice(&sub(b"XLOC", &xloc_tes4(60, key_base)));
            }
            rec(b"REFR", id, 0x0400, &body, tes4)
        };
        let actor_rec = rec(
            b"ACHR",
            actor_ref,
            0x0400,
            &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &pose([0.0, 0.0, 0.0]))].concat(),
            tes4,
        );
        let seat_court_rec = rec(
            b"REFR",
            seat_court,
            0x0400,
            &[sub(b"NAME", &furn_base.to_le_bytes()), sub(b"DATA", &pose([1200.0, 0.0, 0.0]))].concat(),
            tes4,
        );
        let seat_alt_rec = rec(
            b"REFR",
            seat_alt,
            0x0400,
            &[sub(b"NAME", &furn_base.to_le_bytes()), sub(b"DATA", &pose([900.0, 0.0, 0.0]))].concat(),
            tes4,
        );

        // Hop 1: 2400 u (~0.586 h); Hop 2: 2200 u (~0.537 h); Final approach: 1200 u (~0.293 h).
        let private_refs = [
            actor_rec,
            make_door_ref(door_pm, door_mp, [2400.0, 0.0, 0.0], [0.0, 0.0, 0.0], lock_doors),
        ]
        .concat();
        let middle_refs = [
            make_door_ref(door_mp, door_pm, [0.0, 0.0, 0.0], [2400.0, 0.0, 0.0], lock_doors),
            make_door_ref(door_mc, door_cm, [2200.0, 0.0, 0.0], [0.0, 0.0, 0.0], lock_doors),
            make_door_ref(door_ma, door_am, [1800.0, 0.0, 0.0], [0.0, 0.0, 0.0], lock_doors),
        ]
        .concat();
        let court_refs = [
            make_door_ref(door_cm, door_mc, [0.0, 0.0, 0.0], [2200.0, 0.0, 0.0], lock_doors),
            seat_court_rec,
        ]
        .concat();
        let alt_refs = [
            make_door_ref(door_am, door_ma, [0.0, 0.0, 0.0], [1800.0, 0.0, 0.0], lock_doors),
            seat_alt_rec,
        ]
        .concat();
        let cells = [
            cell_block(cell_private, &format!("{title}Private"), &private_refs, tes4),
            cell_block(cell_middle, &format!("{title}Gallery"), &middle_refs, tes4),
            cell_block(cell_court, &format!("{title}Court"), &court_refs, tes4),
            cell_block(cell_alt, &format!("{title}AltHall"), &alt_refs, tes4),
            cell_block(cell_outside, &format!("{title}Outside"), &[], tes4),
        ]
        .concat();

        let mut raw = make_header(&[]);
        for (sig, body) in [
            (*b"GLOB", globs),
            (*b"KEYM", key),
            (*b"DOOR", door),
            (*b"FURN", furn),
            (*b"PACK", pack),
            (*b"NPC_", npc),
            (*b"CELL", cells),
        ] {
            raw.extend_from_slice(&grup(sig, 0, &body, tes4));
        }
        let mut plugins = vec![Plugin::parse(&raw, "T15Court.esm".into()).unwrap()];
        if override_to_alt {
            let mut ov = make_header(&["T15Court.esm"]);
            let alt_pack = pack_travel(pkg_court, &format!("{title}Audience"), seat_alt, 8, 10, tes4);
            ov.extend_from_slice(&grup(*b"PACK", 0, &alt_pack, tes4));
            plugins.push(Plugin::parse(&ov, "T15CourtOverride.esp".into()).unwrap());
        }
        (
            plugins,
            RigIds {
                actor: FormId(actor_ref),
                pkg_court: FormId(pkg_court),
                cell_private: FormId(cell_private),
                cell_middle: FormId(cell_middle),
                cell_court: FormId(cell_court),
                cell_alt: FormId(cell_alt),
                cell_outside: FormId(cell_outside),
                seat_alt: FormId(seat_alt),
            },
        )
    }

    fn build_env(tes4: bool, plugins: &[Plugin]) -> (GameData, FormStore, RefTable) {
        let lo = LoadOrder::new(plugins).unwrap();
        let schema_dir = fnv_esm::schema::schema_dir_for(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
            if tes4 { HeaderFormat::Tes4 } else { HeaderFormat::Fallout },
        );
        let schema = Schema::load_dir(&schema_dir).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let table = FunctionTable::builtin().unwrap();
        let fns: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
        let data = GameData::build(&lo, &schema, table, &fns, &refs);
        (data, forms, refs)
    }

    #[test]
    fn t15_fast_travel_catchup_multi_hop_keyed_schedule_and_remapped_translated_controls() {
        for (base, title) in [(0x0041_0000u32, "Sovereign"), (0x0067_0000u32, "Regente")] {
            let (plugins, ids) = build_multihop_plugins(base, title, true, true, true, false, false);
            let (data, forms, refs) = build_env(true, &plugins);
            let cfg = GameConfig { package_interval: Some(PACKAGE_INTERVAL), ..Default::default() };
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
            g.loaded_cells.insert(ids.cell_outside);
            assert_eq!(g.cell_of(ids.actor), Some(ids.cell_private));

            let before = g.world.calendar().unwrap();
            let after = g.world.advance_hours(5.0).unwrap();
            let steps = g.catch_up_fast_travel_schedules(before, 5.0);

            assert_eq!(steps, 6, "{title}: expected 5 hourly steps + final pass");
            assert_eq!(g.world.calendar().unwrap(), after, "{title}: final calendar must be preserved bit-for-bit");
            assert_eq!(
                g.cell_of(ids.actor),
                Some(ids.cell_court),
                "{title}: 2-hop keyed interior schedule must reach Court hall during 5 h fast travel"
            );
            assert_eq!(g.extra.get(&ids.actor).and_then(|e| e.current_package), Some(ids.pkg_court));
            assert!(
                g.extra.get(&ids.actor).is_some_and(|e| e.package_goal_met && e.low_trip.is_none()),
                "{title}: actor must finish final approach with no lingering low_trip"
            );

            // Cold save/reload persistence: actor remains in Court hall and a repeated jump is idempotent.
            let snap = snapshot_from_slice(&snapshot_to_vec(&g.snapshot()).unwrap()).unwrap();
            let world_r = World::restore(&forms, &refs, &snap.sim).unwrap();
            let mut restored = Game::restore(&data, world_r, cfg, &snap).unwrap();
            restored.loaded_cells.insert(ids.cell_outside);
            assert_eq!(restored.cell_of(ids.actor), Some(ids.cell_court));
            let b2 = restored.world.calendar().unwrap();
            let _ = restored.world.advance_hours(0.5).unwrap();
            assert!(restored.catch_up_fast_travel_schedules(b2, 0.5) >= 2);
            assert_eq!(restored.cell_of(ids.actor), Some(ids.cell_court));
        }
    }

    #[test]
    fn t15_fast_travel_catchup_winning_override_and_negative_controls() {
        let cfg = GameConfig { package_interval: Some(PACKAGE_INTERVAL), ..Default::default() };

        // 1. Winning override moves destination from Court hall to Alt hall without recompiling.
        {
            let (plugins, ids) = build_multihop_plugins(0x0045_0000, "Override", true, true, true, false, true);
            let (data, forms, refs) = build_env(true, &plugins);
            assert_eq!(
                data.package_defs.get(&ids.pkg_court).and_then(|d| d.location).map(|l| l.kind),
                Some(LocationKind::NearReference(Some(ids.seat_alt)))
            );
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
            g.loaded_cells.insert(ids.cell_outside);
            let before = g.world.calendar().unwrap();
            let _ = g.world.advance_hours(5.0).unwrap();
            assert!(g.catch_up_fast_travel_schedules(before, 5.0) >= 2);
            assert_eq!(
                g.cell_of(ids.actor),
                Some(ids.cell_alt),
                "winning plugin override must redirect schedule destination to Alt hall"
            );
        }

        // 2. Negative control: missing key keeps actor behind locked door 1.
        {
            let (plugins, ids) = build_multihop_plugins(0x0046_0000, "NoKey", true, false, true, false, false);
            let (data, forms, refs) = build_env(true, &plugins);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
            g.loaded_cells.insert(ids.cell_outside);
            let before = g.world.calendar().unwrap();
            let _ = g.world.advance_hours(5.0).unwrap();
            assert!(g.catch_up_fast_travel_schedules(before, 5.0) >= 2);
            assert_eq!(
                g.cell_of(ids.actor),
                Some(ids.cell_private),
                "actor lacking XLOC key must never bypass locked castle door"
            );
        }

        // 3. Negative control: NoLowLevelProcessing actor stays put while unloaded.
        {
            let (plugins, ids) = build_multihop_plugins(0x0047_0000, "NoLow", true, true, true, true, false);
            let (data, forms, refs) = build_env(true, &plugins);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
            g.loaded_cells.insert(ids.cell_outside);
            let before = g.world.calendar().unwrap();
            let _ = g.world.advance_hours(5.0).unwrap();
            assert!(g.catch_up_fast_travel_schedules(before, 5.0) >= 2);
            assert_eq!(
                g.cell_of(ids.actor),
                Some(ids.cell_private),
                "NoLowLevelProcessing actor must not move during fast-travel catch-up"
            );
        }

        // 4. Negative control: short 0.4 h travel (< 0.586 h hop 1) must NOT teleport across door 1.
        {
            let (plugins, ids) = build_multihop_plugins(0x0048_0000, "ShortTrip", true, true, true, false, false);
            let (data, forms, refs) = build_env(true, &plugins);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
            g.loaded_cells.insert(ids.cell_outside);
            let before = g.world.calendar().unwrap();
            let _ = g.world.advance_hours(0.4).unwrap();
            assert_eq!(g.catch_up_fast_travel_schedules(before, 0.4), 2);
            assert_eq!(g.cell_of(ids.actor), Some(ids.cell_private));
            assert!(
                g.extra.get(&ids.actor).is_some_and(|e| e.low_trip.is_some()),
                "short trip should leave actor mid-journey in Private wing with active low_trip"
            );
            assert_ne!(g.cell_of(ids.actor), Some(ids.cell_middle));
        }

        // 5. Negative control: FNV (HeaderFormat::Fallout) is a strict no-op even with open doors.
        {
            let (plugins, ids) = build_multihop_plugins(0x0049_0000, "FalloutCtrl", false, false, false, false, false);
            let (data, forms, refs) = build_env(false, &plugins);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), cfg);
            g.loaded_cells.insert(ids.cell_outside);
            let before = g.world.calendar().unwrap();
            let _ = g.world.advance_hours(5.0).unwrap();
            assert_eq!(
                g.catch_up_fast_travel_schedules(before, 5.0),
                0,
                "FNV/sibling games must return 0 with zero side effects"
            );
            assert_eq!(g.cell_of(ids.actor), Some(ids.cell_private));
        }

        // 6. Negative controls: non-positive / NaN hours, backward calendar, and runs_packages() == false.
        {
            let (plugins, ids) = build_multihop_plugins(0x004A_0000, "InvalidArgs", true, true, true, false, false);
            let (data, forms, refs) = build_env(true, &plugins);
            let mut g = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            g.loaded_cells.insert(ids.cell_outside);
            let before = g.world.calendar().unwrap();
            let after = g.world.advance_hours(5.0).unwrap();
            assert_eq!(g.catch_up_fast_travel_schedules(before, 5.0), 0, "runs_packages() == false must be a no-op");
            g.cfg.package_interval = Some(PACKAGE_INTERVAL);
            assert_eq!(g.catch_up_fast_travel_schedules(before, 0.0), 0);
            assert_eq!(g.catch_up_fast_travel_schedules(before, -3.0), 0);
            assert_eq!(g.catch_up_fast_travel_schedules(before, f64::NAN), 0);
            assert_eq!(g.catch_up_fast_travel_schedules(after, 5.0), 0);
            assert_eq!(g.world.calendar().unwrap(), after);
            assert_eq!(g.cell_of(ids.actor), Some(ids.cell_private));
        }
    }
}
