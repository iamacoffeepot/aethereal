//! `#![no_std]` colony manifest, [`AgentSet`], [`CodeSource`], and colony-relative [`ActorPath`] vocabulary shared
//! across both actor guests/hosts and `no_std` reactor/view bundles (Bloomery ADR-0005 §2.1–2.2).

use aethereal_bloomery_journal::{AgentId, BYTES_PER_WRITTEN, Blob, Head, HeadRef, Ref, Symbol};
use aethereal_bloomery_program::{WasmError, read_wasm_section};
use aethereal_data::{
    ActorPath, Budget, DecodeError, FixedStr, KeyName, KindKey, KindName, Migrate, PathSegment, Plain, Str, from_bytes,
    split_generation_key_name,
};
use alloc::borrow::ToOwned;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// Starter namespace prefix condensed when rendering built-in starter agent paths concisely at LLM prompt and tool
/// boundaries (for example `bloomery.agents.human` -> `human`, `bloomery.agents.default_agent:1` -> `default_agent:1`).
pub const STARTER_AGENT_NAMESPACE: &str = "bloomery.agents.";

/// Qualified actor kind name of the built-in replaceable singleton `HumanActor`.
pub const HUMAN_ACTOR_KIND_NAME: &str = "bloomery.agents.human";

/// Qualified actor kind name of the built-in editable `DefaultAgent`.
pub const DEFAULT_AGENT_KIND_NAME: &str = "bloomery.agents.default_agent";

/// The WebAssembly custom section holding an agent bundle's [`AgentBundleManifest`] (Bloomery ADR-0005 §2.1).
pub const AGENT_SECTION_NAME: &str = "bloomery.agents";

/// Maximum UTF-8 byte length of an agent's static display label.
pub const MAX_AGENT_LABEL_BYTES: usize = 128;

/// Maximum UTF-8 byte length of an agent's embedded default prompt.
pub const MAX_AGENT_PROMPT_BYTES: usize = 16 * 1024;

/// Maximum UTF-8 byte length of an agent's embedded crate name.
pub const MAX_AGENT_CRATE_NAME_BYTES: usize = 128;

/// Maximum UTF-8 byte length of an agent's embedded source file path.
pub const MAX_AGENT_SOURCE_FILE_BYTES: usize = 512;

/// Journal head pointing to the deployed [`AgentSet`] (Bloomery ADR-0005 §2.1).
pub const ACTIVE_AGENTS: Head<AgentSet> = Head::new(Symbol::new("agents/active"));

/// Deployed agent `.wasm` bundles at [`ACTIVE_AGENTS`] (Bloomery ADR-0005 §2.1).
///
/// Stores only content-addressed `.wasm` [`Ref<Blob>`] entries; agent metadata is parsed directly from each module's
/// `bloomery.agents` and `aethereal.declared` custom sections so the set can never drift from its binaries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent_set")]
pub struct AgentSet {
    /// Deployed agent `.wasm` bundles keyed by crate or bundle identifier.
    pub bundles: BTreeMap<FixedStr<64>, Ref<Blob>>,
}

/// Metadata for one exported agent actor decoded from `bloomery.agents` (Bloomery ADR-0005 §2.1).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.manifest")]
pub struct AgentManifest {
    /// Qualified Aethereal actor kind exported in the same module's `aethereal.declared` section.
    pub actor_kind: KindName,
    /// Human-readable display label shown in the Colony tree and agent pickers.
    pub label: Str,
    /// Default system or bootstrap prompt metadata embedded at compile time.
    pub default_prompt: Str,
    /// Journal or stage event [`KindKey`]s this agent subscribes to at `0` LLM tokens.
    pub subscriptions: Vec<KindKey>,
    /// Cargo package name defining this agent (`env!("CARGO_PKG_NAME")`).
    pub crate_name: Str,
    /// Rust source file defining this agent (`file!()`).
    pub source_file: Str,
}

/// All agents declared by one compiled `.wasm` module's `bloomery.agents` section (Bloomery ADR-0005 §2.1).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.bundle_manifest")]
pub struct AgentBundleManifest {
    /// Exported agents in declaration order.
    pub agents: Vec<AgentManifest>,
}

