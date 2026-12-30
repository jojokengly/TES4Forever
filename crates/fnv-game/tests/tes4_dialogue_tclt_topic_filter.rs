//! TES4 player dialogue `TCLT` topic-type filtering regression controls.
//!
//! Synthetic records with original test values only. Verifies that in TES4 mode
//! (`Game::is_oblivion()`), player-facing dialogue choices (`Talk::player_links`,
//! `build_choices`, `after_line.topic_list`, `next_follow_up`, `ends_conversation`,
//! `choice_only_leaves`) project authored `TCLT` and learned candidates strictly onto
//! winning `DIAL` records of type `Topic` (`0`), rejecting `Conversation` (`1`) and
//! missing/deleted targets while leaving NPC-to-NPC `links_after` and FNV/FO3
//! dialogue semantics completely unchanged.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::GameData;
use fnv_game::game::{Game, GameConfig};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::Path;

const FLAG_DELETED: u32 = 0x0000_0020;
const INFO_FLAG_GOODBYE: u8 = 0x01;
const DIAL_TYPE_TOPIC: u8 = 0;
const DIAL_TYPE_CONVERSATION: u8 = 1;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    b
}

fn rec_flags(sig: &[u8; 4], id: u32, flags: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn rec(sig: &[u8; 4], id: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    rec_flags(sig, id, 0, body, tes4)
}

fn grup(label: [u8; 4], gtype: u32, body: &[u8], tes4: bool) -> Vec<u8> {
    let hdr_len = if tes4 { 20 } else { 24 };
    let mut out = Vec::new();
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((hdr_len + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&gtype.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    body.extend_from_slice(&sub(b"HEDR", &hedr));
    for m in masters {
        body.extend_from_slice(&sub(b"MAST", &cstr(m)));
        body.extend_from_slice(&sub(b"DATA", &0u64.to_le_bytes()));
    }
    let flags = u32::from(masters.is_empty());
    let mut out = Vec::new();
    out.extend_from_slice(b"TES4");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&15u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&body);
    out
}

fn npc_rec(id: u32, edid: &str, full: &str, tes4: bool) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend_from_slice(&sub(b"FULL", &cstr(full)));
    let mut acbs = vec![0u8; if tes4 { 16 } else { 24 }];
    acbs[0] = 0;
    body.extend_from_slice(&sub(b"ACBS", &acbs));
    rec(b"NPC_", id, &body, tes4)
}

fn achr_rec(id: u32, edid: &str, base: u32, tes4: bool) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    body.extend_from_slice(&sub(b"NAME", &base.to_le_bytes()));
    let pos = [0.0f32; 6];
    let mut data = Vec::with_capacity(24);
    for v in pos {
        data.extend_from_slice(&v.to_le_bytes());
    }
    body.extend_from_slice(&sub(b"DATA", &data));
    rec(b"ACHR", id, &body, tes4)
}

fn cell_with_actors(cell_id: u32, edid: &str, actors: &[Vec<u8>], tes4: bool) -> Vec<u8> {
    let mut cell_body = sub(b"EDID", &cstr(edid));
    cell_body.extend_from_slice(&sub(b"DATA", &[1u8]));
    let mut out = rec(b"CELL", cell_id, &cell_body, tes4);
    let persistent = grup(cell_id.to_le_bytes(), 8, &actors.concat(), tes4);
    out.extend_from_slice(&grup(cell_id.to_le_bytes(), 6, &persistent, tes4));
    out
}

fn qust_rec(id: u32, edid: &str, priority: u8, tes4: bool) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    // Start Game Enabled (bit 0)
    let data = if tes4 { vec![0x01u8, priority] } else { vec![0x01u8, priority, 0, 0, 0, 0, 0, 0] };
    body.extend_from_slice(&sub(b"DATA", &data));
    rec(b"QUST", id, &body, tes4)
}

fn dial_rec(
    id: u32,
    edid: &str,
    full: &str,
    dial_type: u8,
    priority: f32,
    quest: Option<u32>,
    tes4: bool,
) -> Vec<u8> {
    let mut body = sub(b"EDID", &cstr(edid));
    if let Some(q) = quest {
        body.extend_from_slice(&sub(b"QSTI", &q.to_le_bytes()));
    }
    body.extend_from_slice(&sub(b"FULL", &cstr(full)));
    if !tes4 {
        body.extend_from_slice(&sub(b"PNAM", &priority.to_le_bytes()));
    }
    let data = if tes4 { vec![dial_type] } else { vec![dial_type, 0u8] };
    body.extend_from_slice(&sub(b"DATA", &data));
    rec(b"DIAL", id, &body, tes4)
}

#[derive(Clone, Default)]
struct InfoSpec<'a> {
    id: u32,
    quest: u32,
    info_type: u8,
    flags: u8,
    response: &'a str,
    choices: Vec<u32>,
    follow_ups: Vec<u32>,
    add_topics: Vec<u32>,
    link_from: Option<u32>,
    /// Optional CTDA: `GetStage quest == cmp` (fails when stage != cmp).
    require_stage_eq: Option<(u32, f32)>,
}

fn info_rec(spec: &InfoSpec<'_>, tes4: bool) -> Vec<u8> {
    let mut body = Vec::new();
    let data = if tes4 {
        vec![spec.info_type, 0u8, spec.flags]
    } else {
        vec![spec.info_type, 0u8, spec.flags, 0u8]
    };
    body.extend_from_slice(&sub(b"DATA", &data));
    body.extend_from_slice(&sub(b"QSTI", &spec.quest.to_le_bytes()));
    let mut trdt = vec![0u8; if tes4 { 16 } else { 24 }];
    trdt[12] = 1; // response number 1
    body.extend_from_slice(&sub(b"TRDT", &trdt));
    body.extend_from_slice(&sub(b"NAM1", &cstr(spec.response)));
    if let Some((q, val)) = spec.require_stage_eq {
        // CTDA: op=0x00 (==), float val, fn=58 (GetStage), p1=q, p2=0
        let mut ctda = Vec::with_capacity(if tes4 { 24 } else { 28 });
        ctda.extend_from_slice(&[0x00, 0, 0, 0]);
        ctda.extend_from_slice(&val.to_le_bytes());
        ctda.extend_from_slice(&58u16.to_le_bytes());
        ctda.extend_from_slice(&[0, 0]);
        ctda.extend_from_slice(&q.to_le_bytes());
        ctda.extend_from_slice(&0u32.to_le_bytes());
        if !tes4 {
            ctda.extend_from_slice(&0u32.to_le_bytes());
        }
        body.extend_from_slice(&sub(b"CTDA", &ctda));
    }
    for &t in &spec.choices {
        body.extend_from_slice(&sub(b"TCLT", &t.to_le_bytes()));
    }
    for &f in &spec.follow_ups {
        body.extend_from_slice(&sub(b"TCFU", &f.to_le_bytes()));
    }
    if let Some(from) = spec.link_from {
        body.extend_from_slice(&sub(b"TCLF", &from.to_le_bytes()));
    }
    for &a in &spec.add_topics {
        body.extend_from_slice(&sub(b"NAME", &a.to_le_bytes()));
    }
    rec(b"INFO", spec.id, &body, tes4)
}

