//! TES4 ground models and additional drawable base records.
pub fn drawable(sig: &[u8; 4]) -> bool {
    matches!(sig, b"FLOR" | b"INGR" | b"CLOT" | b"APPA" | b"SGST" | b"SLGM" | b"LVLC")
}

// [documented: UESP TES4 Mod File Format, CLOT, MOD2 male world model].
pub(super) fn model_sub(sig: &[u8; 4], clothing: bool) -> Option<&'static [u8; 4]> {
    if clothing { Some(b"MOD2") } else { super::world_model_sub(sig) }
}

#[test]
fn wave_b_ground_models() {
    assert_eq!(model_sub(b"CLOT", true), Some(b"MOD2"));
    assert_eq!(model_sub(b"CLOT", false), None);
    for sig in [b"CLOT", b"APPA", b"SGST", b"SLGM", b"LVLC"] {
        assert!(drawable(sig));
    }
    assert!(!drawable(b"QUST"));
}
