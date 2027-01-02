//! Synthetic Wave 3 T12 regression tests and negative controls covering:
//! - Bug 12A: `oblivion_combat::detect_melee_target` direct center-ray priority
//!   over off-center assist fan rays, `OblivionCombatState::pilot_strike`, and
//!   `OblivionCombatState::melee_attack_ready` (plus center-blocker, static-wall,
//!   short-weapon reach, off-center fan fallback, dead-actor, and non-TES4 controls).
//! - Bug 12B: `nvf_play::activate::aim::PickWindow` one-shot post-retry settle
//!   (`reset_for_settle` / `settling`) preventing the 240 s `Pending` livelock,
//!   and `nvf_play::activate::aim::expected_pick_dir` current-frame third-person
//!   ray alignment (plus expiry, non-finite deadline, detached/orbit/portrait controls).

use crate::oblivion_combat::{
    detect_melee_target, EquippedOblivionWeapon, LiveHitAim, LiveHitApproach,
    OblivionCombatState, PilotMeleeIntent, PilotStrike, LIVE_HIT_RECOVERY_SECS,
};
use bevy::prelude::Vec3;
use fnv_combat::oblivion::{OblivionWeaponKind, OblivionWeaponMaterial};
use fnv_sim::FormId;
use nvf_play::{
    activate::aim::{expected_pick_dir, Observation, PickWindow},
    control::{third_person_spot, Crosshair, PlayerControl, Portrait, Pov},
    phys::PhysState,
    player::{Player, MAX_PITCH},
    script::ScriptState,
    sim::SimState,
    space,
};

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

fn tes4_rec(sig: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(body);
    out
}