fn topic_with_infos(dial_id: u32, dial_bytes: Vec<u8>, infos: &[Vec<u8>], tes4: bool) -> Vec<u8> {
    let mut out = dial_bytes;
    if !infos.is_empty() {
        out.extend_from_slice(&grup(dial_id.to_le_bytes(), 7, &infos.concat(), tes4));
    }
    out
}

fn build_plugin(
    name: &str,
    tes4: bool,
    masters: &[&str],
    npcs: &[Vec<u8>],
    quests: &[Vec<u8>],
    cells: &[Vec<u8>],
    dials: &[Vec<u8>],
) -> Plugin {
    let mut raw = header(tes4, masters);
    if !npcs.is_empty() {
        raw.extend_from_slice(&grup(*b"NPC_", 0, &npcs.concat(), tes4));
    }
    if !quests.is_empty() {
        raw.extend_from_slice(&grup(*b"QUST", 0, &quests.concat(), tes4));
    }
    if !cells.is_empty() {
        raw.extend_from_slice(&grup(*b"CELL", 0, &cells.concat(), tes4));
    }
    if !dials.is_empty() {
        raw.extend_from_slice(&grup(*b"DIAL", 0, &dials.concat(), tes4));
    }
    Plugin::parse(&raw, name.into()).expect("synthetic plugin parses")
}

fn load_game(tes4: bool, plugins: Vec<Plugin>) -> (GameData, FormStore, RefTable) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema = Schema::load_dir(root.join(if tes4 { "schemas/oblivion" } else { "schemas/fnv" })).expect("schema");
    let table = FunctionTable::builtin().expect("fn table");
    let fns: serde_json::Value = serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).expect("fns");
    let lo = LoadOrder::new(&plugins).expect("load order");
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &fns, &refs);
    (data, forms, refs)
}

fn finish_current_line(g: &mut Game<'_>) {
    for _ in 0..40 {
        if g.dialogue.as_ref().is_none_or(|c| c.line.is_none()) {
            break;
        }
        g.skip_response();
        g.tick();
    }
}

// Synthetic local FormIDs (no game IDs).
const Q_MAIN: u32 = 0x0000_2001;
const NPC_SPEAKER: u32 = 0x0000_2101;
const NPC_LISTENER: u32 = 0x0000_2102;
const REF_SPEAKER: u32 = 0x0000_2201;
const REF_LISTENER: u32 = 0x0000_2202;
const CELL_TEST: u32 = 0x0000_2301;

const DIAL_GREETING: u32 = 0x0000_2400;
const DIAL_GOODBYE: u32 = 0x0000_2401;
const DIAL_RUMORS: u32 = 0x0000_2402;
const DIAL_CONV_REPLY: u32 = 0x0000_2403;
const DIAL_TOPIC_A: u32 = 0x0000_2404;
const DIAL_TOPIC_B: u32 = 0x0000_2405;
const DIAL_MIXED: u32 = 0x0000_2406;
const DIAL_DEAD_BRANCH: u32 = 0x0000_2407;
const DIAL_FAILING_TOPIC: u32 = 0x0000_2408;
const DIAL_MISSING_TARGET: u32 = 0x0000_24FF;
const DIAL_MISSING_LINK: u32 = 0x0000_2409;
const DIAL_FOLLOWUP_SRC: u32 = 0x0000_240A;
const DIAL_BYE_WITH_CONV_LINK: u32 = 0x0000_240B;

const INFO_GREETING: u32 = 0x0000_2500;
const INFO_GOODBYE: u32 = 0x0000_2501;
const INFO_RUMORS: u32 = 0x0000_2502;
const INFO_CONV_REPLY: u32 = 0x0000_2503;
const INFO_TOPIC_A: u32 = 0x0000_2504;
const INFO_TOPIC_B: u32 = 0x0000_2505;
const INFO_MIXED: u32 = 0x0000_2506;
const INFO_DEAD_BRANCH: u32 = 0x0000_2507;
const INFO_FAILING_TOPIC: u32 = 0x0000_2508;
const INFO_MISSING_LINK: u32 = 0x0000_2509;
const INFO_FOLLOWUP_SRC: u32 = 0x0000_250A;
const INFO_FOLLOWUP_BYE: u32 = 0x0000_250B;
const INFO_BYE_WITH_CONV_LINK: u32 = 0x0000_250C;

