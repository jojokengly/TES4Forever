//! Synthetic Wave 4 Ticket T16 regression tests and negative controls covering:
//! - Cluster 16A: `DoorSearch::actor_blocked_view_step` lateral sidestep around a live
//!   bystander blocking a door, `rev2::MovementSupervisor::plan_live` unspawned logical
//!   actor occupancy skip, `Objective::resolve_for` cross-space `Reason::Aim` refusal,
//!   and non-TES4 sibling isolation.
//! - Cluster 16B: `rev2::MovementSupervisor::plan_live` submerged interior load door in
//!   safe water vs hazardous/damaging `WATR` negative control.
//! - Cluster 16C: `OblivionCombatState::start_player_melee` + `confirm_melee_hit` single
//!   fatigue drain, pre-swing fatigue damage, Right/Left swing alternation, serde skip,
//!   `pilot_melee_trigger` cooldown-synchronized cadence, and `melee_intercept_retarget`.

use crate::oblivion_combat::{
    melee_intercept_retarget, oblivion_melee_swing_duration, EquippedOblivionWeapon,
    OblivionCombatState,
};
use fnv_combat::oblivion::AnimPerspective;
use crate::pilot::{
    regional::Regional,
    rev2::{
        live_landing, resolved_dead_ragdoll_pos, Boundary, Decision, Objective, Proposal, Reason,
    },
    DoorSearch, InterventionKind, MovementSupervisor, PilotNavigationPolicy, RouteFailure,
};
use fnv_collide::{
    ragdoll::{Ragdoll, RagdollBody},
    CollisionObject, Iso, Motion, Shape,
};
use fnv_combat::melee::PowerDir;
use fnv_combat::oblivion::{
    resolve_melee_attack, MeleeAttackInput, OblivionWeaponKind, OblivionWeaponMaterial,
};
use fnv_nav::{graph::DoorEdge, NavGraph, PathGrids, PathParams, Place, Space};
use fnv_sim::FormId;
use nvf_play::{
    phys::{
        cells::{PhysCell, Space as Loaded},
        PhysState,
    },
    script::{with_world, ScriptState},
    sim::SimState,
};
use std::sync::Arc;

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

fn pose(pos: [f32; 3]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24);
    for v in pos {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[0u8; 12]);
    out
}

fn rec(tes4: bool, sig: &[u8; 4], flags: u32, id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + body.len());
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

fn grup(tes4: bool, label: [u8; 4], ty: u32, body: &[u8]) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((body.len() + hdr) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn header(tes4: bool) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    let body = sub(b"HEDR", &hedr);
    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&body);
    out
}

fn door_ref(tes4: bool, id: u32, base: u32, pos: [f32; 3], xtel: Option<(u32, [f32; 3])>) -> Vec<u8> {
    let mut body = sub(b"NAME", &base.to_le_bytes());
    if let Some((peer, at)) = xtel {
        body.extend(sub(b"XTEL", &[peer.to_le_bytes().to_vec(), pose(at)].concat()));
    }
    body.extend(sub(b"DATA", &pose(pos)));
    rec(tes4, b"REFR", 0x0000_0400, id, &body)
}

fn achr(tes4: bool, id: u32, edid: &str, base: u32, pos: [f32; 3]) -> Vec<u8> {
    let body = [
        sub(b"EDID", &cstr(edid)),
        sub(b"NAME", &base.to_le_bytes()),
        sub(b"DATA", &pose(pos)),
    ]
    .concat();
    rec(tes4, b"ACHR", 0x0000_0400, id, &body)
}

fn temp_log(tag: &str) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("nvf-t16-{tag}-{}-{n}.jsonl", std::process::id()))
}

fn assisted_rev2() -> MovementSupervisor {
    let mut sup = MovementSupervisor::new(
        Some(PilotNavigationPolicy::Assisted),
        Default::default(),
        Some(temp_log("rev2")),
    );
    sup.enable_rev2(true);
    sup
}

fn interior_phys(cell: u32, player_feet: [f32; 3]) -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
        Default::default(),
    ));
    phys.reset(Loaded::Interior(cell));
    phys.cells.insert(PhysCell::Interior(cell), Default::default());
    phys.world
        .add_static_box(cell + 900, [player_feet[0], player_feet[1], -10.], [900., 900., 10.]);
    let mut ch = phys.world.add_character(0, Default::default(), player_feet);
    ch.grounded = true;
    phys.player = Some(ch);
    phys.world.update_queries();
    phys
}

#[test]
fn t16_actor_blocked_view_step_sidesteps_bystander_and_refuses_wall_or_boxed_actor() {
    for base in [0x0009_1600u32, 0x000A_2600u32] {
        let cell = base + 1;
        let door_id = FormId(base + 2);
        let guard_id = base + 3;
        let here = Place {
            space: Space::Interior(cell),
            pos: [490., 48., 1.],
        };
        let eye = [490., 48., 113.];

        let mut phys = interior_phys(cell, here.pos);
        phys.world.set_standalone_hit_volumes(true);
        // Door collider at x=617 (within 150u reach from x=490), width 72u along Y.
        phys.world
            .add_static_box(door_id.0, [617., 48., 64.], [8., 36., 64.]);
        // Live bystander directly between player and door at x=552, y=48 (radius 24u).
        phys.world.set_actor_volume(
            guard_id,
            fnv_phys::HitVolume {
                feet: [552., 48., 1.],
                radius: 24.,
                height: 128.,
                dead: false,
            },
        );
        let _guard_cap = phys
            .world
            .add_character(guard_id, Default::default(), [552., 48., 1.]);
        phys.world.update_queries();

        let grid = PathGrids::default();
        let is_interactive = |id: u32| id == door_id.0 || id == guard_id;
        assert!(
            !crate::pilot::has_surface(&mut phys, door_id, eye, None),
            "base={base:#x}: initial eye line must be blocked by the bystander"
        );

        // Positive control: lateral sidestep finds a walkable, unobstructed view past the bystander.
        let step = DoorSearch::actor_blocked_view_step(
            &mut phys,
            &grid,
            here,
            door_id,
            eye,
            None,
            true,
            is_interactive,
        )
        .expect("should propose lateral sidestep around bystander blocking door");
        assert!(
            (step[1] - here.pos[1]).abs() >= 16.,
            "base={base:#x}: sidestep must move laterally, got {step:?}"
        );
        assert!(
            (step[0] - 552.).hypot(step[1] - 48.) >= 40.,
            "base={base:#x}: sidestep must clear bystander capsule, got {step:?}"
        );
        let shifted_eye = [
            eye[0] + (step[0] - here.pos[0]),
            eye[1] + (step[1] - here.pos[1]),
            eye[2] + (step[2] - here.pos[2]),
        ];
        assert!(crate::pilot::has_surface(&mut phys, door_id, shifted_eye, None));

        // Negative control 1: airborne or swimming player refuses.
        phys.player.as_mut().unwrap().grounded = false;
        assert!(DoorSearch::actor_blocked_view_step(
            &mut phys,
            &grid,
            here,
            door_id,
            eye,
            None,
            true,
            is_interactive,
        )
        .is_none());
        phys.player.as_mut().unwrap().grounded = true;
        phys.player.as_mut().unwrap().swimming = true;
        assert!(DoorSearch::actor_blocked_view_step(
            &mut phys,
            &grid,
            here,
            door_id,
            eye,
            None,
            true,
            is_interactive,
        )
        .is_none());
        phys.player.as_mut().unwrap().swimming = false;

        // Negative control 2: wide solid wall occluding the doorway from every lateral angle refuses.
        phys.world
            .add_static_box(base + 10, [580., 48., 64.], [6., 400., 80.]);
        phys.world.update_queries();
        assert!(DoorSearch::actor_blocked_view_step(
            &mut phys,
            &grid,
            here,
            door_id,
            eye,
            None,
            true,
            is_interactive,
        )
        .is_none());
    }
}

