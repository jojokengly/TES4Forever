//! Journal list scrolling changes the visible rows, not the book or dock.
use super::*;
use style::SerifLabel;

#[derive(Component)]
pub(super) struct ListRow(pub usize);
#[derive(Component)]
pub(super) enum SpellInfo {
    Title,
    Summary,
    School,
    Cost,
    Status,
    Effect(usize),
}
#[derive(Component)]
pub(super) struct EffectSlot(pub usize);
#[derive(Component)]
pub(super) struct Warning;
#[derive(Component)]
pub(super) struct Spells(pub magic::MagicSnapshot);

pub(super) fn install(app: &mut App) {
    app.add_systems(
        PostUpdate,
        (refresh, refresh_quests)
            .before(style::draw_serif_labels)
            .run_if(is_oblivion),
    );
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn refresh(
    mut state: ResMut<OblivionMenuState>,
    mut rails: Query<(Entity, &mut list_scroll::Rail)>,
    mut rows: Query<
        (
            &ListRow,
            &mut Node,
            &mut BackgroundColor,
            Option<&SpellRowButton>,
            Option<&mut BorderColor>,
        ),
        Without<retained::Thumb>,
    >,
    mut thumbs: Query<&mut Node, With<retained::Thumb>>,
    spells: Query<&Spells>,
    mut details: Query<(&SpellInfo, &mut SerifLabel)>,
    mut effects: Query<
        (&EffectSlot, &mut Node, Option<&mut ImageNode>),
        (Without<ListRow>, Without<retained::Thumb>, Without<Warning>),
    >,
    mut warnings: Query<&mut Node, (With<Warning>, Without<ListRow>, Without<retained::Thumb>)>,
    bsa: Res<OblivionBsaAssets>,
    mut previous: Local<Option<(Entity, usize)>>,
) {
    if rows.is_empty() {
        return;
    }
    let Ok((id, mut rail)) = rails.single_mut() else {
        return;
    };
    let skills = state.tab == OblivionTab::Stats;
    let selected = if skills {
        state.stats_skill_scroll
    } else {
        state.magic_selected.min(rail.total.saturating_sub(1))
    };
    if *previous == Some((id, selected)) {
        return;
    }
    let initial = previous.is_none_or(|p| p.0 != id);
    *previous = Some((id, selected));
    let start = if skills {
        selected
    } else {
        (selected + 1).saturating_sub(rail.visible)
    }
    .min(rail.total.saturating_sub(rail.visible));
    rail.start = start;
    for mut thumb in &mut thumbs {
        thumb.top = percent(
            100. * (1. - rail.thumb) * start as f32
                / rail.total.saturating_sub(rail.visible).max(1) as f32,
        );
    }
    let modern = assets::current_ui_layout() == OblivionUiLayout::Remastered;
    for (i, mut node, mut bg, button, border) in &mut rows {
        let display = if (start..start + rail.visible).contains(&i.0) {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        if let (Some(button), Some(mut border)) = (button, border) {
            let active = state.active_spell == Some(button.0);
            let on = selected == i.0;
            if modern {
                node.border.top = px(if on { 1. } else { 0. });
                node.border.bottom = px(if on { 1. } else { 0.5 });
                *border = BorderColor::all(if active {
                    style::MAGICKA_BLUE
                } else if on {
                    remastered::REM_RULE_STRONG
                } else {
                    Color::srgba(0.32, 0.25, 0.18, 0.12)
                });
                bg.0 = if on {
                    remastered::REM_ROW_SELECTED_BG
                } else if i.0 % 2 == 1 {
                    remastered::REM_ROW_ALT_BG
                } else {
                    Color::NONE
                };
            } else {
                node.border = UiRect::all(px(if on { 1.5 } else { 0. }));
                *border = BorderColor::all(if on {
                    Color::srgb(0.42, 0.29, 0.14)
                } else {
                    Color::NONE
                });
                bg.0 = if on {
                    style::ROW_SELECTED
                } else if i.0 % 2 == 1
                    && !(active && bsa.peek(paths::INV_HILITE_EQUIPPED).is_some())
                {
                    style::ROW_ALT
                } else {
                    Color::NONE
                };
            }
        }
    }
    if skills {
        return;
    }
    state.magic_selected = selected;
    if initial || state.magic_filter == MagicFilter::ActiveEffects {
        return;
    }
    let Ok(Spells(snap)) = spells.single() else {
        return;
    };
    let Some(&sp) = snap.filtered_spells(state.magic_filter).get(selected) else {
        return;
    };
    state.selected_spell_entry = Some(HotkeyEntry::Spell {
        id: sp.id,
        name: sp.name.clone(),
        icon_path: sp.icon_path.to_owned(),
    });
    let active = state.active_spell == Some(sp.id);
    for (info, mut text) in &mut details {
        let next = info.text(sp, active);
        if text.text != next {
            text.text = next;
        }
    }
    for (slot, mut node, image) in &mut effects {
        let effect = sp.effect_lines.get(slot.0);
        let show = if let Some(mut image) = image {
            if let Some(h) = effect.and_then(|line| bsa.peek(line.icon_path)) {
                if image.image != h {
                    image.image = h;
                }
                true
            } else {
                false
            }
        } else {
            effect.is_some() || slot.0 == 0
        };
        node.display = if show { Display::Flex } else { Display::None };
    }
    for mut n in &mut warnings {
        n.display = if snap.can_afford(sp.cost) {
            Display::None
        } else {
            Display::Flex
        };
    }
}

impl SpellInfo {
    pub(super) fn text(&self, sp: &magic::SpellRow, active: bool) -> String {
        match self {
            Self::Title => format!(
                "{}  |  {}  |  {} MP",
                sp.mastery.name(),
                sp.range_label(),
                sp.cost
            ),
            Self::Summary => sp.summary.clone(),
            Self::School => format!("{} | {}", sp.school.name(), sp.mastery.name()),
            Self::Cost => format!("{} MP | {}", sp.cost, sp.range_label()),
            Self::Status if active => "Active Spell  |  H:\u{00A0}Hotkeys".into(),
            Self::Status => "Enter / Click:\u{00A0}Set Active  |  H:\u{00A0}Hotkeys".into(),
            Self::Effect(i) => sp
                .effect_lines
                .get(*i)
                .map(|line| line.text.clone())
                .unwrap_or_else(|| {
                    if *i == 0 {
                        sp.summary.clone()
                    } else {
                        String::new()
                    }
                }),
        }
    }
}

#[cfg(test)]
#[test]
fn t100_scrolling_spells_retains_rows_and_updates_hotkey() {
    use fnv_game::oblivion_magic::{CastDelivery, MagicSchool};
    let mut app = App::new();
    style::identity_tests::bitmap(&mut app);
    app.insert_resource(OblivionMenuState {
        tab: OblivionTab::Magic,
        ..default()
    })
    .init_resource::<OblivionBsaAssets>()
    .add_systems(Update, refresh);
    let mut snap = magic::MagicSnapshot::default();
    snap.spells = (0..16)
        .map(|i| magic::SpellRow {
            id: FormId(900 + i),
            name: format!("Vue {i}"),
            school: MagicSchool::Illusion,
            delivery: CastDelivery::OnSelf,
            mastery: fnv_game::oblivion_rpg::MasteryTier::Novice,
            cost: i,
            summary: format!("Effet {i}"),
            icon_path: "",
            icon_handle: None,
            effect_lines: Vec::new(),
        })
        .collect();
    app.world_mut().commands().spawn_empty().with_children(|p| {
        magic::draw_bsa(p, &default(), &default(), &snap, MagicFilter::All, 0, None);
    });
    app.world_mut().flush();
    app.update();
    let runs = style::identity_tests::unchanged(app.world_mut());
    app.world_mut()
        .resource_mut::<OblivionMenuState>()
        .magic_selected = 12;
    app.update();
    style::identity_tests::check(app.world_mut(), runs);
    let w = app.world_mut();
    assert_eq!(
        w.resource::<OblivionMenuState>()
            .selected_spell_entry
            .as_ref()
            .unwrap()
            .id(),
        FormId(912)
    );
    assert_eq!(w.query::<&list_scroll::Rail>().single(w).unwrap().start, 5);
}

#[derive(Component)]
pub(super) struct QuestIndex(pub usize);

#[derive(Component)]
pub(super) struct Selector(pub usize);

#[derive(Component)]
struct Ledger {
    modern: bool,
    selected: Option<usize>,
    entries: Vec<journal_map::QuestRow>,
}

#[derive(Component)]
enum Field {
    Title,
    Stage(usize),
    Body(usize),
}

pub(super) fn chronicle(
    p: &mut ChildSpawnerCommands,
    entries: &[&journal_map::QuestRow],
    modern: bool,
    date: &str,
    bsa: &OblivionBsaAssets,
) {
    if entries.is_empty() {
        return;
    }
    p.spawn((
        Ledger {
            modern,
            selected: None,
            entries: entries.iter().map(|q| (*q).clone()).collect(),
        },
        Node {
            width: percent(100),
            flex_direction: FlexDirection::Column,
            row_gap: px(if modern { 4. } else { 8. }),
            ..default()
        },
    ))
    .with_children(|col| {
        if modern {
            col.spawn((Field::Title, body_text("", 13.5, style::INK_DARK)));
        } else {
            col.spawn((
                Node {
                    min_height: px(56),
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    padding: UiRect::axes(px(10), px(6)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.62, 0.62, 0.72, 0.30)),
            ))
            .with_children(|banner| {
                submenus::spawn_bsa_img_or_load(
                    banner,
                    bsa,
                    "textures\\menus\\icons\\quest\\icon_miscellaneous.dds",
                    px(44),
                    px(44),
                    Color::WHITE,
                );
                banner
                    .spawn(Node {
                        flex_direction: FlexDirection::Column,
                        ..default()
                    })
                    .with_children(|txt| {
                        txt.spawn((Field::Title, body_text("", 24., style::MAGICKA_BLUE)));
                        txt.spawn(body_text(date, 19.5, style::CRIMSON));
                    });
            });
        }
        for i in 0..if modern { 5 } else { 6 } {
            if !modern {
                col.spawn((Field::Stage(i), body_text("", 11., style::INK_MUTED)));
            }
            col.spawn((
                Field::Body(i),
                body_text(
                    "",
                    match (modern, i == 0) {
                        (true, true) => 12.,
                        (true, false) => 11.2,
                        (false, true) => 14.,
                        _ => 12.5,
                    },
                    if i == 0 {
                        style::INK_DARK
                    } else {
                        style::INK_BODY
                    },
                ),
            ));
        }
    });
}

#[allow(clippy::type_complexity)]
fn refresh_quests(
    mut state: ResMut<OblivionMenuState>,
    mut ledger: Query<&mut Ledger>,
    mut rows: Query<(
        &QuestIndex,
        &mut Node,
        Option<(&mut BackgroundColor, &mut BorderColor)>,
    )>,
    mut selectors: Query<(&Selector, &mut Node), Without<QuestIndex>>,
    mut fields: Query<
        (&Field, &mut Node, &mut SerifLabel),
        (Without<QuestIndex>, Without<Selector>),
    >,
    mut rails: Query<&mut list_scroll::Rail>,
    mut thumbs: Query<
        &mut Node,
        (
            With<retained::Thumb>,
            Without<QuestIndex>,
            Without<Selector>,
            Without<Field>,
        ),
    >,
) {
    let Ok(mut view) = ledger.single_mut() else {
        return;
    };
    let index = state.quest_selected.min(view.entries.len() - 1);
    if index != state.quest_selected {
        state.quest_selected = index;
    }
    if view.selected == Some(index) {
        return;
    }
    view.selected = Some(index);
    let visible = if view.modern { 5 } else { 7 };
    let start = (index + 1).saturating_sub(visible);
    for (i, mut node, paint) in &mut rows {
        node.display = if (start..start + visible).contains(&i.0) {
            Display::Flex
        } else {
            Display::None
        };
        if let Some((mut bg, mut border)) = paint {
            let on = i.0 == index;
            node.border.top = px(if on { 1. } else { 0. });
            node.border.bottom = px(if on { 1. } else { 0.5 });
            *border = BorderColor::all(if view.entries[i.0].is_active {
                remastered::REM_EQUIPPED_BAR
            } else if on {
                remastered::REM_RULE_STRONG
            } else {
                Color::srgba(0.32, 0.25, 0.18, 0.12)
            });
            bg.0 = if on {
                remastered::REM_ROW_SELECTED_BG
            } else if i.0 % 2 == 1 {
                remastered::REM_ROW_ALT_BG
            } else {
                Color::NONE
            };
        }
    }
    for (sel, mut node) in &mut selectors {
        node.display = if sel.0 == index {
            Display::Flex
        } else {
            Display::None
        };
    }
    let entry = &view.entries[index];
    for (field, mut node, mut label) in &mut fields {
        let value = match *field {
            Field::Title => Some(entry.title.clone()),
            Field::Stage(i) => entry
                .history
                .get(i)
                .map(|(stage, _)| format!("Stage {stage}")),
            Field::Body(0) if entry.history.is_empty() => {
                Some(if !view.modern && entry.log_text.trim().is_empty() {
                    "No additional journal notes recorded for this stage.".to_owned()
                } else {
                    entry.log_text.clone()
                })
            }
            Field::Body(i) => entry.history.get(i).map(|(stage, text)| {
                if view.modern {
                    format!("Stage {stage}: {text}")
                } else {
                    text.clone()
                }
            }),
        };
        node.display = if value.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if let Some(next) = value {
            if label.text != next {
                label.text = next;
            }
        }
    }
    if let Ok(mut rail) = rails.single_mut() {
        rail.start = start;
        for mut thumb in &mut thumbs {
            thumb.top = percent(
                100. * (1. - rail.thumb) * start as f32
                    / rail.total.saturating_sub(visible).max(1) as f32,
            );
        }
    }
}

#[cfg(test)]
#[test]
fn t100_quest_history_reuses_fields_and_tracks_the_selected_record() {
    for modern in [false, true] {
        let mut app = App::new();
        app.init_resource::<OblivionMenuState>()
            .add_systems(Update, refresh_quests);
        style::identity_tests::bitmap(&mut app);
        let entries: Vec<_> = (0..9)
            .map(|i| journal_map::QuestRow {
                id: FormId(400 + i),
                title: format!("Titre {i}"),
                stage: 10,
                log_text: String::new(),
                history: vec![(10, format!("Chapitre {i}"))],
                is_active: false,
                completed: false,
                failed: false,
            })
            .collect();
        app.world_mut().commands().spawn_empty().with_children(|p| {
            chronicle(
                p,
                &entries.iter().collect::<Vec<_>>(),
                modern,
                "Jour",
                &default(),
            );
            for i in 0..entries.len() {
                p.spawn((QuestIndex(i), Node::default()));
            }
        });
        app.world_mut().flush();
        app.update();
        let ids = style::identity_tests::ids(app.world_mut());
        app.world_mut()
            .resource_mut::<OblivionMenuState>()
            .quest_selected = 8;
        app.update();
        let w = app.world_mut();
        assert_eq!(ids, style::identity_tests::ids(w));
        assert!(w
            .query::<&SerifLabel>()
            .iter(w)
            .any(|l| l.text.ends_with("Chapitre 8")));
        assert_eq!(
            w.query::<(&QuestIndex, &Node)>()
                .iter(w)
                .filter(|(_, n)| n.display != Display::None)
                .count(),
            if modern { 5 } else { 7 }
        );
    }
}
