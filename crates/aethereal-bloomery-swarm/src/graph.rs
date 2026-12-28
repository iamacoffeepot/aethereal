//! Composable multi-stage [`SwarmGraph`] DAG model, typed node kinds, oracle references, stability limits, and
//! journal-versioned live mutation operations (Bloomery ADR-0006).

use crate::critique::{CritiqueCard, InfoFence};
use crate::mounts::PinnedMount;
use aethereal_bloomery_journal::{ProjectId, SwarmRunId};
use aethereal_data::{Digest, Evolve, Key, Plain, Str, text};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// Default maximum simultaneous ACP sessions allowed inside one swarm run.
pub const DEFAULT_MAX_CONCURRENT_SESSIONS: u8 = 3;

/// Default maximum rework iterations along any `Rework` loop edge before pausing.
pub const DEFAULT_MAX_REWORK_ROUNDS: u16 = 4;

/// Default maximum total agent turns across a swarm run before pausing.
pub const DEFAULT_MAX_TURNS: u32 = 64;

/// Default per-turn timeout in milliseconds (30 minutes).
pub const DEFAULT_TURN_TIMEOUT_MILLIS: u64 = 1_800_000;

/// Default minimum cooldown between background `Watcher` waves in milliseconds (15 minutes).
pub const DEFAULT_WATCHER_COOLDOWN_MILLIS: u64 = 900_000;

/// Stable identifier of a [`Stage`] inside a [`SwarmGraph`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.stage_id")]
pub struct StageId(pub Str);

impl StageId {
    /// Creates a stage identifier from static text.
    #[must_use]
    pub const fn from_static(name: &'static str) -> Self {
        Self(Str::from_static(name))
    }

    /// Returns the underlying string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Stable identifier of a [`Node`] inside a [`SwarmGraph`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.node_id")]
pub struct NodeId(pub Str);

impl NodeId {
    /// Creates a node identifier from static text.
    #[must_use]
    pub const fn from_static(name: &'static str) -> Self {
        Self(Str::from_static(name))
    }

    /// Returns the underlying string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl Key for StageId {}

impl Key for NodeId {}

/// Composite typed key identifying one spawned ACP slot (`(run, node)`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.slot_key")]
pub struct SwarmSlotKey {
    /// Owning swarm run identifier.
    pub run: SwarmRunId,
    /// Node identifier within that run's graph.
    pub node: NodeId,
}

impl Key for SwarmSlotKey {}

impl SwarmSlotKey {
    /// Constructs a slot key from its run and node identifiers.
    #[must_use]
    pub const fn new(run: SwarmRunId, node: NodeId) -> Self {
        Self { run, node }
    }
}

impl fmt::Display for SwarmSlotKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.run, self.node.as_str())
    }
}

/// Typed identifier for one escalated `TasteFork` decision card.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.taste_fork_id")]
pub struct TasteForkId {
    /// Originating gate node identifier.
    pub gate: NodeId,
    /// Monotonic turn or sequence counter within the run.
    pub turn: u32,
}

impl Key for TasteForkId {}

impl TasteForkId {
    /// Constructs a taste-fork identifier from its gate and turn counter.
    #[must_use]
    pub const fn new(gate: NodeId, turn: u32) -> Self {
        Self { gate, turn }
    }
}

impl fmt::Display for TasteForkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.gate.as_str(), self.turn)
    }
}

/// Typed identifier for one cross-project federated artifact request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.artifact_request_id")]
pub struct ArtifactRequestId {
    /// Requesting swarm run identifier.
    pub run: SwarmRunId,
    /// 1-based monotonic request sequence assigned by the host director.
    pub seq: u64,
}

impl Key for ArtifactRequestId {}

impl ArtifactRequestId {
    /// Constructs an artifact request identifier from its requesting run and sequence number.
    #[must_use]
    pub const fn new(run: SwarmRunId, seq: u64) -> Self {
        Self { run, seq }
    }

