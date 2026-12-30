//! TES4 RACE body indices and BMDT slots [hypothesis]. Use only the race's
//! authored tail model and texture, including for custom beast races.
use super::{push_race_part, slot, FormId, Part, RacePart};

pub(super) fn push_body(parts: &mut Vec<Part>, race: FormId, p: &RacePart, covered: u32) {
    let (role, mask) = match p.index {
        0 => ("body:upper_body", slot::UPPER_BODY),
        1 => ("body:lower_body", 1 << 3),
        2 => ("body:hand", 1 << 4),
        3 => ("body:foot", 1 << 5),
        4 => ("body:tail", 1 << 15),
        _ => return,
    };
    if covered & mask == 0 {
        push_race_part(parts, role.into(), race, p, None);
    }
}

/// [design] Average the FGTS-weighted head offset in shader units. Body UVs
/// differ from the head, so only transfer the uniform colour shift.
pub fn mean_tint(pixels: impl Iterator<Item = [f32; 3]>) -> Option<[f32; 3]> {
    let mut sum = [0.0_f64; 3];
    let mut count = 0u64;
    for rgb in pixels {
        if !rgb.iter().all(|v| v.is_finite()) {
            return None;
        }
        for (total, v) in sum.iter_mut().zip(rgb) {
            *total += f64::from(v);
        }
        count += 1;
    }
    (count > 0).then(|| sum.map(|v| (v / count as f64) as f32))
}

/// Samples the neck-collar & lower-jaw region of a TES4 FaceGen `.egt` offset texture
/// (`width × height`) so body skin matches the exact head-to-neck seam color rather than
/// being skewed by hair, eyes, or lips in a full-image mean.
pub fn neck_seam_tint(width: usize, height: usize, pixels: &[[f32; 3]]) -> Option<[f32; 3]> {
    if width == 0 || height == 0 || pixels.len() < width * height {
        return mean_tint(pixels.iter().copied());
    }
    // Oblivion `headhuman.nif` UV maps the lower neck ring across the bottom ~20% rows
    // and central ~60% columns; blend 75% neck collar with 25% lower-cheek skin.
    let y_neck0 = (height * 80) / 100;
    let x0 = (width * 20) / 100;
    let x1 = ((width * 80) / 100).max(x0 + 1).min(width);
    let mut neck_sum = [0.0_f64; 3];
    let mut neck_n = 0u64;
    for y in y_neck0..height {
        for x in x0..x1 {
            let rgb = pixels[y * width + x];
            if !rgb.iter().all(|v| v.is_finite()) {
                return None;
            }
            for k in 0..3 {
                neck_sum[k] += f64::from(rgb[k]);
            }
            neck_n += 1;
        }
    }
    let y_cheek0 = (height * 55) / 100;
    let y_cheek1 = (height * 78) / 100;
    let mut cheek_sum = [0.0_f64; 3];
    let mut cheek_n = 0u64;
    for y in y_cheek0..y_cheek1 {
        for x in x0..x1 {
            let rgb = pixels[y * width + x];
            if !rgb.iter().all(|v| v.is_finite()) {
                return None;
            }
            for k in 0..3 {
                cheek_sum[k] += f64::from(rgb[k]);
            }
            cheek_n += 1;
        }
    }
    if neck_n == 0 {
        return mean_tint(pixels.iter().copied());
    }
    let neck = neck_sum.map(|v| (v / neck_n as f64) as f32);
    if cheek_n == 0 {
        return Some(neck);
    }
    let cheek = cheek_sum.map(|v| (v / cheek_n as f64) as f32);
    Some(std::array::from_fn(|k| neck[k] * 0.75 + cheek[k] * 0.25))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::first_person::head_slots;

    #[test]
    fn equipment_is_only_headgear_in_fallout() {
        assert_eq!(head_slots(true), 3);
        assert_eq!(head_slots(false), 0x17e03);
        for bit in 9..=14 {
            assert_eq!(head_slots(true) & (1 << bit), 0);
            assert_ne!(head_slots(false) & (1 << bit), 0);
        }
    }

    #[test]
    fn beast_tail_uses_race_model_and_icon_unless_replaced() {
        for name in ["argonian", "khajiit"] {
            let p = RacePart {
                index: 4,
                model: Some(format!("{name}.nif")),
                icon: Some(format!("{name}.dds")),
            };
            let mut parts = Vec::new();
            push_body(&mut parts, FormId(1), &p, 0x7fff);
            push_body(&mut parts, FormId(1), &p, 1 << 15);
            assert_eq!(parts.len(), 1);
            assert_eq!(parts[0].role, "body:tail");
            assert!(parts[0].model.ends_with(&format!("{name}.nif")));
            assert!(parts[0]
                .texture
                .as_ref()
                .unwrap()
                .ends_with(&format!("{name}.dds")));
        }
    }

    #[test]
    fn uniform_body_tint_keeps_signed_head_delta() {
        assert_eq!(
            mean_tint([[2., -3., 1.], [0., 1., -1.]].into_iter()),
            Some([1., -1., 0.])
        );
        assert_eq!(mean_tint(std::iter::empty()), None);
        assert_eq!(mean_tint([[f32::NAN; 3]].into_iter()), None);
    }
}
