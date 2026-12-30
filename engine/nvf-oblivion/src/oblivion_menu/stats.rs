//! Oblivion Stats left-book journal tab (`ref_07`–`ref_11`):
//! 5 real bottom icon tabs (`STAT_TAB_CHAR`, `STAT_TAB_ATTR`, `STAT_TAB_SKILL`,
//! `STAT_TAB_FACT`, `STAT_TAB_MISC`), real birthsign/class/attribute/skill DDS icons,
//! real ribbon meters (`RIBBON_EMPTY_1` + `RIBBON_FULL_{RED,BLUE,GREEN}`),
//! and real skill progress bars (`STAT_SKILL_RIBBON_{EMPTY,FULL,SLIDER}`).

use super::assets::{
    attribute_icon_path, birthsign_small_icon_path, class_small_icon_path, paths,
    skill_icon_path, spawn_bsa_bg_layer, spawn_bsa_image, spawn_bsa_ribbon_meter,
    OblivionBsaAssets,
};
use super::style::{
    body_text, spawn_bsa_rule, spawn_bsa_scrollbar, spawn_bsa_tab_icon_tile,
    spawn_bsa_title_banner, OblivionUiKit, CRIMSON, INK_BODY, INK_DARK, INK_MUTED,
    INK_ROYAL_BLUE, ROW_ALT, ROW_SELECTED,
};
use super::OblivionMenuCache;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_game::oblivion_rpg::{
    MasteryTier, OblivionAttribute, OblivionCharacterState, OblivionSkill,
    OblivionSpecialization, MAJOR_SKILL_UPS_PER_LEVEL,
};
use fnv_sim::FormId;
use nvf_assets::GameData;

/// Player base actor FormID (`NPC_ 0x00000007`).
const PLAYER_BASE: FormId = FormId(0x0000_0007);

/// The 5 bottom icon sub-tabs of the Classic Oblivion Stats book (`ref_07`–`ref_11`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StatsSubTab {
    #[default]
    Character,
    Attributes,
    Skills,
    Factions,
    Misc,
}

impl StatsSubTab {
    pub const ALL: [StatsSubTab; 5] = [
        Self::Character,
        Self::Attributes,
        Self::Skills,
        Self::Factions,
        Self::Misc,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Character => "Character",
            Self::Attributes => "Attributes",
            Self::Skills => "Skills",
            Self::Factions => "Factions",
            Self::Misc => "Miscellaneous",
        }
    }

    pub const fn icon_path(self) -> &'static str {
        match self {
            // 2006 parity (`ref_07`/`ref_08`): the first tab shows the crest art and the second
            // the figure art, i.e. the opposite of the `_char` / `_attr` texture-name guess.
            Self::Character => paths::STAT_TAB_ATTR,
            Self::Attributes => paths::STAT_TAB_CHAR,
            Self::Skills => paths::STAT_TAB_SKILL,
            Self::Factions => paths::STAT_TAB_FACT,
            Self::Misc => paths::STAT_TAB_MISC,
        }
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    pub fn step(self, delta: i32) -> Self {
        let idx = (self.index() as i32 + delta).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[idx]
    }
}

/// Clickable marker for the 5 Stats bottom icon tabs.
#[derive(Component, Clone, Copy, Debug)]
pub struct StatsSubTabButton(pub StatsSubTab);

/// One player faction membership row (`ref_10`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactionRow {
    pub name: String,
    pub rank_name: String,
    pub rank: i8,
    pub expelled: bool,
}