#[test]
fn t16_rev2_plan_live_occupied_actor_cross_space_aim_and_submerged_water_controls() {
    for (base, label) in [(0x0009_1700u32, "Porte"), (0x000A_2700u32, "Tuer")] {
        let room_a = base + 1;
        let room_b = base + 2;
        let door_base = base + 3;
        let npc_base = base + 4;
        let water_safe_id = base + 5;
        let water_toxic_id = base + 6;
        let door_a = base + 10;
        let door_b = base + 11;
        let target_npc = base + 12;
        let bystander_npc = base + 13;

        let build_plugin = |tes4: bool, toxic_water: bool| {
            let mut bytes = header(tes4);
            if tes4 {
                let water_rec = if toxic_water {
                    rec(
                        tes4,
                        b"WATR",
                        0,
                        water_toxic_id,
                        &[
                            sub(b"EDID", &cstr("SynAcidWater")),
                            sub(b"FNAM", &[1]),
                            sub(b"DATA", &10u16.to_le_bytes()),
                        ]
                        .concat(),
                    )
                } else {
                    rec(
                        tes4,
                        b"WATR",
                        0,
                        water_safe_id,
                        &[
                            sub(b"EDID", &cstr("SynClearWater")),
                            sub(b"FNAM", &[0]),
                            sub(b"DATA", &0u16.to_le_bytes()),
                        ]
                        .concat(),
                    )
                };
                bytes.extend(grup(tes4, *b"WATR", 0, &water_rec));
            }
            bytes.extend(grup(
                tes4,
                *b"DOOR",
                0,
                &rec(
                    tes4,
                    b"DOOR",
                    0,
                    door_base,
                    &[sub(b"EDID", &cstr(label)), sub(b"FULL", &cstr(label))].concat(),
                ),
            ));
            let npcs = [
                rec(tes4, b"NPC_", 0, FormId::PLAYER_BASE.0, &sub(b"EDID", &cstr("SynHero"))),
                rec(
                    tes4,
                    b"NPC_",
                    0,
                    npc_base,
                    &[sub(b"EDID", &cstr("SynSpeaker")), sub(b"FULL", &cstr(label))].concat(),
                ),
            ]
            .concat();
            bytes.extend(grup(tes4, *b"NPC_", 0, &npcs));

            let room_a_refs = [
                achr(tes4, FormId::PLAYER_REF.0, "SynPlayer", FormId::PLAYER_BASE.0, [200., 200., 1.]),
                door_ref(tes4, door_a, door_base, [500., 200., 60.], Some((door_b, [200., 200., 1.]))),
                achr(tes4, target_npc, "SynTargetNpc", npc_base, [400., 400., 1.]),
                achr(tes4, bystander_npc, "SynBystanderNpc", npc_base, [344., 400., 1.]),
            ]
            .concat();
            let room_b_refs =
                door_ref(tes4, door_b, door_base, [100., 200., 60.], Some((door_a, [428., 200., 1.])));

            let cell_a_body = if tes4 {
                let water_chosen = if toxic_water { water_toxic_id } else { water_safe_id };
                [
                    sub(b"DATA", &[0x23]),
                    sub(b"XCLW", &200.0f32.to_le_bytes()),
                    sub(b"XCWT", &water_chosen.to_le_bytes()),
                ]
                .concat()
            } else {
                sub(b"DATA", &[1])
            };
            let cells = [
                rec(tes4, b"CELL", 0, room_a, &cell_a_body),
                grup(
                    tes4,
                    room_a.to_le_bytes(),
                    6,
                    &grup(tes4, room_a.to_le_bytes(), 8, &room_a_refs),
                ),
                rec(tes4, b"CELL", 0, room_b, &sub(b"DATA", &[1])),
                grup(
                    tes4,
                    room_b.to_le_bytes(),
                    6,
                    &grup(tes4, room_b.to_le_bytes(), 8, &room_b_refs),
                ),
            ]
            .concat();
            bytes.extend(grup(tes4, *b"CELL", 0, &cells));
            fnv_esm::Plugin::parse(&bytes, "T16Synth.esm".into()).unwrap()
        };

        // 1. Live `plan_live` with unspawned target NPC + bystander at r=56 avoids `occupied actor stance`.
        let files: &'static [fnv_esm::Plugin] =
            Box::leak(vec![build_plugin(true, false)].into_boxed_slice());
        let mut script = ScriptState::over_plugins(files);
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
        let schema = Box::leak(Box::new(
            fnv_esm::Schema::load_dir(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../schemas/oblivion"
            ))
            .unwrap(),
        ));
        let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        let (mut sim, mut phys) = {
            let g = &mut script.rt.as_mut().unwrap().game;
            g.set_loaded([FormId(room_a)].into_iter().collect());
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(room_a));
            let (forms, placed) = (g.world.forms, g.world.placed);
            let world = std::mem::replace(
                &mut g.world,
                fnv_sim::World::new(forms, placed, Default::default()),
            );
            (
                SimState {
                    forms,
                    refs: placed,
                    world,
                },
                interior_phys(room_a, [200., 200., 1.]),
            )
        };
        let here = Place {
            space: Space::Interior(room_a),
            pos: [200., 200., 1.],
        };
        let grid = PathGrids::default();
        let mut sup = assisted_rev2();
        sup.rev2_frame(0.1, 0.1, true);
        let obj = Objective {
            here,
            goal: here,
            target: Some(FormId(target_npc)),
            trigger: None,
            grid: Some(&grid),
            graph: None,
            follower: None,
            queued: None,
            refused: &[],
        };
        let decision = sup
            .plan_live(
                0,
                0,
                Reason::Hard,
                "unspawned_actor_live",
                &obj,
                script.rt.as_mut().unwrap(),
                &mut sim,
                index,
                &mut phys,
            )
            .expect("plan_live must skip occupied ring stances instead of failing occupied actor stance");
        let Decision::Place(p) = decision else {
            panic!("base={base:#x}: expected Place, got {decision:?}");
        };
        let min_clear = nvf_play::player::safe::params(&phys).radius * 2.;
        assert!((p.at.pos[0] - 400.).hypot(p.at.pos[1] - 400.) >= min_clear);
        assert!((p.at.pos[0] - 344.).hypot(p.at.pos[1] - 400.) >= min_clear);

        // 2. Cross-space `Reason::Aim` refuses when target NPC moves to Room B instead of swapping to door.
        sim.world.get(FormId(target_npc)).unwrap().cell = Some(FormId(room_b));
        sim.world.get(FormId(target_npc)).unwrap().pos = [220., 200., 1.];
        let aim_err = sup.plan_live(
            1,
            0,
            Reason::Aim,
            "fresh_pick_miss",
            &obj,
            script.rt.as_mut().unwrap(),
            &mut sim,
            index,
            &mut phys,
        );
        assert!(
            aim_err
                .as_ref()
                .is_err_and(|e| e.contains("target left current space")),
            "expected cross-space Aim refusal, got {aim_err:?}"
        );

        // 3. Submerged interior load door: safe water succeeds, damaging/toxic WATR refuses!
        phys.world
            .add_static_box(door_a, [500., 200., 60.], [6., 40., 60.]);
        phys.world
            .set_water(fnv_phys::WaterArea::Interior, Some(200.));
        phys.world.update_queries();
        let door_obj = Objective {
            here,
            goal: here,
            target: Some(FormId(door_a)),
            trigger: None,
            grid: Some(&grid),
            graph: None,
            follower: None,
            queued: None,
            refused: &[],
        };
        let safe_sub = sup
            .plan_live(
                2,
                0,
                Reason::Hard,
                "submerged_safe",
                &door_obj,
                script.rt.as_mut().unwrap(),
                &mut sim,
                index,
                &mut phys,
            )
            .expect("safe water submerged interior load door should resolve");
        assert!(matches!(safe_sub, Decision::Place(_)), "{safe_sub:?}");

        // Negative control: hazardous/damaging WATR record must fail closed!
        let toxic_files: &'static [fnv_esm::Plugin] =
            Box::leak(vec![build_plugin(true, true)].into_boxed_slice());
        let mut toxic_script = ScriptState::over_plugins(toxic_files);
        let toxic_lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(toxic_files).unwrap()));
        let toxic_index = Box::leak(Box::new(fnv_world::WorldIndex::build(toxic_lo, schema)));
        let mut toxic_sim = {
            let g = &mut toxic_script.rt.as_mut().unwrap().game;
            g.set_loaded([FormId(room_a)].into_iter().collect());
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(room_a));
            let (forms, placed) = (g.world.forms, g.world.placed);
            let world = std::mem::replace(
                &mut g.world,
                fnv_sim::World::new(forms, placed, Default::default()),
            );
            SimState {
                forms,
                refs: placed,
                world,
            }
        };
        let mut toxic_sup = assisted_rev2();
        toxic_sup.rev2_frame(0.1, 0.1, true);
        let toxic_res = toxic_sup
            .plan_live(
                2,
                0,
                Reason::Hard,
                "submerged_toxic",
                &door_obj,
                toxic_script.rt.as_mut().unwrap(),
                &mut toxic_sim,
                toxic_index,
                &mut phys,
            )
            .expect("toxic water returns Decision::Refuse rather than transport error");
        assert!(
            matches!(toxic_res, Decision::Refuse(ref s) if s.contains("water=")),
            "damaging water must refuse submerged door: {toxic_res:?}"
        );

        // 4. Non-TES4 sibling isolation control: plan_live stays no-op Decision::Walk.
        let fnv_files: &'static [fnv_esm::Plugin] =
            Box::leak(vec![build_plugin(false, false)].into_boxed_slice());
        let mut fnv_script = ScriptState::over_plugins(fnv_files);
        let mut fnv_sim = {
            let g = &mut fnv_script.rt.as_mut().unwrap().game;
            let (forms, placed) = (g.world.forms, g.world.placed);
            let world = std::mem::replace(
                &mut g.world,
                fnv_sim::World::new(forms, placed, Default::default()),
            );
            SimState {
                forms,
                refs: placed,
                world,
            }
        };
        let mut fnv_sup = assisted_rev2();
        fnv_sup.rev2_frame(0.1, 0.1, true);
        let sibling = fnv_sup
            .plan_live(
                0,
                0,
                Reason::Hard,
                "sibling",
                &door_obj,
                fnv_script.rt.as_mut().unwrap(),
                &mut fnv_sim,
                index,
                &mut phys,
            )
            .unwrap();
        assert!(matches!(sibling, Decision::Walk), "{sibling:?}");
    }
}

