use super::*;

fn sub(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [tag.as_slice(), &(body.len() as u16).to_le_bytes(), body].concat()
}

fn record(sig: &[u8; 4], id: u32, body: &[u8]) -> Vec<u8> {
    [
        sig.as_slice(),
        &(body.len() as u32).to_le_bytes(),
        &[0; 4],
        &id.to_le_bytes(),
        &[0; 4],
        body,
    ]
    .concat()
}

fn plugin(cell: u32, patch: bool) -> fnv_esm::Plugin {
    let mut header = sub(
        b"HEDR",
        &[
            1f32.to_le_bytes(),
            1u32.to_le_bytes(),
            4096u32.to_le_bytes(),
        ]
        .concat(),
    );
    if patch {
        header.extend(sub(b"MAST", b"Hall.esm\0"));
        header.extend(sub(b"DATA", &[0; 8]));
    }
    let mut bytes = record(b"TES4", 0, &header);
    if !patch {
        bytes[8] = 1;
    }
    let mut points = Vec::new();
    for (x, z, count) in [
        (0f32, 0f32, 1),
        (200., -60., if patch { 0 } else { 1 }),
        (400., -60., 1),
        (600., -60., 0),
    ] {
        points.extend(x.to_le_bytes());
        points.extend(0f32.to_le_bytes());
        points.extend(z.to_le_bytes());
        points.extend([count, 0, 0, 0]);
    }
    let edges = if patch {
        vec![1u16, 3]
    } else {
        vec![1u16, 2, 3]
    };
    let body = [
        sub(b"DATA", &4u16.to_le_bytes()),
        sub(b"PGRP", &points),
        sub(
            b"PGRR",
            &edges
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        ),
    ]
    .concat();
    let grid = record(b"PGRD", cell + 1, &body);
    bytes.extend(b"GRUP");
    bytes.extend(((grid.len() + 20) as u32).to_le_bytes());
    bytes.extend(cell.to_le_bytes());
    bytes.extend(6u32.to_le_bytes());
    bytes.extend([0; 4]);
    bytes.extend(grid);
    fnv_esm::Plugin::parse(&bytes, if patch { "Patch.esp" } else { "Hall.esm" }.into()).unwrap()
}

#[test]
fn t31_departure_keeps_direction_lock_policy_and_winning_connectivity() {
    for cell in [4096, 9327] {
        let space = Space::Interior(cell);
        let at = |pos| Place { space, pos };
        let seed = at([0.; 3]);
        let from = at([45., 2., -14.]);
        let goal = at([600., 0., -60.]);
        let exit = Place {
            space: Space::Interior(cell + 2),
            pos: [0.; 3],
        };
        let door = cell + 3;
        let mut nav = NavGraph::default();
        nav.door_locks.insert(
            door,
            crate::graph::DoorLock {
                level: 30,
                key: Some(cell + 5),
            },
        );
        let params = PathParams::default();
        let mut plugins = vec![plugin(cell, false)];
        for patch in [false, true] {
            if patch {
                plugins.push(plugin(cell, true));
            }
            let lo = LoadOrder::new(&plugins).unwrap();
            let mut grid =
                PathGrids::assemble(PathGrid::from_load_order(&lo), |c| Some(Space::Interior(c)));
            grid.connect(
                seed,
                exit,
                DoorEdge {
                    door,
                    to_door: cell + 4,
                    arrival: exit.pos,
                    arrival_heading: 0.,
                    to: 0,
                    door_at: Some(seed.pos),
                },
            );
            let plan = |a, b| grid.route(a, b, &params, &nav);
            assert!(plan(from, exit).is_err());
            assert!(plan(goal, from).is_err());
            if patch {
                assert!(matches!(
                    plan(from, goal),
                    Err(PathError::Unreachable { .. })
                ));
                continue;
            }
            let path = plan(from, goal).unwrap();
            assert_eq!(path.legs[0].points[..2], [from.pos, [200., 0., -60.]]);
            assert_eq!(
                plan(at([45., 0., 35.]), goal).unwrap().legs[0].points[1],
                seed.pos
            );
            assert_eq!(
                plan(at([-45., 0., 0.]), goal).unwrap().legs[0].points[1],
                seed.pos
            );
            let keyed = PathParams {
                keys: vec![cell + 5],
                ..Default::default()
            };
            assert_eq!(
                grid.route(from, exit, &keyed, &nav).unwrap().legs[0]
                    .door
                    .unwrap()
                    .door,
                door
            );
            let denied = PathParams {
                open_locked: true,
                refused_doors: vec![door],
                ..Default::default()
            };
            assert!(grid.route(from, exit, &denied, &nav).is_err());
            assert!(grid
                .find_path_with_policy(from, goal, &params, &nav, |a, _| if a == seed {
                    EdgePolicy::Block
                } else {
                    EdgePolicy::Allow
                })
                .is_err());
            let guarded = grid
                .find_path_with_policy(from, goal, &params, &nav, |a, _| {
                    if a == from {
                        EdgePolicy::Block
                    } else {
                        EdgePolicy::Allow
                    }
                })
                .unwrap();
            assert_eq!(guarded.legs[0].points[1], seed.pos);

            // A thin subspace intersects only the proposed chord. Keep
            // the original authored route around it.
            grid.add_subspace(SubSpaceVolume::axis_aligned(
                cell + 6,
                space,
                [100., 1.3, -30.],
                [1., 0.4, 2.],
            ));
            let around = grid.local_approach(from, goal, &params, &nav).unwrap();
            assert_eq!(around.legs[0].points[1], seed.pos);
        }
    }
}

#[test]
fn t37_departure_from_an_in_place_hinge_keeps_the_directed_edge() {
    for cell in [4000, 7850] {
        let at = |pos| Place { space: Space::Interior(cell), pos };
        let seed = at([0.; 3]);
        let feet = at([45., 2., -14.]);
        let goal = at([600., 0., -60.]);
        let mut plugins = vec![plugin(cell, false)];
        for patch in [false, true] {
            if patch { plugins.push(plugin(cell, true)); }
            let lo = LoadOrder::new(&plugins).unwrap();
            let grid = PathGrids::assemble(PathGrid::from_load_order(&lo), |c| Some(Space::Interior(c)));
            let plan = |from, to| grid.route(from, to, &PathParams::default(), &NavGraph::default());
            if patch {
                assert!(plan(feet, goal).is_err());
            } else {
                assert_eq!(plan(feet, goal).unwrap().legs[0].points[1], [200., 0., -60.]);
                assert_eq!(plan(feet, seed).unwrap().legs[0].points[1], seed.pos);
                assert!(plan(goal, feet).is_err());
                assert_eq!(plan(at([45., 22., -14.]), goal).unwrap().legs[0].points[1], seed.pos);
            }
        }
    }
}
