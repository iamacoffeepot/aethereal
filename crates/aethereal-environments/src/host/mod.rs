//! Host runtime for app-supplied sandboxed environments (ADR-0077).

mod control;
mod jobs;
mod overlay;
mod raw;
mod render;
mod root;
mod runner;
mod scheduler;
mod session;

pub use control::{FramesStepped, ReadBackCtx, VerdictSink};
pub use overlay::{OverlayMount, OverlayMountConfig, OverlayTracker};
pub use raw::{
    RawCapabilitySpec, RawCapturedFrame, RawEnvironmentOutcome, RawEnvironmentSpec, RawEvidenceItem,
    RawFilesCapability, RawModuleSource, RawOverlayDiff, RawSeededFile,
};
pub use root::{
    EnvRunner, EnvSession, RunCompleted, RunJobContext, SessionOpCompleted, SessionOpJobContext, SessionTickContext,
    TextureAdoptContext, TextureRebindContext,
};
pub use session::{LiveSession, SessionCommandContext};

use crate::FilesAccess;
use aethereal_actor::{Actor, Given, Guests, NoGuests, Refused, Resource, Root, Service, Services, WallTime};
use aethereal_data::{ActorId, Digest, FilePath, KindName, Str};
use aethereal_files::{Mount, MountInfo, RegisterMount};
use aethereal_substrate::{Clock, Engine};
use aethereal_window::InitialWindow;
use std::collections::BTreeMap;
use std::mem;
use std::sync::Arc;
use std::vec::Vec;

/// Error returned by a host-supplied [`CapabilityProvider`], [`HostMountProvider`], or [`ModuleResolver`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderError {
    /// The host cannot satisfy a requested capability.
    MissingCapability(Str),
    /// Installing or resolving the capability failed with a diagnostic message.
    Failed(Str),
}

/// Shared GPU handles (`wgpu::Device` and `wgpu::Queue`) reused across isolated offscreen child `Engine`s
/// (ADR-0077 Phase B & C).
#[derive(Clone)]
pub struct SharedGpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl SharedGpu {
    /// Creates a shared GPU handle wrapping `device` and `queue`.
    #[must_use]
    pub const fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        Self { device, queue }
    }

    /// Creates a shared GPU handle from a bootstrapped [`SharedGpuHandle`](aethereal_render::SharedGpuHandle).
    #[must_use]
    pub fn from_handle(handle: &aethereal_render::SharedGpuHandle) -> Self {
        Self { device: handle.device().clone(), queue: handle.queue().clone() }
    }

    /// Borrowed `wgpu::Device`.
    #[must_use]
    pub const fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// Borrowed `wgpu::Queue`.
    #[must_use]
    pub const fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }
}

/// Explicit GPU support policy on [`EnvironmentHost`] (Rule 7: no `Option<SharedGpu>`).
#[derive(Clone, Default)]
pub(crate) enum GpuSupport {
    /// Host is CPU-only; requesting `CapabilitySpec::Render` fails or skips per `MissingCapabilityPolicy`.
    #[default]
    Disabled,
    /// Host shares `wgpu::Device` / `wgpu::Queue` with offscreen child `Engine`s.
    Shared(SharedGpu),
}

/// Explicit primary window binding inside [`ChildEngineBuilder`] (Rule 7: no `Option<InitialWindow>` state).
#[derive(Clone, Copy, Default)]
pub(crate) enum ChildWindow {
    /// `CapabilitySpec::Render` was not requested for this child `Engine`.
    #[default]
    None,
    /// Virtual offscreen primary window created by the built-in `Render` capability.
    Primary(InitialWindow),
}

/// Base files and mount declarations produced by a [`HostMountProvider`] for one child environment.
#[derive(Debug, Clone)]
pub struct SeededMount {
    /// Initial base files mounted into the child's [`OverlayMount`], grouped by target [`Mount`].
    pub files: BTreeMap<Mount, BTreeMap<FilePath, Vec<u8>>>,
    /// Optional additional mount kinds beyond the built-in four (`Assets`, `Save`, `Code`, `Cache`) to register on `Files`.
    pub extra_mounts: Vec<MountInfo>,
}

