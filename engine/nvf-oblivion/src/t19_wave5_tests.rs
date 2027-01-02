//! Synthetic Wave 5 Ticket T19 regression tests and negative controls covering:
//! - Cluster 19A: `rev2::Objective::resolve` distinguishing distant already-passed
//!   non-door `ACTI` traps from separating/nearby `ACTI` gates, hinged `DOOR`
//!   refusals, and absent/unknown FormIDs.
//! - Cluster 19B-1: `rev2::MovementSupervisor::plan_live` resolving wraparound
//!   interior stairwell load doors via authored enabled `PGRD` reachability and
//!   winning reciprocal `XTEL` records, with 2-plugin override, disabled-link,
//!   empty-PGRD, hinged-door, and non-TES4 sibling isolation controls.
//! - Cluster 19B-2: `rev2::MovementSupervisor::destination` resolving nearby
//!   interior non-door interaction references resting on raised tables, hollow
//!   well rims, or beam-edge-grazed surfaces while rejecting floating
//!   unsupported refs, unreachable pillars (`dz > 96u`), overhead ceiling slabs,
//!   and occluded targets.
//! - Cluster 19B-3: `rev2::MovementSupervisor::destination` resolving wide-footprint
//!   or tall exterior non-door monuments/shrines (including under open-air canopies)
//!   via first-hit surface verification (`<= 128u`) while rejecting upper-storey
//!   colliders, missing-collider floating refs, enclosed/occluded monuments,
//!   low ceilings (`< 128u`), and intervening floor slabs.

use crate::pilot::{
    rev2::{near_side, Boundary, Decision, Objective, Reason},
    MovementSupervisor, PilotNavigationPolicy,
};
use fnv_nav::{PathGrids, Place, Space};
use fnv_sim::FormId;
use fnv_world::pathgrid::{PathGrid, PathGridPoint, PathGridRefLink};
use nvf_play::{
    phys::{
        cells::{PhysCell, Space as Loaded},
        PhysState,
    },
    script::ScriptState,
    sim::SimState,
};

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn cstr(s: &str) -> Vec<u8> {
    let mut out = s.as_bytes().to_vec();
    out.push(0);
    out
}

fn pose(pos: [f32; 3]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24);
    for v in pos {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[0u8; 12]);
    out
}

fn rec(tes4: bool, sig: &[u8; 4], flags: u32, id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + body.len());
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

fn grup(tes4: bool, label: [u8; 4], ty: u32, body: &[u8]) -> Vec<u8> {
    let hdr = if tes4 { 20 } else { 24 };
    let mut out = Vec::with_capacity(hdr + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((body.len() + hdr) as u32).to_le_bytes());
    out.extend_from_slice(&label);
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    if !tes4 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(body);
    out
}

fn header(tes4: bool, masters: &[&str]) -> Vec<u8> {
    let mut hedr = Vec::new();
    hedr.extend_from_slice(&(if tes4 { 1.0f32 } else { 1.34f32 }).to_le_bytes());
    hedr.extend_from_slice(&1u32.to_le_bytes());
    hedr.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    let mut body = sub(b"HEDR", &hedr);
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

fn refr(
    tes4: bool,
    id: u32,
    base: u32,
    pos: [f32; 3],
    xtel: Option<(u32, [f32; 3])>,
) -> Vec<u8> {
    let mut body = sub(b"NAME", &base.to_le_bytes());
    if let Some((peer, at)) = xtel {
        body.extend(sub(
            b"XTEL",
            &[peer.to_le_bytes().to_vec(), pose(at)].concat(),
        ));
    }
    body.extend(sub(b"DATA", &pose(pos)));
    rec(tes4, b"REFR", 0x0000_0400, id, &body)
}

fn achr(tes4: bool, id: u32, edid: &str, base: u32, pos: [f32; 3]) -> Vec<u8> {
    let body = [
        sub(b"EDID", &cstr(edid)),
        sub(b"NAME", &base.to_le_bytes()),
        sub(b"DATA", &pose(pos)),
    ]
    .concat();
    rec(tes4, b"ACHR", 0x0000_0400, id, &body)
}

fn temp_log(tag: &str) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("nvf-t19-{tag}-{}-{n}.jsonl", std::process::id()))
}

