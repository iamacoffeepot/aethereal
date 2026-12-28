//! Composable multi-stage swarm graphs, host-fenced critique cards, and deterministic orchestration state machine for
//! Bloomery (Bloomery ADR-0006).
//!
//! The default target is `#![no_std]` (with `alloc`), sans-I/O, and dual-target (`wasm32-unknown-unknown` + native),
//! so both Bloomery's `wasm32` Desk UI and native hosts share one exact vocabulary and deterministic state machine
//! without duplicating wire types.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(any(feature = "manifest", test))]
extern crate std;

pub mod blueprints;
pub mod critique;
pub mod events;
pub mod graph;
pub mod machine;
#[cfg(feature = "manifest")]
pub mod manifest;
pub mod mounts;
pub mod visual;

pub use blueprints::{SwarmBlueprint, atelier, council, crystallize, foundry};
pub use critique::{
    CritiqueCard, InfoFence, MAX_MUST_FIX_ITEMS, MustFixItem, PanelVerdict, QuorumRule, RoundMemoryMode, Verdict,
    VerdictKind, adversarial_code_reviewer, aggregate_panel_verdicts, code_advisor_watchers, council_lenses_panel,
    creature_silhouette_panel, offered_tools, painterly_medium_panel, pixel_parity_gate, portrait_autopsy_panel,
};
pub use events::{
    NodePhase, PauseReason, SuggestionCategory, SuggestionResolution, SuggestionStatus, SwarmArtifactRequested,
    SwarmBoardPosted, SwarmEffect, SwarmEvent, SwarmGraphMutated, SwarmHeadAdvanced, SwarmNodeTransitioned,
    SwarmRunCompleted, SwarmRunPaused, SwarmRunResumed, SwarmRunStarted, SwarmSuggestionProposed,
    SwarmSuggestionResolved, SwarmTasteForkAnswered, SwarmTasteForkRaised, SwarmVerdictRecorded,
};
pub use graph::{
    ArtifactRequestId, DEFAULT_MAX_CONCURRENT_SESSIONS, DEFAULT_MAX_REWORK_ROUNDS, DEFAULT_MAX_TURNS,
    DEFAULT_TURN_TIMEOUT_MILLIS, DEFAULT_WATCHER_COOLDOWN_MILLIS, Edge, EdgeCondition, EdgeId, GraphValidationError,
    Node, NodeId, NodeKind, OracleRef, OracleThreshold, PausePolicy, SlotConfig, SlotTransport, Stage, StageId,
    SuggestionId, SwarmGraph, SwarmGraphOp, SwarmLimits, SwarmSlotKey, TasteForkId,
};
pub use machine::{
    ArtifactWait, NodeRuntimeState, PendingMutation, RunStatus, StageReceipt, SuggestionRecord, SwarmState, advance,
};
#[cfg(feature = "manifest")]
pub use manifest::{SWARM_TOML_NAME, SwarmManifest, SwarmManifestError, parse_swarm_toml};
pub use mounts::{PinnedMount, PinnedMountKind, short_digest_hex, validate_relative_mount_path};
pub use visual::{
    MetricReadout, VisualRound, build_parity_gate_directive, build_visual_gate_directive, canonical_metric_key,
    collect_graph_oracles, collect_oracle_thresholds, graph_has_visual_or_metric_oracles, metric_display_name,
    select_gate_visual_rounds,
};
