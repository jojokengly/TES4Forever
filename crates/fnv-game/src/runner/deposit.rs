//! TES4 single-row storage. Only an opened container can receive the
//! adjacent input. The item selector never names a destination.
use super::{resolve, EventKind, FormId, Game, CONTAINER_MENU};
use crate::crime::Ownership;
use fnv_sim::{forms::ItemKind, Pick};

const PLAYER: FormId = FormId::PLAYER_REF;

pub(super) struct Deposit {
    container: FormId,
    opened: usize,
    receiver: Receiver,
}

#[derive(PartialEq)]
enum Receiver {
    Container,
    Corpse {
        base: FormId,
        actor: FormId,
        cell: FormId,
        player_pos: [f32; 3],
        body_pos: [f32; 3],
        rolls: u32,
    },
}

impl Deposit {
    pub(super) fn open(
        g: &mut Game,
        requested: FormId,
        reference: FormId,
        container: FormId,
    ) -> Option<Self> {
        let receiver = receiver(g, container)?;
        // A script may open a remote chest, but a corpse requires a direct
        // player opening. Ash piles and other redirects cannot confer it.
        if g.in_menu()
            || (receiver != Receiver::Container
                && (requested != reference || reference != container))
        {
            return None;
        }
        let opened = g.events.len();
        g.open_menu(CONTAINER_MENU);
        Some(Self {
            container,
            opened,
            receiver,
        })
    }

    fn replaced(&self, g: &Game) -> bool {
        g.events[self.opened..]
            .iter()
            .skip(1)
            .any(|e| match &e.kind {
                EventKind::MenuOpened { menu } => *menu == CONTAINER_MENU,
                EventKind::Activated {
                    by,
                    outcome: Some(v),
                    ..
                } => *by == PLAYER && v["result"] == super::OPENED_CONTAINER,
                _ => false,
            })
    }

    pub(super) fn finish(self, g: &mut Game, name: &str, count: i32) -> Result<FormId, String> {
        let dest = self.container;
        let result = if g.menu == Some(CONTAINER_MENU)
            && g.dialogue.is_none()
            && !self.replaced(g)
            && receiver(g, dest).as_ref() == Some(&self.receiver)
        {
            transfer(g, dest, name, count)
        } else {
            Err("container is no longer open".into())
        };
        // OnOpen or OnAdd may have installed a different menu.
        if !self.replaced(g) {
            g.engine_menu_closed(CONTAINER_MENU);
        }
        g.queue_ref_event(dest, super::event::ON_CLOSE, Some(PLAYER));
        result
    }
}

fn receiver(g: &Game, dest: FormId) -> Option<Receiver> {
    use crate::{awareness::position, functions::base_of};
    if !g.is_oblivion()
        || g.loading
        || g.is_dead(PLAYER)
        || !g.present(dest)
        || g.activation_refused(dest)
        || g.world.lock_of(dest).is_some_and(|l| l.locked)
    {
        return None;
    }
    let base = base_of(g, dest)?;
    if g.data.sig(base) == Some(*b"CONT") {
        return Some(Receiver::Container);
    }
    // Default activation also exposes inventories for living knocked-down actors.
    let state = g.extra.get(&dest)?;
    if dest == PLAYER
        || !state.dead
        || state.ash_pile.is_some()
        || g.culled(dest)
        || g.ash_pile_source(dest).is_some()
    {
        return None;
    }
    let actor = match &g.data.sig(base)? {
        b"NPC_" | b"CREA" => base,
        b"LVLC" | b"LVLN" => {
            g.leveled_spawn(base, g.pick_seed(dest), g.leveled_at(dest))?
                .0
        }
        _ => return None,
    };
    let cell = g.cell_of(dest)?;
    let player_pos = position(g, PLAYER)?;
    let body_pos = position(g, dest)?;
    // Match headless hand reach for locks and furniture in this scene.
    let distance = (0..3)
        .map(|i| (player_pos[i] - body_pos[i]).powi(2))
        .sum::<f32>();
    if !g.loaded_cells.contains(&cell)
        || g.cell_of(PLAYER) != Some(cell)
        || !distance.is_finite()
        || distance > 150.0 * 150.0
    {
        return None;
    }
    Some(Receiver::Corpse {
        base,
        actor,
        cell,
        player_pos,
        body_pos,
        rolls: g.rolls(dest),
    })
}

