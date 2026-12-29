use super::*;
use fnv_esm::Plugin;
use fnv_sim::FormId;

fn schema() -> fnv_esm::Schema {
    fnv_esm::Schema::load_dir(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"),
    )
    .unwrap()
}

fn field(sig: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
    [sig.as_slice(), &(bytes.len() as u16).to_le_bytes(), bytes].concat()
}
fn record(sig: &[u8; 4], id: u32, flags: u32, bytes: &[u8]) -> Vec<u8> {
    [
        sig.as_slice(),
        &(bytes.len() as u32).to_le_bytes(),
        &flags.to_le_bytes(),
        &id.to_le_bytes(),
        &[0; 4],
        bytes,
    ]
    .concat()
}
fn group(label: [u8; 4], ty: u32, bytes: &[u8]) -> Vec<u8> {
    [
        b"GRUP".as_slice(),
        &((bytes.len() + 20) as u32).to_le_bytes(),
        &label,
        &ty.to_le_bytes(),
        &[0; 4],
        bytes,
    ]
    .concat()
}

// Two unrelated rooms and two passages. The patch changes only the far leaf.
fn rooms(base: u32, title: &str, patch: bool, alternate: bool) -> Plugin {
    let mut hdr = field(
        b"HEDR",
        &[
            1f32.to_le_bytes(),
            1u32.to_le_bytes(),
            4096u32.to_le_bytes(),
        ]
        .concat(),
    );
    if patch {
        hdr.extend(field(b"MAST", b"Rooms.esm\0"));
        hdr.extend(field(b"DATA", &[0; 8]));
    }
    let mut bytes = record(b"TES4", 0, u32::from(!patch), &hdr);
    if !patch {
        bytes.extend(group(
            *b"DOOR",
            0,
            &record(
                b"DOOR",
                base,
                0,
                &field(b"FULL", format!("{title}\0").as_bytes()),
            ),
        ));
    }
    let mut cells = Vec::new();
    for side in 0..2u32 {
        if patch && side == 0 {
            continue;
        }
        let cell = base + 1 + side;
        cells.extend(record(b"CELL", cell, 0, &field(b"DATA", &[1])));
        let mut doors = Vec::new();
        for passage in 0..=u32::from(alternate && !patch) {
            let pair = base + 10 + 2 * passage;
            let mut body = field(b"NAME", &base.to_le_bytes());
            let mut pos = [0; 24];
            pos[..4].copy_from_slice(&(passage as f32 * 240.).to_le_bytes());
            body.extend(field(b"DATA", &pos));
            body.extend(field(
                b"XTEL",
                &[&(pair + 1 - side).to_le_bytes()[..], &pos].concat(),
            ));
            if patch {
                let mut lock = [0; 12];
                lock[0] = 20;
                lock[4..8].copy_from_slice(&(base + 30).to_le_bytes());
                body.extend(field(b"XLOC", &lock));
            }
            doors.extend(record(b"REFR", pair + side, 0, &body));
        }
        cells.extend(group(
            cell.to_le_bytes(),
            6,
            &group(cell.to_le_bytes(), 9, &doors),
        ));
    }
    bytes.extend(group(*b"CELL", 0, &cells));
    Plugin::parse(&bytes, if patch { "Lock.esp" } else { "Rooms.esm" }.into()).unwrap()
}

#[test]
fn b146_winning_partner_lock_changes_portal_selection() {
    let schema = schema();
    for (base, title) in [(3000, "Passage"), (7000, "Puerta")] {
        let from = Place {
            space: Space::Interior(base + 1),
            pos: [0.; 3],
        };
        let goal = Place {
            space: Space::Interior(base + 2),
            pos: [0.; 3],
        };
        for (patch, alternate) in [(false, false), (true, false), (true, true)] {
            let mut plugins = vec![rooms(base, title, false, alternate)];
            if patch {
                plugins.push(rooms(base, title, true, false));
            }
            let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
            let mut nav = NavGraph::default();
            let grid = PathGrids::load(
                &lo,
                &schema,
                &fnv_world::WorldIndex::build(&lo, &schema),
                &mut nav,
            );
            let pick = |params: &PathParams| {
                find_portal_chain(&grid, &nav, from, goal, params).map(|c| c[0].1.door)
            };
            let mut params = PathParams::default();
            let near = base + 10;
            if !patch {
                assert_eq!(pick(&params), Some(near));
                continue;
            }
            assert_eq!(nav.door_locks[&(near + 1)].key, Some(base + 30));
            assert_eq!(pick(&params), alternate.then_some(near + 2));
            params.open_locked = true;
            assert_eq!(pick(&params), Some(if alternate { near + 2 } else { near }));
            params.open_locked = false;
            params.keys.push(base + 30);
            assert_eq!(pick(&params), Some(near));
            params.refused_doors.push(near);
            assert_eq!(pick(&params), alternate.then_some(near + 2));
            assert!(find_portal_chain(
                &grid,
                &nav,
                from,
                Place {
                    space: Space::Interior(base + 99),
                    ..goal
                },
                &params
            )
            .is_none());
            // The source wins if both leaves have different locks.
            params.refused_doors.clear();
            nav.door_locks.insert(
                near,
                fnv_nav::graph::DoorLock {
                    level: 10,
                    key: Some(base + 31),
                },
            );
            let choose =
                |p: &PathParams| find_portal_chain(&grid, &nav, from, goal, p).map(|c| c[0].1.door);
            assert_eq!(choose(&params), alternate.then_some(near + 2));
            params.keys = vec![base + 31];
            assert_eq!(choose(&params), Some(near));
            nav.disabled_doors.insert(near);
            assert_eq!(
                find_portal_chain(&grid, &nav, from, goal, &params).map(|c| c[0].1.door),
                alternate.then_some(near + 2)
            );
        }
    }
}

