//! Native Oblivion 3D combat visual consumers (`nvforever` WorldRoot/ShieldHold host bridge).
//!
//! Pure types, arrow/spark math, standalone systems, and unit tests live in `nvf_oblivion::combat_render`.

use bevy::camera::visibility::{NoFrustumCulling, RenderLayers};
use bevy::light::NotShadowCaster;
use bevy::prelude::*;
use fnv_combat::oblivion::{bow_draw_tension, is_verified_arrow_nif, OblivionWeaponKind, BOW_FULL_DRAW_SECS};
use fnv_sim::FormId;
use nvf_assets::model::ModelCtx;
use nvf_assets::nif_material::NifMaterial;
use nvf_assets::GameData;
use nvf_play::control::{PlayerControl, Pov};
use nvf_oblivion::oblivion_combat::{
    OblivionArrowImpact, OblivionArrowSpawnRequest, OblivionCombatState,
    OblivionShieldSparkRequest, MAX_ARROW_FLIGHT_SECS,
};
use nvf_play::player::Player;
use nvf_play::sfx::SfxSet;
use nvf_play::PlaySet;

use crate::lights::{display_color, lumens};
use crate::sky::light_unit;
use crate::world::WorldRoot;

pub use nvf_oblivion::combat_render::*;

#[derive(Component)]
struct ArrowWorldMaterial(Handle<NifMaterial>);

#[derive(Component, Default)]
pub(crate) struct FirstBow {
    mesh: Option<Handle<Mesh>>,
    base: Vec<[f32; 3]>,
    offsets: Vec<[f32; 3]>,
    string: Option<(f32, f32)>,
    last: f32,
}

pub(crate) fn draw_fraction(seconds: f32) -> f32 {
    (seconds / BOW_FULL_DRAW_SECS).clamp(0.0, 1.0)
}

// Keep a private vertex buffer. A bow in the world or portrait may share the
// model cache entry and must never deform with the first-person instance.
pub(crate) fn bind_bow(
    commands: &mut Commands,
    models: &mut ModelCtx,
    path: &str,
    holder: Entity,
    shape: Entity,
    source: &Handle<Mesh>,
) {
    let Some(bytes) = models.data.read(path) else { return };
    let Ok(file) = fnv_nif::NifFile::parse(&bytes, Some(&models.data.schema)) else { return };
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &models.data.schema);
    let source_mesh = models.meshes.get(source);
    let readable_verts = source_mesh.and_then(mesh_vertex_count_if_readable);
    for morph in fnv_nif::anim::geom_morphers(&file, &dec) {
        let Some(base) = morph.morphs.first() else { continue };
        let Some(delta) = morph.morphs.iter().find(|m| m.name.as_deref() == Some("BowMorph")) else { continue };
        if delta.vectors.len() != base.vectors.len() {
            continue;
        }
        // The centre of the string travels furthest along -X. This varies
        // across the eight stock bow meshes (25.29 to 29.02 units).
        let string = base.vectors.iter().zip(&delta.vectors)
            .min_by(|a, b| a.1[0].total_cmp(&b.1[0]))
            .map(|(p, d)| (p[0], d[0]));
        let handle = if readable_verts == Some(base.vectors.len()) {
            source_mesh.cloned().map(|mut mesh| {
                mesh.asset_usage = bevy::asset::RenderAssetUsages::all();
                let handle = models.meshes.add(mesh);
                commands.entity(shape).insert((Mesh3d(handle.clone()), NoFrustumCulling));
                handle
            })
        } else {
            None
        };
        commands.entity(holder).insert(FirstBow {
            mesh: handle, string, base: base.vectors.clone(), offsets: delta.vectors.clone(), last: -1.0,
        });
        break;
    }
}