/// Pure display snapshot for the Oblivion Stats journal tab (unit-testable without Bevy).
#[derive(Clone, Debug)]
pub struct StatsSnapshot {
    pub name: String,
    pub race: String,
    pub class_name: String,
    pub birthsign: String,
    pub specialization: OblivionSpecialization,
    pub level: u32,
    pub major_skill_ups: u32,
    pub health: f32,
    pub max_health: f32,
    pub magicka: f32,
    pub max_magicka: f32,
    pub fatigue: f32,
    pub max_fatigue: f32,
    pub attributes: [u8; 8],
    pub favored_attributes: [OblivionAttribute; 2],
    pub skills: [u8; 21],
    pub major_skills: [OblivionSkill; 7],
    pub fame: i32,
    pub infamy: i32,
    pub bounty: i32,
    pub days_passed: u32,
    pub active_quests: usize,
    pub completed_quests: usize,
    pub skill_increases: u32,
    pub factions: Vec<FactionRow>,
    pub active_effects: Vec<String>,
    pub live_rpg_state: bool,
    pub class_icon: Option<Handle<Image>>,
    pub birthsign_icon: Option<Handle<Image>>,
    pub attr_icons: [Option<Handle<Image>>; 8],
    pub skill_icons: [Option<Handle<Image>>; 21],
}

impl Default for StatsSnapshot {
    fn default() -> Self {
        let ch = OblivionCharacterState::default();
        Self::from_character_state(
            "Prisoner".to_string(),
            "Imperial".to_string(),
            "Adventurer".to_string(),
            "None".to_string(),
            &ch,
            0,
            0,
            0,
            Vec::new(),
            false,
        )
    }
}

impl StatsSnapshot {
    #[allow(clippy::too_many_arguments)]
    pub fn from_character_state(
        name: String,
        race: String,
        class_name: String,
        birthsign: String,
        ch: &OblivionCharacterState,
        fame: i32,
        infamy: i32,
        bounty: i32,
        active_effects: Vec<String>,
        live_rpg_state: bool,
    ) -> Self {
        Self {
            name,
            race,
            class_name,
            birthsign,
            specialization: ch.specialization,
            level: ch.level,
            major_skill_ups: ch.major_skill_ups_since_level,
            health: ch.health,
            max_health: ch.max_health.max(1.0),
            magicka: ch.magicka,
            max_magicka: ch.max_magicka().max(1.0),
            fatigue: ch.fatigue,
            max_fatigue: ch.max_fatigue().max(1.0),
            attributes: ch.attributes,
            favored_attributes: ch.favored_attributes,
            skills: ch.skills,
            major_skills: ch.major_skills,
            fame,
            infamy,
            bounty,
            days_passed: 1,
            active_quests: 0,
            completed_quests: 0,
            skill_increases: ch.major_skill_ups_since_level,
            factions: Vec::new(),
            active_effects,
            live_rpg_state,
            class_icon: None,
            birthsign_icon: None,
            attr_icons: std::array::from_fn(|_| None),
            skill_icons: std::array::from_fn(|_| None),
        }
    }

    pub fn mastery_counts(&self) -> [usize; 5] {
        let mut counts = [0usize; 5];
        for &val in &self.skills {
            let idx = match MasteryTier::from_skill_level(val) {
                MasteryTier::Novice => 0,
                MasteryTier::Apprentice => 1,
                MasteryTier::Journeyman => 2,
                MasteryTier::Expert => 3,
                MasteryTier::Master => 4,
            };
            counts[idx] += 1;
        }
        counts
    }
}

/// Partition the 21 canonical Oblivion skills into Combat (7), Magic (7), Stealth (7).
pub fn grouped_skills() -> [(OblivionSpecialization, Vec<OblivionSkill>); 3] {
    OblivionSpecialization::ALL.map(|spec| {
        let list = OblivionSkill::ALL
            .into_iter()
            .filter(|s| s.specialization() == spec)
            .collect();
        (spec, list)
    })
}

/// Mastery tier label + badge fill color on aged parchment.
pub fn mastery_badge(tier: MasteryTier) -> (&'static str, Color) {
    match tier {
        MasteryTier::Novice => ("Novice", Color::srgb(0.49, 0.39, 0.27)),
        MasteryTier::Apprentice => ("Apprentice", Color::srgb(0.24, 0.44, 0.27)),
        MasteryTier::Journeyman => ("Journeyman", Color::srgb(0.16, 0.36, 0.56)),
        MasteryTier::Expert => ("Expert", Color::srgb(0.44, 0.22, 0.48)),
        MasteryTier::Master => ("Master", CRIMSON),
    }
}

