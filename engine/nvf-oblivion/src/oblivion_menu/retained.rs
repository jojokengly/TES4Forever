//! Measured inventory viewport. Only the rows that fit have UI entities.
//! Headers occupy scroll space but never enter item or hotkey indexing.
use super::*;
use fnv_sim::forms::ItemKind;
use inventory::InvItemRow;
use style::{SerifLabel, CRIMSON, INK_BODY, INK_DARK};

#[derive(Clone, Default, Debug, PartialEq)]
pub(super) struct Group {
    family: u8,
    sub: u8,
    title: String,
    subtitle: String,
}
impl Group {
    pub fn order(&self, cat: InvCategory) -> (u8, u8) {
        (self.family, if cat == InvCategory::All { 0 } else { self.sub })
    }
}

fn classify(
    kind: Option<ItemKind>,
    slots: u32,
    clothing: bool,
    weapon: Option<fnv_combat::oblivion::OblivionWeaponKind>,
    poison: bool,
) -> (u8, u8, &'static str) {
    use fnv_combat::oblivion::OblivionWeaponKind::*;
    use ItemKind::*;
    match kind {
        Some(Weapon) => match weapon {
            Some(Blade1H | Blade2H) => (0, 0, "Blades"),
            Some(Blunt1H | Blunt2H) => (0, 1, "Blunts"),
            Some(Bow) => (0, 2, "Bows"),
            Some(Staff) => (0, 3, "Staves"),
            _ => (0, 5, "Weapons"),
        },
        Some(Ammo) => (0, 4, "Arrows"),
        Some(Armor) if slots & 0x1c0 != 0 => (1, 7, "Jewelry"),
        Some(Armor) if clothing => (1, 6, "Clothing"),
        Some(Armor) if slots & (1 << 13) != 0 => (1, 5, "Shields"),
        Some(Armor) if slots & 4 != 0 => (1, 1, "Cuirasses"),
        Some(Armor) if slots & 3 != 0 => (1, 0, "Helmets"),
        Some(Armor) if slots & 8 != 0 => (1, 2, "Greaves"),
        Some(Armor) if slots & 32 != 0 => (1, 3, "Boots"),
        Some(Armor) if slots & 16 != 0 => (1, 4, "Gauntlets"),
        Some(Armor) => (1, 8, "Apparel"),
        Some(Aid) if poison => (2, 1, "Poisons"),
        Some(Aid) => (2, 0, "Potions"),
        Some(Ingredient) => (2, 2, "Ingredients"),
        Some(Apparatus) => (2, 3, "Apparatus"),
        Some(Book | Note) => (3, 0, "Books"),
        Some(Key) => (3, 1, "Keys"),
        Some(SoulGem) => (3, 2, "Soul Gems"),
        Some(Light) => (3, 3, "Lights"),
        Some(SigilStone) => (3, 4, "Sigil Stones"),
        _ => (3, 5, "Miscellaneous"),
    }
}
pub(super) fn group(
    cache: &OblivionMenuCache,
    sim: &nvf_play::sim::SimState,
    id: FormId,
    kind: Option<ItemKind>,
    slots: u32,
) -> Group {
    let clothing = cache
        .catalog
        .and_then(|lo| lo.winner(id.0))
        .is_some_and(|(_, r)| &r.header.sig == b"CLOT");
    let weapon = cache
        .catalog
        .filter(|_| kind == Some(ItemKind::Weapon))
        .and_then(|lo| crate::oblivion_combat::decode_tes4_weapon(lo, id))
        .map(|d| d.0);
    let poison = cache.magic.potions.get(&id).is_some_and(|p| p.is_poison(&cache.magic));
    let (family, sub, label) = classify(kind, slots, clothing, weapon, poison);
    let localized = |fallback: &str| {
        let key = format!("s{}", fallback.replace(' ', ""));
        match sim.world.setting_value(&key) {
            Some(fnv_sim::settings::Setting::Str(s)) if !s.trim().is_empty() => s.to_string(),
            _ => fallback.to_owned(),
        }
    };
    Group {
        family,
        sub,
        title: localized(["Weapons", "Apparel", "Alchemy", "Miscellaneous"][family as usize]),
        subtitle: localized(label),
    }
}