fn build_base_plugin(
    name: &str,
    tes4: bool,
    conv_label: &str,
    topic_a_label: &str,
) -> Plugin {
    let npcs = vec![
        npc_rec(NPC_SPEAKER, "SynthSpeaker", "Synth Speaker", tes4),
        npc_rec(NPC_LISTENER, "SynthListener", "Synth Listener", tes4),
    ];
    let quests = vec![qust_rec(Q_MAIN, "SynthDialogueQuest", 60, tes4)];
    let cells = vec![cell_with_actors(
        CELL_TEST,
        "SynthChapel",
        &[
            achr_rec(REF_SPEAKER, "SynthSpeakerRef", NPC_SPEAKER, tes4),
            achr_rec(REF_LISTENER, "SynthListenerRef", NPC_LISTENER, tes4),
        ],
        tes4,
    )];

    let dials = vec![
        topic_with_infos(
            DIAL_GREETING,
            dial_rec(DIAL_GREETING, "GREETING", "GREETING", DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), tes4),
            &[info_rec(
                &InfoSpec {
                    id: INFO_GREETING,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_TOPIC,
                    response: "Hello traveler.",
                    add_topics: vec![DIAL_RUMORS, DIAL_TOPIC_A, DIAL_CONV_REPLY],
                    ..Default::default()
                },
                tes4,
            )],
            tes4,
        ),
        topic_with_infos(
            DIAL_GOODBYE,
            dial_rec(DIAL_GOODBYE, "GOODBYE", "GOODBYE", DIAL_TYPE_CONVERSATION, 50.0, Some(Q_MAIN), tes4),
            &[info_rec(
                &InfoSpec {
                    id: INFO_GOODBYE,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_CONVERSATION,
                    flags: INFO_FLAG_GOODBYE,
                    response: "Farewell.",
                    ..Default::default()
                },
                tes4,
            )],
            tes4,
        ),
        // Rumors-style topic whose INFO carries TCLT -> Conversation DIAL (DATA=1)
        topic_with_infos(
            DIAL_RUMORS,
            dial_rec(DIAL_RUMORS, "SynthRumors", "Rumors", DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), tes4),
            &[info_rec(
                &InfoSpec {
                    id: INFO_RUMORS,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_CONVERSATION,
                    response: "Heard any news?",
                    choices: vec![DIAL_CONV_REPLY],
                    ..Default::default()
                },
                tes4,
            )],
            tes4,
        ),
        // Conversation-type DIAL (DATA=1) — radiant NPC-to-NPC reply, NOT a player topic
        topic_with_infos(
            DIAL_CONV_REPLY,
            dial_rec(DIAL_CONV_REPLY, "SynthConvReply", conv_label, DIAL_TYPE_CONVERSATION, 50.0, Some(Q_MAIN), tes4),
            &[info_rec(
                &InfoSpec {
                    id: INFO_CONV_REPLY,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_CONVERSATION,
                    response: "Indeed.",
                    ..Default::default()
                },
                tes4,
            )],
            tes4,
        ),
        // Valid player Topic A (DATA=0)
        topic_with_infos(
            DIAL_TOPIC_A,
            dial_rec(DIAL_TOPIC_A, "SynthTopicA", topic_a_label, DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), tes4),
            &[info_rec(
                &InfoSpec {
                    id: INFO_TOPIC_A,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_TOPIC,
                    response: "Topic A reply.",
                    ..Default::default()
                },
                tes4,
            )],
            tes4,
        ),
        // Valid player Topic B (DATA=0)
        topic_with_infos(
            DIAL_TOPIC_B,
            dial_rec(DIAL_TOPIC_B, "SynthTopicB", "Second Branch", DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), tes4),
            &[info_rec(
                &InfoSpec {
                    id: INFO_TOPIC_B,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_TOPIC,
                    response: "Topic B reply.",
                    ..Default::default()
                },
                tes4,
            )],
            tes4,
        ),
        // Mixed TCLT list: [Conversation, TopicA, TopicB]
        topic_with_infos(
            DIAL_MIXED,
            dial_rec(DIAL_MIXED, "SynthMixed", "Mixed Choices", DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), tes4),
            &[info_rec(
                &InfoSpec {
                    id: INFO_MIXED,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_TOPIC,
                    response: "Choose a branch.",
                    choices: vec![DIAL_CONV_REPLY, DIAL_TOPIC_A, DIAL_TOPIC_B],
                    ..Default::default()
                },
                tes4,
            )],
            tes4,
        ),
        // Valid explicit Topic branch whose INFO condition fails (stage == 99)
        topic_with_infos(
            DIAL_FAILING_TOPIC,
            dial_rec(DIAL_FAILING_TOPIC, "SynthFailingTopic", "Locked Choice", DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), tes4),
            &[info_rec(
                &InfoSpec {
                    id: INFO_FAILING_TOPIC,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_TOPIC,
                    response: "Never said at stage 0.",
                    require_stage_eq: Some((Q_MAIN, 99.0)),
                    ..Default::default()
                },
                tes4,
            )],
            tes4,
        ),
        topic_with_infos(
            DIAL_DEAD_BRANCH,
            dial_rec(DIAL_DEAD_BRANCH, "SynthDeadBranch", "Dead Branch", DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), tes4),
            &[info_rec(
                &InfoSpec {
                    id: INFO_DEAD_BRANCH,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_TOPIC,
                    response: "Branch with no passing line.",
                    choices: vec![DIAL_FAILING_TOPIC],
                    ..Default::default()
                },
                tes4,
            )],
            tes4,
        ),
        // TCLT pointing to an absent DIAL FormID
        topic_with_infos(
            DIAL_MISSING_LINK,
            dial_rec(DIAL_MISSING_LINK, "SynthMissingLink", "Missing Target", DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), tes4),
            &[info_rec(
                &InfoSpec {
                    id: INFO_MISSING_LINK,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_TOPIC,
                    response: "Target missing.",
                    choices: vec![DIAL_MISSING_TARGET],
                    ..Default::default()
                },
                tes4,
            )],
            tes4,
        ),
        // INFO with Conversation-only TCLT and a Goodbye TCFU follow-up
        topic_with_infos(
            DIAL_FOLLOWUP_SRC,
            dial_rec(DIAL_FOLLOWUP_SRC, "SynthFollowupSrc", "Followup Source", DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), tes4),
            &[
                info_rec(
                    &InfoSpec {
                        id: INFO_FOLLOWUP_SRC,
                        quest: Q_MAIN,
                        info_type: DIAL_TYPE_TOPIC,
                        response: "First line.",
                        choices: vec![DIAL_CONV_REPLY],
                        follow_ups: vec![INFO_FOLLOWUP_BYE],
                        ..Default::default()
                    },
                    tes4,
                ),
                info_rec(
                    &InfoSpec {
                        id: INFO_FOLLOWUP_BYE,
                        quest: Q_MAIN,
                        info_type: DIAL_TYPE_TOPIC,
                        flags: INFO_FLAG_GOODBYE,
                        response: "Closing follow-up.",
                        ..Default::default()
                    },
                    tes4,
                ),
            ],
            tes4,
        ),
        // Goodbye choice whose INFO also carries an ineligible Conversation TCLT
        topic_with_infos(
            DIAL_BYE_WITH_CONV_LINK,
            dial_rec(DIAL_BYE_WITH_CONV_LINK, "SynthByeConv", "Leave Now", DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), tes4),
            &[info_rec(
                &InfoSpec {
                    id: INFO_BYE_WITH_CONV_LINK,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_TOPIC,
                    flags: INFO_FLAG_GOODBYE,
                    response: "See you.",
                    choices: vec![DIAL_CONV_REPLY],
                    ..Default::default()
                },
                tes4,
            )],
            tes4,
        ),
    ];

    build_plugin(name, tes4, &[], &npcs, &quests, &cells, &dials)
}

#[test]
fn control1_and_control2_tes4_filters_conversation_tclt_and_ignores_labels() {
    // Control 2: Give Conversation an inviting label and Topic a misleading internal-looking label.
    let master = build_base_plugin("SynthBase.esm", true, "Ask About The Guild", "NpcChatterAck");
    let (data, forms, refs) = load_game(true, vec![master]);
    assert!(data.is_oblivion());
    assert_eq!(data.topic_defs[&FormId(DIAL_CONV_REPLY)].topic_type, DIAL_TYPE_CONVERSATION);
    assert_eq!(data.topic_defs[&FormId(DIAL_TOPIC_A)].topic_type, DIAL_TYPE_TOPIC);

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.start_quest(FormId(Q_MAIN));
    g.start_dialogue(FormId(REF_SPEAKER), None).expect("greeting starts");
    finish_current_line(&mut g);

    // Learned Conversation topic added by GREETING must NOT appear in the player topic list!
    let initial_topics: Vec<FormId> = g.dialogue_choices().iter().map(|c| c.topic).collect();
    assert!(initial_topics.contains(&FormId(DIAL_RUMORS)));
    assert!(initial_topics.contains(&FormId(DIAL_TOPIC_A)), "Topic with misleading label must still be offered");
    assert!(initial_topics.contains(&FormId(DIAL_GOODBYE)));
    assert!(!initial_topics.contains(&FormId(DIAL_CONV_REPLY)), "Conversation topic with inviting label must NOT be offered");

    // Control 1: Choose Rumors (whose INFO has TCLT -> Conversation DIAL_CONV_REPLY).
    let rumors_idx = g.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_RUMORS)).expect("Rumors offered");
    g.choose(rumors_idx).expect("choose Rumors");
    finish_current_line(&mut g);

    let after_rumors: Vec<FormId> = g.dialogue_choices().iter().map(|c| c.topic).collect();
    assert!(
        !after_rumors.contains(&FormId(DIAL_CONV_REPLY)),
        "TES4 player dialogue must reject Conversation TCLT link; got {after_rumors:?}"
    );
    assert!(
        after_rumors.contains(&FormId(DIAL_GOODBYE)),
        "ordinary topic list + GOODBYE must be preserved after ineligible Conversation TCLT; got {after_rumors:?}"
    );
    assert!(
        g.dialogue.as_ref().is_some_and(|c| c.topic_list),
        "after_line must set topic_list=true when all TCLT links are ineligible Conversation topics"
    );

    // Clean exit via GOODBYE and reopen cleanly.
    let bye_idx = g.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_GOODBYE)).expect("GOODBYE offered");
    g.choose(bye_idx).expect("choose GOODBYE");
    finish_current_line(&mut g);
    assert!(g.dialogue.is_none(), "conversation closed cleanly");

    g.start_dialogue(FormId(REF_SPEAKER), None).expect("reopen succeeds");
    finish_current_line(&mut g);
    assert!(!g.dialogue_choices().iter().any(|c| c.topic == FormId(DIAL_CONV_REPLY)));
}

