//! TES4 interior CELL water shared by physics, rendering and fog.
use fnv_world::Cell;

pub fn surface(cell: &Cell) -> Option<(f32, u32)> {
    // [hypothesis] DefaultWater when XCWT is absent or null.
    let water = cell.water_type.filter(|&id| id != 0).unwrap_or(0x18);
    cell.is_interior().then_some(())?;
    Some((cell.water_surface(None)?, water))
}

#[test]
fn wave_b_interior_water() {
    let mut cell = Cell { data_flags: 3, water_height: Some(-35.0), ..Default::default() };
    assert_eq!(surface(&cell), Some((-35.0, 0x18)));
    cell.water_type = Some(42);
    assert_eq!(surface(&cell), Some((-35.0, 42)));
    for flags in [0, 1, 2] {
        cell.data_flags = flags;
        assert_eq!(surface(&cell), None);
    }
    cell.data_flags = 3;
    for height in [None, Some(f32::NAN), Some(f32::MAX)] {
        cell.water_height = height;
        assert_eq!(surface(&cell), None);
    }
}
