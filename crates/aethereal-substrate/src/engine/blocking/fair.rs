//! Virtual-time fair scheduling and guarded elastic overflow for blocking turns (ADR-0072).
//!
//! Each blocking actor kind accumulates virtual worker time (`vtime`) equal to the nanoseconds its turns hold a
//! worker thread, governed by Start-time Fair Queuing (SFQ): a monotonic `virtual_clock` advances to the start
//! `vtime` of each dispatched turn, and an idle kind waking up snaps its `vtime` up to `virtual_clock` so quiet
//! kinds never hoard unbounded credit while still leaping ahead of a kind that just finished a heavy turn.
//!
//! Base crew slots are handed to the waiting kind with the lowest effective virtual time (`vtime` plus the live
//! elapsed time of its currently running turns), breaking ties by fewest in-flight turns and earliest arrival. As
//! nimble kinds run, their `vtime` catches up to waiting hogs so no kind can starve.
//!
//! When every base worker is busy and a waiting kind currently has zero turns in flight (`in_flight == 0`), guarded
//! elastic overflow dispatches that locked-out kind to a temporary overflow worker once either all base workers have
//! been running for [`STALL_THRESHOLD_NANOS`] or the locked-out turn has waited [`STALL_THRESHOLD_NANOS`]. Already
//! running kinds never spill into overflow slots, avoiding heavy core oversubscription.

use super::Flight;
use super::work::Leaving;
use aethereal_actor::Time;
use aethereal_data::KindId;
use std::collections::{BTreeMap, VecDeque};

/// How long base workers must be occupied (or a locked-out kind must wait) before guarded overflow wakes a thread.
pub(super) const STALL_THRESHOLD_NANOS: u64 = 5_000_000;

/// Per-kind waiting queues and Start-time Fair Queuing virtual worker-time accounting held on the engine.
#[derive(Default)]
pub(super) struct FairQueue {
    /// Waiting turns per kind, FIFO within each kind.
    waiting: BTreeMap<KindId, VecDeque<Leaving>>,
    /// Total virtual worker nanoseconds charged to each kind.
    vtime: BTreeMap<KindId, u128>,
    /// Monotonic virtual clock advancing to the start `vtime` of each dispatched turn.
    virtual_clock: u128,
}

impl FairQueue {
    /// Whether any blocking turn is currently waiting to be dispatched.
    pub(super) fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// Enqueues `leaving`, snapping an idle kind's `vtime` up to `virtual_clock` so quiet kinds neither hoard
    /// unbounded credit while idle nor lose priority to a kind that just completed a heavy turn.
    pub(super) fn push(&mut self, leaving: Leaving, flights: &[Flight]) {
        let kind = leaving.kind;
        let is_idle =
            self.waiting.get(&kind).is_none_or(VecDeque::is_empty) && !flights.iter().any(|flight| flight.kind == kind);
        if is_idle {
            let entry = self.vtime.entry(kind).or_insert(0);
            if *entry < self.virtual_clock {
                *entry = self.virtual_clock;
            }
        }
        self.waiting.entry(kind).or_default().push_back(leaving);
    }

    /// Puts `leaving` back at the front of its kind's queue when no writer slot was available.
    pub(super) fn push_front(&mut self, leaving: Leaving) {
        self.waiting.entry(leaving.kind).or_default().push_front(leaving);
    }

    /// Advances the global virtual clock to `kind`'s start virtual time once a turn actually dispatches.
    pub(super) fn mark_dispatched(&mut self, kind: KindId) {
        let start = self.vtime.get(&kind).copied().unwrap_or(0);
        if start > self.virtual_clock {
            self.virtual_clock = start;
        }
    }

    /// Charges `elapsed_nanos` of worker time to `kind` when a turn finishes or expires.
    pub(super) fn charge(&mut self, kind: KindId, elapsed_nanos: u64) {
        let entry = self.vtime.entry(kind).or_insert(0);
        *entry = entry.saturating_add(u128::from(elapsed_nanos.max(1)));
    }

