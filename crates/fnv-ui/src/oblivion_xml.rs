//! Clean-room TES4 Oblivion Menu XML parser, prefab/include loader, and trait evaluator.
//!
//! Strictly gated for Oblivion (`menus\*.xml`, `menus\prefabs\*.xml`, `menus\strings.xml`).
//! Follows the documented Oblivion UI XML specification:
//! - `[documented: UESP CS Category:Oblivion XML](https://cs.uesp.net/wiki/Category:Oblivion_XML)`
//! - `[documented: UESP CS Object Element](https://cs.uesp.net/wiki/Object_Element)`
//! - `[documented: UESP CS Property Element](https://cs.uesp.net/wiki/Property_Element)`
//! - `[documented: UESP CS Operator Element](https://cs.uesp.net/wiki/Operator_Element)`
//! - `[documented: UESP CS Include Element](https://cs.uesp.net/wiki/Include_Element)`
//! - `[documented: UESP CS XML Attribute](https://cs.uesp.net/wiki/XML_Attribute)`
//! - `[documented: UESP CS List of Element Codes](https://cs.uesp.net/wiki/List_of_Element_Codes)`
//! - `[documented: UESP CS List of XML Entities](https://cs.uesp.net/wiki/List_of_XML_Entities)`
//!
//! Key TES4 Oblivion semantics preserved independently of FNV's tile tree:
//! - Boolean entities are `&false;` = `1` (`0x0001`) and `&true;` = `2` (`0x0002`); any
//!   value other than `2` evaluates as false in boolean operators (`<onlyif>`, `<onlyifnot>`,
//!   `<and>`, `<or>`, `<not>`).
//! - `<include src="file.xml"/>` resolves relative to `menus\prefabs\`.
//! - `<copy src="..." trait="_prefix_"/>` (trait ending with `_`) appends the current
//!   integer accumulator value to look up `_prefix_<N>` on the source tile.
//! - `<user0>` .. `<user25>` (and arbitrary `<userN>` / custom `<_trait>` properties) are
//!   first-class properties on every object element.

use crate::xml::{self, Element, Node};
use std::collections::HashMap;

/// Standard Oblivion menu XML root folder inside `Data\` / `Oblivion - Misc.bsa`.
pub const OBLIVION_MENUS_ROOT: &str = "menus";

/// Standard Oblivion prefab include folder (`<include src="..."/>` resolves here).
pub const OBLIVION_PREFABS_ROOT: &str = "menus\\prefabs";

/// Standard Oblivion UI strings file (`src="strings()"` reads traits from `<rect name="Strings">`).
pub const OBLIVION_STRINGS_XML: &str = "menus\\strings.xml";

/// TES4 Oblivion boolean false numeric value (`&false;` = `0x0001`).
pub const OBLIVION_FALSE: f64 = 1.0;

/// TES4 Oblivion boolean true numeric value (`&true;` = `0x0002`).
pub const OBLIVION_TRUE: f64 = 2.0;

/// Maximum `<include>` nesting depth to guard against cyclic prefabs [design].
pub const MAX_INCLUDE_DEPTH: usize = 32;

/// Maximum evaluation recursion depth to guard against cyclic trait references [design].
pub const MAX_EVAL_DEPTH: usize = 64;

/// Complete list of Oblivion XML element codes
/// `[documented: UESP CS List of Element Codes]`.
pub const OBLIVION_ELEMENT_CODES: &[(&str, u16)] = &[
    ("3d", 0x0388),
    ("abs", 0x07E4),
    ("add", 0x07D2),
    ("alpha", 0x0FA7),
    ("and", 0x07DF),
    ("animation", 0x0FEC),
    ("blue", 0x0FCE),
    ("ceil", 0x07E9),
    ("child", 0x138D),
    ("child_count", 0x0FD0),
    ("childcount", 0x0FD0),
    ("class", 0x0FA2),
    ("clickcountafter", 0x0FE3),
    ("clickcountbefore", 0x0FE2),
    ("clicked", 0x0FE1),
    ("clickedfunc", 0x0FE4),
    ("clicksound", 0x0FE5),
    ("clips", 0x0FC8),
    ("clipwindow", 0x0FA4),
    ("copy", 0x07D1),
    ("cropoffsetx", 0x0FDA),
    ("cropoffsety", 0x0FD9),
    ("cropx", 0x0FDA),
    ("cropy", 0x0FD9),
    ("depth", 0x0FAB),
    ("depth3d", 0x0FED),
    ("disablefade", 0x0FA9),
    ("div", 0x07D5),
    ("eq", 0x07DA),
    ("explorefade", 0x0FDC),
    ("fileheight", 0x0FE8),
    ("filename", 0x0FE6),
    ("filewidth", 0x0FE7),
    ("floor", 0x07E3),
    ("focusinset", 0x0FE0),
    ("font", 0x0FD3),
    ("green", 0x0FCD),
    ("gt", 0x07D8),
    ("gte", 0x07D9),
    ("height", 0x0FCA),
    ("id", 0x0FA8),
    ("image", 0x0386),
    ("ishtml", 0x0FD8),
    ("justify", 0x0FD1),
    ("linecount", 0x0FEE),
    ("listclip", 0x0FA3),
    ("listindex", 0x0FAA),
    ("ln", 0x07E7),
    ("locus", 0x0FA6),
    ("log", 0x07E8),
    ("lt", 0x07DC),
    ("lte", 0x07DB),
    ("max", 0x07DE),
    ("me", 0x138A),
    ("menu", 0x0389),
    ("menufade", 0x0FDB),
    ("min", 0x07DD),
    ("mod", 0x07E2),
    ("mouseover", 0x0FDD),
    ("mul", 0x07D4),
    ("mult", 0x07D4),
    ("name", 0x0BBA),
    ("neq", 0x07E1),
    ("nif", 0x0388),
    ("not", 0x07EA),
    ("onlyif", 0x07E5),
    ("onlyifnot", 0x07E6),
    ("or", 0x07E0),
    ("pagecount", 0x0FEF),
    ("pagenum", 0x0FD7),
    ("parent", 0x1389),
    ("rand", 0x07D6),
    ("rect", 0x0385),
    ("red", 0x0FCC),
    ("ref", 0x07EB),
    ("repeathorizontal", 0x0FEA),
    ("repeatvertical", 0x0FE9),
    ("returnvalue", 0x0FEB),
    ("screen", 0x138E),
    ("shiftclicked", 0x0FDF),
    ("sibling", 0x138C),
    ("src", 0x0BBB),
    ("stackingtype", 0x0FA5),
    ("string", 0x0FDE),
    ("strings", 0x138F),
    ("sub", 0x07D3),
    ("target", 0x0FC9),
    ("template", 0x03E7),
    ("text", 0x0387),
    ("tile", 0x0FCF),
    ("trait", 0x0BBC),
    ("trunc", 0x07E3),
    ("user", 0x07D7),
    ("user0", 0x0FAE),
    ("user1", 0x0FAF),
    ("user2", 0x0FB0),
    ("user3", 0x0FB1),
    ("user4", 0x0FB2),
    ("user5", 0x0FB3),
    ("user6", 0x0FB4),
    ("user7", 0x0FB5),
    ("user8", 0x0FB6),
    ("user9", 0x0FB7),
    ("user10", 0x0FB8),
    ("user11", 0x0FB9),
    ("user12", 0x0FBA),
    ("user13", 0x0FBB),
    ("user14", 0x0FBC),
    ("user15", 0x0FBD),
    ("user16", 0x0FBE),
    ("user17", 0x0FBF),
    ("user18", 0x0FC0),
    ("user19", 0x0FC1),
    ("user20", 0x0FC2),
    ("user21", 0x0FC3),
    ("user22", 0x0FC4),
    ("user23", 0x0FC5),
    ("user24", 0x0FC6),
    ("user25", 0x0FC7),
    ("value", 0x0BB9),
    ("visible", 0x0FA1),
    ("width", 0x0FCB),
    ("window", 0x038B),
    ("wraplimit", 0x0FD5),
    ("wraplines", 0x0FD6),
    ("wrapwidth", 0x0FD4),
    ("x", 0x0FAD),
    ("xbuttona", 0x0FF7),
    ("xbuttonb", 0x0FF8),
    ("xbuttonlb", 0x0FFD),
    ("xbuttonlt", 0x0FFB),
    ("xbuttonrb", 0x0FFE),
    ("xbuttonrt", 0x0FFC),
    ("xbuttonstart", 0x1001),
    ("xbuttonx", 0x0FF9),
    ("xbuttony", 0x0FFA),
    ("xdefault", 0x0FF0),
    ("xdown", 0x0FF2),
    ("xleft", 0x0FF3),
    ("xlist", 0x0FF6),
    ("xright", 0x0FF4),
    ("xscroll", 0x0FF5),
    ("xup", 0x0FF1),
    ("y", 0x0FAC),
    ("zoom", 0x0FD2),
];

