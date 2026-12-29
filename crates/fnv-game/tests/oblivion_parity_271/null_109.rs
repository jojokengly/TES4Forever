use super::*;
use fnv_game::{
    game::{event, InstKey, RunCtx},
    trace::EventKind,
};

fn cmd(op: u16, bytes: &[u8]) -> Vec<u8> {
    [op.to_le_bytes().as_slice(), &(bytes.len() as u16).to_le_bytes(), bytes].concat()
}

fn set(index: u8, expr: &[u8]) -> Vec<u8> {
    cmd(
        21,
        &[&[b'f', index, 0][..], &(expr.len() as u16).to_le_bytes(), expr].concat(),
    )
}

fn dot(slot: u8, op: u16, args: &[u8]) -> Vec<u8> {
    [vec![28, 0, slot, 0], cmd(op, args)].concat()
}

fn expression(slot: u8, op: u16) -> Vec<u8> {
    [vec![32, b'r', slot, 0, b'X'], cmd(op, &[])].concat()
}

fn block(event: u16, body: &[u8]) -> Vec<u8> {
    let size = (body.len() as u32 + 4).to_le_bytes();
    [
        cmd(16, &[event.to_le_bytes().as_slice(), &size].concat()),
        body.to_vec(),
        cmd(17, &[]),
    ]
    .concat()
}

struct Trial<'a> {
    script: u32,
    slot: u32,
    calls: Vec<u8>,
    names: &'a [&'a str],
    order: &'a [&'a str],
    event: u16,
    object: bool,
    integer: bool,
    extra_forms: bool,
    prefix: bool,
}

impl Default for Trial<'_> {
    fn default() -> Self {
        Self {
            script: 0x8100,
            slot: 1,
            calls: dot(2, 0x1064, &[]),
            names: &["subject", "before", "after", "answer", "later"],
            order: &[],
            event: event::GAME_MODE,
            object: false,
            integer: false,
            extra_forms: false,
            prefix: false,
        }
    }
}

