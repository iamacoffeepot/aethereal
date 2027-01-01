//! The `bloomery.agents` WebAssembly custom section, compile-time section writer, manifest validation against
//! `aethereal.declared`, and deployed [`AgentSet`] (Bloomery ADR-0005 §2.1).
//!
//! Mirroring `bloomery.stages` (Bloomery ADR-0003), every `#[agent]` crate embeds its exported agent metadata —
//! including compile-time `crate_name` (`env!("CARGO_PKG_NAME")`) and `source_file` (`file!()`) — into the
//! `bloomery.agents` custom section via [`crate::agents!`] with zero external TOML manifest. Hosts inspect
//! [`AgentBundleManifest`] directly from compiled `.wasm` bytes without instantiating the module and reject any
//! declared agent missing from `aethereal.declared` or lacking ADR-0076 `replaceable` mode.

use crate::{Agent, AgentActor};
use aethereal_actor::Listed;
use aethereal_actor::section::{self as declared, Answers, Handled};
use aethereal_bloomery_journal::{BYTES_PER_WRITTEN, Blob, Head, Ref, Symbol};
use aethereal_bloomery_program::{WasmError, read_wasm_section};
use aethereal_data::{Budget, DecodeError, FixedStr, KindId, KindKey, KindName, Plain, Str, from_bytes};
use aethereal_tools::{Call, Called};
use core::error::Error;
use core::fmt;
use std::collections::{BTreeMap, BTreeSet};

/// The WebAssembly custom section holding an agent bundle's [`AgentBundleManifest`] (Bloomery ADR-0005 §2.1).
pub const AGENT_SECTION_NAME: &str = "bloomery.agents";

/// Maximum UTF-8 byte length of an [`Agent::LABEL`].
pub const MAX_AGENT_LABEL_BYTES: usize = 128;

/// Maximum UTF-8 byte length of an [`Agent::DEFAULT_PROMPT`] embedded in `bloomery.agents`.
pub const MAX_AGENT_PROMPT_BYTES: usize = 16 * 1024;

/// Maximum UTF-8 byte length of an [`Agent::CRATE_NAME`] embedded in `bloomery.agents`.
pub const MAX_AGENT_CRATE_NAME_BYTES: usize = 128;

/// Maximum UTF-8 byte length of an [`Agent::SOURCE_FILE`] embedded in `bloomery.agents`.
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

/// Metadata for one exported [`Agent`] actor decoded from `bloomery.agents` (Bloomery ADR-0005 §2.1).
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
            Self::MissingDeclaredSection => write!(f, "missing `{}` custom section", declared::NAME),
            Self::InvalidDeclaredSection => write!(f, "invalid `{}` custom section", declared::NAME),
            Self::UndeclaredActor { actor_kind } => {
                write!(
                    f,
                    "agent `{}` is listed in `{AGENT_SECTION_NAME}` but missing from `{}`",
                    actor_kind.as_str(),
                    declared::NAME
                )
            }
            Self::NotReplaceable { actor_kind } => {
                write!(
                    f,
                    "agent `{}` in `{AGENT_SECTION_NAME}` must declare `replaceable` in `{}` (ADR-0076)",
                    actor_kind.as_str(),
                    declared::NAME
                )
            }
        }
    }
}

impl Error for AgentManifestError {}

/// Parses and validates a compiled `.wasm` module's `bloomery.agents` custom section against its `aethereal.declared`
/// actor section (Bloomery ADR-0005 §2.1).
///
/// Rejects any module missing either section, declaring zero agents, repeating an `actor_kind` or subscription, using
/// an empty or oversized label/prompt/source path, declaring an agent whose actor kind is absent from
/// `aethereal.declared`, or declaring an agent that is not `replaceable` (ADR-0076).
pub fn read_agent_manifest(wasm: &[u8]) -> Result<AgentBundleManifest, AgentManifestError> {
    let section_bytes = read_wasm_section(wasm, AGENT_SECTION_NAME)
        .map_err(AgentManifestError::Wasm)?
        .ok_or(AgentManifestError::MissingSection)?;
    let mut budget = Budget::new(section_bytes.len().saturating_mul(BYTES_PER_WRITTEN).max(4096));
    let manifest = from_bytes::<AgentBundleManifest>(section_bytes, &mut budget).map_err(AgentManifestError::Decode)?;
    if manifest.agents.is_empty() {
        return Err(AgentManifestError::EmptyBundle);
    }

    let declared_actors = read_declared_actors(wasm)?;
    let declared_by_name: BTreeMap<&str, &declared::Made> =
        declared_actors.iter().map(|made| (made.name.as_str(), made)).collect();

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
        let Some(made) = declared_by_name.get(agent.actor_kind.as_str()) else {
            return Err(AgentManifestError::UndeclaredActor { actor_kind: agent.actor_kind.clone() });
        };
        if !made.to_declared().is_replaceable() {
            return Err(AgentManifestError::NotReplaceable { actor_kind: agent.actor_kind.clone() });
        }
    }

    Ok(manifest)
}

