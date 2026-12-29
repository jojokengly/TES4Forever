use super::*;

fn trial_object(t: &Trial<'_>, override_calls: Option<&[u8]>, run: impl FnOnce(&mut Game<'_>, InstKey)) {
    let tes4 = t.order.is_empty();
    let b = t.script;
    let mut raw = tes4_header_with_masters(tes4, 10, if t.prefix { &["Root.esm"] } else { &[] });
    let mut plugins = Vec::new();
    let file = t.order.first().copied().unwrap_or("Origin.esm");
    if t.prefix {
        let mut root = tes4_header_with_masters(true, 3, &[]);
        root.extend(player_groups(true).concat());
        plugins.push(Plugin::parse(&root, "Root.esm".into()).unwrap());
    } else {
        raw.extend(player_groups(tes4).concat());
    }
    raw.extend(t.unit(&t.calls));
    if t.extra_forms {
        raw.extend(operands(b, true));
    }
    let base = b + 7;
    let r = FormId(b + 8);
    let fields = [sub(b"EDID", b"ContactFixture\0"), sub(b"SCRI", &b.to_le_bytes())].concat();
    raw.extend(grup_top(b"ACTI", &rec(b"ACTI", base, 0, &fields, tes4), tes4));
    let cell = b + 9;
    let placed = rec(
        b"REFR",
        r.0,
        0,
        &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
        tes4,
    );
    raw.extend(grup_top(
        b"CELL",
        &[
            rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), tes4),
            grup_children(cell, 6, &grup_children(cell, 8, &placed, tes4), tes4),
        ]
        .concat(),
        tes4,
    ));
    plugins.push(Plugin::parse(&raw, file.into()).unwrap());
    if let Some(calls) = override_calls {
        let mut patch = tes4_header_with_masters(true, 1, &[file]);
        patch.extend(t.unit(calls));
        plugins.push(Plugin::parse(&patch, "Change.esp".into()).unwrap());
    }
    for (i, n) in t.order.iter().enumerate().skip(1) {
        plugins.push(Plugin::parse(&tes4_header_with_masters(false, 1, &t.order[..i]), (*n).into()).unwrap());
    }
    let (data, forms, refs) = build_from_plugins(tes4, plugins);
    let mut g = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig {
            strict: true,
            ..Default::default()
        },
    );
    run(&mut g, InstKey::Ref { reference: r });
}

fn send(g: &mut Game<'_>, key: InstKey, ev: u16) {
    let InstKey::Ref { reference } = key else {
        unreachable!()
    };
    assert!(g.ref_event(reference, ev, None, None));
}

#[test]
fn object_continues_but_quest_returns() {
    for op in [0x1022, 0x105e] {
        let t = Trial {
            calls: dot(2, op, &[]),
            ..Default::default()
        };
        t.scene(None, true, |g, k| {
            t.pass(g, k);
            assert_eq!(g.var(k, 2).num(), 1.);
            assert_eq!(g.var(k, 3).num(), 0.);
            assert!(errors(g).is_empty());
        });
        let t = Trial { object: true, ..t };
        trial_object(&t, None, |g, k| {
            send(g, k, t.event);
            assert_eq!(g.var(k, 3).num(), 1.);
            assert_eq!(g.var(k, 5).num(), 1.);
            assert!(errors(g).is_empty());
        });
    }
}