    /// Default local mount path inside the requesting swarm's isolated branch.
    #[must_use]
    pub fn default_mount_path(self) -> Str {
        text!("mounts/r{}-{}", self.run.raw(), self.seq)
    }
}

impl fmt::Display for ArtifactRequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#req{}", self.run, self.seq)
    }
}

/// Typed identifier for one background `Watcher` suggestion row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.suggestion_id")]
pub struct SuggestionId {
    /// Owning swarm run identifier.
    pub run: SwarmRunId,
    /// 1-based monotonic suggestion sequence assigned by the host director.
    pub seq: u64,
}

impl Key for SuggestionId {}

impl SuggestionId {
    /// Constructs a suggestion identifier from its owning run and sequence number.
    #[must_use]
    pub const fn new(run: SwarmRunId, seq: u64) -> Self {
        Self { run, seq }
    }
}

impl fmt::Display for SuggestionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#sug{}", self.run, self.seq)
    }
}

/// Structured numeric ceiling or floor attached to an [`OracleRef`] (fixed-point micro-units so `Eq` and `Plain` hold).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.oracle_threshold")]
pub struct OracleThreshold {
    /// Normalized canonical metric key matching [`crate::visual::MetricReadout::name`].
    pub key: Str,
    /// Human-readable metric display label (for example `"Triangles"`, `"Frame Time"`).
    pub display_name: Str,
    /// Spelled-out or standard unit label (for example `"tris"`, `"millis"`, `"%"`).
    pub unit: Str,
    /// Fixed-point numeric threshold scaled by `1_000_000` (`1.0` => `1_000_000`).
    pub limit_micros: i64,
    /// Concise human-formatted bound text (for example `"260000"`, `"1.0"`).
    pub limit_text: Str,
    /// Whether passing values must be greater than or equal to `limit_micros`.
    pub higher_is_better: bool,
}

impl OracleThreshold {
    /// Fixed-point scaling factor (`1e6`) for [`Self::limit_micros`].
    pub const MICROS_PER_UNIT: f64 = 1_000_000.0;

    /// Constructs a structured upper-bound threshold (`actual <= limit`).
    #[must_use]
    pub const fn max(key: Str, display_name: Str, unit: Str, limit_micros: i64, limit_text: Str) -> Self {
        Self { key, display_name, unit, limit_micros, limit_text, higher_is_better: false }
    }

    /// Constructs a structured lower-bound threshold (`actual >= limit`).
    #[must_use]
    pub const fn min(key: Str, display_name: Str, unit: Str, limit_micros: i64, limit_text: Str) -> Self {
        Self { key, display_name, unit, limit_micros, limit_text, higher_is_better: true }
    }

    /// Numeric bound converted back to `f64` for comparison against worker metric readouts.
    #[must_use]
    #[allow(clippy::cast_precision_loss, reason = "metric bounds are bounded human-scale quantities")]
    pub fn limit_value(&self) -> f64 {
        (self.limit_micros as f64) / Self::MICROS_PER_UNIT
    }
}

/// Stable identifier of an [`Edge`] inside a [`SwarmGraph`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.edge_id")]
pub struct EdgeId(pub Str);

impl EdgeId {
    /// Creates an edge identifier from static text.
    #[must_use]
    pub const fn from_static(name: &'static str) -> Self {
        Self(Str::from_static(name))
    }