#[derive(Component)]
pub(super) struct Highlight;
#[derive(Component)]
pub(super) struct Thumb;
#[derive(Component)]
pub(super) struct View {
    rows: Vec<InvItemRow>,
    lines: Vec<Result<usize, String>>,
    positions: Vec<usize>,
    start: usize,
    visible: usize,
    allocated: usize,
    modern: bool,
    badges: [Option<Handle<Image>>; 2],
}
impl View {
    pub fn new(rows: Vec<InvItemRow>, category: InvCategory, modern: bool, bsa: &OblivionBsaAssets) -> Self {
        let mut lines = Vec::new();
        let mut positions = Vec::new();
        let mut last = None;
        for (idx, row) in rows.iter().enumerate() {
            let g = &row.section;
            let key = g.order(category);
            if last != Some(key) {
                last = Some(key);
                lines.push(Err(if category == InvCategory::All {
                    g.title.clone()
                } else {
                    g.subtitle.clone()
                }));
            }
            positions.push(lines.len());
            lines.push(Ok(idx));
        }
        Self {
            rows,
            lines,
            positions,
            start: 0,
            visible: 0,
            allocated: 0,
            modern,
            badges: [bsa.peek(paths::ENCHANTED_BADGE), bsa.peek(paths::BROKEN_BADGE)],
        }
    }
    pub fn scroll(&mut self, start: usize, visible: usize) -> usize {
        self.start = start;
        self.lines
            .iter()
            .skip(start)
            .take(visible)
            .rev()
            .find_map(|line| line.as_ref().ok().copied())
            .unwrap_or_default()
    }
    fn height(&self) -> f32 {
        if self.modern {
            38.
        } else {
            36.
        }
    }
}

#[derive(Component)]
pub(super) struct Slot {
    number: usize,
    heading: Entity,
    title: Entity,
    icon: Entity,
    badges: [Entity; 2],
    labels: [Entity; 5],
}
fn image(p: &mut ChildSpawnerCommands, size: f32) -> Entity {
    p.spawn((
        Node {
            width: Val::Px(size),
            height: Val::Px(size),
            flex_shrink: 0.,
            ..default()
        },
        ImageNode::default(),
        Pickable::IGNORE,
    ))
    .id()
}
fn slot(p: &mut ChildSpawnerCommands, number: usize, height: f32, modern: bool, bsa: &OblivionBsaAssets) {
    let line = || Node {
        position_type: PositionType::Absolute,
        width: Val::Percent(100.),
        height: Val::Px(height),
        flex_shrink: 0.,
        align_items: AlignItems::Center,
        display: Display::None,
        ..default()
    };
    let heading = p
        .spawn((
            Node {
                justify_content: JustifyContent::Center,
                column_gap: Val::Px(10.),
                ..line()
            },
            Pickable::IGNORE,
        ))
        .id();
    let mut title = None;
    p.commands().entity(heading).with_children(|head| {
        let columns: &[&str] = if modern {
            &[]
        } else {
            &[
                paths::INV_SMALL_VALUE,
                paths::INV_SMALL_WEIGHT,
                paths::INV_SMALL_DAMAGE,
                paths::INV_SMALL_HEALTH,
            ]
        };
        title = Some(style::spawn_bsa_inv_header(head, bsa, "", "", columns));
    });
    let mut item = p.spawn((
        Node {
            padding: UiRect::horizontal(Val::Px(5.)),
            column_gap: Val::Px(4.),
            border: UiRect::left(Val::Px(3.)),
            overflow: Overflow::clip(),
            ..line()
        },
        BackgroundColor(Color::NONE),
        BorderColor::all(Color::NONE),
        InvRowButton(0, FormId(0)),
        Pickable::default(),
    ));
    let id = item.id();
    item.observe(super::on_inv_row_click).with_children(|row| {
        let icon = image(row, 28.);
        let name = row
            .spawn((
                Node {
                    flex_grow: 1.,
                    min_width: Val::Px(0.),
                    overflow: Overflow::clip(),
                    ..default()
                },
                body_text("", 14.5, INK_DARK),
                Pickable::IGNORE,
            ))
            .id();
        let badges = [image(row, 14.), image(row, 14.)];
        let widths = if modern {
            [38., 34., 38., 48.]
        } else {
            [36., 28., 24., 28.]
        };
        let cols = widths.map(|w| {
            row.spawn((
                Node {
                    width: Val::Px(w),
                    flex_shrink: 0.,
                    justify_content: JustifyContent::FlexEnd,
                    ..default()
                },
                body_text("", 13.5, INK_BODY),
                Pickable::IGNORE,
            ))
            .id()
        });
        row.commands().entity(id).insert(Slot {
            number,
            heading,
            title: title.unwrap(),
            icon,
            badges,
            labels: [name, cols[0], cols[1], cols[2], cols[3]],
        });
    });
}
pub(super) fn measure(
    mut commands: Commands,
    bsa: Res<OblivionBsaAssets>,
    mut views: Query<(Entity, &ComputedNode, &mut View)>,
) {
    for (id, size, mut v) in &mut views {
        let height = size.size().y * size.inverse_scale_factor();
        if height <= 0. {
            continue;
        }
        let n = (((height + 2.) / (v.height() + 2.)).floor() as usize)
            .max(2)
            .min(v.lines.len());
        if n == v.visible {
            continue;
        }
        v.visible = n;
        commands.entity(id).with_children(|p| {
            for number in v.allocated..n {
                slot(p, number, v.height(), v.modern, &bsa);
            }
        });
        v.allocated = v.allocated.max(n);
    }
}

