use crate::{
    anim::{ValueTrack, value_track},
    scene::Decoded,
};

const CYCLE_LOOP: i64 = 0;
const CYCLE_REVERSE: i64 = 1;
const CYCLE_CLAMP: i64 = 2;

/// Clock domain passed into [`FlipController::frame_with_clock`]:
/// - [`FlipClock::WallSeconds`]: real wall-clock seconds since activation (scaled once by
///   the active sequence or controller `frequency`).
/// - [`FlipClock::SequenceTime`]: already frequency-scaled sequence-local offset from
///   `start_time` (e.g. `Playing::time - Playing::start`), so `frequency` is not applied
///   a second time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FlipClock {
    WallSeconds(f32),
    SequenceTime(f32),
}

/// A single `NiControllerSequence` track targeting a `NiFlipController`.
#[derive(Clone, Debug)]
struct FlipSequence {
    name: String,
    start: f32,
    duration: f32,
    frequency: f32,
    cycle_type: i64,
    track: ValueTrack,
}

/// A NiFlipController on a texturing property. Keep missing sources in place so
/// a broken texture reference cannot shift subsequent key indices.
#[derive(Clone, Debug)]
pub struct FlipController {
    pub slot: i64,
    pub sources: Vec<Option<String>>,
    frequency: f32,
    phase: f32,
    start: f32,
    duration: f32,
    delta: f32,
    cycle_type: i64,
    track: Option<ValueTrack>,
    sequences: Vec<FlipSequence>,
    active_sequence: Option<usize>,
}

impl FlipController {
    pub fn read(dec: &Decoded, index: i32) -> Option<Self> {
        if !dec.is_a(index as usize, "NiFlipController") {
            return None;
        }
        let s = dec.get(index)?;
        let sources: Vec<_> = s
            .refs("sources")?
            .iter()
            .map(|&r| Some(dec.get(r)?.text("file_name")?.to_owned()))
            .collect();
        if sources.is_empty() {
            return None;
        }
        let flags = s.int("flags").unwrap_or(0);
        let manager_controlled = flags & 0x20 != 0;
        let cycle_type = (flags >> 1) & 3;
        let start = s.float("start_time").unwrap_or_default();
        let duration = (s.float("stop_time").unwrap_or(start) - start).max(0.);
        let ctrl_freq = s.float("frequency").filter(|&f| f.is_finite() && f > 0.);
        let direct_track = s
            .block_ref("interpolator")
            .filter(|&i| dec.is_a(i as usize, "NiFloatInterpolator"))
            .and_then(|i| value_track(dec, i, "NiFloatInterpolator"));

        // Sequence-driven NiFlipControllers (e.g. NIF 20.0.0.4 NiControllerManager +
        // NiBlendFloatInterpolator) store their NiFloatInterpolator keyframes inside
        // NiControllerSequence.controlled_blocks referencing `controller == index`.
        let (sequences, active_sequence) = if direct_track.is_none() {
            collect_sequence_flip_tracks(dec, index, ctrl_freq, manager_controlled)
        } else {
            (Vec::new(), None)
        };

        let frequency = ctrl_freq.unwrap_or(1.);
        let raw_delta = s.float("delta").filter(|&d| d.is_finite() && d > 0.);
        let delta = raw_delta.unwrap_or_else(|| {
            if duration.is_finite() && duration > 0. {
                duration / sources.len() as f32
            } else {
                0.
            }
        });
        Some(Self {
            slot: s.int("texture_slot")?,
            sources,
            frequency,
            phase: s.float("phase").unwrap_or_default(),
            start,
            duration,
            delta,
            cycle_type,
            track: direct_track,
            sequences,
            active_sequence,
        })
    }

    /// Selects a named `NiControllerSequence` on this controller instance (case-insensitive).
    /// Returns `true` when the sequence exists on this controller.
    pub fn set_sequence(&mut self, name: &str) -> bool {
        if let Some(idx) = self
            .sequences
            .iter()
            .position(|seq| seq.name.eq_ignore_ascii_case(name))
        {
            self.active_sequence = Some(idx);
            true
        } else {
            false
        }
    }