impl SeededMount {
    /// Creates a seeded mount populating `mount` with `files`.
    #[must_use]
    pub fn for_mount(mount: Mount, files: Vec<RawSeededFile>) -> Self {
        let mut by_path = BTreeMap::new();
        for file in files {
            by_path.insert(file.path, file.bytes);
        }

        Self { files: BTreeMap::from([(mount, by_path)]), extra_mounts: Vec::new() }
    }

    /// Adds a custom [`MountInfo`] declaration to be registered on the child's `Files` root.
    #[must_use]
    pub fn with_extra_mount(mut self, info: MountInfo) -> Self {
        self.extra_mounts.push(info);
        self
    }
}

/// Host-supplied provider that populates a child environment's [`OverlayMount`] for [`FilesCapability::HostMount`](crate::FilesCapability::HostMount).
pub trait HostMountProvider: Send + Sync + 'static {
    /// Capability kind name matched against [`FilesCapability::HostMount::kind`](crate::FilesCapability::HostMount).
    fn kind(&self) -> KindName;

    /// Builds the initial read-only base files and optional extra mount registrations from `params` and `access`.
    fn build_mount(&self, params: &[u8], access: FilesAccess) -> Result<SeededMount, ProviderError>;
}

/// Host-supplied provider that installs a custom capability into a child `Engine` for [`CapabilitySpec::Custom`](crate::CapabilitySpec::Custom).
pub trait CapabilityProvider: Send + Sync + 'static {
    /// Capability kind name matched against [`CapabilitySpec::Custom::kind`](crate::CapabilitySpec::Custom).
    fn kind(&self) -> KindName;

    /// Deterministic root `ActorId`s installed by this provider whose draw lists should be walked by `Renderer` on
    /// `Frame::Main(window)` in draw order (ADR-0055, ADR-0077 Phase B).
    fn drawn_roots(&self) -> Vec<ActorId> {
        Vec::new()
    }

    /// Installs roots and/or host services onto `builder` for one child environment.
    fn install(&self, config: &[u8], builder: &mut ChildEngineBuilder<'_>) -> Result<(), ProviderError>;
}

/// Host-supplied command handler invoked inside a live interactive child `Engine` session via
/// [`CommandSession`](crate::CommandSession) (ADR-0077).
///
/// Keeps `aethereal-environments` completely agnostic to application or UI protocols while allowing host applications
/// to inspect and drive child-universe roots synchronously on the session's stepping thread.
pub trait SessionCommandProvider: Send + Sync + 'static {
    /// Unique command kind handled by this provider (matched against `CommandSession::command`).
    fn kind(&self) -> KindName;

    /// Executes `payload` (encoded `Plain` request bytes) against the live child `Engine` inside `cx` and returns
    /// encoded `Plain` reply bytes.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message when decoding, routing, or executing the command fails.
    fn execute(&self, payload: &[u8], cx: &mut SessionCommandContext<'_>) -> Result<Vec<u8>, Str>;
}

/// Host-supplied content-addressed module resolver used for [`ModuleSource::Digest`](crate::ModuleSource::Digest).
pub trait ModuleResolver: Send + Sync + 'static {
    /// Resolves `digest` into raw WebAssembly module bytes.
    fn resolve(&self, digest: Digest) -> Result<Vec<u8>, ProviderError>;
}

/// Explicit module-resolution policy for [`EnvironmentHost`] (Rule 7: no `Option<Arc<dyn ModuleResolver>>`).
#[derive(Clone, Default)]
pub(crate) enum ModuleResolution {
    /// Only inline bytes are accepted.
    #[default]
    InlineOnly,
    /// Resolves digests through the registered host resolver.
    Resolver(Arc<dyn ModuleResolver>),
}

