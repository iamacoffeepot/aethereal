//! Declarative specifications, capability requests, and outcomes for sandboxed environments (ADR-0042, ADR-0077).

use aethereal_actor::Bytes;
use aethereal_data::{Bound, Digest, FilePath, KindName, Plain, Str, text};
use aethereal_render::texture::TextureId;
use aethereal_window::{Button, Input};
use alloc::vec::Vec;

/// Default maximum step count when [`StepBudget::Default`] is selected under [`ClockMode::Stepped`].
pub const DEFAULT_MAX_STEPS: u32 = 10_000;

/// Default wall-clock timeout in milliseconds when [`EnvironmentSpec::new`] builds a specification.
pub const DEFAULT_TIMEOUT_MILLIS: u32 = 30_000;

/// Default maximum number of CPU-only child environments executing concurrently under one [`Environments`](crate::Environments) root.
pub const DEFAULT_MAX_CONCURRENT_CPU: u32 = 2;

/// Default maximum number of GPU-enabled child environments executing concurrently under one
/// [`Environments`](crate::Environments) root so offscreen renders keep VRAM flat and avoid hitching the live
/// compositor (ADR-0077 Phase B).
pub const DEFAULT_MAX_CONCURRENT_GPU: u32 = 1;

/// Maximum offscreen render width or height in pixels accepted by [`RenderMode::Offscreen`].
pub const MAX_ENV_DIMENSION_PIXELS: u32 = 4096;

/// Default maximum number of live interactive environment sessions active at once under one
/// [`Environments`](crate::Environments) root (ADR-0077 Phase C).
pub const DEFAULT_MAX_SESSIONS: u32 = 4;

/// Default interactive playtest frame cadence in frames per second when `ClockMode::Realtime` specifies `0` or when a
/// session uses a stepped clock.
pub const DEFAULT_SESSION_FPS: u32 = 60;

/// Unique identifier assigned to a single environment execution by the host [`Environments`](crate::Environments) root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.env.id")]
pub struct EnvironmentId(pub u64);

/// Step limit for deterministic [`ClockMode::Stepped`] execution, avoiding a zero-default footgun (ADR-0077).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.step_budget")]
pub enum StepBudget {
    /// Uses [`DEFAULT_MAX_STEPS`] (`10_000`).
    #[default]
    Default,
    /// Caps deterministic execution at an explicit maximum step count.
    Max(u32),
}

impl StepBudget {
    /// Resolves this budget into a concrete maximum step count.
    #[must_use]
    pub const fn max_steps(self) -> u32 {
        match self {
            Self::Default => DEFAULT_MAX_STEPS,
            Self::Max(limit) => limit,
        }
    }
}

/// Clock progression mode for a child environment (ADR-0077).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.clock_mode")]
pub enum ClockMode {
    /// Deterministic fast-forward stepping capped by [`StepBudget`].
    Stepped(StepBudget),
    /// Real-time paced stepping for interactive playtest sessions.
    Realtime {
        /// Target frame cadence in frames per second.
        target_fps: u32,
    },
}

impl Default for ClockMode {
    fn default() -> Self {
        Self::Stepped(StepBudget::Default)
    }
}

/// Behavior when a host does not vendor one of the capabilities requested in [`EnvironmentSpec::capabilities`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.missing_capability_policy")]
pub enum MissingCapabilityPolicy {
    /// Rejects the run immediately with [`EnvironmentOutcome::Failed`].
    #[default]
    Fail,
    /// Returns [`EnvironmentOutcome::Skipped`] immediately naming the unvendored capability.
    Skip,
}

/// Whether writes made to a child environment's in-memory file overlay are discarded or returned on pass.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.overlay_persistence")]
pub enum OverlayPersistence {
    /// Drops all child file overlay writes on exit.
    #[default]
    Discard,
    /// Returns recorded file writes and removals in [`EnvironmentOutcome::Passed::diff`].
    ReturnDiff,
}

