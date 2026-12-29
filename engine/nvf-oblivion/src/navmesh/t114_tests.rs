use super::*;
use nvf_play::phys::PhysState;
#[test]
fn t114_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let data = std::path::Path::new(&root).join("Data");
    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    nvf_assets::data::set_oblivion_game(true);
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(
        &data.join("Oblivion.esm"),
    )
    .unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(schemas.join("oblivion")).unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let assets = nvf_assets::data::GameData::open_for_plugins(
        &data,
        &["Oblivion.esm"],
        &schemas.join("nif"),
    )
    .unwrap();
    let mut nav = NavGraph::default();
    let grid = PathGrids::load(lo, schema, index, &mut nav);
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);

    use crate::ai::*;
    use crate::nav::OblivionNavMode::Hybrid;

    use fnv_sim::FormId;
    use nvf_play::phys::cells::PhysCell;

    for (cell, world, pos, to) in [
        (
            197931,
            0,
            [19.4, -186.2, -114.9],
            [156.46, -353.63, -114.79],
        ),
        (119647, 0, [67., 327.2, 79.6], [204., 332., 144.]),
        (
            459987,
            0,
            [3905.7466, 4631.4565, 15238.402],
            [3158.72, 1364.0803, 15420.544],
        ),
        (
            460008,
            459981,
            [871.15875, 223.73653, 2428.154],
            [869.55096, 1816.3951, 3313.9924],
        ),
    ] {
        let space = if world == 0 {
            Space::Interior(cell)
        } else {
            Space::World(world)
        };
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        let play = nvf_play::PlayData {
            lo,
            schema,
            index,
            world,
            interior: (world == 0).then_some(cell),
            eye: pos,
            heading_deg: 0.,
            pitch_deg: 0.,
            auto_walk: 0.,
            start_at_cell_spot: false,
            packages: false,
        };
        let ctx = nvf_play::phys::LoadCtx {
            d: &play,
            sim: &sim,
            data: Some(&assets),
        };
        if world == 0 {
            phys.reset(nvf_play::phys::cells::Space::Interior(cell));
            phys.load(&ctx, PhysCell::Interior(cell));
        } else {
            phys.set_world(&play, world);
            phys.load(&ctx, PhysCell::Exterior(0, 0));
        }
        phys.world.update_queries();
        let mut cache = OblivionRuntimeNavCache::default();
        let start = Place { space, pos };
        let goal = Place { space, pos: to };
        let params = PathParams {
            max_expanded: 5000,
            ..default()
        };
        let sub = grid.subspaces_in(space);
        if cell == 197931 || cell == 119647 {
            let (id, owner, blocked, wp) = if cell == 197931 {
                (FormId(0x359bf), 248389, [8.44, 0.], [0.84, -43.76, -116.])
            } else {
                (FormId(0x1d41c), 119833, [0., -8.44], to)
            };
            let radius = 28.;
            let height = nvf_play::phys::npc_params(None).height;
            let desired = [pos[0] + blocked[0], pos[1] + blocked[1], pos[2]];
            let step = crate::locomotion::step_npc_swept(
                &mut phys,
                pos,
                desired,
                radius,
                height,
                &[],
                &[],
            );
            assert!(
                step.blocked
                    && matches!(step.hit_owner,Some(fnv_phys::Owner::Ref{form_id,..}) if form_id==owner)
            );
            phys.actor_block_radii.insert(id.0, radius);
            let mut npc = OblivionNpcAiState {
                form_id: id,
                cell_id: cell,
                space: Some(space),
                pos: desired,
                path_waypoints: vec![wp],
                ..default()
            };
            apply_npc_live_steering(Hybrid, &mut npc, pos, &mut phys, &[]);
            assert_ne!(npc.pos, pos, "failed to escape {cell}");
            for _ in 0..60 {
                let prev = npc.pos;
                if Vec3::from(prev).distance(wp.into()) < 36. {
                    break;
                }
                npc.pos = (Vec3::from(prev)
                    + (Vec3::from(wp) - Vec3::from(prev)).normalize_or_zero() * 8.44)
                    .into();
                apply_npc_live_steering(Hybrid, &mut npc, prev, &mut phys, &[]);
            }
            assert!(
                Vec3::from(npc.pos).distance(wp.into()) < 36.,
                "{cell}: {:?}",
                npc.pos
            );
            continue;
        }
        phys.player = Some(phys.world.add_character(0, default(), pos));
        let id = FormId(if world == 0 { 0x7078d } else { 0x71daa });
        assert!(cache
            .route_in_space_in_subspaces(space, pos, to, &mut phys, &[], 24000, sub)
            .is_err());
        assert_eq!(
            sim.forms.sig(sim.refs.get(id).unwrap().base),
            Some(*b"ACTI")
        );
        let approach = interaction_approach(&mut phys, &grid, start, goal, id, 100.)
            .unwrap_or_else(|| panic!("no supported interaction stance in {cell}"));
        let eye = (Vec3::from(approach.pos) + Vec3::Z * 112.).to_array();
        assert!(
            crate::pilot::has_surface(&mut phys, id, eye, None),
            "{cell} {approach:?}"
        );
        assert_ne!(approach.pos, goal.pos);
        assert!(interaction_approach(&mut phys, &grid, start, goal, FormId(123), 100.).is_none());
        let path = crate::pilot::route_for_mode(
            Hybrid,
            &grid,
            start,
            approach,
            &params,
            &nav,
            &mut phys,
            Some(&mut cache),
            &[],
        );
        if world == 0 {
            let route = path.unwrap().0;
            assert_eq!(
                route.legs.last().unwrap().points.last(),
                Some(&approach.pos)
            );
        } else {
            assert!(path.is_err(), "closed platform must stay inaccessible");
            let top = [864.1954, 1601.6921, 3210.];
            cache
                .route_in_space_in_subspaces(space, top, approach.pos, &mut phys, &[], 24000, sub)
                .unwrap();
        }
    }
}
#[test]
fn t114_collision_controls() {
    use nvf_play::phys::cells::{PhysCell, Space as Active};
    for base in [0x1100, 0x07002200] {
        let mut phys = PhysState::default();
        phys.world =
            nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        phys.reset(Active::Interior(base));
        phys.cells.insert(PhysCell::Interior(base), default());
        let space = Space::Interior(base);
        let grid = PathGrids::default();
        let from = Place {
            space,
            pos: [-160., 0., 0.],
        };
        let goal = Place {
            space,
            pos: [0., 0., 48.],
        };
        let id = fnv_sim::FormId(base + 1);
        let stand = |p: &mut PhysState| interaction_approach(p, &grid, from, goal, id, 100.);
        assert!(phys
            .world
            .add_static_box(id.0, [0., 0., 40.], [10., 10., 16.]));
        phys.world.update_queries();
        assert!(stand(&mut phys).is_none(), "void");
        assert!(phys
            .world
            .add_static_box(base + 2, [0., 0., -4.], [300., 300., 4.]));
        phys.world.update_queries();
        let on = stand(&mut phys).unwrap();
        assert!(on.pos[0] < -30. && on.pos[2].abs() < 1.);
        // A solid enclosure leaves no reachable interaction surface.
        for (j, x) in [-17., 17.].into_iter().enumerate() {
            assert!(phys
                .world
                .add_static_box(base + 3 + j as u32, [x, 0., 75.], [2., 30., 75.]));
            assert!(phys
                .world
                .add_static_box(base + 5 + j as u32, [0., x, 75.], [30., 2., 75.]));
        }
        phys.world.update_queries();
        assert!(stand(&mut phys).is_none());
        phys.cells.clear();
        assert!(stand(&mut phys).is_none());
    }
}