#[allow(clippy::too_many_arguments)]
fn pose_first_bow(
    mut commands: Commands,
    mut bows: Query<(Entity, &mut FirstBow)>,
    state: Option<Res<OblivionCombatState>>,
    control: Option<Res<PlayerControl>>,
    mut meshes: ResMut<Assets<Mesh>>,
    nocked: Res<NockedBowArrow>,
    children: Query<&Children>,
    mut arrows: Query<(&mut Transform, &ChildOf)>,
    mut shapes: Query<(&mut MeshMaterial3d<NifMaterial>, &ArrowWorldMaterial)>,
    mut materials: ResMut<Assets<NifMaterial>>,
    world: Query<Entity, With<WorldRoot>>,
) {
    let seconds = state.as_deref().and_then(|s| s.bow_draw_secs);
    let fraction = seconds.map_or(0.0, draw_fraction);
    let first = control.as_deref().is_none_or(|c| c.pov == Pov::First && c.portrait.is_none());
    let Ok((holder, mut bow)) = bows.single_mut() else { return };
    if fraction != bow.last {
        if let Some(mut mesh) = bow.mesh.as_ref().and_then(|h| meshes.get_mut(h)) {
            if mesh_can_mutate_vertices(&mesh) {
                let positions: Vec<_> = bow.base.iter().zip(&bow.offsets).map(|(&p, &d)| {
                    (Vec3::from(p) + fraction * Vec3::from(d)).to_array()
                }).collect();
                mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
            }
        }
        bow.last = fraction;
    }
    let Some(arrow) = nocked.entity else { return };
    let Ok((mut tr, parent)) = arrows.get_mut(arrow) else { return };
    if first {
        // The arrow origin is the tip. Keep the tail on the moving string
        // and pass the shaft just above the grip on the right of the riser.
        let (rest, travel) = bow.string.unwrap_or((-15.62, -28.13));
        let tail = Vec3::X * (rest + travel * fraction);
        let shaft = (Vec3::new(0.0, 3.0, 1.8) - tail).normalize_or(Vec3::X);
        tr.translation = tail + shaft * 46.56;
        tr.rotation = Quat::from_rotation_arc(Vec3::Y, shaft);
    }
    let Ok(root) = world.single() else { return };
    let desired = if first { holder } else { root };
    if parent.parent() == desired {
        return;
    }
    commands.entity(arrow).insert(ChildOf(desired));
    if let Ok(parts) = children.get(arrow) {
        for child in parts.iter() {
            if let Ok((mut mat, original)) = shapes.get_mut(child) {
                if first {
                    mat.0 = crate::player_body::arms_material(&mut materials, &original.0);
                    commands.entity(child).insert(RenderLayers::layer(crate::sky::ARMS_LAYER));
                } else {
                    mat.0 = original.0.clone();
                    commands.entity(child).remove::<RenderLayers>();
                }
            }
        }
    }
}

/// Plugin wiring Oblivion combat message consumers (arrow NIFs, stuck arrows,
/// shield spark lights, `.kf` animation queue, SFX forwarding, and shield block
/// pose sync). Strictly gated on [`nvf_assets::data::oblivion_game`].
pub struct OblivionCombatRenderPlugin;

/// Currently nocked (drawn) arrow entity held on the player's bow before release (`T113 P0 R34`).
#[derive(Resource, Debug, Default)]
pub struct NockedBowArrow {
    pub entity: Option<Entity>,
    pub ammo_id: Option<FormId>,
    pub nif_path: String,
}

impl Plugin for OblivionCombatRenderPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(nvf_oblivion::OblivionFlipAnimPlugin);
        app.init_resource::<ActiveArrowEntities>()
            .init_resource::<PendingOblivionCombatAnims>()
            .init_resource::<NockedBowArrow>()
            .add_systems(
                Update,
                (
                    handle_arrow_spawns,
                    sync_nocked_bow_arrow.run_if(crate::pilot_frame::first_substep),
                    pose_first_bow.run_if(crate::pilot_frame::first_substep),
                    handle_arrow_impacts,
                    step_flying_arrows,
                    age_stuck_arrows,
                    spawn_shield_sparks,
                    age_shield_sparks,
                )
                    .chain()
                    .after(PlaySet::Activation)
                    .run_if(nvf_assets::data::oblivion_game)
                    .run_if(resource_exists::<GameData>),
            )
            .add_systems(
                Update,
                (
                    queue_oblivion_anims,
                    forward_oblivion_combat_sfx,
                    sync_player_shield_block_pose.run_if(crate::pilot_frame::first_substep),
                )
                    .after(PlaySet::Activation)
                    .before(SfxSet)
                    .run_if(nvf_assets::data::oblivion_game),
            );
    }
}

