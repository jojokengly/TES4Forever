//! Oblivion (TES4) OBScript command and CTDA condition runtime handlers.
//!
//! Strictly gated on `Game::is_oblivion()` (`HeaderFormat::Tes4`) so Fallout: New Vegas
//! and TTW opcodes (`0x1059` `ShowMessage`, `0x10DB` `GetAnimAction`, `0x1075`
//! `GetMajorCrimeCount`, `0x10C0` `GetIgnoreCrime`, CTDA `224` `GetVATSMode`, etc.)
//! are completely unaffected.

use crate::cond::Condition;
use crate::functions::{Args, Ctx};
use crate::game::{FormlessBox, Game, MessageBox};
use crate::oblivion_rpg::{OblivionSkill, BASE_SKILL_MAX, CLASS_FLAG_GUARD};
use crate::trace::EventKind;
use fnv_script::oblivion as op;
use fnv_script::vm::{ArgValue, Value};
use fnv_sim::FormId;

pub use fnv_oblivion::script_state::{
    OblivionMessage, OblivionQuestUpdate, OblivionScriptState, PersistedCustomEffect,
    PersistedCustomEnchant, PersistedCustomSpell, GOLD_001,
};

/// Default radius (game units) within which the player counts as "near" for
/// `IsContinuingPackagePCNear` when `fAIPackageContinueIfPCNearRadius` is absent.
const DEFAULT_CONTINUE_PC_NEAR_RADIUS: f32 = 512.0;

fn modify_reputation(value: &mut i32, delta: i32) {
    *value = value.saturating_add(delta).max(0);
}

/// [observed: TES4 result scripts] ModAV uses player Fame and Infamy operands.
/// [proposed] Share ModPC integer semantics pending original-game confirmation.
/// Leave other receivers and unsupported amounts to the normal wire error path.
pub(crate) fn wire_reputation_mod(
    g: &mut Game,
    ctx: &Ctx,
    args: &[ArgValue],
) -> Option<Result<Value, String>> {
    use crate::oblivion_gmst::OblivionActorValue;
    if ctx.opcode != 0x1010 || !g.is_oblivion() || ctx.subject().ok()? != FormId::PLAYER_REF {
        return None;
    }
    let [ArgValue::Enum(raw), amount] = args else {
        return None;
    };
    let delta = match amount {
        ArgValue::Int32(n) => *n,
        ArgValue::Value(Value::Num(n))
            if n.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(n) =>
        {
            *n as i32
        }
        _ => return None,
    };
    let value = match OblivionActorValue::from_tes4_code(*raw)? {
        OblivionActorValue::Fame => &mut g.oblivion_scripts.fame,
        OblivionActorValue::Infamy => &mut g.oblivion_scripts.infamy,
        _ => return None,
    };
    modify_reputation(value, delta);
    Some(Ok(Value::ZERO))
}

fn arg_form(args: &[ArgValue], index: usize) -> Option<FormId> {
    match args.get(index) {
        Some(ArgValue::Value(Value::Ref(id))) if *id != 0 => Some(FormId(*id)),
        _ => None,
    }
}

fn arg_i32(args: &[ArgValue], index: usize) -> i32 {
    match args.get(index) {
        Some(ArgValue::Value(v)) => v.num().round() as i32,
        Some(ArgValue::Int32(n)) => *n,
        Some(ArgValue::Enum(c)) => i32::from(*c),
        _ => 0,
    }
}

fn arg_f64(args: &[ArgValue], index: usize) -> f64 {
    match args.get(index) {
        Some(ArgValue::Value(v)) => v.num(),
        Some(ArgValue::Int32(n)) => f64::from(*n),
        Some(ArgValue::Enum(c)) => f64::from(*c),
        _ => 0.0,
    }
}

fn arg_code(args: &[ArgValue], index: usize) -> Option<i32> {
    match args.get(index) {
        Some(ArgValue::Enum(c)) => Some(i32::from(*c)),
        Some(ArgValue::Value(v)) => Some(v.num().round() as i32),
        Some(ArgValue::Int32(n)) => Some(*n),
        _ => None,
    }
}

fn arg_str(args: &[ArgValue], index: usize) -> String {
    match args.get(index) {
        Some(ArgValue::Str(s)) => s.clone(),
        _ => String::new(),
    }
}

fn is_birthsign(g: &Game, form: Option<FormId>) -> f64 {
    let Some(want) = form else { return 0.0 };
    if g.player.oblivion.as_ref().and_then(|o| o.birthsign) == Some(want) {
        1.0
    } else {
        0.0
    }
}

fn is_class(g: &Game, on: Option<FormId>, form: Option<FormId>) -> f64 {
    let Some(want) = form else { return 0.0 };
    let who = on.unwrap_or(FormId::PLAYER_REF);
    if let Some(&override_class) = g.oblivion_scripts.actor_class_overrides.get(&who) {
        return if override_class == want { 1.0 } else { 0.0 };
    }
    if who == FormId::PLAYER_REF && g.player.oblivion.as_ref().and_then(|o| o.class) == Some(want) {
        return 1.0;
    }
    if g.traits_class(who) == Some(want) {
        1.0
    } else {
        0.0
    }
}

fn is_shield_out(g: &Game, on: Option<FormId>) -> f64 {
    const TES4_SHIELD_BIPED_BIT: u32 = 1 << 13;
    let who = on.unwrap_or(FormId::PLAYER_REF);
    let Ok(inv) = g.world.inspect_inventory(who) else {
        return 0.0;
    };
    let equipped = inv.equipped_iter().any(|item| {
        g.world.forms.sig(item).as_ref() == Some(b"ARMO")
            && g.world.forms.item(item).and_then(|d| d.slots).is_some_and(|s| s & TES4_SHIELD_BIPED_BIT != 0)
    });
    if equipped {
        1.0
    } else {
        0.0
    }
}

fn is_diseased(g: &Game, on: Option<FormId>) -> f64 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    if g.oblivion_scripts.diseased_actors.contains(&who) {
        1.0
    } else {
        0.0
    }
}

fn get_crime_known(g: &Game, crime_type: i32, criminal: Option<FormId>, victim: Option<FormId>) -> f64 {
    let who = criminal.unwrap_or(FormId::PLAYER_REF);
    let found = match victim {
        Some(v) => g.oblivion_scripts.known_crimes.contains(&(crime_type, who, v)),
        None => g.oblivion_scripts.known_crimes.iter().any(|&(t, c, _)| t == crime_type && c == who),
    };
    if found {
        1.0
    } else {
        0.0
    }
}