/// Gather live Stats data AND preload real BSA DDS handles for class, birthsign,
/// all 8 attributes, and all 21 skills.
#[allow(clippy::too_many_arguments)]
pub fn read_snapshot_bsa(
    sim: Option<&nvf_play::sim::SimState>,
    script: Option<&nvf_play::script::ScriptState>,
    cache: &OblivionMenuCache,
    bsa: &mut OblivionBsaAssets,
    data: Option<&GameData>,
    images: &mut Assets<Image>,
    formats: Option<&CompressedImageFormatSupport>,
) -> StatsSnapshot {
    let mut snap = read_snapshot(sim, script, cache);

    if let Some(p) = class_small_icon_path(&snap.class_name) {
        snap.class_icon = bsa.get(p, data, images, formats);
    }
    if let Some(p) = birthsign_small_icon_path(&snap.birthsign) {
        snap.birthsign_icon = bsa.get(p, data, images, formats);
    }
    for attr in OblivionAttribute::ALL {
        snap.attr_icons[attr.index()] =
            bsa.get(attribute_icon_path(attr.name()), data, images, formats);
    }
    for skill in OblivionSkill::ALL {
        snap.skill_icons[skill.index()] =
            bsa.get(skill_icon_path(skill.name()), data, images, formats);
    }
    snap
}

/// Resolves a faction's display name from the winning `FACT.FULL` record (honoring
/// plugin overrides and translations), falling back to `SimState::name` and finally
/// raw FormID only when `FULL` is genuinely absent/empty.
pub fn resolve_faction_display_name(
    data: &fnv_game::data::GameData,
    sim: Option<&nvf_play::sim::SimState>,
    fid: FormId,
) -> String {
    data.faction_full_name(fid)
        .or_else(|| {
            sim.and_then(|s| s.name(fid))
                .map(std::borrow::Cow::into_owned)
                .filter(|n| !n.trim().is_empty())
        })
        .unwrap_or_else(|| format!("Faction {:08X}", fid.0))
}

