//! Synthetic Wave 5 T18 regression tests & negative controls covering:
//! - Cross-space `ExteriorTravel::plan` `open_locked` (`false <-> true`) ping-pong
//!   livelock elimination across locked portal chains, `NoTransition`, and
//!   `portal policy cut` (Cluster 18A SI Fringe + Cluster 18B locked-door/realm routes).
//! - Winning-override reactivity (acquiring key, unlocking door, refusing first door,
//!   disabling portals) and remapped FormID / translated world-title generality.
//! - Global `PathParams::open_doors` churn isolation in `ExteriorTravel::plan`
//!   (`Regional` + `LegKey` `LAND corridor`), `Joins`, and `PhysicalApproachSearch`
//!   (`Phase::Exterior`), while preserving invalidation on real local/policy changes.
//! - Bounded FIFO eviction in `navmesh::terrain::Heights` (`MAX_CACHED_LAND_CELLS = 1024`),
//!   eliminating the 256-cell full-wipe cache cliff and zero-budget eviction bug while
//!   honoring winning `.esp` `LAND` overrides and absent worldspaces/cells.
//! - `OblivionNavMode::ClassicPgrd` isolation negative control.

use crate::nav::OblivionNavMode;
use crate::navmesh::terrain::{Heights, Reader};
use crate::pilot::{
    ExteriorTravel, PlannedPortalQueue, RouteFailure, RouteProgress,
};
use bevy::prelude::*;
use fnv_nav::graph::{DoorEdge, DoorLock};
use fnv_nav::terrain_corridor::Surface;
use fnv_nav::{NavGraph, PathGrids, PathParams, Place, Space};
use fnv_sim::FormId;
use nvf_play::phys::cells::{PhysCell, Space as LoadedSpace};
use nvf_play::phys::PhysState;

fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + data.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn tes4_rec(sig: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(sig);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(body);
    out
}

fn tes4_grup_sig(label: &[u8; 4], ty: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(20 + body.len());
    out.extend_from_slice(b"GRUP");
    out.extend_from_slice(&((body.len() + 20) as u32).to_le_bytes());
    out.extend_from_slice(label);
    out.extend_from_slice(&ty.to_le_bytes());
    out.extend_from_slice(&[0u8; 4]);
    out.extend_from_slice(body);
    out
}

fn tes4_grup_id(id: u32, ty: u32, body: &[u8]) -> Vec<u8> {
    tes4_grup_sig(&id.to_le_bytes(), ty, body)
}

fn tes4_header(masters: &[&str]) -> Vec<u8> {
    let hedr = [
        1.0f32.to_le_bytes(),
        1u32.to_le_bytes(),
        0x800u32.to_le_bytes(),
    ]
    .concat();
    let mut body = sub(b"HEDR", &hedr);
    for master in masters {
        let mut name = master.as_bytes().to_vec();
        name.push(0);
        body.extend(sub(b"MAST", &name));
        body.extend(sub(b"DATA", &0u64.to_le_bytes()));
    }
    let mut out = tes4_rec(b"TES4", 0, &body);
    if masters.is_empty() {
        out[8] = 1; // Master flag
    }
    out
}

/// Builds a synthetic TES4 worldspace plugin containing a rectangular `(nx, ny)`
/// grid of exterior `CELL` + `LAND` records with unique FormIDs derived from
/// `world_id` and configurable per-cell base height.
fn synthetic_world_plugin(
    plugin_name: &str,
    masters: &[&str],
    world_id: u32,
    title: &str,
    coords: &[(i32, i32, f32)],
) -> fnv_esm::Plugin {
    let mut bytes = tes4_header(masters);
    let mut title_nul = title.as_bytes().to_vec();
    title_nul.push(0);
    let wrld = tes4_rec(b"WRLD", world_id, &sub(b"FULL", &title_nul));
    let mut cells = Vec::new();
    for (idx, &(cx, cy, vhgt_base)) in coords.iter().enumerate() {
        let cell_id = world_id + 0x0100 + idx as u32;
        let land_id = world_id + 0x2000 + idx as u32;
        let mut cell_body = Vec::new();
        cell_body.extend(sub(b"DATA", &[0u8]));
        cell_body.extend(sub(
            b"XCLC",
            &[cx.to_le_bytes(), cy.to_le_bytes()].concat(),
        ));
        cell_body.extend(sub(b"XCLW", &(-200.0f32).to_le_bytes()));
        cells.extend(tes4_rec(b"CELL", cell_id, &cell_body));

        let mut vhgt = Vec::with_capacity(1096);
        vhgt.extend_from_slice(&vhgt_base.to_le_bytes());
        vhgt.resize(1096, 0u8);
        let land = tes4_rec(b"LAND", land_id, &sub(b"VHGT", &vhgt));
        cells.extend(tes4_grup_id(cell_id, 6, &tes4_grup_id(cell_id, 9, &land)));
    }
    let wrld_children = tes4_grup_id(
        world_id,
        1,
        &tes4_grup_id(0, 4, &tes4_grup_id(0, 5, &cells)),
    );
    bytes.extend(tes4_grup_sig(b"WRLD", 0, &[wrld, wrld_children].concat()));
    fnv_esm::Plugin::parse(&bytes, plugin_name.into()).unwrap()
}

