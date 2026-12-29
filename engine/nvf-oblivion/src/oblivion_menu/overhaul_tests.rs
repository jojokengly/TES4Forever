use super::*;
#[test]
fn t90_installed() {
    let Ok(root) = std::env::var("NVF_OBLIVION_DATA") else {
        return;
    };
    let plugins = Box::leak(Box::new([fnv_esm::Plugin::open(
        &std::path::Path::new(&root).join("Data/Oblivion.esm"),
    )
    .unwrap()]));
    let lo = Box::leak(Box::new(fnv_esm::LoadOrder::new(plugins).unwrap()));
    let schema = Box::leak(Box::new(
        fnv_esm::Schema::load_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion"))
            .unwrap(),
    ));
    let index = Box::leak(Box::new(fnv_world::WorldIndex::build(lo, schema)));
    let sim = nvf_play::sim::SimState::new_with_mod_roots(lo, schema, index, &[]);
    let markers = nvf_play::pipboy::data::read::markers(lo, schema, sim.refs);
    let child = index
        .worldspaces
        .values()
        .find(|w| w.edid.as_deref() == Some("ICMarketDistrict"))
        .unwrap();
    let root = map_context::parent(sim.refs, child.form_id, |id| {
        nvf_play::pipboy::data::read::world_map(lo, schema, id).is_some()
    });
    assert_ne!(child.form_id, root);
    assert!(journal_map::resolve_world_map_metadata(lo, schema, root).is_some());
    assert!(markers.iter().filter(|m| m.world == root).count() > 1);
    let play = nvf_play::PlayWorld(nvf_play::PlayData {
        lo,
        schema,
        index,
        world: child.form_id,
        interior: None,
        eye: [0.; 3],
        heading_deg: 0.,
        pitch_deg: 0.,
        auto_walk: 0.,
        start_at_cell_spot: false,
        packages: false,
    });
    let (cell, (_, pos)) = sim
        .refs
        .by_cell
        .keys()
        .filter(|&&c| sim.refs.world_of(c).is_none())
        .find_map(|&c| {
            let dest = map_context::exit(sim.refs, c, None)?;
            (dest.0 == child.form_id).then_some((c, dest))
        })
        .expect("building opening to the district");
    let map = nvf_play::pipboy::data::read::world_map(lo, schema, root).unwrap();
    let expected = journal_map::oblivion_map_uv(&map, pos[0], pos[1]);
    let inside = nvf_play::Location {
        world: 0,
        interior: Some(cell.0),
    };
    let snap = journal_map::read_snapshot(None, Some(&sim), Some(&play), Some(&inside), None, None, None);
    assert!(snap.in_interior && snap.markers.len() > 1);
    assert_eq!([snap.player_u, snap.player_v], expected);
    let outside = nvf_play::Location {
        world: child.form_id,
        interior: None,
    };
    let district = journal_map::read_snapshot(None, Some(&sim), Some(&play), Some(&outside), None, None, None);
    assert!(district.world_map_path.is_some());
    assert_eq!(district.world_map_path, snap.world_map_path);
    assert_eq!(district.markers.len(), snap.markers.len());
}
#[test]
fn t90_inventory_families() {
    use fnv_sim::forms::ItemKind::*;
    for k in [Ingredient, Apparatus] {
        assert!(InvCategory::AlchemyPotions.matches(Some(k)));
    }
    for k in [SoulGem, SigilStone, Book, Key, Light] {
        assert!(InvCategory::MiscKeys.matches(Some(k)));
    }
}

#[test]
fn t90_nested_exit_and_parent_override() {
    use crate::test_fixtures::placed;
    for prefix in [0x03000000, 0x1e000000] {
        let id = |n: u32| FormId(prefix + n);
        let mut refs = fnv_sim::RefTable::default();
        for (src, dst, from, to) in [(10, 11, 1, 2), (12, 13, 2, 3), (14, 15, 2, 3)] {
            let mut a = placed(id(src).0, 0, id(from).0);
            a.teleport = Some(fnv_sim::refs::Teleport {
                door: id(dst),
                pos: [src as f32; 3],
                rot: [0.; 3],
                no_alarm: false,
            });
            let mut b = placed(id(dst).0, 0, id(to).0);
            b.pos = [dst as f32; 3];
            refs.by_cell.entry(id(from)).or_default().push(id(src));
            refs.refs.insert(a.id, a);
            refs.refs.insert(b.id, b);
        }
        assert!(map_context::exit(&refs, id(1), None).is_none());
        refs.cell_world.insert(id(3), id(4));
        assert_eq!(map_context::exit(&refs, id(1), None), Some((id(4).0, [12.; 3])));
        assert_eq!(map_context::exit(&refs, id(1), Some(id(15))), Some((id(4).0, [15.; 3])));
        refs.world_parents.insert(id(4), id(5));
        refs.world_parents.insert(id(5), id(6));
        assert_eq!(map_context::parent(&refs, id(4).0, |_| true), id(6).0);
        refs.world_parents.insert(id(5), id(7));
        assert_eq!(map_context::parent(&refs, id(4).0, |_| true), id(7).0);
        refs.world_parents.insert(id(7), id(4));
        assert_eq!(map_context::parent(&refs, id(4).0, |v| v == id(5).0), id(5).0);
    }
}