// Opt in with the installation root. Read the 2006 master only, never a live save.
#[test]
fn b146_installed_cross_cell_doors() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let bytes = std::fs::read(std::path::Path::new(&root).join("Data/Oblivion.esm")).unwrap();
    let plugins = [Plugin::parse(&bytes, "Oblivion.esm".into()).unwrap()];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    let schema = schema();
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(
        &lo,
        &schema,
        &fnv_world::WorldIndex::build(&lo, &schema),
        &mut nav,
    );
    let refs = fnv_sim::RefTable::build(&lo, &schema);
    let forms = fnv_sim::FormStore::build(&lo, &schema);
    let data = fnv_game::data::GameData::build(
        &lo,
        &schema,
        fnv_script::FunctionTable::builtin().unwrap(),
        &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
        &refs,
    );
    assert!(data.is_oblivion());
    let game = fnv_game::Game::new(
        &data,
        fnv_sim::World::new(&forms, &refs, Default::default()),
        Default::default(),
    );
    let sim = &game.world;
    let policy_for = |from, goal| {
        let mut params = PathParams::default();
        crate::pilot::exclude_unusable_oblivion_doors(
            &grid,
            &nav,
            &game,
            from,
            goal,
            &[],
            &mut params,
        );
        params
    };
    let goal = |name: &str| {
        let r = refs.get(refs.by_edid(name).unwrap()).unwrap();
        Place {
            space: Space::Interior(r.cell.unwrap().0),
            pos: r.pos,
        }
    };
    // MS46 starts in a bounded subspace. The classic consumer must replan via actual portals.
    let from = Place {
        space: Space::World(60),
        pos: [36242.9, 50292.24, 3172.7],
    };
    let cave = goal("GoblinShamanARef");
    let policy = policy_for(from, cave);
    let path = crate::pilot::route(&grid, from, cave, &policy, &nav).unwrap();
    assert!(path.legs.len() > 2);
    assert_eq!(path.legs.last().unwrap().space, cave.space);
    for door in path.legs.iter().filter_map(|l| l.door) {
        assert!(!sim.locked_against(FormId::PLAYER_REF, FormId(door.door)));
    }
    // MS37: the secondary entrance only connects to a room reached through the goal.
    let guild = Place {
        space: Space::Interior(197940),
        pos: [276.5954, -13.709331, 0.7],
    };
    let lab = goal("JulienneFanisRef");
    let policy = policy_for(guild, lab);
    let mut forced = policy.clone();
    forced.open_locked = true;
    assert!(find_portal_chain(&grid, &nav, guild, lab, &forced).is_none());
    let raw = PathParams {
        open_locked: true,
        through_disabled: true,
        ..Default::default()
    };
    let topology = find_portal_chain(&grid, &nav, guild, lab, &raw).unwrap();
    assert!(topology
        .iter()
        .any(|(_, e)| policy.refused_doors.contains(&e.door)
            && sim.locked_against(FormId::PLAYER_REF, FormId(e.door))));
    // SE36 has a local lock. MS91 inherits a lock from the other end.
    for (space, pos, name, inherited) in [
        (
            Space::Interior(74497),
            [-1046.339, -125.56728, 280.6533],
            "SE36RewardBoxRef",
            false,
        ),
        (
            Space::World(115483),
            [91980.96, -142254.22, 100.87],
            "WeebamNaRef",
            true,
        ),
    ] {
        let from = Place { space, pos };
        let to = goal(name);
        let policy = policy_for(from, to);
        let mut forced = policy.clone();
        forced.open_locked = true;
        let edge = find_portal_chain(&grid, &nav, from, to, &forced).unwrap()[0].1;
        let id = FormId(edge.door);
        assert_eq!(sim.lock_source(id) != id, inherited);
        assert!(sim.locked_against(FormId::PLAYER_REF, id));
        assert!(
            crate::pilot::route(&grid, from, to, &policy, &nav).is_err(),
            "{name}: locked without key"
        );
        let mut keyed = policy.clone();
        keyed.keys.push(sim.lock_of(id).unwrap().key.unwrap().0);
        let path = crate::pilot::route(&grid, from, to, &keyed, &nav).unwrap();
        assert_eq!(path.legs[0].door.unwrap().door, edge.door);
        keyed.refused_doors.push(edge.door);
        keyed.open_locked = true;
        assert!(find_portal_chain(&grid, &nav, from, to, &keyed).is_none());
    }
}
