//! `#137` — TES4 `MoveTo` / `MoveToMarkerWithFade` from an unloaded cell into an
//! already-loaded cell queues `OnLoad` via `Game::pending_onload` (next frame,
//! zero save-schema change, zero quest credit, strictly TES4-scoped).

use super::*;
use fnv_game::game::{event, InstKey, RunCtx};
use fnv_game::trace::EventKind;
use fnv_sim::{SimConfig, World};

const HOLD_CELL: u32 = 0x8010;
const LOADED_CELL: u32 = 0x8011;
const LOADED_CELL_2: u32 = 0x8012;
const UNLOADED_CELL: u32 = 0x8013;

const FACT_ID: u32 = 0x8020;
const PARENT_BASE: u32 = 0x8021;
const PARENT_REF_A: u32 = 0x8022;
const PARENT_REF_B: u32 = 0x8023;
const MARKER_BASE: u32 = 0x8024;
const MARKER_LOADED: u32 = 0x8025;
const MARKER_LOADED_2: u32 = 0x8026;
const MARKER_UNLOADED: u32 = 0x8027;
const NPC_BASE: u32 = 0x8030;
const NPC_REF: u32 = 0x8031;
const SCR_OBJ: u32 = 0x8040;
const SCR_DRV: u32 = 0x8041;
const DRV_BASE: u32 = 0x8042;
const DRV_REF: u32 = 0x8043;

fn cmd(op: u16, bytes: &[u8]) -> Vec<u8> {
    [op.to_le_bytes().as_slice(), &(bytes.len() as u16).to_le_bytes(), bytes].concat()
}

fn set_var(index: u8, expr: &[u8]) -> Vec<u8> {
    cmd(
        21,
        &[&[b'f', index, 0][..], &(expr.len() as u16).to_le_bytes(), expr].concat(),
    )
}

fn block(ev: u16, body: &[u8]) -> Vec<u8> {
    let size = (body.len() as u32 + 4).to_le_bytes();
    [
        cmd(16, &[ev.to_le_bytes().as_slice(), &size].concat()),
        body.to_vec(),
        cmd(17, &[]),
    ]
    .concat()
}

fn if_stmt(expr: &[u8], body: &[u8]) -> Vec<u8> {
    [
        cmd(
            22,
            &[&[1, 0][..], &(expr.len() as u16).to_le_bytes(), expr].concat(),
        ),
        body.to_vec(),
        cmd(25, &[]),
    ]
    .concat()
}

fn scpt_with_vars(
    id: u32,
    edid: &str,
    vars: &[(&str, bool)],
    scda: &[u8],
    refs: &[(bool, u32)], // (is_scrv, value)
    kind: u16,
    tes4: bool,
) -> Vec<u8> {
    let mut subs = Vec::new();
    subs.extend(sub(b"EDID", format!("{edid}\0").as_bytes()));
    let mut schr = [0u8; 20];
    schr[4..8].copy_from_slice(&(refs.len() as u32).to_le_bytes());
    schr[8..12].copy_from_slice(&(scda.len() as u32).to_le_bytes());
    schr[12..16].copy_from_slice(&(vars.len() as u32).to_le_bytes());
    schr[16..18].copy_from_slice(&kind.to_le_bytes());
    schr[18..20].copy_from_slice(&u16::from(!tes4).to_le_bytes());
    subs.extend(sub(b"SCHR", &schr));
    subs.extend(sub(b"SCDA", scda));
    for (i, (name, is_int)) in vars.iter().enumerate() {
        let mut slsd = [0u8; 24];
        slsd[0..4].copy_from_slice(&((i + 1) as u32).to_le_bytes());
        slsd[16] = u8::from(*is_int);
        subs.extend(sub(b"SLSD", &slsd));
        subs.extend(sub(b"SCVR", format!("{name}\0").as_bytes()));
    }
    for &(is_scrv, val) in refs {
        let tag = if is_scrv { b"SCRV" } else { b"SCRO" };
        subs.extend(sub(tag, &val.to_le_bytes()));
    }
    rec(b"SCPT", id, 0, &subs, tes4)
}

