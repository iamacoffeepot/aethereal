//! Host-side materialized environment specifications and outcomes holding owned byte buffers (`Vec<u8>`) detached from
//! any parent `Engine` blob store (ADR-0042, ADR-0077).

use crate::{
    ClockMode, DEFAULT_TIMEOUT_MILLIS, EnvironmentEntry, FilesAccess, MissingCapabilityPolicy, OverlayPersistence,
    RenderMode,
};
use aethereal_actor::Resource;
use aethereal_data::{Digest, FilePath, KindName, Str, text};
use std::vec::Vec;

/// One file seeded into a child environment or returned inside [`RawOverlayDiff`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSeededFile {
    pub path: FilePath,
    pub bytes: Vec<u8>,
}

/// Host-side file capability specification holding owned byte buffers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawFilesCapability {
    EmptyMemory,
    SeededFiles { files: Vec<RawSeededFile>, access: FilesAccess },
    HostMount { kind: KindName, params: Vec<u8>, access: FilesAccess },
}

/// Host-side module source holding either raw `.wasm` bytes or a content-addressed [`Digest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawModuleSource {
    Inline(Vec<u8>),
    Digest(Digest),
}

/// Host-side capability request holding owned byte buffers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawCapabilitySpec {
    Library,
    Daemons,
    Files(RawFilesCapability),
    AudioSilent,
    Render(RenderMode),
    Custom { kind: KindName, config: Vec<u8> },
}

impl RawCapabilitySpec {
    /// Canonical display label for duplicate detection and capability-gate diagnostics.
    #[must_use]
    pub fn label(&self) -> Str {
        match self {
            Self::Library => text!("library"),
            Self::Daemons => text!("daemons"),
            Self::Files(_) => text!("files"),
            Self::AudioSilent => text!("audio.silent"),
            Self::Render(_) => text!("render"),
            Self::Custom { kind, .. } => Str::copy_str(kind.as_str()),
        }
    }

    /// Whether this capability requires a GPU scheduler permit.
    #[must_use]
    pub const fn requires_gpu(&self) -> bool {
        matches!(self, Self::Render(_))
    }
}

/// Complete host-side environment specification executable directly via [`EnvironmentHost::run_sync`](super::EnvironmentHost::run_sync).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEnvironmentSpec {
    pub entry: EnvironmentEntry,
    pub scenario_config: Vec<u8>,
    pub modules: Vec<RawModuleSource>,
    pub capabilities: Vec<RawCapabilitySpec>,
    pub clock: ClockMode,
    pub missing_capability: MissingCapabilityPolicy,
    pub persistence: OverlayPersistence,
    pub timeout_millis: u32,
}

impl Resource for RawEnvironmentSpec {}

impl RawEnvironmentSpec {
    /// Creates a minimal stepped specification targeting `scenario_kind` with safe defaults.
    #[must_use]
    pub fn new(scenario_kind: KindName) -> Self {
        Self {
            entry: EnvironmentEntry::Scenario(scenario_kind),
            scenario_config: Vec::new(),
            modules: Vec::new(),
            capabilities: Vec::new(),
            clock: ClockMode::default(),
            missing_capability: MissingCapabilityPolicy::default(),
            persistence: OverlayPersistence::default(),
            timeout_millis: DEFAULT_TIMEOUT_MILLIS,
        }
    }

    /// Creates an interactive host-driven specification with no `TestControl` scenario actor.
    #[must_use]
    pub fn host_driven() -> Self {
        Self {
            entry: EnvironmentEntry::HostDriven,
            scenario_config: Vec::new(),
            modules: Vec::new(),
            capabilities: Vec::new(),
            clock: ClockMode::default(),
            missing_capability: MissingCapabilityPolicy::default(),
            persistence: OverlayPersistence::default(),
            timeout_millis: DEFAULT_TIMEOUT_MILLIS,
        }
    }

    /// Sets encoded config bytes for the scenario actor's `begin`.
    #[must_use]
    pub fn with_config(mut self, scenario_config: Vec<u8>) -> Self {
        self.scenario_config = scenario_config;
        self
    }

    /// Appends one guest module source.
    #[must_use]
    pub fn with_module(mut self, module: RawModuleSource) -> Self {
        self.modules.push(module);
        self
    }

    /// Appends one requested capability.
    #[must_use]
    pub fn with_capability(mut self, capability: RawCapabilitySpec) -> Self {
        self.capabilities.push(capability);
        self
    }

    /// Sets the clock mode.
    #[must_use]
    pub const fn with_clock(mut self, clock: ClockMode) -> Self {
        self.clock = clock;
        self
    }

    /// Sets the missing-capability policy.
    #[must_use]
    pub const fn with_missing_capability(mut self, policy: MissingCapabilityPolicy) -> Self {
        self.missing_capability = policy;
        self
    }

    /// Sets overlay persistence behavior.
    #[must_use]
    pub const fn with_persistence(mut self, persistence: OverlayPersistence) -> Self {
        self.persistence = persistence;
        self
    }

    /// Sets wall-clock timeout in milliseconds.
    #[must_use]
    pub const fn with_timeout_millis(mut self, timeout_millis: u32) -> Self {
        self.timeout_millis = timeout_millis;
        self
    }

    /// Effective timeout in milliseconds, resolving `0` to [`DEFAULT_TIMEOUT_MILLIS`].
    #[must_use]
    pub const fn effective_timeout_millis(&self) -> u32 {
        if self.timeout_millis == 0 {
            DEFAULT_TIMEOUT_MILLIS
        } else {
            self.timeout_millis
        }
    }

    /// Whether this specification requests a GPU-backed capability.
    #[must_use]
    pub fn requires_gpu(&self) -> bool {
        self.capabilities.iter().any(RawCapabilitySpec::requires_gpu)
    }
}

/// Overlay file mutations captured in host memory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawOverlayDiff {
    pub written: Vec<RawSeededFile>,
    pub removed: Vec<FilePath>,
}

impl RawOverlayDiff {
    /// Whether no files were written or removed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.written.is_empty() && self.removed.is_empty()
    }
}

/// One labeled binary evidence payload captured in host memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEvidenceItem {
    pub label: Str,
    pub bytes: Vec<u8>,
}

/// One captured offscreen screenshot stored in host memory (ADR-0077 Phase B).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawCapturedFrame {
    pub label: Str,
    pub width_pixels: u32,
    pub height_pixels: u32,
    pub png: Vec<u8>,
    pub rgba_digest: Digest,
}

/// Terminal outcome returned by [`EnvironmentHost::run_sync`](super::EnvironmentHost::run_sync) and converted into
/// [`EnvironmentOutcome`](crate::EnvironmentOutcome) by [`Environments`](crate::Environments).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawEnvironmentOutcome {
    Passed {
        summary: Str,
        steps_run: u32,
        elapsed_millis: u64,
        evidence: Vec<RawEvidenceItem>,
        frames: Vec<RawCapturedFrame>,
        diff: RawOverlayDiff,
    },
    Failed {
        reason: Str,
        steps_run: u32,
        elapsed_millis: u64,
        evidence: Vec<RawEvidenceItem>,
        frames: Vec<RawCapturedFrame>,
    },
    Skipped {
        reason: Str,
    },
    TimedOut {
        steps_run: u32,
        elapsed_millis: u64,
    },
    StepBudgetExceeded {
        steps_run: u32,
    },
    Stalled {
        steps_run: u32,
    },
    DuplicateCapability {
        kind: Str,
    },
}

impl Resource for RawEnvironmentOutcome {}