#[test]
fn t90_world_zoom_retains_canvas_and_labels() {
    use bevy::input::mouse::{MouseMotion, MouseScrollUnit, MouseWheel};
    let mut app = App::new();
    app.insert_resource(OblivionMenuState {
        tab: OblivionTab::JournalMap,
        world_map_zoom: 1.,
        ..default()
    })
    .init_resource::<ButtonInput<KeyCode>>()
    .init_resource::<ButtonInput<MouseButton>>()
    .add_message::<MouseMotion>()
    .add_message::<MouseWheel>()
    .add_systems(Update, (journal_map::handle_map_pan_zoom, map_context::refresh).chain());
    let world = app.world_mut();
    let root = world.spawn((journal_map::MapInteractiveCanvas, Node::default())).id();
    let layer = world
        .spawn((map_context::Layer::new(&default()), Node::default(), ChildOf(root)))
        .id();
    let label = world
        .spawn((
            map_context::Zoom::new("100%", 100),
            body_text("", 12., INK_MUTED),
            ChildOf(root),
        ))
        .id();
    let pin = world
        .spawn((map_context::Anchor(0.53, 0.52, false), Node::default(), ChildOf(root)))
        .id();
    app.update();
    let width = app.world().get::<Node>(layer).unwrap().width;
    let left = app.world().get::<Node>(pin).unwrap().left;
    app.world_mut().write_message(MouseWheel {
        unit: MouseScrollUnit::Line,
        x: 0.,
        y: 1.,
        window: root,
        phase: bevy::input::touch::TouchPhase::Moved,
    });
    app.update();
    let world = app.world();
    assert_eq!(world.resource::<OblivionMenuState>().revision, 0);
    assert_ne!(world.get::<Node>(layer).unwrap().width, width);
    assert_ne!(world.get::<Node>(pin).unwrap().left, left);
    assert_eq!(world.get::<style::SerifLabel>(label).unwrap().text, "115%");
    assert!(world.get::<Node>(root).is_some());
}

#[test]
fn t90_popup_covers_full_card() {
    let mut app = App::new();
    app.init_resource::<Assets<Image>>()
        .add_systems(Startup, |mut commands: Commands| {
            for popup in [
                nvf_play::pipboy::data::travel::Popup::travel(1, "Voyager ?".into()),
                nvf_play::pipboy::data::travel::Popup::refused("Indisponible".into()),
            ] {
                commands
                    .spawn(Node::default())
                    .with_children(|p| journal_map::spawn_fast_travel_popup_bsa(p, &popup, &default(), &default()));
            }
        });
    app.update();
    let w = app.world_mut();
    let mut cards = 0;
    for (node, children) in w.query::<(&Node, &Children)>().iter(w) {
        if node.width != Val::Px(460.) {
            continue;
        }
        cards += 1;
        let clip = children[0];
        let bg = w.get::<Node>(clip).unwrap();
        assert_eq!(
            (bg.width, bg.height, bg.overflow),
            (Val::Percent(100.), Val::Percent(100.), Overflow::clip())
        );
        let inner = w.get::<Node>(w.get::<Children>(clip).unwrap()[0]).unwrap();
        assert!(matches!(inner.width,Val::Percent(n) if n*0.694>=99.99));
        assert!(matches!(inner.height,Val::Percent(n) if n*0.759>=99.99));
    }
    assert_eq!(cards, 2);
}

