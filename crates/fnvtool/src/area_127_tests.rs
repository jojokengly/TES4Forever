use super::*;
type Fixture = (GameData, FormStore, RefTable);

fn extended(b: u32) -> Fixture {
    with_body(b, walker)
}

fn with_body(b: u32, body: fn(&Game<'_>, FormId) -> Option<Body>) -> Fixture {
    let mut f = scene(b, b"SEFF", 2, 0, false, Some(body), 180.);
    let s = &mut f.0.effect_items.get_mut(&FormId(b)).unwrap()[0];
    s.duration = 2;
    s.area = 300;
    let spell = Arc::make_mut(f.0.headless_magic.as_mut().unwrap())
        .spells
        .get_mut(&FormId(b))
        .unwrap();
    spell.effects[0].duration = 2;
    spell.effects[0].area = 300;
    f
}

#[test]
fn lost_coverage_after_launch_never_dispatches_or_refunds() {
    let b = 0x9270;
    let f = with_body(b, |g, _| (g.frame == 0).then_some(Body::walker(100., 1.)));
    let before = run(&f, b, json!([]));
    let t = run(&f, b, json!([at_actor(b)]));
    let hit = &hits(&t)[0];
    assert!(hit["error"].is_string(), "{hit}");
    assert_eq!(hit["landed"], false);
    assert_eq!(
        mana(&before) - mana(&t),
        t["observations"][0]["magicka_cost"].as_f64().unwrap()
    );
    assert!(!t["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "effect_started"));
}

#[test]
fn covered_interior_projectile() {
    let b = 0x9010;
    let f = extended(b);
    let t = run(&f, b, json!([at_actor(b)]));
    assert!(t["steps"][0]["error"].is_null(), "{}", t["steps"]);
    let hit = &t["observations"][0]["impacts"][0];
    assert_eq!(hit["started"], true, "{hit}");
    assert_eq!(hit["radius"], 6400.);
}

#[test]
fn later_drain_rejects_every_slot_before_payment() {
    let b = 0x9020;
    let mut f = extended(b);
    let slots = f.0.effect_items.get_mut(&FormId(b)).unwrap();
    let mut drain = slots[0].clone();
    drain.effect = FormId(b + 14);
    drain.duration = 5;
    drain.area = 50;
    drain.magnitude = 1;
    slots.push(drain);
    let spell = Arc::make_mut(f.0.headless_magic.as_mut().unwrap())
        .spells
        .get_mut(&FormId(b))
        .unwrap();
    let mut item = spell.effects[0];
    item.effect_sig = *b"DRHE";
    item.duration = 5;
    item.area = 50;
    item.magnitude = 1;
    spell.effects.push(item);
    let err = no_payment(&f, b, at_actor(b));
    eprintln!("mixed dur>0 cast refused before payment: {err}");
    assert!(err.contains("duration"), "{err}");
    let spell = Arc::make_mut(f.0.headless_magic.as_mut().unwrap())
        .spells
        .get_mut(&FormId(b))
        .unwrap();
    spell.effects.remove(0);
    f.0.effect_items.get_mut(&FormId(b)).unwrap().remove(0);
    f.0.script_effects.remove(&(FormId(b), 0));
    assert!(no_payment(&f, b, at_actor(b)).contains("duration"));
}

use fnv_game::ai::headless::{SpellAim, SpellGeometry, SpellHit, SpellOwner};
use fnv_game::oblivion_magic::{MGEF_FLAG_NO_AREA, SPEL_FLAG_IGNORE_LOS};

fn walker(_: &Game<'_>, _: FormId) -> Option<Body> {
    Some(Body::walker(100., 1.))
}

// The unmodified master has one direct script. Supply the winning slots,
// indexed programs and delivery flags with a real second plugin.
fn revised(b: u32, flags: u8, no_area: bool, slots: &[(u32, u32)]) -> Fixture {
    let mut bytes = header(true);
    let mut spit = [0; 16];
    spit[4] = 10;
    spit[12] = 1 | flags;
    let mut record = [
        sub(b"EDID", format!("Revision{b}\0").as_bytes()),
        sub(b"FULL", b"Cercle\0"),
        sub(b"SPIT", &spit),
    ]
    .concat();
    for &(area, index) in slots {
        let mut effect = [0; 24];
        effect[..4].copy_from_slice(b"SEFF");
        effect[8..12].copy_from_slice(&area.to_le_bytes());
        effect[12] = 2;
        effect[16] = 2;
        let mut script = [0; 16];
        script[..4].copy_from_slice(&(b + index).to_le_bytes());
        record.extend(sub(b"EFID", b"SEFF"));
        record.extend(sub(b"EFIT", &effect));
        record.extend(sub(b"SCIT", &script));
    }
    bytes.extend(group(b"SPEL", 0, &rec(b"SPEL", b, 0, &record)));
    bytes.extend(group(
        b"SCPT",
        0,
        &script(
            b + 8,
            b + 5,
            fnv_game::game::event::SCRIPT_EFFECT_START,
            256,
        ),
    ));
    if no_area {
        let mut m = [0; 64];
        m[..4].copy_from_slice(&MGEF_FLAG_NO_AREA.to_le_bytes());
        m[4..8].copy_from_slice(&1f32.to_le_bytes());
        m[12] = 1;
        bytes.extend(group(
            b"MGEF",
            0,
            &rec(
                b"MGEF",
                b + 13,
                0,
                &[sub(b"EDID", b"SEFF\0"), sub(b"DATA", &m)].concat(),
            ),
        ));
    }
    scene_with_revision(b, b"SEFF", 2, 0, false, Some(walker), (500., Some(bytes)))
}

fn hits(t: &Value) -> &[Value] {
    assert!(
        t["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|x| x.get("error").is_none()),
        "{}",
        t["steps"]
    );
    t["observations"][0]["impacts"].as_array().unwrap()
}

#[test]
fn per_slot_winners_order_and_no_area() {
    for (b, slots) in [(0x9211, [(8, 7), (20, 8)]), (0x9810, [(20, 8), (8, 7)])] {
        let f = revised(b, SPEL_FLAG_IGNORE_LOS, false, &slots);
        let t = run(
            &f,
            b,
            json!([at_actor(b),{"op":"save_load"},{"op":"wait_frames","frames":150}]),
        );
        let rows = hits(&t);
        assert_eq!(rows.len(), 2);
        for (i, (area, _)) in slots.iter().enumerate() {
            let hit = &rows[i];
            assert_eq!(hit["actor"], FormId(b + 10).to_string());
            assert_eq!(hit["started"], true, "{hit}");
            let extra = hit["splash"].as_array().unwrap();
            assert_eq!(extra.len(), if *area == 8 { 0 } else { 2 }, "{hit}");
            if *area == 20 {
                assert_eq!(extra[0]["object"], FormId(b + 3).to_string());
                assert_eq!(extra[1]["actor"], FormId(b + 17).to_string());
            }
        }
        let events = t["events"].as_array().unwrap();
        for kind in ["effect_started", "effect_finished"] {
            assert_eq!(
                events.iter().filter(|e| e["kind"] == kind).count(),
                4,
                "{events:?}"
            );
        }
        assert!(!events.iter().any(|e| matches!(
            e["kind"].as_str(),
            Some("call_failed" | "script_error" | "crime" | "combat_started")
        )));
        let f = revised(b, 0, true, &[(300, 7)]);
        let t = run(&f, b, json!([at_actor(b)]));
        assert!(hits(&t)[0].get("splash").is_none());
        assert_eq!(hits(&t)[0]["started"], true);
    }
}

#[test]
fn extended_los_and_direct_only_sibling() {
    let b = 0x9040;
    let f = revised(b, 0, false, &[(300, 7), (0, 8)]);
    let t = run(&f, b, json!([at_actor(b)]));
    let rows = hits(&t);
    // The directly struck body occludes the rear actor and container.
    assert_eq!(rows[0]["splash"], json!([]), "{}", rows[0]);
    assert!(rows[1].get("splash").is_none());
    assert_eq!(rows[1]["started"], true);
    let f = revised(b, SPEL_FLAG_IGNORE_LOS, false, &[(300, 7)]);
    assert!(no_payment(&f, b, cast(b)).contains("unobstructed"));
}

fn scene_case(b: u32, space: Space, unknown: bool, wall: bool) -> Case {
    let cell = FormId(b + 1);
    let mut entries = vec![];
    if wall {
        entries.push(Entry {
            id: FormId(b + 3),
            base: FormId(b + 2),
            door: None,
            speedtree: None,
            pose: RefPose {
                form_id: b + 3,
                position: [0.; 3],
                rotation: Iso::IDENTITY.rotation,
                scale: 1.,
            },
            geometry: Some(fnv_phys::RefCollision {
                base_sig: Some(*b"CONT"),
                objects: vec![block([4., 60., 100.])],
                water: vec![],
            }),
        });
    }
    Case {
        assets: Arc::new(Assets {
            cells: BTreeMap::from([(
                cell,
                Cell {
                    space,
                    land: None,
                    water: None,
                    entries,
                    drops: None,
                },
            )]),
            grids: BTreeMap::new(),
            spaces: HashMap::new(),
            beds: Default::default(),
            creatures: BTreeMap::new(),
            unknown: if unknown {
                BTreeMap::from([(cell, vec![FormId(b + 3)])])
            } else {
                BTreeMap::new()
            },
            diagnostics: BTreeMap::new(),
        }),
        body: walker,
        scene: Mutex::new(SceneCache::default()),
        stair_cache: Mutex::new(StairCache::default()),
        spells: Some(spell_geometry::Spells {
            eye: |_| Some([0., 0., 60.]),
            scene: Mutex::new(None),
        }),
    }
}

#[test]
fn measured_radius_barrier_and_coverage() {
    let b = 0x9a01;
    let (d, f, r) = extended(b);
    let mut g = Game::new(
        &d,
        fnv_sim::World::new(&f, &r, Default::default()),
        Default::default(),
    );
    g.new_game();
    let cell = FormId(b + 1);
    g.set_loaded([cell].into_iter().collect());
    g.set_actor_place(FormId::PLAYER_REF, Some(cell), [-80., 0., 0.], 0.)
        .unwrap();
    let target = FormId(b + 17);
    g.set_actor_place(target, Some(cell), [200., 0., 0.], 0.)
        .unwrap();
    g.set_actor_place(FormId(b + 10), Some(cell), [0., 300., 0.], 0.)
        .unwrap();
    let hit = SpellHit {
        owner: SpellOwner::Other,
        point: [0., 0., 64.],
        normal: [1., 0., 0.],
    };
    let geom = scene_case(b, Space::Interior(cell.0), false, true);
    let query =
        |g: &Game, radius, ignore| geom.extended_splash(g, cell, hit, radius, ignore).unwrap();
    assert!(!query(&g, 200., false).contains(&SpellOwner::Actor(target)));
    assert!(query(&g, 200., true).contains(&SpellOwner::Actor(target)));
    assert!(!query(&g, 199.99, true).contains(&SpellOwner::Actor(target)));
    g.world.set_enabled(FormId(b + 3), false).unwrap();
    assert_eq!(query(&g, 200., false), [SpellOwner::Actor(target)]);
    g.extra.entry(target).or_default().dead = true;
    assert!(query(&g, 200., true).is_empty());
    for (space, unknown) in [(Space::World(1), false), (Space::Interior(cell.0), true)] {
        assert!(scene_case(b, space, unknown, false)
            .extended_splash(&g, cell, hit, 200., true)
            .is_err());
    }
    assert!(geom
        .extended_splash(&g, cell, hit, f32::INFINITY, false)
        .is_err());
    assert!(geom
        .extended_splash(
            &g,
            cell,
            SpellHit {
                normal: [0.; 3],
                ..hit
            },
            200.,
            false
        )
        .is_err());
}

#[test]
fn counter_limits_and_missing_inputs() {
    let b = 0x9b21;
    let many = revised(b, 0, false, &[(300, 7); 9]);
    assert!(no_payment(&many, b, at_actor(b)).contains("budget"));
    let mut f = extended(b);
    f.0.script_effects.remove(&(FormId(b), 0));
    assert!(no_payment(&f, b, at_actor(b)).contains("script"));
    let mut f = extended(b);
    f.0.form_flags.insert(FormId(b + 7), 32);
    no_payment(&f, b, at_actor(b));
    let (d, forms, refs) = extended(b);
    let mut g = Game::new(
        &d,
        fnv_sim::World::new(&forms, &refs, Default::default()),
        Default::default(),
    );
    g.new_game();
    let cell = FormId(b + 1);
    g.set_loaded([cell].into_iter().collect());
    g.set_actor_place(FormId::PLAYER_REF, Some(cell), [-80., 0., 0.], 0.)
        .unwrap();
    let geom = scene_case(b, Space::Interior(cell.0), false, true);
    for i in 0..32 {
        g.world
            .place(
                FormId(b + 9),
                Some(cell),
                [0., 30. + i as f32, 0.],
                [0.; 3],
                1,
            )
            .unwrap();
    }
    let hit = SpellHit {
        owner: SpellOwner::Other,
        point: [0., 0., 64.],
        normal: [1., 0., 0.],
    };
    let result = geom.extended_splash(&g, cell, hit, 300., false);
    assert!(result.unwrap_err().contains("budget"));
    g.set_loaded(Default::default());
    assert!(geom.extended_splash(&g, cell, hit, 300., true).is_err());
}

#[test]
fn surface_callback_disables_a_pending_actor() {
    let b = 0x9540;
    let mut bytes = header(true);
    let mut code = vec![29, 0, 0, 0, 16, 0, 6, 0];
    code.extend(fnv_game::game::event::ON_MAGIC_EFFECT_HIT.to_le_bytes());
    // A surface listener disables the actor behind the direct recipient.
    code.extend([8, 0, 0, 0, 28, 0, 1, 0, 0x22, 0x10, 0, 0, 17, 0, 0, 0]);
    let mut h = [0; 20];
    h[4] = 1;
    h[8] = code.len() as u8;
    h[18] = 1;
    bytes.extend(group(
        b"SCPT",
        0,
        &rec(
            b"SCPT",
            b + 4,
            0,
            &[
                sub(b"EDID", b"Reconsider\0"),
                sub(b"SCHR", &h),
                sub(b"SCDA", &code),
                sub(b"SCRO", &(b + 17).to_le_bytes()),
            ]
            .concat(),
        ),
    ));
    let mut f = scene_with_revision(b, b"SEFF", 2, 0, false, Some(walker), (180., Some(bytes)));
    let spell = Arc::make_mut(f.0.headless_magic.as_mut().unwrap())
        .spells
        .get_mut(&FormId(b))
        .unwrap();
    spell.flags |= SPEL_FLAG_IGNORE_LOS;
    spell.effects[0].area = 300;
    f.0.effect_items.get_mut(&FormId(b)).unwrap()[0].area = 300;
    let t = run(&f, b, json!([at_actor(b)]));
    let hit = &hits(&t)[0];
    assert_eq!(hit["started"], true, "{hit}");
    assert_eq!(hit["splash"].as_array().unwrap().len(), 1, "{hit}");
    assert_eq!(hit["splash"][0]["object"], FormId(b + 3).to_string());
    assert_eq!(hit["splash"][0]["listener"], true);
    let events = t["events"].as_array().unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e["kind"] == "effect_started")
            .count(),
        2
    );
    assert!(!events
        .iter()
        .any(|e| matches!(e["kind"].as_str(), Some("call_failed" | "script_error"))));
}

// Supply the existing geometry for aim and flight but do not opt into the
// new contract. Ordinary ray support cannot certify area coverage.
struct Legacy(Arc<dyn fnv_game::ai::headless::Navigation>);
impl SpellGeometry for Legacy {
    fn aim(&self, g: &Game<'_>, target: FormId, reach: f32) -> Result<SpellAim, String> {
        self.0.spell_geometry().unwrap().aim(g, target, reach)
    }
    fn ray(
        &self,
        g: &Game<'_>,
        aim: SpellAim,
        from: Pos,
        length: f32,
    ) -> Result<Option<SpellHit>, String> {
        self.0.spell_geometry().unwrap().ray(g, aim, from, length)
    }
}
impl fnv_game::ai::headless::Navigation for Legacy {
    fn spell_geometry(&self) -> Option<&dyn SpellGeometry> {
        Some(self)
    }
    fn grid(&self, cell: FormId) -> Option<&fnv_world::pathgrid::PathGrid> {
        self.0.grid(cell)
    }
    fn speed(&self, g: &Game<'_>, actor: FormId) -> f32 {
        self.0.speed(g, actor)
    }
    fn walkable(&self, g: &Game<'_>, actor: FormId, a: Pos, b: Pos) -> bool {
        self.0.walkable(g, actor, a, b)
    }
    fn contact(&self, g: &Game<'_>, actor: FormId, target: FormId) -> bool {
        self.0.contact(g, actor, target)
    }
}

#[test]
fn legacy_ray_provider_is_not_area_authority() {
    let b = 0x9d00;
    let mut f = extended(b);
    f.0.headless_navigation = Some(Arc::new(Legacy(f.0.headless_navigation.take().unwrap())));
    assert!(no_payment(&f, b, at_actor(b)).contains("extended spell area coverage unavailable"));
}
