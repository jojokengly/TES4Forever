//! Concrete non-generic JSON serialization/deserialization boundary for
//! [`crate::game::GameSnapshot`] and [`fnv_save::SaveBody<GameSnapshot>`].
//!
//! Keeping all `serde_json` / `serde_path_to_error` instantiations of `GameSnapshot`,
//! `RefExtra`, `PlayerState`, and `OblivionScriptState` inside `fnv-game` prevents
//! downstream engine crates (`nvf-play`, `nvf-oblivion`, `nvforever`) from
//! re-monomorphizing ~100k+ LLVM IR lines of serde visitors on every rebuild.

use crate::game::GameSnapshot;
use fnv_save::{SaveBody, SaveError, SaveHeader};
use std::path::Path;

/// Maximum number of `null` float fields repaired before refusing a save (#7649).
const MAX_REPAIRS: usize = 256;

fn null_number(e: &serde_json::Error) -> bool {
    let text = e.to_string();
    text.starts_with("invalid type: null, expected f64")
        || text.starts_with("invalid type: null, expected f32")
}

fn path_text(path: &serde_path_to_error::Path) -> String {
    let p = path.to_string();
    if p == "." {
        "the body".into()
    } else {
        p
    }
}

fn null_end(bytes: &[u8], line: usize, column: usize) -> Option<usize> {
    let mut start = 0;
    for _ in 1..line {
        start += bytes[start..].iter().position(|&b| b == b'\n')? + 1;
    }
    let end = start + column;
    (end >= 4 && bytes.get(end - 4..end) == Some(b"null")).then_some(end)
}

/// Serialize a full [`SaveBody<GameSnapshot>`] to compact JSON bytes.
pub fn save_body_to_vec(body: &SaveBody<GameSnapshot>) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(body)
}

/// Deserialize a full [`SaveBody<GameSnapshot>`] from JSON bytes.
///
/// Uses the same `serde_path_to_error` + `SliceRead` deserializer as
/// [`save_body_from_slice_repair_nulls`] so even `fnv-game` itself only monomorphizes
/// the `SaveBody<GameSnapshot>` visitor graph once.
pub fn save_body_from_slice(bytes: &[u8]) -> Result<SaveBody<GameSnapshot>, serde_json::Error> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let body: SaveBody<GameSnapshot> =
        serde_path_to_error::deserialize(&mut de).map_err(|e| e.into_inner())?;
    de.end()?;
    Ok(body)
}

/// Deserialize a full [`SaveBody<GameSnapshot>`] from JSON bytes, repairing any `null`
/// float fields written by JSON for NaN/infinity to `0` in-place (#7649).
pub fn save_body_from_slice_repair_nulls(
    bytes: &mut [u8],
    repaired: &mut Vec<String>,
) -> Result<SaveBody<GameSnapshot>, String> {
    loop {
        let mut de = serde_json::Deserializer::from_slice(bytes);
        let e = match serde_path_to_error::deserialize::<_, SaveBody<GameSnapshot>>(&mut de) {
            Ok(v) => return de.end().map(|()| v).map_err(|e| e.to_string()),
            Err(e) => e,
        };
        let at = path_text(e.path());
        let inner = e.into_inner();
        match null_number(&inner)
            .then(|| null_end(bytes, inner.line(), inner.column()))
            .flatten()
        {
            Some(end) if repaired.len() < MAX_REPAIRS => {
                bytes[end - 4..end].copy_from_slice(b"0   ");
                repaired.push(at);
            }
            _ => return Err(format!("{at}: {inner}")),
        }
    }
}

/// [`save_body_from_slice_repair_nulls`] for a remapped save body already in a
/// [`serde_json::Value`]. Serializes to JSON bytes once so `GameSnapshot` never
/// monomorphizes a second `Value::MapRefDeserializer` visitor graph.
pub fn save_body_from_value_repair_nulls(
    value: &serde_json::Value,
    repaired: &mut Vec<String>,
) -> Result<SaveBody<GameSnapshot>, String> {
    let mut bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    save_body_from_slice_repair_nulls(&mut bytes, repaired)
}

/// Read a save file container and parse its [`SaveBody<GameSnapshot>`] without
/// monomorphizing `GameSnapshot` in the calling crate.
pub fn read_save_body(
    path: &Path,
) -> Result<(SaveHeader, Vec<u8>, SaveBody<GameSnapshot>), SaveError> {
    let file = fnv_save::read(path)?;
    let body = save_body_from_slice(&file.body)
        .map_err(|e| SaveError::Json(path.to_path_buf(), e))?;
    Ok((file.header, file.shot, body))
}

/// Serialize a standalone [`GameSnapshot`] to compact JSON bytes.
pub fn snapshot_to_vec(snapshot: &GameSnapshot) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(snapshot)
}