#[test]
fn t16_combat_single_fatigue_drain_pre_swing_damage_and_alternation() {
    for weapon_id in [FormId(0x0009_1601), FormId(0x000A_2601)] {
        let mut st = OblivionCombatState::default();
        st.strength = 40;
        st.luck = 50;
        st.skills.blade = 25;
        st.fatigue = 160.0;
        st.max_fatigue = 160.0;
        st.equip_weapon(EquippedOblivionWeapon {
            form_id: weapon_id,
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 10.0,
            weapon_weight: 20.0,
            condition: 1.0,
            max_health: 140,
            enchanted: false,
            unbreakable: false,
            poison: None,
        });

        let expected_full = resolve_melee_attack(&MeleeAttackInput {
            weapon_kind: OblivionWeaponKind::Blade1H,
            base_damage: 10.0,
            weapon_weight: 20.0,
            skill: 25,
            sneak_skill: st.skills.sneak,
            luck: 50,
            strength: 40,
            condition: 1.0,
            current_fatigue: 160.0,
            max_fatigue: 160.0,
            power: None,
            sneak: false,
            target_ethereal: false,
            weapon_bypasses_ethereal: false,
            poisoned: false,
            target_recoiling: false,
            perk_roll: 1.0,
        });

        // Swing 1 (Right): single 9.0 fatigue drain, damage uses pre-swing 160.0 fatigue.
        let s1 = st.start_player_melee(AnimPerspective::FirstPerson, false, None);
        assert!(s1.clip_path.ends_with("onehandattackright.kf"), "{}", s1.clip_path);
        assert!((s1.fatigue_cost - 9.0).abs() < 1e-4);
        assert!((st.fatigue - 151.0).abs() < 1e-4);
        assert_eq!(st.swing_variant, 1);

        let h1 = st.confirm_melee_hit(AnimPerspective::FirstPerson, false, None, true, false, 1.0);
        assert!(
            (st.fatigue - 151.0).abs() < 1e-4,
            "confirm_melee_hit must not double-drain fatigue: got {}",
            st.fatigue
        );
        assert_eq!(st.swing_variant, 1, "confirm_melee_hit must not double-increment swing_variant");
        assert!(
            (h1.health_damage - expected_full.health_damage).abs() < 1e-4,
            "damage must use pre-swing fatigue: got {} vs {}",
            h1.health_damage,
            expected_full.health_damage
        );
        assert_eq!(h1.clip_path, s1.clip_path);

        // Swing 2 (Left): properly alternates to Left clip and drains 9.0 once (151 -> 142).
        let s2 = st.start_player_melee(AnimPerspective::FirstPerson, false, None);
        assert!(s2.clip_path.ends_with("onehandattackleft.kf"), "{}", s2.clip_path);
        let h2 = st.confirm_melee_hit(AnimPerspective::FirstPerson, false, None, true, false, 1.0);
        assert!((st.fatigue - 142.0).abs() < 1e-4, "got {}", st.fatigue);
        assert_eq!(st.swing_variant, 2);
        assert_eq!(h2.clip_path, s2.clip_path);

        // Power attack: drains 45.0 ONCE (142 -> 97), not 90.0 (142 -> 52), and evaluates at 142.
        let sp = st.start_player_melee(
            AnimPerspective::FirstPerson,
            false,
            Some(PowerDir::Forward),
        );
        assert!((sp.fatigue_cost - 45.0).abs() < 1e-4);
        assert!((st.fatigue - 97.0).abs() < 1e-4);
        let hp = st.confirm_melee_hit(
            AnimPerspective::FirstPerson,
            false,
            Some(PowerDir::Forward),
            true,
            false,
            1.0,
        );
        assert!((st.fatigue - 97.0).abs() < 1e-4, "got {}", st.fatigue);
        assert!(hp.health_damage > h1.health_damage * 2.0);
        assert_eq!(st.swing_variant, 3);

        // Negative control 1: Ethereal/ghost target still deals 0 damage and preserves condition.
        let cond_before = st.weapon.as_ref().unwrap().condition;
        let _sg = st.start_player_melee(AnimPerspective::FirstPerson, false, None);
        let hg = st.confirm_melee_hit(AnimPerspective::FirstPerson, false, None, true, true, 1.0);
        assert!(hg.resisted_ethereal);
        assert_eq!(hg.health_damage, 0.0);
        assert!((st.weapon.as_ref().unwrap().condition - cond_before).abs() < 1e-6);

        // Negative control 2: Broken weapon still deals 0 damage.
        st.weapon.as_mut().unwrap().condition = 0.0;
        let _sb = st.start_player_melee(AnimPerspective::FirstPerson, false, None);
        let hb = st.confirm_melee_hit(AnimPerspective::FirstPerson, false, None, true, false, 1.0);
        assert!(hb.weapon_broken);
        assert_eq!(hb.health_damage, 0.0);

        // Persistence control: transient pending snapshot is skipped across serde round-trip.
        st.weapon.as_mut().unwrap().condition = 1.0;
        let _ = st.start_player_melee(AnimPerspective::FirstPerson, false, None);
        assert!(st.pending_swing_fatigue.is_some());
        let wire = serde_json::to_vec(&st).unwrap();
        let restored: OblivionCombatState = serde_json::from_slice(&wire).unwrap();
        assert_eq!(restored.pending_swing_fatigue, None);
        assert_eq!(restored.pending_swing_variant, None);
    }
}