    /// Returns the underlying string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Where an ACP slot runs: a local trusted profile or a remote Streamable HTTP/WebSocket ACP worker endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.slot_transport")]
pub enum SlotTransport {
    /// Trusted local stdio ACP profile registered with `aethereal-acp` (for example, `"agy"`).
    LocalProfile {
        /// Registered profile name.
        profile: Str,
    },
    /// Remote Streamable HTTP or WebSocket ACP worker endpoint.
    RemoteHttp {
        /// Endpoint URL (`http://`, `https://`, `ws://`, or `wss://`).
        endpoint: Str,
        /// Optional secret name resolved by the host secret store for Bearer authentication (never a raw secret).
        #[evolve(default)]
        auth_secret: Option<Str>,
    },
}

impl Default for SlotTransport {
    fn default() -> Self {
        Self::LocalProfile { profile: text!("agy") }
    }
}

/// Model, transport, and tool-fence configuration bound to a `Worker`, `ExpertGate`, or `Watcher` node.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.slot_config")]
pub struct SlotConfig {
    /// Local profile or remote ACP endpoint.
    #[evolve(nested)]
    pub transport: SlotTransport,
    /// Optional provider/model override (empty uses project default).
    pub model: Str,
    /// Optional reasoning/thought effort override (for example, `"high"`).
    pub effort: Str,
    /// Host-enforced MCP tool fence.
    pub fence: InfoFence,
}

impl SlotConfig {
    /// Default local ACP configuration with an explicit [`InfoFence`].
    #[must_use]
    pub fn local(fence: InfoFence) -> Self {
        Self { transport: SlotTransport::default(), model: Str::from_static(""), effort: text!("high"), fence }
    }

    /// Remote Streamable HTTP/WebSocket ACP configuration with an explicit [`InfoFence`].
    #[must_use]
    pub fn remote(endpoint: Str, auth_secret: Option<Str>, fence: InfoFence) -> Self {
        Self {
            transport: SlotTransport::RemoteHttp { endpoint, auth_secret },
            model: Str::from_static(""),
            effort: text!("high"),
            fence,
        }
    }
}

/// Locked ground-truth oracle attached to a stage or node before execution begins.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.oracle_ref")]
pub struct OracleRef {
    /// Human-readable label (for example, `"refs/cast_reference_sheet.png"` or `"Frame Time <= 1.0 millis"`).
    pub label: Str,
    /// Optional content-addressed BLAKE3 digest pinning a read-only cross-project or local artifact.
    pub pinned_digest: Option<Digest>,
    /// Optional source project when mounted read-only from another isolated project.
    pub source_project: Option<ProjectId>,
    /// Optional structured numeric ceiling or floor evaluated without string splitting.
    #[evolve(default)]
    pub threshold: Option<OracleThreshold>,
}

impl OracleRef {
    /// Creates an unpinned symbolic oracle reference (such as a local project path or prose requirement).
    #[must_use]
    pub const fn labeled(label: Str) -> Self {
        Self { label, pinned_digest: None, source_project: None, threshold: None }
    }

    /// Creates a structured numeric-threshold oracle reference.
    #[must_use]
    pub const fn with_threshold(label: Str, threshold: OracleThreshold) -> Self {
        Self { label, pinned_digest: None, source_project: None, threshold: Some(threshold) }
    }

