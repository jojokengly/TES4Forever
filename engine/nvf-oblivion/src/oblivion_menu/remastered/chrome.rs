//! Stable journal surround. Only the body and transient overlays are replaced.
use super::super::style::SerifLabel;
use super::*;

pub(in crate::oblivion_menu) struct Shell {
    pub(in crate::oblivion_menu) root: Entity,
    pub(in crate::oblivion_menu) overlays: Entity,
    pub(super) popup: Entity,
    pub(super) body: Option<Entity>,
    pub(super) footer: Option<Entity>,
    pub(super) metrics: Option<RemFooterMetrics>,
}

impl Shell {
    pub(in crate::oblivion_menu) fn new(commands: &mut Commands) -> Self {
        let node = || Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.),
            height: Val::Percent(100.),
            ..default()
        };
        let root = commands
            .spawn((
                super::super::OblivionJournalRoot,
                node(),
                GlobalZIndex(95),
                Name::new("Oblivion remastered journal"),
            ))
            .id();
        let overlays = commands
            .spawn((node(), ChildOf(root), ZIndex(10), Pickable::IGNORE))
            .id();
        let popup = commands
            .spawn((node(), ChildOf(root), ZIndex(15), Pickable::IGNORE))
            .id();
        Self {
            root,
            overlays,
            popup,
            body: None,
            footer: None,
            metrics: None,
        }
    }
}

#[derive(Component)]
pub(super) struct Frame;
#[derive(Component)]
pub(super) struct Details;
#[derive(Component)]
pub(super) struct Context(pub(super) RemNavTarget);

#[derive(Component, Clone, Copy, PartialEq)]
enum Category {
    Inventory(InvCategory),
    Stats(CharSubTab),
    Magic(MagicFilter),
    Map(MapMode),
    Quests(QuestFilter),
}

pub(super) fn strips(
    page: &mut ChildSpawnerCommands,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) {
    let mut add = |target, items: Vec<(Category, &str)>| {
        let icons: Vec<_> = items
            .into_iter()
            .map(|(c, path)| (c, bsa.get(path, data, images, formats)))
            .collect();
        spawn_subtab_strip(page, bsa, data, images, formats, target, |row| {
            for (cat, icon) in icons {
                let mut button = row.spawn((
                    cat,
                    Node {
                        flex_grow: 1.,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        ..default()
                    },
                    BorderColor::all(REM_RULE_LIGHT),
                    BackgroundColor(Color::NONE),
                    Pickable::default(),
                ));
                button.with_children(|b| spawn_subtab_icon_body(b, icon, false));
                match cat {
                    Category::Inventory(c) => {
                        button
                            .insert(InvCategoryButton(c))
                            .observe(super::super::on_inv_category_click);
                    }
                    Category::Stats(c) => {
                        button
                            .insert(RemCharSubTabButton(c))
                            .observe(on_char_subtab_click);
                    }
                    Category::Magic(c) => {
                        button
                            .insert(MagicFilterButton(c))
                            .observe(super::super::on_magic_filter_click);
                    }
                    Category::Map(c) => {
                        button
                            .insert(MapModeButton(c))
                            .observe(super::super::on_map_mode_click);
                    }
                    Category::Quests(c) => {
                        button
                            .insert(QuestFilterButton(c))
                            .observe(super::super::on_quest_filter_click);
                    }
                }
            }
        });
    };
    add(
        RemNavTarget::Inventory,
        InvCategory::ALL
            .into_iter()
            .map(|c| (Category::Inventory(c), inv_category_icon(c)))
            .collect(),
    );
    add(
        RemNavTarget::Stats,
        CharSubTab::ALL
            .into_iter()
            .map(|c| (Category::Stats(c), c.icon_path()))
            .collect(),
    );
    add(
        RemNavTarget::Magic,
        MagicFilter::ALL
            .into_iter()
            .map(|c| (Category::Magic(c), magic_filter_icon(c)))
            .collect(),
    );
    add(
        RemNavTarget::Map,
        vec![
            (Category::Map(MapMode::Local), paths::MAP_TAB_LOCAL),
            (Category::Map(MapMode::World), paths::MAP_TAB_WORLD),
        ],
    );
    add(
        RemNavTarget::Quests,
        QuestFilter::ALL
            .into_iter()
            .map(|c| (Category::Quests(c), quest_filter_icon(c)))
            .collect(),
    );
}

