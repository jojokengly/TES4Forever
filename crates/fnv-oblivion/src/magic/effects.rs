//! Exhaustive dispatch for all 145 TES4 `MGEF` binary record format signatures,
//! plus record-driven `RACE`/`BSGN` passive origin profile resolution.
//!
//! **Format Signatures vs. Authored Content:**
//! - The 4-byte codes in `ALL_OBLIVION_MGEF_SIGS` are TES4 binary record format
//!   opcodes (`MGEF` / `EFID` / `EFIT` signatures, e.g. `FIDG`, `RSNW`, `WABR`),
//!   analogous to instruction opcodes in the TES4 ESM format `[observed: Oblivion.esm]`.
//! - Authored character content (racial bonuses, birthsign bonuses, powers, and spells)
//!   MUST come from loaded winning `RACE`/`BSGN`/`SPEL` records via
//!   [`resolve_origin_profile_from_load_order`], never from hardcoded content tables.

use fnv_esm::LoadOrder;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};

use super::{
    apply_duration_effectiveness, apply_spell_effectiveness, mind_control_max_level, BoundSlot,
    EffectItemDef, MagicSchool, OblivionMagicData, OblivionMagicEffectDef, ResistKind,
    ResistProfile, SpellCuePaths, SummonTargetKind, AV_RESIST_DISEASE, AV_RESIST_FIRE,
    AV_RESIST_FROST, AV_RESIST_MAGIC, AV_RESIST_PARALYSIS, AV_RESIST_SHOCK,
};
use crate::rpg::{OblivionAttribute, OblivionSkill};

/// Canonical duration for 24-hour Greater Powers in game seconds
/// `[documented: UESP Oblivion Powers]`.
pub const GREATER_POWER_COOLDOWN_SECS: f32 = 86_400.0;

/// Carry weight multiplier per point of Strength (`Strength * 5`)
/// `[documented: Oblivion fActorStrengthEncumbranceMult = 5.0]`.
pub const ENCUMBRANCE_STRENGTH_MULT: f32 = 5.0;

/// All 145 exact `MGEF` 4-byte signatures present in `Oblivion.esm`
/// `[observed: Oblivion.esm/BSA]`.
pub const ALL_OBLIVION_MGEF_SIGS: [[u8; 4]; 145] = [
    // Alteration (11)
    *b"BRDN", *b"FISH", *b"FRSH", *b"FTHR", *b"LISH", *b"LOCK", *b"OPEN", *b"SEFF", *b"SHLD",
    *b"WABR", *b"WAWA",
    // Conjuration (62: 8 bound armor + 13 bound weapon + 2 utility + 39 summon)
    *b"BABO", *b"BACU", *b"BAGA", *b"BAGR", *b"BAHE", *b"BASH", *b"MYHL", *b"MYTH",
    *b"BW01", *b"BW02", *b"BW03", *b"BW04", *b"BW05", *b"BW06", *b"BW07", *b"BW08",
    *b"BWAX", *b"BWBO", *b"BWDA", *b"BWMA", *b"BWSW",
    *b"REAN", *b"TURN",
    *b"Z001", *b"Z002", *b"Z003", *b"Z004", *b"Z005", *b"Z006", *b"Z007", *b"Z008", *b"Z009",
    *b"Z010", *b"Z011", *b"Z012", *b"Z013", *b"Z014", *b"Z015", *b"Z016", *b"Z017", *b"Z018",
    *b"Z019", *b"ZCLA", *b"ZDAE", *b"ZDRE", *b"ZDRL", *b"ZFIA", *b"ZFRA", *b"ZGHO", *b"ZHDZ",
    *b"ZLIC", *b"ZSCA", *b"ZSKA", *b"ZSKC", *b"ZSKE", *b"ZSKH", *b"ZSPD", *b"ZSTA", *b"ZWRA",
    *b"ZWRL", *b"ZXIV", *b"ZZOM",
    // Destruction (25)
    *b"DGAT", *b"DGFA", *b"DGHE", *b"DGSP", *b"DIAR", *b"DIWE", *b"DRAT", *b"DRFA", *b"DRHE",
    *b"DRSK", *b"DRSP", *b"FIDG", *b"FRDG", *b"POSN", *b"SHDG", *b"STMA", *b"SUDG", *b"VAMP",
    *b"WKDI", *b"WKFI", *b"WKFR", *b"WKMA", *b"WKNW", *b"WKPO", *b"WKSH",
    // Illusion (14)
    *b"CALM", *b"CHML", *b"CHRM", *b"COCR", *b"COHU", *b"DARK", *b"DEMO", *b"FRNZ", *b"INVI",
    *b"LGHT", *b"NEYE", *b"PARA", *b"RALY", *b"SLNC",
    // Mysticism (7)
    *b"DSPL", *b"DTCT", *b"REDG", *b"RFLC", *b"SABS", *b"STRP", *b"TELE",
    // Restoration (26)
    *b"ABAT", *b"ABFA", *b"ABHE", *b"ABSK", *b"ABSP", *b"CUDI", *b"CUPA", *b"CUPO", *b"FOAT",
    *b"FOFA", *b"FOHE", *b"FOMM", *b"FOSK", *b"FOSP", *b"REAT", *b"REFA", *b"REHE", *b"RESP",
    *b"RSDI", *b"RSFI", *b"RSFR", *b"RSMA", *b"RSNW", *b"RSPA", *b"RSPO", *b"RSSH",
];

/// Exhaustive classification of all 145 Oblivion `MGEF` signatures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MgefKind {
    // Alteration (11)
    Burden,
    FireShield,
    FrostShield,
    Feather,
    ShockShield,
    LockDeprecated,
    Open,
    ScriptEffect,
    Shield,
    WaterBreathing,
    WaterWalking,

    // Conjuration: Bound Armor (8)
    BoundBoots,
    BoundCuirass,
    BoundGauntlets,
    BoundGreaves,
    BoundHelmet,
    BoundShield,
    BoundMythicDawnHelm,
    BoundMythicDawnArmor,

    // Conjuration: Bound Weapons (13)
    BoundOrderWeapon1,
    BoundOrderWeapon2,
    BoundOrderWeapon3,
    BoundOrderWeapon4,
    BoundOrderWeapon5,
    BoundOrderWeapon6,
    SummonStaffOfSheogorath,
    BoundPriestDagger,
    BoundAxe,
    BoundBow,
    BoundDagger,
    BoundMace,
    BoundSword,

    // Conjuration: Utility (2)
    Reanimate,
    TurnUndead,

    // Conjuration: Summons (39)
    SummonRufiosGhost,
    SummonAncestorGuardian,
    SummonSpiderling,
    SummonFleshAtronachLeveled,
    SummonBear,
    SummonGluttonousHunger,
    SummonRavenousHunger,
    SummonVoraciousHunger,
    SummonDarkSeducer,
    SummonGoldenSaint,
    WabbaSummon,
    SummonDecrepitShambles,
    SummonShambles,
    SummonRepleteShambles,
    SummonHunger,
    SummonMangledFleshAtronach,
    SummonTornFleshAtronach,
    SummonStitchedFleshAtronach,
    SummonSewnFleshAtronach,
    SummonClannfear,
    SummonDaedroth,
    SummonDremora,
    SummonDremoraLord,
    SummonFlameAtronach,
    SummonFrostAtronach,
    SummonGhost,
    SummonHeadlessZombie,
    SummonLich,
    SummonScamp,
    SummonSkeletonGuardian,
    SummonSkeletonChampion,
    SummonSkeleton,
    SummonSkeletonHero,
    SummonSpiderDaedra,
    SummonStormAtronach,
    SummonFadedWraith,
    SummonGloomWraith,
    SummonXivilai,
    SummonZombie,

    // Destruction (25)
    DamageAttribute,
    DamageFatigue,
    DamageHealth,
    DamageMagicka,
    DisintegrateArmor,
    DisintegrateWeapon,
    DrainAttribute,
    DrainFatigue,
    DrainHealth,
    DrainSkill,
    DrainMagicka,
    FireDamage,
    FrostDamage,
    PoisonInfo,
    ShockDamage,
    StuntedMagicka,
    SunDamage,
    Vampirism,
    WeaknessDisease,
    WeaknessFire,
    WeaknessFrost,
    WeaknessMagic,
    WeaknessNormalWeapons,
    WeaknessPoison,
    WeaknessShock,

    // Illusion (14)
    Calm,
    Chameleon,
    Charm,
    CommandCreature,
    CommandHumanoid,
    DarknessDeprecated,
    Demoralize,
    Frenzy,
    Invisibility,
    Light,
    NightEye,
    Paralyze,
    Rally,
    Silence,

    // Mysticism (7)
    Dispel,
    DetectLife,
    ReflectDamage,
    ReflectSpell,
    SpellAbsorption,
    SoulTrap,
    Telekinesis,

    // Restoration (26)
    AbsorbAttribute,
    AbsorbFatigue,
    AbsorbHealth,
    AbsorbSkill,
    AbsorbMagicka,
    CureDisease,
    CureParalysis,
    CurePoison,
    FortifyAttribute,
    FortifyFatigue,
    FortifyHealth,
    FortifyMagickaMultiplier,
    FortifySkill,
    FortifyMagicka,
    RestoreAttribute,
    RestoreFatigue,
    RestoreHealth,
    RestoreMagicka,
    ResistDisease,
    ResistFire,
    ResistFrost,
    ResistMagic,
    ResistNormalWeapons,
    ResistParalysis,
    ResistPoison,
    ResistShock,
}