/// Deterministic zero-time fallback [`Clock`] used when no real monotonic host clock is attached.
#[derive(Debug, Clone, Copy, Default)]
pub struct StoppedClock;

impl Clock for StoppedClock {
    fn nanos(&self) -> u64 {
        0
    }
}

/// Resource limits and defaults applied to every freshly instantiated child `Engine`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvironmentRunnerConfig {
    /// Maximum encoded bytes read per actor turn (`read_limit`).
    pub read_limit_bytes: usize,
    /// Maximum mail buffer bytes per child engine (`0` = unlimited inside step budget).
    pub mail_bytes: usize,
    /// Maximum blob store bytes per child engine.
    pub blob_bytes: usize,
    /// Maximum fused intra-step hops per child engine.
    pub max_hops: usize,
    /// Initial deterministic wall-clock timestamp passed to child `Engine` steps.
    pub initial_wall_time: WallTime,
}

impl Default for EnvironmentRunnerConfig {
    fn default() -> Self {
        Self {
            read_limit_bytes: 16 << 20,
            mail_bytes: 0,
            blob_bytes: 64 << 20,
            max_hops: 16,
            initial_wall_time: WallTime::from_millis(1_700_000_000_000),
        }
    }
}

/// Mutable builder handed to [`CapabilityProvider::install`] while assembling a child `Engine`.
pub struct ChildEngineBuilder<'a> {
    engine: &'a mut Engine,
    services: Services,
    extra_registers: Vec<RegisterMount>,
    primary_window: ChildWindow,
}

impl<'a> ChildEngineBuilder<'a> {
    /// Creates a builder over a fresh child `Engine`.
    pub(crate) fn new(engine: &'a mut Engine, primary_window: ChildWindow) -> Self {
        Self { engine, services: Services::none(), extra_registers: Vec::new(), primary_window }
    }

    /// Direct mutable access to the child `Engine` during capability setup.
    pub fn engine_mut(&mut self) -> &mut Engine {
        self.engine
    }

    /// Primary virtual window opened by `CapabilitySpec::Render`, if rendering is enabled for this child `Engine`.
    #[must_use]
    pub const fn primary_window(&self) -> Option<InitialWindow> {
        match self.primary_window {
            ChildWindow::None => None,
            ChildWindow::Primary(window) => Some(window),
        }
    }

    /// Adds a root actor `A` to the child `Engine`.
    pub fn add_root<A: Root + Actor>(&mut self, key: &A::Key, config: A::Config) -> Result<ActorId, Refused> {
        self.engine.add_root::<A>(key, config)
    }

    /// Hands a resource `value` into the child `Engine` for a root actor's config.
    pub fn hand<R: Resource>(&mut self, value: R) -> Given<R> {
        self.engine.hand(value)
    }

    /// Registers a host [`Service`] made available to jobs running inside the child `Engine` (e.g. a `Vault`).
    pub fn add_service<S: ?Sized + Send + Sync + 'static>(&mut self, service: Service<S>) {
        let current = mem::replace(&mut self.services, Services::none());
        self.services = service.added_to(current);
    }

    /// Extracts the accumulated [`Services`] once all capability providers have finished installing.
    pub(crate) fn into_services(self) -> Services {
        let _ = self.extra_registers;

        self.services
    }
}

/// Immutable shared registry backing [`EnvironmentHost`].
pub(crate) struct EnvironmentHostInner {
    pub(crate) guests: Arc<dyn Guests>,
    pub(crate) clock: Arc<dyn Clock + Send + Sync>,
    pub(crate) resolver: ModuleResolution,
    pub(crate) gpu: GpuSupport,
    pub(crate) runner_config: EnvironmentRunnerConfig,
    pub(crate) library_enabled: bool,
    pub(crate) daemons_enabled: bool,
    pub(crate) files_enabled: bool,
    pub(crate) audio_silent_enabled: bool,
    pub(crate) capabilities: BTreeMap<KindName, Arc<dyn CapabilityProvider>>,
    pub(crate) host_mounts: BTreeMap<KindName, Arc<dyn HostMountProvider>>,
    pub(crate) session_commands: BTreeMap<KindName, Arc<dyn SessionCommandProvider>>,
}