/// Deserialize a standalone [`GameSnapshot`] from JSON bytes.
///
/// Routes through `serde_path_to_error` + `SliceRead` so `fnv-game` monomorphizes only
/// ONE visitor graph for `GameSnapshot` / `RefExtra` / `PlayerState` / `OblivionScriptState`
/// (instead of duplicating the entire graph for plain `serde_json::from_slice`).
pub fn snapshot_from_slice(bytes: &[u8]) -> Result<GameSnapshot, serde_json::Error> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let snap: GameSnapshot =
        serde_path_to_error::deserialize(&mut de).map_err(|e| e.into_inner())?;
    de.end()?;
    Ok(snap)
}

/// Convert a [`crate::game::RefExtra`] into a [`serde_json::Value`] via compact JSON bytes
/// so `fnv-game` does not monomorphize a second `serde_json::value::ser::Serializer` copy
/// of `RefExtra` and all its nested types.
pub fn ref_extra_to_value(
    extra: &crate::game::RefExtra,
) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::from_slice(&serde_json::to_vec(extra)?)
}

/// Convert an [`crate::game::OblivionWorldState`] into a [`serde_json::Value`] without
/// monomorphizing its serializer in downstream engine crates.
pub fn oblivion_world_to_value(
    state: &crate::game::OblivionWorldState,
) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::from_slice(&serde_json::to_vec(state)?)
}

/// Convert an [`crate::oblivion_rpg::OblivionCharacterState`] into a [`serde_json::Value`]
/// without monomorphizing its serializer in downstream engine crates.
pub fn oblivion_character_to_value(
    state: &crate::oblivion_rpg::OblivionCharacterState,
) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::from_slice(&serde_json::to_vec(state)?)
}

/// Convert a [`GameSnapshot`] into a [`serde_json::Value`] via compact JSON bytes so
/// neither `fnv-game` nor downstream crates monomorphize `Value`'s `Serializer`.
pub fn snapshot_to_value(snapshot: &GameSnapshot) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::from_slice(&snapshot_to_vec(snapshot)?)
}

/// Convert a [`serde_json::Value`] back into a [`GameSnapshot`] via compact JSON bytes so
/// neither `fnv-game` nor downstream crates monomorphize `Value`'s `Deserializer`.
pub fn snapshot_from_value(value: &serde_json::Value) -> Result<GameSnapshot, serde_json::Error> {
    snapshot_from_slice(&serde_json::to_vec(value)?)
}

/// Convert a [`SaveBody<GameSnapshot>`] into a [`serde_json::Value`] via compact JSON bytes.
pub fn save_body_to_value(
    body: &SaveBody<GameSnapshot>,
) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::from_slice(&save_body_to_vec(body)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::GameData;
    use crate::game::{Game, GameConfig};
    use fnv_esm::{LoadOrder, Schema};
    use fnv_save::EngineSnapshot;
    use fnv_script::FunctionTable;
    use fnv_sim::{FormStore, RefTable, SimConfig, World};

    #[test]
    fn save_body_boundary_round_trips_and_repairs_null_floats() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
        let schema = Schema::load_dir(root.join("fnv")).unwrap();
        let path = root.join("script/functions.json");
        let table = FunctionTable::load(&path).unwrap();
        let lo = LoadOrder::new(&[]).unwrap();
        let catalogue = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let data = GameData::build(&lo, &schema, table, &catalogue, &refs);
        let game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());

        let mut snap = game.snapshot();
        snap.time = f64::NAN;
        let mut body = SaveBody::new(snap, EngineSnapshot::default());
        let mut bytes = save_body_to_vec(&body).expect("serialize SaveBody");
        assert!(String::from_utf8_lossy(&bytes).contains("\"time\":null"));

        let mut repaired = Vec::new();
        let loaded = save_body_from_slice_repair_nulls(&mut bytes, &mut repaired)
            .expect("repair null float in slice");
        assert_eq!(loaded.game.time, 0.0);
        assert_eq!(repaired, vec!["game.time"]);

        body.game.time = f64::NAN;
        let raw_bytes = save_body_to_vec(&body).expect("serialize SaveBody");
        let val: serde_json::Value = serde_json::from_slice(&raw_bytes).expect("parse Value");
        let mut val_repaired = Vec::new();
        let from_val = save_body_from_value_repair_nulls(&val, &mut val_repaired)
            .expect("repair null float from Value");
        assert_eq!(from_val.game.time, 0.0);
        assert_eq!(val_repaired, vec!["game.time"]);

        let snap_bytes = snapshot_to_vec(&from_val.game).expect("serialize snapshot");
        let snap_back = snapshot_from_slice(&snap_bytes).expect("deserialize snapshot");
        assert_eq!(snap_back.time, 0.0);
    }
}
