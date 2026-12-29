use super::DefenseClock;
#[test]
fn t145b_defense_does_not_age_walk() {
    let mut wall = 2.1_f64;
    let mut step_from = 0.;
    let mut clock = DefenseClock::default();
    for _ in 0..2 {
        let began = wall;
        clock.begin(Some(40.));
        for frame in 0..240 {
            wall += 0.25;
            step_from += 0.25;
            clock.interrupt(0.25, frame < 80, frame >= 80 && frame % 2 == 0);
            assert!(clock.active_time(wall) < 90.);
        }
        assert!((wall - began - 60.).abs() < 1e-6);
        assert_eq!(
            clock.report(Some(31.)),
            "approaching 20.0s, attack input 20.0s, net target health loss 9.0"
        );
    }
    assert!((wall - step_from - 2.1).abs() < 1e-6);
    assert!((clock.active_time(wall) - 2.1).abs() < 1e-6);
    assert!(clock.active_time(wall + 87.8) < 90.);
    assert!(clock.active_time(wall + 88.) >= 90.);
    assert_eq!(DefenseClock::default().active_time(90.), 90.);
}