impl MgefKind {
    /// Maps an exact 4-byte `MGEF` signature to its typed `MgefKind`.
    pub fn from_sig(sig: [u8; 4]) -> Option<Self> {
        Some(match &sig {
            // Alteration
            b"BRDN" => Self::Burden,
            b"FISH" => Self::FireShield,
            b"FRSH" => Self::FrostShield,
            b"FTHR" => Self::Feather,
            b"LISH" => Self::ShockShield,
            b"LOCK" => Self::LockDeprecated,
            b"OPEN" => Self::Open,
            b"SEFF" => Self::ScriptEffect,
            b"SHLD" => Self::Shield,
            b"WABR" => Self::WaterBreathing,
            b"WAWA" => Self::WaterWalking,
            // Conjuration bound armor
            b"BABO" => Self::BoundBoots,
            b"BACU" => Self::BoundCuirass,
            b"BAGA" => Self::BoundGauntlets,
            b"BAGR" => Self::BoundGreaves,
            b"BAHE" => Self::BoundHelmet,
            b"BASH" => Self::BoundShield,
            b"MYHL" => Self::BoundMythicDawnHelm,
            b"MYTH" => Self::BoundMythicDawnArmor,
            // Conjuration bound weapons
            b"BW01" => Self::BoundOrderWeapon1,
            b"BW02" => Self::BoundOrderWeapon2,
            b"BW03" => Self::BoundOrderWeapon3,
            b"BW04" => Self::BoundOrderWeapon4,
            b"BW05" => Self::BoundOrderWeapon5,
            b"BW06" => Self::BoundOrderWeapon6,
            b"BW07" => Self::SummonStaffOfSheogorath,
            b"BW08" => Self::BoundPriestDagger,
            b"BWAX" => Self::BoundAxe,
            b"BWBO" => Self::BoundBow,
            b"BWDA" => Self::BoundDagger,
            b"BWMA" => Self::BoundMace,
            b"BWSW" => Self::BoundSword,
            // Conjuration utility
            b"REAN" => Self::Reanimate,
            b"TURN" => Self::TurnUndead,
            // Conjuration summons
            b"Z001" => Self::SummonRufiosGhost,
            b"Z002" => Self::SummonAncestorGuardian,
            b"Z003" => Self::SummonSpiderling,
            b"Z004" => Self::SummonFleshAtronachLeveled,
            b"Z005" => Self::SummonBear,
            b"Z006" => Self::SummonGluttonousHunger,
            b"Z007" => Self::SummonRavenousHunger,
            b"Z008" => Self::SummonVoraciousHunger,
            b"Z009" => Self::SummonDarkSeducer,
            b"Z010" => Self::SummonGoldenSaint,
            b"Z011" => Self::WabbaSummon,
            b"Z012" => Self::SummonDecrepitShambles,
            b"Z013" => Self::SummonShambles,
            b"Z014" => Self::SummonRepleteShambles,
            b"Z015" => Self::SummonHunger,
            b"Z016" => Self::SummonMangledFleshAtronach,
            b"Z017" => Self::SummonTornFleshAtronach,
            b"Z018" => Self::SummonStitchedFleshAtronach,
            b"Z019" => Self::SummonSewnFleshAtronach,
            b"ZCLA" => Self::SummonClannfear,
            b"ZDAE" => Self::SummonDaedroth,
            b"ZDRE" => Self::SummonDremora,
            b"ZDRL" => Self::SummonDremoraLord,
            b"ZFIA" => Self::SummonFlameAtronach,
            b"ZFRA" => Self::SummonFrostAtronach,
            b"ZGHO" => Self::SummonGhost,
            b"ZHDZ" => Self::SummonHeadlessZombie,
            b"ZLIC" => Self::SummonLich,
            b"ZSCA" => Self::SummonScamp,
            b"ZSKA" => Self::SummonSkeletonGuardian,
            b"ZSKC" => Self::SummonSkeletonChampion,
            b"ZSKE" => Self::SummonSkeleton,
            b"ZSKH" => Self::SummonSkeletonHero,
            b"ZSPD" => Self::SummonSpiderDaedra,
            b"ZSTA" => Self::SummonStormAtronach,
            b"ZWRA" => Self::SummonFadedWraith,
            b"ZWRL" => Self::SummonGloomWraith,
            b"ZXIV" => Self::SummonXivilai,
            b"ZZOM" => Self::SummonZombie,
            // Destruction
            b"DGAT" => Self::DamageAttribute,
            b"DGFA" => Self::DamageFatigue,
            b"DGHE" => Self::DamageHealth,
            b"DGSP" => Self::DamageMagicka,
            b"DIAR" => Self::DisintegrateArmor,
            b"DIWE" => Self::DisintegrateWeapon,
            b"DRAT" => Self::DrainAttribute,
            b"DRFA" => Self::DrainFatigue,
            b"DRHE" => Self::DrainHealth,
            b"DRSK" => Self::DrainSkill,
            b"DRSP" => Self::DrainMagicka,
            b"FIDG" => Self::FireDamage,
            b"FRDG" => Self::FrostDamage,
            b"POSN" => Self::PoisonInfo,
            b"SHDG" => Self::ShockDamage,
            b"STMA" => Self::StuntedMagicka,
            b"SUDG" => Self::SunDamage,
            b"VAMP" => Self::Vampirism,
            b"WKDI" => Self::WeaknessDisease,
            b"WKFI" => Self::WeaknessFire,
            b"WKFR" => Self::WeaknessFrost,
            b"WKMA" => Self::WeaknessMagic,
            b"WKNW" => Self::WeaknessNormalWeapons,
            b"WKPO" => Self::WeaknessPoison,
            b"WKSH" => Self::WeaknessShock,
            // Illusion
            b"CALM" => Self::Calm,
            b"CHML" => Self::Chameleon,
            b"CHRM" => Self::Charm,
            b"COCR" => Self::CommandCreature,
            b"COHU" => Self::CommandHumanoid,
            b"DARK" => Self::DarknessDeprecated,
            b"DEMO" => Self::Demoralize,
            b"FRNZ" => Self::Frenzy,
            b"INVI" => Self::Invisibility,
            b"LGHT" => Self::Light,
            b"NEYE" => Self::NightEye,
            b"PARA" => Self::Paralyze,
            b"RALY" => Self::Rally,
            b"SLNC" => Self::Silence,
            // Mysticism
            b"DSPL" => Self::Dispel,
            b"DTCT" => Self::DetectLife,
            b"REDG" => Self::ReflectDamage,
            b"RFLC" => Self::ReflectSpell,
            b"SABS" => Self::SpellAbsorption,
            b"STRP" => Self::SoulTrap,
            b"TELE" => Self::Telekinesis,
            // Restoration
            b"ABAT" => Self::AbsorbAttribute,
            b"ABFA" => Self::AbsorbFatigue,
            b"ABHE" => Self::AbsorbHealth,
            b"ABSK" => Self::AbsorbSkill,
            b"ABSP" => Self::AbsorbMagicka,
            b"CUDI" => Self::CureDisease,
            b"CUPA" => Self::CureParalysis,
            b"CUPO" => Self::CurePoison,
            b"FOAT" => Self::FortifyAttribute,
            b"FOFA" => Self::FortifyFatigue,
            b"FOHE" => Self::FortifyHealth,
            b"FOMM" => Self::FortifyMagickaMultiplier,
            b"FOSK" => Self::FortifySkill,
            b"FOSP" => Self::FortifyMagicka,
            b"REAT" => Self::RestoreAttribute,
            b"REFA" => Self::RestoreFatigue,
            b"REHE" => Self::RestoreHealth,
            b"RESP" => Self::RestoreMagicka,
            b"RSDI" => Self::ResistDisease,
            b"RSFI" => Self::ResistFire,
            b"RSFR" => Self::ResistFrost,
            b"RSMA" => Self::ResistMagic,
            b"RSNW" => Self::ResistNormalWeapons,
            b"RSPA" => Self::ResistParalysis,
            b"RSPO" => Self::ResistPoison,
            b"RSSH" => Self::ResistShock,
            _ => return None,
        })
    }