#[test]
fn t16_pilot_melee_trigger_cooldown_cadence_and_hostile_retarget_controls() {
    let simulate = |use_synced: bool| -> usize {
        let mut st = OblivionCombatState::default();
        st.weapon_speed = 1.0;
        st.equip_weapon(EquippedOblivionWeapon {
            form_id: FormId(0x0009_1610),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 10.0,
            weapon_weight: 20.0,
            condition: 1.0,
            max_health: 140,
            enchanted: false,
            unbreakable: false,
            poison: None,
        });
        let dt = 1.0f32 / 60.0;
        let mut swings = 0usize;
        for frame in 0..(75 * 60) {
            let elapsed = f64::from(frame) / 60.0;
            if st.attack_cooldown_secs > 0.0 {
                st.attack_cooldown_secs = (st.attack_cooldown_secs - dt).max(0.0);
            }
            let trigger = if use_synced {
                st.pilot_melee_trigger()
            } else {
                (elapsed * 6.0) as i64 % 2 == 0
            };
            if st.attack_cooldown_secs > 0.0 {
                st.attack_hold_secs = None;
                continue;
            }
            if trigger {
                *st.attack_hold_secs.get_or_insert(0.0) += dt;
            } else if let Some(_held) = st.attack_hold_secs.take() {
                st.attack_cooldown_secs =
                    oblivion_melee_swing_duration(OblivionWeaponKind::Blade1H, st.weapon_speed, false);
                swings += 1;
            }
        }
        swings
    };

    let legacy_swings = simulate(false);
    let synced_swings = simulate(true);
    assert!(
        synced_swings >= 165 && synced_swings <= 190,
        "synced cadence must obey canonical 0.40s cooldown (~173 swings/75s), got {synced_swings}"
    );
    assert!(
        synced_swings > legacy_swings + 40,
        "synced cadence ({synced_swings}) must eliminate aliasing vs legacy ({legacy_swings})"
    );

    // Negative controls on pilot_melee_trigger:
    let mut st = OblivionCombatState::default();
    assert!(st.pilot_melee_trigger(), "unarmed HandToHand when ready should trigger");
    st.attack_cooldown_secs = 0.05;
    assert!(!st.pilot_melee_trigger());
    st.attack_cooldown_secs = 0.0;
    st.attack_hold_secs = Some(0.016);
    assert!(!st.pilot_melee_trigger());
    st.attack_hold_secs = None;
    st.fatigue_collapse.step(0.0, 0.016);
    assert!(!st.pilot_melee_trigger());
    st.fatigue_collapse = Default::default();
    for ranged in [OblivionWeaponKind::Bow, OblivionWeaponKind::Staff] {
        st.equip_weapon(EquippedOblivionWeapon {
            form_id: FormId(0x0009_1611),
            kind: ranged,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 10.0,
            weapon_weight: 10.0,
            condition: 1.0,
            max_health: 100,
            enchanted: false,
            unbreakable: false,
            poison: None,
        });
        assert!(!st.pilot_melee_trigger());
    }

    // Hostile self-defense interceptor controls:
    assert!(melee_intercept_retarget(true, true, false, false));
    assert!(!melee_intercept_retarget(false, true, false, false));
    assert!(!melee_intercept_retarget(true, false, false, false));
    assert!(!melee_intercept_retarget(true, true, true, false));
    assert!(!melee_intercept_retarget(true, true, false, true));
}

fn synth_proposal(space: Space, pos: [f32; 3], target: FormId) -> Proposal {
    Proposal {
        kind: InterventionKind::ApproachRelocation,
        at: Place { space, pos },
        face: [pos[0] + 56., pos[1], pos[2]],
        reason: "t16_runtime_occupancy".into(),
        boundary: Boundary {
            at: Place { space, pos },
            target: Some(target),
            door: false,
            trigger: false,
            route_length: 120.,
            tail: None,
        },
        pending_secs: 0.,
    }
}

