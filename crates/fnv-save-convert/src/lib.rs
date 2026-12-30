//! Conversion from classic Fallout saves, NVSE co-saves, and TES4 Oblivion `.ess` saves to native snapshots.

pub mod ess_convert;
pub mod fos_convert;

#[cfg(test)]
#[path = "../../fnv-game/tests/common/mod.rs"]
mod common;
