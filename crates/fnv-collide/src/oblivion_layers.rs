//! [documented: schemas/nif/havok.json, OblivionLayer and Fallout3Layer].
//! [design] Translate once before physics filters see the layer. Stairs use static
//! collision, body slots use biped, unknown TES4 categories use unidentified.
pub fn canonical(version: u32, bs_version: u32, id: i64) -> i64 {
    if version > fnv_nif::header::V20_0_0_5 || bs_version >= 16 {
        return id;
    }
    match id {
        19 => 1,
        20 | 21 => id + 10,
        22 | 23 | 32 => 0,
        24..=31 => id + 11,
        33..=56 => 8,
        57 => 15,
        _ => id,
    }
}

#[test]
fn wave_b_fallout_layers_are_unchanged() {
    for id in 0..=255 {
        assert_eq!(canonical(0x1402_0007, 34, id), id);
    }
}