/// Complete PC list of Oblivion XML entities and numerical values
/// `[documented: UESP CS List of XML Entities]` plus `&nothing;` and `&DownloadsMenu;`
/// `[observed: Oblivion - Misc.bsa menus\options\video_menu.xml, downloads_menu.xml]`.
pub const OBLIVION_XML_ENTITIES: &[(&str, u16)] = &[
    ("AlchemyMenu", 0x0410),
    ("AudioMenu", 0x03F9),
    ("BirthSignMenu", 0x0405),
    ("BookMenu", 0x0402),
    ("BreathMenu", 0x0415),
    ("center", 0x0002),
    ("ClassMenu", 0x0406),
    ("click_past", 0x0065),
    ("ContainerMenu", 0x03F0),
    ("ControlsMenu", 0x03FD),
    ("CreditsMenu", 0x0417),
    ("DialogMenu", 0x03F1),
    ("does_not_stack", 0x1778),
    ("DownloadsMenu", 0x041C),
    ("EffectSettingMenu", 0x0413),
    ("EnchantmentMenu", 0x0412),
    ("false", 0x0001),
    ("first", 0x006A),
    ("GameplayMenu", 0x03FC),
    ("generic", 0xFFFF),
    ("GenericMenu", 0x03F3),
    ("HUDInfoMenu", 0x03ED),
    ("HUDMainMenu", 0x03EC),
    ("HUDReticle", 0x03EE),
    ("HUDSubtitleMenu", 0x03F2),
    ("InventoryMenu", 0x03EA),
    ("last", 0x006B),
    ("left", 0x0001),
    ("LevelUpMenu", 0x0403),
    ("LoadingMenu", 0x03EF),
    ("LoadMenu", 0x040E),
    ("LockPickMenu", 0x03F6),
    ("MagicMenu", 0x03FE),
    ("MagicPopupMenu", 0x0400),
    ("MainMenu", 0x0414),
    ("MapMenu", 0x03FF),
    ("MessageMenu", 0x03E9),
    ("mixed_menu", 0x0067),
    ("NegotiateMenu", 0x0401),
    ("next", 0x0069),
    ("no_click_past", 0x0066),
    ("nothing", 0x0000),
    ("OptionsMenu", 0x03F7),
    ("PauseMenu", 0x03F5),
    ("PersuasionMenu", 0x040A),
    ("prev", 0x0068),
    ("QuantityMenu", 0x03F8),
    ("QuickKeysMenu", 0x0416),
    ("RaceSexMenu", 0x040C),
    ("RechargeMenu", 0x0419),
    ("RepairMenu", 0x040B),
    ("right", 0x0004),
    ("SaveMenu", 0x040F),
    ("scale", 0xFFFF),
    ("SigilStoneMenu", 0x0418),
    ("SkillsMenu", 0x0408),
    ("SleepWaitMenu", 0x03F4),
    ("SpellMakingMenu", 0x0411),
    ("SpellPurchaseMenu", 0x040D),
    ("StatsMenu", 0x03EB),
    ("TextEditMenu", 0x041B),
    ("TrainingMenu", 0x0404),
    ("true", 0x0002),
    ("VideoDisplayMenu", 0x03FB),
    ("VideoMenu", 0x03FA),
    ("xbox", 0x0001),
    ("xboxhint", 0x0001),
    ("xbuttona", 0x0001),
    ("xbuttonb", 0x0001),
    ("xbuttonlb", 0x0001),
    ("xbuttonls", 0x0001),
    ("xbuttonlt", 0x0001),
    ("xbuttonrb", 0x0001),
    ("xbuttonrs", 0x0001),
    ("xbuttonrt", 0x0001),
    ("xbuttonx", 0x0001),
    ("xbuttony", 0x0001),
    ("xenon", 0x0001),
    ("xitem", 0x006D),
    ("xlist", 0x006C),
];

