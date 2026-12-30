//! Minimal test fixtures for `nvf-oblivion` unit tests (decoupled from `nvf-play::activate::tests`).
#![cfg(test)]

use fnv_sim::forms::{BaseData, BaseForm, Item, ItemKind};
use fnv_sim::refs::PlacedRef;
use fnv_sim::FormId;

pub(crate) fn base(id: u32, name: Option<&str>, data: BaseData) -> BaseForm {
    BaseForm {
        id: FormId(id),
        sig: *b"MISC",
        edid: Some(format!("Edid{id:X}")),
        name: name.map(Into::into),
        script: None,
        prompt: None,
        voice_filter: false,
        data,
    }
}

pub(crate) fn item(kind: ItemKind) -> BaseData {
    BaseData::Item(Item {
        kind,
        value: Some(1),
        money: None,
        auto_worth: None,
        weight: Some(0.5),
        slots: None,
        projectile: None,
        health: None,
        non_playable: false,
        cant_drop: false,
        armor_class: Default::default(),
        power_armor: false,
        armor_dr: None,
        armor_dt: None,
        weapon_damage: None,
        weight_mods: [0.0; 3],
        drawable: false,
        not_for_npcs: false,
        thrown: false,
        quest_item: false,
        icon: None,
        placed_count: None,
        teaches: None,
        cant_be_taken: false,
        modulates_voice: false,
        weapon_traits: None,
    })
}

pub(crate) fn placed(id: u32, base: u32, cell: u32) -> PlacedRef {
    PlacedRef {
        id: FormId(id),
        sig: *b"REFR",
        edid: None,
        base: FormId(base),
        cell: Some(FormId(cell)),
        stored_in: Some(FormId(cell)),
        plugin: 0,
        flags: 0,
        in_persistent_group: false,
        pos: [0.0; 3],
        rot: [0.0; 3],
        scale: None,
        count: None,
        ammo: None,
        health: None,
        owner: None,
        lock: None,
        teleport: None,
        enable_parent: None,
        linked: None,
        patrol_idle: None,
        patrol_topic: None,
        merchant_container: None,
        marker_reputation: None,
        open_by_default: false,
        primitive: None,
        activate_parents: Vec::new(),
        parent_activate_only: false,
        ignored_by_sandbox: false,
        prompt: None,
        radiation: None,
        radius: None,
        encounter_zone: None,
        level_modifier: None,
        map_marker: None,
        radio: None,
    }
}

/// Accept both the install root and its Data directory for installed tests.
pub(crate) fn data_dir(root: impl AsRef<std::path::Path>) -> std::path::PathBuf {
    let root = root.as_ref();
    if root.join("Oblivion.esm").is_file() {
        root.to_owned()
    } else {
        root.join("Data")
    }
}