fn assisted_rev2() -> MovementSupervisor {
    let mut sup = MovementSupervisor::new(
        Some(PilotNavigationPolicy::Assisted),
        Default::default(),
        Some(temp_log("rev2")),
    );
    sup.enable_rev2(true);
    sup
}

fn interior_phys(cell: u32, floor_center: [f32; 2], player_feet: [f32; 3]) -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
        Default::default(),
    ));
    phys.reset(Loaded::Interior(cell));
    phys.cells.insert(PhysCell::Interior(cell), Default::default());
    phys.world.add_static_box(
        cell + 900,
        [floor_center[0], floor_center[1], -10.],
        [900., 900., 10.],
    );
    let mut ch = phys.world.add_character(0, Default::default(), player_feet);
    ch.grounded = true;
    phys.player = Some(ch);
    phys.world.update_queries();
    phys
}

fn exterior_phys(worldspace: u32, player_feet: [f32; 3]) -> PhysState {
    let mut phys = PhysState::default();
    phys.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(
        Default::default(),
    ));
    phys.reset(Loaded::Exterior);
    phys.worldspace = worldspace;
    phys.cells
        .insert(PhysCell::Exterior(0, 0), Default::default());
    phys.world
        .add_static_box(worldspace + 900, [1600., 1600., -10.], [900., 900., 10.]);
    let mut ch = phys.world.add_character(0, Default::default(), player_feet);
    ch.grounded = true;
    phys.player = Some(ch);
    phys.world.update_queries();
    phys
}