fn placed_ref(sig: &[u8; 4], id: u32, edid: Option<&str>, base: u32, flags: u32, parent: Option<u32>, tes4: bool) -> Vec<u8> {
    let mut subs = Vec::new();
    if let Some(e) = edid {
        subs.extend(sub(b"EDID", format!("{e}\0").as_bytes()));
    }
    subs.extend(sub(b"NAME", &base.to_le_bytes()));
    if let Some(p) = parent {
        let mut xesp = [0u8; 8];
        xesp[0..4].copy_from_slice(&p.to_le_bytes());
        subs.extend(sub(b"XESP", &xesp));
    }
    subs.extend(sub(b"DATA", &[0u8; 24]));
    rec(sig, id, flags, &subs, tes4)
}

fn cell_block(cell_id: u32, edid: &str, refs: &[Vec<u8>], tes4: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(rec(
        b"CELL",
        cell_id,
        0,
        &[sub(b"EDID", format!("{edid}\0").as_bytes()), sub(b"DATA", &[1])].concat(),
        tes4,
    ));
    let body = refs.concat();
    out.extend(grup_children(cell_id, 6, &grup_children(cell_id, 8, &body, tes4), tes4));
    out
}

#[derive(Clone, Copy)]
struct Layout {
    tes4: bool,
    hold_cell: u32,
    loaded_cell: u32,
    loaded_cell_2: u32,
    unloaded_cell: u32,
    fact_id: u32,
    parent_base: u32,
    parent_a: u32,
    parent_b: u32,
    marker_base: u32,
    marker_loaded: u32,
    marker_loaded_2: u32,
    marker_unloaded: u32,
    npc_base: u32,
    npc_ref: u32,
    scr_obj: u32,
    scr_drv: u32,
    drv_base: u32,
    drv_ref: u32,
    prefix: &'static str,
    npc_flags: u32,
    npc_has_parent: bool,
    drop_onload_override: bool,
    override_parent_to_b: bool,
    fade_move: bool,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            tes4: true,
            hold_cell: HOLD_CELL,
            loaded_cell: LOADED_CELL,
            loaded_cell_2: LOADED_CELL_2,
            unloaded_cell: UNLOADED_CELL,
            fact_id: FACT_ID,
            parent_base: PARENT_BASE,
            parent_a: PARENT_REF_A,
            parent_b: PARENT_REF_B,
            marker_base: MARKER_BASE,
            marker_loaded: MARKER_LOADED,
            marker_loaded_2: MARKER_LOADED_2,
            marker_unloaded: MARKER_UNLOADED,
            npc_base: NPC_BASE,
            npc_ref: NPC_REF,
            scr_obj: SCR_OBJ,
            scr_drv: SCR_DRV,
            drv_base: DRV_BASE,
            drv_ref: DRV_REF,
            prefix: "Synth",
            npc_flags: 0x0400, // persistent
            npc_has_parent: true,
            drop_onload_override: false,
            override_parent_to_b: false,
            fade_move: false,
        }
    }
}

