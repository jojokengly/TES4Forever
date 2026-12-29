//! Live TES4 Oblivion GMST Bevy resource (`OblivionGmsts`).
//!
//! Strictly gated on [`nvf_assets::data::oblivion_game`]. When running Fallout:
//! New Vegas or TTW, this plugin never loads or mutates anything.
//!
//! Layers winning `Oblivion.esm` / ESP `GMST` overrides on top of
//! [`fnv_game::oblivion_gmst::ENGINE_GMST_DEFAULTS`] so Oblivion combat,
//! magic, barter, persuasion, bribe, lockpicking, training, alchemy, and stealth
//! formulas read canonical TES4 settings rather than FNV defaults.

use bevy::prelude::*;
use fnv_esm::LoadOrder;
use fnv_game::oblivion_gmst::{
    BarterGmsts, EnchantingGmsts, LockpickGmsts, OblivionGmstTable, PersuasionBribeGmsts,
    StealthGmsts, TrainingAndLuckGmsts,
};

use nvf_play::{PlaySet, PlayWorld};

/// Returns a process-wide cached canonical TES4 GMST table so callers needing a fallback
/// when `OblivionGmsts::table()` is `None` never heap-allocate per frame.
pub fn canonical_default_table() -> &'static OblivionGmstTable {
    static DEFAULTS: std::sync::OnceLock<OblivionGmstTable> = std::sync::OnceLock::new();
    DEFAULTS.get_or_init(OblivionGmstTable::canonical_defaults)
}

/// Bevy resource holding the live layered TES4 [`OblivionGmstTable`].
#[derive(Resource, Clone, Debug, Default)]
pub struct OblivionGmsts {
    pub table: Option<OblivionGmstTable>,
    pub loaded: bool,
    pub esm_overrides: usize,
}

impl OblivionGmsts {
    /// Loads winning `GMST` overrides once from `lo` (strictly TES4-only).
    /// Returns `true` if a fresh table was loaded on this call.
    pub fn ensure_loaded_from_load_order(&mut self, lo: &LoadOrder<'_>) -> bool {
        if self.loaded {
            return false;
        }
        self.loaded = true;
        if let Some(table) = OblivionGmstTable::load_from_load_order(lo) {
            self.esm_overrides = table.override_count();
            info!(
                "oblivion gmst: loaded {} overrides over {} canonical TES4 defaults",
                self.esm_overrides,
                OblivionGmstTable::default_count()
            );
            self.table = Some(table);
            true
        } else {
            false
        }
    }

    /// Construct directly from an already-built [`OblivionGmstTable`] (useful in tests).
    pub fn from_table(table: OblivionGmstTable) -> Self {
        let esm_overrides = table.override_count();
        Self {
            table: Some(table),
            loaded: true,
            esm_overrides,
        }
    }

    /// Borrow the loaded table if present.
    pub fn table(&self) -> Option<&OblivionGmstTable> {
        self.table.as_ref()
    }

    /// Read a float GMST override, falling back to canonical TES4 default, then `fallback`.
    pub fn float_or(&self, name: &str, fallback: f32) -> f32 {
        match self.table.as_ref() {
            Some(t) => t.float_or(name, fallback),
            None => fnv_game::oblivion_gmst::canonical_oblivion_default(name)
                .and_then(|v| v.as_f32())
                .unwrap_or(fallback),
        }
    }

    /// Read an integer GMST override, falling back to canonical TES4 default, then `fallback`.
    pub fn int_or(&self, name: &str, fallback: i32) -> i32 {
        match self.table.as_ref() {
            Some(t) => t.int_or(name, fallback),
            None => fnv_game::oblivion_gmst::canonical_oblivion_default(name)
                .and_then(|v| v.as_i32())
                .unwrap_or(fallback),
        }
    }

    pub fn stealth(&self) -> StealthGmsts {
        self.table.as_ref().unwrap_or_else(|| canonical_default_table()).stealth_gmsts()
    }

    pub fn barter(&self) -> BarterGmsts {
        self.table.as_ref().unwrap_or_else(|| canonical_default_table()).barter_gmsts()
    }

    pub fn persuasion_bribe(&self) -> PersuasionBribeGmsts {
        self.table.as_ref().unwrap_or_else(|| canonical_default_table()).persuasion_bribe_gmsts()
    }

    pub fn lockpick(&self) -> LockpickGmsts {
        self.table.as_ref().unwrap_or_else(|| canonical_default_table()).lockpick_gmsts()
    }

    pub fn enchanting(&self) -> EnchantingGmsts {
        self.table.as_ref().unwrap_or_else(|| canonical_default_table()).enchanting_gmsts()
    }

    pub fn training_and_luck(&self) -> TrainingAndLuckGmsts {
        self.table.as_ref().unwrap_or_else(|| canonical_default_table()).training_and_luck_gmsts()
    }
}

/// Plugin initializing and loading [`OblivionGmsts`] once at Oblivion startup.
/// Strictly gated on [`nvf_assets::data::oblivion_game`].
pub struct OblivionGmstsPlugin;

impl Plugin for OblivionGmstsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OblivionGmsts>()
            .add_systems(
                Update,
                init_oblivion_gmsts
                    .in_set(PlaySet::Input)
                    .run_if(nvf_assets::data::oblivion_game),
            )
            .add_systems(
                Update,
                sync_oblivion_move_speeds
                    .in_set(PlaySet::Input)
                    .run_if(nvf_assets::data::oblivion_game)
                    .run_if(in_state(nvf_play::PlayState::Playing)),
            );
    }
}