pub(super) fn sync(
    commands: &mut Commands,
    state: &OblivionMenuState,
    overlay: TopOverlay,
    focus: JournalFocus,
    details: bool,
    width: f32,
) {
    let active = match overlay {
        TopOverlay::Help => RemNavTarget::Help,
        TopOverlay::System => RemNavTarget::System,
        TopOverlay::None => match state.tab {
            OblivionTab::Stats => RemNavTarget::Stats,
            OblivionTab::Inventory => RemNavTarget::Inventory,
            OblivionTab::Magic => RemNavTarget::Magic,
            OblivionTab::JournalMap if focus == JournalFocus::Map => RemNavTarget::Map,
            OblivionTab::JournalMap => RemNavTarget::Quests,
        },
    };
    let selected = [
        Category::Inventory(state.inv_category),
        Category::Stats(current_char_subtab()),
        Category::Magic(state.magic_filter),
        Category::Map(state.map_mode),
        Category::Quests(state.quest_filter),
    ];
    let title = inv_category_title(state.inv_category);
    commands.queue(move |w: &mut World| {
        for mut label in w.query_filtered::<&mut SerifLabel, With<SortTitle>>().iter_mut(w) {
            if label.text != title {
                label.text = title.into();
            }
        }
        let sort = InvSortCol::from_u8(INV_SORT_COL.load(Ordering::Relaxed));
        let text = if INV_SORT_ASC.load(Ordering::Relaxed) {
            "A-Z"
        } else {
            "Z-A"
        };
        let mut icons = Vec::new();
        for (btn, mut node, mut border, mut bg, children) in w
            .query::<(
                &RemSortButton,
                &mut Node,
                &mut BorderColor,
                &mut BackgroundColor,
                &Children,
            )>()
            .iter_mut(w)
        {
            let on = btn.0 == sort;
            node.border = UiRect::all(px(if on { 1.4 } else { 0. }));
            *border = BorderColor::all(if on { REM_RULE_STRONG } else { Color::NONE });
            bg.0 = if on {
                Color::srgba(0.99, 0.97, 0.93, 0.80)
            } else {
                Color::NONE
            };
            icons.extend(children.iter().map(|id| (id, on, btn.0)));
        }
        for (id, on, col) in icons {
            if let Some(mut label) = w.get_mut::<SerifLabel>(id) {
                if col == InvSortCol::Name && label.text != text {
                    label.text = text.into();
                }
            }
            let icon = if col == InvSortCol::Power {
                w.get_resource::<OblivionBsaAssets>().and_then(|b| {
                    b.peek(if selected[0] == Category::Inventory(InvCategory::Weapons) {
                        paths::INV_SMALL_DAMAGE
                    } else {
                        paths::INV_SMALL_ARMOR
                    })
                })
            } else {
                None
            };
            if let Some(mut img) = w.get_mut::<ImageNode>(id) {
                if let Some(icon) = icon {
                    img.image = icon;
                }
                img.color = if on {
                    Color::srgb(0.18, 0.12, 0.08)
                } else {
                    Color::srgba(0.32, 0.24, 0.16, 0.65)
                };
            }
        }
        for mut node in w.query_filtered::<&mut Node, With<Frame>>().iter_mut(w) {
            node.width = Val::Percent(width);
        }
        for (context, mut node) in w.query::<(&Context, &mut Node)>().iter_mut(w) {
            node.display = if context.0 == active {
                Display::Flex
            } else {
                Display::None
            };
        }
        for mut label in w.query_filtered::<&mut SerifLabel, With<Details>>().iter_mut(w) {
            let text = if details { "Hide Details" } else { "Show Details" };
            if label.text != text {
                label.text = text.into();
            }
        }
        let mut labels = Vec::new();
        for (btn, mut node, mut border, children) in w
            .query::<(&RemNavButton, &mut Node, &mut BorderColor, &Children)>()
            .iter_mut(w)
        {
            let on = btn.0 == active;
            node.border = UiRect::bottom(Val::Px(if on { 2. } else { 0. }));
            *border = BorderColor::all(if on { REM_GOLD_RULE } else { Color::NONE });
            labels.extend(children.iter().map(|e| (e, on)));
        }
        for (e, on) in labels {
            if let Some(mut label) = w.get_mut::<SerifLabel>(e) {
                let color = if on { REM_NAV_ACTIVE } else { REM_NAV_INACTIVE };
                if label.color != color {
                    label.color = color;
                }
            }
        }
        let mut icons = Vec::new();
        for (cat, mut node, mut border, mut bg, children) in w
            .query::<(
                &Category,
                &mut Node,
                &mut BorderColor,
                &mut BackgroundColor,
                Option<&Children>,
            )>()
            .iter_mut(w)
        {
            let on = selected.contains(cat);
            let edge = Val::Px(if on { 1. } else { 0. });
            node.border = UiRect {
                left: edge,
                right: edge,
                top: edge,
                bottom: Val::Px(if on { 0. } else { 1. }),
            };
            *border = BorderColor::all(if on { REM_RULE_STRONG } else { REM_RULE_LIGHT });
            bg.0 = if on { REM_SUBTAB_ACTIVE_BG } else { Color::NONE };
            if let Some(children) = children {
                icons.extend(children.iter().map(|e| (e, on)));
            }
        }
        for (e, on) in icons {
            if let Some(mut image) = w.get_mut::<ImageNode>(e) {
                image.color = Color::WHITE.with_alpha(if on { 1. } else { 0.67 });
            }
            if let Some(mut node) = w.get_mut::<Node>(e) {
                let size = Val::Px(if on { 36. } else { 32. });
                node.width = size;
                node.height = size;
            }
        }
    });
}
