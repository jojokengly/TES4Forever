//! End-to-end scheduler parity without granting geometry to the test host.
use super::*;
use crate::runner;
use serde_json::Value;
use std::{path::Path, sync::Arc};

struct Closed;
impl crate::ai::headless::Navigation for Closed {
    fn grid(&self, _: FormId) -> Option<&fnv_world::pathgrid::PathGrid> {
        None
    }
    fn speed(&self, _: &Game<'_>, _: FormId) -> f32 {
        0.
    }
    fn walkable(&self, _: &Game<'_>, _: FormId, _: [f32; 3], _: [f32; 3]) -> bool {
        false
    }
    fn contact(&self, _: &Game<'_>, _: FormId, _: FormId) -> bool {
        false
    }
}

#[test]
fn phase_gate_installed() {
    let Ok(root) = std::env::var("NVF_PHASE_GATE") else { return };

    let read = |p: std::path::PathBuf| -> Value { serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap() };
    let m = read(root.into());
    let plugins: Vec<_> = m["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| fnv_esm::Plugin::open(Path::new(p.as_str().unwrap())).unwrap())
        .collect();
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let schema = fnv_esm::Schema::load_dir(Path::new(m["schema"].as_str().unwrap())).unwrap();
    let forms = fnv_sim::FormStore::build(&lo, &schema);
    let refs = fnv_sim::RefTable::build(&lo, &schema);
    let mut data = crate::GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    data.headless_navigation = Some(Arc::new(Closed));

    continuation_guards(&data, &forms, &refs);
    let replay = |raw: &Value| {
        let t = runner::run(&data, &forms, &refs, &runner::parse_input_value(raw).unwrap()).unwrap();
        assert!(t["runner_error"].is_null());
        assert!(t["given_errors"].as_array().unwrap().is_empty());
        for step in t["steps"].as_array().unwrap() {
            assert!(step.get("error").is_none(), "{step}");
        }
        assert!(t["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| !matches!(e["kind"].as_str(), Some("call_failed" | "script_error"))));
        t
    };
    for pair in m["pairs"].as_array().unwrap() {
        let mut raw = read(pair["file"].as_str().unwrap().into());
        let warm = replay(&raw);
        let cuts = pair["cuts"].as_array().unwrap();
        assert!(!cuts.is_empty());
        for cut in cuts {
            raw["actions"]
                .as_array_mut()
                .unwrap()
                .insert(cut.as_u64().unwrap() as usize, serde_json::json!({"op":"save_load","label":"checkpoint"}));
        }
        let resumed = replay(&raw);
        let a = warm["events"].as_array().unwrap();
        let b = resumed["events"].as_array().unwrap();
        eprintln!("{} vs {} events, first mismatch {:?}", a.len(), b.len(), a.iter().zip(b).position(|(x, y)| x != y));
        assert!(a == b, "raw event stream mismatch");
        assert!(warm["final"] == resumed["final"], "final snapshot mismatch");
        assert_eq!(
            resumed["observations"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|o| o["label"] == "checkpoint" && o["bytes"].as_u64().is_some_and(|v| v > 0))
                .count(),
            cuts.len()
        );
    }
}

// Check the private continuation boundary independently of replay equality.
fn continuation_guards(data: &crate::GameData, forms: &fnv_sim::FormStore, refs: &fnv_sim::RefTable) {
    let cfg = crate::game::GameConfig { headless_packages: true, package_interval: Some(10.), ..Default::default() };
    let new_game = || Game::new(data, fnv_sim::World::new(forms, refs, Default::default()), cfg);
    let mut old = new_game();
    let mut next = new_game();
    old.low_travel_scan(false);
    assert!(old.low_travel.ready);
    let actor = old.low_travel.residents.pop_front().unwrap();
    next.resume_low_travel(&mut old);
    assert!(next.low_travel.residents.is_empty());
    old.low_travel.residents.push_front(actor);
    next.cfg.package_interval = None;
    next.resume_low_travel(&mut old);
    assert!(next.low_travel.residents.is_empty());
    next.cfg = cfg;
    old.low_travel.due.remove(&actor);
    next.world.get(actor).unwrap().pos[0] += 512.;
    next.resume_low_travel(&mut old);
    assert_eq!(next.low_travel.residents.front(), Some(&actor));
    assert!(next.low_travel.due.contains(&actor));
    assert!(!next.low_travel.ready && next.low_travel.exits.is_empty() && next.low_travel.prechecked_doors.is_empty());
    let other = next.low_travel.residents[1];
    next.low_travel.due.remove(&other);
    next.queue_travel_check(other);
    assert!(next.low_travel.due.contains(&other));
    next.low_travel_scan(false);
    assert!(next.low_travel.ready && !next.low_travel.exits.is_empty());
}