impl Trial<'_> {
    fn unit(&self, calls: &[u8]) -> Vec<u8> {
        let tes4 = self.order.is_empty();
        let body = [set(2, b" f\x02\0 1 +"), calls.to_vec(), set(3, b" f\x03\0 1 +")].concat();
        let code = [
            cmd(29, &[]),
            block(self.event, &body),
            block(self.event, &set(5, b" f\x05\0 1 +")),
        ]
        .concat();
        let kind = u32::from(!self.object) | (u32::from(!tes4) << 16);
        let refs = if self.extra_forms { 8 } else { 4 };
        let hdr: Vec<_> = [0, refs, code.len() as u32, 5, kind]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let mut data = [
            sub(b"EDID", format!("{}Trial\0", self.names[0]).as_bytes()),
            sub(b"SCHR", &hdr),
            sub(b"SCDA", &code),
        ]
        .concat();
        for (i, name) in self.names.iter().enumerate() {
            let mut slot = [0; 24];
            slot[0] = i as u8 + 1;
            slot[16] = u8::from(i == 0 && self.integer);
            data.extend(sub(b"SLSD", &slot));
            data.extend(sub(b"SCVR", format!("{name}\0").as_bytes()));
        }
        data.extend(sub(b"SCRO", &FormId::PLAYER_REF.0.to_le_bytes()));
        data.extend(sub(b"SCRV", &self.slot.to_le_bytes()));
        data.extend(sub(b"SCRO", &(self.script + 2).to_le_bytes()));
        data.extend(sub(b"SCRV", &4u32.to_le_bytes()));
        if self.extra_forms {
            for i in 20..24 {
                data.extend(sub(b"SCRO", &(self.script + i).to_le_bytes()));
            }
        }
        grup_top(b"SCPT", &rec(b"SCPT", self.script, 0, &data, tes4), tes4)
    }

    fn scene(&self, patch: Option<&[u8]>, strict: bool, run: impl FnOnce(&mut Game<'_>, InstKey)) {
        let tes4 = self.order.is_empty();
        let file = self.order.first().copied().unwrap_or("Test.esm");
        let mut raw = tes4_header_with_masters(tes4, 9, if self.prefix { &["Root.esm"] } else { &[] });
        // Exercise the engine player reference without a synthetic placed ACHR.
        let mut plugins = vec![];
        if self.prefix {
            let mut root = tes4_header_with_masters(true, 1, &[]);
            root.extend(&player_groups(true)[0]);
            plugins.push(Plugin::parse(&root, "Root.esm".into()).unwrap());
        } else {
            raw.extend(&player_groups(tes4)[0]);
        }
        raw.extend(self.unit(&self.calls));
        if self.extra_forms {
            raw.extend(object_null_109b::operands(self.script, false));
        }
        let quest = FormId(self.script + 1);
        let fields = [
            sub(b"EDID", b"TrialQuest\0"),
            sub(b"SCRI", &self.script.to_le_bytes()),
            sub(b"DATA", &[1, 30]),
        ]
        .concat();
        raw.extend(grup_top(b"QUST", &rec(b"QUST", quest.0, 0, &fields, tes4), tes4));
        raw.extend(grup_top(
            b"SPEL",
            &rec(
                b"SPEL",
                self.script + 2,
                0,
                &[sub(b"EDID", b"Inert\0"), sub(b"SPIT", &[0; 16])].concat(),
                tes4,
            ),
            tes4,
        ));
        plugins.push(Plugin::parse(&raw, file.into()).unwrap());
        for (i, n) in self.order.iter().enumerate().skip(1) {
            plugins.push(Plugin::parse(&tes4_header_with_masters(false, 1, &self.order[..i]), (*n).into()).unwrap());
        }
        if let Some(body) = patch {
            let mut bytes = tes4_header_with_masters(true, 1, &[file]);
            bytes.extend(self.unit(body));
            plugins.push(Plugin::parse(&bytes, "Change.esp".into()).unwrap());
        }
        let (data, forms, refs) = build_from_plugins(tes4, plugins);
        let mut g = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            GameConfig {
                strict,
                ..Default::default()
            },
        );
        g.new_game();
        run(&mut g, InstKey::Quest { quest });
    }

    fn pass(&self, g: &mut Game<'_>, key: InstKey) {
        let InstKey::Quest { quest } = key else { unreachable!() };
        assert!(g.run_event(
            key,
            FormId(self.script),
            self.event,
            None,
            RunCtx {
                quest: Some(quest),
                ..Default::default()
            }
        ));
    }
}

