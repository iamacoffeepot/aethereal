//! Causal flight recorder: fixed-size turn ring and frozen stall snapshots.
//!
//! Workers record compact numeric [`TurnRecord`] entries into their own reusable `Vec` during a step (zero locks, zero
//! allocations once warmed, zero string or payload serialization). Between steps, the engine folds them in deterministic
//! order into a fixed [`FLIGHT_RING_CAPACITY`]-entry circular buffer. Only when a turn or step exceeds the stall
//! threshold does the recorder freeze a [`StallSnapshot`] with the slowest turn's exact ADR-0012 causal chain and the
//! top other hot turns from that step.

#[cfg(test)]
mod tests;

use crate::ActorTable;
use aethereal_actor::{
    ActorName, DEFAULT_STALL_THRESHOLD_NANOS, MOST_STALL_CHAIN, MOST_STALL_OTHER, MOST_STALLS, MailId, StallReport,
    StallSnapshot, StallTurn, Table, Time,
};
use aethereal_data::{ActorId, KindId, Str, text};
use std::collections::VecDeque;

/// Fixed capacity of the circular turn ring kept in memory (~256 KiB of compact numeric records).
pub const FLIGHT_RING_CAPACITY: usize = 4096;

/// Leading root turns preserved when a causal chain is longer than [`MOST_STALL_CHAIN`], so both the original trigger
/// and the final hops into the stall remain visible.
const CHAIN_HEAD_KEEP: usize = 4;

/// What kind of item a recorded turn reacted to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnItem {
    /// Mail or request answer of this kind.
    Mail(KindId),
    /// The ending of a watched actor.
    Ended,
    /// The actor's own closing turn.
    Closing,
}

/// Compact numeric record of one executed turn, written lock-free by a worker during a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnRecord {
    pub step: u64,
    pub depth: u32,
    pub to: ActorId,
    pub to_kind: KindId,
    pub from: ActorId,
    pub item: TurnItem,
    pub root: MailId,
    pub mail_count: u64,
    pub payload_bytes: u32,
    pub duration_nanos: u64,
    pub sent_count: u32,
    pub fused: bool,
}

/// Engine-owned flight recorder: fixed circular ring of recent turns plus frozen snapshots of stalled steps.
pub struct FlightRecorder {
    ring: Vec<TurnRecord>,
    cursor: usize,
    recorded_turns: u64,
    pending: Vec<TurnRecord>,
    threshold_nanos: u64,
    total_stalls: u64,
    stalls: VecDeque<StallSnapshot>,
}

impl FlightRecorder {
    /// Empty flight recorder using [`DEFAULT_STALL_THRESHOLD_NANOS`].
    pub fn new() -> Self {
        Self {
            ring: Vec::with_capacity(FLIGHT_RING_CAPACITY),
            cursor: 0,
            recorded_turns: 0,
            pending: Vec::new(),
            threshold_nanos: DEFAULT_STALL_THRESHOLD_NANOS,
            total_stalls: 0,
            stalls: VecDeque::with_capacity(MOST_STALLS),
        }
    }

    /// Sets the stall trigger threshold in nanoseconds.
    pub const fn set_threshold_nanos(&mut self, threshold_nanos: u64) {
        self.threshold_nanos = threshold_nanos;
    }

    /// Stages one worker's recorded turns from `step`, emptying `batch` while keeping its capacity for reuse.
    pub fn stage(&mut self, batch: &mut Vec<TurnRecord>, step: u64) {
        for mut record in batch.drain(..) {
            record.step = step;
            self.pending.push(record);
        }
    }

    /// Commits the step's staged turns in deterministic order into the circular ring, freezing a [`StallSnapshot`]
    /// only if the slowest turn or total step duration reached `threshold_nanos`.
    pub fn finish_step(&mut self, step: u64, now: Time, table: &ActorTable) {
        if self.pending.is_empty() {
            return;
        }
        self.pending.sort_unstable_by_key(|rec| (rec.depth, rec.fused, rec.to.bits(), rec.mail_count, rec.from.bits()));

        let mut step_nanos = 0_u64;
        let mut hot_index = 0_usize;
        let mut hot_nanos = 0_u64;
        for index in 0..self.pending.len() {
            let record = self.pending[index];
            step_nanos = step_nanos.saturating_add(record.duration_nanos);
            if index == 0 || record.duration_nanos > hot_nanos {
                hot_index = index;
                hot_nanos = record.duration_nanos;
            }
            self.push_ring(record);
        }

        let stalled = hot_nanos >= self.threshold_nanos || step_nanos >= self.threshold_nanos;
        if stalled {
            self.total_stalls += 1;
            let snapshot = self.freeze(step, now, step_nanos, hot_index, table);
            if self.stalls.len() == MOST_STALLS {
                self.stalls.pop_back();
            }
            self.stalls.push_front(snapshot);
        }
        self.pending.clear();
    }

    /// Returns a snapshot report of the flight recorder state and recently frozen stalls (newest first).
    #[must_use]
    pub fn report(&self) -> StallReport {
        StallReport {
            threshold_nanos: self.threshold_nanos,
            recorded_turns: self.recorded_turns,
            total_stalls: self.total_stalls,
            stalls: self.stalls.iter().cloned().collect(),
        }
    }