#[test]
fn t90_live_journal_wheel_keeps_root_in_both_layouts() {
    use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
    let old = assets::current_ui_layout();
    let old_tab = journal_map::current_journal_sub_tab();
    journal_map::set_journal_sub_tab(journal_map::JournalSubTab::WorldMap);
    for layout in [OblivionUiLayout::Classic, OblivionUiLayout::Remastered] {
        assets::set_ui_layout(layout);
        let mut app=journal_app();
        for (tab, local) in [(OblivionTab::Inventory, false), (OblivionTab::JournalMap, false), (OblivionTab::JournalMap, true)] {
            let mut st = app.world_mut().resource_mut::<OblivionMenuState>();
            st.set_tab(tab);
            if local {
                st.map_mode = MapMode::Local;
                journal_map::set_journal_sub_tab(journal_map::JournalSubTab::LocalMap);
                st.bump();
            } else {
                journal_map::set_journal_sub_tab(journal_map::JournalSubTab::WorldMap);
            }
            app.update();
            let w = app.world_mut();
            if tab == OblivionTab::Inventory {
                let mut size = w
                    .query_filtered::<&mut ComputedNode, With<retained::View>>()
                    .single_mut(w)
                    .unwrap();
                size.size = Vec2::new(550., 620.);
                size.inverse_scale_factor = 1.;
            }
            app.update();
            let w = app.world_mut();
            if tab == OblivionTab::Inventory {
                assert!(w
                    .query::<&style::SerifLabel>()
                    .iter(w)
                    .any(|label| label.text == "Armes"));
            }
            let root = w
                .query_filtered::<Entity, With<OblivionJournalRoot>>()
                .single(w)
                .unwrap();
            let labels: Vec<_> = w.query_filtered::<Entity, With<style::SerifLabel>>().iter(w).collect();
            let state = w.resource::<OblivionMenuState>();
            let before = (state.inv_selected, state.world_map_zoom, state.local_map_zoom);
            let runs = style::identity_tests::unchanged(w);
            w.write_message(MouseWheel {
                unit: MouseScrollUnit::Line,
                x: 0.,
                y: if tab == OblivionTab::Inventory { -1. } else { 1. },
                window: root,
                phase: bevy::input::touch::TouchPhase::Moved,
            });
            app.update();
            let w = app.world();
            assert!(w.get::<OblivionJournalRoot>(root).is_some());
            assert!(labels.iter().all(|&e| w.get::<style::SerifLabel>(e).is_some()));
            let state = w.resource::<OblivionMenuState>();
            assert_ne!(before, (state.inv_selected, state.world_map_zoom, state.local_map_zoom));
            style::identity_tests::check(app.world_mut(), runs);
        }
    }
    assets::set_ui_layout(old);
    journal_map::set_journal_sub_tab(old_tab);
}

#[test]
fn t90_exchange_selection_follows_the_grouped_stack() {
    use crate::test_fixtures::{base, item, placed};
    use fnv_sim::forms::{ActorBase, BaseData, ItemKind};
    use nvf_play::menu::model::MenuModel;
    let previous = nvf_assets::data::oblivion_game();
    let mut forms = fnv_sim::FormStore::default();
    let actor = FormId(700);
    for id in [FormId::PLAYER_BASE, actor] {
        forms.bases.insert(
            id,
            base(
                id.0,
                Some("Voyageur"),
                BaseData::Actor(ActorBase {
                    entries: vec![],
                    attributes: None,
                }),
            ),
        );
    }
    let mut refs = fnv_sim::RefTable::default();
    let holder = FormId(701);
    refs.refs.insert(holder, placed(holder.0, actor.0, 6));
    for (id, kind, name) in [
        (711, ItemKind::Misc, "A"),
        (735, ItemKind::Weapon, "Z"),
        (789, ItemKind::Ingredient, "B"),
    ] {
        forms.bases.insert(FormId(id), base(id, Some(name), item(kind)));
    }
    let mut world = fnv_sim::World::new(&forms, &refs, default());
    for id in [711, 735, 789] {
        world.add_item(holder, FormId(id), 1).unwrap();
    }
    let order = |menu: &MenuModel| {
        menu.list(Side::Container)
            .rows
            .iter()
            .map(|row| row.item.0)
            .collect::<Vec<_>>()
    };
    nvf_assets::data::set_oblivion_game(false);
    let other = MenuModel::open_container(&mut world, holder).unwrap();
    nvf_assets::data::set_oblivion_game(true);
    let mut menu = MenuModel::open_container(&mut world, holder).unwrap();
    let grouped = order(&menu);
    menu.apply(&mut world, Command::Hover(Side::Container, 1));
    menu.apply(&mut world, Command::Select(Side::Container, 1));
    nvf_assets::data::set_oblivion_game(previous);
    assert_eq!(order(&other), [711, 789, 735]);
    assert_eq!(grouped, [735, 789, 711]);
    assert_eq!(world.item_count(FormId::PLAYER_REF, FormId(789)).unwrap(), 1);
    assert_eq!(world.item_count(holder, FormId(711)).unwrap(), 1);
}