    /// Creates a read-only BLAKE3-pinned cross-project artifact mount.
    #[must_use]
    pub const fn pinned(label: Str, source_project: ProjectId, digest: Digest) -> Self {
        Self { label, pinned_digest: Some(digest), source_project: Some(source_project), threshold: None }
    }
}

/// One of the six typed node kinds in a [`SwarmGraph`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.node_kind")]
pub enum NodeKind {
    /// Immutable locked ground truth wired into downstream stages or gates.
    Oracle {
        /// Attached oracle references and hard numeric bounds.
        oracles: Vec<OracleRef>,
    },
    /// Active write worker executing on its own isolated project branch.
    Worker {
        /// Scoped workspace target slice (crate path, asset lane, or subsystem).
        target_slice: Str,
        /// ACP slot configuration.
        #[evolve(nested)]
        slot: SlotConfig,
    },
    /// Blocking gate or injected specialist panel emitting `Pass`, `Rework`, `Analysis`, or `TasteFork`.
    ExpertGate {
        /// Six-part critique specification.
        card: CritiqueCard,
        /// ACP slot configuration.
        #[evolve(nested)]
        slot: SlotConfig,
    },
    /// Non-blocking, strictly read-only background reviewer populating the Suggestion Table.
    Watcher {
        /// Diagnostic card governing what the watcher flags.
        card: CritiqueCard,
        /// ACP slot configuration (must carry [`InfoFence::ReadOnlyWatcher`]).
        #[evolve(nested)]
        slot: SlotConfig,
    },
    /// Explicit human checkpoint (`TasteFork`, stage sign-off, or Patch Queue merge).
    OwnerGate {
        /// Whether passing through this node enqueues a Patch Queue entry.
        enqueues_patch: bool,
    },
    /// Shared durable communication bus and task ledger spanning the graph.
    Board,
}

/// One typed node placed inside a [`Stage`] of a [`SwarmGraph`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.node")]
pub struct Node {
    /// Stable unique node identifier.
    pub id: NodeId,
    /// Owning stage identifier.
    pub stage_id: StageId,
    /// Concise display title.
    pub title: Str,
    /// Node role and configuration.
    #[evolve(nested)]
    pub kind: NodeKind,
}

/// Logical grouping of nodes forming one step of a multi-stage [`SwarmGraph`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.stage")]
pub struct Stage {
    /// Stable unique stage identifier.
    pub id: StageId,
    /// Concise stage label displayed on the Center Topology Map.
    pub title: Str,
    /// Monotonic display order.
    pub order: u16,
}

/// Condition under which an [`Edge`] routes the baton from `from` to `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.edge_condition")]
pub enum EdgeCondition {
    /// Unconditional handoff (for example, `Oracle -> Worker` or `Worker -> ExpertGate`).
    Always,
    /// Routes when an upstream `ExpertGate` emits `Pass`.
    Pass,
    /// Loops back when an upstream `ExpertGate` emits `Rework`.
    Rework,
    /// Forwards injected specialist `Analysis` into a downstream worker or stage.
    Analysis,
    /// Routes to `OwnerGate` when an `ExpertGate` emits `TasteFork`.
    TasteFork,
}

/// Directed baton edge between two nodes inside a [`SwarmGraph`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.edge")]
pub struct Edge {
    /// Stable unique edge identifier.
    pub id: EdgeId,
    /// Source node id.
    pub from: NodeId,
    /// Destination node id.
    pub to: NodeId,
    /// Routing condition.
    pub condition: EdgeCondition,
}

/// When the swarm pauses to ask for human input.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.pause_policy")]
pub enum PausePolicy {
    /// Run autonomously until completion or stability limits.
    Never,
    /// Auto-loop objective `Rework` and pause only on `TasteFork` or `OwnerGate`.
    #[default]
    TasteForkOnly,
    /// Pause after every evaluation round for owner inspection.
    EveryRound,
}

/// Hard stability bounds protecting CPU, API quota, and rework loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.limits")]
pub struct SwarmLimits {
    /// Maximum ACP sessions executing simultaneously.
    pub max_concurrent_sessions: u8,
    /// Maximum `Rework` loop cycles before transitioning to `Paused`.
    pub max_rework_rounds: u16,
    /// Maximum total turns across the entire run before transitioning to `Paused`.
    pub max_turns: u32,
    /// Per-turn timeout in milliseconds.
    pub turn_timeout_millis: u64,
    /// Minimum cooldown between background `Watcher` waves in milliseconds.
    pub watcher_cooldown_millis: u64,
}

impl Default for SwarmLimits {
    fn default() -> Self {
        Self {
            max_concurrent_sessions: DEFAULT_MAX_CONCURRENT_SESSIONS,
            max_rework_rounds: DEFAULT_MAX_REWORK_ROUNDS,
            max_turns: DEFAULT_MAX_TURNS,
            turn_timeout_millis: DEFAULT_TURN_TIMEOUT_MILLIS,
            watcher_cooldown_millis: DEFAULT_WATCHER_COOLDOWN_MILLIS,
        }
    }
}

/// Complete, versioned, project-isolated swarm topology.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.graph")]
pub struct SwarmGraph {
    /// Monotonic version incremented on every `SwarmGraphMutated` batch.
    pub version: u32,
    /// Blueprint name or custom label.
    pub blueprint_name: Str,
    /// Declared stages.
    pub stages: Vec<Stage>,
    /// Declared nodes across all stages.
    #[evolve(nested)]
    pub nodes: Vec<Node>,
    /// Directed edges connecting nodes.
    pub edges: Vec<Edge>,
    /// Hard stability limits.
    pub limits: SwarmLimits,
    /// Human escalation policy.
    pub pause_policy: PausePolicy,
    /// Read-only BLAKE3-pinned cross-project mounts resolved as `Node::Link(BranchLink { follow: false })`.
    #[evolve(default)]
    pub pinned_mounts: Vec<PinnedMount>,
}

/// Why [`SwarmGraph::validate`] rejected a topology.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphValidationError {
    /// Graph must contain at least one stage.
    NoStages,
    /// Graph must contain at least one node.
    NoNodes,
    /// Two stages share the same [`StageId`].
    DuplicateStageId(StageId),
    /// Two nodes share the same [`NodeId`].
    DuplicateNodeId(NodeId),
    /// Two edges share the same [`EdgeId`].
    DuplicateEdgeId(EdgeId),
    /// A node references a [`StageId`] that does not exist.
    UnknownStage {
        /// Node carrying the dangling stage reference.
        node: NodeId,
        /// Missing stage id.
        stage: StageId,
    },
    /// An edge references a [`NodeId`] that does not exist.
    UnknownEdgeEndpoint {
        /// Edge carrying the dangling endpoint.
        edge: EdgeId,
        /// Missing node id.
        endpoint: NodeId,
    },
    /// An edge connects a node directly to itself.
    SelfLoop(EdgeId),
    /// A `Watcher` node must carry [`InfoFence::ReadOnlyWatcher`] so it can never mutate branches.
    WatcherNotReadOnly(NodeId),
    /// A `Worker` node must carry [`InfoFence::ScopedWorker`].
    WorkerInvalidFence(NodeId),
    /// An `ExpertGate` must never be granted [`InfoFence::ScopedWorker`].
    GateHasWriteFence(NodeId),
    /// `max_concurrent_sessions` and `max_turns` must both be at least 1.
    ZeroLimit,
    /// Non-rework edges contain a cycle (only `EdgeCondition::Rework` edges may form feedback loops).
    ForwardCycleDetected,
    /// A declared read-only cross-project [`PinnedMount`] failed validation or duplicated a mount path.
    InvalidPinnedMount(Str),
}