#[test]
fn t19_objective_distant_refused_acti_trap_vs_separating_gate_and_hinged_door() {
    for (base, trap_label) in [
        (0x0009_5200u32, "LamePiege"),
        (0x000A_6200u32, "Klingenfalle"),
    ] {
        let cell = base + 1;
        let acti_base = base + 2;
        let door_base = base + 3;
        let misc_base = base + 4;
        let far_trap = base + 10;
        let mid_gate = base + 11;
        let near_trap = base + 12;
        let hinge_door = base + 13;
        let goal_ref = base + 14;

        let build_plugin = |tes4: bool| {
            let mut bytes = header(tes4, &[]);
            bytes.extend(grup(
                tes4,
                *b"ACTI",
                0,
                &rec(
                    tes4,
                    b"ACTI",
                    0,
                    acti_base,
                    &[sub(b"EDID", &cstr(trap_label)), sub(b"FULL", &cstr(trap_label))].concat(),
                ),
            ));
            bytes.extend(grup(
                tes4,
                *b"DOOR",
                0,
                &rec(
                    tes4,
                    b"DOOR",
                    0,
                    door_base,
                    &[sub(b"EDID", &cstr("SynHinge")), sub(b"FULL", &cstr("SynHinge"))].concat(),
                ),
            ));
            bytes.extend(grup(
                tes4,
                *b"MISC",
                0,
                &rec(
                    tes4,
                    b"MISC",
                    0,
                    misc_base,
                    &[sub(b"EDID", &cstr("SynRelic")), sub(b"FULL", &cstr("SynRelic"))].concat(),
                ),
            ));
            bytes.extend(grup(
                tes4,
                *b"NPC_",
                0,
                &rec(
                    tes4,
                    b"NPC_",
                    0,
                    FormId::PLAYER_BASE.0,
                    &sub(b"EDID", &cstr("SynHero")),
                ),
            ));

            let refs = [
                achr(
                    tes4,
                    FormId::PLAYER_REF.0,
                    "SynPlayer",
                    FormId::PLAYER_BASE.0,
                    [1200., 200., 1.],
                ),
                // Distant already-passed ACTI trap 1000u behind player.
                refr(tes4, far_trap, acti_base, [200., 200., 1.], None),
                // Separating ACTI gate directly between player [1200, 200] and goal [2400, 200].
                refr(tes4, mid_gate, acti_base, [1800., 200., 1.], None),
                // Nearby ACTI barrier within < 160u of player.
                refr(tes4, near_trap, acti_base, [1260., 280., 1.], None),
                // Distant non-teleport hinged DOOR (always blocks rev2 in active space).
                refr(tes4, hinge_door, door_base, [200., 600., 1.], None),
                // Target reference in the far room.
                refr(tes4, goal_ref, misc_base, [2400., 200., 1.], None),
            ]
            .concat();

            let cells = [
                rec(tes4, b"CELL", 0, cell, &sub(b"DATA", &[1])),
                grup(
                    tes4,
                    cell.to_le_bytes(),
                    6,
                    &grup(tes4, cell.to_le_bytes(), 8, &refs),
                ),
            ]
            .concat();
            bytes.extend(grup(tes4, *b"CELL", 0, &cells));
            fnv_esm::Plugin::parse(&bytes, "T19Trap.esm".into()).unwrap()
        };

        let files = [build_plugin(true)];
        let mut sc = ScriptState::over_plugins(&files);
        let game = &mut sc.rt.as_mut().unwrap().game;
        game.set_loaded([FormId(cell)].into_iter().collect());
        let here = Place {
            space: Space::Interior(cell),
            pos: [1200., 200., 1.],
        };
        let goal = Place {
            space: Space::Interior(cell),
            pos: [2400., 200., 1.],
        };
        game.set_actor_place(FormId::PLAYER_REF, Some(FormId(cell)), here.pos, 0.)
            .unwrap();
        let phys = PhysState::default();

        let resolve_with = |refused: &[(u32, String)]| {
            let obj = Objective {
                here,
                goal,
                target: Some(FormId(goal_ref)),
                trigger: None,
                grid: None,
                graph: None,
                follower: None,
                queued: None,
                refused,
            };
            obj.resolve(game, &phys, &Default::default())
        };

        // Positive control: distant already-passed ACTI trap does not poison rev2.
        let refused_far = [(far_trap, String::from("physical barrier remains closed"))];
        let boundary = resolve_with(&refused_far)
            .expect("distant non-separating ACTI trap must not block rev2");
        assert_eq!(boundary.target, Some(FormId(goal_ref)));

        // Negative control 1: separating ACTI gate on the direct line fails closed.
        let refused_mid = [(mid_gate, String::from("physical barrier remains closed"))];
        assert_eq!(
            resolve_with(&refused_mid).unwrap_err(),
            "unresolved door refusal"
        );

        // Negative control 2: nearby (< 160u) ACTI barrier fails closed.
        let refused_near = [(near_trap, String::from("physical barrier remains closed"))];
        assert_eq!(
            resolve_with(&refused_near).unwrap_err(),
            "unresolved door refusal"
        );

        // Negative control 3: refused non-teleport DOOR always fails closed, even distant.
        let refused_hinge = [(hinge_door, String::from("locked hinge"))];
        assert_eq!(
            resolve_with(&refused_hinge).unwrap_err(),
            "unresolved door refusal"
        );

        // Negative control 4: refused target itself fails closed.
        let refused_target = [(goal_ref, String::from("refused"))];
        assert_eq!(
            resolve_with(&refused_target).unwrap_err(),
            "unresolved door refusal"
        );

        // Negative control 5: unknown/absent FormId fails closed.
        let refused_missing = [(base + 999, String::from("missing"))];
        assert_eq!(
            resolve_with(&refused_missing).unwrap_err(),
            "unresolved door refusal"
        );

        // Sibling game isolation: Fallout plugin header always fails closed.
        let fnv_files = [build_plugin(false)];
        let mut fnv_sc = ScriptState::over_plugins(&fnv_files);
        let fnv_game = &mut fnv_sc.rt.as_mut().unwrap().game;
        let obj_fnv = Objective {
            here,
            goal,
            target: Some(FormId(goal_ref)),
            trigger: None,
            grid: None,
            graph: None,
            follower: None,
            queued: None,
            refused: &[],
        };
        assert_eq!(
            obj_fnv
                .resolve(fnv_game, &phys, &Default::default())
                .unwrap_err(),
            "unresolved door refusal"
        );
    }
}

