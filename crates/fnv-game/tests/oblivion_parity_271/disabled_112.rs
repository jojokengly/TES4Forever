use super::headless_ops_2::{effect, placed, room};
use super::*;
use fnv_game::{
    game::{event, ActMode},
    runner,
    trace::EventKind,
};
use serde_json::json;
const PC: FormId = FormId::PLAYER_REF;
type Fixture = (GameData, FormStore, RefTable);

fn fixture(b: u32, activation: bool, patch: bool) -> Fixture {
    let mut src = tes4_header_with_masters(true, 12, &[]);
    src.extend(player_groups(true).concat());
    src.extend(effect(
        b,
        if activation {
            event::ON_ACTIVATE
        } else {
            event::ON_ADD
        },
    ));
    let item = [
        sub(b"EDID", b"Sample\0"),
        sub(b"FULL", if b == 0x8000 { b"Token\0" } else { b"Jeton\0" }),
        sub(b"SCRI", &(b + 1).to_le_bytes()),
        sub(b"DATA", &[0; 8]),
    ]
    .concat();
    src.extend(grup_top(
        b"MISC",
        &rec(b"MISC", b + 2, 0, &item, true),
        true,
    ));
    src.extend(grup_top(
        b"STAT",
        &rec(b"STAT", b + 3, 0, &sub(b"EDID", b"Parent\0"), true),
        true,
    ));
    let children = |linked: bool| {
        let extra = if linked {
            sub(b"XESP", &[(b + 4).to_le_bytes(), [0; 4]].concat())
        } else {
            vec![]
        };
        room(
            b + 6,
            &[
                placed(false, b + 4, b + 3, &[]),
                placed(false, b + 5, b + 2, &extra),
            ]
            .concat(),
        )
    };
    src.extend(children(false));
    let mut plugins = vec![Plugin::parse(&src, "Source.esm".into()).unwrap()];
    if patch {
        let mut update = tes4_header_with_masters(true, 3, &["Source.esm"]);
        update.extend(children(true));
        plugins.push(Plugin::parse(&update, "Link.esp".into()).unwrap());
    }
    build_from_plugins(true, plugins)
}
fn game(f: &Fixture) -> Game<'_> {
    Game::new(
        &f.0,
        World::new(&f.1, &f.2, SimConfig::default()),
        GameConfig::default(),
    )
}
fn blocked(g: &mut Game, id: FormId) {
    let base = g.world.get(id).unwrap().base;
    let n = g.world.item_count(PC, base).unwrap();
    let at = g.events.len();
    assert!(g.activate(PC, id, ActMode::Hand).is_err());
    assert!(g
        .default_activation_by_hand_with(id, true)
        .unwrap()
        .is_none());
    assert!(g.default_activation(PC, id, true).is_err());
    assert_eq!(g.world.item_count(PC, base).unwrap(), n);
    assert!(!g.events[at..].iter().any(|e| matches!(
        e.kind,
        EventKind::ItemAdded { .. } | EventKind::BlockRun { .. } | EventKind::Activated { .. }
    )));
}
#[test]
fn disabled_deleted_parent_override_and_repeat() {
    for (b, patch) in [(0x8000, false), (0x9120, true)] {
        let f = fixture(b, false, patch);
        let mut g = game(&f);
        let item = FormId(b + 2);
        let id = FormId(b + 5);
        let switch = if patch { FormId(b + 4) } else { id };
        g.world.set_enabled(switch, false).unwrap();
        assert!(!g.present(id));
        blocked(&mut g, id);
        assert_eq!(g.quest_state(FormId(b)).stage(), 0);
        let snap = g.checked_snapshot().unwrap();
        let mut g = Game::restore(
            &f.0,
            World::restore(&f.1, &f.2, &snap.sim).unwrap(),
            GameConfig::default(),
            &snap,
        )
        .unwrap();
        blocked(&mut g, id);
        g.world.set_enabled(switch, true).unwrap();
        assert!(g.present(id));
        g.default_activation_by_hand(id).unwrap().unwrap();
        assert_eq!(g.world.item_count(PC, item).unwrap(), 1);
        assert_eq!(g.quest_state(FormId(b)).stage(), 23);
        blocked(&mut g, id);
        let snap = g.checked_snapshot().unwrap();
        let mut g = Game::restore(
            &f.0,
            World::restore(&f.1, &f.2, &snap.sim).unwrap(),
            GameConfig::default(),
            &snap,
        )
        .unwrap();
        blocked(&mut g, id);
        assert_eq!(g.world.item_count(PC, item).unwrap(), 1);
    }
}
#[test]
fn disabled_hand_never_enters_activate_block_but_scripted_remains() {
    let b = 0x7410;
    let f = fixture(b, true, false);
    let mut g = game(&f);
    let id = FormId(b + 5);
    g.world.set_enabled(id, false).unwrap();
    assert!(g.activate(PC, id, ActMode::Hand).is_err());
    assert_eq!(g.quest_state(FormId(b)).stage(), 0);
    assert_eq!(g.activate(PC, id, ActMode::Block).unwrap()["ran"], true);
    assert_eq!(g.quest_state(FormId(b)).stage(), 23);
    assert_eq!(
        g.activate(PC, id, ActMode::Default).unwrap()["result"],
        "picked_up"
    );
    assert_eq!(g.world.item_count(PC, FormId(b + 2)).unwrap(), 1);
}
#[test]
fn recheck_after_real_pre_hook() {
    let b = 0x9420;
    for activation in [false, true] {
        let f = fixture(b, activation, false);
        for direct in [false, true] {
            let mut g = game(&f);
            let id = FormId(b + 5);
            g.run_query(
                r#"Begin Function {}
SetEventHandlerAlt "ShowOff:OnPreActivate" (Begin Function {ref actor, int allowed}
ref changed = ThisAlt
changed.Disable
End)
End"#,
                Default::default(),
            )
            .unwrap();
            assert!(g.present(id));
            let rejected = if direct {
                g.default_activation_by_hand(id).unwrap().is_none()
            } else {
                g.activate(PC, id, ActMode::Hand).is_err()
            };
            assert!(!g.world.is_enabled(id).unwrap());
            assert!(rejected);
            assert_eq!(g.world.item_count(PC, FormId(b + 2)).unwrap(), 0);
            assert_eq!(g.quest_state(FormId(b)).stage(), 0);
        }
    }
}
#[test]
fn installed_excluded_hand_and_real_stage_enable() {
    let Some(path) = std::env::var_os("NVF_OBLIVION_DATA") else {
        return;
    };
    let f = build_from_plugins(
        true,
        vec![Plugin::open(std::path::PathBuf::from(path).join("Data/Oblivion.esm")).unwrap()],
    );
    let id = FormId(0x1778b9);
    let base = FormId(0x22db0);
    let q = FormId(0x36338);
    let input = runner::parse_input_value(&json!({"format":runner::ACTIONS_FORMAT,"actions":[
        {"op":"get_ref","of":"ElderScrollRef","label":"before_pickup"},
        {"op":"move_player","to":"ElderScrollRef"},{"op":"wait_frames","frames":12},
        {"op":"player_activate","target":"ElderScrollRef"},
        {"op":"get_item_count","of":"player","item":base.to_string(),"label":"count"}
    ]}))
    .unwrap();
    let t = runner::run(&f.0, &f.1, &f.2, &input).unwrap();
    assert_eq!(t["observations"][0]["disabled"], true);
    assert!(t["steps"][3]["error"].is_string(), "{}", t["observations"]);
    assert_eq!(t["observations"][1]["count"], 0);
    assert!(!t["events"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["kind"] == "stage_set" && e["quest"] == q.to_string() && e["stage"] == 100));
    // The actual installed result enables the book. Isolated control only.
    let mut g = game(&f);
    assert!(!g.present(id));
    assert!(g.set_stage(q, 87));
    assert!(g.present(id));
    g.activate(PC, id, ActMode::Hand).unwrap();
    assert_eq!(g.quest_state(q).stage(), 100);
    assert_eq!(g.world.item_count(PC, base).unwrap(), 1);
    blocked(&mut g, id);
}

