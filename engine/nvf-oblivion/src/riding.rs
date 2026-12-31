//! One mounted pose feeds simulation, the cell-local rig, player physics and both views.
use crate::world::*;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_assets::{
    actor::PreparedSkeleton,
    anim_blend::{Animator, Mode},
    anim_play::{BlendPlayer, BoundClip, Layer},
};
use nvf_play::{
    phys::PhysState,
    player::{MoveIntent, Player},
    script::ScriptState,
    sim::SimState,
};
use std::sync::Arc;

const SLOTS: usize = nvf_assets::anim_play::MAX_LAYERS;

/// Transient samples only. The actor cache retains the actual clips.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gait {
    path: &'static str,
    phase: f32,
    rate: f32,
    weight: f32,
    once: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ride {
    pub gaits: [Gait; SLOTS],
    pub pelvis: Option<f32>,
    pub phase: f32,
    pub speed: f32,
    pub scale: f32,
    pub seat: Vec3,
    pub pad: f32,
    pub jump_time: f32,
    pub jump_blend: f32,
    pub landing: f32,
    pub lift: f32,
    pub rebind: f32,
}
impl Default for Ride {
    fn default() -> Self {
        Self {
            gaits: default(),
            pelvis: None,
            phase: 0.,
            speed: 0.,
            scale: 1.,
            seat: Vec3::from(HORSE_ACTOR_PARENT_OFFSET),
            pad: 0.,
            jump_time: 0.,
            jump_blend: 0.,
            landing: 0.,
            lift: 0.,
            rebind: 0.,
        }
    }
}

pub fn mounted(script: Option<&ScriptState>) -> Option<FormId> {
    script?
        .rt
        .as_ref()
        .and_then(|rt| nvf_play::activate::mounted_oblivion_horse_id(&rt.game))
        .map(FormId)
}

/// Sync even short movements below the ordinary external-teleport threshold.
/// Keep the suspended package and its cursor for release.
pub fn hold_package(npc: &mut crate::ai::OblivionNpcAiState, pos: [f32; 3], heading: f32) {
    npc.pos = pos;
    npc.heading = heading;
    npc.has_heading = true;
}