#[test]
fn t16_runtime_actor_occupancy_moved_in_dynamic_moved_out_and_disabled_controls() {
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../schemas/oblivion"
        ))
        .unwrap(),
    ));
    for base in [0x0009_1800u32, 0x000A_2800u32] {
        let room_a = base + 1;
        let room_b = base + 2;
        let npc_base = base + 4;
        let target_npc = base + 10;
        let moved_in_npc = base + 11;
        let moved_out_npc = base + 12;
        let disabled_npc = base + 13;
        let dead_npc = base + 14;

        let mut bytes = header(true);
        let npcs = [
            rec(true, b"NPC_", 0, FormId::PLAYER_BASE.0, &sub(b"EDID", &cstr("SynHero"))),
            rec(
                true,
                b"NPC_",
                0,
                npc_base,
                &[sub(b"EDID", &cstr("SynResident")), sub(b"FULL", &cstr("Residente"))].concat(),
            ),
        ]
        .concat();
        bytes.extend(grup(true, *b"NPC_", 0, &npcs));

        let room_a_refs = [
            achr(true, FormId::PLAYER_REF.0, "SynPlayer", FormId::PLAYER_BASE.0, [200., 200., 1.]),
            achr(true, target_npc, "SynTarget", npc_base, [400., 400., 1.]),
            achr(true, moved_out_npc, "SynMovedOut", npc_base, [344., 400., 1.]),
            achr(true, disabled_npc, "SynDisabled", npc_base, [456., 400., 1.]),
            achr(true, dead_npc, "SynDead", npc_base, [400., 344., 1.]),
        ]
        .concat();
        let room_b_refs = achr(true, moved_in_npc, "SynMovedIn", npc_base, [100., 100., 1.]);
        let cells = [
            rec(true, b"CELL", 0, room_a, &sub(b"DATA", &[1])),
            grup(
                true,
                room_a.to_le_bytes(),
                6,
                &grup(true, room_a.to_le_bytes(), 8, &room_a_refs),
            ),
            rec(true, b"CELL", 0, room_b, &sub(b"DATA", &[1])),
            grup(
                true,
                room_b.to_le_bytes(),
                6,
                &grup(true, room_b.to_le_bytes(), 8, &room_b_refs),
            ),
        ]
        .concat();
        bytes.extend(grup(true, *b"CELL", 0, &cells));

        let files: &'static [fnv_esm::Plugin] = Box::leak(
            vec![fnv_esm::Plugin::parse(&bytes, "T16Occ.esm".into()).unwrap()].into_boxed_slice(),
        );
        let mut script = ScriptState::over_plugins(files);
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
        let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        let (mut sim, mut phys) = {
            let g = &mut script.rt.as_mut().unwrap().game;
            g.set_loaded([FormId(room_a), FormId(room_b)].into_iter().collect());
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(room_a));
            let (forms, placed) = (g.world.forms, g.world.placed);
            let world = std::mem::replace(
                &mut g.world,
                fnv_sim::World::new(forms, placed, Default::default()),
            );
            (
                SimState {
                    forms,
                    refs: placed,
                    world,
                },
                interior_phys(room_a, [200., 200., 1.]),
            )
        };
        let space_a = Space::Interior(room_a);
        let here = Place {
            space: space_a,
            pos: [200., 200., 1.],
        };
        let grid = PathGrids::default();
        let min_clear = nvf_play::player::safe::params(&phys).radius * 2.;

        // Control 3 (moved-out): statically placed in room_a at [344, 400, 1], moved out to room_b.
        {
            let st = sim.world.get(FormId(moved_out_npc)).unwrap();
            st.cell = Some(FormId(room_b));
            st.pos = [344., 400., 1.];
        }
        // Control 4 (disabled): statically placed in room_a at [456, 400, 1], disabled at runtime.
        sim.world.set_enabled(FormId(disabled_npc), false).unwrap();
        // Control 5 (dead): dead corpse at [400, 344, 1] does not occupy a living actor stance.
        with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            assert!(rt.game.kill(FormId(dead_npc), None));
        });

        let moved_out_prop = synth_proposal(space_a, [344., 400., 1.], FormId(target_npc));
        let disabled_prop = synth_proposal(space_a, [456., 400., 1.], FormId(target_npc));
        let dead_prop = synth_proposal(space_a, [400., 344., 1.], FormId(target_npc));
        with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            live_landing(rt, &phys, here, &moved_out_prop)
                .expect("moved-out actor must not falsely block room_a stance");
            live_landing(rt, &phys, here, &disabled_prop)
                .expect("disabled actor must not falsely block room_a stance");
            live_landing(rt, &phys, here, &dead_prop)
                .expect("dead actor must not falsely block room_a stance");
        });

        // Control 1 (moved-in): actor placed in room_b moves into room_a at [344, 400, 1].
        {
            let st = sim.world.get(FormId(moved_in_npc)).unwrap();
            st.cell = Some(FormId(room_a));
            st.pos = [344., 400., 1.];
        }
        with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            let err = live_landing(rt, &phys, here, &moved_out_prop)
                .expect_err("moved-in actor from another cell must block occupied stance");
            assert!(err.contains("occupied actor stance"), "{err}");
        });
        let obj = Objective {
            here,
            goal: here,
            target: Some(FormId(target_npc)),
            trigger: None,
            grid: Some(&grid),
            graph: None,
            follower: None,
            queued: None,
            refused: &[],
        };
        let mut sup = assisted_rev2();
        sup.rev2_frame(0.1, 0.1, true);
        let Decision::Place(first_place) = sup
            .plan_live(
                0,
                0,
                Reason::Hard,
                "moved_in_actor",
                &obj,
                script.rt.as_mut().unwrap(),
                &mut sim,
                index,
                &mut phys,
            )
            .expect("plan_live must route around moved-in actor")
        else {
            panic!("base={base:#x}: expected Place around moved-in actor");
        };
        assert!((first_place.at.pos[0] - 400.).hypot(first_place.at.pos[1] - 400.) >= min_clear);
        assert!((first_place.at.pos[0] - 344.).hypot(first_place.at.pos[1] - 400.) >= min_clear);

        // Control 2 (dynamically created 0xFF... actor): spawns right on `first_place.at.pos`.
        let dyn_pos = first_place.at.pos;
        let dyn_npc = sim
            .world
            .place(FormId(npc_base), Some(FormId(room_a)), dyn_pos, [0.; 3], 1)
            .unwrap();
        assert!(dyn_npc.is_dynamic(), "spawned runtime actor must have dynamic 0xFF... ID");
        with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            let err = live_landing(rt, &phys, here, &first_place)
                .expect_err("dynamically created actor must block occupied stance");
            assert!(err.contains("occupied actor stance"), "{err}");
        });
        let Decision::Place(second_place) = sup
            .plan_live(
                1,
                0,
                Reason::Hard,
                "dynamic_actor",
                &obj,
                script.rt.as_mut().unwrap(),
                &mut sim,
                index,
                &mut phys,
            )
            .expect("plan_live must route around dynamically created actor")
        else {
            panic!("base={base:#x}: expected Place around dynamic actor");
        };
        assert!((second_place.at.pos[0] - 400.).hypot(second_place.at.pos[1] - 400.) >= min_clear);
        assert!((second_place.at.pos[0] - 344.).hypot(second_place.at.pos[1] - 400.) >= min_clear);
        assert!(
            (second_place.at.pos[0] - dyn_pos[0]).hypot(second_place.at.pos[1] - dyn_pos[1])
                >= min_clear,
            "base={base:#x}: landing {:?} must clear dynamic actor at {dyn_pos:?}",
            second_place.at.pos
        );
    }
}

fn drive_regional(
    planner: &mut Regional,
    grid: &PathGrids,
    nav: &NavGraph,
    from: Place,
    goal: Place,
    params: &PathParams,
) -> Result<Vec<crate::pilot::PlannedPortalStep>, RouteFailure> {
    for _ in 0..2048 {
        let res = planner.select_for(
            grid,
            nav,
            from,
            goal,
            params,
            None,
            fnv_phys::CharacterParams::default(),
            0,
            None,
        );
        if !matches!(res, Err(RouteFailure::Pending(_))) {
            return res;
        }
    }
    panic!("regional search exceeded tick bound")
}