impl AgentBundleManifest {
    /// Finds the agent manifest matching `actor_kind`, if present.
    #[must_use]
    pub fn agent(&self, actor_kind: &KindName) -> Option<&AgentManifest> {
        self.agents.iter().find(|entry| &entry.actor_kind == actor_kind)
    }
}

/// Why reading or validating a `.wasm` module's `bloomery.agents` section failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentManifestError {
    /// The bytes are not a valid WebAssembly module or contain duplicate custom sections.
    Wasm(WasmError),
    /// The module has no `bloomery.agents` custom section.
    MissingSection,
    /// The `bloomery.agents` section bytes failed plain decoding.
    Decode(DecodeError),
    /// The module's `bloomery.agents` section lists zero agents.
    EmptyBundle,
    /// A declared agent has an empty or oversized label.
    InvalidLabel { actor_kind: KindName },
    /// A declared agent has an oversized default prompt.
    InvalidPrompt { actor_kind: KindName },
    /// A declared agent has an oversized crate name.
    InvalidCrateName { actor_kind: KindName },
    /// A declared agent has an oversized source file path.
    InvalidSourceFile { actor_kind: KindName },
    /// A declared agent subscribes to the same event [`KindKey`] more than once.
    DuplicateSubscription { actor_kind: KindName, event: KindKey },
    /// Two agent entries in the same module share an `actor_kind`.
    RepeatedAgent { actor_kind: KindName },
    /// The module has no `aethereal.declared` actor section.
    MissingDeclaredSection,
    /// The module's `aethereal.declared` section could not be decoded or validated.
    InvalidDeclaredSection,
    /// An agent listed in `bloomery.agents` is absent from `aethereal.declared`.
    UndeclaredActor { actor_kind: KindName },
    /// An agent listed in `bloomery.agents` did not opt into ADR-0076 `replaceable` mode in `aethereal.declared`.
    NotReplaceable { actor_kind: KindName },
}

impl fmt::Display for AgentManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wasm(error) => write!(f, "invalid wasm module: {error}"),
            Self::MissingSection => write!(f, "missing `{AGENT_SECTION_NAME}` custom section"),
            Self::Decode(error) => write!(f, "invalid `{AGENT_SECTION_NAME}` section encoding: {error}"),
            Self::EmptyBundle => write!(f, "`{AGENT_SECTION_NAME}` declares zero agents"),
            Self::InvalidLabel { actor_kind } => {
                write!(f, "agent `{}` declares an empty or oversized label", actor_kind.as_str())
            }
            Self::InvalidPrompt { actor_kind } => {
                write!(
                    f,
                    "agent `{}` exceeds max default prompt size ({MAX_AGENT_PROMPT_BYTES} bytes)",
                    actor_kind.as_str()
                )
            }
            Self::InvalidCrateName { actor_kind } => {
                write!(
                    f,
                    "agent `{}` exceeds max crate name size ({MAX_AGENT_CRATE_NAME_BYTES} bytes)",
                    actor_kind.as_str()
                )
            }
            Self::InvalidSourceFile { actor_kind } => {
                write!(
                    f,
                    "agent `{}` exceeds max source file size ({MAX_AGENT_SOURCE_FILE_BYTES} bytes)",
                    actor_kind.as_str()
                )
            }
            Self::DuplicateSubscription { actor_kind, event } => {
                write!(f, "agent `{}` repeats subscribed event kind `{event:?}`", actor_kind.as_str())
            }
            Self::RepeatedAgent { actor_kind } => {
                write!(f, "agent `{}` is declared more than once in `{AGENT_SECTION_NAME}`", actor_kind.as_str())
            }
            Self::MissingDeclaredSection => f.write_str("missing `aethereal.declared` custom section"),
            Self::InvalidDeclaredSection => f.write_str("invalid `aethereal.declared` custom section"),
            Self::UndeclaredActor { actor_kind } => {
                write!(
                    f,
                    "agent `{}` is listed in `{AGENT_SECTION_NAME}` but missing from `aethereal.declared`",
                    actor_kind.as_str()
                )
            }
            Self::NotReplaceable { actor_kind } => {
                write!(
                    f,
                    "agent `{}` in `{AGENT_SECTION_NAME}` must declare `replaceable` in `aethereal.declared` (ADR-0076)",
                    actor_kind.as_str()
                )
            }
        }
    }
}

impl Error for AgentManifestError {}