fn get_crime(g: &Game, criminal: Option<FormId>, crime_type: i32) -> f64 {
    let who = criminal.unwrap_or(FormId::PLAYER_REF);
    if g.oblivion_scripts.known_crimes.iter().any(|&(t, c, _)| c == who && t == crime_type) {
        1.0
    } else {
        0.0
    }
}

fn class_specialization(g: &Game) -> f64 {
    g.player.oblivion.as_ref().map(|o| o.specialization.as_u32() as f64).unwrap_or(0.0)
}

fn is_guard(g: &Game, on: Option<FormId>) -> f64 {
    let Some(actor) = on else { return 0.0 };
    let base = g.world.placed.get(actor).map(|p| p.base).unwrap_or(actor);
    let Some(class_id) = g.data.actors.get(&base).and_then(|d| d.class) else {
        return 0.0;
    };
    let flags = g.data.class_flags.get(&class_id).copied().unwrap_or(0);
    if flags & CLASS_FLAG_GUARD != 0 {
        1.0
    } else {
        0.0
    }
}

fn gold_count(g: &mut Game, on: Option<FormId>) -> i32 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    g.world.item_count(who, GOLD_001).unwrap_or(0).max(0)
}

fn clothing_value(g: &Game, on: Option<FormId>) -> f64 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    let Ok(inv) = g.world.inspect_inventory(who) else {
        return 0.0;
    };
    let mut total = 0i64;
    for item in inv.equipped_iter() {
        if matches!(g.world.forms.sig(item).as_ref(), Some(b"CLOT") | Some(b"ARMO")) {
            if let Some(val) = g.world.forms.item(item).and_then(|d| d.value) {
                total = total.saturating_add(i64::from(val));
            }
        }
    }
    total as f64
}

fn is_torch_out(g: &Game, on: Option<FormId>) -> f64 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    let Ok(inv) = g.world.inspect_inventory(who) else {
        return 0.0;
    };
    let lit = inv.equipped_iter().any(|item| g.world.forms.sig(item).as_ref() == Some(b"LIGH"));
    if lit {
        1.0
    } else {
        0.0
    }
}

fn same_race(g: &Game, on: Option<FormId>, other: Option<FormId>) -> f64 {
    let Some(me) = on else { return 0.0 };
    let target = other.unwrap_or(FormId::PLAYER_REF);
    let (Some(a), Some(b)) = (g.actor_race(me), g.actor_race(target)) else {
        return 0.0;
    };
    if a == b {
        1.0
    } else {
        0.0
    }
}

fn is_riding_horse(g: &Game, on: Option<FormId>) -> f64 {
    if on.is_none() || on == Some(FormId::PLAYER_REF) {
        if g.oblivion_scripts.riding_horse {
            1.0
        } else {
            0.0
        }
    } else {
        0.0
    }
}

fn is_players_last_ridden_horse(g: &Game, on: Option<FormId>) -> f64 {
    match (on, g.oblivion_scripts.last_ridden_horse) {
        (Some(r), Some(last)) if r == last => 1.0,
        _ => 0.0,
    }
}

/// Bounty ceiling above which Oblivion guards refuse "Pay Gold" (`>= 5000g`)
/// [documented: UESP Oblivion:Crime].
pub const MAX_PAYABLE_CRIME_GOLD: i32 = 5000;

fn can_pay_crime_gold(g: &mut Game) -> f64 {
    let bounty = g.oblivion_scripts.crime_gold;
    if bounty >= MAX_PAYABLE_CRIME_GOLD {
        return 0.0;
    }
    let gold = gold_count(g, Some(FormId::PLAYER_REF));
    if gold >= bounty {
        1.0
    } else {
        0.0
    }
}

fn is_turn_arrest(g: &Game) -> f64 {
    if g.oblivion_scripts.turn_arrest || g.is_actor_yielding(FormId::PLAYER_REF) {
        1.0
    } else {
        0.0
    }
}

fn pc_vampire_global(g: &Game) -> Option<f32> {
    let (id, _) = g.world.forms.global_by_edid("PCVampire")?;
    g.world.global(id).ok()
}

fn is_vampire_actor(g: &Game, on: Option<FormId>) -> f64 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    if who == FormId::PLAYER_REF {
        // [documented: UESP CS GetVampire / PCVampire]
        // PCVampire: 0 = no vampire, 1..=4 = vampirism stage, -1 = permanently cured.
        // GetVampire returns 1.0 when vampirism is active, 0.0 otherwise.
        if let Some(pcv) = pc_vampire_global(g) {
            return if pcv > 0.0 { 1.0 } else { 0.0 };
        }
        let active = g.oblivion_scripts.is_vampire
            || g.oblivion_world.vampirism.stage != crate::oblivion_living_world::VampirismStage::None;
        if active { 1.0 } else { 0.0 }
    } else if g.oblivion_scripts.vampire_actors.contains(&who) {
        1.0
    } else {
        0.0
    }
}

/// TES4 `HasVampireFed` (`0x10E3`): returns 1 if the player's vampire-fed flag is set
/// and clears it atomically; returns 0 for non-player actors
/// [documented: UESP CS HasVampireFed].
fn take_has_vampire_fed(g: &mut Game, on: Option<FormId>) -> f64 {
    if on.is_some_and(|r| r != FormId::PLAYER_REF) {
        return 0.0;
    }
    if pc_vampire_global(g).is_some_and(|pcv| pcv < 0.0) {
        g.oblivion_scripts.vampire_has_fed = false;
        return 0.0;
    }
    if std::mem::take(&mut g.oblivion_scripts.vampire_has_fed) {
        1.0
    } else {
        0.0
    }
}

/// TES4 `GetWeaponAnimType` (`0x106D` / `CI 109`): 0=H2H/Staff, 1=1H, 2=2H, 3=Bow
/// [documented: UESP CS GetWeaponAnimType].
fn get_weapon_anim_type(g: &mut Game, on: Option<FormId>) -> f64 {
    g.weapon_anim_type(on.unwrap_or(FormId::PLAYER_REF)) as f64
}