    /// Appends one record into the fixed circular ring.
    fn push_ring(&mut self, record: TurnRecord) {
        if self.ring.len() < FLIGHT_RING_CAPACITY {
            self.ring.push(record);
        } else {
            self.ring[self.cursor] = record;
            self.cursor = (self.cursor + 1) % FLIGHT_RING_CAPACITY;
        }
        self.recorded_turns += 1;
    }

    /// Iterates every record currently held in the circular ring from oldest to newest.
    fn ring_chronological(&self) -> impl Iterator<Item = &TurnRecord> {
        let (tail, head) = if self.ring.len() < FLIGHT_RING_CAPACITY {
            (&self.ring[..], &[][..])
        } else {
            (&self.ring[self.cursor..], &self.ring[..self.cursor])
        };

        tail.iter().chain(head.iter())
    }

    /// Cold path: freezes a [`StallSnapshot`] for a stalled step, resolving names from `table`.
    #[cold]
    #[inline(never)]
    fn freeze(&self, step: u64, now: Time, step_nanos: u64, hot_index: usize, table: &ActorTable) -> StallSnapshot {
        let hot = self.pending[hot_index];
        let hot_turn = resolve_turn(hot, table);

        let mut chain: Vec<TurnRecord> =
            self.ring_chronological().copied().filter(|rec| rec.root == hot.root).collect();
        chain.sort_unstable_by_key(|rec| (rec.step, rec.depth, rec.fused, rec.mail_count, rec.to.bits()));

        let (causal_chain, chain_omitted) = if chain.len() <= MOST_STALL_CHAIN {
            (chain.into_iter().map(|rec| resolve_turn(rec, table)).collect(), 0)
        } else {
            let tail_keep = MOST_STALL_CHAIN - CHAIN_HEAD_KEEP;
            let omitted = u32::try_from(chain.len() - MOST_STALL_CHAIN).unwrap_or(u32::MAX);
            let mut kept = Vec::with_capacity(MOST_STALL_CHAIN);
            for rec in chain.iter().take(CHAIN_HEAD_KEEP) {
                kept.push(resolve_turn(*rec, table));
            }
            for rec in chain.iter().skip(chain.len() - tail_keep) {
                kept.push(resolve_turn(*rec, table));
            }
            (kept, omitted)
        };

        let mut others: Vec<TurnRecord> =
            self.pending.iter().enumerate().filter_map(|(index, &rec)| (index != hot_index).then_some(rec)).collect();
        others.sort_unstable_by(|a, b| {
            b.duration_nanos
                .cmp(&a.duration_nanos)
                .then_with(|| a.depth.cmp(&b.depth))
                .then_with(|| a.to.bits().cmp(&b.to.bits()))
                .then_with(|| a.mail_count.cmp(&b.mail_count))
        });

        let shown = others.len().min(MOST_STALL_OTHER);
        let other_hot_turns = others[..shown].iter().map(|&rec| resolve_turn(rec, table)).collect();
        let background = &others[shown..];
        let background_turns = u32::try_from(background.len()).unwrap_or(u32::MAX);
        let background_nanos = background.iter().fold(0_u64, |sum, rec| sum.saturating_add(rec.duration_nanos));

        StallSnapshot {
            step,
            time_nanos: now.nanos(),
            step_nanos,
            hot_turn,
            causal_chain,
            chain_omitted,
            other_hot_turns,
            background_turns,
            background_nanos,
        }
    }
}

/// Resolves one numeric [`TurnRecord`] into a human-readable [`StallTurn`] using `table`.
fn resolve_turn(rec: TurnRecord, table: &ActorTable) -> StallTurn {
    let name_of = |id: ActorId| table.name(id).map_or(ActorName::Unnamed(id), ActorName::Path);
    let receiver_declared = Table::declared(table, rec.to);
    let actor_kind =
        receiver_declared.map_or_else(|| kind_hex(rec.to_kind), |declared| Str::copy_str(declared.name().as_str()));
    let mail_kind = match rec.item {
        TurnItem::Mail(kind) => receiver_declared
            .and_then(|declared| declared.kind_name(kind))
            .or_else(|| Table::declared(table, rec.from).and_then(|declared| declared.kind_name(kind)))
            .map_or_else(|| kind_hex(kind), Str::from_static),
        TurnItem::Ended => Str::from_static("ended"),
        TurnItem::Closing => Str::from_static("closing"),
    };

    StallTurn {
        step: rec.step,
        depth: rec.depth,
        actor: name_of(rec.to),
        actor_kind,
        from: name_of(rec.from),
        mail_kind,
        payload_bytes: rec.payload_bytes,
        duration_nanos: rec.duration_nanos,
        sent_count: rec.sent_count,
        fused: rec.fused,
        root_sender: name_of(rec.root.sender),
        root_count: rec.root.count,
    }
}

/// Hex fallback when a kind's declaration is no longer in the actor table.
fn kind_hex(kind: KindId) -> Str {
    let bits = u64::from_le_bytes(kind.plain_bytes());

    text!("0x{bits:016x}")
}
