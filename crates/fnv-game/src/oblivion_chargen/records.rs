//! Winning TES4 chargen inputs. Decode errors are local to the affected form.
use crate::oblivion_magic::{SpellDef, SpellType};
use crate::oblivion_rpg::{BirthsignDef, ClassDef};
use fnv_esm::{LoadOrder, Schema};
use fnv_sim::FormId;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct RaceRecord {
    pub id: FormId,
    pub name: String,
    pub description: String,
    pub attributes: [[u8; 8]; 2],
    pub spells: Vec<FormId>,
}

#[derive(Clone, Debug, Default)]
pub struct ChargenRecords {
    pub races: BTreeMap<FormId, RaceRecord>,
    pub classes: BTreeMap<FormId, ClassDef>,
    pub signs: BTreeMap<FormId, BirthsignDef>,
    bonuses: BTreeMap<FormId, f32>,
    // Non-playable classes still supply skill profiles, but never become menu rows.
    pub(crate) skill_classes: BTreeMap<FormId, ClassDef>,
}

impl ChargenRecords {
    pub fn magicka(&self, spells: &[FormId]) -> f32 {
        spells.iter().filter_map(|id| self.bonuses.get(id)).sum()
    }

    pub(crate) fn load(lo: &LoadOrder, schema: &Schema) -> Self {
        let mut out = Self::default();
        for (&gid, defs) in &lo.index {
            let Some(last) = defs.last() else { continue };
            let pi = last.plugin as usize;
            let rec = lo.records[pi][last.ordinal as usize];
            if rec.header.flags & 0x20 != 0 {
                continue;
            }
            let id = FormId(gid);
            let global = |local| lo.to_global(pi, local);
            match &rec.header.sig {
                b"CLAS" => {
                    if let Ok(class) = ClassDef::from_record(id, rec, schema) {
                        if class.is_playable() && !class.name.is_empty() {
                            out.classes.insert(id, class.clone());
                        }
                        out.skill_classes.insert(id, class);
                    }
                }
                b"BSGN" => {
                    if let Some(sign) = BirthsignDef::from_record(id, rec, schema, global)
                        .ok()
                        .filter(|s| !s.name.is_empty())
                    {
                        out.signs.insert(id, sign);
                    }
                }
                b"RACE" => {
                    let Ok(subs) = rec.subrecords() else { continue };
                    let field =
                        |sig: &[u8; 4]| subs.iter().find(|s| &s.sig == sig).map(|s| &s.data[..]);
                    // [documented] TES4 gameplay schema RACE.DATA playable flag.
                    if !field(b"DATA")
                        .and_then(|d| d.get(32))
                        .is_some_and(|b| b & 1 != 0)
                    {
                        continue;
                    }
                    // [hypothesis] Male then female in AV order. Original GOG GOTY
                    // Deluxe 1.2.0416 generic subrecord probe: equal half sums for
                    // 10/10 playable records vs 2/10 interleaved, invariant last AV.
                    let Some(attr) = field(b"ATTR").filter(|a| a.len() == 16) else {
                        continue;
                    };
                    let text = |sig| fnv_util::text::decode_z(field(sig).unwrap_or_default());
                    let name = text(b"FULL");
                    if name.is_empty() {
                        continue;
                    }
                    let spells = subs
                        .iter()
                        .filter(|s| &s.sig == b"SPLO")
                        .filter_map(|s| {
                            global(u32::from_le_bytes(s.data[..].try_into().ok()?)).map(FormId)
                        })
                        .collect();
                    out.races.insert(
                        id,
                        RaceRecord {
                            id,
                            name,
                            description: text(b"DESC"),
                            attributes: [
                                attr[..8].try_into().unwrap(),
                                attr[8..].try_into().unwrap(),
                            ],
                            spells,
                        },
                    );
                }
                _ => {}
            }
        }
        for &id in out
            .races
            .values()
            .flat_map(|r| &r.spells)
            .chain(out.signs.values().flat_map(|s| &s.spells))
        {
            let Some(last) = lo.index.get(&id.0).and_then(|defs| defs.last()) else {
                continue;
            };
            let rec = lo.records[last.plugin as usize][last.ordinal as usize];
            if &rec.header.sig != b"SPEL" || rec.header.flags & 0x20 != 0 {
                continue;
            }
            if let Some(spell) = SpellDef::from_record(id, rec)
                .ok()
                .filter(|s| s.spell_type == SpellType::Ability)
            {
                out.bonuses.insert(
                    id,
                    spell
                        .effects
                        .iter()
                        .filter(|e| &e.effect_sig == b"FOSP")
                        .map(|e| e.magnitude as f32)
                        .sum(),
                );
            }
        }
        out
    }
}