fn spawn_real_arrow_nif(
    commands: &mut Commands,
    models: &mut ModelCtx,
    world_root: Entity,
    nif_path: &str,
    pos: [f32; 3],
    vel: Vec3,
) -> Option<Entity> {
    if !is_verified_arrow_nif(nif_path) {
        warn!("oblivion combat render: rejected unverified arrow NIF path {nif_path}");
        return None;
    }
    let path = fnv_actor::resolve::mesh_path(nif_path);
    let Some(pm) = models.model(&path) else {
        warn!("oblivion combat render: failed to load arrow NIF {path}");
        return None;
    };
    let place = Transform::from_translation(Vec3::from_array(pos))
        .with_rotation(arrow_flight_rotation(vel));
    // Oblivion `AMMO.MODL` NIFs (`arrow.nif`) bundle both the flying `Arrow:0` shaft and the
    // hip `ArrowQuiver` container; spawn only the flying arrow shapes so arrows fly cleanly.
    let has_non_quiver = pm.shapes.iter().any(|s| {
        let is_q = |n: &str| n.to_ascii_lowercase().contains("quiver");
        !s.name.as_deref().is_some_and(is_q) && !s.ancestors.iter().any(|a| is_q(a))
    });
    if !has_non_quiver {
        return Some(crate::shot_fx::spawn_model(commands, world_root, &pm, place));
    }
    let holder = commands
        .spawn((place, Visibility::Inherited, ChildOf(world_root)))
        .id();
    for s in &pm.shapes {
        let is_q = |n: &str| n.to_ascii_lowercase().contains("quiver");
        if s.name.as_deref().is_some_and(is_q) || s.ancestors.iter().any(|a| is_q(a)) {
            continue;
        }
        let shape_e = commands
            .spawn((
                Mesh3d(s.mesh.clone()),
                MeshMaterial3d(s.material.clone()),
                ArrowWorldMaterial(s.material.clone()),
                Transform::from_matrix(Mat4::from(s.transform)),
                Visibility::Inherited,
                NotShadowCaster,
            ))
            .id();
        commands.entity(holder).add_child(shape_e);
    }
    Some(holder)
}

