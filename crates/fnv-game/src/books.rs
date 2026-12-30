//! Skill books (docs/spec-notes/skill-books.md): an actor reads a book whose BOOK DATA
//! "Skill" names a skill (`fnv_sim::forms::Item::teaches`), and the skill's permanent
//! value rises by the book's points, which the perks' Adjust Book Skill Points entry
//! point (11, Comprehension) changes; the player's reading counts in Books Read.
//!
//! Taking the book out of the inventory is the caller's: the inventory menu's use and
//! EquipItem (`fnv_sim::World::equip_at` uses a skill book up).

use crate::functions::actor as fa;
use crate::game::Game;
use crate::trace::EventKind;
use fnv_sim::FormId;

/// The points a book gives before the perks when the masters carry no setting
/// [hypothesis: the masters' `fBookPerkBonus` is 3.0, skill-books.md §3].
pub const DEFAULT_BOOK_POINTS: f64 = 3.0;

/// The skills' top: no book raises a skill's permanent value past it (`levelup::SKILL_MAX`)
/// [hypothesis, skill-books.md §3].
const SKILL_MAX: f64 = crate::levelup::SKILL_MAX as f64;

/// What reading one book did.
#[derive(Debug, Clone, PartialEq)]
pub struct BookRead {
    pub book: FormId,
    /// The skill's actor value code.
    pub skill: u16,
    /// The points the book was worth after the perks (before the skills' top).
    pub worth: f64,
    /// The points the skill's permanent value rose by.
    pub points: f64,
    /// The skill's current value before and after.
    pub before: f64,
    pub after: f64,
    /// Perks whose entry point 11 changed the points.
    pub perks: Vec<FormId>,
}

/// The points a book raises a skill whose permanent value is `permanent` by, given the
/// points it is worth: never past the top, never below 0, whole points [hypothesis].
pub fn points_given(worth: f64, permanent: f64) -> f64 {
    worth.trunc().min(SKILL_MAX - permanent).max(0.0)
}

impl Game<'_> {
    /// The skill `book` teaches, if it is a skill book.
    pub fn book_skill(&self, book: FormId) -> Option<u16> {
        self.world.forms.item(book).and_then(|it| it.teaches)
    }

    /// The player's No Skill Books Above 100 tweak: whether reading `book` is refused, as
    /// the skill it teaches is already at the top for good [design: docs/design/tweaks.md].
    pub fn book_refused(&mut self, book: FormId) -> bool {
        if !self.tweaks.no_skill_books_at_max {
            return false;
        }
        let Some(skill) = self.book_skill(book) else { return false };
        fa::permanent_value(self, FormId::PLAYER_REF, skill).is_ok_and(|v| v >= SKILL_MAX)
    }

    /// `actor` reads the skill book `book` (already taken from its inventory, or never
    /// held): the skill's permanent modifier rises (ModActorValue's pool, as the GECK
    /// wiki's "Permanent Pool" names skill books for), and the player's Books Read
    /// counts one. `None` when the book teaches no skill.
    pub fn read_book(&mut self, actor: FormId, book: FormId) -> Option<BookRead> {
        let skill = self.book_skill(book)?;
        let base = self.world.setting_f32("fBookPerkBonus").map_or(DEFAULT_BOOK_POINTS, f64::from);
        let (worth, by) = self.entry_point(actor, crate::perks::ADJUST_BOOK_SKILL_POINTS, base);
        let perks: Vec<FormId> = by.iter().map(|a| a.perk).collect();
        let before = fa::actor_value(self, actor, skill).unwrap_or(0.0);
        let permanent = fa::permanent_value(self, actor, skill).unwrap_or(0.0);
        let points = points_given(worth, permanent);
        if points != 0.0 {
            let _ = fa::add_modifier(self, actor, skill, points);
        }
        let after = fa::actor_value(self, actor, skill).unwrap_or(before);
        if actor == FormId::PLAYER_REF {
            self.count_stat(crate::misc_stats::BOOKS_READ, 1.0);
        }
        self.emit(EventKind::BookRead { actor, book, skill, points, value: after, perks: perks.clone() });
        if actor == FormId::PLAYER_REF && self.handled("showoff:onreadbook") {
            self.dispatch_event("ShowOff:OnReadBook", vec![fnv_script::vm::XVal::Ref(book.0)], Some(actor));
        }
        Some(BookRead { book, skill, worth, points, before, after, perks })
    }
}