fn oblivion_schema() -> fnv_esm::Schema {
    fnv_esm::Schema::load_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../schemas/oblivion"
    ))
    .unwrap()
}

fn flat_exterior_phys(world: u32, start: [f32; 3], span_x: f32) -> PhysState {
    let mut phys = PhysState::default();
    phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    phys.reset(LoadedSpace::Exterior);
    phys.worldspace = world;
    phys.cells.insert(PhysCell::Exterior(0, 0), default());
    phys.cells.insert(PhysCell::Exterior(1, 0), default());
    assert!(phys.world.add_static_box(
        world + 1,
        [span_x * 0.5 + 512.0, 2048.0, -20.0],
        [span_x * 0.5 + 1024.0, 2048.0, 20.0],
    ));
    let mut player = phys.world.add_character(0, default(), start);
    player.grounded = true;
    phys.player = Some(player);
    phys.world.update_queries();
    phys
}

fn connect_portal(
    grid: &mut PathGrids,
    from: Place,
    to: Place,
    door: u32,
    to_door: u32,
) {
    grid.connect(
        from,
        to,
        DoorEdge {
            door,
            to_door,
            arrival: to.pos,
            arrival_heading: 0.0,
            to: 0,
            door_at: Some(from.pos),
        },
    );
}

/// Proves the Cluster 18A / 18B `open_locked` (`false <-> true`) ping-pong livelock
/// fix across two remapped FormID / translated-label worlds:
/// 1. Alternating `open_locked = false` (ordinary walk) and `open_locked = true`
///    (same-frame diagnostic retry, mirroring `nvforever::pilot::walk_unchecked`)
///    never invalidates `Regional::Policy` or restarts `"regional search"` /
///    `"regional price"`, even while unrelated global `open_doors` churns every frame.
/// 2. Winning-override controls: acquiring a key, removing a lock, or refusing the
///    first door immediately invalidates `Regional::Policy` and selects the new
///    winning route.
/// 3. Negative control: disabling all portals converges cleanly to
///    `Blocked("portal policy cut")` without livelocking.
#[test]
fn t18_locked_portal_chain_breaks_open_locked_ping_pong_with_remapped_ids_and_overrides() {
    let schema = oblivion_schema();
    for (world, title) in [(71_801u32, "Grenzmark"), (71_851u32, "PorteBrume")] {
        let mid_world = world + 2;
        let dest_cell = world + 3;
        let door_a = world + 10;
        let door_a_peer = world + 11;
        let door_b = world + 12;
        let door_b_peer = world + 13;
        let door_mid = world + 14;
        let door_mid_peer = world + 15;
        let key_a = world + 20;
        let key_b = world + 21;

        let coords = [(0, 0, 0.0f32), (1, 0, 0.0f32)];
        let files = [synthetic_world_plugin("T18Gates.esm", &[], world, title, &coords)];
        let lo = fnv_esm::LoadOrder::new(&files).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);

        let from = Place {
            space: Space::World(world),
            pos: [512.0, 512.0, 1.0],
        };
        let gate_a = Place {
            space: Space::World(world),
            pos: [768.0, 512.0, 1.0],
        };
        let gate_b = Place {
            space: Space::World(world),
            pos: [512.0, 896.0, 1.0],
        };
        let mid_a = Place {
            space: Space::World(mid_world),
            pos: [100.0, 100.0, 1.0],
        };
        let mid_b = Place {
            space: Space::World(mid_world),
            pos: [160.0, 100.0, 1.0],
        };
        let mid_exit = Place {
            space: Space::World(mid_world),
            pos: [320.0, 100.0, 1.0],
        };
        let goal = Place {
            space: Space::Interior(dest_cell),
            pos: [0.0, 0.0, 1.0],
        };

        let mut grid = PathGrids::default();
        connect_portal(&mut grid, gate_a, mid_a, door_a, door_a_peer);
        connect_portal(&mut grid, gate_b, mid_b, door_b, door_b_peer);
        connect_portal(&mut grid, mid_exit, goal, door_mid, door_mid_peer);

        let mut nav = NavGraph::default();
        nav.door_locks.insert(
            door_a,
            DoorLock {
                level: 100,
                key: Some(key_a),
            },
        );
        nav.door_locks.insert(
            door_b,
            DoorLock {
                level: 100,
                key: Some(key_b),
            },
        );

        let mut phys = flat_exterior_phys(world, from.pos, 2048.0);
        let mut planner = ExteriorTravel::default();
        let mut queue = PlannedPortalQueue::default();
        let mut base_params = PathParams {
            opens_doors: true,
            ..default()
        };

        // Drive the exact alternating `open_locked = false` -> same-frame
        // `open_locked = true` loop from `nvforever::pilot::walk_unchecked`
        // while mutating global `open_doors` every frame.
        let mut saw_locked_block = false;
        let mut forced_route = None;
        let mut regional_restarts = 0usize;
        for frame in 0..32u32 {
            base_params.open_doors = vec![0x7000_0000 + frame];
            let mut proposal = queue.clone();
            let mut failed = None;
            let ordinary = planner.plan(
                &mut proposal,
                OblivionNavMode::Hybrid,
                &lo,
                &schema,
                &index,
                &grid,
                from,
                goal,
                &base_params,
                &nav,
                &mut phys,
                &[],
                &mut failed,
            );
            match ordinary {
                Err(RouteFailure::Pending(reason)) => {
                    assert!(
                        !saw_locked_block,
                        "world {world}: ordinary pass restarted pending ({reason}) after completion"
                    );
                    queue = proposal;
                    continue;
                }
                Err(RouteFailure::Blocked {
                    reason: "locked portal chain",
                    ..
                }) => {
                    saw_locked_block = true;
                }
                other => panic!("world {world}: expected locked portal chain, got {other:?}"),
            }

            // Same-frame diagnostic retry with `open_locked = true`.
            let mut forced = base_params.clone();
            forced.open_locked = true;
            let mut forced_failed = None;
            let retry = planner.locked_retry(|terrain| {
                terrain.plan(
                    &mut proposal,
                    OblivionNavMode::Hybrid,
                    &lo,
                    &schema,
                    &index,
                    &grid,
                    from,
                    goal,
                    &forced,
                    &nav,
                    &mut phys,
                    &[],
                    &mut forced_failed,
                )
            });
            match retry {
                Ok(progress) => {
                    forced_route = Some(progress);
                    queue = proposal;
                    break;
                }
                Err(RouteFailure::Pending(reason)) => {
                    if reason == "regional search" || reason == "regional price" {
                        regional_restarts += 1;
                    }
                    queue = proposal;
                }
                other => panic!("world {world}: unexpected forced retry outcome: {other:?}"),
            }
        }
        assert!(saw_locked_block, "world {world}: never saw locked block");
        assert_eq!(
            regional_restarts, 0,
            "world {world}: forced open_locked retry must reuse completed Regional selection"
        );
        let progress = forced_route.expect("world {world}: locked retry must produce approach");
        let chosen_door = progress
            .path()
            .legs
            .first()
            .and_then(|l| l.door)
            .expect("world {world}: frontier path must carry first portal door")
            .door;
        assert!(
            chosen_door == door_a || chosen_door == door_b,
            "world {world}: unexpected portal door {chosen_door:#x}"
        );

        // Repeat alternating `false -> true` calls with changing global `open_doors`
        // to prove zero restarts once cached.
        for extra in 0..4u32 {
            base_params.open_doors = vec![0x7100_0000 + extra];
            let mut proposal = queue.clone();
            let ord = planner.plan(
                &mut proposal,
                OblivionNavMode::Hybrid,
                &lo,
                &schema,
                &index,
                &grid,
                from,
                goal,
                &base_params,
                &nav,
                &mut phys,
                &[],
                &mut None,
            );
            assert!(
                matches!(
                    ord,
                    Err(RouteFailure::Blocked {
                        reason: "locked portal chain",
                        ..
                    })
                ),
                "world {world}: repeat ordinary pass must stay locked without restarting: {ord:?}"
            );
            let mut forced = base_params.clone();
            forced.open_locked = true;
            let retry = planner.locked_retry(|terrain| {
                terrain.plan(
                    &mut proposal,
                    OblivionNavMode::Hybrid,
                    &lo,
                    &schema,
                    &index,
                    &grid,
                    from,
                    goal,
                    &forced,
                    &nav,
                    &mut phys,
                    &[],
                    &mut None,
                )
            });
            assert!(
                retry.is_ok(),
                "world {world}: repeat forced retry must succeed in O(1): {retry:?}"
            );
        }

        // Winning override 1: player acquires `key_a` -> unlocked pass succeeds directly.
        let mut with_key = base_params.clone();
        with_key.keys.push(key_a);
        let mut key_queue = PlannedPortalQueue::default();
        let unlocked = (0..32)
            .find_map(|_| {
                match planner.plan(
                    &mut key_queue,
                    OblivionNavMode::Hybrid,
                    &lo,
                    &schema,
                    &index,
                    &grid,
                    from,
                    goal,
                    &with_key,
                    &nav,
                    &mut phys,
                    &[],
                    &mut None,
                ) {
                    Err(RouteFailure::Pending(_)) => None,
                    done => Some(done),
                }
            })
            .expect("world {world}: keyed route must finish")
            .expect("world {world}: keyed route must succeed without open_locked");
        assert_eq!(unlocked.path().legs[0].door.unwrap().door, door_a);

        // Winning override 2: unlocking `door_b` in `nav.door_locks` makes `door_b`
        // win on `open_locked = false` without requiring any key.
        nav.door_locks.remove(&door_b);
        let mut unlock_queue = PlannedPortalQueue::default();
        let unlocked_b = (0..32)
            .find_map(|_| {
                match planner.plan(
                    &mut unlock_queue,
                    OblivionNavMode::Hybrid,
                    &lo,
                    &schema,
                    &index,
                    &grid,
                    from,
                    goal,
                    &base_params,
                    &nav,
                    &mut phys,
                    &[],
                    &mut None,
                ) {
                    Err(RouteFailure::Pending(_)) => None,
                    done => Some(done),
                }
            })
            .expect("world {world}: unlocked override must finish")
            .expect("world {world}: unlocked door_b must succeed on ordinary pass");
        assert_eq!(unlocked_b.path().legs[0].door.unwrap().door, door_b);

        // Re-lock `door_b` and refuse `door_a` -> forced pass must switch to `door_b`.
        nav.door_locks.insert(
            door_b,
            DoorLock {
                level: 100,
                key: Some(key_b),
            },
        );
        let mut refused_params = base_params.clone();
        refused_params.refused_doors.push(door_a);
        refused_params.open_locked = true;
        let mut alt_queue = PlannedPortalQueue::default();
        let alt = (0..32)
            .find_map(|_| {
                match planner.plan(
                    &mut alt_queue,
                    OblivionNavMode::Hybrid,
                    &lo,
                    &schema,
                    &index,
                    &grid,
                    from,
                    goal,
                    &refused_params,
                    &nav,
                    &mut phys,
                    &[],
                    &mut None,
                ) {
                    Err(RouteFailure::Pending(_)) => None,
                    done => Some(done),
                }
            })
            .expect("world {world}: refused fallback must finish")
            .expect("world {world}: refusing door_a must route to door_b");
        assert_eq!(alt.path().legs[0].door.unwrap().door, door_b);

        // Negative control: disable both gates -> alternating `false`/`true` must
        // converge cleanly to `Blocked("portal policy cut")` without ping-ponging.
        nav.disabled_doors.insert(door_a);
        nav.disabled_doors.insert(door_b);
        let mut cut_queue = PlannedPortalQueue::default();
        let mut converged_cut = false;
        for frame in 0..32u32 {
            base_params.open_doors = vec![0x7200_0000 + frame];
            let ord = planner.plan(
                &mut cut_queue,
                OblivionNavMode::Hybrid,
                &lo,
                &schema,
                &index,
                &grid,
                from,
                goal,
                &base_params,
                &nav,
                &mut phys,
                &[],
                &mut None,
            );
            if matches!(ord, Err(RouteFailure::Pending(_))) {
                continue;
            }
            assert!(
                matches!(
                    ord,
                    Err(RouteFailure::Blocked {
                        reason: "portal policy cut",
                        ..
                    })
                ),
                "world {world}: disabled gates must report portal policy cut, got {ord:?}"
            );
            let mut forced = base_params.clone();
            forced.open_locked = true;
            let retry = planner.plan(
                &mut cut_queue,
                OblivionNavMode::Hybrid,
                &lo,
                &schema,
                &index,
                &grid,
                from,
                goal,
                &forced,
                &nav,
                &mut phys,
                &[],
                &mut None,
            );
            assert!(
                matches!(
                    retry,
                    Err(RouteFailure::Blocked {
                        reason: "portal policy cut",
                        ..
                    })
                ),
                "world {world}: forced retry after policy cut must fail immediately, got {retry:?}"
            );
            converged_cut = true;
            break;
        }
        assert!(converged_cut, "world {world}: disabled gates livelocked");
    }
}

