//! Renderer-only sessions borrow immutable records. Mutable actors live in a
//! fresh game and never use the shared script world's save path.
use bevy::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Current,
    Vanilla,
    Enhanced,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub selection: &'static str,
    pub look: Look,
}

#[derive(Resource, Default)]
pub struct Session {
    pub request: Option<Request>,
    pub active: bool,
    pub cancel: bool,
    pub result: Option<String>,
    /// Set when a live benchmark finishes or is cancelled so the Options UI reopens
    /// directly onto the Benchmark results view upon returning to `PlayState::Menu`.
    pub reopen_results: bool,
}

pub fn pause_blur(paused: bool, title: bool, session: Option<&Session>) -> bool {
    paused && !title && !session.is_some_and(|s| s.active)
}

impl Session {
    pub fn finish(&mut self, result: String) {
        self.active = false;
        self.request = None;
        self.cancel = false;
        self.result = Some(result);
        self.reopen_results = true;
    }
}

pub fn disposable_sim(sim: &crate::sim::SimState) -> crate::sim::SimState {
    crate::sim::SimState {
        forms: sim.forms,
        refs: sim.refs,
        world: fnv_sim::World::new(sim.forms, sim.refs, fnv_sim::SimConfig::default()),
    }
}

pub fn disposable_game(
    sim: &crate::sim::SimState,
    data: &'static fnv_game::GameData,
) -> fnv_game::Game<'static> {
    let mut game = fnv_game::Game::new(
        data,
        fnv_sim::World::new(sim.forms, sim.refs, fnv_sim::SimConfig::default()),
        fnv_game::game::GameConfig::default(),
    );
    game.toggles.detection_off = true;
    game.ui.camera.menus_hidden = true;
    game
}

/// Applies a benchmark scene's clock globals (`GameHour`, `GameDaysPassed`) to a staged
/// disposable world after world swaps so live benchmark lighting/schedules match
/// identically whether launched from a fresh game or a loaded save.
pub fn apply_scene_clock(world: &mut fnv_sim::World<'_>, hour: f32, day: f32) {
    let wrapped_hour = hour.rem_euclid(24.0);
    if let Some((id, _)) = world.forms.global_by_edid(fnv_sim::clock::GAME_HOUR) {
        let _ = world.set_global(id, wrapped_hour);
    }
    if let Some((id, _)) = world.forms.global_by_edid(fnv_sim::clock::GAME_DAYS_PASSED) {
        let _ = world.set_global(id, day);
    }
}

pub fn gameplay(session: Option<Res<Session>>) -> bool {
    !session.is_some_and(|s| s.active)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn w2_bug10_session_finish_sets_reopen_and_pause_blur_isolated() {
        let mut session = Session {
            request: Some(Request { selection: "oblivion", look: Look::Current }),
            active: true,
            cancel: true,
            result: None,
            reopen_results: false,
        };
        assert!(!pause_blur(true, false, Some(&session)));
        session.finish("Benchmark cancelled".into());
        assert!(!session.active);
        assert!(!session.cancel);
        assert!(session.request.is_none());
        assert!(session.reopen_results);
        assert_eq!(session.result.as_deref(), Some("Benchmark cancelled"));
        assert!(pause_blur(true, false, Some(&session)));
    }

    #[test]
    fn staged_scene_clock_survives_world_swap_and_leaves_original_world_untouched() {
        use fnv_esm::{LoadOrder, Plugin, Schema};
        use fnv_sim::{clock, FormStore, RefTable, SimConfig, World};

        let sub = |tag: &[u8; 4], data: &[u8]| -> Vec<u8> {
            let mut out = Vec::with_capacity(6 + data.len());
            out.extend_from_slice(tag);
            out.extend_from_slice(&(data.len() as u16).to_le_bytes());
            out.extend_from_slice(data);
            out
        };
        let rec = |tag: &[u8; 4], id: u32, subs: &[Vec<u8>]| -> Vec<u8> {
            let body: Vec<u8> = subs.iter().flat_map(|s| s.iter().copied()).collect();
            let mut out = Vec::with_capacity(20 + body.len());
            out.extend_from_slice(tag);
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&body);
            out
        };
        let glob = |id: u32, edid: &str, value: f32| -> Vec<u8> {
            let mut z = edid.as_bytes().to_vec();
            z.push(0);
            rec(
                b"GLOB",
                id,
                &[
                    sub(b"EDID", &z),
                    sub(b"FNAM", b"f"),
                    sub(b"FLTV", &value.to_le_bytes()),
                ],
            )
        };
        let top_group = |tag: &[u8; 4], body: &[u8]| -> Vec<u8> {
            let mut out = Vec::with_capacity(20 + body.len());
            out.extend_from_slice(b"GRUP");
            out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(body);
            out
        };

        let mut hedr = vec![0u8; 12];
        hedr[0..4].copy_from_slice(&1.0f32.to_le_bytes());
        let tes4 = rec(b"TES4", 0, &[sub(b"HEDR", &hedr)]);
        let globs = [
            glob(0x38, clock::GAME_HOUR, 9.0),
            glob(0x39, clock::GAME_DAYS_PASSED, 1.0),
        ]
        .concat();
        let bytes = [tes4, top_group(b"GLOB", &globs)].concat();
        let plugins = [Plugin::parse(&bytes, "BenchClock.esm".into()).unwrap()];
        let lo = LoadOrder::new(&plugins).unwrap();
        let schema_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../schemas/oblivion");
        let schema = Schema::load_dir(schema_dir).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);

        let hour_id = forms.global_by_edid(clock::GAME_HOUR).unwrap().0;
        let day_id = forms.global_by_edid(clock::GAME_DAYS_PASSED).unwrap().0;

        // Simulate both a fresh game (hour=9, day=1) and a restored save (hour=22.5, day=14).
        for &(orig_hour, orig_day) in &[(9.0f32, 1.0f32), (22.5f32, 14.0f32)] {
            let mut original = World::new(&forms, &refs, SimConfig::default());
            let _ = original.set_global(hour_id, orig_hour);
            let _ = original.set_global(day_id, orig_day);

            let mut bench_sim_world = World::new(&forms, &refs, SimConfig::default());
            let mut bench_game_world = World::new(&forms, &refs, SimConfig::default());
            let _ = bench_game_world.set_global(hour_id, orig_hour);
            let _ = bench_game_world.set_global(day_id, orig_day);

            std::mem::swap(&mut bench_sim_world, &mut bench_game_world);
            apply_scene_clock(&mut bench_sim_world, 15.25, 3.0);
            apply_scene_clock(&mut bench_game_world, 15.25, 3.0);

            assert_eq!(bench_sim_world.global(hour_id), Ok(15.25));
            assert_eq!(bench_sim_world.global(day_id), Ok(3.0));
            assert_eq!(bench_game_world.global(hour_id), Ok(15.25));
            assert_eq!(bench_game_world.global(day_id), Ok(3.0));

            // Original player world remains completely unchanged for completion/cancellation restore.
            assert_eq!(original.global(hour_id), Ok(orig_hour));
            assert_eq!(original.global(day_id), Ok(orig_day));
        }
    }
}
