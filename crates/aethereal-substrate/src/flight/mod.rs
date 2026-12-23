//! Causal flight recorder: fixed-size turn ring and frozen stall snapshots.
//!
//! Workers record compact numeric [`TurnRecord`] entries into their own reusable `Vec` during a step (zero locks, zero
//! allocations once warmed, zero string or payload serialization). Between steps, the engine folds them in deterministic
//! order into a fixed [`FLIGHT_RING_CAPACITY`]-entry circular buffer. Only when a turn or step exceeds the stall
//! threshold does the recorder freeze a [`StallSnapshot`] with the slowest turn's grouped ADR-0012 causal chain and the
//! top other hot turns from that step.

#[cfg(test)]
mod tests;

use crate::ActorTable;
use aethereal_actor::{
    ActorName, DEFAULT_STALL_COOLDOWN_NANOS, DEFAULT_STALL_THRESHOLD_NANOS, MOST_STALL_CHAIN, MOST_STALL_OTHER,
    MOST_STALLS, MailId, StallHop, StallReport, StallSnapshot, StallTurn, Table, Time,
};
use aethereal_data::{ActorId, KindId, Str, text};
use std::collections::VecDeque;

/// Fixed capacity of the circular turn ring kept in memory (~256 KiB of compact numeric records).
pub const FLIGHT_RING_CAPACITY: usize = 4096;

/// Leading root hops preserved when a grouped causal chain is longer than [`MOST_STALL_CHAIN`], so both the original
/// trigger and the final hops into the stall remain visible.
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

impl TurnItem {
    /// Deterministic sort key for grouping turns with the same mail kind.
    const fn sort_key(self) -> (u8, u64) {
        match self {
            Self::Mail(kind) => (0, u64::from_le_bytes(kind.plain_bytes())),
            Self::Ended => (1, 0),
            Self::Closing => (2, 0),
        }
    }
}

/// Compact numeric record of one executed turn, written lock-free by a worker during a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnRecord {
    pub step: u64,
    pub depth: u32,
    pub to: ActorId,
    pub from: ActorId,
    pub item: TurnItem,
    pub root: MailId,
    pub mail_count: u64,
    pub payload_bytes: u32,
    pub duration_nanos: u64,
    pub sent_count: u32,
    pub fused: bool,
}

/// Timestamp and severity of the most recently frozen stall, used to apply freeze cooldown.
#[derive(Clone, Copy)]
struct LastFreeze {
    time_nanos: u64,
    severity_nanos: u64,
}

/// Engine-owned flight recorder: fixed circular ring of recent turns plus fixed recent and lifetime-worst stall
/// buckets.
pub struct FlightRecorder {
    ring: Vec<TurnRecord>,
    cursor: usize,
    recorded_turns: u64,
    pending: Vec<TurnRecord>,
    threshold_nanos: u64,
    cooldown_nanos: u64,
    freeze_limit: Option<u64>,
    last_freeze: Option<LastFreeze>,
    total_stalls: u64,
    frozen_stalls: u64,
    stalls: VecDeque<StallSnapshot>,
    worst_stalls: Vec<StallSnapshot>,
}

/// Intermediate numeric accumulator while collapsing same-step burst turns into a [`StallHop`].
struct GroupedHop {
    step: u64,
    depth: u32,
    to: ActorId,
    from: ActorId,
    item: TurnItem,
    first_mail_count: u64,
    count: u32,
    total_nanos: u64,
    max_nanos: u64,
    payload_bytes: u32,
    sent_count: u32,
    fused: bool,
}

impl FlightRecorder {
    /// Empty flight recorder using [`DEFAULT_STALL_THRESHOLD_NANOS`] and [`DEFAULT_STALL_COOLDOWN_NANOS`].
    pub fn new() -> Self {
        Self {
            ring: Vec::with_capacity(FLIGHT_RING_CAPACITY),
            cursor: 0,
            recorded_turns: 0,
            pending: Vec::new(),
            threshold_nanos: DEFAULT_STALL_THRESHOLD_NANOS,
            cooldown_nanos: DEFAULT_STALL_COOLDOWN_NANOS,
            freeze_limit: None,
            last_freeze: None,
            total_stalls: 0,
            frozen_stalls: 0,
            stalls: VecDeque::with_capacity(MOST_STALLS),
            worst_stalls: Vec::with_capacity(MOST_STALLS),
        }
    }

    /// Sets the stall trigger threshold in nanoseconds.
    pub const fn set_threshold_nanos(&mut self, threshold_nanos: u64) {
        self.threshold_nanos = threshold_nanos;
    }