/// Proves unlinked spaces (`NoTransition`, e.g. script-only realms) and refused
/// single-door cuts (`portal policy cut`) never livelock under alternating
/// `open_locked = false` <-> `open_locked = true` retries + global `open_doors` churn.
#[test]
fn t18_no_transition_and_policy_cut_converge_without_open_locked_livelock() {
    let schema = oblivion_schema();
    for (world, dest_world, title) in [
        (71_811u32, 71_819u32, "Ostmark"),
        (71_821u32, 71_829u32, "Kueste"),
    ] {
        let coords = [(0, 0, 0.0f32)];
        let files = [synthetic_world_plugin("T18Realm.esm", &[], world, title, &coords)];
        let lo = fnv_esm::LoadOrder::new(&files).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let grid = PathGrids::default();
        let nav = NavGraph::default();
        let from = Place {
            space: Space::World(world),
            pos: [512.0, 512.0, 1.0],
        };
        let goal = Place {
            space: Space::World(dest_world),
            pos: [256.0, 256.0, 1.0],
        };
        let mut phys = flat_exterior_phys(world, from.pos, 1024.0);
        let mut planner = ExteriorTravel::default();
        let mut queue = PlannedPortalQueue::default();
        let mut params = PathParams {
            opens_doors: true,
            ..default()
        };

        let mut finished = false;
        for frame in 0..32u32 {
            params.open_doors = vec![0x7300_0000 + frame];
            let ord = planner.plan(
                &mut queue,
                OblivionNavMode::Hybrid,
                &lo,
                &schema,
                &index,
                &grid,
                from,
                goal,
                &params,
                &nav,
                &mut phys,
                &[],
                &mut None,
            );
            if matches!(ord, Err(RouteFailure::Pending(_))) {
                continue;
            }
            assert!(
                matches!(
                    ord,
                    Err(RouteFailure::NoTransition { from: s, to: d })
                        if s == from.space && d == goal.space
                ),
                "world {world}: expected NoTransition, got {ord:?}"
            );
            let mut forced = params.clone();
            forced.open_locked = true;
            let retry = planner.plan(
                &mut queue,
                OblivionNavMode::Hybrid,
                &lo,
                &schema,
                &index,
                &grid,
                from,
                goal,
                &forced,
                &nav,
                &mut phys,
                &[],
                &mut None,
            );
            assert!(
                matches!(
                    retry,
                    Err(RouteFailure::NoTransition { from: s, to: d })
                        if s == from.space && d == goal.space
                ),
                "world {world}: forced retry must immediately return NoTransition, got {retry:?}"
            );
            finished = true;
            break;
        }
        assert!(finished, "world {world}: NoTransition livelocked");
    }
}

