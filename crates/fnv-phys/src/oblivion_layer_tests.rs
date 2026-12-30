use super::*;

#[test]
fn wave_b_movement_filters() {
    let layer = |id| fnv_collide::nif::oblivion_layers::canonical(0x1400_0005, 11, id) as u8;
    let ignore = character_ignores();
    assert!(!ignore.contains(layer(19)));
    assert!(ignore.contains(DEBRIS_SMALL));
    assert_eq!(layer(26), LINE_OF_SIGHT);
    for id in 24..=31 {
        assert!(ignore.contains(layer(id)));
    }
    for id in 33..=48 {
        assert_eq!(layer(id), BIPED);
    }
}