    /// Pops the oldest waiting turn of the kind with the lowest effective virtual time for a base worker slot.
    pub(super) fn pop_base(&mut self, flights: &[Flight], now: Time) -> Option<Leaving> {
        let chosen = self
            .waiting
            .iter()
            .map(|(&kind, queue)| {
                let effective = self.effective_vtime(kind, flights, now);
                let in_flight = flights.iter().filter(|flight| flight.kind == kind).count();
                let enqueued_at = queue.front().map_or(Time::ZERO, |first| first.started_at);
                (kind, (effective, in_flight, enqueued_at, kind))
            })
            .min_by_key(|&(_, key)| key)
            .map(|(kind, _)| kind)?;

        self.pop_kind(chosen)
    }

    /// Pops the oldest waiting turn of an eligible locked-out kind (`in_flight == 0`) for a guarded overflow slot.
    ///
    /// A locked-out kind is eligible once either every currently running base turn has run for at least
    /// [`STALL_THRESHOLD_NANOS`] or the kind's oldest waiting turn has waited for at least [`STALL_THRESHOLD_NANOS`].
    pub(super) fn pop_guarded_overflow(&mut self, flights: &[Flight], now: Time) -> Option<Leaving> {
        let mut has_base = false;
        let mut all_base_stalled = true;
        for flight in flights.iter().filter(|flight| !flight.is_overflow) {
            has_base = true;
            if now.nanos().saturating_sub(flight.dispatched_at.nanos()) < STALL_THRESHOLD_NANOS {
                all_base_stalled = false;
                break;
            }
        }
        let base_stalled = has_base && all_base_stalled;

        let chosen = self
            .waiting
            .iter()
            .filter(|&(&kind, queue)| {
                if flights.iter().any(|flight| flight.kind == kind) {
                    return false;
                }
                if base_stalled {
                    return true;
                }
                queue
                    .front()
                    .is_some_and(|first| now.nanos().saturating_sub(first.started_at.nanos()) >= STALL_THRESHOLD_NANOS)
            })
            .map(|(&kind, queue)| {
                let effective = self.effective_vtime(kind, flights, now);
                let enqueued_at = queue.front().map_or(Time::ZERO, |first| first.started_at);
                (kind, (effective, enqueued_at, kind))
            })
            .min_by_key(|&(_, key)| key)
            .map(|(kind, _)| kind)?;

        self.pop_kind(chosen)
    }

    /// Earliest time at which a locked-out waiting kind will become eligible for guarded overflow, so the engine can
    /// arm its wake alarm when otherwise idle.
    pub(super) fn earliest_overflow_wake(&self, flights: &[Flight], base_cap: usize) -> Option<Time> {
        let base_in_flight = flights.iter().filter(|flight| !flight.is_overflow).count();
        let overflow_in_flight = flights.len() - base_in_flight;
        if base_in_flight < base_cap || overflow_in_flight >= base_cap {
            return None;
        }

        let earliest_locked_out = self
            .waiting
            .iter()
            .filter(|&(&kind, _)| !flights.iter().any(|flight| flight.kind == kind))
            .filter_map(|(_, queue)| queue.front())
            .map(|first| Time::from_nanos(first.started_at.nanos().saturating_add(STALL_THRESHOLD_NANOS)))
            .min()?;

        let all_base_stalled_at = flights
            .iter()
            .filter(|flight| !flight.is_overflow)
            .map(|flight| Time::from_nanos(flight.dispatched_at.nanos().saturating_add(STALL_THRESHOLD_NANOS)))
            .max();

        Some(all_base_stalled_at.map_or(earliest_locked_out, |base_at| base_at.min(earliest_locked_out)))
    }

    /// Effective virtual time of `kind`: its charged `vtime` plus the live elapsed time of its active flights.
    fn effective_vtime(&self, kind: KindId, flights: &[Flight], now: Time) -> u128 {
        let base = self.vtime.get(&kind).copied().unwrap_or(0);
        let active: u128 = flights
            .iter()
            .filter(|flight| flight.kind == kind)
            .map(|flight| u128::from(now.nanos().saturating_sub(flight.dispatched_at.nanos())))
            .sum();

        base.saturating_add(active)
    }

    /// Removes and returns the front item of `kind`, pruning the queue entry when empty.
    fn pop_kind(&mut self, kind: KindId) -> Option<Leaving> {
        let queue = self.waiting.get_mut(&kind)?;
        let item = queue.pop_front();
        if queue.is_empty() {
            self.waiting.remove(&kind);
        }

        item
    }
}