#[test]
fn object_scope_override_and_cold_rebind() {
    for prefix in [false, true] {
        let t = Trial {
            object: true,
            prefix,
            script: if prefix { 0x0100_8160 } else { 0x9100 },
            names: &["vide", "avant", "apres", "sujet", "suite"],
            ..Default::default()
        };
        trial_object(&t, None, |g, k| {
            send(g, k, t.event);
            let s = g.checked_snapshot().unwrap();
            let w = World::restore(g.world.forms, g.world.placed, &s.sim).unwrap();
            let mut cold = Game::restore(g.data, w, g.cfg, &s).unwrap();
            cold.store(k, Some(FormId(t.script)), 1, Value::NONE, "probe", false);
            send(&mut cold, k, t.event);
            assert_eq!(cold.var(k, 3).num(), 2.);
            assert!(errors(g).is_empty() && errors(&cold).is_empty());
            cold.store(k, Some(FormId(t.script)), 1, Value::Num(-0.25), "probe", false);
            send(&mut cold, k, t.event);
            assert_eq!(errors(&cold), ["0x1064"]);
        });
    }
    let t = Trial {
        object: true,
        ..Default::default()
    };
    trial_object(&t, Some(&dot(2, 0x10ec, b"\x01\0n\x01\0\0\0")), |g, k| {
        send(g, k, t.event);
        assert_eq!(errors(g), ["0x10EC"]);
        assert_eq!(g.var(k, 3).num(), 1.);
    });
}

#[test]
fn activator_must_be_a_distinct_local_and_event_matters() {
    for (ev, arg, flag, bound, post, diagnostic) in [
        (event::GAME_MODE, 4, 1, false, 0., false),
        (event::GAME_MODE, 2, 1, false, 1., true),
        (event::GAME_MODE, 4, 0, false, 1., true),
        (event::ON_ACTIVATE, 4, 1, false, 1., true),
        (event::ON_ACTIVATE, 4, 1, true, 1., false),
    ] {
        let t = Trial {
            object: true,
            event: ev,
            calls: dot(2, 0x100d, &[2, 0, b'r', arg, 0, b'n', flag, 0, 0, 0]),
            ..Default::default()
        };
        trial_object(&t, None, |g, k| {
            let InstKey::Ref { reference } = k else { unreachable!() };
            if bound {
                g.store(k, Some(FormId(t.script)), 4, Value::Ref(reference.0), "probe", false);
            }
            send(g, k, ev);
            assert_eq!(g.var(k, 3).num(), post);
            assert_eq!(g.var(k, 5).num(), post);
            assert_eq!(errors(g).len(), usize::from(diagnostic), "{ev} {arg} {flag} {bound}");
        });
    }
}

#[test]
fn absent_and_unmeasured_object_calls_remain_visible() {
    for t in [
        Trial {
            object: true,
            slot: 65537,
            ..Default::default()
        },
        Trial {
            object: true,
            slot: 0,
            ..Default::default()
        },
        Trial {
            object: true,
            slot: 32,
            ..Default::default()
        },
        Trial {
            object: true,
            integer: true,
            ..Default::default()
        },
        Trial {
            object: true,
            event: event::ON_HIT,
            ..Default::default()
        },
        Trial {
            object: true,
            event: event::ON_MAGIC_EFFECT_HIT,
            calls: dot(2, 0x1013, b"\x02\0\x03\0n\x01\0\0\0"),
            ..Default::default()
        },
        Trial {
            object: true,
            calls: dot(2, 0x101c, b"\x01\0r\x03\0"),
            ..Default::default()
        },
        Trial {
            object: true,
            calls: dot(2, 0x1113, &[]),
            ..Default::default()
        },
        Trial {
            object: true,
            order: &["Fallout3.esm"],
            ..Default::default()
        },
        Trial {
            object: true,
            order: &["FalloutNV.esm"],
            ..Default::default()
        },
        Trial {
            object: true,
            order: &["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm"],
            ..Default::default()
        },
    ] {
        trial_object(&t, None, |g, k| {
            send(g, k, t.event);
            assert_eq!(errors(g).len(), 1, "{:?} {}", t.calls, t.event);
            assert_eq!(g.var(k, 3).num(), 1.);
        });
    }
}

pub(super) fn operands(b: u32, object: bool) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (i, tag) in [b"MISC", b"PACK", b"FACT", b"MGEF"].into_iter().enumerate() {
        let name = if tag == b"MGEF" {
            b"TEST\0".to_vec()
        } else {
            format!("Input{i}\0").into_bytes()
        };
        bytes.extend(grup_top(
            tag,
            &rec(tag, b + 20 + i as u32, 0, &sub(b"EDID", &name), true),
            true,
        ));
    }
    if object {
        bytes.extend(grup_top(
            b"SPEL",
            &rec(b"SPEL", b + 2, 0, &sub(b"EDID", b"Pulse\0"), true),
            true,
        ));
    }
    bytes
}

