//! Compiled in nvf-play, where the combat resource and hook registry live.
use super::*;
use serde::Deserialize;
use serde_json::Value;

fn combat_state_to_value(state: &OblivionCombatState) -> Result<Value, serde_json::Error> {
    serde_json::from_slice(&serde_json::to_vec(state)?)
}

fn combat_state_from_slice(bytes: &[u8]) -> Result<OblivionCombatState, serde_json::Error> {
    serde_json::from_slice(bytes)
}

fn combat_state_from_value(value: &Value) -> Result<OblivionCombatState, serde_json::Error> {
    combat_state_from_slice(&serde_json::to_vec(value)?)
}

pub(super) const HOOK: nvf_play::save::SaveHook = nvf_play::save::SaveHook {
    key: "oblivion_combat_v1",
    save: |world| {
        if !nvf_assets::data::oblivion_game() {
            return None;
        }
        combat_state_to_value(world.get_resource::<OblivionCombatState>()?).ok()
    },
    load: |world, value| {
        if nvf_assets::data::oblivion_game() {
            if let Ok(state) = combat_state_from_value(value) {
                world.insert_resource(state);
            }
        }
    },
    remap: Some(remap),
};

// PowerDir provides Serialize only in fnv-combat.
pub(super) fn direction<'de, D: serde::Deserializer<'de>>(d: D) -> Result<PowerDir, D::Error> {
    match String::deserialize(d)?.as_str() {
        "Stand" => Ok(PowerDir::Stand),
        "Forward" => Ok(PowerDir::Forward),
        "Back" => Ok(PowerDir::Back),
        "Left" => Ok(PowerDir::Left),
        "Right" => Ok(PowerDir::Right),
        _ => Err(serde::de::Error::custom("unknown power attack direction")),
    }
}

fn remap(value: &mut Value, order: &fnv_save::PluginRemap) {
    let Ok(mut state) = combat_state_from_value(value) else {
        return;
    };
    let map = |id: &mut FormId| order.map(id.0).map(|v| *id = FormId(v)).is_some();
    state.weapon = state.weapon.and_then(|mut w| {
        w.poison = w
            .poison
            .and_then(|mut p| map(&mut p.poison_id).then_some(p));
        map(&mut w.form_id).then_some(w)
    });
    state.shield = state
        .shield
        .and_then(|mut s| map(&mut s.form_id).then_some(s));
    state.ammo = state
        .ammo
        .and_then(|mut a| map(&mut a.form_id).then_some(a));
    if let Ok(mapped) = combat_state_to_value(&state) {
        *value = mapped;
    }
}

#[test]
fn wave_h_combat_round_trip() {
    let mut state = combat_state_from_slice(b"{}").unwrap();
    state.weapon = Some(EquippedOblivionWeapon {
        form_id: FormId(0x01000008),
        kind: OblivionWeaponKind::Blade1H,
        material: OblivionWeaponMaterial::Normal,
        base_damage: 10.0,
        weapon_weight: 20.0,
        condition: 0.8,
        max_health: 40,
        enchanted: false,
        unbreakable: false,
        poison: Some(WeaponPoisonCharge::coat(FormId(0x01000009))),
    });
    state.blocking = true;
    state.attack_dir = PowerDir::Left;
    state.attack_hold_secs = Some(0.4);
    state.fatigue_collapse.timer = 2.0;
    state.ammo = Some(EquippedOblivionAmmo::iron_default(FormId(0x01001234), 5));
    let mut value = combat_state_to_value(&state).unwrap();
    let saved = ["base", "mod"].map(|name| fnv_save::PluginEntry {
        name: name.into(),
        size: 1,
    });
    remap(
        &mut value,
        &fnv_save::PluginRemap::from_names(&saved, &["base".into(), "other".into(), "mod".into()]),
    );
    let back = combat_state_from_value(&value).unwrap();
    let weapon = back.weapon.unwrap();
    assert_eq!(weapon.form_id, FormId(0x02000008));
    assert_eq!(weapon.poison.unwrap().poison_id, FormId(0x02000009));
    assert!(back.blocking);
    assert_eq!(back.attack_dir, PowerDir::Left);
    assert_eq!(back.attack_hold_secs, Some(0.4));
    assert_eq!(back.fatigue_collapse.timer, 2.0);
    assert_eq!(back.ammo.unwrap().form_id, FormId(0x02001234));
}
