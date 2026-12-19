//! Recent slow turns and steps recorded by the engine's causal flight recorder, as a turn reads them.

use crate::ActorName;
use aethereal_data::{Plain, Str};
use alloc::vec::Vec;

/// How many recent stalled steps the engine keeps frozen at once.
pub const MOST_STALLS: usize = 8;

/// How many turns of a stall's causal chain the engine keeps in one snapshot.
pub const MOST_STALL_CHAIN: usize = 32;

/// How many other hot turns from the same stalled step the engine names beside the slowest turn.
pub const MOST_STALL_OTHER: usize = 8;

/// Default threshold above which a turn or step freezes a causal stall snapshot: 50 milliseconds.
pub const DEFAULT_STALL_THRESHOLD_NANOS: u64 = 50_000_000;

/// What a turn reads of the engine's recent stalls, as they stood when the step began.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.recent_stalls")]
pub enum RecentStalls {
    /// The table the turn read through reads no engine.
    Unread,
    /// The engine's stall report.
    Read(StallReport),
}

/// Summary of the engine's causal flight recorder and its recently frozen stall snapshots.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.stall_report")]
pub struct StallReport {
    /// Stall trigger threshold in nanoseconds.
    pub threshold_nanos: u64,
    /// Total turns recorded into the flight ring since engine boot.
    pub recorded_turns: u64,
    /// Total stalled steps observed since boot, including older ones evicted past [`MOST_STALLS`].
    pub total_stalls: u64,
    /// Frozen snapshots of the most recent stalled steps, newest first, at most [`MOST_STALLS`].
    pub stalls: Vec<StallSnapshot>,
}

/// Frozen diagnostic snapshot of one stalled step, with the causal chain that led into its slowest turn.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.stall_snapshot")]
pub struct StallSnapshot {
    /// Engine step number where the stall occurred.
    pub step: u64,
    /// Monotonic engine time in nanoseconds when the stalled step ran.
    pub time_nanos: u64,
    /// Sum of timed turn durations in this stalled step, in nanoseconds.
    pub step_nanos: u64,
    /// The single slowest turn in this stalled step.
    pub hot_turn: StallTurn,
    /// Turns from the flight ring sharing `hot_turn`'s causal root, ordered monotonically, at most [`MOST_STALL_CHAIN`].
    pub causal_chain: Vec<StallTurn>,
    /// Number of intermediate turns omitted when the causal chain exceeded [`MOST_STALL_CHAIN`].
    pub chain_omitted: u32,
    /// Other slow turns in this same stalled step, slowest first, at most [`MOST_STALL_OTHER`].
    pub other_hot_turns: Vec<StallTurn>,
    /// Number of remaining fast turns in this step collapsed into `background_nanos`.
    pub background_turns: u32,
    /// Sum of turn durations for the collapsed background turns in this step, in nanoseconds.
    pub background_nanos: u64,
}

/// One recorded turn inside a frozen stall snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.stall_turn")]
pub struct StallTurn {
    /// Engine step number when this turn ran.
    pub step: u64,
    /// Depth along its causal chain (ADR-0012).
    pub depth: u32,
    /// Receiver actor that ran this turn.
    pub actor: ActorName,
    /// Receiver actor type's kind name, or its id in hex if no longer declared.
    pub actor_kind: Str,
    /// Sender actor (or watched actor for `ended`, or self for `closing`).
    pub from: ActorName,
    /// Mail kind name (or `"ended"`, `"closing"`, or hex id if unknown).
    pub mail_kind: Str,
    /// Encoded payload size in bytes (zero for `ended` and `closing`).
    pub payload_bytes: u32,
    /// Measured turn execution duration in nanoseconds.
    pub duration_nanos: u64,
    /// Number of messages emitted by this turn.
    pub sent_count: u32,
    /// Whether this turn executed as a fused intra-step hop (ADR-0013).
    pub fused: bool,
    /// Actor that sent the root mail of this causal chain (ADR-0012).
    pub root_sender: ActorName,
    /// Sender sequence count of the root mail of this causal chain (ADR-0012).
    pub root_count: u64,
}