fn journal_app() -> App {
    use crate::test_fixtures::{base, item};
    use bevy::input::mouse::{MouseMotion, MouseWheel};
    use fnv_sim::forms::{ActorBase, BaseData, ItemKind};
    use nvf_play::menu::model::MenuModel;
    let mut forms = fnv_sim::FormStore::default();
    let actor = FormId::PLAYER_BASE;
    forms.bases.insert(
        actor,
        base(
            actor.0,
            Some("Marcheur"),
            BaseData::Actor(ActorBase {
                entries: vec![],
                attributes: None,
            }),
        ),
    );
    forms.sigs.insert(actor, *b"NPC_");
    forms.settings.insert(
        "sweapons".into(),
        fnv_sim::settings::Setting::Str("Armes".into()),
    );
    let ids: Vec<_> = (0..45).map(|n| FormId(0x04002000 + n)).collect();
    for id in &ids {
        forms.bases.insert(
            *id,
            base(
                id.0,
                Some(&format!("Lame {}", id.0)),
                item(ItemKind::Weapon),
            ),
        );
        forms.sigs.insert(*id, *b"WEAP");
    }
    let forms = Box::leak(Box::new(forms));
    let refs = Box::leak(Box::new(fnv_sim::RefTable::default()));
    let mut world = fnv_sim::World::new(forms, refs, default());
    for id in ids {
        world.add_item(FormId::PLAYER_REF, id, 1).unwrap();
    }
    let menu = MenuModel::open_inventory(&mut world).unwrap();
    let mut app = App::new();
    app.insert_resource(nvf_play::sim::SimState { forms, refs, world })
        .insert_resource(ActiveMenu(Some(menu)))
        .insert_resource(OblivionMenuState {
            tab: OblivionTab::Inventory,
            ..default()
        })
        .init_resource::<OblivionMenuCache>()
        .init_resource::<OblivionUiKit>()
        .init_resource::<OblivionBsaAssets>()
        .init_resource::<OblivionUiSettings>()
        .init_resource::<HotkeyWheelState>()
        .init_resource::<PortraitOwner>()
        .init_resource::<journal_map::OblivionLocalMapCache>()
        .init_resource::<Assets<Image>>()
        .init_resource::<ButtonInput<MouseButton>>()
        .init_resource::<ButtonInput<KeyCode>>()
        .add_message::<MouseWheel>()
        .add_message::<MouseMotion>()
        .add_message::<MenuInput>()
        .add_systems(
            Update,
            (
                list_scroll::input,
                journal_map::handle_map_pan_zoom,
                draw_journal,
                map_context::refresh,
                retained::measure,
                retained::refresh,
            )
                .chain(),
        );
    style::identity_tests::bitmap(&mut app);

    app
}