fn build_scene(l: Layout) -> (GameData, FormStore, RefTable) {
    let tes4 = l.tes4;
    let mut raw = tes4_header_with_masters(tes4, 16, &[]);
    raw.extend(player_groups(tes4).concat());

    // Object script on NPC:
    //   ref myParent (var 1)
    //   float loadCount (var 2)
    //   float hitChecked (var 3)
    //   Begin OnLoad:
    //     set myParent to GetParentRef
    //     set loadCount to loadCount + 1
    //   End
    //   Begin OnHit:
    //     if myParent != 0 && myParent.IsOwner Fact == 1
    //       set hitChecked to 1
    //     endif
    //   End
    // Slot 1 = SCRV 1 (myParent), Slot 2 = SCRO (fact_id)
    let onload_body = [
        set_var(1, &[&[b' ', b'X'][..], cmd(0x1113, &[]).as_slice()].concat()),
        set_var(2, b" f\x02\0 1 +"),
    ]
    .concat();
    let hit_expr = [
        b" f\x01\0 0 != r\x01\0X".as_slice(),
        &cmd(0x1116, b"\x01\0r\x02\0"),
        b" 1 == &&",
    ]
    .concat();
    let onhit_body = if_stmt(&hit_expr, &set_var(3, b" 1"));
    let obj_scda = [
        cmd(29, &[]),
        block(event::ON_LOAD, &onload_body),
        block(event::ON_HIT, &onhit_body),
    ]
    .concat();
    let obj_vars = [("myParent", false), ("loadCount", false), ("hitChecked", false)];
    let obj_refs = [(true, 1u32), (false, l.fact_id)];

    let move_op = if l.fade_move { 0x124F } else { 0x109E };
    let drv_scda = [
        cmd(29, &[]),
        // Unused driver script; we invoke MoveTo/MoveToMarkerWithFade via opcodes using SCROs.
        block(event::GAME_MODE, &[]),
    ]
    .concat();
    let _ = (move_op, drv_scda);

    raw.extend(grup_top(
        b"FACT",
        &rec(
            b"FACT",
            l.fact_id,
            0,
            &sub(b"EDID", format!("{}Fact\0", l.prefix).as_bytes()),
            tes4,
        ),
        tes4,
    ));
    raw.extend(grup_top(
        b"SCPT",
        &[
            scpt_with_vars(
                l.scr_obj,
                &format!("{}ObjScript", l.prefix),
                &obj_vars,
                &obj_scda,
                &obj_refs,
                0,
                tes4,
            ),
            scpt_with_vars(l.scr_drv, &format!("{}DrvScript", l.prefix), &[], &[], &[], 0, tes4),
        ]
        .concat(),
        tes4,
    ));
    raw.extend(grup_top(
        b"ACTI",
        &[
            rec(
                b"ACTI",
                l.parent_base,
                0,
                &sub(b"EDID", format!("{}Obelisk\0", l.prefix).as_bytes()),
                tes4,
            ),
            rec(
                b"ACTI",
                l.drv_base,
                0,
                &[
                    sub(b"EDID", format!("{}Driver\0", l.prefix).as_bytes()),
                    sub(b"SCRI", &l.scr_drv.to_le_bytes()),
                ]
                .concat(),
                tes4,
            ),
        ]
        .concat(),
        tes4,
    ));
    raw.extend(grup_top(
        b"STAT",
        &rec(
            b"STAT",
            l.marker_base,
            0,
            &sub(b"EDID", format!("{}Marker\0", l.prefix).as_bytes()),
            tes4,
        ),
        tes4,
    ));
    raw.extend(grup_top(
        b"NPC_",
        &rec(
            b"NPC_",
            l.npc_base,
            0,
            &[
                sub(b"EDID", format!("{}Priest\0", l.prefix).as_bytes()),
                sub(b"FULL", format!("{} Display Name\0", l.prefix).as_bytes()),
                sub(b"SCRI", &l.scr_obj.to_le_bytes()),
            ]
            .concat(),
            tes4,
        ),
        tes4,
    ));
    raw.extend(grup_top(
        b"CELL",
        &[
            cell_block(
                l.hold_cell,
                &format!("{}Hold", l.prefix),
                &[placed_ref(
                    b"ACHR",
                    l.npc_ref,
                    Some(&format!("{}NpcRef", l.prefix)),
                    l.npc_base,
                    l.npc_flags,
                    l.npc_has_parent.then_some(l.parent_a),
                    tes4,
                )],
                tes4,
            ),
            cell_block(
                l.loaded_cell,
                &format!("{}Loaded1", l.prefix),
                &[
                    placed_ref(b"REFR", l.parent_a, Some(&format!("{}ParentA", l.prefix)), l.parent_base, 0x0400, None, tes4),
                    placed_ref(b"REFR", l.marker_loaded, Some(&format!("{}MkL1", l.prefix)), l.marker_base, 0x0400, None, tes4),
                    placed_ref(b"REFR", l.drv_ref, Some(&format!("{}DrvRef", l.prefix)), l.drv_base, 0x0400, None, tes4),
                ],
                tes4,
            ),
            cell_block(
                l.loaded_cell_2,
                &format!("{}Loaded2", l.prefix),
                &[
                    placed_ref(b"REFR", l.parent_b, Some(&format!("{}ParentB", l.prefix)), l.parent_base, 0x0400, None, tes4),
                    placed_ref(b"REFR", l.marker_loaded_2, Some(&format!("{}MkL2", l.prefix)), l.marker_base, 0x0400, None, tes4),
                ],
                tes4,
            ),
            cell_block(
                l.unloaded_cell,
                &format!("{}Unloaded", l.prefix),
                &[placed_ref(b"REFR", l.marker_unloaded, Some(&format!("{}MkU", l.prefix)), l.marker_base, 0x0400, None, tes4)],
                tes4,
            ),
        ]
        .concat(),
        tes4,
    ));

    let mut plugins = vec![Plugin::parse(&raw, "Origin.esm".into()).unwrap()];
    if l.drop_onload_override || l.override_parent_to_b {
        let mut patch = tes4_header_with_masters(tes4, 4, &["Origin.esm"]);
        if l.drop_onload_override {
            let no_onload = [cmd(29, &[]), block(event::ON_HIT, &onhit_body)].concat();
            patch.extend(grup_top(
                b"SCPT",
                &scpt_with_vars(l.scr_obj, "PatchObjScript", &obj_vars, &no_onload, &obj_refs, 0, tes4),
                tes4,
            ));
        }
        if l.override_parent_to_b {
            patch.extend(grup_top(
                b"CELL",
                &cell_block(
                    l.hold_cell,
                    &format!("{}Hold", l.prefix),
                    &[placed_ref(
                        b"ACHR",
                        l.npc_ref,
                        Some(&format!("{}NpcRef", l.prefix)),
                        l.npc_base,
                        l.npc_flags,
                        Some(l.parent_b),
                        tes4,
                    )],
                    tes4,
                ),
                tes4,
            ));
        }
        plugins.push(Plugin::parse(&patch, "Patch.esp".into()).unwrap());
    }
    build_from_plugins(tes4, plugins)
}

