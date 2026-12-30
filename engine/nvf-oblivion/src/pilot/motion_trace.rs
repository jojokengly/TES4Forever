//! [design] Opt-in TES4 pilot diagnostics. All times are pilot simulation seconds.
//! This observer consumes decisions already made by the follower and physics.
use bevy::log::info;
use std::sync::OnceLock;

type Point = [f32; 3];
type Input = (f32, f32, bool);

fn opted_in(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| v == "1")
}

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| opted_in(std::env::var_os("TES4_NAV_TRACE").as_deref()))
}

#[derive(Default)]
struct Sample<T> {
    last: Option<(T, f64)>,
    skipped: u64,
}

impl<T: PartialEq> Sample<T> {
    fn due(&mut self, now: f64, key: T, min_interval: f64) -> Option<u64> {
        if let Some((prior, then)) = &self.last {
            let interval = if *prior == key { 5.0 } else { min_interval };
            if now >= *then && now - then < interval {
                self.skipped = self.skipped.saturating_add(1);
                return None;
            }
        }
        self.last = Some((key, now));
        Some(std::mem::take(&mut self.skipped))
    }
}

/// One observer per walk. It never retains physics, grid or path references.
#[derive(Default)]
pub struct MotionTrace {
    link: Sample<(usize, bool, bool)>,
    control: Sample<(Option<bool>, bool, bool)>,
    plan: Sample<Option<usize>>,
    corner: Sample<(usize, usize, usize)>,
}

fn separation(feet: Point, point: Point) -> (f32, f32) {
    (
        (feet[0] - point[0]).hypot(feet[1] - point[1]),
        feet[2] - point[2],
    )
}

fn vetoed(requested: Input, applied: Input) -> bool {
    (requested.0 != 0. || requested.1 != 0.) && applied.0 == 0. && applied.1 == 0.
}

impl MotionTrace {
    pub fn opt_in() -> Option<Box<Self>> {
        enabled().then(Box::default)
    }

    pub fn install(&mut self, step: usize, now: f64, link: Option<usize>, f: &fnv_nav::Follower) {
        if let Some(skipped) = self.plan.due(now, link, 0.25) {
            info!(target: "nav_trace", step, now, ?link, end = ?f.path.end(),
                radius = f.goal_radius, skipped, "installed");
        }
    }

    pub fn link(
        &mut self,
        step: usize,
        now: f64,
        link: usize,
        enabled: bool,
        bounded: bool,
        feet: Point,
    ) {
        if let Some(skipped) = self.link.due(now, (link, enabled, bounded), 0.) {
            info!(target: "nav_trace", step, now, link, enabled, bounded, ?feet, skipped, "linked arrival");
        }
    }