impl fmt::Display for GraphValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoStages => write!(f, "swarm graph must declare at least one stage"),
            Self::NoNodes => write!(f, "swarm graph must declare at least one node"),
            Self::DuplicateStageId(id) => write!(f, "duplicate stage id `{}`", id.as_str()),
            Self::DuplicateNodeId(id) => write!(f, "duplicate node id `{}`", id.as_str()),
            Self::DuplicateEdgeId(id) => write!(f, "duplicate edge id `{}`", id.as_str()),
            Self::UnknownStage { node, stage } => {
                write!(f, "node `{}` references unknown stage `{}`", node.as_str(), stage.as_str())
            }
            Self::UnknownEdgeEndpoint { edge, endpoint } => {
                write!(f, "edge `{}` references unknown node `{}`", edge.as_str(), endpoint.as_str())
            }
            Self::SelfLoop(edge) => write!(f, "edge `{}` forms a self-loop", edge.as_str()),
            Self::WatcherNotReadOnly(node) => {
                write!(f, "watcher `{}` must use InfoFence::ReadOnlyWatcher", node.as_str())
            }
            Self::WorkerInvalidFence(node) => {
                write!(f, "worker `{}` must use InfoFence::ScopedWorker", node.as_str())
            }
            Self::GateHasWriteFence(node) => {
                write!(f, "expert gate `{}` must not hold InfoFence::ScopedWorker", node.as_str())
            }
            Self::ZeroLimit => write!(f, "max_concurrent_sessions and max_turns must be >= 1"),
            Self::ForwardCycleDetected => {
                write!(f, "forward edges contain a cycle; only EdgeCondition::Rework may loop back")
            }
            Self::InvalidPinnedMount(detail) => write!(f, "invalid pinned mount: {}", detail.as_str()),
        }
    }
}