fn new_game<'a>(data: &'a GameData, forms: &'a FormStore, refs: &'a RefTable) -> Game<'a> {
    Game::new(
        data,
        World::new(forms, refs, SimConfig::default()),
        GameConfig {
            strict: true,
            ..Default::default()
        },
    )
}

fn ref_id(v: Value) -> Option<u32> {
    match v {
        Value::Ref(id) => Some(id),
        _ => None,
    }
}

fn call_move_to(g: &mut Game<'_>, target: FormId, marker: &str) {
    let res = g
        .run_console_line(&format!("MoveTo {marker}"), RunCtx { self_ref: Some(target), ..Default::default() })
        .unwrap();
    assert!(res.warnings.is_empty(), "MoveTo warnings: {:?}", res.warnings);
}

fn call_move_to_fade(g: &mut Game<'_>, target: FormId, marker: &str) {
    let res = g
        .run_console_line(
            &format!("MoveToMarkerWithFade {marker}"),
            RunCtx { self_ref: Some(target), ..Default::default() },
        )
        .unwrap();
    assert!(res.warnings.is_empty(), "MoveToMarkerWithFade warnings: {:?}", res.warnings);
}

fn call_enable(g: &mut Game<'_>, target: FormId) {
    let res = g
        .run_console_line("Enable", RunCtx { self_ref: Some(target), ..Default::default() })
        .unwrap();
    assert!(res.warnings.is_empty(), "Enable warnings: {:?}", res.warnings);
}