fn connect_pair(grid: &mut PathGrids, a: Place, b: Place, door_ab: u32, door_ba: u32) {
    grid.connect(
        a,
        b,
        DoorEdge {
            door: door_ab,
            to_door: door_ba,
            arrival: b.pos,
            arrival_heading: 0.,
            to: 0,
            door_at: Some(a.pos),
        },
    );
    grid.connect(
        b,
        a,
        DoorEdge {
            door: door_ba,
            to_door: door_ab,
            arrival: a.pos,
            arrival_heading: 0.,
            to: 0,
            door_at: Some(b.pos),
        },
    );
}

#[test]
fn t16_regional_lossless_hub_pruning_reject_fallback_and_equivalence() {
    for base in [0x0009_1900u32, 0x000A_2900u32] {
        let build_topology = |dead_end_caves: u32| {
            let mut grid = PathGrids::default();
            let start = Space::Interior(base + 1);
            let city = Space::World(base + 2);
            let hub = Space::World(base + 3);
            let dest_city = Space::World(base + 4);
            let goal = Space::Interior(base + 5);
            let alley = Space::Interior(base + 6);
            let sec_mid = Space::Interior(base + 7);
            let long_a = Space::Interior(base + 8);
            let long_b = Space::Interior(base + 9);
            let long_c = Space::Interior(base + 10);
            let long_d = Space::Interior(base + 11);
            let long_e = Space::Interior(base + 12);

            let e1 = base + 101;
            let e2 = base + 102;
            let e3 = base + 103;
            let e4 = base + 104;
            let e_sec = base + 105;
            let e_long = base + 106;

            // 3 direct 4-hop exits from start -> city (strictly ordered distances: e1 < e2 < e3)
            // plus a 4th (+1-hop, 5-hop total) alley exit e4 so SHORTLIST (4) collects all 4.
            for (x, door) in [(100., e1), (250., e2), (400., e3)] {
                connect_pair(
                    &mut grid,
                    Place { space: start, pos: [x, 0., 0.] },
                    Place { space: city, pos: [x, 100., 0.] },
                    door,
                    door + 500,
                );
            }
            connect_pair(
                &mut grid,
                Place { space: start, pos: [900., 0., 0.] },
                Place { space: alley, pos: [0., 0., 0.] },
                e4,
                e4 + 500,
            );
            connect_pair(
                &mut grid,
                Place { space: alley, pos: [200., 0., 0.] },
                Place { space: city, pos: [900., 100., 0.] },
                base + 120,
                base + 620,
            );

            // 2 city gates into hub (creating 8 distinct `(first, via)` arrivals in hub;
            // gate 1 strictly dominates gate 2 in distance so ordering stays deterministic).
            connect_pair(
                &mut grid,
                Place { space: city, pos: [100., 400., 0.] },
                Place { space: hub, pos: [0., 0., 0.] },
                base + 130,
                base + 630,
            );
            connect_pair(
                &mut grid,
                Place { space: city, pos: [100., 600., 0.] },
                Place { space: hub, pos: [0., 200., 0.] },
                base + 131,
                base + 631,
            );

            // Dozens of 1-door dead-end side caves attached to hub (> 64 arcs when populated).
            for k in 0..dead_end_caves {
                let cave = Space::Interior(base + 1000 + k);
                let x = (k as f32 + 1.) * 25.;
                connect_pair(
                    &mut grid,
                    Place { space: hub, pos: [x, 50., 0.] },
                    Place { space: cave, pos: [0., 0., 0.] },
                    base + 2000 + k * 2,
                    base + 2001 + k * 2,
                );
            }

            // Hub -> dest_city -> goal (4-hop optimal route from start).
            connect_pair(
                &mut grid,
                Place { space: hub, pos: [5000., 0., 0.] },
                Place { space: dest_city, pos: [0., 0., 0.] },
                base + 140,
                base + 640,
            );
            connect_pair(
                &mut grid,
                Place { space: dest_city, pos: [100., 0., 0.] },
                Place { space: goal, pos: [0., 0., 0.] },
                base + 141,
                base + 641,
            );

            // +2-hop (6-hop total, rank (0, 0, 6)) fallback route and secondary (0, 1, 2) route.
            connect_pair(
                &mut grid,
                Place { space: start, pos: [950., 0., 0.] },
                Place { space: long_a, pos: [0., 0., 0.] },
                e_long,
                e_long + 500,
            );
            connect_pair(
                &mut grid,
                Place { space: long_a, pos: [8000., 0., 0.] },
                Place { space: long_b, pos: [0., 0., 0.] },
                base + 160,
                base + 660,
            );
            connect_pair(
                &mut grid,
                Place { space: long_b, pos: [50., 0., 0.] },
                Place { space: long_c, pos: [0., 0., 0.] },
                base + 161,
                base + 661,
            );
            connect_pair(
                &mut grid,
                Place { space: long_c, pos: [50., 0., 0.] },
                Place { space: long_d, pos: [0., 0., 0.] },
                base + 162,
                base + 662,
            );
            connect_pair(
                &mut grid,
                Place { space: long_d, pos: [50., 0., 0.] },
                Place { space: long_e, pos: [0., 0., 0.] },
                base + 163,
                base + 663,
            );
            connect_pair(
                &mut grid,
                Place { space: long_e, pos: [50., 0., 0.] },
                Place { space: goal, pos: [20., 0., 0.] },
                base + 164,
                base + 664,
            );
            connect_pair(
                &mut grid,
                Place { space: start, pos: [800., 0., 0.] },
                Place { space: sec_mid, pos: [0., 0., 0.] },
                e_sec,
                e_sec + 500,
            );
            connect_pair(
                &mut grid,
                Place { space: sec_mid, pos: [50., 0., 0.] },
                Place { space: goal, pos: [10., 0., 0.] },
                base + 150,
                base + 650,
            );

            (
                grid,
                Place { space: start, pos: [0., 0., 0.] },
                Place { space: goal, pos: [0., 0., 0.] },
                [e1, e2, e3, e4, e_long, e_sec],
            )
        };

        let (hub_grid, from, goal, [e1, e2, e3, e4, e_long, e_sec]) = build_topology(80);
        assert!(
            hub_grid.portal_topology().arcs.len() > 180,
            "topology must exceed the 64-arc hub threshold"
        );
        let (core_grid, _, _, _) = build_topology(0);
        let nav = NavGraph::default();
        let params = PathParams {
            doors: true,
            opens_doors: true,
            ..Default::default()
        };

        let run_sequence = |grid: &PathGrids| {
            let mut planner = Regional::default();
            planner.secondary = vec![e_sec];
            let mut picked = Vec::new();
            for expect_reject in [true, true, true, false] {
                let route = drive_regional(&mut planner, grid, &nav, from, goal, &params)
                    .expect("hub search must complete without SearchLimited");
                let door = route[0].door.door;
                picked.push(door);
                if expect_reject {
                    assert!(
                        planner.reject(door, grid),
                        "reject({door:#x}) must retain competing and +1-hop fallback exits"
                    );
                }
            }
            // Refuse all 4- and 5-hop exits -> must lawfully fall back to +2-hop (6-hop) clean route.
            let mut refused_primary = params.clone();
            refused_primary.refused_doors = vec![e1, e2, e3, e4];
            let long_route =
                drive_regional(&mut planner, grid, &nav, from, goal, &refused_primary)
                    .expect("+2-hop clean fallback must succeed without SearchLimited");
            picked.push(long_route[0].door.door);

            // Refuse +2-hop exit too -> must lawfully fall back to secondary route (0, 1, 2).
            let mut refused_long = refused_primary;
            refused_long.refused_doors.push(e_long);
            let sec_route = drive_regional(&mut planner, grid, &nav, from, goal, &refused_long)
                .expect("secondary fallback must succeed without SearchLimited");
            picked.push(sec_route[0].door.door);
            picked
        };

        let hub_seq = run_sequence(&hub_grid);
        let core_seq = run_sequence(&core_grid);
        assert_eq!(hub_seq, vec![e1, e2, e3, e4, e_long, e_sec]);
        assert_eq!(
            hub_seq, core_seq,
            "base={base:#x}: dead-end hub pruning must match unpruned core graph exactly"
        );
    }
}