/// Look up an Oblivion XML element's internal numeric code (case-insensitive).
pub fn element_code(tag: &str) -> Option<u16> {
    OBLIVION_ELEMENT_CODES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(tag))
        .map(|(_, code)| *code)
}

/// Look up an Oblivion XML entity's numeric value (case-insensitive; pass without `&` / `;`).
pub fn entity_value(entity: &str) -> Option<u16> {
    OBLIVION_XML_ENTITIES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(entity))
        .map(|(_, val)| *val)
}

/// Normalize a path relative to Oblivion's `menus\` root (lowercase, backslash-separated).
///
/// Examples:
/// - `"main/hud_main_menu.xml"` -> `"menus\\main\\hud_main_menu.xml"`
/// - `"menus\\book_menu.xml"` -> `"menus\\book_menu.xml"`
/// - `"strings.xml"` -> `"menus\\strings.xml"`
pub fn resolve_menu_path(path: &str) -> String {
    let norm = path.trim().replace('/', "\\").trim_start_matches('\\').to_ascii_lowercase();
    if norm.starts_with("menus\\") {
        norm
    } else if norm.is_empty() {
        OBLIVION_MENUS_ROOT.to_string()
    } else {
        format!("{OBLIVION_MENUS_ROOT}\\{norm}")
    }
}

/// Normalize an `<include src="..."/>` path relative to Oblivion's `menus\prefabs\` directory
/// `[documented: UESP CS Include Element]`.
///
/// Examples:
/// - `"button_floating.xml"` -> `"menus\\prefabs\\button_floating.xml"`
/// - `"prefabs\\button_long.xml"` -> `"menus\\prefabs\\button_long.xml"`
/// - `"menus\\prefabs\\fill_bar.xml"` -> `"menus\\prefabs\\fill_bar.xml"`
pub fn resolve_include_path(src: &str) -> String {
    let norm = src.trim().replace('/', "\\").trim_start_matches('\\').to_ascii_lowercase();
    if norm.starts_with("menus\\") {
        norm
    } else if norm.starts_with("prefabs\\") {
        format!("{OBLIVION_MENUS_ROOT}\\{norm}")
    } else if norm.is_empty() {
        OBLIVION_PREFABS_ROOT.to_string()
    } else {
        format!("{OBLIVION_PREFABS_ROOT}\\{norm}")
    }
}

/// Source of Oblivion XML files (`menus\*.xml`, `menus\prefabs\*.xml`, `menus\strings.xml`).
pub trait OblivionXmlSource {
    /// Read a normalized lowercase backslash path under `menus\`, returning raw bytes.
    fn read_xml(&self, normalized_path: &str) -> Option<Vec<u8>>;
}

/// In-memory [`OblivionXmlSource`] for tests and synthetic menus.
#[derive(Clone, Debug, Default)]
pub struct MemOblivionXmlSource {
    files: HashMap<String, Vec<u8>>,
}

impl MemOblivionXmlSource {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert an XML file; keys are normalized to lowercase backslashes under `menus\`.
    pub fn insert(&mut self, path: &str, contents: impl Into<Vec<u8>>) {
        self.files.insert(resolve_menu_path(path), contents.into());
    }
}

impl OblivionXmlSource for MemOblivionXmlSource {
    fn read_xml(&self, normalized_path: &str) -> Option<Vec<u8>> {
        self.files.get(&normalized_path.to_ascii_lowercase()).cloned()
    }
}

/// Empty source that resolves no external `<include>` files.
#[derive(Clone, Copy, Debug, Default)]
pub struct EmptyOblivionXmlSource;

impl OblivionXmlSource for EmptyOblivionXmlSource {
    fn read_xml(&self, _normalized_path: &str) -> Option<Vec<u8>> {
        None
    }
}

/// Oblivion XML Object Element kinds (`<menu>`, `<rect>`, `<image>`, `<text>`, `<nif>`,
/// `<window>`, `<template>`, plus `<prefab>` / `<button>` seen in vanilla Misc.bsa XMLs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OblivionObjectKind {
    Menu,
    Rect,
    Image,
    Text,
    /// `<nif>` or `<3d>` (code `0x0388`).
    Nif,
    Window,
    Template,
    /// `<prefab>` wrapper present in vanilla `ingredient_select_menu.xml`.
    Prefab,
    /// `<button>` wrapper present in vanilla `chargen/birthsign_menu.xml` & `message_menu.xml`.
    Button,
}

impl OblivionObjectKind {
    pub fn from_tag(tag: &str) -> Option<Self> {
        Some(match tag.to_ascii_lowercase().as_str() {
            "menu" => Self::Menu,
            "rect" => Self::Rect,
            "image" => Self::Image,
            "text" => Self::Text,
            "nif" | "3d" => Self::Nif,
            "window" => Self::Window,
            "template" => Self::Template,
            "prefab" => Self::Prefab,
            "button" => Self::Button,
            _ => return None,
        })
    }

    pub fn tag_name(self) -> &'static str {
        match self {
            Self::Menu => "menu",
            Self::Rect => "rect",
            Self::Image => "image",
            Self::Text => "text",
            Self::Nif => "nif",
            Self::Window => "window",
            Self::Template => "template",
            Self::Prefab => "prefab",
            Self::Button => "button",
        }
    }
}

/// Oblivion XML Operator Element kinds `[documented: UESP CS Operator Element]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OblivionOpKind {
    Copy,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Min,
    Max,
    Floor,
    Ceil,
    Abs,
    Ln,
    Log,
    Rand,
    OnlyIf,
    OnlyIfNot,
    And,
    Or,
    Not,
    Gt,
    Gte,
    Lt,
    Lte,
    Eq,
    Neq,
    Ref,
}

impl OblivionOpKind {
    pub fn from_tag(tag: &str) -> Option<Self> {
        Some(match tag.to_ascii_lowercase().as_str() {
            "copy" => Self::Copy,
            "add" => Self::Add,
            "sub" => Self::Sub,
            "mul" | "mult" => Self::Mul,
            "div" => Self::Div,
            "mod" => Self::Mod,
            "min" => Self::Min,
            "max" => Self::Max,
            "floor" | "trunc" => Self::Floor,
            "ceil" => Self::Ceil,
            "abs" => Self::Abs,
            "ln" => Self::Ln,
            "log" => Self::Log,
            "rand" => Self::Rand,
            "onlyif" => Self::OnlyIf,
            // Vanilla Oblivion XMLs (`hud_info_menu.xml`, `button_long.xml`) also spell this `onlynotif`.
            "onlyifnot" | "onlynotif" => Self::OnlyIfNot,
            "and" => Self::And,
            "or" => Self::Or,
            "not" => Self::Not,
            "gt" => Self::Gt,
            "gte" => Self::Gte,
            "lt" => Self::Lt,
            "lte" => Self::Lte,
            "eq" => Self::Eq,
            "neq" => Self::Neq,
            "ref" => Self::Ref,
            _ => return None,
        })
    }
}

/// Relative or named `src="..."` reference on an Oblivion Operator Element
/// `[documented: UESP CS XML Attribute]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OblivionSrc {
    Me,
    Parent,
    /// `sibling()` (previous sibling) or `sibling(Name)` (named sibling under same parent).
    Sibling(Option<String>),
    /// `child(Name)` (descendant search; last matching child wins per UESP spec).
    Child(Option<String>),
    Screen,
    Strings,
    /// Named object element anywhere in the menu tree (case-insensitive).
    Named(String),
}

