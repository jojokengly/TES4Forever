//! Oblivion Magic left-book journal tab (`ref_16`, `ref_17`):
//! - 5 real bottom icon tabs (`MAGIC_TAB_ALL`, `MAGIC_TAB_TARGET`, `MAGIC_TAB_TOUCH`,
//!   `MAGIC_TAB_SELF`, `MAGIC_TAB_AFFECT`).
//! - Real per-spell effect DDS icons via `assets::magic_effect_icon_path(...)`.
//! - Real right-side floating hover tooltip card (`MAGIC_POPUP_BG`) detailing every
//!   effect (magnitude, duration, range, magicka cost, `"You don't have enough Magicka"`).
//! - Clean `"Spell effectiveness: 100%"` footer directly above the 5 tabs.

use super::assets::{magic_effect_icon_path, paths, spawn_bsa_bg_layer, spawn_bsa_image, OblivionBsaAssets};
use super::style::{
    body_text, spawn_bsa_popup_card, spawn_bsa_popup_divider, spawn_bsa_scrollbar,
    spawn_bsa_tab_icon_tile, spawn_bsa_title_banner, OblivionUiKit, CRIMSON, INK_DARK,
    INK_MUTED, INK_ROYAL_BLUE, MAGICKA_BLUE, ROW_ALT, ROW_SELECTED,
};
use super::OblivionMenuCache;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_game::oblivion_magic::{
    armor_spell_effectiveness, scaled_spell_cost, spell_dominant_school_and_base_cost,
    CastDelivery, MagicSchool,
};
use fnv_game::oblivion_rpg::{MasteryTier, OblivionCharacterState, OblivionSkill};
use fnv_sim::FormId;
use nvf_assets::GameData;

const PLAYER_BASE: FormId = FormId(0x0000_0007);

/// Oblivion magic journal sub-tabs (`ref_16`, `ref_17`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MagicFilter {
    #[default]
    All,
    Target,
    Touch,
    SelfOnly,
    ActiveEffects,
}

impl MagicFilter {
    pub const ALL: [MagicFilter; 5] = [
        Self::All,
        Self::Target,
        Self::Touch,
        Self::SelfOnly,
        Self::ActiveEffects,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Target => "Target",
            Self::Touch => "Touch",
            Self::SelfOnly => "Self",
            Self::ActiveEffects => "Active Effects",
        }
    }

    pub const fn icon_path(self) -> &'static str {
        match self {
            Self::All => paths::MAGIC_TAB_ALL,
            Self::Target => paths::MAGIC_TAB_TARGET,
            Self::Touch => paths::MAGIC_TAB_TOUCH,
            Self::SelfOnly => paths::MAGIC_TAB_SELF,
            Self::ActiveEffects => paths::MAGIC_TAB_AFFECT,
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub fn matches_delivery(self, delivery: CastDelivery) -> bool {
        match self {
            Self::All => true,
            Self::Target => delivery == CastDelivery::OnTarget,
            Self::Touch => delivery == CastDelivery::OnTouch,
            Self::SelfOnly => delivery == CastDelivery::OnSelf,
            Self::ActiveEffects => false,
        }
    }

    pub fn step(self, delta: i32) -> Self {
        let idx = (self.index() as i32 + delta).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[idx]
    }
}

/// One detailed effect entry displayed inside the floating `MAGIC_POPUP_BG` tooltip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpellEffectLine {
    pub text: String,
    pub icon_path: &'static str,
}

/// One spell row pulled from live `OblivionMagicData` + `OblivionCharacterState`.
#[derive(Clone, Debug, PartialEq)]
pub struct SpellRow {
    pub id: FormId,
    pub name: String,
    pub school: MagicSchool,
    pub delivery: CastDelivery,
    pub mastery: MasteryTier,
    pub cost: u32,
    pub summary: String,
    pub icon_path: &'static str,
    pub icon_handle: Option<Handle<Image>>,
    pub effect_lines: Vec<SpellEffectLine>,
}