#[test]
fn control3_remapped_plugin_index_preserves_filtering() {
    let dummy = build_plugin("DummyFirst.esm", true, &[], &[], &[], &[], &[]);
    let base = build_base_plugin("SynthSecond.esm", true, "NpcChatterAck", "Topic Alpha");
    let (data, forms, refs) = load_game(true, vec![dummy, base]);
    let shift = |id: u32| FormId(0x0100_0000 | id);

    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.start_quest(shift(Q_MAIN));
    g.start_dialogue(shift(REF_SPEAKER), None).expect("remapped greeting starts");
    finish_current_line(&mut g);

    let idx = g.dialogue_choices().iter().position(|c| c.topic == shift(DIAL_RUMORS)).expect("remapped Rumors offered");
    g.choose(idx).expect("choose remapped Rumors");
    finish_current_line(&mut g);

    let topics: Vec<FormId> = g.dialogue_choices().iter().map(|c| c.topic).collect();
    assert!(!topics.contains(&shift(DIAL_CONV_REPLY)));
    assert!(topics.contains(&shift(DIAL_GOODBYE)));
    assert!(g.dialogue.as_ref().is_some_and(|c| c.topic_list));
}

#[test]
fn control4_override_dial_type_and_mixed_tclt_branch_order() {
    // 4a: Mixed TCLT [Conversation, TopicA, TopicB] stays an explicit branch with ONLY [TopicA, TopicB] in order and NO GOODBYE shortcut.
    let base = build_base_plugin("SynthBase.esm", true, "ConvHidden", "First Branch");
    let (data, forms, refs) = load_game(true, vec![base]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.start_quest(FormId(Q_MAIN));
    g.player.topics.insert(FormId(DIAL_MIXED));
    g.start_dialogue(FormId(REF_SPEAKER), None).expect("start");
    finish_current_line(&mut g);

    let mixed_idx = g.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_MIXED)).expect("Mixed offered");
    g.choose(mixed_idx).expect("choose Mixed");
    finish_current_line(&mut g);

    let mixed_topics: Vec<FormId> = g.dialogue_choices().iter().map(|c| c.topic).collect();
    assert_eq!(
        mixed_topics,
        vec![FormId(DIAL_TOPIC_A), FormId(DIAL_TOPIC_B)],
        "mixed TCLT must drop Conversation, retain valid Topic links in order, and NOT inject GOODBYE"
    );
    assert!(
        g.dialogue.as_ref().is_some_and(|c| !c.topic_list),
        "valid explicit branch must keep topic_list=false"
    );

    // 4b: Winning override flips DIAL_CONV_REPLY from Conversation (1) -> Topic (0) => Rumors now offers it!
    let base2 = build_base_plugin("SynthBase.esm", true, "ConvPromoted", "First Branch");
    let ov_promote = build_plugin(
        "PromoteConv.esp",
        true,
        &["SynthBase.esm"],
        &[],
        &[],
        &[],
        &[dial_rec(DIAL_CONV_REPLY, "SynthConvReply", "ConvPromoted", DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), true)],
    );
    let (data2, forms2, refs2) = load_game(true, vec![base2, ov_promote]);
    assert_eq!(data2.topic_defs[&FormId(DIAL_CONV_REPLY)].topic_type, DIAL_TYPE_TOPIC);
    let world2 = World::new(&forms2, &refs2, SimConfig::default());
    let mut g2 = Game::new(&data2, world2, GameConfig::default());
    g2.start_quest(FormId(Q_MAIN));
    g2.start_dialogue(FormId(REF_SPEAKER), None).expect("start");
    finish_current_line(&mut g2);
    let r_idx = g2.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_RUMORS)).expect("Rumors");
    g2.choose(r_idx).expect("choose Rumors");
    finish_current_line(&mut g2);
    assert_eq!(
        g2.dialogue_choices().iter().map(|c| c.topic).collect::<Vec<_>>(),
        vec![FormId(DIAL_CONV_REPLY)],
        "overriding DIAL type 1->0 must make explicit TCLT eligible"
    );
    assert!(g2.dialogue.as_ref().is_some_and(|c| !c.topic_list));

    // 4c: Second override flips it back 0 -> 1 => rejected again!
    let base3 = build_base_plugin("SynthBase.esm", true, "ConvDemoted", "First Branch");
    let ov_promote3 = build_plugin(
        "PromoteConv.esp",
        true,
        &["SynthBase.esm"],
        &[],
        &[],
        &[],
        &[dial_rec(DIAL_CONV_REPLY, "SynthConvReply", "ConvDemoted", DIAL_TYPE_TOPIC, 50.0, Some(Q_MAIN), true)],
    );
    let ov_demote3 = build_plugin(
        "DemoteConv.esp",
        true,
        &["SynthBase.esm", "PromoteConv.esp"],
        &[],
        &[],
        &[],
        &[dial_rec(DIAL_CONV_REPLY, "SynthConvReply", "ConvDemoted", DIAL_TYPE_CONVERSATION, 50.0, Some(Q_MAIN), true)],
    );
    let (data3, forms3, refs3) = load_game(true, vec![base3, ov_promote3, ov_demote3]);
    let world3 = World::new(&forms3, &refs3, SimConfig::default());
    let mut g3 = Game::new(&data3, world3, GameConfig::default());
    g3.start_quest(FormId(Q_MAIN));
    g3.start_dialogue(FormId(REF_SPEAKER), None).expect("start");
    finish_current_line(&mut g3);
    let r_idx3 = g3.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_RUMORS)).expect("Rumors");
    g3.choose(r_idx3).expect("choose Rumors");
    finish_current_line(&mut g3);
    assert!(!g3.dialogue_choices().iter().any(|c| c.topic == FormId(DIAL_CONV_REPLY)));
    assert!(g3.dialogue.as_ref().is_some_and(|c| c.topic_list));
}

