//! Classic TES4 zero-receiver calls. The same opcode can end a quest
//! GameMode pass yet leave an object block running.
use super::{event, Arg, ArgValue, BlockOrigin, Exec, FormId, InstKey, RefIndex, RefSlot, Value, VarType};
use fnv_script::{
    ir::Call,
    vm::{ClassicAction, ClassicSite},
};

fn zero(v: Value) -> bool {
    matches!(v, Value::Ref(0)) || matches!(v, Value::Num(n) if n == 0.0)
}

impl Exec<'_, '_> {
    fn declared_ref(&self, slot: RefIndex) -> Option<u16> {
        let unit = &self.unit.unit;
        let RefSlot::Local(index) = unit.slot(slot)? else {
            return None;
        };
        if index == 0 || unit.var(index)?.ty != VarType::FloatOrRef {
            return None;
        }
        u16::try_from(index).ok()
    }

    fn valid_form(&self, slot: RefIndex, id: FormId, sig: [u8; 4]) -> bool {
        id.0 != 0
            && self.unit.unit.slot(slot) == Some(RefSlot::Form(id.0))
            && self.game.data.sig(id) == Some(sig)
            && self
                .game
                .data
                .form_flags
                .get(&id)
                .is_none_or(|f| f & fnv_esm::raw::record_flags::DELETED == 0)
    }

    fn player_operand(&self, slot: RefIndex, id: FormId) -> bool {
        let deleted = fnv_esm::raw::record_flags::DELETED;
        // The engine player need not have a placed ACHR.
        id == FormId::PLAYER_REF
            && self.unit.unit.slot(slot) == Some(RefSlot::Form(id.0))
            && self.game.data.sig(FormId::PLAYER_BASE) == Some(*b"NPC_")
            && self
                .game
                .data
                .form_flags
                .get(&FormId::PLAYER_BASE)
                .is_none_or(|flags| flags & deleted == 0)
            && self
                .game
                .world
                .placed
                .get(id)
                .is_none_or(|p| p.base == FormId::PLAYER_BASE && p.flags & deleted == 0)
            && self
                .game
                .world
                .peek(id)
                .is_none_or(|s| s.base == FormId::PLAYER_BASE && !s.deleted())
    }

    pub(super) fn empty_local_call(
        &self,
        site: ClassicSite,
        call: &Call,
        receiver: Value,
        args: &[ArgValue],
    ) -> ClassicAction {
        use ClassicAction::{Dispatch, Return, Zero};
        use ClassicSite::{Expression, Statement};
        if !zero(receiver) || !self.unit.unit.has_scda {
            return Dispatch;
        }
        let Some(local) = call.on.and_then(|r| self.declared_ref(r)) else {
            return Dispatch;
        };

        // run_blocks supplies the event only to its direct Exec. Recheck
        // ownership at the call: earlier statements can replace a script.
        let object = match self.origin {
            Some(BlockOrigin::QuestGameMode) => None,
            Some(BlockOrigin::Object(ev)) => {
                let Some(InstKey::Ref { reference }) = self.inst_key() else {
                    return Dispatch;
                };
                if self.ctx.self_ref != Some(reference)
                    || !self.game.present(reference)
                    || !self
                        .game
                        .ref_script(reference)
                        .and_then(|id| self.game.data.enabled_script(id))
                        .is_some_and(|unit| std::ptr::eq(unit, self.unit))
                {
                    return Dispatch;
                }
                Some((ev, reference))
            }
            _ => return Dispatch,
        };
        let gm = object.is_some_and(|(ev, _)| ev == event::GAME_MODE);
        let load = object.is_some_and(|(ev, _)| ev == event::ON_LOAD);
        let quest = object.is_none();
        // [observed] GOG 1.2.0416 independent scalar markers. Only
        // measured events and operand shapes qualify. A zero answer
        // skips dispatch; Return ends only this invocation.
        let statement = if quest { Return } else { Zero };
        match (site, call.opcode, call.args.as_slice(), args) {
            (Expression, 0x1116 | 0x1113, [], []) if quest => Zero,
            (Expression, 0x1113, [], []) if load => Zero,
            (Statement, 0x1064, [], []) if gm || load || quest => statement,
            // Object Disable was measured on an unset numeric slot only.
            // A typed null returned by GetParentRef retains its diagnostic.
            (Statement, 0x1022, [], []) if gm && matches!(receiver, Value::Num(0.0)) => Zero,
            (Statement, 0x1022, [], []) if quest => Return,
            (Statement, 0x105E, [], []) if gm || quest => statement,
            (Statement, 0x100F, [Arg::Enum(av), Arg::Int(_)], _)
                if quest && crate::oblivion_systems::wire_av_code_for_op(call.opcode, *av).is_some() =>
            {
                Return
            }
            (Statement, 0x10EC, [Arg::Int(0)], _) if gm => Zero,
            (Statement, 0x10EC, [Arg::Int(0 | 1)], _) if quest => Return,
            (Statement, 0x1013, [Arg::Enum(3), Arg::Int(1)], _) if gm => Zero,
            (Statement, 0x100D, [Arg::Ref(slot), Arg::Int(1)], [ArgValue::Value(by), _])
                if self.declared_ref(*slot).is_some_and(|index| index != local) =>
            {
                match object {
                    Some((event::GAME_MODE, _)) if zero(*by) => Return,
                    Some((event::ON_ACTIVATE, r)) if *by == Value::Ref(r.0) => Zero,
                    _ => Dispatch,
                }
            }
            (Statement, 0x1052, [Arg::Ref(slot), Arg::Int(1)], [ArgValue::Value(Value::Ref(id)), _])
                if (gm || quest) && self.valid_form(*slot, FormId(*id), *b"MISC") =>
            {
                statement
            }
            (_, _, [Arg::Ref(slot)], [ArgValue::Value(Value::Ref(raw))]) => {
                let id = FormId(*raw);
                match (site, call.opcode) {
                    (Expression, 0x1088) if (gm || quest) && self.player_operand(*slot, id) => Zero,
                    (Expression, 0x1116) if gm && self.valid_form(*slot, id, *b"FACT") => Zero,
                    (Statement, 0x1124) if gm && self.valid_form(*slot, id, *b"MGEF") => Zero,
                    (Statement, 0x1097) if (gm || quest) && self.valid_form(*slot, id, *b"PACK") => statement,
                    (Statement, 0x101C) if (gm || load || quest) && self.valid_form(*slot, id, *b"SPEL") => statement,
                    (Statement, 0x1016) if (gm || quest) && self.player_operand(*slot, id) => statement,
                    (Statement, 0x100D) if quest && self.player_operand(*slot, id) => Return,
                    _ => Dispatch,
                }
            }
            _ => Dispatch,
        }
    }
}