/// Parses and validates a `.wasm` module's `bloomery.agents` custom section without requiring the host actor runtime
/// (usable inside `#![no_std]` reactors and views).
pub fn read_agent_bundle_manifest(wasm: &[u8]) -> Result<AgentBundleManifest, AgentManifestError> {
    let section_bytes = read_wasm_section(wasm, AGENT_SECTION_NAME)
        .map_err(AgentManifestError::Wasm)?
        .ok_or(AgentManifestError::MissingSection)?;
    let mut budget = Budget::new(section_bytes.len().saturating_mul(BYTES_PER_WRITTEN).max(4096));
    let manifest = from_bytes::<AgentBundleManifest>(section_bytes, &mut budget).map_err(AgentManifestError::Decode)?;
    if manifest.agents.is_empty() {
        return Err(AgentManifestError::EmptyBundle);
    }

    let mut seen_agents = BTreeSet::new();
    for agent in &manifest.agents {
        if !seen_agents.insert(agent.actor_kind.clone()) {
            return Err(AgentManifestError::RepeatedAgent { actor_kind: agent.actor_kind.clone() });
        }
        let label = agent.label.as_str().trim();
        if label.is_empty() || label.len() > MAX_AGENT_LABEL_BYTES {
            return Err(AgentManifestError::InvalidLabel { actor_kind: agent.actor_kind.clone() });
        }
        if agent.default_prompt.as_str().len() > MAX_AGENT_PROMPT_BYTES {
            return Err(AgentManifestError::InvalidPrompt { actor_kind: agent.actor_kind.clone() });
        }
        if agent.crate_name.as_str().len() > MAX_AGENT_CRATE_NAME_BYTES {
            return Err(AgentManifestError::InvalidCrateName { actor_kind: agent.actor_kind.clone() });
        }
        if agent.source_file.as_str().len() > MAX_AGENT_SOURCE_FILE_BYTES {
            return Err(AgentManifestError::InvalidSourceFile { actor_kind: agent.actor_kind.clone() });
        }
        let mut seen_events = BTreeSet::new();
        for &event in &agent.subscriptions {
            if !seen_events.insert(event) {
                return Err(AgentManifestError::DuplicateSubscription { actor_kind: agent.actor_kind.clone(), event });
            }
        }
    }

    Ok(manifest)
}

/// Desired `#[agent]` Rust code source for an agent actor (Bloomery ADR-0005 §2.6, §2.9).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.code_source")]
pub enum CodeSource {
    /// Inherit compiled code from the nearest code-owning ancestor or published `ACTIVE_AGENTS` (`engine/main`).
    #[default]
    Inherit,
    /// Run compiled `#[agent]` WASM from `branch`, reactively resolved by `(tree_hash, crate)` in `Journal`.
    Branch(HeadRef),
}

/// Whether a replaceable `#[agent]` actor is a singleton (`key = ()`, such as `HumanActor`) or keyed/instanced
/// (`key = u64` or a custom `TypedKey`, such as `DefaultAgent` and `BuildMedic`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Migrate)]
#[kind(name = "bloomery.agent.keyed")]
pub enum AgentKeyed {
    /// Singleton replaceable actor whose concrete path key is the generation number alone (`...:0`, `...:1`).
    Singleton,
    /// Instanced replaceable actor whose concrete path key appends `.<generation>` (`...:1.0`, `...:1.1`).
    #[default]
    Instanced,
}

impl AgentKeyed {
    /// Returns `true` when this actor is a singleton (`Keyed::Singleton`).
    #[must_use]
    pub const fn is_singleton(self) -> bool {
        matches!(self, Self::Singleton)
    }
}

/// Strips an ADR-0076 concrete generation suffix from `segment` according to `keyed`, returning the corresponding
/// logical [`PathSegment`].
#[must_use]
pub fn strip_generation_segment(segment: &PathSegment, keyed: AgentKeyed) -> PathSegment {
    let Some(raw_key) = segment.key() else {
        return segment.clone();
    };
    match split_generation_key_name(raw_key, keyed.is_singleton()) {
        Some((Some(logical_key), _)) => PathSegment::instanced(segment.kind().clone(), logical_key),
        Some((None, _)) => PathSegment::new(segment.kind().clone(), &()),
        None => segment.clone(),
    }
}

