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

pub use blueprints::{SwarmBlueprint, atelier, council, crystallize, foundry};
pub use critique::{
    CritiqueCard, InfoFence, MAX_MUST_FIX_ITEMS, MustFixItem, PanelVerdict, QuorumRule, RoundMemoryMode, Verdict,
    VerdictKind, adversarial_code_reviewer, aggregate_panel_verdicts, code_advisor_watchers, creature_silhouette_panel,
    offered_tools, painterly_medium_panel, pixel_parity_gate, portrait_autopsy_panel,
};
pub use events::{
    NodePhase, PauseReason, SuggestionCategory, SuggestionResolution, SuggestionStatus, SwarmArtifactRequested,
    SwarmBoardPosted, SwarmEffect, SwarmEvent, SwarmGraphMutated, SwarmHeadAdvanced, SwarmNodeTransitioned,
    SwarmRunCompleted, SwarmRunPaused, SwarmRunResumed, SwarmRunStarted, SwarmSuggestionProposed,
    SwarmSuggestionResolved, SwarmTasteForkAnswered, SwarmTasteForkRaised, SwarmVerdictRecorded,
};
pub use graph::{
    DEFAULT_MAX_CONCURRENT_SESSIONS, DEFAULT_MAX_REWORK_ROUNDS, DEFAULT_MAX_TURNS, DEFAULT_TURN_TIMEOUT_MILLIS,
    DEFAULT_WATCHER_COOLDOWN_MILLIS, Edge, EdgeCondition, EdgeId, GraphValidationError, Node, NodeId, NodeKind,
    OracleRef, PausePolicy, SlotConfig, SlotTransport, Stage, StageId, SwarmGraph, SwarmGraphOp, SwarmLimits,
};
pub use machine::{
    ArtifactWait, NodeRuntimeState, PendingMutation, RunStatus, StageReceipt, SuggestionRecord, SwarmState, advance,
};
#[cfg(feature = "manifest")]
pub use manifest::{SWARM_TOML_NAME, SwarmManifest, SwarmManifestError, parse_swarm_toml};