#[derive(Component)]
pub(super) struct Detail(pub usize);
#[derive(Component)]
pub(super) struct Drawer;
#[derive(Component)]
pub(super) struct DrawerSummary;
#[derive(Component)]
pub(super) struct Portrait;

fn drawer_summary(row: &InvItemRow) -> String {
    let mut s = format!(
        "Value: {}  |  Weight: {:.1}",
        remastered::format_septims(row.value),
        row.weight
    );
    if let Some(ch) = &row.charges {
        s.push_str(&format!("  |  {ch}"));
    }
    s
}

fn details(row: &InvItemRow) -> [String; 9] {
    let mut info = [const { String::new() }; 9];
    info[0] = row.name.clone();
    info[1] = row.kind_label().to_owned();
    if row.equipped {
        info[1].push_str(" | Equipped");
    }
    info[2] = style::septims_label(row.value);
    info[3] = format!("{:.1} lb", row.weight);
    if let Some(d) = row.damage {
        info[4] = format!("Damage: {d}");
    }
    if let Some(a) = row.armor_rating {
        info[5] = format!("Armor: {a:.1}");
    }
    if let Some(c) = row.condition {
        info[6] = format!("Condition: {:.0}%", c.clamp(0., 1.) * 100.);
    }
    info[7] = row.charges.clone().unwrap_or_default();
    info[8] = row.effects.clone().unwrap_or_default();
    info
}