fn init_oblivion_gmsts(mut gmsts: ResMut<OblivionGmsts>, play_world: Option<Res<PlayWorld>>) {
    if gmsts.loaded {
        return;
    }
    if let Some(pw) = play_world {
        gmsts.ensure_loaded_from_load_order(pw.0.lo);
    }
}

/// Computes canonical Oblivion player `(walk, run)` speeds from live Oblivion character
/// state, equipped gear weight, weapon-drawn state, and GMSTs (`B41`), updating
/// `nvf_play::player::MoveSpeeds` strictly in Oblivion mode without affecting FNV.
pub fn compute_live_oblivion_move_speeds(
    obl: Option<&fnv_game::oblivion_rpg::OblivionCharacterState>,
    sim: Option<&nvf_play::sim::SimState>,
    play_world: Option<&PlayWorld>,
    weapon_drawn: bool,
    gmsts: Option<&OblivionGmsts>,
) -> nvf_play::player::MoveSpeeds {
    use fnv_game::oblivion_living_world::{
        compute_oblivion_walk_run_speeds, OblivionMovementInputs,
    };
    use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionSkill};
    use fnv_sim::forms::{BaseData, ItemKind};
    use fnv_sim::FormId;

    let speed = obl.map_or(40.0, |o| f32::from(o.attribute(OblivionAttribute::Speed)));
    let athletics = obl.map_or(5.0, |o| f32::from(o.skill(OblivionSkill::Athletics)));
    let strength = obl.map_or(40.0, |o| f32::from(o.attribute(OblivionAttribute::Strength)));
    let light_armor_skill = obl.map_or(5, |o| o.skill(OblivionSkill::LightArmor));
    let heavy_armor_skill = obl.map_or(5, |o| o.skill(OblivionSkill::HeavyArmor));

    let mut worn_light_weight = 0.0f32;
    let mut worn_heavy_weight = 0.0f32;
    let mut worn_other_weight = 0.0f32;
    let total_carry_weight = sim
        .and_then(|s| s.world.inspect_carried_weight(FormId::PLAYER_REF).ok())
        .unwrap_or(0.0) as f32;
    let lo = play_world.map(|pw| pw.0.lo);
    if let Some(sim_st) = sim {
        if let Some(inv) = sim_st
            .world
            .peek(FormId::PLAYER_REF)
            .and_then(|r| r.inventory.as_ref())
        {
            for (id, extra, count) in inv.groups() {
                if count <= 0 || !extra.equipped {
                    continue;
                }
                let Some(base) = sim_st.forms.get(id) else {
                    continue;
                };
                let BaseData::Item(it) = &base.data else {
                    continue;
                };
                let wt = it.weight.unwrap_or(0.0).max(0.0);
                if wt <= 0.0 {
                    continue;
                }
                match it.kind {
                    ItemKind::Armor => {
                        if sim_st.forms.sig(id) == Some(*b"ARMO") {
                            if it.armor_class == fnv_sim::forms::ArmorClass::Heavy {
                                worn_heavy_weight += wt;
                            } else {
                                worn_light_weight += wt;
                            }
                        } else if let Some((_, heavy, _, _, _)) =
                            lo.and_then(|lo| crate::oblivion_combat::decode_tes4_armor(lo, id))
                        {
                            if heavy {
                                worn_heavy_weight += wt;
                            } else {
                                worn_light_weight += wt;
                            }
                        } else {
                            worn_other_weight += wt;
                        }
                    }
                    ItemKind::Weapon => {
                        worn_other_weight += wt;
                    }
                    // Equipped arrows do not contribute to Oblivion WornWeight [documented: UESP CS Movement Game Settings].
                    _ => {}
                }
            }
        }
    }

    let inputs = OblivionMovementInputs {
        speed,
        athletics,
        strength,
        carry_weight: total_carry_weight,
        worn_light_weight,
        worn_heavy_weight,
        worn_other_weight,
        light_armor_skill,
        heavy_armor_skill,
        weapon_drawn,
        sneaking: false,
        running: false,
        swimming: false,
        race_height: 1.0,
    };
    let table = gmsts.and_then(|g| g.table()).unwrap_or_else(|| canonical_default_table());
    let (walk, run) = compute_oblivion_walk_run_speeds(&inputs, table);
    nvf_play::player::MoveSpeeds { walk, run }
}

fn sync_oblivion_move_speeds(
    script: Option<Res<nvf_play::script::ScriptState>>,
    sim: Option<Res<nvf_play::sim::SimState>>,
    play_world: Option<Res<PlayWorld>>,
    control: Option<Res<nvf_play::control::PlayerControl>>,
    gmsts: Option<Res<OblivionGmsts>>,
    mut speeds: Option<ResMut<nvf_play::player::MoveSpeeds>>,
) {
    let Some(ref mut speeds) = speeds else {
        return;
    };
    let obl = script
        .as_deref()
        .and_then(|s| s.rt.as_ref())
        .and_then(|rt| rt.game.player.oblivion.as_ref());
    let weapon_drawn = control.as_deref().is_some_and(|c| c.weapon_out);
    let next = compute_live_oblivion_move_speeds(
        obl,
        sim.as_deref(),
        play_world.as_deref(),
        weapon_drawn,
        gmsts.as_deref(),
    );
    if (speeds.walk - next.walk).abs() > 0.05 || (speeds.run - next.run).abs() > 0.05 {
        **speeds = next;
    }
}