/// Proves unrelated global `PathParams::open_doors` churn (background NPCs opening
/// doors elsewhere in the world) never resets `ExteriorTravel`'s in-flight `LAND`
/// recovery or `PhysicalApproachSearch`'s `Phase::Exterior` cursor, while genuine
/// policy/local-door changes still invalidate as required.
#[test]
fn t18_global_open_doors_churn_preserves_land_recovery_and_physical_search() {
    let schema = oblivion_schema();
    let world = 71_831u32;
    let coords: Vec<(i32, i32, f32)> = (-1..=24).map(|x| (x, 0, 0.0f32)).collect();
    let files = [synthetic_world_plugin(
        "T18Corridor.esm",
        &[],
        world,
        "Weitland",
        &coords,
    )];
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let grid = PathGrids::default();
    let nav = NavGraph::default();

    let start = Place {
        space: Space::World(world),
        pos: [512.0, 2048.0, 3.5],
    };
    let goal = Place {
        space: Space::World(world),
        pos: [93_612.0, 2048.0, 3.5],
    };
    let mut phys = flat_exterior_phys(world, start.pos, 96_000.0);
    let mut planner = ExteriorTravel::default();
    let mut queue = PlannedPortalQueue::default();
    let mut params = PathParams {
        opens_doors: true,
        ..default()
    };

    // Part 1: LAND corridor recovery advances monotonically under every-frame
    // global `open_doors` mutations and converges quickly to a verified prefix.
    let mut prev_frames = 0usize;
    let mut pending_ticks = 0usize;
    let mut frontier = None;
    for frame in 0..64u32 {
        params.open_doors = vec![0x7400_0000 + frame, 0x7500_0000 + frame * 2];
        let result = planner.plan(
            &mut queue,
            OblivionNavMode::Hybrid,
            &lo,
            &schema,
            &index,
            &grid,
            start,
            goal,
            &params,
            &nav,
            &mut phys,
            &[],
            &mut None,
        );
        match result {
            Err(RouteFailure::Pending(_)) => {
                let current = planner
                    .recovery_frames()
                    .expect("recovery must stay active while LAND corridor is pending");
                assert!(
                    current > prev_frames,
                    "global open_doors churn reset recovery frames: prev={prev_frames} current={current}"
                );
                prev_frames = current;
                pending_ticks += 1;
            }
            Ok(progress @ RouteProgress::Frontier { .. }) => {
                frontier = Some(progress);
                break;
            }
            other => panic!("unexpected LAND corridor result: {other:?}"),
        }
    }
    assert!(
        pending_ticks >= 1,
        "93,100u LAND corridor should span >= 1 pending tick"
    );
    assert!(
        frontier.is_some(),
        "LAND corridor failed to converge under global open_doors churn"
    );

    // Negative control: mutating a real policy field (`refused_doors`) DOES reset
    // `Recovery` on the next planning tick. Use a fresh 52-cell world (208,000u =
    // 812 coarse A* steps > 256 pops/frame) so calls 1..=3 are guaranteed to stay
    // in `Pending("LAND corridor")`.
    let world_neg = 71_835u32;
    let neg_coords: Vec<(i32, i32, f32)> = (-1..=50).map(|x| (x, 0, 0.0f32)).collect();
    let neg_files = [synthetic_world_plugin(
        "T18CorridorNeg.esm",
        &[],
        world_neg,
        "Fernmark",
        &neg_coords,
    )];
    let neg_lo = fnv_esm::LoadOrder::new(&neg_files).unwrap();
    let neg_index = fnv_world::WorldIndex::build(&neg_lo, &schema);
    let neg_start = Place {
        space: Space::World(world_neg),
        pos: [512.0, 2048.0, 3.5],
    };
    let neg_goal = Place {
        space: Space::World(world_neg),
        pos: [204_800.0, 2048.0, 3.5],
    };
    let mut phys_neg = flat_exterior_phys(world_neg, neg_start.pos, 206_000.0);
    let mut planner_neg = ExteriorTravel::default();
    let mut queue_neg = PlannedPortalQueue::default();
    let mut neg_params = PathParams {
        opens_doors: true,
        ..default()
    };
    let first_pending = planner_neg.plan(
        &mut queue_neg,
        OblivionNavMode::Hybrid,
        &neg_lo,
        &schema,
        &neg_index,
        &grid,
        neg_start,
        neg_goal,
        &neg_params,
        &nav,
        &mut phys_neg,
        &[],
        &mut None,
    );
    assert!(matches!(first_pending, Err(RouteFailure::Pending(_))));
    assert_eq!(planner_neg.recovery_frames(), Some(1));
    neg_params.open_doors = vec![0x7600_0001];
    let second_pending = planner_neg.plan(
        &mut queue_neg,
        OblivionNavMode::Hybrid,
        &neg_lo,
        &schema,
        &neg_index,
        &grid,
        neg_start,
        neg_goal,
        &neg_params,
        &nav,
        &mut phys_neg,
        &[],
        &mut None,
    );
    assert!(matches!(second_pending, Err(RouteFailure::Pending(_))));
    assert_eq!(
        planner_neg.recovery_frames(),
        Some(2),
        "unrelated open_doors must not reset recovery"
    );
    neg_params.refused_doors.push(0x7600_0099);
    let after_refusal = planner_neg.plan(
        &mut queue_neg,
        OblivionNavMode::Hybrid,
        &neg_lo,
        &schema,
        &neg_index,
        &grid,
        neg_start,
        neg_goal,
        &neg_params,
        &nav,
        &mut phys_neg,
        &[],
        &mut None,
    );
    assert!(matches!(after_refusal, Err(RouteFailure::Pending(_))));
    assert_eq!(
        planner_neg.recovery_frames(),
        Some(1),
        "real refused_doors change must invalidate recovery"
    );

    // Part 2: `PhysicalApproachSearch` stays in `Phase::Exterior` across global
    // `open_doors` churn, while a real local `openable_doors` change still resets it.
    let phys_world = 71_841u32;
    let act_id = FormId(phys_world + 42);
    let act_from = Place {
        space: Space::World(phys_world),
        pos: [360.0, 1660.0, 1.0],
    };
    let act_goal = Place {
        space: Space::World(phys_world),
        pos: [1520.0, 1660.0, 37.0],
    };
    let mut act_phys = PhysState::default();
    act_phys.world =
        nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(Default::default()));
    act_phys.reset(LoadedSpace::Exterior);
    act_phys.worldspace = phys_world;
    act_phys.cells.insert(PhysCell::Exterior(0, 0), default());
    act_phys
        .world
        .add_static_box(phys_world + 1, [1800.0, 1800.0, -10.0], [1800.0, 1800.0, 10.0]);
    act_phys
        .world
        .add_static_box(act_id.0, [1520.0, 1660.0, 48.0], [48.0, 64.0, 48.0]);
    // Solid wall bisecting the corridor so `Phase::Faces` exhausts into `Phase::Exterior`.
    act_phys
        .world
        .add_static_box(phys_world + 3, [940.0, 1660.0, 220.0], [16.0, 4000.0, 480.0]);
    let mut c = act_phys.world.add_character(0, default(), act_from.pos);
    c.grounded = true;
    act_phys.player = Some(c);
    act_phys.world.update_queries();

    let mut phys_travel = ExteriorTravel::default();
    let mut phys_queue = PlannedPortalQueue::default();
    let mut act_params = PathParams {
        opens_doors: true,
        ..default()
    };
    let eye = [act_from.pos[0], act_from.pos[1], act_from.pos[2] + 112.0];
    // Exhaust bounded `Phase::Faces` (up to 12 stands sliced at 512 SurfaceBake
    // columns/frame, matching `t14_wave4_tests`'s 800-tick horizon for this
    // bisecting-wall scene) until `Phase::Exterior` takes over.
    let mut reached_exterior = false;
    for _ in 0..800 {
        let (_, local) = phys_travel.advance_physical(
            &mut phys_queue,
            &grid,
            &nav,
            &mut act_phys,
            &act_params,
            act_from,
            act_goal,
            act_goal,
            act_id,
            false,
            false,
            eye,
            None,
            &[],
            |_, _, _| Err(RouteFailure::Pending("LAND corridor")),
        );
        if !local && phys_travel.physical_in_exterior() {
            reached_exterior = true;
            break;
        }
    }
    assert!(reached_exterior, "physical search must enter Phase::Exterior");
    for tick in 0..8u32 {
        act_params.open_doors = vec![0x7700_0000 + tick];
        let (res, local) = phys_travel.advance_physical(
            &mut phys_queue,
            &grid,
            &nav,
            &mut act_phys,
            &act_params,
            act_from,
            act_goal,
            act_goal,
            act_id,
            false,
            false,
            eye,
            None,
            &[],
            |_, _, _| Err(RouteFailure::Pending("LAND corridor")),
        );
        assert!(matches!(res, Err(RouteFailure::Pending("LAND corridor"))));
        assert!(
            !local && phys_travel.physical_in_exterior(),
            "global open_doors churn must not restart Phase::Faces"
        );
    }
    // Negative control: changing loaded local `openable_doors` (`&open`) resets `PhysicalKey`.
    let (_, local_after_local_door) = phys_travel.advance_physical(
        &mut phys_queue,
        &grid,
        &nav,
        &mut act_phys,
        &act_params,
        act_from,
        act_goal,
        act_goal,
        act_id,
        false,
        false,
        eye,
        None,
        &[phys_world + 99],
        |_, _, _| Err(RouteFailure::Pending("LAND corridor")),
    );
    assert!(
        local_after_local_door && !phys_travel.physical_in_exterior(),
        "real loaded openable_doors change must re-enter Phase::Faces"
    );
}