#[test]
fn t106_category_and_sort_keep_chrome_glyphs() {
    use bevy::picking::{
        backend::HitData,
        events::Pointer,
        pointer::{Location, PointerButton, PointerId},
    };
    fn click(world: &mut World, entity: Entity) {
        world.trigger(PointerClick {
            entity,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: bevy::camera::NormalizedRenderTarget::None {
                        width: 1280,
                        height: 720,
                    },
                    position: Vec2::ZERO,
                },
            ),
            button: PointerButton::Primary,
            hit: HitData::new(entity, 0., None, None),
            duration: std::time::Duration::ZERO,
            count: 1,
        });
    }

    let old = assets::current_ui_layout();
    assets::set_ui_layout(OblivionUiLayout::Remastered);
    let mut app = journal_app();
    app.update();
    app.update();
    let w = app.world_mut();
    let root = w
        .query_filtered::<Entity, With<OblivionJournalRoot>>()
        .single(w)
        .unwrap();
    let metrics=w.query_filtered::<Entity,With<remastered::MetricLabel>>().iter(w).collect::<Vec<_>>();
    assert_eq!(metrics.len(),3);
    let mut before = style::identity_tests::unchanged(w);
    before.retain(|id, (s, _)| {
        metrics.contains(id) || matches!(
            s.as_str(),
            "Character"
                | "Inventory"
                | "Magic"
                | "Map"
                | "Quests"
                | "Help"
                | "System"
                | "Shortcuts"
                | "Equip / Use"
                | "Drop"
                | "Back"
        )
    });
    assert!(before.len() >= 11);
    assert!(before.values().all(|(_, glyphs)| !glyphs.is_empty()));
    let buttons: Vec<_> = w
        .query::<(Entity, &InvCategoryButton)>()
        .iter(w)
        .map(|(e, b)| (e, b.0))
        .collect();
    assert_eq!(buttons.len(), 5);
    let sort_ids=w.query_filtered::<Entity, With<remastered::RemSortButton>>().iter(w).collect::<Vec<_>>();
    assert!(!sort_ids.is_empty());
    let sort_labels=style::identity_tests::unchanged(w).into_iter().filter(|(_, (text,_))|matches!(text.as_str(),"A-Z"|"Z-A")).collect::<Vec<_>>();
    assert_eq!(sort_labels.len(),1);
    let retained_buttons = buttons.clone();
    for (e, cat) in buttons {
        app.world_mut()
            .entity_mut(e)
            .insert(nvf_play::ui_pointer::PointerState::Hovered);
        app.update();
        assert!(app.world().get::<OblivionJournalRoot>(root).is_some());
        click(app.world_mut(), e);
        app.update();
        let w = app.world_mut();
        assert_eq!(w.resource::<OblivionMenuState>().inv_category, cat);
        assert!(w.get::<OblivionJournalRoot>(root).is_some());
        let rendered=style::identity_tests::unchanged(w);
        for (entity,glyphs) in &sort_labels { assert_eq!(rendered.get(entity),Some(glyphs)); }
        for &sort in &sort_ids { assert!(w.get::<remastered::RemSortButton>(sort).is_some()); }
        for (button, cat) in &retained_buttons {
            assert_eq!(w.get::<InvCategoryButton>(*button).unwrap().0, *cat);
        }
        let after = style::identity_tests::unchanged(w);
        for (id, run) in &before {
            assert_eq!(after.get(id), Some(run));
        }
    }
    let w = app.world_mut();
    let sort = w
        .query_filtered::<Entity, With<remastered::RemSortButton>>()
        .iter(w)
        .next()
        .unwrap();
    click(w, sort);
    app.update();
    let after = style::identity_tests::unchanged(app.world_mut());
    for (id, run) in &before {
        assert_eq!(after.get(id), Some(run));
    }
    for tab in [
        OblivionTab::Stats,
        OblivionTab::Magic,
        OblivionTab::JournalMap,
        OblivionTab::Inventory,
    ] {
        app.world_mut()
            .resource_mut::<OblivionMenuState>()
            .set_tab(tab);
        app.update();
        let w = app.world_mut();
        assert!(w.get::<OblivionJournalRoot>(root).is_some());
        for (button, cat) in &retained_buttons {
            assert_eq!(w.get::<InvCategoryButton>(*button).unwrap().0, *cat);
        }
        let after = style::identity_tests::unchanged(w);
        for (id, run) in &before {
            assert_eq!(after.get(id), Some(run));
        }
    }
    assets::set_ui_layout(old);
}

