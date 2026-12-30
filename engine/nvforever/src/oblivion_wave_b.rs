use super::*;

pub(super) fn drawn(sig: &[u8; 4]) -> bool {
    nvf_assets::data::oblivion_game() && fnv_world::placed::oblivion_placed::drawable(sig)
}

pub(super) fn leveled(sig: &[u8; 4]) -> bool {
    sig == b"LVLC" && nvf_assets::data::oblivion_game()
}

pub(super) fn water(
    commands: &mut Commands,
    cell_e: Entity,
    world: &WorldData,
    c: &fnv_world::Cell,
    models: &mut ModelCtx,
    water: &mut WaterCtx,
    stats: &mut StreamStats,
) {
    let Some((height, wid)) = nvf_play::phys::oblivion_water::surface(c) else { return };
    let Some(mat) = water_material(world, wid, false, false, None, models, water) else { return };
    // [design] One cached plane, padded by half a grid square on each side.
    let mut lo = Vec2::splat(f32::INFINITY);
    let mut hi = -lo;
    for &id in &c.refs {
        if let Some(p) = world.index.placement(world.lo, world.schema, id) {
            let xy = Vec3::from_array(p.position).truncate();
            if xy.is_finite() {
                lo = lo.min(xy);
                hi = hi.max(xy);
            }
        }
    }
    if !lo.is_finite() {
        lo = Vec2::ZERO;
        hi = lo;
    }
    let center = (lo + hi) * 0.5;
    let scale = Vec2::ONE + (hi - lo) / CELL_SIZE;
    commands.entity(cell_e).with_child((
        Mesh3d(water.plane(&mut models.meshes)),
        MeshMaterial3d(mat),
        Transform::from_translation(center.extend(height)).with_scale(scale.extend(1.0)),
        bevy::camera::visibility::RenderLayers::layer(crate::reflection::WATER_LAYER),
    ));
    stats.water_planes += 1;
}