/// Proves `navmesh::terrain::Heights` replaces the 256-cell full-wipe cache cliff
/// with bounded FIFO eviction (`1024` cells), preserves cache on `budget == 0`,
/// honors winning `.esp` `LAND` overrides, and reports `Surface::Missing` for
/// absent worldspaces or cells.
#[test]
fn t18_heights_cache_uses_bounded_fifo_eviction_and_respects_overrides_and_absence() {
    let schema = oblivion_schema();

    // 1. 300-cell world (> old 256 wipe cliff, < 1024 cap) + winning `.esp` override
    //    across two remapped world IDs & translated titles.
    for (world, title) in [(71_861u32, "ValBerg"), (71_871u32, "Nebelgrat")] {
        let mut base_coords = Vec::with_capacity(300);
        for i in 0..300i32 {
            base_coords.push((i % 20, i / 20, 2.0f32));
        }
        let override_coords = [(0, 0, 42.0f32)];
        let files = [
            synthetic_world_plugin("T18LandBase.esm", &[], world, title, &base_coords),
            synthetic_world_plugin(
                "T18LandOverride.esp",
                &["T18LandBase.esm"],
                world,
                title,
                &override_coords,
            ),
        ];
        let lo = fnv_esm::LoadOrder::new(&files).unwrap();
        let index = fnv_world::WorldIndex::build(&lo, &schema);
        let reader = Reader {
            water: None,
            lo: &lo,
            schema: &schema,
            index: &index,
        };

        let mut heights = Heights::default();
        let mut budget = 300usize;
        for &(cx, cy, _) in &base_coords {
            let node = [cx * 32, cy * 32];
            let s = heights
                .sample(&reader, world, node, 100.0, true, &mut budget)
                .expect("within budget");
            let expected = if cx == 0 && cy == 0 { 336.0 } else { 16.0 };
            assert_eq!(
                s.z(),
                Some(expected),
                "world {world} cell ({cx},{cy}) mismatch"
            );
        }
        assert_eq!(budget, 0);
        assert_eq!(
            heights.cached_cells(),
            300,
            "world {world}: >256 cells must remain cached without wiping"
        );

        // Zero-budget cache hit on cell 0 (overridden) AND cell 299.
        let mut zero = 0usize;
        assert_eq!(
            heights
                .sample(&reader, world, [0, 0], 100.0, true, &mut zero)
                .and_then(Surface::z),
            Some(336.0)
        );
        assert_eq!(
            heights
                .sample(&reader, world, [19 * 32, 14 * 32], 100.0, true, &mut zero)
                .and_then(Surface::z),
            Some(16.0)
        );

        // Absent cell & absent worldspace return `Surface::Missing` without touching cache.
        assert!(matches!(
            heights.sample(&reader, world, [40 * 32, 40 * 32], 100.0, true, &mut zero),
            Some(Surface::Missing)
        ));
        assert!(matches!(
            heights.sample(&reader, world + 999, [0, 0], 100.0, true, &mut zero),
            Some(Surface::Missing)
        ));
        assert_eq!(heights.cached_cells(), 300);
    }

    // 2. Bounded FIFO eviction above 1024 cells + zero-budget non-eviction control.
    let big_world = 71_881u32;
    let mut big_coords = Vec::with_capacity(1030);
    for i in 0..1030i32 {
        big_coords.push((i % 32, i / 32, 1.0f32));
    }
    let files = [synthetic_world_plugin(
        "T18BigLand.esm",
        &[],
        big_world,
        "Hochland",
        &big_coords,
    )];
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let reader = Reader {
        water: None,
        lo: &lo,
        schema: &schema,
        index: &index,
    };
    let mut heights = Heights::default();
    let mut budget = 1024usize;
    for &(cx, cy, _) in &big_coords[..1024] {
        assert!(heights
            .sample(&reader, big_world, [cx * 32, cy * 32], 100.0, true, &mut budget)
            .is_some());
    }
    assert_eq!(heights.cached_cells(), 1024);

    // Zero-budget query on cell #1024 must return `None` WITHOUT evicting cell 0!
    let (cx_next, cy_next, _) = big_coords[1024];
    let mut zero = 0usize;
    assert!(heights
        .sample(
            &reader,
            big_world,
            [cx_next * 32, cy_next * 32],
            100.0,
            true,
            &mut zero
        )
        .is_none());
    assert_eq!(heights.cached_cells(), 1024);
    assert!(
        heights
            .sample(&reader, big_world, [0, 0], 100.0, true, &mut zero)
            .is_some(),
        "zero-budget miss must not evict oldest cached cell"
    );

    // Decoding 6 more cells evicts ONLY the oldest 6 (cells 0..6), keeping 6..1030 warm.
    let mut six = 6usize;
    for &(cx, cy, _) in &big_coords[1024..1030] {
        assert!(heights
            .sample(&reader, big_world, [cx * 32, cy * 32], 100.0, true, &mut six)
            .is_some());
    }
    assert_eq!(six, 0);
    assert_eq!(heights.cached_cells(), 1024);
    // Cell 0 was evicted -> zero-budget miss; cell 6 and cell 1029 remain cache hits.
    assert!(heights
        .sample(&reader, big_world, [0, 0], 100.0, true, &mut zero)
        .is_none());
    let (cx6, cy6, _) = big_coords[6];
    let (cx_last, cy_last, _) = big_coords[1029];
    assert!(heights
        .sample(&reader, big_world, [cx6 * 32, cy6 * 32], 100.0, true, &mut zero)
        .is_some());
    assert!(heights
        .sample(
            &reader,
            big_world,
            [cx_last * 32, cy_last * 32],
            100.0,
            true,
            &mut zero
        )
        .is_some());
}