/// Host application's vendored environment registry, shared guest compiler/runtime, shared GPU handles, and clock
/// (ADR-0077).
///
/// Cloning is an `Arc` increment so [`Environments`](crate::Environments) can hand a clone to every spawned
/// [`EnvRunner`] blocking worker.
#[derive(Clone)]
pub struct EnvironmentHost {
    pub(crate) inner: Arc<EnvironmentHostInner>,
}

impl Resource for EnvironmentHost {}

impl EnvironmentHost {
    /// Starts constructing an [`EnvironmentHost`] via [`EnvironmentHostBuilder`].
    #[must_use]
    pub fn builder() -> EnvironmentHostBuilder {
        EnvironmentHostBuilder::new()
    }

    /// Returns a sorted list of all canonical capability names vendored by this host.
    #[must_use]
    pub fn list_capabilities(&self) -> Vec<Str> {
        let mut names = Vec::new();
        if self.inner.audio_silent_enabled {
            names.push(Str::from_static("audio.silent"));
        }
        if self.inner.daemons_enabled && self.inner.library_enabled && self.inner.files_enabled {
            names.push(Str::from_static("daemons"));
        }
        if self.inner.files_enabled {
            names.push(Str::from_static("files"));
        }
        if self.inner.library_enabled && self.inner.files_enabled {
            names.push(Str::from_static("library"));
        }
        if matches!(self.inner.gpu, GpuSupport::Shared(_)) {
            names.push(Str::from_static("render"));
        }
        for kind in self.inner.capabilities.keys() {
            names.push(Str::copy_str(kind.as_str()));
        }
        for kind in self.inner.host_mounts.keys() {
            names.push(Str::copy_str(kind.as_str()));
        }
        names.sort_by(|left, right| left.as_str().cmp(right.as_str()));
        names.dedup();

        names
    }

    /// Validates `spec`'s capabilities upfront against this host's vendored providers without booting a child `Engine`.
    #[must_use]
    pub fn check_capabilities(&self, spec: &RawEnvironmentSpec) -> Option<RawEnvironmentOutcome> {
        runner::validate_capabilities(self, spec)
    }

    /// Executes `spec` synchronously on the current thread inside an isolated child `Engine`.
    #[must_use]
    pub fn run_sync(&self, spec: &RawEnvironmentSpec) -> RawEnvironmentOutcome {
        runner::run_environment_sync(self, spec, &|| false)
    }

    /// Executes `spec` synchronously on the current thread while polling `is_cancelled` between steps.
    #[must_use]
    pub fn run_sync_with_cancel(
        &self,
        spec: &RawEnvironmentSpec,
        is_cancelled: &dyn Fn() -> bool,
    ) -> RawEnvironmentOutcome {
        runner::run_environment_sync(self, spec, is_cancelled)
    }

    /// Resolves a module digest if a [`ModuleResolver`] was configured.
    pub(crate) fn resolve_module_digest(&self, digest: Digest) -> Result<Vec<u8>, ProviderError> {
        match &self.inner.resolver {
            ModuleResolution::InlineOnly => Err(ProviderError::Failed(aethereal_data::text!(
                "module digest `{digest}` requested but host registered no ModuleResolver"
            ))),
            ModuleResolution::Resolver(resolver) => resolver.resolve(digest),
        }
    }