/// Read-only vs copy-on-write RAM overlay access policy for a mounted file source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.files_access")]
pub enum FilesAccess {
    /// Allows reads, stats, and path listings; refuses writes and removals.
    ReadOnly,
    /// Allows copy-on-write mutations strictly in RAM over the initial base files.
    #[default]
    WritableOverlay,
}

/// Offscreen GPU rendering configuration requested by [`CapabilitySpec::Render`] (ADR-0077 Phase B).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.render_mode")]
pub enum RenderMode {
    /// Headless offscreen framebuffer backed by the host's shared `wgpu::Device` / `wgpu::Queue`.
    Offscreen {
        /// Offscreen target width in pixels (`1..=MAX_ENV_DIMENSION_PIXELS`).
        width_pixels: u32,
        /// Offscreen target height in pixels (`1..=MAX_ENV_DIMENSION_PIXELS`).
        height_pixels: u32,
    },
}

impl RenderMode {
    /// Validates that dimensions are non-zero and at most [`MAX_ENV_DIMENSION_PIXELS`].
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message when either dimension is `0` or exceeds [`MAX_ENV_DIMENSION_PIXELS`].
    pub fn validate(self) -> Result<(u32, u32), Str> {
        match self {
            Self::Offscreen { width_pixels, height_pixels } => {
                if width_pixels == 0
                    || height_pixels == 0
                    || width_pixels > MAX_ENV_DIMENSION_PIXELS
                    || height_pixels > MAX_ENV_DIMENSION_PIXELS
                {
                    return Err(text!(
                        "invalid offscreen render dimensions {width_pixels}x{height_pixels}: expected 1..={MAX_ENV_DIMENSION_PIXELS} pixels"
                    ));
                }

                Ok((width_pixels, height_pixels))
            }
        }
    }
}

/// Zero-byte unit configuration accepted by scenario actors that take no startup parameters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.no_config")]
pub struct NoConfig;

/// Encoded startup config handed to the scenario actor's `begin` (ADR-0042, Rule 7: explicit enum, no `Option`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.scenario_config")]
pub enum ScenarioConfig {
    /// Unit `()` configuration (zero bytes).
    #[default]
    Empty,
    /// Encoded `Actors`-boundary configuration bytes held in a zero-copy blob.
    Bytes(Bytes),
}

/// One file seeded into an environment's in-memory file mount or returned inside an [`OverlayDiff`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.seeded_file")]
pub struct SeededFile {
    /// Path inside the mount.
    pub path: FilePath,
    /// Complete file contents held in a zero-copy engine blob (ADR-0042).
    pub bytes: Bytes,
}

/// Generic file capability specification for a child environment (ADR-0077).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.files_capability")]
pub enum FilesCapability {
    /// Empty writable in-memory filesystem across the standard mounts (`Assets`, `Save`, `Code`, `Cache`).
    EmptyMemory,
    /// In-memory filesystem pre-populated with explicit [`SeededFile`] entries under the `Save` mount.
    SeededFiles {
        /// Initial base files exposed to the child universe.
        files: Vec<SeededFile>,
        /// Whether child actors may mutate files in RAM or only read them.
        access: FilesAccess,
    },
    /// Host-supplied mount provider addressed by capability `kind` name and opaque `Bytes` parameters.
    HostMount {
        /// Provider identifier registered with the host application.
        kind: KindName,
        /// Provider-specific encoded parameters held in an engine blob.
        params: Bytes,
        /// Whether child actors may mutate mounted files in RAM or only read them.
        access: FilesAccess,
    },
}

/// Source of a guest `.wasm` module to load into the child environment.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.module_source")]
pub enum ModuleSource {
    /// Raw WebAssembly bytes supplied inline as a zero-copy engine blob (ADR-0042).
    Inline(Bytes),
    /// Content-addressed digest resolved through the host's module resolver.
    Digest(Digest),
}