#[allow(clippy::too_many_arguments)]
pub fn drive(
    time: Res<Time>,
    mut horse: ResMut<OblivionHorseMountState>,
    mut player: Option<ResMut<Player>>,
    mut intent: Option<ResMut<MoveIntent>>,
    mut control: Option<ResMut<nvf_play::control::PlayerControl>>,
    settings: Option<Res<crate::oblivion_options::OblivionExtraSettings>>,
    stance: Option<Res<nvf_play::stance::StanceMotion>>,
    sprint: Option<Res<nvf_play::sprint::SprintTuning>>,
    script: Option<Res<ScriptState>>,
    mut phys: Option<ResMut<PhysState>>,
    mut sim: Option<ResMut<SimState>>,
    mut roots: Query<(&mut Transform, &GlobalTransform, Option<&ChildOf>)>,
    parents: Query<&GlobalTransform>,
) {
    let Some(id) =
        mounted(script.as_deref()).filter(|id| horse.mounted && horse.mount_form_id == Some(id.0))
    else {
        return;
    };
    if let Some(control) = control.as_deref_mut() {
        control.sneak = false;
    }
    if let Some(mi) = intent.as_deref_mut() {
        mi.sneak = false;
    }
    let (Some(entity), Some(p), Some(mi)) = (
        horse.mounted_entity,
        player.as_deref_mut(),
        intent.as_deref_mut(),
    ) else {
        return;
    };
    let Ok((mut tr, global, parent)) = roots.get_mut(entity) else {
        return;
    };
    let cell = parent
        .and_then(|c| parents.get(c.parent()).ok())
        .copied()
        .unwrap_or_default();
    // GlobalTransform is propagated only after Update. Never feed last frame's
    // rendered resident interpolation back into the player's next input.
    let pos = horse
        .last_mounted_pose
        .map(|x| x.0)
        .or_else(|| sim.as_deref()?.world.peek(id).map(|s| s.pos))
        .unwrap_or_else(|| nvf_play::space::to_game(global.translation()));
    let dt = time.delta_secs().min(0.1);
    let speed = script
        .as_deref()
        .and_then(|s| s.rt.as_ref()?.game.player.oblivion.as_ref())
        .map_or(40, |o| {
            o.attribute(fnv_game::oblivion_rpg::OblivionAttribute::Speed)
        });
    let mult = horse.horse_state.as_ref().map_or(1.5, |hs| {
        fnv_game::oblivion_living_world::horse_effective_speed(hs, speed)
    });
    let sprint_factor = stance
        .zip(sprint)
        .filter(|_| mi.forward > 0. && !mi.walk)
        .map_or(1., |(s, t)| {
            nvf_play::sprint::speed_factor(s.sprint_share, t.speed)
        });
    let filter = crate::locomotion::npc_movement_filter(&[id.0]);
    let queries = phys.as_deref_mut().map(|ph| ph.world.queries_no_hitvol());
    // Mouse look owns the view. In free-camera mode never feed its yaw
    // back into the mount, including after a rig rebind.
    let free = settings.is_some_and(|s| s.horse_free_camera);
    let yaw = if free {
        horse
            .last_mounted_pose
            .map(|(_, yaw)| yaw)
            .or_else(|| sim.as_deref()?.world.peek(id).map(|st| st.rot[2]))
            .or_else(|| sim.as_deref()?.refs.get(id).map(|r| r.rot[2]))
            .unwrap_or(p.heading)
    } else {
        p.heading
    };
    let mut ground = pos;
    ground[2] -= horse.ride.lift;
    let (mut next, heading, velocity, ratio) = step_oblivion_horse_motion(
        ground,
        yaw,
        mi.forward * mi.analog_scale,
        mi.right,
        mi.walk,
        mult * sprint_factor,
        dt,
        |a, b, r, h| {
            queries
                .as_ref()?
                .sweep_capsule(a, b, r, h, &filter)
                .map(|hit| (hit.fraction, hit.normal))
        },
        |at| {
            queries
                .as_ref()?
                .ray(at, [0., 0., -1.], HORSE_GROUND_PROBE_DIST, &filter)
                .map(|hit| (hit.point[2], hit.normal))
        },
    );
    // [design] Bounded hop over supported ground. Retain the ordinary
    // horizontal sweep and stop the rise at an overhead obstruction.
    if (std::mem::take(&mut mi.jump) || horse.airborne) && !horse.swimming {
        let t = (horse.ride.jump_time + dt).min(0.8);
        let lift = 4. * HORSE_MAX_STEP_UP * (t / 0.8) * (1. - t / 0.8);
        let mut high = next;
        high[2] += lift;
        let elevated = |mut at: [f32; 3]| {
            at[2] += HORSE_STEP_CLEARANCE;
            at
        };
        if queries.as_ref().is_some_and(|q| {
            q.sweep_capsule(
                elevated(pos),
                elevated(high),
                HORSE_SWEEP_RADIUS,
                HORSE_SWEEP_HEIGHT,
                &filter,
            )
            .is_none()
        }) {
            next = high;
            horse.ride.lift = lift;
            horse.ride.jump_time = if t < 0.8 { t } else { 0. };
        } else {
            // The hop is a visual lift over the last accepted, supported
            // horse pose. Reject the new XY step too. Retrying the same
            // obstructed descent with a nonzero lift would never finish.
            next = ground;
            horse.ride.lift = 0.;
            horse.ride.jump_time = 0.;
        }
    }
    let was_airborne = horse.airborne;
    horse.airborne = horse.ride.lift > 0.;
    horse.ride.landing = if was_airborne && !horse.airborne {
        0.15
    } else if horse.airborne {
        0.
    } else {
        (horse.ride.landing - dt).max(0.)
    };
    horse.speed_ratio = ratio;
    horse.ride.speed = velocity;
    horse.ride.scale = tr.scale.z.abs();
    horse.active_kf = if horse.airborne {
        HORSE_JUMP_START_KF
    } else {
        horse_locomotion_kf(ratio, false, horse.swimming)
    };
    horse.last_mounted_pose = Some((next, heading));
    set_cell_actor_pose(&mut tr, &cell, next, heading);
    if !free {
        p.heading = heading;
    }
    p.feet = next;
    p.eye_height = HORSE_RIDER_SEATED_EYE_HEIGHT * horse.ride.scale;
    if let Some(ph) = phys.as_deref_mut() {
        place_mount_body(ph, id.0, next, &horse);
        if let Some(c) = ph.player.as_mut() {
            ph.world.place_character(c, next);
            c.grounded = !horse.airborne;
            c.ground_gap = Some(horse.ride.lift);
        }
        ph.prev_feet = next;
        ph.player_lift.reset();
    }
    if let Some(s) = sim.as_deref_mut() {
        if let Ok(hw) = s.world.get(id) {
            hw.pos = next;
            hw.rot[2] = heading;
        }
        if let Ok(pw) = s.world.get(FormId::PLAYER_REF) {
            pw.pos = next;
        }
    }
}

/// Transfer a character between the rider and the autonomous controller
/// without carrying a pre-mount fall, interpolation sink or pending jump.
fn place_mount_body(ph: &mut PhysState, id: u32, at: [f32; 3], horse: &OblivionHorseMountState) {
    let Some(npc) = ph.npcs.get_mut(&id) else {
        return;
    };
    ph.world.place_character(&mut npc.ch, at);
    npc.prev_feet = at;
    npc.velocity = [0.; 2];
    npc.jump = false;
    npc.ch.grounded = !horse.airborne;
    npc.ch.ground_gap = Some(horse.ride.lift);
    npc.ch.swimming = horse.swimming;
    npc.sink = 0.;
    npc.lift.reset();
}