/// Gather live Stats data from `ScriptState`, `SimState`, and lazy-cached `OblivionRpgData`.
pub fn read_snapshot(
    sim: Option<&nvf_play::sim::SimState>,
    script: Option<&nvf_play::script::ScriptState>,
    cache: &OblivionMenuCache,
) -> StatsSnapshot {
    let base_name = sim
        .and_then(|s| s.name(PLAYER_BASE))
        .map(std::borrow::Cow::into_owned)
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Prisoner".to_string());

    let Some(rt) = script.and_then(|s| s.rt.as_ref()) else {
        return StatsSnapshot {
            name: base_name,
            ..StatsSnapshot::default()
        };
    };
    let g = &rt.game;
    let name = g
        .player
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or(base_name);

    let race_id = g
        .player
        .race
        .or_else(|| g.extra.get(&fnv_sim::FormId::PLAYER_REF).and_then(|e| e.race))
        .or_else(|| g.data.actors.get(&PLAYER_BASE).and_then(|a| a.race));
    let race = race_id
        .and_then(|id| {
            let from_data = g.data.name(id);
            if !from_data.trim().is_empty() {
                Some(from_data.to_string())
            } else {
                sim.and_then(|s| s.name(id)).map(std::borrow::Cow::into_owned)
            }
        })
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Unknown Race".to_string());

    let (ch, live_rpg) = match g.player.oblivion.as_ref() {
        Some(c) => (c.clone(), true),
        None => (OblivionCharacterState::default(), false),
    };

    let class_name = ch
        .class
        .and_then(|id| cache.rpg.classes.get(&id).map(|c| c.name.clone()))
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| format!("{} Class", ch.specialization.name()));

    let birthsign = ch
        .birthsign
        .and_then(|id| cache.rpg.birthsigns.get(&id).map(|b| b.name.clone()))
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "None".to_string());

    let mut active_effects = Vec::new();
    if let Some(magic) = g.player.oblivion_magic.as_ref() {
        for eff in &magic.active_effects {
            let eff_name = cache
                .magic
                .effect_by_sig(eff.effect_sig)
                .map(|m| m.name.clone())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| String::from_utf8_lossy(&eff.effect_sig).into_owned());
            let dur = if eff.permanent {
                "Perm".to_string()
            } else {
                format!("{:.0}s", eff.remaining_secs.max(0.0))
            };
            active_effects.push(format!("{eff_name} ({:.0} pt, {dur})", eff.magnitude));
        }
    }

    let mut snap = StatsSnapshot::from_character_state(
        name,
        race,
        class_name,
        birthsign,
        &ch,
        g.oblivion_scripts.fame,
        g.oblivion_scripts.infamy,
        g.oblivion_scripts.crime_gold,
        active_effects,
        live_rpg,
    );

    // Days passed (at least 1, matching vanilla Oblivion `ref_11`).
    snap.days_passed = sim
        .and_then(|s| s.world.calendar().ok())
        .map(|c| (c.days_passed.max(0.0).floor() as u32).saturating_add(1))
        .or_else(|| g.game_days().map(|d| (d.max(0.0).floor() as u32).saturating_add(1)))
        .unwrap_or(1);

    // Active / completed quest counts (`ref_11`).
    snap.active_quests = g
        .quests
        .values()
        .filter(|q| q.running && !q.completed && !q.failed)
        .count();
    snap.completed_quests = g.quests.values().filter(|q| q.completed).count();

    // Player faction memberships (`ref_10`).
    let mut fact_map = std::collections::BTreeMap::<FormId, i8>::new();
    if let Some(actor) = g.data.actors.get(&PLAYER_BASE) {
        for &(fid, rank) in &actor.factions {
            if rank >= 0 {
                fact_map.insert(fid, rank);
            }
        }
    }
    if let Some(extra) = g.extra.get(&FormId::PLAYER_REF) {
        for (&fid, &rank) in &extra.factions {
            if rank >= 0 {
                fact_map.insert(fid, rank);
            } else {
                fact_map.remove(&fid);
            }
        }
    }
    for (fid, rank) in fact_map {
        let f_name = resolve_faction_display_name(g.data, sim, fid);
        let ranks = g.data.faction_ranks(fid);
        let rank_name = ranks
            .get(rank.max(0) as usize)
            .and_then(|(m, f)| {
                if !m.trim().is_empty() {
                    Some(m.clone())
                } else if !f.trim().is_empty() {
                    Some(f.clone())
                } else {
                    None
                }
            })
            .unwrap_or_else(|| format!("Rank {rank}"));
        let expelled = g.oblivion_scripts.expelled_factions.contains(&fid);
        snap.factions.push(FactionRow {
            name: f_name,
            rank_name,
            rank,
            expelled,
        });
    }
    snap.factions.sort_by(|a, b| a.name.cmp(&b.name));

    snap
}