fn vm_errors(g: &Game<'_>) -> Vec<String> {
    g.events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::CallFailed { name, error, .. } => Some(format!("{name}: {error}")),
            _ => None,
        })
        .collect()
}

fn key_of(r: u32) -> InstKey {
    InstKey::Ref {
        reference: FormId(r),
    }
}

#[test]
fn moveto_unloaded_to_loaded_queues_onload_and_fixes_onhit() {
    let l = Layout::default();
    let (data, forms, refs) = build_scene(l);
    let mut g = new_game(&data, &forms, &refs);
    g.set_loaded([FormId(l.loaded_cell)].into_iter().collect());
    assert_eq!(g.var(key_of(l.npc_ref), 2).num(), 0.0);

    call_move_to(&mut g, FormId(l.npc_ref), "SynthMkL1");
    assert_eq!(g.cell_of(FormId(l.npc_ref)), Some(FormId(l.loaded_cell)));
    // Queued for next frame (not synchronous inside MoveTo).
    assert_eq!(g.var(key_of(l.npc_ref), 2).num(), 0.0);
    assert!(g.pending_onload.contains(&FormId(l.npc_ref)));

    g.tick();
    assert_eq!(g.var(key_of(l.npc_ref), 2).num(), 1.0);
    assert_eq!(ref_id(g.var(key_of(l.npc_ref), 1)), Some(l.parent_a));
    assert!(!g.pending_onload.contains(&FormId(l.npc_ref)));

    // Subsequent OnHit runs cleanly with bound myParent (zero empty-ref error).
    assert!(g.ref_event(FormId(l.npc_ref), event::ON_HIT, None, None));
    assert!(vm_errors(&g).is_empty(), "unexpected VM errors: {:?}", vm_errors(&g));
}

