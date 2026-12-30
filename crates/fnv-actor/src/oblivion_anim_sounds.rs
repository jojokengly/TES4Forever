use super::{ArmourStep, Gait};

pub fn material(code: u32) -> (u32, bool) {
    match code {
        0..=14 => (code, false),
        15..=29 => (code - 15, true),
        _ => (0, false),
    }
}

pub fn surface(code: u32) -> (&'static str, bool) {
    let (m, stairs) = material(code);
    let surface = match m {
        1 | 2 | 6 | 7 => "Earth",
        4 => "Grass",
        5 | 11 | 13 => "Metal",
        8 => "Water",
        9 | 12 => "Wood",
        14 => "Snow",
        _ => "Stone",
    };
    (surface, stairs)
}

pub fn armour(data: &[u8]) -> Option<ArmourStep> {
    Some(if data.get(2)? & 0x80 != 0 {
        ArmourStep::Heavy
    } else {
        ArmourStep::Light
    })
}

// Walk, run and takeoff share the ordinary pool. Landing has a separate directory.
pub fn cue(family: &str, gait: Gait, landing: bool) -> String {
    let family = match family {
        "Dirt" => "Earth",
        "ConcSolid" => "Stone",
        f => f,
    };
    let suffix = if landing {
        "Land"
    } else if gait == Gait::Sneak {
        "Sneak"
    } else {
        ""
    };
    format!("FST{family}{suffix}")
}

pub fn armour_cue(step: ArmourStep, gait: Gait) -> String {
    cue(if step == ArmourStep::Heavy { "ArmorHeavy" } else { "ArmorLight" }, gait, false)
}

pub fn step_cue(family: &str, gait: Gait, swimming: bool) -> String {
    if swimming { "FSTWaterSwim".into() } else { cue(family, gait, false) }
}

#[test]
fn oblivion_stairs_repeat_the_base_materials() {
    assert_eq!(surface(14), ("Snow", false));
    for i in 0..15 {
        assert_eq!(surface(i + 15), (surface(i).0, true));
    }
    assert_eq!(super::footstep_family(64), ("ConcSolid", true));
    assert_eq!(cue("Snow", Gait::Run, true), "FSTSnowLand");
    assert_eq!(armour(&[0, 0, 128]), Some(ArmourStep::Heavy));
}