/// Drives the visible nocked arrow pose in 1P/3P from active `bow_draw_secs` BEFORE release
/// (`T113 P0 R34`). Transfers cleanly into flight when `handle_arrow_spawns` consumes the release.
#[allow(clippy::too_many_arguments)]
fn sync_nocked_bow_arrow(
    mut commands: Commands,
    state: Option<Res<OblivionCombatState>>,
    player: Option<Res<Player>>,
    control: Option<Res<PlayerControl>>,
    mut models: ModelCtx,
    mut nocked: ResMut<NockedBowArrow>,
    mut transforms: Query<&mut Transform>,
    root: Query<Entity, With<WorldRoot>>,
) {
    let Ok(world_root) = root.single() else {
        return;
    };
    let (Some(state), Some(player)) = (state.as_deref(), player.as_deref()) else {
        if let Some(e) = nocked.entity.take() {
            commands.entity(e).try_despawn();
        }
        nocked.ammo_id = None;
        nocked.nif_path.clear();
        return;
    };
    let draw_secs = state.bow_draw_secs;
    let is_bow = state.active_weapon_kind() == OblivionWeaponKind::Bow;
    let ammo = state.ammo.as_ref().filter(|a| a.count > 0);
    let (Some(draw_secs), true, Some(ammo)) = (draw_secs, is_bow, ammo) else {
        if let Some(e) = nocked.entity.take() {
            commands.entity(e).try_despawn();
        }
        nocked.ammo_id = None;
        nocked.nif_path.clear();
        return;
    };

    let norm_path = normalize_arrow_nif(&ammo.nif_path);
    let tension = bow_draw_tension(draw_secs, BOW_FULL_DRAW_SECS);
    let look = player.look_dir();
    let eye = player.eye();
    let first_person = control.as_deref().is_none_or(|c| c.pov == Pov::First);

    // Position the nocked arrow shaft aligned with the sight line, pulling smoothly backward with draw tension.
    let fwd_vec = Vec3::from_array(look).normalize_or(Vec3::Y);
    let world_up = Vec3::Z;
    let right_vec = fwd_vec.cross(world_up).normalize_or(Vec3::X);
    let up_vec = right_vec.cross(fwd_vec).normalize_or(Vec3::Z);
    let pull_back = tension * 12.0;
    let pos_arr = if first_person {
        let p = Vec3::from_array(eye)
            + fwd_vec * (30.0 - pull_back)
            + right_vec * 2.5
            - up_vec * 2.2;
        p.to_array()
    } else {
        let p = Vec3::from_array(eye)
            + fwd_vec * (34.0 - pull_back)
            + right_vec * 10.0
            - up_vec * 10.0;
        p.to_array()
    };

    if nocked.entity.is_none_or(|e| !transforms.contains(e)) || nocked.ammo_id != Some(ammo.form_id) || nocked.nif_path != norm_path {
        if let Some(prev) = nocked.entity.take() {
            commands.entity(prev).try_despawn();
        }
        nocked.ammo_id = Some(ammo.form_id);
        nocked.nif_path = norm_path;
        nocked.entity = spawn_real_arrow_nif(
            &mut commands,
            &mut models,
            world_root,
            &ammo.nif_path,
            pos_arr,
            fwd_vec,
        );
    } else if let Some(e) = nocked.entity {
        if let Ok(mut tr) = transforms.get_mut(e) {
            tr.translation = Vec3::from_array(pos_arr);
            tr.rotation = arrow_flight_rotation(fwd_vec);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_arrow_spawns(
    originals: Query<&ArrowWorldMaterial>,
    mut commands: Commands,
    mut spawns: MessageReader<OblivionArrowSpawnRequest>,
    children: Query<&Children>,
    mut models: ModelCtx,
    mut active: ResMut<ActiveArrowEntities>,
    mut nocked: ResMut<NockedBowArrow>,
    mut transforms: Query<&mut Transform>,
    root: Query<Entity, With<WorldRoot>>,
) {
    let Ok(world_root) = root.single() else {
        spawns.clear();
        return;
    };
    for req in spawns.read() {
        let vel = Vec3::from_array(req.velocity);
        let norm_path = normalize_arrow_nif(&req.nif_path);
        // Transfer the currently nocked arrow entity cleanly into flight ONCE (no duplicate spawn!).
        let reused_entity = if nocked.ammo_id == Some(req.ammo_id) && nocked.nif_path == norm_path {
            let e = nocked.entity.take().filter(|&e| transforms.contains(e));
            nocked.ammo_id = None;
            nocked.nif_path.clear();
            if let Some(ent) = e {
                commands.entity(ent).insert(ChildOf(world_root));
                if let Ok(shapes) = children.get(ent) {
                    for child in shapes.iter() {
                        if let Ok(original) = originals.get(child) {
                            commands.entity(child).insert(MeshMaterial3d(original.0.clone())).remove::<RenderLayers>();
                        }
                    }
                }
                if let Ok(mut tr) = transforms.get_mut(ent) {
                    tr.translation = Vec3::from_array(req.origin);
                    tr.rotation = arrow_flight_rotation(vel);
                }
            }
            e
        } else {
            None
        };
        let Some(entity) = reused_entity.or_else(|| {
            spawn_real_arrow_nif(&mut commands, &mut models, world_root, &req.nif_path, req.origin, vel)
        }) else {
            continue;
        };
        active.in_flight.push(ActiveArrowEntity {
            entity,
            ammo_id: req.ammo_id,
            nif_path: norm_path,
            pos: req.origin,
            vel: req.velocity,
            age_secs: 0.0,
        });
        info!(
            "oblivion combat render: spawned arrow NIF {} (ammo={}, transferred={})",
            req.nif_path,
            req.ammo_id,
            reused_entity.is_some()
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_arrow_impacts(
    mut commands: Commands,
    mut impacts: MessageReader<OblivionArrowImpact>,
    mut models: ModelCtx,
    mut active: ResMut<ActiveArrowEntities>,
    mut phys: Option<ResMut<nvf_play::phys::PhysState>>,
    mut actor_effects: Option<ResMut<nvf_oblivion::oblivion_magic::OblivionMagicActorEffects>>,
    mut transforms: Query<&mut Transform>,
    root: Query<Entity, With<WorldRoot>>,
) {
    let world_root = root.single().ok();
    for req in impacts.read() {
        // Apply Havok impulse to struck loose clutter (e.g. knocking Welkynd & Varla stones off pedestals!).
        if let (Some(target_raw), Some(p)) = (req.target, phys.as_deref_mut()) {
            let imp = [0.0, 0.0, 120.0];
            let _ = p.world.push_ref(target_raw, req.position, imp, 320.0);
        }
        // P1-11: Commit Marksman Expert/Master paralysis result onto the live target.
        if req.paralyzed {
            if let (Some(target_raw), Some(ae)) = (req.target, actor_effects.as_deref_mut()) {
                let entry = ae.paralyzed.entry(fnv_sim::FormId(target_raw)).or_insert(0.0);
                *entry = entry.max(5.0);
                info!("oblivion combat render: arrow paralyzed actor 0x{target_raw:08X} (5.0s)");
            }
        }
        let norm_path = normalize_arrow_nif(&req.nif_path);
        let matched_idx = active
            .in_flight
            .iter()
            .enumerate()
            .filter(|(_, a)| a.ammo_id == req.ammo_id && a.nif_path == norm_path)
            .min_by(|(_, a), (_, b)| {
                distance_sq(a.pos, req.position)
                    .partial_cmp(&distance_sq(b.pos, req.position))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i);

        if req.placed_ref.is_some() {
            // World-lodged recoverable arrow is now an interactive placed `AMMO` ref
            // (`[E] Take Arrow`); despawn the transient flight visual to avoid duplicates.
            if let Some(idx) = matched_idx {
                let arrow = active.in_flight.remove(idx);
                commands.entity(arrow.entity).try_despawn();
            }
            info!(
                "oblivion combat render: arrow lodged as interactive ref {:?} nif={} pos=({:.1}, {:.1}, {:.1})",
                req.placed_ref, req.nif_path, req.position[0], req.position[1], req.position[2]
            );
            continue;
        }
        let entity = if let Some(idx) = matched_idx {
            let arrow = active.in_flight.remove(idx);
            if let Ok(mut tr) = transforms.get_mut(arrow.entity) {
                tr.translation = Vec3::from_array(req.position);
                tr.rotation = arrow_flight_rotation(Vec3::from_array(arrow.vel));
            }
            Some(arrow.entity)
        } else if let Some(wr) = world_root {
            spawn_real_arrow_nif(
                &mut commands,
                &mut models,
                wr,
                &req.nif_path,
                req.position,
                Vec3::new(0.0, 1.0, -0.35),
            )
        } else {
            None
        };

        if let Some(entity) = entity {
            active.stuck.push(StuckArrowEntity {
                entity,
                ammo_id: req.ammo_id,
                nif_path: norm_path,
                position: req.position,
                age_secs: 0.0,
            });
            for old in enforce_stuck_arrow_cap(&mut active.stuck, MAX_STUCK_ARROWS) {
                commands.entity(old).try_despawn();
            }
        }
        info!(
            "oblivion combat render: arrow impact nif={} target={:?} pos=({:.1}, {:.1}, {:.1}) recoverable={}",
            req.nif_path, req.target, req.position[0], req.position[1], req.position[2], req.recoverable
        );
    }
}

fn step_flying_arrows(
    mut commands: Commands,
    time: Res<Time>,
    mut active: ResMut<ActiveArrowEntities>,
    mut transforms: Query<&mut Transform>,
) {
    let dt = time.delta_secs();
    if dt <= 0.0 || !dt.is_finite() {
        return;
    }
    let max_age = MAX_ARROW_FLIGHT_SECS + 1.0;
    let mut keep = Vec::with_capacity(active.in_flight.len());
    for mut arrow in active.in_flight.drain(..) {
        let (next_pos, next_vel, rot) = step_arrow_state(arrow.pos, arrow.vel, dt);
        arrow.pos = next_pos;
        arrow.vel = next_vel;
        arrow.age_secs += dt;
        if arrow.age_secs >= max_age {
            commands.entity(arrow.entity).try_despawn();
            continue;
        }
        if let Ok(mut tr) = transforms.get_mut(arrow.entity) {
            tr.translation = Vec3::from_array(next_pos);
            tr.rotation = rot;
        }
        keep.push(arrow);
    }
    active.in_flight = keep;
}


fn spawn_shield_sparks(
    mut commands: Commands,
    mut sparks: MessageReader<OblivionShieldSparkRequest>,
    root: Query<Entity, With<WorldRoot>>,
) {
    let Ok(world_root) = root.single() else {
        sparks.clear();
        return;
    };
    let color = display_color([1.0, 0.88, 0.60]);
    let unit = light_unit();
    for req in sparks.read() {
        let (brightness, range, life_secs) = spark_spec(req.heavy, req.bash);
        let full_intensity = lumens(brightness, unit);
        commands.spawn((
            PointLight {
                color,
                intensity: full_intensity,
                range,
                radius: 6.0,
                shadow_maps_enabled: false,
                ..default()
            },
            ShieldSparkLight {
                full_intensity,
                age_secs: 0.0,
                life_secs,
            },
            Transform::from_translation(Vec3::from_array(req.at)),
            ChildOf(world_root),
        ));
        info!(
            "oblivion combat render: shield spark at=({:.1}, {:.1}, {:.1}) heavy={} bash={}",
            req.at[0], req.at[1], req.at[2], req.heavy, req.bash
        );
    }
}


fn sync_player_shield_block_pose(
    control: Option<Res<PlayerControl>>,
    state: Option<Res<OblivionCombatState>>,
    mut holds: Query<&mut crate::weapons::ShieldHold, With<PlayerShield>>,
    mut transforms: Query<&mut Transform>,
) {
    let Some(state) = state else {
        return;
    };
    let raised = state.blocking && state.shield_is_active_for_combat() && control.as_deref().is_none_or(|c| c.portrait.is_none());
    for mut hold in &mut holds {
        crate::weapons::set_oblivion_shield_blocking(&mut hold, raised, &mut transforms);
    }
}