    /// Checks whether a single [`RawCapabilitySpec`] is vendored by this host.
    pub(crate) fn is_vendored(&self, cap: &RawCapabilitySpec) -> Result<(), Str> {
        match cap {
            RawCapabilitySpec::Files(RawFilesCapability::EmptyMemory | RawFilesCapability::SeededFiles { .. }) => {
                if self.inner.files_enabled {
                    Ok(())
                } else {
                    Err(Str::from_static("files"))
                }
            }
            RawCapabilitySpec::Files(RawFilesCapability::HostMount { kind, .. }) => {
                if !self.inner.files_enabled {
                    return Err(Str::from_static("files"));
                }
                if self.inner.host_mounts.contains_key(kind) {
                    Ok(())
                } else {
                    Err(Str::copy_str(kind.as_str()))
                }
            }
            RawCapabilitySpec::Library => {
                if self.inner.library_enabled && self.inner.files_enabled {
                    Ok(())
                } else {
                    Err(Str::from_static("library"))
                }
            }
            RawCapabilitySpec::Daemons => {
                if self.inner.daemons_enabled && self.inner.library_enabled && self.inner.files_enabled {
                    Ok(())
                } else {
                    Err(Str::from_static("daemons"))
                }
            }
            RawCapabilitySpec::AudioSilent => {
                if self.inner.audio_silent_enabled {
                    Ok(())
                } else {
                    Err(Str::from_static("audio.silent"))
                }
            }
            RawCapabilitySpec::Render(_) => match &self.inner.gpu {
                GpuSupport::Shared(_) => Ok(()),
                GpuSupport::Disabled => Err(Str::from_static("render")),
            },
            RawCapabilitySpec::Custom { kind, .. } => {
                if self.inner.capabilities.contains_key(kind) {
                    Ok(())
                } else {
                    Err(Str::copy_str(kind.as_str()))
                }
            }
        }
    }
}

/// Fluent builder for constructing an [`EnvironmentHost`] with built-in and application-specific providers.
pub struct EnvironmentHostBuilder {
    guests: Arc<dyn Guests>,
    clock: Arc<dyn Clock + Send + Sync>,
    resolver: ModuleResolution,
    gpu: GpuSupport,
    runner_config: EnvironmentRunnerConfig,
    library_enabled: bool,
    daemons_enabled: bool,
    files_enabled: bool,
    audio_silent_enabled: bool,
    capabilities: BTreeMap<KindName, Arc<dyn CapabilityProvider>>,
    host_mounts: BTreeMap<KindName, Arc<dyn HostMountProvider>>,
    session_commands: BTreeMap<KindName, Arc<dyn SessionCommandProvider>>,
}

impl Default for EnvironmentHostBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl EnvironmentHostBuilder {
    /// Creates a builder with all built-in CPU providers enabled (`Files`, `Library`, `Daemons`, `AudioSilent`) and
    /// GPU rendering disabled until [`with_shared_gpu`](Self::with_shared_gpu) is called.
    #[must_use]
    pub fn new() -> Self {
        Self {
            guests: Arc::new(NoGuests),
            clock: Arc::new(StoppedClock),
            resolver: ModuleResolution::InlineOnly,
            gpu: GpuSupport::Disabled,
            runner_config: EnvironmentRunnerConfig::default(),
            library_enabled: true,
            daemons_enabled: true,
            files_enabled: true,
            audio_silent_enabled: true,
            capabilities: BTreeMap::new(),
            host_mounts: BTreeMap::new(),
            session_commands: BTreeMap::new(),
        }
    }

    /// Sets the shared [`Guests`] runtime (e.g. a shared Wasmtime `Runtime`) reused across every child `Engine`.
    #[must_use]
    pub fn with_guests(mut self, guests: Arc<dyn Guests>) -> Self {
        self.guests = guests;
        self
    }