#[test]
fn control5_missing_deleted_no_passing_info_followup_and_choice_only_leaves() {
    // 5a: Missing DIAL target falls through to ordinary topic list + GOODBYE.
    let base = build_base_plugin("SynthBase.esm", true, "ConvHidden", "First Branch");
    let (data, forms, refs) = load_game(true, vec![base]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.start_quest(FormId(Q_MAIN));
    g.player.topics.insert(FormId(DIAL_MISSING_LINK));
    g.player.topics.insert(FormId(DIAL_DEAD_BRANCH));
    g.player.topics.insert(FormId(DIAL_FOLLOWUP_SRC));
    g.start_dialogue(FormId(REF_SPEAKER), None).expect("start");
    finish_current_line(&mut g);

    let miss_idx = g.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_MISSING_LINK)).expect("missing link");
    g.choose(miss_idx).expect("choose missing link");
    finish_current_line(&mut g);
    assert!(g.dialogue.as_ref().is_some_and(|c| c.topic_list), "missing DIAL TCLT falls through to topic list");
    assert!(g.dialogue_choices().iter().any(|c| c.topic == FormId(DIAL_GOODBYE)));

    // Check choice_only_leaves on Goodbye topic carrying only ineligible Conversation TCLT.
    g.player.topics.insert(FormId(DIAL_BYE_WITH_CONV_LINK));
    let rum_idx = g.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_RUMORS)).expect("rumors");
    g.choose(rum_idx).expect("choose rumors to refresh list");
    finish_current_line(&mut g);
    let bye_conv_choice = g
        .dialogue_choices()
        .iter()
        .find(|c| c.topic == FormId(DIAL_BYE_WITH_CONV_LINK))
        .cloned()
        .expect("DIAL_BYE_WITH_CONV_LINK offered");
    assert!(
        g.choice_only_leaves(&bye_conv_choice),
        "Goodbye choice with only ineligible Conversation TCLT should satisfy choice_only_leaves"
    );

    // 5b: Valid explicit Topic branch with NO passing INFO ends conversation (NO_CHOICES) — never opens unrestricted topics!
    let dead_idx = g.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_DEAD_BRANCH)).expect("dead branch");
    g.choose(dead_idx).expect("choose dead branch");
    finish_current_line(&mut g);
    assert!(g.dialogue.is_none(), "valid explicit Topic branch with no passing INFO must end dialogue rather than opening unrestricted topics");

    // 5c: Goodbye TCFU follow-up is NOT suppressed by an ineligible Conversation TCLT.
    g.start_dialogue(FormId(REF_SPEAKER), None).expect("reopen");
    finish_current_line(&mut g);
    let fu_idx = g.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_FOLLOWUP_SRC)).expect("followup src");
    g.choose(fu_idx).expect("choose followup src");
    finish_current_line(&mut g);
    assert!(
        g.dialogue.is_none(),
        "Goodbye follow-up must run and close dialogue when TCLT contains only ineligible Conversation links"
    );

    // 5d: Deleted DIAL override (0x0020) supplies no explicit player branch.
    let base_del = build_base_plugin("SynthBase.esm", true, "ConvHidden", "First Branch");
    let del_ov = build_plugin(
        "DeleteTopicA.esp",
        true,
        &["SynthBase.esm"],
        &[],
        &[],
        &[],
        &[rec_flags(b"DIAL", DIAL_TOPIC_A, FLAG_DELETED, &[], true)],
    );
    let (data_del, forms_del, refs_del) = load_game(true, vec![base_del, del_ov]);
    let world_del = World::new(&forms_del, &refs_del, SimConfig::default());
    let mut g_del = Game::new(&data_del, world_del, GameConfig::default());
    g_del.start_quest(FormId(Q_MAIN));
    g_del.player.topics.insert(FormId(DIAL_MIXED));
    g_del.start_dialogue(FormId(REF_SPEAKER), None).expect("start");
    finish_current_line(&mut g_del);
    let m_idx = g_del.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_MIXED)).expect("mixed");
    g_del.choose(m_idx).expect("choose mixed");
    finish_current_line(&mut g_del);
    assert_eq!(
        g_del.dialogue_choices().iter().map(|c| c.topic).collect::<Vec<_>>(),
        vec![FormId(DIAL_TOPIC_B)],
        "deleted DIAL must be excluded while remaining valid TopicB stays offered"
    );
}

#[test]
fn control6_npc_conversation_and_fnv_isolation_unchanged() {
    // 6a: TES4 NPC-to-NPC conversation still follows TCLT -> Conversation via links_after!
    let base_tes4 = build_base_plugin("SynthBase.esm", true, "ConvReply", "Topic A");
    let (data_t, forms_t, refs_t) = load_game(true, vec![base_tes4]);
    let world_t = World::new(&forms_t, &refs_t, SimConfig::default());
    let mut g_t = Game::new(&data_t, world_t, GameConfig::default());
    g_t.start_quest(FormId(Q_MAIN));
    let opened = g_t
        .start_actor_conversation(FormId(REF_SPEAKER), FormId(REF_LISTENER), Some(FormId(DIAL_RUMORS)))
        .expect("actor conversation starts on Rumors");
    assert_eq!(opened, FormId(INFO_RUMORS));
    // Tick past the first line so listener replies via TCLT -> DIAL_CONV_REPLY!
    let mut saw_conv_reply = false;
    for _ in 0..1200 {
        g_t.tick();
        if g_t.events.iter().any(|e| {
            matches!(
                e.kind,
                fnv_game::trace::EventKind::LineStarted { speaker, info, .. }
                    if speaker == FormId(REF_LISTENER) && info == FormId(INFO_CONV_REPLY)
            )
        }) {
            saw_conv_reply = true;
            break;
        }
    }
    assert!(saw_conv_reply, "TES4 NPC-to-NPC conversation must still follow TCLT -> Conversation link");

    // 6b: FNV isolation — non-TES4 game preserves existing FNV explicit TCLT semantics unchanged!
    let base_fnv = build_base_plugin("SynthFnv.esm", false, "FnvConvExplicit", "Topic A");
    let (data_f, forms_f, refs_f) = load_game(false, vec![base_fnv]);
    assert!(!data_f.is_oblivion());
    let world_f = World::new(&forms_f, &refs_f, SimConfig::default());
    let mut g_f = Game::new(&data_f, world_f, GameConfig::default());
    g_f.start_quest(FormId(Q_MAIN));
    g_f.start_dialogue(FormId(REF_SPEAKER), None).expect("FNV greeting");
    finish_current_line(&mut g_f);
    let r_idx = g_f.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_RUMORS)).expect("FNV Rumors");
    g_f.choose(r_idx).expect("FNV choose Rumors");
    finish_current_line(&mut g_f);
    assert_eq!(
        g_f.dialogue_choices().iter().map(|c| c.topic).collect::<Vec<_>>(),
        vec![FormId(DIAL_CONV_REPLY)],
        "FNV explicit TCLT behavior must remain completely unchanged"
    );
    assert!(g_f.dialogue.as_ref().is_some_and(|c| !c.topic_list));
}