#[test]
fn t19_interior_wraparound_stairwell_load_door_pgrd_reachability_and_override_controls() {
    for (base, door_label) in [
        (0x0009_5300u32, "PorteEscalier"),
        (0x000A_6300u32, "Treppentuer"),
    ] {
        let cell_a = base + 1;
        let cell_b = base + 2;
        let door_base = base + 3;
        let door_a = base + 10;
        let door_b = base + 11;
        let gate_link = base + 50;
        let space_a = Space::Interior(cell_a);
        let here_pos = [400., -60., 1.];
        let door_pos = [400., 180., 95.];
        let foyer_landing = [400., 230., 1.];

        // Confirm the geometry truly exercises wraparound far-side approach (`near_side == false`).
        assert!(!near_side(here_pos, door_pos, foyer_landing));

        let build_base_plugin = |tes4: bool, has_xtel: bool| {
            let mut bytes = header(tes4, &[]);
            bytes.extend(grup(
                tes4,
                *b"DOOR",
                0,
                &rec(
                    tes4,
                    b"DOOR",
                    0,
                    door_base,
                    &[sub(b"EDID", &cstr(door_label)), sub(b"FULL", &cstr(door_label))].concat(),
                ),
            ));
            bytes.extend(grup(
                tes4,
                *b"NPC_",
                0,
                &rec(
                    tes4,
                    b"NPC_",
                    0,
                    FormId::PLAYER_BASE.0,
                    &sub(b"EDID", &cstr("SynHero")),
                ),
            ));
            let refs_a = [
                achr(
                    tes4,
                    FormId::PLAYER_REF.0,
                    "SynPlayer",
                    FormId::PLAYER_BASE.0,
                    here_pos,
                ),
                refr(
                    tes4,
                    door_a,
                    door_base,
                    door_pos,
                    has_xtel.then_some((door_b, [120., 120., 1.])),
                ),
            ]
            .concat();
            let refs_b = refr(
                tes4,
                door_b,
                door_base,
                [100., 100., 95.],
                has_xtel.then_some((door_a, foyer_landing)),
            );
            let cells = [
                rec(tes4, b"CELL", 0, cell_a, &sub(b"DATA", &[1])),
                grup(
                    tes4,
                    cell_a.to_le_bytes(),
                    6,
                    &grup(tes4, cell_a.to_le_bytes(), 8, &refs_a),
                ),
                rec(tes4, b"CELL", 0, cell_b, &sub(b"DATA", &[1])),
                grup(
                    tes4,
                    cell_b.to_le_bytes(),
                    6,
                    &grup(tes4, cell_b.to_le_bytes(), 8, &refs_b),
                ),
            ]
            .concat();
            bytes.extend(grup(tes4, *b"CELL", 0, &cells));
            fnv_esm::Plugin::parse(&bytes, "T19StairBase.esm".into()).unwrap()
        };

        let build_override_strip_reciprocal = || {
            let mut bytes = header(true, &["T19StairBase.esm"]);
            // Winning override removes reciprocal XTEL from peer door_b without recompiling.
            let refs_b = refr(true, door_b, door_base, [100., 100., 95.], None);
            let cells = [
                rec(true, b"CELL", 0, cell_b, &sub(b"DATA", &[1])),
                grup(
                    true,
                    cell_b.to_le_bytes(),
                    6,
                    &grup(true, cell_b.to_le_bytes(), 8, &refs_b),
                ),
            ]
            .concat();
            bytes.extend(grup(true, *b"CELL", 0, &cells));
            fnv_esm::Plugin::parse(&bytes, "T19StairOverride.esp".into()).unwrap()
        };

        let make_stair_grid = |connected: bool| {
            let pts = [
                here_pos,
                [650., 60., 1.],
                [650., 230., 1.],
                foyer_landing,
            ]
            .into_iter()
            .map(|pos| PathGridPoint {
                pos,
                connection_count: 1,
                auto_generated: false,
                enabled: true,
            })
            .collect();
            let adjacency = if connected {
                vec![vec![1], vec![0, 2], vec![1, 3], vec![2]]
            } else {
                vec![vec![], vec![], vec![], vec![]]
            };
            PathGrids::assemble(
                std::collections::BTreeMap::from([(
                    cell_a,
                    PathGrid {
                        cell: cell_a,
                        form_id: cell_a + 100,
                        points: pts,
                        adjacency,
                        inter_cell: vec![],
                        ref_links: vec![PathGridRefLink {
                            reference: gate_link,
                            points: vec![1],
                        }],
                    },
                )]),
                |_| Some(space_a),
            )
        };

        let make_phys = || {
            let mut phys = interior_phys(cell_a, [400., 100.], here_pos);
            // Door collider at y = 180 and solid stairwell back-wall at y = 155 (-Y side),
            // leaving only the +Y foyer landing unobstructed.
            phys.world
                .add_static_box(door_a, [400., 180., 64.], [40., 6., 64.]);
            phys.world
                .add_static_box(base + 80, [400., 155., 64.], [160., 8., 80.]);
            phys.world.update_queries();
            phys
        };

        let run_live = |plugins: Vec<fnv_esm::Plugin>, grid: &PathGrids| {
            let files: &'static [fnv_esm::Plugin] = Box::leak(plugins.into_boxed_slice());
            let mut script = ScriptState::over_plugins(files);
            let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(files).unwrap()));
            let schema = Box::leak(Box::new(
                fnv_esm::Schema::load_dir(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../schemas/oblivion"
                ))
                .unwrap(),
            ));
            let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
            let mut sim = {
                let g = &mut script.rt.as_mut().unwrap().game;
                g.set_loaded([FormId(cell_a), FormId(cell_b)].into_iter().collect());
                g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(cell_a));
                let (forms, placed) = (g.world.forms, g.world.placed);
                let world = std::mem::replace(
                    &mut g.world,
                    fnv_sim::World::new(forms, placed, Default::default()),
                );
                SimState {
                    forms,
                    refs: placed,
                    world,
                }
            };
            let mut phys = make_phys();
            let here = Place {
                space: space_a,
                pos: here_pos,
            };
            let obj = Objective {
                here,
                goal: Place {
                    space: space_a,
                    pos: door_pos,
                },
                target: Some(FormId(door_a)),
                trigger: None,
                grid: Some(grid),
                graph: None,
                follower: None,
                queued: None,
                refused: &[],
            };
            let mut sup = assisted_rev2();
            sup.rev2_frame(0.1, 0.1, true);
            sup.plan_live(
                0,
                0,
                Reason::Hard,
                "wraparound_stair_door",
                &obj,
                script.rt.as_mut().unwrap(),
                &mut sim,
                index,
                &mut phys,
            )
            .expect("plan_live should return a decision")
        };

        // 1. Positive control: authored PGRD staircase proves foyer reachability -> places on +Y foyer.
        let mut connected_grid = make_stair_grid(true);
        let ok = run_live(vec![build_base_plugin(true, true)], &connected_grid);
        let Decision::Place(p) = ok else {
            panic!("base={base:#x}: expected foyer placement, got {ok:?}");
        };
        assert!(p.at.pos[1] > door_pos[1], "must land on +Y foyer: {:?}", p.at.pos);
        assert!(p.at.pos[2] < 5., "must land on floor: {:?}", p.at.pos);
        assert!(near_side(foyer_landing, door_pos, p.at.pos));

        // 2. Disabled ref-linked PGRD node control: sealing the staircase refuses immediately.
        connected_grid.set_linked_points_enabled(gate_link, false);
        assert!(matches!(
            run_live(vec![build_base_plugin(true, true)], &connected_grid),
            Decision::Refuse(_)
        ));
        connected_grid.set_linked_points_enabled(gate_link, true);

        // 3. Winning plugin override control: removing peer reciprocal XTEL refuses.
        assert!(matches!(
            run_live(
                vec![
                    build_base_plugin(true, true),
                    build_override_strip_reciprocal(),
                ],
                &connected_grid,
            ),
            Decision::Refuse(_)
        ));

        // 4. Negative control: empty/disconnected PGRD refuses far-side interior load door.
        let empty_grid = PathGrids::default();
        assert!(matches!(
            run_live(vec![build_base_plugin(true, true)], &empty_grid),
            Decision::Refuse(_)
        ));
        let disconnected_grid = make_stair_grid(false);
        assert!(matches!(
            run_live(vec![build_base_plugin(true, true)], &disconnected_grid),
            Decision::Refuse(_)
        ));

        // 5. Negative control: non-load hinged door without XTEL refuses.
        assert!(matches!(
            run_live(vec![build_base_plugin(true, false)], &connected_grid),
            Decision::Refuse(_)
        ));

        // 6. Sibling game isolation: Fallout header leaves plan_live as no-op Walk.
        let fnv_files: &'static [fnv_esm::Plugin] =
            Box::leak(vec![build_base_plugin(false, true)].into_boxed_slice());
        let mut fnv_script = ScriptState::over_plugins(fnv_files);
        let mut fnv_sim = {
            let g = &mut fnv_script.rt.as_mut().unwrap().game;
            let (forms, placed) = (g.world.forms, g.world.placed);
            let world = std::mem::replace(
                &mut g.world,
                fnv_sim::World::new(forms, placed, Default::default()),
            );
            SimState {
                forms,
                refs: placed,
                world,
            }
        };
        let tes4_schema_files: &'static [fnv_esm::Plugin] =
            Box::leak(vec![build_base_plugin(true, true)].into_boxed_slice());
        let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(tes4_schema_files).unwrap()));
        let schema = Box::leak(Box::new(
            fnv_esm::Schema::load_dir(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../schemas/oblivion"
            ))
            .unwrap(),
        ));
        let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
        let mut fnv_phys = make_phys();
        let mut fnv_sup = assisted_rev2();
        fnv_sup.rev2_frame(0.1, 0.1, true);
        let fnv_obj = Objective {
            here: Place {
                space: space_a,
                pos: here_pos,
            },
            goal: Place {
                space: space_a,
                pos: door_pos,
            },
            target: Some(FormId(door_a)),
            trigger: None,
            grid: Some(&connected_grid),
            graph: None,
            follower: None,
            queued: None,
            refused: &[],
        };
        let sibling = fnv_sup
            .plan_live(
                0,
                0,
                Reason::Hard,
                "fnv_sibling",
                &fnv_obj,
                fnv_script.rt.as_mut().unwrap(),
                &mut fnv_sim,
                index,
                &mut fnv_phys,
            )
            .expect("non-TES4 sibling must not error");
        assert!(matches!(sibling, Decision::Walk));
    }
}