impl SpellRow {
    pub const fn range_label(&self) -> &'static str {
        match self.delivery {
            CastDelivery::OnTarget => "Target",
            CastDelivery::OnTouch => "Touch",
            CastDelivery::OnSelf => "Self",
        }
    }
}

/// One active timed/permanent effect on the player.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveEffectRow {
    pub name: String,
    pub school: MagicSchool,
    pub magnitude: f32,
    pub remaining: String,
    pub hostile: bool,
    pub icon_path: &'static str,
    pub icon_handle: Option<Handle<Image>>,
}

/// Snapshot of the Magic tab.
#[derive(Clone, Debug)]
pub struct MagicSnapshot {
    pub spells: Vec<SpellRow>,
    pub active_effects: Vec<ActiveEffectRow>,
    pub magicka: f32,
    pub max_magicka: f32,
    pub spell_effectiveness: f32,
}

impl Default for MagicSnapshot {
    fn default() -> Self {
        let ch = OblivionCharacterState::default();
        Self {
            spells: Vec::new(),
            active_effects: Vec::new(),
            magicka: ch.magicka,
            max_magicka: ch.max_magicka().max(1.0),
            spell_effectiveness: 1.0,
        }
    }
}

impl MagicSnapshot {
    pub fn filtered_spells(&self, filter: MagicFilter) -> Vec<&SpellRow> {
        self.spells
            .iter()
            .filter(|s| filter.matches_delivery(s.delivery))
            .collect()
    }

    pub fn can_afford(&self, cost: u32) -> bool {
        self.magicka + 0.001 >= cost as f32
    }
}

/// Gather known spells & active effects AND resolve real BSA DDS effect icons.
#[allow(clippy::too_many_arguments)]
pub fn read_snapshot_bsa(
    script: Option<&nvf_play::script::ScriptState>,
    cache: &OblivionMenuCache,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) -> MagicSnapshot {
    let mut snap = read_snapshot(script, cache);
    for sp in &mut snap.spells {
        sp.icon_handle = bsa.get(sp.icon_path, data, images, formats);
        for eff in &sp.effect_lines {
            let _ = bsa.get(eff.icon_path, data, images, formats);
        }
    }
    for eff in &mut snap.active_effects {
        eff.icon_handle = bsa.get(eff.icon_path, data, images, formats);
    }
    snap
}

