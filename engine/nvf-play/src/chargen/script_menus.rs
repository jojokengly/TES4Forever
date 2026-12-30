use super::*;
use crate::chargen::take_chargen_request;
use fnv_game::oblivion_chargen::OblivionMenuKind as Kind;

fn field(sig: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
    [sig.as_slice(), &(bytes.len() as u16).to_le_bytes(), bytes].concat()
}

fn record(sig: &[u8; 4], id: u32, fields: &[Vec<u8>]) -> Vec<u8> {
    let data = fields.concat();
    let mut out = sig.to_vec();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend([0; 4]);
    out.extend(id.to_le_bytes());
    out.extend([0; 4]);
    out.extend(data);
    out
}

#[test]
fn script_requests_reach_loaded_menus_and_release_game_mode() {
    let mut header = 1f32.to_le_bytes().to_vec();
    header.extend([0; 8]);
    let mut bytes = record(b"TES4", 0, &[field(b"HEDR", &header)]);
    let mut race = [0; 36];
    race[32] = 1;
    let mut class: Vec<_> = [0u32, 4, 1, 12, 14, 16, 18, 20, 22, 24, 1, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    class.extend([0; 4]);
    for (sig, id, fields) in [
        (
            b"RACE",
            0x7512,
            vec![
                field(b"FULL", b"Brume\0"),
                field(b"DATA", &race),
                field(b"ATTR", &[34; 16]),
            ],
        ),
        (
            b"CLAS",
            0x7513,
            vec![field(b"FULL", b"Pilote\0"), field(b"DATA", &class)],
        ),
        (
            b"QUST",
            0x7515,
            vec![field(b"EDID", b"PrismRoute\0"), field(b"DATA", &[0, 23])],
        ),
        (
            b"QUST",
            0x2466e,
            vec![field(b"EDID", b"Quay\0"), field(b"DATA", &[0, 23])],
        ),
        (
            b"QUST",
            0x1e723,
            vec![field(b"EDID", b"Channel\0"), field(b"DATA", &[0, 23])],
        ),
        (b"BSGN", 0x7514, vec![field(b"FULL", b"Phare\0")]),
    ] {
        let body = record(sig, id, &fields);
        bytes.extend(b"GRUP");
        bytes.extend((body.len() as u32 + 20).to_le_bytes());
        bytes.extend(sig);
        bytes.extend([0; 8]);
        bytes.extend(body);
    }
    let plugins = [fnv_esm::Plugin::parse(&bytes, "Oblivion.esm".into()).unwrap()];
    for (name, expected) in [
        ("PrismRoute", Some(0x7515)),
        ("Quay", Some(0x2466e)),
        ("Absent", None),
        ("", None),
    ] {
        let mut state = ScriptState::over_plugins(&plugins);
        let rt = state.rt.as_mut().unwrap();
        rt.start = crate::game_start::GameStart::parse_for(&format!("[General]\nsCharGenQuest={name}"), true);
        rt.start_opening();
        assert_eq!(
            rt.game
                .quests
                .iter()
                .filter(|(_, q)| q.running)
                .map(|(id, _)| id.0)
                .collect::<Vec<_>>(),
            expected.into_iter().collect::<Vec<_>>()
        );
        assert!(rt.game.oblivion_scripts.menu_requests.is_empty());
        assert!(!rt.game.in_menu());
    }
    let mut state = ScriptState::over_plugins(&plugins);
    let rt = state.rt.as_mut().unwrap();
    let ctx = |opcode| fnv_game::functions::Ctx {
        unit: "Lens".into(),
        opcode,
        on: None,
        self_ref: None,
        action_ref: None,
        quest: None,
        inst: None,
        in_condition: false,
    };
    use fnv_script::vm::{ArgValue, Value};
    for pick in [None, Some(1)] {
        rt.game.call_function(
            &ctx(0x1000),
            &[
                ArgValue::Str("Lens".into()),
                ArgValue::Vars(vec![]),
                ArgValue::Str("Left".into()),
                ArgValue::Str("Right".into()),
            ],
        );
        assert!(rt.answer(pick));
        assert!(!rt.answer(Some(0)));
        rt.finish_answer();
        assert_eq!(
            rt.game.call_function(&ctx(0x101f), &[]),
            Value::Num(pick.unwrap_or(-1) as f64)
        );
        assert_eq!(rt.game.call_function(&ctx(0x101f), &[]), Value::Num(-1.0));
    }
    let game = &mut rt.game;
    game.player.oblivion = Some(Default::default());
    for (opcode, kind) in [
        (0x10da, Kind::RaceMenu),
        (0x10d9, Kind::ClassMenu),
        (0x10db, Kind::BirthsignMenu),
    ] {
        for accept in [false, true] {
            let ctx = fnv_game::functions::Ctx {
                unit: "Prism".into(),
                opcode,
                on: None,
                self_ref: None,
                action_ref: None,
                quest: None,
                inst: None,
                in_condition: false,
            };
            game.call_function(&ctx, &[]);
            let mut menu = take_chargen_request(game).unwrap();
            assert_eq!(menu.kind, kind);
            assert_eq!(game.open_menu_code(), Some(menu.menu_code()));
            assert_eq!(menu.races[0].name, "Brume");
            assert_eq!(menu.classes[0].name, "Pilote");
            assert_eq!(menu.birthsigns[0].name, "Phare");
            assert!(take_chargen_request(game).is_none());
            if accept {
                assert!(menu.commit(game).unwrap());
            } else {
                menu.cancel(game);
            }
            assert!(!game.in_menu());
        }
    }
}