    /// Returns the name of the currently active `NiControllerSequence`, if any.
    pub fn active_sequence_name(&self) -> Option<&str> {
        self.active_sequence
            .and_then(|i| self.sequences.get(i))
            .map(|s| s.name.as_str())
    }

    /// Returns whether this controller has any sequence-driven tracks.
    pub fn has_sequences(&self) -> bool {
        !self.sequences.is_empty()
    }

    /// Returns whether this controller can advance unambiguously without an external
    /// sequence binding (either a direct track/delta or a single/weight-selected sequence).
    pub fn has_unambiguous_default(&self) -> bool {
        self.track.is_some()
            || self.active_sequence.is_some()
            || (self.sequences.is_empty() && self.delta > 0.)
    }

    /// Evaluates the flip frame for an explicit `NiControllerSequence` name (`Some(name)`) or
    /// the controller's unambiguous default (`None`) using [`FlipClock`] so already
    /// frequency-scaled manager sequence time is never multiplied by `frequency` twice.
    ///
    /// - For sequence-driven controllers: returns `None` when abstaining on an ambiguous
    ///   multi-sequence track without a binding, or when `seq_name` matches no sequence.
    /// - For direct non-sequenced controllers: ignores any unrelated `seq_name` and evaluates
    ///   the controller's own track/delta normally.
    pub fn frame_with_clock(&self, seq_name: Option<&str>, clock: FlipClock) -> Option<usize> {
        if !self.sequences.is_empty() {
            let seq = if let Some(name) = seq_name {
                self.sequences
                    .iter()
                    .find(|s| s.name.eq_ignore_ascii_case(name))?
            } else {
                self.active_sequence.and_then(|i| self.sequences.get(i))?
            };
            let elapsed = match clock {
                FlipClock::WallSeconds(s) => s * seq.frequency + self.phase,
                FlipClock::SequenceTime(st) => st + self.phase,
            };
            let t = cycle_time(elapsed, seq.duration, seq.cycle_type);
            let v = seq.track.at(seq.start + t)?;
            return Some((v[0].max(0.).floor() as usize).min(self.sources.len() - 1));
        }

        let elapsed = match clock {
            FlipClock::WallSeconds(s) => s * self.frequency + self.phase,
            FlipClock::SequenceTime(st) => st + self.phase,
        };
        let t = cycle_time(elapsed, self.duration, self.cycle_type);
        if let Some(v) = self
            .track
            .as_ref()
            .and_then(|track| track.at(self.start + t))
        {
            return Some((v[0].max(0.).floor() as usize).min(self.sources.len() - 1));
        }
        if self.delta > 0. {
            let raw = (t / self.delta).floor();
            let idx = if self.cycle_type == CYCLE_CLAMP {
                (raw.max(0.) as usize).min(self.sources.len() - 1)
            } else {
                raw.rem_euclid(self.sources.len() as f32) as usize
            };
            Some(idx)
        } else {
            Some(0)
        }
    }

    /// Evaluates the flip frame for an explicit `NiControllerSequence` name (`Some(name)`) or
    /// the controller's unambiguous default (`None`) at wall-clock `seconds`.
    pub fn frame_for_sequence(&self, seq_name: Option<&str>, seconds: f32) -> Option<usize> {
        self.frame_with_clock(seq_name, FlipClock::WallSeconds(seconds))
    }

    pub fn frame(&self, seconds: f32) -> usize {
        self.frame_for_sequence(None, seconds).unwrap_or(0)
    }
}

fn cycle_time(elapsed: f32, duration: f32, cycle_type: i64) -> f32 {
    if !duration.is_finite() || duration <= 0. {
        return elapsed.max(0.);
    }
    match cycle_type {
        CYCLE_CLAMP => elapsed.clamp(0., duration),
        CYCLE_REVERSE => {
            let period = 2. * duration;
            let m = elapsed.rem_euclid(period);
            if m > duration { period - m } else { m }
        }
        _ => elapsed.rem_euclid(duration),
    }
}