/// The horse blend player uses normalized phase, the rider animator uses seconds.
/// Sample the same bound tracks used for rendering, including animated ancestors.
pub fn pose_mount(
    horse: &mut OblivionHorseMountState,
    bp: &mut BlendPlayer,
    skel: &PreparedSkeleton,
    bound: Arc<BoundClip>,
    dt: f32,
) {
    let rate = 0.6 + horse.speed_ratio.abs() * 0.8;
    let dt = dt.max(0.);
    let ride = &mut horse.ride;
    let old = ride.gaits;
    let mut layers = std::mem::take(&mut bp.layers);
    let fresh = old[0].path.is_empty() || layers[0].is_none();
    let switching = !fresh && !Arc::ptr_eq(&layers[0].as_ref().unwrap().clip, &bound);
    let last = if switching { 0. } else { ride.jump_blend };
    ride.jump_blend = if fresh {
        1.
    } else {
        (last + dt / 0.15).min(1.)
    };
    let mix = if ride.jump_blend >= 1. {
        1.
    } else {
        (ride.jump_blend - last) / (1. - last)
    };
    let rate = rate / bound.clip.length().max(0.01);
    ride.phase = if horse.airborne {
        (ride.jump_time / bound.clip.length().clamp(0.12, 0.48)).min(0.999)
    } else {
        let start = if switching && ride.landing > 0. {
            0.
        } else if switching {
            // Reverse a fade without restarting the partially visible stride.
            layers
                .iter()
                .flatten()
                .find(|l| Arc::ptr_eq(&l.clip, &bound))
                .map_or(ride.phase, |l| l.phase)
        } else {
            ride.phase
        };
        (start + dt * rate).rem_euclid(1.)
    };
    ride.gaits.fill(Gait::default());
    bp.pose_only = None;
    bp.pose_only_mask = None;
    bp.over_movement = 0;
    // Fade from the whole displayed mixture, including an interrupted
    // transition. Reversing into an outgoing clip reuses its existing share.
    let mut weight = mix;
    let mut next = 1;
    if mix < 1. {
        for (prior, slot) in old.into_iter().zip(&mut layers) {
            let Some(mut layer) = slot.take() else {
                continue;
            };
            let share = prior.weight * (1. - mix);
            if share <= 0. {
                continue;
            }
            if Arc::ptr_eq(&layer.clip, &bound) || next == SLOTS {
                weight += share;
                continue;
            }
            let phase = if prior.once {
                prior.phase
            } else {
                (prior.phase + dt * prior.rate).rem_euclid(1.)
            };
            layer.phase = phase;
            layer.weight = share;
            ride.gaits[next] = Gait {
                phase,
                weight: share,
                ..prior
            };
            bp.layers[next] = Some(layer);
            next += 1;
        }
    }
    ride.gaits[0] = Gait {
        path: horse.active_kf,
        phase: ride.phase,
        weight,
        rate,
        once: horse.airborne,
    };
    bp.layers[0] = Some(Layer {
        clip: bound,
        phase: ride.phase,
        weight,
    });
    let mut pelvis = 0.;
    let mut total = 0.;
    for layer in bp.layers.iter().flatten() {
        if let Some(height) = pelvis_height(&layer.clip.clip, layer.phase) {
            pelvis += height * layer.weight;
            total += layer.weight;
        }
    }
    ride.pelvis = if total > 0. { Some(pelvis / total) } else { None };
    horse.ride.pad = 0.;
    let mut sample = Vec::new();
    bp.sample(&mut sample);
    let animated = |node| {
        let mut pos = Vec3::ZERO;
        let mut cur = Some(node);
        while let Some(i) = cur {
            let tr = sample
                .iter()
                .find(|(idx, _)| *idx == i)
                .map_or(&skel.locals[i], |(_, t)| t);
            pos = tr.transform_point(pos);
            cur = skel.parents[i];
        }
        pos
    };
    let parent = skel.by_name.get("ActorParent").copied();
    let back = skel.by_name.get(HORSE_ATTACH_BONE).copied();
    let fallback = Vec3::from(HORSE_ACTOR_PARENT_OFFSET);
    horse.ride.seat = parent.map(animated).unwrap_or_else(|| {
        back.map_or(fallback, |i| {
            animated(i) + fallback - Vec3::from(skel.bind_world[i].translation)
        })
    });
    if let Some(i) = back {
        let bind = skel.bind_world[i].translation.z;
        let interval = bind - parent.map_or(fallback.z, |p| skel.bind_world[p].translation.z);
        if let Some(pelvis) = horse.ride.pelvis {
            // [design] The installed saddle surface plus seated thigh clearance
            // at mid-jump measures ~0.69 of the bind back-to-anchor interval.
            // Follow the animated back rather than adding a gait-dependent lift.
            // Leave takeoff/landing clearance to the keyed airborne pose.
            if interval > 0. && !horse.swimming && !horse.airborne {
                horse.ride.pad = animated(i).z + interval * 0.69 - horse.ride.seat.z - pelvis;
            }
        }
    }
}