/// Returns whether `actor_kind` in `wasm`'s `aethereal.declared` section handles `aethereal_tools::Tooling`
/// (`Call` -> `Called`).
pub fn declared_offers_tooling(wasm: &[u8], actor_kind: &KindName) -> Result<bool, AgentManifestError> {
    let declared_actors = read_declared_actors(wasm)?;
    let Some(made) = declared_actors.iter().find(|entry| &entry.name == actor_kind) else {
        return Err(AgentManifestError::UndeclaredActor { actor_kind: actor_kind.clone() });
    };
    let call_id = KindId::of::<Call>();
    let called_id = KindId::of::<Called>();
    Ok(made.handlers.iter().any(|handler| {
        matches!(
            handler,
            Handled::Kind { kind, answers: Answers::Kind { id }, .. } if *kind == call_id && *id == called_id
        )
    }))
}

/// Returns whether `actor_kind` in `wasm`'s `aethereal.declared` section opts into ADR-0076 `replaceable` mode.
pub fn declared_is_replaceable(wasm: &[u8], actor_kind: &KindName) -> Result<bool, AgentManifestError> {
    let declared_actors = read_declared_actors(wasm)?;
    let Some(made) = declared_actors.iter().find(|entry| &entry.name == actor_kind) else {
        return Err(AgentManifestError::UndeclaredActor { actor_kind: actor_kind.clone() });
    };
    Ok(made.to_declared().is_replaceable())
}

/// Returns whether `actor_kind` in `wasm`'s `aethereal.declared` section declares protocol-level `spawns(AgentActor)`.
pub fn declared_spawns_agent_actor(wasm: &[u8], actor_kind: &KindName) -> Result<bool, AgentManifestError> {
    let declared_actors = read_declared_actors(wasm)?;
    let Some(made) = declared_actors.iter().find(|entry| &entry.name == actor_kind) else {
        return Err(AgentManifestError::UndeclaredActor { actor_kind: actor_kind.clone() });
    };
    let expected = <AgentActor as Listed>::RELYING;
    Ok(made.to_declared().spawns_protocols().any(|relying| relying == expected))
}

fn read_declared_actors(wasm: &[u8]) -> Result<Vec<declared::Made>, AgentManifestError> {
    let declared_bytes = read_wasm_section(wasm, declared::NAME)
        .map_err(AgentManifestError::Wasm)?
        .ok_or(AgentManifestError::MissingDeclaredSection)?;
    let mut declared_budget = Budget::new(declared_bytes.len().saturating_mul(BYTES_PER_WRITTEN).max(4096));
    declared::read(declared_bytes, &mut declared_budget).map_err(|_| AgentManifestError::InvalidDeclaredSection)
}

/// Compile-time `const` writer for the `bloomery.agents` WebAssembly custom section (invoked by [`crate::agents!`]).
#[doc(hidden)]
pub mod section {
    use super::{
        Agent, MAX_AGENT_CRATE_NAME_BYTES, MAX_AGENT_LABEL_BYTES, MAX_AGENT_PROMPT_BYTES, MAX_AGENT_SOURCE_FILE_BYTES,
    };
    use aethereal_data::constant::{count, put, same_text, text};
    use aethereal_data::{KindKey, KindName};

    /// Compile-time agent descriptor built from a concrete `A: Agent`.
    #[derive(Clone, Copy)]
    pub struct DeclaredAgent {
        actor_kind: &'static str,
        label: &'static str,
        default_prompt: &'static str,
        subscriptions: &'static [KindKey],
        crate_name: &'static str,
        source_file: &'static str,
    }

