//! Synthetic Wave 5 Ticket T20 regression tests and negative controls covering:
//! - **Cluster 20A:** Generalized `plan_occluding_non_load_door` (key-held locked non-load
//!   doors, lockpickable non-load display-case doors via `PickAndOpen` + `MenuProgress::begin_occluder_lockpick`,
//!   two-activate unlock-then-open cap, remapped FormIDs/translated labels, `.esp` override,
//!   absent key/picks/RequiresKey/broken/load-door/strict/FNV negative controls) plus
//!   cross-space `Phase::Aim` helpers (`retry_pick_allowed_in_space`,
//!   `allow_cross_space_aim_reapproach`).
//! - **Cluster 20B:** Compact `1.25 * radius` sidestep fallback in
//!   `DoorSearch::actor_blocked_view_step` for cramped bedrooms/doorways (complementing
//!   `nvf-play`'s `pick::t20_body_backed_bounds_do_not_override_real_collision_hit` and
//!   `aim::t20_samples_ranks_unoccluded_corner_ahead_of_neighbor_visual_box`).
//! - **Cluster 20C & Family C/D:**
//!   - `20C-1` / Family D: `MenuProgress::begin_transit_activation` skipping read-only
//!     observations before `MovePlayer`/`Talk`/`PlayerActivate`; `close_top_tes4_menu_preserving_choices`
//!     never stripping `MENU_LOCKPICK` (`1014`); and `Action::CloseMenus` exiting a live
//!     `LockpickScreen` via `LockpickInput::CloseHelp` / `LockpickInput::Exit` while
//!     preserving queued multi-choice `MessageMenu` prompts.
//!   - `20C-2` / Family C: `ModalBoxState::tes4_end_talk_notice_dismissible`,
//!     `effective_awaits_box`, and `box_auto_dismissible` allowing single-button OK notices
//!     over active dialogue during `EndTalk`, `MovePlayer`, `Talk`, `PlayerActivate`, and
//!     `in_walk_phase` while refusing multi-choice boxes, overlays, legacy mode, and FNV.
//!   - `20C-3`: Live `ItemKind`-dispatched TES4 `Action::UseItem` (`Book`, `Aid`, `Armor`/`CLOT`
//!     including `OnEquip` self-unequip scripts, `Weapon`) + negative controls (enchanted
//!     scrolls, poisons, non-usable `MISC`, non-player actors, uncarried items, open menus,
//!     legacy mode, non-empty observations, and non-Oblivion FNV).
#![cfg(test)]

use crate::oblivion_magic::{OblivionMagicPlugin, OblivionMagicRuntime};
use crate::pilot::assisted_interact::{
    occluding_non_load_door_to_open, plan_occluding_non_load_door, retry_pick_allowed_in_space,
    AssistedInteractState, OccluderAttemptOutcome, OccluderDoorPlan, OccluderWait,
};
use crate::pilot::{
    box_auto_dismissible, close_top_tes4_menu_preserving_choices, drive_menu,
    menu_input_for_policy, DoorSearch, MenuProgress, ModalBoxState,
};
use bevy::prelude::*;
use fnv_esm::{LoadOrder, Plugin};
use fnv_game::dialogue::Conversation;
use fnv_game::game::menus;
use fnv_game::lockpick::BOBBY_PIN;
use fnv_game::oblivion_chargen::MISC_SKELETON_KEY;
use fnv_game::runner::{Action, UseItemRead, UseRead};
use fnv_nav::{PathGrids, Place, Space};
use fnv_sim::world::{Activation, Outcome};
use fnv_sim::FormId;
use nvf_play::activate::aim::AimMiss;
use nvf_play::control::ControlLocks;
use nvf_play::lockpick::{
    run_open_for_test, LockpickInput, LockpickScreen, OpenLockpick, MENU_LOCKPICK,
};
use nvf_play::menu::ActiveMenu;
use nvf_play::pause::{Paused, PlayClock};
use nvf_play::phys::{
    cells::{PhysCell, Space as Loaded},
    PhysState,
};
use nvf_play::script::{with_world, ByHand, ScriptState};
use nvf_play::sim::SimState;
use nvf_play::wait::WaitMenu;
use nvf_play::PlayState;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    let mut out = s.as_bytes().to_vec();
    out.push(0);
    out
}

fn pose(pos: [f32; 3]) -> [u8; 24] {
    let mut out = [0u8; 24];
    for (i, v) in pos.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

fn xloc_tes4(level: u8, key: u32) -> [u8; 12] {
    let mut out = [0u8; 12];
    out[0] = level;
    out[4..8].copy_from_slice(&key.to_le_bytes());
    out
}

fn xtel_bytes(peer: u32, pos: [f32; 3], tes4: bool) -> Vec<u8> {
    let mut out = vec![0u8; if tes4 { 28 } else { 32 }];
    out[0..4].copy_from_slice(&peer.to_le_bytes());
    out[4..16].copy_from_slice(&pose(pos)[..12]);
    out
}

fn rec(tes4: bool, sig: &[u8; 4], flags: u32, id: u32, body: &[u8]) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn grup(tes4: bool, label: [u8; 4], kind: u32, body: &[u8]) -> Vec<u8> {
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

fn header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    let mut body = sub(b"HEDR", &hedr);
    for m in masters {
        body.extend_from_slice(&sub(b"MAST", &cstr(m)));
        body.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
    }
    let flags = u32::from(masters.is_empty());
    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&body);
    out
}

fn cell_with_refs(tes4: bool, cell_id: u32, edid: &str, refs: &[u8]) -> Vec<u8> {
    let mut content = rec(tes4, b"CELL", 0, cell_id, &sub(b"EDID", &cstr(edid)));
    content.extend(grup(
        tes4,
        cell_id.to_le_bytes(),
        6,
        &grup(tes4, cell_id.to_le_bytes(), 8, refs),
    ));
    grup(
        tes4,
        *b"CELL",
        0,
        &grup(
            tes4,
            0i32.to_le_bytes(),
            2,
            &grup(tes4, 0i32.to_le_bytes(), 3, &content),
        ),
    )
}

fn diff_ref(id: FormId) -> AimMiss {
    AimMiss::DifferentRef {
        id: id.0,
        name: "SynthDoor".into(),
        distance: 72.0,
    }
}

