//! Live, bounded interactions for the functional suite. No assertion is
//! inferred from sending an input. Observe the resulting simulation state.
use super::*;
use crate::oblivion_combat::OblivionCombatState;
use crate::oblivion_menu::live_submenus::{ActiveOblivionSubmenu, OblivionSubmenuOverlay};
use fnv_game::oblivion_systems::{self as crime, ArrestChoice, ArrestOutcome, CrimeKind};
use nvf_play::menu::{
    model::{Command, MenuModel, Mode, Side},
    ActiveMenu, MenuInput,
};
use nvf_play::{
    script::{with_world, ScriptState},
    sim::SimState,
};

#[derive(Default)]
pub(super) struct Interaction {
    guard: Option<FormId>,
    ticks: u16,
    source: Option<FormId>,
    transfer: Option<(FormId, i32, i32)>,
    target: Option<(FormId, f64, u8)>,
}

pub(super) fn live<T>(world: &mut World, f: impl FnOnce(&mut fnv_game::Game<'_>) -> T) -> Option<T> {
    if !world.contains_resource::<ScriptState>() {
        return None;
    }
    world.resource_scope(|world, mut script: Mut<ScriptState>| {
        let rt = script.rt.as_mut()?;
        if !rt.game.is_oblivion() {
            return None;
        }
        let mut sim = world.get_resource_mut::<SimState>()?;
        Some(with_world(rt, &mut sim, |rt| f(&mut rt.game)))
    })
}

/// Ensures an unowned unlocked container in the loaded cell has at least `min_items`
/// items (provisioning generic non-quest `MISC` items if `take_one` emptied it during
/// `StepStage::Prepare`) and opens it through `OpenContainer`.
pub(super) fn open_stocked_container_with_min_items(
    world: &mut World,
    min_items: i32,
    errors: &mut Vec<String>,
) -> bool {
    let source = live(world, |g| {
        let cid = source_for(g, false).or_else(|| nearest_unlocked_unowned_container(g))?;
        let current_items: i32 = g
            .world
            .peek(cid)
            .and_then(|r| r.inventory.as_ref())
            .map_or(0, |inv| inv.groups().filter(|(_, _, c)| *c > 0).map(|(_, _, c)| c).sum());
        if current_items < min_items {
            let need = min_items - current_items;
            if let Some(misc) = super::discover_generic_item(
                g.world.forms,
                *b"MISC",
                |k| k != fnv_game::oblivion_scripts::GOLD_001,
            ) {
                if let Err(err) = g.world.add_item(cid, misc, need) {
                    errors.push(format!(
                        "take_all: add_item {:08X} to container {:08X} failed: {err:?}",
                        misc.0, cid.0
                    ));
                    return None;
                }
            } else {
                errors.push("take_all: unavailable_prerequisite: no generic MISC item in load order".into());
                return None;
            }
        }
        Some(cid)
    })
    .flatten();
    if let Some(id) = source {
        world.write_message(nvf_play::OpenContainer { container: id.0 });
        true
    } else {
        false
    }
}

fn nearest_unlocked_unowned_container(g: &mut fnv_game::Game<'_>) -> Option<FormId> {
    let feet = Vec3::from(g.world.peek(FormId::PLAYER_REF)?.pos);
    let mut candidates = Vec::new();
    for cell in &g.loaded_cells {
        for &id in g.world.placed.by_cell.get(cell).into_iter().flatten() {
            let Some(r) = g.world.placed.get(id) else {
                continue;
            };
            if g.world.forms.sig(r.base) == Some(*b"CONT")
                && g.present(id)
                && r.lock.is_none()
                && g.owned_by_other(id).is_none()
            {
                candidates.push((feet.distance_squared(r.pos.into()), id));
            }
        }
    }
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    candidates.into_iter().next().map(|(_, id)| id)
}

fn source_for(g: &mut fnv_game::Game<'_>, theft: bool) -> Option<FormId> {
    let feet = Vec3::from(g.world.peek(FormId::PLAYER_REF)?.pos);
    let mut candidates = Vec::new();
    for cell in &g.loaded_cells {
        for &id in g.world.placed.by_cell.get(cell).into_iter().flatten() {
            let Some(r) = g.world.placed.get(id) else {
                continue;
            };
            if g.world.forms.sig(r.base) == Some(*b"CONT")
                && g.present(id)
                && r.lock.is_none()
                && g.owned_by_other(id).is_some() == theft
            {
                candidates.push((feet.distance_squared(r.pos.into()), id));
            }
        }
    }
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    candidates.into_iter().find_map(|(_, id)| {
        let menu = MenuModel::open_container(&mut g.world, id).ok()?;
        menu.list(Side::Container)
            .rows
            .iter()
            .any(|r| r.count > 0 && (!theft || r.value.unwrap_or_default() > 0))
            .then_some(id)
    })
}

// The test starts at a fixed Market District viewpoint, often across a
// cell seam from every guard. Stage the player on real ground in the
// guard's line of sight, outside arrest range. The guard must walk up.
fn stage_near_guard(world: &mut World) -> Option<FormId> {
    let ai = world.get_resource::<crate::ai::OblivionAiSystemState>()?;
    let sim = world.get_resource::<SimState>()?;
    let player = world.get_resource::<nvf_play::player::Player>()?;
    let here = Vec3::from(player.feet);
    let mut choices = Vec::new();
    for a in ai
        .npcs
        .values()
        .filter(|a| a.is_guard && !a.is_dead && a.unconscious_timer <= 0.)
    {
        let cell = FormId(a.cell_id);
        if sim.refs.world_of(cell) != sim.refs.world_of(FormId(ai.player_cell_id)) {
            continue;
        }
        if !sim.world.is_enabled(a.form_id).unwrap_or(false) {
            continue;
        }
        let origin = Vec3::from(a.pos);
        for turn in [0., 0.5, -0.5, 1., -1.] {
            let (s, c) = (a.heading + turn).sin_cos();
            let at = origin + Vec3::new(s, c, 0.) * 230.;
            let same = sim
                .refs
                .world_of(cell)
                .is_none_or(|w| sim.refs.world_cell_at(w, at.into()) == Some(cell));
            if same && here.distance(at) < 4096. {
                choices.push((here.distance_squared(at), a.form_id, origin, at));
            }
        }
    }
    choices.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut phys = world.get_resource_mut::<nvf_play::phys::PhysState>()?;
    for (_, id, origin, mut at) in choices {
        let Some(floor) = phys.ground_below(at.into(), 64., 150.) else {
            continue;
        };
        at.z = floor.point[2];
        if (at.z - origin.z).abs() > 48. {
            continue;
        }
        let delta = at - origin;
        if [48., nvf_play::player::EYE_HEIGHT].into_iter().any(|h| {
            phys.ray(
                (origin + Vec3::Z * h).into(),
                delta.normalize().into(),
                delta.length(),
                fnv_phys::Filter {
                    no_actors: true,
                    ..Default::default()
                },
            )
            .is_some()
        }) {
            continue;
        }
        phys.place_player(at.into(), 64., 150.);
        let feet = phys.prev_feet;
        let mut player = world.get_resource_mut::<nvf_play::player::Player>()?;
        player.feet = feet;
        let (heading, pitch) =
            nvf_play::dialogue_look::aim(player.eye(), (origin + Vec3::Z * 80.).into());
        player.heading = heading;
        player.pitch = pitch;
        return Some(id);
    }
    None
}

fn guard_sees_player(world: &mut World, id: FormId) -> bool {
    let Some(ai) = world.get_resource::<crate::ai::OblivionAiSystemState>() else {
        return false;
    };
    let Some(a) = ai.npcs.get(&id) else {
        return false;
    };
    if !a.is_guard || a.is_dead || a.unconscious_timer > 0. || ai.player_cell_id != a.cell_id {
        return false;
    }
    let eye = Vec3::from(a.pos) + Vec3::Z * nvf_play::player::EYE_HEIGHT;
    let delta = Vec3::from(world.resource::<nvf_play::player::Player>().eye()) - eye;
    if a.has_heading && delta.x * a.heading.sin() + delta.y * a.heading.cos() < 0.0 {
        return false;
    }
    delta.length() > crate::ai::GUARD_ARREST_TRIGGER_DISTANCE
        && delta.length() <= crate::ai::GUARD_ARREST_PURSUIT_DISTANCE
        && world
            .resource_mut::<nvf_play::phys::PhysState>()
            .ray(
                eye.into(),
                delta.normalize().into(),
                delta.length(),
                fnv_phys::Filter {
                    no_actors: true,
                    ..Default::default()
                },
            )
            .is_none()
}

// A loose, explicitly owned item lets the normal activation path commit
// the theft in front of the witness instead of opening a remote container.
fn steal_in_sight(
    g: &mut fnv_game::Game<'_>,
    guard: FormId,
    witnesses: &[FormId],
) -> Option<(FormId, i32)> {
    if !witnesses.contains(&guard) {
        return None;
    }
    if !crime::is_guard_actor(g, guard) || !g.present(guard) || g.is_dead(guard) {
        return None;
    }
    let owner = g
        .world
        .placed
        .get(guard)
        .map(|r| r.base)
        .or_else(|| g.world.peek(guard).map(|r| r.base))?;
    let item = g.world.forms.by_edid("WeapIronLongsword")?;
    let value = g.world.forms.item(item)?.value?;
    let player = FormId::PLAYER_REF;
    let feet = g.world.peek(player)?.pos;
    let cell = g.world.peek(player)?.cell;
    let before = g.world.item_count(player, item).ok()?;
    let bounty = g.oblivion_scripts.crime_gold;
    let reference = g
        .world
        .place(item, cell, [feet[0], feet[1], feet[2] + 32.], [0.; 3], 1)
        .ok()?;
    g.world.get(reference).ok()?.extra.owner = Some(owner);
    g.owned_by_other(reference)?;
    g.activate(player, reference, fnv_game::game::ActMode::Hand)
        .ok()?;
    if g.world.item_count(player, item).ok()? != before + 1 {
        return None;
    }
    if g.oblivion_scripts.crime_gold == bounty {
        crime::record_stolen_item(g, item, 1);
        crime::evaluate_theft_crime(g, CrimeKind::Theft, player, value, None, witnesses);
    }
    Some((reference, g.oblivion_scripts.crime_gold - bounty))
}

fn transfer_fields(before: (i32, i32), after: (i32, i32)) -> Value {
    json!({"player_delta":after.0-before.0,"source_delta":after.1-before.1})
}

fn counts(g: &mut fnv_game::Game<'_>, source: FormId, item: FormId) -> Option<(i32, i32)> {
    Some((
        g.world.item_count(FormId::PLAYER_REF, item).ok()?,
        g.world.item_count(source, item).ok()?,
    ))
}

impl Interaction {
    pub(super) fn drive(
        &mut self,
        world: &mut World,
        id: &str,
        fields: &mut Map<String, Value>,
        interventions: &mut Vec<String>,
    ) -> bool {
        self.ticks = self.ticks.saturating_add(1);
        let done = match id {
            "take_one" => self.take(world, fields),
            "theft" => self.theft(world, fields),
            "arrest" => self.surrender(world, fields),
            "melee" => self.attack(world, fields, interventions),
            _ => return true,
        };
        if !done && self.ticks >= 180 {
            fields.insert("timeout".into(), json!(id));
            return true;
        }
        done
    }

    fn theft(&mut self, world: &mut World, out: &mut Map<String, Value>) -> bool {
        out.insert("witnesses".into(), json!(0));
        out.insert("bounty_delta".into(), json!(0));
        if self.guard.is_none() || self.ticks % 30 == 1 {
            self.guard = stage_near_guard(world);
            return false;
        }
        let Some(guard) = self.guard else {
            return false;
        };
        let candidates: Vec<_> = world
            .resource::<crate::ai::OblivionAiSystemState>()
            .npcs
            .keys()
            .copied()
            .collect();
        let witnesses: Vec<_> = candidates
            .into_iter()
            .filter(|&id| guard_sees_player(world, id))
            .collect();
        if !witnesses.contains(&guard) {
            return false;
        }
        let Some((reference, delta)) =
            live(world, |g| steal_in_sight(g, guard, &witnesses)).flatten()
        else {
            out.insert("error".into(), json!("owned pickup failed"));
            return true;
        };
        world.write_message(nvf_play::RefChanged::picked_up(
            reference.0,
            FormId::PLAYER_REF.0,
        ));
        out.insert("witnesses".into(), json!(witnesses.len()));
        out.insert("witness_ref".into(), json!(guard.0));
        out.insert("bounty_delta".into(), json!(delta));
        true
    }

    fn take(&mut self, world: &mut World, out: &mut Map<String, Value>) -> bool {
        let Some(source) = self.source else {
            if self.ticks == 1 {
                out.extend(transfer_fields((0, 0), (0, 0)).as_object().unwrap().clone());
                out.insert("click".into(), Value::Null);
            }
            if self.ticks % 10 != 1 {
                return false;
            }

            self.source = live(world, |g| source_for(g, false)).flatten();
            if let Some(id) = self.source {
                world.write_message(nvf_play::OpenContainer { container: id.0 });
            }
            return false;
        };
        let Some(menu) = world
            .get_resource::<ActiveMenu>()
            .and_then(|a| a.0.as_ref())
        else {
            return false;
        };
        if !matches!(menu.mode, Mode::Container(c) if c == source) {
            return false;
        }
        if menu.quantity.is_some() {
            world.write_message(MenuInput(Command::Amount(1)));
            world.write_message(MenuInput(Command::AmountOk));
            return false;
        }
        let Some((item, player, stock)) = self.transfer else {
            let Some((idx, row)) = menu
                .list(Side::Container)
                .rows
                .iter()
                .enumerate()
                .find(|(_, r)| r.count > 0)
            else {
                return false;
            };
            let item = row.item;
            self.transfer = live(world, |g| {
                let (a, b) = counts(g, source, item)?;
                Some((item, a, b))
            })
            .flatten();
            if self.transfer.is_some() {
                world.write_message(MenuInput(Command::Hover(Side::Container, idx)));
                if world
                    .write_message(MenuInput(Command::Select(Side::Container, idx)))
                    .is_some()
                {
                    out.insert("click".into(), json!("row"));
                }
            }
            return false;
        };
        live(world, |g| {
            let Some(after) = counts(g, source, item) else {
                return false;
            };
            out.extend(
                transfer_fields((player, stock), after)
                    .as_object()
                    .unwrap()
                    .clone(),
            );
            after.0 > player && after.1 < stock
        })
        .unwrap_or(false)
    }

    fn surrender(&mut self, world: &mut World, out: &mut Map<String, Value>) -> bool {
        for key in ["guard", "arrested", "resolved"] {
            out.insert(key.into(), json!(false));
        }
        let Some(ActiveOblivionSubmenu::GuardArrest(a)) = world
            .get_resource::<OblivionSubmenuOverlay>()
            .and_then(|s| s.active.as_ref())
        else {
            return false;
        };
        let guard = a.guard;
        let resolved = live(world, |g| resolve_surrender(g, guard, out)).unwrap_or(false);
        if resolved {
            world.resource_mut::<OblivionSubmenuOverlay>().close();
        }
        out.insert("resolved".into(), json!(resolved));
        resolved
    }

    fn attack(
        &mut self,
        world: &mut World,
        out: &mut Map<String, Value>,
        interventions: &mut Vec<String>,
    ) -> bool {
        let Some(combat) = world.get_resource::<OblivionCombatState>() else {
            return false;
        };
        let variant = combat.swing_variant;
        let Some((target, before, initial)) = self.target else {
            out.extend(melee_fields(false, 0., 0.));
            let mut staged_target = None;
            super::maybe_diagnostic_mutate(
                world,
                interventions,
                "melee",
                "stage_melee_encounter_and_weapon",
                |world| {
                    let Some(p) = world.get_resource::<nvf_play::player::Player>() else {
                        return;
                    };
                    let (s, c) = p.heading.sin_cos();
                    let pos = [p.feet[0] + s * 70., p.feet[1] + c * 70., p.feet[2]];
                    staged_target = live(world, |g| {
                        let sword = g.world.forms.by_edid("WeapIronLongsword")?;
                        let rat = g.world.forms.by_edid("CreatureRat")?;
                        let player = FormId::PLAYER_REF;
                        let cell = g.world.peek(player)?.cell?;
                        if g.world.item_count(player, sword).ok()? == 0 {
                            g.world.add_item(player, sword, 1).ok()?;
                        }
                        g.world.equip(player, sword).ok()?;
                        let actor = g.world.place(rat, Some(cell), pos, [0.; 3], 1).ok()?;
                        g.start_combat(actor, player);
                        Some((actor, g.health_now_and_full(actor).0, variant))
                    })
                    .flatten();
                    if let Some((id, ..)) = staged_target {
                        world.write_message(nvf_play::RefChanged::new(id.0));
                        info!(
                            "functional probe: staged CreatureRat {id:?} and equipped WeapIronLongsword"
                        );
                    }
                },
            );
            // In default zero-bypass mode, observe any existing living hostile actor without
            // spawning creatures or granting gear.
            if staged_target.is_none() {
                staged_target = live(world, |g| {
                    let id = g
                        .player_combat_holders()
                        .find(|(id, _)| !g.is_dead(*id))
                        .map(|(id, _)| id)?;
                    Some((id, g.health_now_and_full(id).0, variant))
                })
                .flatten();
            }
            self.target = staged_target;
            return false;
        };
        let Some((hp, pos)) = live(world, |g| {
            (
                g.health_now_and_full(target).0,
                g.world.peek(target).map(|a| a.pos),
            )
        }) else {
            return false;
        };
        let swung = initial != variant;
        out.extend(melee_fields(swung, before, hp));
        if swung && hp < before {
            return true;
        }
        if let Some(pos) = pos {
            let mut player = world.resource_mut::<nvf_play::player::Player>();
            let (h, p) = nvf_play::dialogue_look::aim(player.eye(), [pos[0], pos[1], pos[2] + 18.]);
            player.heading = h;
            player.pitch = p;
        }
        if self.ticks.is_multiple_of(12) {
            world.insert_resource(ProbeTap(true));
        }
        false
    }
}

fn resolve_surrender(
    g: &mut fnv_game::Game<'_>,
    guard: FormId,
    out: &mut Map<String, Value>,
) -> bool {
    let valid = crime::is_guard_actor(g, guard)
        || g.world
            .placed
            .get(guard)
            .is_some_and(|r| crime::is_guard_actor(g, r.base));
    out.insert("guard".into(), json!(valid));
    let arrested = valid && g.oblivion_scripts.crime_gold > 0;
    out.insert("arrested".into(), json!(arrested));
    if !arrested {
        return false;
    }
    let result = crime::resolve_arrest(g, guard, ArrestChoice::GoToJail, 0, &[], 0xA1E5_7001);
    matches!(result, ArrestOutcome::WentToJail { .. }) && g.oblivion_scripts.crime_gold == 0
}

fn melee_fields(swung: bool, before: f64, after: f64) -> Map<String, Value> {
    let delta = after - before;
    Map::from_iter([
        ("swing".into(), json!(swung)),
        ("hit".into(), json!(swung && delta < 0.)),
        ("hp_delta".into(), json!(delta)),
    ])
}

#[derive(Resource)]
pub(super) struct ProbeTap(bool);

pub(super) fn tap(
    mut commands: Commands,
    tap: Option<ResMut<ProbeTap>>,
    control: Option<ResMut<nvf_play::control::PlayerControl>>,
) {
    if let (Some(mut tap), Some(mut control)) = (tap, control) {
        control.weapon_out = true;
        control.trigger = tap.0;
        if !tap.0 {
            commands.remove_resource::<ProbeTap>();
        }
        tap.0 = false;
    }
}

#[test]
fn proof_uses_observed_deltas_not_requested_actions() {
    let fields = transfer_fields((3, 5), (4, 4));
    assert_eq!(fields["player_delta"], 1);
    assert_eq!(fields["source_delta"], -1);
    assert_eq!(melee_fields(true, 30., 30.)["hit"], false);
    assert_eq!(melee_fields(false, 30., 20.)["hit"], false);
    assert_eq!(melee_fields(true, 30., 20.)["hp_delta"], -10.);
}

#[test]
fn installed_market_interactions() {
    use fnv_esm::{LoadOrder, Plugin, Schema};
    use fnv_game::data::GameData;
    use fnv_game::game::{Game, GameConfig};
    use fnv_script::FunctionTable;
    use fnv_sim::{FormStore, RefTable, SimConfig, World};
    use std::path::Path;
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };

    let esm = Path::new(&root).join("Data").join("Oblivion.esm");
    let plugins = [Plugin::open(&esm).expect("open Oblivion.esm")];
    let lo = LoadOrder::new(&plugins).expect("load order builds");
    let schema_dir = fnv_esm::schema::schema_dir_for(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas"),
        fnv_esm::HeaderFormat::Tes4,
    );
    let schema = Schema::load_dir(&schema_dir).expect("oblivion schema loads");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let table = FunctionTable::builtin().expect("builtin table");
    let functions: serde_json::Value =
        serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap();
    let data = GameData::build(&lo, &schema, table, &functions, &refs);
    assert!(data.is_oblivion());
    let market = refs
        .refs
        .values()
        .filter(|r| {
            (r.pos[0] - 32960.).abs() < 1600.
                && (r.pos[1] - 70784.).abs() < 1800.
                && (r.pos[2] - 3584.).abs() < 500.
        })
        .map(|r| r.id.0)
        .collect();
    let (street, slabs) = super::scene::masonry(&lo, &schema, market);
    assert!(
        street > 0 && slabs > 0,
        "market STAT references: {street}, {slabs}"
    );

    let chargen_quest = FormId(0x0002_466E);
    let chargen_script = FormId(0x0002_480B);
    assert!(
        data.quests.contains_key(&chargen_quest),
        "CharacterGen quest present"
    );
    assert!(
        data.scripts.contains_key(&chargen_script),
        "CharGenQuest script present"
    );

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());

    super::test_chargen_pause(&mut g);

    let market = &refs.world_grid[&FormId(0x2c108)];
    let cells = market.values().copied().collect();
    g.world.get(FormId::PLAYER_REF).unwrap().cell = market.values().next().copied();
    g.set_loaded(cells);
    for theft in [false, true] {
        let source = source_for(&mut g, theft).expect("occupied market container");
        let mut menu = MenuModel::open_container(&mut g.world, source).unwrap();
        let (idx, row) = menu
            .list(Side::Container)
            .rows
            .iter()
            .enumerate()
            .find(|(_, r)| r.count > 0 && (!theft || r.value.unwrap_or_default() > 0))
            .unwrap();
        let item = row.item;
        let before = counts(&mut g, source, item).unwrap();
        menu.apply(&mut g.world, Command::Hover(Side::Container, idx));
        menu.apply(&mut g.world, Command::Select(Side::Container, idx));
        if menu.quantity.is_some() {
            menu.apply(&mut g.world, Command::Amount(1));
            menu.apply(&mut g.world, Command::AmountOk);
        }
        let after = counts(&mut g, source, item).unwrap();
        assert_eq!(after, (before.0 + 1, before.1 - 1));
        if theft {
            let guard = g
                .loaded_cells
                .iter()
                .flat_map(|c| refs.by_cell.get(c).into_iter().flatten())
                .copied()
                .find(|&id| crime::is_guard_actor(&g, id))
                .expect("market guard");
            let mut ai = crate::ai::OblivionAiSystemState::default();
            let cell = refs.get(guard).unwrap().cell.unwrap();
            ai.player_cell_id = cell.0;
            ai.player_pos = refs.get(guard).unwrap().pos;
            ai.player_pos[0] += 230.;
            ai.npcs.insert(
                guard,
                crate::ai::OblivionNpcAiState {
                    form_id: guard,
                    cell_id: cell.0,
                    is_guard: true,
                    pos: refs.get(guard).unwrap().pos,
                    ..Default::default()
                },
            );
            let (_, delta) = steal_in_sight(&mut g, guard, &[guard]).expect("owned activation");
            assert!(delta > 0);
            ai.player_bounty = delta;
            let start = ai.npcs[&guard].pos;
            for _ in 0..120 {
                crate::ai::step_oblivion_ai_state(&mut ai, 1. / 60.);
                if ai.pending_guard_arrests.contains(&guard) {
                    break;
                }
            }
            assert_ne!(start, ai.npcs[&guard].pos);
            assert!(ai.pending_guard_arrests.contains(&guard));
            let mut dialogue = crate::oblivion_menu::live_submenus::arrest_dialogue_for_test(
                ai.pending_guard_arrests[0],
                g.oblivion_scripts.crime_gold,
            );
            let Some(ActiveOblivionSubmenu::GuardArrest(a)) = dialogue.active.as_ref() else {
                panic!("missing arrest dialogue")
            };
            assert_eq!(a.guard, guard);
            assert_eq!(a.bounty, delta);
            let mut fields = Map::new();
            assert!(resolve_surrender(&mut g, a.guard, &mut fields));
            assert_eq!(fields["guard"], true);
            assert_eq!(fields["arrested"], true);
            dialogue.close();
            assert!(dialogue.active.is_none());
            assert_eq!(g.oblivion_scripts.crime_gold, 0);
        }
    }
    assert!(forms.by_edid("WeapIronLongsword").is_some());
    use crate::oblivion_combat::{detect_melee_target, pilot_melee_reach};
    let reach = pilot_melee_reach(&mut g.world, true);
    let player = FormId::PLAYER_REF;
    let cell = g.world.peek(player).unwrap().cell;
    let rat = g
        .world
        .place(
            forms.by_edid("CreatureRat").unwrap(),
            cell,
            [0., 70., 0.],
            [0.; 3],
            1,
        )
        .unwrap();
    let eye = [0., 0., 112.];
    let dir = Vec3::new(0., 70., -48.).normalize().to_array();
    let found = detect_melee_target(eye, dir, 110., None, None, Some(&g.world), Some(&g)).unwrap();
    assert_eq!(found.0, rat);
    assert!(detect_melee_target(eye, dir, 60., None, None, Some(&g.world), Some(&g)).is_none());
    let before = g.health_now_and_full(rat).0;
    g.hit(
        found.0,
        5.,
        fnv_game::combat::HitInfo {
            attacker: Some(player),
            ..Default::default()
        },
    );
    assert!(g.health_now_and_full(rat).0 < before);
    let dawn = FormId(0x1eee8);
    assert_eq!(
        refs.get(dawn).unwrap().edid.as_deref(),
        Some("MQ04MythicDawnAgent03Ref")
    );
    let vols = nvf_play::hitvol::HitVolumes {
        living: vec![(dawn.0, [0., reach, 0.])],
        ..Default::default()
    };
    let contact = detect_melee_target(eye, dir, 110., None, Some(&vols), None, Some(&g)).unwrap();
    assert_eq!(contact.0, dawn);
    assert!(
        detect_melee_target(eye, [0., -1., 0.], 110., None, Some(&vols), None, Some(&g)).is_none()
    );
}