fn pelvis_height(c: &nvf_assets::anim_play::Clip, phase: f32) -> Option<f32> {
    let time = c.start + phase * c.length();
    let z = |bone: &str| {
        c.tracks
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(bone))
            .and_then(|(_, track)| track.translation.sample(time))
            .map(|p| p[2])
    };
    Some(z("Bip01 NonAccum")? + z(RIDER_ROOT).unwrap_or_default())
}

type ClipRef = Arc<nvf_assets::anim_play::Clip>;

/// Keep masked variants for the active transition, bounded by the layer count.
#[derive(Default)]
pub struct SeatClip {
    masked: Vec<(ClipRef, ClipRef)>,
    previous_rest: Option<(std::sync::Weak<PreparedSkeleton>, Option<Transform>)>,
}

impl SeatClip {
    pub fn pose(
        &mut self,
        anim: &mut Animator,
        ride: Option<&Ride>,
        using_arms: bool,
        mut resolve: impl FnMut(&str) -> Option<ClipRef>,
    ) -> Option<ClipRef> {
        // A gait can omit root translation while its crossfade partner
        // keys it. The unkeyed share needs the held root, not standing
        // bind height. Restore the rig's previous override on exit/rebind.
        let root = anim.skel.by_name.get(RIDER_ROOT).copied();
        if let Some((rig, rest)) = self.previous_rest.take() {
            if rig.ptr_eq(&Arc::downgrade(&anim.skel)) {
                if let Some(i) = root {
                    anim.set_rest(i, rest);
                }
            }
        }
        let Some(ride) = ride else {
            self.masked.clear();
            rider_layer(anim, None);
            return None;
        };
        let clips: [Option<ClipRef>; SLOTS] = std::array::from_fn(|k| {
            let g = ride.gaits[k];
            if g.path.is_empty() {
                return None;
            }
            resolve(g.path).map(|c| self.for_pose(c, using_arms))
        });
        let primary = clips
            .iter()
            .flatten()
            .next()
            .cloned()
            .or_else(|| resolve(HORSE_IDLE_KF).map(|c| self.for_pose(c, using_arms)));
        if let Some(c) = &primary {
            if let Some(i) = root.filter(|_| clips.iter().flatten().count() > 1) {
                self.previous_rest = Some((Arc::downgrade(&anim.skel), anim.rest_pose(i)));
                anim.set_rest(i, Some(Transform::IDENTITY));
            }
            write_rider(anim, ride, c, &clips);
        } else {
            rider_layer(anim, None);
        }
        primary
    }

    pub fn for_pose(
        &mut self,
        clip: Arc<nvf_assets::anim_play::Clip>,
        using_arms: bool,
    ) -> Arc<nvf_assets::anim_play::Clip> {
        if !using_arms {
            return clip;
        }
        if let Some((_, lower)) = self.masked.iter().find(|(old, _)| Arc::ptr_eq(old, &clip)) {
            return lower.clone();
        }
        let mut lower = (*clip).clone();
        let mut keep = clip
            .tracks
            .iter()
            .map(|(name, _)| !is_oblivion_stance_upper_body_bone(name));
        lower.priorities.retain(|_| keep.next().unwrap_or(false));
        lower
            .tracks
            .retain(|(name, _)| !is_oblivion_stance_upper_body_bone(name));
        let lower = Arc::new(lower);
        if self.masked.len() == SLOTS {
            self.masked.remove(0);
        }
        self.masked.push((clip, lower.clone()));
        lower
    }
}

/// The role is part of the clip key. Mounting and dismounting do not
/// invalidate the rig's ordinary clip cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WeaponPose {
    Original,
    Grip,
    Seated,
}

impl WeaponPose {
    pub fn select(
        tes4: bool,
        third: bool,
        mounted: bool,
        traveling: bool,
        aiming: bool,
    ) -> Option<Self> {
        if !tes4 {
            Some(Self::Original)
        } else if third && mounted {
            Some(Self::Seated)
        } else if traveling && !aiming {
            // The drawn movement clip already supplies weapon locomotion.
            None
        } else if third && !aiming {
            Some(Self::Grip)
        } else {
            Some(Self::Original)
        }
    }

    pub fn clip(self, clip: &Arc<nvf_assets::anim_play::Clip>) -> Arc<nvf_assets::anim_play::Clip> {
        match self {
            Self::Original => clip.clone(),
            Self::Seated => Arc::new(weapon_hold(clip)),
            Self::Grip => {
                // Keep the hold on the arms and sockets. The ordinary idle
                // owns the torso, head and lower body, including breathing.
                let mut grip = (**clip).clone();
                (grip.tracks, grip.priorities) = clip
                    .tracks
                    .iter()
                    .zip(&clip.priorities)
                    .filter(|((name, _), _)| is_oblivion_grip_bone(name))
                    .map(|(track, priority)| {
                        (
                            track.clone(),
                            adjust_oblivion_stance_track_priority(true, &track.0, *priority),
                        )
                    })
                    .unzip();
                Arc::new(grip)
            }
        }
    }
}

