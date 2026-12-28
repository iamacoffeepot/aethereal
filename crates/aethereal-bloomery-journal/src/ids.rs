//! Typed domain identifiers for Bloomery projects, stages, agents, swarm runs, and Merkle head references.
//!
//! All internal Bloomery state, events, and actor messages carry these structured values rather than formatted
//! composite strings (`"stage-<N>"`, `"agent-<id>-g<gen>"`, `"swarm-<N>"`, `"branch/desk-agent-<id>"`). String
//! serialization happens only at substrate/wire boundaries (such as `CorkBoard` pin keys, Merkle `Symbol` heads, or
//! generic `SessionId` wire names) and is never parsed back into integers internally.

use crate::{Symbol, SymbolError};
use aethereal_data::{Evolve, Key, Plain, Str, text};
use alloc::string::String;
use core::fmt;

/// Curated Studio-flavored adjectives paired with [`STAGE_CODENAME_NOUNS`] (coprime lengths 29 x 23 = 667 unique names).
const STAGE_CODENAME_ADJECTIVES: [&str; 29] = [
    "Bubble", "Amber", "Paper", "Mossy", "Cedar", "Velvet", "Mist", "Lantern", "Pebble", "Clover", "Bento", "Matcha",
    "Coral", "Indigo", "Plum", "Mochi", "Solar", "Ginkgo", "Cloud", "Breeze", "Tide", "Frost", "Honey", "Cinder",
    "Sakura", "Jade", "Saffron", "Dewdrop", "Starlit",
];

/// Curated creature and nature nouns paired with [`STAGE_CODENAME_ADJECTIVES`] (coprime lengths 29 x 23 = 667).
const STAGE_CODENAME_NOUNS: [&str; 23] = [
    "Shiba", "Kitsune", "Crane", "Tanuki", "Koi", "Finch", "Otter", "Moth", "Wren", "Fox", "Panda", "Sparrow", "Gecko",
    "Heron", "Badger", "Cicada", "Firefly", "Newt", "Owl", "Rabbit", "Turtle", "Swallow", "Cat",
];

/// Stable numeric identifier for one isolated Bloomery project stage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.project_id")]
pub struct ProjectId(pub u32);

impl ProjectId {
    /// Well-known built-in Pong demo project stage identifier.
    pub const PONG: Self = Self(1);
    /// Well-known built-in Particle Sandbox demo project stage identifier.
    pub const SANDBOX: Self = Self(2);

    /// Constructs a project identifier from its 1-based ordinal number.
    #[must_use]
    pub const fn new(number: u32) -> Self {
        Self(number)
    }

    /// Underlying numeric project ordinal.
    #[must_use]
    pub const fn number(self) -> u32 {
        self.0
    }

    /// Next sequential project identifier (`self + 1`, saturating).
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// Maps this project identifier to a playful, deterministic two-word codename (`1 => "Bubble Shiba"`,
    /// `2 => "Amber Kitsune"`, `6 => "Velvet Finch"`), collision-free across `1..=667`.
    #[must_use]
    pub fn codename(self) -> Str {
        let index = usize::try_from(self.0.saturating_sub(1)).unwrap_or(0);
        let adjective = STAGE_CODENAME_ADJECTIVES[index % STAGE_CODENAME_ADJECTIVES.len()];
        let noun = STAGE_CODENAME_NOUNS[index % STAGE_CODENAME_NOUNS.len()];
        text!("{adjective} {noun}")
    }

    /// Substrate-only `CorkBoard` pin name formatted at the board boundary. Never parsed back into a `ProjectId`.
    #[must_use]
    pub fn pin_label(self) -> Str {
        text!("project-{}", self.0)
    }
}

impl fmt::Display for ProjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "project#{}", self.0)
    }
}

/// Top-level Bloomery workspace stage identity: either the built-in Void home stage or an isolated project.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.stage_id")]
pub enum StageId {
    /// Built-in Studio Void home stage.
    #[default]
    Void,
    /// Isolated user or bundled project stage.
    Project(ProjectId),
}

impl StageId {
    /// Whether this stage is the built-in Void stage.
    #[must_use]
    pub const fn is_void(self) -> bool {
        matches!(self, Self::Void)
    }

    /// The inner [`ProjectId`] when this stage is an isolated project, or `None` for Void.
    #[must_use]
    pub const fn project(self) -> Option<ProjectId> {
        match self {
            Self::Void => None,
            Self::Project(project) => Some(project),
        }
    }

    /// Default human display title when no custom title is set.
    #[must_use]
    pub fn default_title(self) -> Str {
        match self {
            Self::Void => Str::from_static("Void"),
            Self::Project(project) => project.codename(),
        }
    }