    pub const fn sig(self) -> [u8; 4] {
        match self {
            Self::Burden => *b"BRDN",
            Self::FireShield => *b"FISH",
            Self::FrostShield => *b"FRSH",
            Self::Feather => *b"FTHR",
            Self::ShockShield => *b"LISH",
            Self::LockDeprecated => *b"LOCK",
            Self::Open => *b"OPEN",
            Self::ScriptEffect => *b"SEFF",
            Self::Shield => *b"SHLD",
            Self::WaterBreathing => *b"WABR",
            Self::WaterWalking => *b"WAWA",
            Self::BoundBoots => *b"BABO",
            Self::BoundCuirass => *b"BACU",
            Self::BoundGauntlets => *b"BAGA",
            Self::BoundGreaves => *b"BAGR",
            Self::BoundHelmet => *b"BAHE",
            Self::BoundShield => *b"BASH",
            Self::BoundMythicDawnHelm => *b"MYHL",
            Self::BoundMythicDawnArmor => *b"MYTH",
            Self::BoundOrderWeapon1 => *b"BW01",
            Self::BoundOrderWeapon2 => *b"BW02",
            Self::BoundOrderWeapon3 => *b"BW03",
            Self::BoundOrderWeapon4 => *b"BW04",
            Self::BoundOrderWeapon5 => *b"BW05",
            Self::BoundOrderWeapon6 => *b"BW06",
            Self::SummonStaffOfSheogorath => *b"BW07",
            Self::BoundPriestDagger => *b"BW08",
            Self::BoundAxe => *b"BWAX",
            Self::BoundBow => *b"BWBO",
            Self::BoundDagger => *b"BWDA",
            Self::BoundMace => *b"BWMA",
            Self::BoundSword => *b"BWSW",
            Self::Reanimate => *b"REAN",
            Self::TurnUndead => *b"TURN",
            Self::SummonRufiosGhost => *b"Z001",
            Self::SummonAncestorGuardian => *b"Z002",
            Self::SummonSpiderling => *b"Z003",
            Self::SummonFleshAtronachLeveled => *b"Z004",
            Self::SummonBear => *b"Z005",
            Self::SummonGluttonousHunger => *b"Z006",
            Self::SummonRavenousHunger => *b"Z007",
            Self::SummonVoraciousHunger => *b"Z008",
            Self::SummonDarkSeducer => *b"Z009",
            Self::SummonGoldenSaint => *b"Z010",
            Self::WabbaSummon => *b"Z011",
            Self::SummonDecrepitShambles => *b"Z012",
            Self::SummonShambles => *b"Z013",
            Self::SummonRepleteShambles => *b"Z014",
            Self::SummonHunger => *b"Z015",
            Self::SummonMangledFleshAtronach => *b"Z016",
            Self::SummonTornFleshAtronach => *b"Z017",
            Self::SummonStitchedFleshAtronach => *b"Z018",
            Self::SummonSewnFleshAtronach => *b"Z019",
            Self::SummonClannfear => *b"ZCLA",
            Self::SummonDaedroth => *b"ZDAE",
            Self::SummonDremora => *b"ZDRE",
            Self::SummonDremoraLord => *b"ZDRL",
            Self::SummonFlameAtronach => *b"ZFIA",
            Self::SummonFrostAtronach => *b"ZFRA",
            Self::SummonGhost => *b"ZGHO",
            Self::SummonHeadlessZombie => *b"ZHDZ",
            Self::SummonLich => *b"ZLIC",
            Self::SummonScamp => *b"ZSCA",
            Self::SummonSkeletonGuardian => *b"ZSKA",
            Self::SummonSkeletonChampion => *b"ZSKC",
            Self::SummonSkeleton => *b"ZSKE",
            Self::SummonSkeletonHero => *b"ZSKH",
            Self::SummonSpiderDaedra => *b"ZSPD",
            Self::SummonStormAtronach => *b"ZSTA",
            Self::SummonFadedWraith => *b"ZWRA",
            Self::SummonGloomWraith => *b"ZWRL",
            Self::SummonXivilai => *b"ZXIV",
            Self::SummonZombie => *b"ZZOM",
            Self::DamageAttribute => *b"DGAT",
            Self::DamageFatigue => *b"DGFA",
            Self::DamageHealth => *b"DGHE",
            Self::DamageMagicka => *b"DGSP",
            Self::DisintegrateArmor => *b"DIAR",
            Self::DisintegrateWeapon => *b"DIWE",
            Self::DrainAttribute => *b"DRAT",
            Self::DrainFatigue => *b"DRFA",
            Self::DrainHealth => *b"DRHE",
            Self::DrainSkill => *b"DRSK",
            Self::DrainMagicka => *b"DRSP",
            Self::FireDamage => *b"FIDG",
            Self::FrostDamage => *b"FRDG",
            Self::PoisonInfo => *b"POSN",
            Self::ShockDamage => *b"SHDG",
            Self::StuntedMagicka => *b"STMA",
            Self::SunDamage => *b"SUDG",
            Self::Vampirism => *b"VAMP",
            Self::WeaknessDisease => *b"WKDI",
            Self::WeaknessFire => *b"WKFI",
            Self::WeaknessFrost => *b"WKFR",
            Self::WeaknessMagic => *b"WKMA",
            Self::WeaknessNormalWeapons => *b"WKNW",
            Self::WeaknessPoison => *b"WKPO",
            Self::WeaknessShock => *b"WKSH",
            Self::Calm => *b"CALM",
            Self::Chameleon => *b"CHML",
            Self::Charm => *b"CHRM",
            Self::CommandCreature => *b"COCR",
            Self::CommandHumanoid => *b"COHU",
            Self::DarknessDeprecated => *b"DARK",
            Self::Demoralize => *b"DEMO",
            Self::Frenzy => *b"FRNZ",
            Self::Invisibility => *b"INVI",
            Self::Light => *b"LGHT",
            Self::NightEye => *b"NEYE",
            Self::Paralyze => *b"PARA",
            Self::Rally => *b"RALY",
            Self::Silence => *b"SLNC",
            Self::Dispel => *b"DSPL",
            Self::DetectLife => *b"DTCT",
            Self::ReflectDamage => *b"REDG",
            Self::ReflectSpell => *b"RFLC",
            Self::SpellAbsorption => *b"SABS",
            Self::SoulTrap => *b"STRP",
            Self::Telekinesis => *b"TELE",
            Self::AbsorbAttribute => *b"ABAT",
            Self::AbsorbFatigue => *b"ABFA",
            Self::AbsorbHealth => *b"ABHE",
            Self::AbsorbSkill => *b"ABSK",
            Self::AbsorbMagicka => *b"ABSP",
            Self::CureDisease => *b"CUDI",
            Self::CureParalysis => *b"CUPA",
            Self::CurePoison => *b"CUPO",
            Self::FortifyAttribute => *b"FOAT",
            Self::FortifyFatigue => *b"FOFA",
            Self::FortifyHealth => *b"FOHE",
            Self::FortifyMagickaMultiplier => *b"FOMM",
            Self::FortifySkill => *b"FOSK",
            Self::FortifyMagicka => *b"FOSP",
            Self::RestoreAttribute => *b"REAT",
            Self::RestoreFatigue => *b"REFA",
            Self::RestoreHealth => *b"REHE",
            Self::RestoreMagicka => *b"RESP",
            Self::ResistDisease => *b"RSDI",
            Self::ResistFire => *b"RSFI",
            Self::ResistFrost => *b"RSFR",
            Self::ResistMagic => *b"RSMA",
            Self::ResistNormalWeapons => *b"RSNW",
            Self::ResistParalysis => *b"RSPA",
            Self::ResistPoison => *b"RSPO",
            Self::ResistShock => *b"RSSH",
        }
    }

    pub const fn school(self) -> MagicSchool {
        match self {
            Self::Burden
            | Self::FireShield
            | Self::FrostShield
            | Self::Feather
            | Self::ShockShield
            | Self::LockDeprecated
            | Self::Open
            | Self::ScriptEffect
            | Self::Shield
            | Self::WaterBreathing
            | Self::WaterWalking => MagicSchool::Alteration,

            Self::BoundBoots
            | Self::BoundCuirass
            | Self::BoundGauntlets
            | Self::BoundGreaves
            | Self::BoundHelmet
            | Self::BoundShield
            | Self::BoundMythicDawnHelm
            | Self::BoundMythicDawnArmor
            | Self::BoundOrderWeapon1
            | Self::BoundOrderWeapon2
            | Self::BoundOrderWeapon3
            | Self::BoundOrderWeapon4
            | Self::BoundOrderWeapon5
            | Self::BoundOrderWeapon6
            | Self::SummonStaffOfSheogorath
            | Self::BoundPriestDagger
            | Self::BoundAxe
            | Self::BoundBow
            | Self::BoundDagger
            | Self::BoundMace
            | Self::BoundSword
            | Self::Reanimate
            | Self::TurnUndead
            | Self::SummonRufiosGhost
            | Self::SummonAncestorGuardian
            | Self::SummonSpiderling
            | Self::SummonFleshAtronachLeveled
            | Self::SummonBear
            | Self::SummonGluttonousHunger
            | Self::SummonRavenousHunger
            | Self::SummonVoraciousHunger
            | Self::SummonDarkSeducer
            | Self::SummonGoldenSaint
            | Self::WabbaSummon
            | Self::SummonDecrepitShambles
            | Self::SummonShambles
            | Self::SummonRepleteShambles
            | Self::SummonHunger
            | Self::SummonMangledFleshAtronach
            | Self::SummonTornFleshAtronach
            | Self::SummonStitchedFleshAtronach
            | Self::SummonSewnFleshAtronach
            | Self::SummonClannfear
            | Self::SummonDaedroth
            | Self::SummonDremora
            | Self::SummonDremoraLord
            | Self::SummonFlameAtronach
            | Self::SummonFrostAtronach
            | Self::SummonGhost
            | Self::SummonHeadlessZombie
            | Self::SummonLich
            | Self::SummonScamp
            | Self::SummonSkeletonGuardian
            | Self::SummonSkeletonChampion
            | Self::SummonSkeleton
            | Self::SummonSkeletonHero
            | Self::SummonSpiderDaedra
            | Self::SummonStormAtronach
            | Self::SummonFadedWraith
            | Self::SummonGloomWraith
            | Self::SummonXivilai
            | Self::SummonZombie => MagicSchool::Conjuration,

            Self::DamageAttribute
            | Self::DamageFatigue
            | Self::DamageHealth
            | Self::DamageMagicka
            | Self::DisintegrateArmor
            | Self::DisintegrateWeapon
            | Self::DrainAttribute
            | Self::DrainFatigue
            | Self::DrainHealth
            | Self::DrainSkill
            | Self::DrainMagicka
            | Self::FireDamage
            | Self::FrostDamage
            | Self::PoisonInfo
            | Self::ShockDamage
            | Self::StuntedMagicka
            | Self::SunDamage
            | Self::Vampirism
            | Self::WeaknessDisease
            | Self::WeaknessFire
            | Self::WeaknessFrost
            | Self::WeaknessMagic
            | Self::WeaknessNormalWeapons
            | Self::WeaknessPoison
            | Self::WeaknessShock => MagicSchool::Destruction,

            Self::Calm
            | Self::Chameleon
            | Self::Charm
            | Self::CommandCreature
            | Self::CommandHumanoid
            | Self::DarknessDeprecated
            | Self::Demoralize
            | Self::Frenzy
            | Self::Invisibility
            | Self::Light
            | Self::NightEye
            | Self::Paralyze
            | Self::Rally
            | Self::Silence => MagicSchool::Illusion,

            Self::Dispel
            | Self::DetectLife
            | Self::ReflectDamage
            | Self::ReflectSpell
            | Self::SpellAbsorption
            | Self::SoulTrap
            | Self::Telekinesis => MagicSchool::Mysticism,

            Self::AbsorbAttribute
            | Self::AbsorbFatigue
            | Self::AbsorbHealth
            | Self::AbsorbSkill
            | Self::AbsorbMagicka
            | Self::CureDisease
            | Self::CureParalysis
            | Self::CurePoison
            | Self::FortifyAttribute
            | Self::FortifyFatigue
            | Self::FortifyHealth
            | Self::FortifyMagickaMultiplier
            | Self::FortifySkill
            | Self::FortifyMagicka
            | Self::RestoreAttribute
            | Self::RestoreFatigue
            | Self::RestoreHealth
            | Self::RestoreMagicka
            | Self::ResistDisease
            | Self::ResistFire
            | Self::ResistFrost
            | Self::ResistMagic
            | Self::ResistNormalWeapons
            | Self::ResistParalysis
            | Self::ResistPoison
            | Self::ResistShock => MagicSchool::Restoration,
        }
    }