fn columns(row: &InvItemRow, modern: bool) -> [String; 5] {
    let cond = row.condition.map(|c| format!("{:.0}", c.clamp(0., 1.) * 100.));
    let pow = row
        .damage
        .map(|d| d.to_string())
        .or_else(|| row.armor_rating.map(|ar| format!("{ar:.0}")));
    if modern {
        let weight = if (row.weight - row.weight.round()).abs() < 0.05 {
            format!("{:.0}", row.weight)
        } else {
            format!("{:.1}", row.weight)
        };
        [
            row.display_name(),
            cond.unwrap_or_else(|| "-".into()),
            pow.unwrap_or_else(|| "-".into()),
            weight,
            remastered::format_commas(row.value),
        ]
    } else {
        [
            row.display_name(),
            row.value.to_string(),
            format!("{:.0}", row.weight),
            pow.unwrap_or_default(),
            cond.unwrap_or_default(),
        ]
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn refresh(
    mut state: ResMut<OblivionMenuState>,
    mut views: Query<(Entity, &mut View)>,
    mut rails: Query<&mut list_scroll::Rail>,
    thumbs: Query<Entity, With<Thumb>>,
    highlights: Query<Entity, With<Highlight>>,
    mut slots: Query<(Entity, &Slot, &mut InvRowButton, &mut BackgroundColor, &mut BorderColor)>,
    mut nodes: Query<&mut Node>,
    mut labels: Query<&mut SerifLabel>,
    mut images: Query<&mut ImageNode>,
    details_ui: Query<(Entity, &Detail)>,
    drawer_summaries: Query<Entity, With<DrawerSummary>>,
    mut drawers: Query<&mut ScrollPosition, With<Drawer>>,
    portraits: Query<Entity, With<Portrait>>,
    mut last: Local<Option<(Entity, usize, usize, usize)>>,
) {
    let Ok((id, mut v)) = views.single_mut() else { return };
    if v.rows.is_empty() {
        return;
    }
    let sel = state.inv_selected.min(v.rows.len() - 1);
    let n = v.visible;
    let key = (id, sel, n, v.start);
    if *last == Some(key) && state.inv_selected == sel {
        return;
    }
    let row = &v.rows[sel];
    state.inv_selected = sel;
    state.selected_item_id = Some(row.id);
    state.selected_item_entry = Some(HotkeyEntry::Item {
        id: row.id,
        name: row.name.clone(),
        icon_path: Some(row.resolved_icon_path()),
    });
    if last.is_none_or(|(view, index, _, _)| view != id || index != sel) {
        for mut scroll in &mut drawers {
            if scroll.y != 0. {
                scroll.y = 0.;
            }
        }
    }
    let info = details(row);
    for (entity, d) in &details_ui {
        let display = if info[d.0].is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        let mut node = nodes.get_mut(entity).unwrap();
        if node.display != display {
            node.display = display;
        }
        let mut label = labels.get_mut(entity).unwrap();
        if label.text != info[d.0] {
            label.text.clone_from(&info[d.0]);
        }
    }
    let summary_text = drawer_summary(row);
    for entity in &drawer_summaries {
        let mut label = labels.get_mut(entity).unwrap();
        if label.text != summary_text {
            label.text.clone_from(&summary_text);
        }
    }
    let mut set_image = |entity: Entity, img: Option<&Handle<Image>>, nodes: &mut Query<&mut Node>| {
        let mut node = nodes.get_mut(entity).unwrap();
        let display = if img.is_some() { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
        if let Some(h) = img {
            let mut image = images.get_mut(entity).unwrap();
            if image.image != *h {
                image.image = h.clone();
            }
        }
    };
    for entity in &portraits {
        set_image(entity, row.icon_handle.as_ref(), &mut nodes);
    }
    if n == 0 {
        *last = Some(key);
        return;
    }
    let at = v.positions[sel];
    let total = v.lines.len();
    let start = if sel == 0 {
        0
    } else {
        v.start.clamp((at + 1).saturating_sub(n), at.min(total - n))
    };
    for e in &highlights {
        nodes.get_mut(e).unwrap().top = Val::Px((at - start) as f32 * (v.height() + 2.));
    }
    let row_color = |idx: usize| {
        if idx == sel && !highlights.is_empty() {
            Color::NONE
        } else if idx == sel {
            style::ROW_SELECTED
        } else if idx % 2 == 1 {
            style::ROW_ALT
        } else {
            Color::NONE
        }
    };
    // Same pool and window: only the two highlights can have changed.
    if let Some((_, old_sel, _, _)) = last.filter(|&(old_id, _, old_n, old_start)| {
        (old_id, old_n, old_start) == (id, n, start)
    }) {
        for (_, slot, button, mut bg, _) in &mut slots {
            if slot.number < n && (button.0 == old_sel || button.0 == sel) {
                let color = row_color(button.0);
                if bg.0 != color {
                    bg.0 = color;
                }
            }
        }
        *last = Some(key);
        return;
    }
    v.start = start;
    *last = Some((id, sel, n, start));
    if let Ok(mut rail) = rails.single_mut() {
        let thumb = (n as f32 / total as f32).max(0.18);
        *rail = list_scroll::Rail {
            total,
            visible: n,
            start,
            thumb,
        };
        for e in &thumbs {
            let mut node = nodes.get_mut(e).unwrap();
            node.top = Val::Percent(100. * (1. - thumb) * start as f32 / (total - n).max(1) as f32);
            node.height = Val::Percent(thumb * 100.);
        }
    }
    // Rotate the pool. A one-row scroll changes only the entering line's text.
    for (entity, slot, mut button, mut bg, mut border) in &mut slots {
        let pos = (slot.number + n - start % n) % n;
        let top = Val::Px(pos as f32 * (v.height() + 2.));
        let line = &v.lines[start + pos];
        let mut header = nodes.get_mut(slot.heading).unwrap();
        header.display = if line.is_err() && slot.number < n {
            Display::Flex
        } else {
            Display::None
        };
        header.top = top;
        let mut node = nodes.get_mut(entity).unwrap();
        node.top = top;
        node.display = Display::None;
        if slot.number >= n {
            continue;
        }
        let idx = match line {
            Err(text) => {
                let mut label = labels.get_mut(slot.title).unwrap();
                if label.text != *text {
                    label.text.clone_from(text);
                }
                continue;
            }
            Ok(idx) => *idx,
        };
        node.display = Display::Flex;
        let row = &v.rows[idx];
        *button = InvRowButton(idx, row.id);
        bg.0 = row_color(idx);
        *border = BorderColor::all(if row.equipped { CRIMSON } else { Color::NONE });
        set_image(slot.icon, row.icon_handle.as_ref(), &mut nodes);
        for (k, show) in [row.charges.is_some(), row.condition.is_some_and(|c| c <= 0.01)]
            .into_iter()
            .enumerate()
        {
            set_image(slot.badges[k], v.badges[k].as_ref().filter(|_| show), &mut nodes);
        }
        for (k, (entity, text)) in slot.labels.into_iter().zip(columns(row, v.modern)).enumerate() {
            let mut label = labels.get_mut(entity).unwrap();
            let color = if k == 0 {
                if row.equipped {
                    CRIMSON
                } else {
                    INK_DARK
                }
            } else {
                INK_BODY
            };
            if label.text != text || label.color != color {
                label.text = text;
                label.color = color;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn t90_section_keys() {
        use fnv_combat::oblivion::OblivionWeaponKind::*;
        use ItemKind::*;
        for (kind, label) in [
            (Blade2H, "Blades"),
            (Blunt1H, "Blunts"),
            (Bow, "Bows"),
            (Staff, "Staves"),
        ] {
            assert_eq!(classify(Some(Weapon), 0, false, Some(kind), false).2, label);
        }
        for (slot, label) in [
            (1, "Helmets"),
            (4, "Cuirasses"),
            (8, "Greaves"),
            (32, "Boots"),
            (16, "Gauntlets"),
            (8192, "Shields"),
            (128, "Jewelry"),
        ] {
            assert_eq!(classify(Some(Armor), slot, false, None, false).2, label);
        }
        assert_eq!(classify(Some(Armor), 4, true, None, false).2, "Clothing");
        assert_eq!(classify(Some(Aid), 0, false, None, true).2, "Poisons");
        for (kind, label) in [
            (Ammo, "Arrows"),
            (Aid, "Potions"),
            (Ingredient, "Ingredients"),
            (Apparatus, "Apparatus"),
            (Book, "Books"),
            (Key, "Keys"),
            (Light, "Lights"),
            (SoulGem, "Soul Gems"),
            (SigilStone, "Sigil Stones"),
            (Misc, "Miscellaneous"),
        ] {
            assert_eq!(classify(Some(kind), 0, false, None, false).2, label);
        }
    }
    #[test]
    fn t90_recycle_measured_rows() {
        for modern in [true, false] {
            let mut app = App::new();
            app.init_resource::<OblivionBsaAssets>()
                .init_resource::<OblivionMenuState>()
                .add_systems(Update, (measure, refresh).chain());
            let rows = (0..50)
                .map(|i| InvItemRow {
                    id: FormId(0x04000000 + i),
                    name: format!("Épée {i}"),
                    count: 1,
                    kind: Some(ItemKind::Weapon),
                    equipped: false,
                    weight: 1.,
                    value: 3,
                    damage: None,
                    armor_rating: None,
                    condition: None,
                    charges: None,
                    effects: None,
                    icon_path: None,
                    icon_handle: None,
                    section: Group {
                        family: 0,
                        sub: (i / 10) as u8,
                        title: "Armes".into(),
                        subtitle: format!("Type {}", i / 10),
                    },
                })
                .collect();
            let id = app
                .world_mut()
                .spawn((
                    View::new(rows, InvCategory::Weapons, modern, &default()),
                    Node::default(),
                    ComputedNode {
                        size: Vec2::new(540., 640.),
                        inverse_scale_factor: 1.,
                        ..default()
                    },
                ))
                .id();
            let rail = app
                .world_mut()
                .spawn(list_scroll::Rail {
                    total: 50,
                    visible: 1,
                    start: 0,
                    thumb: 0.2,
                })
                .id();
            let thumb = app.world_mut().spawn((Thumb, Node::default())).id();
            app.update();
            let world = app.world_mut();
            let visible = world.get::<list_scroll::Rail>(rail).unwrap().visible;
            assert!(visible > 12);
            let labels: Vec<_> = world.query_filtered::<Entity, With<SerifLabel>>().iter(world).collect();
            assert!(!labels.is_empty());
            for start in [1, 5, 12, 0, 55 - visible] {
                let world = app.world_mut();
                let selected = world.get_mut::<View>(id).unwrap().scroll(start, visible);
                world.resource_mut::<OblivionMenuState>().inv_selected = selected;
                app.update();
                let world = app.world_mut();
                assert_eq!(world.get::<list_scroll::Rail>(rail).unwrap().start, start);
                assert_eq!(
                    world.resource::<OblivionMenuState>().selected_item_id,
                    Some(FormId(0x04000000 + selected as u32))
                );
                assert_eq!(
                    world
                        .query_filtered::<Entity, With<SerifLabel>>()
                        .iter(world)
                        .collect::<Vec<_>>(),
                    labels
                );
                let mut items = 0;
                for (btn, node, slot) in world.query::<(&InvRowButton, &Node, &Slot)>().iter(world) {
                    if node.display == Display::None {
                        assert!(world.get::<InvRowButton>(slot.heading).is_none());
                        continue;
                    }
                    assert_eq!(btn.1, FormId(0x04000000 + btn.0 as u32));
                    assert_eq!(
                        world.get::<SerifLabel>(slot.labels[0]).unwrap().text,
                        format!("Épée {}", btn.0)
                    );
                    items += 1;
                }
                assert!(items > 9);
            }
            assert_ne!(app.world().get::<Node>(thumb).unwrap().top, Val::Percent(0.));
            app.world_mut().resource_mut::<OblivionMenuState>().inv_selected = 0;
            app.update();
            assert_eq!(app.world().get::<list_scroll::Rail>(rail).unwrap().start, 0);
        }
    }

    #[test]
    fn shared_popup_details_populate_all_fields_including_scroll_effects() {
        let row = InvItemRow {
            section: Group::default(),
            id: FormId(0x0001_2345),
            name: "Scroll of Veil".into(),
            count: 1,
            kind: Some(ItemKind::Book),
            equipped: false,
            weight: 0.5,
            value: 120,
            damage: None,
            armor_rating: None,
            condition: Some(1.0),
            charges: None,
            effects: Some("Chameleon 35 pt for 30s on Self".into()),
            icon_path: None,
            icon_handle: None,
        };
        let info = details(&row);
        assert_eq!(info[0], "Scroll of Veil");
        assert_eq!(info[1], "Book / Scroll");
        assert_eq!(info[3], "0.5 lb");
        assert_eq!(info[6], "Condition: 100%");
        assert_eq!(info[8], "Chameleon 35 pt for 30s on Self");
        assert!(drawer_summary(&row).contains("Weight: 0.5"));
    }
}