    impl DeclaredAgent {
        /// Builds the compile-time agent descriptor for `A`.
        #[must_use]
        pub const fn of<A: Agent>() -> Self {
            Self {
                actor_kind: KindName::of::<A>().as_str(),
                label: A::LABEL,
                default_prompt: A::DEFAULT_PROMPT,
                subscriptions: A::SUBSCRIPTIONS,
                crate_name: A::CRATE_NAME,
                source_file: A::SOURCE_FILE,
            }
        }
    }

    /// Returns whether no two declared agents share an `actor_kind`.
    #[must_use]
    pub const fn distinct(agents: &[&DeclaredAgent]) -> bool {
        let mut one = 0;
        while one < agents.len() {
            let mut other = one + 1;
            while other < agents.len() {
                if same_text(agents[one].actor_kind, agents[other].actor_kind) {
                    return false;
                }
                other += 1;
            }
            one += 1;
        }
        true
    }

    const fn is_non_empty_trimmed(raw: &str, max_bytes: usize) -> bool {
        let bytes = raw.as_bytes();
        if bytes.is_empty() || bytes.len() > max_bytes {
            return false;
        }
        let mut i = 0;
        while i < bytes.len() {
            if !bytes[i].is_ascii_whitespace() {
                return true;
            }
            i += 1;
        }
        false
    }

    const fn same_bytes(left: [u8; 8], right: [u8; 8]) -> bool {
        let mut i = 0;
        while i < 8 {
            if left[i] != right[i] {
                return false;
            }
            i += 1;
        }
        true
    }

    const fn distinct_subscriptions(keys: &[KindKey]) -> bool {
        let mut one = 0;
        while one < keys.len() {
            let mut other = one + 1;
            while other < keys.len() {
                if same_bytes(keys[one].plain_bytes(), keys[other].plain_bytes()) {
                    return false;
                }
                other += 1;
            }
            one += 1;
        }
        true
    }

    /// Returns whether every declared agent has a valid non-empty label, bounded prompt/crate/source metadata, and
    /// distinct event subscriptions.
    #[must_use]
    pub const fn valid(agents: &[&DeclaredAgent]) -> bool {
        if agents.is_empty() {
            return false;
        }
        let mut i = 0;
        while i < agents.len() {
            let agent = agents[i];
            if !is_non_empty_trimmed(agent.label, MAX_AGENT_LABEL_BYTES) {
                return false;
            }
            if agent.default_prompt.len() > MAX_AGENT_PROMPT_BYTES {
                return false;
            }
            if agent.crate_name.len() > MAX_AGENT_CRATE_NAME_BYTES {
                return false;
            }
            if agent.source_file.len() > MAX_AGENT_SOURCE_FILE_BYTES {
                return false;
            }
            if !distinct_subscriptions(agent.subscriptions) {
                return false;
            }
            i += 1;
        }
        true
    }

    /// Exact byte length of the `bloomery.agents` section for `agents`.
    #[must_use]
    pub const fn len(agents: &[&DeclaredAgent]) -> usize {
        write(agents, &mut [])
    }

    /// Encodes `agents` into a fixed-size `[u8; N]` matching [`super::AgentBundleManifest`]'s plain layout.
    ///
    /// # Panics
    ///
    /// Panics at compile time when `N` does not equal [`len`].
    #[must_use]
    pub const fn bytes<const N: usize>(agents: &[&DeclaredAgent]) -> [u8; N] {
        let mut out = [0; N];
        let written = write(agents, &mut out);
        assert!(written == N, "agent section bytes must match measured length");
        out
    }

