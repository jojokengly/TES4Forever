//! Oblivion (TES4) official-DLC compatibility surface.
//!
//! Loaded plugin records and scripts own every DLC quest stage, reward, upgrade,
//! blessing, and item effect. All serializable state shapes now live in
//! `fnv_oblivion::dlc_gates_state` and are re-exported here for 100% API compatibility.

use crate::game::Game;
use fnv_sim::FormId;

pub use fnv_oblivion::dlc_gates_state::{
    ArmoredHorseSlot, AtronachKind, BattlehornState, FelldewPhase, FrostcragState,
    HorseArmorKind, HorseArmorState, KnightsOfTheNineState, MehrunesRazorState,
    OblivionDlcState, OrreryState, ShiveringIslesState, SiCourtChoice, SpellTomesState,
    ThievesDenState, VileLairState, WayshrineDeity,
};

/// Official non-SI Oblivion DLC plugin filenames (case-insensitive load-order lookup).
pub const PLUGIN_KNIGHTS: &str = "Knights.esp";
pub const PLUGIN_FROSTCRAG: &str = "DLCFrostcrag.esp";
pub const PLUGIN_BATTLEHORN: &str = "DLCBattlehornCastle.esp";
pub const PLUGIN_VILE_LAIR: &str = "DLCVileLair.esp";
pub const PLUGIN_THIEVES_DEN: &str = "DLCThievesDen.esp";
pub const PLUGIN_ORRERY: &str = "DLCOrrery.esp";
pub const PLUGIN_MEHRUNES_RAZOR: &str = "DLCMehrunesRazor.esp";
pub const PLUGIN_SPELL_TOMES: &str = "DLCSpellTomes.esp";
pub const PLUGIN_HORSE_ARMOR: &str = "DLCHorseArmor.esp";

/// A plugin-relative 24-bit local FormID belonging to one of the 9 non-SI official
/// Oblivion DLC `.esp` plugins, resolved dynamically against the plugin's actual
/// runtime load-order index so all 10 official DLCs load simultaneously with zero
/// `0x01xxxxxx` FormID collisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DlcFormId {
    pub plugin: &'static str,
    pub local_id: u32,
}

impl DlcFormId {
    pub const fn new(plugin: &'static str, local_id: u32) -> Self {
        Self {
            plugin,
            local_id: local_id & 0x00FF_FFFF,
        }
    }

    pub const fn with_mod_index(self, mod_index: u8) -> FormId {
        FormId(((mod_index as u32) << 24) | (self.local_id & 0x00FF_FFFF))
    }

    pub fn resolve_in(self, data: &crate::data::GameData) -> Option<FormId> {
        dlc_mod_index(data, self.plugin).map(|idx| self.with_mod_index(idx))
    }

    pub fn resolve_or_default(self, data: &crate::data::GameData) -> FormId {
        self.resolve_in(data).unwrap_or(FormId(0))
    }

    pub fn matches(self, data: &crate::data::GameData, form: FormId) -> bool {
        (form.0 & 0x00FF_FFFF) == self.local_id
            && dlc_mod_index(data, self.plugin).is_some_and(|idx| (form.0 >> 24) == u32::from(idx))
    }
}

pub fn dlc_mod_index(data: &crate::data::GameData, plugin_name: &str) -> Option<u8> {
    data.load_order
        .iter()
        .position(|p| p.eq_ignore_ascii_case(plugin_name))
        .and_then(|i| u8::try_from(i).ok())
}

pub const WRLD_SE_WORLD: FormId = FormId(0x0000_9F18);
pub const WRLD_SE_THE_FRINGE: FormId = FormId(0x0001_1F7B);
pub const WRLD_SE_THE_FRINGE_ORDERED: FormId = FormId(0x0001_1F7C);
pub const WRLD_SE_BLISS: FormId = FormId(0x0001_1F7D);
pub const WRLD_SE_CRUCIBLE: FormId = FormId(0x0001_1F7E);
pub const WRLD_SE_PALACE: FormId = FormId(0x0001_22E5);
pub const QUST_SE01_DOOR: FormId = FormId(0x0001_33BF);
pub const ACTI_SE_OBELISK_NEW: FormId = FormId(0x0008_D305);