/// Draw the Classic 2006 Oblivion left-book Stats page (`ref_07`–`ref_11`).
pub fn draw_bsa(
    p: &mut ChildSpawnerCommands,
    kit: &OblivionUiKit,
    bsa: &OblivionBsaAssets,
    snap: &StatsSnapshot,
    subtab: StatsSubTab,
    skill_scroll: usize,
) {
    // 1. Ornate top title banner (`Johnny B Goode`, `Attributes`, `Skills`, `Factions`, `Miscellaneous`).
    let title = if subtab == StatsSubTab::Character {
        snap.name.as_str()
    } else {
        subtab.label()
    };
    spawn_bsa_title_banner(p, bsa, kit, title, 21.0);
    spawn_bsa_rule(p, bsa);

    // 2. Active sub-tab parchment body.
    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        min_height: Val::Px(0.0),
        flex_direction: FlexDirection::Column,
        justify_content: JustifyContent::SpaceBetween,
        row_gap: Val::Px(6.0),
        overflow: Overflow::clip(),
        padding: UiRect::horizontal(Val::Px(6.0)),
        ..default()
    })
    .with_children(|body| match subtab {
        StatsSubTab::Character => draw_character(body, bsa, snap),
        StatsSubTab::Attributes => draw_attributes(body, bsa, snap),
        StatsSubTab::Skills => draw_skills(body, bsa, snap, skill_scroll),
        StatsSubTab::Factions => draw_factions(body, bsa, snap),
        StatsSubTab::Misc => draw_misc(body, snap),
    });

    // 3. Bottom 5-icon tab strip (`ref_07`–`ref_11`).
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
        for t in StatsSubTab::ALL {
            spawn_bsa_tab_icon_tile(
                bar,
                bsa,
                t.icon_path(),
                t == subtab,
                t.label(),
                StatsSubTabButton(t),
                |ec| {
                    ec.observe(super::on_stats_subtab_click);
                },
            );
        }
    });
}

fn draw_character(p: &mut ChildSpawnerCommands, bsa: &OblivionBsaAssets, snap: &StatsSnapshot) {
    let rows: [(&str, String, Option<Handle<Image>>, &str); 4] = [
        ("Race", snap.race.clone(), None, paths::STAT_TAB_CHAR),
        (
            "Birthsign",
            snap.birthsign.clone(),
            snap.birthsign_icon.clone(),
            paths::STAT_TAB_SKILL,
        ),
        (
            "Class",
            snap.class_name.clone(),
            snap.class_icon.clone(),
            paths::STAT_TAB_FACT,
        ),
        (
            "Level",
            snap.level.to_string(),
            bsa.peek(paths::LEVEL_UP_ICON),
            paths::STAT_TAB_ATTR,
        ),
    ];

    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(6.0),
        margin: UiRect::top(Val::Px(4.0)),
        ..default()
    })
    .with_children(|list| {
        for (i, (label, value, icon_opt, fallback_path)) in rows.into_iter().enumerate() {
            list.spawn((
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(44.0),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                    ..default()
                },
                BackgroundColor(if i % 2 == 1 { ROW_ALT } else { Color::NONE }),
            ))
            .with_children(|r| {
                r.spawn(Node {
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(12.0),
                    ..default()
                })
                .with_children(|left| {
                    let h = icon_opt.or_else(|| bsa.peek(fallback_path));
                    if let Some(handle) = h {
                        spawn_bsa_image(left, handle, Val::Px(36.0), Val::Px(36.0), Color::WHITE);
                    }
                    left.spawn(body_text(label, 17.5, INK_BODY));
                });
                r.spawn(body_text(value, 18.0, INK_ROYAL_BLUE));
            });
            spawn_bsa_rule(list, bsa);
        }
    });

    // Bottom Health / Magicka / Fatigue real Oblivion ribbon meters (`ref_07`).
    // Keep meter width compact rather than stretching across the whole page.
    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(10.0),
        margin: UiRect::bottom(Val::Px(10.0)),
        padding: UiRect::horizontal(Val::Px(6.0)),
        ..default()
    })
    .with_children(|bars| {
        for (label, cur, max, full_path) in [
            ("Health", snap.health, snap.max_health, paths::RIBBON_FULL_RED),
            ("Magicka", snap.magicka, snap.max_magicka, paths::RIBBON_FULL_BLUE),
            ("Fatigue", snap.fatigue, snap.max_fatigue, paths::RIBBON_FULL_GREEN),
        ] {
            bars.spawn(Node {
                width: Val::Percent(100.0),
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                column_gap: Val::Px(10.0),
                ..default()
            })
            .with_children(|row| {
                row.spawn(Node {
                    width: Val::Px(92.0),
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|l| {
                    l.spawn(body_text(label, 16.5, INK_BODY));
                });
                row.spawn(Node {
                    width: Val::Px(STATS_VITALS_BAR_WIDTH_PX),
                    max_width: Val::Px(STATS_VITALS_BAR_MAX_WIDTH_PX),
                    flex_shrink: 1.0,
                    ..default()
                })
                .with_children(|track| {
                    spawn_bsa_ribbon_meter(
                        track,
                        bsa,
                        paths::RIBBON_EMPTY_1,
                        full_path,
                        cur / max.max(1.0),
                        15.0,
                    );
                });
                row.spawn(Node {
                    width: Val::Px(88.0),
                    justify_content: JustifyContent::FlexEnd,
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|v| {
                    v.spawn(body_text(
                        format!("{:.0}/{:.0}", cur, max),
                        16.5,
                        INK_ROYAL_BLUE,
                    ));
                });
            });
        }
    });
}

/// Compact classic Oblivion width cap for Stats page Health/Magicka/Fatigue ribbon meters
/// (`[design]`, prevents double-wide stretching across the parchment sheet).
pub const STATS_VITALS_BAR_WIDTH_PX: f32 = 148.0;
pub const STATS_VITALS_BAR_MAX_WIDTH_PX: f32 = 156.0;

fn draw_attributes(p: &mut ChildSpawnerCommands, bsa: &OblivionBsaAssets, snap: &StatsSnapshot) {
    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        flex_direction: FlexDirection::Column,
        justify_content: JustifyContent::SpaceEvenly,
        ..default()
    })
    .with_children(|list| {
        for (i, attr) in OblivionAttribute::ALL.into_iter().enumerate() {
            let favored = snap.favored_attributes.contains(&attr);
            let val = snap.attributes[attr.index()];
            list.spawn((
                Node {
                    width: Val::Percent(100.0),
                    height: Val::Px(42.0),
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::SpaceBetween,
                    padding: UiRect::axes(Val::Px(8.0), Val::Px(2.0)),
                    ..default()
                },
                BackgroundColor(if i % 2 == 1 { ROW_ALT } else { Color::NONE }),
            ))
            .with_children(|r| {
                r.spawn(Node {
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(12.0),
                    ..default()
                })
                .with_children(|left| {
                    if let Some(icon) = snap.attr_icons[attr.index()]
                        .clone()
                        .or_else(|| bsa.peek(attribute_icon_path(attr.name())))
                    {
                        spawn_bsa_image(left, icon, Val::Px(36.0), Val::Px(36.0), Color::WHITE);
                    }
                    let text = if favored {
                        format!("{} *", attr.name())
                    } else {
                        attr.name().to_string()
                    };
                    left.spawn(body_text(text, 17.0, INK_DARK));
                });
                r.spawn(body_text(
                    val.to_string(),
                    18.0,
                    if favored { CRIMSON } else { INK_ROYAL_BLUE },
                ));
            });
            spawn_bsa_rule(list, bsa);
        }
    });
}