#[test]
fn t16_regional_widening_hop_cutoff_preserves_four_hop_continuation() {
    for base in [0x0044_0000_u32, 0x0064_0000_u32] {
        let build = |dead_ends: u32| {
            let mut grid = PathGrids::default();
            let start = Space::Interior(base + 1);
            let mid_a = Space::Interior(base + 2);
            let b_mid1 = Space::Interior(base + 3);
            let b_mid2 = Space::Interior(base + 4);
            let c_mid1 = Space::Interior(base + 5);
            let c_far = Space::Interior(base + 6);
            let c_mid2 = Space::Interior(base + 7);
            let c_mid3 = Space::Interior(base + 8);
            let goal = Space::Interior(base + 9);

            let e_2hop = base + 101;
            let e_3hop = base + 102;
            let e_4hop = base + 103;

            // Exit A: 2-hop route popped first (best.2 = 2), high rough distance (5000u).
            connect_pair(
                &mut grid,
                Place { space: start, pos: [5000., 0., 0.] },
                Place { space: mid_a, pos: [0., 0., 0.] },
                e_2hop,
                base + 201,
            );
            connect_pair(
                &mut grid,
                Place { space: mid_a, pos: [0., 0., 0.] },
                Place { space: goal, pos: [0., 0., 0.] },
                base + 111,
                base + 211,
            );

            // Exit B: 3-hop route popped after c_mid1 (cost 50u > 10u), cheap rough (70u)
            // -> supersedes Exit A as choices[0], widening best.2 + 1 from 3 to 4!
            connect_pair(
                &mut grid,
                Place { space: start, pos: [50., 0., 0.] },
                Place { space: b_mid1, pos: [0., 0., 0.] },
                e_3hop,
                base + 202,
            );
            connect_pair(
                &mut grid,
                Place { space: b_mid1, pos: [10., 0., 0.] },
                Place { space: b_mid2, pos: [0., 0., 0.] },
                base + 112,
                base + 212,
            );
            connect_pair(
                &mut grid,
                Place { space: b_mid2, pos: [10., 0., 0.] },
                Place { space: goal, pos: [0., 0., 0.] },
                base + 113,
                base + 213,
            );

            // Exit C: c_mid1 is popped while choices[0] is still the 2-hop Exit A (best.2 = 2).
            // c_mid1 has an expensive 3-hop completion via c_far (giving tail = 2 so c_mid1
            // pops before b_mid1) AND a cheap 4-hop continuation via c_mid2 -> c_mid3 (r.2 = 4,
            // rough = 40u < 70u). Enqueue pruning on best.2 + 1 would wrongly discard c_mid2!
            connect_pair(
                &mut grid,
                Place { space: start, pos: [10., 0., 0.] },
                Place { space: c_mid1, pos: [0., 0., 0.] },
                e_4hop,
                base + 203,
            );
            connect_pair(
                &mut grid,
                Place { space: c_mid1, pos: [9000., 0., 0.] },
                Place { space: c_far, pos: [0., 0., 0.] },
                base + 114,
                base + 214,
            );
            connect_pair(
                &mut grid,
                Place { space: c_far, pos: [10., 0., 0.] },
                Place { space: goal, pos: [0., 0., 0.] },
                base + 115,
                base + 215,
            );
            connect_pair(
                &mut grid,
                Place { space: c_mid1, pos: [10., 0., 0.] },
                Place { space: c_mid2, pos: [0., 0., 0.] },
                base + 116,
                base + 216,
            );
            connect_pair(
                &mut grid,
                Place { space: c_mid2, pos: [10., 0., 0.] },
                Place { space: c_mid3, pos: [0., 0., 0.] },
                base + 117,
                base + 217,
            );
            connect_pair(
                &mut grid,
                Place { space: c_mid3, pos: [10., 0., 0.] },
                Place { space: goal, pos: [0., 0., 0.] },
                base + 118,
                base + 218,
            );

            // Pad above 64 arcs with 1-door dead-end rooms attached to c_mid1.
            for d in 0..dead_ends {
                let cave = Space::Interior(base + 1000 + d);
                connect_pair(
                    &mut grid,
                    Place { space: c_mid1, pos: [200. + d as f32, 0., 0.] },
                    Place { space: cave, pos: [0., 0., 0.] },
                    base + 2000 + d,
                    base + 3000 + d,
                );
            }

            (
                grid,
                Place { space: start, pos: [0., 0., 0.] },
                Place { space: goal, pos: [0., 0., 0.] },
                e_4hop,
            )
        };

        let (large_grid, from, goal, e_4hop) = build(35);
        assert!(large_grid.portal_topology().arcs.len() > 64);
        let (small_grid, _, _, _) = build(0);
        assert!(small_grid.portal_topology().arcs.len() <= 64);

        let nav = NavGraph::default();
        let params = PathParams {
            doors: true,
            opens_doors: true,
            ..Default::default()
        };

        let mut large_planner = Regional::default();
        let large_route = drive_regional(&mut large_planner, &large_grid, &nav, from, goal, &params)
            .expect("large topology must preserve the 4-hop continuation after best.2 widens");
        let mut small_planner = Regional::default();
        let small_route = drive_regional(&mut small_planner, &small_grid, &nav, from, goal, &params)
            .expect("small topology must select the cheapest 4-hop route");

        assert_eq!(
            large_route[0].door.door, e_4hop,
            "base={base:#x}: widening best.2 from 2 to 3 must keep the 4-hop continuation eligible"
        );
        assert_eq!(large_route.len(), 4);
        assert_eq!(
            large_route.iter().map(|s| s.door.door).collect::<Vec<_>>(),
            small_route.iter().map(|s| s.door.door).collect::<Vec<_>>(),
            "base={base:#x}: >64-arc topology must match <=64-arc topology"
        );
    }
}