#[test]
fn t114_wall_escape_never_crosses_a_wall_or_locked_door() {
    for id in [0x1200, 0x06001100] {
        let mut p = PhysState::default();
        p.world = nvf_play::phys::deferred::DeferredWorld::new(fnv_phys::PhysWorld::new(default()));
        p.reset(nvf_play::phys::cells::Space::Interior(id + 9));
        assert!(p.world.add_static_box(id, [0., 0., -4.], [160., 160., 4.]));
        assert!(p
            .world
            .add_static_box(id + 1, [22., 0., 80.], [2., 140., 80.]));
        p.world.update_queries();
        let step = |p: &mut PhysState, x, doors: &[u32]| {
            crate::locomotion::step_npc_swept(p, [0.; 3], [x, 0., 0.], 22., 128., &[], doors)
        };
        assert!(step(&mut p, 8., &[]).blocked);
        assert!(step(&mut p, 60., &[]).blocked);
        assert!(step(&mut p, -8., &[id + 1]).blocked);
        assert!(step(&mut p, -8., &[]).pos[0] < -7.);
        assert!(p
            .world
            .add_static_box(id + 2, [-27., 0., 80.], [2., 140., 80.]));
        p.world.update_queries();
        assert!(step(&mut p, -8., &[]).blocked);
    }
}