/// Locomotion uses priority 30. Keep weapon-hand posture above its arm
/// swing, below authored block and attack tracks, and off the legs.
pub fn weapon_hold(clip: &nvf_assets::anim_play::Clip) -> nvf_assets::anim_play::Clip {
    let mut pose = clip.clone();
    for ((name, _), p) in pose.tracks.iter().zip(&mut pose.priorities) {
        if is_oblivion_stance_upper_body_bone(name) && *p == 20 {
            *p = 31;
        }
    }
    pose
}

pub const RIDER_TAG: u32 = 85;
// Skeleton role on the humanoid rig, independent of the creature record.
const RIDER_ROOT: &str = "Bip01";
pub fn rider_layer(
    anim: &mut Animator,
    mounted: Option<(&Ride, &Arc<nvf_assets::anim_play::Clip>)>,
) {
    let Some((ride, clip)) = mounted else {
        if anim.layers.iter().any(|l| l.tag == RIDER_TAG) {
            anim.cut(RIDER_TAG);
            anim.set_accum_root_held(Some(RIDER_ROOT));
        }
        return;
    };
    write_rider(anim, ride, clip, &Default::default());
}

fn write_rider(anim: &mut Animator, ride: &Ride, clip: &ClipRef, clips: &[Option<ClipRef>; SLOTS]) {
    // The dual-skeleton clips key the seat on NonAccum. A gait with no
    // Bip01 translation must not pick up the standing skeleton's bind lift.
    // Keep any authored translation alive throughout its fade, including
    // when the incoming clip itself omits this channel.
    let keyed = |c: &ClipRef| {
        c.tracks.iter().any(|(name, t)| {
            name.eq_ignore_ascii_case(RIDER_ROOT) && t.translation.sample(c.start).is_some()
        })
    };
    let keyed = keyed(clip) || clips.iter().flatten().skip(1).any(keyed);
    anim.set_accum_root_held((!keyed).then_some(RIDER_ROOT));
    let total: f32 = clips
        .iter()
        .zip(ride.gaits)
        .filter(|(c, _)| c.is_some())
        .map(|(_, g)| g.weight)
        .sum();
    anim.layers.retain(|l| {
        l.tag != RIDER_TAG
            || if total > 0. {
                clips.iter().flatten().any(|c| Arc::ptr_eq(c, &l.clip))
            } else {
                Arc::ptr_eq(clip, &l.clip)
            }
    });
    let mut install = |c: &ClipRef, phase: f32, weight: f32, once: bool| {
        let i = anim.want(
            c,
            RIDER_TAG,
            weight,
            if once { Mode::Once } else { Mode::Loop },
            0.,
        );
        let layer = &mut anim.layers[i];
        layer.weight = weight;
        layer.weight_as_blend = true;
        layer.sequence_priority = 1;
        layer.rate = 0.;
        layer.time = phase * c.length();
    };
    if total > 0. {
        for (c, g) in clips.iter().zip(ride.gaits) {
            if let Some(c) = c {
                install(c, g.phase, g.weight / total, g.once);
            }
        }
    } else {
        install(clip, ride.phase, 1., ride.jump_time > 0.);
    }
}

/// Scale the saddle, not the player. Compensate for the rider skeleton's
/// own scaled pelvis travel once, in the same local frame as ActorParent.
pub fn rider_offset(
    ride: &Ride,
    heading: f32,
    rider_scale: f32,
    clip: Option<&nvf_assets::anim_play::Clip>,
) -> Vec3 {
    let pelvis = ride
        .pelvis
        .or_else(|| clip.and_then(|c| pelvis_height(c, ride.phase)))
        .unwrap_or_default();
    Quat::from_rotation_z(-heading)
        * ((ride.seat + Vec3::Z * ride.pad) * ride.scale
            + Vec3::Z * pelvis * (ride.scale - rider_scale))
}