fn faction_murder_of(g: &Game, faction: Option<FormId>) -> f64 {
    let Some(f) = faction else { return 0.0 };
    f64::from(g.oblivion_scripts.faction_murder.get(&f).copied().unwrap_or(0))
}

fn faction_steal_of(g: &Game, faction: Option<FormId>) -> f64 {
    let Some(f) = faction else { return 0.0 };
    f64::from(g.oblivion_scripts.faction_steal.get(&f).copied().unwrap_or(0))
}

fn faction_attack_of(g: &Game, faction: Option<FormId>) -> f64 {
    let Some(f) = faction else { return 0.0 };
    f64::from(g.oblivion_scripts.faction_attack.get(&f).copied().unwrap_or(0))
}

fn is_yielding(g: &Game, on: Option<FormId>) -> f64 {
    let who = on.unwrap_or(FormId::PLAYER_REF);
    if g.is_actor_yielding(who) {
        1.0
    } else {
        0.0
    }
}

fn is_continuing_package_pc_near(g: &Game, on: Option<FormId>) -> f64 {
    let Some(who) = on else { return 0.0 };
    let Some(pkg_id) = g.extra.get(&who).and_then(|e| e.current_package) else {
        return 0.0;
    };
    let Some(def) = g.package_def(&pkg_id) else {
        return 0.0;
    };
    if def.flags & crate::package::flags::CONTINUE_IF_PC_NEAR == 0 {
        return 0.0;
    }
    let (Some(actor_state), Some(pc_state)) = (g.world.peek(who), g.world.peek(FormId::PLAYER_REF)) else {
        return 0.0;
    };
    let same_place = match (actor_state.cell, pc_state.cell) {
        (Some(a), Some(b)) if a == b => true,
        (Some(_), Some(_)) => {
            let aw = g.world.worldspace_of(who);
            aw.is_some() && aw == g.world.worldspace_of(FormId::PLAYER_REF)
        }
        _ => false,
    };
    if !same_place {
        return 0.0;
    }
    let radius = g
        .world
        .setting_f32("fAIPackageContinueIfPCNearRadius")
        .filter(|r| r.is_finite() && *r > 0.0)
        .unwrap_or(DEFAULT_CONTINUE_PC_NEAR_RADIUS);
    let dx = actor_state.pos[0] - pc_state.pos[0];
    let dy = actor_state.pos[1] - pc_state.pos[1];
    let dz = actor_state.pos[2] - pc_state.pos[2];
    if (dx * dx + dy * dy + dz * dz).sqrt() <= radius {
        1.0
    } else {
        0.0
    }
}

fn is_se_worldspace(world: FormId) -> bool {
    matches!(
        world,
        crate::oblivion_dlc::WRLD_SE_WORLD
            | crate::oblivion_dlc::WRLD_SE_THE_FRINGE
            | crate::oblivion_dlc::WRLD_SE_THE_FRINGE_ORDERED
            | crate::oblivion_dlc::WRLD_SE_BLISS
            | crate::oblivion_dlc::WRLD_SE_CRUCIBLE
            | crate::oblivion_dlc::WRLD_SE_PALACE
    )
}

fn resolve_world_cell(g: &Game, world: FormId, pos: [f32; 3]) -> Option<FormId> {
    g.world.placed.world_cell_at(world, pos).or_else(|| {
        g.world
            .placed
            .cell_world
            .iter()
            .find_map(|(&cell, &w)| (w == world).then_some(cell))
    })
}

// [design] Prefer the script owner. A separate controller can identify
// a portal only when a single live XTEL from this cell leads to the plane.
fn departure_gate(g: &Game<'_>, owner: Option<FormId>, cell: FormId, plane: FormId) -> Option<FormId> {
    let refs = g.world.placed;
    let eligible = |id: &FormId| {
        refs.get(*id).is_some_and(|p| p.cell == Some(cell)
            && crate::oblivion_gates::is_oblivion_gate_door_in(g.data, p.base))
            && !g.oblivion_world.gates.closed_gates.contains(id)
            && !g.oblivion_scripts.closed_gates.contains(id)
            && g.world.is_enabled(*id).unwrap_or(false)
    };
    if owner.is_some() {
        return owner.filter(eligible);
    }
    let mut links = refs.by_cell.get(&cell)?.iter().copied().filter(eligible).filter(|&id| {
        refs.door_link(id).and_then(|link| refs.world_of(link.to_cell)) == Some(plane)
    });
    let first = links.next()?;
    links.next().is_none().then_some(first)
}

fn pay_fine(g: &mut Game, thief: bool) {
    let owed = g.oblivion_scripts.crime_gold.max(0);
    if owed > 0 {
        let have = gold_count(g, Some(FormId::PLAYER_REF));
        let take = owed.min(have);
        if take > 0 {
            let _ = g.world.remove_item(FormId::PLAYER_REF, GOLD_001, take);
        }
    }
    if !thief {
        let _ = crate::oblivion_systems::confiscate_stolen_to_evidence(g);
    }
    g.oblivion_scripts.crime_gold = 0;
    if thief {
        g.oblivion_scripts.stolen_fines_paid = g.oblivion_scripts.stolen_fines_paid.saturating_add(1);
    } else {
        g.oblivion_scripts.fines_paid = g.oblivion_scripts.fines_paid.saturating_add(1);
        // Canonical Oblivion `Pay Gold`: teleport player outside the hold's prison/castle
        // (e.g., Imperial Prison District `(37098.34, 78022.72, 3181.46)`, `B44`).
        let _ = crate::oblivion_systems::teleport_player_to_prison_exterior(g);
    }
}

/// Formats an Oblivion `Message` / `MessageBox` string by substituting `ArgValue::Vars`
/// into printf-style specifiers (`%.0f`, `%.2f`, etc.) so notices never render raw `%.0f` (`B44`).
pub fn format_oblivion_script_text(args: &[ArgValue]) -> String {
    let raw = arg_str(args, 0);
    let Some(ArgValue::Vars(vars)) = args.get(1) else {
        return raw;
    };
    if vars.is_empty() || !raw.contains('%') {
        return raw;
    }
    let nums: Vec<f64> = vars.iter().map(|v| v.num()).collect();
    crate::functions::misc::format_message(&raw, &nums).unwrap_or(raw)
}

