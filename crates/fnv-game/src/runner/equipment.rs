//! TES4 inventory requests. Scripted EquipItem has different lock and
//! consumption semantics. Use the same player checks as an inventory click.
use super::{event, json, resolve, EventKind, FormId, Game, Json, Map, Value};
use fnv_sim::{forms::ItemKind, Pick};
use std::collections::BTreeSet;

const PLAYER: FormId = FormId::PLAYER_REF;

fn worn(g: &Game<'_>) -> Result<BTreeSet<FormId>, String> {
    let inv = g.world.inspect_inventory(PLAYER).map_err(|e| e.to_string())?;
    Ok(inv.equipped_iter().collect())
}

pub(super) fn request(g: &mut Game<'_>, name: &str, wear: bool, obs: &mut Map<String, Json>) -> Result<(), String> {
    if !g.is_oblivion()
        || g.loading
        || g.in_menu()
        || g.rest.time_passing()
        || g.controls_locked().into_iter().any(|locked| locked)
        || !g.present(PLAYER)
        || g.is_dead(PLAYER)
        || g.is_out_cold(PLAYER)
        || g.player
            .oblivion
            .as_ref()
            .is_none_or(|pc| !pc.health.is_finite() || pc.health <= 0.)
    {
        return Err("player cannot use inventory now".into());
    }
    let item = resolve(g, name)?;
    let forms = g.world.forms;
    let def = forms.item(item).ok_or("not an inventory item")?;
    if item.0 == 0
        || g.data.form_flags.get(&item).copied().unwrap_or_default() & fnv_esm::raw::record_flags::DELETED != 0
        || !def.listed(true)
        || g.world.effective_non_playable(item)
        || forms
            .get(item)
            .is_none_or(|b| b.name.as_deref().is_none_or(|s| s.trim().is_empty()))
        || (g.world.is_quest_item(item)
            && !g
                .oblivion_scripts
                .show_quest_items_override
                .or(g.player.show_quest_items)
                .unwrap_or(true))
    {
        return Err("item hidden from inventory".into());
    }
    if !matches!(def.kind, ItemKind::Weapon | ItemKind::Armor | ItemKind::Light)
        || (def.kind == ItemKind::Armor && g.world.effective_slots(item).unwrap_or(0) == 0)
    {
        return Err("item is not wearable".into());
    }
    let inv = g.world.inspect_inventory(PLAYER).map_err(|e| e.to_string())?;
    if inv.count(item) <= 0 {
        return Err("item is not carried".into());
    }
    let before: BTreeSet<_> = inv.equipped_iter().collect();
    let changed = before.contains(&item) != wear;
    if changed {
        if wear {
            if g.world
                .equip_check(PLAYER, item, Pick::ANY)
                .map_err(|e| e.to_string())?
            {
                return Err("cannot equip a consumable".into());
            }
            g.world.equip(PLAYER, item).map_err(|e| e.to_string())?;
        } else {
            g.world.unequip_check(PLAYER, item).map_err(|e| e.to_string())?;
            g.world.unequip(PLAYER, item).map_err(|e| e.to_string())?;
        }
        // Freeze the inventory change before callbacks. Scripts own any
        // subsequent changes. Match the live inventory observer's ordering.
        let after = worn(g)?;
        for &old in before.difference(&after) {
            g.item_event(PLAYER, old, event::ON_UNEQUIP, Some(Value::Ref(PLAYER.0)));
        }
        for &new in after.difference(&before) {
            g.emit(EventKind::ItemEquipped {
                actor: PLAYER,
                item: new,
            });
            g.equip_events(PLAYER, new, false);
        }
        g.sync_actor_effects(PLAYER);
        if worn(g)?.contains(&item) != wear {
            return Err("inventory scripts reversed the equipment request".into());
        }
        obs.insert("removed".into(), json!(before.difference(&after).collect::<Vec<_>>()));
    }
    obs.insert("item".into(), json!(item));
    obs.insert("changed".into(), json!(changed));
    obs.insert("equipped".into(), json!(wear));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::{a, ex, le16, script, set, st, unit, var, z};
    use crate::runner::t141s_fixture_given_tests::{sub, tes4_rec as rec, tes4_top as top};
    use crate::runner::{applies_now, parse_action_value, step, GameConfig, GameData, RunState};
    use crate::snapshot_serde::{snapshot_from_slice, snapshot_to_vec};
    use fnv_esm::{LoadOrder, Plugin, Schema};
    use fnv_script::FunctionTable;
    use fnv_sim::{world::EquipLock, FormStore, RefTable, SimConfig, World};

    struct Fixture(GameData, FormStore, RefTable);

    fn fixture(b: u32, label: &str, patch: bool) -> Fixture {
        let table = FunctionTable::builtin().unwrap();
        let header = |master: bool| {
            let mut body = sub(
                b"HEDR",
                [0.8f32.to_le_bytes(), 24u32.to_le_bytes(), 4096u32.to_le_bytes()].concat(),
            );
            if master {
                body.extend(sub(b"MAST", z("Weave.esm")));
                body.extend(sub(b"DATA", vec![0; 8]));
            }
            rec(b"TES4", 0, &body)
        };
        let mut raw = header(false);
        raw.extend(top(
            b"NPC_",
            &rec(b"NPC_", FormId::PLAYER_BASE.0, &sub(b"EDID", z("Player"))),
        ));
        let armor = |i: u32, mask: u32| {
            let mut body = [
                sub(b"EDID", z(&format!("Wear{i}"))),
                sub(b"FULL", z(label)),
                sub(b"BMDT", mask.to_le_bytes().to_vec()),
                sub(b"DATA", vec![0; 14]),
            ]
            .concat();
            if i < 4 {
                body.extend(sub(b"SCRI", (b + 10 + i).to_le_bytes().to_vec()));
            }
            if i == 2 {
                body.extend(sub(b"ENAM", (b + 20).to_le_bytes().to_vec()));
            }
            rec(b"ARMO", b + i, &body)
        };
        let mut pieces = Vec::new();
        for (i, mask) in [4, 8, 12, 16, 32, 0].into_iter().enumerate() {
            pieces.extend(armor(i as u32, mask));
        }
        pieces.extend(armor(6, 1 << 13));
        raw.extend(top(b"ARMO", &pieces));
        let mut light = vec![0; 32];
        light[12] = 2;
        let body = [sub(b"EDID", z("Lantern")), sub(b"FULL", z(label)), sub(b"DATA", light)].concat();
        raw.extend(top(b"LIGH", &rec(b"LIGH", b + 7, &body)));
        let mut scripts = Vec::new();
        for i in 0..4 {
            let mark = |n: &str| set(var(b's', 1), ex(&[a(n)]));
            let mut on = mark("1");
            if i == 3 {
                // The item refuses to stay worn via a real player.UnequipItem.
                on.extend(le16(0x1c));
                on.extend(le16(1));
                on.extend(st(
                    table.by_name("unequipitem").unwrap(),
                    &[le16(1), var(b'r', 2)].concat(),
                ));
            }
            let code = script(&[(event::ON_EQUIP, None, on), (event::ON_UNEQUIP, None, mark("2"))]);
            let mut body = sub(b"EDID", z(&format!("Pin{i}")));
            for s in unit(0, &code, &[(1, "marker", 1)], &[PLAYER.0, b + i]) {
                body.extend(sub(&s.sig, s.data));
            }
            scripts.extend(rec(b"SCPT", b + 10 + i, &body));
        }
        raw.extend(top(b"SCPT", &scripts));
        let mut effect = [0; 24];
        effect[..4].copy_from_slice(b"FOAT");
        effect[4] = 3;
        let ench = [
            sub(b"EDID", z("Stitch")),
            sub(b"ENIT", [3u32.to_le_bytes().to_vec(), vec![0; 12]].concat()),
            sub(b"EFID", b"FOAT".to_vec()),
            sub(b"EFIT", effect.to_vec()),
        ]
        .concat();
        raw.extend(top(b"ENCH", &rec(b"ENCH", b + 20, &ench)));
        let mgef = [sub(b"EDID", z("FOAT")), sub(b"DATA", vec![0; 64])].concat();
        raw.extend(top(b"MGEF", &rec(b"MGEF", b + 21, &mgef)));
        for (i, tag) in [b"BOOK", b"AMMO", b"ALCH", b"MISC", b"WEAP", b"WEAP"]
            .into_iter()
            .enumerate()
        {
            let body = [
                sub(b"EDID", z(&format!("Other{i}"))),
                sub(b"FULL", z(label)),
                sub(b"DATA", vec![0; 30]),
            ]
            .concat();
            raw.extend(top(tag, &rec(tag, b + 30 + i as u32, &body)));
        }
        let mut plugins = vec![Plugin::parse(&raw, "Weave.esm".into()).unwrap()];
        if patch {
            let mut bytes = header(true);
            bytes.extend(top(b"ARMO", &armor(2, 4)));
            plugins.push(Plugin::parse(&bytes, "Lining.esp".into()).unwrap());
        }
        let lo = LoadOrder::new(&plugins).unwrap();
        let schema =
            Schema::load_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/oblivion")).unwrap();
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let data = GameData::build(
            &lo,
            &schema,
            table,
            &serde_json::from_str(fnv_script::table::FUNCTIONS_JSON).unwrap(),
            &refs,
        );
        Fixture(data, forms, refs)
    }

    fn game(f: &Fixture, b: u32) -> Game<'_> {
        let mut g = Game::new(
            &f.0,
            World::new(&f.1, &f.2, SimConfig::default()),
            GameConfig::default(),
        );
        for i in (0..8).chain(30..36) {
            g.world.add_item(PLAYER, FormId(b + i), 2).unwrap();
        }
        g
    }

    fn cold<'a>(f: &'a Fixture, g: &Game<'_>) -> Game<'a> {
        let snap = snapshot_from_slice(&snapshot_to_vec(&g.checked_snapshot().unwrap()).unwrap()).unwrap();
        let world = World::restore(&f.1, &f.2, &snap.sim).unwrap();
        Game::restore(&f.0, world, GameConfig::default(), &snap).unwrap()
    }

    fn act(g: &mut Game<'_>, item: &str, wear: bool) -> Result<(), String> {
        let op = if wear { "equip_item" } else { "unequip_item" };
        let action = parse_action_value(&json!({"op":op,"item":item})).unwrap();
        assert!(!applies_now(&action));
        step(g, &mut RunState::default(), &action).map(|_| ())
    }

    fn unchanged(g: &mut Game<'_>, item: &str, wear: bool, ok: bool) {
        let before = snapshot_to_vec(&g.snapshot()).unwrap();
        let events = g.events.len();
        let result = act(g, item, wear);
        assert_eq!(result.is_ok(), ok, "{item} {result:?}");
        assert_eq!(events, g.events.len());
        assert!(before == snapshot_to_vec(&g.snapshot()).unwrap());
    }

    #[test]
    fn equip104_sorted_swap_override_worn_enchantment_and_cold_reload() {
        for (b, name, patch) in [
            (4800, "Cloth", false),
            (4800, "Tissu", false),
            (8500, "Tissu", false),
            (8500, "Tissu", true),
        ] {
            let f = fixture(b, name, patch);
            let mut g = game(&f, b);
            let item = FormId(b + 2);
            let count = |g: &Game<'_>| {
                g.effects
                    .iter()
                    .filter(|e| e.worn == Some(item) && e.source == FormId(b + 20))
                    .count()
            };
            for label in ["Wear1", "Wear0", "Wear4"] {
                act(&mut g, label, true).unwrap();
            }
            g.events.clear();
            act(&mut g, "Wear2", true).unwrap();
            let blocks: Vec<_> = g
                .events
                .iter()
                .filter_map(|e| match &e.kind {
                    EventKind::BlockRun {
                        unit,
                        block,
                        on: Some(PLAYER),
                    } => Some((unit.clone(), block.clone())),
                    _ => None,
                })
                .collect();
            assert_eq!(blocks.len(), if patch { 2 } else { 3 }, "{blocks:?}");
            assert!(blocks[0].0.ends_with(&format!("{:08X}", b + 10)), "{blocks:?}");
            if !patch {
                assert!(blocks[1].0.ends_with(&format!("{:08X}", b + 11)));
            }
            assert!(blocks.last().unwrap().1.eq_ignore_ascii_case("onequip"));
            assert_eq!(
                g.events
                    .iter()
                    .filter(|e| matches!(e.kind, EventKind::ItemEquipped { .. }))
                    .count(),
                1
            );
            assert_eq!(worn(&g).unwrap().contains(&FormId(b + 1)), patch);
            assert!(worn(&g).unwrap().contains(&FormId(b + 4)));
            assert_eq!(count(&g), 1);
            unchanged(&mut g, "Wear2", true, true);
            let mut g = cold(&f, &g);
            let key = crate::game::InstKey::Item { holder: PLAYER, item };
            assert_eq!(g.instances[&key].vars[&1].num(), 1.);
            g.sync_actor_effects(PLAYER);
            assert_eq!(count(&g), 1);
            assert_eq!(g.world.item_count(PLAYER, item).unwrap(), 2);
            act(&mut g, "Wear2", false).unwrap();
            assert_eq!(count(&g), 0);
            unchanged(&mut g, "Wear2", false, true);
            let mut g = cold(&f, &g);
            assert_eq!(count(&g), 0);
            assert!(!worn(&g).unwrap().contains(&item));
            assert_eq!(g.instances[&key].vars[&1].num(), 2.);
            act(&mut g, "Wear2", true).unwrap();
            act(&mut g, "Wear0", true).unwrap();
            assert_eq!(count(&g), 0);
        }
    }

    #[test]
    fn equip104_reversals_locks_and_refusals() {
        let b = 6700;
        let mut f = fixture(b, "Vest", false);
        f.0.form_flags
            .insert(FormId(b + 4), fnv_esm::raw::record_flags::DELETED);
        let mut g = game(&f, b);
        for item in ["Missing", "Wear4", "Wear5", "Other0", "Other1", "Other2", "Other3"] {
            for wear in [false, true] {
                unchanged(&mut g, item, wear, false);
            }
        }
        act(&mut g, "Wear6", true).unwrap();
        act(&mut g, "Lantern", true).unwrap();
        assert_eq!(worn(&g).unwrap(), BTreeSet::from([FormId(b + 7)]));
        act(&mut g, "Wear6", true).unwrap();
        assert_eq!(worn(&g).unwrap(), BTreeSet::from([FormId(b + 6)]));
        act(&mut g, "Wear6", false).unwrap();
        for label in ["Other4", "Other5"] {
            act(&mut g, label, true).unwrap();
        }
        assert_eq!(worn(&g).unwrap(), BTreeSet::from([FormId(b + 35)]));
        assert_eq!(
            act(&mut g, "Wear3", true).unwrap_err(),
            "inventory scripts reversed the equipment request"
        );
        assert!(!worn(&g).unwrap().contains(&FormId(b + 3)));
        act(&mut g, "Wear0", true).unwrap();
        g.world
            .lock_equip(PLAYER, FormId(b), Some(EquipLock::NoUnequip))
            .unwrap();
        unchanged(&mut g, "Wear0", false, false);
        unchanged(&mut g, "Wear2", true, false);
        g.world
            .lock_equip(PLAYER, FormId(b + 1), Some(EquipLock::NoEquip))
            .unwrap();
        unchanged(&mut g, "Wear1", true, false);
        g.world.set_quest_object(FormId(b), true);
        g.oblivion_scripts.show_quest_items_override = Some(false);
        unchanged(&mut g, "Wear0", true, false);
        g.oblivion_scripts.show_quest_items_override = None;
        g.world.mutate_item_override(FormId(b), |o| o.non_playable = Some(true));
        unchanged(&mut g, "Wear0", true, false);
        g.world.mutate_item_override(FormId(b), |o| o.non_playable = None);
        g.world.remove_item(PLAYER, FormId(b + 2), 2).unwrap();
        unchanged(&mut g, "Wear2", false, false);
        unchanged(&mut g, "Wear2", true, false);
        g.world.remove_item(PLAYER, FormId(b + 34), 2).unwrap();
        g.world
            .add_item_extra(
                PLAYER,
                FormId(b + 34),
                1,
                fnv_sim::inventory::Extra {
                    condition: Some(0.),
                    ..Default::default()
                },
            )
            .unwrap();
        unchanged(&mut g, "Other4", true, false);
        g.extra.entry(PLAYER).or_default().unconscious = true;
        unchanged(&mut g, "Wear0", true, false);
        g.extra.entry(PLAYER).or_default().unconscious = false;
        g.dialogue = Some(serde_json::from_value(json!({"actor":PLAYER})).unwrap());
        unchanged(&mut g, "Wear0", true, false);
        g.dialogue = None;
        g.open_menu(1008);
        unchanged(&mut g, "Wear0", true, false);
        g.close_menu();
        g.loading = true;
        unchanged(&mut g, "Wear1", false, false);
        g.loading = false;
        g.player.controls_disabled[1] = true;
        unchanged(&mut g, "Wear0", true, false);
        g.player.controls_disabled[1] = false;
        g.player.oblivion.as_mut().unwrap().health = 0.;
        unchanged(&mut g, "Wear0", true, false);
    }
}
