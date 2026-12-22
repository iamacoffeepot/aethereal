//! Typed, schema-evolution-aware dispatch for host-side journal [`Entry`] consumers (ADR-0063).
//!
//! Mirroring `#[view]` / `#[reactor]` `#[on]` handlers in `aethereal-bloomery-reactor`, host-side journal readers use
//! [`Entry::dispatch`] instead of matching `entry.kind_key` manually. Every `.on(|ev: E| ...)` handler requires
//! `E: Evolve<Journaled>`: exact [`KindId`] matches take the direct decode fast path, while prior layouts under the
//! same [`KindKey`](aethereal_data::KindKey) evolve via [`NamedSchema`] + `schemas` (or report
//! [`DispatchOutcome::NeedsSchema`] so the caller can fetch and cache the schema via `Journal::ReadSchema`).

use crate::{Entry, Journaled};
use aethereal_data::{
    Budget, Decode, DecodeError, Evolve, EvolveError, Kind, KindId, NamedSchema, Reader, SchemaNodes,
};
use alloc::collections::BTreeMap;

/// Outcome of dispatching one journal [`Entry`] through [`EntryDispatch`].
#[derive(Debug, PartialEq, Eq)]
pub enum DispatchOutcome<R> {
    /// No registered handler matched `entry.kind_key`.
    Unmatched,
    /// A handler matched, decoded (or evolved) the event, and produced `R`.
    Handled(R),
    /// A handler matched `entry.kind_key` with a prior `KindId` whose schema is not yet cached.
    NeedsSchema(KindId),
    /// A handler matched `entry.kind_key`, but decoding or evolving the payload failed.
    Fault(EvolveError),
}

impl<R> DispatchOutcome<R> {
    /// Returns the handler's output when [`Self::Handled`], or `None` otherwise.
    #[must_use]
    pub fn into_handled(self) -> Option<R> {
        match self {
            Self::Handled(value) => Some(value),
            Self::Unmatched | Self::NeedsSchema(_) | Self::Fault(_) => None,
        }
    }

    /// Returns the missing schema `KindId` when [`Self::NeedsSchema`].
    #[must_use]
    pub const fn needs_schema(&self) -> Option<KindId> {
        match self {
            Self::NeedsSchema(kind_id) => Some(*kind_id),
            Self::Unmatched | Self::Handled(_) | Self::Fault(_) => None,
        }
    }
}

/// Chainable typed dispatcher over a single journal [`Entry`] backed by a `KindId -> SchemaNodes` cache (ADR-0063).
pub struct EntryDispatch<'a, R = ()> {
    entry: &'a Entry,
    schemas: &'a BTreeMap<KindId, SchemaNodes>,
    outcome: DispatchOutcome<R>,
}

impl<'a, R> EntryDispatch<'a, R> {
    /// Starts dispatching `entry`, consulting `schemas` whenever an entry carries a prior layout `KindId`.
    #[must_use]
    pub const fn new(entry: &'a Entry, schemas: &'a BTreeMap<KindId, SchemaNodes>) -> Self {
        Self { entry, schemas, outcome: DispatchOutcome::Unmatched }
    }

    /// Dispatches `entry` to `handler` when `entry.kind_key == E::KEY`, decoding directly on an exact `KindId` match
    /// or evolving from `schemas` on a prior layout.
    #[must_use]
    pub fn on<E, F>(mut self, handler: F) -> Self
    where
        E: Kind + Decode<Journaled> + Evolve<Journaled>,
        F: FnOnce(E) -> R,
    {
        if !matches!(self.outcome, DispatchOutcome::Unmatched) {
            return self;
        }
        if self.entry.kind_key != E::KEY {
            return self;
        }
        self.outcome = match decode_or_evolve::<E>(self.entry, self.schemas) {
            Decoded::Value(value) => DispatchOutcome::Handled(handler(value)),
            Decoded::NeedsSchema(kind_id) => DispatchOutcome::NeedsSchema(kind_id),
            Decoded::Fault(error) => DispatchOutcome::Fault(error),
        };
        self
    }

    /// Finishes dispatch and returns its [`DispatchOutcome`].
    #[must_use]
    pub fn finish(self) -> DispatchOutcome<R> {
        self.outcome
    }
}

impl Entry {
    /// Starts a typed, evolution-aware dispatch over this entry using `schemas` for any prior-layout `KindId`.
    #[must_use]
    pub const fn dispatch<'a, R>(&'a self, schemas: &'a BTreeMap<KindId, SchemaNodes>) -> EntryDispatch<'a, R> {
        EntryDispatch::new(self, schemas)
    }
}

enum Decoded<E> {
    Value(E),
    NeedsSchema(KindId),
    Fault(EvolveError),
}

fn decode_or_evolve<E: Kind + Decode<Journaled> + Evolve<Journaled>>(
    entry: &Entry,
    schemas: &BTreeMap<KindId, SchemaNodes>,
) -> Decoded<E> {
    let mut budget = Budget::new(entry.payload.len().saturating_mul(8).max(65_536));
    if entry.kind_id == KindId::of::<E>() {
        let mut reader = Reader::<Journaled>::new(&entry.payload, &mut budget, ());
        return match E::decode(&mut reader) {
            Ok(value) if reader.input().is_empty() => Decoded::Value(value),
            Ok(_) => Decoded::Fault(EvolveError::Decode(DecodeError::TrailingBytes { count: reader.input().len() })),
            Err(error) => Decoded::Fault(EvolveError::Decode(error)),
        };
    }
    let Some(schema) = schemas.get(&entry.kind_id) else {
        return Decoded::NeedsSchema(entry.kind_id);
    };
    let named = NamedSchema::of(schema);
    match E::evolve(&named, &entry.payload, &mut budget) {
        Ok(value) => Decoded::Value(value),
        Err(error) => Decoded::Fault(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cause, Seq};
    use aethereal_data::{Plain, Schema, to_bytes};
    use alloc::vec::Vec;

    #[derive(Debug, PartialEq, Eq, Plain)]
    #[kind(name = "journal.dispatch.test_event")]
    struct EventV1 {
        count: u32,
    }

    #[derive(Debug, PartialEq, Eq, Plain, Evolve)]
    #[kind(name = "journal.dispatch.test_event")]
    struct EventV2 {
        count: u32,
        #[evolve(default = 7)]
        weight: u32,
    }

    #[test]
    fn entry_dispatch_reports_missing_schema_then_evolves_when_cached() {
        // Catches host-side journal readers failing to request or apply prior schemas for evolved events.
        let v1_entry = Entry {
            seq: Seq::new(1),
            kind_key: EventV1::KEY,
            kind_id: KindId::of::<EventV1>(),
            cause: Cause::Seed,
            recorded_at_millis: 0,
            payload: to_bytes(&EventV1 { count: 9 }).expect("encode v1"),
            citations: Vec::new(),
        };

        let empty = BTreeMap::new();
        let missing = v1_entry.dispatch(&empty).on(|ev: EventV2| ev.count + ev.weight).finish();
        assert_eq!(missing, DispatchOutcome::NeedsSchema(KindId::of::<EventV1>()));

        let mut cached = BTreeMap::new();
        cached.insert(KindId::of::<EventV1>(), SchemaNodes::of(&EventV1::SHAPE));
        let handled = v1_entry.dispatch(&cached).on(|ev: EventV2| ev.count + ev.weight).finish();
        assert_eq!(handled, DispatchOutcome::Handled(16));
    }
}