/// Evaluates Oblivion-specific `CTDA` / `CTDT` condition indices.
/// Returns `Some(value)` when handled by the Oblivion overlay, `None` to fall through
/// to shared FNV/TES4 condition evaluation.
pub(crate) fn condition_value(g: &mut Game, c: &Condition, on: Option<FormId>, _label: &str) -> Option<f64> {
    if !g.is_oblivion() {
        return None;
    }
    match c.function {
        // [observed: 2006 GOG GOTY v1.2.0416] INFO GetDisposition often omits
        // the reference. [design] Use the condition listener only for a null operand.
        76 if matches!(c.params.first(), None | Some(ArgValue::Value(Value::Ref(0)))) => {
            on.zip(g.condition_target).map(|(actor, listener)| effective_disposition(g, actor, listener))
        }
        op::CTDA_GET_DISEASE => Some(is_diseased(g, on)),
        op::CTDA_GET_VAMPIRE => Some(is_vampire_actor(g, on)),
        op::CTDA_GET_CLOTHING_VALUE => Some(clothing_value(g, on)),
        op::CTDA_SAME_RACE => Some(same_race(g, on, arg_form(&c.params, 0))),
        op::CTDA_GET_GOLD => Some(f64::from(gold_count(g, on))),
        op::CTDA_IS_TORCH_OUT => Some(is_torch_out(g, on)),
        op::CTDA_IS_SHIELD_OUT => Some(is_shield_out(g, on)),
        op::CTDA_IS_YIELDING => Some(is_yielding(g, on)),
        // [observed: TES4 1.2.0416] SCDA 0x106C / IDLE CI 108. Keep the
        // existing overlay index as a compatibility alias.
        108 | op::CTDA_GET_WEAPON_ANIM_TYPE => Some(get_weapon_anim_type(g, on)),
        op::CTDA_GET_CRIME_GOLD => Some(f64::from(g.oblivion_scripts.crime_gold)),
        op::CTDA_GET_CRIME => Some(get_crime(g, arg_form(&c.params, 0), arg_i32(&c.params, 1))),
        op::CTDA_IS_GUARD => Some(is_guard(g, on)),
        op::CTDA_CAN_PAY_CRIME_GOLD => Some(can_pay_crime_gold(g)),
        op::CTDA_GET_PC_IS_CLASS => Some(is_class(g, Some(FormId::PLAYER_REF), arg_form(&c.params, 0))),
        op::CTDA_SAME_RACE_AS_PC => Some(same_race(g, on, Some(FormId::PLAYER_REF))),
        op::CTDA_IS_PLAYER_IN_JAIL => Some(if g.oblivion_scripts.player_in_jail { 1.0 } else { 0.0 }),
        op::CTDA_GET_AMOUNT_SOLD_STOLEN => Some(f64::from(g.oblivion_scripts.amount_sold_stolen)),
        op::CTDA_GET_PC_FACTION_MURDER => Some(faction_murder_of(g, arg_form(&c.params, 0))),
        op::CTDA_GET_PC_FACTION_ATTACK => Some(faction_attack_of(g, arg_form(&c.params, 0))),
        op::CTDA_GET_PC_FACTION_STEAL => Some(faction_steal_of(g, arg_form(&c.params, 0))),
        op::CTDA_GET_IS_BIRTHSIGN => Some(is_birthsign(g, arg_form(&c.params, 0))),
        op::CTDA_GET_BRIBE_AMOUNT => Some(f64::from(g.oblivion_scripts.last_bribe_amount)),
        op::CTDA_GET_IS_CLASS => Some(is_class(g, on, arg_form(&c.params, 0))),
        op::CTDA_GET_PC_IS_CLASS_SPEC => Some(class_specialization(g)),
        op::CTDA_GET_PC_FAME => Some(f64::from(g.oblivion_scripts.fame)),
        op::CTDA_GET_PC_INFAMY => Some(f64::from(g.oblivion_scripts.infamy)),
        op::CTDA_GET_INVESTMENT_GOLD => Some(f64::from(g.oblivion_scripts.investment_gold)),
        op::CTDA_GET_LAST_PERSUASION => Some(f64::from(g.oblivion_scripts.last_persuasion_delta)),
        op::CTDA_IS_CONTINUING_PACKAGE_PC_NEAR => Some(is_continuing_package_pc_near(g, on)),
        op::CTDA_GET_SERVICE_REFUSAL => Some(f64::from(g.oblivion_scripts.service_refusal_reason)),
        op::CTDA_IS_RIDING_HORSE => Some(is_riding_horse(g, on)),
        op::CTDA_IS_TURN_ARREST => Some(is_turn_arrest(g)),
        op::CTDA_IS_PLAYERS_LAST_RIDDEN_HORSE => Some(is_players_last_ridden_horse(g, on)),
        op::CTDA_GET_PLAYER_IN_SE_WORLD => Some(if g.oblivion_scripts.in_se_world { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// Dispatches Oblivion-specific OBScript opcodes.
/// Returns `Some(result)` when handled by the Oblivion overlay, `None` to fall through
/// to shared FNV/TES4 function dispatch.
pub(crate) fn dispatch_function(g: &mut Game, ctx: &Ctx, args: &[ArgValue]) -> Option<Result<Value, String>> {
    if !g.is_oblivion() {
        return None;
    }
    let subject = ctx.on.or(ctx.self_ref);
    match ctx.opcode {
        op::OP_MESSAGE_BOX => {
            let text = format_oblivion_script_text(args);
            // args[1] is ArgValue::Vars(format_vars); args[2..] are literal button strings.
            let buttons: Vec<String> = args
                .iter()
                .skip(2)
                .filter_map(|a| match a {
                    ArgValue::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .collect();
            let owner = MessageBox::owner_of(ctx.inst, &ctx.unit);
            g.oblivion_scripts.messages.push(OblivionMessage {
                text: text.clone(),
                buttons: buttons.clone(),
                is_box: true,
                owner: owner.clone(),
            });
            // Oblivion `MessageBox "text"` with no explicit buttons still shows a single
            // "OK" popup; multi-button boxes MUST wait for player choice (`pressed: None`).
            let labels = if buttons.is_empty() {
                vec!["OK".to_string()]
            } else {
                buttons
            };
            let button_count = labels.len();
            g.emit(EventKind::MessageShown {
                message: FormId(0),
                text: Some(text),
                buttons: labels.clone(),
                hidden: Vec::new(),
            });
            let mut state = MessageBox {
                message: FormId(0),
                buttons: button_count,
                pressed: None,
                owner: Some(owner),
                hidden: Vec::new(),
            };
            if !g.cfg.modal_message_boxes {
                // Explicit non-modal headless runner mode: pre-select button 0 so
                // headless scripts that cannot drive UI do not hang forever.
                state.pressed = Some(0);
                g.message_box = Some(state);
            } else if g.cfg.answer_ok_boxes && button_count <= 1 {
                g.message_box = Some(state);
                g.answer_ok_box(FormId(0), button_count);
            } else {
                // Live interactive mode: open a real modal choice prompt (`pressed: None`).
                g.enqueue_box(
                    FormId(0),
                    button_count,
                    Some(FormlessBox { state, labels }),
                    None,
                );
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_MESSAGE | op::OP_ESSENTIAL_DEATH_RELOAD => {
            let text = format_oblivion_script_text(args);
            let owner = MessageBox::owner_of(ctx.inst, &ctx.unit);
            g.oblivion_scripts.messages.push(OblivionMessage {
                text: text.clone(),
                buttons: Vec::new(),
                is_box: false,
                owner,
            });
            if !text.trim().is_empty() {
                (crate::ext_calls::EXTENDER.queue_corner_message)(g, &text, "", crate::ext_state::nvse_hud::CORNER_SECONDS);
                g.emit(EventKind::NoteShown {
                    text,
                    icon: None,
                    seconds: crate::ext_state::nvse_hud::CORNER_SECONDS as f32,
                });
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SHOW_CLASS_MENU => {
            g.open_menu(crate::game::menus::OBL_CLASS);
            g.oblivion_scripts.menu_requests.push("ClassMenu".into());
            Some(Ok(Value::ZERO))
        }
        op::OP_SHOW_BIRTHSIGN_MENU => {
            g.open_menu(crate::game::menus::OBL_BIRTHSIGN);
            g.oblivion_scripts.menu_requests.push("BirthsignMenu".into());
            Some(Ok(Value::ZERO))
        }
        op::OP_SHOW_SPELLMAKING => {
            g.oblivion_scripts.menu_requests.push("SpellmakingMenu".into());
            Some(Ok(Value::ZERO))
        }
        op::OP_SHOW_ENCHANTMENT => {
            g.oblivion_scripts.menu_requests.push("EnchantmentMenu".into());
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_IS_BIRTHSIGN => Some(Ok(Value::Num(is_birthsign(g, arg_form(args, 0))))),
        op::OP_GET_BRIBE_AMOUNT => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.last_bribe_amount)))),
        op::OP_GET_IS_CLASS => Some(Ok(Value::Num(is_class(g, subject, arg_form(args, 0))))),
        op::OP_GET_PC_IS_CLASS => Some(Ok(Value::Num(is_class(g, Some(FormId::PLAYER_REF), arg_form(args, 0))))),
        op::OP_SET_CLASS => {
            if let Some(class) = arg_form(args, 0) {
                let who = subject.unwrap_or(FormId::PLAYER_REF);
                g.oblivion_scripts.actor_class_overrides.insert(who, class);
                if who == FormId::PLAYER_REF {
                    if let Some(obl) = g.player.oblivion.as_mut() {
                        obl.class = Some(class);
                        if let Some(def) = g.data.chargen_records.skill_classes.get(&class) {
                            obl.major_skills = def.major_skills;
                            obl.specialization = def.specialization;
                        }
                    }
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_IS_CLASS_SPEC => Some(Ok(Value::Num(class_specialization(g)))),
        op::OP_GET_DISEASE => Some(Ok(Value::Num(is_diseased(g, subject)))),
        op::OP_GET_VAMPIRE => Some(Ok(Value::Num(is_vampire_actor(g, subject)))),
        op::OP_VAMPIRE_FEED => {
            let _ = crate::oblivion_living_world::feed_vampire_on_game(g);
            Some(Ok(Value::ZERO))
        }
        op::OP_HAS_VAMPIRE_FED => Some(Ok(Value::Num(take_has_vampire_fed(g, subject)))),
        op::OP_GET_CLOTHING_VALUE => Some(Ok(Value::Num(clothing_value(g, subject)))),
        op::OP_SAME_RACE => Some(Ok(Value::Num(same_race(g, subject, arg_form(args, 0))))),
        op::OP_SAME_RACE_AS_PC => Some(Ok(Value::Num(same_race(g, subject, Some(FormId::PLAYER_REF))))),
        op::OP_GET_GOLD => Some(Ok(Value::Num(f64::from(gold_count(g, subject))))),
        op::OP_IS_TORCH_OUT | op::OP_IS_ACTOR_USING_A_TORCH => Some(Ok(Value::Num(is_torch_out(g, subject)))),
        op::OP_IS_SHIELD_OUT => Some(Ok(Value::Num(is_shield_out(g, subject)))),
        op::OP_IS_YIELDING => Some(Ok(Value::Num(is_yielding(g, subject)))),
        op::OP_GET_WEAPON_ANIM_TYPE => Some(Ok(Value::Num(get_weapon_anim_type(g, subject)))),
        op::OP_IS_CONTINUING_PACKAGE_PC_NEAR => Some(Ok(Value::Num(is_continuing_package_pc_near(g, subject)))),
        op::OP_GET_CRIME_GOLD => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.crime_gold)))),
        op::OP_SET_CRIME_GOLD => {
            g.oblivion_scripts.crime_gold = arg_i32(args, 0).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_MOD_CRIME_GOLD => {
            g.oblivion_scripts.crime_gold = g.oblivion_scripts.crime_gold.saturating_add(arg_i32(args, 0)).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_CRIME_KNOWN => Some(Ok(Value::Num(get_crime_known(g, arg_i32(args, 0), arg_form(args, 1), arg_form(args, 2))))),
        op::OP_GET_CRIME => Some(Ok(Value::Num(get_crime(g, arg_form(args, 0), arg_i32(args, 1))))),
        op::OP_IS_PLAYER_IN_JAIL => Some(Ok(Value::Num(if g.oblivion_scripts.player_in_jail { 1.0 } else { 0.0 }))),
        op::OP_PAY_FINE => {
            pay_fine(g, false);
            Some(Ok(Value::ZERO))
        }
        op::OP_PAY_FINE_THIEF => {
            pay_fine(g, true);
            Some(Ok(Value::ZERO))
        }
        op::OP_CAN_PAY_CRIME_GOLD => Some(Ok(Value::Num(can_pay_crime_gold(g)))),
        op::OP_IS_TURN_ARREST => Some(Ok(Value::Num(is_turn_arrest(g)))),
        op::OP_GOTO_JAIL => {
            let _ = crate::oblivion_systems::send_player_to_jail(g, 0);
            Some(Ok(Value::ZERO))
        }
        op::OP_POS_WORLD => {
            let who = subject.unwrap_or(FormId::PLAYER_REF);
            let pos = [arg_f64(args, 0) as f32, arg_f64(args, 1) as f32, arg_f64(args, 2) as f32];
            let angle_rad = (arg_f64(args, 3) as f32).to_radians();
            let world = arg_form(args, 4);
            let prev_anchor = if who == FormId::PLAYER_REF {
                let prev_world = g.world.worldspace_of(FormId::PLAYER_REF);
                g.world.peek(who).map(|pc| (pc.cell, pc.pos, pc.rot[2]))
                    .or_else(|| g.world.placed.get(who).map(|pc| (pc.cell, pc.pos, pc.rot[2])))
                    .map(|(cell, pos, rot_z)| crate::oblivion_gates::GateReturnAnchor {
                        world: prev_world, cell, pos, rot_z,
                    })
            } else {
                None
            };
            let dest_cell = world
                .and_then(|w| resolve_world_cell(g, w, pos))
                .or_else(|| {
                    if world.is_some() {
                        None
                    } else {
                        g.world.peek(who).and_then(|s| s.cell)
                    }
                });
            crate::functions::refs::put_ref(g, who, dest_cell, pos, Some([0.0, 0.0, angle_rad]));
            let moved = g.world.peek(who).is_some_and(|s| {
                s.pos
                    .iter()
                    .zip(pos)
                    .all(|(a, b)| (a - b).abs() < 1e-3)
            });
            if let Some(w) = world {
                g.oblivion_scripts.pos_world_targets.insert(who, w);
                if who == FormId::PLAYER_REF {
                    g.oblivion_scripts.in_se_world = is_se_worldspace(w);
                    if moved && dest_cell.is_some() && g.cell_of(who) == dest_cell
                        && crate::oblivion_gates::is_oblivion_plane_world_in(g.data, w)
                        && g.oblivion_world.gates.return_anchor.is_none()
                    {
                        if let Some(anchor) = prev_anchor {
                            if let Some(id) = anchor.cell.and_then(|cell| departure_gate(g, ctx.self_ref, cell, w)) {
                                crate::oblivion_gates::record_gate_entry_anchor_on_game(g, id, w, anchor);
                            }
                        }
                    }
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_CLOSE_CURRENT_OBLIVION_GATE => {
            // Route scripted closure through the single idempotent gate-collapse
            // transaction: prefer the stored active gate over the script subject,
            // carry optional iNoResetFlag [documented: CS CloseCurrentOblivionGate syntax],
            // do not double-award scripted rewards, and increment once.
            let no_reset = !args.is_empty() && arg_i32(args, 0) != 0;
            let _ = crate::oblivion_gates::close_current_gate_scripted_with_flags_on_game(
                g, subject, no_reset,
            );
            Some(Ok(Value::ZERO))
        }
        op::OP_CLOSE_OBLIVION_GATE | op::OP_FORCE_CLOSE_OBLIVION_GATE => {
            if let Some(r) = subject {
                let _ = crate::oblivion_gates::close_specific_gate_idempotent_on_game(g, r);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_FAME => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.fame)))),
        op::OP_MOD_PC_FAME => {
            modify_reputation(&mut g.oblivion_scripts.fame, arg_i32(args, 0));
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_PC_FAME => {
            g.oblivion_scripts.fame = arg_i32(args, 0).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_INFAMY => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.infamy)))),
        op::OP_MOD_PC_INFAMY => {
            modify_reputation(&mut g.oblivion_scripts.infamy, arg_i32(args, 0));
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_PC_INFAMY => {
            g.oblivion_scripts.infamy = arg_i32(args, 0).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_MOD_PC_SKILL => {
            if let (Some(code), Some(obl)) = (arg_code(args, 0), g.player.oblivion.as_mut()) {
                if let Some(skill) = OblivionSkill::from_av(code) {
                    let delta = arg_i32(args, 1);
                    let idx = skill.index();
                    let next = i32::from(obl.skills[idx]).saturating_add(delta).clamp(0, i32::from(BASE_SKILL_MAX));
                    obl.skills[idx] = next as u8;
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_MOD_FACTION_REACTION => {
            if let (Some(f1), Some(f2)) = (arg_form(args, 0), arg_form(args, 1)) {
                let delta = i64::from(arg_i32(args, 2));
                let entry = g.forms.faction_modifiers.entry(f1).or_default().entry(f2).or_insert(0);
                *entry = entry.saturating_add(delta);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_IS_ACTOR_DETECTED => {
            let Some(who) = subject else {
                return Some(Ok(Value::ZERO));
            };
            let detected = !g.detecting_actors(who).is_empty();
            Some(Ok(Value::Num(if detected { 1.0 } else { 0.0 })))
        }
        op::OP_GET_AMOUNT_SOLD_STOLEN => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.amount_sold_stolen)))),
        op::OP_MOD_AMOUNT_SOLD_STOLEN => {
            g.oblivion_scripts.amount_sold_stolen = g.oblivion_scripts.amount_sold_stolen.saturating_add(arg_i32(args, 0)).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_INVESTMENT_GOLD => {
            g.oblivion_scripts.investment_gold = arg_i32(args, 0).max(0);
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_INVESTMENT_GOLD => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.investment_gold)))),
        op::OP_GET_LAST_PERSUASION => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.last_persuasion_delta)))),
        op::OP_GET_SERVICE_REFUSAL => Some(Ok(Value::Num(f64::from(g.oblivion_scripts.service_refusal_reason)))),
        op::OP_SET_PLAYER_IN_SE_WORLD => {
            g.oblivion_scripts.in_se_world = arg_i32(args, 0) != 0;
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PLAYER_IN_SE_WORLD => Some(Ok(Value::Num(if g.oblivion_scripts.in_se_world { 1.0 } else { 0.0 }))),
        op::OP_SET_PC_EXPELLED => {
            if let Some(f) = arg_form(args, 0) {
                if arg_i32(args, 1) != 0 {
                    g.oblivion_scripts.expelled_factions.insert(f);
                    g.player.expelled_from.insert(f);
                } else {
                    g.oblivion_scripts.expelled_factions.remove(&f);
                    g.player.expelled_from.remove(&f);
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_FACTION_MURDER => Some(Ok(Value::Num(faction_murder_of(g, arg_form(args, 0))))),
        op::OP_SET_PC_FACTION_MURDER => {
            if let Some(f) = arg_form(args, 0) {
                g.oblivion_scripts.faction_murder.insert(f, arg_i32(args, 1));
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_FACTION_STEAL => Some(Ok(Value::Num(faction_steal_of(g, arg_form(args, 0))))),
        op::OP_SET_PC_FACTION_STEAL => {
            if let Some(f) = arg_form(args, 0) {
                g.oblivion_scripts.faction_steal.insert(f, arg_i32(args, 1));
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_FACTION_ATTACK => Some(Ok(Value::Num(faction_attack_of(g, arg_form(args, 0))))),
        op::OP_SET_PC_FACTION_ATTACK => {
            if let Some(f) = arg_form(args, 0) {
                g.oblivion_scripts.faction_attack.insert(f, arg_i32(args, 1));
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_FORCE_RUN => {
            if let Some(r) = subject {
                if arg_i32(args, 0) != 0 {
                    g.oblivion_scripts.force_run_actors.insert(r);
                } else {
                    g.oblivion_scripts.force_run_actors.remove(&r);
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_DOOR_DEFAULT_OPEN => {
            if let Some(r) = subject {
                g.oblivion_scripts.door_default_open.insert(r, arg_i32(args, 0) != 0);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_PLAY_MAGIC_SHADER_VISUALS => {
            if let (Some(r), Some(shader)) = (subject, arg_form(args, 0)) {
                g.oblivion_scripts.active_magic_shaders.insert(r, shader);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_STOP_MAGIC_SHADER_VISUALS => {
            if let Some(r) = subject {
                let want = arg_form(args, 0);
                let matches = want.is_none() || g.oblivion_scripts.active_magic_shaders.get(&r).copied() == want;
                if matches {
                    g.oblivion_scripts.active_magic_shaders.remove(&r);
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_IS_RIDING_HORSE => Some(Ok(Value::Num(is_riding_horse(g, subject)))),
        op::OP_IS_PLAYERS_LAST_RIDDEN_HORSE => Some(Ok(Value::Num(is_players_last_ridden_horse(g, subject)))),
        op::OP_CREATE_FULL_ACTOR_COPY => {
            let copy = subject.and_then(|r| crate::oblivion_actor_copy::create(g, r));
            Some(Ok(copy.map_or(Value::NONE, |id| Value::Ref(id.0))))
        }
        op::OP_DELETE_FULL_ACTOR_COPY => {
            let result = subject.map_or(Ok(()), |r| crate::oblivion_actor_copy::delete(g, r));
            Some(result.map(|()| Value::ZERO))
        }
        op::OP_SET_NO_RUMORS => {
            if let Some(r) = subject {
                if arg_i32(args, 0) != 0 {
                    g.oblivion_scripts.no_rumors_actors.insert(r);
                } else {
                    g.oblivion_scripts.no_rumors_actors.remove(&r);
                }
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_REFRESH_TOPIC_LIST => {
            g.oblivion_scripts.refresh_topic_list_count = g.oblivion_scripts.refresh_topic_list_count.saturating_add(1);
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_SHOW_QUEST_ITEMS => {
            let show = arg_i32(args, 0) != 0;
            g.oblivion_scripts.show_quest_items = show;
            g.oblivion_scripts.show_quest_items_override = Some(show);
            g.player.show_quest_items = Some(show);
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_ACTOR_REFRACTION => {
            if let Some(r) = subject {
                let val = (arg_f64(args, 0) as f32).clamp(0.0, 1.0);
                g.oblivion_scripts.actor_refraction_bits.insert(r, val.to_bits());
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_RIGID_BODY_MASS => {
            if let Some(r) = subject {
                let val = (arg_f64(args, 0) as f32).max(0.0);
                g.oblivion_scripts.rigid_body_mass_bits.insert(r, val.to_bits());
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SHOW_DIALOG_SUBTITLES => {
            let show = arg_i32(args, 0) != 0;
            g.oblivion_scripts.show_dialog_subtitles = show;
            g.oblivion_scripts.show_dialog_subtitles_override = Some(show);
            Some(Ok(Value::ZERO))
        }
        op::OP_IS_GUARD => Some(Ok(Value::Num(is_guard(g, subject)))),
        op::OP_SET_ACTORS_AI => Some(crate::functions::ai_state::set_actors_ai(g, ctx, &Args(args))),
        op::OP_CLEAR_OWNERSHIP => Some(crate::functions::objects::clear_ownership(g, ctx, &Args(args))),
        op::OP_ENABLE_LINKED_PATH_POINTS => {
            if let Some(r) = subject {
                g.oblivion_scripts.linked_pathpoints_enabled.insert(r, true);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_DISABLE_LINKED_PATH_POINTS => {
            if let Some(r) = subject {
                g.oblivion_scripts.linked_pathpoints_enabled.insert(r, false);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_CAST => {
            let Some(spell) = arg_form(args, 0) else {
                return Some(Ok(Value::ZERO));
            };
            let Some(target) = arg_form(args, 1) else {
                return Some(Ok(Value::ZERO));
            };
            if g.data.effect_items.contains_key(&spell) {
                // Executes both TES4 `SCIT` (`SEFF` `Begin ScriptEffectStart`/`Finish`),
                // `Begin OnMagicEffectHit`, and standard non-SEFF `SPEL` MGEF actor-value
                // effects (`DGHE`/`FIDG`/`FRDG`/`SHDG`/`REHE`/`PARA`) on `target`.
                let recipients = g.cast_recipients(target, spell);
                let _ = g.apply_magic_item(target, spell, subject, false);
                g.deliver_area(recipients, target, spell, subject, false);
            } else {
                let _ran = g.on_magic_effect_hit_code(target, spell, subject);
            }
            // B133: Drive Cure Disease purely from the resolved magic effects on the
            // winning spell/enchantment record — never key on a specific FormID or
            // EditorID substring (`AltarNine` / `"curedisease"`).
            if target == FormId::PLAYER_REF {
                let has_cudi = g.data.effect_items.get(&spell).is_some_and(|items| {
                    items.iter().any(|it| {
                        g.data
                            .edid_of
                            .get(&it.effect)
                            .is_some_and(|e| e.eq_ignore_ascii_case("CUDI"))
                    })
                });
                if has_cudi {
                    g.oblivion_scripts.pending_disease_cure = true;
                    let _ = crate::oblivion_living_world::cure_all_diseases(
                        &mut g.oblivion_world.vampirism,
                    );
                }
            }
            Some(Ok(Value::Num(1.0)))
        }
        op::OP_PUSH_ACTOR_AWAY => {
            if let Some(target) = arg_form(args, 0) {
                let force = (arg_f64(args, 1) as f32).clamp(-32.0, 32.0);
                let caster_pos = subject.and_then(|c| g.world.peek(c)).map(|s| s.pos);
                if let Ok(state) = g.world.get(target) {
                    let (dx, dy) = match caster_pos {
                        Some(cp) => {
                            let vx = state.pos[0] - cp[0];
                            let vy = state.pos[1] - cp[1];
                            let len = (vx * vx + vy * vy).sqrt();
                            if len > 1e-3 {
                                (vx / len, vy / len)
                            } else {
                                (1.0, 0.0)
                            }
                        }
                        None => (1.0, 0.0),
                    };
                    let dist = (force * 16.0).clamp(-512.0, 512.0);
                    state.pos[0] += dx * dist;
                    state.pos[1] += dy * dist;
                    g.moved.insert(target);
                }
            }
            Some(Ok(Value::ZERO))
        }
        // Safe engine-buffer / fall-timer resets in headless runtime.
        op::OP_PURGE_CELL_BUFFERS | op::OP_RESET_FALL_DAMAGE_TIMER => Some(Ok(Value::ZERO)),
        op::OP_SET_CELL_FULL_NAME => {
            if let Some(cell) = arg_form(args, 0) {
                if crate::functions::fo3::exterior(g, cell) {
                    return Some(Err(format!(
                        "{} is an exterior cell: SetCellFullName refused",
                        g.data.name(cell)
                    )));
                }
                let name = arg_str(args, 1);
                g.forms.names.remove(&cell);
                g.forms.saved_names.insert(cell, name);
                g.names_changed();
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_SET_ACTOR_FULL_NAME => {
            if let Some(r) = subject {
                let b = crate::functions::base_of(g, r).unwrap_or(r);
                let name = arg_str(args, 0);
                g.forms.names.remove(&b);
                g.forms.saved_names.insert(b, name);
                g.names_changed();
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_MOD_PC_MISC_STAT => {
            if let Ok(code) = u16::try_from(arg_i32(args, 0)) {
                *g.player.misc_stats.entry(code).or_default() += arg_f64(args, 1);
            }
            Some(Ok(Value::ZERO))
        }
        op::OP_GET_PC_MISC_STAT => {
            let val = u16::try_from(arg_i32(args, 0))
                .map(|code| g.misc_stat(code))
                .unwrap_or(0.0);
            Some(Ok(Value::Num(val)))
        }
        _ => None,
    }
}

/// Canonical TES IV: Oblivion effective disposition of `actor` towards `target`
/// (`NPC_Base_Personality + floor((PlayerPers - NPCPers)/4) + Fame - Infamy - Bounty`)
/// [documented: UESP Oblivion:Disposition].
///
/// Used by both `GetDisposition` (`functions::actor::disposition`) and live Oblivion
/// Dialogue / Persuasion / Barter UI so greeting mood (`< 35` curt vs `>= 35` neutral)
/// and UI disposition stay 1:1 aligned.
pub fn effective_disposition(g: &Game<'_>, actor: FormId, target: FormId) -> f64 {
    let bonus = g.oblivion_charms.get(&actor)
        .filter(|(caster, _)| *caster == target)
        .map_or(0., |&(_, bonus)| f64::from(bonus));
    (base_disposition(g, actor, target) + bonus).clamp(0., 100.)
}

/// A permanent change must never capture the active Charm bonus.
pub fn base_disposition(g: &Game<'_>, actor: FormId, target: FormId) -> f64 {
    if let Some(&saved) = g.extra.get(&actor).and_then(|x| x.dispositions.get(&target)) {
        return saved.clamp(0.0, 100.0).round();
    }
    let def = g.traits_def(actor);
    let raw_base = def.map_or(50, |d| d.disposition_base);
    // [documented: TES4 NPC_.DATA] Auto-calculation preserves authored personality.
    let base = if raw_base <= 0 { 50.0 } else { raw_base as f64 };
    let npc_pers = base;
    let target_pers = if target == FormId::PLAYER_REF {
        g.player
            .oblivion
            .as_ref()
            .map_or(50.0, |o| f64::from(o.attribute(crate::oblivion_rpg::OblivionAttribute::Personality)))
    } else {
        g.traits_def(target)
            .map_or(40.0, |d| if d.disposition_base > 0 { d.disposition_base as f64 } else { 40.0 })
    };
    let pers_offset = ((target_pers - npc_pers) / 4.0).floor();
    // [design] Use current races, including player creation and script changes.
    let reaction = g.actor_race(actor).zip(g.actor_race(target))
        .and_then(|pair| g.data.race_reactions.get(&pair))
        .map_or(0.0, |&modifier| f64::from(modifier));
    let resp = def.and_then(|d| d.responsibility).unwrap_or(50);
    let (fame_bonus, infamy_mod, bounty_pen) = if target == FormId::PLAYER_REF {
        let fame = (((g.oblivion_scripts.fame.max(0) / 10) * 3).min(20)) as f64;
        let inf = g.oblivion_scripts.infamy.max(0);
        let inf_delta = if resp >= 30 {
            -((inf / 2).min(20)) as f64
        } else if resp <= 10 {
            ((inf / 2).min(20)) as f64
        } else {
            0.0
        };
        let bounty = if resp >= 30 && g.oblivion_scripts.crime_gold > 0 {
            -((g.oblivion_scripts.crime_gold / 25).min(30)) as f64
        } else {
            0.0
        };
        (fame, inf_delta, bounty)
    } else {
        (0.0, 0.0, 0.0)
    };
    (base + pers_offset + reaction + fame_bonus + infamy_mod + bounty_pen)
        .clamp(0.0, 100.0)
        .round()
}
