//! Keep a fixed window of exchange controls, including their click observers.
//! Changing focus only repaints selection. A new window rebinds the inputs
//! and columns together before the next pointer event.
use super::live_submenus::{ActiveOblivionSubmenu, OblivionSubmenuOverlay, SubmenuAction};
use super::submenus::{
    BsaImgSlot, ContainerItemRow as Item, ContainerSection as Section, SackAction,
};
use super::*;
use crate::oblivion_draw_hooks::menu_hook::OblivionMenuCmdBtn;
use style::{SerifLabel, INK_DARK};

#[derive(Component)]
pub(super) struct WindowRows {
    items: Vec<Item>,
    visible: usize,
    selected: usize,
    barter: bool,
}

#[derive(Component)]
pub(super) struct Slot {
    offset: usize,
    heading: Entity,
    title: Entity,
}

#[derive(Component)]
pub(super) struct Column(pub usize);
#[derive(Component)]
pub(super) struct Icon;
#[derive(Component)]
pub(super) struct Tip;

pub(super) fn register(
    p: &mut ChildSpawnerCommands,
    items: &[Item],
    visible: usize,
    selected: usize,
    barter: bool,
) {
    p.spawn((
        WindowRows {
            items: items.to_vec(),
            visible,
            selected,
            barter,
        },
        Node {
            display: Display::None,
            ..default()
        },
    ));
}

pub(super) fn slot(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    items: &[Item],
    i: usize,
    start: usize,
) -> Slot {
    let mut title = None;
    let section = items[i].section;
    let heading = p
        .spawn(Node {
            display: display(i == start || items[i - 1].section != section),
            width: percent(100),
            flex_shrink: 0.,
            ..default()
        })
        .with_children(|h| {
            title = Some(style::spawn_bsa_inv_header(
                h,
                bsa,
                section.header_path(),
                section.label(),
                &[
                    paths::INV_SMALL_VALUE,
                    paths::INV_SMALL_WEIGHT,
                    paths::INV_SMALL_DAMAGE,
                    paths::INV_SMALL_HEALTH,
                ],
            ));
        })
        .id();
    Slot {
        offset: i - start,
        heading,
        title: title.expect("header spawned"),
    }
}