/// Returns the root colony supervisor [`ActorPath`] (first segment) for any `path` inside the colony tree.
#[must_use]
pub fn colony_supervisor(path: &ActorPath) -> ActorPath {
    match path.segments().next() {
        Some(root) => ActorPath::from_root(&root),
        None => path.clone(),
    }
}

/// Strips any trailing ADR-0076 generation suffix from every segment of `path` to obtain its canonical logical
/// [`ActorPath`] (for example `.../default_agent:1.0` -> `.../default_agent:1`, `.../human:0` -> `.../human`).
#[must_use]
pub fn logical_actor_path(path: &ActorPath) -> ActorPath {
    let mut segs = path.segments();
    let Some(first) = segs.next() else {
        return path.clone();
    };
    let mut out = ActorPath::from_root(&first);
    for seg in segs {
        let stripped = if let Some(key) = seg.key() {
            let raw = key.as_str();
            if raw.contains('.') {
                strip_generation_segment(&seg, AgentKeyed::Instanced)
            } else if seg.kind().as_str() == HUMAN_ACTOR_KIND_NAME {
                strip_generation_segment(&seg, AgentKeyed::Singleton)
            } else {
                seg.clone()
            }
        } else {
            seg.clone()
        };
        if let Ok(next) = out.child(&stripped) {
            out = next;
        }
    }
    out
}

/// Builds the logical [`ActorPath`] of a keyed colony agent beneath `supervisor` (falling back to `supervisor`
/// only if path depth would overflow).
#[must_use]
pub fn colony_agent_path(supervisor: &ActorPath, kind: KindName, key: u64) -> ActorPath {
    let segment = PathSegment::new(kind, &key);
    supervisor.child(&segment).unwrap_or_else(|_| supervisor.clone())
}

/// Returns the canonical logical [`ActorPath`] of `HumanActor` (`<supervisor>/bloomery.agents.human`) beneath the
/// same colony supervisor as `colony_path`.
#[must_use]
pub fn colony_human_path(colony_path: &ActorPath) -> ActorPath {
    let supervisor = colony_supervisor(colony_path);
    let human_segment = PathSegment::new(KindName::new(HUMAN_ACTOR_KIND_NAME), &());
    supervisor.child(&human_segment).unwrap_or(supervisor)
}

/// Returns whether `path`'s leaf segment names the singleton `HumanActor` (`bloomery.agents.human`).
#[must_use]
pub fn is_human_actor_path(path: &ActorPath) -> bool {
    path.last().kind().as_str() == HUMAN_ACTOR_KIND_NAME
}

/// Why parsing a concise colony-relative path string back into a typed [`ActorPath`] failed at ingress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelativePathError {
    /// The input path text was empty or whitespace-only.
    Empty,
    /// One `/` segment was not a valid actor kind or `kind:key` segment.
    InvalidSegment { segment: Str },
    /// Appending the relative segments beneath the colony supervisor exceeded [`ActorPath::MAX_DEPTH`].
    TooDeep,
}

impl fmt::Display for RelativePathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("colony-relative actor path must not be empty"),
            Self::InvalidSegment { segment } => write!(f, "invalid colony actor path segment `{segment}`"),
            Self::TooDeep => write!(f, "colony actor path exceeds max depth of {}", ActorPath::MAX_DEPTH),
        }
    }
}

impl Error for RelativePathError {}

/// Formats a logical [`ActorPath`] concisely relative to `supervisor` for LLM prompt headers and tool output schemas
/// (Bloomery ADR-0005 §2.2).
///
/// Strips the constant `supervisor/` prefix and condenses built-in starter actor kinds beneath
/// [`STARTER_AGENT_NAMESPACE`] (for example `bloomery.agent_bridge/bloomery.agents.default_agent:1/bloomery.agents.build_medic:2`
/// renders as `default_agent:1/build_medic:2`, and `.../bloomery.agents.human` renders as `human`), while preserving
/// user-authored qualified kind names intact (for example `my_game.watchdog:3`). Paths not beneath `supervisor`
/// render as their full canonical path text.
#[must_use]
pub fn format_relative_path(supervisor: &ActorPath, path: &ActorPath) -> Str {
    if !path.is_beneath(supervisor) {
        return Str::from_owned(path.as_str().to_owned());
    }
    let prefix_segments = supervisor.segments().count();
    let mut rendered = String::new();
    for (index, segment) in path.segments().skip(prefix_segments).enumerate() {
        if index > 0 {
            rendered.push('/');
        }
        let kind_str = segment.kind().as_str();
        let short_kind = kind_str
            .strip_prefix(STARTER_AGENT_NAMESPACE)
            .filter(|tail| !tail.is_empty() && !tail.contains('.'))
            .unwrap_or(kind_str);
        rendered.push_str(short_kind);
        if let Some(key) = segment.key() {
            rendered.push(':');
            rendered.push_str(key.as_str());
        }
    }
    Str::from_owned(rendered)
}

