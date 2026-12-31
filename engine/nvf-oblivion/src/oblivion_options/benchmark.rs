//! Options submit to the active renderer. The standalone CLI has its own driver.
use super::*;
use std::path::Path;

pub use nvf_play::live_benchmark::{Look, Request, Session, pause_blur};

pub fn cancel(mut keys: ResMut<ButtonInput<KeyCode>>, mut session: ResMut<Session>) {
    if session.active && keys.just_pressed(KeyCode::Escape) {
        keys.reset(KeyCode::Escape);
        session.cancel = true;
    }
}

pub const CATALOG: &str = include_str!("oblivion.json");

const ROUTES: [(&str, &str); 9] = [
    ("oblivion", "Full suite"),
    ("oblivion-waterfront", "Lake Rumare and Waterfront"),
    ("oblivion-jerall", "Jerall Mountains"),
    ("oblivion-market", "Market District at noon"),
    ("oblivion-hall", "Cloud Ruler Temple lights"),
    ("oblivion-skirmish", "Imperial meadow skirmish"),
    ("oblivion-magic", "Arcane spell duel"),
    ("oblivion-physics", "Clutter physics cascade"),
    ("oblivion-stress", "Storm and crowd stress"),
];
const LOOKS: [(&str, Look); 4] = [
    ("Current", Look::Current),
    ("Vanilla", Look::Vanilla),
    ("Enhanced", Look::Enhanced),
    ("Both", Look::Both),
];

/// Reproducibility guard for this opt-in stock suite only. [observed] Original
/// GOG GOTY Deluxe 1.2.0416 master, SHA-256 of the unmodified plugin file.
/// Other editions and modified masters can still use the custom route runner.
pub fn check_master(data: &Path) -> Result<(), String> {
    use fnv_util::sha256;
    use std::io::Read;
    let mut file = std::fs::File::open(data.join("Oblivion.esm"))
        .map_err(|e| format!("Oblivion benchmark master unavailable — {e}"))?;
    let mut hash = sha256::Stream::new();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    if sha256::to_hex(&hash.finish())
        != "a26e21ea8c3041f8737ffb3a266129dedb7f8a88590625ecfecd5eb7f66b4a70"
    {
        return Err(
            "This suite requires the original GOG GOTY Deluxe 1.2.0416 Oblivion.esm".into(),
        );
    }
    Ok(())
}

pub fn is_tes4(selection: &str) -> bool {
    ROUTES.iter().any(|r| r.0 == selection)
}

#[derive(Default)]
pub(crate) struct Panel {
    pub(super) open: bool,
    route: usize,
    look: usize,
    pub(super) running: bool,
    pub(super) status: String,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Action {
    Open,
    Scene,
    Graphics,
    Run,
    Back,
}

impl Panel {
    pub(super) fn act(&mut self, action: Action, session: Option<&mut Session>) {
        if self.running {
            return;
        }
        match action {
            Action::Open => self.open = true,
            Action::Back => self.open = false,
            Action::Scene => {
                self.status.clear();
                self.route = (self.route + 1) % ROUTES.len();
            }
            Action::Graphics => {
                self.status.clear();
                self.look = (self.look + 1) % LOOKS.len();
            }
            Action::Run => {
                let Some(session) = session else {
                    self.status = "Benchmark unavailable".into();
                    return;
                };
                if session.active {
                    return;
                }
                session.request = Some(Request {
                    selection: ROUTES[self.route].0,
                    look: LOOKS[self.look].1,
                });
                session.active = true;
                session.cancel = false;
                session.result = None;
                self.running = true;
                self.status.clear();
            }
        }
    }
}

pub(super) fn poll(mut state: ResMut<OblivionOptionsState>, session: Option<ResMut<Session>>) {
    let Some(mut session) = session else {
        return;
    };
    if let Some(result) = session.result.take() {
        state.bench.status = result;
        state.bench.running = false;
        if session.reopen_results {
            session.reopen_results = false;
            state.open = true;
            state.bench.open = true;
        }
        state.bump();
    }
}

pub(super) fn draw(
    commands: &mut Commands,
    panel: &Panel,
    layout: OblivionUiLayout,
    bsa: &OblivionBsaAssets,
) {
    let classic = layout == OblivionUiLayout::Classic;
    let ink = if classic { INK_DARK } else { REM_IVORY };
    let bg = if classic {
        Color::srgb(0.88, 0.79, 0.62)
    } else {
        REM_BAR_BG
    };
    commands
        .spawn((
            OblivionOptionsRoot,
            GlobalZIndex(115),
            BackgroundColor(BACKDROP_SCRIM),
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.),
                height: Val::Percent(100.),
                align_items: AlignItems::Center,
                justify_content: JustifyContent::Center,
                ..default()
            },
        ))
        .with_children(|root| {
            root.spawn((
                BackgroundColor(bg),
                Node {
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    padding: UiRect::all(Val::Px(18.)),
                    row_gap: Val::Px(9.),
                    ..default()
                },
            ))
            .with_children(|col| {
                col.spawn(body_text("Benchmark", 24., ink));
                col.spawn(body_text(
                    "Live session   /   Click to cycle   /   Esc to cancel",
                    14.,
                    ink,
                ));
                for (action, label) in [
                    (
                        Action::Scene,
                        format!("Scene   ·   {}", ROUTES[panel.route].1),
                    ),
                    (
                        Action::Graphics,
                        format!("Graphics   ·   {}", LOOKS[panel.look].0),
                    ),
                    (
                        Action::Run,
                        if panel.running {
                            "Running…"
                        } else {
                            "Run benchmark"
                        }
                        .to_owned(),
                    ),
                    (Action::Back, "Return".to_owned()),
                ] {
                    let button = OptBtn::Bench(action);
                    if classic {
                        spawn_classic_button(col, bsa, &label, false, true, 420., 39., button);
                    } else {
                        spawn_remastered_action(
                            col,
                            if matches!(action, Action::Back) {
                                "Esc"
                            } else {
                                "›"
                            },
                            &label,
                            button,
                        );
                    }
                }
                for line in panel.status.lines() {
                    col.spawn(body_text(line, 13., ink));
                }
            });
        });
}

#[cfg(test)]
mod tests;

/// Measured wall time starts after streaming and shader warm-up while the live
/// simulation (`PlayState::Playing`, `Paused(false)`, `Time<Virtual>`) runs.
#[derive(Default)]
pub struct Timing {
    waiting: f64,
    warm: f64,
    pub elapsed: f64,
    pub frames: Vec<u64>,
    measuring: bool,
}

impl Timing {
    pub fn step(
        &mut self,
        delta: std::time::Duration,
        ready: bool,
        warmup: f64,
        duration: f64,
    ) -> Result<bool, String> {
        if !self.measuring {
            self.waiting += delta.as_secs_f64();
            if self.waiting > 120. + warmup {
                return Err("Scene did not settle".into());
            }
            if ready {
                self.warm += delta.as_secs_f64().min(0.25);
                self.measuring = self.warm >= warmup;
            }
            return Ok(false);
        }
        if !delta.is_zero() {
            self.elapsed += delta.as_secs_f64();
            self.frames
                .push(delta.as_nanos().min(u64::MAX as u128) as u64);
        }
        Ok(self.elapsed >= duration)
    }
}