/// Gather known spells & active effects from `Game` + cached `OblivionMagicData`.
pub fn read_snapshot(
    script: Option<&nvf_play::script::ScriptState>,
    cache: &OblivionMenuCache,
) -> MagicSnapshot {
    let mut snap = MagicSnapshot::default();
    let Some(rt) = script.and_then(|s| s.rt.as_ref()) else {
        return snap;
    };
    let g = &rt.game;
    let ch = g.player.oblivion.as_ref();
    let default_ch = OblivionCharacterState::default();
    let ch_ref = ch.unwrap_or(&default_ch);

    snap.magicka = ch_ref.magicka;
    snap.max_magicka = ch_ref.max_magicka().max(1.0);
    snap.spell_effectiveness = armor_spell_effectiveness(
        false,
        false,
        ch_ref.skill(OblivionSkill::HeavyArmor),
        ch_ref.skill(OblivionSkill::LightArmor),
    );

    let mut ids: Vec<FormId> = Vec::new();
    if let Some(c) = ch {
        for &id in &c.known_spells {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    if let Some(extra) = g.extra.get(&FormId::PLAYER_REF) {
        for &id in &extra.spells {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    if let Some(actor) = g.data.actors.get(&PLAYER_BASE) {
        for &id in &actor.spells {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }

    for id in ids {
        if let Some(sp) = cache.magic.spells.get(&id) {
            if !sp.spell_type.is_player_castable() {
                continue;
            }
            let (school, base_cost) = spell_dominant_school_and_base_cost(sp, &cache.magic);
            let skill_val = ch_ref.skill(school.as_skill());
            let cost = scaled_spell_cost(base_cost, skill_val).round() as u32;
            let delivery = sp
                .effects
                .first()
                .map(|e| e.delivery)
                .unwrap_or(CastDelivery::OnSelf);

            let mut effect_lines = Vec::new();
            let mut summary_parts = Vec::new();
            for e in &sp.effects {
                let eff_def = cache.magic.effect_by_sig(e.effect_sig);
                let eff_name = eff_def
                    .map(|m| m.name.clone())
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| e.sig_str());
                let eff_school = eff_def.map(|m| m.school).unwrap_or(school);
                let icon_path = magic_effect_icon_path(&eff_name, eff_school);
                let range_str = match e.delivery {
                    CastDelivery::OnTarget => "on Target",
                    CastDelivery::OnTouch => "on Touch",
                    CastDelivery::OnSelf => "on Self",
                };
                let line = if e.duration > 0 {
                    format!("{eff_name} {} pts for {} secs {range_str}", e.magnitude, e.duration)
                } else if e.magnitude > 0 {
                    format!("{eff_name} {} pts {range_str}", e.magnitude)
                } else {
                    format!("{eff_name} {range_str}")
                };
                if summary_parts.len() < 3 {
                    summary_parts.push(line.clone());
                }
                effect_lines.push(SpellEffectLine {
                    text: line,
                    icon_path,
                });
            }

            let primary_icon = effect_lines
                .first()
                .map(|l| l.icon_path)
                .unwrap_or_else(|| magic_effect_icon_path(&sp.name, school));
            let summary = if summary_parts.is_empty() {
                "No spell effects decoded.".to_string()
            } else {
                summary_parts.join("; ")
            };

            snap.spells.push(SpellRow {
                id,
                name: if sp.name.trim().is_empty() {
                    sp.edid.clone()
                } else {
                    sp.name.clone()
                },
                school,
                delivery,
                mastery: sp.mastery,
                cost,
                summary,
                icon_path: primary_icon,
                icon_handle: None,
                effect_lines,
            });
        }
    }
    snap.spells
        .sort_by(|a, b| a.school.cmp(&b.school).then_with(|| a.name.cmp(&b.name)));

    if let Some(magic_state) = g.player.oblivion_magic.as_ref() {
        for eff in &magic_state.active_effects {
            if !eff.permanent && eff.remaining_secs <= 0.0 {
                continue;
            }
            let eff_name = cache
                .magic
                .effect_by_sig(eff.effect_sig)
                .map(|m| m.name.clone())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| String::from_utf8_lossy(&eff.effect_sig).into_owned());
            let icon_path = magic_effect_icon_path(&eff_name, eff.school);
            let remaining = format_active_effect_remaining(eff.permanent, eff.remaining_secs);
            snap.active_effects.push(ActiveEffectRow {
                name: eff_name,
                school: eff.school,
                magnitude: eff.magnitude,
                remaining,
                hostile: eff.is_hostile,
                icon_path,
                icon_handle: None,
            });
        }
    }

    snap
}

/// Format an active spell effect's live remaining duration cleanly for the Magic tab.
pub(crate) fn format_active_effect_remaining(permanent: bool, remaining_secs: f32) -> String {
    if permanent {
        return "Permanent".to_string();
    }
    let clamped = if remaining_secs.is_finite() {
        remaining_secs.max(0.0)
    } else {
        0.0
    };
    let total = clamped.ceil().max(1.0) as u32;
    if total >= 60 {
        let mins = total / 60;
        let secs = total % 60;
        if secs == 0 {
            format!("{mins}m")
        } else {
            format!("{mins}m {secs}s")
        }
    } else {
        format!("{total}s")
    }
}

/// Clickable marker for magic sub-tab buttons.
#[derive(Component, Clone, Copy, Debug)]
pub struct MagicFilterButton(pub MagicFilter);

/// Clickable marker for spell rows (click to equip Active Spell).
#[derive(Component, Clone, Copy, Debug)]
pub struct SpellRowButton(pub FormId, pub usize);

/// Draw the Classic 2006 Oblivion left-book Magic page (`ref_16`, `ref_17`).
pub fn draw_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    snap: &MagicSnapshot,
    filter: MagicFilter,
    selected: usize,
    active_spell: Option<FormId>,
) {
    // 1. Top title banner + lightning-bolt cost column icon (`ref_16`).
    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        padding: UiRect::horizontal(Val::Px(8.0)),
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|hdr| {
        let title = if filter == MagicFilter::ActiveEffects {
            "Active Effects"
        } else {
            "Spells"
        };
        hdr.spawn(Node {
            flex_grow: 1.0,
            ..default()
        })
        .with_children(|t| {
            spawn_bsa_title_banner(t, bsa, kit, title, 22.0);
        });
        if filter != MagicFilter::ActiveEffects {
            if let Some(bolt) = bsa.peek(paths::SMALL_SPELL_COST) {
                spawn_bsa_image(hdr, bolt, Val::Px(24.0), Val::Px(24.0), Color::WHITE);
            }
        }
    });

    // 2. Scrollable spell / active-effect rows + authentic scrollbar.
    let filtered = snap.filtered_spells(filter);
    let total = if filter == MagicFilter::ActiveEffects {
        snap.active_effects.len()
    } else {
        filtered.len()
    };
    const VISIBLE: usize = 8;
    if filter != MagicFilter::ActiveEffects {
        p.spawn((super::list_window::Spells(snap.clone()), Node { display: Display::None, ..default() }));
    }
    let clamped_sel = selected.min(total.saturating_sub(1));
    let max_start = total.saturating_sub(VISIBLE);
    let start = if clamped_sel >= VISIBLE {
        (clamped_sel + 1 - VISIBLE).min(max_start)
    } else {
        0
    };
    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        flex_direction: FlexDirection::Row,
        column_gap: Val::Px(4.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|area| {
        area.spawn(Node {
            flex_grow: 1.0,
            height: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            row_gap: Val::Px(3.0),
            overflow: Overflow::clip(),
            ..default()
        })
        .with_children(|list| {
            if filter == MagicFilter::ActiveEffects {
                if snap.active_effects.is_empty() {
                    list.spawn(Node {
                        width: Val::Percent(100.0),
                        flex_grow: 1.0,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        padding: UiRect::all(Val::Px(16.0)),
                        ..default()
                    })
                    .with_children(|empty| {
                        empty.spawn(body_text(
                            "No active magical effects.",
                            15.5,
                            INK_MUTED,
                        ));
                    });
                } else {
                    for (i, eff) in snap.active_effects.iter().enumerate()
                    {
                        list.spawn((
                            super::list_window::ListRow(i),
                            Node {
                                display: if (start..start + VISIBLE).contains(&i) { Display::Flex } else { Display::None },
                                width: Val::Percent(100.0),
                                height: Val::Px(40.0),
                                flex_direction: FlexDirection::Row,
                                align_items: AlignItems::Center,
                                justify_content: JustifyContent::SpaceBetween,
                                padding: UiRect::horizontal(Val::Px(6.0)),
                                ..default()
                            },
                            BackgroundColor(if i % 2 == 1 { ROW_ALT } else { Color::NONE }),
                        ))
                        .with_children(|r| {
                            r.spawn(Node {
                                align_items: AlignItems::Center,
                                column_gap: Val::Px(8.0),
                                min_width: Val::Px(0.0),
                                flex_grow: 1.0,
                                overflow: Overflow::clip(),
                                ..default()
                            })
                            .with_children(|left| {
                                if let Some(h) = eff
                                    .icon_handle
                                    .clone()
                                    .or_else(|| bsa.peek(eff.icon_path))
                                {
                                    spawn_bsa_image(
                                        left,
                                        h,
                                        Val::Px(32.0),
                                        Val::Px(32.0),
                                        Color::WHITE,
                                    );
                                }
                                left.spawn(body_text(
                                    format!("{} ({:.0} pt)", eff.name, eff.magnitude),
                                    14.5,
                                    if eff.hostile { CRIMSON } else { INK_DARK },
                                ));
                            });
                            r.spawn(Node {
                                flex_shrink: 0.0,
                                padding: UiRect::left(Val::Px(8.0)),
                                ..default()
                            })
                            .with_children(|dur| {
                                dur.spawn(body_text(&eff.remaining, 13.5, INK_MUTED));
                            });
                        });
                    }
                }
            } else if filtered.is_empty() {
                list.spawn(Node {
                    width: Val::Percent(100.0),
                    flex_grow: 1.0,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    padding: UiRect::all(Val::Px(16.0)),
                    ..default()
                })
                .with_children(|empty| {
                    empty.spawn(body_text("No known spells in this category.", 15.5, INK_MUTED));
                });
            } else {
                for (idx, sp) in filtered.iter().enumerate() {
                    let is_sel = idx == clamped_sel;
                    let is_active = active_spell == Some(sp.id);
                    let eq_bg = if is_active {
                        bsa.peek(paths::INV_HILITE_EQUIPPED)
                    } else {
                        None
                    };
                    let has_eq_tex = eq_bg.is_some();

                    list.spawn((
                        super::list_window::ListRow(idx),
                        Node {
                            display: if (start..start + VISIBLE).contains(&idx) { Display::Flex } else { Display::None },
                            width: Val::Percent(100.0),
                            height: Val::Px(42.0),
                            position_type: PositionType::Relative,
                            flex_direction: FlexDirection::Row,
                            align_items: AlignItems::Center,
                            justify_content: JustifyContent::SpaceBetween,
                            padding: UiRect::horizontal(Val::Px(8.0)),
                            border: UiRect::all(Val::Px(if is_sel { 1.5 } else { 0.0 })),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        BorderColor::all(if is_sel {
                            Color::srgb(0.42, 0.29, 0.14)
                        } else {
                            Color::NONE
                        }),
                        BackgroundColor(if is_sel {
                            ROW_SELECTED
                        } else if has_eq_tex {
                            Color::NONE
                        } else if idx % 2 == 1 {
                            ROW_ALT
                        } else {
                            Color::NONE
                        }),
                        SpellRowButton(sp.id, idx),
                        Pickable::default(),
                    ))
                    .with_children(|r| {
                        if let Some(bg) = eq_bg {
                            spawn_bsa_bg_layer(r, bg, Color::WHITE);
                        }
                        r.spawn(Node {
                            flex_grow: 1.0,
                            min_width: Val::Px(0.0),
                            align_items: AlignItems::Center,
                            column_gap: Val::Px(10.0),
                            overflow: Overflow::clip(),
                            ..default()
                        })
                        .with_children(|left| {
                            if let Some(h) =
                                sp.icon_handle.clone().or_else(|| bsa.peek(sp.icon_path))
                            {
                                spawn_bsa_image(left, h, Val::Px(32.0), Val::Px(32.0), Color::WHITE);
                            }
                            left.spawn(body_text(
                                &sp.name,
                                15.5,
                                if is_active { CRIMSON } else { INK_DARK },
                            ));
                        });
                        r.spawn(body_text(
                            sp.cost.to_string(),
                            15.5,
                            if snap.can_afford(sp.cost) {
                                INK_ROYAL_BLUE
                            } else {
                                CRIMSON
                            },
                        ));
                    })
                    .observe(super::on_spell_row_click);
                }
            }
        });

        spawn_bsa_scrollbar(area, bsa, total, VISIBLE, start);
    });

    // 3. Footer line matching `ref_16` & `ref_17`.
    p.spawn(Node {
        width: Val::Percent(100.0),
        height: Val::Px(24.0),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|foot| {
        foot.spawn(body_text(
            format!("Spell effectiveness: {:.0}%", snap.spell_effectiveness * 100.0),
            15.0,
            INK_DARK,
        ));
    });

    // 4. Bottom 5-icon tab bar (`MAGIC_TAB_ALL` .. `MAGIC_TAB_AFFECT`).
    p.spawn(Node {
        width: Val::Percent(100.0),
        height: Val::Px(46.0),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        column_gap: Val::Px(2.0),
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|bar| {
        for f in MagicFilter::ALL {
            spawn_bsa_tab_icon_tile(
                bar,
                bsa,
                f.icon_path(),
                f == filter,
                f.label(),
                MagicFilterButton(f),
                |ec| {
                    ec.observe(super::on_magic_filter_click);
                },
            );
        }
    });
}

/// Width in logical pixels of the Classic floating spell tooltip card.
pub const SPELL_POPUP_WIDTH_PX: f32 = 290.0;

/// Floating right-side spell tooltip popup (`MAGIC_POPUP_BG`) anchored close to the
/// measured right edge of the parchment book (`ref_16.jpg` / `D125`).
pub fn draw_spell_popup(
    root: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    snap: &MagicSnapshot,
    spell: &SpellRow,
    is_active: bool,
    left: Val,
) {
    spawn_bsa_popup_card(root, bsa, SPELL_POPUP_WIDTH_PX, left, Val::Percent(18.0), |pop| {
        use super::list_window::{EffectSlot, SpellInfo, Warning};
        let field = |key: SpellInfo, size, color| {
            let text = key.text(spell, is_active);
            (key, body_text(text, size, color))
        };
        for i in 0..6 {
            let line = spell.effect_lines.get(i);
            pop.spawn((EffectSlot(i), Node {
                display: if i == 0 || line.is_some() { Display::Flex } else { Display::None },
                align_items: AlignItems::Center, column_gap: px(8), ..default()
            })).with_children(|row| {
                let h = line.and_then(|l| bsa.peek(l.icon_path));
                row.spawn((EffectSlot(i), Node {
                    display: if h.is_some() { Display::Flex } else { Display::None },
                    width: px(28), height: px(28), ..default()
                }, ImageNode::new(h.unwrap_or_default()), Pickable::IGNORE));
                row.spawn(field(SpellInfo::Effect(i), 14.5, INK_DARK));
            });
        }
        spawn_bsa_popup_divider(pop, bsa);
        pop.spawn(Node {
            width: percent(100), justify_content: JustifyContent::SpaceBetween,
            align_items: AlignItems::Center, ..default()
        }).with_children(|meta| {
            meta.spawn(field(SpellInfo::School, 12., MAGICKA_BLUE));
            meta.spawn(field(SpellInfo::Cost, 12., INK_ROYAL_BLUE));
        });
        pop.spawn((Warning, Node {
            display: if snap.can_afford(spell.cost) { Display::None } else { Display::Flex },
            width: percent(100), justify_content: JustifyContent::Center,
            padding: UiRect::top(px(4)), ..default()
        })).with_children(|warn| {
            warn.spawn(body_text("You don't have enough Magicka", 13., CRIMSON));
        });
        pop.spawn(field(SpellInfo::Status, 10.5, INK_MUTED));
    });
}

#[cfg(test)]
mod tests {
    use super::format_active_effect_remaining;

    #[test]
    fn active_effect_duration_formats_cleanly() {
        assert_eq!(format_active_effect_remaining(true, 0.0), "Permanent");
        assert_eq!(format_active_effect_remaining(false, 0.2), "1s");
        assert_eq!(format_active_effect_remaining(false, 44.1), "45s");
        assert_eq!(format_active_effect_remaining(false, 120.0), "2m");
        assert_eq!(format_active_effect_remaining(false, 135.0), "2m 15s");
        assert_eq!(format_active_effect_remaining(false, f32::NAN), "1s");
    }
}