/// Parses a concise colony-relative path string (or full path beneath `supervisor`) strictly at ingress into a typed
/// [`ActorPath`] beneath `supervisor` (Bloomery ADR-0005 §2.2).
///
/// Accepts:
/// - Condensed starter segments (`human`, `default_agent:1`, `default_agent:1/build_medic:2`), expanding bare
///   single-label kind names beneath [`STARTER_AGENT_NAMESPACE`].
/// - Qualified kind segments (`bloomery.agents.human`, `my_game.watchdog:3/build_medic:1`).
/// - Full canonical paths already prefixed by `supervisor/`.
pub fn parse_relative_path(supervisor: &ActorPath, relative: &str) -> Result<ActorPath, RelativePathError> {
    let trimmed = relative.trim();
    if trimmed.is_empty() {
        return Err(RelativePathError::Empty);
    }

    let stripped = match trimmed.strip_prefix(supervisor.as_str()) {
        Some(rest) if rest.starts_with('/') => &rest[1..],
        Some("") => return Err(RelativePathError::Empty),
        _ => trimmed,
    };
    if stripped.is_empty() {
        return Err(RelativePathError::Empty);
    }

    let mut current = supervisor.clone();
    for raw_segment in stripped.split('/') {
        if raw_segment.is_empty() {
            return Err(RelativePathError::InvalidSegment { segment: Str::from_owned(raw_segment.to_owned()) });
        }
        let (kind_raw, key_raw) = match raw_segment.split_once(':') {
            Some((kind_part, key_part)) => (kind_part, Some(key_part)),
            None => (raw_segment, None),
        };
        let qualified_kind = if kind_raw.contains('.') {
            kind_raw.to_owned()
        } else {
            format!("{STARTER_AGENT_NAMESPACE}{kind_raw}")
        };
        let Some(kind) = KindName::parse(&qualified_kind) else {
            return Err(RelativePathError::InvalidSegment { segment: Str::from_owned(raw_segment.to_owned()) });
        };
        let segment = match key_raw {
            Some(key_part) => {
                let Some(key) = KeyName::parse(key_part) else {
                    return Err(RelativePathError::InvalidSegment { segment: Str::from_owned(raw_segment.to_owned()) });
                };
                PathSegment::instanced(kind, key)
            }
            None => PathSegment::new(kind, &()),
        };
        current = current.child(&segment).map_err(|_| RelativePathError::TooDeep)?;
    }

    Ok(current)
}

/// Journal event recording the latest opaque ADR-0063 [`Envelope`](aethereal_data::Envelope) checkpoint of a live
/// `#[agent]` actor's durable state so the colony runtime restores it across full Bloomery restarts
/// (Bloomery ADR-0005).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.state_saved")]
pub struct AgentStateSaved {
    /// Canonical logical colony [`ActorPath`] of the agent actor that saved this checkpoint.
    pub actor: ActorPath,
    /// Self-describing ADR-0063 envelope bytes encoding the actor's durable state.
    pub state_envelope: Vec<u8>,
}

/// Journal event recording that the colony paused an agent or lifted its pause, by which the colony holds the same
/// agents paused after a full Bloomery restart (Bloomery ADR-0005 §2.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agent.pause_changed")]
pub struct AgentPauseChanged {
    /// The agent paused or released.
    pub agent_id: AgentId,
    /// Whether the colony holds it paused from here on.
    pub paused: bool,
}

/// Whether a patch merges into the branch it is for, as the merge that applying it makes tells.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.patch.merge_status")]
pub enum MergeStatus {
    /// It cannot be told: the patch's commit or the branch's does not read, or they have no one commit to merge from.
    #[default]
    Unknown,
    /// It is being worked out.
    Checking,
    /// It merges, whether or not the branch moved on since the patch was made.
    Clean,
    /// Both changed one path differently.
    Overlaps,
}