/// Native activation and the mounted controller share the same release transaction.
pub fn dismount(
    horse: &mut OblivionHorseMountState,
    script: Option<&mut ScriptState>,
    sim: Option<&mut SimState>,
    player: Option<&mut Player>,
    mut phys: Option<&mut PhysState>,
) -> Option<[f32; 3]> {
    let fid = FormId(horse.mount_form_id?);
    let (mut horse_pos, horse_heading) = horse.last_mounted_pose.unwrap_or_else(|| {
        let pos = sim
            .as_deref()
            .and_then(|s| s.world.peek(fid))
            .map(|st| st.pos)
            .or_else(|| player.as_deref().map(|p| p.feet))
            .unwrap_or([0.0; 3]);
        let heading = player.as_deref().map_or(0.0, |p| p.heading);
        (pos, heading)
    });
    // Probe from the supported pose, not the peak of the visual hop.
    // The candidate must still pass the full sweep, support and headroom tests.
    horse_pos[2] -= horse.ride.lift;
    // Validate horizontal sweep clearance, upward-facing walkable floor support,
    // and complete standing player capsule occupancy across ordered candidates
    // (left flank, right flank, rear, front) BEFORE committing dismount.
    let safe_pos = if let Some(ph) = phys.as_deref_mut() {
        // Sweep and floor rays must agree with character traversal. A trigger
        // or the mount's own reference geometry isn't a solid wall or floor.
        // Keep dynamic obstacles and check standing occupancy separately.
        let filter = fnv_phys::Filter {
            exclude: vec![fnv_phys::Key::Ref(fid.0)],
            exclude_layers: fnv_phys::layers::character_ignores(),
            no_actors: true,
            ..Default::default()
        };
        let queries = ph.world.queries_no_hitvol();
        let player_char = ph.player.as_ref();
        resolve_safe_horse_dismount_position(
            horse_pos,
            horse_heading,
            |from, to, radius, height| {
                let Some(hit) = queries.sweep_capsule(from, to, radius, height, &filter) else {
                    return true;
                };
                if hit.normal[2] >= HORSE_WALKABLE_NORMAL_Z {
                    return true;
                }
                // A rock already touching the mount can report time zero
                // even on departure. Only step away, with a clear return
                // sweep up to that same initial contact.
                let direction = Vec3::from(to) - Vec3::from(from);
                hit.distance <= 0.01
                    && direction.dot(hit.normal.into()) > 0.
                    && queries
                        .sweep_capsule(to, from, radius, height, &filter)
                        .is_some_and(|back| {
                            back.owner == hit.owner && back.distance + radius >= direction.length()
                        })
            },
            |probe| {
                queries
                    .ray(probe, [0.0, 0.0, -1.0], HORSE_GROUND_PROBE_DIST, &filter)
                    .map(|h| (h.point[2], h.normal))
            },
            |feet, radius, height| {
                validate_dismount_standing_occupancy(
                    player_char.is_some(),
                    feet,
                    radius,
                    height,
                    |pos, r, h| {
                        let Some(c) = player_char else {
                            return false;
                        };
                        if queries
                            .water_surface_for(pos)
                            .is_some_and(|z| z - pos[2] >= c.params.swim_depth)
                        {
                            return false;
                        }
                        let stand_filter = fnv_phys::Filter {
                            exclude: vec![
                                c.key(),
                                fnv_phys::Key::Ref(fid.0),
                                fnv_phys::Key::Character(fid.0),
                                fnv_phys::Key::Actor(fid.0),
                            ],
                            exclude_layers: fnv_phys::layers::object_ignores()
                                .union(fnv_phys::layers::actor_volumes()),
                            no_actors: true,
                            ..Default::default()
                        };
                        let slope_lift = 10.0;
                        let effective_h = (h - slope_lift).max(2.0 * r + 1.0);
                        let half_seg = (effective_h * 0.5 - r).max(0.5);
                        let shape = fnv_collide::Shape::Capsule {
                            a: [0.0, 0.0, -half_seg],
                            b: [0.0, 0.0, half_seg],
                            radius: r,
                        };
                        let iso = fnv_collide::Iso {
                            translation: [pos[0], pos[1], pos[2] + slope_lift + effective_h * 0.5],
                            rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                        };
                        queries
                            .overlap(&shape, &iso, &stand_filter)
                            .is_ok_and(|hits| hits.is_empty())
                    },
                )
            },
        )
    } else {
        None
    };
    let dismount_pos = safe_pos?;
    if let Some(rt) = script.and_then(|s| s.rt.as_mut()) {
        if let Some(ref mut hs) = horse.horse_state {
            let _ = fnv_game::oblivion_living_world::try_dismount_horse(&mut rt.game, hs);
        } else {
            let _ = fnv_game::oblivion_systems::dismount_horse(&mut rt.game);
        }
        rt.game.oblivion_scripts.riding_horse = false;
        rt.game.other.drivables.horses.mounted = None;
    }
    // Activation may follow a physics step that separated the two
    // overlapping characters. Reconfirm support before relinquishing control.
    if let Some(ph) = phys.as_deref_mut() {
        if ph.npcs.contains_key(&fid.0) && crate::locomotion::supported_gait(ph, horse_pos, fid.0) {
            place_mount_body(ph, fid.0, horse_pos, horse);
        }
    }
    horse.clear_mount_runtime(HORSE_DISMOUNT_KF);
    if let Some(p) = player {
        p.feet = dismount_pos;
        p.eye_height = nvf_play::player::EYE_HEIGHT;
    }
    if let Some(ph) = phys {
        if let Some(mut c) = ph.player.take() {
            ph.world.place_character(&mut c, dismount_pos);
            c.grounded = true;
            c.ground_gap = Some(0.0);
            ph.player = Some(c);
        }
        ph.prev_feet = dismount_pos;
        ph.player_lift.reset();
    }
    if let Some(s) = sim {
        if let Ok(hw) = s.world.get(fid) {
            hw.pos = horse_pos;
        }
        if let Ok(pw) = s.world.get(FormId::PLAYER_REF) {
            pw.pos = dismount_pos;
        }
    }

    Some(dismount_pos)
}