#[test]
fn moveto_onload_controls_2_to_7() {
    // Control 2 & 3: Renamed labels + remapped FormIDs.
    let l2 = Layout {
        hold_cell: 0x9110,
        loaded_cell: 0x9111,
        loaded_cell_2: 0x9112,
        unloaded_cell: 0x9113,
        fact_id: 0x9120,
        parent_base: 0x9121,
        parent_a: 0x9122,
        parent_b: 0x9123,
        marker_base: 0x9124,
        marker_loaded: 0x9125,
        marker_loaded_2: 0x9126,
        marker_unloaded: 0x9127,
        npc_base: 0x9130,
        npc_ref: 0x9131,
        scr_obj: 0x9140,
        scr_drv: 0x9141,
        drv_base: 0x9142,
        drv_ref: 0x9143,
        prefix: "RenamedAlt",
        ..Default::default()
    };
    let (data, forms, refs) = build_scene(l2);
    let mut g = new_game(&data, &forms, &refs);
    g.set_loaded([FormId(l2.loaded_cell), FormId(l2.loaded_cell_2)].into_iter().collect());
    call_move_to(&mut g, FormId(l2.npc_ref), "RenamedAltMkL1");
    g.tick();
    assert_eq!(g.var(key_of(l2.npc_ref), 2).num(), 1.0);
    assert_eq!(ref_id(g.var(key_of(l2.npc_ref), 1)), Some(l2.parent_a));
    assert!(g.ref_event(FormId(l2.npc_ref), event::ON_HIT, None, None));
    assert!(vm_errors(&g).is_empty());

    // Control 5: Same-cell and loaded->loaded MoveTo do NOT replay OnLoad.
    call_move_to(&mut g, FormId(l2.npc_ref), "RenamedAltMkL1");
    g.tick();
    call_move_to(&mut g, FormId(l2.npc_ref), "RenamedAltMkL2");
    g.tick();
    assert_eq!(g.var(key_of(l2.npc_ref), 2).num(), 1.0);

    // Control 6: Unloaded -> loaded -> unloaded -> loaded cycle fires once per load entry;
    // set_loaded running before next tick deduplicates pending_onload.
    call_move_to(&mut g, FormId(l2.npc_ref), "RenamedAltMkU");
    g.tick();
    assert_eq!(g.var(key_of(l2.npc_ref), 2).num(), 1.0);
    call_move_to(&mut g, FormId(l2.npc_ref), "RenamedAltMkL1");
    assert!(g.pending_onload.contains(&FormId(l2.npc_ref)));
    g.set_loaded([FormId(l2.loaded_cell), FormId(l2.unloaded_cell)].into_iter().collect());
    g.tick();
    // Only unloaded->loaded cycle increments once (not twice).
    assert_eq!(g.var(key_of(l2.npc_ref), 2).num(), 2.0);

    // Control 4a: Winning override removing OnLoad suppresses it cleanly.
    let l4a = Layout {
        drop_onload_override: true,
        ..Default::default()
    };
    let (data, forms, refs) = build_scene(l4a);
    let mut g = new_game(&data, &forms, &refs);
    g.set_loaded([FormId(l4a.loaded_cell)].into_iter().collect());
    call_move_to(&mut g, FormId(l4a.npc_ref), "SynthMkL1");
    assert!(!g.pending_onload.contains(&FormId(l4a.npc_ref)));
    g.tick();
    assert_eq!(g.var(key_of(l4a.npc_ref), 2).num(), 0.0);

    // Control 4b: Winning override changing XESP binds the overriding parent.
    let l4b = Layout {
        override_parent_to_b: true,
        ..Default::default()
    };
    let (data, forms, refs) = build_scene(l4b);
    let mut g = new_game(&data, &forms, &refs);
    g.set_loaded([FormId(l4b.loaded_cell), FormId(l4b.loaded_cell_2)].into_iter().collect());
    call_move_to(&mut g, FormId(l4b.npc_ref), "SynthMkL1");
    g.tick();
    assert_eq!(ref_id(g.var(key_of(l4b.npc_ref), 1)), Some(l4b.parent_b));
    assert_eq!(g.var(key_of(l4b.npc_ref), 2).num(), 1.0);

    // Control 5b: Destination unloaded -> 0 queued; fires once on set_loaded.
    let l5 = Layout::default();
    let (data, forms, refs) = build_scene(l5);
    let mut g = new_game(&data, &forms, &refs);
    g.set_loaded([FormId(l5.loaded_cell)].into_iter().collect());
    call_move_to(&mut g, FormId(l5.npc_ref), "SynthMkU");
    assert!(!g.pending_onload.contains(&FormId(l5.npc_ref)));
    g.tick();
    assert_eq!(g.var(key_of(l5.npc_ref), 2).num(), 0.0);
    g.set_loaded([FormId(l5.loaded_cell), FormId(l5.unloaded_cell)].into_iter().collect());
    assert_eq!(g.var(key_of(l5.npc_ref), 2).num(), 1.0);

    // Control 5c: Disabled ref (no enable parent) -> 0 queued on MoveTo; fires on Enable.
    let l5d = Layout {
        npc_flags: 0x0C00, // persistent + initially disabled
        npc_has_parent: false,
        ..Default::default()
    };
    let (data, forms, refs) = build_scene(l5d);
    let mut g = new_game(&data, &forms, &refs);
    g.set_loaded([FormId(l5d.loaded_cell)].into_iter().collect());
    assert!(!g.present(FormId(l5d.npc_ref)));
    call_move_to(&mut g, FormId(l5d.npc_ref), "SynthMkL1");
    assert!(!g.pending_onload.contains(&FormId(l5d.npc_ref)));
    g.tick();
    assert_eq!(g.var(key_of(l5d.npc_ref), 2).num(), 0.0);
    call_enable(&mut g, FormId(l5d.npc_ref));
    g.tick();
    assert_eq!(g.var(key_of(l5d.npc_ref), 2).num(), 1.0);

    // Control 5d: Deleted ref and PLAYER_REF -> 0 queued.
    let (data, forms, refs) = build_scene(l5);
    let mut g = new_game(&data, &forms, &refs);
    g.set_loaded([FormId(l5.loaded_cell)].into_iter().collect());
    g.world.set_deleted(FormId(l5.npc_ref), true).unwrap();
    call_move_to(&mut g, FormId(l5.npc_ref), "SynthMkL1");
    assert!(!g.pending_onload.contains(&FormId(l5.npc_ref)));
    call_move_to(&mut g, FormId::PLAYER_REF, "SynthMkL1");
    assert!(!g.pending_onload.contains(&FormId::PLAYER_REF));

    // Control 5e: Non-TES4 (FNV) isolation -> 0 queued.
    let l_fnv = Layout {
        tes4: false,
        ..Default::default()
    };
    let (data, forms, refs) = build_scene(l_fnv);
    let mut g = new_game(&data, &forms, &refs);
    g.set_loaded([FormId(l_fnv.loaded_cell)].into_iter().collect());
    call_move_to(&mut g, FormId(l_fnv.npc_ref), "SynthMkL1");
    assert!(!g.pending_onload.contains(&FormId(l_fnv.npc_ref)));
    g.tick();
    assert_eq!(g.var(key_of(l_fnv.npc_ref), 2).num(), 0.0);

    // Control 6b: MoveToMarkerWithFade (0x124F) into already-loaded cell queues OnLoad once.
    let l6 = Layout {
        fade_move: true,
        ..Default::default()
    };
    let (data, forms, refs) = build_scene(l6);
    let mut g = new_game(&data, &forms, &refs);
    g.set_loaded([FormId(l6.loaded_cell)].into_iter().collect());
    call_move_to_fade(&mut g, FormId(l6.npc_ref), "SynthMkL1");
    for _ in 0..130 {
        g.tick();
    }
    assert_eq!(g.cell_of(FormId(l6.npc_ref)), Some(FormId(l6.loaded_cell)));
    assert_eq!(g.var(key_of(l6.npc_ref), 2).num(), 1.0);
    assert_eq!(ref_id(g.var(key_of(l6.npc_ref), 1)), Some(l6.parent_a));

    // Control 7: Cold SaveLoad while pending_onload holds r -> fires once; second restore zero replay.
    let l7 = Layout::default();
    let (data, forms, refs) = build_scene(l7);
    let mut g = new_game(&data, &forms, &refs);
    g.set_loaded([FormId(l7.loaded_cell)].into_iter().collect());
    call_move_to(&mut g, FormId(l7.npc_ref), "SynthMkL1");
    assert!(g.pending_onload.contains(&FormId(l7.npc_ref)));
    let snap1 = g.snapshot();
    drop(g);

    let mut g2 = Game::restore(
        &data,
        World::restore(&forms, &refs, &snap1.sim).unwrap(),
        GameConfig { strict: true, ..Default::default() },
        &snap1,
    )
    .unwrap();
    assert!(g2.pending_onload.contains(&FormId(l7.npc_ref)));
    assert_eq!(g2.cell_of(FormId(l7.npc_ref)), Some(FormId(l7.loaded_cell)));
    assert_eq!(g2.var(key_of(l7.npc_ref), 2).num(), 0.0);
    g2.tick();
    assert_eq!(g2.var(key_of(l7.npc_ref), 2).num(), 1.0);
    let snap2 = g2.snapshot();
    drop(g2);

    let mut g3 = Game::restore(
        &data,
        World::restore(&forms, &refs, &snap2.sim).unwrap(),
        GameConfig { strict: true, ..Default::default() },
        &snap2,
    )
    .unwrap();
    g3.tick();
    assert_eq!(g3.var(key_of(l7.npc_ref), 2).num(), 1.0);
}