#[test]
fn mapped_form_operands_keep_statement_and_query_sites_separate() {
    let arg = |i| vec![1, 0, b'r', i, 0];
    let query = |op, i| set(4, &[vec![32, b'r', 2, 0, b'X'], cmd(op, &arg(i))].concat());
    let remove = dot(2, 0x1052, b"\x02\0r\x05\0n\x01\0\0\0");
    let package = dot(2, 0x1097, &arg(6));
    for (ev, calls) in [
        (
            event::GAME_MODE,
            vec![
                query(0x1088, 1),
                query(0x1116, 7),
                dot(2, 0x10ec, b"\x01\0n\0\0\0\0"),
                dot(2, 0x1124, &arg(8)),
                dot(2, 0x1016, &arg(1)),
                dot(2, 0x101c, &arg(3)),
                dot(2, 0x1064, &[]),
                dot(2, 0x1013, b"\x02\0\x03\0n\x01\0\0\0"),
                remove.clone(),
                package.clone(),
            ],
        ),
        (
            event::ON_LOAD,
            vec![
                set(4, &expression(2, 0x1113)),
                dot(2, 0x101c, &arg(3)),
                dot(2, 0x1064, &[]),
            ],
        ),
    ] {
        let t = Trial {
            extra_forms: true,
            object: true,
            event: ev,
            calls: calls.concat(),
            ..Default::default()
        };
        trial_object(&t, None, |g, k| {
            g.store(k, Some(FormId(t.script)), 4, Value::Num(17.), "probe", false);
            send(g, k, ev);
            assert!(errors(g).is_empty(), "{:?}", errors(g));
            assert_eq!(g.var(k, 3).num(), 1.);
            assert_eq!(g.var(k, 4), Value::ZERO);
        });
    }
    for calls in [remove, package] {
        let t = Trial {
            extra_forms: true,
            calls: [set(4, b" 17"), query(0x1088, 1), calls].concat(),
            ..Default::default()
        };
        t.scene(None, true, |g, k| {
            t.pass(g, k);
            assert!(errors(g).is_empty(), "{:?}", errors(g));
            assert_eq!(g.var(k, 4), Value::ZERO);
            assert_eq!(g.var(k, 3).num(), 0.);
        });
    }
}

#[test]
fn excluded_events_and_wrong_owner_cannot_borrow_provenance() {
    let t = Trial {
        extra_forms: true,
        object: true,
        event: event::ON_HIT,
        calls: set(4, &[vec![32, b'r', 2, 0, b'X'], cmd(0x1116, b"\x01\0r\x07\0")].concat()),
        ..Default::default()
    };
    trial_object(&t, None, |g, k| {
        send(g, k, t.event);
        assert_eq!(errors(g), ["0x1116"]);
    });
    let t = Trial {
        object: true,
        ..Default::default()
    };
    trial_object(&t, None, |g, k| {
        let InstKey::Ref { reference } = k else { unreachable!() };
        g.run_event(
            k,
            FormId(t.script),
            t.event,
            None,
            RunCtx {
                self_ref: Some(FormId::PLAYER_REF),
                ..Default::default()
            },
        );
        assert_eq!(errors(g), ["0x1064"]);
        let alt = InstKey::Ref {
            reference: FormId::PLAYER_REF,
        };
        g.run_event(
            alt,
            FormId(t.script),
            t.event,
            None,
            RunCtx {
                self_ref: Some(FormId::PLAYER_REF),
                ..Default::default()
            },
        );
        assert_eq!(g.var(alt, 3).num(), 1.);
        assert_ne!(reference, FormId::PLAYER_REF);
    });
}