#[test]
fn control7_repeat_reopen_and_cold_save_reload_persistence() {
    let base = build_base_plugin("SynthBase.esm", true, "ConvHidden", "Topic A");
    let (data, forms, refs) = load_game(true, vec![base]);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut g = Game::new(&data, world, GameConfig::default());
    g.start_quest(FormId(Q_MAIN));

    g.start_dialogue(FormId(REF_SPEAKER), None).expect("start");
    finish_current_line(&mut g);
    let r_idx = g.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_RUMORS)).expect("Rumors");
    g.choose(r_idx).expect("choose Rumors");
    finish_current_line(&mut g);
    assert!(!g.dialogue_choices().iter().any(|c| c.topic == FormId(DIAL_CONV_REPLY)));
    let bye = g.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_GOODBYE)).expect("GOODBYE");
    g.choose(bye).expect("GOODBYE");
    finish_current_line(&mut g);

    // Snapshot & cold hydrate into a brand-new Game instance.
    let snap = g.snapshot();
    let world2 = World::new(&forms, &refs, SimConfig::default());
    let mut g2 = Game::restore(&data, world2, GameConfig::default(), &snap).expect("restore");

    g2.start_dialogue(FormId(REF_SPEAKER), None).expect("reopen after reload");
    finish_current_line(&mut g2);
    // Learned Conversation topic persisted in player.topics must STILL be filtered out after reload,
    // and previously said Rumors choice must remain darkened!
    assert!(!g2.dialogue_choices().iter().any(|c| c.topic == FormId(DIAL_CONV_REPLY)));
    let rumors_after = g2.dialogue_choices().iter().find(|c| c.topic == FormId(DIAL_RUMORS)).expect("Rumors after reload");
    assert!(rumors_after.darkened, "persisted said state must survive cold reload");

    // Repeating Rumors still produces clean topic_list + GOODBYE without Conversation leak.
    let idx2 = g2.dialogue_choices().iter().position(|c| c.topic == FormId(DIAL_RUMORS)).expect("Rumors");
    g2.choose(idx2).expect("repeat Rumors");
    finish_current_line(&mut g2);
    assert!(!g2.dialogue_choices().iter().any(|c| c.topic == FormId(DIAL_CONV_REPLY)));
    assert!(g2.dialogue.as_ref().is_some_and(|c| c.topic_list));
    assert!(g2.dialogue_choices().iter().any(|c| c.topic == FormId(DIAL_GOODBYE)));
}

#[test]
fn winning_type_must_be_explicit_only_for_tes4() {
    for tes4 in [false, true] {
        for raw in [None, Some(&[][..]), Some(&[0, 0][..]), Some(&[255][..])] {
            let base = build_base_plugin("Origin.esm", tes4, "Conversation", "Branch");
            let mut body = sub(b"EDID", &cstr("Alternate"));
            body.extend(sub(b"FULL", &cstr("Choix")));
            body.extend(sub(b"QSTI", &Q_MAIN.to_le_bytes()));
            if let Some(bytes) = raw {
                body.extend(sub(b"DATA", bytes));
            }
            let patch = build_plugin(
                "Patch.esp",
                tes4,
                &["Origin.esm"],
                &[],
                &[],
                &[],
                &[rec(b"DIAL", DIAL_CONV_REPLY, &body, tes4)],
            );
            let (data, forms, refs) = load_game(tes4, vec![base, patch]);
            let mut game = Game::new(
                &data,
                World::new(&forms, &refs, SimConfig::default()),
                GameConfig::default(),
            );
            game.start_quest(FormId(Q_MAIN));
            game.start_dialogue(FormId(REF_SPEAKER), None).unwrap();
            finish_current_line(&mut game);
            let idx = game
                .dialogue_choices()
                .iter()
                .position(|c| c.topic == FormId(DIAL_RUMORS))
                .unwrap();
            game.choose(idx).unwrap();
            finish_current_line(&mut game);
            assert_eq!(
                game.dialogue_choices()
                    .iter()
                    .any(|c| c.topic == FormId(DIAL_CONV_REPLY)),
                !tes4,
                "tes4={tes4} raw={raw:?}"
            );
            assert_eq!(game.dialogue.as_ref().unwrap().topic_list, tes4);
        }
    }
}

#[test]
fn link_from_rejects_a_deleted_winner_even_with_explicit_topic_data() {
    for deleted in [false, true] {
        let base = build_base_plugin("Origin.esm", true, "Pair", "First");
        let mut topic = dial_rec(
            DIAL_TOPIC_A,
            "Linked",
            "Option",
            DIAL_TYPE_TOPIC,
            50.,
            Some(Q_MAIN),
            true,
        );
        if deleted {
            topic[8..12].copy_from_slice(&FLAG_DELETED.to_le_bytes());
        }
        let reply = info_rec(
            &InfoSpec {
                id: INFO_TOPIC_A,
                quest: Q_MAIN,
                info_type: DIAL_TYPE_TOPIC,
                response: "Linked reply",
                link_from: Some(DIAL_RUMORS),
                ..Default::default()
            },
            true,
        );
        let patch = build_plugin(
            "Link.esp",
            true,
            &["Origin.esm"],
            &[],
            &[],
            &[],
            &[topic_with_infos(DIAL_TOPIC_A, topic, &[reply], true)],
        );
        let (data, forms, refs) = load_game(true, vec![base, patch]);
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            GameConfig::default(),
        );
        game.start_quest(FormId(Q_MAIN));
        game.start_dialogue(FormId(REF_SPEAKER), None).unwrap();
        finish_current_line(&mut game);
        let idx = game
            .dialogue_choices()
            .iter()
            .position(|c| c.topic == FormId(DIAL_RUMORS))
            .unwrap();
        game.choose(idx).unwrap();
        finish_current_line(&mut game);
        assert_eq!(
            game.dialogue_choices().iter().any(|c| c.topic == FormId(DIAL_TOPIC_A)),
            !deleted
        );
    }
}