    pub const fn is_deprecated(self) -> bool {
        matches!(self, Self::LockDeprecated | Self::DarknessDeprecated)
    }

    pub const fn is_summon(self) -> bool {
        matches!(
            self,
            Self::SummonRufiosGhost
                | Self::SummonAncestorGuardian
                | Self::SummonSpiderling
                | Self::SummonFleshAtronachLeveled
                | Self::SummonBear
                | Self::SummonGluttonousHunger
                | Self::SummonRavenousHunger
                | Self::SummonVoraciousHunger
                | Self::SummonDarkSeducer
                | Self::SummonGoldenSaint
                | Self::WabbaSummon
                | Self::SummonDecrepitShambles
                | Self::SummonShambles
                | Self::SummonRepleteShambles
                | Self::SummonHunger
                | Self::SummonMangledFleshAtronach
                | Self::SummonTornFleshAtronach
                | Self::SummonStitchedFleshAtronach
                | Self::SummonSewnFleshAtronach
                | Self::SummonClannfear
                | Self::SummonDaedroth
                | Self::SummonDremora
                | Self::SummonDremoraLord
                | Self::SummonFlameAtronach
                | Self::SummonFrostAtronach
                | Self::SummonGhost
                | Self::SummonHeadlessZombie
                | Self::SummonLich
                | Self::SummonScamp
                | Self::SummonSkeletonGuardian
                | Self::SummonSkeletonChampion
                | Self::SummonSkeleton
                | Self::SummonSkeletonHero
                | Self::SummonSpiderDaedra
                | Self::SummonStormAtronach
                | Self::SummonFadedWraith
                | Self::SummonGloomWraith
                | Self::SummonXivilai
                | Self::SummonZombie
        )
    }

    pub const fn bound_slot(self) -> Option<BoundSlot> {
        match self {
            Self::BoundBoots => Some(BoundSlot::Boots),
            Self::BoundCuirass | Self::BoundMythicDawnArmor => Some(BoundSlot::Cuirass),
            Self::BoundGauntlets => Some(BoundSlot::Gauntlets),
            Self::BoundGreaves => Some(BoundSlot::Greaves),
            Self::BoundHelmet | Self::BoundMythicDawnHelm => Some(BoundSlot::Helmet),
            Self::BoundShield => Some(BoundSlot::Shield),
            Self::BoundOrderWeapon1
            | Self::BoundOrderWeapon2
            | Self::BoundOrderWeapon3
            | Self::BoundOrderWeapon4
            | Self::BoundOrderWeapon5
            | Self::BoundOrderWeapon6
            | Self::SummonStaffOfSheogorath
            | Self::BoundPriestDagger
            | Self::BoundAxe
            | Self::BoundBow
            | Self::BoundDagger
            | Self::BoundMace
            | Self::BoundSword => Some(BoundSlot::Weapon),
            _ => None,
        }
    }
}

// ---- Actor Snapshot & Execution Outcome --------------------------------------

/// Runtime snapshot of a caster or target actor used by [`execute_effect`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EffectActorSnapshot {
    pub form_id: FormId,
    pub level: u16,
    pub is_undead: bool,
    pub is_creature: bool,
    pub is_ghost: bool,
    pub is_in_sunlight: bool,
    pub attributes: [f32; 8],
    pub skills: [f32; 21],
    pub health: f32,
    pub max_health: f32,
    pub magicka: f32,
    pub max_magicka: f32,
    pub fatigue: f32,
    pub max_fatigue: f32,
    pub encumbrance_bonus: f32,
    pub armor_rating_bonus: f32,
    pub resists: ResistProfile,
    pub weaknesses: ResistProfile,
    pub resist_normal_weapons: f32,
    pub weakness_normal_weapons: f32,
    pub reflect_damage: f32,
    pub stunted_magicka: bool,
    pub magicka_multiplier_bonus: f32,
    pub paralyzed: bool,
    pub silenced: bool,
    pub invisible: bool,
    pub chameleon: f32,
    pub water_breathing: bool,
    pub water_walking: bool,
    pub night_eye: bool,
    pub light_radius: f32,
    pub detect_life_radius: f32,
    pub telekinesis_range: f32,
    pub soul_trapped: bool,
    pub vampirism_stage: u8,
}

impl Default for EffectActorSnapshot {
    fn default() -> Self {
        Self {
            form_id: FormId(0),
            level: 1,
            is_undead: false,
            is_creature: false,
            is_ghost: false,
            is_in_sunlight: false,
            attributes: [0.0; 8],
            skills: [0.0; 21],
            health: 0.0,
            max_health: 0.0,
            magicka: 0.0,
            max_magicka: 0.0,
            fatigue: 0.0,
            max_fatigue: 0.0,
            encumbrance_bonus: 0.0,
            armor_rating_bonus: 0.0,
            resists: ResistProfile::default(),
            weaknesses: ResistProfile::default(),
            resist_normal_weapons: 0.0,
            weakness_normal_weapons: 0.0,
            reflect_damage: 0.0,
            stunted_magicka: false,
            magicka_multiplier_bonus: 0.0,
            paralyzed: false,
            silenced: false,
            invisible: false,
            chameleon: 0.0,
            water_breathing: false,
            water_walking: false,
            night_eye: false,
            light_radius: 0.0,
            detect_life_radius: 0.0,
            telekinesis_range: 0.0,
            soul_trapped: false,
            vampirism_stage: 0,
        }
    }
}

impl EffectActorSnapshot {
    /// Maximum carry weight (`Strength * 5 + encumbrance_bonus`).
    pub fn max_carry_weight(&self) -> f32 {
        let strength = self.attributes[OblivionAttribute::Strength.index()].max(0.0);
        (strength * ENCUMBRANCE_STRENGTH_MULT + self.encumbrance_bonus).max(0.0)
    }

    /// Oblivion over-encumbrance root check.
    pub fn is_over_encumbered(&self, carried_weight: f32) -> bool {
        carried_weight > self.max_carry_weight() + 1e-4
    }

    /// Oblivion fatigue collapse / knockdown check (`fatigue <= 0.0`).
    pub fn is_fatigue_collapsed(&self) -> bool {
        self.fatigue <= 0.0
    }

    /// Damage multiplier for unenchanted non-silver/non-Daedric physical weapons.
    /// Ghosts are immune (`0.0`) unless weakened by `WKNW`.
    pub fn normal_weapon_damage_mult(&self) -> f32 {
        let base_resist = if self.is_ghost { 100.0 } else { self.resist_normal_weapons };
        let net = (base_resist - self.weakness_normal_weapons).clamp(-100.0, 100.0);
        (1.0 - net / 100.0).clamp(0.0, 2.0)
    }

    /// Computes resistance multiplier for a given TES4 resist AV, combining
    /// `ResistMagic`/`WeaknessMagic` with any elemental/poison/disease/paralysis modifier.
    pub fn resist_multiplier(&self, resist_av: i32) -> f32 {
        let net_magic = (self.resists.get(ResistKind::Magic) - self.weaknesses.get(ResistKind::Magic))
            .clamp(-200.0, 100.0);
        let magic_mult = (1.0 - net_magic / 100.0).clamp(0.0, 3.0);
        let specific_mult = match ResistKind::from_tes4_av(resist_av) {
            Some(ResistKind::Magic) | None => 1.0,
            Some(kind) => {
                let net = (self.resists.get(kind) - self.weaknesses.get(kind)).clamp(-200.0, 100.0);
                (1.0 - net / 100.0).clamp(0.0, 3.0)
            }
        };
        (magic_mult * specific_mult).clamp(0.0, 9.0)
    }
}