impl OblivionSrc {
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        let Some(open) = trimmed.find('(') else {
            return Self::Named(trimmed.to_string());
        };
        let head = trimmed[..open].trim().to_ascii_lowercase();
        let inner = trimmed[open + 1..].trim_end().trim_end_matches(')').trim();
        let arg = (!inner.is_empty()).then(|| inner.to_string());
        match (head.as_str(), arg) {
            ("me", _) => Self::Me,
            ("parent", _) => Self::Parent,
            ("sibling", a) => Self::Sibling(a),
            ("child", a) => Self::Child(a),
            ("screen", _) => Self::Screen,
            ("strings", _) => Self::Strings,
            _ => Self::Named(trimmed.to_string()),
        }
    }
}

/// Evaluated value of an Oblivion property/trait.
#[derive(Clone, Debug, PartialEq)]
pub enum OblivionTraitValue {
    Num(f64),
    Str(String),
}

impl Default for OblivionTraitValue {
    fn default() -> Self {
        Self::Num(0.0)
    }
}

impl OblivionTraitValue {
    /// Convert a Rust `bool` into Oblivion's `&true;` (2.0) / `&false;` (1.0).
    pub fn from_oblivion_bool(v: bool) -> Self {
        Self::Num(if v { OBLIVION_TRUE } else { OBLIVION_FALSE })
    }

    /// Evaluate Oblivion truthiness: strictly `== 2.0` (`&true;`)
    /// `[documented: UESP CS Operator Element]`.
    pub fn is_oblivion_true(&self) -> bool {
        (self.as_num() - OBLIVION_TRUE).abs() < 1e-6
    }

    /// Interpret the value as a finite `f64` (strings parse if numeric, else `0.0`).
    pub fn as_num(&self) -> f64 {
        match self {
            Self::Num(n) if n.is_finite() => *n,
            Self::Num(_) => 0.0,
            Self::Str(s) => s.trim().parse::<f64>().ok().filter(|n| n.is_finite()).unwrap_or(0.0),
        }
    }

    /// Interpret the value as a string.
    pub fn as_str(&self) -> String {
        match self {
            Self::Str(s) => s.clone(),
            Self::Num(n) => {
                if !n.is_finite() {
                    "0".to_string()
                } else if (n.fract()).abs() < 1e-9 {
                    format!("{}", *n as i64)
                } else {
                    format!("{n}")
                }
            }
        }
    }
}

/// Operand of an Oblivion XML operator.
#[derive(Clone, Debug, PartialEq)]
pub enum OblivionArg {
    None,
    Literal(OblivionTraitValue),
    Ref { src: OblivionSrc, trait_name: String },
    Nested(Vec<OblivionOp>),
}

/// One parsed Operator Element inside a Property Element.
#[derive(Clone, Debug, PartialEq)]
pub struct OblivionOp {
    pub kind: OblivionOpKind,
    pub arg: OblivionArg,
}

/// Definition of a Property Element (literal or operator expression).
#[derive(Clone, Debug, PartialEq)]
pub struct OblivionProperty {
    pub name: String,
    pub initial: OblivionTraitValue,
    pub ops: Vec<OblivionOp>,
    pub evaluated: OblivionTraitValue,
}

/// Identifier of an object tile inside an [`OblivionMenuTree`].
pub type OblivionTileId = usize;

/// One parsed Object Element in an Oblivion menu tree.
#[derive(Clone, Debug)]
pub struct OblivionTile {
    pub id: OblivionTileId,
    pub kind: OblivionObjectKind,
    pub name: String,
    pub parent: Option<OblivionTileId>,
    pub children: Vec<OblivionTileId>,
    /// Properties keyed by lowercase trait name (including `user0`..`userN` and `_custom`).
    pub properties: HashMap<String, OblivionProperty>,
    pub line: u32,
}

impl OblivionTile {
    /// Read a property's current evaluated value (case-insensitive).
    pub fn trait_value(&self, trait_name: &str) -> Option<&OblivionTraitValue> {
        self.properties.get(&trait_name.to_ascii_lowercase()).map(|p| &p.evaluated)
    }

    /// Read a numeric property value (case-insensitive), or `None` if absent.
    pub fn trait_num(&self, trait_name: &str) -> Option<f64> {
        self.trait_value(trait_name).map(OblivionTraitValue::as_num)
    }

    /// Read a string property value (case-insensitive), or `None` if absent.
    pub fn trait_str(&self, trait_name: &str) -> Option<String> {
        self.trait_value(trait_name).map(OblivionTraitValue::as_str)
    }

    /// Convenience helper for `<userN>` traits (`user0`..`user25`, or any `user<N>`).
    pub fn user_trait(&self, index: usize) -> Option<&OblivionTraitValue> {
        self.trait_value(&format!("user{index}"))
    }
}

/// Stored `<template name="...">` subtree ready for runtime instantiation.
#[derive(Clone, Debug)]
pub struct OblivionTemplate {
    pub name: String,
    pub elements: Vec<Element>,
}