fn errors(g: &Game<'_>) -> Vec<String> {
    g.events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::CallFailed { opcode, .. } => Some(opcode.clone()),
            EventKind::ScriptError { error, .. } => Some(error.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn measured_statements_stop_this_pass_only() {
    for (op, args) in [
        (0x100f, &b"\x02\0\x21\0n\x64\0\0\0"[..]),
        (0x1016, b"\x01\0r\x01\0"),
        (0x10ec, b"\x01\0n\0\0\0\0"),
        (0x101c, b"\x01\0r\x03\0"),
        (0x100d, b"\x01\0r\x01\0"),
        (0x1064, b""),
    ] {
        let t = Trial {
            calls: dot(2, op, args),
            ..Default::default()
        };
        t.scene(None, false, |g, k| {
            t.pass(g, k);
            assert_eq!(g.var(k, 2).num(), 1.);
            assert_eq!(g.var(k, 3).num(), 0., "{op:x}");
            assert_eq!(g.var(k, 5).num(), 0.);
            assert!(errors(g).is_empty(), "{:?}", errors(g));
        });
    }
}

#[test]
fn zero_queries_continue_and_keep_eager_siblings() {
    let mut expr = expression(2, 0x1116);
    expr.extend(expression(2, 0x1113));
    expr.extend(b" ||");
    let t = Trial {
        script: 0x4142,
        names: &["vide", "avant", "apres", "valeur", "suite"],
        calls: [set(4, b" 17"), set(4, &expr)].concat(),
        ..Default::default()
    };
    t.scene(None, true, |g, k| {
        t.pass(g, k);
        assert_eq!(g.var(k, 4), Value::ZERO);
        assert_eq!(g.var(k, 3).num(), 1.);
        assert_eq!(g.var(k, 5).num(), 1.);
        assert!(errors(g).is_empty(), "{:?}", errors(g));
    });
}

#[test]
fn cold_rebind_and_later_invalid_call_do_not_share_a_latch() {
    let t = Trial {
        calls: dot(2, 0x10ec, b"\x01\0n\x01\0\0\0"),
        ..Default::default()
    };
    for strict in [false, true] {
        t.scene(None, strict, |g, k| {
            for value in [Value::NONE, Value::ZERO] {
                g.store(k, Some(FormId(t.script)), 1, value, "probe", false);
                t.pass(g, k);
                assert_eq!(g.var(k, 3).num(), 0.);
            }
            assert!(errors(g).is_empty());
            let s = g.checked_snapshot().unwrap();
            let w = World::restore(g.world.forms, g.world.placed, &s.sim).unwrap();
            let mut cold = Game::restore(g.data, w, g.cfg, &s).unwrap();
            cold.store(
                k,
                Some(FormId(t.script)),
                1,
                Value::Ref(FormId::PLAYER_REF.0),
                "probe",
                false,
            );
            t.pass(&mut cold, k);
            assert!(cold.extra[&FormId::PLAYER_REF].ghost);
            assert_eq!(cold.var(k, 2).num(), 3.);
            assert_eq!(cold.var(k, 3).num(), 1.);
            assert_eq!(cold.var(k, 5).num(), 1.);
            cold.store(k, Some(FormId(t.script)), 1, Value::NONE, "probe", false);
            t.pass(&mut cold, k);
            assert_eq!(cold.var(k, 3).num(), 1.);
            cold.store(k, Some(FormId(t.script)), 1, Value::Num(-0.5), "probe", false);
            t.pass(&mut cold, k);
            assert_eq!(cold.var(k, 3).num(), 2.);
            assert_eq!(errors(&cold), ["0x10EC"]);
        });
    }
}

#[test]
fn unmeasured_calls_and_wrong_provenance_still_report() {
    for t in [
        Trial {
            slot: 65537,
            ..Default::default()
        },
        Trial {
            slot: 31,
            ..Default::default()
        },
        Trial {
            slot: 0,
            ..Default::default()
        },
        Trial {
            integer: true,
            ..Default::default()
        },
        Trial {
            object: true,
            ..Default::default()
        },
        Trial {
            event: event::MENU_MODE,
            ..Default::default()
        },
        Trial {
            calls: dot(2, 0x1113, &[]),
            ..Default::default()
        },
        Trial {
            calls: dot(2, 0x100d, b"\x02\0r\x01\0n\x01\0\0\0"),
            ..Default::default()
        },
        Trial {
            calls: dot(2, 0x101c, b"\x01\0r\x01\0"),
            ..Default::default()
        },
        Trial {
            calls: dot(2, 0x1016, b"\x01\0r\x03\0"),
            ..Default::default()
        },
        Trial {
            calls: set(4, &expression(2, 0x1064)),
            ..Default::default()
        },
    ] {
        t.scene(None, false, |g, k| {
            t.pass(g, k);
            assert_eq!(g.var(k, 3).num(), 1., "{:?}", t.calls);
            assert_eq!(errors(g).len(), 1, "{:?}", t.calls);
        });
    }
}

#[test]
fn winning_override_and_other_games_keep_their_dispatch() {
    let t = Trial::default();
    t.scene(Some(&dot(2, 0x101c, b"\x01\0r\x01\0")), false, |g, k| {
        t.pass(g, k);
        assert_eq!(errors(g), ["0x101C"]);
        assert_eq!(g.var(k, 3).num(), 1.);
    });
    for order in [
        &["FalloutNV.esm"][..],
        &["Fallout3.esm"][..],
        &["FalloutNV.esm", "Fallout3.esm", "TaleOfTwoWastelands.esm"][..],
    ] {
        let t = Trial {
            order,
            ..Default::default()
        };
        t.scene(None, false, |g, k| {
            t.pass(g, k);
            assert_eq!(errors(g), ["0x1064"]);
            assert_eq!(g.var(k, 3).num(), 1.);
        });
    }
}

#[test]
fn nested_return_preserves_earlier_write_but_not_later_blocks() {
    let calls = [cmd(22, &[1, 0, 2, 0, b' ', b'1']), dot(2, 0x1064, &[]), cmd(25, &[])].concat();
    let t = Trial {
        calls,
        ..Default::default()
    };
    t.scene(None, true, |g, k| {
        t.pass(g, k);
        assert_eq!(g.var(k, 2).num(), 1.);
        assert_eq!(g.var(k, 3).num(), 0.);
        assert_eq!(g.var(k, 5).num(), 0.);
        assert!(errors(g).is_empty());
    });
}

#[test]
fn numeric_clear_and_unmeasured_query_keep_separate_diagnostics() {
    let calls = [
        set(1, b" 0"),
        set(4, &expression(2, 0x1113)),
        dot(2, 0x101c, b"\x01\0r\x01\0"),
        dot(2, 0x1064, &[]),
    ]
    .concat();
    let t = Trial {
        calls,
        ..Default::default()
    };
    t.scene(None, false, |g, k| {
        g.store(
            k,
            Some(FormId(t.script)),
            1,
            Value::Ref(FormId::PLAYER_REF.0),
            "probe",
            false,
        );
        t.pass(g, k);
        assert_eq!(g.var(k, 1), Value::ZERO);
        assert_eq!(g.var(k, 3), Value::ZERO);
        assert_eq!(errors(g), ["0x101C"]);
    });
}

#[test]
fn unmeasured_shapes_and_missing_slots_are_not_normal_returns() {
    let mut query = vec![b' ', b'r', 2, 0, b'X'];
    query.extend(cmd(0x1088, b"\x01\0r\x03\0"));
    for calls in [
        set(4, &query),
        dot(2, 0x1022, b"\x01\0n\x01\0\0\0"),
        dot(2, 0x1052, b"\x02\0r\x03\0n\x01\0\0\0"),
        dot(2, 0x1097, b"\x01\0r\x03\0"),
        dot(2, 0x100f, b"\x02\0\xff\xffn\x01\0\0\0"),
        dot(2, 0x10ec, b"\x01\0n\x02\0\0\0"),
    ] {
        let t = Trial {
            calls,
            ..Default::default()
        };
        t.scene(None, false, |g, k| {
            t.pass(g, k);
            assert_eq!(g.var(k, 3).num(), 1., "{:?}", t.calls);
            assert_eq!(errors(g).len(), 1, "{:?}", t.calls);
        });
    }
    let t = Trial {
        calls: dot(7, 0x1064, &[]),
        ..Default::default()
    };
    t.scene(None, true, |g, k| {
        t.pass(g, k);
        assert!(errors(g).iter().any(|e| e.contains("reference slot")));
    });
}

#[test]
fn shifted_master_and_receiver_index_preserve_local_provenance() {
    let t = Trial {
        script: 0x0100_9200,
        slot: 4,
        prefix: true,
        calls: dot(2, 0x101c, b"\x01\0r\x03\0"),
        ..Default::default()
    };
    t.scene(None, true, |g, k| {
        t.pass(g, k);
        assert_eq!(g.var(k, 2).num(), 1.);
        assert_eq!(g.var(k, 3).num(), 0.);
        assert!(errors(g).is_empty(), "{:?}", errors(g));
    });
}

#[path = "object_null_109b.rs"]
mod object_null_109b;