    /// Substrate-only `CorkBoard` pin name when this stage is a project, or `None` for Void.
    #[must_use]
    pub fn pin_label(self) -> Option<Str> {
        self.project().map(ProjectId::pin_label)
    }
}

impl fmt::Display for StageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Void => f.write_str("void"),
            Self::Project(project) => write!(f, "{project}"),
        }
    }
}

/// Active foreground target on Bloomery's `Board` layer: either a workspace stage or the built-in UI scratchpad lens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.board_stage")]
pub enum BoardStage {
    /// Built-in Void stage.
    #[default]
    Void,
    /// Built-in UI scratchpad lens override.
    Scratchpad,
    /// Isolated project stage.
    Project(ProjectId),
}

impl BoardStage {
    /// Converts a workspace [`StageId`] into a board target.
    #[must_use]
    pub const fn from_stage(stage: StageId) -> Self {
        match stage {
            StageId::Void => Self::Void,
            StageId::Project(project) => Self::Project(project),
        }
    }

    /// Whether this board target is the built-in scratchpad lens.
    #[must_use]
    pub const fn is_scratchpad(self) -> bool {
        matches!(self, Self::Scratchpad)
    }

    /// Inner [`ProjectId`] when targeting a project stage.
    #[must_use]
    pub const fn project(self) -> Option<ProjectId> {
        match self {
            Self::Project(project) => Some(project),
            Self::Void | Self::Scratchpad => None,
        }
    }
}

/// Temporary `Board`-layer lens override controlled by `Desk`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.lens_pin")]
pub enum LensPin {
    /// Display the active project or Void stage.
    #[default]
    Stage,
    /// Temporarily foreground the built-in UI scratchpad screen.
    Scratchpad,
}

/// Stable numeric identifier for one durable Bloomery peer agent across all of its session generations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.agent_id")]
pub struct AgentId(pub u32);

impl AgentId {
    /// Reserved root identifier for the Void `Main` orchestrator.
    pub const MAIN: Self = Self(0);

    /// Constructs an agent identifier from its numeric ordinal.
    #[must_use]
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Underlying numeric identifier.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Next sequential agent identifier (`self + 1`, saturating).
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// Builds the typed [`AgentSessionId`] for `generation` of this agent.
    #[must_use]
    pub const fn session(self, generation: u32) -> AgentSessionId {
        AgentSessionId { agent: self, generation }
    }
}

impl fmt::Display for AgentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "agent#{}", self.0)
    }
}

/// Typed session identity pairing a durable [`AgentId`] with its 1-based context generation counter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.agent_session_id")]
pub struct AgentSessionId {
    /// Owning durable agent identifier.
    pub agent: AgentId,
    /// 1-based generation number incremented on context compaction or detached recovery.
    pub generation: u32,
}

impl AgentSessionId {
    /// Constructs a session identifier for `(agent, generation)`.
    #[must_use]
    pub const fn new(agent: AgentId, generation: u32) -> Self {
        Self { agent, generation }
    }

    /// Returns the next generation identifier for the same agent.
    #[must_use]
    pub const fn next_generation(self) -> Self {
        Self { agent: self.agent, generation: self.generation.saturating_add(1) }
    }

    /// Wire-only string key formatted when registering with generic `SessionId` boundaries.
    #[must_use]
    pub fn wire_session_key(self) -> Str {
        text!("a{}-g{}", self.agent.0, self.generation)
    }
}

impl fmt::Display for AgentSessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "agent#{}@g{}", self.agent.0, self.generation)
    }
}

/// Stable numeric identifier for one durable Swarm run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm_run_id")]
pub struct SwarmRunId(pub u32);

impl SwarmRunId {
    /// Constructs a swarm run identifier from its 1-based sequence number.
    #[must_use]
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Underlying numeric sequence identifier.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Next sequential run identifier (`self + 1`, saturating).
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

impl fmt::Display for SwarmRunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "swarm#{}", self.0)
    }
}

/// Typed Merkle/Git branch head reference replacing ad-hoc slash-prefixed strings across Bloomery.
///
/// Convert to a Merkle [`Symbol`] strictly at storage or wire boundaries via [`Self::to_symbol`].
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Evolve)]
#[kind(name = "bloomery.head_ref")]
pub enum HeadRef {
    /// Canonical engine main head (`engine/main`).
    #[default]
    EngineMain,
    /// Live deployed engine head (`engine/deployed`).
    EngineDeployed,
    /// Upstream remote-tracking engine head (`engine/upstream`).
    EngineUpstream,
    /// Isolated workspace branch for one project (`project/<id>`).
    Project(ProjectId),
    /// Isolated feature branch owned by one durable Desk peer agent (`branch/desk-agent-<id>`).
    DeskAgent(AgentId),
    /// Isolated worker branch owned by one node lane inside a Swarm run (`branch/swarm-<run>-<lane>`).
    SwarmWorker {
        /// Owning swarm run identifier.
        run: SwarmRunId,
        /// Worker lane or node slug.
        lane: Str,
    },
    /// Explicit user-named feature branch (`branch/<name>`).
    Branch(Str),
}