/// Use the live actor root, including a standing mount without a walking body.
pub trait MountRig: Component {
    fn mount_reference(&self) -> u32;
}

pub fn reconcile<R: MountRig>(
    time: Res<Time>,
    mut horse: ResMut<OblivionHorseMountState>,
    mut script: Option<ResMut<ScriptState>>,
    sim: Option<Res<SimState>>,
    location: Option<Res<nvf_play::Location>>,
    mut player: Option<ResMut<Player>>,
    horses: Query<(Entity, &R)>,
) {
    if !nvf_assets::data::oblivion_game() {
        return;
    }
    let (player_dead, raw_script_riding, script_horse_ref) = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .map_or((false, false, None), |rt| {
            let dead = rt.game.is_dead(FormId::PLAYER_REF);
            let raw_riding = rt.game.oblivion_scripts.riding_horse
                || rt.game.other.drivables.horses.mounted.is_some();
            let href = nvf_play::activate::mounted_oblivion_horse_id(&rt.game);
            (dead, raw_riding, href)
        });
    let entity = script_horse_ref.and_then(|href| {
        horses
            .iter()
            .find(|(_, rig)| rig.mount_reference() == href)
            .map(|(e, _)| e)
    });
    let live_rig_present = entity.is_some();
    let rig_in_destination_cell = script_horse_ref.is_some_and(|href| {
        let interior_cell = location.as_deref().and_then(|l| l.interior);
        let horse_cell = sim
            .as_deref()
            .and_then(|s| s.world.peek(FormId(href)))
            .and_then(|st| st.cell);
        live_rig_present && interior_cell.is_none_or(|id| horse_cell == Some(FormId(id)))
    });
    let horse_dead = script_horse_ref.is_some_and(|href| {
        sim.as_deref().is_some_and(|s| {
            !s.world.present(FormId(href))
                || !s
                    .base_of(href)
                    .is_some_and(|base| nvf_play::activate::is_oblivion_horse_base(s, base))
        }) || script
            .as_deref()
            .and_then(|s| s.rt.as_ref())
            .is_some_and(|rt| rt.game.is_dead(FormId(href)))
    });
    let current_cell_id = location
        .as_deref()
        .and_then(|l| l.interior.or(Some(l.world)));
    // A valid cold-restored actor can precede its streamed rig. Missing
    // records and deleted references never receive this binding grace.
    if !player_dead
        && !horse_dead
        && !live_rig_present
        && horse.ride.rebind > 0.
        && script_horse_ref.is_some()
        && script_horse_ref == horse.mount_form_id
    {
        horse.ride.rebind = (horse.ride.rebind - time.delta_secs()).max(0.);
        return;
    }
    let action = evaluate_oblivion_mount_lifecycle(OblivionMountLifecycleInput {
        is_oblivion: true,
        in_active_gameplay: true,
        player_dead,
        raw_script_riding,
        script_horse_ref,
        resource_mounted: horse.mounted,
        resource_horse_ref: horse.mount_form_id,
        live_rig_present,
        rig_in_destination_cell,
        horse_dead,
        current_cell_id,
        last_mounted_cell_id: horse.mounted_cell_id,
    });

    match action {
        OblivionMountLifecycleAction::Inactive | OblivionMountLifecycleAction::Unmounted => {}
        OblivionMountLifecycleAction::ClearAndRestoreOnFoot {
            clear_script_mount,
            restore_standing_eye,
        } => {
            if let Some(rt) = script
                .as_deref_mut()
                .and_then(|s| s.rt.as_mut())
                .filter(|_| clear_script_mount)
            {
                fnv_game::oblivion_systems::dismount_horse(&mut rt.game);
                rt.game.other.drivables.horses.mounted = None;
            }
            horse.clear_mount_runtime(HORSE_IDLE_KF);
            if let Some(p) = player.as_deref_mut().filter(|_| restore_standing_eye) {
                p.eye_height = nvf_play::player::EYE_HEIGHT;
            }
        }
        OblivionMountLifecycleAction::DriveMount {
            horse_ref,
            reset_cached_pose,
        } => {
            if reset_cached_pose {
                horse.last_mounted_pose = None;
                horse.ride = default();
            }
            horse.mounted = true;
            horse.mount_form_id = Some(horse_ref);
            horse.mounted_entity = entity;
            horse.mounted_cell_id = current_cell_id;
            horse.ride.rebind = 0.;
        }
    }
}

/// The same controller gate is used for planning, separation and swept steering.
pub fn package_controls(script: Option<&ScriptState>, id: FormId) -> (bool, bool) {
    let ridden = mounted(script);
    script
        .and_then(|s| s.rt.as_ref())
        .map_or((false, false), |rt| {
            let extra = rt.game.extra.get(&id);
            let frozen = ridden == Some(id)
                || rt.game.ai_off(id)
                || rt.game.oblivion_world.dlc.staff.frozen_actors.contains(&id)
                || extra.is_some_and(|e| e.restrained || e.unconscious);
            let run = rt.game.oblivion_scripts.force_run_actors.contains(&id);
            (frozen, run)
        })
}