    const fn write(agents: &[&DeclaredAgent], out: &mut [u8]) -> usize {
        let mut at = count(out, 0, agents.len());
        let mut i = 0;
        while i < agents.len() {
            let agent = agents[i];
            at = text(out, at, agent.actor_kind);
            at = text(out, at, agent.label);
            at = text(out, at, agent.default_prompt);
            at = count(out, at, agent.subscriptions.len());
            let mut j = 0;
            while j < agent.subscriptions.len() {
                at = put(out, at, &agent.subscriptions[j].plain_bytes());
                j += 1;
            }
            at = text(out, at, agent.crate_name);
            at = text(out, at, agent.source_file);
            i += 1;
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_actor::{Beginning, Declared, Fault, actor};
    use aethereal_data::{Kind, Plain, Str, to_bytes};

    fn minimal_wasm_with_sections(sections: &[(&str, &[u8])]) -> Vec<u8> {
        fn push_u32_leb(out: &mut Vec<u8>, mut value: usize) {
            loop {
                let mut byte = u8::try_from(value & 0x7f).expect("7-bit mask fits in u8");
                value >>= 7;
                if value != 0 {
                    byte |= 0x80;
                }
                out.push(byte);
                if value == 0 {
                    break;
                }
            }
        }

        let mut wasm = b"\0asm\x01\0\0\0".to_vec();
        for &(name, payload) in sections {
            let mut body = Vec::new();
            push_u32_leb(&mut body, name.len());
            body.extend_from_slice(name.as_bytes());
            body.extend_from_slice(payload);
            wasm.push(0);
            push_u32_leb(&mut wasm, body.len());
            wasm.extend_from_slice(&body);
        }
        wasm
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.manifest_event_a")]
    struct EventA;

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.manifest_event_b")]
    struct EventB;

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.agent.test.manifest_cfg")]
    struct ManifestAgentCfg;

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.agent.test.alpha")]
    struct AlphaAgent;

    #[crate::agent(
        crate = crate,
        label = "Alpha Watch",
        prompt = "Watch EventA and EventB.",
        on = [EventA, EventB],
        bundle = false,
    )]
    #[actor]
    impl AlphaAgent {
        fn begin(_: ManifestAgentCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self)
        }
    }

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.agent.test.beta")]
    struct BetaAgent;