fn tes4_grup(label: [u8; 4], ty: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((body.len() + 20) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(body);
    out
}

fn achr_rec(id: u32, edid: &str, base: u32, pos: [f32; 3]) -> Vec<u8> {
    let mut data = [0u8; 24];
    for (i, v) in pos.into_iter().enumerate() {
        data[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    let body = [
        sub(b"EDID", &cstr(edid)),
        sub(b"NAME", &base.to_le_bytes()),
        sub(b"DATA", &data),
    ]
    .concat();
    tes4_rec(b"ACHR", id, &body)
}

fn synthetic_melee_scene(
    target_pos: [f32; 3],
    bystander_pos: [f32; 3],
) -> (SimState, ScriptState, FormId, FormId) {
    let npc_target_base = 0x0009_1201;
    let npc_bystander_base = 0x0009_1202;
    let cell_id = 0x0009_1203;
    let target_ref = 0x0009_1204;
    let bystander_ref = 0x0009_1205;

    let hedr = [
        1.0f32.to_le_bytes(),
        1u32.to_le_bytes(),
        0x800u32.to_le_bytes(),
    ]
    .concat();
    let mut bytes = tes4_rec(b"TES4", 0, &sub(b"HEDR", &hedr));
    bytes[8] = 1; // Master flag
    let npcs = [
        tes4_rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", &cstr("SynHero"))),
        tes4_rec(b"NPC_", npc_target_base, &sub(b"FULL", &cstr("SynTarget"))),
        tes4_rec(b"NPC_", npc_bystander_base, &sub(b"FULL", &cstr("SynBystander"))),
    ]
    .concat();
    bytes.extend(tes4_grup(*b"NPC_", 0, &npcs));
    let refs = [
        achr_rec(FormId::PLAYER_REF.0, "SynPlayer", FormId::PLAYER_BASE.0, [0.0, 0.0, 0.0]),
        achr_rec(target_ref, "SynTargetRef", npc_target_base, target_pos),
        achr_rec(bystander_ref, "SynBystanderRef", npc_bystander_base, bystander_pos),
    ]
    .concat();
    let cell_group = [
        tes4_rec(b"CELL", cell_id, &sub(b"DATA", &[1])),
        tes4_grup(
            cell_id.to_le_bytes(),
            6,
            &tes4_grup(cell_id.to_le_bytes(), 8, &refs),
        ),
    ]
    .concat();
    bytes.extend(tes4_grup(*b"CELL", 0, &cell_group));

    let plugin = fnv_esm::Plugin::parse(&bytes, "T12MeleeSynthetic.esm".into()).unwrap();
    let mut script = ScriptState::over_plugins(&[plugin]);
    let g = &mut script.rt.as_mut().unwrap().game;
    g.set_loaded([FormId(cell_id)].into_iter().collect());
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_id));
    let (forms, placed) = (g.world.forms, g.world.placed);
    let world = std::mem::replace(
        &mut g.world,
        fnv_sim::World::new(forms, placed, Default::default()),
    );
    let sim = SimState {
        forms,
        refs: placed,
        world,
    };
    (sim, script, FormId(target_ref), FormId(bystander_ref))
}

#[test]
fn t12_detect_melee_target_prioritizes_center_ray_over_closer_side_bystander() {
    let mut phys = PhysState::default();
    phys.world.set_standalone_hit_volumes(true);

    let target = 0x0009_1210;
    let bystander = 0x0009_1211;
    let wall = 0x0009_1212;
    let eye = [0.0, 0.0, 112.0];
    let look = [0.0, 1.0, 0.0];
    let reach = 110.0;

    // Target stands squarely on the center ray (surface at y=76 <= 110).
    phys.world.set_actor_volume(
        target,
        fnv_phys::HitVolume {
            feet: [0.0, 94.0, 0.0],
            radius: 18.0,
            height: 128.0,
            dead: false,
        },
    );

    // Closer bystander stands to the right, clear of the center ray (24 > 18)
    // but well inside the +14 deg right assist fan ray (tan(0.24)*48 = 11.7; |24-11.7| < 18).
    phys.world.set_actor_volume(
        bystander,
        fnv_phys::HitVolume {
            feet: [24.0, 48.0, 0.0],
            radius: 18.0,
            height: 128.0,
            dead: false,
        },
    );
    phys.world.update_queries();

    let hit = detect_melee_target(eye, look, reach, Some(&mut phys), None, None, None);
    assert_eq!(
        hit.map(|(id, _)| id),
        Some(FormId(target)),
        "direct center-ray target must not be stolen by a closer right-side bystander"
    );

    // Mirror bystander to the left (-14 deg fan ray): center target must still win.
    phys.world.set_actor_volume(
        bystander,
        fnv_phys::HitVolume {
            feet: [-24.0, 48.0, 0.0],
            radius: 18.0,
            height: 128.0,
            dead: false,
        },
    );
    phys.world.update_queries();
    let hit_left = detect_melee_target(eye, look, reach, Some(&mut phys), None, None, None);
    assert_eq!(
        hit_left.map(|(id, _)| id),
        Some(FormId(target)),
        "direct center-ray target must not be stolen by a closer left-side bystander"
    );

    // Negative control 1: bystander standing directly on the center ray IN FRONT of the
    // target MUST be hit (zero ghost pass-through).
    phys.world.set_actor_volume(
        bystander,
        fnv_phys::HitVolume {
            feet: [0.0, 48.0, 0.0],
            radius: 18.0,
            height: 128.0,
            dead: false,
        },
    );
    phys.world.update_queries();
    let center_block = detect_melee_target(eye, look, reach, Some(&mut phys), None, None, None);
    assert_eq!(
        center_block.map(|(id, _)| id),
        Some(FormId(bystander)),
        "bystander directly on the center line must intercept the strike"
    );

    // Negative control 2: solid static wall across the center ray blocks the target behind it.
    phys.world.remove_actor_volume(bystander);
    assert!(phys.world.add_static_box(wall, [0.0, 40.0, 64.0], [80.0, 2.0, 80.0]));
    phys.world.update_queries();
    assert_eq!(
        detect_melee_target(eye, look, reach, Some(&mut phys), None, None, None),
        None,
        "solid static wall must block melee strikes"
    );

    // Negative control 3: out of reach returns None.
    phys.world.remove_ref(wall);
    phys.world.update_queries();
    assert_eq!(
        detect_melee_target(eye, look, 60.0, Some(&mut phys), None, None, None),
        None,
        "target beyond weapon reach must miss"
    );

    // Negative control 4: when the center ray hits empty air, the off-center assist fan
    // still connects with an adjacent enemy within +/-14 deg.
    phys.world.set_actor_volume(
        target,
        fnv_phys::HitVolume {
            feet: [22.0, 60.0, 0.0],
            radius: 16.0,
            height: 128.0,
            dead: false,
        },
    );
    phys.world.update_queries();
    let fan_hit = detect_melee_target(eye, look, reach, Some(&mut phys), None, None, None);
    assert_eq!(
        fan_hit.map(|(id, _)| id),
        Some(FormId(target)),
        "off-center assist fan must still connect when center ray hits empty air"
    );

    // Negative control 5: dead target on center ray is rejected.
    phys.world.set_actor_volume(
        target,
        fnv_phys::HitVolume {
            feet: [0.0, 70.0, 0.0],
            radius: 18.0,
            height: 128.0,
            dead: true,
        },
    );
    phys.world.update_queries();
    assert_eq!(
        detect_melee_target(eye, look, reach, Some(&mut phys), None, None, None),
        None,
        "dead actor hit volume must not be struck"
    );
}

#[test]
fn t12_pilot_strike_and_melee_attack_ready_respect_center_clear_blocker_reach_and_game() {
    let target_pos = [0.0, 94.0, 0.0];
    let side_pos = [24.0, 48.0, 0.0];
    let (mut sim, script, target, bystander) = synthetic_melee_scene(target_pos, side_pos);

    let mut phys = PhysState::default();
    phys.world.set_standalone_hit_volumes(true);
    phys.world.set_actor_volume(
        target.0,
        fnv_phys::HitVolume {
            feet: target_pos,
            radius: 18.0,
            height: 128.0,
            dead: false,
        },
    );
    phys.world.set_actor_volume(
        bystander.0,
        fnv_phys::HitVolume {
            feet: side_pos,
            radius: 18.0,
            height: 128.0,
            dead: false,
        },
    );
    phys.world.update_queries();

    let mut state = OblivionCombatState {
        weapon: Some(EquippedOblivionWeapon {
            form_id: FormId(0x0009_1220),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 12.0,
            weapon_weight: 10.0,
            condition: 1.0,
            max_health: 100,
            enchanted: false,
            unbreakable: false,
            poison: None,
        }),
        weapon_reach_mult: 1.0,
        attack_cooldown_secs: 0.0,
        ..Default::default()
    };

    // `melee_attack_ready` tracks real Oblivion swing cooldown.
    assert!(state.melee_attack_ready());
    state.attack_cooldown_secs = 0.35;
    assert!(!state.melee_attack_ready());
    state.attack_cooldown_secs = 0.0;
    assert!(state.melee_attack_ready());

    let eye = [0.0, 0.0, 112.0];

    // With target clear on center ray and bystander only off to the side, `pilot_strike`
    // resolves cleanly to `PilotStrike::Aim` instead of `Intercepted(bystander)`.
    assert!(
        matches!(
            state.pilot_strike(target, eye, &mut phys, None, &sim, &script),
            PilotStrike::Aim { .. }
        ),
        "side bystander outside center ray must not falsely intercept `pilot_strike`"
    );

    // Negative control 1: short weapon reach (0.6 -> 66 u < 76 u surface) requires Approach.
    state.weapon_reach_mult = 0.6;
    assert!(
        matches!(
            state.pilot_strike(target, eye, &mut phys, None, &sim, &script),
            PilotStrike::Approach
        ),
        "short-reach weapon out of range must return Approach"
    );
    state.weapon_reach_mult = 1.0;

    // Negative control 2: moving bystander directly onto center ray returns Intercepted.
    phys.world.set_actor_volume(
        bystander.0,
        fnv_phys::HitVolume {
            feet: [0.0, 48.0, 0.0],
            radius: 18.0,
            height: 128.0,
            dead: false,
        },
    );
    phys.world.update_queries();
    assert!(
        matches!(
            state.pilot_strike(target, eye, &mut phys, None, &sim, &script),
            PilotStrike::Intercepted(who) if who == bystander
        ),
        "center-line bystander must still report Intercepted"
    );

    // Negative control 3: solid wall between eye and target returns Approach.
    phys.world.remove_actor_volume(bystander.0);
    assert!(phys.world.add_static_box(0x0009_1221, [0.0, 40.0, 64.0], [80.0, 2.0, 80.0]));
    phys.world.update_queries();
    assert!(
        matches!(
            state.pilot_strike(target, eye, &mut phys, None, &sim, &script),
            PilotStrike::Approach
        ),
        "wall-occluded target must return Approach"
    );

    // Negative control 4: non-TES4 FormStore (`is_tes4 == false`) returns Approach.
    phys.world.remove_ref(0x0009_1221);
    phys.world.update_queries();
    let non_tes4_forms = Box::leak(Box::<fnv_sim::FormStore>::default());
    assert!(!non_tes4_forms.is_tes4);
    sim.forms = non_tes4_forms;
    assert!(
        matches!(
            state.pilot_strike(target, eye, &mut phys, None, &sim, &script),
            PilotStrike::Approach
        ),
        "non-TES4 game must stay isolated from Oblivion pilot_strike"
    );
}

#[test]
fn t12_pick_window_one_shot_settle_and_expected_pick_dir_controls() {
    let mut window = PickWindow::default();
    let eye = [10.0, 20.0, 112.0];
    let dir = [0.0, 1.0, 0.0];

    // Simulate a stance-retry completion arming a 0.25 s one-shot settle pause.
    window.reset_for_settle(5.25);
    let mut now = 5.0;
    while now < 5.25 {
        assert!(window.settling(now));
        now += 1.0 / 60.0;
    }

    // First frame past settle clears settle_until permanently; Pending resets `since`,
    // and the very next 60 Hz frame (`now - since < 0.25`) must NOT re-enter settle.
    assert!(!window.settling(now));
    assert_eq!(window.poll(now, None, eye, dir, None), Observation::Pending);
    let since = now;
    window.issue(100, dir);

    let next = now + 1.0 / 60.0;
    assert!(next - since < 0.25);
    assert!(!window.settling(next));

    // Negative control: without a published PickView, window expires after 2.0 s.
    assert_eq!(
        window.poll(now + 1.99, None, eye, dir, None),
        Observation::Pending
    );
    assert_eq!(
        window.poll(now + 2.01, None, eye, dir, None),
        Observation::Expired
    );

    // Negative control: reset() clears any active settle window immediately.
    window.reset_for_settle(20.25);
    assert!(window.settling(20.0));
    window.reset();
    assert!(!window.settling(20.0));

    // Third-person `expected_pick_dir` follows current-frame heading/pitch, not stale crosshair.
    let pivot = [10.0, 20.0, 117.0];
    let (_, old_cam) = third_person_spot(pivot, 0.0, 0.0, [40.0, -10.0], 150.0);
    let old_cross = Crosshair::placed(old_cam, 0.0, 0.0, pivot);
    let mut player = Player {
        heading: 1.25,
        pitch: -0.4,
        eye_height: 112.0,
        feet: [10.0, 20.0, 0.0],
        body_eye: Some(eye),
        body_view: None,
        placed: None,
    };
    let mut control = PlayerControl {
        pov: Pov::Third,
        crosshair: Some(old_cross),
        ..Default::default()
    };
    let dir_3p = expected_pick_dir(&player, &control);
    let want_3p = space::look_dir(player.heading, player.pitch);
    assert!(
        Vec3::from(dir_3p).distance_squared(Vec3::from(want_3p)) <= 1e-10,
        "third-person expected_pick_dir must use current-frame aim rather than stale crosshair"
    );
    assert!(
        Vec3::from(dir_3p).distance_squared(Vec3::from(old_cross.dir)) > 0.5,
        "stale previous-frame crosshair must diverge from turned aim"
    );

    // Unclamped extreme pitch is clamped identically to `place_camera`.
    player.pitch = -2.0;
    let clamped_dir = expected_pick_dir(&player, &control);
    let want_clamped = space::look_dir(player.heading, -MAX_PITCH);
    assert!(Vec3::from(clamped_dir).distance_squared(Vec3::from(want_clamped)) <= 1e-10);

    // Detached camera, orbiting return, first person, and portrait controls.
    player.pitch = -0.3;
    control.orbit.free = true;
    control.orbit.yaw = 0.5;
    control.orbit.pitch = 0.1;
    let detached = expected_pick_dir(&player, &control);
    let want_detached = space::look_dir(
        control.view_heading(player.heading),
        (player.pitch + control.orbit.pitch).clamp(-MAX_PITCH, MAX_PITCH),
    );
    assert!(Vec3::from(detached).distance_squared(Vec3::from(want_detached)) <= 1e-10);

    control.orbit.free = false;
    assert_eq!(expected_pick_dir(&player, &control), player.look_dir());

    control.orbit.yaw = 0.0;
    control.orbit.pitch = 0.0;
    control.portrait = Some(Portrait {
        yaw: 0.0,
        distance: 80.0,
        drop: 10.0,
        pitch: 0.0,
        shift: 0.0,
    });
    assert_eq!(expected_pick_dir(&player, &control), player.look_dir());

    control.portrait = None;
    control.pov = Pov::First;
    control.crosshair = None;
    assert_eq!(expected_pick_dir(&player, &control), player.look_dir());
}

#[test]
fn t12_live_hit_persistent_interception_fails_closed_without_swinging_at_blocker() {
    let target_pos = [0.0, 94.0, 0.0];
    let blocker_pos = [0.0, 48.0, 0.0];
    let (sim, script, target, blocker) = synthetic_melee_scene(target_pos, blocker_pos);

    let mut phys = PhysState::default();
    phys.world.set_standalone_hit_volumes(true);
    for (id, feet) in [(target.0, target_pos), (blocker.0, blocker_pos)] {
        phys.world.set_actor_volume(
            id,
            fnv_phys::HitVolume {
                feet,
                radius: 18.0,
                height: 128.0,
                dead: false,
            },
        );
    }
    phys.world.update_queries();

    let state = OblivionCombatState {
        weapon: Some(EquippedOblivionWeapon {
            form_id: FormId(0x0009_1230),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 12.0,
            weapon_weight: 10.0,
            condition: 1.0,
            max_health: 100,
            enchanted: false,
            unbreakable: false,
            poison: None,
        }),
        weapon_reach_mult: 1.0,
        attack_cooldown_secs: 0.0,
        ..Default::default()
    };

    let eye = [0.0, 0.0, 112.0];
    let mut intent = PilotMeleeIntent::default();
    let mut triggered = false;
    let dispatch = |step: Option<LiveHitAim>, intent: &mut PilotMeleeIntent, triggered: &mut bool| {
        if let Some(LiveHitAim::Swing { .. }) = step {
            intent.current = state.live_hit_release_intent(sim.forms.is_tes4, target);
            *triggered = true;
        }
    };

    // While below LIVE_HIT_RECOVERY_SECS, persistent center-line interception must
    // sidestep without arming intent or triggering an attack.
    for elapsed in [0.0, 0.5, 3.9] {
        let step = state.live_hit_aim_step(
            target, target_pos, eye, elapsed, 0.25, true, &mut phys, None, &sim, &script,
        );
        dispatch(step, &mut intent, &mut triggered);
        match step {
            Some(LiveHitAim::Sidestep { right, .. }) => {
                assert!(right.abs() > 0.0, "sidestep must request lateral movement");
            }
            other => panic!("expected Sidestep at elapsed={elapsed}, got {other:?}"),
        }
        assert_eq!(intent.current, None);
        assert!(!triggered);
    }

    // At and beyond LIVE_HIT_RECOVERY_SECS (and on non-finite elapsed), persistent
    // interception MUST fail closed rather than falling through to an unguarded swing.
    for elapsed in [LIVE_HIT_RECOVERY_SECS, 5.0, f64::NAN] {
        let step = state.live_hit_aim_step(
            target, target_pos, eye, elapsed, 0.25, true, &mut phys, None, &sim, &script,
        );
        dispatch(step, &mut intent, &mut triggered);
        assert_eq!(
            step,
            Some(LiveHitAim::Failed("live hit melee target remained intercepted")),
            "persistent interception must fail closed at elapsed={elapsed}"
        );
        assert_eq!(intent.current, None);
        assert!(!triggered);
    }

    // Positive control: once the center-line blocker moves off-axis within the recovery
    // window, the same target resolves cleanly to Swing and arms PilotMeleeIntent.
    phys.world.set_actor_volume(
        blocker.0,
        fnv_phys::HitVolume {
            feet: [24.0, 48.0, 0.0],
            radius: 18.0,
            height: 128.0,
            dead: false,
        },
    );
    phys.world.update_queries();
    let cleared = state.live_hit_aim_step(
        target, target_pos, eye, 1.5, 0.25, true, &mut phys, None, &sim, &script,
    );
    dispatch(cleared, &mut intent, &mut triggered);
    assert!(
        matches!(cleared, Some(LiveHitAim::Swing { .. })),
        "cleared center lane within recovery window must allow Swing, got {cleared:?}"
    );
    assert_eq!(intent.current, Some(target));
    assert!(triggered);
}

#[test]
fn t12_live_hit_orchestration_approach_reach_cooldown_aim_and_isolation() {
    let target_pos = [0.0, 94.0, 0.0];
    let side_pos = [24.0, 48.0, 0.0];
    let (mut sim, script, target, bystander) = synthetic_melee_scene(target_pos, side_pos);

    let mut phys = PhysState::default();
    phys.world.set_standalone_hit_volumes(true);
    for (id, feet) in [(target.0, target_pos), (bystander.0, side_pos)] {
        phys.world.set_actor_volume(
            id,
            fnv_phys::HitVolume {
                feet,
                radius: 18.0,
                height: 128.0,
                dead: false,
            },
        );
    }
    phys.world.update_queries();

    let mut state = OblivionCombatState {
        weapon: Some(EquippedOblivionWeapon {
            form_id: FormId(0x0009_1231),
            kind: OblivionWeaponKind::Blade1H,
            material: OblivionWeaponMaterial::Normal,
            base_damage: 12.0,
            weapon_weight: 10.0,
            condition: 1.0,
            max_health: 100,
            enchanted: false,
            unbreakable: false,
            poison: None,
        }),
        weapon_reach_mult: 1.0,
        attack_cooldown_secs: 0.0,
        ..Default::default()
    };

    let eye = [0.0, 0.0, 112.0];

    // Approach radius honors TES4 melee reach and preserves fallback for non-TES4 / ranged.
    assert!((state.live_hit_approach_radius(true, 110.0) - 88.0).abs() < 1e-4);
    assert!((state.live_hit_approach_radius(false, 110.0) - 110.0).abs() < 1e-4);
    state.weapon_reach_mult = 0.6;
    assert!((state.live_hit_approach_radius(true, 110.0) - 52.8).abs() < 1e-4);

    // Out-of-reach short dagger: RetryCloser above 36 u, Walk at <= 36 u, and Aim fails
    // closed once elapsed >= LIVE_HIT_RECOVERY_SECS.
    assert_eq!(
        state.live_hit_approach_step(target, false, 88.0, eye, &mut phys, None, &sim, &script),
        Some(LiveHitApproach::Walk)
    );
    match state.live_hit_approach_step(target, true, 88.0, eye, &mut phys, None, &sim, &script) {
        Some(LiveHitApproach::RetryCloser { next_radius }) => assert!(next_radius < 88.0),
        other => panic!("expected RetryCloser for short weapon out of reach, got {other:?}"),
    }
    assert_eq!(
        state.live_hit_approach_step(target, true, 32.0, eye, &mut phys, None, &sim, &script),
        Some(LiveHitApproach::Walk)
    );
    assert!(matches!(
        state.live_hit_aim_step(target, target_pos, eye, 0.5, 0.25, true, &mut phys, None, &sim, &script),
        Some(LiveHitAim::Reapproach { .. })
    ));
    assert!(matches!(
        state.live_hit_aim_step(target, target_pos, eye, 3.9, 0.25, true, &mut phys, None, &sim, &script),
        Some(LiveHitAim::Reapproach { .. })
    ));
    assert_eq!(
        state.live_hit_aim_step(target, target_pos, eye, 4.0, 0.25, true, &mut phys, None, &sim, &script),
        Some(LiveHitAim::Failed("live hit melee target stayed out of reach"))
    );
    assert_eq!(
        state.live_hit_aim_step(target, target_pos, eye, 5.0, 0.25, true, &mut phys, None, &sim, &script),
        Some(LiveHitAim::Failed("live hit melee target stayed out of reach"))
    );

    // Clear center-ray melee aim respects settle timer, combat_ready, and melee cooldown.
    state.weapon_reach_mult = 1.0;
    assert_eq!(
        state.live_hit_approach_step(target, true, 88.0, eye, &mut phys, None, &sim, &script),
        Some(LiveHitApproach::InReach)
    );
    assert!(matches!(
        state.live_hit_aim_step(target, target_pos, eye, 0.1, 0.25, true, &mut phys, None, &sim, &script),
        Some(LiveHitAim::HoldAim { .. })
    ));
    assert!(matches!(
        state.live_hit_aim_step(target, target_pos, eye, 0.3, 0.25, false, &mut phys, None, &sim, &script),
        Some(LiveHitAim::HoldAim { .. })
    ));
    state.attack_cooldown_secs = 0.2;
    assert!(matches!(
        state.live_hit_aim_step(target, target_pos, eye, 0.3, 0.25, true, &mut phys, None, &sim, &script),
        Some(LiveHitAim::HoldAim { .. })
    ));
    state.attack_cooldown_secs = 0.0;
    assert!(matches!(
        state.live_hit_aim_step(target, target_pos, eye, 0.3, 0.25, true, &mut phys, None, &sim, &script),
        Some(LiveHitAim::Swing { .. })
    ));
    assert_eq!(state.live_hit_release_intent(true, target), Some(target));

    // Negative control 1: TES4 ranged weapons (Bow / Staff) return None across all hooks,
    // even when attack_cooldown_secs > 0.
    state.attack_cooldown_secs = 2.0;
    for ranged in [OblivionWeaponKind::Bow, OblivionWeaponKind::Staff] {
        state.weapon.as_mut().unwrap().kind = ranged;
        assert!((state.live_hit_approach_radius(true, 110.0) - 110.0).abs() < 1e-4);
        assert_eq!(
            state.live_hit_approach_step(target, true, 88.0, eye, &mut phys, None, &sim, &script),
            None
        );
        assert_eq!(
            state.live_hit_aim_step(target, target_pos, eye, 0.3, 0.25, true, &mut phys, None, &sim, &script),
            None
        );
        assert_eq!(state.live_hit_release_intent(true, target), None);
    }

    // Negative control 2: non-TES4 game (`is_tes4 == false`) returns None across all hooks.
    state.weapon.as_mut().unwrap().kind = OblivionWeaponKind::Blade1H;
    state.attack_cooldown_secs = 0.0;
    let non_tes4_forms = Box::leak(Box::<fnv_sim::FormStore>::default());
    assert!(!non_tes4_forms.is_tes4);
    sim.forms = non_tes4_forms;
    assert_eq!(
        state.live_hit_approach_step(target, true, 88.0, eye, &mut phys, None, &sim, &script),
        None
    );
    assert_eq!(
        state.live_hit_aim_step(target, target_pos, eye, 0.3, 0.25, true, &mut phys, None, &sim, &script),
        None
    );
    assert_eq!(state.live_hit_release_intent(false, target), None);
}
