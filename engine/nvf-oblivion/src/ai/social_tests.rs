//! Generality and regression tests for TES4 ambient NPC conversations, player-proximity
//! `HELLO` greetings, and optional `IdleChatter` barks (`nvf_oblivion::ai::social`).
//!
//! Covers all 7 controls from the engine-first workflow plus the TES4 `PACK.PKDT` bit 12
//! (`0x1000` `CONTINUE_IF_PC_NEAR`) regression and live `Oblivion.esm` GMST/DIAL check.

use super::social::{
    read_social_settings, tick_oblivion_social, OblivionSocialEvent, DEFAULT_CHAT_CHANCE,
    DEFAULT_CHAT_RADIUS, DEFAULT_CHAT_RADIUS_INTERIOR, DEFAULT_CHAT_TIMER_MAX,
    DEFAULT_CHAT_TIMER_MIN, DEFAULT_IDLE_CHATTER_TIMER, HELLO_DISTANCE, HELLO_REARM,
    IDLE_LINE_AGAIN, IDLE_LINE_GAP,
};
use super::{OblivionAiSystemState, OblivionNpcAiState};
use fnv_esm::Plugin;
use fnv_game::oblivion_systems::OblivionPackageType;
use fnv_game::Game;
use fnv_sim::FormId;
use nvf_play::script::ScriptState;

fn sub(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(tag);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    b
}

fn rec20(tag: &[u8; 4], flags: u32, id: u32, subs: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = subs.iter().flat_map(|s| s.iter().copied()).collect();
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(tag);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend(body);
    out
}