/// Screen dimensions and global state exposed to `src="screen()"`.
#[derive(Clone, Debug)]
pub struct OblivionScreenEnv {
    pub width: f64,
    pub height: f64,
    pub traits: HashMap<String, OblivionTraitValue>,
}

impl Default for OblivionScreenEnv {
    fn default() -> Self {
        let mut traits = HashMap::new();
        traits.insert("width".to_string(), OblivionTraitValue::Num(1280.0));
        traits.insert("height".to_string(), OblivionTraitValue::Num(720.0));
        traits.insert("cropoffsetx".to_string(), OblivionTraitValue::Num(0.0));
        traits.insert("cropoffsety".to_string(), OblivionTraitValue::Num(0.0));
        traits.insert("cropx".to_string(), OblivionTraitValue::Num(0.0));
        traits.insert("cropy".to_string(), OblivionTraitValue::Num(0.0));
        Self { width: 1280.0, height: 720.0, traits }
    }
}

impl OblivionScreenEnv {
    pub fn new(width: f64, height: f64) -> Self {
        let mut env = Self {
            width,
            height,
            ..Self::default()
        };
        env.traits.insert("width".to_string(), OblivionTraitValue::Num(width));
        env.traits.insert("height".to_string(), OblivionTraitValue::Num(height));
        env
    }

    pub fn get(&self, trait_name: &str) -> Option<OblivionTraitValue> {
        let key = trait_name.to_ascii_lowercase();
        if let Some(v) = self.traits.get(&key) {
            return Some(v.clone());
        }
        match key.as_str() {
            "width" => Some(OblivionTraitValue::Num(self.width)),
            "height" => Some(OblivionTraitValue::Num(self.height)),
            _ => None,
        }
    }
}

/// Parsed `menus\strings.xml` lookup table for `src="strings()"`.
#[derive(Clone, Debug, Default)]
pub struct OblivionStringsTable {
    entries: HashMap<String, String>,
}

impl OblivionStringsTable {
    /// Parse `menus\strings.xml` text into a `src="strings()"` lookup table.
    pub fn parse(src: &str) -> Self {
        let doc = xml::parse(src);
        let mut entries = HashMap::new();
        fn collect(nodes: &[Node], out: &mut HashMap<String, String>) {
            for node in nodes {
                if let Node::Element(el) = node {
                    if el.name.starts_with('_') {
                        let val = extract_literal(&el.children).as_str();
                        out.insert(el.name.to_ascii_lowercase(), val);
                    } else {
                        collect(&el.children, out);
                    }
                }
            }
        }
        collect(&doc.nodes, &mut entries);
        Self { entries }
    }