pub const QUST_ND_PILGRIM: DlcFormId = DlcFormId::new(PLUGIN_KNIGHTS, 0x00_2D41);

pub const QUST_FROSTCRAG: DlcFormId = DlcFormId::new(PLUGIN_FROSTCRAG, 0x00_0D53);
pub const ACTI_FROSTCRAG_ATRONACH_ALTAR: DlcFormId = DlcFormId::new(PLUGIN_FROSTCRAG, 0x00_0D18);
pub const ACTI_FROSTCRAG_ALCHEMY_STATION: DlcFormId = DlcFormId::new(PLUGIN_FROSTCRAG, 0x00_858B);
pub const FROSTCRAG_ATRONACH_SALT_COST: i32 = 3;

pub fn summon_frostcrag_atronach(
    _game: &mut Game<'_>,
    _state: &mut FrostcragState,
    _kind: AtronachKind,
    _salt_item: FormId,
) -> bool {
    false
}

pub const QUST_BATTLEHORN: DlcFormId = DlcFormId::new(PLUGIN_BATTLEHORN, 0x00_B089);
pub const ACTI_BATTLEHORN_DWEMER_FORGE: DlcFormId = DlcFormId::new(PLUGIN_BATTLEHORN, 0x00_A69F);
pub const BATTLEHORN_ARMORER_BUFF_AMOUNT: i32 = 15;

pub const QUST_VILE_LAIR: DlcFormId = DlcFormId::new(PLUGIN_VILE_LAIR, 0x00_41C4);
pub const ACTI_FONT_OF_RENEWAL: DlcFormId = DlcFormId::new(PLUGIN_VILE_LAIR, 0x00_30E7);
pub const INGR_PURGEBLOOD_SALTS: DlcFormId = DlcFormId::new(PLUGIN_VILE_LAIR, 0x00_1372);
pub const ACTI_SHRINE_OF_SITHIS: DlcFormId = DlcFormId::new(PLUGIN_VILE_LAIR, 0x00_1378);
pub const MISC_ICHOR_OF_SITHIS: DlcFormId = DlcFormId::new(PLUGIN_VILE_LAIR, 0x00_4B9B);

pub fn use_font_of_renewal(
    _game: &mut Game<'_>,
    _state: &mut VileLairState,
    _salts_item: FormId,
) -> bool {
    false
}

pub fn pray_shrine_of_sithis(
    _game: &mut Game<'_>,
    _state: &mut VileLairState,
    _ichor_item: FormId,
    _game_day: f32,
) -> Option<FormId> {
    None
}

pub const QUST_THIEVES_DEN: DlcFormId = DlcFormId::new(PLUGIN_THIEVES_DEN, 0x00_3E84);

pub const QUST_ORRERY: DlcFormId = DlcFormId::new(PLUGIN_ORRERY, 0x11_B9FB);

pub fn cyclic_phase_index(elapsed: f32, period: f32, buckets: usize) -> usize {
    if buckets == 0 || !period.is_finite() || period <= 0.0 {
        return 0;
    }
    let wrapped = elapsed.rem_euclid(period);
    let step = period / buckets as f32;
    ((wrapped / step).floor() as usize).min(buckets - 1)
}

pub const QUST_MEHRUNES_RAZOR: DlcFormId = DlcFormId::new(PLUGIN_MEHRUNES_RAZOR, 0x00_0ED9);
pub const WEAP_MEHRUNES_RAZOR_01: DlcFormId = DlcFormId::new(PLUGIN_MEHRUNES_RAZOR, 0x00_1AB0);
pub const INGR_DL9_BEATING_HEART: DlcFormId = DlcFormId::new(PLUGIN_MEHRUNES_RAZOR, 0x00_1AF2);

pub const QUST_HORSE_ARMOR: DlcFormId = DlcFormId::new(PLUGIN_HORSE_ARMOR, 0x00_0CEC);
pub const NPC_SNAK_GRA_BURA: FormId = FormId(0x0006_B32B);

pub fn tick_live_dlc(_game: &mut Game<'_>, _dt: f32, _alchemy: f32, _forge: f32) {}

#[derive(Clone, Copy)]
pub enum IslesEvent {
    Used(FormId),
    Killed(FormId),
}

pub fn dispatch_isles_event(_game: &mut Game<'_>, _event: IslesEvent) -> bool {
    false
}