fn grup20(label: [u8; 4], gtype: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((20 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn tes4_header(masters: &[&str]) -> Vec<u8> {
    let mut hedr = Vec::with_capacity(12);
    hedr.extend_from_slice(&0.8f32.to_le_bytes());
    hedr.extend_from_slice(&0u32.to_le_bytes());
    hedr.extend_from_slice(&0x0000_1000u32.to_le_bytes());
    let mut subs = vec![sub(b"HEDR", &hedr)];
    for m in masters {
        subs.push(sub(b"MAST", &cstr(m)));
        subs.push(sub(b"DATA", &0u64.to_le_bytes()));
    }
    rec20(b"TES4", 0, 0, &subs)
}

fn gmst_f32_rec(id: u32, edid: &str, value: f32) -> Vec<u8> {
    rec20(
        b"GMST",
        0,
        id,
        &[sub(b"EDID", &cstr(edid)), sub(b"DATA", &value.to_le_bytes())],
    )
}

fn tes4_npc(id: u32, edid: &str, full: &str) -> Vec<u8> {
    rec20(
        b"NPC_",
        0,
        id,
        &[
            sub(b"EDID", &cstr(edid)),
            sub(b"FULL", &cstr(full)),
            sub(b"DATA", &[0u8; 52]),
        ],
    )
}

fn tes4_achr(id: u32, base: u32, pos: [f32; 3]) -> Vec<u8> {
    let mut data = Vec::with_capacity(24);
    for c in pos {
        data.extend_from_slice(&c.to_le_bytes());
    }
    for _ in 0..3 {
        data.extend_from_slice(&0f32.to_le_bytes());
    }
    rec20(
        b"ACHR",
        0,
        id,
        &[sub(b"NAME", &base.to_le_bytes()), sub(b"DATA", &data)],
    )
}

fn tes4_info(id: u32, qsti: u32, text: &str, flags: u8, tclt: &[u32], tclf: &[u32]) -> Vec<u8> {
    let mut subs = vec![
        sub(b"DATA", &[1, 0, flags]), // type=Conversation, next_speaker=Target(0), flags
        sub(b"QSTI", &qsti.to_le_bytes()),
        sub(b"TRDT", &[0u8; 16]),
        sub(b"NAM1", &cstr(text)),
    ];
    for t in tclt {
        subs.push(sub(b"TCLT", &t.to_le_bytes()));
    }
    for f in tclf {
        subs.push(sub(b"TCLF", &f.to_le_bytes()));
    }
    rec20(b"INFO", 0, id, &subs)
}

struct Fixture {
    qust: u32,
    dial_hello: u32,
    dial_reply: u32,
    dial_goodbye: u32,
    info_open: u32,
    info_reply: u32,
    info_bye: u32,
    cell: u32,
    npc_a_base: u32,
    npc_b_base: u32,
    ref_a: u32,
    ref_b: u32,
    gmst_base: u32,
    open_text: &'static str,
    reply_text: &'static str,
    bye_text: &'static str,
    npc_a_name: &'static str,
    npc_b_name: &'static str,
    reply_edid: &'static str,
}

impl Fixture {
    fn base(shift: u32) -> Self {
        Self {
            qust: 0x0000_0500 + shift,
            dial_hello: 0x0000_0501 + shift,
            dial_reply: 0x0000_0502 + shift,
            dial_goodbye: 0x0000_0503 + shift,
            info_open: 0x0000_0510 + shift,
            info_reply: 0x0000_0511 + shift,
            info_bye: 0x0000_0512 + shift,
            cell: 0x0000_0520 + shift,
            npc_a_base: 0x0000_0530 + shift,
            npc_b_base: 0x0000_0531 + shift,
            ref_a: 0x0000_0540 + shift,
            ref_b: 0x0000_0541 + shift,
            gmst_base: 0x0000_0550 + shift,
            open_text: "Greetings, friend.",
            reply_text: "Fine weather today.",
            bye_text: "Farewell then.",
            npc_a_name: "Citizen Alpha",
            npc_b_name: "Citizen Beta",
            reply_edid: "SynthReplyTopic",
        }
    }

    fn build_master(&self, include_hello: bool, include_gmsts: bool) -> Plugin {
        let mut bytes = tes4_header(&[]);
        if include_gmsts {
            let gmsts = [
                gmst_f32_rec(self.gmst_base, "fAISocialTimerForConversationsMin", 5.0),
                gmst_f32_rec(self.gmst_base + 1, "fAISocialTimerForConversationsMax", 5.0),
                gmst_f32_rec(self.gmst_base + 2, "fAISocialchanceForConversation", 100.0),
                gmst_f32_rec(self.gmst_base + 3, "fAISocialRadiusToTriggerConversation", 600.0),
            ]
            .concat();
            bytes.extend(grup20(*b"GMST", 0, &gmsts));
        }
        let qust = rec20(
            b"QUST",
            0,
            self.qust,
            &[sub(b"EDID", &cstr("SynthSocialQ")), sub(b"DATA", &[1u8, 50])],
        );
        bytes.extend(grup20(*b"QUST", 0, &qust));

        let npcs = [
            tes4_npc(self.npc_a_base, "SynthNpcA", self.npc_a_name),
            tes4_npc(self.npc_b_base, "SynthNpcB", self.npc_b_name),
        ]
        .concat();
        bytes.extend(grup20(*b"NPC_", 0, &npcs));

        let mut dial_body = Vec::new();
        if include_hello {
            let dial_h = rec20(
                b"DIAL",
                0,
                self.dial_hello,
                &[sub(b"EDID", &cstr("HELLO")), sub(b"DATA", &[1u8])],
            );
            let info_h = tes4_info(self.info_open, self.qust, self.open_text, 0, &[self.dial_reply], &[]);
            dial_body.extend(dial_h);
            dial_body.extend(grup20(self.dial_hello.to_le_bytes(), 7, &info_h));
        }
        let dial_r = rec20(
            b"DIAL",
            0,
            self.dial_reply,
            &[sub(b"EDID", &cstr(self.reply_edid)), sub(b"DATA", &[1u8])],
        );
        let info_r = tes4_info(
            self.info_reply,
            self.qust,
            self.reply_text,
            0,
            &[self.dial_goodbye],
            &[],
        );
        dial_body.extend(dial_r);
        dial_body.extend(grup20(self.dial_reply.to_le_bytes(), 7, &info_r));

        let dial_g = rec20(
            b"DIAL",
            0,
            self.dial_goodbye,
            &[sub(b"EDID", &cstr("GOODBYE")), sub(b"DATA", &[1u8])],
        );
        let info_g = tes4_info(self.info_bye, self.qust, self.bye_text, 1, &[], &[]); // Goodbye flag
        dial_body.extend(dial_g);
        dial_body.extend(grup20(self.dial_goodbye.to_le_bytes(), 7, &info_g));
        bytes.extend(grup20(*b"DIAL", 0, &dial_body));

        let cell_rec = rec20(b"CELL", 0, self.cell, &[sub(b"EDID", &cstr("SynthTown"))]);
        let refs = [
            tes4_achr(self.ref_a, self.npc_a_base, [100.0, 0.0, 0.0]),
            tes4_achr(self.ref_b, self.npc_b_base, [260.0, 0.0, 0.0]),
        ]
        .concat();
        let cell_group = grup20(
            *b"CELL",
            0,
            &[
                cell_rec,
                grup20(
                    self.cell.to_le_bytes(),
                    6,
                    &grup20(self.cell.to_le_bytes(), 8, &refs),
                ),
            ]
            .concat(),
        );
        bytes.extend(cell_group);
        Plugin::parse(&bytes, "SynthSocial.esm".into()).unwrap()
    }

    fn ai_state(&self, pos_a: [f32; 3], pos_b: [f32; 3], player_pos: [f32; 3]) -> OblivionAiSystemState {
        let space = Some(fnv_nav::Space::Interior(self.cell));
        let mut st = OblivionAiSystemState {
            player_cell_id: self.cell,
            player_space: space,
            player_pos,
            ..Default::default()
        };
        for (id, pos) in [(self.ref_a, pos_a), (self.ref_b, pos_b)] {
            st.npcs.insert(
                FormId(id),
                OblivionNpcAiState {
                    form_id: FormId(id),
                    cell_id: self.cell,
                    space,
                    pos,
                    current_package: Some(OblivionPackageType::Wander),
                    energy: 50,
                    ..Default::default()
                },
            );
        }
        st
    }
}

fn advance_game_time(game: &mut Game, secs: f64) {
    game.cfg.frame_seconds = secs;
    game.tick();
}

#[test]
fn controls_1_2_3_greeting_and_tclt_conversation_chain_including_translated_and_remapped() {
    let cases = [
        Fixture::base(0),
        Fixture {
            open_text: "Bonjour, mon ami.",
            reply_text: "Quel beau temps.",
            bye_text: "Au revoir.",
            npc_a_name: "Citoyen Alpha",
            npc_b_name: "Citoyen Beta",
            reply_edid: "SujetReponseTraduit",
            ..Fixture::base(0x0002_0000)
        },
    ];
    for fx in cases {
        let master = fx.build_master(true, true);
        let mut ss = ScriptState::over_plugins(&[master]);
        let game = &mut ss.rt.as_mut().unwrap().game;
        game.start_quest(FormId(fx.qust));
        // Ensure player is placed in the same cell for present() / speech ticks.
        let _ = game.world.placed.get(FormId(fx.ref_a));
        game.world.get(FormId(fx.ref_a)).unwrap().cell = Some(FormId(fx.cell));
        game.world.get(FormId(fx.ref_b)).unwrap().cell = Some(FormId(fx.cell));

        let mut ai = fx.ai_state([100.0, 0.0, 0.0], [260.0, 0.0, 0.0], [100.0, 80.0, 0.0]);
        game.time = 10.0;
        let evs = tick_oblivion_social(&mut ai, game, true, Some(1), |_, _| true);
        assert!(
            matches!(
                evs.as_slice(),
                [OblivionSocialEvent::Hello { speaker, line, .. }]
                    if *speaker == FormId(fx.ref_a) && *line == FormId(fx.info_open)
            ),
            "expected player proximity HELLO from A, got {evs:?}"
        );
        assert!(game.speech.iter().any(|s| s.hello && s.speaker == FormId(fx.ref_a)));
        assert_eq!(game.data.infos[&FormId(fx.info_open)].responses[0].text, fx.open_text);

        // Move past the timer and let the hello finish so NPC-to-NPC conversation starts.
        for _ in 0..8 {
            advance_game_time(game, 1.0);
        }
        assert!(game.speech.is_empty());
        let evs2 = tick_oblivion_social(&mut ai, game, true, Some(1), |_, _| true);
        assert!(
            evs2.iter().any(|e| matches!(
                e,
                OblivionSocialEvent::ConversationStarted { speaker, listener, line, .. }
                    if (*speaker == FormId(fx.ref_a) && *listener == FormId(fx.ref_b)
                        || *speaker == FormId(fx.ref_b) && *listener == FormId(fx.ref_a))
                        && *line == FormId(fx.info_open)
            )),
            "expected NPC-to-NPC conversation start, got {evs2:?}"
        );
        let first_speaker = game.speech[0].speaker;
        let listener = game.speech[0].target.unwrap();
        // Both sides receive body=true facings so they stop and face each other.
        let facings = game.facings();
        assert!(facings.iter().any(|f| f.who == first_speaker && f.to == listener && f.body));
        assert!(facings.iter().any(|f| f.who == listener && f.to == first_speaker && f.body));

        // Advance until TCLT chains opener -> reply (spoken by listener) -> goodbye (spoken by starter).
        let mut seen = vec![(game.speech[0].speaker, game.speech[0].info)];
        for _ in 0..20 {
            advance_game_time(game, 0.5);
            if let Some(s) = game.speech.first() {
                if seen.last().copied() != Some((s.speaker, s.info)) {
                    seen.push((s.speaker, s.info));
                }
            }
            if seen.len() == 3 && game.speech.is_empty() {
                break;
            }
        }
        assert_eq!(
            seen,
            vec![
                (first_speaker, FormId(fx.info_open)),
                (listener, FormId(fx.info_reply)),
                (first_speaker, FormId(fx.info_bye)),
            ],
            "expected full 3-turn HELLO -> TCLT -> GOODBYE exchange"
        );
        assert!(game.speech.is_empty(), "conversation must terminate cleanly after GOODBYE");
    }
}

#[test]
fn control_4_winning_overrides_gmst_chance_radius_and_idle_chatter() {
    let fx = Fixture::base(0x100);

    // 4a: Override fAISocialchanceForConversation = 0.0 -> zero conversations.
    let mut zero_chance = tes4_header(&["SynthSocial.esm"]);
    zero_chance.extend(grup20(
        *b"GMST",
        0,
        &gmst_f32_rec(fx.gmst_base + 2, "fAISocialchanceForConversation", 0.0),
    ));
    let mut ss = ScriptState::over_plugins(&[
        fx.build_master(true, true),
        Plugin::parse(&zero_chance, "ZeroChance.esp".into()).unwrap(),
    ]);
    let game = &mut ss.rt.as_mut().unwrap().game;
    game.start_quest(FormId(fx.qust));
    let mut ai = fx.ai_state([100.0, 0.0, 0.0], [260.0, 0.0, 0.0], [800.0, 0.0, 0.0]);
    game.time = 0.0;
    let _ = tick_oblivion_social(&mut ai, game, false, Some(1), |_, _| true);
    game.time = 60.0;
    let evs = tick_oblivion_social(&mut ai, game, false, Some(1), |_, _| true);
    assert!(evs.is_empty(), "chance=0 override must block conversations: {evs:?}");
    assert_eq!(ai.social.stats.conversations_blocked_chance, 1);

    // 4b: Override fAISocialRadiusToTriggerConversation = 100.0 -> blocks 250u pair, allows 80u pair.
    let mut short_radius = tes4_header(&["SynthSocial.esm"]);
    short_radius.extend(grup20(
        *b"GMST",
        0,
        &gmst_f32_rec(fx.gmst_base + 3, "fAISocialRadiusToTriggerConversation", 100.0),
    ));
    let mut ss = ScriptState::over_plugins(&[
        fx.build_master(true, true),
        Plugin::parse(&short_radius, "ShortRadius.esp".into()).unwrap(),
    ]);
    let game = &mut ss.rt.as_mut().unwrap().game;
    game.start_quest(FormId(fx.qust));
    let mut ai = fx.ai_state([100.0, 0.0, 0.0], [350.0, 0.0, 0.0], [800.0, 0.0, 0.0]);
    game.time = 0.0;
    let _ = tick_oblivion_social(&mut ai, game, false, Some(1), |_, _| true);
    game.time = 60.0;
    assert!(tick_oblivion_social(&mut ai, game, false, Some(1), |_, _| true).is_empty());
    // Move B within 80u of A -> starts cleanly on next tick (timer stayed due!).
    ai.npcs.get_mut(&FormId(fx.ref_b)).unwrap().pos = [180.0, 0.0, 0.0];
    let evs = tick_oblivion_social(&mut ai, game, false, Some(1), |_, _| true);
    assert!(
        evs.iter().any(|e| matches!(e, OblivionSocialEvent::ConversationStarted { .. })),
        "pair moved inside overridden radius must start: {evs:?}"
    );

    // 4c: Override adds IdleChatter topic + INFO and fIdleChatterCommentTimer = 5.0.
    let mut chatter_esp = tes4_header(&["SynthSocial.esm"]);
    chatter_esp.extend(grup20(
        *b"GMST",
        0,
        &gmst_f32_rec(fx.gmst_base + 4, "fIdleChatterCommentTimer", 5.0),
    ));
    let dial_ic = rec20(
        b"DIAL",
        0,
        0x0000_0700,
        &[sub(b"EDID", &cstr("IdleChatter")), sub(b"DATA", &[1u8])],
    );
    let info_ic = tes4_info(0x0000_0701, fx.qust, "Long day at the market.", 0, &[], &[]);
    chatter_esp.extend(grup20(
        *b"DIAL",
        0,
        &[dial_ic, grup20(0x0000_0700u32.to_le_bytes(), 7, &info_ic)].concat(),
    ));
    let mut ss = ScriptState::over_plugins(&[
        fx.build_master(true, true),
        Plugin::parse(&chatter_esp, "IdleChatter.esp".into()).unwrap(),
    ]);
    let game = &mut ss.rt.as_mut().unwrap().game;
    game.start_quest(FormId(fx.qust));
    let mut ai = fx.ai_state([100.0, 0.0, 0.0], [150.0, 80.0, 0.0], [100.0, 80.0, 0.0]);
    game.time = 0.0;
    let _ = tick_oblivion_social(&mut ai, game, true, Some(1), |_, _| true);
    // Advance past IDLE_LINE_GAP and IdleChatter timer; B is inside HELLO_DISTANCE and not quiet.
    game.speech.clear();
    game.time = IDLE_LINE_GAP + 10.0;
    let evs = tick_oblivion_social(&mut ai, game, true, Some(1), |_, _| true);
    assert!(
        evs.iter().any(|e| matches!(
            e,
            OblivionSocialEvent::IdleChatter { line, .. } if *line == FormId(0x0000_0701)
        )),
        "expected IdleChatter bark from override ESP, got {evs:?}"
    );
}

#[test]
fn control_5_absent_hello_and_absent_gmsts_are_clean_noops_and_defaults() {
    let fx = Fixture::base(0x200);
    let master = fx.build_master(false, false);
    let mut ss = ScriptState::over_plugins(&[master]);
    let game = &mut ss.rt.as_mut().unwrap().game;
    let settings = read_social_settings(game, false);
    assert_eq!(settings.timer_min, DEFAULT_CHAT_TIMER_MIN);
    assert_eq!(settings.timer_max, DEFAULT_CHAT_TIMER_MAX);
    assert_eq!(settings.chance, DEFAULT_CHAT_CHANCE);
    assert_eq!(settings.radius, DEFAULT_CHAT_RADIUS);
    assert_eq!(settings.chatter_min, DEFAULT_IDLE_CHATTER_TIMER);
    assert_eq!(read_social_settings(game, true).radius, DEFAULT_CHAT_RADIUS_INTERIOR);

    let mut ai = fx.ai_state([100.0, 0.0, 0.0], [150.0, 0.0, 0.0], [100.0, 50.0, 0.0]);
    game.time = 100.0;
    let evs = tick_oblivion_social(&mut ai, game, true, Some(1), |_, _| true);
    assert!(evs.is_empty());
    assert!(game.speech.is_empty());
}

#[test]
fn control_6_tes4_pkdt_bit12_continue_if_pc_near_does_not_silence_and_exclusions_hold() {
    let fx = Fixture::base(0x300);
    let mut bytes = tes4_header(&[]);
    let gmsts = [
        gmst_f32_rec(fx.gmst_base, "fAISocialTimerForConversationsMin", 1.0),
        gmst_f32_rec(fx.gmst_base + 1, "fAISocialTimerForConversationsMax", 1.0),
        gmst_f32_rec(fx.gmst_base + 2, "fAISocialchanceForConversation", 100.0),
        gmst_f32_rec(fx.gmst_base + 3, "fAISocialRadiusToTriggerConversation", 600.0),
    ]
    .concat();
    bytes.extend(grup20(*b"GMST", 0, &gmsts));
    // Package with TES4 PKDT flag 0x1000 (CONTINUE_IF_PC_NEAR, collides with FNV SKIP_FALLOUT_BEHAVIOR).
    let mut pkdt = [0u8; 8];
    pkdt[0..4].copy_from_slice(&0x0000_1000u32.to_le_bytes());
    pkdt[4] = 5; // Wander
    bytes.extend(grup20(
        *b"PACK",
        0,
        &rec20(b"PACK", 0, 0x0000_0600, &[sub(b"EDID", &cstr("PcNearWander")), sub(b"PKDT", &pkdt)]),
    ));
    let master_base = fx.build_master(true, true);
    let pk_plugin = Plugin::parse(&bytes, "PkdtBit12.esp".into()).unwrap();
    let mut ss = ScriptState::over_plugins(&[master_base, pk_plugin]);
    let game = &mut ss.rt.as_mut().unwrap().game;
    game.start_quest(FormId(fx.qust));
    let pk_id = FormId(0x0100_0600);
    let def = game.package_def(&pk_id).unwrap();
    // Bit 12 (0x1000) collides with FNV's SKIP_FALLOUT_BEHAVIOR flag constant, but in TES4
    // PACK.PKDT it means Continue If PC Near and must NOT silence NPC greetings/conversations.
    assert!(def.has(fnv_game::package::flags::SKIP_FALLOUT_BEHAVIOR));

    let mut ai = fx.ai_state([100.0, 0.0, 0.0], [200.0, 0.0, 0.0], [100.0, 80.0, 0.0]);
    ai.npcs.get_mut(&FormId(fx.ref_a)).unwrap().authoritative_package_id = Some(pk_id);
    ai.npcs.get_mut(&FormId(fx.ref_b)).unwrap().authoritative_package_id = Some(pk_id);
    game.time = 0.0;
    let evs = tick_oblivion_social(&mut ai, game, true, Some(1), |_, _| true);
    assert!(evs.iter().any(|e| matches!(e, OblivionSocialEvent::Hello { .. })));

    // Blocked LOS must suppress both greetings and conversations.
    game.speech.clear();
    let mut blocked = fx.ai_state([100.0, 0.0, 0.0], [200.0, 0.0, 0.0], [100.0, 80.0, 0.0]);
    game.time = 50.0;
    assert!(tick_oblivion_social(&mut blocked, game, true, Some(2), |_, _| false).is_empty());

    // Excluded states: Sleep, Dialogue, creature, dead, unconscious, energy=0.
    for mutate in [
        (|n: &mut OblivionNpcAiState| n.current_package = Some(OblivionPackageType::Sleep))
            as fn(&mut OblivionNpcAiState),
        |n| n.current_package = Some(OblivionPackageType::Dialogue),
        |n| n.is_creature = true,
        |n| n.is_dead = true,
        |n| n.unconscious_timer = 5.0,
        |n| n.energy = 0,
    ] {
        let mut excl = fx.ai_state([100.0, 0.0, 0.0], [200.0, 0.0, 0.0], [100.0, 80.0, 0.0]);
        mutate(excl.npcs.get_mut(&FormId(fx.ref_a)).unwrap());
        mutate(excl.npcs.get_mut(&FormId(fx.ref_b)).unwrap());
        game.time = 100.0;
        assert!(tick_oblivion_social(&mut excl, game, true, Some(3), |_, _| true).is_empty());
    }
}

#[test]
fn control_7_rearm_cooldown_gap_and_save_time_rollback() {
    let fx = Fixture::base(0x400);
    let master = fx.build_master(true, true);
    let mut ss = ScriptState::over_plugins(&[master]);
    let game = &mut ss.rt.as_mut().unwrap().game;
    game.start_quest(FormId(fx.qust));
    let mut ai = fx.ai_state([100.0, 0.0, 0.0], [900.0, 0.0, 0.0], [100.0, 100.0, 0.0]);
    game.time = 0.0;

    // Initial hello fires.
    assert_eq!(tick_oblivion_social(&mut ai, game, true, Some(1), |_, _| true).len(), 1);
    game.speech.clear();

    // Staying inside re-arm distance does NOT re-greet even after IDLE_LINE_AGAIN.
    ai.player_pos = [100.0, HELLO_DISTANCE * HELLO_REARM - 50.0, 0.0];
    game.time = IDLE_LINE_AGAIN + 10.0;
    assert!(tick_oblivion_social(&mut ai, game, true, Some(1), |_, _| true).is_empty());

    // Leaving past HELLO_DISTANCE * HELLO_REARM re-arms; returning after freshness memory greets again.
    ai.player_pos = [100.0, HELLO_DISTANCE * HELLO_REARM + 50.0, 0.0];
    let _ = tick_oblivion_social(&mut ai, game, true, Some(1), |_, _| true);
    ai.player_pos = [100.0, 100.0, 0.0];
    game.time += fnv_game::dialogue::IDLE_LINE_MEMORY + 5.0;
    assert!(
        tick_oblivion_social(&mut ai, game, true, Some(1), |_, _| true)
            .iter()
            .any(|e| matches!(e, OblivionSocialEvent::Hello { .. }))
    );

    // Backwards clock jump (loading an earlier save) resets social timers cleanly.
    game.time = 1.0;
    game.speech.clear();
    let _ = tick_oblivion_social(&mut ai, game, true, Some(1), |_, _| true);
    assert!(ai.social.next_idle_line <= 1.0 + IDLE_LINE_GAP);
}

#[test]
fn oblivion_esm_social_gmsts_and_hello_topic_read_cleanly() {
    let Some(data_dir) = std::env::var_os("OBLIVION_DATA")
        .or_else(|| std::env::var_os("TES4_DATA"))
        .map(std::path::PathBuf::from)
    else {
        return;
    };
    let path = data_dir.join("Oblivion.esm");
    if !path.exists() {
        return;
    }
    let bytes = std::fs::read(path).unwrap();
    let plugin = Plugin::parse(&bytes, "Oblivion.esm".into()).unwrap();
    let ss = ScriptState::over_plugins(&[plugin]);
    let game = &ss.rt.as_ref().unwrap().game;
    let ext = read_social_settings(game, false);
    assert_eq!(ext.radius, 1800.0);
    assert_eq!(ext.chance, 100.0);
    assert_eq!(ext.chatter_min, 100.0);
    let hello = game.hello_topic().expect("Oblivion.esm must define HELLO topic");
    assert!(game.data.lines_tried(hello).len() > 1000);
}