#[test]
fn t19_interior_raised_ref_on_table_or_well_and_beam_sight_controls() {
    for base in [0x0009_5400u32, 0x000A_6400u32] {
        let cell = base + 1;
        let space = Space::Interior(cell);
        let here = Place {
            space,
            pos: [1420., 1600., 1.],
        };
        let grid = PathGrids::default();
        let triggers = Default::default();

        let probe = |phys: &mut PhysState, target_id: u32, pos: [f32; 3]| {
            let mut sup = assisted_rev2();
            sup.rev2_frame(0.1, 0.1, true);
            let goal = Boundary {
                at: Place { space, pos },
                target: Some(FormId(target_id)),
                door: false,
                trigger: false,
                route_length: 0.,
                tail: None,
            };
            phys.world.update_queries();
            sup.destination(
                0,
                0,
                Reason::Hard,
                "raised_interior_ref",
                here,
                goal,
                phys,
                Some(&grid),
                &triggers,
            )
        };

        // 1. Positive control A: item resting on a table (no static collider on item itself).
        let mut table_phys = interior_phys(cell, [1600., 1600.], here.pos);
        table_phys
            .world
            .add_static_box(base + 2, [1600., 1600., 28.], [36., 36., 28.]);
        let table_item = base + 10;
        let ok_table = probe(&mut table_phys, table_item, [1600., 1600., 58.]);
        let Decision::Place(p) = ok_table else {
            panic!("base={base:#x}: expected table floor placement, got {ok_table:?}");
        };
        assert!(p.at.pos[2] < 5., "{:?}", p.at.pos);

        // 2. Positive control B: wide interior stone well whose inner rings (<= 96) fail
        // safe::stand and whose outer floor ring (140) sits 53u below pivot.
        let mut well_phys = interior_phys(cell, [1600., 1600.], here.pos);
        let well_id = base + 11;
        well_phys
            .world
            .add_static_box(well_id, [1600., 1600., 26.], [106., 106., 26.]);
        let ok_well = probe(&mut well_phys, well_id, [1600., 1600., 54.]);
        let Decision::Place(p) = ok_well else {
            panic!("base={base:#x}: expected well floor placement, got {ok_well:?}");
        };
        assert!(p.at.pos[2] < 5., "{:?}", p.at.pos);

        // 3. Positive control C: raised ref whose exact pivot is grazed by a collar/beam
        // rim while its upper surface is unobstructed to visible_interaction_surface.
        let mut beam_phys = interior_phys(cell, [1600., 1600.], here.pos);
        let beam_id = base + 12;
        beam_phys
            .world
            .add_static_box(base + 3, [1600., 1600., 26.], [24., 24., 26.]);
        beam_phys
            .world
            .add_static_box(base + 4, [1600., 1600., 56.], [20., 20., 4.]);
        beam_phys
            .world
            .add_static_box(beam_id, [1600., 1600., 68.], [8., 8., 8.]);
        let ok_beam = probe(&mut beam_phys, beam_id, [1600., 1600., 56.]);
        assert!(
            matches!(ok_beam, Decision::Place(_)),
            "base={base:#x}: expected exposed upper surface placement, got {ok_beam:?}"
        );
        // Burying the exposed upper surface fails closed.
        beam_phys
            .world
            .add_static_box(base + 5, [1600., 1600., 70.], [22., 22., 12.]);
        assert!(matches!(
            probe(&mut beam_phys, beam_id, [1600., 1600., 56.]),
            Decision::Refuse(_)
        ));

        // 4. Negative control: floating unsupported reference (no table, no target collider).
        let mut floating_phys = interior_phys(cell, [1600., 1600.], here.pos);
        assert!(matches!(
            probe(&mut floating_phys, base + 13, [1600., 1600., 64.]),
            Decision::Refuse(_)
        ));

        // 5. Negative control: high unreachable pillar (dz = 363u > 96u) refuses even with support.
        let mut pillar_phys = interior_phys(cell, [1600., 1600.], here.pos);
        pillar_phys
            .world
            .add_static_box(base + 6, [1600., 1600., 180.], [32., 32., 180.]);
        assert!(matches!(
            probe(&mut pillar_phys, base + 14, [1600., 1600., 364.]),
            Decision::Refuse(_)
        ));

        // 6. Negative control: overhead slab separating player floor from raised target refuses.
        let mut slab_phys = interior_phys(cell, [1600., 1600.], here.pos);
        slab_phys
            .world
            .add_static_box(base + 7, [1600., 1600., 28.], [36., 36., 28.]);
        slab_phys
            .world
            .add_static_box(base + 8, [1500., 1600., 45.], [240., 240., 4.]);
        assert!(matches!(
            probe(&mut slab_phys, base + 15, [1600., 1600., 58.]),
            Decision::Refuse(_)
        ));
    }
}

