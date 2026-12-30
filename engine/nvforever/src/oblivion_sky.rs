use super::*;

pub(super) fn clouds(data: &GameData, world: Option<&WorldData>) -> Vec<SkyShape> {
    let plane = world
        .and_then(|w| w.index.worldspaces.get(&w.world)?.edid.as_deref())
        .is_some_and(|id| id.to_ascii_lowercase().contains("oblivion"));
    let mut clouds = sky_shapes(data, r"meshes\sky\clouds.nif");
    {
        // Cloud02 (upper) precedes Cloud01 (lower). The Plane supplies only
        // an upper dome, so retain the weather's moving lower cloud sheet.
        if plane {
            if let Some(dome) = sky_shapes(data, r"meshes\sky\clouds_oblivion.nif")
                .into_iter()
                .next()
            {
                if let Some(upper) = clouds.first_mut() {
                    *upper = dome;
                }
            }
        }
        clouds.reverse();
    }
    clouds
}