#[test]
fn sibling_hand_and_scripted_activate_keep_existing_order() {
    for name in ["Fallout3.esm", "FalloutNV.esm", "TaleOfTwoWastelands.esm"] {
        let mut bytes = tes4_header_with_masters(false, 10, &[]);
        bytes.extend(player_groups(false).concat());
        let item = FormId(0x7140);
        let id = FormId(0x7141);
        let cell = 0x7142;
        bytes.extend(grup_top(
            b"MISC",
            &rec(
                b"MISC",
                item.0,
                0,
                &[sub(b"FULL", b"Cargo\0"), sub(b"DATA", &[0; 8])].concat(),
                false,
            ),
            false,
        ));
        let child = rec(
            b"REFR",
            id.0,
            0,
            &[sub(b"NAME", &item.0.to_le_bytes()), sub(b"DATA", &[0; 24])].concat(),
            false,
        );
        let room = [
            rec(b"CELL", cell, 0, &sub(b"DATA", &[1]), false),
            grup_children(cell, 6, &grup_children(cell, 8, &child, false), false),
        ]
        .concat();
        bytes.extend(grup_top(b"CELL", &room, false));
        let f = build_from_plugins(false, vec![Plugin::parse(&bytes, name.into()).unwrap()]);
        let mut g = game(&f);
        g.world.set_enabled(id, false).unwrap();
        for mode in [ActMode::Hand, ActMode::Default] {
            assert_eq!(g.activate(PC, id, mode).unwrap()["result"], "picked_up");
        }
        assert_eq!(g.world.item_count(PC, item).unwrap(), 2);
    }
}
#[test]
fn absent_reference_and_nonplayer_hand() {
    let b = 0x7350;
    let f = fixture(b, false, false);
    let mut g = game(&f);
    let id = FormId(b + 5);
    let item = FormId(b + 2);
    assert!(g.activate(PC, FormId(b + 99), ActMode::Hand).is_err());
    assert_eq!(g.world.item_count(PC, item).unwrap(), 0);
    let npc = g
        .world
        .place(
            FormId::PLAYER_BASE,
            Some(FormId(b + 6)),
            [0.; 3],
            [0.; 3],
            1,
        )
        .unwrap();
    g.world.set_enabled(id, false).unwrap();
    assert_eq!(
        g.activate(npc, id, ActMode::Hand).unwrap()["result"],
        "picked_up"
    );
    assert_eq!(g.world.item_count(npc, item).unwrap(), 1);
}

#[test]
fn unavailable_item_does_not_run_either_hook() {
    let b = 0x6500;
    let f = fixture(b, false, false);
    let mut g = game(&f);
    let id = FormId(b + 5);
    g.run_query(
        r#"Begin Function {}
SetEventHandler "OnActivate" (Begin Function {ref object, ref actor}
SetModLocalData "before" 1
End)
SetEventHandlerAlt "ShowOff:OnPreActivate" (Begin Function {ref actor, int allowed}
SetModLocalData "pre" 1
End)
End"#,
        Default::default(),
    )
    .unwrap();
    let check = |g: &mut Game<'_>, n: f64| {
        for key in ["before", "pre"] {
            let v = g
                .run_query(
                    &format!(
                        "Begin Function {{}}\nSetFunctionValue (GetModLocalData \"{key}\")\nEnd"
                    ),
                    Default::default(),
                )
                .unwrap();
            assert_eq!(v, fnv_script::vm::XVal::Num(n));
        }
    };
    g.world.set_enabled(id, false).unwrap();
    blocked(&mut g, id);
    check(&mut g, 0.);
    g.world.set_enabled(id, true).unwrap();
    g.activate(PC, id, ActMode::Hand).unwrap();
    check(&mut g, 1.);
}