impl Game<'_> {
    /// Read an owned TES4 book without consuming it or equipping a weapon.
    /// The menu supplies the default action. A TES4 skill book grants its `+1`
    /// skill increase once per canonical `BOOK` form (persisted across save/load)
    /// without removing the book [documented: UESP Oblivion:Skill Books].
    /// OnEquip sees the holder's real inventory instance and can close the menu
    /// or replace it with a prompt.
    pub fn read_inventory_book(&mut self, book: FormId) -> Result<(), String> {
        self.inventory_reader(book, false)?;
        self.equip_events(FormId::PLAYER_REF, book, false);
        Ok(())
    }

    pub(crate) fn readable_copy(&mut self, book: FormId, slot: i32) -> bool {
        let base = self.unclone(book);
        self.is_oblivion()
            && !self.is_dead(FormId::PLAYER_REF)
            && slot >= 0
            && !self.data.book_enchantments.contains_key(&base)
            && !self.data.form_flags.get(&base).is_some_and(|flags| flags & fnv_esm::raw::record_flags::DELETED != 0)
            && self.data.book_def(base).is_some()
            && self.world.item_count(FormId::PLAYER_REF, book).unwrap_or(0) > slot
    }

    /// A message queued *after* the OnAdd request stays underneath the
    /// reader. The item's default action does not equip it a second time.
    pub(crate) fn inventory_reader(&mut self, book: FormId, from_add: bool) -> Result<(), String> {
        if !self.readable_copy(book, 0) {
            return Err("reading requires an owned, non-enchanted TES4 book".into());
        }
        if self.open_book.is_some() || (!from_add && self.front_box().is_some())
            || !self.show_book_menu(book, None, false)
        {
            return Err("book reader unavailable".into());
        }
        self.apply_oblivion_skill_book_once(self.unclone(book));
        Ok(())
    }

    fn apply_oblivion_skill_book_once(&mut self, book: FormId) {
        use crate::oblivion_rpg::{OblivionCharacterState, OblivionSkill, BASE_SKILL_MAX};
        let Some(skill_code) = self.book_skill(book) else {
            return;
        };
        let Some(offset) = skill_code.checked_sub(OblivionSkill::FIRST_AV) else {
            return;
        };
        let Some(&skill) = OblivionSkill::ALL.get(usize::from(offset)) else {
            return;
        };
        let canonical = self.unclone(book);
        if !self.oblivion_scripts.read_skill_books.insert(canonical) {
            return;
        }
        let obl = self.player.oblivion.get_or_insert_with(OblivionCharacterState::default);
        let idx = skill.index();
        let before = obl.skills[idx];
        let after = before.saturating_add(1).min(BASE_SKILL_MAX);
        let gained = f64::from(after.saturating_sub(before));
        obl.skills[idx] = after;
        if gained > 0.0 {
            let gov = skill.governing_attribute().index();
            obl.level_attr_skill_ups[gov] = obl.level_attr_skill_ups[gov].saturating_add(1);
            if obl.is_major_skill(skill) {
                obl.major_skill_ups_since_level = obl.major_skill_ups_since_level.saturating_add(1);
            }
        }
        self.count_stat(crate::misc_stats::BOOKS_READ, 1.0);
        self.emit(EventKind::BookRead {
            actor: FormId::PLAYER_REF,
            book: canonical,
            skill: skill_code,
            points: gained,
            value: f64::from(after),
            perks: Vec::new(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_stop_at_the_top() {
        assert_eq!(points_given(3.0, 15.0), 3.0);
        assert_eq!(points_given(4.0, 15.0), 4.0, "Comprehension's Add 1");
        assert_eq!(points_given(4.0, 98.0), 2.0);
        assert_eq!(points_given(3.0, 100.0), 0.0);
        assert_eq!(points_given(3.0, 120.0), 0.0, "never takes away");
        assert_eq!(points_given(3.9, 10.0), 3.0, "whole points");
    }
}