/// Boolean and scalar status flags toggled by an active magic effect.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EffectFlagUpdates {
    pub paralyzed: Option<bool>,
    pub silenced: Option<bool>,
    pub invisible: Option<bool>,
    pub chameleon: Option<f32>,
    pub water_breathing: Option<bool>,
    pub water_walking: Option<bool>,
    pub night_eye: Option<bool>,
    pub light_radius: Option<f32>,
    pub detect_life_radius: Option<f32>,
    pub stunted_magicka: Option<bool>,
    pub vampirism_delta: i8,
}

/// Request emitted by Conjuration summon `MGEF`s for the W7.2 engine plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SummonSpawnRequest {
    pub mgef_sig: [u8; 4],
    pub target_kind: SummonTargetKind,
    pub target_form_id: FormId,
    pub target_edid: String,
    pub target_model_path: String,
    pub duration_secs: f32,
}

/// Request emitted by Bound Weapon/Armor `MGEF`s for the W7.2 engine plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoundConjureRequest {
    pub mgef_sig: [u8; 4],
    pub slot: BoundSlot,
    pub item_form_id: FormId,
    pub item_edid: String,
    pub model_paths: Vec<String>,
    pub duration_secs: f32,
}

/// AI state modification events emitted by Illusion/Conjuration effects.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum MagicAiEvent {
    Calm { max_level: u32, duration_secs: f32 },
    Charm { disposition_bonus: f32, duration_secs: f32 },
    CommandCreature { max_level: u32, duration_secs: f32 },
    CommandHumanoid { max_level: u32, duration_secs: f32 },
    Demoralize { max_level: u32, duration_secs: f32 },
    Frenzy { max_level: u32, duration_secs: f32 },
    Rally { confidence_bonus: f32, duration_secs: f32 },
    TurnUndead { max_level: u32, duration_secs: f32 },
}

/// Complete outcome of executing a single Oblivion `MGEF` effect.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EffectExecOutcome {
    pub kind: Option<MgefKind>,
    pub sig: [u8; 4],
    pub effective_magnitude: f32,
    pub duration_secs: f32,
    /// True for temporary modifiers (`Drain*`, `Fortify*`, `AbsorbAttribute`, `AbsorbSkill`)
    /// that must revert cleanly on expiry rather than permanently mutating base pools (`M6`).
    pub is_temporary_modifier: bool,
    pub target_health_delta: f32,
    pub target_magicka_delta: f32,
    pub target_fatigue_delta: f32,
    /// Max pool cap raises for `FortifyHealth` / `FortifyMagicka` / `FortifyFatigue` (`M6`).
    pub max_health_delta: f32,
    pub max_magicka_delta: f32,
    pub max_fatigue_delta: f32,
    pub caster_health_delta: f32,
    pub caster_magicka_delta: f32,
    pub caster_fatigue_delta: f32,
    pub attribute_deltas: Vec<(OblivionAttribute, f32)>,
    pub skill_deltas: Vec<(OblivionSkill, f32)>,
    /// Positive caster buffs for `AbsorbAttribute` / `AbsorbSkill` (`M6`).
    pub caster_attribute_deltas: Vec<(OblivionAttribute, f32)>,
    pub caster_skill_deltas: Vec<(OblivionSkill, f32)>,
    pub resist_updates: Vec<(ResistKind, f32)>,
    pub weakness_updates: Vec<(ResistKind, f32)>,
    pub resist_normal_weapons_delta: f32,
    pub weakness_normal_weapons_delta: f32,
    pub reflect_damage_delta: f32,
    pub reflect_spell_delta: f32,
    pub absorb_spell_delta: f32,
    pub armor_rating_delta: f32,
    pub encumbrance_bonus_delta: f32,
    pub magicka_multiplier_delta: f32,
    pub flags: EffectFlagUpdates,
    pub open_lock_power: Option<u32>,
    /// `Open` spells are explicitly NOT a crime in Oblivion (`0` bounty, `GAP-18`).
    pub open_lock_is_crime: bool,
    pub dispel_power: Option<f32>,
    pub soul_trap_duration: Option<f32>,
    pub summon_request: Option<SummonSpawnRequest>,
    pub bound_request: Option<BoundConjureRequest>,
    pub disintegrate_armor_damage: f32,
    pub disintegrate_weapon_damage: f32,
    pub ai_event: Option<MagicAiEvent>,
    pub cure_disease: bool,
    pub cure_poison: bool,
    pub cure_paralysis: bool,
    pub reanimate_level: Option<u32>,
    pub telekinesis_range: Option<f32>,
    pub script_effect_pending: bool,
    /// Slot index within the owning `SPEL` / `ENCH` effect list for indexed `SCIT`
    /// script-effect dispatch (`ScriptEffectStart`/`Update`/`Finish`).
    #[serde(default)]
    pub script_effect_index: Option<usize>,
    pub deprecated_noop: bool,
    pub poison_info_marker: bool,
    pub vfx: SpellCuePaths,
}

fn attribute_from_effect(item: &EffectItemDef) -> OblivionAttribute {
    OblivionAttribute::from_av(item.actor_value).unwrap_or(OblivionAttribute::Strength)
}

fn skill_from_effect(item: &EffectItemDef) -> OblivionSkill {
    OblivionSkill::from_av(item.actor_value).unwrap_or(OblivionSkill::Blade)
}

fn summon_request_for(
    kind: MgefKind,
    mgef: Option<&OblivionMagicEffectDef>,
    magic_data: &OblivionMagicData,
    caster_level: u16,
    duration_secs: f32,
) -> SummonSpawnRequest {
    let sig = kind.sig();
    if let Some(m) = mgef {
        if let Some((target_kind, resolved_id)) = magic_data.resolve_summon_form_id(m, caster_level) {
            let target_meta = magic_data.summon_target(m);
            let target_edid = target_meta.map(|t| t.edid.clone()).unwrap_or_default();
            let target_model_path = target_meta.map(|t| t.model_path.clone()).unwrap_or_default();
            return SummonSpawnRequest {
                mgef_sig: sig,
                target_kind,
                target_form_id: resolved_id,
                target_edid,
                target_model_path,
                duration_secs,
            };
        }
        return SummonSpawnRequest {
            mgef_sig: sig,
            target_kind: SummonTargetKind::Creature,
            target_form_id: m.associated_item,
            target_edid: String::new(),
            target_model_path: m.model_path.clone(),
            duration_secs,
        };
    }
    SummonSpawnRequest {
        mgef_sig: sig,
        target_kind: SummonTargetKind::Creature,
        target_form_id: FormId(0),
        target_edid: String::new(),
        target_model_path: String::new(),
        duration_secs,
    }
}

fn bound_request_for(
    kind: MgefKind,
    slot: BoundSlot,
    mgef: Option<&OblivionMagicEffectDef>,
    magic_data: &OblivionMagicData,
    duration_secs: f32,
) -> BoundConjureRequest {
    let sig = kind.sig();
    let item_form_id = mgef.map_or(FormId(0), |m| m.associated_item);
    let item_meta = (item_form_id.0 != 0)
        .then(|| magic_data.bound_items.get(&item_form_id))
        .flatten();
    BoundConjureRequest {
        mgef_sig: sig,
        slot,
        item_form_id,
        item_edid: item_meta.map(|b| b.edid.clone()).unwrap_or_default(),
        model_paths: item_meta.map(|b| b.model_paths.clone()).unwrap_or_default(),
        duration_secs,
    }
}