#[test]
fn t18_default_conversation_pool_uses_winning_flags_and_speaker_conditions() {
    for (offset, label) in [(0, "Bulletin"), (1, "Nouvelles")] {
        for (marker, allowed) in [(true, true), (true, false), (false, true)] {
            let mut plugins = Vec::new();
            if offset != 0 {
                plugins.push(build_plugin("Before.esm", true, &[], &[], &[], &[], &[]));
            }
            plugins.push(build_base_plugin("Source.esm", true, "Ordinary", "Question"));
            let topic = 0x0100_3100;
            let pool = |marked: bool, override_record: bool| {
                let mut lines = vec![info_rec(&InfoSpec {
                    id: topic + 1, quest: Q_MAIN, info_type: DIAL_TYPE_CONVERSATION,
                    flags: if marked { 0x40 } else { 0 }, response: "Marker",
                    require_stage_eq: Some((Q_MAIN, 55.)), ..Default::default()
                }, true)];
                if !override_record {
                    lines.push(info_rec(&InfoSpec {
                        id: topic + 2, quest: Q_MAIN, info_type: DIAL_TYPE_CONVERSATION,
                        response: "News", flags: 2, require_stage_eq: (!allowed).then_some((Q_MAIN, 56.)),
                        ..Default::default()
                    }, true));
                    lines.push(info_rec(&InfoSpec {
                        id: topic + 3, quest: Q_MAIN, info_type: DIAL_TYPE_CONVERSATION,
                        response: "Second group", require_stage_eq: (!allowed).then_some((Q_MAIN, 56.)),
                        ..Default::default()
                    }, true));
                }
                topic_with_infos(topic, dial_rec(topic, "Pool", label, DIAL_TYPE_CONVERSATION, 50., Some(Q_MAIN), true), &lines, true)
            };
            plugins.push(build_plugin("Pool.esm", true, &["Source.esm"], &[], &[], &[], &[pool(true, false)]));
            if !marker {
                plugins.push(build_plugin("Switch.esp", true, &["Source.esm","Pool.esm"], &[], &[], &[], &[pool(false, true)]));
            }
            let (data, forms, refs) = load_game(true, plugins);
            let mut game = Game::new(&data, World::new(&forms, &refs, SimConfig::default()), GameConfig::default());
            let shift = |id| FormId(id + (offset << 24));
            let actor = shift(REF_SPEAKER);
            game.start_quest(shift(Q_MAIN));
            game.start_dialogue(actor, None).unwrap();
            finish_current_line(&mut game);
            let index = game.visible_dialogue_choices().find(|(_, c)| c.topic == shift(topic)).map(|(i, _)| i);
            assert_eq!(index.is_some(), marker && allowed);
            if let Some(index) = index {
                assert_eq!(game.choose(index).unwrap(), shift(topic + 2));
                finish_current_line(&mut game);
                let index = game.visible_dialogue_choices().find(|(_, c)| c.topic == shift(topic)).unwrap().0;
                assert_eq!(game.dialogue_choices()[index].info, shift(topic + 3));
                game.oblivion_scripts.no_rumors_actors.insert(actor);
                assert!(!game.visible_dialogue_choices().any(|(_,c)| c.topic == shift(topic)));
                assert!(game.choose(index).is_err());
            }
        }
    }
}

fn finish_speech(game: &mut Game<'_>, speaker: FormId, info: FormId) {
    for _ in 0..300 {
        if !game.speech.iter().any(|s| s.speaker == speaker && s.info == info) {
            return;
        }
        game.tick();
    }
    panic!("speech timeout {info}");
}