fn spawn_test_ragdoll(phys: &mut PhysState, form_id: u32, pos: [f32; 3]) {
    let ragdoll = Arc::new(Ragdoll {
        bodies: vec![RagdollBody {
            object: CollisionObject {
                node: None,
                node_block: 0,
                node_transform: Iso::IDENTITY,
                body_transform: Iso::IDENTITY,
                motion: Motion::Dynamic,
                layer: 1,
                mass: 20.,
                friction: 0.5,
                restitution: 0.,
                shape: Arc::new(Shape::Box {
                    half_extents: [12., 12., 12.],
                }),
                shell: 0.,
                material: None,
                wind: false,
            },
            linear_damping: 0.5,
            angular_damping: 0.5,
            stored: Iso::IDENTITY,
            unit: 70.,
            inertia: None,
        }],
        joints: Vec::new(),
        problems: Vec::new(),
    });
    let report = phys.world.add_ragdoll(&fnv_phys::RagdollStart {
        form_id,
        ragdoll: &ragdoll,
        scale: 1.,
        nodes: &[Iso {
            translation: pos,
            rotation: Iso::IDENTITY.rotation,
        }],
        velocity: [0.; 3],
        parts: &[],
        asleep: true,
    });
    assert_eq!(report.bodies, 1);
    phys.world.update_queries();
}

#[test]
fn t16_displaced_dead_ragdoll_resolution_and_negative_controls() {
    for base in [0x0009_1A00u32, 0x000A_2A00u32] {
        let room_a = base + 1;
        let npc_base = base + 2;
        let corpse_npc = base + 10;
        let logical_pos = [400., 400., 1.];
        let displaced_pos = [720., 510., 12.];

        let mut bytes = header(true);
        let npcs = [
            rec(true, b"NPC_", 0, FormId::PLAYER_BASE.0, &sub(b"EDID", &cstr("SynHero"))),
            rec(
                true,
                b"NPC_",
                0,
                npc_base,
                &[sub(b"EDID", &cstr("SynCorpse")), sub(b"FULL", &cstr("Cadavre"))].concat(),
            ),
        ]
        .concat();
        bytes.extend(grup(true, *b"NPC_", 0, &npcs));
        let room_a_refs = [
            achr(true, FormId::PLAYER_REF.0, "SynPlayer", FormId::PLAYER_BASE.0, [200., 200., 1.]),
            achr(true, corpse_npc, "SynCorpseRef", npc_base, logical_pos),
        ]
        .concat();
        let cells = [
            rec(true, b"CELL", 0, room_a, &sub(b"DATA", &[1])),
            grup(
                true,
                room_a.to_le_bytes(),
                6,
                &grup(true, room_a.to_le_bytes(), 8, &room_a_refs),
            ),
        ]
        .concat();
        bytes.extend(grup(true, *b"CELL", 0, &cells));

        let files: &'static [fnv_esm::Plugin] = Box::leak(
            vec![fnv_esm::Plugin::parse(&bytes, "T16Rag.esm".into()).unwrap()].into_boxed_slice(),
        );
        let mut script = ScriptState::over_plugins(files);
        let (mut sim, mut phys) = {
            let g = &mut script.rt.as_mut().unwrap().game;
            g.set_loaded([FormId(room_a)].into_iter().collect());
            g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(room_a));
            let (forms, placed) = (g.world.forms, g.world.placed);
            let world = std::mem::replace(
                &mut g.world,
                fnv_sim::World::new(forms, placed, Default::default()),
            );
            (
                SimState {
                    forms,
                    refs: placed,
                    world,
                },
                interior_phys(room_a, [200., 200., 1.]),
            )
        };
        spawn_test_ragdoll(&mut phys, corpse_npc, displaced_pos);
        let center = phys
            .world
            .ragdoll_center(corpse_npc)
            .expect("spawned ragdoll must report finite center");
        assert!((center[0] - displaced_pos[0]).abs() < 1e-2);
        assert!((center[1] - displaced_pos[1]).abs() < 1e-2);
        assert!((center[2] - displaced_pos[2]).abs() < 1e-2);

        let here = Place {
            space: Space::Interior(room_a),
            pos: [200., 200., 1.],
        };
        let grid = PathGrids::default();
        let sup = assisted_rev2();
        let obj = Objective {
            here,
            goal: here,
            target: Some(FormId(corpse_npc)),
            trigger: None,
            grid: Some(&grid),
            graph: None,
            follower: None,
            queued: None,
            refused: &[],
        };

        // Control 1: living actor must NOT substitute ragdoll center.
        assert_eq!(
            resolved_dead_ragdoll_pos(true, false, true, &phys, FormId(corpse_npc)),
            None
        );
        with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            let b = obj.resolve_for(&rt.game, &phys, sup.config(), false).unwrap();
            assert_eq!(b.at.pos, logical_pos);
        });

        // Control 2: dead TES4 actor in a ready cell tracks displaced ragdoll via both paths.
        with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            assert!(rt.game.kill(FormId(corpse_npc), None));
            assert!(rt.game.is_dead(FormId(corpse_npc)));
            let b = obj.resolve_for(&rt.game, &phys, sup.config(), false).unwrap();
            assert!(
                (b.at.pos[0] - displaced_pos[0]).abs() < 1e-2
                    && (b.at.pos[1] - displaced_pos[1]).abs() < 1e-2
                    && (b.at.pos[2] - displaced_pos[2]).abs() < 1e-2,
                "base={base:#x}: dead corpse must resolve to displaced ragdoll, got {:?}",
                b.at.pos
            );
        });
        let helper_pos = resolved_dead_ragdoll_pos(true, true, true, &phys, FormId(corpse_npc))
            .expect("ready dead TES4 ragdoll must resolve");
        assert!((helper_pos[0] - displaced_pos[0]).abs() < 1e-2);

        // Control 3 & 4: cross-space and non-TES4 controls never substitute ragdoll center.
        assert_eq!(
            resolved_dead_ragdoll_pos(true, true, false, &phys, FormId(corpse_npc)),
            None
        );
        assert_eq!(
            resolved_dead_ragdoll_pos(false, true, true, &phys, FormId(corpse_npc)),
            None
        );

        // Control 5a: unready interior physics cell fails closed to logical pose.
        phys.cells.remove(&PhysCell::Interior(room_a));
        assert_eq!(
            resolved_dead_ragdoll_pos(true, true, true, &phys, FormId(corpse_npc)),
            None
        );
        with_world(script.rt.as_mut().unwrap(), &mut sim, |rt| {
            let b = obj.resolve_for(&rt.game, &phys, sup.config(), false).unwrap();
            assert_eq!(b.at.pos, logical_pos);
        });

        // Control 5b: exterior cell (0,0) ready for player, ragdoll slid into unready cell (1,0).
        let mut ext_phys = PhysState::default();
        ext_phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        ext_phys.reset(Loaded::Exterior);
        ext_phys.cells.insert(PhysCell::Exterior(0, 0), Default::default());
        spawn_test_ragdoll(&mut ext_phys, corpse_npc, [5000., 200., 12.]);
        assert!(ext_phys.ready_at([200., 200., 1.]));
        assert!(!ext_phys.ready_at([5000., 200., 12.]));
        assert_eq!(
            resolved_dead_ragdoll_pos(true, true, true, &ext_phys, FormId(corpse_npc)),
            None
        );
        ext_phys.cells.insert(PhysCell::Exterior(1, 0), Default::default());
        assert!(resolved_dead_ragdoll_pos(true, true, true, &ext_phys, FormId(corpse_npc)).is_some());
    }
}