/// Dispatches an Oblivion `MGEF` effect exhaustively across all 145 signatures.
#[allow(clippy::too_many_arguments)]
pub fn execute_effect(
    item: &EffectItemDef,
    magic_data: &OblivionMagicData,
    caster: &EffectActorSnapshot,
    target: &EffectActorSnapshot,
    spell_effectiveness: f32,
) -> EffectExecOutcome {
    let sig = item.effect_sig;
    let kind = MgefKind::from_sig(sig);
    let mgef = magic_data.effect_by_sig(sig);
    let vfx = magic_data.effect_cues(sig);
    let dur = item.duration as f32;
    let raw_mag = apply_spell_effectiveness(item.magnitude as f32, spell_effectiveness);

    let mut out = EffectExecOutcome {
        kind,
        sig,
        effective_magnitude: raw_mag,
        duration_secs: dur,
        vfx,
        ..Default::default()
    };

    let Some(k) = kind else {
        return out;
    };

    let resist_mult = |av: i32| target.resist_multiplier(av);
    let mgef_resist_av = mgef.map_or(-1, |m| m.resist_value);

    match k {
        // ---- Alteration (11) ----
        MgefKind::Burden => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.encumbrance_bonus_delta = -mag;
        }
        MgefKind::Feather => {
            out.encumbrance_bonus_delta = raw_mag;
        }
        MgefKind::Shield => {
            out.armor_rating_delta = raw_mag;
        }
        MgefKind::FireShield => {
            out.armor_rating_delta = raw_mag;
            out.resist_updates.push((ResistKind::Fire, raw_mag));
        }
        MgefKind::FrostShield => {
            out.armor_rating_delta = raw_mag;
            out.resist_updates.push((ResistKind::Frost, raw_mag));
        }
        MgefKind::ShockShield => {
            out.armor_rating_delta = raw_mag;
            out.resist_updates.push((ResistKind::Shock, raw_mag));
        }
        MgefKind::Open => {
            out.open_lock_power = Some(item.magnitude);
            out.open_lock_is_crime = false;
        }
        MgefKind::WaterBreathing => {
            out.duration_secs = apply_duration_effectiveness(dur, spell_effectiveness);
            out.flags.water_breathing = Some(true);
        }
        MgefKind::WaterWalking => {
            out.duration_secs = apply_duration_effectiveness(dur, spell_effectiveness);
            out.flags.water_walking = Some(true);
        }
        MgefKind::ScriptEffect => {
            out.script_effect_pending = true;
        }
        MgefKind::LockDeprecated => {
            out.deprecated_noop = true;
        }

        // ---- Conjuration: Bound Armor (8) ----
        MgefKind::BoundBoots
        | MgefKind::BoundCuirass
        | MgefKind::BoundGauntlets
        | MgefKind::BoundGreaves
        | MgefKind::BoundHelmet
        | MgefKind::BoundShield
        | MgefKind::BoundMythicDawnHelm
        | MgefKind::BoundMythicDawnArmor => {
            if let Some(slot) = k.bound_slot() {
                out.bound_request = Some(bound_request_for(k, slot, mgef, magic_data, dur));
            }
        }

        // ---- Conjuration: Bound Weapons (13) ----
        MgefKind::BoundOrderWeapon1
        | MgefKind::BoundOrderWeapon2
        | MgefKind::BoundOrderWeapon3
        | MgefKind::BoundOrderWeapon4
        | MgefKind::BoundOrderWeapon5
        | MgefKind::BoundOrderWeapon6
        | MgefKind::SummonStaffOfSheogorath
        | MgefKind::BoundPriestDagger
        | MgefKind::BoundAxe
        | MgefKind::BoundBow
        | MgefKind::BoundDagger
        | MgefKind::BoundMace
        | MgefKind::BoundSword => {
            if let Some(slot) = k.bound_slot() {
                out.bound_request = Some(bound_request_for(k, slot, mgef, magic_data, dur));
            }
        }

        // ---- Conjuration: Utility (2) ----
        MgefKind::Reanimate => {
            out.reanimate_level = Some(item.magnitude);
        }
        MgefKind::TurnUndead => {
            // GAP-11 & GAP-13: Level-based Turn Undead uses mind_control_max_level
            // (Mag 100 at 100% eff = all levels; unaffected by Weakness to Magic).
            if target.is_undead {
                let max_level = mind_control_max_level(item.magnitude, spell_effectiveness);
                out.effective_magnitude = raw_mag;
                out.ai_event = Some(MagicAiEvent::TurnUndead {
                    max_level,
                    duration_secs: dur,
                });
            }
        }

        // ---- Conjuration: Summons (39) ----
        MgefKind::SummonRufiosGhost
        | MgefKind::SummonAncestorGuardian
        | MgefKind::SummonSpiderling
        | MgefKind::SummonFleshAtronachLeveled
        | MgefKind::SummonBear
        | MgefKind::SummonGluttonousHunger
        | MgefKind::SummonRavenousHunger
        | MgefKind::SummonVoraciousHunger
        | MgefKind::SummonDarkSeducer
        | MgefKind::SummonGoldenSaint
        | MgefKind::WabbaSummon
        | MgefKind::SummonDecrepitShambles
        | MgefKind::SummonShambles
        | MgefKind::SummonRepleteShambles
        | MgefKind::SummonHunger
        | MgefKind::SummonMangledFleshAtronach
        | MgefKind::SummonTornFleshAtronach
        | MgefKind::SummonStitchedFleshAtronach
        | MgefKind::SummonSewnFleshAtronach
        | MgefKind::SummonClannfear
        | MgefKind::SummonDaedroth
        | MgefKind::SummonDremora
        | MgefKind::SummonDremoraLord
        | MgefKind::SummonFlameAtronach
        | MgefKind::SummonFrostAtronach
        | MgefKind::SummonGhost
        | MgefKind::SummonHeadlessZombie
        | MgefKind::SummonLich
        | MgefKind::SummonScamp
        | MgefKind::SummonSkeletonGuardian
        | MgefKind::SummonSkeletonChampion
        | MgefKind::SummonSkeleton
        | MgefKind::SummonSkeletonHero
        | MgefKind::SummonSpiderDaedra
        | MgefKind::SummonStormAtronach
        | MgefKind::SummonFadedWraith
        | MgefKind::SummonGloomWraith
        | MgefKind::SummonXivilai
        | MgefKind::SummonZombie => {
            out.summon_request = Some(summon_request_for(k, mgef, magic_data, caster.level, dur));
        }

        // ---- Destruction (25) ----
        MgefKind::FireDamage => {
            let mag = raw_mag * resist_mult(AV_RESIST_FIRE);
            out.effective_magnitude = mag;
            out.target_health_delta = -mag;
        }
        MgefKind::FrostDamage => {
            let mag = raw_mag * resist_mult(AV_RESIST_FROST);
            out.effective_magnitude = mag;
            out.target_health_delta = -mag;
        }
        MgefKind::ShockDamage => {
            let mag = raw_mag * resist_mult(AV_RESIST_SHOCK);
            out.effective_magnitude = mag;
            out.target_health_delta = -mag;
        }
        MgefKind::DamageHealth => {
            let mag = raw_mag * resist_mult(mgef_resist_av);
            out.effective_magnitude = mag;
            out.target_health_delta = -mag;
        }
        MgefKind::DrainHealth => {
            let mag = raw_mag * resist_mult(mgef_resist_av);
            out.effective_magnitude = mag;
            out.is_temporary_modifier = true;
            out.target_health_delta = -mag;
        }
        MgefKind::DamageFatigue => {
            let mag = raw_mag * resist_mult(mgef_resist_av);
            out.effective_magnitude = mag;
            out.target_fatigue_delta = -mag;
        }
        MgefKind::DrainFatigue => {
            let mag = raw_mag * resist_mult(mgef_resist_av);
            out.effective_magnitude = mag;
            out.is_temporary_modifier = true;
            out.target_fatigue_delta = -mag;
        }
        MgefKind::DamageMagicka => {
            let mag = raw_mag * resist_mult(mgef_resist_av);
            out.effective_magnitude = mag;
            out.target_magicka_delta = -mag;
        }
        MgefKind::DrainMagicka => {
            let mag = raw_mag * resist_mult(mgef_resist_av);
            out.effective_magnitude = mag;
            out.is_temporary_modifier = true;
            out.target_magicka_delta = -mag;
        }
        MgefKind::DamageAttribute => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.attribute_deltas.push((attribute_from_effect(item), -mag));
        }
        MgefKind::DrainAttribute => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.is_temporary_modifier = true;
            out.attribute_deltas.push((attribute_from_effect(item), -mag));
        }
        MgefKind::DrainSkill => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.is_temporary_modifier = true;
            out.skill_deltas.push((skill_from_effect(item), -mag));
        }
        MgefKind::DisintegrateArmor => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.disintegrate_armor_damage = mag;
        }
        MgefKind::DisintegrateWeapon => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.disintegrate_weapon_damage = mag;
        }
        MgefKind::PoisonInfo => {
            out.poison_info_marker = true;
        }
        MgefKind::StuntedMagicka => {
            out.flags.stunted_magicka = Some(true);
        }
        MgefKind::SunDamage => {
            if target.is_in_sunlight {
                out.target_health_delta = -raw_mag;
            } else {
                out.effective_magnitude = 0.0;
            }
        }
        MgefKind::Vampirism => {
            let mult = resist_mult(AV_RESIST_DISEASE);
            if mult > 0.0 {
                out.flags.vampirism_delta = 1;
            }
        }
        MgefKind::WeaknessDisease => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.weakness_updates.push((ResistKind::Disease, mag));
        }
        MgefKind::WeaknessFire => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.weakness_updates.push((ResistKind::Fire, mag));
        }
        MgefKind::WeaknessFrost => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.weakness_updates.push((ResistKind::Frost, mag));
        }
        MgefKind::WeaknessMagic => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.weakness_updates.push((ResistKind::Magic, mag));
        }
        MgefKind::WeaknessNormalWeapons => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.weakness_normal_weapons_delta = mag;
        }
        MgefKind::WeaknessPoison => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.weakness_updates.push((ResistKind::Poison, mag));
        }
        MgefKind::WeaknessShock => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.weakness_updates.push((ResistKind::Shock, mag));
        }

        // ---- Illusion (14) ----
        MgefKind::Calm => {
            // GAP-11 & GAP-13: Level-based Illusion uses mind_control_max_level (Mag 100 at 100% eff = ALL levels;
            // unaffected by Weakness to Magic; broken when wearing any armor).
            let max_level = mind_control_max_level(item.magnitude, spell_effectiveness);
            out.effective_magnitude = raw_mag;
            out.ai_event = Some(MagicAiEvent::Calm {
                max_level,
                duration_secs: dur,
            });
        }
        MgefKind::Chameleon => {
            out.flags.chameleon = Some(raw_mag.clamp(0.0, 100.0));
        }
        MgefKind::Charm => {
            out.ai_event = Some(MagicAiEvent::Charm {
                disposition_bonus: raw_mag,
                duration_secs: dur,
            });
        }
        MgefKind::CommandCreature => {
            if target.is_creature {
                let max_level = mind_control_max_level(item.magnitude, spell_effectiveness);
                out.ai_event = Some(MagicAiEvent::CommandCreature {
                    max_level,
                    duration_secs: dur,
                });
            }
        }
        MgefKind::CommandHumanoid => {
            if !target.is_creature {
                let max_level = mind_control_max_level(item.magnitude, spell_effectiveness);
                out.ai_event = Some(MagicAiEvent::CommandHumanoid {
                    max_level,
                    duration_secs: dur,
                });
            }
        }
        MgefKind::DarknessDeprecated => {
            out.deprecated_noop = true;
        }
        MgefKind::Demoralize => {
            let max_level = mind_control_max_level(item.magnitude, spell_effectiveness);
            out.effective_magnitude = raw_mag;
            out.ai_event = Some(MagicAiEvent::Demoralize {
                max_level,
                duration_secs: dur,
            });
        }
        MgefKind::Frenzy => {
            let max_level = mind_control_max_level(item.magnitude, spell_effectiveness);
            out.effective_magnitude = raw_mag;
            out.ai_event = Some(MagicAiEvent::Frenzy {
                max_level,
                duration_secs: dur,
            });
        }
        MgefKind::Invisibility => {
            out.duration_secs = apply_duration_effectiveness(dur, spell_effectiveness);
            out.flags.invisible = Some(true);
        }
        MgefKind::Light => {
            out.flags.light_radius = Some(raw_mag.max(0.0));
        }
        MgefKind::NightEye => {
            out.duration_secs = apply_duration_effectiveness(dur, spell_effectiveness);
            out.flags.night_eye = Some(true);
        }
        MgefKind::Paralyze => {
            // GAP-11 & GAP-13: Duration-only effect scales duration by Spell Effectiveness
            // and Weakness/Resist Magic + Resist Paralysis!
            let mult = resist_mult(AV_RESIST_PARALYSIS);
            if mult > 0.0 {
                out.duration_secs = apply_duration_effectiveness(dur, spell_effectiveness) * mult;
                out.flags.paralyzed = Some(true);
            } else {
                out.effective_magnitude = 0.0;
                out.duration_secs = 0.0;
            }
        }
        MgefKind::Rally => {
            out.ai_event = Some(MagicAiEvent::Rally {
                confidence_bonus: raw_mag,
                duration_secs: dur,
            });
        }
        MgefKind::Silence => {
            // GAP-11 & GAP-13: Duration scales with Spell Effectiveness and Weakness/Resist Magic.
            let mult = resist_mult(AV_RESIST_MAGIC);
            if mult > 0.0 {
                out.duration_secs = apply_duration_effectiveness(dur, spell_effectiveness) * mult;
                out.flags.silenced = Some(true);
            } else {
                out.effective_magnitude = 0.0;
                out.duration_secs = 0.0;
            }
        }

        // ---- Mysticism (7) ----
        MgefKind::Dispel => {
            out.dispel_power = Some(raw_mag);
        }
        MgefKind::DetectLife => {
            out.flags.detect_life_radius = Some(raw_mag.max(0.0));
        }
        MgefKind::ReflectDamage => {
            out.reflect_damage_delta = raw_mag;
        }
        MgefKind::ReflectSpell => {
            out.reflect_spell_delta = raw_mag;
        }
        MgefKind::SpellAbsorption => {
            out.absorb_spell_delta = raw_mag;
        }
        MgefKind::SoulTrap => {
            let mult = resist_mult(AV_RESIST_MAGIC);
            if mult > 0.0 {
                out.soul_trap_duration = Some(dur);
            } else {
                out.effective_magnitude = 0.0;
            }
        }
        MgefKind::Telekinesis => {
            out.telekinesis_range = Some(raw_mag.max(0.0));
        }

        // ---- Restoration (26) ----
        MgefKind::AbsorbHealth => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.target_health_delta = -mag;
            out.caster_health_delta = mag;
        }
        MgefKind::AbsorbFatigue => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.target_fatigue_delta = -mag;
            out.caster_fatigue_delta = mag;
        }
        MgefKind::AbsorbMagicka => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            out.effective_magnitude = mag;
            out.target_magicka_delta = -mag;
            out.caster_magicka_delta = mag;
        }
        MgefKind::AbsorbAttribute => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            let attr = attribute_from_effect(item);
            out.effective_magnitude = mag;
            out.is_temporary_modifier = true;
            out.attribute_deltas.push((attr, -mag));
            // M6 fix: AbsorbAttribute grants the absorbed attribute to the caster!
            out.caster_attribute_deltas.push((attr, mag));
        }
        MgefKind::AbsorbSkill => {
            let mag = raw_mag * resist_mult(AV_RESIST_MAGIC);
            let sk = skill_from_effect(item);
            out.effective_magnitude = mag;
            out.is_temporary_modifier = true;
            out.skill_deltas.push((sk, -mag));
            // M6 fix: AbsorbSkill grants the absorbed skill to the caster!
            out.caster_skill_deltas.push((sk, mag));
        }
        MgefKind::CureDisease => {
            out.cure_disease = true;
        }
        MgefKind::CureParalysis => {
            out.cure_paralysis = true;
            out.flags.paralyzed = Some(false);
        }
        MgefKind::CurePoison => {
            out.cure_poison = true;
        }
        MgefKind::FortifyAttribute => {
            out.is_temporary_modifier = true;
            out.attribute_deltas.push((attribute_from_effect(item), raw_mag));
        }
        MgefKind::FortifySkill => {
            out.is_temporary_modifier = true;
            out.skill_deltas.push((skill_from_effect(item), raw_mag));
        }
        MgefKind::FortifyFatigue => {
            out.is_temporary_modifier = true;
            out.max_fatigue_delta = raw_mag;
            out.target_fatigue_delta = raw_mag;
        }
        MgefKind::FortifyHealth => {
            out.is_temporary_modifier = true;
            out.max_health_delta = raw_mag;
            out.target_health_delta = raw_mag;
        }
        MgefKind::FortifyMagicka => {
            out.is_temporary_modifier = true;
            out.max_magicka_delta = raw_mag;
            out.target_magicka_delta = raw_mag;
        }
        MgefKind::FortifyMagickaMultiplier => {
            out.magicka_multiplier_delta = raw_mag;
        }
        MgefKind::RestoreAttribute => {
            out.attribute_deltas.push((attribute_from_effect(item), raw_mag));
        }
        MgefKind::RestoreFatigue => {
            out.target_fatigue_delta = raw_mag;
        }
        MgefKind::RestoreHealth => {
            out.target_health_delta = raw_mag;
        }
        MgefKind::RestoreMagicka => {
            out.target_magicka_delta = raw_mag;
        }
        MgefKind::ResistDisease => {
            out.resist_updates.push((ResistKind::Disease, raw_mag));
        }
        MgefKind::ResistFire => {
            out.resist_updates.push((ResistKind::Fire, raw_mag));
        }
        MgefKind::ResistFrost => {
            out.resist_updates.push((ResistKind::Frost, raw_mag));
        }
        MgefKind::ResistMagic => {
            out.resist_updates.push((ResistKind::Magic, raw_mag));
        }
        MgefKind::ResistNormalWeapons => {
            out.resist_normal_weapons_delta = raw_mag;
        }
        MgefKind::ResistParalysis => {
            out.resist_updates.push((ResistKind::Paralysis, raw_mag));
        }
        MgefKind::ResistPoison => {
            out.resist_updates.push((ResistKind::Poison, raw_mag));
        }
        MgefKind::ResistShock => {
            out.resist_updates.push((ResistKind::Shock, raw_mag));
        }
    }

    out
}