#[test]
fn t19_wide_footprint_and_tall_exterior_monument_approach_and_controls() {
    for base in [0x0009_5500u32, 0x000A_6500u32] {
        let worldspace = 7u32;
        let space = Space::World(worldspace);
        let here = Place {
            space,
            pos: [1050., 1600., 1.],
        };
        let triggers = Default::default();

        let probe = |phys: &mut PhysState, target_id: u32, pos: [f32; 3]| {
            let mut sup = assisted_rev2();
            sup.rev2_frame(0.1, 0.1, true);
            let goal = Boundary {
                at: Place { space, pos },
                target: Some(FormId(target_id)),
                door: false,
                trigger: false,
                route_length: 0.,
                tail: None,
            };
            phys.world.update_queries();
            sup.destination(
                0,
                0,
                Reason::Hard,
                "wide_exterior_monument",
                here,
                goal,
                phys,
                None,
                &triggers,
            )
        };

        // 1. Positive control A: wide-footprint altar (155u half-extent filling all r <= 140
        // inner rings) sitting under an open-air domed canopy at z = 202..218.
        let mut altar_phys = exterior_phys(worldspace, here.pos);
        let altar_id = base + 10;
        altar_phys
            .world
            .add_static_box(altar_id, [1600., 1600., 50.], [155., 155., 50.]);
        altar_phys
            .world
            .add_static_box(base + 11, [1600., 1600., 210.], [320., 320., 8.]);
        let ok_altar = probe(&mut altar_phys, altar_id, [1600., 1600., 76.]);
        let Decision::Place(p) = ok_altar else {
            panic!("base={base:#x}: expected wide altar canopy placement, got {ok_altar:?}");
        };
        assert!(p.at.pos[2] < 5., "{:?}", p.at.pos);
        let r = (p.at.pos[0] - 1600.).hypot(p.at.pos[1] - 1600.);
        assert!(r >= 160., "must clear altar footprint: r={r}");
        assert!(p.face[2] <= 176., "face must aim at reachable surface: {:?}", p.face);

        // 2. Positive control B: tall wide monument (pivot +422u above ground, 210u base radius).
        let mut shrine_phys = exterior_phys(worldspace, here.pos);
        let shrine_id = base + 20;
        shrine_phys
            .world
            .add_static_box(shrine_id, [1600., 1600., 240.], [210., 210., 240.]);
        let ok_shrine = probe(&mut shrine_phys, shrine_id, [1600., 1600., 422.]);
        let Decision::Place(p) = ok_shrine else {
            panic!("base={base:#x}: expected tall monument placement, got {ok_shrine:?}");
        };
        assert!(p.at.pos[2] < 5., "{:?}", p.at.pos);
        assert!(
            p.face[2] < 180.,
            "face must aim at lower reachable pedestal, not sky pivot: {:?}",
            p.face
        );

        // 3. Negative control 1: floating exterior reference at z = 210 with NO collider refuses.
        let mut nocoll_phys = exterior_phys(worldspace, here.pos);
        assert!(matches!(
            probe(&mut nocoll_phys, base + 30, [1600., 1600., 210.]),
            Decision::Refuse(_)
        ));

        // 4. Negative control 2: upper-storey collider floating strictly at z = 190..250 refuses.
        let mut upper_phys = exterior_phys(worldspace, here.pos);
        let upper_id = base + 31;
        upper_phys
            .world
            .add_static_box(upper_id, [1600., 1600., 220.], [155., 155., 30.]);
        assert!(matches!(
            probe(&mut upper_phys, upper_id, [1600., 1600., 220.]),
            Decision::Refuse(_)
        ));

        // 5. Negative control 3: wide altar completely enclosed behind an outer wall refuses.
        let mut walled_phys = exterior_phys(worldspace, here.pos);
        let walled_id = base + 32;
        walled_phys
            .world
            .add_static_box(walled_id, [1600., 1600., 50.], [155., 155., 50.]);
        // Four surrounding enclosure walls blocking every bearing outside the altar.
        walled_phys
            .world
            .add_static_box(base + 33, [1428., 1600., 80.], [6., 220., 80.]);
        walled_phys
            .world
            .add_static_box(base + 34, [1772., 1600., 80.], [6., 220., 80.]);
        walled_phys
            .world
            .add_static_box(base + 35, [1600., 1428., 80.], [220., 6., 80.]);
        walled_phys
            .world
            .add_static_box(base + 36, [1600., 1772., 80.], [220., 6., 80.]);
        assert!(matches!(
            probe(&mut walled_phys, walled_id, [1600., 1600., 76.]),
            Decision::Refuse(_)
        ));

        // 6. Negative control 4: low ceiling (< 128u standing headroom) over the wide ring refuses.
        let mut low_ceil_phys = exterior_phys(worldspace, here.pos);
        let low_id = base + 37;
        low_ceil_phys
            .world
            .add_static_box(low_id, [1600., 1600., 50.], [155., 155., 50.]);
        low_ceil_phys
            .world
            .add_static_box(base + 38, [1600., 1600., 116.], [420., 420., 4.]);
        assert!(matches!(
            probe(&mut low_ceil_phys, low_id, [1600., 1600., 76.]),
            Decision::Refuse(_)
        ));
    }
}