#[test]
fn t92_installed_say_topics_and_hand_in() {
    use fnv_game::snapshot_serde::{save_body_from_slice, save_body_to_vec};
    use fnv_save::{EngineSnapshot, SaveBody, SaveGameKind};
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let master = Plugin::open(&Path::new(&root).join("Data/Oblivion.esm")).unwrap();
    let (data, forms, refs) = load_game(true, vec![master]);
    let mut game = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    game.new_game();
    let actor = refs.by_edid("ArmandChristopheRef").unwrap();
    let marker = refs.get(refs.by_edid("ArmandAtDareloth").unwrap()).unwrap();
    let quest = data.edids["tg01bestthief"];
    let player = FormId::PLAYER_REF;
    for id in [actor, player] {
        let r = game.world.get(id).unwrap();
        r.pos = marker.pos;
        r.cell = marker.cell;
    }
    game.set_loaded(marker.cell.into_iter().collect());
    game.start_quest(quest);
    game.cfg.frame_seconds = 0.1;
    game.cfg.answer_ok_boxes = true;
    let grants = ["tg01lockpicks", "tg01thievestest", "tg01amantiusallectus"].map(|name| data.edids[name]);
    assert!(grants.iter().all(|t| !game.player.topics.contains(t)));
    for (index, (name, id)) in [("tg01armand5", 0x5143e), ("tg01armand6", 0x5143f)]
        .into_iter()
        .enumerate()
    {
        let topic = data.edids[name];
        let info = FormId(id);
        let def = &data.infos[&info];
        assert_eq!(def.add_topics, if index == 0 { &grants[..1] } else { &grants[1..] });
        assert!(def.begin.is_none() && def.end.is_none() && !def.say_once);
        assert_eq!(
            game.say_by_script(actor, (index == 1).then_some(player), topic, index == 1),
            Some(info)
        );
        finish_speech(&mut game, actor, info);
    }
    for topic in grants {
        assert!(game.player.topics.contains(&topic), "missing {topic}");
    }
    let body = SaveBody::new(game.checked_snapshot().unwrap(), EngineSnapshot::new())
        .with_game_kind(SaveGameKind::Oblivion);
    let path = std::env::temp_dir().join(format!(
        "t92-{}-{}.nvfsave",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let header = fnv_save::SaveHeader::new(fnv_save::SaveKind::Manual).with_game_kind(SaveGameKind::Oblivion);
    fnv_save::write(&path, &header, &[], &save_body_to_vec(&body).unwrap(), false).unwrap();
    let file = fnv_save::read(&path);
    std::fs::remove_file(path).unwrap();
    let snapshot = save_body_from_slice(&file.unwrap().body).unwrap().game;
    let world = World::restore(&forms, &refs, &snapshot.sim).unwrap();
    let mut cold = Game::restore(&data, world, game.cfg, &snapshot).unwrap();
    cold.set_loaded(marker.cell.into_iter().collect());
    for topic in grants {
        assert!(cold.player.topics.contains(&topic));
    }
    let diary = data.edids["tg01amantiusdiary"];
    cold.world.add_item(player, diary, 1).unwrap();
    cold.start_dialogue(actor, None).unwrap();
    finish_current_line(&mut cold);
    let choice = cold
        .visible_dialogue_choices()
        .find(|(_, c)| c.topic == grants[1])
        .map(|(i, _)| i)
        .expect("hand-in offered by the restored conversation");
    assert_eq!(cold.choose(choice).unwrap(), FormId(0x1811e));
    finish_current_line(&mut cold);
    assert_eq!(cold.quest_state(quest).stage(), 100);
}

#[test]
fn t92_spoken_winner_grants_once_and_only_on_completion() {
    use fnv_game::trace::EventKind;
    for (tes4, shift, grants, once) in [
        (true, 0, vec![DIAL_TOPIC_A, DIAL_TOPIC_A], false),
        (true, 1, vec![DIAL_TOPIC_B], true),
        (true, 1, vec![], false),
        (false, 0, vec![DIAL_TOPIC_B], false),
    ] {
        let mut plugins = vec![];
        if shift != 0 {
            plugins.push(build_plugin("Avant.esm", tes4, &[], &[], &[], &[], &[]));
        }
        plugins.push(build_base_plugin("Source.esm", tes4, "Réponse", "Nouvelle"));
        let patch = |name: &str, links: Vec<u32>| {
            let info = info_rec(
                &InfoSpec {
                    id: INFO_RUMORS,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_CONVERSATION,
                    flags: if once { 4 } else { 0 },
                    response: "Message",
                    add_topics: links,
                    ..Default::default()
                },
                tes4,
            );
            let dial = dial_rec(
                DIAL_RUMORS,
                "SynthRumors",
                "Courrier",
                DIAL_TYPE_TOPIC,
                50.,
                Some(Q_MAIN),
                tes4,
            );
            let blocked = info_rec(
                &InfoSpec {
                    id: INFO_FAILING_TOPIC,
                    quest: Q_MAIN,
                    info_type: DIAL_TYPE_TOPIC,
                    response: "Hidden",
                    add_topics: vec![DIAL_MIXED],
                    require_stage_eq: Some((Q_MAIN, 99.)),
                    ..Default::default()
                },
                tes4,
            );
            let locked = dial_rec(
                DIAL_FAILING_TOPIC,
                "SynthFailingTopic",
                "Secret",
                DIAL_TYPE_TOPIC,
                50.,
                Some(Q_MAIN),
                tes4,
            );
            build_plugin(
                name,
                tes4,
                &["Source.esm"],
                &[],
                &[],
                &[],
                &[
                    topic_with_infos(DIAL_RUMORS, dial, &[info], tes4),
                    topic_with_infos(DIAL_FAILING_TOPIC, locked, &[blocked], tes4),
                ],
            )
        };
        plugins.push(patch("First.esp", vec![DIAL_MIXED]));
        plugins.push(patch("Last.esp", grants.clone()));
        let (data, forms, refs) = load_game(tes4, plugins);
        let mut game = Game::new(
            &data,
            World::new(&forms, &refs, SimConfig::default()),
            GameConfig::default(),
        );
        let id = |n: u32| FormId(n + (shift << 24));
        let speaker = id(REF_SPEAKER);
        let line = id(INFO_RUMORS);
        let topic = id(DIAL_RUMORS);
        game.start_quest(id(Q_MAIN));
        game.cfg.frame_seconds = 0.25;
        let expected: Vec<_> = grants.iter().copied().map(id).collect();
        assert_eq!(data.infos[&id(INFO_FAILING_TOPIC)].add_topics, vec![id(DIAL_MIXED)]);
        assert_eq!(data.infos[&line].add_topics, expected);
        assert_eq!(data.infos[&line].say_once, once);
        assert_eq!(game.say_by_script(speaker, None, id(DIAL_MISSING_TARGET), false), None);
        assert_eq!(game.say_by_script(speaker, None, id(DIAL_FAILING_TOPIC), false), None);
        assert!(game.player.topics.is_empty());
        assert_eq!(game.say_by_script(speaker, None, topic, false), Some(line));
        assert_eq!(game.say_by_script(speaker, None, topic, false), Some(line));
        assert!(game.player.topics.is_empty());
        finish_speech(&mut game, speaker, line);
        let repeat = game.say_by_script(speaker, Some(FormId::PLAYER_REF), topic, true);
        assert_eq!(repeat, (!once).then_some(line));
        if !once {
            finish_speech(&mut game, speaker, line);
        }
        let learned: Vec<_> = game
            .events
            .iter()
            .filter_map(|event| match event.kind {
                EventKind::TopicAdded { topic, by: Some(info) } if info == line => Some(topic),
                _ => None,
            })
            .collect();
        let want: Vec<_> = expected.into_iter().take(usize::from(tes4)).collect();
        assert_eq!(learned, want);
        if !once {
            assert_eq!(
                game.start_actor_conversation(speaker, id(REF_LISTENER), Some(topic))
                    .unwrap(),
                line
            );
            finish_speech(&mut game, speaker, line);
        }
        assert_eq!(game.player.topics.iter().copied().collect::<Vec<_>>(), want);
    }
}

#[test]
fn t92_cut_and_completed_lines_keep_script_and_name_dispatch_separate() {
    use fnv_game::trace::EventKind;
    let base = build_base_plugin("Source.esm", true, "Unrelated", "Courrier");
    let plugins = [base];
    let lo = LoadOrder::new(&plugins).unwrap();
    let index = fnv_script::compile::env::LoadOrderIndex::build(&lo, &[]);
    let src = "AddTopic SynthTopicB\n";
    let compiled = fnv_script::compile::compile(src, &FunctionTable::builtin().unwrap(), &index.env(0), None);
    assert!(compiled.errors().next().is_none(), "{:?}", compiled.diags);
    let mut info = info_rec(
        &InfoSpec {
            id: INFO_RUMORS,
            quest: Q_MAIN,
            info_type: DIAL_TYPE_CONVERSATION,
            response: "Avis",
            add_topics: vec![DIAL_TOPIC_A],
            ..Default::default()
        },
        true,
    );
    let mut header = [0u8; 20];
    header[4..8].copy_from_slice(&(compiled.refs.len() as u32).to_le_bytes());
    header[8..12].copy_from_slice(&(compiled.bytes.len() as u32).to_le_bytes());
    info.extend(sub(b"SCHR", &header));
    info.extend(sub(b"SCDA", &compiled.bytes));
    info.extend(sub(b"SCTX", src.as_bytes()));
    for slot in compiled.refs {
        let fnv_script::unit::RefSlot::Form(id) = slot else {
            panic!("expected topic reference")
        };
        info.extend(sub(b"SCRO", &id.to_le_bytes()));
    }
    let size = (info.len() - 20) as u32;
    info[4..8].copy_from_slice(&size.to_le_bytes());
    let record = topic_with_infos(
        DIAL_RUMORS,
        dial_rec(DIAL_RUMORS, "SynthRumors", "Histoires", 0, 50., Some(Q_MAIN), true),
        &[info],
        true,
    );
    let patch = build_plugin("Notice.esp", true, &["Source.esm"], &[], &[], &[], &[record]);
    let [base] = plugins;
    let (data, forms, refs) = load_game(true, vec![base, patch]);
    let mut game = Game::new(
        &data,
        World::new(&forms, &refs, SimConfig::default()),
        GameConfig::default(),
    );
    game.start_quest(FormId(Q_MAIN));
    let actor = FormId(REF_SPEAKER);
    let line = FormId(INFO_RUMORS);
    let topic = FormId(DIAL_RUMORS);
    let script_count = |g: &Game<'_>| {
        g.events
            .iter()
            .filter(|ev| matches!(ev.kind,EventKind::ResultScript{on:Some(who),..} if who==actor))
            .count()
    };
    assert_eq!(game.say_by_script(actor, None, topic, false), Some(line));
    assert_eq!(game.say_by_script(actor, None, topic, false), Some(line));
    assert_eq!(script_count(&game), 1);
    assert!(game.player.topics.contains(&FormId(DIAL_TOPIC_B)));
    assert!(!game.player.topics.contains(&FormId(DIAL_TOPIC_A)));
    assert!(game.say(actor, None, FormId(DIAL_GOODBYE), false).is_some());
    assert!(!game.player.topics.contains(&FormId(DIAL_TOPIC_A)));
    assert_eq!(
        game.say_by_script(actor, Some(FormId(REF_LISTENER)), topic, true),
        Some(line)
    );
    finish_speech(&mut game, actor, line);
    assert_eq!(script_count(&game), 2);
    assert!(game.player.topics.contains(&FormId(DIAL_TOPIC_A)));
}