// ---- 10 Playable Races [observed: Oblivion.esm RACE/SPLO] --------------------

// ---- Record-Driven RACE / BSGN Origin Profile Decoder -----------------------

/// Passive bonuses and spell references decoded strictly from a winning loaded
/// `RACE` or `BSGN` record's `SPLO` -> `SPEL` Ability (`SPIT.type == 4`) `EFIT` entries.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LoadedOriginProfile {
    pub magicka_bonus: f32,
    pub resist_magic: f32,
    pub resist_fire: f32,
    pub resist_frost: f32,
    pub resist_shock: f32,
    pub resist_disease: f32,
    pub resist_poison: f32,
    pub spell_absorb: f32,
    pub weakness_magic: f32,
    pub weakness_fire: f32,
    pub weakness_frost: f32,
    pub weakness_shock: f32,
    pub water_breathing: bool,
    pub stunted_magicka: bool,
    pub attribute_bonuses: Vec<(OblivionAttribute, u8)>,
    /// All winning `SPEL` FormIDs referenced by this `RACE`/`BSGN`'s `SPLO` list.
    pub spell_ids: Vec<FormId>,
}

/// Resolves a winning non-deleted `RACE` or `BSGN` record's passive Ability bonuses
/// and linked `SPLO` spells directly from `lo` (respecting load-order overrides and
/// `to_global` plugin remapping). Never consults hardcoded race/birthsign content tables.
pub fn resolve_origin_profile_from_load_order(
    lo: &LoadOrder<'_>,
    origin_id: FormId,
) -> Option<LoadedOriginProfile> {
    const RECORD_DELETED_FLAG: u32 = 0x20;
    let (plugin, rec) = lo.winner(origin_id.0)?;
    if (&rec.header.sig != b"RACE" && &rec.header.sig != b"BSGN")
        || (rec.header.flags & RECORD_DELETED_FLAG) != 0
    {
        return None;
    }
    let pi = lo.plugins.iter().position(|p| std::ptr::eq(p, plugin))?;
    let subs = rec.subrecords().ok()?;
    let mut profile = LoadedOriginProfile::default();
    for s in &subs {
        if &s.sig != b"SPLO" || s.data.len() != 4 {
            continue;
        }
        let raw = u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]);
        if raw == 0 {
            continue;
        }
        let Some(global) = lo.to_global(pi, raw) else {
            continue;
        };
        let Some((_, srec)) = lo.winner(global) else {
            continue;
        };
        if &srec.header.sig != b"SPEL" || (srec.header.flags & RECORD_DELETED_FLAG) != 0 {
            continue;
        }
        let spell_fid = FormId(global);
        if !profile.spell_ids.contains(&spell_fid) {
            profile.spell_ids.push(spell_fid);
        }
        let Ok(ssubs) = srec.subrecords() else {
            continue;
        };
        // Only passive Abilities (`SPIT.type == 4`) contribute permanent passive bonuses.
        let is_ability = ssubs
            .iter()
            .find(|ss| &ss.sig == b"SPIT" && ss.data.len() >= 4)
            .is_some_and(|ss| {
                u32::from_le_bytes([ss.data[0], ss.data[1], ss.data[2], ss.data[3]]) == 4
            });
        if !is_ability {
            continue;
        }
        for es in &ssubs {
            if &es.sig != b"EFIT" || es.data.len() < 24 {
                continue;
            }
            let sig = &es.data[0..4];
            let mag = u32::from_le_bytes([es.data[4], es.data[5], es.data[6], es.data[7]]) as f32;
            let av = i32::from_le_bytes([es.data[20], es.data[21], es.data[22], es.data[23]]);
            match sig {
                b"FOMM" => profile.magicka_bonus += mag,
                b"RSMA" => profile.resist_magic += mag,
                b"RSFI" => profile.resist_fire += mag,
                b"RSFR" => profile.resist_frost += mag,
                b"RSSH" => profile.resist_shock += mag,
                b"RSDI" => profile.resist_disease += mag,
                b"RSPO" => profile.resist_poison += mag,
                b"ABSP" => profile.spell_absorb += mag,
                b"WKMA" => profile.weakness_magic += mag,
                b"WKFI" => profile.weakness_fire += mag,
                b"WKFR" => profile.weakness_frost += mag,
                b"WKSH" => profile.weakness_shock += mag,
                b"WABR" => profile.water_breathing = true,
                b"STMA" => profile.stunted_magicka = true,
                b"FOAT" => {
                    if let Some(attr) = OblivionAttribute::from_av(av) {
                        let delta = (mag as u32).min(u8::MAX as u32) as u8;
                        if delta > 0 {
                            profile.attribute_bonuses.push((attr, delta));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Some(profile)
}

// ---- Legacy Compatibility Shims (Retained ONLY for unowned nvf-play::chargen) --

/// Legacy playable-race discriminant retained solely for serde & compile compatibility
/// with unowned `engine/nvf-play/src/chargen.rs`. Authored racial stats MUST be resolved
/// from loaded `RACE`/`SPEL` records via [`resolve_origin_profile_from_load_order`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlayableRace {
    Argonian,
    Breton,
    DarkElf,
    HighElf,
    Imperial,
    Khajiit,
    Nord,
    Orc,
    Redguard,
    WoodElf,
}

impl PlayableRace {
    pub const ALL: [PlayableRace; 10] = [
        Self::Argonian,
        Self::Breton,
        Self::DarkElf,
        Self::HighElf,
        Self::Imperial,
        Self::Khajiit,
        Self::Nord,
        Self::Orc,
        Self::Redguard,
        Self::WoodElf,
    ];

    /// Legacy compatibility shim retained ONLY for unowned `engine/nvf-play/src/chargen.rs`.
    pub const fn form_id(self) -> FormId {
        match self {
            Self::Argonian => FormId(0x0002_3FE9),
            Self::Breton => FormId(0x0002_24FC),
            Self::DarkElf => FormId(0x0001_91C1),
            Self::HighElf => FormId(0x0001_9204),
            Self::Imperial => FormId(0x0000_0907),
            Self::Khajiit => FormId(0x0002_23C7),
            Self::Nord => FormId(0x0002_24FD),
            Self::Orc => FormId(0x0001_91C0),
            Self::Redguard => FormId(0x0000_0D43),
            Self::WoodElf => FormId(0x0002_23C8),
        }
    }

    pub fn from_form_id(id: FormId) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.form_id() == id)
    }

    /// Retired hardcoded content profile — returns neutral [`RacialProfile::EMPTY`].
    /// Retained solely for compile compatibility with unowned `engine/nvf-play/src/chargen.rs`.
    /// Resolve real racial bonuses from loaded records via [`resolve_origin_profile_from_load_order`].
    pub const fn profile(self) -> RacialProfile {
        let _ = self;
        RacialProfile::EMPTY
    }
}

/// Passive racial profile struct (neutral empty default; live stats belong in
/// [`LoadedOriginProfile`] decoded from winning `RACE`/`SPEL` records).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RacialProfile {
    pub magicka_bonus: f32,
    pub resist_magic: f32,
    pub resist_fire: f32,
    pub resist_frost: f32,
    pub resist_shock: f32,
    pub resist_disease: f32,
    pub resist_poison: f32,
    pub weakness_fire: f32,
    pub weakness_frost: f32,
    pub weakness_shock: f32,
    pub water_breathing: bool,
    pub power_edids: &'static [&'static str],
}