impl Error for GraphValidationError {}

impl SwarmGraph {
    /// Looks up a node by identifier.
    #[must_use]
    pub fn node(&self, id: &NodeId) -> Option<&Node> {
        self.nodes.iter().find(|node| &node.id == id)
    }

    /// Looks up a mutable node by identifier.
    #[must_use]
    pub fn node_mut(&mut self, id: &NodeId) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|node| &node.id == id)
    }

    /// Returns all outgoing edges from `from` matching `condition`.
    #[must_use]
    pub fn outgoing(&self, from: &NodeId, condition: EdgeCondition) -> Vec<&Edge> {
        self.edges.iter().filter(|edge| &edge.from == from && edge.condition == condition).collect()
    }

    /// Validates structural integrity, tool-fence invariants, limits, and forward-edge acyclicity.
    pub fn validate(&self) -> Result<(), GraphValidationError> {
        if self.stages.is_empty() {
            return Err(GraphValidationError::NoStages);
        }
        if self.nodes.is_empty() {
            return Err(GraphValidationError::NoNodes);
        }
        if self.limits.max_concurrent_sessions == 0 || self.limits.max_turns == 0 {
            return Err(GraphValidationError::ZeroLimit);
        }

        let mut stage_ids = BTreeSet::new();
        for stage in &self.stages {
            if !stage_ids.insert(stage.id.clone()) {
                return Err(GraphValidationError::DuplicateStageId(stage.id.clone()));
            }
        }

        let mut node_ids = BTreeSet::new();
        for node in &self.nodes {
            if !node_ids.insert(node.id.clone()) {
                return Err(GraphValidationError::DuplicateNodeId(node.id.clone()));
            }
            if !stage_ids.contains(&node.stage_id) {
                return Err(GraphValidationError::UnknownStage { node: node.id.clone(), stage: node.stage_id.clone() });
            }
            validate_node_fence(node)?;
        }

        let mut edge_ids = BTreeSet::new();
        for edge in &self.edges {
            if !edge_ids.insert(edge.id.clone()) {
                return Err(GraphValidationError::DuplicateEdgeId(edge.id.clone()));
            }
            if edge.from == edge.to {
                return Err(GraphValidationError::SelfLoop(edge.id.clone()));
            }
            if !node_ids.contains(&edge.from) {
                return Err(GraphValidationError::UnknownEdgeEndpoint {
                    edge: edge.id.clone(),
                    endpoint: edge.from.clone(),
                });
            }
            if !node_ids.contains(&edge.to) {
                return Err(GraphValidationError::UnknownEdgeEndpoint {
                    edge: edge.id.clone(),
                    endpoint: edge.to.clone(),
                });
            }
        }

        let mut mount_paths = BTreeSet::new();
        for mount in &self.pinned_mounts {
            mount.validate().map_err(GraphValidationError::InvalidPinnedMount)?;
            if !mount_paths.insert(mount.mount_path.clone()) {
                return Err(GraphValidationError::InvalidPinnedMount(text!(
                    "duplicate mount path `{}`",
                    mount.mount_path.as_str()
                )));
            }
        }

        check_forward_acyclic(&node_ids, &self.edges)
    }

    /// Rewrites every `Worker`, `ExpertGate`, and `Watcher` slot in this graph to use a remote ACP endpoint while
    /// preserving each node's [`InfoFence`], model, and effort configuration.
    pub fn apply_remote_transport(&mut self, endpoint: &Str, auth_secret: Option<&Str>) {
        for node in &mut self.nodes {
            match &mut node.kind {
                NodeKind::Worker { slot, .. } | NodeKind::ExpertGate { slot, .. } | NodeKind::Watcher { slot, .. } => {
                    slot.transport =
                        SlotTransport::RemoteHttp { endpoint: endpoint.clone(), auth_secret: auth_secret.cloned() };
                }
                NodeKind::Oracle { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => {}
            }
        }
    }
}