/// One capability requested by an [`EnvironmentSpec`] (ADR-0077).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.capability_spec")]
pub enum CapabilitySpec {
    /// In-memory `Library` root publishing `spec.modules` as live heads inside the child universe.
    Library,
    /// In-memory `Daemons` supervisor root inside the child universe.
    Daemons,
    /// Isolated `Files` root backed by [`FilesCapability`].
    Files(FilesCapability),
    /// Silent no-op audio sink marker for scenarios that declare an audio requirement without audio hardware.
    AudioSilent,
    /// Offscreen GPU `Renderer` + virtual `Windows` + `Pacer` sharing the host's GPU handles (ADR-0077 Phase B).
    Render(RenderMode),
    /// Host-application capability provider addressed by `kind` name and opaque `Bytes` config.
    Custom {
        /// Unique capability kind registered on the host.
        kind: KindName,
        /// Provider-specific encoded configuration held in an engine blob.
        config: Bytes,
    },
}

impl CapabilitySpec {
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

/// Top-level workload launched when a child environment boots (Rule 7: explicit enum, no sentinel empty kind).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.entry")]
pub enum EnvironmentEntry {
    /// Spawns a guest `Scenario` actor beneath `TestControl` and delivers `StartScenario`.
    Scenario(KindName),
    /// Boots only the requested host capabilities and modules with no `TestControl` scenario actor, ready for
    /// interactive host commands (`CommandSession`, `DriveSessionInput`, `StepSession`, `CaptureSessionFrame`).
    HostDriven,
}

/// Complete declarative specification for spawning and running one sandboxed child environment over actor mail
/// (ADR-0042, ADR-0077).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.spec")]
pub struct EnvironmentSpec {
    /// Workload entry mode (`Scenario(kind)` under `TestControl`, or `HostDriven` for interactive host sessions).
    pub entry: EnvironmentEntry,
    /// Startup config passed when spawning [`EnvironmentEntry::Scenario`].
    pub scenario_config: ScenarioConfig,
    /// Guest `.wasm` modules loaded into the child `Engine`.
    pub modules: Vec<ModuleSource>,
    /// Capabilities requested from the host application.
    pub capabilities: Vec<CapabilitySpec>,
    /// Deterministic stepped or real-time clock policy.
    pub clock: ClockMode,
    /// Whether an unvendored capability returns `Failed` or `Skipped`.
    pub missing_capability: MissingCapabilityPolicy,
    /// Whether overlay file mutations are discarded or returned on pass.
    pub persistence: OverlayPersistence,
    /// Hard wall-clock timeout in milliseconds (`0` falls back to [`DEFAULT_TIMEOUT_MILLIS`]).
    pub timeout_millis: u32,
}

impl EnvironmentSpec {
    /// Creates a minimal stepped specification targeting `scenario_kind` with safe defaults.
    #[must_use]
    pub fn new(scenario_kind: KindName) -> Self {
        Self {
            entry: EnvironmentEntry::Scenario(scenario_kind),
            scenario_config: ScenarioConfig::Empty,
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
            scenario_config: ScenarioConfig::Empty,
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
    pub fn with_config(mut self, scenario_config: Bytes) -> Self {
        self.scenario_config = ScenarioConfig::Bytes(scenario_config);
        self
    }

    /// Appends one guest module source to load into the child environment.
    #[must_use]
    pub fn with_module(mut self, module: ModuleSource) -> Self {
        self.modules.push(module);
        self
    }

    /// Appends one requested capability.
    #[must_use]
    pub fn with_capability(mut self, capability: CapabilitySpec) -> Self {
        self.capabilities.push(capability);
        self
    }

    /// Sets the child environment's clock mode.
    #[must_use]
    pub const fn with_clock(mut self, clock: ClockMode) -> Self {
        self.clock = clock;
        self
    }

    /// Sets how missing host capabilities are reported.
    #[must_use]
    pub const fn with_missing_capability(mut self, policy: MissingCapabilityPolicy) -> Self {
        self.missing_capability = policy;
        self
    }

    /// Sets whether overlay file changes are discarded or returned on pass.
    #[must_use]
    pub const fn with_persistence(mut self, persistence: OverlayPersistence) -> Self {
        self.persistence = persistence;
        self
    }

    /// Sets the wall-clock timeout in milliseconds.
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
        self.capabilities.iter().any(CapabilitySpec::requires_gpu)
    }
}

/// Overlay file mutations captured when [`OverlayPersistence::ReturnDiff`] is requested.
#[derive(Debug, Clone, Default, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.overlay_diff")]
pub struct OverlayDiff {
    /// Files created or overwritten inside the child's RAM overlay, sorted by path.
    pub written: Vec<SeededFile>,
    /// Base files removed inside the child's RAM overlay, sorted by path.
    pub removed: Vec<FilePath>,
}

impl OverlayDiff {
    /// Whether no files were written or removed in the overlay.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.written.is_empty() && self.removed.is_empty()
    }
}

/// One labeled binary evidence payload emitted by a scenario via [`RecordEvidence`](crate::RecordEvidence).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.evidence_item")]
pub struct EvidenceItem {
    /// Human- or tool-readable label naming the evidence artifact.
    pub label: Str,
    /// Raw evidence payload held in an engine blob (ADR-0042).
    pub bytes: Bytes,
}

/// One rendered offscreen frame captured via [`ReadFrame`](crate::ReadFrame) with a non-empty label (ADR-0077 Phase B).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.captured_frame")]
pub struct CapturedFrame {
    /// Label naming the captured screenshot.
    pub label: Str,
    /// Framebuffer width in pixels.
    pub width_pixels: u32,
    /// Framebuffer height in pixels.
    pub height_pixels: u32,
    /// Encoded PNG bytes held in an engine blob (ADR-0042).
    pub png: Bytes,
    /// Deterministic BLAKE3 digest of the raw tightly-packed RGBA8 pixel bytes.
    pub rgba_digest: Digest,
}

/// Terminal outcome of running one sandboxed child environment over actor mail (ADR-0042, ADR-0077).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.outcome")]
pub enum EnvironmentOutcome {
    /// The scenario reported [`ReportPass`](crate::ReportPass).
    Passed {
        /// Human-readable pass summary reported by the scenario.
        summary: Str,
        /// Number of child `Engine` steps executed.
        steps_run: u32,
        /// Elapsed wall-clock time in milliseconds according to the host clock.
        elapsed_millis: u64,
        /// Evidence payloads recorded before passing.
        evidence: Vec<EvidenceItem>,
        /// Captured offscreen screenshots recorded via labeled [`ReadFrame`](crate::ReadFrame) requests.
        frames: Vec<CapturedFrame>,
        /// Captured file overlay diff (empty unless [`OverlayPersistence::ReturnDiff`] was requested).
        diff: OverlayDiff,
    },
    /// The scenario reported [`ReportFail`](crate::ReportFail), trapped/faulted, or failed capability/module setup.
    Failed {
        /// Failure diagnostic message.
        reason: Str,
        /// Number of child `Engine` steps executed before failing.
        steps_run: u32,
        /// Elapsed wall-clock time in milliseconds according to the host clock.
        elapsed_millis: u64,
        /// Evidence payloads recorded before failing.
        evidence: Vec<EvidenceItem>,
        /// Captured offscreen screenshots recorded before failing.
        frames: Vec<CapturedFrame>,
    },
    /// One or more requested capabilities are not vendored by the host under [`MissingCapabilityPolicy::Skip`].
    Skipped {
        /// Reason naming the missing capability.
        reason: Str,
    },
    /// Execution exceeded [`EnvironmentSpec::timeout_millis`] or was cancelled.
    TimedOut {
        /// Number of child `Engine` steps executed before timeout.
        steps_run: u32,
        /// Elapsed wall-clock time in milliseconds.
        elapsed_millis: u64,
    },
    /// Deterministic stepped execution exhausted [`StepBudget`] without a pass or fail verdict.
    StepBudgetExceeded {
        /// Number of child `Engine` steps executed.
        steps_run: u32,
    },
    /// Child `Engine` became completely quiescent (no pending mail, blocking work, or timers) without a verdict.
    Stalled {
        /// Number of child `Engine` steps executed before stalling.
        steps_run: u32,
    },
    /// Specification contained duplicate or conflicting capability entries.
    DuplicateCapability {
        /// Canonical name of the duplicated capability.
        kind: Str,
    },
}

/// Playback mode of a live interactive environment session (ADR-0077 Phase C).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_playback")]
pub enum SessionPlayback {
    /// Steps automatically on its configured frame cadence without blocking host worker threads between frames.
    #[default]
    Running,
    /// Halted between frames; explicit [`StepSession`](crate::StepSession) and
    /// [`DriveSessionInput`](crate::DriveSessionInput) still advance deterministically.
    Paused,
}

/// Typed input or focus event delivered to a live interactive environment session (ADR-0077 §6).
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.env.session_input")]
pub enum SessionInput {
    /// Pointer, wheel, keyboard, or typed-text input routed into the child `Engine`'s virtual window.
    Window(Input),
    /// The playtest viewport gained input focus.
    FocusGained,
    /// The playtest viewport lost input focus (for example on `Escape` or window blur); the host releases all held
    /// keys and pointer buttons cleanly before delivering `FocusLost` to the child window.
    FocusLost,
}

impl SessionInput {
    /// Creates a pointer-moved input event in surface pixels.
    #[must_use]
    pub const fn pointer_moved(x: f32, y: f32) -> Self {
        Self::Window(Input::PointerMoved { x, y })
    }

