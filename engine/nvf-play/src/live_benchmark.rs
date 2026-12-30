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
    game
}

pub(crate) fn gameplay(session: Option<Res<Session>>) -> bool {
    !session.is_some_and(|s| s.active)
}