struct SynthCompileEnv(Vec<(&'static str, u32, [u8; 4])>);

impl fnv_script::compile::Env for SynthCompileEnv {
    fn form(&self, name: &str) -> Option<fnv_script::compile::FormInfo> {
        self.0.iter().find_map(|(edid, fid, sig)| {
            edid.eq_ignore_ascii_case(name)
                .then_some(fnv_script::compile::FormInfo {
                    form: *fid,
                    sig: *sig,
                })
        })
    }
    fn info(&self, _: u32) -> Option<fnv_script::compile::FormInfo> {
        None
    }
    fn editor_id(&self, _: u32) -> Option<String> {
        None
    }
    fn local_form(&self, _: u32) -> Option<u32> {
        None
    }
    fn script_vars(&self, _: u32) -> Option<Vec<fnv_script::VarDecl>> {
        None
    }
}

fn scpt_rec(
    id: u32,
    edid: &str,
    source: &str,
    table: &fnv_script::FunctionTable,
    env: &SynthCompileEnv,
) -> Vec<u8> {
    let compiled = fnv_script::compile::compile(source, table, env, None);
    assert!(
        compiled.errors().next().is_none(),
        "script {edid} compile errors: {:?}",
        compiled.diags
    );
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    schr[12..16].copy_from_slice(&(compiled.variables.len() as u32).to_le_bytes());
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend(sub(b"SCHR", &schr));
    body.extend(sub(b"SCDA", &compiled.bytes));
    body.extend(sub(b"SCTX", source.as_bytes()));
    for r in &compiled.refs {
        match r {
            fnv_script::unit::RefSlot::Form(f) | fnv_script::unit::RefSlot::Unmapped(f) => {
                body.extend(sub(b"SCRO", &f.to_le_bytes()));
            }
            fnv_script::unit::RefSlot::Local(v) => {
                body.extend(sub(b"SCRV", &v.to_le_bytes()));
            }
        }
    }
    rec(true, b"SCPT", 0, id, &body)
}

fn build_occluder_plugins(
    tes4: bool,
    base: u32,
    label: &str,
    override_case_to_key_only: bool,
) -> Vec<Plugin> {
    let npc_base = base + 1;
    let key_base = base + 2;
    let item_base = base + 3;
    let door_base = base + 4;
    let acti_base = base + 5;
    let cont_base = base + 6;
    let cell_id = base + 10;

    let item_ref = base + 20;
    let npc_ref = base + 21;
    let acti_ref = base + 22;
    let cont_ref = base + 23;
    let keyed_door = base + 30;
    let case_door = base + 31;
    let req_key_door = base + 32;
    let load_door = base + 33;
    let load_peer = base + 34;

    let mut master = header(tes4, &[]);
    master.extend(grup(
        tes4,
        *b"NPC_",
        0,
        &[
            rec(tes4, b"NPC_", 0, FormId::PLAYER_BASE.0, &sub(b"EDID", &cstr("SynthHero"))),
            rec(
                tes4,
                b"NPC_",
                0,
                npc_base,
                &[
                    sub(b"EDID", &cstr(&format!("{label}Scholar"))),
                    sub(b"FULL", &cstr(&format!("{label} Scholar"))),
                ]
                .concat(),
            ),
        ]
        .concat(),
    ));
    master.extend(grup(
        tes4,
        *b"MISC",
        0,
        &[
            rec(tes4, b"MISC", 0, BOBBY_PIN.0, &sub(b"EDID", &cstr("SynthPin"))),
            rec(
                tes4,
                b"MISC",
                0,
                MISC_SKELETON_KEY.0,
                &sub(b"EDID", &cstr("SynthMasterPin")),
            ),
            rec(
                tes4,
                b"MISC",
                0,
                item_base,
                &[
                    sub(b"EDID", &cstr(&format!("{label}Relic"))),
                    sub(b"FULL", &cstr(&format!("{label} Relic"))),
                ]
                .concat(),
            ),
        ]
        .concat(),
    ));
    master.extend(grup(
        tes4,
        *b"KEYM",
        0,
        &rec(
            tes4,
            b"KEYM",
            0,
            key_base,
            &[
                sub(b"EDID", &cstr(&format!("{label}Key"))),
                sub(b"FULL", &cstr(&format!("{label} Key"))),
            ]
            .concat(),
        ),
    ));
    master.extend(grup(
        tes4,
        *b"DOOR",
        0,
        &rec(
            tes4,
            b"DOOR",
            0,
            door_base,
            &[
                sub(b"EDID", &cstr(&format!("{label}Door"))),
                sub(b"FULL", &cstr(&format!("{label} Door"))),
            ]
            .concat(),
        ),
    ));
    master.extend(grup(
        tes4,
        *b"ACTI",
        0,
        &rec(
            tes4,
            b"ACTI",
            0,
            acti_base,
            &[
                sub(b"EDID", &cstr(&format!("{label}Lever"))),
                sub(b"FULL", &cstr(&format!("{label} Lever"))),
            ]
            .concat(),
        ),
    ));
    master.extend(grup(
        tes4,
        *b"CONT",
        0,
        &rec(
            tes4,
            b"CONT",
            0,
            cont_base,
            &[
                sub(b"EDID", &cstr(&format!("{label}Chest"))),
                sub(b"FULL", &cstr(&format!("{label} Chest"))),
            ]
            .concat(),
        ),
    ));

    let placed_refs = [
        rec(
            tes4,
            b"REFR",
            0x0000_0400,
            item_ref,
            &[sub(b"NAME", &item_base.to_le_bytes()), sub(b"DATA", &pose([100.0, 0.0, 0.0]))]
                .concat(),
        ),
        rec(
            tes4,
            b"ACHR",
            0x0000_0400,
            npc_ref,
            &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &pose([120.0, 0.0, 0.0]))]
                .concat(),
        ),
        rec(
            tes4,
            b"REFR",
            0x0000_0400,
            acti_ref,
            &[sub(b"NAME", &acti_base.to_le_bytes()), sub(b"DATA", &pose([110.0, 0.0, 0.0]))]
                .concat(),
        ),
        rec(
            tes4,
            b"REFR",
            0x0000_0400,
            cont_ref,
            &[sub(b"NAME", &cont_base.to_le_bytes()), sub(b"DATA", &pose([115.0, 0.0, 0.0]))]
                .concat(),
        ),
        // Locked non-load door (level 50, keyed by `key_base`).
        rec(
            tes4,
            b"REFR",
            0x0000_0400,
            keyed_door,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"XLOC", &xloc_tes4(50, key_base)),
                sub(b"DATA", &pose([60.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        // Locked Very Easy pickable non-load display-case door (level 0, no key).
        rec(
            tes4,
            b"REFR",
            0x0000_0400,
            case_door,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"XLOC", &xloc_tes4(0, 0)),
                sub(b"DATA", &pose([70.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        // RequiresKey non-load door (level 100, no carried key).
        rec(
            tes4,
            b"REFR",
            0x0000_0400,
            req_key_door,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"XLOC", &xloc_tes4(100, 0)),
                sub(b"DATA", &pose([75.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        // Load door (XTEL present) — must NEVER be admitted as non-load occluder.
        rec(
            tes4,
            b"REFR",
            0x0000_0400,
            load_door,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(load_peer, [300.0, 0.0, 0.0], tes4)),
                sub(b"XLOC", &xloc_tes4(50, key_base)),
                sub(b"DATA", &pose([80.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
        rec(
            tes4,
            b"REFR",
            0x0000_0400,
            load_peer,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"XTEL", &xtel_bytes(load_door, [80.0, 0.0, 0.0], tes4)),
                sub(b"DATA", &pose([300.0, 0.0, 0.0])),
            ]
            .concat(),
        ),
    ]
    .concat();
    master.extend(cell_with_refs(
        tes4,
        cell_id,
        &format!("{label}Hall"),
        &placed_refs,
    ));

    let mut plugins = vec![Plugin::parse(&master, "SynthT20A.esm".into()).unwrap()];
    if override_case_to_key_only {
        let mut patch = header(tes4, &["SynthT20A.esm"]);
        let patched_case = rec(
            tes4,
            b"REFR",
            0x0000_0400,
            case_door,
            &[
                sub(b"NAME", &door_base.to_le_bytes()),
                sub(b"XLOC", &xloc_tes4(100, 0)),
                sub(b"DATA", &pose([70.0, 0.0, 0.0])),
            ]
            .concat(),
        );
        patch.extend(cell_with_refs(
            tes4,
            cell_id,
            &format!("{label}Hall"),
            &patched_case,
        ));
        plugins.push(Plugin::parse(&patch, "SynthT20AOverride.esp".into()).unwrap());
    }
    plugins
}

#[test]
fn t20_20a_occluding_non_load_door_key_held_lockpick_and_controls() {
    for (base, label) in [(0x0008_1000u32, "En"), (0x0009_4400u32, "Fr")] {
        let key_base = FormId(base + 2);
        let item_ref = FormId(base + 20);
        let npc_ref = FormId(base + 21);
        let acti_ref = FormId(base + 22);
        let cont_ref = FormId(base + 23);
        let keyed_door = FormId(base + 30);
        let case_door = FormId(base + 31);
        let req_key_door = FormId(base + 32);
        let load_door = FormId(base + 33);
        let parent_only_door = FormId(base + 35);

        let plugins = build_occluder_plugins(true, base, label, false);
        let mut script = ScriptState::over_plugins(&plugins);
        let g = &mut script.rt.as_mut().unwrap().game;
        g.new_game();

        let act_item = Action::PlayerActivate {
            target: format!("0x{:08X}", item_ref.0),
            actor: None,
            label: None,
        };
        let act_npc = Action::PlayerActivate {
            target: format!("0x{:08X}", npc_ref.0),
            actor: None,
            label: None,
        };
        let talk_npc = Action::Talk {
            actor: format!("0x{:08X}", npc_ref.0),
            topic: None,
            label: None,
        };
        let act_acti = Action::PlayerActivate {
            target: format!("0x{:08X}", acti_ref.0),
            actor: None,
            label: None,
        };
        let act_cont = Action::PlayerActivate {
            target: format!("0x{:08X}", cont_ref.0),
            actor: None,
            label: None,
        };
        let mut state = AssistedInteractState::default();

        // 1. Without key and without lockpicks: both keyed_door and case_door refuse.
        assert_eq!(
            plan_occluding_non_load_door(&state, true, &act_item, item_ref, &diff_ref(keyed_door), g),
            None
        );
        assert_eq!(
            plan_occluding_non_load_door(&state, true, &act_item, item_ref, &diff_ref(case_door), g),
            None
        );

        // 2. Carrying the matching XLOC key admits `Open(keyed_door)` for item, actor,
        // Talk, activator, and container targets — and real `World::activate` unlocks+opens it.
        g.world.add_item(FormId::PLAYER_REF, key_base, 1).unwrap();
        assert_eq!(
            occluding_non_load_door_to_open(&state, true, &act_item, item_ref, &diff_ref(keyed_door), g),
            Some(keyed_door)
        );
        for (action, target) in [
            (&act_item, item_ref),
            (&act_npc, npc_ref),
            (&talk_npc, npc_ref),
            (&act_acti, acti_ref),
            (&act_cont, cont_ref),
        ] {
            assert_eq!(
                plan_occluding_non_load_door(&state, true, action, target, &diff_ref(keyed_door), g),
                Some(OccluderDoorPlan::Open(keyed_door)),
                "label={label}: key-held non-load door must open for {action:?}"
            );
        }
        // Negative controls while carrying key: load door (XTEL), strict mode,
        // non-matching Talk-on-Item, activation_refused, and player_interaction_disabled refuse.
        assert_eq!(
            plan_occluding_non_load_door(&state, true, &talk_npc, npc_ref, &diff_ref(load_door), g),
            None
        );
        assert_eq!(
            plan_occluding_non_load_door(&state, false, &act_item, item_ref, &diff_ref(keyed_door), g),
            None
        );
        assert_eq!(
            plan_occluding_non_load_door(&state, true, &talk_npc, item_ref, &diff_ref(keyed_door), g),
            None
        );
        g.oblivion_scripts.closed_gates.insert(keyed_door);
        assert_eq!(
            plan_occluding_non_load_door(&state, true, &act_item, item_ref, &diff_ref(keyed_door), g),
            None
        );
        g.oblivion_scripts.closed_gates.remove(&keyed_door);
        g.gaps.interaction_disabled.insert(keyed_door);
        assert_eq!(
            plan_occluding_non_load_door(&state, true, &act_item, item_ref, &diff_ref(keyed_door), g),
            None
        );
        g.gaps.interaction_disabled.remove(&keyed_door);

        // Direct `PlacedRef::parent_activate_only` positive/negative pair verifying both
        // unlocked and locked+lockpick refusal at the planner boundary. End-to-end TES4 ESM
        // `XAPD` decoding is explicitly unverified / tracked separately (0 `XAPD` subrecords
        // across all 11 2006 GOTY Oblivion plugins; pre-existing `schemas/oblivion/common.json`
        // `BoolU8` vs `refs.rs:1202` bit-0 mismatch from #9266 is out of scope for Wave 5).
        {
            use nvf_play::sim::test_world::{door_base, item_base, placed, sim};
            let item_base_id = base + 3;
            let door_base_id = base + 4;
            let build_parent_game = |parent_only_flag: bool| {
                let mut db = door_base(door_base_id);
                db.sig = *b"DOOR";
                let mut p_door = placed(parent_only_door.0, door_base_id);
                p_door.parent_activate_only = parent_only_flag;
                let s = sim(
                    vec![item_base(item_base_id), item_base(BOBBY_PIN.0), db],
                    vec![placed(item_ref.0, item_base_id), p_door],
                );
                fnv_game::Game::new(g.data, s.world, Default::default())
            };
            let ctrl_game = build_parent_game(false);
            assert!(!ctrl_game.parent_activate_only(parent_only_door));
            assert_eq!(
                plan_occluding_non_load_door(
                    &state,
                    true,
                    &act_item,
                    item_ref,
                    &diff_ref(parent_only_door),
                    &ctrl_game,
                ),
                Some(OccluderDoorPlan::Open(parent_only_door))
            );
            let mut parent_game = build_parent_game(true);
            assert!(parent_game.parent_activate_only(parent_only_door));
            assert_eq!(
                plan_occluding_non_load_door(
                    &state,
                    true,
                    &act_item,
                    item_ref,
                    &diff_ref(parent_only_door),
                    &parent_game,
                ),
                None
            );
            parent_game.world.lock(parent_only_door, Some(0)).unwrap();
            parent_game
                .world
                .add_item(FormId::PLAYER_REF, BOBBY_PIN, 1)
                .unwrap();
            assert_eq!(
                plan_occluding_non_load_door(
                    &state,
                    true,
                    &act_item,
                    item_ref,
                    &diff_ref(parent_only_door),
                    &parent_game,
                ),
                None
            );
        }

        // Real engine activation consumes the carried key and unlocks + opens in one press.
        let real_act = g.world.activate(FormId::PLAYER_REF, keyed_door).unwrap();
        assert_eq!(real_act.unlocked_with, Some(key_base));
        assert_eq!(real_act.outcome, Outcome::DoorToggled { open: true });

        // Absent-key control after re-locking and removing key -> refuses.
        g.world.get(keyed_door).unwrap().open = false;
        g.world.lock(keyed_door, Some(50)).unwrap();
        g.world.remove_item(FormId::PLAYER_REF, key_base, 1).unwrap();
        assert_eq!(
            plan_occluding_non_load_door(&state, true, &act_item, item_ref, &diff_ref(keyed_door), g),
            None
        );

        // 3. Two-activate unlock-then-open state machine (e.g. scripted key unlock leaving
        // door closed on 1st press): grants exactly 1 follow-up Open, then caps at 2.
        let mut two_step = AssistedInteractState::default();
        assert_eq!(
            two_step.record_occluder_door_attempt(
                OccluderDoorPlan::Open(keyed_door),
                true,
                false,
                false,
                Some(&Ok(ByHand::Script)),
                10.0,
            ),
            OccluderAttemptOutcome::RetryOpenAfterUnlock
        );
        // Simulate door now unlocked in world -> 2nd plan still returns Open(keyed_door).
        g.world.get(keyed_door).unwrap().lock = None;
        assert_eq!(
            plan_occluding_non_load_door(&two_step, true, &act_item, item_ref, &diff_ref(keyed_door), g),
            Some(OccluderDoorPlan::Open(keyed_door))
        );
        let opened_by_hand = Ok(ByHand::Default(Activation {
            outcome: Outcome::DoorToggled { open: true },
            unlocked_with: None,
            script: None,
        }));
        assert_eq!(
            two_step.record_occluder_door_attempt(
                OccluderDoorPlan::Open(keyed_door),
                false,
                false,
                true,
                Some(&opened_by_hand),
                10.2,
            ),
            OccluderAttemptOutcome::WaitOpen
        );
        // Exhausted after attempt 2: never loops.
        assert_eq!(
            plan_occluding_non_load_door(&two_step, true, &act_item, item_ref, &diff_ref(keyed_door), g),
            None
        );

        // 4. Locked pickable display-case door (`case_door`, lvl 0, no key) with lockpick
        // -> `PickAndOpen` + `MenuProgress::begin_occluder_lockpick`, while `RequiresKey`
        // and broken locks still refuse!
        g.world.add_item(FormId::PLAYER_REF, BOBBY_PIN, 1).unwrap();
        assert_eq!(
            plan_occluding_non_load_door(&state, true, &act_item, item_ref, &diff_ref(case_door), g),
            Some(OccluderDoorPlan::PickAndOpen(case_door))
        );
        assert_eq!(
            plan_occluding_non_load_door(&state, true, &act_item, item_ref, &diff_ref(req_key_door), g),
            None
        );
        let locked_res: Result<ByHand, String> = Ok(ByHand::Default(Activation {
            outcome: Outcome::Locked { level: 0 },
            unlocked_with: None,
            script: None,
        }));
        assert_eq!(
            state.record_occluder_door_attempt(
                OccluderDoorPlan::PickAndOpen(case_door),
                true,
                true,
                false,
                Some(&locked_res),
                20.0,
            ),
            OccluderAttemptOutcome::PickLockStarted
        );
        let locked_by = ByHand::Default(Activation {
            outcome: Outcome::Locked { level: 0 },
            unlocked_with: None,
            script: None,
        });
        let mut prog = MenuProgress::Ready;
        assert!(!prog.begin_occluder_lockpick(g, load_door, &locked_by));
        assert!(prog.begin_occluder_lockpick(g, case_door, &locked_by));
        assert_eq!(prog.owns_occluder_lockpick(), Some(case_door));

        // Successful lockpick arms post-open wait; failed lockpick exhausts retries.
        state.finish_occluder_lockpick(case_door, true, 21.0);
        assert_eq!(
            state.poll_occluder_wait(21.2, |d| Some(d == case_door)),
            OccluderWait::Opened(case_door)
        );
        let mut fail_state = AssistedInteractState::default();
        fail_state.finish_occluder_lockpick(case_door, false, 21.0);
        assert_eq!(
            plan_occluding_non_load_door(&fail_state, true, &act_item, item_ref, &diff_ref(case_door), g),
            None
        );

        // Broken lock refuses even with Skeleton Key.
        g.world
            .add_item(FormId::PLAYER_REF, MISC_SKELETON_KEY, 1)
            .unwrap();
        g.locks.broken.insert(g.world.lock_source(case_door));
        assert_eq!(
            plan_occluding_non_load_door(&state, true, &act_item, item_ref, &diff_ref(case_door), g),
            None
        );
        g.locks.broken.clear();
    }

    // Winning `.esp` override control: overriding `case_door` to RequiresKey (level 100)
    // refuses `PickAndOpen` even with lockpicks carried.
    let base = 0x0008_7000u32;
    let override_plugins = build_occluder_plugins(true, base, "Patched", true);
    let mut patched = ScriptState::over_plugins(&override_plugins);
    let pg = &mut patched.rt.as_mut().unwrap().game;
    pg.new_game();
    pg.world.add_item(FormId::PLAYER_REF, BOBBY_PIN, 5).unwrap();
    let act = Action::PlayerActivate {
        target: format!("0x{:08X}", base + 20),
        actor: None,
        label: None,
    };
    assert_eq!(
        plan_occluding_non_load_door(
            &AssistedInteractState::default(),
            true,
            &act,
            FormId(base + 20),
            &diff_ref(FormId(base + 31)),
            pg,
        ),
        None
    );

    // Non-Oblivion (FNV) sibling isolation control: always refuses.
    let fnv_plugins = build_occluder_plugins(false, 0x0008_8000, "Sibling", false);
    let mut fnv = ScriptState::over_plugins(&fnv_plugins);
    let fg = &mut fnv.rt.as_mut().unwrap().game;
    fg.new_game();
    fg.world
        .add_item(FormId::PLAYER_REF, FormId(0x0008_8002), 1)
        .unwrap();
    assert_eq!(
        plan_occluding_non_load_door(
            &AssistedInteractState::default(),
            true,
            &act,
            FormId(0x0008_8000 + 20),
            &diff_ref(FormId(0x0008_8000 + 30)),
            fg,
        ),
        None
    );
}

#[test]
fn t20_20a_cross_space_aim_retry_pick_and_reapproach_bounds() {
    let cell_a = Space::Interior(0x9001);
    let cell_b = Space::Interior(0x9002);
    let world_c = Space::World(0x003C);

    assert!(retry_pick_allowed_in_space(cell_a, None));
    assert!(retry_pick_allowed_in_space(cell_a, Some(cell_a)));
    assert!(!retry_pick_allowed_in_space(cell_a, Some(cell_b)));
    assert!(!retry_pick_allowed_in_space(cell_a, Some(world_c)));

    let mut state = AssistedInteractState::default();
    // Strict/legacy mode and same-space targets never trigger cross-space reapproach.
    assert!(!state.allow_cross_space_aim_reapproach(false, cell_a, cell_b));
    assert!(!state.allow_cross_space_aim_reapproach(true, cell_a, cell_a));

    // Assisted mode allows at most 2 bounded cross-space reapproaches per step.
    assert!(state.allow_cross_space_aim_reapproach(true, cell_a, cell_b));
    assert!(state.allow_cross_space_aim_reapproach(true, cell_a, cell_b));
    assert!(!state.allow_cross_space_aim_reapproach(true, cell_a, cell_b));

    // Step advance and reset restore the per-step budget cleanly.
    state.on_step_advanced(None);
    assert!(state.allow_cross_space_aim_reapproach(true, cell_a, world_c));
    state.reset();
    assert!(state.allow_cross_space_aim_reapproach(true, cell_a, cell_b));
}

#[test]
fn t20_20b_cramped_actor_blocked_view_step_uses_compact_sidestep() {
    for base in [0x000A_1000u32, 0x000B_2000u32] {
        let cell = base + 1;
        let target_id = FormId(base + 2);
        let bystander_id = base + 3;
        let here = Place {
            space: Space::Interior(cell),
            pos: [0.0, 0.0, 1.0],
        };
        let eye = [0.0, 0.0, 113.0];

        let mut phys = PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        phys.reset(Loaded::Interior(cell));
        phys.cells.insert(PhysCell::Interior(cell), Default::default());
        phys.world
            .add_static_box(cell + 900, [0.0, 0.0, -10.0], [400.0, 400.0, 10.0]);
        // Cramped bedroom/doorway alcove:
        // - Side walls inner faces at y = ±51.5 (max |y| = 51.5 - 22.5 = 29.0)
        // - Back wall inner face at x = -27.5 (min x = -27.5 + 22.5 = -5.0)
        // - Bystander at (48, 0) blocks forward angles at scale 2.0 (distance <= 35.4 < 44)
        // Thus ALL 16 angles at scales 2.0 / 3.0 / 4.0 are blocked, while the compact
        // 1.25 * radius (27.5 u) lateral sidestep at ±90° lands cleanly at (0, ±27.5)!
        phys.world
            .add_static_box(base + 20, [0.0, -54.5, 80.0], [200.0, 3.0, 90.0]);
        phys.world
            .add_static_box(base + 21, [0.0, 54.5, 80.0], [200.0, 3.0, 90.0]);
        phys.world
            .add_static_box(base + 22, [-30.5, 0.0, 80.0], [3.0, 60.0, 90.0]);
        // Wide target behind bystander at x = 110.
        phys.world
            .add_static_box(target_id.0, [110.0, 0.0, 40.0], [10.0, 36.0, 40.0]);
        // Bystander directly on the centerline at x = 48, y = 0 (hitvol radius 18, capsule 22).
        phys.world.set_standalone_hit_volumes(true);
        phys.world.set_actor_volume(
            bystander_id,
            fnv_phys::HitVolume {
                feet: [48.0, 0.0, 1.0],
                radius: 18.0,
                height: 128.0,
                dead: false,
            },
        );
        let _npc = phys
            .world
            .add_character(bystander_id, Default::default(), [48.0, 0.0, 1.0]);
        let mut ch = phys.world.add_character(0, Default::default(), here.pos);
        ch.grounded = true;
        phys.player = Some(ch);
        phys.world.update_queries();

        let grid = PathGrids::default();
        let is_interactive = |id: u32| id == target_id.0 || id == bystander_id;
        assert!(!crate::pilot::has_surface(&mut phys, target_id, eye, None));

        let step = DoorSearch::actor_blocked_view_step(
            &mut phys,
            &grid,
            here,
            target_id,
            eye,
            None,
            false,
            is_interactive,
        )
        .expect("compact 1.25*radius sidestep should clear bystander inside narrow room");
        let shift = (step[0] - here.pos[0]).hypot(step[1] - here.pos[1]);
        assert!(
            (16.0..38.0).contains(&shift),
            "base={base:#x}: expected compact sidestep inside hallway, got shift={shift:.1} step={step:?}"
        );
        let next_eye = [
            eye[0] + (step[0] - here.pos[0]),
            eye[1] + (step[1] - here.pos[1]),
            eye[2] + (step[2] - here.pos[2]),
        ];
        assert!(crate::pilot::has_surface(&mut phys, target_id, next_eye, None));

        // Negative control: walls narrowed to y = ±24 leave no legal sidestep.
        phys.world.remove_ref(base + 20);
        phys.world.remove_ref(base + 21);
        phys.world
            .add_static_box(base + 20, [0.0, -24.0, 80.0], [200.0, 3.0, 90.0]);
        phys.world
            .add_static_box(base + 21, [0.0, 24.0, 80.0], [200.0, 3.0, 90.0]);
        phys.world.update_queries();
        assert!(DoorSearch::actor_blocked_view_step(
            &mut phys,
            &grid,
            here,
            target_id,
            eye,
            None,
            false,
            is_interactive,
        )
        .is_none());
    }
}

#[test]
fn t20_20c1_transit_lock_skips_readonly_reads_and_lockpick_close_preserves_choices() {
    nvf_assets::data::set_oblivion_game(true);
    let base = 0x000A_3000u32;
    let load_door = FormId(base + 33);
    let case_door = FormId(base + 31);
    let plugins = build_occluder_plugins(true, base, "Lock", false);

    // 1. `begin_transit_activation` skips read-only observations (`GetItemCount`, `GetQuest`)
    // before `MovePlayer` / `Talk` / `PlayerActivate`, and still refuses `PickLock`/`CloseMenus`/`WaitMenu`.
    let mut script = ScriptState::over_plugins(&plugins);
    let locked_by = ByHand::Default(Activation {
        outcome: Outcome::Locked { level: 50 },
        unlocked_with: None,
        script: None,
    });
    {
        let g = &mut script.rt.as_mut().unwrap().game;
        g.new_game();
        g.world.add_item(FormId::PLAYER_REF, BOBBY_PIN, 5).unwrap();

        let with_reads_then_move = [
            Action::WaitFrames { frames: 100 },
            Action::GetItemCount {
                of: "player".into(),
                item: "0x0000000F".into(),
                label: Some("gold".into()),
            },
            Action::MovePlayer {
                to: "0x000A3015".into(),
            },
        ];
        let mut p1 = MenuProgress::Ready;
        assert!(p1.begin_transit_activation(g, load_door, &locked_by, &with_reads_then_move));
        assert!(p1.owns_transit_activation());

        let with_reads_then_talk = [
            Action::GetQuest {
                quest: "0x00000010".into(),
                fields: vec!["stage".into()],
                label: Some("q".into()),
            },
            Action::Talk {
                actor: "0x000A3015".into(),
                topic: None,
                label: None,
            },
        ];
        let mut p2 = MenuProgress::Ready;
        assert!(p2.begin_transit_activation(g, load_door, &locked_by, &with_reads_then_talk));

        // Negative controls: explicit `PickLock`, `CloseMenus`, `WaitMenu` after reads refuse!
        for blocking_next in [
            Action::PickLock {
                max_attempts: Some(20),
            },
            Action::CloseMenus {},
            Action::WaitMenu {
                menu: MENU_LOCKPICK,
                max_frames: 60,
                label: "lp".into(),
                stopwatch: false,
            },
        ] {
            let tail = [
                Action::GetItemCount {
                    of: "player".into(),
                    item: "0x0000000F".into(),
                    label: Some("gold".into()),
                },
                blocking_next,
            ];
            let mut p = MenuProgress::Ready;
            assert!(!p.begin_transit_activation(g, load_door, &locked_by, &tail));
        }
    }

    // 2. Live `LockpickScreen` open via `run_open_for_test`:
    //    - `close_top_tes4_menu_preserving_choices` refuses to clear `MENU_LOCKPICK` (`1014`).
    //    - `Action::CloseMenus` sends `CloseHelp` / `Exit`, waits for screen clear,
    //      and preserves any queued multi-choice `MessageMenu` underneath!
    let (forms, refs) = {
        let g = &script.rt.as_ref().unwrap().game;
        (g.world.forms, g.world.placed)
    };
    let mut sim_world = fnv_sim::World::new(forms, refs, Default::default());
    sim_world
        .add_item(FormId::PLAYER_REF, BOBBY_PIN, 5)
        .unwrap();
    let mut app = App::new();
    app.insert_resource(script)
        .insert_resource(SimState {
            forms,
            refs,
            world: sim_world,
        })
        .insert_resource(State::new(PlayState::Playing))
        .init_resource::<NextState<PlayState>>()
        .init_resource::<Paused>()
        .init_resource::<PlayClock>()
        .init_resource::<Time>()
        .init_resource::<nvf_play::bindings::Bindings>()
        .add_message::<OpenLockpick>()
        .add_message::<LockpickInput>()
        .add_message::<nvf_play::ui_sounds::UiSound>();

    let w = app.world_mut();
    w.write_message(OpenLockpick {
        reference: case_door.0,
    });
    assert_eq!(run_open_for_test(w), 0);
    assert_eq!(
        w.resource::<LockpickScreen>().0.as_ref().unwrap().reference,
        case_door
    );
    assert_eq!(
        w.resource::<ScriptState>().rt.as_ref().unwrap().game.menu,
        Some(MENU_LOCKPICK)
    );

    // `close_top_tes4_menu_preserving_choices` MUST NOT strip `MENU_LOCKPICK` out from
    // under `LockpickScreen`.
    w.resource_scope(|w, mut script: Mut<ScriptState>| {
        let mut sim = w.resource_mut::<SimState>();
        assert!(!close_top_tes4_menu_preserving_choices(&mut script, &mut sim));
        assert_eq!(
            script.rt.as_ref().unwrap().game.menu,
            Some(MENU_LOCKPICK),
            "MENU_LOCKPICK must stay owned by LockpickScreen"
        );
    });

    let close_op = Action::CloseMenus {};
    assert!(MenuProgress::close_lockpick_input(
        &close_op,
        Some(w.resource::<LockpickScreen>()),
    ));

    let mut progress = MenuProgress::Ready;
    // If help overlay opened on first lockpick, first tick sends CloseHelp.
    if w.resource::<LockpickScreen>()
        .0
        .as_ref()
        .unwrap()
        .help
        .is_some()
    {
        assert!(drive_menu(w, &close_op, &mut progress).is_none());
        let msgs: Vec<LockpickInput> = w
            .resource_mut::<Messages<LockpickInput>>()
            .drain()
            .collect();
        assert_eq!(msgs, vec![LockpickInput::CloseHelp]);
        w.resource_mut::<LockpickScreen>()
            .0
            .as_mut()
            .unwrap()
            .help = None;
    }

    // Next tick sends `LockpickInput::Exit` and stays pending while leaving.
    assert!(drive_menu(w, &close_op, &mut progress).is_none());
    assert!(progress.owns_lockpick_close());
    let msgs: Vec<LockpickInput> = w
        .resource_mut::<Messages<LockpickInput>>()
        .drain()
        .collect();
    assert_eq!(msgs, vec![LockpickInput::Exit]);

    // While `leaving` is set, no duplicate `Exit` is sent.
    w.resource_mut::<LockpickScreen>()
        .0
        .as_mut()
        .unwrap()
        .leaving = Some((0.0, "exit"));
    assert!(drive_menu(w, &close_op, &mut progress).is_none());
    assert!(w
        .resource_mut::<Messages<LockpickInput>>()
        .drain()
        .next()
        .is_none());

    // Simulate `OnExit(PlayState::Menu)` closing `LockpickScreen` and revealing a queued
    // 2-button multi-choice `MessageMenu` underneath: `CloseMenus` completes WITHOUT
    // auto-picking or discarding the multi-choice prompt!
    w.resource_mut::<LockpickScreen>().0 = None;
    {
        let mut sc = w.resource_mut::<ScriptState>();
        let g = &mut sc.rt.as_mut().unwrap().game;
        g.close_menu();
        g.cfg.modal_message_boxes = true;
        g.run_query(
            "Begin Function { }\nMessageBoxEx \"Choose path?|Left|Right\"\nEnd\n",
            Default::default(),
        )
        .unwrap();
    }
    assert_eq!(drive_menu(w, &close_op, &mut progress), Some(Ok(())));
    assert!(!progress.owns_lockpick_close());
    let g = &w.resource::<ScriptState>().rt.as_ref().unwrap().game;
    assert_eq!(g.menu, Some(menus::MESSAGE));
    assert!(g.front_box_state().is_some_and(|b| b.waiting() && b.buttons == 2));
}

#[test]
fn t20_20c2_and_family_c_dialogue_single_notice_unblocks_end_talk_and_walk_with_controls() {
    let base = 0x000A_5000u32;
    let plugins = build_occluder_plugins(true, base, "Notice", false);
    let mut script = ScriptState::over_plugins(&plugins);
    let g = &mut script.rt.as_mut().unwrap().game;
    g.new_game();
    g.cfg.modal_message_boxes = true;
    g.dialogue = Some(Conversation {
        actor: FormId(base + 21),
        through: None,
        line: None,
        choices: Vec::new(),
        topic_list: true,
        lines: 1,
        then: None,
        ending: false,
    });

    // Single-button OK notice over active dialogue (MS37 s75 / Dark05 s50 / MG01 s32).
    g.run_query(
        "Begin Function { }\nMessageBoxEx \"Journal updated.|Continue\"\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(ModalBoxState::tes4_end_talk_notice_dismissible(true, g, false));
    assert!(!ModalBoxState::tes4_end_talk_notice_dismissible(false, g, false));
    assert!(!ModalBoxState::tes4_end_talk_notice_dismissible(true, g, true));

    let modal = ModalBoxState {
        message_open: true,
        box_waiting: true,
        single_notice: true,
        dialogue_open: true,
        overlay_active: false,
        is_oblivion: true,
        in_walk_phase: false,
        supervised_journal: true,
    };

    // EndTalk followed by DismissMessageBoxes (seq_160 s75 -> s76), plus MovePlayer /
    // PlayerActivate / Talk under unsolicited dialogue (Family C: seq_161 / seq_154).
    let dismiss = Action::DismissMessageBoxes {
        max: 1,
        wait_frames: 10,
        label: None,
    };
    for step in [
        Action::EndTalk {},
        Action::MovePlayer {
            to: "0x000A5015".into(),
        },
        Action::PlayerActivate {
            target: "0x000A5014".into(),
            actor: None,
            label: None,
        },
        Action::Talk {
            actor: "0x000A5015".into(),
            topic: None,
            label: None,
        },
    ] {
        let seq = [step, dismiss.clone()];
        let eff = ModalBoxState::effective_awaits_box(&seq, modal, true, false);
        assert!(!eff, "supervised single-OK notice must override awaits_box for {:?}", seq[0]);
        assert!(box_auto_dismissible(&seq, modal, eff));
    }

    // Active walk phase also dismisses a single-OK notice over unsolicited dialogue.
    let walking_modal = ModalBoxState {
        in_walk_phase: true,
        ..modal
    };
    let eff = ModalBoxState::effective_awaits_box(
        &[Action::Note { text: "walk".into() }, dismiss.clone()],
        walking_modal,
        true,
        false,
    );
    assert!(!eff);
    assert!(box_auto_dismissible(
        &[Action::Note { text: "walk".into() }, dismiss.clone()],
        walking_modal,
        eff,
    ));

    // Negative controls:
    // 1. Multi-choice prompt (>= 2 buttons) NEVER auto-dismisses.
    g.close_all_menus();
    g.run_query(
        "Begin Function { }\nMessageBoxEx \"Decide?|Accept|Refuse\"\nEnd\n",
        Default::default(),
    )
    .unwrap();
    assert!(!ModalBoxState::tes4_end_talk_notice_dismissible(true, g, false));
    let multi = ModalBoxState {
        single_notice: false,
        ..modal
    };
    let end_seq = [Action::EndTalk {}, dismiss.clone()];
    assert!(ModalBoxState::effective_awaits_box(&end_seq, multi, true, false));
    assert!(!box_auto_dismissible(&end_seq, multi, false));

    // 2. Active overlay (Barter / Persuasion / GuardArrest) NEVER auto-dismisses.
    let with_overlay = ModalBoxState {
        overlay_active: true,
        ..modal
    };
    assert!(ModalBoxState::effective_awaits_box(&end_seq, with_overlay, true, false));
    assert!(!box_auto_dismissible(&end_seq, with_overlay, false));

    // 3. Explicit UI step (`PressButton` / `DismissMessageBoxes`) preserves `awaits_box`.
    let explicit = [dismiss];
    assert!(ModalBoxState::effective_awaits_box(&explicit, modal, true, false));
    assert!(!box_auto_dismissible(&explicit, modal, true));

    // 4. Non-message menu (`1008` / `1014`) refuses `tes4_end_talk_notice_dismissible`.
    g.close_all_menus();
    g.menu = Some(MENU_LOCKPICK);
    assert!(!ModalBoxState::tes4_end_talk_notice_dismissible(true, g, false));

    // 5. Legacy mode (`supervised_journal = false`) and non-Oblivion FNV refuse.
    let legacy = ModalBoxState {
        supervised_journal: false,
        ..modal
    };
    assert!(ModalBoxState::effective_awaits_box(&end_seq, legacy, true, false));
    assert!(!box_auto_dismissible(&end_seq, legacy, false));

    let fnv = ModalBoxState {
        is_oblivion: false,
        ..modal
    };
    assert!(ModalBoxState::effective_awaits_box(&end_seq, fnv, true, false));
    assert!(!box_auto_dismissible(&end_seq, fnv, false));

    let fnv_plugins = build_occluder_plugins(false, 0x000A_6000, "SiblingNotice", false);
    let mut fnv_script = ScriptState::over_plugins(&fnv_plugins);
    let fg = &mut fnv_script.rt.as_mut().unwrap().game;
    fg.new_game();
    fg.dialogue = g.dialogue.clone();
    fg.menu = Some(menus::MESSAGE);
    assert!(!ModalBoxState::tes4_end_talk_notice_dismissible(true, fg, false));
}

fn build_use_item_plugins(tes4: bool, base: u32, label: &str) -> Vec<Plugin> {
    let amulet_id = base + 1;
    let self_unequip_amulet = base + 2;
    let unequip_script_id = base + 3;
    let weapon_id = base + 4;
    let book_id = base + 5;
    let scroll_id = base + 6;
    let ench_id = base + 7;
    let potion_id = base + 8;
    let poison_id = base + 9;
    let misc_id = base + 10;
    let npc_base = base + 11;
    let npc_ref = base + 12;
    let cell_id = base + 13;

    let mut bytes = header(tes4, &[]);
    bytes.extend(grup(
        tes4,
        *b"NPC_",
        0,
        &[
            rec(tes4, b"NPC_", 0, FormId::PLAYER_BASE.0, &sub(b"EDID", &cstr("SynthHero"))),
            rec(tes4, b"NPC_", 0, npc_base, &sub(b"EDID", &cstr(&format!("{label}Bystander")))),
        ]
        .concat(),
    ));

    if tes4 {
        let mut effects = Vec::new();
        for (n, sig, harmful) in [(1u32, b"REHE", false), (2u32, b"DGHE", true)] {
            let mut data = [0u8; 64];
            data[0] = u8::from(harmful);
            effects.extend(rec(
                true,
                b"MGEF",
                0,
                base + 40 + n,
                &[
                    sub(b"EDID", sig),
                    sub(b"FULL", &cstr(label)),
                    sub(b"DATA", &data),
                ]
                .concat(),
            ));
        }
        bytes.extend(grup(true, *b"MGEF", 0, &effects));

        let table = fnv_script::FunctionTable::oblivion_builtin().unwrap();
        let env = SynthCompileEnv(vec![
            ("player", FormId::PLAYER_REF.0, *b"ACHR"),
            ("SynthSelfUnequip", self_unequip_amulet, *b"CLOT"),
        ]);
        let scpt = scpt_rec(
            unequip_script_id,
            "SynthSelfUnequipScript",
            "scn SynthSelfUnequipScript\nbegin OnEquip\nplayer.UnequipItem SynthSelfUnequip\nend\n",
            &table,
            &env,
        );
        bytes.extend(grup(true, *b"SCPT", 0, &scpt));
    }

    let make_clot = |id: u32, edid: &str, script_id: Option<u32>| {
        let mut body = [
            sub(b"EDID", &cstr(edid)),
            sub(b"FULL", &cstr(&format!("{label} {edid}"))),
            sub(b"BMDT", &0x0000_0100u32.to_le_bytes()),
            sub(b"DATA", &[10i32.to_le_bytes(), 1.0f32.to_le_bytes()].concat()),
        ]
        .concat();
        if let Some(sid) = script_id {
            body.extend(sub(b"SCRI", &sid.to_le_bytes()));
        }
        rec(tes4, b"CLOT", 0, id, &body)
    };
    bytes.extend(grup(
        tes4,
        *b"CLOT",
        0,
        &[
            make_clot(amulet_id, &format!("{label}Charm"), None),
            make_clot(
                self_unequip_amulet,
                "SynthSelfUnequip",
                tes4.then_some(unequip_script_id),
            ),
        ]
        .concat(),
    ));

    let mut weap_data = Vec::with_capacity(30);
    weap_data.extend_from_slice(&0u32.to_le_bytes()); // type: 1H blade
    weap_data.extend_from_slice(&1.0f32.to_le_bytes()); // speed
    weap_data.extend_from_slice(&1.0f32.to_le_bytes()); // reach
    weap_data.extend_from_slice(&0u32.to_le_bytes()); // flags
    weap_data.extend_from_slice(&15u32.to_le_bytes()); // value
    weap_data.extend_from_slice(&100u32.to_le_bytes()); // health
    weap_data.extend_from_slice(&2.0f32.to_le_bytes()); // weight
    weap_data.extend_from_slice(&6u16.to_le_bytes()); // damage
    bytes.extend(grup(
        tes4,
        *b"WEAP",
        0,
        &rec(
            tes4,
            b"WEAP",
            0,
            weapon_id,
            &[
                sub(b"EDID", &cstr(&format!("{label}Blade"))),
                sub(b"FULL", &cstr(&format!("{label} Blade"))),
                sub(b"DATA", &weap_data),
            ]
            .concat(),
        ),
    ));

    let book_data = [0u8; 10];
    bytes.extend(grup(
        tes4,
        *b"BOOK",
        0,
        &[
            rec(
                tes4,
                b"BOOK",
                0,
                book_id,
                &[
                    sub(b"EDID", &cstr(&format!("{label}Tome"))),
                    sub(b"FULL", &cstr(&format!("{label} Tome"))),
                    sub(b"DESC", &cstr("Synthetic tome text.")),
                    sub(b"DATA", &book_data),
                ]
                .concat(),
            ),
            rec(
                tes4,
                b"BOOK",
                0,
                scroll_id,
                &[
                    sub(b"EDID", &cstr(&format!("{label}Scroll"))),
                    sub(b"FULL", &cstr(&format!("{label} Scroll"))),
                    sub(b"ENAM", &ench_id.to_le_bytes()),
                    sub(b"DATA", &book_data),
                ]
                .concat(),
            ),
        ]
        .concat(),
    ));

    let make_alch = |id: u32, edid: &str, sig: &[u8; 4]| {
        let mut ef = [0u8; 24];
        ef[..4].copy_from_slice(sig);
        ef[4..8].copy_from_slice(&6u32.to_le_bytes());
        ef[12..16].copy_from_slice(&8u32.to_le_bytes());
        let body = [
            sub(b"EDID", &cstr(edid)),
            sub(b"FULL", &cstr(&format!("{label} {edid}"))),
            sub(b"DATA", &1.0f32.to_le_bytes()),
            sub(b"ENIT", &[0u8; 8]),
            sub(b"EFID", sig),
            sub(b"EFIT", &ef),
        ]
        .concat();
        rec(tes4, b"ALCH", 0, id, &body)
    };
    bytes.extend(grup(
        tes4,
        *b"ALCH",
        0,
        &[
            make_alch(potion_id, &format!("{label}Elixir"), b"REHE"),
            make_alch(poison_id, &format!("{label}Venom"), b"DGHE"),
        ]
        .concat(),
    ));

    bytes.extend(grup(
        tes4,
        *b"MISC",
        0,
        &rec(
            tes4,
            b"MISC",
            0,
            misc_id,
            &[
                sub(b"EDID", &cstr(&format!("{label}Pebble"))),
                sub(b"FULL", &cstr(&format!("{label} Pebble"))),
            ]
            .concat(),
        ),
    ));

    let npc_placed = rec(
        tes4,
        b"ACHR",
        0x0000_0400,
        npc_ref,
        &[sub(b"NAME", &npc_base.to_le_bytes()), sub(b"DATA", &pose([0.0, 0.0, 0.0]))].concat(),
    );
    bytes.extend(cell_with_refs(tes4, cell_id, &format!("{label}Room"), &npc_placed));

    vec![Plugin::parse(&bytes, "SynthUseItem.esm".into()).unwrap()]
}

#[test]
fn t20_20c3_live_tes4_use_item_dispatches_by_item_kind_and_negative_controls() {
    nvf_assets::data::set_oblivion_game(true);

    // 1. Routing predicate matrix (`is_tes4_live_use_item` + `menu_input_for_policy`).
    let bare_obs = Action::UseItem {
        actor: None,
        item: "0x000A7001".into(),
        read: UseItemRead::Observations(Vec::new()),
        label: None,
        stopwatch: false,
    };
    let bare_false = Action::UseItem {
        actor: Some("player".into()),
        item: "0x000A7001".into(),
        read: UseItemRead::Book(false),
        label: None,
        stopwatch: false,
    };
    let explicit_book = Action::UseItem {
        actor: Some("player".into()),
        item: "0x000A7005".into(),
        read: UseItemRead::Book(true),
        label: None,
        stopwatch: false,
    };
    let with_obs = Action::UseItem {
        actor: None,
        item: "0x000A7008".into(),
        read: UseItemRead::Observations(vec![UseRead {
            av: Some("Health".into()),
            item: None,
        }]),
        label: Some("check".into()),
        stopwatch: false,
    };
    let with_stopwatch = Action::UseItem {
        actor: None,
        item: "0x000A7008".into(),
        read: UseItemRead::Observations(Vec::new()),
        label: None,
        stopwatch: true,
    };

    for bare in [&bare_obs, &bare_false] {
        assert!(MenuProgress::is_tes4_live_use_item(bare, true));
        assert!(!MenuProgress::is_tes4_live_use_item(bare, false));
        assert!(menu_input_for_policy(bare, true, true));
        assert!(!menu_input_for_policy(bare, true, false));
        assert!(!menu_input_for_policy(bare, false, true));
    }
    assert!(MenuProgress::is_tes4_live_use_item(&explicit_book, false));
    assert!(menu_input_for_policy(&explicit_book, true, false));
    assert!(!menu_input_for_policy(&explicit_book, false, true));
    assert!(!MenuProgress::is_tes4_live_use_item(&with_obs, true));
    assert!(!menu_input_for_policy(&with_obs, true, true));
    assert!(!MenuProgress::is_tes4_live_use_item(&with_stopwatch, true));
    assert!(!menu_input_for_policy(&with_stopwatch, true, true));

    // 2. Live execution across remapped FormIDs & localized labels.
    for (base, label) in [(0x000A_7000u32, "En"), (0x000B_8000u32, "Fr")] {
        let amulet = FormId(base + 1);
        let self_unequip = FormId(base + 2);
        let weapon = FormId(base + 4);
        let book = FormId(base + 5);
        let scroll = FormId(base + 6);
        let potion = FormId(base + 8);
        let poison = FormId(base + 9);
        let misc = FormId(base + 10);
        let npc_ref = FormId(base + 12);

        let plugins = build_use_item_plugins(true, base, label);
        let lo = LoadOrder::new(&plugins).unwrap();
        let mut script = ScriptState::over_plugins(&plugins);
        let (forms, refs) = {
            let g = &mut script.rt.as_mut().unwrap().game;
            g.new_game();
            if let Some(ch) = g.player.oblivion.as_mut() {
                ch.max_health = 100.0;
                ch.health = 40.0;
            }
            (g.world.forms, g.world.placed)
        };
        let mut sim_world = fnv_sim::World::new(forms, refs, Default::default());
        for id in [amulet, self_unequip, weapon, book, scroll, potion, poison, misc] {
            sim_world.add_item(FormId::PLAYER_REF, id, 1).unwrap();
        }

        let mut app = App::new();
        app.insert_resource(script)
            .insert_resource(SimState {
                forms,
                refs,
                world: sim_world,
            })
            .init_resource::<ControlLocks>()
            .init_resource::<ActiveMenu>()
            .init_resource::<WaitMenu>()
            .insert_resource(State::new(PlayState::Playing))
            .add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin))
            .add_message::<nvf_play::combat::ActorHit>()
            .add_plugins(OblivionMagicPlugin);
        app.world_mut()
            .resource_mut::<OblivionMagicRuntime>()
            .ensure_loaded(&lo);

        let use_op = |id: FormId, actor: Option<&str>| Action::UseItem {
            actor: actor.map(str::to_owned),
            item: format!("0x{:08X}", id.0),
            read: UseItemRead::Observations(Vec::new()),
            label: None,
            stopwatch: false,
        };

        // 2a. CLOT (`ItemKind::Armor`): equips live and stays equipped.
        let mut prog = MenuProgress::Ready;
        assert_eq!(
            drive_menu(app.world_mut(), &use_op(amulet, None), &mut prog),
            Some(Ok(()))
        );
        assert!(app
            .world()
            .resource::<SimState>()
            .world
            .inspect_inventory(FormId::PLAYER_REF)
            .unwrap()
            .is_equipped(amulet));

        // 2b. CLOT with `OnEquip` script that immediately unequips itself:
        // `Action::UseItem` succeeds (running the OnEquip script cleanly), whereas
        // `Action::EquipItem` preserves its strict remains-equipped contract!
        assert_eq!(
            drive_menu(
                app.world_mut(),
                &use_op(self_unequip, Some("player")),
                &mut prog,
            ),
            Some(Ok(()))
        );
        assert!(!app
            .world()
            .resource::<SimState>()
            .world
            .inspect_inventory(FormId::PLAYER_REF)
            .unwrap()
            .is_equipped(self_unequip));
        let equip_err = drive_menu(
            app.world_mut(),
            &Action::EquipItem {
                item: format!("0x{:08X}", self_unequip.0),
            },
            &mut prog,
        );
        assert!(
            matches!(equip_err, Some(Err(ref msg)) if msg.contains("remain equipped")),
            "EquipItem must keep remains-equipped check, got {equip_err:?}"
        );

        // 2c. WEAP (`ItemKind::Weapon`): equips cleanly.
        assert_eq!(
            drive_menu(app.world_mut(), &use_op(weapon, Some("playerref")), &mut prog),
            Some(Ok(()))
        );
        assert!(app
            .world()
            .resource::<SimState>()
            .world
            .inspect_inventory(FormId::PLAYER_REF)
            .unwrap()
            .is_equipped(weapon));

        // 2d. ALCH (`ItemKind::Aid`): queues real potion drink and completes on receipt!
        let drink_op = use_op(potion, None);
        assert!(drive_menu(app.world_mut(), &drink_op, &mut prog).is_none());
        assert!(prog.is_drinking());
        app.update();
        assert_eq!(
            drive_menu(app.world_mut(), &drink_op, &mut prog),
            Some(Ok(()))
        );
        assert!(matches!(prog.drink_result(), Some(Ok(1))));
        prog = MenuProgress::Ready;
        assert_eq!(
            app.world_mut()
                .resource_mut::<SimState>()
                .world
                .item_count(FormId::PLAYER_REF, potion)
                .unwrap(),
            0
        );

        // 2e. BOOK (`ItemKind::Book`, non-enchanted): reads via `read_inventory_book`
        // and opens `BookMenu`.
        assert_eq!(
            drive_menu(app.world_mut(), &use_op(book, None), &mut prog),
            Some(Ok(()))
        );
        assert_eq!(
            app.world()
                .resource::<ScriptState>()
                .rt
                .as_ref()
                .unwrap()
                .game
                .menu,
            Some(menus::BOOK)
        );

        // Close BookMenu back to active play before checking negative controls.
        app.world_mut().resource_scope(|w, mut sc: Mut<ScriptState>| {
            let mut sim = w.resource_mut::<SimState>();
            let rt = sc.rt.as_mut().unwrap();
            with_world(rt, &mut sim, |rt| {
                rt.player_action(|g| {
                    let _ = g.close_menu();
                });
            });
        });

        // 3. Negative controls:
        //    - Enchanted scroll refuses (`cast_scroll` required).
        assert!(matches!(
            drive_menu(app.world_mut(), &use_op(scroll, None), &mut prog),
            Some(Err(ref msg)) if msg.contains("cast_scroll")
        ));
        //    - Poison (`ALCH` with only harmful effect) refuses.
        assert!(matches!(
            drive_menu(app.world_mut(), &use_op(poison, None), &mut prog),
            Some(Err(ref msg)) if msg.contains("drinkable")
        ));
        //    - Non-usable `MISC` refuses honestly.
        assert!(matches!(
            drive_menu(app.world_mut(), &use_op(misc, None), &mut prog),
            Some(Err(ref msg)) if msg.contains("not a usable")
        ));
        //    - Non-player actor refuses.
        assert!(matches!(
            drive_menu(
                app.world_mut(),
                &use_op(amulet, Some(&format!("0x{:08X}", npc_ref.0))),
                &mut prog,
            ),
            Some(Err(ref msg)) if msg.contains("only supports the player")
        ));
        //    - Uncarried item refuses (`potion` was consumed above, count == 0).
        assert!(matches!(
            drive_menu(app.world_mut(), &use_op(potion, None), &mut prog),
            Some(Err(ref msg)) if msg.contains("not carried")
        ));
        //    - Open `PlayState::Menu` refuses.
        app.world_mut().insert_resource(State::new(PlayState::Menu));
        assert!(matches!(
            drive_menu(app.world_mut(), &use_op(amulet, None), &mut prog),
            Some(Err(ref msg)) if msg.contains("active play")
        ));
    }

    // 4. Non-Oblivion (FNV) sibling control: `drive_menu` refuses non-Oblivion game.
    let fnv_plugins = build_use_item_plugins(false, 0x000A_9000, "Sibling");
    let mut fnv_script = ScriptState::over_plugins(&fnv_plugins);
    let (forms, refs) = {
        let g = &mut fnv_script.rt.as_mut().unwrap().game;
        g.new_game();
        (g.world.forms, g.world.placed)
    };
    let mut fnv_sim = fnv_sim::World::new(forms, refs, Default::default());
    fnv_sim
        .add_item(FormId::PLAYER_REF, FormId(0x000A_9001), 1)
        .unwrap();
    let mut fnv_app = App::new();
    fnv_app
        .insert_resource(fnv_script)
        .insert_resource(SimState {
            forms,
            refs,
            world: fnv_sim,
        })
        .init_resource::<ControlLocks>()
        .init_resource::<ActiveMenu>()
        .init_resource::<WaitMenu>()
        .insert_resource(State::new(PlayState::Playing));
    let mut prog = MenuProgress::Ready;
    assert!(matches!(
        drive_menu(
            fnv_app.world_mut(),
            &Action::UseItem {
                actor: None,
                item: "0x000A9001".into(),
                read: UseItemRead::Observations(Vec::new()),
                label: None,
                stopwatch: false,
            },
            &mut prog,
        ),
        Some(Err(_))
    ));
}