fn validate_node_fence(node: &Node) -> Result<(), GraphValidationError> {
    match &node.kind {
        NodeKind::Watcher { slot, card } => {
            if slot.fence != InfoFence::ReadOnlyWatcher || card.fence != InfoFence::ReadOnlyWatcher {
                return Err(GraphValidationError::WatcherNotReadOnly(node.id.clone()));
            }
        }
        NodeKind::Worker { slot, .. } => {
            if slot.fence != InfoFence::ScopedWorker {
                return Err(GraphValidationError::WorkerInvalidFence(node.id.clone()));
            }
        }
        NodeKind::ExpertGate { slot, card } => {
            if slot.fence == InfoFence::ScopedWorker || card.fence == InfoFence::ScopedWorker {
                return Err(GraphValidationError::GateHasWriteFence(node.id.clone()));
            }
        }
        NodeKind::Oracle { .. } | NodeKind::OwnerGate { .. } | NodeKind::Board => {}
    }
    Ok(())
}

fn check_forward_acyclic(node_ids: &BTreeSet<NodeId>, edges: &[Edge]) -> Result<(), GraphValidationError> {
    let mut visited = BTreeSet::new();
    let mut active = BTreeSet::new();
    for id in node_ids {
        if !visited.contains(id) {
            dfs_forward(id, edges, &mut visited, &mut active)?;
        }
    }
    Ok(())
}

fn dfs_forward(
    current: &NodeId,
    edges: &[Edge],
    visited: &mut BTreeSet<NodeId>,
    active: &mut BTreeSet<NodeId>,
) -> Result<(), GraphValidationError> {
    active.insert(current.clone());
    for edge in edges {
        if edge.condition == EdgeCondition::Rework || &edge.from != current {
            continue;
        }
        if active.contains(&edge.to) {
            return Err(GraphValidationError::ForwardCycleDetected);
        }
        if !visited.contains(&edge.to) {
            dfs_forward(&edge.to, edges, visited, active)?;
        }
    }
    active.remove(current);
    visited.insert(current.clone());
    Ok(())
}

/// One atomic live topology mutation operation carried inside `SwarmGraphMutated`.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.graph_op")]
pub enum SwarmGraphOp {
    /// Adds a new stage to the graph.
    AddStage(Stage),
    /// Adds a new node to an existing stage.
    AddNode(#[evolve(nested)] Node),
    /// Removes a node and all incident edges.
    RemoveNode(NodeId),
    /// Connects two existing nodes with a directed edge.
    ConnectEdge(Edge),
    /// Disconnects an existing edge by identifier.
    DisconnectEdge(EdgeId),
    /// Attaches an additional [`OracleRef`] to an existing `Oracle` node.
    AttachOracle {
        /// Target `Oracle` node identifier.
        oracle_node: NodeId,
        /// Locked oracle reference to append.
        oracle: OracleRef,
    },
    /// Updates a `Worker`, `ExpertGate`, or `Watcher` node's ACP slot configuration.
    UpdateNodeConfig {
        /// Target node identifier.
        node: NodeId,
        /// Replacement slot configuration (must satisfy fence invariants).
        #[evolve(nested)]
        slot: SlotConfig,
    },
    /// Splits an existing edge `target_edge` (`A -> B`) into `A -> gate -> B` (with `outgoing_condition`).
    InsertGateOnEdge {
        /// Existing edge to split.
        target_edge: EdgeId,
        /// New `ExpertGate` or `OwnerGate` node to insert.
        #[evolve(nested)]
        gate: Node,
        /// Edge id for `A -> gate`.
        incoming_edge_id: EdgeId,
        /// Edge id for `gate -> B`.
        outgoing_edge_id: EdgeId,
        /// Routing condition from the injected gate into `B` (for example, `Analysis` or `Pass`).
        outgoing_condition: EdgeCondition,
    },
}