#[test]
fn t141p2_selection_preserves_pool() {
    use bevy::picking::{
        backend::HitData,
        events::Pointer,
        pointer::{Location, PointerButton, PointerId},
    };
    fn click(world: &mut World, entity: Entity) {
        world.trigger(PointerClick {
            entity,
            pointer: Pointer::new(
                PointerId::Mouse,
                Location {
                    target: bevy::camera::NormalizedRenderTarget::None {
                        width: 1280,
                        height: 720,
                    },
                    position: Vec2::ZERO,
                },
            ),
            button: PointerButton::Primary,
            hit: HitData::new(entity, 0., None, None),
            duration: std::time::Duration::ZERO,
            count: 1,
        });
    }

    let old = assets::current_ui_layout();
    for layout in [OblivionUiLayout::Classic, OblivionUiLayout::Remastered] {
        assets::set_ui_layout(layout);
        let mut app = journal_app();
        app.add_message::<PlayOblivionUiSfx>()
            .add_message::<live_submenus::OpenOblivionSubmenu>()
            .add_message::<crate::oblivion_magic::OblivionPotionDrinkRequest>()
            .add_message::<crate::oblivion_magic::OblivionPoisonApplyRequest>();
        app.update();
        let w = app.world_mut();
        let view = w
            .query_filtered::<Entity, With<retained::View>>()
            .single(w)
            .unwrap();
        let mut size = w.get_mut::<ComputedNode>(view).unwrap();
        size.size = Vec2::new(550., 620.);
        size.inverse_scale_factor = 1.;
        app.update();
        app.update();
        let w = app.world_mut();
        if layout == OblivionUiLayout::Remastered {
            use bevy::input::mouse::{MouseScrollUnit, MouseWheel};
            let drawer = w.spawn((
                retained::Drawer,
                Node { overflow: Overflow::scroll_y(), ..default() },
                ComputedNode {
                    size: Vec2::new(420., 80.),
                    content_size: Vec2::new(420., 210.),
                    inverse_scale_factor: 1.,
                    ..default()
                },
                ScrollPosition::default(),
                bevy::ui::RelativeCursorPosition { cursor_over: true, ..default() },
            )).id();
            w.write_message(MouseWheel {
                unit: MouseScrollUnit::Line, x: 0., y: -1., window: view,
                phase: bevy::input::touch::TouchPhase::Moved,
            });
            app.update();
            assert_eq!(app.world().get::<ScrollPosition>(drawer).unwrap().y, 24.);
            assert_eq!(app.world().resource::<OblivionMenuState>().inv_selected, 0);
        }
        let w = app.world_mut();
        let revision = w.resource::<OblivionMenuState>().revision;
        let rows = w
            .query::<(Entity, &InvRowButton, &Node)>()
            .iter(w)
            .filter(|(_, _, n)| n.display != Display::None)
            .map(|(e, r, _)| (e, r.0, r.1))
            .collect::<Vec<_>>();
        let labels = w
            .query_filtered::<Entity, With<style::SerifLabel>>()
            .iter(w)
            .collect::<Vec<_>>();
        for idx in [2, 1, 3, 0] {
            let &(entity, _, item) = rows.iter().find(|r| r.1 == idx).unwrap();
            let w = app.world_mut();
            let before = style::identity_tests::unchanged(w);
            let ticks = rows
                .iter()
                .map(|(e, _, _)| w.entity(*e).get_ref::<Node>().unwrap().last_changed())
                .collect::<Vec<_>>();
            w.clear_trackers();
            click(w, entity);
            app.update();
            let w = app.world_mut();
            let state = w.resource::<OblivionMenuState>();
            assert_eq!(state.revision, revision);
            assert_eq!(state.selected_item_id, Some(item));
            assert!(
                matches!(&state.selected_item_entry,Some(HotkeyEntry::Item{id,..}) if *id==item)
            );
            assert!(w.get::<retained::View>(view).is_some());
            assert!(labels
                .iter()
                .all(|e| w.get::<style::SerifLabel>(*e).is_some()));
            style::identity_tests::check(w, before);
            for (&(e, i, id), tick) in rows.iter().zip(ticks) {
                let button = w.entity(e).get_ref::<InvRowButton>().unwrap();
                assert_eq!((button.0, button.1), (i, id));
                assert!(!button.is_changed());
                assert_eq!(w.entity(e).get_ref::<Node>().unwrap().last_changed(), tick);
            }
        }
        let &(entity, _, item) = rows.iter().find(|r| r.1 == 0).unwrap();
        let w = app.world_mut();
        // The selected row is still actionable, exactly once.
        click(w, entity);
        assert_eq!(w.resource::<OblivionMenuState>().revision, revision + 1);
        assert!(w
            .resource::<nvf_play::sim::SimState>()
            .world
            .peek(FormId::PLAYER_REF)
            .unwrap()
            .inventory
            .as_ref()
            .unwrap()
            .is_equipped(item));
        app.update();
        let w = app.world_mut();
        let view = w
            .query_filtered::<Entity, With<retained::View>>()
            .single(w)
            .unwrap();
        // Preserve structural invalidation when the total count is unchanged.
        let w = app.world_mut();
        let mut sim = w.resource_mut::<nvf_play::sim::SimState>();
        sim.world
            .remove_item(FormId::PLAYER_REF, rows[0].2, 1)
            .unwrap();
        sim.world
            .add_item(FormId::PLAYER_REF, rows[1].2, 1)
            .unwrap();
        app.update();
        assert!(app.world().get::<retained::View>(view).is_none());
    }
    assets::set_ui_layout(old);
}
