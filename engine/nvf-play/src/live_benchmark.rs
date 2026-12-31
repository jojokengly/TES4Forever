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
}