    pub fn advance(
        &mut self,
        step: usize,
        now: f64,
        prior: usize,
        f: &fnv_nav::Follower,
        feet: Point,
        grounded: Option<bool>,
    ) {
        if prior == f.next {
            return;
        }
        let Some(point) = f.path.legs.get(f.leg).and_then(|l| l.points.get(prior)) else {
            return;
        };
        if let Some(skipped) = self.corner.due(now, (f.leg, prior, f.next), 0.) {
            let (xy, dz) = separation(feet, *point);
            info!(target: "nav_trace", step, now, leg = f.leg, prior, next = f.next,
                ?feet, ?point, xy, dz, ?grounded, skipped, "advanced");
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn control(
        &mut self,
        step: usize,
        now: f64,
        feet: Point,
        target: Option<Point>,
        grounded: Option<bool>,
        climbing: bool,
        requested: Input,
        applied: Input,
    ) {
        let veto = !climbing && vetoed(requested, applied);
        if let Some(skipped) = self.control.due(now, (grounded, climbing, veto), 0.25) {
            info!(target: "nav_trace", step, now, ?feet, ?target, ?grounded, climbing,
                ?requested, ?applied, veto, skipped, "walk control");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_world::pathgrid::{PathGrid, PathGridPoint, PathGridRefLink};

    #[test]
    fn explicit_opt_in_only() {
        assert!(!opted_in(None));
        for other in ["", "0", "true", " 1"] {
            assert!(!opted_in(Some(other.as_ref())));
        }
        assert!(opted_in(Some("1".as_ref())));
    }

    #[test]
    fn permanent_wait_is_sampled_and_enable_is_immediate() {
        use bevy::log::{tracing, tracing_subscriber};
        use std::io::Write;
        use std::sync::{Arc, Mutex};

        #[derive(Clone, Default)]
        struct Capture(Arc<Mutex<Vec<u8>>>);
        impl Write for Capture {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().write(buf)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let capture = Capture::default();
        let writer = capture.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .without_time()
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let mut trace = MotionTrace::default();
            for tick in 0..=9000 {
                trace.link(2, tick as f64 / 100., 15, false, false, [0.; 3]);
            }
            trace.link(2, 90.01, 15, true, false, [0.; 3]);
            trace.control(
                2,
                90.02,
                [0.; 3],
                None,
                Some(true),
                false,
                (1., 0., false),
                (0., 0., false),
            );
        });
        let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        assert_eq!(log.matches("linked arrival").count(), 20);
        assert_eq!(log.matches("enabled=false").count(), 19);
        assert!(log.contains("enabled=true") && log.contains("bounded=false"));
        assert!(log.contains("skipped=499") && log.contains("veto=true"));
    }

    #[test]
    fn disabled_link_heartbeats_then_immediate_enable() {
        let grid = PathGrid {
            cell: 31,
            form_id: 32,
            points: vec![PathGridPoint {
                pos: [0.; 3],
                connection_count: 0,
                auto_generated: false,
                enabled: true,
            }],
            adjacency: vec![vec![]],
            inter_cell: vec![],
            ref_links: vec![PathGridRefLink {
                reference: 33,
                points: vec![0],
            }],
        };
        let mut grids = fnv_nav::PathGrids::assemble([(31, grid)].into(), |id| {
            Some(fnv_nav::Space::Interior(id))
        });
        let link = grids.linked_points_for_ref(33)[0];
        assert!(grids.set_linked_points_enabled(33, false));
        let mut trace = MotionTrace::default();
        for tick in 0..=2000 {
            trace.link(
                7,
                tick as f64 / 100.,
                link,
                grids.is_node_enabled(link),
                false,
                [0.; 3],
            );
            assert!(!grids.is_node_enabled(link));
        }
        assert_eq!(trace.link.last, Some(((link, false, false), 20.)));
        assert!(grids.set_linked_points_enabled(33, true));
        trace.link(7, 20.01, link, grids.is_node_enabled(link), false, [0.; 3]);
        assert_eq!(trace.link.last, Some(((link, true, false), 20.01)));
    }

    #[test]
    fn repeated_wait_counts_only_suppressed_samples() {
        let mut sample = Sample::default();
        assert_eq!(sample.due(0., false, 0.), Some(0));
        for tick in 1..500 {
            assert_eq!(sample.due(tick as f64 / 100., false, 0.), None);
        }
        assert_eq!(sample.due(5., false, 0.), Some(499));
        assert_eq!(sample.due(5.01, true, 0.), Some(0));
    }

    #[test]
    fn veto_requires_requested_movement_and_no_applied_motion() {
        let still = (0., 0., false);
        assert!(!vetoed(still, still));
        assert!(!vetoed((1., 0., false), (0., 1., false)));
        assert!(vetoed((1., -1., false), still));
    }

    #[test]
    fn stacked_corner_keeps_vertical_error_and_cursor() {
        let corner = [100., 0., 320.];
        let feet = [97., 4., 0.];
        let mut f = fnv_nav::Follower::new(fnv_nav::Path {
            legs: vec![fnv_nav::Leg {
                space: fnv_nav::Space::Interior(9),
                points: vec![[0., 0., 320.], corner, [300., 0., 320.]],
                corridor: vec![],
                door: None,
                door_stops: vec![],
                hops: vec![],
            }],
            length: 300.,
            expanded: 0,
            start_snap: 0.,
            goal_snap: 0.,
        });
        let mut trace = MotionTrace::default();
        let prior = f.next;
        let _ = f.steer(feet);
        assert_eq!((prior, f.next), (1, 2));
        trace.advance(2, 0., prior, &f, feet, Some(true));
        assert_eq!(trace.corner.last, Some(((0, 1, 2), 0.)));
        assert_eq!(separation(feet, corner), (5., -320.));
        assert_eq!(separation([97., 4., 320.], corner), (5., 0.));
        assert_eq!(f.next, 2);
    }

    #[test]
    fn supported_input_and_cliff_veto_are_distinct() {
        let mut phys = nvf_play::phys::PhysState::default();
        phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
            Default::default(),
        ));
        let feet = [0., 0., 0.5];
        phys.player = Some(phys.world.add_character(0, Default::default(), feet));
        phys.player.as_mut().unwrap().grounded = true;
        assert!(phys
            .world
            .add_static_box(1, [-95., 0., -5.], [105., 80., 5.]));
        phys.world.update_queries();
        let mut trace = MotionTrace::default();
        for (now, heading, veto) in [
            (0., -std::f32::consts::FRAC_PI_2, false),
            (1., std::f32::consts::FRAC_PI_2, true),
        ] {
            let mut intent = nvf_play::player::MoveIntent {
                forward: 1.,
                ..Default::default()
            };
            super::super::constrain_intent(&mut phys, feet, heading, &mut intent);
            let applied = (intent.forward, intent.right, intent.jump);
            trace.control(
                1,
                now,
                feet,
                None,
                Some(true),
                false,
                (1., 0., false),
                applied,
            );
            assert_eq!(trace.control.last, Some(((Some(true), false, veto), now)));
        }
    }
}
