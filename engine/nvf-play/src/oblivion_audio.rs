//! Live TES4 Oblivion audio catalog resource (`OblivionAudioCatalog`).
//!
//! Strictly gated on [`nvf_assets::data::oblivion_game`]. Loads verified TES4
//! `CREA.CSCR` / `CSDT` / `CSDI` / `CSDC` creature sound inheritance (up to 8 hops),
//! `SOUN` paths, and `CELL.XCMT` music types once at Oblivion startup from
//! [`fnv_voice::oblivion_sound_catalog`].

use bevy::prelude::*;
use fnv_esm::LoadOrder;
pub use fnv_voice::oblivion_sound_catalog::{
    all_music_track_paths, all_ui_sfx_bsa_paths, CreatureSoundCatalog, CreatureSoundType,
    OblivionCellMusicMap, OblivionMusicFolder, OblivionMusicType, OblivionUiSfx, MAX_CSCR_HOPS,
};

use crate::{PlaySet, PlayWorld};

/// Bevy resource caching TES4 creature sound inheritance (`CREA.CSCR`) and
/// `CELL.XCMT` music types loaded once from the Oblivion load order.
#[derive(Resource, Clone, Debug, Default)]
pub struct OblivionAudioCatalog {
    pub loaded: bool,
    pub creatures: CreatureSoundCatalog,
    pub cell_music: OblivionCellMusicMap,
}

impl OblivionAudioCatalog {
    /// Load both catalogs once from `lo`. Strictly gated on `HeaderFormat::Tes4`
    /// inside `fnv_voice::oblivion_sound_catalog`.
    pub fn ensure_loaded_from_load_order(&mut self, lo: &LoadOrder<'_>) -> bool {
        if self.loaded {
            return false;
        }
        self.loaded = true;
        self.creatures = CreatureSoundCatalog::from_load_order(lo);
        self.cell_music = OblivionCellMusicMap::from_load_order(lo);
        crate::__nvf_fast_log_info!(
            "oblivion audio: loaded CreatureSoundCatalog ({} creatures, {} sounds, max_cscr_hops={MAX_CSCR_HOPS}), OblivionCellMusicMap ({} cells with XCMT), {} UI SFX cues ({} verified BSA WAVs), {} verified music tracks",
            self.creatures.creatures.len(),
            self.creatures.sounds.len(),
            self.cell_music.len(),
            OblivionUiSfx::ALL.len(),
            all_ui_sfx_bsa_paths().count(),
            all_music_track_paths().count(),
        );
        true
    }

    /// Resolve `(sound_path, chance)` entries for `crea_form_id` following `CSCR`
    /// inheritance up to [`MAX_CSCR_HOPS`].
    pub fn resolve_creature_sounds(
        &self,
        crea_form_id: u32,
        sound_type: CreatureSoundType,
    ) -> Vec<(&str, u8)> {
        self.creatures.resolve_sound_paths(crea_form_id, sound_type)
    }

    /// Resolve the `CELL.XCMT` music type for `cell_form_id`.
    pub fn cell_music_type(&self, cell_form_id: u32) -> OblivionMusicType {
        self.cell_music.music_type(cell_form_id)
    }
}

/// Convert a catalog [`OblivionMusicFolder`] into the trailing-backslash subfolder
/// name used relative to `music\` by `music.rs` (`"explore\\"`, `"public\\"`, etc.).
pub const fn music_subfolder(folder: OblivionMusicFolder) -> &'static str {
    match folder {
        OblivionMusicFolder::Explore => "explore\\",
        OblivionMusicFolder::Public => "public\\",
        OblivionMusicFolder::Dungeon => "dungeon\\",
        OblivionMusicFolder::Battle => "battle\\",
        OblivionMusicFolder::Special => "special\\",
    }
}

/// Strip the leading `music\` prefix from a verified `oblivion_sound_catalog` track path
/// so `music.rs` can resolve it directly under its music root.
pub fn strip_music_root(path: &'static str) -> &'static str {
    path.strip_prefix("music\\").unwrap_or(path)
}

/// Plugin initializing and loading [`OblivionAudioCatalog`] once at Oblivion startup.
/// Strictly gated on [`nvf_assets::data::oblivion_game`].
pub struct OblivionAudioPlugin;

impl Plugin for OblivionAudioPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OblivionAudioCatalog>().add_systems(
            Update,
            init_oblivion_audio_catalog
                .in_set(PlaySet::Input)
                .run_if(nvf_assets::data::oblivion_game),
        );
    }
}

fn init_oblivion_audio_catalog(
    mut catalog: ResMut<OblivionAudioCatalog>,
    play_world: Option<Res<PlayWorld>>,
) {
    if catalog.loaded {
        return;
    }
    if let Some(pw) = play_world {
        catalog.ensure_loaded_from_load_order(pw.0.lo);
    }
}