fn draw_skills(
    p: &mut ChildSpawnerCommands,
    bsa: &OblivionBsaAssets,
    snap: &StatsSnapshot,
    skill_scroll: usize,
) {
    const VISIBLE: usize = 8;
    let total = OblivionSkill::ALL.len();
    let max_start = total.saturating_sub(VISIBLE);
    let start = skill_scroll.min(max_start);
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
            justify_content: JustifyContent::SpaceBetween,
            ..default()
        })
        .with_children(|list| {
            for (i, skill) in OblivionSkill::ALL.into_iter().enumerate() {
                let val = snap.skills[skill.index()];
                let is_major = snap.major_skills.contains(&skill);
                let frac = (val.min(100) as f32) / 100.0;

                list.spawn((
                    super::list_window::ListRow(i),
                    Node {
                        display: if (start..start + VISIBLE).contains(&i) { Display::Flex } else { Display::None },
                        width: Val::Percent(100.0),
                        height: Val::Px(38.0),
                        flex_direction: FlexDirection::Row,
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::SpaceBetween,
                        padding: UiRect::horizontal(Val::Px(6.0)),
                        column_gap: Val::Px(8.0),
                        ..default()
                    },
                    BackgroundColor(if is_major {
                        ROW_SELECTED.with_alpha(0.18)
                    } else if i % 2 == 1 {
                        ROW_ALT
                    } else {
                        Color::NONE
                    }),
                ))
                .with_children(|r| {
                    r.spawn(Node {
                        width: Val::Px(170.0),
                        align_items: AlignItems::Center,
                        column_gap: Val::Px(8.0),
                        flex_shrink: 0.0,
                        ..default()
                    })
                    .with_children(|left| {
                        if let Some(icon) = snap.skill_icons[skill.index()]
                            .clone()
                            .or_else(|| bsa.peek(skill_icon_path(skill.name())))
                        {
                            spawn_bsa_image(left, icon, Val::Px(32.0), Val::Px(32.0), Color::WHITE);
                        }
                        let name = if is_major {
                            format!("{} *", skill.name())
                        } else {
                            skill.name().to_string()
                        };
                        left.spawn(body_text(name, 14.5, INK_DARK));
                    });

                    // Real `STAT_SKILL_RIBBON_{EMPTY,FULL,SLIDER}` progress bar (`ref_09`).
                    r.spawn(Node {
                        flex_grow: 1.0,
                        height: Val::Px(12.0),
                        position_type: PositionType::Relative,
                        overflow: Overflow::clip(),
                        ..default()
                    })
                    .with_children(|bar| {
                        if let Some(empty) = bsa.peek(paths::STAT_SKILL_RIBBON_EMPTY) {
                            spawn_bsa_bg_layer(bar, empty, Color::WHITE);
                        }
                        bar.spawn(Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(0.0),
                            top: Val::Px(0.0),
                            width: Val::Percent(frac * 100.0),
                            height: Val::Percent(100.0),
                            overflow: Overflow::clip(),
                            ..default()
                        })
                        .with_children(|fill| {
                            if let Some(full) = bsa.peek(paths::STAT_SKILL_RIBBON_FULL) {
                                spawn_bsa_bg_layer(fill, full, Color::WHITE);
                            }
                        });
                        if let Some(slider) = bsa.peek(paths::STAT_SKILL_RIBBON_SLIDER) {
                            bar.spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Percent((frac * 94.0).clamp(0.0, 94.0)),
                                    top: Val::Px(-1.0),
                                    width: Val::Px(10.0),
                                    height: Val::Px(14.0),
                                    ..default()
                                },
                                ImageNode {
                                    image_mode: NodeImageMode::Stretch,
                                    ..ImageNode::new(slider)
                                },
                                Pickable::IGNORE,
                            ));
                        }
                    });

                    r.spawn(Node {
                        width: Val::Px(32.0),
                        justify_content: JustifyContent::FlexEnd,
                        flex_shrink: 0.0,
                        ..default()
                    })
                    .with_children(|v| {
                        v.spawn(body_text(
                            val.to_string(),
                            16.0,
                            if is_major { CRIMSON } else { INK_ROYAL_BLUE },
                        ));
                    });
                });
            }
        });

        spawn_bsa_scrollbar(area, bsa, total, VISIBLE, start);
    });

    // Bottom "Progress to Next Level" ribbon meter (`ref_09`).
    let lvl_frac = (snap.major_skill_ups as f32 / MAJOR_SKILL_UPS_PER_LEVEL as f32).clamp(0.0, 1.0);
    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_direction: FlexDirection::Row,
        align_items: AlignItems::Center,
        justify_content: JustifyContent::SpaceBetween,
        column_gap: Val::Px(10.0),
        padding: UiRect::axes(Val::Px(6.0), Val::Px(4.0)),
        flex_shrink: 0.0,
        ..default()
    })
    .with_children(|lvl| {
        lvl.spawn(body_text("Progress to Next Level", 14.5, INK_DARK));
        lvl.spawn(Node {
            flex_grow: 1.0,
            max_width: Val::Px(170.0),
            ..default()
        })
        .with_children(|track| {
            spawn_bsa_ribbon_meter(
                track,
                bsa,
                paths::STAT_SKILL_RIBBON_EMPTY,
                paths::STAT_SKILL_RIBBON_FULL,
                lvl_frac,
                14.0,
            );
        });
        lvl.spawn(body_text(
            format!("{}/{}", snap.major_skill_ups, MAJOR_SKILL_UPS_PER_LEVEL),
            13.5,
            INK_ROYAL_BLUE,
        ));
    });
}