impl RacialProfile {
    pub const EMPTY: Self = Self {
        magicka_bonus: 0.0,
        resist_magic: 0.0,
        resist_fire: 0.0,
        resist_frost: 0.0,
        resist_shock: 0.0,
        resist_disease: 0.0,
        resist_poison: 0.0,
        weakness_fire: 0.0,
        weakness_frost: 0.0,
        weakness_shock: 0.0,
        water_breathing: false,
        power_edids: &[],
    };
}

/// Legacy birthsign discriminant retained solely for serde & compile compatibility
/// with unowned `engine/nvf-play/src/chargen.rs`. Authored birthsign stats MUST be
/// resolved from loaded `BSGN`/`SPEL` records via [`resolve_origin_profile_from_load_order`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BirthsignKind {
    Apprentice,
    Atronach,
    Lady,
    Lord,
    Lover,
    Mage,
    Ritual,
    Serpent,
    Shadow,
    Steed,
    Thief,
    Tower,
    Warrior,
}

impl BirthsignKind {
    pub const ALL: [BirthsignKind; 13] = [
        Self::Apprentice,
        Self::Atronach,
        Self::Lady,
        Self::Lord,
        Self::Lover,
        Self::Mage,
        Self::Ritual,
        Self::Serpent,
        Self::Shadow,
        Self::Steed,
        Self::Thief,
        Self::Tower,
        Self::Warrior,
    ];

    /// Legacy compatibility shim retained ONLY for unowned `engine/nvf-play/src/chargen.rs`.
    pub const fn form_id(self) -> FormId {
        match self {
            Self::Apprentice => FormId(0x0001_FD91),
            Self::Atronach => FormId(0x0001_FD95),
            Self::Lady => FormId(0x0001_FD92),
            Self::Lord => FormId(0x0001_FD96),
            Self::Lover => FormId(0x0001_FD97),
            Self::Mage => FormId(0x0001_FD93),
            Self::Ritual => FormId(0x0001_FD98),
            Self::Serpent => FormId(0x0001_FD99),
            Self::Shadow => FormId(0x0001_FD9A),
            Self::Steed => FormId(0x0001_FD9B),
            Self::Thief => FormId(0x0001_FD94),
            Self::Tower => FormId(0x0001_FD9C),
            Self::Warrior => FormId(0x0001_FD9D),
        }
    }

    pub fn from_form_id(id: FormId) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.form_id() == id)
    }

    /// Retired hardcoded content profile — returns neutral [`BirthsignProfile::EMPTY`].
    /// Retained solely for compile compatibility with unowned `engine/nvf-play/src/chargen.rs`.
    /// Resolve real birthsign bonuses from loaded records via [`resolve_origin_profile_from_load_order`].
    pub const fn profile(self) -> BirthsignProfile {
        let _ = self;
        BirthsignProfile::EMPTY
    }
}

/// Passive birthsign profile struct (neutral empty default; live stats belong in
/// [`LoadedOriginProfile`] decoded from winning `BSGN`/`SPEL` records).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BirthsignProfile {
    pub magicka_bonus: f32,
    pub spell_absorb: f32,
    pub stunted_magicka: bool,
    pub weakness_magic: f32,
    pub weakness_fire: f32,
    pub attribute_bonuses: &'static [(OblivionAttribute, u8)],
    pub power_edids: &'static [&'static str],
}

impl BirthsignProfile {
    pub const EMPTY: Self = Self {
        magicka_bonus: 0.0,
        spell_absorb: 0.0,
        stunted_magicka: false,
        weakness_magic: 0.0,
        weakness_fire: 0.0,
        attribute_bonuses: &[],
        power_edids: &[],
    };
}