fn display(show: bool) -> Display {
    if show {
        Display::Flex
    } else {
        Display::None
    }
}
fn icon_path(row: &Item) -> String {
    row.icon_raw
        .as_deref()
        .map(assets::normalize_icon_path)
        .unwrap_or_else(|| row.section.fallback_icon().to_owned())
}
fn label(row: &Item) -> String {
    if row.count > 1 {
        format!("{} ({})", row.name, row.count)
    } else {
        row.name.clone()
    }
}
pub(super) fn columns(row: &Item) -> [String; 4] {
    [
        row.value.to_string(),
        format!("{:.1}", row.weight),
        row.power.map_or_else(String::new, |v| v.to_string()),
        row.condition.map_or_else(String::new, |v| v.to_string()),
    ]
}
fn image_slot(path: String) -> BsaImgSlot {
    BsaImgSlot {
        path,
        fallbacks: Vec::new(),
        tint: Color::WHITE,
    }
}
fn icon(p: &mut ChildSpawnerCommands, size: f32, path: String) {
    p.spawn((
        Icon,
        Node {
            width: px(size),
            height: px(size),
            flex_shrink: 0.,
            ..default()
        },
        image_slot(path),
        Pickable::IGNORE,
    ));
    p.commands().queue(submenus::hydrate_bsa_img_slots);
}
pub(super) fn name(p: &mut ChildSpawnerCommands, item: &Item, barter: bool) {
    icon(p, if barter { 28. } else { 26. }, icon_path(item));
    p.spawn((
        Column(4),
        body_text(label(item), if barter { 14. } else { 13.5 }, INK_DARK),
        Pickable::IGNORE,
    ));
}
fn tip_icon(s: Section) -> String {
    match s {
        Section::Weapons => paths::INV_SMALL_DAMAGE,
        Section::Armor => paths::INV_SMALL_ARMOR,
        Section::Alchemy => paths::INV_SMALL_HEALTH,
        Section::Misc => paths::INV_SMALL_VALUE,
    }
    .to_owned()
}
pub(super) fn tip(p: &mut ChildSpawnerCommands, section: Section) {
    p.spawn((
        Tip,
        Node {
            align_items: AlignItems::Center,
            column_gap: px(6),
            ..default()
        },
    ))
    .with_children(|r| {
        icon(r, 18., tip_icon(section));
        r.spawn(body_text(section.label(), 13., INK_DARK));
    });
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(super) fn refresh(
    mut commands: Commands,
    active: Option<Res<ActiveMenu>>,
    overlay: Option<Res<OblivionSubmenuOverlay>>,
    mut views: Query<&mut WindowRows>,
    mut slots: Query<(
        Entity,
        &Slot,
        &mut BorderColor,
        &mut BackgroundColor,
        Option<&mut SackAction>,
        Option<&mut SubmenuAction>,
        Option<&mut OblivionMenuCmdBtn>,
    )>,
    tips: Query<(Entity, &ChildOf), With<Tip>>,
    mut nodes: Query<&mut Node>,
    children: Query<&Children>,
    mut labels: Query<(&mut SerifLabel, Option<&Column>)>,
    icons: Query<(), With<Icon>>,
    mut rails: Query<&mut list_scroll::Rail>,
    thumbs: Query<Entity, With<retained::Thumb>>,
) {
    let Ok(mut view) = views.single_mut() else {
        return;
    };
    let selected = match overlay.as_deref().and_then(|o| o.active.as_ref()) {
        Some(ActiveOblivionSubmenu::Barter(b)) => b.selected,
        _ => {
            let Some(m) = active.as_deref().and_then(|m| m.0.as_ref()) else {
                return;
            };
            m.selected[m.focus as usize]
        }
    }
    .min(view.items.len().saturating_sub(1));
    if view.items.is_empty() || selected == view.selected {
        return;
    }
    let old = view.selected;
    view.selected = selected;
    let start = (selected + 1).saturating_sub(view.visible);
    let prev = (old + 1).saturating_sub(view.visible);
    let mut reload = false;
    let mut rebind = |e: Entity, path: String| {
        commands
            .entity(e)
            .remove::<ImageNode>()
            .insert(image_slot(path));
        reload = true;
    };
    for (entity, slot, mut border, mut bg, sack, service, cmd) in &mut slots {
        let i = start + slot.offset;
        let Some(item) = view.items.get(i) else {
            continue;
        };
        let on = i == selected;
        nodes.get_mut(entity).unwrap().border = UiRect::all(px(if on { 1.5 } else { 0. }));
        *border = BorderColor::all(if !on {
            Color::NONE
        } else if view.barter {
            Color::srgb(0.45, 0.34, 0.18)
        } else {
            Color::srgb(0.45, 0.25, 0.09)
        });
        bg.0 = if !on {
            Color::NONE
        } else if view.barter {
            Color::srgba(0.98, 0.96, 0.90, 0.92)
        } else {
            Color::srgba(0.99, 0.96, 0.86, 0.88)
        };
        if start == prev {
            continue;
        }
        if let Some(mut action) = sack {
            if let SackAction::Row(_, index) = &mut *action {
                *index = i;
            }
        }
        if let Some(mut action) = service {
            *action = SubmenuAction::BarterSelect(i);
        }
        if let Some(mut action) = cmd {
            if let Command::Select(_, index) = &mut action.0 {
                *index = i;
            }
        }
        nodes.get_mut(slot.heading).unwrap().display =
            display(i == start || view.items[i - 1].section != item.section);
        let (mut title, _) = labels.get_mut(slot.title).unwrap();
        if title.text != item.section.label() {
            title.text = item.section.label().to_owned();
        }
        let cols = columns(item);
        for e in children.iter_descendants(entity) {
            if let Ok((mut text, Some(col))) = labels.get_mut(e) {
                let next = cols.get(col.0).cloned().unwrap_or_else(|| label(item));
                if text.text != next {
                    text.text = next;
                }
            } else if icons.contains(e)
                && icon_path(item) != icon_path(&view.items[prev + slot.offset])
            {
                rebind(e, icon_path(item));
            }
        }
    }
    for (e, parent) in &tips {
        nodes.get_mut(parent.parent()).unwrap().top = px(64. + (selected - start) as f32 * 44.);
        let section = view.items[selected].section;
        if view.items[old].section != section {
            for child in children.iter_descendants(e) {
                if let Ok((mut text, _)) = labels.get_mut(child) {
                    text.text = section.label().to_owned();
                }
                if icons.contains(child) {
                    rebind(child, tip_icon(section));
                }
            }
        }
    }
    if reload {
        commands.queue(submenus::hydrate_bsa_img_slots);
    }
    if let Ok(mut rail) = rails.single_mut() {
        rail.start = start;
        for e in &thumbs {
            nodes.get_mut(e).unwrap().top = percent(
                100. * (1. - rail.thumb) * start as f32
                    / rail.total.saturating_sub(rail.visible).max(1) as f32,
            );
        }
    }
}

#[cfg(test)]
#[test]
fn t100_exchange_scroll_rebinds_the_visible_stack_without_replacing_controls() {
    use crate::test_fixtures::{base, placed};
    use fnv_sim::forms::{ActorBase, BaseData};
    use nvf_play::menu::model::MenuModel;
    let mut forms = fnv_sim::FormStore::default();
    let holder = FormId(772);
    let owner = FormId(770);
    for id in [owner, FormId::PLAYER_BASE] {
        forms.bases.insert(
            id,
            base(
                id.0,
                Some("Sac"),
                BaseData::Actor(ActorBase {
                    entries: vec![],
                    attributes: None,
                }),
            ),
        );
    }
    let mut refs = fnv_sim::RefTable::default();
    refs.refs.insert(holder, placed(holder.0, owner.0, 7));
    let mut sim = fnv_sim::World::new(&forms, &refs, default());
    for barter in [false, true] {
        let mut app = App::new();
        style::identity_tests::bitmap(&mut app);
        app.add_systems(Update, refresh);
        let mut menu = MenuModel::open_container(&mut sim, holder).unwrap();
        menu.selected = [0; 2];
        app.insert_resource(ActiveMenu(Some(menu)));
        let items = (0..30)
            .map(|i| Item {
                name: format!("Lot {i}"),
                count: 1,
                section: if i < 16 {
                    Section::Weapons
                } else {
                    Section::Armor
                },
                ..default()
            })
            .collect();
        let w = app.world_mut();
        w.commands().spawn_empty().with_children(|p| {
            if barter {
                submenus::spawn_barter_menu_bsa(
                    p,
                    &default(),
                    &default(),
                    &submenus::BarterMenuView { items, ..default() },
                );
            } else {
                submenus::spawn_container_menu_bsa(
                    p,
                    &default(),
                    &default(),
                    &submenus::ContainerMenuView { items, ..default() },
                );
            }
        });
        w.flush();
        app.update();
        let before = style::identity_tests::unchanged(app.world_mut());
        app.world_mut()
            .resource_mut::<ActiveMenu>()
            .0
            .as_mut()
            .unwrap()
            .selected = [22; 2];
        app.update();
        let w = app.world_mut();
        style::identity_tests::check(w, before);
        assert!(w.query::<&SerifLabel>().iter(w).any(|t| t.text == "Lot 22"));
        if barter {
            assert!(w
                .query::<&SubmenuAction>()
                .iter(w)
                .any(|x| matches!(x, SubmenuAction::BarterSelect(22))));
        } else {
            assert!(w
                .query::<&SackAction>()
                .iter(w)
                .any(|x| matches!(x, SackAction::Row(_, 22))));
        }
    }
}