fn draw_factions(p: &mut ChildSpawnerCommands, bsa: &OblivionBsaAssets, snap: &StatsSnapshot) {
    if snap.factions.is_empty() {
        p.spawn(Node {
            width: Val::Percent(100.0),
            flex_grow: 1.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..default()
        })
        .with_children(|empty| {
            empty.spawn(body_text("No factions joined yet.", 16.0, INK_MUTED));
        });
        return;
    }

    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(4.0),
        overflow: Overflow::clip(),
        ..default()
    })
    .with_children(|list| {
        for (i, fac) in snap.factions.iter().take(10).enumerate() {
            list.spawn((
                Node {
                    width: Val::Percent(100.0),
                    padding: UiRect::axes(Val::Px(8.0), Val::Px(6.0)),
                    justify_content: JustifyContent::SpaceBetween,
                    align_items: AlignItems::Center,
                    ..default()
                },
                BackgroundColor(if i % 2 == 1 { ROW_ALT } else { Color::NONE }),
            ))
            .with_children(|r| {
                r.spawn(body_text(&fac.name, 16.0, INK_DARK));
                let status = if fac.expelled {
                    "Expelled".to_string()
                } else {
                    fac.rank_name.clone()
                };
                r.spawn(body_text(
                    status,
                    15.0,
                    if fac.expelled { CRIMSON } else { INK_ROYAL_BLUE },
                ));
            });
            spawn_bsa_rule(list, bsa);
        }
    });
}