    /// Sets the monotonic [`Clock`] used for measuring `elapsed_millis` and enforcing `timeout_millis`.
    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock + Send + Sync>) -> Self {
        self.clock = clock;
        self
    }

    /// Sets the content-addressed [`ModuleResolver`] for [`ModuleSource::Digest`](crate::ModuleSource::Digest).
    #[must_use]
    pub fn with_module_resolver(mut self, resolver: Arc<dyn ModuleResolver>) -> Self {
        self.resolver = ModuleResolution::Resolver(resolver);
        self
    }

    /// Enables offscreen GPU rendering (`CapabilitySpec::Render(RenderMode::Offscreen { .. })`) by sharing the host's
    /// `wgpu::Device` and `wgpu::Queue` across isolated offscreen child `Engine`s (ADR-0077 Phase B).
    #[must_use]
    pub fn with_shared_gpu(mut self, device: wgpu::Device, queue: wgpu::Queue) -> Self {
        self.gpu = GpuSupport::Shared(SharedGpu::new(device, queue));
        self
    }

    /// Enables offscreen GPU rendering from a bootstrapped [`SharedGpuHandle`](aethereal_render::SharedGpuHandle).
    #[must_use]
    pub fn with_shared_gpu_handle(mut self, handle: &aethereal_render::SharedGpuHandle) -> Self {
        self.gpu = GpuSupport::Shared(SharedGpu::from_handle(handle));
        self
    }

    /// Overrides the child `Engine` resource limits and initial wall-clock timestamp.
    #[must_use]
    pub const fn with_runner_config(mut self, runner_config: EnvironmentRunnerConfig) -> Self {
        self.runner_config = runner_config;
        self
    }

    /// Enables or disables the built-in `Library` capability provider.
    #[must_use]
    pub const fn with_library(mut self, enabled: bool) -> Self {
        self.library_enabled = enabled;
        self
    }

    /// Enables or disables the built-in `Daemons` capability provider.
    #[must_use]
    pub const fn with_daemons(mut self, enabled: bool) -> Self {
        self.daemons_enabled = enabled;
        self
    }

    /// Enables or disables the built-in `Files` (`OverlayMount`) capability provider.
    #[must_use]
    pub const fn with_files(mut self, enabled: bool) -> Self {
        self.files_enabled = enabled;
        self
    }

    /// Enables or disables the built-in `AudioSilent` capability marker.
    #[must_use]
    pub const fn with_audio_silent(mut self, enabled: bool) -> Self {
        self.audio_silent_enabled = enabled;
        self
    }

    /// Registers a custom host [`CapabilityProvider`].
    #[must_use]
    pub fn register_capability(mut self, provider: Arc<dyn CapabilityProvider>) -> Self {
        self.capabilities.insert(provider.kind(), provider);
        self
    }

    /// Registers a custom [`HostMountProvider`] for [`FilesCapability::HostMount`](crate::FilesCapability::HostMount).
    #[must_use]
    pub fn register_host_mount(mut self, provider: Arc<dyn HostMountProvider>) -> Self {
        self.host_mounts.insert(provider.kind(), provider);
        self
    }

    /// Registers a host [`SessionCommandProvider`] callable on live sessions via [`CommandSession`](crate::CommandSession).
    #[must_use]
    pub fn register_session_command(mut self, provider: Arc<dyn SessionCommandProvider>) -> Self {
        self.session_commands.insert(provider.kind(), provider);
        self
    }

    /// Finalizes the immutable [`EnvironmentHost`].
    #[must_use]
    pub fn build(self) -> EnvironmentHost {
        EnvironmentHost {
            inner: Arc::new(EnvironmentHostInner {
                guests: self.guests,
                clock: self.clock,
                resolver: self.resolver,
                gpu: self.gpu,
                runner_config: self.runner_config,
                library_enabled: self.library_enabled,
                daemons_enabled: self.daemons_enabled,
                files_enabled: self.files_enabled,
                audio_silent_enabled: self.audio_silent_enabled,
                capabilities: self.capabilities,
                host_mounts: self.host_mounts,
                session_commands: self.session_commands,
            }),
        }
    }
}
