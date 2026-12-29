//! Offline save-format converters (`.fos` + `.nvse` and `.ess` -> native `.nvfsave` snapshots).
//! Split out of `fnv-game` so `fnv-game` edits do not recompile the converters and
//! `fnv-save-convert` builds in parallel with `fnv-codemod` and `nvf-assets`.

pub mod ess_convert;
pub mod fos_convert;

#[cfg(test)]
#[path = "../../fnv-game/tests/common/mod.rs"]
mod common;
