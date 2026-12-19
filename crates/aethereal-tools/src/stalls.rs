//! The engine's causal flight recorder tool `recent_stalls`, which reads compact frozen snapshots of recent or
//! lifetime-worst slow turns and steps with their grouped causal mail chains. What it takes and answers is plain data;
//! the worker that serves it is the `host` feature's.

use crate::ToolSpec;
use aethereal_data::{Plain, Str};
use alloc::vec::Vec;

/// Default number of stalled steps returned when `most` is omitted.
pub const DEFAULT_STALLS: usize = 3;

/// Which bucket of frozen stalls `recent_stalls` reads from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.stall_order")]
pub enum StallOrder {
    /// Most recently frozen stalled steps, newest first.
    Recent,
    /// Slowest stalled steps recorded over the engine's lifetime, slowest first.
    Slowest,
}

/// How much detail `recent_stalls` includes per returned stall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.stall_detail")]
pub enum StallDetail {
    /// Compact overview: `hot_turn` and counts only (`causal_chain` and `other_hot_turns` omitted).
    Summary,
    /// Full snapshot including grouped `causal_chain` and `other_hot_turns`.
    Full,
}

/// Asks for stalled steps recorded by the engine's causal flight recorder.
/// The tool reads a field left out as its fallback, which the field's doc names.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.read_recent_stalls")]
pub struct ReadRecentStalls {
    /// Which frozen stall bucket to return: none for `recent`; `slowest` returns the N worst stalls over the engine's
    /// lifetime.
    #[flag]
    pub order: Option<StallOrder>,
    /// How much detail to include per stall: none for `summary` (compact overview without causal chains); `full`
    /// expands `causal_chain` and `other_hot_turns`.
    #[flag]
    pub detail: Option<StallDetail>,
    /// The most stalled steps to return: none for 3, and never more than 8.
    #[flag]
    pub most: Option<u32>,
    /// Only return stalled steps whose slowest turn or total step duration reached at least this many milliseconds.
    #[flag]
    pub min_millis: Option<u32>,
}

/// Stalled steps recorded by the engine's causal flight recorder, as the agent reads them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.recent_stalls_report")]
pub struct RecentStallsReport {
    /// Current engine stall trigger threshold in milliseconds.
    pub threshold_millis: u64,
    /// Total turns recorded into the engine's flight ring since boot.
    pub recorded_turns: u64,
    /// Total stalled steps observed since boot, including those skipped by cooldown or evicted past the kept ring.
    pub total_stalls: u64,
    /// Total stalled steps that froze a snapshot since boot.
    pub frozen_stalls: u64,
    /// Frozen snapshots of stalled steps in the requested order, bounded by `most`.
    pub stalls: Vec<StallEntry>,
    /// How many matching kept stalls were left out because of `most`.
    pub omitted: u32,
}

/// One frozen stalled step with its slowest turn, optional grouped causal mail chain, and collapsed background work.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.stall_entry")]
pub struct StallEntry {
    /// Engine step number where the stall occurred.
    pub step: u64,
    /// Monotonic engine time in milliseconds when the stalled step ran.
    pub time_millis: u64,
    /// Sum of timed turn durations in this step, in milliseconds.
    pub step_millis: u64,
    /// Sum of timed turn durations in this step, in nanoseconds.
    pub step_nanos: u64,
    /// Actor path of the root sender of `hot_turn`'s causal chain (ADR-0012).
    pub root_sender: Str,
    /// Sender sequence count of the root mail of `hot_turn`'s causal chain (ADR-0012).
    pub root_count: u64,
    /// The single slowest turn in this stalled step.
    pub hot_turn: StallTurnEntry,
    /// Monotonically ordered grouped hops sharing `hot_turn`'s causal root (empty in `summary` detail).
    pub causal_chain: Vec<StallHopEntry>,
    /// Number of grouped causal-chain hops omitted (either due to `summary` detail or snapshot cap).
    pub chain_omitted: u32,
    /// Other slow turns in the same stalled step, slowest first (empty in `summary` detail).
    pub other_hot_turns: Vec<StallTurnEntry>,
    /// Count of remaining fast turns in this step collapsed into `background_nanos`.
    pub background_turns: u32,
    /// Sum of turn durations for the collapsed background turns in this step, in nanoseconds.
    pub background_nanos: u64,
}

/// One individual recorded turn inside a frozen stall snapshot, with human-readable actor paths and kind names.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.stall_turn_entry")]
pub struct StallTurnEntry {
    /// Engine step number when this turn ran.
    pub step: u64,
    /// Depth along its causal chain (ADR-0012).
    pub depth: u32,
    /// Receiver actor path, or its id in hex when the engine no longer remembers its name.
    pub actor: Str,
    /// Sender actor path (or watched actor for `ended`, or self for `closing`).
    pub from: Str,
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
}

/// One grouped causal-chain hop collapsing repeated same-step `(step, depth, actor, from, mail_kind)` turns.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.stall_hop_entry")]
pub struct StallHopEntry {
    /// Engine step number when these turns ran.
    pub step: u64,
    /// Depth along the causal chain (ADR-0012).
    pub depth: u32,
    /// Receiver actor path, or its id in hex when the engine no longer remembers its name.
    pub actor: Str,
    /// Sender actor path (or watched actor for `ended`, or self for `closing`).
    pub from: Str,
    /// Mail kind name (or `"ended"`, `"closing"`, or hex id if unknown).
    pub mail_kind: Str,
    /// Number of turns collapsed into this hop.
    pub count: u32,
    /// Sum of measured durations across the collapsed turns, in nanoseconds.
    pub total_nanos: u64,
    /// Slowest single turn duration in this hop, in nanoseconds.
    pub max_nanos: u64,
    /// Largest encoded payload size in bytes among the collapsed turns.
    pub payload_bytes: u32,
    /// Total messages emitted across the collapsed turns.
    pub sent_count: u32,
    /// Whether any turn in this hop executed as a fused intra-step hop (ADR-0013).
    pub fused: bool,
}

/// `recent_stalls`. The default and maximum stalls it returns are held to the engine's bounds by a test.
impl ToolSpec for ReadRecentStalls {
    const NAME: &'static str = "recent_stalls";
    const DOC: &'static str = "Reads stalled steps frozen by the engine's causal flight recorder. Use `order` \
        (`recent` when left out, or `slowest` for the N worst stalls over the engine's lifetime), `detail` \
        (`summary` when left out for a compact `hot_turn`-only overview, or `full` to expand the grouped \
        `causal_chain` and `other_hot_turns`), `most` (3 when left out, and never more than 8), and optional \
        `min_millis`. Recommended: call with defaults or `order: Slowest` in `summary` first, then `detail: Full` \
        with `most: 1` to inspect a specific stall's causal chain.";
    type Input = Self;
    type Output = RecentStallsReport;
}