/// Negative control: `OblivionNavMode::ClassicPgrd` never activates `Regional` or
/// `LAND corridor` recovery (zero behavior change on non-Hybrid modes).
#[test]
fn t18_classic_pgrd_bypasses_regional_and_land_recovery() {
    let schema = oblivion_schema();
    let world = 71_891u32;
    let coords = vec![(0, 0, 0.0f32)];
    let files = [synthetic_world_plugin(
        "T18Classic.esm",
        &[],
        world,
        "Altweg",
        &coords,
    )];
    let lo = fnv_esm::LoadOrder::new(&files).unwrap();
    let index = fnv_world::WorldIndex::build(&lo, &schema);
    let grid = PathGrids::default();
    let nav = NavGraph::default();
    let from = Place {
        space: Space::World(world),
        pos: [512.0, 512.0, 1.0],
    };
    let goal = Place {
        space: Space::World(world + 5),
        pos: [512.0, 512.0, 1.0],
    };
    let mut phys = flat_exterior_phys(world, from.pos, 1024.0);
    let mut planner = ExteriorTravel::default();
    let mut queue = PlannedPortalQueue::default();
    let params = PathParams {
        opens_doors: true,
        ..default()
    };
    let res = planner.plan(
        &mut queue,
        OblivionNavMode::ClassicPgrd,
        &lo,
        &schema,
        &index,
        &grid,
        from,
        goal,
        &params,
        &nav,
        &mut phys,
        &[],
        &mut None,
    );
    assert!(
        res.is_err() && !matches!(res, Err(RouteFailure::Pending(_))),
        "ClassicPgrd must fail synchronously without entering Regional/LAND recovery: {res:?}"
    );
    assert_eq!(planner.recovery_frames(), None);
}
