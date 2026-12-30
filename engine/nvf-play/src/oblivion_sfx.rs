use fnv_sim::FormId;
use fnv_combat::fx::{FxForms, Sound};
use fnv_actor::anim_sounds::ArmourStep;
use fnv_actor::anim_sounds::oblivion::{armour, material};
use fnv_esm::{LoadOrder, Record};
use std::collections::HashMap;

type Sounds = HashMap<String, FormId>;

pub(crate) fn sounds(lo: &LoadOrder) -> Option<Sounds> {
    if lo.plugins.first()?.format != fnv_esm::HeaderFormat::Tes4 {
        return None;
    }
    let mut map = Sounds::new();
    for (&g, defs) in &lo.index {
        let Some(d) = defs.last() else { continue };
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        if &r.header.sig != b"SOUN" || r.header.flags & 32 != 0 {
            continue;
        }
        let Ok(subs) = r.subrecords() else { continue };
        if let Some(s) = subs.iter().find(|s| &s.sig == b"EDID") {
            map.insert(
                String::from_utf8_lossy(&s.data)
                    .trim_end_matches('\0')
                    .to_ascii_lowercase(),
                FormId(g),
            );
        }
    }
    Some(map)
}

fn class(sig: &[u8; 4], id: u32, data: &[u8]) -> &'static str {
    match sig {
        b"ARMO" if armour(data) == Some(ArmourStep::Heavy) => "ArmorHeavy",
        b"ARMO" => "ArmorLight",
        b"CLOT" => "Clothing",
        b"BOOK" if data.first().is_some_and(|b| b & 1 != 0) => "Scroll",
        b"BOOK" => "Book",
        b"KEYM" => "Key",
        b"AMMO" => "Ammo",
        b"ALCH" => "Potion",
        b"SLGM" => "SoulGem",
        b"APPA" => "Apparatus",
        b"INGR" => "Ingredient",
        b"MISC" if id == 15 => "Gold",
        b"MISC" if id == 10 => "Lockpick",
        b"WEAP" => match data.first() {
            Some(0 | 1) => "WeaponBlade",
            Some(2 | 3) => "WeaponBlunt",
            Some(4) => "WeaponStaff",
            Some(5) => "WeaponBow",
            _ => "Generic",
        },
        _ => "Generic",
    }
}

pub(crate) fn item(
    map: &Sounds,
    r: &Record,
    id: u32,
    up: Option<FormId>,
    down: Option<FormId>,
) -> (Option<FormId>, Option<FormId>) {
    let sig = &r.header.sig;
    let field = if sig == b"ARMO" { b"BMDT" } else { b"DATA" };
    let subs = r.subrecords().unwrap_or_default();
    let kind = class(
        sig,
        id,
        subs.iter()
            .find(|s| &s.sig == field)
            .map_or(&[], |s| s.data.as_slice()),
    );
    let find = |suffix: &str| {
        map.get(&format!("ITM{kind}{suffix}").to_ascii_lowercase())
            .or_else(|| map.get(&format!("itmgeneric{suffix}")))
            .copied()
    };
    (up.or_else(|| find("up")), down.or_else(|| find("down")))
}

fn collision(code: u32, hard: bool) -> String {
    let mat = match material(code).0 {
        1 => "cloth",
        2 | 14 => "earth",
        3 => "glass",
        4 => "grass",
        5 | 11 => "metal",
        6 | 7 => "organic",
        8 => "water",
        9 | 12 => "wood",
        13 => "chain",
        _ => "stone",
    };
    let weight = if matches!(mat, "organic" | "chain") {
        ""
    } else if hard {
        r"\heavy"
    } else {
        r"\light"
    };
    format!(r"fx\phy\genericcollisions\{mat}{weight}")
}

pub(crate) fn knock(map: &Sounds, code: Option<u32>, hard: bool) -> Option<FormId> {
    if !nvf_assets::data::oblivion_game() {
        return None;
    }
    map.get(&collision(code.unwrap_or(2), hard)).copied()
}

// Register before Sfx launches its folder index so each playback picks a fresh take.
pub(crate) fn register(forms: &mut FxForms) {
    let mut next = 0xfffe_0000;
    let mut names: std::collections::HashSet<_> = forms
        .sounds
        .values()
        .filter_map(|s| Some(s.edid.as_ref()?.to_ascii_lowercase()))
        .collect();
    let mut add = |name: String, path: String| {
        if !names.insert(name.to_ascii_lowercase()) {
            return;
        }
        while forms.sounds.contains_key(&FormId(next)) {
            next += 1
        }
        forms.sounds.insert(
            FormId(next),
            Sound {
                edid: Some(name),
                file: Some(path),
                min_distance: 100.,
                max_distance: 1600.,
                ..Default::default()
            },
        );
    };
    for mat in [
        "Stone",
        "Earth",
        "Grass",
        "Metal",
        "Snow",
        "Water",
        "Wood",
        "ArmorHeavy",
        "ArmorLight",
    ] {
        let dir = format!(r"fx\fst\{}", mat.to_ascii_lowercase());
        add(format!("FST{mat}"), dir.clone());
        add(format!("FST{mat}Sneak"), format!(r"{dir}\sneak"));
        if !mat.starts_with("Armor") {
            add(format!("FST{mat}Land"), format!("{dir}land"));
        }
    }
    if forms.impact_sets.is_empty() {
        for code in 0..15 {
            for hard in [false, true] {
                let path = collision(code, hard);
                add(path.clone(), path);
            }
        }
    }
}

#[test]
fn oblivion_items() {
    assert_eq!(class(b"ARMO", 0, &[0, 0, 128]), "ArmorHeavy");
    assert_eq!(class(b"ARMO", 0, &[0; 4]), "ArmorLight");
    assert_eq!(class(b"MISC", 15, &[]), "Gold");
    assert_eq!(class(b"WEAP", 0, &[5]), "WeaponBow");
    assert_eq!(class(b"ALCH", 0, &[]), "Potion");
}

#[test]
fn oblivion_archive_pools() {
    let mut forms = FxForms::default();
    register(&mut forms);
    for (name, file) in [
        (
            "FSTStoneLand",
            r"sound\fx\fst\stoneland\fst_stoneland_01.wav",
        ),
        (
            "FSTArmorHeavy",
            r"sound\fx\fst\armorheavy\fst_armorheavy_01.wav",
        ),
        (
            &collision(20, true),
            r"sound\fx\phy\genericcollisions\metal\heavy\phy_metal_h_01.wav",
        ),
    ] {
        let snd = forms
            .sounds
            .values()
            .find(|s| s.edid.as_deref() == Some(name))
            .unwrap();
        let folder = crate::sfx::folder_of(&crate::sfx::sound_path(snd.file.as_deref().unwrap())).unwrap();
        assert_eq!(crate::sfx::folder_index(vec![file.into()])[&folder], [file]);
    }
}