/// Collects all `NiControllerSequence` tracks targeting `NiFlipController` `controller_index`
/// in owning `NiControllerManager.controller_sequences` order (falling back to block order)
/// and selects the initial active sequence without letting an inactive looping sequence beat
/// an active static sequence.
fn collect_sequence_flip_tracks(
    dec: &Decoded,
    controller_index: i32,
    ctrl_freq: Option<f32>,
    manager_controlled: bool,
) -> (Vec<FlipSequence>, Option<usize>) {
    // Gather NiControllerManager sequence ordering first so authored initial sequence order
    // is respected cleanly.
    let mut ordered_seq_blocks: Vec<usize> = Vec::new();
    for (bi, block) in dec.blocks.iter().enumerate() {
        if !dec.is_a(bi, "NiControllerManager") {
            continue;
        }
        let Ok(mgr) = block else { continue };
        for &r in mgr.refs("controller_sequences").unwrap_or_default() {
            if r >= 0 && dec.is_a(r as usize, "NiControllerSequence") && !ordered_seq_blocks.contains(&(r as usize)) {
                ordered_seq_blocks.push(r as usize);
            }
        }
    }
    for bi in 0..dec.blocks.len() {
        if dec.is_a(bi, "NiControllerSequence") && !ordered_seq_blocks.contains(&bi) {
            ordered_seq_blocks.push(bi);
        }
    }

    let mut sequences: Vec<FlipSequence> = Vec::new();
    let mut weights: Vec<Option<f32>> = Vec::new();
    for bi in ordered_seq_blocks {
        let Some(Ok(seq)) = dec.blocks.get(bi) else {
            continue;
        };
        let seq_name = seq.text("name").unwrap_or("").to_owned();
        let seq_start = seq.float("start_time").unwrap_or(0.);
        let seq_stop = seq.float("stop_time").unwrap_or(seq_start);
        let seq_dur = (seq_stop - seq_start).max(0.);
        let seq_freq = seq.float("frequency").filter(|&f| f.is_finite() && f > 0.);
        let cycle_type = seq.int("cycle_type").unwrap_or(CYCLE_LOOP);
        let weight = seq.float("weight").filter(|w| w.is_finite());

        for cb in seq.list("controlled_blocks").unwrap_or_default() {
            let crate::Value::Struct(cb) = cb else { continue };
            if cb.block_ref("controller") != Some(controller_index) {
                continue;
            }
            let Some(interp) = cb
                .block_ref("interpolator")
                .filter(|&i| dec.is_a(i as usize, "NiFloatInterpolator"))
            else {
                continue;
            };
            let Some(track) = value_track(dec, interp, "NiFloatInterpolator") else {
                continue;
            };
            // Preserve authored sequence frequency before defaulting missing controller
            // frequency to 1.0 (and let sequence frequency drive manager-controlled tracks).
            let effective_freq = if manager_controlled {
                seq_freq.or(ctrl_freq).unwrap_or(1.)
            } else {
                ctrl_freq.or(seq_freq).unwrap_or(1.)
            };
            sequences.push(FlipSequence {
                name: seq_name.clone(),
                start: seq_start,
                duration: seq_dur,
                frequency: effective_freq,
                cycle_type,
                track,
            });
            weights.push(weight);
            break;
        }
    }

    if sequences.is_empty() {
        return (sequences, None);
    }

    // Active sequence selection:
    // 1. If sequences explicitly declare weights and some are active (> 0) while others are
    //    inactive (<= 0), select the first active sequence — never override an active static
    //    sequence with an inactive animated loop.
    // 2. If only one sequence targets this controller (unambiguous single-sequence controller),
    //    select it directly.
    // 3. Otherwise (ambiguous multi-sequence controller with no explicit active state),
    //    abstain (`None`) until a live manager or sequence event binds a sequence.
    let any_active = weights.iter().any(|w| w.is_some_and(|v| v > 0.));
    let any_inactive = weights.iter().any(|w| w.is_some_and(|v| v <= 0.));
    let active_idx = if any_active && any_inactive {
        weights.iter().position(|w| w.is_some_and(|v| v > 0.))
    } else if sequences.len() == 1 {
        Some(0)
    } else {
        None
    };
    (sequences, active_idx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Struct, Value::*};

    fn key(t: f32, v: f32) -> crate::Value {
        Struct(crate::Struct {
            fields: vec![("time".into(), Float(t)), ("value".into(), Float(v))],
        })
    }

    fn tex(name: &str) -> crate::Struct {
        crate::Struct {
            fields: vec![(
                "file_name".into(),
                Str {
                    index: None,
                    text: Some(name.into()),
                },
            )],
        }
    }

    fn str_val(s: &str) -> crate::Value {
        Str {
            index: None,
            text: Some(s.into()),
        }
    }

    fn make_manager_decoded(
        ctrl_flags: i64,
        ctrl_freq: Option<f32>,
        seq0_weight: Option<f32>,
        seq1_weight: Option<f32>,
        seq1_freq: f32,
        seq1_cycle: i64,
    ) -> Decoded {
        let mut ctrl_fields = vec![
            ("flags".into(), Int(ctrl_flags)),
            ("sources".into(), RefList(vec![2, 3, 4])),
            ("texture_slot".into(), Int(0)),
            ("interpolator".into(), Ref(1)),
            ("start_time".into(), Float(0.)),
            ("stop_time".into(), Float(0.)),
        ];
        if let Some(f) = ctrl_freq {
            ctrl_fields.push(("frequency".into(), Float(f)));
        }
        let mut s0_fields = vec![
            ("name".into(), str_val("Closed")),
            ("cycle_type".into(), Int(CYCLE_CLAMP)),
            ("start_time".into(), Float(0.)),
            ("stop_time".into(), Float(1.)),
            ("frequency".into(), Float(1.)),
            (
                "controlled_blocks".into(),
                List(vec![Struct(crate::Struct {
                    fields: vec![("controller".into(), Ref(0)), ("interpolator".into(), Ref(6))],
                })]),
            ),
        ];
        if let Some(w) = seq0_weight {
            s0_fields.push(("weight".into(), Float(w)));
        }
        let mut s1_fields = vec![
            ("name".into(), str_val("Open")),
            ("cycle_type".into(), Int(seq1_cycle)),
            ("start_time".into(), Float(0.)),
            ("stop_time".into(), Float(2.)),
            ("frequency".into(), Float(seq1_freq)),
            (
                "controlled_blocks".into(),
                List(vec![Struct(crate::Struct {
                    fields: vec![("controller".into(), Ref(0)), ("interpolator".into(), Ref(8))],
                })]),
            ),
        ];
        if let Some(w) = seq1_weight {
            s1_fields.push(("weight".into(), Float(w)));
        }
        Decoded {
            lineage: vec![
                vec!["NiFlipController".into()],         // 0
                vec!["NiBlendFloatInterpolator".into()], // 1
                vec!["NiSourceTexture".into()],          // 2
                vec!["NiSourceTexture".into()],          // 3
                vec!["NiSourceTexture".into()],          // 4
                vec!["NiControllerSequence".into()],     // 5 (static Closed)
                vec!["NiFloatInterpolator".into()],      // 6 (static value 0)
                vec!["NiControllerSequence".into()],     // 7 (animated Open)
                vec!["NiFloatInterpolator".into()],      // 8 (animated 0 -> 2 over 2s)
                vec!["NiFloatData".into()],              // 9
                vec!["NiControllerManager".into()],      // 10
            ],
            blocks: vec![
                Ok(crate::Struct { fields: ctrl_fields }),
                Ok(crate::Struct { fields: vec![] }),
                Ok(tex("f0.dds")),
                Ok(tex("f1.dds")),
                Ok(tex("f2.dds")),
                Ok(crate::Struct { fields: s0_fields }),
                Ok(crate::Struct {
                    fields: vec![("value".into(), Float(0.))],
                }),
                Ok(crate::Struct { fields: s1_fields }),
                Ok(crate::Struct {
                    fields: vec![("data".into(), Ref(9))],
                }),
                Ok(crate::Struct {
                    fields: vec![(
                        "data".into(),
                        Struct(crate::Struct {
                            fields: vec![
                                ("interpolation".into(), Int(1)),
                                (
                                    "keys".into(),
                                    List(vec![key(0.0, 0.0), key(1.0, 1.0), key(2.0, 2.0)]),
                                ),
                            ],
                        }),
                    )],
                }),
                Ok(crate::Struct {
                    fields: vec![("controller_sequences".into(), RefList(vec![5, 7]))],
                }),
            ],
        }
    }

    #[test]
    fn flip_delta_and_interpolator() {
        let mut d = Decoded {
            lineage: vec![
                vec!["NiFlipController".into()],
                vec!["NiFloatInterpolator".into()],
            ],
            blocks: vec![
                Ok(Struct {
                    fields: vec![
                        ("sources".into(), RefList(vec![2, -1])),
                        ("texture_slot".into(), Int(4)),
                        ("frequency".into(), Float(2.)),
                        ("delta".into(), Float(0.5)),
                    ],
                }),
                Ok(Struct {
                    fields: vec![("value".into(), Float(1.))],
                }),
                Ok(tex("fire.dds")),
            ],
        };
        let c = FlipController::read(&d, 0).unwrap();
        assert_eq!(c.slot, 4);
        assert_eq!(c.sources, [Some("fire.dds".into()), None]);
        assert_eq!([0., 0.25, 0.5].map(|t| c.frame(t)), [0, 1, 0]);
        d.blocks[0]
            .as_mut()
            .unwrap()
            .fields
            .push(("interpolator".into(), Ref(1)));
        assert_eq!(FlipController::read(&d, 0).unwrap().frame(0.), 1);
    }

    #[test]
    fn active_static_sequence_is_not_overridden_by_inactive_loop_and_transitions_cleanly() {
        // Closed is active (weight 1.0, static 0); Open is inactive (weight 0.0, animated loop).
        let d = make_manager_decoded(0x28, None, Some(1.0), Some(0.0), 1.0, CYCLE_LOOP);
        let mut c = FlipController::read(&d, 0).expect("manager flip controller must decode");
        assert_eq!(c.active_sequence_name(), Some("Closed"));
        // Stays on static frame 0 across time instead of jumping to inactive loop.
        assert_eq!([0.0, 0.5, 1.0, 1.5, 3.0].map(|t| c.frame(t)), [0, 0, 0, 0, 0]);

        // Transitioning to "Open" animates and loops cleanly.
        assert!(c.set_sequence("Open"));
        assert_eq!(c.active_sequence_name(), Some("Open"));
        assert_eq!(c.frame(0.0), 0);
        assert_eq!(c.frame(1.0), 1);
        assert_eq!(c.frame(1.99), 1);
        assert_eq!(c.frame(2.0), 0);
        assert_eq!(c.frame(3.0), 1);
    }

    #[test]
    fn sequence_preserves_authored_non_unit_frequency_when_controller_omits_it() {
        // Controller omits frequency; Open sequence is active with authored frequency = 2.0.
        let d = make_manager_decoded(0x28, None, Some(0.0), Some(1.0), 2.0, CYCLE_LOOP);
        let c = FlipController::read(&d, 0).expect("sequence flip controller must decode");
        assert_eq!(c.active_sequence_name(), Some("Open"));
        // At 2.0x frequency over 0..2s: t=0.5s samples 1.0s (frame 1), t=1.0s wraps to 0.0s (frame 0).
        assert_eq!(c.frame(0.0), 0);
        assert_eq!(c.frame(0.5), 1);
        assert_eq!(c.frame(1.0), 0);
        assert_eq!(c.frame(1.5), 1);
    }

    #[test]
    fn non_looping_flip_clamps_at_final_frame_instead_of_wrapping() {
        // Non-looping sequence (`CYCLE_CLAMP == 2`) over 0..2s (frames 0 -> 1 -> 2).
        let d = make_manager_decoded(0x28, None, Some(0.0), Some(1.0), 1.0, CYCLE_CLAMP);
        let c = FlipController::read(&d, 0).expect("clamped sequence controller must decode");
        assert_eq!(c.frame(0.0), 0);
        assert_eq!(c.frame(1.0), 1);
        assert_eq!(c.frame(2.0), 2);
        // Past stop_time stays clamped at final frame 2 (never wraps back to 0).
        assert_eq!(c.frame(2.5), 2);
        assert_eq!(c.frame(10.0), 2);

        // Direct delta-only non-looping controller (`flags` cycle_type = 2 => bit 2 = 0x4).
        let d_delta = Decoded {
            lineage: vec![
                vec!["NiFlipController".into()],
                vec!["NiSourceTexture".into()],
                vec!["NiSourceTexture".into()],
                vec!["NiSourceTexture".into()],
            ],
            blocks: vec![
                Ok(crate::Struct {
                    fields: vec![
                        ("flags".into(), Int(0x4)), // CYCLE_CLAMP
                        ("sources".into(), RefList(vec![1, 2, 3])),
                        ("texture_slot".into(), Int(0)),
                        ("start_time".into(), Float(0.)),
                        ("stop_time".into(), Float(3.)),
                        ("delta".into(), Float(1.)),
                    ],
                }),
                Ok(tex("d0.dds")),
                Ok(tex("d1.dds")),
                Ok(tex("d2.dds")),
            ],
        };
        let cd = FlipController::read(&d_delta, 0).unwrap();
        assert_eq!([0.0, 1.0, 2.0, 3.5, 9.0].map(|t| cd.frame(t)), [0, 1, 2, 2, 2]);
    }

    #[test]
    fn two_independent_instances_maintain_separate_active_sequences() {
        let d = make_manager_decoded(0x28, None, Some(1.0), Some(0.0), 1.0, CYCLE_LOOP);
        let mut inst_a = FlipController::read(&d, 0).unwrap();
        let inst_b = inst_a.clone();
        assert!(inst_a.set_sequence("Open"));
        assert_eq!(inst_a.active_sequence_name(), Some("Open"));
        assert_eq!(inst_b.active_sequence_name(), Some("Closed"));
        assert_eq!(inst_a.frame(1.0), 1);
        assert_eq!(inst_b.frame(1.0), 0);
    }

    #[test]
    fn ambiguous_multi_sequence_controller_abstains_until_live_sequence_binding() {
        // Neither sequence specifies an active weight distinction: must abstain (`None`)
        // instead of guessing index 0.
        let d = make_manager_decoded(0x28, None, None, None, 2.0, CYCLE_CLAMP);
        let c = FlipController::read(&d, 0).unwrap();
        assert!(c.has_sequences());
        assert!(!c.has_unambiguous_default());
        assert_eq!(c.active_sequence_name(), None);
        assert_eq!(c.frame_for_sequence(None, 0.5), None);
        // Once bound to an explicit live sequence name, samples cleanly at sequence-local time.
        assert_eq!(c.frame_for_sequence(Some("Open"), 0.0), Some(0));
        assert_eq!(c.frame_for_sequence(Some("Open"), 0.25), Some(0));
        assert_eq!(c.frame_for_sequence(Some("Open"), 0.5), Some(1));
        assert_eq!(c.frame_for_sequence(Some("Open"), 1.0), Some(2));
        assert_eq!(c.frame_for_sequence(Some("Open"), 4.0), Some(2));
        assert_eq!(c.frame_for_sequence(Some("Closed"), 4.0), Some(0));

        // Pre-scaled SequenceTime (e.g. `Playing.time - start` where Playing already multiplied
        // dt * frequency = 2.0) must NOT multiply by frequency a second time.
        assert_eq!(c.frame_with_clock(Some("Open"), FlipClock::SequenceTime(0.0)), Some(0));
        assert_eq!(c.frame_with_clock(Some("Open"), FlipClock::SequenceTime(0.5)), Some(0));
        assert_eq!(c.frame_with_clock(Some("Open"), FlipClock::SequenceTime(1.0)), Some(1));
        assert_eq!(c.frame_with_clock(Some("Open"), FlipClock::SequenceTime(2.0)), Some(2));
    }
}