    /// Load `menus\strings.xml` from an [`OblivionXmlSource`], returning empty if absent.
    pub fn load(source: &dyn OblivionXmlSource) -> Self {
        match source.read_xml(OBLIVION_STRINGS_XML) {
            Some(bytes) => Self::parse(&xml::decode(&bytes)),
            None => Self::default(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(&key.to_ascii_lowercase()).map(String::as_str)
    }

    pub fn insert(&mut self, key: &str, value: impl Into<String>) {
        self.entries.insert(key.to_ascii_lowercase(), value.into());
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Complete parsed & evaluable TES4 Oblivion menu tree.
#[derive(Clone, Debug, Default)]
pub struct OblivionMenuTree {
    pub tiles: Vec<OblivionTile>,
    pub roots: Vec<OblivionTileId>,
    pub templates: HashMap<String, OblivionTemplate>,
    pub includes_resolved: Vec<String>,
    pub missing_includes: Vec<String>,
    pub warnings: Vec<String>,
    pub screen: OblivionScreenEnv,
    pub strings: OblivionStringsTable,
    /// Deterministic PRNG state for `<rand>` operator [design].
    rand_state: u64,
}

impl OblivionMenuTree {
    /// Parse an Oblivion menu XML string without external `<include>` files.
    pub fn parse(src: &str) -> Self {
        Self::parse_with_source(src, &EmptyOblivionXmlSource)
    }

    /// Parse an Oblivion menu XML string, expanding `<include src="..."/>` from `source`
    /// and auto-loading `menus\strings.xml` if present.
    pub fn parse_with_source(src: &str, source: &dyn OblivionXmlSource) -> Self {
        let mut tree = Self {
            screen: OblivionScreenEnv::default(),
            strings: OblivionStringsTable::load(source),
            rand_state: 0x9E37_79B9_7F4A_7C15,
            ..Self::default()
        };
        let doc = xml::parse(src);
        tree.warnings.extend(doc.warnings);
        let mut include_stack = Vec::new();
        for node in &doc.nodes {
            if let Node::Element(el) = node {
                tree.ingest_element(el, None, source, &mut include_stack);
            }
        }
        tree.refresh_child_counts();
        tree.evaluate_all();
        tree
    }

    /// Load a menu by path under Oblivion's `menus\` root from `source`.
    pub fn load_menu(path: &str, source: &dyn OblivionXmlSource) -> Option<Self> {
        let norm = resolve_menu_path(path);
        let bytes = source.read_xml(&norm)?;
        let text = xml::decode(&bytes);
        Some(Self::parse_with_source(&text, source))
    }

    /// The primary `<menu>` root tile, if present.
    pub fn menu_root(&self) -> Option<&OblivionTile> {
        self.roots
            .iter()
            .filter_map(|&id| self.tiles.get(id))
            .find(|t| t.kind == OblivionObjectKind::Menu)
            .or_else(|| self.roots.first().and_then(|&id| self.tiles.get(id)))
    }

    /// Find the first tile with `name` (case-insensitive).
    pub fn find_by_name(&self, name: &str) -> Option<OblivionTileId> {
        self.tiles
            .iter()
            .find(|t| !t.name.is_empty() && t.name.eq_ignore_ascii_case(name))
            .map(|t| t.id)
    }

    /// Get a tile by ID.
    pub fn tile(&self, id: OblivionTileId) -> Option<&OblivionTile> {
        self.tiles.get(id)
    }

    /// Set a trait value directly (e.g. engine or script updating `<user0>` or `<string>`)
    /// and re-evaluate derived traits.
    pub fn set_trait(&mut self, tile_id: OblivionTileId, trait_name: &str, value: OblivionTraitValue) -> bool {
        let Some(tile) = self.tiles.get_mut(tile_id) else {
            return false;
        };
        let key = trait_name.to_ascii_lowercase();
        tile.properties.insert(
            key.clone(),
            OblivionProperty {
                name: key,
                initial: value.clone(),
                ops: Vec::new(),
                evaluated: value,
            },
        );
        self.evaluate_all();
        true
    }

    /// Instantiate a named `<template name="...">` as child(ren) of `parent_id`, returning
    /// the newly added tile IDs.
    pub fn instantiate_template(
        &mut self,
        template_name: &str,
        parent_id: OblivionTileId,
        source: &dyn OblivionXmlSource,
    ) -> Vec<OblivionTileId> {
        if parent_id >= self.tiles.len() {
            return Vec::new();
        }
        let Some(tpl) = self.templates.get(&template_name.to_ascii_lowercase()).cloned() else {
            return Vec::new();
        };
        let before = self.tiles.len();
        let mut include_stack = Vec::new();
        for el in &tpl.elements {
            self.ingest_element(el, Some(parent_id), source, &mut include_stack);
        }
        self.refresh_child_counts();
        self.evaluate_all();
        (before..self.tiles.len()).collect()
    }

    /// Re-evaluate all property expressions across the entire menu tree.
    pub fn evaluate_all(&mut self) {
        let tile_count = self.tiles.len();
        // Two passes ensure forward references to derived properties converge cleanly.
        for _ in 0..2 {
            for tile_id in 0..tile_count {
                let prop_keys: Vec<String> = self.tiles[tile_id].properties.keys().cloned().collect();
                for key in prop_keys {
                    let val = self.eval_property(tile_id, &key, 0);
                    if let Some(prop) = self.tiles[tile_id].properties.get_mut(&key) {
                        prop.evaluated = val;
                    }
                }
            }
        }
    }

    fn ingest_element(
        &mut self,
        el: &Element,
        parent: Option<OblivionTileId>,
        source: &dyn OblivionXmlSource,
        include_stack: &mut Vec<String>,
    ) {
        if el.is("include") {
            let Some(raw_src) = el.attr("src") else {
                self.warnings.push(format!("line {}: <include> missing src attribute", el.line));
                return;
            };
            let norm = resolve_include_path(raw_src);
            if include_stack.len() >= MAX_INCLUDE_DEPTH {
                self.warnings.push(format!("line {}: include depth exceeded for {norm}", el.line));
                return;
            }
            if include_stack.iter().any(|p| p == &norm) {
                self.warnings.push(format!("line {}: cyclic <include> skipped for {norm}", el.line));
                return;
            }
            match source.read_xml(&norm) {
                Some(bytes) => {
                    self.includes_resolved.push(norm.clone());
                    let text = xml::decode(&bytes);
                    let inc_doc = xml::parse(&text);
                    self.warnings.extend(inc_doc.warnings);
                    include_stack.push(norm);
                    for node in &inc_doc.nodes {
                        if let Node::Element(child) = node {
                            self.ingest_element(child, parent, source, include_stack);
                        }
                    }
                    include_stack.pop();
                }
                None => {
                    self.missing_includes.push(norm);
                }
            }
            return;
        }

        if el.is("template") {
            let name = el.attr("name").unwrap_or("").trim().to_string();
            let elements: Vec<Element> = el.elements().cloned().collect();
            if !name.is_empty() {
                self.templates.insert(
                    name.to_ascii_lowercase(),
                    OblivionTemplate { name, elements },
                );
            }
            return;
        }

        if let Some(kind) = OblivionObjectKind::from_tag(&el.name) {
            let id = self.tiles.len();
            let name = el.attr("name").unwrap_or("").trim().to_string();
            self.tiles.push(OblivionTile {
                id,
                kind,
                name,
                parent,
                children: Vec::new(),
                properties: HashMap::new(),
                line: el.line,
            });
            if let Some(pid) = parent {
                if let Some(p) = self.tiles.get_mut(pid) {
                    p.children.push(id);
                }
            } else {
                self.roots.push(id);
            }
            for child in el.elements() {
                self.ingest_element(child, Some(id), source, include_stack);
            }
            return;
        }

        // Otherwise, if inside an object element, treat as a Property Element (built-in,
        // `userN`, or custom `_name`). Per UESP Property Element: last definition wins.
        if let Some(pid) = parent {
            if is_valid_property_tag(&el.name) {
                let prop = parse_property(el);
                if let Some(tile) = self.tiles.get_mut(pid) {
                    tile.properties.insert(prop.name.clone(), prop);
                }
            }
        }
    }

    fn refresh_child_counts(&mut self) {
        for tile in &mut self.tiles {
            let count = tile.children.len() as f64;
            let prop = OblivionProperty {
                name: "childcount".to_string(),
                initial: OblivionTraitValue::Num(count),
                ops: Vec::new(),
                evaluated: OblivionTraitValue::Num(count),
            };
            tile.properties.entry("childcount".to_string()).or_insert(prop);
        }
    }

    fn eval_property(&mut self, tile_id: OblivionTileId, trait_key: &str, depth: usize) -> OblivionTraitValue {
        if depth >= MAX_EVAL_DEPTH {
            return self
                .tiles
                .get(tile_id)
                .and_then(|t| t.properties.get(trait_key))
                .map(|p| p.evaluated.clone())
                .unwrap_or_default();
        }
        let Some(prop) = self.tiles.get(tile_id).and_then(|t| t.properties.get(trait_key)).cloned() else {
            return OblivionTraitValue::default();
        };
        if prop.ops.is_empty() {
            return prop.initial;
        }
        self.eval_ops(tile_id, prop.initial, &prop.ops, depth + 1)
    }

    fn eval_ops(
        &mut self,
        tile_id: OblivionTileId,
        mut acc: OblivionTraitValue,
        ops: &[OblivionOp],
        depth: usize,
    ) -> OblivionTraitValue {
        for op in ops {
            acc = self.apply_op(tile_id, acc, op, depth);
        }
        acc
    }

    fn apply_op(
        &mut self,
        tile_id: OblivionTileId,
        acc: OblivionTraitValue,
        op: &OblivionOp,
        depth: usize,
    ) -> OblivionTraitValue {
        // Special Oblivion <copy> indexed-choice mechanic:
        // When trait ends with `_` (e.g., `trait="_srcfile_"`), append current integer
        // accumulator to form `_srcfile_<N>` and copy that property
        // `[documented: UESP CS Operator Element]`.
        if matches!(op.kind, OblivionOpKind::Copy | OblivionOpKind::Ref) {
            if let OblivionArg::Ref { src, trait_name } = &op.arg {
                if trait_name.ends_with('_') {
                    let idx = acc.as_num().trunc() as i64;
                    let indexed = format!("{trait_name}{idx}");
                    return self.resolve_ref(tile_id, src, &indexed, depth + 1);
                }
            }
        }

        let rhs = self.eval_arg(tile_id, &op.arg, depth + 1);

        match op.kind {
            OblivionOpKind::Copy | OblivionOpKind::Ref => rhs,
            OblivionOpKind::Add => OblivionTraitValue::Num(acc.as_num() + rhs.as_num()),
            OblivionOpKind::Sub => OblivionTraitValue::Num(acc.as_num() - rhs.as_num()),
            OblivionOpKind::Mul => OblivionTraitValue::Num(acc.as_num() * rhs.as_num()),
            OblivionOpKind::Div => {
                let d = rhs.as_num();
                if d.abs() < f64::EPSILON {
                    OblivionTraitValue::Num(0.0)
                } else {
                    OblivionTraitValue::Num(acc.as_num() / d)
                }
            }
            OblivionOpKind::Mod => {
                let d = rhs.as_num();
                if d.abs() < f64::EPSILON {
                    OblivionTraitValue::Num(0.0)
                } else {
                    OblivionTraitValue::Num(acc.as_num() % d)
                }
            }
            OblivionOpKind::Min => OblivionTraitValue::Num(acc.as_num().min(rhs.as_num())),
            OblivionOpKind::Max => OblivionTraitValue::Num(acc.as_num().max(rhs.as_num())),
            OblivionOpKind::Floor => {
                let v = match op.arg {
                    OblivionArg::None => acc.as_num(),
                    _ => rhs.as_num(),
                };
                OblivionTraitValue::Num(v.floor())
            }
            OblivionOpKind::Ceil => {
                let v = match op.arg {
                    OblivionArg::None => acc.as_num(),
                    _ => rhs.as_num(),
                };
                OblivionTraitValue::Num(v.ceil())
            }
            OblivionOpKind::Abs => {
                let v = match op.arg {
                    OblivionArg::None => acc.as_num(),
                    _ => rhs.as_num(),
                };
                OblivionTraitValue::Num(v.abs())
            }
            OblivionOpKind::Ln => {
                let v = match op.arg {
                    OblivionArg::None => acc.as_num(),
                    _ => rhs.as_num(),
                };
                OblivionTraitValue::Num(if v > 0.0 { v.ln() } else { 0.0 })
            }
            OblivionOpKind::Log => {
                let v = match op.arg {
                    OblivionArg::None => acc.as_num(),
                    _ => rhs.as_num(),
                };
                OblivionTraitValue::Num(if v > 0.0 { v.log10() } else { 0.0 })
            }
            OblivionOpKind::Rand => {
                let bound = rhs.as_num().max(0.0);
                // Deterministic xorshift64* step [design].
                self.rand_state ^= self.rand_state >> 12;
                self.rand_state ^= self.rand_state << 25;
                self.rand_state ^= self.rand_state >> 27;
                let unit = ((self.rand_state.wrapping_mul(0x2545_F491_4F6C_DD1D)) >> 11) as f64
                    / ((1u64 << 53) as f64);
                OblivionTraitValue::Num(unit * bound)
            }
            OblivionOpKind::OnlyIf => {
                if rhs.is_oblivion_true() {
                    acc
                } else {
                    OblivionTraitValue::Num(0.0)
                }
            }
            OblivionOpKind::OnlyIfNot => {
                if !rhs.is_oblivion_true() {
                    acc
                } else {
                    OblivionTraitValue::Num(0.0)
                }
            }
            OblivionOpKind::And => {
                OblivionTraitValue::from_oblivion_bool(acc.is_oblivion_true() && rhs.is_oblivion_true())
            }
            OblivionOpKind::Or => {
                OblivionTraitValue::from_oblivion_bool(acc.is_oblivion_true() || rhs.is_oblivion_true())
            }
            OblivionOpKind::Not => {
                let target = match op.arg {
                    OblivionArg::None => acc,
                    _ => rhs,
                };
                OblivionTraitValue::from_oblivion_bool(!target.is_oblivion_true())
            }
            OblivionOpKind::Gt => OblivionTraitValue::from_oblivion_bool(acc.as_num() > rhs.as_num()),
            OblivionOpKind::Gte => OblivionTraitValue::from_oblivion_bool(acc.as_num() >= rhs.as_num()),
            OblivionOpKind::Lt => OblivionTraitValue::from_oblivion_bool(acc.as_num() < rhs.as_num()),
            OblivionOpKind::Lte => OblivionTraitValue::from_oblivion_bool(acc.as_num() <= rhs.as_num()),
            OblivionOpKind::Eq => {
                let equal = match (&acc, &rhs) {
                    (OblivionTraitValue::Str(a), OblivionTraitValue::Str(b)) => a.eq_ignore_ascii_case(b),
                    _ => (acc.as_num() - rhs.as_num()).abs() < 1e-6,
                };
                OblivionTraitValue::from_oblivion_bool(equal)
            }
            OblivionOpKind::Neq => {
                let equal = match (&acc, &rhs) {
                    (OblivionTraitValue::Str(a), OblivionTraitValue::Str(b)) => a.eq_ignore_ascii_case(b),
                    _ => (acc.as_num() - rhs.as_num()).abs() < 1e-6,
                };
                OblivionTraitValue::from_oblivion_bool(!equal)
            }
        }
    }

    fn eval_arg(&mut self, tile_id: OblivionTileId, arg: &OblivionArg, depth: usize) -> OblivionTraitValue {
        match arg {
            OblivionArg::None => OblivionTraitValue::Num(0.0),
            OblivionArg::Literal(v) => v.clone(),
            OblivionArg::Ref { src, trait_name } => self.resolve_ref(tile_id, src, trait_name, depth),
            OblivionArg::Nested(ops) => self.eval_ops(tile_id, OblivionTraitValue::Num(0.0), ops, depth),
        }
    }

    fn resolve_ref(
        &mut self,
        tile_id: OblivionTileId,
        src: &OblivionSrc,
        trait_name: &str,
        depth: usize,
    ) -> OblivionTraitValue {
        let key = trait_name.to_ascii_lowercase();
        match src {
            OblivionSrc::Screen => self.screen.get(&key).unwrap_or_default(),
            OblivionSrc::Strings => self
                .strings
                .get(&key)
                .map(|s| OblivionTraitValue::Str(s.to_string()))
                .unwrap_or_default(),
            _ => {
                let Some(target_id) = self.resolve_tile_src(tile_id, src) else {
                    return OblivionTraitValue::default();
                };
                if key == "childcount" || key == "child_count" {
                    let count = self.tiles.get(target_id).map(|t| t.children.len() as f64).unwrap_or(0.0);
                    return OblivionTraitValue::Num(count);
                }
                self.eval_property(target_id, &key, depth)
            }
        }
    }

    fn resolve_tile_src(&self, tile_id: OblivionTileId, src: &OblivionSrc) -> Option<OblivionTileId> {
        match src {
            OblivionSrc::Me => Some(tile_id),
            OblivionSrc::Parent => self.tiles.get(tile_id)?.parent,
            OblivionSrc::Sibling(name) => {
                let parent_id = self.tiles.get(tile_id)?.parent?;
                let siblings = &self.tiles.get(parent_id)?.children;
                match name {
                    Some(target) => siblings
                        .iter()
                        .copied()
                        .find(|&sid| self.tiles.get(sid).is_some_and(|t| t.name.eq_ignore_ascii_case(target))),
                    None => {
                        let pos = siblings.iter().position(|&sid| sid == tile_id)?;
                        pos.checked_sub(1).and_then(|prev| siblings.get(prev).copied())
                    }
                }
            }
            OblivionSrc::Child(name) => match name {
                Some(target) => self.find_descendant_last(tile_id, target),
                None => self.tiles.get(tile_id)?.children.first().copied(),
            },
            OblivionSrc::Named(name) => self.find_by_name(name),
            OblivionSrc::Screen | OblivionSrc::Strings => None,
        }
    }

    /// Recursive descendant lookup; per UESP `XML Attribute`:
    /// "The search for ChildName isn't restricted to direct children... If multiple children
    /// with the same name exist the last one specified in the xml is used."
    fn find_descendant_last(&self, parent_id: OblivionTileId, target: &str) -> Option<OblivionTileId> {
        let mut found = None;
        let mut stack = vec![parent_id];
        let mut visited = 0usize;
        while let Some(cur) = stack.pop() {
            visited += 1;
            if visited > self.tiles.len().saturating_add(1) {
                break;
            }
            if let Some(tile) = self.tiles.get(cur) {
                for &cid in &tile.children {
                    if let Some(child) = self.tiles.get(cid) {
                        if child.name.eq_ignore_ascii_case(target) {
                            found = Some(cid);
                        }
                        stack.push(cid);
                    }
                }
            }
        }
        found
    }
}

fn is_valid_property_tag(tag: &str) -> bool {
    if tag.starts_with('_') {
        return true;
    }
    let lower = tag.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("user") {
        if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
            return true;
        }
    }
    if element_code(&lower).is_some() {
        return true;
    }
    // Additional vanilla Oblivion property tags observed in `Oblivion - Misc.bsa`
    // (`repeatdelay`, `repeatincrease`, `repeattimer`).
    matches!(lower.as_str(), "repeatdelay" | "repeatincrease" | "repeattimer")
}

fn parse_property(el: &Element) -> OblivionProperty {
    let name = el.name.to_ascii_lowercase();
    let mut ops = Vec::new();
    for child in el.elements() {
        if let Some(op) = parse_op(child) {
            ops.push(op);
        }
    }
    let initial = if ops.is_empty() {
        extract_literal(&el.children)
    } else {
        OblivionTraitValue::Num(0.0)
    };
    OblivionProperty {
        name,
        evaluated: initial.clone(),
        initial,
        ops,
    }
}

fn parse_op(el: &Element) -> Option<OblivionOp> {
    let kind = OblivionOpKind::from_tag(&el.name)?;
    let arg = if let (Some(src), Some(trait_name)) = (el.attr("src"), el.attr("trait")) {
        OblivionArg::Ref {
            src: OblivionSrc::parse(src),
            trait_name: trait_name.trim().to_string(),
        }
    } else {
        let nested: Vec<OblivionOp> = el.elements().filter_map(parse_op).collect();
        if !nested.is_empty() {
            OblivionArg::Nested(nested)
        } else {
            let has_content = el.children.iter().any(|n| match n {
                Node::Text(t) => !t.trim().is_empty(),
                Node::Entity(_) => true,
                Node::Element(_) => false,
            });
            if has_content {
                OblivionArg::Literal(extract_literal(&el.children))
            } else {
                OblivionArg::None
            }
        }
    };
    Some(OblivionOp { kind, arg })
}

fn extract_literal(nodes: &[Node]) -> OblivionTraitValue {
    let significant: Vec<&Node> = nodes
        .iter()
        .filter(|n| !matches!(n, Node::Text(t) if t.trim().is_empty()))
        .collect();
    if let [Node::Entity(ent)] = significant.as_slice() {
        if let Some(val) = entity_value(ent) {
            return OblivionTraitValue::Num(f64::from(val));
        }
        return OblivionTraitValue::Str(format!("&{ent};"));
    }
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(t) => out.push_str(t),
            Node::Entity(ent) => {
                if let Some(val) = entity_value(ent) {
                    if ent.eq_ignore_ascii_case("nothing") {
                        // `&nothing;` is explicitly empty string in `video_menu.xml`.
                    } else {
                        out.push_str(&val.to_string());
                    }
                } else {
                    out.push('&');
                    out.push_str(ent);
                    out.push(';');
                }
            }
            Node::Element(_) => {}
        }
    }
    let trimmed = out.trim();
    if !trimmed.is_empty() {
        if let Ok(n) = trimmed.parse::<f64>() {
            if n.is_finite() {
                return OblivionTraitValue::Num(n);
            }
        }
    }
    OblivionTraitValue::Str(trimmed.to_string())
}