impl HeadRef {
    /// Formats the canonical Merkle/Git ref name at the storage or wire boundary.
    #[must_use]
    pub fn to_ref_name(&self) -> Str {
        match self {
            Self::EngineMain => Str::from_static("engine/main"),
            Self::EngineDeployed => Str::from_static("engine/deployed"),
            Self::EngineUpstream => Str::from_static("engine/upstream"),
            Self::Project(project) => text!("project/{}", project.0),
            Self::DeskAgent(agent) => text!("branch/desk-agent-{}", agent.0),
            Self::SwarmWorker { run, lane } => {
                let sanitized = sanitize_head_segment(lane.as_str(), "worker", 80);
                text!("branch/swarm-{}-{sanitized}", run.0)
            }
            Self::Branch(name) => {
                let trimmed = name.as_str().trim();
                let clean = trimmed.strip_prefix("branch/").unwrap_or(trimmed);
                text!("branch/{clean}")
            }
        }
    }

    /// Converts this typed reference into a validated Merkle [`Symbol`] at the journal storage boundary.
    ///
    /// # Errors
    ///
    /// Returns [`SymbolError`] if an explicit [`Self::Branch`] name contains disallowed characters or exceeds
    /// [`Symbol`] bounds.
    pub fn to_symbol(&self) -> Result<Symbol, SymbolError> {
        let name = self.to_ref_name();
        Symbol::parse(name.as_str())
    }
}

impl fmt::Display for HeadRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.to_ref_name().as_str())
    }
}

fn sanitize_head_segment(raw: &str, fallback: &str, max_bytes: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::from(fallback);
    }
    let mut out = String::with_capacity(trimmed.len().min(max_bytes));
    for ch in trimmed.chars() {
        let mapped = if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            ch
        } else {
            '-'
        };
        if out.len() + mapped.len_utf8() > max_bytes {
            break;
        }
        out.push(mapped);
    }
    if out.is_empty() {
        String::from(fallback)
    } else {
        out
    }
}

impl Key for ProjectId {}

impl Key for StageId {}

impl Key for BoardStage {}

impl Key for LensPin {}

impl Key for AgentId {}

impl Key for AgentSessionId {}

impl Key for SwarmRunId {}

impl Key for HeadRef {}

#[cfg(test)]
mod tests {
    use super::{AgentId, HeadRef, ProjectId, StageId, SwarmRunId};
    use aethereal_data::Str;
    use alloc::collections::BTreeSet;

    #[test]
    fn project_codename_is_deterministic_distinct_and_replaces_boring_stage_numbers() {
        // Catches duplicate default codenames across the first 600 projects or regressions back to "Stage N".
        assert_eq!(ProjectId::new(1).codename().as_str(), "Bubble Shiba");
        assert_eq!(ProjectId::new(6).codename().as_str(), "Velvet Finch");
        assert_ne!(ProjectId::new(6).codename().as_str(), "Stage 6");
        assert_eq!(StageId::Void.default_title().as_str(), "Void");

        let mut seen = BTreeSet::new();
        for number in 1..=600_u32 {
            let name = ProjectId::new(number).codename();
            assert!(!name.as_str().starts_with("Stage "), "unexpected boring title for {number}: {name}");
            assert!(seen.insert(name.clone()), "collision at project {number}: {name}");
        }
    }

    #[test]
    fn head_ref_formats_canonical_symbols_only_at_storage_boundary() {
        // Catches malformed Merkle head symbols produced from typed HeadRef variants.
        assert_eq!(HeadRef::EngineMain.to_symbol().expect("main").as_str(), "engine/main");
        assert_eq!(HeadRef::Project(ProjectId::new(3)).to_symbol().expect("proj").as_str(), "project/3");
        assert_eq!(HeadRef::DeskAgent(AgentId::new(7)).to_symbol().expect("agent").as_str(), "branch/desk-agent-7");
        assert_eq!(
            HeadRef::SwarmWorker { run: SwarmRunId::new(2), lane: Str::from_static("mesh worker") }
                .to_symbol()
                .expect("swarm")
                .as_str(),
            "branch/swarm-2-mesh-worker"
        );
    }
}
