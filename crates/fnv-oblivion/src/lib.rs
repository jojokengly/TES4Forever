//! Pure-Rust Native Oblivion (TES4) rules and data modules decoupled from `fnv-game`.
//!
//! Keeps Oblivion RPG, Magic, GMST/AV tables, Economy/Social, Systems types, and Living World
//! pure logic in a small fast-compiling crate so Oblivion iteration avoids full `fnv-game` rebuilds.

pub mod dlc_gates_state;
pub mod economy_social;
pub mod gmst;
pub mod living_world;
pub mod magic;
pub mod quests_dlc;
pub mod rpg;
pub mod script_state;
pub mod systems;