fn draw_misc(p: &mut ChildSpawnerCommands, snap: &StatsSnapshot) {
    let [novice, apprentice, journeyman, expert, master] = snap.mastery_counts();
    let entries = [
        ("Days Passed:", snap.days_passed.to_string(), false),
        ("Active Quests:", snap.active_quests.to_string(), false),
        ("Quests Completed:", snap.completed_quests.to_string(), false),
        ("", String::new(), true),
        ("Skill Increases:", snap.skill_increases.to_string(), false),
        ("Novice Skills:", novice.to_string(), false),
        ("Apprentice Skills:", apprentice.to_string(), false),
        ("Journeyman Skills:", journeyman.to_string(), false),
        ("Expert Skills:", expert.to_string(), false),
        ("Master Skills:", master.to_string(), false),
        ("", String::new(), true),
        ("Bounty:", snap.bounty.to_string(), false),
        ("Fame:", snap.fame.to_string(), false),
        ("Infamy:", snap.infamy.to_string(), false),
    ];

    p.spawn(Node {
        width: Val::Percent(100.0),
        flex_grow: 1.0,
        flex_direction: FlexDirection::Column,
        justify_content: JustifyContent::SpaceEvenly,
        padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
        ..default()
    })
    .with_children(|list| {
        for (label, value, spacer) in entries {
            if spacer {
                list.spawn(Node {
                    height: Val::Px(8.0),
                    ..default()
                });
                continue;
            }
            list.spawn(Node {
                width: Val::Percent(100.0),
                justify_content: JustifyContent::SpaceBetween,
                align_items: AlignItems::Center,
                padding: UiRect::vertical(Val::Px(2.0)),
                ..default()
            })
            .with_children(|r| {
                r.spawn(body_text(label, 15.5, INK_DARK));
                r.spawn(body_text(
                    value,
                    15.5,
                    if label == "Bounty:" && snap.bounty > 0 {
                        CRIMSON
                    } else {
                        INK_BODY
                    },
                ));
            });
        }
    });
}