/// The seated caster still obeys the normal control and effect locks.
pub fn cast_allowed(script: Option<&ScriptState>, paralyzed: bool) -> bool {
    !paralyzed
        && !script
            .and_then(|s| s.rt.as_ref())
            .is_some_and(|rt| rt.game.player.controls_disabled[1])
}

/// A rider's own mount must not consume the strike or ray at its origin.
/// Retain walls and all other actors, including other mounts.
pub(crate) fn attack_filter(mount: Option<u32>) -> fnv_phys::Filter {
    let mut filter = fnv_phys::Filter {
        exclude_layers: fnv_phys::layers::shot_ignores(),
        ..Default::default()
    };
    if let Some(id) = mount {
        filter.exclude.extend([
            fnv_phys::Key::Actor(id),
            fnv_phys::Key::Character(id),
            fnv_phys::Key::Ref(id),
        ]);
    }
    filter
}

/// Resolve the first touch target using the live activation ray.
pub fn touch_target(
    phys: &mut PhysState,
    eye: [f32; 3],
    dir: [f32; 3],
    script: Option<&ScriptState>,
) -> Option<FormId> {
    touch_hit(phys, eye, dir, script).map(|(target, _)| target)
}

pub fn touch_hit(
    phys: &mut PhysState,
    eye: [f32; 3],
    dir: [f32; 3],
    script: Option<&ScriptState>,
) -> Option<(FormId, crate::magic_contact::Contact)> {
    let mount = mounted(script).map(|id| id.0);
    let mut filter = attack_filter(mount);
    let reach = fnv_game::oblivion_magic::DEFAULT_TOUCH_REACH
        + if mount.is_some() { (-dir[2]).max(0.0) * 45.0 } else { 0.0 };
    loop {
        let hit = phys.ray(eye, dir, reach, filter.clone())?;
        match hit.owner {
            fnv_phys::Owner::Actor {
                form_id,
                layer: fnv_phys::layers::DEAD_BIP,
                ..
            } => {
                filter.exclude.push(fnv_phys::Key::Actor(form_id));
            }
            fnv_phys::Owner::Actor { form_id, .. } | fnv_phys::Owner::Ref { form_id, .. }
                if form_id != FormId::PLAYER_REF.0 =>
            {
                return Some((FormId(form_id), crate::magic_contact::Contact::from_hit(&hit)));
            }
            fnv_phys::Owner::Character { id }
                if id != FormId::PLAYER_REF.0 && Some(id) != mount =>
            {
                let dead = script
                    .and_then(|s| s.rt.as_ref())
                    .is_some_and(|rt| rt.game.is_dead(FormId(id)));
                if dead {
                    filter.exclude.push(fnv_phys::Key::Character(id));
                    continue;
                }
                return Some((FormId(id), crate::magic_contact::Contact::from_hit(&hit)));
            }
            fnv_phys::Owner::Character { id } if id == FormId::PLAYER_REF.0 => {
                filter.exclude.push(fnv_phys::Key::Character(id));
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attack_filter_excludes_shot_ignores_and_mount() {
        let mount = 0x0003_2BF5;
        let f = attack_filter(Some(mount));
        assert!(f.exclude_layers.contains(fnv_phys::layers::TRIGGER));
        assert!(f.exclude_layers.contains(fnv_phys::layers::NON_COLLIDABLE));
        assert!(f.exclude_layers.contains(fnv_phys::layers::TRANSPARENT));
        assert!(f.exclude_layers.contains(fnv_phys::layers::WATER));
        assert!(f.exclude.contains(&fnv_phys::Key::Actor(mount)));
        assert!(f.exclude.contains(&fnv_phys::Key::Character(mount)));
        assert!(f.exclude.contains(&fnv_phys::Key::Ref(mount)));
    }

    #[test]
    fn touch_hit_resolves_living_character_capsule_and_skips_mount() {
        let mut phys = PhysState::default();
        let creature = 0x0005_0001;
        let params = fnv_phys::CharacterParams {
            radius: 18.0,
            height: 44.0,
            ..Default::default()
        };
        let _c = phys.world.add_character(creature, params, [0.0, 50.0, 0.0]);
        let eye: [f32; 3] = [0.0, 0.0, 121.0];
        let target: [f32; 3] = [0.0, 50.0, 22.0];
        let dx = target[0] - eye[0];
        let dy = target[1] - eye[1];
        let dz = target[2] - eye[2];
        let len = (dx * dx + dy * dy + dz * dz).sqrt();
        let dir = [dx / len, dy / len, dz / len];
        let hit = touch_hit(&mut phys, eye, dir, None);
        assert_eq!(hit.map(|(id, _)| id), Some(FormId(creature)));
    }
}