    /// Creates a pointer-down input event in surface pixels.
    #[must_use]
    pub const fn pointer_down(x: f32, y: f32, button: Button) -> Self {
        Self::Window(Input::PointerDown { x, y, button })
    }

    /// Creates a pointer-up input event in surface pixels.
    #[must_use]
    pub const fn pointer_up(x: f32, y: f32, button: Button) -> Self {
        Self::Window(Input::PointerUp { x, y, button })
    }

    /// Creates a scroll-wheel input event in surface pixels.
    #[must_use]
    pub const fn wheel(x: f32, y: f32, delta_x: f32, delta_y: f32) -> Self {
        Self::Window(Input::Wheel { x, y, delta_x, delta_y })
    }

    /// Creates a key-down input event using W3C UI Events `code` and `key` names.
    #[must_use]
    pub const fn key_down(code: Str, key: Str, repeat: bool) -> Self {
        Self::Window(Input::KeyDown { code, key, repeat })
    }

    /// Creates a key-up input event using W3C UI Events `code` and `key` names.
    #[must_use]
    pub const fn key_up(code: Str, key: Str) -> Self {
        Self::Window(Input::KeyUp { code, key })
    }

    /// Creates a typed-text input event.
    #[must_use]
    pub const fn text(text: Str) -> Self {
        Self::Window(Input::Text { text })
    }
}

/// Zero-copy shared GPU texture attachment for a live interactive session (ADR-0077 Phase C, Rule 7: no `Option`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_texture")]
pub enum SessionTexture {
    /// Session is CPU-only or no parent `Renderer` adopted its offscreen texture.
    #[default]
    Unbound,
    /// Offscreen `wgpu::Texture` is adopted zero-copy into the parent `Renderer` as `TextureId`, ready to pass directly
    /// to `ViewportTexture`.
    Bound(TextureId),
}

impl SessionTexture {
    /// Returns the adopted parent `TextureId` when bound, or `None`.
    #[must_use]
    pub const fn texture_id(self) -> Option<TextureId> {
        match self {
            Self::Bound(texture) => Some(texture),
            Self::Unbound => None,
        }
    }
}

/// Snapshot metadata describing one live interactive environment session (ADR-0077 Phase C).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_info")]
pub struct SessionInfo {
    /// Monotonic identifier assigned to this session by [`Environments`](crate::Environments).
    pub id: EnvironmentId,
    /// Current playback state (`Running` or `Paused`).
    pub playback: SessionPlayback,
    /// Current offscreen framebuffer width in pixels (`0` for CPU-only sessions).
    pub width_pixels: u32,
    /// Current offscreen framebuffer height in pixels (`0` for CPU-only sessions).
    pub height_pixels: u32,
    /// Total frames stepped since session open or last reset.
    pub frames_run: u64,
    /// Zero-copy shared GPU texture attachment for presenting this session inside a parent UI viewport.
    pub shared_texture: SessionTexture,
}