/// Resolve a single visible player row before any inventory mutation.
pub(super) fn player_row(g: &Game, name: &str, count: i32) -> Result<(FormId, Pick), String> {
    let item = resolve(g, name)?;
    let forms = g.world.forms;
    let def = forms.item(item).ok_or("missing inventory item")?;
    // Same listing and row identity as nvf-play menu::model. Quest flags
    // restrict dropping and bulk transfer, not this single storage action.
    if !def.listed(true)
        || forms
            .get(item)
            .is_none_or(|b| b.name.as_deref().is_none_or(|s| s.trim().is_empty()))
    {
        return Err("item is not listed".into());
    }
    if count <= 0 || g.world.equip_lock(PLAYER, item).is_some() {
        return Err("invalid count or protected item".into());
    }
    let inv = g
        .world
        .inspect_inventory(PLAYER)
        .map_err(|e| e.to_string())?;
    Ok((item, row(g, inv, item, def.kind, count)?))
}

fn transfer(g: &mut Game, dest: FormId, name: &str, count: i32) -> Result<FormId, String> {
    let (item, pick) = player_row(g, name, count)?;
    let held = g.world.item_count(dest, item).map_err(|e| e.to_string())?;
    if held.checked_add(count).is_none() {
        return Err("container stack is full".into());
    }
    let moved = g
        .world
        .transfer_at(PLAYER, dest, item, count, pick)
        .map_err(|e| e.to_string())?;
    if moved != count {
        return Err("incomplete container transfer".into());
    }
    g.transferred_item_events(PLAYER, dest, item, moved);
    Ok(item)
}

// A form-only selector must uniquely identify its transferable stack.
// Choosing a group by enumeration order would lose ownership or wear.
fn row(
    g: &Game,
    inv: &fnv_sim::Inventory,
    item: FormId,
    kind: ItemKind,
    count: i32,
) -> Result<Pick, String> {
    let mut groups = inv.groups().filter(|(id, _, _)| *id == item);
    let (_, extra, units) = groups.next().ok_or("player does not carry item")?;
    if groups.next().is_some() || extra.live || extra.equipped || count > units {
        return Err("ambiguous, unavailable or insufficient stack".into());
    }
    if extra.owner.is_some_and(|owner| {
        !g.counts_as_owner(
            PLAYER,
            &Ownership {
                owner,
                rank: None,
                from_cell: false,
            },
        )
    }) {
        return Err("item is not player owned".into());
    }
    let condition =
        matches!(kind, ItemKind::Weapon | ItemKind::Armor).then(|| extra.condition_or_whole());
    let pick = Pick::row(condition, extra.mods);
    if inv.count_at(item, pick) < count {
        return Err("insufficient row count".into());
    }
    Ok(pick)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combat_style_session_tests::{fixture, game};
    use fnv_sim::{inventory::Extra, Inventory};

    #[test]
    fn putitem_99b_refuses_unsafe_and_ambiguous_groups() {
        let f = fixture();
        let g = game(&f);
        let item = FormId(0x900);
        let select = |inv: &Inventory| row(&g, inv, item, ItemKind::Weapon, 1);
        for extra in [
            Extra {
                live: true,
                ..Default::default()
            },
            Extra {
                equipped: true,
                ..Default::default()
            },
            Extra {
                owner: Some(FormId(0x930)),
                ..Default::default()
            },
        ] {
            let mut inv = Inventory::default();
            inv.add_extra(item, 1, extra);
            assert!(select(&inv).is_err());
        }
        let mut inv = Inventory::default();
        inv.add_extra(
            item,
            1,
            Extra {
                condition: Some(0.5),
                owner: Some(PLAYER),
                ..Default::default()
            },
        );
        assert_eq!(inv.count_at(item, select(&inv).unwrap()), 1);
        inv.add_extra(item, 1, Extra::default());
        assert!(select(&inv).is_err());
    }

    #[test]
    fn putitem_99b_does_not_close_replacement_menu() {
        let f = fixture();
        for code in [CONTAINER_MENU, crate::game::menus::BARTER] {
            let mut g = game(&f);
            let pending = Deposit {
                container: FormId(0x912),
                receiver: Receiver::Container,
                opened: g.events.len(),
            };
            g.open_menu(CONTAINER_MENU);
            g.close_menu();
            g.open_menu(code);
            assert!(pending.finish(&mut g, "unknown", 1).is_err());
            assert_eq!(g.menu, Some(code));
        }
    }
}