    #[crate::agent(crate = crate, label = "Beta Medic", bundle = false)]
    #[actor]
    impl BetaAgent {
        fn begin(_: ManifestAgentCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self)
        }
    }

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.agent.test.non_replaceable")]
    struct NonReplaceableActor;

    #[actor(parent = aethereal_actor::Anywhere)]
    impl NonReplaceableActor {
        fn begin(_: ManifestAgentCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self)
        }
    }

    crate::impl_agent_handlers!(AlphaAgent, BetaAgent);

    #[test]
    fn const_section_writer_matches_plain_manifest_encoding_and_cross_checks_declared() {
        // Catches drift between `section::write` const encoding and `#[derive(Plain)]` layout of `AgentBundleManifest`,
        // missing `crate_name`/`source_file` capture, or broken `aethereal.declared` replaceable/spawns cross-checks.
        const AGENTS: &[&section::DeclaredAgent] =
            &[&section::DeclaredAgent::of::<AlphaAgent>(), &section::DeclaredAgent::of::<BetaAgent>()];
        const AGENT_LEN: usize = section::len(AGENTS);
        const AGENT_BYTES: [u8; AGENT_LEN] = section::bytes::<AGENT_LEN>(AGENTS);
        const DECLARED: &[&Declared] = &[Declared::of::<AlphaAgent>(), Declared::of::<BetaAgent>()];
        const ROOM: usize = declared::room(DECLARED);
        const DECL_LEN: usize = declared::len::<ROOM>(DECLARED);
        const DECL_BYTES: [u8; DECL_LEN] = declared::bytes::<DECL_LEN, ROOM>(DECLARED);

        let expected = AgentBundleManifest {
            agents: vec![
                AgentManifest {
                    actor_kind: AlphaAgent::NAME,
                    label: Str::from_static("Alpha Watch"),
                    default_prompt: Str::from_static("Watch EventA and EventB."),
                    subscriptions: vec![EventA::KEY, EventB::KEY],
                    crate_name: Str::from_static("aethereal-bloomery-agent"),
                    source_file: Str::from_static(file!()),
                },
                AgentManifest {
                    actor_kind: BetaAgent::NAME,
                    label: Str::from_static("Beta Medic"),
                    default_prompt: Str::empty(),
                    subscriptions: Vec::new(),
                    crate_name: Str::from_static("aethereal-bloomery-agent"),
                    source_file: Str::from_static(file!()),
                },
            ],
        };
        assert_eq!(AGENT_BYTES.as_slice(), to_bytes(&expected).expect("encode expected").as_slice());

        let wasm = minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (AGENT_SECTION_NAME, &AGENT_BYTES)]);
        let parsed = read_agent_manifest(&wasm).expect("valid bundle decodes and cross-checks");
        assert_eq!(parsed, expected);
        assert!(declared_is_replaceable(&wasm, &AlphaAgent::NAME).expect("check replaceable"));
        assert!(declared_spawns_agent_actor(&wasm, &AlphaAgent::NAME).expect("check spawns AgentActor"));
    }

    #[test]
    fn read_agent_manifest_rejects_missing_undeclared_non_replaceable_repeated_and_duplicate_entries() {
        // Catches missing custom sections, agents absent from `aethereal.declared`, non-replaceable agents, duplicate
        // agent declarations, empty bundles, or duplicate event subscriptions passing silently.
        const AGENTS: &[&section::DeclaredAgent] =
            &[&section::DeclaredAgent::of::<AlphaAgent>(), &section::DeclaredAgent::of::<BetaAgent>()];
        const AGENT_LEN: usize = section::len(AGENTS);
        const AGENT_BYTES: [u8; AGENT_LEN] = section::bytes::<AGENT_LEN>(AGENTS);

        const ONLY_ALPHA: &[&Declared] = &[Declared::of::<AlphaAgent>()];
        const ROOM: usize = declared::room(ONLY_ALPHA);
        const DECL_LEN: usize = declared::len::<ROOM>(ONLY_ALPHA);
        const DECL_BYTES: [u8; DECL_LEN] = declared::bytes::<DECL_LEN, ROOM>(ONLY_ALPHA);

        const NON_REP: &[&Declared] = &[Declared::of::<NonReplaceableActor>()];
        const NON_REP_ROOM: usize = declared::room(NON_REP);
        const NON_REP_LEN: usize = declared::len::<NON_REP_ROOM>(NON_REP);
        const NON_REP_BYTES: [u8; NON_REP_LEN] = declared::bytes::<NON_REP_LEN, NON_REP_ROOM>(NON_REP);

        let empty_wasm = minimal_wasm_with_sections(&[]);
        assert_eq!(read_agent_manifest(&empty_wasm), Err(AgentManifestError::MissingSection));

        let no_declared = minimal_wasm_with_sections(&[(AGENT_SECTION_NAME, &AGENT_BYTES)]);
        assert_eq!(read_agent_manifest(&no_declared), Err(AgentManifestError::MissingDeclaredSection));

        let partial = minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (AGENT_SECTION_NAME, &AGENT_BYTES)]);
        assert_eq!(
            read_agent_manifest(&partial),
            Err(AgentManifestError::UndeclaredActor { actor_kind: BetaAgent::NAME })
        );

        let non_rep_manifest = AgentBundleManifest {
            agents: vec![AgentManifest {
                actor_kind: NonReplaceableActor::NAME,
                label: Str::from_static("Non Replaceable"),
                default_prompt: Str::empty(),
                subscriptions: Vec::new(),
                crate_name: Str::from_static("aethereal-bloomery-agent"),
                source_file: Str::from_static(file!()),
            }],
        };
        let non_rep_manifest_bytes = to_bytes(&non_rep_manifest).expect("encode non-replaceable");
        let non_rep_wasm = minimal_wasm_with_sections(&[
            (declared::NAME, &NON_REP_BYTES),
            (AGENT_SECTION_NAME, &non_rep_manifest_bytes),
        ]);
        assert_eq!(
            read_agent_manifest(&non_rep_wasm),
            Err(AgentManifestError::NotReplaceable { actor_kind: NonReplaceableActor::NAME })
        );
        assert!(!declared_is_replaceable(&non_rep_wasm, &NonReplaceableActor::NAME).expect("check non-replaceable"));

        let dup_manifest = AgentBundleManifest {
            agents: vec![
                AgentManifest {
                    actor_kind: AlphaAgent::NAME,
                    label: Str::from_static("One"),
                    default_prompt: Str::empty(),
                    subscriptions: Vec::new(),
                    crate_name: Str::empty(),
                    source_file: Str::empty(),
                },
                AgentManifest {
                    actor_kind: AlphaAgent::NAME,
                    label: Str::from_static("Two"),
                    default_prompt: Str::empty(),
                    subscriptions: Vec::new(),
                    crate_name: Str::empty(),
                    source_file: Str::empty(),
                },
            ],
        };
        let dup_bytes = to_bytes(&dup_manifest).expect("encode dup");
        let dup_wasm = minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (AGENT_SECTION_NAME, &dup_bytes)]);
        assert_eq!(
            read_agent_manifest(&dup_wasm),
            Err(AgentManifestError::RepeatedAgent { actor_kind: AlphaAgent::NAME })
        );

        let dup_sub_manifest = AgentBundleManifest {
            agents: vec![AgentManifest {
                actor_kind: AlphaAgent::NAME,
                label: Str::from_static("Dup Sub"),
                default_prompt: Str::empty(),
                subscriptions: vec![EventA::KEY, EventA::KEY],
                crate_name: Str::empty(),
                source_file: Str::empty(),
            }],
        };
        let dup_sub_bytes = to_bytes(&dup_sub_manifest).expect("encode dup sub");
        let dup_sub_wasm =
            minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (AGENT_SECTION_NAME, &dup_sub_bytes)]);
        assert_eq!(
            read_agent_manifest(&dup_sub_wasm),
            Err(AgentManifestError::DuplicateSubscription { actor_kind: AlphaAgent::NAME, event: EventA::KEY })
        );

        let empty_bundle = AgentBundleManifest { agents: Vec::new() };
        let empty_bytes = to_bytes(&empty_bundle).expect("encode empty");
        let empty_bundle_wasm =
            minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (AGENT_SECTION_NAME, &empty_bytes)]);
        assert_eq!(read_agent_manifest(&empty_bundle_wasm), Err(AgentManifestError::EmptyBundle));
    }

    #[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
    #[test]
    fn real_compiled_wasm_guest_emits_valid_agents_and_declared_sections() {
        // Catches broken `#[link_section = "bloomery.agents"]` emission, missing `crate_name`/`source_file`, missing
        // `replaceable`/`spawns(AgentActor)` in `aethereal.declared`, leaked helper actors inside `bloomery.agents`,
        // or missing `Tooling` handler on a real compiled `.wasm` binary (Bloomery ADR-0005).
        use aethereal_guest_agent_sample::{SampleHeadMoved, SampleHelper, SampleWatchdog};

        let wasm: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_AGENT_SAMPLE_WASM"));
        let manifest = read_agent_manifest(wasm).expect("real compiled guest .wasm validates cleanly");
        assert_eq!(manifest.agents.len(), 1, "helpers must be excluded from bloomery.agents");

        let entry = &manifest.agents[0];
        assert_eq!(entry.actor_kind, SampleWatchdog::NAME);
        assert_eq!(entry.label.as_str(), "Sample Watchdog");
        assert_eq!(entry.default_prompt.as_str(), "Watch head movements and report anomalies.");
        assert_eq!(entry.subscriptions, vec![SampleHeadMoved::KEY]);
        assert_eq!(entry.crate_name.as_str(), "aethereal-guest-agent-sample");
        assert!(
            entry.source_file.as_str().ends_with("src/lib.rs"),
            "unexpected sample source_file: {}",
            entry.source_file
        );

        assert!(
            declared_offers_tooling(wasm, &SampleWatchdog::NAME).expect("inspect tooling on compiled wasm"),
            "SampleWatchdog compiled with #[tools] must declare Tooling (Call -> Called) in aethereal.declared"
        );
        assert!(
            declared_is_replaceable(wasm, &SampleWatchdog::NAME).expect("inspect replaceable on compiled wasm"),
            "SampleWatchdog must be replaceable in aethereal.declared"
        );
        assert!(
            declared_spawns_agent_actor(wasm, &SampleWatchdog::NAME)
                .expect("inspect spawns(AgentActor) on compiled wasm"),
            "SampleWatchdog must declare spawns(AgentActor) in aethereal.declared"
        );

        let declared_actors = read_declared_actors(wasm).expect("read aethereal.declared from compiled wasm");
        let declared_names: BTreeSet<&str> = declared_actors.iter().map(|made| made.name.as_str()).collect();
        assert!(declared_names.contains(SampleWatchdog::NAME.as_str()));
        assert!(
            declared_names.contains(SampleHelper::NAME.as_str()),
            "helper actor must be present in aethereal.declared even though excluded from bloomery.agents"
        );
    }
}
