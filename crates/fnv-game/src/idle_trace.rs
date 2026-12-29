//! [design] Opt-in IDLE diagnostics. No extra VM events, condition evaluations,
//! save fields or RNG draws. Raw bytes describe the winning input only, not
//! a claim about the meaning of TES4's final DWORD.
use crate::cond::{CondResult, Condition};
use crate::data::GameData;
use crate::game::Game;
use crate::trace::EventKind;
use fnv_esm::{LoadOrder, Schema};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, RefTable};
use serde_json::{json, Value};
use std::collections::HashMap;

pub(crate) struct Metadata {
    winner: String,
    conditions: Vec<Raw>,
}

struct Raw {
    len: usize,
    flags: Option<u8>,
    tail: Option<u32>,
}

impl GameData {
    /// Like `build`, retaining the winning IDLE CTDA layout for diagnostics.
    /// Drain the separate per-game buffer using `Game::take_idle_trace`.
    pub fn build_tracing_idles(lo: &LoadOrder, schema: &Schema, table: FunctionTable, functions: &Value, refs: &RefTable) -> GameData {
        let mut data = Self::build(lo, schema, table, functions, refs);
        let mut metadata = HashMap::new();
        for id in data.idles.keys() {
            let Some(d) = lo.index.get(&id.0).and_then(|defs| defs.last()) else { continue };
            let plugin = d.plugin as usize;
            let record = lo.records[plugin][d.ordinal as usize];
            let Ok(subs) = record.subrecords() else { continue };
            let conditions = subs.iter().filter(|s| s.sig == *b"CTDA").map(|s| Raw {
                len: s.data.len(),
                flags: s.data.first().copied(),
                tail: s.data.get(20..24).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes),
            }).collect();
            metadata.insert(*id, Metadata { winner: lo.plugins[plugin].name.clone(), conditions });
        }
        data.idle_metadata = Some(metadata);
        data
    }
}

#[derive(Default)]
pub(crate) struct IdleTrace {
    next: u64,
    request: Option<(u64, &'static str)>,
    rows: Vec<Value>,
}

#[derive(Clone, Copy)]
pub(crate) struct Binding {
    pub on: Option<FormId>,
    pub self_ref: Option<FormId>,
}

#[derive(Clone, Copy)]
pub(crate) struct Candidate {
    pub binding: Option<Binding>,
    pub idle: FormId,
    pub actor: FormId,
    pub partner: Option<FormId>,
    pub optional: bool,
}

impl Game<'_> {
    /// Drain diagnostic rows regularly while tracing. Not persisted across loads.
    pub fn take_idle_trace(&mut self) -> Vec<Value> {
        self.idle_trace.as_mut().map(|t| std::mem::take(&mut t.rows)).unwrap_or_default()
    }

    /// One request spans the whole walk. Restore the enclosing request even
    /// when an external predicate unwinds through a nested walk.
    pub(crate) fn idle_request_scope<T>(&mut self, source: &'static str, walk: impl FnOnce(&mut Self) -> T) -> T {
        let Some(t) = self.idle_trace.as_mut() else { return walk(self) };
        t.next = t.next.wrapping_add(1);
        let previous = t.request.replace((t.next, source));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| walk(self)));
        if let Some(t) = self.idle_trace.as_mut() { t.request = previous; }
        result.unwrap_or_else(|p| std::panic::resume_unwind(p))
    }

    pub(crate) fn record_idle_condition(&mut self, site: Candidate, index: usize, c: &Condition, result: CondResult, start: usize, label: &str) {
        let origin = self.unclone(site.idle);
        let Some(t) = self.idle_trace.as_mut() else { return };
        let Some((request, source)) = t.request else { return };
        let meta = self.data.idle_metadata.as_ref().and_then(|m| m.get(&origin));
        let raw = meta.and_then(|m| m.conditions.get(index));
        let mut failure = None;
        let mut skipped = false;
        // Only events produced inside this evaluation, including early skips.
        for event in self.events.get(start..).unwrap_or_default() {
            match &event.kind {
                EventKind::CallFailed { unit, opcode, error, .. } if unit == label && *opcode == format!("0x{:04X}", c.opcode()) => failure = Some(error),
                EventKind::Skipped { unit, .. } if unit == label => skipped = true,
                _ => {}
            }
        }
        let run_on = json!(c.run_on);
        t.rows.push(json!({
            "request":request, "source":source, "frame":self.frame, "idle":site.idle.0, "origin":origin.0,
            "winner":meta.map(|m| &m.winner), "index":index, "length":raw.map(|r| r.len),
            "type":raw.and_then(|r| r.flags), "tail":raw.and_then(|r| r.tail),
            "actor":site.actor.0, "partner":site.partner.map(|f| f.0), "optional_target_absent":site.optional,
            "opcode":c.opcode(), "run_on":run_on["on"], "reference":run_on["reference"],
            "on":site.binding.and_then(|b| b.on).map(|f| f.0), "self_ref":site.binding.and_then(|b| b.self_ref).map(|f| f.0), "result":result, "failure":failure, "skipped":skipped
        }));
    }
}
