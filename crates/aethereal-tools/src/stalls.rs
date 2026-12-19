//! The engine's causal flight recorder tool `recent_stalls`, which reads frozen snapshots of recent slow turns and
//! steps with their causal mail chains. What it takes and answers is plain data; the worker that serves it is the
//! `host` feature's.

use crate::ToolSpec;
use aethereal_data::{Plain, Str};
use alloc::vec::Vec;

/// Asks for recent stalled steps recorded by the engine's causal flight recorder, newest first.
/// The tool reads a field left out as its fallback, which the field's doc names.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.read_recent_stalls")]
pub struct ReadRecentStalls {
    /// The most stalled steps to return, newest first: none for 8, the most the engine keeps.
    #[flag]
    pub most: Option<u32>,
    /// Only return stalled steps whose slowest turn or total step duration reached at least this many milliseconds.
    #[flag]
    pub min_millis: Option<u32>,
}

/// Recent stalled steps recorded by the engine's causal flight recorder, as the agent reads them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.recent_stalls_report")]
pub struct RecentStallsReport {
    /// Current engine stall trigger threshold in milliseconds.
    pub threshold_millis: u64,
    /// Total turns recorded into the engine's flight ring since boot.
    pub recorded_turns: u64,
    /// Total stalled steps observed since boot, including older ones evicted past the kept ring.
    pub total_stalls: u64,
    /// Frozen snapshots of recent stalled steps, newest first, bounded by `most`.
    pub stalls: Vec<StallEntry>,
    /// How many matching kept stalls were left out because of `most`.
    pub omitted: u32,
}

/// One frozen stalled step with its slowest turn, causal mail chain, and collapsed background work.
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
    /// The single slowest turn in this stalled step.
    pub hot_turn: StallTurnEntry,
    /// Monotonically ordered turns sharing `hot_turn`'s causal root (ADR-0012).
    pub causal_chain: Vec<StallTurnEntry>,
    /// Number of intermediate turns omitted when the causal chain exceeded the snapshot limit.
    pub chain_omitted: u32,
    /// Other slow turns in the same stalled step, slowest first.
    pub other_hot_turns: Vec<StallTurnEntry>,
    /// Count of remaining fast turns in this step collapsed into `background_nanos`.
    pub background_turns: u32,
    /// Sum of turn durations for the collapsed background turns in this step, in nanoseconds.
    pub background_nanos: u64,
}

/// One recorded turn inside a frozen stall snapshot, with human-readable actor paths and kind names.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.stall_turn_entry")]
pub struct StallTurnEntry {
    /// Engine step number when this turn ran.
    pub step: u64,
    /// Depth along its causal chain (ADR-0012).
    pub depth: u32,
    /// Receiver actor path, or its id in hex when the engine no longer remembers its name.
    pub actor: Str,
    /// Receiver actor type's kind name, or its id in hex if no longer declared.
    pub actor_kind: Str,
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
    /// Actor path of the root sender of this causal chain (ADR-0012).
    pub root_sender: Str,
    /// Sender sequence count of the root mail of this causal chain (ADR-0012).
    pub root_count: u64,
}

/// `recent_stalls`. The most stalls it keeps is the engine's, which a test holds it to.
impl ToolSpec for ReadRecentStalls {
    const NAME: &'static str = "recent_stalls";
    const DOC: &'static str = "Reads recent stalled steps frozen by the engine's causal flight recorder. Each stall \
        names its slowest turn (`hot_turn`), the exact monotonic causal mail chain (`causal_chain`, matched by \
        ADR-0012 root mail id across steps and actors), the top other slow turns in that step (`other_hot_turns`), \
        and collapsed background turn counts/nanos. Returns newest first, at most `most` stalls (8 when left out, \
        and never more), optionally filtered to stalls reaching `min_millis`.";
    type Input = Self;
    type Output = RecentStallsReport;
}