    /// Sets the freeze cooldown in nanoseconds; within cooldown, only a strictly worse stall freezes a snapshot.
    pub const fn set_cooldown_nanos(&mut self, cooldown_nanos: u64) {
        self.cooldown_nanos = cooldown_nanos;
    }

    /// Sets an optional lifetime cap on the total number of stall snapshots frozen (`None` for unlimited).
    pub const fn set_freeze_limit(&mut self, limit: Option<u64>) {
        self.freeze_limit = limit;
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
            let severity_nanos = step_nanos.max(hot_nanos);
            if self.should_freeze(now, severity_nanos) {
                self.frozen_stalls += 1;
                self.last_freeze = Some(LastFreeze { time_nanos: now.nanos(), severity_nanos });
                let snapshot = self.freeze(step, now, step_nanos, hot_index, table);
                self.record_worst(&snapshot);
                if self.stalls.len() == MOST_STALLS {
                    self.stalls.pop_back();
                }
                self.stalls.push_front(snapshot);
            }
        }
        self.pending.clear();
    }

    /// Returns whether a stalled step at `now` with `severity_nanos` should freeze a snapshot under the lifetime cap
    /// and freeze cooldown.
    fn should_freeze(&self, now: Time, severity_nanos: u64) -> bool {
        if self.freeze_limit.is_some_and(|limit| self.frozen_stalls >= limit) {
            return false;
        }
        let Some(last) = self.last_freeze else {
            return true;
        };
        if self.cooldown_nanos == 0 {
            return true;
        }
        let elapsed = now.nanos().saturating_sub(last.time_nanos);

        elapsed >= self.cooldown_nanos || severity_nanos > last.severity_nanos
    }

    /// Keeps `snapshot` in the fixed lifetime-worst bucket when it beats the smallest kept worst stall.
    fn record_worst(&mut self, snapshot: &StallSnapshot) {
        let severity = snapshot_severity(snapshot);
        let fits = self.worst_stalls.len() < MOST_STALLS
            || self.worst_stalls.last().is_some_and(|tail| severity > snapshot_severity(tail));
        if !fits {
            return;
        }
        self.worst_stalls.push(snapshot.clone());
        self.worst_stalls
            .sort_by(|a, b| snapshot_severity(b).cmp(&snapshot_severity(a)).then_with(|| b.step.cmp(&a.step)));
        self.worst_stalls.truncate(MOST_STALLS);
    }

    /// Returns a snapshot report of the flight recorder state, recent stalls, and lifetime-worst stalls.
    #[must_use]
    pub fn report(&self) -> StallReport {
        StallReport {
            threshold_nanos: self.threshold_nanos,
            cooldown_nanos: self.cooldown_nanos,
            recorded_turns: self.recorded_turns,
            total_stalls: self.total_stalls,
            frozen_stalls: self.frozen_stalls,
            stalls: self.stalls.iter().cloned().collect(),
            worst_stalls: self.worst_stalls.clone(),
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

    /// Cold path: freezes a [`StallSnapshot`] for a stalled step, collapsing burst hops and resolving names from
    /// `table`.
    #[cold]
    #[inline(never)]
    fn freeze(&self, step: u64, now: Time, step_nanos: u64, hot_index: usize, table: &ActorTable) -> StallSnapshot {
        let hot = self.pending[hot_index];
        let hot_turn = resolve_turn(hot, table);
        let root_sender = actor_name(hot.root.sender, table);

        let grouped = group_causal_chain(self.ring_chronological().copied().filter(|rec| rec.root == hot.root));
        let (causal_chain, chain_omitted) = if grouped.len() <= MOST_STALL_CHAIN {
            (grouped.iter().map(|hop| resolve_hop(hop, table)).collect(), 0)
        } else {
            let tail_keep = MOST_STALL_CHAIN - CHAIN_HEAD_KEEP;
            let omitted = u32::try_from(grouped.len() - MOST_STALL_CHAIN).unwrap_or(u32::MAX);
            let mut kept = Vec::with_capacity(MOST_STALL_CHAIN);
            for hop in grouped.iter().take(CHAIN_HEAD_KEEP) {
                kept.push(resolve_hop(hop, table));
            }
            for hop in grouped.iter().skip(grouped.len() - tail_keep) {
                kept.push(resolve_hop(hop, table));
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
            root_sender,
            root_count: hot.root.count,
            hot_turn,
            causal_chain,
            chain_omitted,
            other_hot_turns,
            background_turns,
            background_nanos,
        }
    }
}

/// Groups same-step turns sharing `(step, depth, to, from, item)` and orders groups monotonically by
/// `(step, depth, first_mail_count, to)`.
fn group_causal_chain(records: impl Iterator<Item = TurnRecord>) -> Vec<GroupedHop> {
    let mut chain: Vec<TurnRecord> = records.collect();
    chain.sort_unstable_by_key(|rec| {
        (rec.step, rec.depth, rec.to.bits(), rec.from.bits(), rec.item.sort_key(), rec.mail_count)
    });

    let mut groups: Vec<GroupedHop> = Vec::new();
    for rec in chain {
        let same_group = groups.last().is_some_and(|last| {
            last.step == rec.step
                && last.depth == rec.depth
                && last.to == rec.to
                && last.from == rec.from
                && last.item == rec.item
        });
        if same_group {
            if let Some(last) = groups.last_mut() {
                last.count = last.count.saturating_add(1);
                last.total_nanos = last.total_nanos.saturating_add(rec.duration_nanos);
                last.max_nanos = last.max_nanos.max(rec.duration_nanos);
                last.payload_bytes = last.payload_bytes.max(rec.payload_bytes);
                last.sent_count = last.sent_count.saturating_add(rec.sent_count);
                last.fused |= rec.fused;
            }
        } else {
            groups.push(GroupedHop {
                step: rec.step,
                depth: rec.depth,
                to: rec.to,
                from: rec.from,
                item: rec.item,
                first_mail_count: rec.mail_count,
                count: 1,
                total_nanos: rec.duration_nanos,
                max_nanos: rec.duration_nanos,
                payload_bytes: rec.payload_bytes,
                sent_count: rec.sent_count,
                fused: rec.fused,
            });
        }
    }

    groups.sort_unstable_by_key(|hop| {
        (hop.step, hop.depth, hop.first_mail_count, hop.to.bits(), hop.from.bits(), hop.item.sort_key())
    });

    groups
}

/// Resolves an actor's name from `table`.
fn actor_name(id: ActorId, table: &ActorTable) -> ActorName {
    table.name(id).map_or(ActorName::Unnamed(id), ActorName::Path)
}

/// Resolves a [`TurnItem`]'s mail kind name using the receiver's or sender's declaration in `table`.
fn mail_kind_name(item: TurnItem, to: ActorId, from: ActorId, table: &ActorTable) -> Str {
    match item {
        TurnItem::Mail(kind) => Table::declared(table, to)
            .and_then(|declared| declared.kind_name(kind).map(Str::copy_str))
            .or_else(|| Table::declared(table, from).and_then(|declared| declared.kind_name(kind).map(Str::copy_str)))
            .unwrap_or_else(|| kind_hex(kind)),
        TurnItem::Ended => Str::from_static("ended"),
        TurnItem::Closing => Str::from_static("closing"),
    }
}

/// Resolves one numeric [`TurnRecord`] into a human-readable [`StallTurn`] using `table`.
fn resolve_turn(rec: TurnRecord, table: &ActorTable) -> StallTurn {
    StallTurn {
        step: rec.step,
        depth: rec.depth,
        actor: actor_name(rec.to, table),
        from: actor_name(rec.from, table),
        mail_kind: mail_kind_name(rec.item, rec.to, rec.from, table),
        payload_bytes: rec.payload_bytes,
        duration_nanos: rec.duration_nanos,
        sent_count: rec.sent_count,
        fused: rec.fused,
    }
}

/// Resolves one [`GroupedHop`] into a [`StallHop`].
fn resolve_hop(hop: &GroupedHop, table: &ActorTable) -> StallHop {
    StallHop {
        step: hop.step,
        depth: hop.depth,
        actor: actor_name(hop.to, table),
        from: actor_name(hop.from, table),
        mail_kind: mail_kind_name(hop.item, hop.to, hop.from, table),
        count: hop.count,
        total_nanos: hop.total_nanos,
        max_nanos: hop.max_nanos,
        payload_bytes: hop.payload_bytes,
        sent_count: hop.sent_count,
        fused: hop.fused,
    }
}

/// Ranking duration of a frozen stall snapshot: the larger of its total step time and slowest single turn.
const fn snapshot_severity(snapshot: &StallSnapshot) -> u64 {
    if snapshot.step_nanos >= snapshot.hot_turn.duration_nanos {
        snapshot.step_nanos
    } else {
        snapshot.hot_turn.duration_nanos
    }
}

/// Hex fallback when a kind's declaration is no longer in the actor table.
fn kind_hex(kind: KindId) -> Str {
    let bits = u64::from_le_bytes(kind.plain_bytes());

    text!("0x{bits:016x}")
}
